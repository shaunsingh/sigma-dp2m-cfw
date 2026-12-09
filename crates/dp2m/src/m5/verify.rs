#[cfg_attr(not(test), expect(clippy::wildcard_imports, reason = "m5::verify tests internal m5 constants and builders"))]
use super::*;
use crate::{catalog::{PACKED_BTOP, PACKED_DUOTONE_END, PACKED_MAX, PACKED_NEG0}, lut::D2ML_LEN};
use dp2m_emu::fr80::Emulator;

#[cfg(test)]
mod tests;

pub(super) const SCRATCH_BASE: u32 = 0x8010_0000;
pub(super) const COLOR_TEST_MODE: u32 = PACKED_NEG0 as u32 + 12 * 8 + 5;
const BW_TEST_MODE: u32 = PACKED_BW0 as u32 + 13;
const FULL_W: u32 = 4704;
const FULL_H: u32 = 3136;

const SYM_MDF_OPEN: u32 = 0x0048_AB80;
const SYM_MDF_CLOSE: u32 = 0x0048_ABAA;
const SYM_MDF_READ: u32 = 0x0048_ABD0;
const SYM_STRIDE_DEFAULT: u32 = 0x0049_07CA;
const SYM_GET_JOB_LDC: u32 = 0x004D_D55C;
const SYM_HW_JPEG_RUN: u32 = 0x004D_8496;
const SYM_PREV_BARS: u32 = 0x004D_38AA;
const SYM_MEMSET_RECT: u32 = 0x0053_88E0;
const SYM_GET_IMG_DIM: u32 = 0x004D_4E56;
const SYM_GET_JOB_CM: u32 = 0x004D_D702;
const SYM_GET_JOB_1D: u32 = 0x004D_D72A;
const SCRATCH_SD_LUT: u32 = 0x8010_3500;
const SCRATCH_CROP_MODE: u32 = 0x8010_4544;
pub(super) const SCRATCH_STRENGTH: u32 = 0x8010_4548;
#[cfg(test)]
pub(super) const SCRATCH_QUARTZ_DATE: u32 = 0x8010_454C;
const SCRATCH_SAK_STR: u32 = 0x8010_47F4;
const SCRATCH_LUT1D_BUF: u32 = 0x8011_0000;
const SCRATCH_TONER_BUF: u32 = 0x6A01_0000;
const SCRATCH_SAK_VERTS_SRAM: u32 = 0x6A01_9D00;
const SCRATCH_SAK_VERTS_LEN: usize = 6888;
const SCRATCH_SAK_CACHE_SRAM: u32 = 0x6A01_B800;
const SCRATCH_SAK_CACHE_LEN: usize = 4096;
const CPU_SRAM_T01_BASE: u32 = 0x0000_8F3C;
const CPU_SRAM_T01_LEN: usize = 0x7B0;

// emulated capture job: stage[4] frame (job id @ +8, size_mode @ -52, {Y, Cb, Cr} @ -168), stack, ctx for direct engine runs
const EMU_FP: u32 = 0x8008_0200;
const EMU_SP: u32 = 0x8008_0100;
const EMU_CTX: u32 = 0x8008_5000;
const IMG_VA: [u32; 3] = [0x8200_0000, 0x8300_0000, 0x8380_0000];
pub(super) const SCRATCH_LEN: usize = 0x13A00;
// PREVIEW_Y, THUMB_Y/CB/CR & RAW buffers that must stay untouched
const GUARDS: [(u32, usize, u8); 3] = [(0x80FB_0580, 0x1000, 0x5A), (0x8104_6580, 0x5010, 0x6B), (0x8104_B590, 0x4000, 0xA5)];
const EMU_STEPS: u64 = 200_000_000;

/// 4:2:2 planar YCbCr (luma stride `w`, chroma stride `w / 2`)
#[derive(Clone, PartialEq)]
pub(super) struct Ycc {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) p: [Vec<u8>; 3],
}

impl Ycc {
    /// smooth ramps, hard-edged blocks, clipped highlights & a noisy right quarter
    pub(super) fn synth(w: u32, h: u32) -> Self {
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

pub(super) struct EngineCall {
    pub(super) ctx: [u32; 24],
    pub(super) scratch: Vec<u8>,
    pub(super) cpu_sram_t01: Vec<u8>,
    pub(super) toner_sram: Vec<u8>,
    pub(super) sak_cache_sram: Vec<u8>,
    pub(super) sak_verts_sram: Vec<u8>,
}

pub(super) struct PostCall {
    pub(super) va: u32,
    pub(super) arg_r5: u32,
    pub(super) ctx: [u32; 24],
    pub(super) scratch: Vec<u8>,
    pub(super) cpu_sram_t01: Vec<u8>,
}

pub(super) struct Shot {
    pub(super) out: Option<Ycc>,
    pub(super) call: Option<EngineCall>,
    pub(super) post: Option<PostCall>,
    pub(super) steps: u64,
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

/// runs the 0x4D7222 hook as the stock stage[4] caller does; `sd` serves `D:\LUTn.BIN`, `engine = false` skips the ycc pass
pub(super) fn run_driver(s2: &[u8], cm: u32, p1d: u32, img: &Ycc, sd: Option<&[u8]>, engine: bool) -> Result<Shot, String> {
    run_driver_with_options(s2, cm, p1d, img, sd, engine, None, 0)
}

pub(super) fn run_driver_with_scratch(s2: &[u8], cm: u32, p1d: u32, img: &Ycc, sd: Option<&[u8]>, engine: bool, scratch: Option<&[u8]>) -> Result<Shot, String> {
    run_driver_with_options(s2, cm, p1d, img, sd, engine, scratch, 0)
}

struct ShotTrace {
    ldc_arg: Option<u32>,
    call: Option<Result<EngineCall, String>>,
    post: Option<PostCall>,
}

#[expect(clippy::too_many_arguments, reason = "test driver helper configuring full M5 job context")]
fn run_driver_with_options(
    s2: &[u8],
    cm: u32,
    p1d: u32,
    img: &Ycc,
    sd: Option<&[u8]>,
    engine: bool,
    scratch: Option<&[u8]>,
    is_wide: u32,
) -> Result<Shot, String> {
    use std::{cell::RefCell, rc::Rc};
    let (mut e, planes, si) = emu_job(s2, img);
    if let Some(bytes) = scratch {
        e.sdram[si].data.copy_from_slice(bytes);
    }
    for (i, va) in IMG_VA.into_iter().enumerate() {
        e.w32(EMU_FP - 168 + 4 * i as u32, va);
    }
    e.w32(EMU_FP + 8, 3);
    e.w32(EMU_FP - 52, 1);
    e.r[4] = 3;
    let saved = [0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    e.r[8..12].copy_from_slice(&saved);
    let (w, h) = (img.w, img.h);
    let trace = Rc::new(RefCell::new(ShotTrace { ldc_arg: None, call: None, post: None }));
    {
        let tr = Rc::clone(&trace);
        e.set_handler(SYM_GET_JOB_LDC, move |em| {
            tr.borrow_mut().ldc_arg = Some(em.r[4]);
            em.r[4] = is_wide;
            em.rp
        });
    }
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
    {
        let tr = Rc::clone(&trace);
        e.set_handler(VA_YCC_SUB, move |em| {
            let (ret, sp) = (em.rp, em.r[15]);
            let ctx = std::array::from_fn(|i| em.r32(em.r[4] + i as u32 * 4));
            let scratch = em.sdram[si].data.clone();
            let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
            let cpu_sram_t01 = em.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].to_vec();
            let toner_off = (SCRATCH_TONER_BUF - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
            let toner_sram = em.work_sram[toner_off..toner_off + 512].to_vec();
            let sc_off = (SCRATCH_SAK_CACHE_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
            let sak_cache_sram = em.work_sram[sc_off..sc_off + SCRATCH_SAK_CACHE_LEN].to_vec();
            let sv_off = (SCRATCH_SAK_VERTS_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
            let sak_verts_sram = em.work_sram[sv_off..sv_off + SCRATCH_SAK_VERTS_LEN].to_vec();
            let result = if engine { em.run(VA_YCC_SUB, EMU_STEPS) } else { Ok(0) };
            tr.borrow_mut().call = Some(result.and_then(|_| {
                if em.r[15] != sp {
                    return Err("ycc engine stack imbalance".into());
                }
                Ok(EngineCall { ctx, scratch, cpu_sram_t01, toner_sram, sak_cache_sram, sak_verts_sram })
            }));
            ret
        });
    }
    if !engine {
        for post_va in [VA_NEG_INV_SUB, VA_STR_SEPIA_SCALE] {
            let tr = Rc::clone(&trace);
            e.set_handler(post_va, move |em| {
                let ctx = std::array::from_fn(|i| em.r32(em.r[4] + i as u32 * 4));
                let scratch = em.sdram[si].data.clone();
                let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
                let cpu_sram_t01 = em.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].to_vec();
                tr.borrow_mut().post = Some(PostCall { va: post_va, arg_r5: em.r[5], ctx, scratch, cpu_sram_t01 });
                em.rp
            });
        }
    }
    let steps = e.run(VA_SPATIAL_DRV, EMU_STEPS)?;
    let (ldc_arg, call, post) = {
        let mut tr = trace.borrow_mut();
        (tr.ldc_arg, tr.call.take(), tr.post.take())
    };
    if ldc_arg != Some(3)
        || e.r[4] != is_wide
        || e.r[14] != EMU_FP
        || e.r[15] != EMU_SP
        || e.r[8..12] != saved
    {
        return Err(format!(
            "cm={} p1d={:#x}: 0x4D7222 ABI mismatch (ldc={:?} r4={} fp={:#x} sp={:#x} r8..11={:#x?})",
            cm, p1d, ldc_arg, e.r[4], e.r[14], e.r[15], &e.r[8..12]
        ));
    }
    let exp_crop = (p1d >> 8) & 7;
    if e.r32(SCRATCH_CROP_MODE) != exp_crop {
        return Err(format!("cm={} p1d={:#x}: SCRATCH_CROP_MODE={} != {}", cm, p1d, e.r32(SCRATCH_CROP_MODE), exp_crop));
    }
    let call = call.transpose()?;
    let out = if engine {
        Some(emu_out(&e, planes, img)?)
    } else {
        emu_check_guards(&e)?;
        None
    };
    Ok(Shot { out, call, post, steps })
}

/// runs a captured full-frame post-pass (`VA_NEG_INV_SUB` or `VA_STR_SEPIA_SCALE`) on `img`
pub(super) fn run_post(s2: &[u8], post: &PostCall, img: &Ycc) -> Result<(Ycc, u64, [u64; 3]), String> {
    let (mut e, planes, si) = emu_job(s2, img);
    e.sdram[si].data.copy_from_slice(&post.scratch);
    let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
    e.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].copy_from_slice(&post.cpu_sram_t01);
    let planes_and_dims = [IMG_VA[0], IMG_VA[1], IMG_VA[2], img.w, img.h, img.w, img.w / 2];
    for (i, v) in planes_and_dims.into_iter().chain(post.ctx[7..].iter().copied()).enumerate() {
        e.w32(EMU_CTX + 4 * i as u32, v);
    }
    e.r[4] = EMU_CTX;
    e.r[5] = post.arg_r5;
    let steps = e.run(post.va, EMU_STEPS)?;
    if e.r[15] != EMU_SP {
        return Err(format!("post-pass {:#08x} stack imbalance", post.va));
    }
    Ok((emu_out(&e, planes, img)?, steps, e.mem))
}

/// runs the ycc engine on `img` with a captured driver ctx & scratch (planes, dims & strides rebound to `img`);
/// `prof` receives per-halfword hits over `VA_YCC_SUB..VA_SPATIAL_DRV`
pub(super) fn run_engine(s2: &[u8], call: &EngineCall, img: &Ycc, prof: Option<&mut Vec<u64>>) -> Result<(Ycc, u64, [u64; 3]), String> {
    run_engine_range(s2, call, img, prof.map(|p| (VA_YCC_SUB, VA_YCC_END, p)))
}

pub(super) fn run_engine_range(
    s2: &[u8],
    call: &EngineCall,
    img: &Ycc,
    prof: Option<(u32, u32, &mut Vec<u64>)>,
) -> Result<(Ycc, u64, [u64; 3]), String> {
    let (mut e, planes, si) = emu_job(s2, img);
    let prof_out = prof.map(|(lo, hi, out)| {
        e.prof = Some((lo, vec![0; ((hi - lo) / 2) as usize]));
        out
    });
    e.sdram[si].data.copy_from_slice(&call.scratch);
    let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
    e.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].copy_from_slice(&call.cpu_sram_t01);
    let toner_off = (SCRATCH_TONER_BUF - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[toner_off..toner_off + 512].copy_from_slice(&call.toner_sram);
    let sc_off = (SCRATCH_SAK_CACHE_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[sc_off..sc_off + SCRATCH_SAK_CACHE_LEN].copy_from_slice(&call.sak_cache_sram);
    let sv_off = (SCRATCH_SAK_VERTS_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[sv_off..sv_off + SCRATCH_SAK_VERTS_LEN].copy_from_slice(&call.sak_verts_sram);
    let planes_and_dims = [IMG_VA[0], IMG_VA[1], IMG_VA[2], img.w, img.h, img.w, img.w / 2];
    for (i, v) in planes_and_dims.into_iter().chain(call.ctx[7..].iter().copied()).enumerate() {
        e.w32(EMU_CTX + 4 * i as u32, v);
    }
    e.r[4] = EMU_CTX;
    let steps = e.run(VA_YCC_SUB, EMU_STEPS)?;
    if e.r[15] != EMU_SP {
        return Err(format!("ycc engine stack imbalance (fx={})", call.ctx[7]));
    }
    if let (Some(p), Some((_, hits))) = (prof_out, e.prof.take()) {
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
    let hook_off = va_off(0x004D_7222);
    let mut exp_hook = [0x9F, 0x8C, 0, 0, 0, 0];
    exp_hook[2..6].copy_from_slice(&VA_SPATIAL_DRV.to_be_bytes());
    if s2[hook_off..hook_off + 6] != exp_hook {
        return Err(format!("0x4D7222 spatial hook mismatch: {:02X?}", &s2[hook_off..hook_off + 6]));
    }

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
        let got_c = std::rc::Rc::clone(&got);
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
            let gc = std::rc::Rc::clone(&got);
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
            let t1 = std::rc::Rc::clone(&tag);
            let t1c = std::rc::Rc::clone(&tag);
            let t2 = std::rc::Rc::clone(&tag);
            e.set_handler(0x0053_BEF0, move |em| { t1.set(1); em.rp });
            e.set_handler(0x0053_C178, move |em| { t1c.set(2); em.rp });
            e.set_handler(0x004B_1F20, move |em| { t2.set(em.r16(em.r[4]) as u32); em.rp });
            e.run(VA_MATRIX_HOOK, 10_000)?;
            let exp = if (4..=8).contains(&cm) {
                2
            } else if cm <= 3 || (191..=198).contains(&cm) {
                1
            } else {
                0x0200
            };
            if e.r[15] != 0x8008_0100 || tag.get() != exp {
                return Err(format!("matrix mode {} failed (got {:#x}, expected {:#x})", cm, tag.get(), exp));
            }

            let mut e = Emulator::new(s2, DELTA);
            e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e.r[15] = 0x8008_0100;
            e.w32(0x8000_1B88, cs_val);
            e.r[5] = cm;
            let hit_stock = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let hs = std::rc::Rc::clone(&hit_stock);
            e.set_handler(0x0049_50E0, move |em| { hs.set(em.r[5] + 1); em.rp });
            e.run(VA_LUTSEL_HOOK, 200_000)?;
            if cm <= 8 || cm == u32::from(PACKED_BTOP) {
                let want_r5 = if cm == u32::from(PACKED_BTOP) { 2 } else { cm };
                if hit_stock.get() != want_r5 + 1 {
                    return Err(format!("lutsel mode {cm} expected stock r5={want_r5}, got {}", hit_stock.get().saturating_sub(1)));
                }
            } else {
                let packed_va = if cm >= u32::from(PACKED_FP0) {
                    (if cs_val == 2 { VA_FP_LUTS_ARGB } else { VA_FP_LUTS_SRGB })
                        + (cm - u32::from(PACKED_FP0)) * LUT1D_PACKED_STRIDE as u32
                } else if cm >= u32::from(PACKED_NEG_FLAT0) {
                    (if cs_val == 2 { VA_NEG_LUTS_ARGB } else { VA_NEG_LUTS_SRGB })
                        + (cm - u32::from(PACKED_NEG_FLAT0)) * LUT1D_PACKED_STRIDE as u32
                } else {
                    (if cs_val == 2 { VA_LUTS_ARGB } else { VA_LUTS_SRGB })
                        + (cm - 9) * LUT1D_PACKED_STRIDE as u32
                };
                if e.r[15] != 0x8008_0100 || e.r[4] != SCRATCH_LUT1D_BUF {
                    return Err(format!("lutsel({}, cs={}): r4={:#x} sp={:#x}", cm, cs_val, e.r[4], e.r[15]));
                }
                let exp = unpack_lut1d_512(&s2[va_off(packed_va)..va_off(packed_va) + LUT1D_PACKED_STRIDE]);
                for (i, &ev) in exp.iter().enumerate() {
                    let gv = e.r8(SCRATCH_LUT1D_BUF + i as u32);
                    if gv != ev {
                        return Err(format!("lutsel({cm}, cs={cs_val})[{i}]: {gv} != {ev}"));
                    }
                }
            }

            for no_paper in [0u32, 0x80u32] {
                let mut e = Emulator::new(s2, DELTA);
                e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
                e.r[14] = 0x8008_0200;
                e.r[15] = 0x8008_0180;
                e.r[5] = 0x0054_CC94; // stock 4096 B 1D LUT in ROM
                e.w32(0x8008_0200 + 16, 1);
                e.w32(0x8000_1B88, cs_val);
                let sentinel: [u8; 18] = core::array::from_fn(|i| (0x11 + i) as u8);
                for (i, &b) in sentinel.iter().enumerate() {
                    e.w8(0x8001_2E46 + i as u32, b);
                }
                let mcas_src = std::rc::Rc::new(std::cell::Cell::new(0u32));
                let shadow_ok = std::rc::Rc::new(std::cell::Cell::new(false));
                let ms = std::rc::Rc::clone(&mcas_src);
                let so = std::rc::Rc::clone(&shadow_ok);
                e.set_handler(0x004B_2BC6, |em| em.rp);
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
                e.run(VA_MCAS_HOOK, 250_000)?;
                let exp_m = if (u32::from(PACKED_FP0)..=u32::from(PACKED_FP0) + 3).contains(&cm) {
                    (if cs_val == 2 { VA_FP_MCAS_ARGB } else { VA_FP_MCAS_SRGB })
                        + (cm - u32::from(PACKED_FP0)) * MCAS_STRIDE
                } else if cm <= 8 || cm >= 151 || no_paper != 0 {
                    VA_MCAS_IDENT
                } else {
                    (if cs_val == 2 { VA_MCAS_ARGB } else { VA_MCAS_SRGB }) + (cm - u32::from(FILM_MODE0)) * MCAS_STRIDE
                };
                if e.r[15] != 0x8008_0180 || !shadow_ok.get() || mcas_src.get() != exp_m {
                    return Err(format!("MCAS mode {cm} cs={cs_val} no_paper={no_paper:#x} failed"));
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
        (3, 0, 0, 1, 6, 0, 1, 1),
    ] {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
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
            return Err(format!("IPC unpack failed for cm={cm_v} p1d={p1d:#x} crop={crop_v} gl={gl_v} hl={hl_v}"));
        }

        // cmd[6]==0 keeps stock slot[+0x14C] cs while still carrying crop_mode + fx levels
        let mut e0 = Emulator::new(s2, DELTA);
        e0.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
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
            return Err(format!("IPC unpack cmd[6]==0 failed for cs={cs_v} crop={crop_v} gl={gl_v} hl={hl_v}"));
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
                return Err(format!("EXIF CS/dim hook failed for {orig_w}x{orig_h} crop={crop_v}"));
            }
        }
    }

    // hw jpeg jcfg crop hook across all 4 sizes x modes 0..=7 (0 & 7 passthrough) + unknown size passthrough
    for &(orig_w, orig_h) in CROP_SIZES.iter().chain(&[(4704u16, 1488u16)]) {
        let is_known = CROP_SIZES.contains(&(orig_w, orig_h));
        for crop_v in 0..=7u32 {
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
            let hc = std::rc::Rc::clone(&hit);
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
                return Err(format!("crop_enc hook failed for {orig_w}x{orig_h} crop={crop_v}"));
            }
            if is_known && (cx % 32 != 0 || exp_w % 32 != 0 || exp_h % 16 != 0) {
                return Err(format!("crop_enc alignment violation for {orig_w}x{orig_h} crop={crop_v}"));
            }
        }
    }

    // 640x480 preview matte hook across crop_mode 0..=7 (0 & 7 passthrough)
    for crop_v in 0..=7u32 {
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
        let sh = std::rc::Rc::clone(&stock_hit);
        e.set_handler(SYM_PREV_BARS, move |em| {
            sh.set(em.r[4] == planes_va && em.r[5] == 0);
            em.rp
        });
        e.set_handler(SYM_GET_JOB_1D, move |em| {
            em.r[4] = 1 | (crop_v << 8);
            em.rp
        });
        let rects = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u32, u32, u32, u32, u32)>::new()));
        let rc = std::rc::Rc::clone(&rects);
        e.set_handler(SYM_MEMSET_RECT, move |em| {
            rc.borrow_mut().push((em.r[4], em.r[5], em.r[6], em.r[7], em.r32(em.r[15])));
            em.rp
        });
        e.run(VA_CROP_PREV_HOOK, 2000)?;
        let got = rects.borrow();
        let exp_count = if (1..=6).contains(&crop_v) { 6 } else { 0 };
        if !stock_hit.get() || e.r[15] != 0x8008_0400 || got.len() != exp_count {
            return Err(format!("crop_prev hook failed for crop={} (rects={})", crop_v, got.len()));
        }
        if (1..=6).contains(&crop_v) {
            let (rw, rh, off) = match crop_v {
                1 => (640, 106, 374 * 640),
                2 => (640, 64, 416 * 640),
                3 => (114, 480, 526),
                4 => (76, 480, 564),
                5 => (40, 480, 600),
                6 => (26, 480, 614),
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
            // confirm preview matte bars fully cover unprocessed margins outside VA_CROP_TABLE across all 4 sizes
            for &(orig_w, orig_h) in &[(4704u16, 3136u16), (3264, 2176), (2336, 1568), (1632, 1088)] {
                let [cx, cy, cw, ch] = crop_rect(orig_w, orig_h, crop_v).unwrap();
                if crop_v <= 2 {
                    let max_m = u32::from(cy).max(u32::from(orig_h - cy - ch));
                    let need_h = 28 + (424 * max_m).div_ceil(u32::from(orig_h));
                    if rh < need_h {
                        return Err(format!("crop_prev bar_h={rh} < {need_h} for {orig_w}x{orig_h} crop={crop_v}"));
                    }
                } else {
                    let max_m = u32::from(cx).max(u32::from(orig_w - cx - cw));
                    let need_w = (640 * max_m).div_ceil(u32::from(orig_w));
                    if rw < need_w {
                        return Err(format!("crop_prev bar_w={rw} < {need_w} for {orig_w}x{orig_h} crop={crop_v}"));
                    }
                }
            }
        }
    }

    // 0x4D7222 ABI: is_wide in {0, 1} across fast_stock bypass and do_work (including 0x0E700 wide-mode offset)
    {
        let mini = Ycc::synth(64, 32);
        for is_wide in [0u32, 1u32] {
            let bypass = run_driver_with_options(s2, 3, (2 << 8) | 1, &mini, None, false, None, is_wide)?;
            if bypass.call.is_some() {
                return Err(format!("fast_stock bypass ran ycc engine for is_wide={is_wide}"));
            }
            let work = run_driver_with_options(s2, COLOR_TEST_MODE, (1 << 2) | 1, &mini, None, false, None, is_wide)?;
            let c = work.call.ok_or("0x4D7222 ABI check: expected ycc call")?;
            let (exp_y, exp_cb, exp_cr, exp_ys) = if is_wide == 1 {
                (IMG_VA[0] + 0x0E700, IMG_VA[1] + 0x07380, IMG_VA[2] + 0x07380, mini.w + 32)
            } else {
                (IMG_VA[0], IMG_VA[1], IMG_VA[2], mini.w)
            };
            if c.ctx[0] != exp_y || c.ctx[1] != exp_cb || c.ctx[2] != exp_cr || c.ctx[5] != exp_ys || c.ctx[6] != exp_ys / 2 {
                return Err(format!("0x4D7222 is_wide={is_wide} plane/stride mismatch: {:?}", &c.ctx[..7]));
            }
        }
    }

    // full-width capture (80x53 pyramid grids), then every fx combo over a 4704x8 strip
    let (big, strip) = (Ycc::synth(FULL_W, FULL_H), Ycc::synth(FULL_W, 8));
    let cm_c = COLOR_TEST_MODE;

    // paperless flat scan (bit 7, fx b0=0): bypasses ycc engine and leaves frame positive;
    // raw negative (bit 7, fx b0=1): skips ycc when no grain/halo/fill, runs post-stage inversion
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
            return Err(format!("4704x8 fx={fx} halation did not bloom Cr"));
        }
    }

    // cropped spatial ROI across crop_mode 1..=6 at 4704x3136 (skips discarded bars + isotropic pyramid)
    for crop_v in 1..=6u32 {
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
            return Err(format!("cropped spatial ROI mismatch for crop={crop_v}: {:?}", c.ctx));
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
        let toner = 0u32; // bw toners (151..=190) handled in hardware R/G/B 1D LUTs
        let lut = match cm {
            19..=150 => (if cs == 2 { VA_LUT3D_ARGB } else { VA_LUT3D_SRGB }) + (cm - 19) * LUT3D_STRIDE as u32,
            191..=198 => SCRATCH_SD_LUT + 0x10,
            _ => 0,
        };
        let shots = (0..8u32)
            .map(|fx| run_driver(s2, cm, (fill << 5) | (fx << 2) | cs, &img, (cm >= 191).then_some(&*sd), true))
            .collect::<Result<Vec<_>, _>>()?;
        for (fx, shot) in (0u32..).zip(&shots) {
            let tag = format!("cm={cm} cs={cs} fill={fill} fx={fx}");
            let (lut_on, grain_on, halo_on) = (fx & 1 != 0 && lut != 0, fx & 2 != 0, fx & 4 != 0 && meta[2] != 0);
            let work = lut_on || grain_on || halo_on || fill != 0 || toner != 0;
            match &shot.call {
                Some(c) if work => {
                    let got = (c.ctx[7], c.ctx[8], c.ctx[9], c.ctx[10], grain_on.then_some(c.ctx[12]), c.ctx[19] != 0, c.ctx[20] != 0);
                    let exp = (fx, fill, if lut_on { lut } else { 0 }, toner, grain_on.then_some(meta[0] as u32), halo_on, fill != 0);
                    if got != exp {
                        return Err(format!("{tag}: ctx {got:?} != {exp:?}"));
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

    // adjustable grain/halation levels (Auto/Low/Med/High) + grain_amp==0 fast bypass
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
    // SD-LUT grain_amp=0 + Auto skips ycc; with fill=1 clears ctx.fx b1; Low overrides to fx_lvls[0]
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

    // color raw negative (199) affine round-trip <= 4 LSB, B&W raw negative (215) silver ramp,
    // halation before inversion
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
    // raw negative + halation blooms highlight before inversion (darker inverted surround)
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

    verify_color_effect_m5(s2, &img, &sd)?;
    verify_iq_hooks(s2)?;
    verify_spatial_gain_vignette(s2)?;
    verify_afn_tables_and_disabled(s2)?;

    println!(
        "  [VERIFY M5Slave] {} modes x 2 CS, signed CCMatrix, IPC/EXIF, AFN tables/disabled, 4704x3136 pyramid ({} insns), 4704x8 fx 0..7 (fx=7 fill=1: {} insns, {} SDRAM/pair), {} fx x fill x CS stage runs, fx levels + raw neg + color effect (-5..+5) + zero-collision 0x80100000: PASS",
        PACKED_MAX, pyr_steps, full_fx.0, full_fx.1, runs
    );
    Ok(())
}


fn verify_afn_tables_and_disabled(s2: &[u8]) -> Result<(), String> {
    if &s2[va_off(VA_AFN_PROFILE)..va_off(VA_AFN_PROFILE) + 4] != b"AFN2" {
        return Err("AFN ROM profile magic mismatch (expected AFN2)".into());
    }
    let profile: Vec<u32> = (0..4)
        .map(|i| u32::from_be_bytes(s2[va_off(VA_AFN_PROFILE + 4 + i * 4)..][..4].try_into().unwrap()))
        .collect();
    if !CameraModel::ALL.iter().any(|&model| afn_profile(model).as_slice() == profile) {
        return Err("AFN ROM profile does not match DP1M/DP2M/DP3M".into());
    }
    let rot_lut = build_afn_rot_lut();
    for (q, &(cq, sq)) in rot_lut.iter().enumerate() {
        let off = va_off(VA_AFN_ROT_LUT + (q as u32) * 8);
        let gc = i32::from_be_bytes(s2[off..off + 4].try_into().unwrap());
        let gs = i32::from_be_bytes(s2[off + 4..off + 8].try_into().unwrap());
        if gc != cq || gs != sq {
            return Err(format!("AFN rot LUT[{q}]: ({gc},{gs}) != ({cq},{sq})"));
        }
    }
    for (i, expected) in AFN_SIZES.iter().enumerate() {
        let record = afn_size_record(i);
        for (j, value) in record.iter().enumerate() {
            let got = u32::from_be_bytes(s2[va_off(VA_AFN_SIZES + (i * 48 + j * 4) as u32)..][..4].try_into().unwrap());
            if got != *value {
                return Err(format!("AFN size record {i}/{j}: {got:#x} != {value:#x}"));
            }
        }
        if record[8] * 3 * 64 + 0x40 > 0x60000 {
            return Err(format!("AFN descriptor cache overflow for {}x{}", expected.0, expected.1));
        }
    }

    let mut e = Emulator::new(s2, DELTA);
    e.map_sdram(0x8008_0000, 0x1000);
    e.map_sdram(0x8012_0000, 0x60000);
    let fp = 0x8008_0800;
    let src = [0x8200_0000, 0x8300_0000, 0x8380_0000];
    e.r[14] = fp;
    e.r[15] = 0x8008_0400;
    e.r[8..12].copy_from_slice(&[0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B]);
    e.w32(fp + 8, 3);
    e.w32(fp - 52, 5);
    for (i, &va) in src.iter().enumerate() {
        e.w32(fp - 168 + 4 * i as u32, va);
    }
    e.w16(0x5000_000A, 0xF35F);
    e.set_handler(SYM_GET_JOB_1D, |em| {
        em.r[4] = 0;
        em.rp
    });
    e.run(VA_AFN_HOOK, 1000)?;
    if e.afn_stats() != (0, 0)
        || e.r16(0x5000_000A) != 0xF35F
        || (0..3).any(|i| e.r32(fp - 168 + 4 * i as u32) != src[i])
        || e.r[8..12] != [0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B]
    {
        return Err("AFN disabled path touched MMIO, clock, plane pointers, or callee-saved registers".into());
    }
    Ok(())
}

fn verify_color_effect_m5(s2: &[u8], img: &Ycc, sd: &[u8]) -> Result<(), String> {
    type DispatchRes = (u8, [u32; 3], Option<[i32; 9]>);
    use std::{cell::{Cell, RefCell}, rc::Rc};

    // ipc_unpack + str_cs_set round-trip for strength 0..=15 x bool_bit 0..=1 x cs 1..=2
    for s in 0u32..=15 {
        let exp_s = if s <= 10 { s } else { 0 };
        for b_bit in 0u32..=1 {
            for cs_val in [1u32, 2u32] {
                let mut e = Emulator::new(s2, DELTA);
                e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
                let cmd = 0x8008_1000u32;
                let job = 0x8008_1200u32;
                let slot = 0x8008_2000u32;
                e.r[5] = slot;
                e.r[14] = 0x8008_0200;
                e.r[15] = 0x8008_0100;
                e.w32(0x8008_0200 + 8, cmd);
                e.w32(0x8008_0200 - 16, job);
                e.w8(cmd + 5, 23);
                e.w8(cmd + 6, cs_val as u8);
                e.w8(cmd + 0x0C, 0x05); // crop_mode=2, adobe=1
                e.w8(cmd + 0x23, ((s << 4) | b_bit) as u8);
                e.w8(job + 0x15, ((s << 4) | b_bit) as u8);
                let committed = Rc::new(Cell::new(0u32));
                let cc = Rc::clone(&committed);
                e.set_handler(0x004D_CC48, move |em| {
                    cc.set(1);
                    em.rp
                });
                e.run(VA_IPC_UNPK_HOOK, 500)?;
                let masked_b = e.r8(job + 0x15) as u32;
                let packed_slot = e.r32(slot + 0x14C);
                if committed.get() != 1 || masked_b != b_bit || ((packed_slot >> 15) & 0xF) != exp_s {
                    return Err(format!(
                        "ipc_unpack strength s={s} b={b_bit}: job[+0x15]={masked_b} slot={packed_slot:#x}"
                    ));
                }
                // also pass un-clamped raw s in bits [18:15] into str_cs_set to verify its defensive clamp
                let mut e2 = Emulator::new(s2, DELTA);
                e2.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
                e2.r[4] = (packed_slot & !(0xF << 15)) | (s << 15);
                let got_cs = Rc::new(Cell::new(0u32));
                let gc = Rc::clone(&got_cs);
                e2.set_handler(0x0049_7674, move |em| {
                    gc.set(em.r[4]);
                    em.rp
                });
                e2.run(VA_CS_SET_HOOK, 500)?;
                let got_str = e2.r32(SCRATCH_STRENGTH);
                if got_cs.get() != cs_val || got_str != exp_s {
                    return Err(format!(
                        "str_cs_set s={s} cs={cs_val}: got cs={} str={} (exp {cs_val}/{exp_s})",
                        got_cs.get(), got_str
                    ));
                }
            }
        }
    }

    // reference helpers matching strength.fr80
    let ref_blend_cmcm = |src: &[i16; 9], s: usize, bw_silver: bool| -> [i16; 9] {
        let a = EFFECT_ALPHA_Q8[s] as i32;
        if bw_silver {
            let w0 = (306 + ((a * (src[0] as i32 - 306) + 128) >> 8)).clamp(0, 1024);
            let w2 = (117 + ((a * (src[2] as i32 - 117) + 128) >> 8)).clamp(0, 1024 - w0);
            let w1 = 1024 - w0 - w2;
            [w0 as i16, w1 as i16, w2 as i16, w0 as i16, w1 as i16, w2 as i16, w0 as i16, w1 as i16, w2 as i16]
        } else {
            let g = cmcm_gain_q10(src);
            let mut d = [0i16; 9];
            for i in 0..3 {
                let sum = src[i * 3] as i32 + src[i * 3 + 1] as i32 + src[i * 3 + 2] as i32;
                for j in 0..3 {
                    let id = if i == j { g } else { 0 };
                    d[i * 3 + j] = (id + ((a * (src[i * 3 + j] as i32 - id) + 128) >> 8)).clamp(-4095, 4095) as i16;
                }
                if sum == g {
                    let mut diag = g;
                    for j in 0..3 {
                        if j != i {
                            diag -= d[i * 3 + j] as i32;
                        }
                    }
                    d[i * 3 + i] = diag.clamp(-4095, 4095) as i16;
                }
            }
            d
        }
    };
    let cc_real: [i16; 9] = [320, -154, -38, -64, 243, -51, -26, -102, 256];
    let leftmul_cc = |cmcm: &[i16; 9]| -> [i32; 9] {
        let mut out = [0i32; 9];
        for i in 0..3 {
            for j in 0..3 {
                let s = (cmcm[i * 3] as i32 * cc_real[j] as i32
                    + cmcm[i * 3 + 1] as i32 * cc_real[3 + j] as i32
                    + cmcm[i * 3 + 2] as i32 * cc_real[6 + j] as i32
                    + 512)
                    >> 10;
                out[i * 3 + j] = s.clamp(-2047, 2047);
            }
        }
        out
    };
    let rightmul_cc = |cmcm: &[i16; 9]| -> [i32; 9] {
        let mut out = [0i32; 9];
        for i in 0..3 {
            for j in 0..3 {
                let s = (cc_real[i * 3] as i32 * cmcm[j] as i32
                    + cc_real[i * 3 + 1] as i32 * cmcm[3 + j] as i32
                    + cc_real[i * 3 + 2] as i32 * cmcm[6 + j] as i32
                    + 512)
                    >> 10;
                out[i * 3 + j] = s.clamp(-2047, 2047);
            }
        }
        out
    };
    let run_matrix = |cm: u32, strength: u32| -> Result<(u8, Option<[i32; 9]>), String> {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0100;
        e.w32(0x8008_0200 + 12, cm);
        e.w32(SCRATCH_STRENGTH, strength);
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let got: Rc<RefCell<Option<[i32; 9]>>> = Rc::new(RefCell::new(None));
        let hit_stock = Rc::new(Cell::new(0u8)); // 1 = 0x53BEF0, 2 = 0x53C178
        let (gc, hs, hsc) = (Rc::clone(&got), Rc::clone(&hit_stock), Rc::clone(&hit_stock));
        e.set_handler(0x0053_BEF0, move |em| {
            hs.set(1);
            em.rp
        });
        e.set_handler(0x0053_C178, move |em| {
            hsc.set(2);
            em.rp
        });
        e.set_handler(0x004B_1F20, move |em| {
            let mut row = [0i32; 9];
            for (k, dst) in row.iter_mut().enumerate() {
                let raw = em.r16(em.r[4] + 2 + (k as u32) * 2) as i32;
                *dst = if raw & 0x800 != 0 { raw - 4096 } else { raw };
            }
            *gc.borrow_mut() = Some(row);
            em.rp
        });
        e.run(VA_MATRIX_HOOK, 20_000)?;
        if e.r[15] != 0x8008_0100 {
            return Err(format!("hook_matrix SP unbalanced for cm={cm} str={strength}"));
        }
        let res = *got.borrow();
        if hit_stock.get() != 0 && res.is_some() {
            return Err(format!("hook_matrix hit both stock and commit for cm={cm} str={strength}"));
        }
        Ok((hit_stock.get(), res))
    };

    // stock 1..3 delegate to 0x53BEF0 at all strengths; stock 4..8 delegate to 0x53C178 at str=0 and blend STOCK_CMCM_Q10 at str!=0
    for cm in 1u32..=3 {
        for s in [0u32, 5, 10] {
            let (stock_hit, committed) = run_matrix(cm, s)?;
            if stock_hit != 1 || committed.is_some() {
                return Err(format!("stock cm={cm} str={s} should delegate to 0x53BEF0 (got hit={stock_hit})"));
            }
        }
    }
    for cm in 4u32..=8 {
        let (stock_hit, committed) = run_matrix(cm, 0)?;
        if stock_hit != 2 || committed.is_some() {
            return Err(format!("stock cm={cm} str=0 should delegate to 0x53C178 (got hit={stock_hit})"));
        }
        for s in [1u32, 5, 6, 10] {
            let exp = rightmul_cc(&ref_blend_cmcm(&STOCK_CMCM_Q10[(cm - 4) as usize], s as usize, false));
            let (stock_hit, committed) = run_matrix(cm, s)?;
            if stock_hit != 0 {
                return Err(format!("stock cm={cm} str={s} unexpectedly hit stock target {stock_hit}"));
            }
            let got = committed.ok_or_else(|| format!("stock cm={cm} str={s} did not commit"))?;
            if got != exp {
                return Err(format!("stock cm={cm} str={s} matrix mismatch: {got:?} != {exp:?}"));
            }
        }
    }

    // caller-level dispatcher check from stock entry 0x4D3748 (proves both 0x4D3770 and 0x4D3782 sites route cleanly)
    let run_dispatcher = |cs: u32, cm: u32, arg2: u32, strength: u32| -> Result<DispatchRes, String> {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[15] = 0x8008_0100;
        e.r[4] = cs;
        e.r[5] = cm;
        e.r[6] = arg2;
        e.w32(SCRATCH_STRENGTH, strength);
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let target = Rc::new(Cell::new(0u8)); // 1 = 0x53BEF0, 2 = 0x53C178, 3 = 0x4B1F20
        let regs = Rc::new(Cell::new([0u32; 3]));
        let got: Rc<RefCell<Option<[i32; 9]>>> = Rc::new(RefCell::new(None));
        let reached_join = Rc::new(Cell::new(false));
        let (t1, r1, t2, r2, t3, g3, rj) = (
            Rc::clone(&target), Rc::clone(&regs), Rc::clone(&target), Rc::clone(&regs), Rc::clone(&target), Rc::clone(&got), Rc::clone(&reached_join),
        );
        e.set_handler(0x0053_BEF0, move |em| {
            t1.set(1);
            r1.set([em.r[4], em.r[5], em.r[6]]);
            em.rp
        });
        e.set_handler(0x0053_C178, move |em| {
            t2.set(2);
            r2.set([em.r[4], em.r[5], em.r[6]]);
            em.rp
        });
        e.set_handler(0x004B_1F20, move |em| {
            t3.set(3);
            let mut row = [0i32; 9];
            for (k, dst) in row.iter_mut().enumerate() {
                let raw = em.r16(em.r[4] + 2 + (k as u32) * 2) as i32;
                *dst = if raw & 0x800 != 0 { raw - 4096 } else { raw };
            }
            *g3.borrow_mut() = Some(row);
            em.rp
        });
        e.set_handler(0x004D_378A, move |em| {
            rj.set(true);
            em.r32(em.r[14] + 4) // saved initial RETURN sentinel from st RP, @-r15 at 0x4D374A
        });
        e.run(0x004D_3748, 20_000)?;
        if !reached_join.get() {
            return Err(format!("0x4D3748 dispatcher never reached 0x4D378A for cm={cm} str={strength}"));
        }
        // stm0 (r4,r5,r6) [-12], st RP [-4], enter #0x18 (st r14 [-4], r14=SP, SP-=20) -> r14=0x800800EC, SP=0x800800D8
        if e.r[14] != 0x8008_00EC || e.r[15] != 0x8008_00D8 {
            return Err(format!("0x4D3748 dispatcher frame/SP corrupt for cm={cm} str={strength}: fp={:#x} sp={:#x}", e.r[14], e.r[15]));
        }
        Ok((target.get(), regs.get(), *got.borrow()))
    };

    for cm in 4u32..=8 {
        let (tgt, regs, committed) = run_dispatcher(1, cm, 0x2A, 0)?;
        if tgt != 2 || regs != [1, cm, 0x2A] || committed.is_some() {
            return Err(format!("0x4D3748 cm={cm} str=0 expected 0x53C178 with (1,{cm},0x2A), got tgt={tgt} regs={regs:?}"));
        }
        for s in 1u32..=10 {
            let exp = rightmul_cc(&ref_blend_cmcm(&STOCK_CMCM_Q10[(cm - 4) as usize], s as usize, false));
            let (tgt, _, committed) = run_dispatcher(1, cm, 0x2A, s)?;
            if tgt != 3 || committed != Some(exp) {
                return Err(format!("0x4D3748 cm={cm} str={s} expected CC@CMCM commit, got tgt={tgt} mat={committed:?}"));
            }
        }
    }
    let (tgt1, regs1, committed1) = run_dispatcher(1, 1, 0x2A, 0)?;
    if tgt1 != 1 || regs1[0] != 1 || regs1[1] != 0x2A || committed1.is_some() {
        return Err(format!("0x4D3748 cm=1 expected 0x53BEF0 with (1,0x2A), got tgt={tgt1} regs={regs1:?}"));
    }
    let (tgt223, _, committed223) = run_dispatcher(1, 223, 0x2A, 0)?;
    if tgt223 != 3 || committed223.is_none() {
        return Err(format!("0x4D3748 cm=223 expected commit via 0x4D3782, got tgt={tgt223}"));
    }

    // optical mono 14..18 blend Q7 weights toward BT.601 [38, 75, 15]
    for cm in 14u32..=18 {
        let off = va_off(VA_MONO_TABLE + (cm - 14) * 20);
        let w0_src = i16::from_be_bytes([s2[off + 2], s2[off + 3]]) as i32;
        let w2_src = i16::from_be_bytes([s2[off + 6], s2[off + 7]]) as i32;
        for s in [5u32, 10] {
            let a = EFFECT_ALPHA_Q8[s as usize] as i32;
            let w0 = (38 + ((a * (w0_src - 38) + 128) >> 8)).clamp(0, 128);
            let w2 = (15 + ((a * (w2_src - 15) + 128) >> 8)).clamp(0, 128 - w0);
            let w1 = 128 - w0 - w2;
            let exp = [w0, w1, w2, w0, w1, w2, w0, w1, w2];
            let got = run_matrix(cm, s)?.1.ok_or_else(|| format!("mono cm={cm} str={s} did not commit"))?;
            if got != exp || got[0] + got[1] + got[2] != 128 {
                return Err(format!("mono cm={cm} str={s} mismatch: {got:?} != {exp:?}"));
            }
        }
    }

    // color film (19, 23), B&W silver (151), flat neg color (199) & B&W (215)
    for &(cm, bw_silver, base_va, idx) in &[
        (19u32, false, VA_CMCM_TABLE, 19 - 9),
        (23u32, false, VA_CMCM_TABLE, 23 - 9),
        (151u32, true, VA_CMCM_TABLE, 151 - 9),
        (u32::from(PACKED_NEG_FLAT0), false, VA_NEG_CMCM_TABLE, 0),
        (u32::from(PACKED_BW_FLAT0), true, VA_NEG_CMCM_TABLE, u32::from(PACKED_BW_FLAT0 - PACKED_NEG_FLAT0)),
        (u32::from(PACKED_FP0), false, VA_FP_CMCM_TABLE, 0),
        (u32::from(PACKED_FP0) + 1, false, VA_FP_CMCM_TABLE, 1),
        (u32::from(PACKED_FP0) + 2, false, VA_FP_CMCM_TABLE, 2),
        (u32::from(PACKED_FP0) + 3, false, VA_FP_CMCM_TABLE, 3),
        (u32::from(PACKED_FP0) + 4, false, VA_FP_CMCM_TABLE, 4),
        (u32::from(PACKED_DUOTONE0), true, VA_FP_CMCM_TABLE, 5),
        (u32::from(PACKED_DUOTONE_END), true, VA_FP_CMCM_TABLE, 12),
    ] {
        let off = va_off(base_va + idx * 32);
        let src: [i16; 9] = core::array::from_fn(|k| i16::from_be_bytes([s2[off + k * 2], s2[off + k * 2 + 1]]));
        for s in [1u32, 5, 6, 10] {
            let bcm = ref_blend_cmcm(&src, s as usize, bw_silver);
            if bw_silver && (bcm[0] != bcm[3] || bcm[1] != bcm[4] || bcm[2] != bcm[5] || bcm[0] + bcm[1] + bcm[2] != 1024) {
                return Err(format!("B&W silver cm={cm} str={s} broke monochrome purity: {bcm:?}"));
            }
            let exp = leftmul_cc(&bcm);
            let got = run_matrix(cm, s)?.1.ok_or_else(|| format!("cm={cm} str={s} did not commit"))?;
            if got != exp {
                return Err(format!("cm={cm} str={s} matrix mismatch: {got:?} != {exp:?}"));
            }
        }
    }

    // hook_lutsel: color film sRGB + AdobeRGB, B&W silver, FP/BF modes (220, 223), flat scan (199, 215) bypass
    for &(cm, cs_val, base_lut_va) in &[
        (23u32, 1u32, 0x0054_CC94u32),
        (23u32, 2u32, VA_ARGB_STD_LUT),
        (151u32, 1u32, 0x0055_2C94u32),
        (151u32, 2u32, VA_ARGB_STD_LUT),
        (u32::from(PACKED_FP0), 1u32, 0x0054_CC94u32),
        (u32::from(PACKED_FP0), 2u32, VA_ARGB_STD_LUT),
        (u32::from(PACKED_DUOTONE0), 1u32, 0x0055_2C94u32),
        (u32::from(PACKED_DUOTONE0), 2u32, VA_ARGB_STD_LUT),
    ] {
        let src_va = if cm >= u32::from(PACKED_FP0) {
            (if cs_val == 2 { VA_FP_LUTS_ARGB } else { VA_FP_LUTS_SRGB })
                + (cm - u32::from(PACKED_FP0)) * LUT1D_PACKED_STRIDE as u32
        } else {
            (if cs_val == 2 { VA_LUTS_ARGB } else { VA_LUTS_SRGB }) + (cm - 9) * LUT1D_PACKED_STRIDE as u32
        };
        let src_lut = unpack_lut1d_512(&s2[va_off(src_va)..va_off(src_va) + LUT1D_PACKED_STRIDE]);
        for s in [5usize, 10] {
            let mut e = Emulator::new(s2, DELTA);
            e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e.r[15] = 0x8008_0100;
            e.w32(0x8000_1B88, cs_val);
            e.w32(SCRATCH_STRENGTH, s as u32);
            e.r[5] = cm;
            e.run(VA_LUTSEL_HOOK, 250_000)?;
            if e.r[4] != SCRATCH_LUT1D_BUF {
                return Err(format!("lutsel(cm={cm}, cs={cs_val}, s={s}): r4={:#x} != {SCRATCH_LUT1D_BUF:#x}", e.r[4]));
            }
            if cm >= u32::from(PACKED_DUOTONE0) && s <= 5 {
                for (i, &ev) in src_lut.iter().enumerate() {
                    let got = e.r8(SCRATCH_LUT1D_BUF + i as u32);
                    if got != ev {
                        return Err(format!("DuoTone lutsel(cm={cm}, s={s}) idx={i}: {got} != {ev}"));
                    }
                }
                continue;
            }
            let inv_g = u16::from_be_bytes([
                s2[va_off(VA_CMCM_INVG_Q10 + cm * 2)],
                s2[va_off(VA_CMCM_INVG_Q10 + cm * 2 + 1)],
            ]) as u32;
            let a = EFFECT_ALPHA_Q8[s] as i32;
            let mut prev = 0i32;
            for i in 0..4096u32 {
                let sv = src_lut[i as usize] as i32;
                let bi = ((i * inv_g + 512) >> 10).min(4095);
                let bv = s2[va_off(base_lut_va + bi)] as i32;
                let exp = (bv + ((a * (sv - bv) + 128) >> 8)).clamp(prev, 255);
                prev = exp;
                let got = e.r8(SCRATCH_LUT1D_BUF + i) as i32;
                if got != exp {
                    return Err(format!("lutsel(cm={cm}, cs={cs_val}, s={s}) idx={i}: got {got} != {exp}"));
                }
            }
        }
    }
    for cm in [u32::from(PACKED_NEG_FLAT0), u32::from(PACKED_BW_FLAT0)] {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[15] = 0x8008_0100;
        e.w32(0x8000_1B88, 1);
        e.w32(SCRATCH_STRENGTH, 10);
        e.r[5] = cm;
        e.run(VA_LUTSEL_HOOK, 250_000)?;
        let src_va = VA_NEG_LUTS_SRGB + (cm - u32::from(PACKED_NEG_FLAT0)) * LUT1D_PACKED_STRIDE as u32;
        let exp = unpack_lut1d_512(&s2[va_off(src_va)..va_off(src_va) + LUT1D_PACKED_STRIDE]);
        if e.r[4] != SCRATCH_LUT1D_BUF {
            return Err(format!("Flat Scan cm={cm} str=10 r4={:#x} != {SCRATCH_LUT1D_BUF:#x}", e.r[4]));
        }
        for (i, &ev) in exp.iter().enumerate() {
            let gv = e.r8(SCRATCH_LUT1D_BUF + i as u32);
            if gv != ev {
                return Err(format!("Flat Scan cm={cm} str=10 must bypass 1D LUT blend at {i}: {gv} != {ev}"));
            }
        }
    }

    // hook_mcas: 12-sector off-diagonal scaling & exact diagonal = 1024 - o0 - o1
    for s in [5usize, 10] {
        let cm = 23u32;
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0180;
        e.w32(0x8008_0200 + 16, 1);
        e.w32(0x8000_1B88, 1);
        e.w32(SCRATCH_STRENGTH, s as u32);
        let captured = Rc::new(RefCell::new(Vec::<u8>::new()));
        let cap_c = Rc::clone(&captured);
        e.set_handler(0x004B_3546, |em| em.rp);
        e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 1; em.rp });
        e.set_handler(0x004A_201C, |em| {
            let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
            for i in 0..n {
                let b = em.r8(src + i);
                em.w8(dst + i, b);
            }
            em.rp
        });
        e.set_handler(0x004B_2088, move |em| {
            let mut buf = vec![0u8; 0x1AE];
            for (i, dst) in buf.iter_mut().enumerate() {
                *dst = em.r8(em.r[5] + i as u32);
            }
            *cap_c.borrow_mut() = buf;
            em.rp
        });
        e.run(VA_MCAS_HOOK, 50_000)?;
        let got_buf = captured.borrow();
        let src_off = va_off(VA_MCAS_SRGB + (cm - u32::from(FILM_MODE0)) * MCAS_STRIDE);
        let a = EFFECT_ALPHA_Q8[s] as i32;
        for sec in 0..12usize {
            let base = 0x46 + sec * 0x1E;
            let rd = |buf: &[u8], o: usize| i16::from_be_bytes([buf[o], buf[o + 1]]) as i32;
            let sc = |v: i32| ((v * a + 128) >> 8).clamp(-1024, 1024);
            let src_s = &s2[src_off + base..src_off + base + 18];
            let got_s = &got_buf[base..base + 18];
            let (r0a, r0b) = (sc(rd(src_s, 2)), sc(rd(src_s, 4)));
            let (r1a, r1b) = (sc(rd(src_s, 6)), sc(rd(src_s, 10)));
            let (r2a, r2b) = (sc(rd(src_s, 12)), sc(rd(src_s, 14)));
            let exp = [1024 - r0a - r0b, r0a, r0b, r1a, 1024 - r1a - r1b, r1b, r2a, r2b, 1024 - r2a - r2b];
            let got: [i32; 9] = core::array::from_fn(|k| rd(got_s, k * 2));
            if got != exp {
                return Err(format!("hook_mcas str={s} sec={sec}: got {got:?} != {exp:?}"));
            }
        }
    }

    // spatial pixel-pipeline tests with SCRATCH_STRENGTH seeded
    let scratch_with_str = |s: u32| -> Vec<u8> {
        let mut buf = vec![0u8; SCRATCH_LEN];
        let off = (SCRATCH_STRENGTH - SCRATCH_BASE) as usize;
        buf[off..off + 4].copy_from_slice(&s.to_be_bytes());
        buf
    };

    // stock sepia (cm=1): str=0 no-op, str=5 (+5) & str=10 (-5) scale Cb/Cr around 128 bit-exact, Y untouched
    let sep0 = run_driver_with_scratch(s2, 1, 1, img, None, true, Some(&scratch_with_str(0)))?;
    if sep0.call.is_some() || sep0.out.as_ref() != Some(img) {
        return Err("Stock Sepia str=0 must be a clean no-op".into());
    }
    for s in [5usize, 10] {
        let sep = run_driver_with_scratch(s2, 1, 1, img, None, true, Some(&scratch_with_str(s as u32)))?;
        let out = sep.out.as_ref().ok_or("Sepia scaled missing output")?;
        if out.p[0] != img.p[0] {
            return Err(format!("Stock Sepia str={s} modified Y plane"));
        }
        let a = EFFECT_ALPHA_Q8[s] as i32;
        for pl in 1..=2 {
            for (i, (&got, &src)) in out.p[pl].iter().zip(&img.p[pl]).enumerate() {
                let exp = (128 + ((a * (src as i32 - 128) + 128) >> 8)).clamp(0, 255) as u8;
                if got != exp {
                    return Err(format!("Stock Sepia str={s} plane {pl}[{i}]: got {got} != {exp} (src={src})"));
                }
            }
        }
    }
    // stock B&W (2) & Standard (3) stay no-op at str=5
    for cm in [2u32, 3u32] {
        let shot = run_driver_with_scratch(s2, cm, 1, img, None, true, Some(&scratch_with_str(5)))?;
        if shot.call.is_some() || shot.out.as_ref() != Some(img) {
            return Err(format!("Stock cm={cm} str=5 must be a clean no-op"));
        }
    }

    // color film 3D LUT (cm=23, fx=1): -5 < 0 < +5 mean delta, SCRATCH_SAK_STR tracks strength
    let mean_diff = |a: &Ycc, b: &Ycc| -> f64 {
        let mut sum = 0u64;
        let mut n = 0u64;
        for pl in 0..3 {
            for (&x, &y) in a.p[pl].iter().zip(&b.p[pl]) {
                sum += (x as i32 - y as i32).unsigned_abs() as u64;
                n += 1;
            }
        }
        sum as f64 / n as f64
    };
    let lut_m5 = run_driver_with_scratch(s2, 23, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(10)))?;
    let lut_0 = run_driver_with_scratch(s2, 23, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(0)))?;
    let lut_p5 = run_driver_with_scratch(s2, 23, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(5)))?;
    let (d_m5, d_0, d_p5) = (
        mean_diff(img, lut_m5.out.as_ref().unwrap()),
        mean_diff(img, lut_0.out.as_ref().unwrap()),
        mean_diff(img, lut_p5.out.as_ref().unwrap()),
    );
    if !(d_m5 < d_0 && d_0 < d_p5) {
        return Err(format!("3D LUT strength not monotonic: d(-5)={d_m5:.3} d(0)={d_0:.3} d(+5)={d_p5:.3}"));
    }
    let sak_str_off = (SCRATCH_SAK_STR - SCRATCH_BASE) as usize;
    let sc_p5 = &lut_p5.call.as_ref().unwrap().scratch;
    let cached_str = u32::from_be_bytes(sc_p5[sak_str_off..sak_str_off + 4].try_into().unwrap());
    if cached_str != 5 {
        return Err(format!("SCRATCH_SAK_STR after +5 run = {cached_str} != 5"));
    }

    // SD custom LUT (cm=191, fx=1): scales with strength
    let sd_m5 = run_driver_with_scratch(s2, 191, (1 << 2) | 1, img, Some(sd), true, Some(&scratch_with_str(10)))?;
    let sd_0 = run_driver_with_scratch(s2, 191, (1 << 2) | 1, img, Some(sd), true, Some(&scratch_with_str(0)))?;
    let sd_p5 = run_driver_with_scratch(s2, 191, (1 << 2) | 1, img, Some(sd), true, Some(&scratch_with_str(5)))?;
    let (sd_dm5, sd_d0, sd_dp5) = (
        mean_diff(img, sd_m5.out.as_ref().unwrap()),
        mean_diff(img, sd_0.out.as_ref().unwrap()),
        mean_diff(img, sd_p5.out.as_ref().unwrap()),
    );
    if !(sd_dm5 < sd_d0 && sd_d0 < sd_dp5) {
        return Err(format!("SD LUT strength not monotonic: d(-5)={sd_dm5:.3} d(0)={sd_d0:.3} d(+5)={sd_dp5:.3}"));
    }

    // bw silver toners (151..=190): spatial fast_stock bypass + inverse-BT.601 per-channel R/G/B 1D LUTs
    let bw_cm = 158u32;
    for s in [0usize, 10, 5] {
        let shot = run_driver_with_scratch(s2, bw_cm, 1, img, None, true, Some(&scratch_with_str(s as u32)))?;
        if shot.call.is_some() || shot.out.as_ref() != Some(img) {
            return Err(format!("B&W toner cm={bw_cm} str={s} must hit 0.00 s spatial fast_stock bypass"));
        }
    }
    let verify_hw_toner = |cm: u32, s: usize, rom_va: u32| -> Result<(), String> {
        const SCRATCH_IQ_ACTIVE: u32 = 0x8010_4800;
        const SCRATCH_RGB_LUT_R: u32 = 0x8010_5000;
        const SCRATCH_RGB_LUT_G: u32 = 0x8010_6000;
        const SCRATCH_RGB_LUT_B: u32 = 0x8010_7000;
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0180;
        e.w32(0x8008_0200 + 16, 1);
        e.w32(SCRATCH_STRENGTH, s as u32);
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000);
        let lut_va = 0x8008_2000u32;
        for i in 0..4096u32 { e.w8(lut_va + i, (i >> 4) as u8); }
        e.r[4] = 0; e.r[5] = lut_va; e.r[6] = 0x1000;
        let gmactl = Rc::new(Cell::new(99u32));
        let loads = Rc::new(RefCell::new(Vec::<(u32, u32, u32)>::new()));
        let g_c = Rc::clone(&gmactl);
        e.set_handler(0x004B_2BC6, move |em| { g_c.set(em.r[4]); em.rp });
        let ld_c = Rc::clone(&loads);
        e.set_handler(0x004B_3546, move |em| { ld_c.borrow_mut().push((em.r[4], em.r[5], em.r[6])); em.rp });
        e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 1; em.rp });
        e.set_handler(0x004A_201C, |em| {
            let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
            for i in 0..n { let b = em.r8(src + i); em.w8(dst + i, b); }
            em.rp
        });
        e.set_handler(0x004B_2088, |em| em.rp);
        e.run(VA_MCAS_HOOK, 600_000)?;
        if gmactl.get() != 0 {
            return Err(format!("HW toner cm={cm} str={s}: GMACTL={} != 0", gmactl.get()));
        }
        let exp_loads = vec![
            (1, SCRATCH_RGB_LUT_R, 0x0800),
            (2, SCRATCH_RGB_LUT_G, 0x0800),
            (3, SCRATCH_RGB_LUT_B, 0x0800),
            (0, SCRATCH_RGB_LUT_G, 0x0800),
        ];
        if *loads.borrow() != exp_loads {
            return Err(format!("HW toner cm={cm} str={s}: loads {:?} != {:?}", *loads.borrow(), exp_loads));
        }
        let rom_off = va_off(rom_va);
        let a = EFFECT_ALPHA_Q8[s] as i32;
        for y in 0..256usize {
            let dcb_raw = s2[rom_off + 2 * y] as i8 as i32;
            let dcr_raw = s2[rom_off + 2 * y + 1] as i8 as i32;
            let dcb = if s == 0 { dcb_raw } else { ((a * dcb_raw + 128) >> 8).clamp(-127, 127) };
            let dcr = if s == 0 { dcr_raw } else { ((a * dcr_raw + 128) >> 8).clamp(-127, 127) };
            let r = (y as i32 + ((359 * dcr + 128) >> 8)).clamp(0, 255) as u8;
            let g = (y as i32 - ((88 * dcb + 183 * dcr + 128) >> 8)).clamp(0, 255) as u8;
            let b = (y as i32 + ((454 * dcb + 128) >> 8)).clamp(0, 255) as u8;
            let idx = (y as u32) * 16;
            let (gr, gg, gb) = (e.r8(SCRATCH_RGB_LUT_R + idx), e.r8(SCRATCH_RGB_LUT_G + idx), e.r8(SCRATCH_RGB_LUT_B + idx));
            if (gr, gg, gb) != (r, g, b) {
                return Err(format!("HW toner cm={cm} str={s} y={y}: got ({gr},{gg},{gb}) != exp ({r},{g},{b})"));
            }
        }
        Ok(())
    };
    for s in [0usize, 10, 5] {
        verify_hw_toner(bw_cm, s, VA_BW_TONER_40 + (bw_cm - 151) * 512)?;
    }

    // raw negative (cm=199, p1d=0x80|4|1): neg_inv untouched by strength
    let rn0 = run_driver_with_scratch(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, img, None, true, Some(&scratch_with_str(0)))?;
    let rn_p5 = run_driver_with_scratch(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, img, None, true, Some(&scratch_with_str(5)))?;
    let rn_m5 = run_driver_with_scratch(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, img, None, true, Some(&scratch_with_str(10)))?;
    if rn0.out != rn_p5.out || rn0.out != rn_m5.out {
        return Err("Raw Negative neg_inv must stay invariant across color effect strength".into());
    }

    // sigma fp/BF: Powder Blue (220), Warm Gold (221), Rich (222) & Calm (223) 3D LUT + monotonic strength;
    // 709 Look (224) HW fast bypass; DuoTone (225..=232) toner + bit-exact strength scaling
    for fp_cm in u32::from(PACKED_FP0)..=u32::from(PACKED_FP0) + 3 {
        let fm5 = run_driver_with_scratch(s2, fp_cm, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(10)))?;
        let f0 = run_driver_with_scratch(s2, fp_cm, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(0)))?;
        let fp5 = run_driver_with_scratch(s2, fp_cm, (1 << 2) | 1, img, None, true, Some(&scratch_with_str(5)))?;
        let exp_lut = VA_FP_LUT3D_SRGB + (fp_cm - u32::from(PACKED_FP0)) * LUT3D_STRIDE as u32;
        if f0.call.as_ref().unwrap().ctx[9] != exp_lut {
            return Err(format!("FP cm={fp_cm} ctx.lut={:#x} != {exp_lut:#x}", f0.call.as_ref().unwrap().ctx[9]));
        }
        let (dm5, d0, dp5) = (
            mean_diff(img, fm5.out.as_ref().unwrap()),
            mean_diff(img, f0.out.as_ref().unwrap()),
            mean_diff(img, fp5.out.as_ref().unwrap()),
        );
        if !(dm5 < d0 && d0 < dp5) {
            return Err(format!("FP cm={fp_cm} 3D LUT strength not monotonic: {dm5:.3} < {d0:.3} < {dp5:.3}"));
        }
    }
    let l709_fast = run_driver_with_scratch(s2, u32::from(PACKED_FP0) + 4, 1, img, None, true, Some(&scratch_with_str(0)))?;
    if l709_fast.call.is_some() || l709_fast.out.as_ref() != Some(img) {
        return Err("709 Look (224) with fx=0/fill=0 must bypass ycc engine cleanly".into());
    }
    for pal in 0..8u32 {
        let d_cm = u32::from(PACKED_DUOTONE0) + pal;
        for s in [0usize, 5] {
            let ds = run_driver_with_scratch(s2, d_cm, 1, img, None, true, Some(&scratch_with_str(s as u32)))?;
            if ds.call.is_some() || ds.out.as_ref() != Some(img) {
                return Err(format!("DuoTone pal={pal} str={s} must hit 0.00 s spatial fast_stock bypass"));
            }
            verify_hw_toner(d_cm, s, VA_FP_TONER + pal * 512)?;
        }
    }
    // BTOP (233): pure top-layer Foveon photodiode B&W: direct Q7 [0, 0, 128] bypassing CCMatrix,
    // shared monochrome bank-0 LUT (not DuoTone toner), and 0.00 s spatial fast_stock bypass
    {
        let btop_cm = u32::from(PACKED_BTOP);
        let bfast = run_driver_with_scratch(s2, btop_cm, 1, img, None, true, Some(&scratch_with_str(0)))?;
        if bfast.call.is_some() || bfast.out.as_ref() != Some(img) {
            return Err("BTOP (233) with fx=0/fill=0 must hit 0.00 s spatial fast_stock bypass".into());
        }
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let job = 0x8008_1000u32;
        let non_ident: [i16; 9] = [192, -32, -32, -16, 160, -16, -24, -24, 176];
        for (k, &v) in non_ident.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, v as u16);
        }
        e.w32(job + 12, btop_cm);
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000);
        e.w32(SCRATCH_STRENGTH, 5);
        e.r[14] = job;
        e.r[15] = 0x8008_0800;
        let got_mat = Rc::new(RefCell::new([0i16; 9]));
        let gm_c = Rc::clone(&got_mat);
        e.set_handler(0x004B_1F20, move |em| {
            let p = em.r[4];
            let mut m = [0i16; 9];
            for (k, slot) in m.iter_mut().enumerate() {
                *slot = em.r16(p + 2 + (k as u32) * 2) as i16;
            }
            *gm_c.borrow_mut() = m;
            em.rp
        });
        e.run(VA_MATRIX_HOOK, 50_000)?;
        let want = [0i16, 0, 128, 0, 0, 128, 0, 0, 128];
        if *got_mat.borrow() != want {
            return Err(format!("BTOP (233) matrix got {:?}, want {want:?}", *got_mat.borrow()));
        }
        let mut e2 = Emulator::new(s2, DELTA);
        e2.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e2.r[14] = 0x8008_0200;
        e2.r[15] = 0x8008_0180;
        e2.w32(0x8008_0200 + 16, 1);
        e2.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000);
        let lut_va = 0x8008_2000u32;
        for i in 0..4096u32 { e2.w8(lut_va + i, (i >> 4) as u8); }
        e2.r[4] = 0; e2.r[5] = lut_va; e2.r[6] = 0x1000;
        let gmactl = Rc::new(Cell::new(99u32));
        let g_c = Rc::clone(&gmactl);
        e2.set_handler(0x004B_2BC6, move |em| { g_c.set(em.r[4]); em.rp });
        e2.set_handler(0x004B_3546, |em| em.rp);
        e2.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = btop_cm; em.rp });
        e2.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 1; em.rp });
        e2.set_handler(0x004A_201C, |em| {
            let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
            for i in 0..n { let b = em.r8(src + i); em.w8(dst + i, b); }
            em.rp
        });
        e2.set_handler(0x004B_2088, |em| em.rp);
        e2.run(VA_MCAS_HOOK, 600_000)?;
        if gmactl.get() != 1 {
            return Err(format!("BTOP (233) must use shared GMACTL=1 (not DuoTone toner), got {}", gmactl.get()));
        }
    }

    Ok(())
}

const SCRATCH_IQ_ACTIVE: u32 = 0x8010_4800;
const SCRATCH_DR_LUT1D: u32 = 0x8010_9000;

fn verify_iq_hooks(s2: &[u8]) -> Result<(), String> {
    let dr_idx = build_iq_dr_idx();
    for (mode, (table, (gain, knee, last_linear))) in dr_idx.iter().zip([(2, 0.45, 921), (4, 0.30, 307)]).enumerate() {
        let dr = mode + 1;
        let off = va_off(VA_IQ_DR_IDX) + mode * 8192;
        if table[0] != 0 || table[4095] != 4095 || !table.is_sorted() {
            return Err(format!("dr_shift={dr}: index endpoints or monotonicity mismatch"));
        }

        // simplified shoulder in code units: y = knee + d / (1 + curvature * d)
        let knee_code = 4095.0 * knee;
        let curvature = 1.0 / (4095.0 - knee_code) - 1.0 / (4095.0 * gain as f64 - knee_code);
        for (i, &q) in table.iter().enumerate() {
            let x = i * gain;
            let d = x as f64 - knee_code;
            let expected = if i <= last_linear {
                x as u16
            } else {
                (knee_code + d / (1.0 + curvature * d)).round() as u16
            };
            if q != expected || s2[off + 2 * i..off + 2 * i + 2] != q.to_be_bytes() {
                return Err(format!("dr_shift={dr}: incorrect shoulder index or rom bytes at {i}, expected {expected}"));
            }
        }
    }

    verify_iq_ipc_and_hn(s2)?;
    verify_iq_dr_lut1d(s2, &dr_idx)?;
    verify_iq_dr_fit(s2)
}

/// DR100+/DR200+/DR400+ (`build_iq_dr_fit_lut`, bit-exact with FR80 `iq_dr_fit`): for every knee / shape / limit,
/// the curve is kept up to the knee, stays monotonic and <= the curve's top, and reaches it at the 12-bit top with no
/// limit; stock Standard (white index 2700) keeps visible headroom at its old white point with the default params
fn verify_iq_dr_fit(s2: &[u8]) -> Result<(), String> {
    const STOCK_STD_LUT: u32 = 0x0054_CC94;
    let std: [u8; 4096] = s2[va_off(STOCK_STD_LUT)..][..4096].try_into().unwrap();
    let ramp: [u8; 4096] = std::array::from_fn(|i| ((i * 255 + 2047) / 4095) as u8);
    let flat = [0x80u8; 4096];
    let w_std = std.iter().position(|&v| v == 255).unwrap_or(4095);
    if w_std != 2700 {
        return Err(format!("dr fit: stock Standard white index {w_std} != 2700"));
    }
    let tbl = build_iq_dr_tbl();
    let rom: Vec<u16> = s2[va_off(VA_IQ_DR_TBL)..][..tbl.len() * 2].chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
    if rom != tbl || tbl[0x20 + 2] != 4096 || tbl[0x20 + 4095] != 49151 {
        return Err("dr fit: VA_IQ_DR_TBL rom bytes or log2 table mismatch".into());
    }
    for level in [0u32, 1, 2] {
        for (name, lut) in [("std", &std), ("ramp", &ramp), ("flat", &flat)] {
            let w = lut.iter().position(|&v| v == lut[4095]).unwrap() as u32;
            for params in 0..128u32 {
                let out = build_iq_dr_fit_lut(lut, level, params);
                let knee = params & 7;
                let kq = u32::from(DR_KNEE_Q10[if knee == 0 { 8 + level as usize } else { knee as usize }]);
                let k = (w * kq) >> 10;
                let linear_ok = (0..4096u32).take_while(|&i| (i << level) <= k).all(|i| out[i as usize] == lut[(i << level) as usize]);
                let top_ok = params >> 5 != 0 || out[4095] == lut[4095];
                if !out.is_sorted() || out.iter().any(|&v| v > lut[4095]) || !linear_ok || !top_ok {
                    return Err(format!("dr fit level={level} {name} params={params:#x}: reference shoulder shape"));
                }
            }
        }
    }
    // stock Standard, default params: classic DR200 whitens at 1x index 1490; the output-space shoulders keep the
    // old white point (2700 at 1x gain) <= 252 and reach 255 only past 3700
    for (level, name) in [(0u32, "DR100+"), (1, "DR200+"), (2, "DR400+")] {
        let fit = build_iq_dr_fit_lut(&std, level, 0);
        let white_at = fit.iter().position(|&y| y == 255).unwrap_or(4096);
        let old_white = fit[2700 >> level];
        if white_at < 3700 || old_white > 252 {
            return Err(format!("dr fit: Standard {name} reaches 255 at {white_at} (old white -> {old_white})"));
        }
    }
    Ok(())
}

fn verify_iq_ipc_and_hn(s2: &[u8]) -> Result<(), String> {
    const SCRATCH_JOB_IQ: u32 = 0x8010_4840;
    const SYM_IPC_SLOT_COMMIT: u32 = 0x004D_CC48;
    const SYM_CONTRAST_UPD: u32 = 0x0049_79A0;
    const SYM_HN_STAGE: u32 = 0x0054_19BC;
    const CMD: u32 = 0x8008_1000;
    const SLOT: u16 = 0x27;
    const JOB_IQ: u32 = SCRATCH_JOB_IQ + (SLOT as u32 & 15) * 4;
    const IQ_BASE: u32 = 0x003D;

    let mut e = Emulator::new(s2, DELTA);
    e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
    e.r[14] = EMU_FP;
    e.r[15] = EMU_SP;
    e.set_handler(SYM_IPC_SLOT_COMMIT, |em| em.rp);
    e.set_handler(SYM_CONTRAST_UPD, |em| em.rp);
    e.set_handler(SYM_HN_STAGE, |em| em.rp);
    e.w8(CMD + 0x33, 0xC0); // afn guard

    e.w32(JOB_IQ + 4, 0x1234_5678);
    // cmd[0x32] bit 0 = DR+ fit (word bit 8, HN shift unchanged; with dr_shift 0 it selects DR100+); invalid dr_shift 3
    // clears shift and fit; any other cmd[0x32] value zeroes the word. cmd[0x34] [6:0] = DR+ params -> word [15:9],
    // dropped when its guard bit 7 is set
    for (shift, cmd32, exp_shift, cmd34) in [
        (0u32, 0u8, 0u32, 0u8), (1, 0, 1, 0), (2, 0, 2, 0), (3, 0, 0, 0), (0, 1, 0, 0x7F), (1, 1, 1, 0x35),
        (2, 1, 2, 0x80), (3, 1, 0, 0x01), (1, 2, 0, 0x22), (0, 1, 0, 0xFF),
    ] {
        let iq = IQ_BASE | (shift << 6);
        let exp_fit = if shift == 3 { 0 } else { u32::from(cmd32) << 8 };
        let exp_par = if cmd34 & 0x80 != 0 { 0 } else { u32::from(cmd34) << 9 };
        let exp_iq = if cmd32 > 1 { 0 } else { IQ_BASE | (exp_shift << 6) | exp_fit | exp_par };
        let word = 0x4951_0000 | exp_iq;
        e.w32(EMU_FP + 8, CMD);
        e.w8(CMD + 0x30, 0);
        e.w8(CMD + 0x31, iq as u8);
        e.w8(CMD + 0x32, cmd32);
        e.w8(CMD + 0x34, cmd34);
        e.r[4] = u32::from(SLOT);
        e.run(VA_IQ_IPC_EXT, 500)?;
        if e.r32(JOB_IQ) != word || e.r32(JOB_IQ + 4) != 0x1234_5678 {
            return Err(format!("dr_shift={shift} cmd32={cmd32} cmd34={cmd34:#x}: ipc iq word {:#x} != {word:#x} or slot mismatch", e.r32(JOB_IQ)));
        }

        // stage 2 HN hook latches SCRATCH_IQ_ACTIVE from @(r14, #8) preserving r4..r6
        e.w32(SCRATCH_IQ_ACTIVE, 0);
        e.w32(EMU_FP + 8, u32::from(SLOT));
        e.r[4] = 4; e.r[5] = 1; e.r[6] = 0;
        e.run(VA_IQ_HN_STAGE, 500)?;
        if e.r32(SCRATCH_IQ_ACTIVE) != word || (e.r[4], e.r[5], e.r[6]) != (4, 1, 0) {
            return Err(format!("dr_shift={shift}: iq_hn_stage latch or arg preservation mismatch"));
        }

        // verify 0x540A70 (thr_hi, p2) & 0x540A90 (thr_lo, p3) shift thresholds >> exp_shift for ISO 200 (slot 4: 1750, 1050)
        let (out_thr, out_p) = (0x8008_1400u32, 0x8008_1404u32);
        for &(va, raw_thr, raw_p) in &[(0x0054_0A70u32, 1750u16, 0u16), (0x0054_0A90u32, 1050u16, 1u16)] {
            e.r[4] = 4; e.r[5] = out_thr; e.r[6] = out_p; e.r[7] = 0;
            e.run(va, 500)?;
            let exp_thr = raw_thr >> exp_shift;
            if e.r16(out_thr) != exp_thr || e.r16(out_p) != raw_p {
                return Err(format!("HN getter {va:#x} dr_shift={exp_shift}: got ({}, {}) != ({exp_thr}, {raw_p})", e.r16(out_thr), e.r16(out_p)));
            }
        }

        // stage 3 contrast hook also latches SCRATCH_IQ_ACTIVE from lduh @(r14, #10)
        e.w32(SCRATCH_IQ_ACTIVE, 0);
        e.w16(EMU_FP + 10, SLOT);
        e.run(VA_IQ_CONTRAST_HOOK, 500)?;
        if e.r32(SCRATCH_IQ_ACTIVE) != word {
            return Err(format!("dr_shift={shift}: contrast iq latch mismatch"));
        }
    }
    Ok(())
}

fn verify_iq_dr_lut1d(s2: &[u8], dr_idx: &[[u16; 4096]; 2]) -> Result<(), String> {
    use std::{cell::RefCell, rc::Rc};
    type Run<'a> = (u32, &'a [u8; 4096], Option<[u8; 4096]>);

    const LUT: u32 = 0x8008_2000;
    const RGB: [u32; 3] = [0x8010_5000, 0x8010_6000, 0x8010_7000];
    const LOAD_RGB: [(u32, u32, u32); 4] = [
        (1, RGB[0], 0x0800), (2, RGB[1], 0x0800), (3, RGB[2], 0x0800), (0, RGB[1], 0x0800),
    ];
    const STOCK_STD_LUT: u32 = 0x0054_CC94;
    let xor_lut: [u8; 4096] = std::array::from_fn(|i| (i ^ (i >> 4)) as u8);
    let std_lut: [u8; 4096] = s2[va_off(STOCK_STD_LUT)..][..4096].try_into().unwrap();
    let classic = |lut: &[u8; 4096], idx: &[u16; 4096]| -> Option<[u8; 4096]> { Some(std::array::from_fn(|i| lut[usize::from(idx[i])])) };
    // bit 8 = DR+ fit at level dr_shift (0 = DR100+), ignored when dr_shift is 3; bits [15:9] = knee / shape / limit
    let fit = |lut: &[u8; 4096], bits: u32| -> (u32, Option<[u8; 4096]>) {
        (bits, Some(build_iq_dr_fit_lut(lut, (bits >> 6) & 3, bits >> 9)))
    };
    let par = |knee: u32, shape: u32, limit: u32| (knee | (shape << 3) | (limit << 5)) << 9;
    let duotone = u32::from(PACKED_DUOTONE0);
    // (iq word bits, source lut, expected 8-bit output); params are ignored without the fit bit
    let mut runs: Vec<Run> = vec![
        (0, &xor_lut, None),
        (1 << 6, &xor_lut, classic(&xor_lut, &dr_idx[0])),
        (2 << 6, &xor_lut, classic(&xor_lut, &dr_idx[1])),
        ((1 << 6) | par(7, 2, 3), &xor_lut, classic(&xor_lut, &dr_idx[0])),
        (3 << 6, &xor_lut, None),
        (0x100 | (3 << 6) | par(3, 1, 1), &xor_lut, None),
    ];
    for (lut, bits) in [
        (&std_lut, 0x100),
        (&xor_lut, 0x100),
        (&std_lut, 0x100 | (1 << 6)),
        (&std_lut, 0x100 | (2 << 6)),
        (&xor_lut, 0x100 | (1 << 6)),
        (&std_lut, 0x100 | par(1, 1, 0)),
        (&std_lut, 0x100 | (1 << 6) | par(5, 2, 1)),
        (&std_lut, 0x100 | (2 << 6) | par(0, 3, 2)),
        (&xor_lut, 0x100 | par(7, 3, 3)),
        (&xor_lut, 0x100 | (2 << 6) | par(4, 1, 3)),
    ] {
        let (bits, out) = fit(lut, bits);
        runs.push((bits, lut, out));
    }
    for (bits, lut, table) in runs {
        let dr_shift = bits;
        let cases = [0u32, 158, duotone];
        // toner routing after the remap: checked on the parameterless runs only
        for &cm in if table.is_some() && bits >> 9 == 0 { &cases[..] } else { &cases[..1] } {
            let mut e = Emulator::new(s2, DELTA);
            e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e.r[15] = EMU_SP;
            let saved = [0x1000, 0xCAFE_0007, 0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
            e.r[6..12].copy_from_slice(&saved);
            for (i, &b) in lut.iter().enumerate() {
                e.w8(LUT + i as u32, b);
            }
            e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | bits);
            e.r[4] = cm;
            e.r[5] = LUT;

            let writes = Rc::new(RefCell::new(Vec::new()));
            let gma = Rc::clone(&writes);
            e.set_handler(0x004B_2BC6, move |em| {
                gma.borrow_mut().push((em.r[4], 0, 0));
                em.rp
            });
            let loads = Rc::clone(&writes);
            e.set_handler(0x004B_3546, move |em| {
                loads.borrow_mut().push((em.r[4], em.r[5], em.r[6]));
                em.rp
            });
            // fitted shoulder: ~1.2..1.4 M FR80 steps (32-step software divide per shoulder index)
            e.run(VA_IQ_LUT1D_COMMIT, if table.is_some() && bits & 0x100 != 0 { 2_000_000 } else { 150_000 })?;
            let what = || format!("iq bits={dr_shift:#x} cm={cm}");
            if e.r[15] != EMU_SP || e.r[6..12] != saved {
                return Err(format!("{}: gamma hook did not restore registers", what()));
            }

            let remapped = if table.is_some() { SCRATCH_DR_LUT1D } else { LUT };
            let toner = match cm {
                0 => None,
                158 => Some(va_off(VA_BW_TONER_40 + (cm - 151) * 512)),
                _ => Some(va_off(VA_FP_TONER)),
            };
            let shared = toner.is_none();
            let load_shared = [(0, remapped, 0x0800)];
            let expected_loads = if shared { &load_shared[..] } else { &LOAD_RGB[..] };
            let writes = writes.borrow();
            if writes.first() != Some(&(u32::from(shared), 0, 0)) || writes.get(1..) != Some(expected_loads) {
                return Err(format!("{}: incorrect gmactl/load sequence {writes:?}", what()));
            }

            for (i, &original) in lut.iter().enumerate() {
                let y = table.as_ref().map_or(original, |out| out[i]);
                let i = i as u32;
                if e.r8(remapped + i) != y || e.r8(LUT + i) != original {
                    return Err(format!("{}: incorrect gamma remap or source write at {i}", what()));
                }
                if let Some(off) = toner {
                    let y = i32::from(y);
                    let dcb = i32::from(s2[off + 2 * y as usize] as i8);
                    let dcr = i32::from(s2[off + 2 * y as usize + 1] as i8);
                    let color = [
                        y + ((359 * dcr + 128) >> 8),
                        y - ((88 * dcb + 183 * dcr + 128) >> 8),
                        y + ((454 * dcb + 128) >> 8),
                    ].map(|v| v.clamp(0, 255) as u8);
                    for (ch, (base, expected)) in RGB.into_iter().zip(color).enumerate() {
                        if e.r8(base + i) != expected {
                            return Err(format!("{}: incorrect gamma channel {ch} at {i}", what()));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn iq_hardware_dr_hooks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw = std::fs::read(root.join("data/DP2MV105.bin")).unwrap();
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    let s2 = build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default()).unwrap();
    verify_iq_hooks(&s2).unwrap();
}

/// Reference model for hardware 14-bit linear RAW SpatialGain positive optical lift (ch0 241x161, ch1/ch2 78x52)
fn ref_sgain_mod_coeff(stock_q: u8, ch_byte_off: u32, x: u32, y: u32, coeff: i32) -> u8 {
    if coeff <= 0 {
        return stock_q;
    }
    let g_q8 = i32::from(stock_q) + 128;
    let r2_q10 = if ch_byte_off == 0 {
        let dx = x as i32 - 120;
        let dy = y as i32 - 80;
        let r2 = dx * dx + dy * dy;
        (r2 * 3226 + 32768) >> 16
    } else {
        let dx2 = (x as i32) * 2 - 77;
        let dy2 = (y as i32) * 2 - 51;
        let r2 = dx2 * dx2 + dy2 * dy2;
        (r2 * 7867 + 32768) >> 16
    };
    let delta_q10 = (coeff * r2_q10) >> 10;
    let scale_q10 = 1024 + delta_q10;
    let g_new_q8 = (g_q8 * scale_q10 + 512) >> 10;
    (g_new_q8 - 128).clamp(0, 255) as u8
}

fn ref_sgain_mod(stock_q: u8, ch_byte_off: u32, x: u32, y: u32, vig: u32) -> u8 {
    if vig == 0 || vig > 3 {
        return stock_q;
    }
    ref_sgain_mod_coeff(stock_q, ch_byte_off, x, y, i32::from(VIG_COEFFS_Q10[vig as usize]))
}

fn verify_spatial_gain_vignette(s2: &[u8]) -> Result<(), String> {
    use std::{cell::Cell, rc::Rc};

    const SCRATCH_VIG_MODE: u32 = 0x8010_47E0;
    const SCRATCH_VIG_MAGIC: u32 = 0x8010_47E4;
    const SCRATCH_VIG_CACHED: u32 = 0x8010_47E8;
    const SCRATCH_VIG_EFF: u32 = 0x8010_47EC;
    const SYM_SGAIN_BUILD: u32 = 0x0053_DDE4;
    const SYM_SGAIN_CACHE_AP: u32 = 0x8000_1614;
    const SYM_SGAIN_TBLS: u32 = 0x8000_D4D0;
    const SYM_F32_TO_U32: u32 = 0x0053_07D6;

    // 1. Hook 1 (VA_SGAIN_BUILD_HOOK): cold vig=0 keeps cache; mode change writes -1.0f; retired 4..7 clamp to 0
    let mut scratch = vec![0xA5u8; SCRATCH_LEN];
    let mut cache_ap = 0x4033_3333u32;
    let seq: &[(u32, u32, bool)] = &[
        (0, 0, false),
        (0, 0, false),
        (3, 3, true),
        (3, 3, false),
        (2, 2, true),
        (5, 0, true),
        (7, 0, false),
    ];
    for &(in_vig, exp_vig, exp_inval) in seq {
        let mut e = Emulator::new(s2, DELTA);
        let si = e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.sdram[si].data.copy_from_slice(&scratch);
        e.w32(SYM_SGAIN_CACHE_AP, cache_ap);
        let job_ptr = 0x8008_1000u32;
        e.w32(job_ptr, 0x0000_0042);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0100;
        e.w32(0x8008_0200 + 8, job_ptr);
        e.r[4] = 0x1122_3344;
        e.r[5] = 0x5566_7788;
        let saw_build = Rc::new(Cell::new((0u32, 0u32)));
        let saw_job = Rc::new(Cell::new(0u32));
        let sb = Rc::clone(&saw_build);
        let sj = Rc::clone(&saw_job);
        e.set_handler(SYM_GET_JOB_1D, move |em| {
            sj.set(em.r[4]);
            em.r[4] = (in_vig << 21) | 0x0005_4321;
            em.rp
        });
        e.set_handler(SYM_SGAIN_BUILD, move |em| {
            sb.set((em.r[4], em.r[5]));
            em.r[4] = 1;
            em.rp
        });
        e.run(VA_SGAIN_BUILD_HOOK, 5_000)?;
        if saw_job.get() != 0x42 {
            return Err(format!("sgain_build_hook passed job_id {:#x} != 0x42", saw_job.get()));
        }
        if e.r[15] != 0x8008_0100 || e.r[4] != 1 || saw_build.get() != (0x1122_3344, 0x5566_7788) {
            return Err(format!("sgain_build_hook SP/ret/args corrupted for vig={in_vig}: sp={:#x} r4={} args={:?}", e.r[15], e.r[4], saw_build.get()));
        }
        let got_ap = e.r32(SYM_SGAIN_CACHE_AP);
        let exp_ap = if exp_inval { 0xBF80_0000 } else { cache_ap };
        if got_ap != exp_ap {
            return Err(format!("sgain_build_hook vig={in_vig}: cache_ap={got_ap:#010x} != expected {exp_ap:#010x}"));
        }
        if e.r32(SCRATCH_VIG_MODE) != exp_vig
            || e.r32(SCRATCH_VIG_MAGIC) != 0x5649_4731
            || e.r32(SCRATCH_VIG_CACHED) != exp_vig
            || e.r32(SCRATCH_VIG_EFF) != VIG_COEFFS_Q10[exp_vig as usize] as u32
        {
            return Err(format!("sgain_build_hook scratch state mismatch for vig={in_vig}"));
        }
        scratch.copy_from_slice(&e.sdram[si].data);
        cache_ap = 0x4080_0000;
    }

    // 1b. Saturation headroom guard: wide DP1M corner (R=1.38f, G=1.18f, B=1.28f) under Lift +3 (307)
    //     caps shared SCRATCH_VIG_EFF to floor((383 - 353)*1024/353) = 87 so R never clips and R:G:B stays neutral
    {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let tbl_base = 0x8200_0000u32;
        e.map_sdram(tbl_base, 0x4_0000);
        let ch0_va = tbl_base;
        let ch1_va = tbl_base + 0x2_8000;
        let ch2_va = tbl_base + 0x3_0000;
        for &off in &[0u32, 960, 154_240, 155_200] { e.w32(ch0_va + off, 1.38f32.to_bits()); }
        for &off in &[0u32, 308, 15_912, 16_220] {
            e.w32(ch1_va + off, 1.18f32.to_bits());
            e.w32(ch2_va + off, 1.28f32.to_bits());
        }
        for t in 0..4u32 {
            e.w32(SYM_SGAIN_TBLS + t * 12, ch0_va);
            e.w32(SYM_SGAIN_TBLS + t * 12 + 4, ch1_va);
            e.w32(SYM_SGAIN_TBLS + t * 12 + 8, ch2_va);
        }
        let job_ptr = 0x8008_1000u32;
        e.w32(job_ptr, 1);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0100;
        e.w32(0x8008_0200 + 8, job_ptr);
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 3 << 21; em.rp });
        e.set_handler(SYM_SGAIN_BUILD, |em| { em.r[4] = 1; em.rp });
        e.run(VA_SGAIN_BUILD_HOOK, 5_000)?;
        let eff = e.r32(SCRATCH_VIG_EFF);
        if eff != 87 {
            return Err(format!("sgain saturation headroom guard: got eff={eff} != 87 for g_max=1.38f"));
        }
        let q0 = ref_sgain_mod_coeff(225, 0, 0, 0, eff as i32);
        let q1 = ref_sgain_mod_coeff(174, 4, 0, 0, eff as i32);
        let ratio_orig = 302.0 / 353.0;
        let ratio_new = f64::from(i32::from(q1) + 128) / f64::from(i32::from(q0) + 128);
        if q0 != 255 || (ratio_new - ratio_orig).abs() > 0.003 {
            return Err(format!("sgain corner color ratio drifted: q0={q0} q1={q1} ({ratio_orig:.4} -> {ratio_new:.4})"));
        }
    }

    // 2. Verify Hook 2 (VA_SGAIN_MOD_HOOK): bit-exact against ref_sgain_mod across modes 0..=7, all 3 channels
    let samples: &[(u32, u32, u32)] = &[
        (0, 120, 80),
        (0, 0, 0),
        (0, 240, 0),
        (0, 0, 160),
        (0, 240, 160),
        (0, 240, 80),
        (0, 120, 0),
        (4, 38, 25),
        (4, 0, 0),
        (4, 77, 0),
        (4, 0, 51),
        (4, 77, 51),
        (8, 0, 0),
        (8, 77, 51),
    ];
    for vig in 0u32..=7 {
        for &(ch, x, y) in samples {
            for &stock_q in &[0u8, 64, 128, 192, 255] {
                let mut e = Emulator::new(s2, DELTA);
                e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
                e.w32(SCRATCH_VIG_MODE, vig);
                e.r[14] = 0x8008_0200;
                e.r[15] = 0x8008_0100;
                e.w32(0x8008_0200 - 16, y);
                e.r[8] = 0xDEAD_0008;
                e.r[9] = x;
                e.r[10] = ch;
                e.r[11] = 0xDEAD_000B;
                e.set_handler(SYM_F32_TO_U32, move |em| {
                    em.r[4] = u32::from(stock_q);
                    em.rp
                });
                e.run(VA_SGAIN_MOD_HOOK, 500)?;
                let exp = u32::from(ref_sgain_mod(stock_q, ch, x, y, vig));
                if e.r[4] != exp || e.r[15] != 0x8008_0100 || e.r[8] != 0xDEAD_0008 || e.r[9] != x || e.r[10] != ch || e.r[11] != 0xDEAD_000B {
                    return Err(format!(
                        "sgain_mod_hook mismatch vig={vig} ch={ch} ({x},{y}) stock={stock_q}: got {} != exp {exp}",
                        e.r[4]
                    ));
                }
            }
        }
        if (1..=3).contains(&vig) {
            let c0 = ref_sgain_mod(160, 0, 0, 0, vig);
            let c0_br = ref_sgain_mod(160, 0, 240, 160, vig);
            let c1 = ref_sgain_mod(160, 4, 0, 0, vig);
            let c2 = ref_sgain_mod(160, 8, 77, 51, vig);
            if c0 != c0_br || c0 != c1 || c1 != c2 {
                return Err(format!("SpatialGain vig={vig} corner symmetry/color-neutrality mismatch: {c0} {c0_br} {c1} {c2}"));
            }
            if ref_sgain_mod(160, 0, 120, 80, vig) != 160 {
                return Err(format!("SpatialGain vig={vig} shifted center brightness!"));
            }
        }
    }
    // 3. Caller-level test through real stock SpatialGain_Fill (0x546B80) across all 3 channels (ch0/ch1/ch2)
    for &vig in &[0u32, 1, 3] {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.w32(SCRATCH_VIG_MODE, vig);

        // ctx @ 0x8008_2000 (0x40 B): 12 input float ptrs (4x3) + 4 float weights (1.0, 0.0, 1.0, 0.0)
        // desc @ 0x8008_2100 (0x30 B): buf[3], nx[3], stride[3], ny_slice[3]
        let (ctx, desc, fval) = (0x8008_2000u32, 0x8008_2100u32, 0x8008_2200u32);
        let bufs = [0x8008_3000u32, 0x8008_4000u32, 0x8008_5000u32];
        // stock float gain g = 1.125f -> stock_q = round((1.125 - 0.5)*256) = 160
        for i in 0..16u32 {
            e.w32(fval + i * 4, 1.125f32.to_bits());
        }
        let end_ptr = fval + 12 * 4;
        for ch in 0..3u32 {
            for tbl in 0..4u32 {
                e.w32(ctx + tbl * 12 + ch * 4, end_ptr);
            }
        }
        e.w32(ctx + 0x30, 1.0f32.to_bits());
        e.w32(ctx + 0x34, 0.0f32.to_bits());
        e.w32(ctx + 0x38, 1.0f32.to_bits());
        e.w32(ctx + 0x3C, 0.0f32.to_bits());

        // Use 2x2 top-left corner rows for each channel:
        // ch0: total_rows=2 (y=1,0), nx=2 (x=1,0), stride=8, ny_slice=2
        // ch1/ch2: total_rows=2 (y=1,0), nx=2 (x=1,0), stride=8, ny_slice=2
        for ch in 0..3u32 {
            e.w32(0x8000_6044 + ch * 4, 2); // g_rows_left[ch] = 2 -> y = 1, then y = 0
            e.w32(desc + ch * 4, bufs[ch as usize]);
            e.w32(desc + 12 + ch * 4, 2); // nx = 2
            e.w32(desc + 24 + ch * 4, 8); // stride = 8
            e.w32(desc + 36 + ch * 4, 2); // ny_slice = 2
        }
        e.set_handler(0x0053_0282, |em| {
            em.r[4] = (f32::from_bits(em.r[4]) - f32::from_bits(em.r[5])).to_bits();
            em.rp
        });
        e.set_handler(0x0053_0288, |em| {
            em.r[4] = (f32::from_bits(em.r[4]) + f32::from_bits(em.r[5])).to_bits();
            em.rp
        });
        e.set_handler(0x0053_09E2, |em| {
            em.r[4] = (f32::from_bits(em.r[4]) * f32::from_bits(em.r[5])).to_bits();
            em.rp
        });
        e.set_handler(SYM_F32_TO_U32, |em| {
            em.r[4] = f32::from_bits(em.r[4]).max(0.0) as u32;
            em.rp
        });
        e.r[4] = ctx;
        e.r[5] = desc;
        e.r[15] = 0x8008_0400;
        e.run(0x0054_6B80, 200_000)?;
        if e.r[15] != 0x8008_0400 {
            return Err(format!("stock SpatialGain_Fill SP unbalanced for vig={vig}: {:#x}", e.r[15]));
        }
        for ch in 0..3u32 {
            for y in 0..2u32 {
                for x in 0..2u32 {
                    let got = e.r8(bufs[ch as usize] + y * 8 + x);
                    let exp = ref_sgain_mod(160, ch * 4, x, y, vig);
                    if got != exp {
                        return Err(format!(
                            "stock SpatialGain_Fill vig={vig} ch={ch} ({x},{y}): got {got} != exp {exp}"
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}
