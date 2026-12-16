use std::cell::RefCell;
use std::rc::Rc;

use crate::fr80::Emulator as Fr80Emu;
use crate::ipc::CMD20_LEN;

use super::isp::{apply_luma_sharpness, develop_pixel, sensor_noise_rgb, ycbcr_to_rgb};
use super::{Camera, ExposureParams, LCD_W, LV_H};

// M5Slave (Firm.bin) layout & hooks
pub(crate) const M5_DELTA: u32 = 0x0003_BF80;
pub(crate) const M5_FLASH_LIMIT: usize = 0x007C_4080;
pub(crate) const M5_STD_LUT_VA: u32 = 0x0054_CC94;
const M5_MONO_LUT_VA: u32 = 0x0055_2C94;
const M5_MATRIX_HOOK: u32 = 0x005D_0000;
const M5_LUTSEL_HOOK: u32 = 0x005D_0180;
const M5_MCAS_HOOK: u32 = 0x005D_0200;
const M5_CS_SET_HOOK: u32 = 0x005D_0300;
const M5_IPC_UNPK_HOOK: u32 = 0x005D_0340;
const M5_SPATIAL_DRV_SITE: u32 = 0x004D_7222;
const M5_SPATIAL_DRV_DEFAULT: u32 = 0x005D_1500;

const M5_SYM_GET_JOB_LDC: u32 = 0x004D_D55C;
const M5_SYM_GET_CM: u32 = 0x004D_D702;
const M5_SYM_GET_P1D: u32 = 0x004D_D72A;
const M5_SYM_ORIG_IPC: u32 = 0x004D_CC48;
const M5_SYM_ORIG_CS: u32 = 0x0049_7674;
const M5_SYM_ORIG_CC: u32 = 0x0053_BEF0;
const M5_SYM_ORIG_CC_CM: u32 = 0x0053_C178;
const M5_SYM_ORIG_LUT: u32 = 0x0049_50E0;
const M5_SYM_COMMIT_CC: u32 = 0x004B_1F20;
const M5_SYM_SET_GMACTL: u32 = 0x004B_2BC6;
const M5_SYM_ORIG_MCAS: u32 = 0x004B_3546;
const M5_SYM_MEMCPY: u32 = 0x004A_201C;
const M5_SYM_COMMIT_MCAS: u32 = 0x004B_2088;
const M5_SYM_STRIDE_DEFAULT: u32 = 0x0049_07CA;
const M5_SYM_GET_IMG_DIM: u32 = 0x004D_4E56;
const M5_RAM_CC_ACTIVE: u32 = 0x8000_CC44;
const M5_RAM_CS_FLAG: u32 = 0x8000_1B88;
const M5_SCRATCH_BASE: u32 = 0x8010_0000;
const M5_SCRATCH_STRENGTH: u32 = 0x8010_4548;
const M5_SCRATCH_QUARTZ_DATE: u32 = 0x8010_454C;
const M5_SCRATCH_LEN: usize = 0x1C300;
// SD LUT push (hooks/link.fr80): link task reply & exec call sites, {state + push id per job, 8 entries by push id},
// msg, RX payload, reply buffer
const M5_LINK_REPLY_SITE: u32 = 0x004E_14DE;
const M5_LINK_EXEC_SITE: u32 = 0x004E_2A7A;
const M5_SYM_LINK_REPLY: u32 = 0x004E_20EE;
const M5_LP_RAM: [(u32, usize); 2] = [(0x8010_A000, 0x28), (0x8011_4000, 0x8280)];
const M5_LINK_MSG: u32 = 0x8008_0600;
const M5_LINK_RX: u32 = 0x8001_6B06;
const M5_LINK_TX: u32 = 0x8001_6A04;
const M5_IMG_VA: [u32; 3] = [0x8200_0000, 0x8300_0000, 0x8380_0000];

struct M5HookState {
    cc: [i32; 9],
    mcas_buf_va: u32,
    gma_shared: bool,
    b2y_lut_va: [u32; 4],
}
type M5CaptureOut = (Vec<u8>, (u16, u16), u64);

fn m5_lp_load(e: &mut Fr80Emu, lp: &[Vec<u8>; 2]) {
    for (&(va, len), d) in M5_LP_RAM.iter().zip(lp) {
        if d.len() == len {
            for (i, &b) in d.iter().enumerate() {
                e.w8(va + i as u32, b);
            }
        }
    }
}

fn m5_lp_save(e: &Fr80Emu, lp: &mut [Vec<u8>; 2]) {
    for (&(va, len), d) in M5_LP_RAM.iter().zip(lp) {
        *d = (0..len as u32).map(|i| e.r8(va + i)).collect();
    }
}

/// one M6M -> M5 link frame through the M5 link task's reply & exec calls; `lp` is the M5's LP RAM between frames
pub(crate) fn m5_link_frame(flash: &[u8], lp: &mut [Vec<u8>; 2], f: &[u8]) -> Result<Vec<u8>, String> {
    const NAK: [u8; 2] = [0xF8, 0x08];
    let mut e = Fr80Emu::new(flash, M5_DELTA);
    let reply_va = e.r32(M5_LINK_REPLY_SITE + 2);
    // stock M5 doesn't know 0x6C; a bad sum turns the cmd into 1
    if reply_va == M5_SYM_LINK_REPLY || f.len() < 3 || f.len() != usize::from(f[1]) + 3 || f.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
        return Ok(NAK.to_vec());
    }
    for (va, len) in M5_LP_RAM {
        e.map_sdram(va, len);
    }
    m5_lp_load(&mut e, lp);
    for (i, &b) in f[2..f.len() - 1].iter().enumerate() {
        e.w8(M5_LINK_RX + i as u32, b);
    }
    e.w8(M5_LINK_MSG, f[0]);
    e.w8(M5_LINK_MSG + 1, f[1]);
    e.w8(M5_LINK_MSG + 2, f[f.len() - 1]);
    e.w32(M5_LINK_MSG + 4, M5_LINK_RX);
    e.r[14] = 0x8008_0200;
    let mut reply = Vec::new();
    for va in [reply_va, e.r32(M5_LINK_EXEC_SITE + 2)] {
        e.r[4] = M5_LINK_MSG;
        e.r[15] = 0x8008_0100;
        e.run(va, 200_000).map_err(|err| format!("M5 link 0x{:02X} @ {va:#x}: {err}", f[0]))?;
        if reply.is_empty() {
            reply = (0..e.r[4].min(64)).map(|i| e.r8(M5_LINK_TX + i)).collect();
        }
    }
    m5_lp_save(&e, lp);
    Ok(reply)
}

#[expect(clippy::too_many_arguments, reason = "M5 capture passes full camera ISP exposure and tone state")]
pub(crate) fn run_m5_capture(
    cam: &mut Camera,
    cmd_va_m6m: u32,
    packed_cm: u8,
    p1d: u8,
    exp: ExposureParams,
    wb_mat: [i32; 9],
    sharp: u8,
    contrast: u8,
    sat: u8,
) -> Result<M5CaptureOut, String> {
    let mut emu = Fr80Emu::new(&cam.m5_flash, M5_DELTA);
    let mut m5_insns = 0u64;
    let has_m5_hooks = emu.r16(M5_MATRIX_HOOK) != 0;

    emu.map_sdram(M5_SCRATCH_BASE, M5_SCRATCH_LEN);
    let job = {
        let mut hw = cam.hw.borrow_mut();
        let job = hw.m5_job;
        hw.m5_job = (job + 1) % 24;
        if has_m5_hooks {
            m5_lp_load(&mut emu, &hw.m5_lp);
        }
        job
    };

    // M5 job slot: +0x150 is color mode, +0x14C is p1d
    let ipc_va: u32 = 0x8008_1000;
    let slot_va: u32 = 0x8008_1200;
    for i in 0..CMD20_LEN as u32 {
        emu.w8(ipc_va + i, cam.cpu.r8(cmd_va_m6m + i));
    }
    let stock_m5_cm = match packed_cm {
        1 => 1u32, // Sepia
        2 => 2u32, // Monochrome
        _ => 3u32,
    };
    emu.w32(slot_va + 0x150, stock_m5_cm);
    emu.w32(slot_va + 0x14C, (p1d & 3).max(1) as u32);
    if has_m5_hooks {
        emu.r[14] = 0x8008_0800;
        emu.r[15] = 0x8008_0400;
        emu.w32(0x8008_0800 + 8, ipc_va);
        emu.w32(0x8008_0800 - 16, 0);
        emu.r[4] = job;
        emu.r[5] = slot_va;
        emu.set_handler(M5_SYM_ORIG_IPC, |e| e.rp);
        m5_insns += emu.run(M5_IPC_UNPK_HOOK, 200_000).map_err(|e| format!("M5 ipc_unpk: {e}"))?;
        m5_lp_save(&emu, &mut cam.hw.borrow_mut().m5_lp);
    }
    let job_cm = emu.r32(slot_va + 0x150);
    let job_p1d = emu.r32(slot_va + 0x14C);
    let cs_val = (job_p1d & 3).max(1);
    if has_m5_hooks {
        emu.r[4] = job_p1d;
        emu.set_handler(M5_SYM_ORIG_CS, |e| e.rp);
        m5_insns += emu.run(M5_CS_SET_HOOK, 1_000).map_err(|e| format!("M5 cs_set: {e}"))?;
    }
    let active_strength = emu.r32(M5_SCRATCH_STRENGTH);
    let active_quartz_date = emu.r32(M5_SCRATCH_QUARTZ_DATE);

    emu.w32(M5_RAM_CS_FLAG, cs_val);
    for (k, &v) in wb_mat.iter().enumerate() {
        emu.w16(M5_RAM_CC_ACTIVE + (k as u32) * 2, (v as u16) & 0x0FFF);
    }
    let state = Rc::new(RefCell::new(M5HookState {
        cc: wb_mat,
        mcas_buf_va: 0,
        gma_shared: true,
        b2y_lut_va: [0; 4],
    }));
    if has_m5_hooks {
        emu.set_handler(M5_SYM_ORIG_CC, |e| e.rp);
        emu.set_handler(M5_SYM_ORIG_CC_CM, |e| e.rp);
        {
            let st = Rc::clone(&state);
            emu.set_handler(M5_SYM_COMMIT_CC, move |e| {
                let mut m = [0i32; 9];
                for (k, slot) in m.iter_mut().enumerate() {
                    let raw = e.r16(e.r[4] + 2 + (k as u32) * 2) as i32;
                    *slot = if raw & 0x800 != 0 { raw - 4096 } else { raw };
                }
                st.borrow_mut().cc = m;
                e.rp
            });
        }
        emu.r[14] = 0x8008_0200;
        emu.r[15] = 0x8008_0100;
        emu.w32(0x8008_0200 + 12, job_cm);
        m5_insns += emu.run(M5_MATRIX_HOOK, 10_000).map_err(|e| format!("M5 matrix: {e}"))?;
    }

    let lut_va = if has_m5_hooks {
        emu.set_handler(M5_SYM_ORIG_LUT, |e| {
            e.r[4] = if e.r[5] == 2 { M5_MONO_LUT_VA } else { M5_STD_LUT_VA };
            e.rp
        });
        emu.r[5] = job_cm;
        emu.r[15] = 0x8008_0100;
        m5_insns += emu.run(M5_LUTSEL_HOOK, 200_000).map_err(|e| format!("M5 lutsel: {e}"))?;
        emu.r[4]
    } else if job_cm == 2 {
        M5_MONO_LUT_VA
    } else {
        M5_STD_LUT_VA
    };

    state.borrow_mut().b2y_lut_va = [lut_va; 4];
    if has_m5_hooks {
        {
            let st = Rc::clone(&state);
            emu.set_handler(M5_SYM_SET_GMACTL, move |e| {
                st.borrow_mut().gma_shared = e.r[4] != 0;
                e.rp
            });
        }
        {
            let st = Rc::clone(&state);
            emu.set_handler(M5_SYM_ORIG_MCAS, move |e| {
                let ch = e.r[4] as usize;
                if ch < 4 && e.r[5] != 0 {
                    st.borrow_mut().b2y_lut_va[ch] = e.r[5];
                }
                e.rp
            });
        }
        emu.set_handler(M5_SYM_GET_CM, move |e| {
            e.r[4] = job_cm;
            e.rp
        });
        emu.set_handler(M5_SYM_GET_P1D, move |e| {
            e.r[4] = job_p1d;
            e.rp
        });
        emu.set_handler(M5_SYM_MEMCPY, |e| {
            let (dst, src, n) = (e.r[4], e.r[5], e.r[6]);
            for i in 0..n {
                let b = e.r8(src + i);
                e.w8(dst + i, b);
            }
            e.rp
        });
        {
            let st = Rc::clone(&state);
            emu.set_handler(M5_SYM_COMMIT_MCAS, move |e| {
                st.borrow_mut().mcas_buf_va = e.r[5];
                e.rp
            });
        }
        emu.r[4] = 0;
        emu.r[5] = lut_va;
        emu.r[6] = 0x1000;
        emu.r[14] = 0x8008_0200;
        emu.r[15] = 0x8008_0180;
        emu.w32(0x8008_0200 + 16, 1);
        m5_insns += emu.run(M5_MCAS_HOOK, 500_000).map_err(|e| format!("M5 mcas: {e}"))?;
    }

    let (cc, lut_vas, gma_shared, mcas_va) = {
        let st = state.borrow();
        (st.cc, st.b2y_lut_va, st.gma_shared, st.mcas_buf_va)
    };
    let read_lut4096 = |va: u32| -> [u8; 4096] {
        let mut buf = [0u8; 4096];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = emu.r8(va + i as u32);
        }
        buf
    };
    let (lut_r, lut_g, lut_b) = if gma_shared {
        let shared = read_lut4096(lut_vas[0]);
        (shared, shared, shared)
    } else {
        (read_lut4096(lut_vas[1]), read_lut4096(lut_vas[2]), read_lut4096(lut_vas[3]))
    };
    let mcas_sectors = (mcas_va != 0).then(|| {
        let mut mck = [[0i32; 9]; 12];
        for (s, sec) in mck.iter_mut().enumerate() {
            let base = mcas_va + 0x46 + (s as u32) * 0x1E;
            for (k, v) in sec.iter_mut().enumerate() {
                *v = (emu.r16(base + (k as u32) * 2) as i16) as i32;
            }
        }
        mck
    });

    let is_stock_sepia = packed_cm == 1;
    let is_stock_mono = packed_cm == 2;
    let stock_chroma = match packed_cm {
        4 => 292, // Vivid
        5 => 228, // Neutral
        6 => 244, // Portrait
        7 => 280, // Landscape
        _ => 256,
    };
    let contrast_q8 = 256 + ((contrast as i32) - 5) * 26;
    let chroma_q8 = ((stock_chroma * (256 + ((sat as i32) - 5) * 32)) >> 8).clamp(0, 640);

    let mut y_plane = vec![0u8; LCD_W * LV_H];
    let mut cb_plane = vec![0u8; (LCD_W / 2) * LV_H];
    let mut cr_plane = vec![0u8; (LCD_W / 2) * LV_H];
    let inv = &cam.m5_inv_lut;

    for y in 0..LV_H {
        let row_px = y * LCD_W;
        let c_row = y * (LCD_W / 2);
        for pair in 0..(LCD_W / 2) {
            let mut ys = [0i32; 2];
            let mut r_sum = 0i32;
            let mut g_sum = 0i32;
            let mut b_sum = 0i32;
            for (k, y_out) in ys.iter_mut().enumerate() {
                let px_idx = row_px + pair * 2 + k;
                let noise = (exp.noise_amp > 0)
                    .then(|| sensor_noise_rgb(px_idx as u32 ^ 0x5A5A_5A5A, exp.noise_amp));
                let [r, g, b] = develop_pixel(
                    cam.scene_srgb[px_idx],
                    inv,
                    exp.gain_q8,
                    noise,
                    4095,
                    &cc,
                    mcas_sectors.as_ref(),
                    &lut_r,
                    &lut_g,
                    &lut_b,
                    contrast_q8,
                );
                *y_out = (77 * r + 150 * g + 29 * b + 128) >> 8;
                r_sum += r;
                g_sum += g;
                b_sum += b;
            }
            y_plane[row_px + pair * 2] = ys[0].clamp(0, 255) as u8;
            y_plane[row_px + pair * 2 + 1] = ys[1].clamp(0, 255) as u8;
            let (cb, cr) = if is_stock_mono {
                (128, 128)
            } else if is_stock_sepia {
                (108, 148)
            } else {
                let r_avg = (r_sum + 1) >> 1;
                let g_avg = (g_sum + 1) >> 1;
                let b_avg = (b_sum + 1) >> 1;
                let mut cb_d = (-43 * r_avg - 85 * g_avg + 128 * b_avg + 128) >> 8;
                let mut cr_d = (128 * r_avg - 107 * g_avg - 21 * b_avg + 128) >> 8;
                if chroma_q8 != 256 {
                    cb_d = (cb_d * chroma_q8 + 128) >> 8;
                    cr_d = (cr_d * chroma_q8 + 128) >> 8;
                }
                (cb_d + 128, cr_d + 128)
            };
            cb_plane[c_row + pair] = cb.clamp(0, 255) as u8;
            cr_plane[c_row + pair] = cr.clamp(0, 255) as u8;
        }
    }
    if sharp != 5 {
        apply_luma_sharpness(&mut y_plane, LCD_W, LV_H, (sharp as i32) - 5, &mut cam.luma_src);
    }

    let mut drv = Fr80Emu::new(&cam.m5_flash, M5_DELTA);
    let p_y = drv.map_sdram(M5_IMG_VA[0], y_plane.len());
    let p_cb = drv.map_sdram(M5_IMG_VA[1], cb_plane.len());
    let p_cr = drv.map_sdram(M5_IMG_VA[2], cr_plane.len());
    drv.sdram[p_y].data.copy_from_slice(&y_plane);
    drv.sdram[p_cb].data.copy_from_slice(&cb_plane);
    drv.sdram[p_cr].data.copy_from_slice(&cr_plane);
    drv.map_sdram(M5_SCRATCH_BASE, M5_SCRATCH_LEN);
    drv.w32(M5_SCRATCH_STRENGTH, active_strength);
    drv.w32(M5_SCRATCH_QUARTZ_DATE, active_quartz_date);

    let emu_fp: u32 = 0x8008_0200;
    let emu_sp: u32 = 0x8008_0100;
    for (i, &va) in M5_IMG_VA.iter().enumerate() {
        drv.w32(emu_fp - 168 + (i as u32) * 4, va);
    }
    drv.r[14] = emu_fp;
    drv.r[15] = emu_sp;
    drv.w32(emu_fp + 8, job);
    drv.w32(emu_fp - 52, 1);
    drv.r[4] = job;

    drv.set_handler(M5_SYM_GET_JOB_LDC, |e| {
        e.r[4] = 0;
        e.rp
    });
    drv.set_handler(M5_SYM_GET_P1D, move |e| {
        e.r[4] = job_p1d;
        e.rp
    });
    drv.set_handler(M5_SYM_GET_CM, move |e| {
        e.r[4] = job_cm;
        e.rp
    });
    drv.set_handler(M5_SYM_GET_IMG_DIM, |e| {
        e.r[4] = if e.r[4] == 0 { LCD_W as u32 } else { LV_H as u32 };
        e.rp
    });
    drv.set_handler(M5_SYM_STRIDE_DEFAULT, |e| {
        e.r[4] = LCD_W as u32;
        e.rp
    });

    // LUTs the M6M pushed over the link (m5_link_frame) & the push id per job
    if has_m5_hooks {
        m5_lp_load(&mut drv, &cam.hw.borrow().m5_lp);
    }

    let spatial_drv_va = if drv.r16(M5_SPATIAL_DRV_SITE) == 0x9F8C {
        drv.r32(M5_SPATIAL_DRV_SITE + 2)
    } else {
        M5_SPATIAL_DRV_DEFAULT
    };
    if has_m5_hooks {
        m5_insns += drv.run(spatial_drv_va, 80_000_000).map_err(|e| format!("M5 spatial: {e}"))?;
    }

    let yp = &drv.sdram[p_y].data;
    let cbp = &drv.sdram[p_cb].data;
    let crp = &drv.sdram[p_cr].data;
    let mut rgba = vec![0u8; LCD_W * LV_H * 4];
    for y in 0..LV_H {
        let y_row = y * LCD_W;
        let c_row = y * (LCD_W / 2);
        for pair in 0..(LCD_W / 2) {
            let cb = cbp[c_row + pair] as i32;
            let cr = crp[c_row + pair] as i32;
            let [r0, g0, b0] = ycbcr_to_rgb(yp[y_row + pair * 2] as i32, cb, cr);
            let [r1, g1, b1] = ycbcr_to_rgb(yp[y_row + pair * 2 + 1] as i32, cb, cr);
            let p = (y_row + pair * 2) * 4;
            rgba[p] = r0;
            rgba[p + 1] = g0;
            rgba[p + 2] = b0;
            rgba[p + 3] = 255;
            rgba[p + 4] = r1;
            rgba[p + 5] = g1;
            rgba[p + 6] = b1;
            rgba[p + 7] = 255;
        }
    }
    // mirror m5 crop_prev bars on the 640x424 playback frame and record saved JPEG dimensions
    let crop_mode = (job_p1d >> 8) & 7;
    let saved_dims = match crop_mode {
        1 => (4704u16, 2016u16), // 21:9
        2 => (4704, 2640),       // 16:9
        3 => (3136, 3136),       // 1:1
        4 => (3648, 3136),       // 7:6
        5 => (4192, 3136),       // 4:3
        6 => (4416, 3136),       // A Size
        _ => (4704, 3136),       // 3:2
    };
    match crop_mode {
        1 | 2 => {
            let bar_h = if crop_mode == 1 { 78 } else { 36 };
            for y in (0..bar_h).chain(LV_H - bar_h..LV_H) {
                rgba[y * LCD_W * 4..(y + 1) * LCD_W * 4].as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
            }
        }
        3..=6 => {
            let bar_w = match crop_mode {
                3 => 114,
                4 => 76,
                5 => 40,
                _ => 26,
            };
            for y in 0..LV_H {
                let row = rgba[y * LCD_W * 4..(y + 1) * LCD_W * 4].as_chunks_mut::<4>().0;
                row[..bar_w].fill([0, 0, 0, 255]);
                row[LCD_W - bar_w..].fill([0, 0, 0, 255]);
            }
        }
        _ => {}
    }
    Ok((rgba, saved_dims, m5_insns))
}
