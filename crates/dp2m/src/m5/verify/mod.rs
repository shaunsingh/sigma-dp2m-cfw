#[cfg_attr(not(test), expect(clippy::wildcard_imports, reason = "m5::verify tests internal m5 constants and builders"))]
use super::*;
use crate::{
    catalog::{PACKED_DUOTONE_END, PACKED_MAX, PACKED_NEG0, PACKED_TRUE_MONO},
    lut::D2ML_LEN,
};
use dp2m_emu::fr80::Emulator;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[cfg(test)]
mod service;
#[cfg(test)]
mod tests;

pub(super) const SCRATCH_BASE: u32 = 0x8010_0000;
pub(super) const COLOR_TEST_MODE: u32 = PACKED_NEG0 as u32 + 12 * 8 + 5;
const BW_TEST_MODE: u32 = PACKED_BW0 as u32 + 13;
const FULL_W: u32 = 4704;
const FULL_H: u32 = 3136;

const SYM_STRIDE_DEFAULT: u32 = 0x0049_07CA;
const SYM_GET_JOB_LDC: u32 = 0x004D_D55C;
const SYM_HW_JPEG_RUN: u32 = 0x004D_8496;
const SYM_PREV_BARS: u32 = 0x004D_38AA;
const SYM_MEMSET_RECT: u32 = 0x0053_88E0;
const SYM_GET_IMG_DIM: u32 = 0x004D_4E56;
const SYM_GET_JOB_CM: u32 = 0x004D_D702;
const SYM_GET_JOB_1D: u32 = 0x004D_D72A;
const SCRATCH_SD_LUT: u32 = 0x8010_3500;
const SCRATCH_LP_STATE: u32 = 0x8010_A000;
const SCRATCH_LP_JOBID_END: u32 = 0x8010_A028;
const SCRATCH_LP_ENT0: u32 = 0x8011_4000;
const SCRATCH_LP_ENT_END: u32 = 0x8011_C280;
const SCRATCH_CROP_MODE: u32 = 0x8010_4544;
pub(super) const SCRATCH_STRENGTH: u32 = 0x8010_4548;
#[cfg(test)]
pub(super) const SCRATCH_QUARTZ_DATE: u32 = 0x8010_454C;
const SCRATCH_SAK_STR: u32 = 0x8010_47F4;
const SCRATCH_IQ_ACTIVE: u32 = 0x8010_4800;
const SCRATCH_DR_LUT1D: u32 = 0x8010_9000;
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
pub(super) const SCRATCH_LEN: usize = 0x1C300;
// PREVIEW_Y, THUMB_Y/CB/CR & RAW buffers that must stay untouched
const GUARDS: [(u32, usize, u8); 3] = [(0x80FB_0580, 0x1000, 0x5A), (0x8104_6580, 0x5010, 0x6B), (0x8104_B590, 0x4000, 0xA5)];
const EMU_STEPS: u64 = 200_000_000;
// M6M link msg {cmd, len, sum, _, payload*}, the stock RX buffer payload & reply buffer
const LINK_MSG: u32 = 0x8008_0600;
const LINK_RX: u32 = 0x8001_6B06;
const LINK_TX: u32 = 0x8001_6A04;
const LP_SEND: [u8; 2] = [0xF0, 0x10];
const LP_HAVE: [u8; 3] = [0xF1, 0x00, 0x0F];

/// cmd 0x6C frames m6m lut/lutpush.c sends for `file` in `slot` as push `id`
pub(super) fn lp_frames(slot: u8, file: &[u8], id: u8) -> Vec<Vec<u8>> {
    let mut out = vec![lp_frame(&[&[slot, 0][..], &crc32fast::hash(file).to_le_bytes(), &[id]].concat())];
    out.extend(file.chunks(240).enumerate().map(|(k, c)| lp_frame(&[&[slot, k as u8 + 1][..], c].concat())));
    out
}

fn lp_frame(payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x6C, payload.len() as u8];
    f.extend_from_slice(payload);
    f.push(f.iter().fold(0u8, |a, &b| a.wrapping_sub(b)));
    f
}

// a push (frames, M5 already holds it: None = don't care), the same frames w/o stopping at F1 (a retried header),
// cmd 0x20 (job, push id it names), that job's spatial pass (job, slot, file it should load)
enum Lp<'a> {
    Push(&'a str, Vec<Vec<u8>>, Option<bool>),
    Raw(Vec<Vec<u8>>),
    Job(u32, u8),
    Load(u32, u32, Option<usize>),
}

/// SD LUT pushed by the M6M (hooks/link.fr80): routing, entries by push id, F1 from any entry, partial/stray/repeated
/// frames, & jobs whose cmd 0x20 the command task only gets to after later pushes
fn verify_lut_push(s2: &[u8]) -> Result<(), String> {
    use Lp::{Job, Load, Push, Raw};
    const SYM_LINK_ACK: u32 = 0x004E_1BA8;
    const SYM_LINK_REPLY: u32 = 0x004E_20EE;
    const SYM_LINK_EXEC: u32 = 0x004E_2242;
    for (cmd, hook, want) in [(0x6C, VA_SVC_REPLY, SYM_LINK_ACK), (0x62, VA_SVC_REPLY, SYM_LINK_REPLY), (0x62, VA_SVC_EXEC, SYM_LINK_EXEC)] {
        let mut e = emu_base(s2);
        let hit = Rc::new(Cell::new(0u32));
        for va in [SYM_LINK_ACK, SYM_LINK_REPLY, SYM_LINK_EXEC] {
            let h = Rc::clone(&hit);
            e.set_handler(va, move |em| { h.set(va); em.rp });
        }
        e.w8(LINK_MSG, cmd);
        e.r[4] = LINK_MSG;
        e.run(hook, 100)?;
        if hit.get() != want || e.r[4] != LINK_MSG || e.r[15] != EMU_SP {
            return Err(format!("link cmd {cmd:#x} @ {hook:#x}: went to {:#x}, want {want:#x} with r4/sp intact", hit.get()));
        }
    }

    let img = Ycc::synth(64, 32);
    let lut = |seed: u8| {
        let mut f = vec![0u8; D2ML_LEN];
        f[..16].copy_from_slice(b"D2ML\x01\0\0\0\0push\0\0\0");
        f[16..].iter_mut().enumerate().for_each(|(i, b)| *b = (i as u8).wrapping_mul(seed) ^ seed);
        f
    };
    let files: Vec<Vec<u8>> = [3, 5, 7, 11, 13, 17, 19, 23].into_iter().map(lut).collect();
    let mut sc = vec![0u8; SCRATCH_LEN];
    // cold SDRAM
    sc[(SCRATCH_LP_STATE - SCRATCH_BASE) as usize..(SCRATCH_LP_JOBID_END - SCRATCH_BASE) as usize].fill(0xA5);
    sc[(SCRATCH_LP_ENT0 - SCRATCH_BASE) as usize..(SCRATCH_LP_ENT_END - SCRATCH_BASE) as usize].fill(0xA5);

    // replies are checked as they come, loads per scenario so a replay shows every job that went wrong
    let run = |sc: &mut Vec<u8>, what: &str, ops: Vec<Lp>| -> Result<(), String> {
        let mut bad = Vec::new();
        for op in ops {
            match op {
                Push(step, frames, held) => {
                    let (mut e, _, si) = emu_job(s2, &img);
                    e.sdram[si].data.copy_from_slice(sc);
                    let replies = lp_push(&mut e, &frames, true)?;
                    sc.copy_from_slice(&e.sdram[si].data);
                    let have = replies == [LP_HAVE.to_vec()];
                    let sent = replies.len() == frames.len() && replies.iter().all(|r| r[..] == LP_SEND);
                    if !(have && held != Some(false) || sent && held != Some(true)) {
                        return Err(format!("LUT push {what} '{step}': replies {replies:02x?}, want {held:?} (Some(true) = F1 only)"));
                    }
                }
                Raw(frames) => {
                    let (mut e, _, si) = emu_job(s2, &img);
                    e.sdram[si].data.copy_from_slice(sc);
                    lp_push(&mut e, &frames, false)?;
                    sc.copy_from_slice(&e.sdram[si].data);
                }
                Job(job, id) => {
                    let (mut e, _, si) = emu_job(s2, &img);
                    e.sdram[si].data.copy_from_slice(sc);
                    lp_bind(&mut e, job, id)?;
                    sc.copy_from_slice(&e.sdram[si].data);
                }
                Load(job, slot, want) => {
                    let got = match run_driver_with_options(s2, 190 + slot, (1 << 2) | 1, &img, None, true, Some(sc), 0, job)?.call {
                        None => None,
                        Some(c) => {
                            let got = &c.scratch[(SCRATCH_SD_LUT - SCRATCH_BASE) as usize + 16..][..D2ML_LEN - 16];
                            let idx = files.iter().position(|f| f[16..].iter().zip(got).all(|(&a, &b)| a ^ 0x80 == b));
                            if c.ctx[9] != SCRATCH_SD_LUT + 0x10 || idx.is_none() {
                                return Err(format!("LUT push {what}: job {job} slot {slot} loaded LUT @ {:#x} matches no pushed file", c.ctx[9]));
                            }
                            idx
                        }
                    };
                    if got != want {
                        bad.push(format!("job {job} (slot {slot}) loads {got:?}, want {want:?}"));
                    }
                }
            }
        }
        if bad.is_empty() { Ok(()) } else { Err(format!("LUT push {what}: {}", bad.join("; "))) }
    };
    let f = |slot: u8, k: usize, id: u8| lp_frames(slot, &files[k], id);
    // DP1M hw run that broke looking the slot up at the 3D pass: from cold 5 -> 3 -> 4 back to back, 4 again,
    // LUT4 replaced & shot, spatial passes lagging behind
    run(&mut sc, "queued", vec![
        Push("slot 5", f(5, 1, 1), Some(false)), Job(0, 1),
        Push("slot 3", f(3, 2, 2), Some(false)), Job(1, 2),
        Push("slot 4", f(4, 3, 3), Some(false)), Job(2, 3),
        Load(0, 5, Some(1)), Load(1, 3, Some(2)),
        Push("slot 4 again", f(4, 3, 4), Some(true)), Job(3, 4),
        Push("slot 4 replaced", f(4, 4, 5), Some(false)), Job(4, 5),
        Load(2, 4, Some(3)), Load(3, 4, Some(3)), Load(4, 4, Some(4)),
    ])?;
    // DP1M hw run that broke binding by order, quick 1 -> 3 -> 4 -> 5 -> 1 -> 3: the command task waits out a 3D pass,
    // so the slot 5 push came in before the slot 4 shot's cmd 0x20 got handled
    run(&mut sc, "cmd 0x20 late", vec![
        Push("slot 1", f(1, 0, 6), Some(false)), Job(5, 6),
        Push("slot 3", f(3, 2, 7), Some(true)), Job(6, 7),
        Push("slot 4", f(4, 3, 8), Some(true)),
        Push("slot 5", f(5, 1, 9), Some(true)), Job(7, 8), Job(8, 9),
        Push("slot 1 again", f(1, 0, 10), Some(true)), Job(9, 10),
        Push("slot 3 again", f(3, 2, 11), Some(true)), Job(10, 11),
        Load(5, 1, Some(0)), Load(6, 3, Some(2)), Load(7, 4, Some(3)), Load(8, 5, Some(1)), Load(9, 1, Some(0)), Load(10, 3, Some(2)),
    ])?;
    // one shot at a time; a failed push sends id 0
    let half = f(6, 0, 16)[..6].to_vec();
    let mut dup = f(7, 7, 17);
    dup.insert(1, dup[0].clone());
    dup.insert(3, dup[2].clone());
    dup.push(dup[dup.len() - 1].clone());
    run(&mut sc, "in turn", vec![
        Raw(f(3, 0, 1)[1..].to_vec()), Job(11, 0), Load(11, 3, None),
        Push("new file", f(3, 5, 12), Some(false)), Job(12, 12), Load(12, 3, Some(5)), Load(12, 5, None),
        Push("same file again", f(3, 5, 13), Some(true)), Job(13, 13), Load(13, 3, Some(5)),
        Push("same file, other slot", f(5, 5, 14), Some(false)), Job(14, 14), Load(14, 5, Some(5)),
        Push("cmd 0x20 retried", f(3, 5, 15), Some(true)), Job(15, 15), Job(16, 15), Load(15, 3, Some(5)), Load(16, 3, Some(5)),
        Push("half push", half, Some(false)), Job(17, 0), Load(17, 6, None),
        Job(18, 16), Load(18, 6, None),
        Raw(vec![f(3, 0, 1)[18].clone(), f(4, 0, 1)[2].clone()]), Job(19, 0), Load(19, 3, None),
        Push("frames retried", dup, Some(false)), Job(20, 17), Load(20, 7, Some(7)),
        Raw(vec![f(3, 2, 18)[0].clone(); 2]), Job(21, 18), Load(21, 3, Some(2)),
        Push("new file, retried header", [f(2, 6, 19)[..1].to_vec(), f(2, 6, 19)].concat(), Some(false)), Job(22, 19), Load(22, 2, Some(6)),
        Push("half push, same slot", f(3, 0, 20)[..6].to_vec(), Some(false)),
        Push("held after it", f(3, 2, 21), Some(true)), Job(23, 21),
        Raw(f(3, 0, 20)[6..].to_vec()), Load(23, 3, Some(2)),
    ])?;
    // ids wrap 120 -> 1 so id & 7 stays round robin; 8 queued is the limit: the 9th push takes the oldest's entry,
    // which then gets none rather than a wrong LUT
    let mix = [(3u8, 2usize), (5, 1), (4, 4), (1, 0)];
    let ids: Vec<u8> = (116..=120).chain(1..=4).collect();
    let mut ops = Vec::new();
    for (i, &id) in ids.iter().enumerate() {
        let (slot, k) = mix[i % 4];
        ops.extend([Push("burst", f(slot, k, id), None), Job(i as u32, id)]);
    }
    ops.push(Load(0, 3, None));
    for (i, _) in ids.iter().enumerate().skip(1) {
        let (slot, k) = mix[i % 4];
        ops.push(Load(i as u32, u32::from(slot), Some(k)));
    }
    run(&mut sc, "overflow", ops)
}

/// cmd 0x20 for `job` naming push `id` (cmd[0x32] [7:1]): ipc_unpack -> iq_ipc_ext -> link_bind -> slot commit;
/// only the link push state is kept, the rest of the scratch is restored
pub(super) fn lp_bind(e: &mut Emulator, job: u32, id: u8) -> Result<(), String> {
    let (regs, fp8, fp16) = (e.r, e.r32(EMU_FP + 8), e.r32(EMU_FP - 16));
    let si = e.sdram.iter().position(|r| r.base == SCRATCH_BASE).expect("scratch mapped");
    let before = e.sdram[si].data.clone();
    let (cmd_va, slot_va) = (0x8008_1000, 0x8008_1200);
    for i in 0..0x40 {
        e.w8(cmd_va + i, 0);
    }
    e.w8(cmd_va + 0x32, id << 1);
    e.w32(EMU_FP + 8, cmd_va);
    e.w32(EMU_FP - 16, 0);
    let saved = [0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    e.r[8..12].copy_from_slice(&saved);
    (e.r[4], e.r[5], e.r[14], e.r[15]) = (job, slot_va, EMU_FP, EMU_SP);
    let commit = Rc::new(Cell::new(None));
    let c = Rc::clone(&commit);
    e.set_handler(0x004D_CC48, move |em| { c.set(Some((em.r[4], em.r[5], em.r[15]))); em.rp });
    e.run(VA_IPC_UNPK_HOOK, 2_000)?;
    if commit.get() != Some((job, slot_va, EMU_SP)) || e.r[8..12] != saved || e.r[14] != EMU_FP {
        return Err(format!("cmd 0x20 job {job}: slot commit got {:x?}, r8..r11 {:#x?}", commit.get(), &e.r[8..12]));
    }
    let keep = [SCRATCH_LP_STATE..SCRATCH_LP_JOBID_END, SCRATCH_LP_ENT0..SCRATCH_LP_ENT_END];
    let mut after = before;
    for r in keep {
        let r = (r.start - SCRATCH_BASE) as usize..(r.end - SCRATCH_BASE) as usize;
        after[r.clone()].copy_from_slice(&e.sdram[si].data[r]);
    }
    e.sdram[si].data = after;
    e.w32(EMU_FP + 8, fp8);
    e.w32(EMU_FP - 16, fp16);
    e.r = regs;
    Ok(())
}

/// runs each frame through the link reply & exec hooks like the M5 link task; returns the replies, stops at F1 like the
/// M6M if `stop_at_have`
pub(super) fn lp_push(e: &mut Emulator, frames: &[Vec<u8>], stop_at_have: bool) -> Result<Vec<Vec<u8>>, String> {
    let regs = e.r;
    let mut replies = Vec::new();
    for f in frames {
        for (i, &b) in f[2..f.len() - 1].iter().enumerate() {
            e.w8(LINK_RX + i as u32, b);
        }
        e.w8(LINK_MSG, f[0]);
        e.w8(LINK_MSG + 1, f[1]);
        e.w8(LINK_MSG + 2, f[f.len() - 1]);
        e.w32(LINK_MSG + 4, LINK_RX);
        for va in [VA_SVC_REPLY, VA_SVC_EXEC] {
            e.r[4] = LINK_MSG;
            e.r[15] = EMU_SP;
            e.run(va, 100_000)?;
            if e.r[15] != EMU_SP || e.r[8..12] != regs[8..12] || e.r[14] != regs[14] {
                return Err(format!("link 0x6C @ {va:#x}: r8..r11/fp/sp not preserved ({:#x?}, fp={:#x}, sp={:#x})", &e.r[8..12], e.r[14], e.r[15]));
            }
            if va == VA_SVC_REPLY {
                let r: Vec<u8> = (0..e.r[4].min(64)).map(|i| e.r8(LINK_TX + i)).collect();
                if r.len() < 2 || r.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
                    return Err(format!("link 0x6C: bad reply {r:02x?}"));
                }
                replies.push(r);
            }
        }
        if stop_at_have && replies.last().is_some_and(|r| r[0] == LP_HAVE[0]) {
            break;
        }
    }
    e.r = regs;
    Ok(replies)
}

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

fn emu_base(s2: &[u8]) -> Emulator<'_> {
    let mut e = Emulator::new(s2, DELTA);
    e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
    e.r[14] = EMU_FP;
    e.r[15] = EMU_SP;
    e
}

fn set_memcpy(e: &mut Emulator) {
    e.set_handler(0x004A_201C, |em| {
        let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
        for i in 0..n {
            let b = em.r8(src + i);
            em.w8(dst + i, b);
        }
        em.rp
    });
}

fn read_ccmat(em: &Emulator) -> [i32; 9] {
    core::array::from_fn(|k| {
        let raw = em.r16(em.r[4] + 2 + (k as u32) * 2) as i32;
        if raw & 0x800 != 0 { raw - 4096 } else { raw }
    })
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
    if GUARDS
        .iter()
        .any(|&(va, _, fill)| e.sdram.iter().find(|r| r.base == va).expect("guard region mapped").data.iter().any(|&b| b != fill))
    {
        return Err("CRITICAL: M5Slave scratch touched PREVIEW, THUMB_Y, or RAW/RGB SDRAM!".into());
    }
    Ok(())
}

fn emu_out(e: &Emulator, planes: [usize; 3], img: &Ycc) -> Result<Ycc, String> {
    emu_check_guards(e)?;
    Ok(Ycc { w: img.w, h: img.h, p: planes.map(|k| e.sdram[k].data.clone()) })
}

/// runs 0x4D7222 hook as stock stage[4] caller does; `sd` is pushed over the link first, `engine = false` skips ycc pass
pub(super) fn run_driver(s2: &[u8], cm: u32, p1d: u32, img: &Ycc, sd: Option<&[u8]>, engine: bool) -> Result<Shot, String> {
    run_driver_with_options(s2, cm, p1d, img, sd, engine, None, 0, 3)
}

pub(super) fn run_driver_with_scratch(
    s2: &[u8],
    cm: u32,
    p1d: u32,
    img: &Ycc,
    sd: Option<&[u8]>,
    engine: bool,
    scratch: Option<&[u8]>,
) -> Result<Shot, String> {
    run_driver_with_options(s2, cm, p1d, img, sd, engine, scratch, 0, 3)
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
    job: u32,
) -> Result<Shot, String> {
    let (mut e, planes, si) = emu_job(s2, img);
    if let Some(bytes) = scratch {
        e.sdram[si].data.copy_from_slice(bytes);
    }
    for (i, va) in IMG_VA.into_iter().enumerate() {
        e.w32(EMU_FP - 168 + 4 * i as u32, va);
    }
    e.w32(EMU_FP + 8, job);
    e.w32(EMU_FP - 52, 1);
    e.r[4] = job;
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
        lp_push(&mut e, &lp_frames(cm.wrapping_sub(190) as u8, file, 1), true)?;
        lp_bind(&mut e, job, 1)?;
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
    if ldc_arg != Some(job) || e.r[4] != is_wide || e.r[14] != EMU_FP || e.r[15] != EMU_SP || e.r[8..12] != saved {
        return Err(format!(
            "cm={cm} p1d={p1d:#x}: 0x4D7222 ABI mismatch (ldc={ldc_arg:?} r4={} fp={:#x} sp={:#x} r8..11={:#x?})",
            e.r[4], e.r[14], e.r[15], &e.r[8..12]
        ));
    }
    let exp_crop = (p1d >> 8) & 7;
    if e.r32(SCRATCH_CROP_MODE) != exp_crop {
        return Err(format!("cm={cm} p1d={p1d:#x}: SCRATCH_CROP_MODE={} != {exp_crop}", e.r32(SCRATCH_CROP_MODE)));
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

fn bind_frame(e: &mut Emulator, img: &Ycc, ctx: &[u32; 24]) {
    let planes_and_dims = [IMG_VA[0], IMG_VA[1], IMG_VA[2], img.w, img.h, img.w, img.w / 2];
    for (i, v) in planes_and_dims.into_iter().chain(ctx[7..].iter().copied()).enumerate() {
        e.w32(EMU_CTX + 4 * i as u32, v);
    }
    e.r[4] = EMU_CTX;
}

/// runs a captured full-frame post-pass (`VA_NEG_INV_SUB` or `VA_STR_SEPIA_SCALE`) on `img`
pub(super) fn run_post(s2: &[u8], post: &PostCall, img: &Ycc) -> Result<(Ycc, u64, [u64; 3]), String> {
    let (mut e, planes, si) = emu_job(s2, img);
    e.sdram[si].data.copy_from_slice(&post.scratch);
    let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
    e.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].copy_from_slice(&post.cpu_sram_t01);
    bind_frame(&mut e, img, &post.ctx);
    e.r[5] = post.arg_r5;
    let steps = e.run(post.va, EMU_STEPS)?;
    if e.r[15] != EMU_SP {
        return Err(format!("post-pass {:#08x} stack imbalance", post.va));
    }
    Ok((emu_out(&e, planes, img)?, steps, e.mem))
}

/// runs ycc engine on `img` w/ captured driver ctx & scratch (planes, dims & strides rebound to `img`)
pub(super) fn run_engine(s2: &[u8], call: &EngineCall, img: &Ycc) -> Result<(Ycc, u64, [u64; 3]), String> {
    let (mut e, planes, si) = emu_job(s2, img);
    e.sdram[si].data.copy_from_slice(&call.scratch);
    let t01_off = (CPU_SRAM_T01_BASE - dp2m_emu::fr80::CPU_SRAM_BASE) as usize;
    e.cpu_sram[t01_off..t01_off + CPU_SRAM_T01_LEN].copy_from_slice(&call.cpu_sram_t01);
    let toner_off = (SCRATCH_TONER_BUF - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[toner_off..toner_off + 512].copy_from_slice(&call.toner_sram);
    let sc_off = (SCRATCH_SAK_CACHE_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[sc_off..sc_off + SCRATCH_SAK_CACHE_LEN].copy_from_slice(&call.sak_cache_sram);
    let sv_off = (SCRATCH_SAK_VERTS_SRAM - dp2m_emu::fr80::WORK_SRAM_BASE) as usize;
    e.work_sram[sv_off..sv_off + SCRATCH_SAK_VERTS_LEN].copy_from_slice(&call.sak_verts_sram);
    bind_frame(&mut e, img, &call.ctx);
    let steps = e.run(VA_YCC_SUB, EMU_STEPS)?;
    if e.r[15] != EMU_SP {
        return Err(format!("ycc engine stack imbalance (fx={})", call.ctx[7]));
    }
    Ok((emu_out(&e, planes, img)?, steps, e.mem))
}

fn toner_rgb(s2: &[u8], rom_off: usize, s: usize, y: u8) -> [u8; 3] {
    let a = EFFECT_ALPHA_Q8[s] as i32;
    let dcb_raw = i32::from(s2[rom_off + 2 * usize::from(y)] as i8);
    let dcr_raw = i32::from(s2[rom_off + 2 * usize::from(y) + 1] as i8);
    let dcb = if s == 0 { dcb_raw } else { ((a * dcb_raw + 128) >> 8).clamp(-127, 127) };
    let dcr = if s == 0 { dcr_raw } else { ((a * dcr_raw + 128) >> 8).clamp(-127, 127) };
    let y = i32::from(y);
    [
        y + ((359 * dcr + 128) >> 8),
        y - ((88 * dcb + 183 * dcr + 128) >> 8),
        y + ((454 * dcb + 128) >> 8),
    ]
    .map(|v| v.clamp(0, 255) as u8)
}

/// verify per-channel HW toner expansion and/or linear-light DR200/DR400 1D LUT commit
fn verify_lut1d_commit(
    s2: &[u8],
    via_mcas: bool,
    cm: u32,
    s: usize,
    dr_shift: u32,
    dr_table: Option<&[u16; 4096]>,
) -> Result<(), String> {
    const LUT: u32 = 0x8008_2000;
    const RGB: [u32; 3] = [0x8010_5000, 0x8010_6000, 0x8010_7000];
    const LOAD_RGB: [(u32, u32, u32); 4] = [
        (1, RGB[0], 0x0800), (2, RGB[1], 0x0800), (3, RGB[2], 0x0800), (0, RGB[1], 0x0800),
    ];
    let lut: [u8; 4096] = std::array::from_fn(|i| (i ^ (i >> 4)) as u8);
    let mut e = emu_base(s2);
    let saved = [0x1000, 0xCAFE_0007, 0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    for (i, &b) in lut.iter().enumerate() {
        e.w8(LUT + i as u32, b);
    }
    e.w32(SCRATCH_STRENGTH, s as u32);
    e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | (dr_shift << 6));

    let writes = Rc::new(RefCell::new(Vec::new()));
    let (gma, loads) = (Rc::clone(&writes), Rc::clone(&writes));
    e.set_handler(0x004B_2BC6, move |em| {
        gma.borrow_mut().push((em.r[4], 0, 0));
        em.rp
    });
    e.set_handler(0x004B_3546, move |em| {
        loads.borrow_mut().push((em.r[4], em.r[5], em.r[6]));
        em.rp
    });
    if via_mcas {
        e.w32(EMU_FP + 16, 1);
        e.r[4] = 0;
        e.r[5] = LUT;
        e.r[6] = 0x1000;
        e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 1; em.rp });
        set_memcpy(&mut e);
        e.set_handler(0x004B_2088, |em| em.rp);
        e.run(VA_MCAS_HOOK, 600_000)?;
    } else {
        e.r[6..12].copy_from_slice(&saved);
        e.r[4] = cm;
        e.r[5] = LUT;
        e.run(VA_IQ_LUT1D_COMMIT, 150_000)?;
        if e.r[6..12] != saved {
            return Err(format!("iq_lut1d_commit dr={dr_shift} cm={cm} clobbered r6..11"));
        }
    }
    if e.r[15] != EMU_SP {
        return Err(format!("lut1d commit cm={cm} str={s} dr={dr_shift} SP unbalanced"));
    }

    let remapped = if dr_table.is_some() { SCRATCH_DR_LUT1D } else { LUT };
    let toner = match cm {
        151..=190 => Some(va_off(VA_BW_TONER_40 + (cm - 151) * 512)),
        c if (u32::from(PACKED_DUOTONE0)..=u32::from(PACKED_DUOTONE_END)).contains(&c) => {
            Some(va_off(VA_FP_TONER + (c - u32::from(PACKED_DUOTONE0)) * 512))
        }
        _ => None,
    };
    let shared = toner.is_none();
    let load_shared = [(0, remapped, 0x0800)];
    let expected_loads = if shared { &load_shared[..] } else { &LOAD_RGB[..] };
    let writes = writes.borrow();
    if writes.first() != Some(&(u32::from(shared), 0, 0)) || writes.get(1..) != Some(expected_loads) {
        return Err(format!("lut1d commit cm={cm} str={s} dr={dr_shift}: writes {writes:?}"));
    }
    for (i, &original) in lut.iter().enumerate() {
        let y = dr_table.map_or(original, |tbl| lut[usize::from(tbl[i])]);
        let idx = i as u32;
        if e.r8(remapped + idx) != y || e.r8(LUT + idx) != original {
            return Err(format!("lut1d commit cm={cm} dr={dr_shift}: remap mismatch at {i}"));
        }
        if let Some(off) = toner {
            let color = toner_rgb(s2, off, s, y);
            for (ch, (base, exp)) in RGB.into_iter().zip(color).enumerate() {
                if e.r8(base + idx) != exp {
                    return Err(format!("lut1d toner cm={cm} str={s} dr={dr_shift} ch={ch}[{i}]: {} != {exp}", e.r8(base + idx)));
                }
            }
        }
    }
    Ok(())
}

pub fn verify_m5(s2: &[u8]) -> Result<(), String> {
    if s2.len() < CHECKSUM_END {
        return Err(format!("Firm.bin too short ({} B < {CHECKSUM_END:#x})", s2.len()));
    }

    // boundary modes covering every table class across matrix, lutsel, & MCAS hooks
    let boundary_cms: &[u32] = &[
        1, 3, 4, 8, 9, 13, 14, 17, 19, 23, 150, 151, 190, 191, 198, 199, 214, 215, 219, 220, 223, 224, 225, 232, 233,
    ];
    for cs_val in [1u32, 2u32] {
        for &(va_cs, orig) in &[(VA_CS_SET_HOOK, 0x0049_7674), (VA_CS_EXF_HOOK, 0x004D_4FF4)] {
            let mut e = emu_base(s2);
            e.r[4] = (3 << 5) | (4 << 2) | cs_val;
            let got = Rc::new(Cell::new(0u32));
            let gc = Rc::clone(&got);
            e.set_handler(orig, move |em| { gc.set(em.r[4]); em.rp });
            e.run(va_cs, 200)?;
            if got.get() != cs_val {
                return Err(format!("CS mask @ {va_cs:#x} failed: {} != {cs_val}", got.get()));
            }
        }

        for r in par_map(boundary_cms, |&cm| -> Result<(), String> {
            let mut e = emu_base(s2);
            e.w32(EMU_FP + 12, cm);
            for k in 0..9 {
                e.w16(0x8000_CC44 + k * 2, if k == 0 || k == 4 || k == 8 { 0x0080 } else { 0 });
            }
            let tag = Rc::new(Cell::new(0u32));
            let (t1, t1c, t2) = (Rc::clone(&tag), Rc::clone(&tag), Rc::clone(&tag));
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
            if e.r[15] != EMU_SP || tag.get() != exp {
                return Err(format!("matrix mode {cm} failed (got {:#x}, expected {exp:#x})", tag.get()));
            }

            let mut e = emu_base(s2);
            e.w32(0x8000_1B88, cs_val);
            e.r[5] = cm;
            let hit_stock = Rc::new(Cell::new(0u32));
            let hs = Rc::clone(&hit_stock);
            e.set_handler(0x0049_50E0, move |em| { hs.set(em.r[5] + 1); em.rp });
            e.run(VA_LUTSEL_HOOK, 200_000)?;
            if cm <= 8 || cm == u32::from(PACKED_TRUE_MONO) {
                let want_r5 = if cm == u32::from(PACKED_TRUE_MONO) { 2 } else { cm };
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
                if e.r[15] != EMU_SP || e.r[4] != SCRATCH_LUT1D_BUF {
                    return Err(format!("lutsel({cm}, cs={cs_val}): r4={:#x} sp={:#x}", e.r[4], e.r[15]));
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
                let mut e = emu_base(s2);
                e.r[5] = STOCK_STD_LUT;
                e.w32(EMU_FP + 16, 1);
                e.w32(0x8000_1B88, cs_val);
                let sentinel: [u8; 18] = core::array::from_fn(|i| (0x11 + i) as u8);
                for (i, &b) in sentinel.iter().enumerate() {
                    e.w8(0x8001_2E46 + i as u32, b);
                }
                let mcas_src = Rc::new(Cell::new(0u32));
                let shadow_ok = Rc::new(Cell::new(false));
                let (ms, so) = (Rc::clone(&mcas_src), Rc::clone(&shadow_ok));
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
                if e.r[15] != EMU_SP || !shadow_ok.get() || mcas_src.get() != exp_m {
                    return Err(format!("MCAS mode {cm} cs={cs_val} no_paper={no_paper:#x} failed"));
                }
            }
            Ok(())
        }) {
            r?;
        }
    }

    // IPC unpack across stock/film/flat/crop/fx combinations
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
        let mut e = emu_base(s2);
        let (cmd_va, slot_va) = (0x8008_1000, 0x8008_1200);
        let p1d = np_v | (fill_v << 5) | (fx_v << 2) | cs_v;
        let exp_p1d = p1d | (crop_v << 8) | (gl_v << 11) | (hl_v << 13);
        let cmd0c = ((hl_v << 6) | (gl_v << 4) | (crop_v << 1) | u32::from(cs_v == 2)) as u8;
        e.w8(cmd_va + 5, cm_v as u8);
        e.w8(cmd_va + 6, p1d as u8);
        e.w8(cmd_va + 0x0C, cmd0c);
        e.w32(slot_va + 0x150, 3);
        e.w32(slot_va + 0x14C, cs_v);
        e.w32(EMU_FP + 8, cmd_va);
        e.r[4] = 5;
        e.r[5] = slot_va;
        e.set_handler(0x004D_CC48, |em| em.rp);
        e.run(VA_IPC_UNPK_HOOK, 500)?;
        let exp_cm = if cm_v < 9 { 3 } else { cm_v };
        if e.r32(slot_va + 0x150) != exp_cm || e.r32(slot_va + 0x14C) != exp_p1d {
            return Err(format!("IPC unpack failed for cm={cm_v} p1d={p1d:#x} crop={crop_v} gl={gl_v} hl={hl_v}"));
        }
    }

    // EXIF CS/dim cleanup & HW JPEG jcfg crop hook across CROP_SIZES x modes 0..=6
    for &(orig_w, orig_h) in &CROP_SIZES {
        for crop_v in 0..=6u32 {
            let cs_v = if crop_v % 2 == 0 { 1u32 } else { 2u32 };
            let [cx, cy, exp_w, exp_h] = crop_rect(orig_w, orig_h, crop_v).unwrap_or([0, 0, orig_w, orig_h]);

            let mut e = emu_base(s2);
            let p1d = (crop_v << 8) | (3 << 5) | cs_v;
            for base in [0x8008_1200u32, 0x8008_1300] {
                e.w32(base + 0x94, p1d);
                e.w16(base + 4, orig_w);
                e.w16(base + 6, orig_h);
            }
            e.w32(EMU_FP + 20, 0x8008_1300);
            e.r[4] = 0x8008_1200;
            e.set_handler(0x0051_2E30, |em| em.rp);
            e.run(VA_EXIF_CS_HOOK, 1000)?;
            if e.r[15] != EMU_SP
                || e.r32(0x8008_1294) != cs_v
                || e.r32(0x8008_1394) != cs_v
                || e.r16(0x8008_1204) != exp_w
                || e.r16(0x8008_1206) != exp_h
                || e.r16(0x8008_1304) != exp_w
                || e.r16(0x8008_1306) != exp_h
            {
                return Err(format!("EXIF CS/dim hook failed for {orig_w}x{orig_h} crop={crop_v}"));
            }

            let mut e = emu_base(s2);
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
            let hit = Rc::new(Cell::new(false));
            let hc = Rc::clone(&hit);
            e.set_handler(SYM_HW_JPEG_RUN, move |em| {
                hc.set(em.r[4] == jcfg_va && em.r[5] == 0x00A0_0000 && em.r[15] == EMU_SP);
                em.rp
            });
            e.run(VA_CROP_ENC_HOOK, 1000)?;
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
            if cx % 32 != 0 || exp_w % 32 != 0 || exp_h % 16 != 0 {
                return Err(format!("crop_enc alignment violation for {orig_w}x{orig_h} crop={crop_v}"));
            }
        }
    }

    // 640x480 preview matte hook across crop_mode 0..=6
    for crop_v in 0..=6u32 {
        let mut e = emu_base(s2);
        let planes_va = 0x8008_2200;
        let (py, pcb, pcr) = (0x80FB_0000u32, 0x80FF_B000u32, 0x8102_0800u32);
        e.w32(planes_va, py);
        e.w32(planes_va + 4, pcb);
        e.w32(planes_va + 8, pcr);
        e.w32(EMU_FP + 8, 3);
        e.r[4] = planes_va;
        e.r[5] = 0;
        let stock_hit = Rc::new(Cell::new(false));
        let sh = Rc::clone(&stock_hit);
        e.set_handler(SYM_PREV_BARS, move |em| {
            sh.set(em.r[4] == planes_va && em.r[5] == 0);
            em.rp
        });
        e.set_handler(SYM_GET_JOB_1D, move |em| { em.r[4] = 1 | (crop_v << 8); em.rp });
        let rects = Rc::new(RefCell::new(Vec::<(u32, u32, u32, u32, u32)>::new()));
        let rc = Rc::clone(&rects);
        e.set_handler(SYM_MEMSET_RECT, move |em| {
            rc.borrow_mut().push((em.r[4], em.r[5], em.r[6], em.r[7], em.r32(em.r[15])));
            em.rp
        });
        e.run(VA_CROP_PREV_HOOK, 2000)?;
        let got = rects.borrow();
        let exp_count = if crop_v != 0 { 6 } else { 0 };
        if !stock_hit.get() || e.r[15] != EMU_SP || got.len() != exp_count {
            return Err(format!("crop_prev hook failed for crop={crop_v} (rects={})", got.len()));
        }
        if crop_v != 0 {
            let (rw, rh, off) = match crop_v {
                1 => (640, 106, 374 * 640),
                2 => (640, 64, 416 * 640),
                3 => (114, 480, 526),
                4 => (76, 480, 564),
                5 => (40, 480, 600),
                _ => (26, 480, 614),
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
                return Err(format!("crop_prev rects mismatch for crop={crop_v}: {:?} != {exp:?}", *got));
            }
            for &(orig_w, orig_h) in &CROP_SIZES {
                let [cx, cy, cw, ch] = crop_rect(orig_w, orig_h, crop_v).expect("valid crop_v");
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

    // 0x4D7222 ABI: is_wide in {0, 1} across fast_stock bypass & do_work (incl. 0x0E700 wide offset)
    let img = Ycc::synth(64, 32);
    for is_wide in [0u32, 1u32] {
        let bypass = run_driver_with_options(s2, 3, (2 << 8) | 1, &img, None, false, None, is_wide, 3)?;
        if bypass.call.is_some() {
            return Err(format!("fast_stock bypass ran ycc engine for is_wide={is_wide}"));
        }
        let work = run_driver_with_options(s2, COLOR_TEST_MODE, (1 << 2) | 1, &img, None, false, None, is_wide, 3)?;
        let c = work.call.ok_or("0x4D7222 ABI check: expected ycc call")?;
        let (exp_y, exp_cb, exp_cr, exp_ys) = if is_wide == 1 {
            (IMG_VA[0] + 0x0E700, IMG_VA[1] + 0x07380, IMG_VA[2] + 0x07380, img.w + 32)
        } else {
            (IMG_VA[0], IMG_VA[1], IMG_VA[2], img.w)
        };
        if c.ctx[0] != exp_y || c.ctx[1] != exp_cb || c.ctx[2] != exp_cr || c.ctx[5] != exp_ys || c.ctx[6] != exp_ys / 2 {
            return Err(format!("0x4D7222 is_wide={is_wide} plane/stride mismatch: {:?}", &c.ctx[..7]));
        }
    }

    // full-width capture (80x53 pyramid grids), then every fx combo over a 4704x8 strip
    let (big, strip) = (Ycc::synth(FULL_W, FULL_H), Ycc::synth(FULL_W, 8));
    let cm_c = COLOR_TEST_MODE;
    let flat_cm = u32::from(PACKED_NEG_FLAT0);
    if run_driver(s2, flat_cm, 0x80 | 1, &big, None, false)?.call.is_some() {
        return Err("flat scan (0x80) with fx=0/fill=0 did not bypass ycc engine".into());
    }
    let raw_neg_only = run_driver(s2, flat_cm, 0x80 | (1 << 2) | 1, &img, None, true)?;
    if raw_neg_only.call.is_some() || raw_neg_only.out.as_ref() == Some(&img) {
        return Err("raw negative (0x80 | fx_b0) must bypass ycc engine and invert planes".into());
    }
    let np_ctx = run_driver(s2, flat_cm, 0x80 | (3 << 2) | 1, &big, None, false)?
        .call
        .ok_or("raw negative + grain did not invoke ycc engine")?
        .ctx;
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
        let (out, steps, mem) = run_engine(s2, &c, &strip)?;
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

    // cropped spatial ROI across crop_mode 1..=6 at 4704x3136
    for crop_v in 1..=6u32 {
        let c = run_driver(s2, cm_c, (crop_v << 8) | (1 << 5) | (7 << 2) | 1, &big, None, false)?
            .call
            .ok_or("cropped 4704x3136: no ycc pass")?;
        let [cx, cy, cw, ch] = crop_rect(FULL_W as u16, FULL_H as u16, crop_v).expect("valid crop_v");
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

    // targeted stage matrix: 4 mode classes x 8 fx (covering every fx bit, fill 0..3, cs 1..2)
    let mut sd = vec![0u8; D2ML_LEN];
    sd[..16].copy_from_slice(b"D2ML\x01\x1E\x00\x50\x02verify\0");
    let lo = va_off(VA_LUT3D_SRGB + 5 * LUT3D_STRIDE as u32);
    sd[0x10..0x10 + 4131].iter_mut().zip(&s2[lo..lo + 4131]).for_each(|(d, &s)| *d = s ^ 0x80);
    let jobs: [(u32, u32, u32); 4] = [(3, 1, 0), (cm_c, 2, 1), (BW_TEST_MODE, 1, 2), (191, 2, 3)];
    let mut runs = 0;
    for r in par_map(&jobs, |&(cm, cs, fill)| -> Result<usize, String> {
        let meta: [u8; 4] = match cm {
            191.. => [sd[5].min(64), sd[6], sd[7], sd[8]],
            9.. => s2[va_off(VA_MODE_META + (cm - 9) * 4)..][..4].try_into().expect("4-byte meta"),
            _ => [28, 0, 64, 0],
        };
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
            let work = lut_on || grain_on || halo_on || fill != 0;
            match &shot.call {
                Some(c) if work => {
                    let got = (c.ctx[7], c.ctx[8], c.ctx[9], c.ctx[10], grain_on.then_some(c.ctx[12]), c.ctx[19] != 0, c.ctx[20] != 0);
                    let exp = (fx, fill, if lut_on { lut } else { 0 }, 0u32, grain_on.then_some(meta[0] as u32), halo_on, fill != 0);
                    if got != exp {
                        return Err(format!("{tag}: ctx {got:?} != {exp:?}"));
                    }
                }
                None if !work => {}
                _ => return Err(format!("{tag}: ycc pass {} != expected {work}", shot.call.is_some())),
            }
            for (bit, on) in [(1, lut != 0), (2, meta[0] != 0), (4, meta[2] != 0)] {
                if fx & bit == 0 && (shots[(fx | bit) as usize].out != shot.out) != on {
                    return Err(format!("{tag}: fx bit {bit} {} the output", if on { "did not change" } else { "changed" }));
                }
            }
        }
        Ok(shots.len())
    }) {
        runs += r?;
    }

    verify_lut_push(s2)?;

    // adjustable grain/halation levels (Auto/Low/Med/High) + grain_amp==0 fast bypass
    let fx_lvls = &s2[va_off(VA_FX_LEVELS)..va_off(VA_FX_LEVELS) + 8];
    let cm_meta: [u8; 4] = s2[va_off(VA_MODE_META + (cm_c - 9) * 4)..][..4].try_into().expect("4-byte meta");
    for lvl in 0..4u32 {
        let exp_g = if lvl == 0 { cm_meta[0] } else { fx_lvls[lvl as usize] };
        let exp_h = if lvl == 0 { cm_meta[2] } else { fx_lvls[4 + lvl as usize] };
        let c = run_driver(s2, cm_c, (lvl << 13) | (lvl << 11) | (6 << 2) | 1, &img, None, false)?
            .call
            .ok_or("fx level test did not invoke ycc engine")?;
        let exp_env = VA_GRAIN_ENVS + u32::from(cm_meta[1]) * 256;
        let exp_cd = u32::from(cm_meta[1] != 2);
        if c.ctx[11] != exp_env
            || c.ctx[12] != u32::from(exp_g)
            || c.ctx[13] != exp_cd
            || c.ctx[14] != u32::from(exp_h)
            || c.ctx[15] != u32::from(cm_meta[3])
        {
            return Err(format!("fx level {lvl} mismatch: {:?}", &c.ctx[11..16]));
        }
    }
    let mut sd_zero = sd.clone();
    sd_zero[5] = 0;
    let g0_auto = run_driver(s2, 191, (2 << 2) | 1, &img, Some(&sd_zero), true)?;
    if g0_auto.call.is_some() || g0_auto.out.as_ref() != Some(&img) {
        return Err("grain_amp==0 Auto must skip ycc engine and leave output unchanged".into());
    }
    let g0_ctx = run_driver(s2, 191, (1 << 5) | (2 << 2) | 1, &img, Some(&sd_zero), false)?
        .call
        .ok_or("grain_amp==0 + fill=1 must invoke ycc engine")?
        .ctx;
    if g0_ctx[7] & 2 != 0 {
        return Err(format!("grain_amp==0 + fill=1 must clear ctx.fx bit 1 (got fx={})", g0_ctx[7]));
    }
    let g0_low_ctx = run_driver(s2, 191, (1 << 11) | (2 << 2) | 1, &img, Some(&sd_zero), false)?
        .call
        .ok_or("grain_amp==0 + Low override must invoke ycc engine")?
        .ctx;
    if g0_low_ctx[12] != u32::from(fx_lvls[1]) || g0_low_ctx[7] & 2 == 0 {
        return Err(format!("grain Low override on zero-amp stock failed: ctx.fx={} amp={}", g0_low_ctx[7], g0_low_ctx[12]));
    }

    // raw negative C-41 endpoints, B&W silver ramp, & halation-before-inversion check
    let flat_pos = run_driver(s2, flat_cm, 0x80 | 1, &img, None, true)?;
    if flat_pos.call.is_some() || flat_pos.out.as_ref() != Some(&img) {
        return Err("Flat Scan must stay positive and bypass ycc engine".into());
    }
    let mut patch = Ycc { w: 32, h: 32, p: [vec![128; 32 * 32], vec![128; 16 * 32], vec![128; 16 * 32]] };
    for r in 0..32 {
        patch.p[0][r * 32] = 0;
        patch.p[0][r * 32 + 1] = 0;
        patch.p[0][r * 32 + 2] = 255;
        patch.p[0][r * 32 + 3] = 255;
    }
    let raw_col = run_driver(s2, flat_cm, 0x80 | (1 << 2) | 1, &patch, None, true)?;
    let raw_col_out = raw_col.out.as_ref().ok_or("Color Raw Negative missing output")?;
    if raw_col.call.is_some()
        || raw_col_out.p[0][0] < 160
        || raw_col_out.p[1][0] >= 115
        || raw_col_out.p[2][0] <= 145
        || raw_col_out.p[0][2] > 24
    {
        return Err("Color Raw Negative bypass or endpoints mismatch".into());
    }
    let raw_bw = run_driver(s2, u32::from(PACKED_BW_FLAT0), 0x80 | (1 << 2) | 1, &patch, None, true)?;
    let raw_bw_out = raw_bw.out.as_ref().ok_or("B&W Raw Negative missing output")?;
    if raw_bw.call.is_some() || raw_bw_out.p[0][0] != 240 || raw_bw_out.p[0][2] != 16 || raw_bw_out.p[1][0] != 128 || raw_bw_out.p[2][0] != 128 {
        return Err("B&W Raw Negative bypass or endpoints mismatch".into());
    }
    let raw_base = run_driver(s2, flat_cm, 0x80 | (1 << 2) | 1, &img, None, true)?;
    let raw_halo = run_driver(s2, flat_cm, 0x80 | (5 << 2) | 1, &img, None, true)?;
    let halo_ctx = raw_halo.call.ok_or("Raw Negative + Halation did not invoke ycc engine")?.ctx;
    let rb_out = raw_base.out.as_ref().ok_or("Raw Negative missing output")?;
    let rh_out = raw_halo.out.as_ref().ok_or("Raw Negative + Halation missing output")?;
    let min_dy = rh_out.p[0].iter().zip(&rb_out.p[0]).map(|(&a, &b)| a as i32 - b as i32).min().unwrap_or(0);
    if halo_ctx[7] != 4 || halo_ctx[9] != 0 || min_dy > -4 {
        return Err(format!("Raw Negative + Halation mismatch: fx={} min_dy={min_dy}", halo_ctx[7]));
    }

    verify_color_effect_m5(s2, &img, &sd)?;
    verify_iq_hooks(s2)?;
    verify_spatial_gain_vignette(s2)?;
    verify_afn_disabled(s2)?;

    println!(
        "  [VERIFY M5Slave] {} boundary modes (/{}) x 2 CS, signed CCMatrix, IPC/EXIF, AFN disabled, 4704x3136 pyramid ({} insns), 4704x8 fx 0..7 (fx=7 fill=1: {} insns, {} SDRAM/pair), {} stage runs, fx levels + raw neg + color effect + zero-collision 0x80100000: PASS",
        boundary_cms.len(), PACKED_MAX, pyr_steps, full_fx.0, full_fx.1, runs
    );
    Ok(())
}

fn verify_afn_disabled(s2: &[u8]) -> Result<(), String> {
    let mut e = emu_base(s2);
    e.map_sdram(0x8012_0000, 0x60000);
    let src = [0x8200_0000, 0x8300_0000, 0x8380_0000];
    let saved = [0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    e.r[8..12].copy_from_slice(&saved);
    e.w32(EMU_FP + 8, 3);
    e.w32(EMU_FP - 52, 5);
    for (i, &va) in src.iter().enumerate() {
        e.w32(EMU_FP - 168 + 4 * i as u32, va);
    }
    e.w16(0x5000_000A, 0xF35F);
    e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 0; em.rp });
    e.run(VA_AFN_HOOK, 1000)?;
    if e.afn_stats() != (0, 0)
        || e.r16(0x5000_000A) != 0xF35F
        || (0..3).any(|i| e.r32(EMU_FP - 168 + 4 * i as u32) != src[i])
        || e.r[8..12] != saved
    {
        return Err("AFN disabled path touched MMIO, clock, plane pointers, or callee-saved registers".into());
    }
    Ok(())
}

fn verify_color_effect_m5(s2: &[u8], img: &Ycc, sd: &[u8]) -> Result<(), String> {
    type DispatchRes = (u8, [u32; 3], Option<[i32; 9]>);

    // ipc_unpack + str_cs_set round-trip on boundary strengths
    for &(s, b_bit, cs_val) in &[(0u32, 0u32, 1u32), (1, 1, 1), (5, 0, 2), (10, 1, 2)] {
        let mut e = emu_base(s2);
        let (cmd, job, slot) = (0x8008_1000u32, 0x8008_1200u32, 0x8008_2000u32);
        e.r[5] = slot;
        e.w32(EMU_FP + 8, cmd);
        e.w32(EMU_FP - 16, job);
        e.w8(cmd + 5, 23);
        e.w8(cmd + 6, cs_val as u8);
        e.w8(cmd + 0x0C, 0x05);
        e.w8(cmd + 0x23, ((s << 4) | b_bit) as u8);
        e.w8(job + 0x15, ((s << 4) | b_bit) as u8);
        let committed = Rc::new(Cell::new(0u32));
        let cc = Rc::clone(&committed);
        e.set_handler(0x004D_CC48, move |em| { cc.set(1); em.rp });
        e.run(VA_IPC_UNPK_HOOK, 500)?;
        let masked_b = e.r8(job + 0x15) as u32;
        let packed_slot = e.r32(slot + 0x14C);
        if committed.get() != 1 || masked_b != b_bit || ((packed_slot >> 15) & 0xF) != s {
            return Err(format!("ipc_unpack strength s={s} b={b_bit}: job[+0x15]={masked_b} slot={packed_slot:#x}"));
        }

        let mut e2 = emu_base(s2);
        e2.r[4] = packed_slot;
        let got_cs = Rc::new(Cell::new(0u32));
        let gc = Rc::clone(&got_cs);
        e2.set_handler(0x0049_7674, move |em| { gc.set(em.r[4]); em.rp });
        e2.run(VA_CS_SET_HOOK, 500)?;
        if got_cs.get() != cs_val || e2.r32(SCRATCH_STRENGTH) != s {
            return Err(format!("str_cs_set s={s} cs={cs_val}: got cs={} str={}", got_cs.get(), e2.r32(SCRATCH_STRENGTH)));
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
    let mul_q10 = |a: &[i16; 9], b: &[i16; 9]| -> [i32; 9] {
        core::array::from_fn(|idx| {
            let (i, j) = (idx / 3, idx % 3);
            let s = (a[i * 3] as i32 * b[j] as i32 + a[i * 3 + 1] as i32 * b[3 + j] as i32 + a[i * 3 + 2] as i32 * b[6 + j] as i32 + 512) >> 10;
            s.clamp(-2047, 2047)
        })
    };
    let run_matrix = |cm: u32, strength: u32| -> Result<(u8, Option<[i32; 9]>), String> {
        let mut e = emu_base(s2);
        e.w32(EMU_FP + 12, cm);
        e.w32(SCRATCH_STRENGTH, strength);
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let got: Rc<RefCell<Option<[i32; 9]>>> = Rc::new(RefCell::new(None));
        let hit_stock = Rc::new(Cell::new(0u8));
        let (gc, hs, hsc) = (Rc::clone(&got), Rc::clone(&hit_stock), Rc::clone(&hit_stock));
        e.set_handler(0x0053_BEF0, move |em| { hs.set(1); em.rp });
        e.set_handler(0x0053_C178, move |em| { hsc.set(2); em.rp });
        e.set_handler(0x004B_1F20, move |em| { *gc.borrow_mut() = Some(read_ccmat(em)); em.rp });
        e.run(VA_MATRIX_HOOK, 20_000)?;
        let res = *got.borrow();
        if e.r[15] != EMU_SP || (hit_stock.get() != 0 && res.is_some()) {
            return Err(format!("hook_matrix ABI error for cm={cm} str={strength}"));
        }
        Ok((hit_stock.get(), res))
    };

    for cm in 1u32..=3 {
        for s in [0u32, 5, 10] {
            if run_matrix(cm, s)? != (1, None) {
                return Err(format!("stock cm={cm} str={s} should delegate to 0x53BEF0"));
            }
        }
    }

    // caller-level dispatcher check from stock entry 0x4D3748 covering cm=4..=8 & cm=1/223
    let run_dispatcher = |cs: u32, cm: u32, arg2: u32, strength: u32| -> Result<DispatchRes, String> {
        let mut e = emu_base(s2);
        e.r[4] = cs;
        e.r[5] = cm;
        e.r[6] = arg2;
        e.w32(SCRATCH_STRENGTH, strength);
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let target = Rc::new(Cell::new(0u8));
        let regs = Rc::new(Cell::new([0u32; 3]));
        let got: Rc<RefCell<Option<[i32; 9]>>> = Rc::new(RefCell::new(None));
        let reached_join = Rc::new(Cell::new(false));
        let (t1, r1, t2, r2, t3, g3, rj) = (
            Rc::clone(&target), Rc::clone(&regs), Rc::clone(&target), Rc::clone(&regs), Rc::clone(&target), Rc::clone(&got), Rc::clone(&reached_join),
        );
        e.set_handler(0x0053_BEF0, move |em| { t1.set(1); r1.set([em.r[4], em.r[5], em.r[6]]); em.rp });
        e.set_handler(0x0053_C178, move |em| { t2.set(2); r2.set([em.r[4], em.r[5], em.r[6]]); em.rp });
        e.set_handler(0x004B_1F20, move |em| { t3.set(3); *g3.borrow_mut() = Some(read_ccmat(em)); em.rp });
        e.set_handler(0x004D_378A, move |em| { rj.set(true); em.r32(em.r[14] + 4) });
        e.run(0x004D_3748, 20_000)?;
        if !reached_join.get() || e.r[14] != 0x8008_00EC || e.r[15] != 0x8008_00D8 {
            return Err(format!("0x4D3748 dispatcher frame/SP corrupt for cm={cm} str={strength}"));
        }
        Ok((target.get(), regs.get(), *got.borrow()))
    };

    for cm in 4u32..=8 {
        let (tgt, regs, committed) = run_dispatcher(1, cm, 0x2A, 0)?;
        if tgt != 2 || regs != [1, cm, 0x2A] || committed.is_some() {
            return Err(format!("0x4D3748 cm={cm} str=0 expected 0x53C178, got tgt={tgt} regs={regs:?}"));
        }
        for s in [5u32, 10] {
            let exp = mul_q10(&cc_real, &ref_blend_cmcm(&STOCK_CMCM_Q10[(cm - 4) as usize], s as usize, false));
            let (tgt, _, committed) = run_dispatcher(1, cm, 0x2A, s)?;
            if tgt != 3 || committed != Some(exp) {
                return Err(format!("0x4D3748 cm={cm} str={s} expected CC@CMCM commit, got tgt={tgt}"));
            }
        }
    }
    let (tgt1, regs1, committed1) = run_dispatcher(1, 1, 0x2A, 0)?;
    if tgt1 != 1 || regs1[0] != 1 || regs1[1] != 0x2A || committed1.is_some() {
        return Err(format!("0x4D3748 cm=1 expected 0x53BEF0, got tgt={tgt1} regs={regs1:?}"));
    }
    if run_dispatcher(1, 223, 0x2A, 0)?.0 != 3 {
        return Err("0x4D3748 cm=223 expected commit via 0x4D3782".into());
    }

    // optical mono 14..17 blend Q7 weights toward BT.601 [38, 75, 15]
    for cm in 14u32..=17 {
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

    // representative color film, B&W silver, flat neg, fp/BF, & DuoTone CMCM strength blending
    for &(cm, bw_silver, base_va, idx) in &[
        (19u32, false, VA_CMCM_TABLE, 19 - 9),
        (23u32, false, VA_CMCM_TABLE, 23 - 9),
        (151u32, true, VA_CMCM_TABLE, 151 - 9),
        (u32::from(PACKED_NEG_FLAT0), false, VA_NEG_CMCM_TABLE, 0),
        (u32::from(PACKED_BW_FLAT0), true, VA_NEG_CMCM_TABLE, u32::from(PACKED_BW_FLAT0 - PACKED_NEG_FLAT0)),
        (u32::from(PACKED_FP0), false, VA_FP_CMCM_TABLE, 0),
        (u32::from(PACKED_FP0) + 2, false, VA_FP_CMCM_TABLE, 2),
        (u32::from(PACKED_FP0) + 4, false, VA_FP_CMCM_TABLE, 4),
        (u32::from(PACKED_DUOTONE0), true, VA_FP_CMCM_TABLE, 5),
        (u32::from(PACKED_DUOTONE_END), true, VA_FP_CMCM_TABLE, 12),
    ] {
        let off = va_off(base_va + idx * 32);
        let src: [i16; 9] = core::array::from_fn(|k| i16::from_be_bytes([s2[off + k * 2], s2[off + k * 2 + 1]]));
        for s in [5u32, 10] {
            let bcm = ref_blend_cmcm(&src, s as usize, bw_silver);
            if bw_silver && (bcm[0] != bcm[3] || bcm[1] != bcm[4] || bcm[2] != bcm[5] || bcm[0] + bcm[1] + bcm[2] != 1024) {
                return Err(format!("B&W silver cm={cm} str={s} broke monochrome purity: {bcm:?}"));
            }
            let exp = mul_q10(&bcm, &cc_real);
            let got = run_matrix(cm, s)?.1.ok_or_else(|| format!("cm={cm} str={s} did not commit"))?;
            if got != exp {
                return Err(format!("cm={cm} str={s} matrix mismatch: {got:?} != {exp:?}"));
            }
        }
    }

    // hook_lutsel strength blending across sRGB/ARGB color film, B&W silver, fp, DuoTone, & flat-scan bypass
    for &(cm, cs_val, base_lut_va) in &[
        (23u32, 1u32, STOCK_STD_LUT),
        (23u32, 2u32, VA_ARGB_STD_LUT),
        (151u32, 1u32, STOCK_BW_LUT),
        (u32::from(PACKED_FP0), 2u32, VA_ARGB_STD_LUT),
        (u32::from(PACKED_DUOTONE0), 1u32, STOCK_BW_LUT),
    ] {
        let src_va = if cm >= u32::from(PACKED_FP0) {
            (if cs_val == 2 { VA_FP_LUTS_ARGB } else { VA_FP_LUTS_SRGB })
                + (cm - u32::from(PACKED_FP0)) * LUT1D_PACKED_STRIDE as u32
        } else {
            (if cs_val == 2 { VA_LUTS_ARGB } else { VA_LUTS_SRGB }) + (cm - 9) * LUT1D_PACKED_STRIDE as u32
        };
        let src_lut = unpack_lut1d_512(&s2[va_off(src_va)..va_off(src_va) + LUT1D_PACKED_STRIDE]);
        for s in [5usize, 10] {
            let mut e = emu_base(s2);
            e.w32(0x8000_1B88, cs_val);
            e.w32(SCRATCH_STRENGTH, s as u32);
            e.r[5] = cm;
            e.run(VA_LUTSEL_HOOK, 250_000)?;
            if e.r[4] != SCRATCH_LUT1D_BUF {
                return Err(format!("lutsel(cm={cm}, cs={cs_val}, s={s}): r4={:#x}", e.r[4]));
            }
            if cm >= u32::from(PACKED_DUOTONE0) && s <= 5 {
                for (i, &ev) in src_lut.iter().enumerate() {
                    if e.r8(SCRATCH_LUT1D_BUF + i as u32) != ev {
                        return Err(format!("DuoTone lutsel(cm={cm}, s={s}) idx={i} mismatch"));
                    }
                }
                continue;
            }
            let inv_g = u16::from_be_bytes([s2[va_off(VA_CMCM_INVG_Q10 + cm * 2)], s2[va_off(VA_CMCM_INVG_Q10 + cm * 2 + 1)]]) as u32;
            let a = EFFECT_ALPHA_Q8[s] as i32;
            let mut prev = 0i32;
            for i in 0..4096u32 {
                let sv = src_lut[i as usize] as i32;
                let bi = ((i * inv_g + 512) >> 10).min(4095);
                let bv = s2[va_off(base_lut_va + bi)] as i32;
                let exp = (bv + ((a * (sv - bv) + 128) >> 8)).clamp(prev, 255);
                prev = exp;
                if e.r8(SCRATCH_LUT1D_BUF + i) as i32 != exp {
                    return Err(format!("lutsel(cm={cm}, cs={cs_val}, s={s}) idx={i}: {} != {exp}", e.r8(SCRATCH_LUT1D_BUF + i)));
                }
            }
        }
    }
    for cm in [u32::from(PACKED_NEG_FLAT0), u32::from(PACKED_BW_FLAT0)] {
        let mut e = emu_base(s2);
        e.w32(0x8000_1B88, 1);
        e.w32(SCRATCH_STRENGTH, 10);
        e.r[5] = cm;
        e.run(VA_LUTSEL_HOOK, 250_000)?;
        let src_va = VA_NEG_LUTS_SRGB + (cm - u32::from(PACKED_NEG_FLAT0)) * LUT1D_PACKED_STRIDE as u32;
        let exp = unpack_lut1d_512(&s2[va_off(src_va)..va_off(src_va) + LUT1D_PACKED_STRIDE]);
        if e.r[4] != SCRATCH_LUT1D_BUF || exp.iter().enumerate().any(|(i, &ev)| e.r8(SCRATCH_LUT1D_BUF + i as u32) != ev) {
            return Err(format!("Flat Scan cm={cm} str=10 must bypass 1D LUT blend"));
        }
    }

    // hook_mcas: 12-sector off-diagonal scaling & exact diagonal = 1024 - o0 - o1
    for s in [5usize, 10] {
        let cm = 23u32;
        let mut e = emu_base(s2);
        e.w32(EMU_FP + 16, 1);
        e.w32(0x8000_1B88, 1);
        e.w32(SCRATCH_STRENGTH, s as u32);
        let captured = Rc::new(RefCell::new(Vec::<u8>::new()));
        let cap_c = Rc::clone(&captured);
        e.set_handler(0x004B_2BC6, |em| em.rp);
        e.set_handler(0x004B_3546, |em| em.rp);
        e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 1; em.rp });
        set_memcpy(&mut e);
        e.set_handler(0x004B_2088, move |em| {
            *cap_c.borrow_mut() = (0..0x1AEu32).map(|i| em.r8(em.r[5] + i)).collect();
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

    // spatial pixel-pipeline tests w/ SCRATCH_STRENGTH seeded
    let scratch_with_str = |s: u32| -> Vec<u8> {
        let mut buf = vec![0u8; SCRATCH_LEN];
        let off = (SCRATCH_STRENGTH - SCRATCH_BASE) as usize;
        buf[off..off + 4].copy_from_slice(&s.to_be_bytes());
        buf
    };
    let mean_diff = |a: &Ycc, b: &Ycc| -> f64 {
        let (mut sum, mut n) = (0u64, 0u64);
        for pl in 0..3 {
            for (&x, &y) in a.p[pl].iter().zip(&b.p[pl]) {
                sum += u64::from(x.abs_diff(y));
                n += 1;
            }
        }
        sum as f64 / n as f64
    };

    // stock sepia (cm=1): str=0 no-op, str=5/10 scale Cb/Cr around 128 bit-exact; stock B&W/Std stay no-op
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
                    return Err(format!("Stock Sepia str={s} plane {pl}[{i}]: {got} != {exp}"));
                }
            }
        }
    }
    for cm in [2u32, 3u32] {
        let shot = run_driver_with_scratch(s2, cm, 1, img, None, true, Some(&scratch_with_str(5)))?;
        if shot.call.is_some() || shot.out.as_ref() != Some(img) {
            return Err(format!("Stock cm={cm} str=5 must be a clean no-op"));
        }
    }

    // 3D LUT strength monotonicity: color film (23), SD LUT (191), & fp/BF (220..=223)
    for (cm, sd_opt) in [(23u32, None), (191, Some(sd)), (u32::from(PACKED_FP0), None), (u32::from(PACKED_FP0) + 3, None)] {
        let s_m5 = run_driver_with_scratch(s2, cm, (1 << 2) | 1, img, sd_opt, true, Some(&scratch_with_str(10)))?;
        let s_0 = run_driver_with_scratch(s2, cm, (1 << 2) | 1, img, sd_opt, true, Some(&scratch_with_str(0)))?;
        let s_p5 = run_driver_with_scratch(s2, cm, (1 << 2) | 1, img, sd_opt, true, Some(&scratch_with_str(5)))?;
        let (dm5, d0, dp5) = (
            mean_diff(img, s_m5.out.as_ref().ok_or("missing -5 out")?),
            mean_diff(img, s_0.out.as_ref().ok_or("missing 0 out")?),
            mean_diff(img, s_p5.out.as_ref().ok_or("missing +5 out")?),
        );
        if !(dm5 < d0 && d0 < dp5) {
            return Err(format!("3D LUT cm={cm} strength not monotonic: {dm5:.3} < {d0:.3} < {dp5:.3}"));
        }
        if cm == 23 {
            let sak_str_off = (SCRATCH_SAK_STR - SCRATCH_BASE) as usize;
            let sc_p5 = &s_p5.call.as_ref().ok_or("missing +5 call")?.scratch;
            let cached_str = u32::from_be_bytes(sc_p5[sak_str_off..sak_str_off + 4].try_into().expect("4-byte str"));
            if cached_str != 5 {
                return Err(format!("SCRATCH_SAK_STR after +5 run = {cached_str} != 5"));
            }
        }
    }

    // raw negative stays invariant across strength; 709 Look bypasses ycc
    let rn0 = run_driver_with_scratch(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, img, None, true, Some(&scratch_with_str(0)))?;
    let rn_p5 = run_driver_with_scratch(s2, u32::from(PACKED_NEG_FLAT0), 0x80 | (1 << 2) | 1, img, None, true, Some(&scratch_with_str(5)))?;
    if rn0.out != rn_p5.out {
        return Err("Raw Negative neg_inv must stay invariant across color effect strength".into());
    }
    let l709 = run_driver_with_scratch(s2, u32::from(PACKED_FP0) + 4, 1, img, None, true, Some(&scratch_with_str(0)))?;
    if l709.call.is_some() || l709.out.as_ref() != Some(img) {
        return Err("709 Look with fx=0/fill=0 must bypass ycc engine".into());
    }

    // HW RGB 1D LUT toners: 1 B&W toner (158) + 1 DuoTone palette (225) + spatial fast_stock bypass
    for &(cm, strengths) in &[(158u32, &[0usize, 5, 10][..]), (u32::from(PACKED_DUOTONE0), &[0usize, 5][..])] {
        for &s in strengths {
            let shot = run_driver_with_scratch(s2, cm, 1, img, None, true, Some(&scratch_with_str(s as u32)))?;
            if shot.call.is_some() || shot.out.as_ref() != Some(img) {
                return Err(format!("HW toner cm={cm} str={s} must hit spatial fast_stock bypass"));
            }
            verify_lut1d_commit(s2, true, cm, s, 0, None)?;
        }
    }

    // BTOP (233): pure top-layer Foveon B&W: direct Q7 [0, 0, 128], shared GMACTL=1, spatial fast_stock bypass
    let btop_cm = u32::from(PACKED_TRUE_MONO);
    let bfast = run_driver_with_scratch(s2, btop_cm, 1, img, None, true, Some(&scratch_with_str(0)))?;
    if bfast.call.is_some() || bfast.out.as_ref() != Some(img) {
        return Err("BTOP with fx=0/fill=0 must hit spatial fast_stock bypass".into());
    }
    let btop_mat = run_matrix(btop_cm, 5)?.1.ok_or("BTOP did not commit matrix")?;
    if btop_mat != [0, 0, 128, 0, 0, 128, 0, 0, 128] {
        return Err(format!("BTOP matrix got {btop_mat:?}"));
    }
    verify_lut1d_commit(s2, true, btop_cm, 0, 0, None)?;

    Ok(())
}

fn verify_iq_hooks(s2: &[u8]) -> Result<(), String> {
    const SCRATCH_JOB_IQ: u32 = 0x8010_4840;
    const SYM_IPC_SLOT_COMMIT: u32 = 0x004D_CC48;
    const SYM_CONTRAST_UPD: u32 = 0x0049_79A0;
    const SYM_HN_STAGE: u32 = 0x0054_19BC;
    const CMD: u32 = 0x8008_1000;
    const SLOT_VA: u32 = 0x8008_1200;
    const SLOT: u16 = 0x27;
    const JOB_IQ: u32 = SCRATCH_JOB_IQ + (SLOT as u32 & 15) * 4;
    const IQ_BASE: u32 = 0x003D;

    let mut e = emu_base(s2);
    e.set_handler(SYM_IPC_SLOT_COMMIT, |em| em.rp);
    e.set_handler(SYM_CONTRAST_UPD, |em| em.rp);
    e.set_handler(SYM_HN_STAGE, |em| em.rp);
    e.w32(JOB_IQ + 4, 0x1234_5678);
    for (shift, cmd32, cmd34) in [(0u32, 0u8, 0u8), (1, 0, 0), (2, 0, 0), (0, 1, 0x7F), (1, 1, 0x35), (2, 1, 0x4B)] {
        let word = 0x4951_0000 | IQ_BASE | (shift << 6) | (u32::from(cmd32) << 8) | (u32::from(cmd34) << 9);
        e.w32(EMU_FP + 8, CMD);
        e.w8(CMD + 0x31, (IQ_BASE | (shift << 6)) as u8);
        e.w8(CMD + 0x32, cmd32);
        e.w8(CMD + 0x33, 0);
        e.w8(CMD + 0x34, cmd34);
        e.r[1] = 0;
        e.r[4] = u32::from(SLOT);
        e.r[5] = SLOT_VA;
        e.run(VA_IQ_IPC_EXT, 500)?;
        if e.r32(JOB_IQ) != word || e.r32(JOB_IQ + 4) != 0x1234_5678 {
            return Err(format!("dr_shift={shift} cmd32={cmd32} cmd34={cmd34:#x}: ipc iq word {:#x} != {word:#x} or slot mismatch", e.r32(JOB_IQ)));
        }

        // stage 2 HN hook latches SCRATCH_IQ_ACTIVE from @(r14, #8) preserving r4..r6
        e.w32(SCRATCH_IQ_ACTIVE, 0);
        e.w32(EMU_FP + 8, u32::from(SLOT));
        e.r[4] = 4;
        e.r[5] = 1;
        e.r[6] = 0;
        e.run(VA_IQ_HN_STAGE, 500)?;
        if e.r32(SCRATCH_IQ_ACTIVE) != word || (e.r[4], e.r[5], e.r[6]) != (4, 1, 0) {
            return Err(format!("dr_shift={shift}: iq_hn_stage latch or arg preservation mismatch"));
        }

        // 0x540A70 (thr_hi, p2) & 0x540A90 (thr_lo, p3) shift thresholds >> shift for ISO 200
        let (out_thr, out_p) = (0x8008_1400u32, 0x8008_1404u32);
        for &(va, raw_thr, raw_p) in &[(0x0054_0A70u32, 1750u16, 0u16), (0x0054_0A90u32, 1050u16, 1u16)] {
            e.r[4] = 4;
            e.r[5] = out_thr;
            e.r[6] = out_p;
            e.r[7] = 0;
            e.run(va, 500)?;
            if e.r16(out_thr) != (raw_thr >> shift) || e.r16(out_p) != raw_p {
                return Err(format!("HN getter {va:#x} dr_shift={shift} mismatch"));
            }
        }

        // stage 3 contrast hook latches SCRATCH_IQ_ACTIVE from lduh @(r14, #10)
        e.w32(SCRATCH_IQ_ACTIVE, 0);
        e.w16(EMU_FP + 10, SLOT);
        e.run(VA_IQ_CONTRAST_HOOK, 500)?;
        if e.r32(SCRATCH_IQ_ACTIVE) != word {
            return Err(format!("dr_shift={shift}: contrast iq latch mismatch"));
        }
    }

    let dr_idx = build_iq_dr_idx();
    let duotone = u32::from(PACKED_DUOTONE0);
    for (dr_shift, table) in [(0, None), (1, Some(&dr_idx[0])), (2, Some(&dr_idx[1]))] {
        let cases = [0u32, 158, duotone];
        for &cm in if table.is_some() { &cases[..] } else { &cases[..1] } {
            verify_lut1d_commit(s2, false, cm, 0, dr_shift, table)?;
        }
    }
    verify_iq_dr_fit(s2)
}

/// DR+ (`build_iq_dr_fit_lut` == FR80 `iq_dr_fit`): every knee/shape/limit keeps the curve below knee,
/// stays monotonic & <= top, hits top at 4095 w/o limit, & matches FR80 output bit-for-bit
fn verify_iq_dr_fit(s2: &[u8]) -> Result<(), String> {
    const LUT: u32 = 0x8008_2000;
    let std = stock_std_lut(s2);
    let xor_lut: [u8; 4096] = std::array::from_fn(|i| (i ^ (i >> 4)) as u8);
    let ramp: [u8; 4096] = std::array::from_fn(|i| ((i * 255 + 2047) / 4095) as u8);
    let flat = [0x80u8; 4096];
    let tbl = build_iq_dr_tbl();
    let log2 = &tbl[0x20..];
    let rom = s2[va_off(VA_IQ_DR_TBL)..][..tbl.len() * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| u16::from_be_bytes(b));
    if !rom.eq(tbl.iter().copied()) || log2[2] != 4096 || log2[4095] != 49151 {
        return Err("dr fit: VA_IQ_DR_TBL rom bytes or log2 table mismatch".into());
    }
    for level in 0u32..=2 {
        for (name, lut) in [("std", std), ("ramp", &ramp), ("flat", &flat)] {
            let w = lut.iter().position(|&v| v == lut[4095]).expect("white idx") as u32;
            for params in 0..128u32 {
                let out = build_iq_dr_fit_lut(lut, level, params, log2);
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
        let fit = build_iq_dr_fit_lut(std, level, 0, log2);
        let white_at = fit.iter().position(|&y| y == 255).unwrap_or(4096);
        let old_white = fit[2700 >> level];
        if white_at < 3700 || old_white > 252 {
            return Err(format!("dr fit: Standard level={level} reaches 255 at {white_at} (old white -> {old_white})"));
        }
    }
    let par = |knee: u32, shape: u32, limit: u32| (knee | (shape << 3) | (limit << 5)) << 9;
    let saved = [0x1000, 0xCAFE_0007, 0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    for (lut, bits) in [
        (std, 0x100u32),
        (&xor_lut, 0x100),
        (std, 0x100 | (1 << 6)),
        (std, 0x100 | (2 << 6)),
        (&xor_lut, 0x100 | (1 << 6)),
        (std, 0x100 | par(1, 1, 0)),
        (std, 0x100 | (1 << 6) | par(5, 2, 1)),
        (std, 0x100 | (2 << 6) | par(0, 3, 2)),
        (&flat, 0x100 | par(7, 3, 3)),
        (&ramp, 0x100 | par(7, 3, 3)),
        (&ramp, 0x100 | par(7, 2, 3)),
        (&xor_lut, 0x100 | par(7, 3, 3)),
        (&xor_lut, 0x100 | (2 << 6) | par(4, 1, 3)),
    ] {
        let exp = build_iq_dr_fit_lut(lut, (bits >> 6) & 3, bits >> 9, log2);
        let mut e = emu_base(s2);
        e.r[6..12].copy_from_slice(&saved);
        for (i, &b) in lut.iter().enumerate() {
            e.w8(LUT + i as u32, b);
        }
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | bits);
        e.r[4] = 0;
        e.r[5] = LUT;
        e.set_handler(0x004B_2BC6, |em| em.rp);
        e.set_handler(0x004B_3546, |em| em.rp);
        e.run(VA_IQ_LUT1D_COMMIT, 2_000_000)?;
        if e.r[15] != EMU_SP || e.r[6..12] != saved {
            return Err(format!("dr fit bits={bits:#x}: registers not restored"));
        }
        for (i, &want) in exp.iter().enumerate() {
            let got = e.r8(SCRATCH_DR_LUT1D + i as u32);
            if got != want || e.r8(LUT + i as u32) != lut[i] {
                return Err(format!("dr fit bits={bits:#x} idx={i}: got {got} want {want}"));
            }
        }
    }
    Ok(())
}

/// reference model for hardware 14-bit linear RAW SpatialGain positive optical lift (ch0 241x161, ch1/ch2 78x52)
fn ref_sgain_mod_coeff(stock_q: u8, ch_byte_off: u32, x: u32, y: u32, coeff: i32) -> u8 {
    if coeff <= 0 {
        return stock_q;
    }
    let g_q8 = i32::from(stock_q) + 128;
    let r2_q10 = if ch_byte_off == 0 {
        let (dx, dy) = (x as i32 - 120, y as i32 - 80);
        ((dx * dx + dy * dy) * 3226 + 32768) >> 16
    } else {
        let (dx2, dy2) = ((x as i32) * 2 - 77, (y as i32) * 2 - 51);
        ((dx2 * dx2 + dy2 * dy2) * 7867 + 32768) >> 16
    };
    let scale_q10 = 1024 + ((coeff * r2_q10) >> 10);
    let g_new_q8 = (g_q8 * scale_q10 + 512) >> 10;
    (g_new_q8 - 128).clamp(0, 255) as u8
}

fn ref_sgain_mod(stock_q: u8, ch_byte_off: u32, x: u32, y: u32, vig: u32) -> u8 {
    ref_sgain_mod_coeff(stock_q, ch_byte_off, x, y, i32::from(VIG_COEFFS_Q10[vig as usize]))
}

fn verify_spatial_gain_vignette(s2: &[u8]) -> Result<(), String> {
    const SCRATCH_VIG_MAGIC: u32 = 0x8010_47E4;
    const SCRATCH_VIG_CACHED: u32 = 0x8010_47E8;
    const SCRATCH_VIG_EFF: u32 = 0x8010_47EC;
    const SYM_SGAIN_BUILD: u32 = 0x0053_DDE4;
    const SYM_SGAIN_CACHE_AP: u32 = 0x8000_1614;
    const SYM_SGAIN_TBLS: u32 = 0x8000_D4D0;
    const SYM_F32_TO_U32: u32 = 0x0053_07D6;

    let seed_sgain_tbls = |e: &mut Emulator, g0: f32, g1: f32, g2: f32| {
        let tbl_base = 0x8200_0000u32;
        e.map_sdram(tbl_base, 0x4_0000);
        let (ch0_va, ch1_va, ch2_va) = (tbl_base, tbl_base + 0x2_8000, tbl_base + 0x3_0000);
        for &off in &[0u32, 960, 154_240, 155_200] {
            e.w32(ch0_va + off, g0.to_bits());
        }
        for &off in &[0u32, 308, 15_912, 16_220] {
            e.w32(ch1_va + off, g1.to_bits());
            e.w32(ch2_va + off, g2.to_bits());
        }
        for t in 0..4u32 {
            e.w32(SYM_SGAIN_TBLS + t * 12, ch0_va);
            e.w32(SYM_SGAIN_TBLS + t * 12 + 4, ch1_va);
            e.w32(SYM_SGAIN_TBLS + t * 12 + 8, ch2_va);
        }
    };

    // 1. Hook 1 (VA_SGAIN_BUILD_HOOK): cache invalidation on mode change w/ mapped Bank B table ptrs
    let mut scratch = vec![0xA5u8; SCRATCH_LEN];
    let mut cache_ap = 0x4033_3333u32;
    for &(vig, exp_inval) in &[(0u32, false), (0, false), (3, true), (3, false), (2, true), (0, true)] {
        let mut e = Emulator::new(s2, DELTA);
        let si = e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.sdram[si].data.copy_from_slice(&scratch);
        seed_sgain_tbls(&mut e, 1.0, 1.0, 1.0);
        e.w32(SYM_SGAIN_CACHE_AP, cache_ap);
        let job_ptr = 0x8008_1000u32;
        e.w32(job_ptr, 0x42);
        e.r[14] = EMU_FP;
        e.r[15] = EMU_SP;
        e.w32(EMU_FP + 8, job_ptr);
        e.r[4] = 0x1122_3344;
        e.r[5] = 0x5566_7788;
        let saw_build = Rc::new(Cell::new((0u32, 0u32)));
        let saw_job = Rc::new(Cell::new(0u32));
        let (sb, sj) = (Rc::clone(&saw_build), Rc::clone(&saw_job));
        e.set_handler(SYM_GET_JOB_1D, move |em| {
            sj.set(em.r[4]);
            em.r[4] = (vig << 21) | 0x0005_4321;
            em.rp
        });
        e.set_handler(SYM_SGAIN_BUILD, move |em| {
            sb.set((em.r[4], em.r[5]));
            em.r[4] = 1;
            em.rp
        });
        e.run(VA_SGAIN_BUILD_HOOK, 5_000)?;
        let exp_ap = if exp_inval { 0xBF80_0000 } else { cache_ap };
        if saw_job.get() != 0x42
            || e.r[15] != EMU_SP
            || e.r[4] != 1
            || saw_build.get() != (0x1122_3344, 0x5566_7788)
            || e.r32(SYM_SGAIN_CACHE_AP) != exp_ap
            || e.r32(SCRATCH_VIG_MAGIC) != 0x5649_4731
            || e.r32(SCRATCH_VIG_CACHED) != vig
            || e.r32(SCRATCH_VIG_EFF) != VIG_COEFFS_Q10[vig as usize] as u32
        {
            return Err(format!("sgain_build_hook state mismatch for vig={vig}"));
        }
        scratch.copy_from_slice(&e.sdram[si].data);
        cache_ap = 0x4080_0000;
    }

    // 1b. saturation headroom guard caps shared SCRATCH_VIG_EFF so wide corners never clip a single layer
    {
        let mut e = emu_base(s2);
        seed_sgain_tbls(&mut e, 1.38, 1.18, 1.28);
        e.w32(0x8008_1000, 1);
        e.w32(EMU_FP + 8, 0x8008_1000);
        e.set_handler(SYM_GET_JOB_1D, |em| { em.r[4] = 3 << 21; em.rp });
        e.set_handler(SYM_SGAIN_BUILD, |em| { em.r[4] = 1; em.rp });
        e.run(VA_SGAIN_BUILD_HOOK, 5_000)?;
        let eff = e.r32(SCRATCH_VIG_EFF);
        if eff != 87 {
            return Err(format!("sgain saturation headroom guard: got eff={eff} != 87"));
        }
        let q0 = ref_sgain_mod_coeff(225, 0, 0, 0, eff as i32);
        let q1 = ref_sgain_mod_coeff(174, 4, 0, 0, eff as i32);
        let ratio_orig = 302.0 / 353.0;
        let ratio_new = f64::from(i32::from(q1) + 128) / f64::from(i32::from(q0) + 128);
        if q0 != 255 || (ratio_new - ratio_orig).abs() > 0.003 {
            return Err(format!("sgain corner color ratio drifted: q0={q0} q1={q1}"));
        }
    }

    // 2. Hook 2 (VA_SGAIN_MOD_HOOK): 6 key coords x vig in [0, 1, 3] seeding SCRATCH_VIG_EFF directly
    let samples: &[(u32, u32, u32)] = &[
        (0, 120, 80), (0, 0, 0), (0, 240, 160), (4, 38, 25), (4, 0, 0), (8, 77, 51),
    ];
    for &vig in &[0u32, 1, 3] {
        for &(ch, x, y) in samples {
            let mut e = emu_base(s2);
            e.w32(SCRATCH_VIG_EFF, VIG_COEFFS_Q10[vig as usize] as u32);
            e.w32(EMU_FP - 16, y);
            e.r[8] = 0xDEAD_0008;
            e.r[9] = x;
            e.r[10] = ch;
            e.r[11] = 0xDEAD_000B;
            e.set_handler(SYM_F32_TO_U32, |em| { em.r[4] = 160; em.rp });
            e.run(VA_SGAIN_MOD_HOOK, 500)?;
            let exp = u32::from(ref_sgain_mod(160, ch, x, y, vig));
            if e.r[4] != exp || e.r[15] != EMU_SP || e.r[8] != 0xDEAD_0008 || e.r[9] != x || e.r[10] != ch || e.r[11] != 0xDEAD_000B {
                return Err(format!("sgain_mod_hook vig={vig} ch={ch} ({x},{y}): {} != {exp}", e.r[4]));
            }
        }
        if vig != 0 {
            let c0 = ref_sgain_mod(160, 0, 0, 0, vig);
            if c0 != ref_sgain_mod(160, 0, 240, 160, vig)
                || c0 != ref_sgain_mod(160, 4, 0, 0, vig)
                || c0 != ref_sgain_mod(160, 8, 77, 51, vig)
                || ref_sgain_mod(160, 0, 120, 80, vig) != 160
            {
                return Err(format!("SpatialGain vig={vig} corner symmetry/center invariance failed"));
            }
        }
    }

    // 3. caller-level test through stock SpatialGain_Fill (0x546B80) across all 3 channels
    for &vig in &[0u32, 1, 3] {
        let mut e = emu_base(s2);
        e.w32(SCRATCH_VIG_EFF, VIG_COEFFS_Q10[vig as usize] as u32);
        let (ctx, desc, fval) = (0x8008_2000u32, 0x8008_2100u32, 0x8008_2200u32);
        let bufs = [0x8008_3000u32, 0x8008_4000u32, 0x8008_5000u32];
        for i in 0..16u32 {
            e.w32(fval + i * 4, 1.125f32.to_bits());
        }
        for ch in 0..3u32 {
            for tbl in 0..4u32 {
                e.w32(ctx + tbl * 12 + ch * 4, fval + 12 * 4);
            }
            e.w32(0x8000_6044 + ch * 4, 2);
            e.w32(desc + ch * 4, bufs[ch as usize]);
            e.w32(desc + 12 + ch * 4, 2);
            e.w32(desc + 24 + ch * 4, 8);
            e.w32(desc + 36 + ch * 4, 2);
        }
        for (i, v) in [1.0f32, 0.0, 1.0, 0.0].into_iter().enumerate() {
            e.w32(ctx + 0x30 + (i as u32) * 4, v.to_bits());
        }
        e.set_handler(0x0053_0282, |em| { em.r[4] = (f32::from_bits(em.r[4]) - f32::from_bits(em.r[5])).to_bits(); em.rp });
        e.set_handler(0x0053_0288, |em| { em.r[4] = (f32::from_bits(em.r[4]) + f32::from_bits(em.r[5])).to_bits(); em.rp });
        e.set_handler(0x0053_09E2, |em| { em.r[4] = (f32::from_bits(em.r[4]) * f32::from_bits(em.r[5])).to_bits(); em.rp });
        e.set_handler(SYM_F32_TO_U32, |em| { em.r[4] = f32::from_bits(em.r[4]).max(0.0) as u32; em.rp });
        e.r[4] = ctx;
        e.r[5] = desc;
        e.r[15] = 0x8008_0400;
        e.run(0x0054_6B80, 200_000)?;
        if e.r[15] != 0x8008_0400 {
            return Err(format!("stock SpatialGain_Fill SP unbalanced for vig={vig}"));
        }
        for ch in 0..3u32 {
            for y in 0..2u32 {
                for x in 0..2u32 {
                    let got = e.r8(bufs[ch as usize] + y * 8 + x);
                    let exp = ref_sgain_mod(160, ch * 4, x, y, vig);
                    if got != exp {
                        return Err(format!("stock SpatialGain_Fill vig={vig} ch={ch} ({x},{y}): {got} != {exp}"));
                    }
                }
            }
        }
    }
    Ok(())
}
