//! end-to-end firmware invariants:
//! 1. 4x6 quartz date x aspect crop matrix & boundary calendar dates
//! 2. combined-fx m5 capture fuzz (0 nor/pair + wraparound bounds)
//! 3. fx04 -> fx05 5-slot nor migration & torn-flash cold-boot fuzz

mod common;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use dp2m::pbt::Rng;
use dp2m_emu::fr80::Emulator as Fr80Emu;
use dp2m_emu::image::{load_syms, Sym};
use dp2m_emu::sim::{Camera, Key, LCD_W, LV_H};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 100_000_000;
const M6M_CMD_VA: u32 = 0xA2B0_0100;

// m5 fr80 firmware addresses (synced with firmware/m5/addrs.inc)
const M5_DELTA: u32 = 0x0003_BF80;
const M5_IPC_UNPK_HOOK: u32 = 0x005D_0340;
const M5_CS_SET_HOOK: u32 = 0x005D_0300;
const M5_SPATIAL_DRV_SITE: u32 = 0x004D_7222;
const M5_HW_JPEG_CALL_SITE: u32 = 0x004D_738E;
const M5_SPATIAL_DRV_DEFAULT: u32 = 0x005D_1500;
const M5_VA_YCC_SUB: u32 = 0x0075_3000;
const M5_SYM_ORIG_IPC: u32 = 0x004D_CC48;
const M5_SYM_ORIG_CS: u32 = 0x0049_7674;
const M5_SYM_GET_JOB_LDC: u32 = 0x004D_D55C;
const M5_SYM_GET_CM: u32 = 0x004D_D702;
const M5_SYM_GET_P1D: u32 = 0x004D_D72A;
const M5_SYM_GET_IMG_DIM: u32 = 0x004D_4E56;
const M5_SYM_STRIDE_DEFAULT: u32 = 0x0049_07CA;
const M5_SYM_HW_JPEG_ENCODE: u32 = 0x004D_3E82;
const M5_SCRATCH_BASE: u32 = 0x8010_0000;
const M5_SCRATCH_STRENGTH: u32 = 0x8010_4548;
const M5_SCRATCH_QUARTZ_DATE: u32 = 0x8010_454C;
const M5_SCRATCH_LEN: usize = 0x13A00;
const M5_EMU_FP: u32 = 0x8008_0200;
const M5_EMU_SP: u32 = 0x8008_0100;
const M5_IMG_VA: [u32; 3] = [0x8200_0000, 0x8300_0000, 0x8380_0000];
const M5_GUARDS: [(u32, usize, u8); 3] = [
    (0x80FB_0580, 0x1000, 0x5A),
    (0x8104_6580, 0x5010, 0x6B),
    (0x8104_B590, 0x4000, 0xA5),
];

struct BuiltImage {
    pkg: Vec<u8>,
    firm: Vec<u8>,
    syms: BTreeMap<String, Sym>,
}

fn built_dp2m() -> &'static BuiltImage {
    static IMG: OnceLock<BuiltImage> = OnceLock::new();
    IMG.get_or_init(|| {
        common::with_fresh_build(|out, _| {
            let pkg = std::fs::read(out.join("DP2MV200.bin")).expect("read DP2MV200.bin");
            let firm = std::fs::read(out.join("Firm.bin")).expect("read Firm.bin");
            let syms = load_syms(&out.join("m6m/m6m.syms")).expect("read m6m.syms");
            BuiltImage { pkg, firm, syms }
        })
    })
}

/// crop rect [x, y, w, h] matching firmware/m5/hook_crop.fr80 for mode 0..=6
const fn expected_crop_rect(w: u16, h: u16, mode: u32) -> [u32; 4] {
    let (num, den): (u32, u32) = match mode {
        1 => (21, 9),
        2 => (16, 9),
        3 => (1, 1),
        4 => (7, 6),
        5 => (4, 3),
        6 => (99, 70),
        _ => return [0, 0, w as u32, h as u32],
    };
    let (wu, hu) = (w as u32, h as u32);
    if num * 2 > den * 3 {
        let ch = ((wu * den + num * 8) / (num * 16)) * 16;
        let ch = if ch > hu { hu } else { ch };
        let cy = (((hu - ch) / 2) / 8) * 8;
        [0, cy, wu, ch]
    } else {
        let cw = ((hu * num + den * 16) / (den * 32)) * 32;
        let cw = if cw > wu { wu } else { cw };
        let cx = (((wu - cw) / 2) / 32) * 32;
        [cx, 0, cw, hu]
    }
}

struct M5RunOut {
    y: Vec<u8>,
    cb: Vec<u8>,
    cr: Vec<u8>,
    ycc_mem: [u64; 3],
    ycc_ran: bool,
}

struct YccPlanes<'a> {
    w: u32,
    h: u32,
    y: &'a [u8],
    cb: &'a [u8],
    cr: &'a [u8],
}

#[derive(Clone, Copy)]
struct M5Job {
    cm: u32,
    p1d: u32,
    strength: u32,
    quartz: u32,
}

/// run m5 spatial.fr80 directly on a 4:2:2 planar ycbcr frame with sdram & plane sentinel guards
fn run_m5_spatial(firm: &[u8], frame: &YccPlanes<'_>, job: M5Job) -> Result<M5RunOut, String> {
    let (w, h) = (frame.w, frame.h);
    let M5Job { cm, p1d, strength, quartz } = job;
    let mut e = Fr80Emu::new(firm, M5_DELTA);
    let y_len = (w * h) as usize;
    let c_len = ((w / 2) * h) as usize;
    if frame.y.len() != y_len || frame.cb.len() != c_len || frame.cr.len() != c_len {
        return Err(format!("plane length mismatch: y={} cb={} cr={}", frame.y.len(), frame.cb.len(), frame.cr.len()));
    }

    // surround every plane with sentinel guard rows to detect any oob write
    let y_guard = w as usize;
    let c_guard = (w / 2) as usize;
    let guard_fill = 0xE7u8;
    let py = e.map_sdram(M5_IMG_VA[0] - y_guard as u32, y_len + 2 * y_guard);
    let pcb = e.map_sdram(M5_IMG_VA[1] - c_guard as u32, c_len + 2 * c_guard);
    let pcr = e.map_sdram(M5_IMG_VA[2] - c_guard as u32, c_len + 2 * c_guard);
    e.sdram[py].data.fill(guard_fill);
    e.sdram[pcb].data.fill(guard_fill);
    e.sdram[pcr].data.fill(guard_fill);
    e.sdram[py].data[y_guard..y_guard + y_len].copy_from_slice(frame.y);
    e.sdram[pcb].data[c_guard..c_guard + c_len].copy_from_slice(frame.cb);
    e.sdram[pcr].data[c_guard..c_guard + c_len].copy_from_slice(frame.cr);

    e.map_sdram(M5_SCRATCH_BASE, M5_SCRATCH_LEN);
    e.w32(M5_SCRATCH_STRENGTH, strength);
    e.w32(M5_SCRATCH_QUARTZ_DATE, quartz);
    for (va, len, fill) in M5_GUARDS {
        let k = e.map_sdram(va, len);
        e.sdram[k].data.fill(fill);
    }

    for (i, va) in M5_IMG_VA.into_iter().enumerate() {
        e.w32(M5_EMU_FP - 168 + 4 * i as u32, va);
    }
    e.r[14] = M5_EMU_FP;
    e.r[15] = M5_EMU_SP;
    e.w32(M5_EMU_FP + 8, 3);
    e.w32(M5_EMU_FP - 52, 1);
    e.r[4] = 3;
    let saved = [0xCAFE_0008, 0xCAFE_0009, 0xCAFE_000A, 0xCAFE_000B];
    e.r[8..12].copy_from_slice(&saved);

    let ldc_arg = Rc::new(Cell::new(None));
    {
        let lc = Rc::clone(&ldc_arg);
        e.set_handler(M5_SYM_GET_JOB_LDC, move |em| {
            lc.set(Some(em.r[4]));
            em.r[4] = 0;
            em.rp
        });
    }
    e.set_handler(M5_SYM_GET_P1D, move |em| {
        em.r[4] = p1d;
        em.rp
    });
    e.set_handler(M5_SYM_GET_CM, move |em| {
        em.r[4] = cm;
        em.rp
    });
    e.set_handler(M5_SYM_GET_IMG_DIM, move |em| {
        em.r[4] = if em.r[4] == 0 { w } else { h };
        em.rp
    });
    e.set_handler(M5_SYM_STRIDE_DEFAULT, move |em| {
        em.r[4] = w;
        em.rp
    });

    let ycc_mem = Rc::new(Cell::new([0u64; 3]));
    let ycc_ran = Rc::new(Cell::new(false));
    let ycc_err = Rc::new(Cell::new(false));
    {
        let ym = Rc::clone(&ycc_mem);
        let yr = Rc::clone(&ycc_ran);
        let ye = Rc::clone(&ycc_err);
        e.set_handler(M5_VA_YCC_SUB, move |em| {
            let (ret, sp) = (em.rp, em.r[15]);
            let before = em.mem;
            let ok = em.run(M5_VA_YCC_SUB, MAX_STEPS).is_ok() && em.r[15] == sp;
            let after = em.mem;
            ym.set([after[0] - before[0], after[1] - before[1], after[2] - before[2]]);
            yr.set(true);
            if !ok {
                ye.set(true);
            }
            ret
        });
    }

    if e.r16(M5_HW_JPEG_CALL_SITE) != 0x9F8C || e.r32(M5_HW_JPEG_CALL_SITE + 2) != M5_SYM_HW_JPEG_ENCODE {
        return Err("0x4D738E no longer holds stock SYM_HW_JPEG_ENCODE call".into());
    }
    let drv_va = if e.r16(M5_SPATIAL_DRV_SITE) == 0x9F8C {
        e.r32(M5_SPATIAL_DRV_SITE + 2)
    } else {
        M5_SPATIAL_DRV_DEFAULT
    };
    e.run(drv_va, MAX_STEPS)?;
    if ycc_err.get() {
        return Err(format!("ycc.fr80 trapped or unbalanced stack (cm={cm} p1d={p1d:#x})"));
    }
    if ldc_arg.get() != Some(3) || e.r[4] != 0 || e.r[14] != M5_EMU_FP || e.r[15] != M5_EMU_SP || e.r[8..12] != saved {
        return Err(format!("0x4D7222 ABI mismatch (cm={cm} p1d={p1d:#x})"));
    }
    for &(va, _, fill) in &M5_GUARDS {
        let reg = e.sdram.iter().find(|r| r.base == va).expect("guard region");
        if reg.data.iter().any(|&b| b != fill) {
            return Err(format!("sdram guard {va:#x} corrupted (cm={cm} p1d={p1d:#x})"));
        }
    }
    for (name, idx, g, len) in [("Y", py, y_guard, y_len), ("Cb", pcb, c_guard, c_len), ("Cr", pcr, c_guard, c_len)] {
        let d = &e.sdram[idx].data;
        if d[..g].iter().any(|&b| b != guard_fill) || d[g + len..].iter().any(|&b| b != guard_fill) {
            return Err(format!("oob write past {name} plane sentinel (cm={cm} p1d={p1d:#x})"));
        }
    }

    Ok(M5RunOut {
        y: e.sdram[py].data[y_guard..y_guard + y_len].to_vec(),
        cb: e.sdram[pcb].data[c_guard..c_guard + c_len].to_vec(),
        cr: e.sdram[pcr].data[c_guard..c_guard + c_len].to_vec(),
        ycc_mem: ycc_mem.get(),
        ycc_ran: ycc_ran.get(),
    })
}

/// unpack an m6m cmd 0x20 packet through m5's real ipc_unpack + cs_set hooks
fn unpack_m5_ipc(firm: &[u8], cmd: &[u8; 0x31]) -> Result<(u32, u32, u32, u32), String> {
    let mut e = Fr80Emu::new(firm, M5_DELTA);
    e.map_sdram(M5_SCRATCH_BASE, M5_SCRATCH_LEN);
    let (ipc_va, slot_va) = (0x8008_1000u32, 0x8008_1200u32);
    for (i, &b) in cmd.iter().enumerate() {
        e.w8(ipc_va + i as u32, b);
    }
    let stock_cm = match cmd[5] {
        1 => 1u32,
        2 => 2u32,
        _ => 3u32,
    };
    e.w32(slot_va + 0x150, stock_cm);
    e.w32(slot_va + 0x14C, u32::from((cmd[6] & 3).max(1)));
    e.r[14] = 0x8008_0800;
    e.r[15] = 0x8008_0400;
    e.w32(0x8008_0800 + 8, ipc_va);
    e.w32(0x8008_0800 - 16, 0);
    e.r[4] = 5;
    e.r[5] = slot_va;
    e.set_handler(M5_SYM_ORIG_IPC, |em| em.rp);
    e.run(M5_IPC_UNPK_HOOK, 2_000)?;

    let job_cm = e.r32(slot_va + 0x150);
    let job_p1d = e.r32(slot_va + 0x14C);
    e.r[4] = job_p1d;
    e.set_handler(M5_SYM_ORIG_CS, |em| em.rp);
    e.run(M5_CS_SET_HOOK, 1_000)?;
    Ok((job_cm, job_p1d, e.r32(M5_SCRATCH_STRENGTH), e.r32(M5_SCRATCH_QUARTZ_DATE)))
}

#[test]
fn quartz_date_4x6_crop_matrix_and_boundary_dates() {
    let img = built_dp2m();
    let mut cam = Camera::from_package(&img.pkg).expect("boot dp2m");
    let nv = cam.stock().nv_block;
    let nv_saved_crop = nv + 0x0F;
    let nv_extra_fx = nv + 0x13;

    // uniform dark neutral scene so warm amber quartz date pixels stand out cleanly
    let dark_rgba = {
        let mut buf = vec![0u8; LCD_W * LV_H * 4];
        for px in buf.as_chunks_mut::<4>().0 {
            *px = [24, 24, 24, 255];
        }
        buf
    };
    cam.set_scene_rgba(&dark_rgba, LCD_W, LV_H);
    cam.cpu_mut().w8(nv_saved_crop, 1);

    // all 7 aspect crops: (crop_mode, grid_mode, expected_full_w, expected_full_h)
    let crops: [(u32, u32, u16, u16); 7] = [
        (0, 0, 4704, 3136),  // 3:2 full frame
        (1, 8, 4704, 2016),  // 21:9 xpan
        (2, 9, 4704, 2640),  // 16:9
        (3, 10, 3136, 3136), // 1:1
        (4, 15, 3648, 3136), // 7:6
        (5, 16, 4192, 3136), // 4:3
        (6, 18, 4416, 3136), // A Size (sqrt(2):1)
    ];
    let boundary_dates: [(u16, u8, u8); 4] = [
        (2000, 1, 1),   // min year offset 0
        (2024, 2, 29),  // leap day
        (2026, 4, 17),  // nominal date
        (2099, 12, 31), // max century boundary
    ];

    // jpeg s (1632x1088) is in VA_CROP_SIZES so spatial.fr80 exercises the exact hardware crop lookup
    let (sw, sh) = (1632u32, 1088u32);
    let base_y = vec![24u8; (sw * sh) as usize];
    let base_c = vec![128u8; ((sw / 2) * sh) as usize];

    let base_frame = YccPlanes { w: sw, h: sh, y: &base_y, cb: &base_c, cr: &base_c };

    let read_cmd = |c: &Camera| -> [u8; 0x31] {
        std::array::from_fn(|i| c.cpu().r8(M6M_CMD_VA + i as u32))
    };

    // 1. exhaustive 4 formats x 6 crops = 24 matrix (full dual-cpu camera shutter + exact 1632x1088 cropped m5 plane check)
    for &(crop_mode, grid, exp_w, exp_h) in &crops {
        let [rx, ry, rw, rh] = expected_crop_rect(sw as u16, sh as u16, crop_mode);
        let mut fmt_y_hashes = Vec::with_capacity(4);

        // negative control: quartz date off must stamp zero pixels in both camera & m5 1632x1088
        let _ = grid;
        cam.set_aspect_mode(crop_mode);
        cam.cpu_mut().w8(nv_extra_fx, 0);
        cam.set_rtc_date(2024, 2, 29);
        cam.press(Key::Shutter);
        assert!(cam.cpu().last_error.is_none(), "crop={crop_mode} off: {:?}", cam.cpu().last_error);
        assert!(cam.in_playback());
        let cap_off = cam.last_capture().expect("off capture");
        assert_eq!((cap_off.width, cap_off.height), (exp_w, exp_h));
        if crop_mode == 0 {
            let orange = cap_off
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] > 120 && i32::from(p[0]) > i32::from(p[1]) + 20 && i32::from(p[1]) > i32::from(p[2]) + 20)
                .count();
            assert_eq!(orange, 0, "quartz off stamped {orange} warm pixels on 3:2 camera capture");
        }
        let cmd_off = read_cmd(&cam);
        cam.press(Key::Play);
        assert_eq!(cam.screen_id(), 0x15);

        let (job_cm, job_p1d, strength, qword) = unpack_m5_ipc(&img.firm, &cmd_off).expect("unpack off ipc");
        assert_eq!((job_p1d >> 8) & 7, crop_mode, "off: m5 crop_mode mismatch");
        assert_eq!(qword, 0, "off: m5 quartz word must be 0");
        let out_off = run_m5_spatial(&img.firm, &base_frame, M5Job { cm: job_cm, p1d: job_p1d, strength, quartz: qword })
            .expect("m5 off run");
        assert_eq!(out_off.y, base_y, "crop={crop_mode} off: Y modified");
        assert_eq!(out_off.cb, base_c, "crop={crop_mode} off: Cb modified");
        assert_eq!(out_off.cr, base_c, "crop={crop_mode} off: Cr modified");

        // all 4 non-off formats on this crop (rotating through boundary calendar dates)
        for fmt in 1u8..=4 {
            let (year, mon, day) = boundary_dates[(crop_mode as usize + fmt as usize) % boundary_dates.len()];
            let exp_qword = u32::from(fmt)
                | (u32::from(year - 2000) << 3)
                | (u32::from(mon) << 10)
                | (u32::from(day) << 14);

            cam.set_grid_mode(grid);
            cam.cpu_mut().w8(nv_extra_fx, fmt << 2);
            cam.set_rtc_date(year, mon, day);
            cam.press(Key::Shutter);
            assert!(
                cam.cpu().last_error.is_none(),
                "crop={crop_mode} fmt={fmt} date={year}-{mon:02}-{day:02}: {:?}",
                cam.cpu().last_error
            );
            assert!(cam.in_playback(), "crop={crop_mode} fmt={fmt}: shutter did not enter playback");
            let cap = cam.last_capture().expect("quartz capture");
            assert_eq!((cap.width, cap.height), (exp_w, exp_h));
            if crop_mode == 0 {
                let mut orange_br = 0usize;
                for y in (LV_H / 2)..LV_H {
                    for x in (LCD_W / 3)..LCD_W {
                        let i = (y * LCD_W + x) * 4;
                        let (r, g, b) = (i32::from(cap.rgba[i]), i32::from(cap.rgba[i + 1]), i32::from(cap.rgba[i + 2]));
                        if r > 120 && r > g + 20 && g > b + 20 {
                            orange_br += 1;
                        }
                    }
                }
                assert!(orange_br > 40, "3:2 fmt={fmt} date={year}-{mon:02}-{day:02}: missing orange date ({orange_br})");
            }
            let cmd = read_cmd(&cam);
            cam.press(Key::Play);
            assert_eq!(cam.screen_id(), 0x15);

            let (job_cm, job_p1d, strength, qword) = unpack_m5_ipc(&img.firm, &cmd).expect("unpack quartz ipc");
            assert_eq!((job_p1d >> 8) & 7, crop_mode, "crop={crop_mode} fmt={fmt}: crop_mode mismatch");
            assert_eq!(qword, exp_qword, "crop={crop_mode} fmt={fmt}: quartz ipc word mismatch");

            let out = run_m5_spatial(&img.firm, &base_frame, M5Job { cm: job_cm, p1d: job_p1d, strength, quartz: qword })
                .unwrap_or_else(|e| panic!("m5 crop={crop_mode} fmt={fmt}: {e}"));

            // scan full 1632x1088 planes: zero writes outside crop rect, all date px strictly in cropped bottom-right
            let mut changed_y = 0usize;
            let (mut max_y, mut min_cb, mut max_cr) = (0u8, 255u8, 0u8);
            let mut fnv = 0xcbf2_9ce4_8422_2325u64;
            for y in 0..sh {
                let row_y = (y * sw) as usize;
                let row_c = (y * (sw / 2)) as usize;
                let in_y = y >= ry && y < ry + rh;
                for x in 0..sw {
                    let py = out.y[row_y + x as usize];
                    let inside = in_y && x >= rx && x < rx + rw;
                    if !inside {
                        assert_eq!(py, 24, "crop={crop_mode} fmt={fmt}: Y bled outside crop at ({x},{y})");
                    } else if py != 24 {
                        assert!(
                            x >= rx + rw / 3 && y >= ry + rh / 2,
                            "crop={crop_mode} fmt={fmt}: date pixel at ({x},{y}) outside bottom-right of [{rx}..{}, {ry}..{}]",
                            rx + rw,
                            ry + rh
                        );
                        changed_y += 1;
                        max_y = max_y.max(py);
                        min_cb = min_cb.min(out.cb[row_c + (x / 2) as usize]);
                        max_cr = max_cr.max(out.cr[row_c + (x / 2) as usize]);
                        fnv ^= u64::from(py) ^ (u64::from(x) << 16) ^ (u64::from(y) << 32);
                        fnv = fnv.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                for cx in 0..(sw / 2) {
                    let inside = in_y && cx * 2 >= rx && cx * 2 < rx + rw;
                    if !inside {
                        assert_eq!(out.cb[row_c + cx as usize], 128, "crop={crop_mode} fmt={fmt}: Cb bled outside crop");
                        assert_eq!(out.cr[row_c + cx as usize], 128, "crop={crop_mode} fmt={fmt}: Cr bled outside crop");
                    }
                }
            }
            assert!(
                changed_y > 400 && max_y > 150 && max_cr > 140 && min_cb < 120,
                "crop={crop_mode} fmt={fmt} ({year}-{mon:02}-{day:02}): weak imprint changed={changed_y} max_y={max_y} min_cb={min_cb} max_cr={max_cr}"
            );
            fmt_y_hashes.push(fnv);
        }

        // all 4 formats on the same crop must render distinct imprints
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert_ne!(
                    fmt_y_hashes[i], fmt_y_hashes[j],
                    "crop={crop_mode}: formats {} and {} produced identical imprints",
                    i + 1,
                    j + 1
                );
            }
        }
    }

    // 2. explicit boundary calendar dates (2000-01-01, 2024-02-29, 2099-12-31) across all 4 formats on 21:9, 1:1 & A Size
    for &(year, mon, day) in &[(2000u16, 1u8, 1u8), (2024, 2, 29), (2099, 12, 31)] {
        for &(crop_mode, _, _, _) in &[crops[1], crops[3], (6, 0, 4416, 3136)] {
            let [rx, ry, rw, rh] = expected_crop_rect(sw as u16, sh as u16, crop_mode);
            let mut hashes = Vec::with_capacity(4);
            for fmt in 1u8..=4 {
                let qword = u32::from(fmt)
                    | (u32::from(year - 2000) << 3)
                    | (u32::from(mon) << 10)
                    | (u32::from(day) << 14);
                let p1d = (crop_mode << 8) | 1;
                let out = run_m5_spatial(&img.firm, &base_frame, M5Job { cm: 3, p1d, strength: 0, quartz: qword })
                    .unwrap_or_else(|e| panic!("boundary {year}-{mon:02}-{day:02} crop={crop_mode} fmt={fmt}: {e}"));
                let mut changed = 0usize;
                let mut fnv = 0xcbf2_9ce4_8422_2325u64;
                for y in ry..(ry + rh) {
                    let row = (y * sw) as usize;
                    for x in rx..(rx + rw) {
                        let py = out.y[row + x as usize];
                        if py != 24 {
                            assert!(x >= rx + rw / 3 && y >= ry + rh / 2);
                            changed += 1;
                            fnv ^= u64::from(py) ^ (u64::from(x) << 16) ^ (u64::from(y) << 32);
                            fnv = fnv.wrapping_mul(0x0000_0100_0000_01b3);
                        }
                    }
                }
                assert!(changed > 400, "boundary {year}-{mon:02}-{day:02} crop={crop_mode} fmt={fmt}: changed={changed}");
                hashes.push(fnv);
            }
            // 2000-01-01 has mm == dd so fmt 3 and fmt 4 coincide; all other date/format pairs differ
            assert_ne!(hashes[0], hashes[1], "{year}-{mon:02}-{day:02} crop={crop_mode}: fmt 1 vs 2 identical");
            assert_ne!(hashes[0], hashes[2], "{year}-{mon:02}-{day:02} crop={crop_mode}: fmt 1 vs 3 identical");
            if mon != day {
                assert_ne!(hashes[2], hashes[3], "{year}-{mon:02}-{day:02} crop={crop_mode}: fmt 3 vs 4 identical");
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ExtremeScene {
    Black,
    White,
    NeonCorners,
    SmoothRamp,
    NeutralGraySpot,
}

fn make_extreme_ycc(scene: ExtremeScene, w: u32, h: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut y = vec![0u8; (w * h) as usize];
    let mut cb = vec![128u8; ((w / 2) * h) as usize];
    let mut cr = vec![128u8; ((w / 2) * h) as usize];
    match scene {
        ExtremeScene::Black => {}
        ExtremeScene::White => {
            y.fill(255);
        }
        ExtremeScene::NeonCorners => {
            // 4 quadrants: top-left pure red, top-right pure green, bottom-left pure blue, bottom-right pure white
            for row in 0..h {
                for col in 0..w {
                    let (yv, cbv, crv) = match (row < h / 2, col < w / 2) {
                        (true, true) => (76u8, 84u8, 255u8),   // pure red
                        (true, false) => (150u8, 44u8, 21u8),  // pure green
                        (false, true) => (29u8, 255u8, 107u8), // pure blue
                        (false, false) => (255u8, 128u8, 128u8), // saturated white
                    };
                    y[(row * w + col) as usize] = yv;
                    if col % 2 == 0 {
                        let ci = (row * (w / 2) + col / 2) as usize;
                        cb[ci] = cbv;
                        cr[ci] = crv;
                    }
                }
            }
        }
        ExtremeScene::SmoothRamp => {
            for row in 0..h {
                for col in 0..w {
                    y[(row * w + col) as usize] = ((col * 255) / (w - 1)) as u8;
                    if col % 2 == 0 {
                        let ci = (row * (w / 2) + col / 2) as usize;
                        cb[ci] = (64 + (col * 128) / (w - 1)) as u8;
                        cr[ci] = (192 - (row * 128) / (h - 1)) as u8;
                    }
                }
            }
        }
        ExtremeScene::NeutralGraySpot => {
            // mid-gray field with centered neutral white highlight disc
            y.fill(128);
            let (cx, cy) = (w as i32 / 2, h as i32 / 2);
            for row in 0..h {
                for col in 0..w {
                    let dx = col as i32 - cx;
                    let dy = row as i32 - cy;
                    if dx * dx + dy * dy < 10 * 10 {
                        y[(row * w + col) as usize] = 252;
                    }
                }
            }
        }
    }
    (y, cb, cr)
}

#[test]
fn extreme_combined_fx_m5_capture_fuzz() {
    let img = built_dp2m();
    let mut rng = Rng::from_env(0xE17E_F022);

    // 1. neutral gray + neutral white highlight under standalone gr hdf (1/8, 1/4, 1/2):
    //    must keep chroma strictly near-neutral and perform exact 0 nor reads inside ycc.fr80
    let (gw, gh) = (128u32, 64u32);
    let (gy, gcb, gcr) = make_extreme_ycc(ExtremeScene::NeutralGraySpot, gw, gh);
    let gframe = YccPlanes { w: gw, h: gh, y: &gy, cb: &gcb, cr: &gcr };
    for hdf_lvl in 1u32..=3 {
        let p1d = (hdf_lvl << 19) | 1;
        let out = run_m5_spatial(&img.firm, &gframe, M5Job { cm: 3, p1d, strength: 0, quartz: 0 })
            .unwrap_or_else(|e| panic!("neutral hdf={hdf_lvl}: {e}"));
        assert!(out.ycc_ran, "neutral hdf={hdf_lvl}: ycc.fr80 must run");
        assert_eq!(out.ycc_mem[1], 0, "neutral hdf={hdf_lvl}: expected 0 NOR reads in ycc.fr80");
        assert!(
            out.cb.iter().all(|&v| v.abs_diff(128) <= 3) && out.cr.iter().all(|&v| v.abs_diff(128) <= 3),
            "neutral hdf={hdf_lvl}: chroma drifted from neutral"
        );
        // halo ring around disc must brighten while dark/mid gray stays bounded
        let ring_y = out.y[(32 * gw + 48) as usize];
        assert!(ring_y >= 128, "neutral hdf={hdf_lvl}: ring Y dropped to {ring_y}");
    }

    // 2. scale-invariance check for 0 marginal NOR/pair with grain active (64x32 vs 128x64)
    {
        let (y1, cb1, cr1) = make_extreme_ycc(ExtremeScene::SmoothRamp, 64, 32);
        let (y2, cb2, cr2) = make_extreme_ycc(ExtremeScene::SmoothRamp, 128, 64);
        let f1 = YccPlanes { w: 64, h: 32, y: &y1, cb: &cb1, cr: &cr1 };
        let f2 = YccPlanes { w: 128, h: 64, y: &y2, cb: &cb2, cr: &cr2 };
        // 3D spectral (fx=1) + grain high (fx|=2, gl=3) + halation high (fx|=4, hl=3) + hdf 1/2 (3) + fill 2
        let job = M5Job {
            cm: 19,
            p1d: (3 << 19) | (3 << 13) | (3 << 11) | (2 << 5) | (7 << 2) | 1,
            strength: 5,
            quartz: 0,
        };
        let o1 = run_m5_spatial(&img.firm, &f1, job).expect("64x32 combined");
        let o2 = run_m5_spatial(&img.firm, &f2, job).expect("128x64 combined");
        assert!(o1.ycc_ran && o2.ycc_ran);
        assert_eq!(o1.ycc_mem[1], 0, "expected 0 NOR accesses in ycc.fr80 (64x32), got {}", o1.ycc_mem[1]);
        assert_eq!(o2.ycc_mem[1], 0, "expected 0 NOR accesses in ycc.fr80 (128x64), got {}", o2.ycc_mem[1]);
    }

    // 3. randomized combined-fx fuzz pbt across extreme synthetic scenes (64 trials)
    // packed 3d spectral color films (19..=150) + fp/bf profiles (220..=223) + standard (3)
    let film_pool: &[u32] = &[3, 19, 27, 43, 67, 91, 115, 139, 150, 220, 221, 222, 223];
    let scenes = [
        ExtremeScene::Black,
        ExtremeScene::White,
        ExtremeScene::NeonCorners,
        ExtremeScene::SmoothRamp,
        ExtremeScene::NeutralGraySpot,
    ];
    let (fw, fh) = (128u32, 64u32);
    let scene_bufs: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> =
        scenes.iter().map(|&s| make_extreme_ycc(s, fw, fh)).collect();

    for trial in 0..64usize {
        let cm = film_pool[rng.usize(film_pool.len())];
        let cs = rng.range_incl(1, 2); // 1=sRGB, 2=AdobeRGB
        let use_3d = u32::from(cm != 3 && rng.bool());
        let grain_on = u32::from(rng.bool());
        let halo_on = u32::from(rng.bool());
        let fx = use_3d | (grain_on << 1) | (halo_on << 2);
        let grain_lvl = if grain_on != 0 { if rng.bool() { 0 } else { 3 } } else { 0 }; // auto or strong
        let halo_lvl = if halo_on != 0 { if rng.bool() { 0 } else { 3 } } else { 0 };   // auto or strong
        let hdf_lvl = rng.range_incl(0, 3); // off, 1/8, 1/4, 1/2
        let fill = rng.range_incl(0, 3);    // off, +1, +2, -1
        let strength = rng.range_incl(0, 10); // 0, +1..+5, -1..-5
        let qd_fmt = if rng.bool() { rng.range_incl(1, 4) } else { 0 };
        let qword = if qd_fmt != 0 {
            qd_fmt | (rng.range_incl(0, 99) << 3) | (rng.range_incl(1, 12) << 10) | (rng.range_incl(1, 28) << 14)
        } else {
            0
        };
        let scene_idx = trial % scenes.len();
        let scene = scenes[scene_idx];
        let (sy, scb, scr) = &scene_bufs[scene_idx];
        let sframe = YccPlanes { w: fw, h: fh, y: sy, cb: scb, cr: scr };

        let p1d = (hdf_lvl << 19) | (halo_lvl << 13) | (grain_lvl << 11) | (fill << 5) | (fx << 2) | cs;
        let out = run_m5_spatial(&img.firm, &sframe, M5Job { cm, p1d, strength, quartz: qword })
            .unwrap_or_else(|e| {
                panic!(
                    "trial {trial} ({scene:?} cm={cm} p1d={p1d:#x} str={strength} qd={qword:#x}): {e}"
                )
            });

        // strict 0 nor accesses inside ycc.fr80 across all modes (clamp & grain tables pre-staged in cpu sram)
        if out.ycc_ran {
            assert_eq!(
                out.ycc_mem[1], 0,
                "trial {trial}: ycc.fr80 NOR accesses {} != 0 (cm={cm} p1d={p1d:#x})",
                out.ycc_mem[1]
            );
        }

        // check non-quartz top half (y < fh / 2) for catastrophic wraparound bounds
        let top_half = (fw * (fh / 2)) as usize;
        match scene {
            ExtremeScene::White => {
                // white must stay bright (no overflow wrap to dark)
                let min_y = *out.y[..top_half].iter().min().unwrap();
                let mean_y = out.y[..top_half].iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / top_half as f64;
                assert!(
                    mean_y > 200.0 && min_y > 160,
                    "trial {trial}: white wrapped dark (mean_y={mean_y:.1}, min_y={min_y}, cm={cm} p1d={p1d:#x} str={strength})"
                );
            }
            ExtremeScene::Black => {
                // black must stay dark (no underflow wrap to 220..255)
                let max_y = *out.y[..top_half].iter().max().unwrap();
                let mean_y = out.y[..top_half].iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / top_half as f64;
                assert!(
                    mean_y < 60.0 && max_y < 96,
                    "trial {trial}: black wrapped bright (mean_y={mean_y:.1}, max_y={max_y}, cm={cm} p1d={p1d:#x} str={strength})"
                );
            }
            ExtremeScene::SmoothRamp => {
                // left dark edge must remain clearly darker than right bright edge
                let mut left_sum = 0u64;
                let mut right_sum = 0u64;
                for r in 0..(fh / 2) {
                    let row = (r * fw) as usize;
                    left_sum += out.y[row..row + 16].iter().map(|&v| u64::from(v)).sum::<u64>();
                    right_sum += out.y[row + (fw as usize - 16)..row + fw as usize]
                        .iter()
                        .map(|&v| u64::from(v))
                        .sum::<u64>();
                }
                let n = f64::from((fh / 2) * 16);
                let (ly, ry) = (left_sum as f64 / n, right_sum as f64 / n);
                assert!(
                    ry > ly + 120.0,
                    "trial {trial}: ramp inverted/collapsed (left_y={ly:.1}, right_y={ry:.1}, cm={cm} p1d={p1d:#x})"
                );
            }
            ExtremeScene::NeonCorners => {
                // all 4 neon corners avoid catastrophic wraparound: red high Cr, green low Cb/Cr, blue high Cb, white bright Y
                let red_cr = out.cr[(8 * (fw / 2) + 8) as usize];
                let grn_cb = out.cb[(8 * (fw / 2) + (fw / 2 - 8)) as usize];
                let grn_cr = out.cr[(8 * (fw / 2) + (fw / 2 - 8)) as usize];
                let blu_cb = out.cb[((fh - 8) * (fw / 2) + 8) as usize];
                let wht_y = out.y[((fh / 2 + 4) * fw + (fw / 2 + 4)) as usize];
                assert!(
                    red_cr > 135 && grn_cb < 130 && grn_cr < 130 && blu_cb > 135 && wht_y > 190,
                    "trial {trial}: neon corner wrapped (red_cr={red_cr}, grn_cb={grn_cb}, grn_cr={grn_cr}, blu_cb={blu_cb}, wht_y={wht_y}, cm={cm} p1d={p1d:#x})"
                );
            }
            ExtremeScene::NeutralGraySpot => {
                if cm == 3 && halo_on == 0 && grain_on == 0 {
                    let top_c = ((fw / 2) * (fh / 2)) as usize;
                    assert!(
                        out.cb[..top_c].iter().all(|&v| v.abs_diff(128) <= 4)
                            && out.cr[..top_c].iter().all(|&v| v.abs_diff(128) <= 4),
                        "trial {trial}: neutral HDF drifted chroma (cm={cm} p1d={p1d:#x})"
                    );
                }
            }
        }
    }

    // 4. end-to-end dual-cpu camera combined-fx smoke fuzz (6 randomized full-stack m6m+m5 shots)
    let mut cam = Camera::from_package(&img.pkg).expect("boot dp2m for combined fx");
    let nv = cam.stock().nv_block;
    let cam_cms = [14u32, 15, 25, 30, 40, 45];
    for i in 0..6usize {
        let mut scene = vec![0u8; LCD_W * LV_H * 4];
        let v = if i % 2 == 0 { 248u8 } else { 16u8 };
        for px in scene.as_chunks_mut::<4>().0 {
            *px = [v, v, v, 255];
        }
        cam.set_scene_rgba(&scene, LCD_W, LV_H);
        let cm = cam_cms[i % cam_cms.len()];
        let hdf = rng.range_incl(1, 3) as u8;
        let qd = rng.range_incl(1, 4) as u8;
        cam.cpu_mut().w8(nv + 0x05, 1); // 3d spectral
        cam.cpu_mut().w8(nv + 0x06, rng.range_incl(0, 3) as u8); // x3 fill
        cam.cpu_mut().w8(nv + 0x09, if rng.bool() { 1 } else { 4 }); // grain auto/strong
        cam.cpu_mut().w8(nv + 0x0A, if rng.bool() { 1 } else { 4 }); // halation auto/strong
        cam.cpu_mut().w8(nv + 0x10, rng.range_incl(0, 10) as u8); // color effect -5..+5
        cam.cpu_mut().w8(nv + 0x13, (qd << 2) | hdf);
        cam.set_color_mode(cm);
        cam.set_rtc_date(2024, 2, 29);
        cam.press(Key::Shutter);
        assert!(cam.cpu().last_error.is_none(), "cam fuzz #{i}: {:?}", cam.cpu().last_error);
        assert!(cam.in_playback(), "cam fuzz #{i}: did not enter playback");
        let cap = cam.last_capture().expect("cam fuzz capture");
        assert!(cap.m5_insns > 100_000, "cam fuzz #{i}: unexpected low m5_insns={}", cap.m5_insns);
        cam.press(Key::Play);
        assert_eq!(cam.screen_id(), 0x15);
    }
}

#[test]
fn fx04_fx05_to_fx06_5slot_nor_migration_focus_sync_and_torn_flash() {
    // nor bank 0 offsets for struct cs at NOR_REC = 0x400 (firmware/m6m/custom.c)
    const NOR_CS_MAGIC: usize = 0x400;
    const NOR_FX_MAGIC: usize = 0x51C;
    const NOR_FX_SLOTS: usize = 0x520;
    const NOR_FX04_BAK: usize = 0x55C;
    const NOR_QS_MAGIC_V4: usize = 0x568;
    const NOR_QS_SLOTS_V4: usize = 0x56C;
    const NOR_FX05_BAK: usize = 0x561;
    const NOR_QS_MAGIC_V5: usize = 0x570;
    const NOR_QS_SLOTS_V5: usize = 0x574;
    const NOR_FX07_BAK: usize = 0x570;
    const NOR_QS_MAGIC_V7: usize = 0x580;
    const NOR_QS_SLOTS_V7: usize = 0x584;
    const NOR_CS_END: usize = 0x5AE;

    let img = built_dp2m();
    let va = |name: &str| img.syms.get(name).unwrap_or_else(|| panic!("missing {name}")).va();
    let sym_slot_save = va("slot_save") | 1;
    let sym_qs_ext_get = va("qs_ext_get") | 1;
    let sym_qs_slot_valid = va("qs_slot_valid") | 1;
    let sym_get_diff = va("nv_get_diffusion") | 1;
    let sym_get_qd = va("nv_get_quartz_date") | 1;
    let sym_get_ring = va("nv_get_focus_ring") | 1;
    let sym_set_ring = va("nv_set_focus_ring") | 1;
    let sym_get_enlarge = va("nv_get_mf_enlarge") | 1;
    let sym_set_enlarge = va("nv_set_mf_enlarge") | 1;
    let sym_get_peak_mf = va("nv_get_peak_mf_only") | 1;
    let sym_set_peak_mf = va("nv_set_peak_mf_only") | 1;
    let sym_get_dof = va("nv_get_mf_dof") | 1;
    let sym_set_dof = va("nv_set_mf_dof") | 1;
    let sym_get_af_prio = va("nv_get_af_priority") | 1;
    let sym_set_af_prio = va("nv_set_af_priority") | 1;
    let sym_get_cmk = va("nv_get_center_mark") | 1;
    let sym_set_cmk = va("nv_set_center_mark") | 1;
    let sym_get_wake = va("nv_get_lcd_wake") | 1;
    let sym_set_wake = va("nv_set_lcd_wake") | 1;
    let sym_get_zcol = va("nv_get_zebra_col") | 1;
    let sym_set_zcol = va("nv_set_zebra_col") | 1;
    let sym_get_ofr = va("nv_get_outer_frame") | 1;
    let sym_set_ofr = va("nv_set_outer_frame") | 1;

    // exact fx_off[] order in firmware/m6m/custom.c (relative to M_NV_BLOCK)
    let fx_nv_offs: [u32; 13] = [0x04, 0x05, 0x06, 0x07, 0x09, 0x0A, 0x0B, 0x0C, 0x0F, 0x10, 0x11, 0x12, 0x13];
    // custom exposure mode ids for C1, C2, C3, F1, F2
    let slot_modes: [u32; 5] = [5, 6, 7, 9, 10];

    let switch_to_expo = |cam: &mut Camera, target: u32| {
        for _ in 0..14 {
            if cam.expo_mode() == target {
                return;
            }
            cam.press(Key::Mode);
            assert_eq!(cam.screen_id(), 0x17);
            cam.press(Key::DialRight);
            cam.press(Key::Mode);
            assert_eq!(cam.screen_id(), 0x15);
        }
        panic!("failed to reach expo_mode {target} (stuck at {})", cam.expo_mode());
    };

    let read_fx13 = |cam: &Camera| -> [u8; 13] {
        let nv = cam.stock().nv_block;
        std::array::from_fn(|k| cam.cpu().r8(nv + fx_nv_offs[k]))
    };

    let write_fx13 = |cam: &mut Camera, vals: &[u8; 13]| {
        let nv = cam.stock().nv_block;
        for (k, &v) in vals.iter().enumerate() {
            cam.cpu_mut().w8(nv + fx_nv_offs[k], v);
        }
    };

    // 5 custom Focusing settings tuple: (focus_ring 0..3, mf_enlarge 0..4, peak_mf_only 0..1, mf_dof 0..1, af_priority 0..1)
    let read_focus5 = |cam: &mut Camera| -> [u32; 5] {
        let g = |cam: &mut Camera, sym: u32| cam.cpu_mut().call(sym, &[], &[], CALL_SP, MAX_STEPS).expect("focus get").0;
        [
            g(cam, sym_get_ring),
            g(cam, sym_get_enlarge),
            g(cam, sym_get_peak_mf),
            g(cam, sym_get_dof),
            g(cam, sym_get_af_prio),
        ]
    };

    let write_focus5 = |cam: &mut Camera, f: [u32; 5]| {
        let s = |cam: &mut Camera, sym: u32, v: u32| {
            cam.cpu_mut().call(sym, &[v], &[], CALL_SP, MAX_STEPS).expect("focus set");
        };
        s(cam, sym_set_ring, f[0]);
        s(cam, sym_set_enlarge, f[1]);
        s(cam, sym_set_peak_mf, f[2]);
        s(cam, sym_set_dof, f[3]);
        s(cam, sym_set_af_prio, f[4]);
    };

    let check_sanitized_boot = |cam: &mut Camera, label: &str| {
        assert_eq!(cam.screen_id(), 0x15, "{label}: did not land on Live View");
        assert!(cam.cpu().last_error.is_none(), "{label}: CPU error {:?}", cam.cpu().last_error);
        let (diff, _) = cam.cpu_mut().call(sym_get_diff, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_diffusion");
        let (qd, _) = cam.cpu_mut().call(sym_get_qd, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_quartz_date");
        let foc = read_focus5(cam);
        assert!(diff <= 3, "{label}: invalid sanitized diffusion {diff}");
        assert!(qd <= 4, "{label}: invalid sanitized quartz date {qd}");
        assert!(foc[0] <= 3 && foc[1] <= 4 && foc[2] <= 1 && foc[3] <= 1 && foc[4] <= 1, "{label}: invalid focus5 {foc:?}");
        for i in 0..8u32 {
            let (v, _) = cam.cpu_mut().call(sym_qs_ext_get, &[i], &[], CALL_SP, MAX_STEPS).expect("qs_ext_get");
            let (ok, _) = cam.cpu_mut().call(sym_qs_slot_valid, &[v], &[], CALL_SP, MAX_STEPS).expect("qs_slot_valid");
            assert_ne!(ok, 0, "{label}: invalid QS slot {i} = {v:#x}");
        }
    };

    // (a) erased 0xFF NOR flash (both completely blank bank 0 AND valid stock 0x000..0x3FF + erased 0x400..0x800)
    {
        let blank_nor = [0xFFu8; 0x800];
        let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&blank_nor), Some(0xA5), true)
            .expect("boot from all-0xFF erased NOR");
        check_sanitized_boot(&mut cam, "erased-all-ff");
        cam.press(Key::Qs);
        assert_eq!(cam.screen_id(), 0x1A);
        cam.press(Key::Ok);
        assert_eq!(cam.screen_id(), 0x15);
        cam.press(Key::Shutter);
        assert!(cam.in_playback() && cam.cpu().last_error.is_none());
        cam.press(Key::Play);
    }

    // seed 5 distinct custom presets across C1, C2, C3, F1, F2 (color mode + 13 FX bytes + 5 custom Focusing settings + stock AF Limit)
    let slot_cms: [u32; 5] = [14, 25, 30, 40, 45]; // Powder Blue, Velvia 100, Portra 400, Vision3 200T, Tri-X 400
    let slot_fx: [[u8; 13]; 5] = [
        [2, 1, 1, 1, 1, 2, 0, 1, 1, 2, 1, 0, (1 << 2) | 1], // C1: HDF 1/8 + 'YY MM DD
        [4, 1, 2, 2, 2, 3, 1, 2, 0, 5, 2, 0, (2 << 2) | 2], // C2: HDF 1/4 + YYYY MM DD
        [6, 0, 3, 3, 3, 4, 2, 3, 1, 7, 3, 0, (3 << 2) | 3], // C3: HDF 1/2 + MM DD 'YY
        [8, 1, 1, 4, 4, 1, 3, 4, 0, 9, 5, 0, (4 << 2) | 2], // F1: HDF 1/4 + DD MM 'YY
        [9, 0, 2, 5, 2, 2, 4, 5, 1, 10, 7, 0, 3],           // F2: HDF 1/2 + Quartz Off
    ];
    let slot_focus: [[u32; 5]; 5] = [
        [1, 1, 1, 0, 0], // C1: Fast, 1s, MF Only, DoF On, Release
        [2, 2, 0, 1, 1], // C2: Med,  2s, Always,  DoF Off, Focus
        [3, 3, 1, 1, 0], // C3: Fine, 5s, MF Only, DoF Off, Release
        [0, 4, 1, 0, 1], // F1: Std,  Hold, MF Only, DoF On, Focus
        [3, 1, 0, 0, 1], // F2: Fine, 1s, Always,  DoF On, Focus
    ];
    let slot_af_lim: [(u8, i16, i16); 5] = [
        (0, -691, 0),
        (1, -400, -120), // C2 custom AF Limit
        (0, -691, 0),
        (1, -500, -80),
        (1, -300, -40),  // F2 distinct custom AF Limit
    ];
    let p_focus: [u32; 5] = [1, 3, 0, 1, 0];
    let fx06_nor = {
        let mut seed = Camera::from_package(&img.pkg).expect("boot seed camera");
        let nv = seed.stock().nv_block;
        switch_to_expo(&mut seed, 3); // P mode
        for s in 0..5usize {
            seed.set_color_mode(slot_cms[s]);
            write_fx13(&mut seed, &slot_fx[s]);
            write_focus5(&mut seed, slot_focus[s]);
            seed.cpu_mut().w8(nv + 0x85, slot_af_lim[s].0);
            seed.cpu_mut().w16(nv + 0x96, slot_af_lim[s].1 as u16);
            seed.cpu_mut().w16(nv + 0x98, slot_af_lim[s].2 as u16);
            seed.cpu_mut()
                .call(sym_slot_save, &[s as u32], &[], CALL_SP, MAX_STEPS)
                .expect("slot_save");
        }
        // restore P mode settings to distinct baseline before flushing
        seed.set_color_mode(3);
        write_fx13(&mut seed, &[0u8; 13]);
        write_focus5(&mut seed, p_focus);
        seed.cpu_mut().w8(nv + 0x85, 0);
        seed.cpu_mut().w16(nv + 0x96, (-691i16) as u16);
        seed.cpu_mut().w16(nv + 0x98, 0);
        seed.flush_nvram();
        seed.nor_bytes()
    };
    assert_eq!(&fx06_nor[NOR_CS_MAGIC..NOR_CS_MAGIC + 4], b"C4C5");
    assert_eq!(&fx06_nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4], b"FX07");
    assert_eq!(&fx06_nor[NOR_QS_MAGIC_V7..NOR_QS_MAGIC_V7 + 4], b"QS04");

    // also test (a2) stock camera upgrade: valid 0x000..0x3FF + erased 0x400..0x800
    {
        let mut stock_upgrade = fx06_nor;
        stock_upgrade[NOR_CS_MAGIC..].fill(0xFF);
        let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&stock_upgrade), Some(0x5A), true)
            .expect("boot from stock NOR + erased 0x400..0x800");
        check_sanitized_boot(&mut cam, "stock-upgrade-ff-tail");
    }

    // (b) valid legacy "FX04" NOR records across C1/C2/C3/F1/F2 -> lossless migration to FX06
    {
        let mut fx04_nor = fx06_nor;
        let mut custom_qs = [0u16; 8];
        for (i, slot) in custom_qs.iter_mut().enumerate() {
            let off = NOR_QS_SLOTS_V7 + ((i + 1) % 8) * 2;
            *slot = u16::from_be_bytes([fx06_nor[off], fx06_nor[off + 1]]);
        }
        fx04_nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4].copy_from_slice(b"FX04");
        for (s, fx) in slot_fx.iter().enumerate() {
            let off = NOR_FX_SLOTS + s * 12;
            fx04_nor[off..off + 12].copy_from_slice(&fx[..12]);
        }
        let legacy_bak = [1u8, 1, 2, 3, 2, 1, 0, 2, 1, 4, 2, 0];
        fx04_nor[NOR_FX04_BAK..NOR_FX04_BAK + 12].copy_from_slice(&legacy_bak);
        fx04_nor[NOR_QS_MAGIC_V4..NOR_QS_MAGIC_V4 + 4].copy_from_slice(b"QS04");
        for (i, &id) in custom_qs.iter().enumerate() {
            let off = NOR_QS_SLOTS_V4 + i * 2;
            fx04_nor[off..off + 2].copy_from_slice(&id.to_be_bytes());
        }
        fx04_nor[NOR_QS_SLOTS_V4 + 16..NOR_CS_END].fill(0xFF);

        let mut mig = Camera::from_package_cold_boot_fill(&img.pkg, Some(&fx04_nor), Some(0xCC), true)
            .expect("cold boot legacy FX04 NOR");
        check_sanitized_boot(&mut mig, "fx04-migration");

        // verify custom QS04 slots survived FX04 -> FX06 relocation (0x568 -> 0x574)
        for (i, &exp_id) in custom_qs.iter().enumerate() {
            let (got, _) = mig
                .cpu_mut()
                .call(sym_qs_ext_get, &[i as u32], &[], CALL_SP, MAX_STEPS)
                .expect("qs_ext_get after FX04 migration");
            assert_eq!(got as u16, exp_id, "FX04->FX06 migration clobbered QS slot {i}");
        }

        // step through all 5 custom slots and verify lossless preservation + NV_EXTRA_FX == 0 + focus == 0
        for (s, &mode) in slot_modes.iter().enumerate() {
            switch_to_expo(&mut mig, mode);
            assert_eq!(mig.color_mode(), slot_cms[s], "FX04 migration slot {s}: color_mode mismatch");
            let actual = read_fx13(&mig);
            assert_eq!(&actual[..12], &slot_fx[s][..12], "FX04 migration slot {s}: legacy 12 fx bytes mismatch");
            assert_eq!(actual[12], 0, "FX04 migration slot {s}: NV_EXTRA_FX must default to 0");
            assert_eq!(read_focus5(&mut mig), [0, 0, 0, 0, 0], "FX04 migration slot {s}: focus must default to 0");
        }
    }

    // (b2) valid legacy "FX05" NOR records across C1/C2/C3/F1/F2 -> lossless migration to FX06
    {
        let mut fx05_nor = fx06_nor;
        let mut custom_qs = [0u16; 8];
        for (i, slot) in custom_qs.iter_mut().enumerate() {
            let off = NOR_QS_SLOTS_V7 + ((i + 2) % 8) * 2;
            *slot = u16::from_be_bytes([fx06_nor[off], fx06_nor[off + 1]]);
        }
        fx05_nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4].copy_from_slice(b"FX05");
        for (s, fx) in slot_fx.iter().enumerate() {
            let off = NOR_FX_SLOTS + s * 13;
            fx05_nor[off..off + 13].copy_from_slice(fx);
        }
        let legacy_bak = [1u8, 1, 2, 3, 2, 1, 0, 2, 1, 4, 2, 0, 0x0B];
        fx05_nor[NOR_FX05_BAK..NOR_FX05_BAK + 13].copy_from_slice(&legacy_bak);
        fx05_nor[NOR_FX05_BAK + 13..NOR_QS_MAGIC_V5].fill(0);
        fx05_nor[NOR_QS_MAGIC_V5..NOR_QS_MAGIC_V5 + 4].copy_from_slice(b"QS04");
        for (i, &id) in custom_qs.iter().enumerate() {
            let off = NOR_QS_SLOTS_V5 + i * 2;
            fx05_nor[off..off + 2].copy_from_slice(&id.to_be_bytes());
        }
        fx05_nor[NOR_QS_SLOTS_V5 + 16..NOR_CS_END].fill(0xFF);

        let mut mig = Camera::from_package_cold_boot_fill(&img.pkg, Some(&fx05_nor), Some(0xAA), true)
            .expect("cold boot legacy FX05 NOR");
        check_sanitized_boot(&mut mig, "fx05-migration");

        // verify custom QS04 slots survived FX05 -> FX06 relocation (0x570 -> 0x574)
        for (i, &exp_id) in custom_qs.iter().enumerate() {
            let (got, _) = mig
                .cpu_mut()
                .call(sym_qs_ext_get, &[i as u32], &[], CALL_SP, MAX_STEPS)
                .expect("qs_ext_get after FX05 migration");
            assert_eq!(got as u16, exp_id, "FX05->FX06 migration clobbered QS slot {i}");
        }

        // step through all 5 custom slots and verify all 13 FX bytes survived + focus == 0
        for (s, &mode) in slot_modes.iter().enumerate() {
            switch_to_expo(&mut mig, mode);
            assert_eq!(mig.color_mode(), slot_cms[s], "FX05 migration slot {s}: color_mode mismatch");
            assert_eq!(read_fx13(&mig), slot_fx[s], "FX05 migration slot {s}: 13 fx bytes mismatch");
            assert_eq!(read_focus5(&mut mig), [0, 0, 0, 0, 0], "FX05 migration slot {s}: focus must default to 0");
        }

        // edit Focusing in C2 & F2, save, flush -> upgrades NOR on disk to FX06 & persists across next boot
        switch_to_expo(&mut mig, 6); // C2
        write_focus5(&mut mig, [2, 2, 0, 1, 1]);
        mig.cpu_mut().call(sym_slot_save, &[1], &[], CALL_SP, MAX_STEPS).expect("save C2");
        switch_to_expo(&mut mig, 10); // F2
        write_focus5(&mut mig, [3, 4, 1, 0, 1]);
        mig.cpu_mut().call(sym_slot_save, &[4], &[], CALL_SP, MAX_STEPS).expect("save F2");
        switch_to_expo(&mut mig, 3); // back to P
        mig.flush_nvram();
        let upgraded_nor = mig.nor_bytes();
        assert_eq!(&upgraded_nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4], b"FX07");
        assert_eq!(&upgraded_nor[NOR_QS_MAGIC_V7..NOR_QS_MAGIC_V7 + 4], b"QS04");

        let mut after = Camera::from_package_cold_boot_fill(&img.pkg, Some(&upgraded_nor), Some(0x33), true)
            .expect("second cold boot after FX05 -> FX06 upgrade");
        switch_to_expo(&mut after, 10); // F2
        assert_eq!(read_focus5(&mut after), [3, 4, 1, 0, 1], "upgraded F2 Focusing lost");
        switch_to_expo(&mut after, 6); // F2 -> C2
        assert_eq!(read_focus5(&mut after), [2, 2, 0, 1, 1], "upgraded C2 Focusing lost");
        switch_to_expo(&mut after, 5); // untouched C1 stays 0
        assert_eq!(read_focus5(&mut after), [0, 0, 0, 0, 0], "untouched C1 Focusing should stay 0");
        assert!(after.cpu().last_error.is_none());
    }

    // (c) valid "FX06" NOR records: F2 <-> C2 <-> normal P Focusing sync + AF Limit sync + global overlay/setup isolation
    {
        let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&fx06_nor), Some(0x77), true)
            .expect("cold boot valid FX06 NOR");
        check_sanitized_boot(&mut cam, "fx06-roundtrip");
        let nv = cam.stock().nv_block;

        // set non-zero global Live View & Setup settings that MUST remain untouched across all profile switches
        let pc0 = cam.cpu().r8(nv + 0x08);
        let ps0 = cam.cpu().r8(nv + 0x0D);
        cam.cpu_mut().w8(nv + 0x08, (pc0 & !0x03) | 3); // Focus Peaking Color = White (3)
        cam.cpu_mut().w8(nv + 0x0D, (ps0 & !0x03) | 2); // Focus Peaking Level = Low (2)
        cam.cpu_mut().call(sym_set_cmk, &[2], &[], CALL_SP, MAX_STEPS).expect("set center_mark");
        cam.cpu_mut().call(sym_set_wake, &[1], &[], CALL_SP, MAX_STEPS).expect("set lcd_wake");
        cam.cpu_mut().call(sym_set_zcol, &[2], &[], CALL_SP, MAX_STEPS).expect("set zebra_col");
        cam.cpu_mut().call(sym_set_ofr, &[1], &[], CALL_SP, MAX_STEPS).expect("set outer_frame");
        let check_globals = |cam: &mut Camera, ctx: &str| {
            let pc_col = cam.cpu().r8(nv + 0x08) & 0x03;
            let ps_lvl = cam.cpu().r8(nv + 0x0D) & 0x03;
            let cmk = cam.cpu_mut().call(sym_get_cmk, &[], &[], CALL_SP, MAX_STEPS).expect("cmk").0;
            let wake = cam.cpu_mut().call(sym_get_wake, &[], &[], CALL_SP, MAX_STEPS).expect("wake").0;
            let zcol = cam.cpu_mut().call(sym_get_zcol, &[], &[], CALL_SP, MAX_STEPS).expect("zcol").0;
            let ofr = cam.cpu_mut().call(sym_get_ofr, &[], &[], CALL_SP, MAX_STEPS).expect("ofr").0;
            assert_eq!((pc_col, ps_lvl, cmk, wake, zcol, ofr), (3, 2, 2, 1, 2, 1), "{ctx}: global settings mutated");
        };

        // explicit F2 -> C2 -> F2 -> P sequence (direct user scenario)
        switch_to_expo(&mut cam, 10); // P -> F2
        assert_eq!(read_focus5(&mut cam), slot_focus[4], "F2 Focusing mismatch");
        assert_eq!(
            (cam.cpu().r8(nv + 0x85), cam.cpu().r16(nv + 0x96) as i16, cam.cpu().r16(nv + 0x98) as i16),
            slot_af_lim[4],
            "F2 AF Limit mismatch"
        );
        check_globals(&mut cam, "after P->F2");

        switch_to_expo(&mut cam, 6); // F2 -> C2
        assert_eq!(read_focus5(&mut cam), slot_focus[1], "C2 Focusing mismatch after F2->C2");
        assert_eq!(
            (cam.cpu().r8(nv + 0x85), cam.cpu().r16(nv + 0x96) as i16, cam.cpu().r16(nv + 0x98) as i16),
            slot_af_lim[1],
            "C2 AF Limit mismatch after F2->C2"
        );
        check_globals(&mut cam, "after F2->C2");

        switch_to_expo(&mut cam, 10); // C2 -> F2
        assert_eq!(read_focus5(&mut cam), slot_focus[4], "F2 Focusing mismatch after C2->F2");
        check_globals(&mut cam, "after C2->F2");

        switch_to_expo(&mut cam, 3); // F2 -> P (restores pre-custom P Focusing backup)
        assert_eq!(read_focus5(&mut cam), p_focus, "P Focusing backup not restored after F2->P");
        check_globals(&mut cam, "after F2->P");

        // verify all 5 slots C1..F2
        for (s, &mode) in slot_modes.iter().enumerate() {
            switch_to_expo(&mut cam, mode);
            assert_eq!(cam.color_mode(), slot_cms[s], "FX06 slot {s}: color_mode mismatch");
            assert_eq!(read_fx13(&cam), slot_fx[s], "FX06 slot {s}: 13-byte fx record mismatch");
            assert_eq!(read_focus5(&mut cam), slot_focus[s], "FX06 slot {s}: 5 custom Focusing settings mismatch");
            let (diff, _) = cam.cpu_mut().call(sym_get_diff, &[], &[], CALL_SP, MAX_STEPS).expect("diff");
            let (qd, _) = cam.cpu_mut().call(sym_get_qd, &[], &[], CALL_SP, MAX_STEPS).expect("qd");
            assert_eq!(diff as u8, slot_fx[s][12] & 3, "FX06 slot {s}: diffusion getter mismatch");
            assert_eq!(qd as u8, (slot_fx[s][12] >> 2) & 7, "FX06 slot {s}: quartz getter mismatch");
            check_globals(&mut cam, &format!("slot {s}"));
        }
        // verify capture from F1 (mode 9) passes F1's HDF + Quartz Date cleanly through M6M -> M5 IPC
        switch_to_expo(&mut cam, 9);
        cam.set_rtc_date(2026, 4, 17);
        cam.press(Key::Shutter);
        assert!(cam.in_playback() && cam.cpu().last_error.is_none());
        let cmd: [u8; 0x31] = std::array::from_fn(|i| cam.cpu().r8(M6M_CMD_VA + i as u32));
        let (_, job_p1d, _, qword) = unpack_m5_ipc(&img.firm, &cmd).expect("unpack F1 ipc");
        assert_eq!((job_p1d >> 19) & 3, 2, "F1 capture must carry HDF=2");
        assert_eq!(qword & 7, 4, "F1 capture must carry Quartz Date fmt=4");
        cam.press(Key::Play);
    }

    // (d) randomly torn & corrupted "FX06" NOR records (0xFF tails, truncated writes, bit flips)
    let mut rng = Rng::from_env(0xF806_7041);
    let deterministic_cuts: &[usize] = &[
        NOR_CS_MAGIC + 2,     // torn inside "C4C5" magic
        NOR_CS_MAGIC + 0x40,  // torn mid F1 slot[0]
        NOR_CS_MAGIC + 0xD0,  // torn mid F2 slot[1]
        NOR_FX_MAGIC + 2,     // torn inside "FX06" magic
        NOR_FX_SLOTS + 20,    // torn mid fx[5][14]
        NOR_FX07_BAK + 5,     // torn mid fx_bak[14]
        NOR_QS_MAGIC_V7 + 2,  // torn inside "QS04" magic
        NOR_QS_SLOTS_V7 + 7,  // torn mid qs[8]
    ];
    for trial in 0..16usize {
        let mut torn = fx06_nor;
        let cut = if trial < deterministic_cuts.len() {
            deterministic_cuts[trial]
        } else {
            rng.range_incl(NOR_CS_MAGIC as u32, (NOR_CS_END - 1) as u32) as usize
        };
        // simulate interrupted flash erase/program: 0xFF tail (most trials), 0x00 tail, or random byte corruption
        match trial % 4 {
            0 | 1 => torn[cut..NOR_CS_END].fill(0xFF),
            2 => torn[cut..NOR_CS_END].fill(0x00),
            _ => {
                for b in &mut torn[cut..NOR_CS_END] {
                    *b = rng.next_u8();
                }
            }
        }
        // also corrupt NV_EXTRA_FX and packed Focusing byte (OOB mf_enlarge = 5..7) on half the trials
        if (trial & 1) == 1 {
            torn[NOR_FX_SLOTS + (trial % 5) * 16 + 12] = rng.next_u8() | 0x80;
            torn[NOR_FX_SLOTS + (trial % 5) * 16 + 13] = rng.next_u8() | 0x70;
        }

        let dirty_bss = rng.next_u8();
        let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&torn), Some(dirty_bss), true)
            .unwrap_or_else(|e| panic!("torn FX06 trial {trial} (cut={cut:#x}, bss={dirty_bss:#04x}) failed: {e}"));
        check_sanitized_boot(&mut cam, &format!("torn-fx06-{trial}"));

        // verify UI navigation (QS + Menu + MODE strip) and capture all survive torn NOR cleanly
        cam.press(Key::Qs);
        assert_eq!(cam.screen_id(), 0x1A);
        cam.press(Key::Qs);
        cam.press(Key::Ok);
        assert_eq!(cam.screen_id(), 0x15);

        cam.press(Key::Menu);
        assert_eq!(cam.screen_id(), 0x1B);
        cam.press(Key::Menu);
        assert_eq!(cam.screen_id(), 0x15);

        cam.press(Key::Mode);
        assert_eq!(cam.screen_id(), 0x17);
        cam.press(Key::DialRight);
        cam.press(Key::Mode);
        assert_eq!(cam.screen_id(), 0x15);

        if trial % 4 == 0 {
            cam.press(Key::Shutter);
            assert!(cam.in_playback(), "torn trial {trial}: shutter failed");
            cam.press(Key::Play);
            assert_eq!(cam.screen_id(), 0x15);
        }
        assert!(cam.cpu().last_error.is_none(), "torn trial {trial}: {:?}", cam.cpu().last_error);
    }
}
