use super::*;
use crate::{catalog::{PACKED_MAX, PACKED_NEG0}, lut::D2ML_LEN};
use dp2m_emu::fr80::{self, Emulator};

#[cfg(test)]
mod tests;

const SCRATCH_BASE: u32 = 0x8010_0000;
const COLOR_TEST_MODE: u32 = PACKED_NEG0 as u32 + 12 * 8 + 5;
const BW_TEST_MODE: u32 = PACKED_BW0 as u32 + 13;
const FULL_W: u32 = 4704;
const FULL_H: u32 = 3136;

const SYM_MDF_OPEN: u32 = 0x0048_AB80;
const SYM_MDF_CLOSE: u32 = 0x0048_ABAA;
const SYM_MDF_READ: u32 = 0x0048_ABD0;
const SYM_STRIDE_DEFAULT: u32 = 0x0049_07CA;
const SYM_HW_JPEG_ENCODE: u32 = 0x004D_3E82;
const SYM_HW_JPEG_RUN: u32 = 0x004D_8496;
const SYM_PREV_BARS: u32 = 0x004D_38AA;
const SYM_MEMSET_RECT: u32 = 0x0053_88E0;
const SYM_GET_IMG_DIM: u32 = 0x004D_4E56;
const SYM_GET_JOB_CM: u32 = 0x004D_D702;
const SYM_GET_JOB_1D: u32 = 0x004D_D72A;
const SCRATCH_SD_LUT: u32 = 0x8010_3500;
const SCRATCH_CROP_MODE: u32 = 0x8010_4544;

// emulated capture job: caller frame (job id @ +8), stack, {Y, Cb, Cr} table, planes, ctx for direct engine runs
const EMU_FP: u32 = 0x8008_0200;
const EMU_SP: u32 = 0x8008_0100;
const EMU_PLANES: u32 = 0x8009_0000;
const EMU_CTX: u32 = 0x8008_5000;
const IMG_VA: [u32; 3] = [0x8200_0000, 0x8300_0000, 0x8380_0000];
const SCRATCH_LEN: usize = 0xC800 + 17 * 9 * 9 * 8;
// PREVIEW_Y, THUMB_Y/CB/CR & RAW buffers that must stay untouched
const GUARDS: [(u32, usize, u8); 3] = [(0x80FB_0580, 0x1000, 0x5A), (0x8104_6580, 0x5010, 0x6B), (0x8104_B590, 0x4000, 0xA5)];
const EMU_STEPS: u64 = 200_000_000;

/// 4:2:2 planar YCbCr (luma stride `w`, chroma stride `w / 2`)
#[derive(Clone, PartialEq)]
struct Ycc {
    w: u32,
    h: u32,
    p: [Vec<u8>; 3],
}

impl Ycc {
    /// smooth ramps, hard-edged blocks, clipped highlights & a noisy right quarter
    fn synth(w: u32, h: u32) -> Self {
        let mut s = 0x2545_F491u32;
        let mut p = [vec![0u8; (w * h) as usize], vec![0u8; (w / 2 * h) as usize], vec![0u8; (w / 2 * h) as usize]];
        for r in 0..h {
            for x in 0..w {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let block = (x / 48 + r / 24) % 5 == 0;
                let noise = if x >= w * 3 / 4 { (s >> 27) as i32 - 16 } else { 0 };
                let y = 24 + (x * 160 / w + r * 48 / h) as i32 + if block { 64 } else { 0 } + noise;
                p[0][(r * w + x) as usize] = if x % 640 < 48 && r % 96 < 20 { 255 } else { y.clamp(0, 255) as u8 };
                if x % 2 == 0 {
                    let (c, e) = ((r * (w / 2) + x / 2) as usize, if block { 24 } else { 0 });
                    p[1][c] = (88 + (x * 80 / w) as i32 + e + noise / 2).clamp(0, 255) as u8;
                    p[2][c] = (168 - (r * 80 / h) as i32 - e + noise / 2).clamp(0, 255) as u8;
                }
            }
        }
        Self { w, h, p }
    }
}

struct EngineCall {
    ctx: [u32; 22],
    scratch: Vec<u8>,
}

struct Shot {
    out: Option<Ycc>,
    call: Option<EngineCall>,
    steps: u64,
}

fn emu_job<'a>(s2: &'a [u8], img: &Ycc) -> (Emulator<'a>, [usize; 3], usize) {
    let mut e = Emulator::new(s2, DELTA);
    let planes = core::array::from_fn(|i| {
        let k = e.map_sdram(IMG_VA[i], img.p[i].len());
        e.sdram[k].data.copy_from_slice(&img.p[i]);
        k
    });
    let si = e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
    for (va, len, fill) in GUARDS {
        let k = e.map_sdram(va, len);
        e.sdram[k].data.fill(fill);
    }
    e.r[14] = EMU_FP;
    e.r[15] = EMU_SP;
    (e, planes, si)
}

fn emu_check_guards(e: &Emulator) -> Result<(), String> {
    if GUARDS.iter().any(|&(va, _, fill)| e.sdram.iter().find(|r| r.base == va).unwrap().data.iter().any(|&b| b != fill)) {
        return Err("CRITICAL: M5Slave scratch touched PREVIEW, THUMB_Y, or RAW/RGB SDRAM!".into());
    }
    Ok(())
}

fn emu_out(e: &Emulator, planes: [usize; 3], img: &Ycc) -> Result<Ycc, String> {
    emu_check_guards(e)?;
    Ok(Ycc { w: img.w, h: img.h, p: planes.map(|k| e.sdram[k].data.clone()) })
}

/// runs the 0x4D738E hook as the stock caller does; `sd` serves `D:\LUTn.BIN`, `engine = false` skips the ycc pass
fn run_driver(s2: &[u8], cm: u32, p1d: u32, img: &Ycc, sd: Option<&[u8]>, engine: bool) -> Result<Shot, String> {
    run_driver_with_scratch(s2, cm, p1d, img, sd, engine, None)
}

fn run_driver_with_scratch(s2: &[u8], cm: u32, p1d: u32, img: &Ycc, sd: Option<&[u8]>, engine: bool, scratch: Option<&[u8]>) -> Result<Shot, String> {
    use std::{cell::RefCell, rc::Rc};
    let (mut e, planes, si) = emu_job(s2, img);
    if let Some(bytes) = scratch {
        e.sdram[si].data.copy_from_slice(bytes);
    }
    for (i, va) in IMG_VA.into_iter().enumerate() {
        e.w32(EMU_PLANES + 4 * i as u32, va);
    }
    e.w32(EMU_FP + 8, 3);
    e.w32(EMU_SP, 0);
    let args = [EMU_PLANES, 0x8050_E000, 1, 1];
    e.r[4..8].copy_from_slice(&args);
    let (w, h) = (img.w, img.h);
    e.set_handler(SYM_GET_JOB_1D, move |em| { em.r[4] = p1d; em.rp });
    e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
    e.set_handler(SYM_GET_IMG_DIM, move |em| { em.r[4] = if em.r[4] == 0 { w } else { h }; em.rp });
    e.set_handler(SYM_STRIDE_DEFAULT, move |em| { em.r[4] = w; em.rp });
    if let Some(file) = sd {
        let (file, name) = (file.to_vec(), format!("D:\\LUT{}.BIN\0", cm.wrapping_sub(190)));
        e.set_handler(SYM_MDF_OPEN, move |em| {
            let ok = name.bytes().enumerate().all(|(i, b)| em.r8(em.r[4] + i as u32) == b);
            em.r[4] = if ok { 3 } else { u32::MAX };
            em.rp
        });
        e.set_handler(SYM_MDF_READ, move |em| {
            let n = (em.r[6] as usize).min(file.len());
            for (i, &b) in file[..n].iter().enumerate() {
                em.w8(em.r[5] + i as u32, b);
            }
            em.w32(em.r[7], n as u32);
            em.r[4] = 0;
            em.rp
        });
        e.set_handler(SYM_MDF_CLOSE, |em| { em.r[4] = 0; em.rp });
    }
    let call = Rc::new(RefCell::new(None::<Result<EngineCall, String>>));
    let cc = call.clone();
    e.set_handler(VA_YCC_SUB, move |em| {
        let (ret, sp) = (em.rp, em.r[15]);
        let ctx = std::array::from_fn(|i| em.r32(em.r[4] + i as u32 * 4));
        let scratch = em.sdram[si].data.clone();
        let result = if engine { em.run(VA_YCC_SUB, EMU_STEPS) } else { Ok(0) };
        *cc.borrow_mut() = Some(result.and_then(|_| {
            if em.r[15] != sp {
                return Err("ycc engine stack imbalance".into());
            }
            Ok(EngineCall { ctx, scratch })
        }));
        ret
    });
    if !engine {
        e.set_handler(VA_NEG_INV_SUB, |em| em.rp);
    }
    let tail = Rc::new(std::cell::Cell::new(None));
    let tc = tail.clone();
    e.set_handler(SYM_HW_JPEG_ENCODE, move |em| {
        tc.set(Some(([em.r[4], em.r[5], em.r[6], em.r[7]], em.r[15], em.rp)));
        em.rp
    });
    let steps = e.run(VA_SPATIAL_DRV, EMU_STEPS)?;
    if tail.get() != Some((args, EMU_SP, fr80::RETURN)) {
        return Err(format!("cm={} p1d={:#x}: no balanced tail call into stock HW JPEG", cm, p1d));
    }
    let call = call.borrow_mut().take().transpose()?;
    let out = if engine {
        Some(emu_out(&e, planes, img)?)
    } else {
        emu_check_guards(&e)?;
        None
    };
    Ok(Shot { out, call, steps })
}

/// runs the ycc engine on `img` with a captured driver ctx & scratch (planes, dims & strides rebound to `img`);
/// `prof` receives per-halfword hits over `VA_YCC_SUB..VA_SPATIAL_DRV`
fn run_engine(s2: &[u8], call: &EngineCall, img: &Ycc, prof: Option<&mut Vec<u64>>) -> Result<(Ycc, u64, [u64; 2]), String> {
    let (mut e, planes, si) = emu_job(s2, img);
    if prof.is_some() {
        e.prof = Some((VA_YCC_SUB, vec![0; ((VA_SPATIAL_DRV - VA_YCC_SUB) / 2) as usize]));
    }
    e.sdram[si].data.copy_from_slice(&call.scratch);
    let planes_and_dims = [IMG_VA[0], IMG_VA[1], IMG_VA[2], img.w, img.h, img.w, img.w / 2];
    for (i, v) in planes_and_dims.into_iter().chain(call.ctx[7..].iter().copied()).enumerate() {
        e.w32(EMU_CTX + 4 * i as u32, v);
    }
    e.r[4] = EMU_CTX;
    let steps = e.run(VA_YCC_SUB, EMU_STEPS)?;
    if e.r[15] != EMU_SP {
        return Err(format!("ycc engine stack imbalance (fx={})", call.ctx[7]));
    }
    if let (Some(p), Some((_, hits))) = (prof, e.prof.take()) {
        *p = hits;
    }
    Ok((emu_out(&e, planes, img)?, steps, e.mem))
}

pub fn verify_m5(s2: &[u8]) -> Result<(), String> {
    if s2.len() < CHECKSUM_END {
        return Err(format!("Firm.bin too short ({} B < {CHECKSUM_END:#x})", s2.len()));
    }
    let hdr_sum = stored_checksum(s2);
    let full_sum = m5_checksum(s2);
    let nor8_sum = byte_sum(&s2[CHECKSUM_START..CHECKSUM_END]);
    if hdr_sum != full_sum || hdr_sum != nor8_sum {
        return Err(format!("checksum mismatch: hdr={hdr_sum:#x} full={full_sum:#x} nor8={nor8_sum:#x}"));
    }
    check_stock_instructions(s2)?;

    let teal_off = va_off(VA_CMCM_TABLE + 4 * 32);
    let teal: [i16; 9] = core::array::from_fn(|k| i16::from_be_bytes(s2[teal_off + k * 2..teal_off + k * 2 + 2].try_into().unwrap()));
    let official_teal = [1092, 59, -127, 257, 392, 375, -17, -43, 1084];
    if teal != official_teal {
        return Err(format!("Teal & Orange CMCM mismatch: got {teal:?}, official DP2Q Q10 {official_teal:?}"));
    }

    {
        let mut e = Emulator::new(s2, DELTA);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0100;
        e.w32(0x8008_0200 + 12, 116);
        let cc_real: [i16; 9] = [320, -154, -38, -64, 243, -51, -26, -102, 256];
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::<i32>::new()));
        let got_c = got.clone();
        e.set_handler(0x004B_1F20, move |em| {
            let mut row = Vec::with_capacity(9);
            for k in 0..9 {
                let raw = em.r16(em.r[4] + 2 + (k as u32) * 2) as i32;
                row.push(if raw & 0x800 != 0 { raw - 4096 } else { raw });
            }
            *got_c.borrow_mut() = row;
            em.rp
        });
        e.run(VA_MATRIX_HOOK, 10_000)?;
        let m = got.borrow();
        if m.len() != 9 || *m.iter().min().unwrap() >= -50 || *m.iter().max().unwrap() >= 400 {
            return Err(format!("signed CCMatrix ASR failed: {:?}", *m));
        }
    }

    for cs_val in [1u32, 2u32] {
        for &(va_cs, orig) in &[(VA_CS_SET_HOOK, 0x0049_7674), (VA_CS_EXF_HOOK, 0x004D_4FF4)] {
            let mut e = Emulator::new(s2, DELTA);
            e.r[4] = (3 << 5) | (4 << 2) | cs_val;
            let got = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let gc = got.clone();
            e.set_handler(orig, move |em| {
                gc.set(em.r[4]);
                em.rp
            });
            e.run(va_cs, 200)?;
            if got.get() != cs_val {
                return Err(format!("CS mask @ {:#x} failed: {} != {}", va_cs, got.get(), cs_val));
            }
        }

        let cms: Vec<u32> = (1..=u32::from(PACKED_MAX)).collect();
        for r in par_map(&cms, |&cm| -> Result<(), String> {
            let mut e = Emulator::new(s2, DELTA);
            e.r[14] = 0x8008_0200;
            e.r[15] = 0x8008_0100;
            e.w32(0x8008_0200 + 12, cm);
            for k in 0..9 {
                e.w16(0x8000_CC44 + k * 2, if k == 0 || k == 4 || k == 8 { 0x0080 } else { 0 });
            }
            let tag = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let t1 = tag.clone();
            let t2 = tag.clone();
            e.set_handler(0x0053_BEF0, move |em| { t1.set(1); em.rp });
            e.set_handler(0x004B_1F20, move |em| { t2.set(em.r16(em.r[4]) as u32); em.rp });
            e.run(VA_MATRIX_HOOK, 10_000)?;
            let exp = if cm <= 8 || (191..=198).contains(&cm) { 1 } else { 0x0200 };
            if e.r[15] != 0x8008_0100 || tag.get() != exp {
                return Err(format!("matrix mode {} failed (got {:#x})", cm, tag.get()));
            }

            let mut e = Emulator::new(s2, DELTA);
            e.w32(0x8000_1B88, cs_val);
            e.r[5] = cm;
            let hit_stock = std::rc::Rc::new(std::cell::Cell::new(false));
            let hs = hit_stock.clone();
            e.set_handler(0x0049_50E0, move |em| { hs.set(true); em.rp });
            e.run(VA_LUTSEL_HOOK, 500)?;
            if cm <= 8 {
                if !hit_stock.get() {
                    return Err(format!("lutsel mode {} did not hit stock", cm));
                }
            } else if cm >= u32::from(PACKED_NEG_FLAT0) {
                let base = if cs_val == 2 { VA_NEG_LUTS_ARGB } else { VA_NEG_LUTS_SRGB };
                let exp_va = base + (cm - u32::from(PACKED_NEG_FLAT0)) * 4096;
                if e.r[4] != exp_va {
                    return Err(format!("lutsel({}, cs={}): {:#x} != {:#x}", cm, cs_val, e.r[4], exp_va));
                }
            } else {
                let base = if cs_val == 2 { VA_LUTS_ARGB } else { VA_LUTS_SRGB };
                let exp_va = base + (cm - 9) * 4096;
                if e.r[4] != exp_va {
                    return Err(format!("lutsel({}, cs={}): {:#x} != {:#x}", cm, cs_val, e.r[4], exp_va));
                }
            }

            for no_paper in [0u32, 0x80u32] {
                let mut e = Emulator::new(s2, DELTA);
                e.r[14] = 0x8008_0200;
                e.r[15] = 0x8008_0180;
                e.w32(0x8008_0200 + 16, 1);
                e.w32(0x8000_1B88, cs_val);
                let sentinel: [u8; 18] = core::array::from_fn(|i| (0x11 + i) as u8);
                for (i, &b) in sentinel.iter().enumerate() {
                    e.w8(0x8001_2E46 + i as u32, b);
                }
                let mcas_src = std::rc::Rc::new(std::cell::Cell::new(0u32));
                let shadow_ok = std::rc::Rc::new(std::cell::Cell::new(false));
                let ms = mcas_src.clone();
                let so = shadow_ok.clone();
                e.set_handler(0x004B_3546, |em| em.rp);
                e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
                e.set_handler(SYM_GET_JOB_1D, move |em| { em.r[4] = cs_val | no_paper; em.rp });
                e.set_handler(0x004A_201C, move |em| {
                    let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
                    if n == 0x1AE {
                        ms.set(src);
                    }
                    for i in 0..n {
                        let b = em.r8(src + i);
                        em.w8(dst + i, b);
                    }
                    em.rp
                });
                e.set_handler(0x004B_2088, move |em| {
                    let got: [u8; 18] = core::array::from_fn(|i| em.r8(em.r[5] + 0x14 + i as u32));
                    so.set(em.r[4] == 1 && got == sentinel);
                    em.rp
                });
                e.run(VA_MCAS_HOOK, 20_000)?;
                let exp_m = if cm <= 8 || cm >= 151 || no_paper != 0 {
                    VA_MCAS_IDENT
                } else {
                    (if cs_val == 2 { VA_MCAS_ARGB } else { VA_MCAS_SRGB }) + (cm - u32::from(FILM_MODE0)) * MCAS_STRIDE
                };
                if e.r[15] != 0x8008_0180 || !shadow_ok.get() || mcas_src.get() != exp_m {
                    return Err(format!("MCAS mode {} cs={} no_paper={:#x} failed", cm, cs_val, no_paper));
                }
            }
            Ok(())
        }) {
            r?;
        }
    }

    for &(cm_v, fx_v, fill_v, cs_v, crop_v, np_v, gl_v, hl_v) in &[
        (1u32, 0u32, 0u32, 1u32, 0u32, 0u32, 0u32, 0u32),
        (8, 0, 0, 2, 1, 0, 1, 2),
        (22, 7, 2, 2, 2, 0, 3, 1),
        (199, 6, 1, 2, 2, 0x80, 2, 3),
        (199, 1, 0, 1, 0, 0x80, 0, 0),
        (215, 7, 0, 2, 3, 0x80, 3, 3),
        (198, 6, 3, 2, 4, 0, 1, 0),
        (3, 0, 0, 1, 5, 0, 2, 2),
    ] {
        let mut e = Emulator::new(s2, DELTA);
        let cmd_va = 0x8008_1000;
        let slot_va = 0x8008_1200;
        let p1d = np_v | (fill_v << 5) | (fx_v << 2) | cs_v;
        let hi_bits = (crop_v << 8) | (gl_v << 11) | (hl_v << 13);
        let exp_p1d = p1d | hi_bits;
        let cmd0c = ((hl_v << 6) | (gl_v << 4) | (crop_v << 1) | u32::from(cs_v == 2)) as u8;
        e.w8(cmd_va + 5, cm_v as u8);
        e.w8(cmd_va + 6, p1d as u8);
        e.w8(cmd_va + 0x0C, cmd0c);
        e.w32(slot_va + 0x150, 3);
        e.w32(slot_va + 0x14C, cs_v);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w32(0x8008_0800 + 8, cmd_va);
        e.r[4] = 5;
        e.r[5] = slot_va;
        e.set_handler(0x004D_CC48, |em| em.rp);
        e.run(VA_IPC_UNPK_HOOK, 500)?;
        let exp_cm = if cm_v < 9 { 3 } else { cm_v };
        if e.r32(slot_va + 0x150) != exp_cm || e.r32(slot_va + 0x14C) != exp_p1d {
            return Err(format!("IPC unpack failed for cm={} p1d={:#x} crop={} gl={} hl={}", cm_v, p1d, crop_v, gl_v, hl_v));
        }

        // cmd[6]==0 keeps stock slot[+0x14C] cs while still carrying crop_mode + fx levels
        let mut e0 = Emulator::new(s2, DELTA);
        e0.w8(cmd_va + 5, 3);
        e0.w8(cmd_va + 6, 0);
        e0.w8(cmd_va + 0x0C, cmd0c);
        e0.w32(slot_va + 0x150, 3);
        e0.w32(slot_va + 0x14C, cs_v);
        e0.r[14] = 0x8008_0800;
        e0.r[15] = 0x8008_0400;
        e0.w32(0x8008_0800 + 8, cmd_va);
        e0.r[4] = 5;
        e0.r[5] = slot_va;
        e0.set_handler(0x004D_CC48, |em| em.rp);
        e0.run(VA_IPC_UNPK_HOOK, 500)?;
        if e0.r32(slot_va + 0x14C) != (cs_v | hi_bits) {
            return Err(format!("IPC unpack cmd[6]==0 failed for cs={} crop={} gl={} hl={}", cs_v, crop_v, gl_v, hl_v));
        }

        for &(orig_w, orig_h) in CROP_SIZES.iter().chain(&[(4704u16, 1488u16)]) {
            let mut e2 = Emulator::new(s2, DELTA);
            e2.w32(0x8008_1200 + 0x94, exp_p1d);
            e2.w32(0x8008_1300 + 0x94, exp_p1d);
            e2.w16(0x8008_1200 + 4, orig_w);
            e2.w16(0x8008_1200 + 6, orig_h);
            e2.w16(0x8008_1300 + 4, orig_w);
            e2.w16(0x8008_1300 + 6, orig_h);
            e2.r[14] = 0x8008_0800;
            e2.r[15] = 0x8008_0400;
            e2.w32(0x8008_0800 + 20, 0x8008_1300);
            e2.r[4] = 0x8008_1200;
            e2.set_handler(0x0051_2E30, |em| em.rp);
            e2.run(VA_EXIF_CS_HOOK, 1000)?;
            let is_known = CROP_SIZES.contains(&(orig_w, orig_h));
            let (exp_w, exp_h) = if is_known {
                crop_rect(orig_w, orig_h, crop_v).map_or((orig_w, orig_h), |r| (r[2], r[3]))
            } else {
                (orig_w, orig_h)
            };
            if e2.r[15] != 0x8008_0400
                || e2.r32(0x8008_1294) != cs_v
                || e2.r32(0x8008_1394) != cs_v
                || e2.r16(0x8008_1204) != exp_w
                || e2.r16(0x8008_1206) != exp_h
                || e2.r16(0x8008_1304) != exp_w
                || e2.r16(0x8008_1306) != exp_h
            {
                return Err(format!("EXIF CS/dim hook failed for {}x{} crop={}", orig_w, orig_h, crop_v));
            }
        }
    }

    // hw jpeg jcfg crop hook across all 4 sizes x modes 0..=5 + unknown size passthrough
    for &(orig_w, orig_h) in CROP_SIZES.iter().chain(&[(4704u16, 1488u16)]) {
        let is_known = CROP_SIZES.contains(&(orig_w, orig_h));
        for crop_v in 0..=6u32 {
            let mut e = Emulator::new(s2, DELTA);
            e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            let jcfg_va = 0x8008_2000;
            let (y_stride, c_stride) = (orig_w, orig_w / 2);
            let (y0, cb0, cr0) = (0x8200_0000u32, 0x8300_0000u32, 0x8380_0000u32);
            e.w16(jcfg_va, y_stride);
            e.w16(jcfg_va + 2, c_stride);
            e.w16(jcfg_va + 4, orig_w);
            e.w16(jcfg_va + 6, orig_h);
            e.w32(jcfg_va + 0x18, y0);
            e.w32(jcfg_va + 0x1C, cb0);
            e.w32(jcfg_va + 0x20, cr0);
            e.w32(SCRATCH_CROP_MODE, crop_v);
            e.r[4] = jcfg_va;
            e.r[5] = 0x00A0_0000;
            e.r[15] = 0x8008_0400;
            let hit = std::rc::Rc::new(std::cell::Cell::new(false));
            let hc = hit.clone();
            e.set_handler(SYM_HW_JPEG_RUN, move |em| {
                hc.set(em.r[4] == jcfg_va && em.r[5] == 0x00A0_0000 && em.r[15] == 0x8008_0400);
                em.rp
            });
            e.run(VA_CROP_ENC_HOOK, 1000)?;
            let rect = if is_known { crop_rect(orig_w, orig_h, crop_v) } else { None };
            let [cx, cy, exp_w, exp_h] = rect.unwrap_or([0, 0, orig_w, orig_h]);
            let exp_y = y0 + u32::from(cy) * u32::from(y_stride) + u32::from(cx);
            let exp_cb = cb0 + u32::from(cy) * u32::from(c_stride) + u32::from(cx / 2);
            let exp_cr = cr0 + u32::from(cy) * u32::from(c_stride) + u32::from(cx / 2);
            if !hit.get()
                || e.r32(SCRATCH_CROP_MODE) != 0
                || e.r16(jcfg_va) != y_stride
                || e.r16(jcfg_va + 2) != c_stride
                || e.r16(jcfg_va + 4) != exp_w
                || e.r16(jcfg_va + 6) != exp_h
                || e.r32(jcfg_va + 0x18) != exp_y
                || e.r32(jcfg_va + 0x1C) != exp_cb
                || e.r32(jcfg_va + 0x20) != exp_cr
            {
                return Err(format!("crop_enc hook failed for {}x{} crop={}", orig_w, orig_h, crop_v));
            }
            if is_known && (cx % 32 != 0 || exp_w % 32 != 0 || exp_h % 16 != 0) {
                return Err(format!("crop_enc alignment violation for {}x{} crop={}", orig_w, orig_h, crop_v));
            }
        }
    }

    // 640x480 preview matte hook across crop_mode 0..=5
    for crop_v in 0..=5u32 {
        let mut e = Emulator::new(s2, DELTA);
        let planes_va = 0x8008_2200;
        let (py, pcb, pcr) = (0x80FB_0000u32, 0x80FF_B000u32, 0x8102_0800u32);
        e.w32(planes_va, py);
        e.w32(planes_va + 4, pcb);
        e.w32(planes_va + 8, pcr);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w32(0x8008_0800 + 8, 3);
        e.r[4] = planes_va;
        e.r[5] = 0;
        let stock_hit = std::rc::Rc::new(std::cell::Cell::new(false));
        let sh = stock_hit.clone();
        e.set_handler(SYM_PREV_BARS, move |em| {
            sh.set(em.r[4] == planes_va && em.r[5] == 0);
            em.rp
        });
        e.set_handler(SYM_GET_JOB_1D, move |em| {
            em.r[4] = 1 | (crop_v << 8);
            em.rp
        });
        let rects = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u32, u32, u32, u32, u32)>::new()));
        let rc = rects.clone();
        e.set_handler(SYM_MEMSET_RECT, move |em| {
            rc.borrow_mut().push((em.r[4], em.r[5], em.r[6], em.r[7], em.r32(em.r[15])));
            em.rp
        });
        e.run(VA_CROP_PREV_HOOK, 2000)?;
        let got = rects.borrow();
        let exp_count = if crop_v == 0 { 0 } else { 6 };
        if !stock_hit.get() || e.r[15] != 0x8008_0400 || got.len() != exp_count {
            return Err(format!("crop_prev hook failed for crop={} (rects={})", crop_v, got.len()));
        }
        if crop_v != 0 {
            let (rw, rh, off) = match crop_v {
                1 => (640, 102, 378 * 640),
                2 => (640, 60, 420 * 640),
                3 => (108, 480, 532),
                4 => (70, 480, 570),
                5 => (38, 480, 602),
                _ => unreachable!(),
            };
            let exp = vec![
                (py, 640, rw, rh, 0),
                (py + off, 640, rw, rh, 0),
                (pcb, 320, rw / 2, rh, 0x80),
                (pcb + off / 2, 320, rw / 2, rh, 0x80),
                (pcr, 320, rw / 2, rh, 0x80),
                (pcr + off / 2, 320, rw / 2, rh, 0x80),
            ];
            if *got != exp {
                return Err(format!("crop_prev rects mismatch for crop={}: {:?} != {:?}", crop_v, *got, exp));
            }
        }
    }

    // full-width capture (80x53 pyramid grids), then every fx combo over a 4704x8 strip
    let (big, strip) = (Ycc::synth(FULL_W, FULL_H), Ycc::synth(FULL_W, 8));
    let cm_c = COLOR_TEST_MODE;

    // paperless flat scan (bit 7, fx b0=0): bypasses ycc engine and leaves frame positive;
    // raw negative (bit 7, fx b0=1): skips ycc engine when no grain/halo/fill and runs post-stage Bank B inversion
    let flat_cm = u32::from(PACKED_NEG_FLAT0);
    let no_paper_fast = run_driver(s2, flat_cm, 0x80 | 1, &big, None, false)?;
    if no_paper_fast.call.is_some() {
        return Err("flat scan (0x80) with fx=0/fill=0 did not bypass ycc engine".into());
    }
    let mini = Ycc::synth(64, 32);
    let raw_neg_only = run_driver(s2, flat_cm, 0x80 | (1 << 2) | 1, &mini, None, true)?;
    if raw_neg_only.call.is_some() || raw_neg_only.out.as_ref() == Some(&mini) {
        return Err("raw negative (0x80 | fx_b0) must bypass ycc engine and invert planes".into());
    }
    let raw_neg_grain = run_driver(s2, flat_cm, 0x80 | (3 << 2) | 1, &big, None, false)?;
    let np_ctx = raw_neg_grain.call.ok_or("raw negative + grain did not invoke ycc engine")?.ctx;
    if np_ctx[7] != 2 || np_ctx[9] != 0 {
        return Err(format!("raw negative + grain: expected fx=2 and lut3d=0, got fx={} lut3d={:#x}", np_ctx[7], np_ctx[9]));
    }
    let tint = s2[va_off(VA_MODE_META + (cm_c - 9) * 4) + 3];
    let fxs: [u32; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
    let strip_res = par_map(&fxs, |&fx| -> Result<(Ycc, u64, (u64, u64)), String> {
        let shot = run_driver(s2, cm_c, (1 << 5) | (fx << 2) | 2, &big, None, false)?;
        let c = shot.call.ok_or("4704x3136: no ycc pass")?;
        if c.ctx[16] != 80 || c.ctx[17] != 53 {
            return Err(format!("4704x3136 pyramid failed: {:?}", c.ctx));
        }
        let (out, steps, mem) = run_engine(s2, &c, &strip, None)?;
        let pairs = u64::from(FULL_W / 2 * 8);
        Ok((out, shot.steps, (steps / pairs, mem[0] / pairs)))
    });
    let mut strip_out = Vec::with_capacity(8);
    let (mut pyr_steps, mut full_fx) = (0, (0, 0));
    for r in strip_res {
        let (out, steps, f) = r?;
        pyr_steps = pyr_steps.max(steps);
        full_fx = f;
        strip_out.push(out);
    }
    for fx in [4, 5] {
        let bloom = strip_out[fx].p[2].iter().zip(&strip_out[fx ^ 4].p[2]).map(|(&a, &b)| a as i32 - b as i32).max();
        if tint != 1 && bloom < Some(8) {
            return Err(format!("4704x8 fx={} halation did not bloom Cr", fx));
        }
    }

    // cropped spatial_driver ROI across crop_mode 1..=5 at 4704x3136 (skips discarded bars + isotropic pyramid)
    for crop_v in 1..=5u32 {
        let shot = run_driver(s2, cm_c, (crop_v << 8) | (1 << 5) | (7 << 2) | 1, &big, None, false)?;
        let c = shot.call.ok_or("cropped 4704x3136: no ycc pass")?;
        let [cx, cy, cw, ch] = crop_rect(FULL_W as u16, FULL_H as u16, crop_v).unwrap();
        let (gw, gh) = CROP_GRIDS[crop_v as usize];
        let exp_y = IMG_VA[0] + u32::from(cy) * FULL_W + u32::from(cx);
        let exp_cb = IMG_VA[1] + u32::from(cy) * (FULL_W / 2) + u32::from(cx / 2);
        let exp_cr = IMG_VA[2] + u32::from(cy) * (FULL_W / 2) + u32::from(cx / 2);
        if c.ctx[0] != exp_y
            || c.ctx[1] != exp_cb
            || c.ctx[2] != exp_cr
            || c.ctx[3] != u32::from(cw)
            || c.ctx[4] != u32::from(ch)
            || c.ctx[5] != FULL_W
            || c.ctx[6] != FULL_W / 2
            || c.ctx[16] != u32::from(gw)
            || c.ctx[17] != u32::from(gh)
        {
            return Err(format!("cropped spatial_driver ROI mismatch for crop={crop_v}: {:?}", c.ctx));
        }
    }

    // stage matrix: fx (b0 3d lut, b1 grain, b2 halation) x fill x cs on stock / color / B&W / SD-LUT modes
    let img = Ycc::synth(64, 32);
    let mut sd = vec![0u8; D2ML_LEN];
    sd[..16].copy_from_slice(b"D2ML\x01\x1E\x00\x50\x02verify\0");
    let lo = va_off(VA_LUT3D_SRGB + 5 * LUT3D_STRIDE as u32);
    sd[0x10..0x10 + 4131].iter_mut().zip(&s2[lo..lo + 4131]).for_each(|(d, &s)| *d = s ^ 0x80);
    let jobs: Vec<(u32, u32, u32)> = [3u32, cm_c, BW_TEST_MODE, 191]
        .into_iter()
        .flat_map(|cm| [1u32, 2].into_iter().flat_map(move |cs| (0..4u32).map(move |fill| (cm, cs, fill))))
        .collect();
    let job_res = par_map(&jobs, |&(cm, cs, fill)| -> Result<usize, String> {
        let meta: [u8; 4] = match cm {
            191.. => [sd[5].min(64), sd[6], sd[7], sd[8]],
            9.. => s2[va_off(VA_MODE_META + (cm - 9) * 4)..][..4].try_into().unwrap(),
            _ => [28, 0, 64, 0],
        };
        let toner = if (151..=190).contains(&cm) { VA_BW_TONER_40 + (cm - 151) * 512 } else { 0 };
        let lut = match cm {
            19..=150 => (if cs == 2 { VA_LUT3D_ARGB } else { VA_LUT3D_SRGB }) + (cm - 19) * LUT3D_STRIDE as u32,
            191..=198 => SCRATCH_SD_LUT + 0x10,
            _ => 0,
        };
        let shots = (0..8u32)
            .map(|fx| run_driver(s2, cm, (fill << 5) | (fx << 2) | cs, &img, (cm >= 191).then_some(&sd[..]), true))
            .collect::<Result<Vec<_>, _>>()?;
        for (fx, shot) in (0u32..).zip(&shots) {
            let tag = format!("cm={} cs={} fill={} fx={}", cm, cs, fill, fx);
            let (lut_on, grain_on, halo_on) = (fx & 1 != 0 && lut != 0, fx & 2 != 0, fx & 4 != 0 && meta[2] != 0);
            let work = lut_on || grain_on || halo_on || fill != 0 || toner != 0;
            match &shot.call {
                Some(c) if work => {
                    let got = (c.ctx[7], c.ctx[8], c.ctx[9], c.ctx[10], grain_on.then_some(c.ctx[12]), c.ctx[19] != 0, c.ctx[20] != 0);
                    let exp = (fx, fill, if lut_on { lut } else { 0 }, toner, grain_on.then_some(meta[0] as u32), halo_on, fill != 0);
                    if got != exp {
                        return Err(format!("{}: ctx {:?} != {:?}", tag, got, exp));
                    }
                }
                None if !work => {}
                _ => return Err(format!("{}: ycc pass {} != expected {}", tag, shot.call.is_some(), work)),
            }
            for (bit, on) in [(1, lut != 0), (2, meta[0] != 0), (4, meta[2] != 0)] {
                if fx & bit == 0 && (shots[(fx | bit) as usize].out != shot.out) != on {
                    return Err(format!("{}: fx bit {} {} the output", tag, bit, if on { "did not change" } else { "changed" }));
                }
            }
        }
        Ok(shots.len())
    });
    let mut runs = 0;
    for r in job_res {
        runs += r?;
    }

    // TASK-2: adjustable grain/halation levels (Auto/Low/Med/High) + Finding 6 grain_amp==0 fast bypass
    let fx_lvls = &s2[va_off(VA_FX_LEVELS)..va_off(VA_FX_LEVELS) + 8];
    let cm_meta: [u8; 4] = s2[va_off(VA_MODE_META + (cm_c - 9) * 4)..][..4].try_into().unwrap();
    for lvl in 0..4u32 {
        let exp_g = if lvl == 0 { cm_meta[0] } else { fx_lvls[lvl as usize] };
        let exp_h = if lvl == 0 { cm_meta[2] } else { fx_lvls[4 + lvl as usize] };
        let p1d = (lvl << 13) | (lvl << 11) | (6 << 2) | 1;
        let shot = run_driver(s2, cm_c, p1d, &img, None, false)?;
        let c = shot.call.ok_or("fx level test did not invoke ycc engine")?;
        let exp_env = VA_GRAIN_ENVS + u32::from(cm_meta[1]) * 256;
        let exp_cd = u32::from(cm_meta[1] != 2);
        if c.ctx[11] != exp_env || c.ctx[12] != u32::from(exp_g) || c.ctx[13] != exp_cd
            || c.ctx[14] != u32::from(exp_h) || c.ctx[15] != u32::from(cm_meta[3])
        {
            return Err(format!(
                "fx level {lvl} mismatch: got ({:#x},{},{},{},{}) != exp ({:#x},{},{},{},{})",
                c.ctx[11], c.ctx[12], c.ctx[13], c.ctx[14], c.ctx[15], exp_env, exp_g, exp_cd, exp_h, cm_meta[3]
            ));
        }
    }
    // Finding 6: SD-LUT with grain_amp=0 + Auto skips ycc engine; with fill=1 clears ctx.fx b1; Low overrides to fx_lvls[0]
    let mut sd_zero = sd.clone();
    sd_zero[5] = 0;
    let g0_auto = run_driver(s2, 191, (2 << 2) | 1, &img, Some(&sd_zero), true)?;
    if g0_auto.call.is_some() || g0_auto.out.as_ref() != Some(&img) {
        return Err("grain_amp==0 Auto must skip ycc engine and leave output unchanged".into());
    }
    let g0_fill = run_driver(s2, 191, (1 << 5) | (2 << 2) | 1, &img, Some(&sd_zero), false)?;
    let g0_ctx = g0_fill.call.ok_or("grain_amp==0 + fill=1 must invoke ycc engine")?.ctx;
    if g0_ctx[7] & 2 != 0 {
        return Err(format!("grain_amp==0 + fill=1 must clear ctx.fx bit 1 (got fx={})", g0_ctx[7]));
    }
    let g0_low = run_driver(s2, 191, (1 << 11) | (2 << 2) | 1, &img, Some(&sd_zero), false)?;
    let g0_low_ctx = g0_low.call.ok_or("grain_amp==0 + Low override must invoke ycc engine")?.ctx;
    if g0_low_ctx[12] != u32::from(fx_lvls[1]) || g0_low_ctx[7] & 2 == 0 {
        return Err(format!("grain Low override on zero-amp stock failed: ctx.fx={} amp={}", g0_low_ctx[7], g0_low_ctx[12]));
    }

    // TASK-1: Color Raw Negative (199) affine round-trip <= 4 LSB, B&W Raw Negative (215) silver ramp,
    // physical ordering (halation before inversion)
    let flat_pos = run_driver(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | 1, &img, None, true)?;
    if flat_pos.call.is_some() || flat_pos.out.as_ref() != Some(&img) {
        return Err("Flat Scan (199) must stay positive and bypass ycc engine".into());
    }
    // test Color Raw Negative on controlled black, white, mid-grey, red, green, blue patches (32x32 >= min ROI)
    let mut patch = Ycc { w: 32, h: 32, p: [vec![128; 32 * 32], vec![128; 16 * 32], vec![128; 16 * 32]] };
    let swatches: [(u8, u8, u8); 8] = [
        (0, 128, 128), (255, 128, 128), (128, 128, 128), (180, 128, 128),
        (76, 85, 255), (150, 44, 21), (29, 255, 107), (226, 0, 149),
    ];
    for (k, &(y, cb, cr)) in swatches.iter().enumerate() {
        for r in 0..32 {
            patch.p[0][r * 32 + k * 2] = y;
            patch.p[0][r * 32 + k * 2 + 1] = y;
            patch.p[1][r * 16 + k] = cb;
            patch.p[2][r * 16 + k] = cr;
        }
    }
    let raw_col = run_driver(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, &patch, None, true)?;
    if raw_col.call.is_some() {
        return Err("Color Raw Negative without grain/halo/fill must skip ycc engine".into());
    }
    let raw_col_out = raw_col.out.as_ref().ok_or("Color Raw Negative missing output")?;
    // black -> warm orange base (high Y, low Cb, high Cr); white -> dark dmax (low Y)
    let (blk_y, blk_cb, blk_cr) = (raw_col_out.p[0][0], raw_col_out.p[1][0], raw_col_out.p[2][0]);
    let wht_y = raw_col_out.p[0][2];
    if blk_y < 160 || blk_cb >= 115 || blk_cr <= 145 || wht_y > 24 {
        return Err(format!("Color Raw Negative endpoints unexpected: blk=({blk_y},{blk_cb},{blk_cr}) wht_y={wht_y}"));
    }
    // invert the stored Q8 affine matrix in f64 and verify round-trip <= 4 LSB across all swatches
    let af_off = va_off(VA_NEG_AFFINE);
    let rd16 = |i: usize| i16::from_be_bytes([s2[af_off + i * 2], s2[af_off + i * 2 + 1]]) as f64;
    let m = [
        [rd16(0) / 256.0, rd16(1) / 256.0, rd16(2) / 256.0],
        [rd16(3) / 256.0, rd16(4) / 256.0, rd16(5) / 256.0],
        [rd16(6) / 256.0, rd16(7) / 256.0, rd16(8) / 256.0],
    ];
    let c = [s2[af_off + 18] as f64, s2[af_off + 19] as f64, s2[af_off + 20] as f64];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let inv = [
        [(m[1][1] * m[2][2] - m[1][2] * m[2][1]) / det, (m[0][2] * m[2][1] - m[0][1] * m[2][2]) / det, (m[0][1] * m[1][2] - m[0][2] * m[1][1]) / det],
        [(m[1][2] * m[2][0] - m[1][0] * m[2][2]) / det, (m[0][0] * m[2][2] - m[0][2] * m[2][0]) / det, (m[0][2] * m[1][0] - m[0][0] * m[1][2]) / det],
        [(m[1][0] * m[2][1] - m[1][1] * m[2][0]) / det, (m[0][1] * m[2][0] - m[0][0] * m[2][1]) / det, (m[0][0] * m[1][1] - m[0][1] * m[1][0]) / det],
    ];
    for (k, &(y0, cb0, cr0)) in swatches.iter().enumerate() {
        let v = [
            raw_col_out.p[0][k * 2] as f64 - c[0],
            raw_col_out.p[1][k] as f64 - c[1],
            raw_col_out.p[2][k] as f64 - c[2],
        ];
        let ry = (inv[0][0] * v[0] + inv[0][1] * v[1] + inv[0][2] * v[2]).round();
        let rcb = (inv[1][0] * v[0] + inv[1][1] * v[1] + inv[1][2] * v[2] + 128.0).round();
        let rcr = (inv[2][0] * v[0] + inv[2][1] * v[1] + inv[2][2] * v[2] + 128.0).round();
        let err = (ry - y0 as f64).abs().max((rcb - cb0 as f64).abs()).max((rcr - cr0 as f64).abs());
        if err > 4.0 {
            return Err(format!("Color Raw Negative round-trip swatch {k} err={err} > 4 LSB"));
        }
    }
    // B&W Silver Raw Negative (215): luma 240 -> 16, neutral Cb=Cr=128
    let raw_bw = run_driver(s2, u32::from(PACKED_BW_FLAT0), 0x80 | (1 << 2) | 1, &patch, None, true)?;
    if raw_bw.call.is_some() {
        return Err("B&W Raw Negative without grain/halo/fill must skip ycc engine".into());
    }
    let raw_bw_out = raw_bw.out.as_ref().ok_or("B&W Raw Negative missing output")?;
    for (k, &(y0, _, _)) in swatches.iter().enumerate() {
        let exp_y = (240.0 - (y0 as f64) * 224.0 / 255.0).round() as i32;
        let (gy, gcb, gcr) = (raw_bw_out.p[0][k * 2] as i32, raw_bw_out.p[1][k], raw_bw_out.p[2][k]);
        if (gy - exp_y).abs() > 1 || gcb != 128 || gcr != 128 {
            return Err(format!("B&W Raw Negative swatch {k}: got ({gy},{gcb},{gcr}) != exp ({exp_y},128,128)"));
        }
    }
    // Physical ordering: Raw Negative + Halation blooms highlight BEFORE inversion (darker inverted surround)
    let raw_base = run_driver(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, &img, None, true)?;
    let raw_halo = run_driver(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (5 << 2) | 1, &img, None, true)?;
    let halo_ctx = raw_halo.call.ok_or("Raw Negative + Halation did not invoke ycc engine")?.ctx;
    if halo_ctx[7] != 4 || halo_ctx[9] != 0 {
        return Err(format!("Raw Negative + Halation ctx unexpected: fx={} lut3d={:#x}", halo_ctx[7], halo_ctx[9]));
    }
    let (rb_out, rh_out) = (raw_base.out.as_ref().unwrap(), raw_halo.out.as_ref().unwrap());
    // around clipped highlights, halation adds +Y/+Cr before inversion -> darker Y (negative delta) after inversion
    let min_dy = rh_out.p[0].iter().zip(&rb_out.p[0]).map(|(&a, &b)| a as i32 - b as i32).min().unwrap_or(0);
    if min_dy > -4 {
        return Err(format!("Raw Negative + Halation did not darken inverted highlight surround (min_dy={min_dy})"));
    }

    println!(
        "  [VERIFY M5Slave] {} modes x 2 CS, signed CCMatrix, IPC/EXIF, 4704x3136 pyramid ({} insns), 4704x8 fx 0..7 (fx=7 fill=1: {} insns, {} SDRAM/pair), {} fx x fill x CS stage runs, fx levels + raw neg + zero-collision 0x80100000: PASS",
        PACKED_MAX, pyr_steps, full_fx.0, full_fx.1, runs
    );
    Ok(())
}
