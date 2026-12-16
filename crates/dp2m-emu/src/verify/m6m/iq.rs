use std::cell::RefCell;
use std::rc::Rc;

use crate::image::END;
use crate::machine::{Machine, STACK};
use crate::stock;

use super::super::{Build, Report};
use super::model_addrs;

pub(super) fn check_long_exp_and_btop(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let m_key0 = s.key0_word;

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let nor_buf = 0xA092_0000u32;
    let nv_dst = 0xA092_1000u32;
    let flushed_gl = Rc::new(std::cell::Cell::new((0u32, 0u32)));
    {
        let fg = Rc::clone(&flushed_gl);
        let nor_iq = 0x400 + stock::CS_IQ_CUR_OFF as u32;
        let nor_crc = 0x400 + stock::CS_CRC_OFF as u32;
        m.stub_on(b.sym("stock_nor_write"), move |cpu| {
            let (off, n, buf) = (cpu.r[0], cpu.r[1], cpu.r[2]);
            if off <= nor_iq && off + n >= nor_crc + 4 {
                fg.set((cpu.r32(buf + (nor_crc - off)), cpu.r32(buf + (nor_iq - off))));
            }
            Some(0)
        });
    }
    let cc_lv: [i16; 9] = [210, -45, -18, -32, 195, -24, -14, -52, 224];
    let got_mat = Rc::new(RefCell::new(None::<[i16; 9]>));
    let hit_stock_lv = Rc::new(std::cell::Cell::new(0u32));
    {
        let gm = Rc::clone(&got_mat);
        m.stub_on(b.sym("stock_b2y_set_mat"), move |cpu| {
            let p = cpu.r[0];
            let mut row = [0i16; 9];
            for (k, slot) in row.iter_mut().enumerate() {
                let raw = cpu.r16(p + (k as u32) * 2);
                *slot = ((raw << 4) as i16) >> 4;
            }
            *gm.borrow_mut() = Some(row);
            Some(0)
        });
    }
    {
        let hs = Rc::clone(&hit_stock_lv);
        m.stub_on(b.sym("stock_lv_cmcm"), move |_| {
            hs.set(hs.get() + 1);
            Some(0)
        });
    }
    m.stub_on(b.sym("stock_lv_mono"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_mono"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_mcas"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_gamma"), |_| Some(0));
    m.stub_on(b.sym("stock_get_lv_ccn"), move |cpu| {
        let p = cpu.r[0];
        for (k, &v) in cc_lv.iter().enumerate() {
            cpu.w16(p + 10 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        Some(0)
    });

    // X3F Compatibility Mode defaults to On (1), & CRC-32 NOR round-trip preserves both On (1) and Off (0)
    let x3f_def = m.call(b.sym("iq_get_x3f_compat"), &[])?;
    m.wr(nor_buf, &[0u8; 0x600]);
    m.w32(nor_buf + 0x400, stock::CS_MAGIC);
    m.w32(nor_buf + 0x400 + stock::CS_IQ_CUR_OFF as u32, 0x8024_0600);
    let cs_crc = stock::cs_crc32(&m.rd(nor_buf + 0x400, stock::CS_CRC_OFF));
    m.w32(nor_buf + 0x400 + stock::CS_CRC_OFF as u32, cs_crc);
    m.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    m.call(b.sym("nv_flush_write"), &[0x08, 0x100, nv_dst])?;
    let on_rt = (
        m.call(b.sym("iq_get_dr_mode"), &[])?,
        m.call(b.sym("iq_get_long_exp"), &[])?,
        m.call(b.sym("iq_get_pocket_lock"), &[])?,
        m.call(b.sym("iq_get_x3f_compat"), &[])?,
        flushed_gl.get(),
    );
    // verify Off (0) persists across NOR flush & reload without reverting to default On
    m.w32(nor_buf + 0x400 + stock::CS_IQ_CUR_OFF as u32, 0x8024_0200);
    let cs_crc_off = stock::cs_crc32(&m.rd(nor_buf + 0x400, stock::CS_CRC_OFF));
    m.w32(nor_buf + 0x400 + stock::CS_CRC_OFF as u32, cs_crc_off);
    m.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    m.call(b.sym("nv_flush_write"), &[0x08, 0x100, nv_dst])?;
    let off_rt = (m.call(b.sym("iq_get_x3f_compat"), &[])?, flushed_gl.get());
    r.eq(
        (x3f_def, on_rt, off_rt),
        (1, (2, 9, 1, 1, (cs_crc, 0x8024_0600)), (0, (cs_crc_off, 0x8024_0200))),
        "cs NOR load & flush default X3F Compatibility Mode On & preserve both On/Off w/ Pocket Lock, DR400, & long_exp",
    );

    let meta_base = 0xA093_2000u32;
    let cmd_va = 0xA093_4000u32;
    let cs_slot_va = 0xA093_4100u32;
    m.wr(meta_base, &[0u8; 0x1000]);
    m.w16(meta_base + 0xF60 - 0x64, 100);
    m.call(b.sym("lv_mark_ready"), &[])?;
    let exp_top: [i16; 9] = [0, 0, 128, 0, 0, 128, 0, 0, 128];

    let mut ipc_bad = Vec::new();
    for cm in [1u32, 2, 3] {
        m.wr(cmd_va, &[0u8; 0x40]);
        m.w32(cs_slot_va, 0);
        m.w8(meta_base + 0xF60 + 0x1E, cm as u8);
        m.call(b.sym("ipc_pack"), &[cmd_va, meta_base + 0xF60, cs_slot_va])?;
        let c32 = m.u8(cmd_va + 0x32);
        if c32 != 0 {
            ipc_bad.push((cm, c32));
        }
    }
    r.eq(ipc_bad, vec![], "ipc_pack zeroes cmd[0x32]");
    m.w8(b.sym("lp_job_id"), 0x5A);
    m.wr(cmd_va, &[0u8; 0x40]);
    m.call(b.sym("ipc_pack"), &[cmd_va, meta_base + 0xF60, cs_slot_va])?;
    let c32 = m.u8(cmd_va + 0x32);
    m.w8(b.sym("lp_job_id"), 0);
    r.eq(c32, 0x5A << 1, "ipc_pack puts the SD LUT push id in cmd[0x32] [7:1]");

    // BTOP standalone Color Mode (packed 233) emits direct Q7 [0, 0, 128]
    if let Some(btop) = b.catalog.films.iter().find(|f| f.packed == 233) {
        *got_mat.borrow_mut() = None;
        hit_stock_lv.set(0);
        m.call(b.sym("lv_cmcm_hook"), &[1, btop.cm])?;
        r.eq(
            (*got_mat.borrow(), hit_stock_lv.get()),
            (Some(exp_top), 0),
            "BTOP color mode (packed 233) emits direct Q7 [0, 0, 128] in LV",
        );
    }

    // 2. long exposure: long-exposure >60s timeout fix, lock-free countdown hud, [OK] early-close & race guard
    let mut lm = b.mach(0);
    lm.load_nv_defaults();
    let now_ms = Rc::new(std::cell::Cell::new(1000u64));
    let psave_in = Rc::new(std::cell::Cell::new(0u32));
    let psave_rel = Rc::new(std::cell::Cell::new(0u32));
    let stock_wait_cnt = Rc::new(std::cell::Cell::new(0u32));
    let wake_cnt = Rc::new(std::cell::Cell::new(0u32));
    let alarm_stop_id = Rc::new(std::cell::Cell::new(0xFFFFu32));
    let dly_ms = Rc::new(std::cell::Cell::new(0u32));
    let tmr_stop_ch = Rc::new(std::cell::Cell::new(0xFFFFu32));
    let close_cnt = Rc::new(std::cell::Cell::new(0u32));
    let pol_rc = Rc::new(std::cell::Cell::new(-50i32));
    let hud_saw_amber = Rc::new(std::cell::Cell::new(false));
    let hud_saw_cyan = Rc::new(std::cell::Cell::new(false));
    let alarm_fire_ms = Rc::new(std::cell::Cell::new(u64::MAX));
    let ok_press_ms = Rc::new(std::cell::Cell::new(u64::MAX));

    {
        let t = Rc::clone(&now_ms);
        lm.stub_on(b.sym("stock_get_tim"), move |cpu| {
            let v = t.get();
            cpu.w32(cpu.r[0], (v >> 32) as u32);
            cpu.w32(cpu.r[0] + 4, v as u32);
            Some(0)
        });
    }
    {
        let p = Rc::clone(&psave_in);
        lm.stub_on(b.sym("stock_psave_inhibit"), move |cpu| {
            p.set(cpu.r[0]);
            Some(0)
        });
    }
    {
        let p = Rc::clone(&psave_rel);
        lm.stub_on(b.sym("stock_psave_release"), move |cpu| {
            p.set(cpu.r[0]);
            Some(0)
        });
    }
    lm.stub_on(b.sym("stock_imager_pwr_start"), |_| Some(1));
    {
        let c = Rc::clone(&stock_wait_cnt);
        lm.stub_on(b.sym("stock_imager_pwr_wait"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&wake_cnt);
        lm.stub_on(b.sym("stock_imager_pwr_wake"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    {
        let a = Rc::clone(&alarm_stop_id);
        lm.stub_on(b.sym("stock_alarm_stop"), move |cpu| {
            a.set(cpu.r[0]);
            Some(0)
        });
    }
    {
        let d = Rc::clone(&dly_ms);
        lm.stub_on(b.sym("stock_dly_tsk"), move |cpu| {
            d.set(cpu.r[0]);
            Some(0)
        });
    }
    {
        let tc = Rc::clone(&tmr_stop_ch);
        lm.stub_on(b.sym("stock_tmr32_stop"), move |cpu| {
            tc.set(cpu.r[0]);
            Some(0)
        });
    }
    {
        let cc = Rc::clone(&close_cnt);
        lm.stub_on(b.sym("stock_shutter_close_isr"), move |_| {
            cc.set(cc.get() + 1);
            Some(0)
        });
    }
    {
        let pr = Rc::clone(&pol_rc);
        lm.stub_on(b.sym("stock_pol_flg"), move |cpu| {
            let rc = pr.get();
            if rc == 0 {
                cpu.w32(cpu.r[3], 0x1000);
            }
            Some(rc as u32)
        });
    }
    let flush_oob = Rc::new(std::cell::Cell::new(false));
    {
        let fo = Rc::clone(&flush_oob);
        lm.stub_on(b.sym("stock_flush_rect"), move |cpu| {
            if cpu.r[3] > 424 {
                fo.set(true);
            }
            Some(0)
        });
    }
    {
        let sa = Rc::clone(&hud_saw_amber);
        let sc = Rc::clone(&hud_saw_cyan);
        lm.stub_on(b.sym("stock_argb_commit"), move |cpu| {
            for y in 368u32..408 {
                for x in (120u32..520).step_by(4) {
                    let px = cpu.r16(stock::ARGB_FB + (y * 640 + x) * 2);
                    if px == 0xFA3F {
                        sa.set(true);
                    }
                    if px == 0x5BFF {
                        sc.set(true);
                    }
                }
            }
            Some(0)
        });
    }
    {
        let t = Rc::clone(&now_ms);
        let af = Rc::clone(&alarm_fire_ms);
        let op = Rc::clone(&ok_press_ms);
        lm.stub_on(b.sym("stock_timer_start"), move |cpu| {
            let next = t.get() + 500;
            t.set(next);
            if next >= op.get() {
                cpu.w32(m_key0, 1u32 << 30);
            }
            if next >= af.get() {
                cpu.w32(cpu.r[3], 0x02);
                return Some(0);
            }
            Some((-50i32) as u32)
        });
    }

    // 2a. Stock <=30s exposure (30s = 0x4BE4E1C0): delegates cleanly to stock_imager_pwr_wait with zero HUD draw
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4BE4_E1C0])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(
        (stock_wait_cnt.get(), psave_in.get(), hud_saw_amber.get()),
        (1, 0, false),
        "long exposure: <=30s exposure takes zero-overhead stock_imager_pwr_wait path",
    );

    // 2b. 90s long exposure (0x4CABB980) completing past stock's 60s timeout without drawing custom orange HUD
    now_ms.set(10_000);
    alarm_fire_ms.set(10_000 + 89_500);
    ok_press_ms.set(u64::MAX);
    psave_in.set(0);
    psave_rel.set(0);
    wake_cnt.set(0);
    alarm_stop_id.set(0xFFFF);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4CAB_B980])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(
        (now_ms.get() >= 10_000 + 89_500, psave_in.get(), psave_rel.get(), hud_saw_amber.get(), !flush_oob.get(), wake_cnt.get(), alarm_stop_id.get()),
        (true, 0x2000_0000, 0x2000_0000, false, true, 1, 6),
        "long exposure: 90s light exposure survives past 60s stock timeout with zero orange HUD, wakes F20",
    );

    // 2c. [OK] early-close at 12.5s during 300s (0x4D8F0D18) exposure
    let meta = 0xA093_6000u32;
    lm.wr(meta, &[0u8; 0x1000]);
    lm.w8(meta + 0xF77, 0xAB);
    lm.call(b.sym("iq_set_long_exp"), &[7])?;
    lm.stub_on(b.sym("stock_get_expo_mode"), |_| Some(2));
    lm.stub_on(b.sym("stock_get_expo_sub"), |_| Some(1));
    lm.call(b.sym("exif_tv_rat_hook"), &[0x00, meta + 0xF70])?;
    now_ms.set(200_000);
    alarm_fire_ms.set(u64::MAX);
    ok_press_ms.set(200_000 + 12_500);
    wake_cnt.set(0);
    alarm_stop_id.set(0xFFFF);
    dly_ms.set(0);
    tmr_stop_ch.set(0xFFFF);
    close_cnt.set(0);
    pol_rc.set(-50);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4D8F_0D18])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    let f70_num = lm.u16(meta + 0xF70);
    let f70_den = lm.u32(meta + 0xF74) >> 8;
    let f70_lo = lm.u8(meta + 0xF77);
    let f48_w0 = lm.u32(meta + 0xF48);
    let f48_w4 = lm.u32(meta + 0xF4C);
    let m48_us = lm.u32(meta + 0x48);
    r.eq(
        (alarm_stop_id.get(), wake_cnt.get(), dly_ms.get(), tmr_stop_ch.get(), close_cnt.get()),
        (6, 1, 50, 1, 1),
        "long exposure: [OK] early-close stops alarm 6, wakes F20 (50ms), stops tmr32 ch 1, triggers shutter close",
    );
    r.eq(
        (f70_num, f70_den, f70_lo, f48_w0 == lm.u32(meta + 0xF70), f48_w4 == lm.u32(meta + 0xF74), m48_us),
        (125, 10, 0xAB, true, true, 12_500_000),
        "long exposure: [OK] early-close patches meta +0xF70, +0xF48, and +0x48 to exact actual exposure",
    );

    // 2d. Race guard: FLG 0x40 bit 0x1000 already set -> skip double shutter_close_isr
    now_ms.set(400_000);
    ok_press_ms.set(400_000 + 2_000);
    close_cnt.set(0);
    pol_rc.set(0);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4D8F_0D18])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(close_cnt.get(), 0, "long exposure: [OK] early-close skips shutter_close_isr if FLG 0x40 bit 0x1000 already set");

    // 2e. Extended dark-frame NR (45s = 0x4C2B9A80) ignores [OK] early-close and draws no HUD
    now_ms.set(600_000);
    alarm_fire_ms.set(600_000 + 44_500);
    ok_press_ms.set(600_000 + 1_000);
    close_cnt.set(0);
    pol_rc.set(-50);
    hud_saw_cyan.set(false);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_dark"), &[0x4C2B_9A80])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(
        (hud_saw_cyan.get(), close_cnt.get(), now_ms.get() >= 644_500),
        (false, 0, true),
        "long exposure: extended dark-frame NR ignores [OK] and draws no HUD",
    );
    Ok(())
}

pub(super) fn check_dynamic_range_and_long_exp(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let cap_av_idx = model_addrs(b.img.model).shutter.cap_av_idx;
    let mech_fn = b.sym("stock_mech_shutter_exec");
    let roll_fn = b.sym("stock_rolling_shutter");
    let us_rows_fn = b.sym("stock_us_to_exp_rows");
    let iso_dgain_fn = b.sym("stock_fpga_iso_to_dgain");
    let tv_to_sec_fn = b.sym("stock_tv_to_sec");

    // 1. dr_mode 0..=5 (Off, DR200, DR400, DR100+, DR200+, DR400+; clamped >=6), long_exp 0..=9 (clamped >9),
    //    & cs prefs sanitization via nv_load_copy
    let mut m = b.mach(0);
    m.load_nv_defaults();
    let mut dr_bad = Vec::new();
    for v in 0u32..=5 {
        m.call(b.sym("iq_set_dr_mode"), &[v])?;
        let got = m.call(b.sym("iq_get_dr_mode"), &[])?;
        let lvl = m.call(b.sym("iq_get_dr_level"), &[])?;
        let fit = m.call(b.sym("iq_get_dr_fit"), &[])?;
        let w = m.call(b.sym("iq_pipe_word"), &[])?;
        // (gain level, fit): DR100+ keeps the 1x gain level 0
        let exp = [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)][v as usize];
        if got != v || (lvl, fit) != exp || (w & !0x3F) != 0 {
            dr_bad.push((v, got, w));
        }
    }
    m.call(b.sym("iq_set_dr_mode"), &[6])?;
    let dr_clamp6 = m.call(b.sym("iq_get_dr_mode"), &[])?;
    m.call(b.sym("iq_set_dr_mode"), &[99])?;
    let dr_clamp99 = m.call(b.sym("iq_get_dr_mode"), &[])?;

    let mut le_bad = Vec::new();
    for v in 0u32..=9 {
        m.call(b.sym("iq_set_long_exp"), &[v])?;
        let got = m.call(b.sym("iq_get_long_exp"), &[])?;
        let w = m.call(b.sym("iq_pipe_word"), &[])?;
        if got != v || (w & !0x3F) != 0 {
            le_bad.push((v, got, w));
        }
    }
    m.call(b.sym("iq_set_long_exp"), &[10])?;
    let le_clamp10 = m.call(b.sym("iq_get_long_exp"), &[])?;
    m.call(b.sym("iq_set_long_exp"), &[15])?;
    let le_clamp15 = m.call(b.sym("iq_get_long_exp"), &[])?;
    r.eq(
        (
            dr_bad, dr_clamp6, dr_clamp99, le_bad, le_clamp10, le_clamp15,
        ),
        (vec![], 0, 0, vec![], 0, 0),
        "iq_dr_mode (0..=5 + clamp >=6) and iq_long_exp (0..=9 + clamp >9) round-trip cleanly",
    );

    // cs.drp (NOR 0x5BE): DR+ knee [2:0] / shape [4:3] / limit [6:5] round-trip & CRC-32 NOR persist/reset
    let nor_buf = 0xA092_0000u32;
    let nv_dst = 0xA092_1000u32;
    let drp_get = |mach: &mut Machine| -> Result<[u32; 4], String> {
        Ok([
            mach.call(b.sym("iq_get_dr_knee"), &[])?,
            mach.call(b.sym("iq_get_dr_shape"), &[])?,
            mach.call(b.sym("iq_get_dr_limit"), &[])?,
            mach.call(b.sym("iq_dr_params"), &[])?,
        ])
    };
    let drp_init = drp_get(&mut m)?;
    let mut drp_steps = Vec::new();
    for (sym, v) in [("knee", 5u32), ("shape", 2), ("limit", 3), ("knee", 3), ("shape", 1), ("limit", 2)] {
        m.call(b.sym(&format!("iq_set_dr_{sym}")), &[v])?;
        drp_steps.push(drp_get(&mut m)?[3]);
    }
    let nor_drp = 0x400 + stock::CS_DRP_OFF as u32;
    let flushed_dr = Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let fd = Rc::clone(&flushed_dr);
        m.stub_on(b.sym("stock_nor_write"), move |cpu| {
            let (off, n, buf) = (cpu.r[0], cpu.r[1], cpu.r[2]);
            if off <= nor_drp && off + n >= nor_drp + 2 {
                let at = buf + (nor_drp - off);
                *fd.borrow_mut() = vec![u32::from(cpu.r8(at)), u32::from(cpu.r8(at + 1))];
            }
            Some(0)
        });
    }
    m.call(b.sym("nv_flush_write"), &[0x08, 0x100, nv_dst])?;
    let dr_saved = flushed_dr.borrow().clone();
    let load_dr = |mach: &mut Machine, drp: [u8; 2], flip_crc: bool| -> Result<[u32; 4], String> {
        mach.wr(nor_buf, &[0u8; 0x600]);
        mach.w32(nor_buf + 0x400, stock::CS_MAGIC);
        mach.wr(nor_buf + nor_drp, &drp);
        let mut crc = stock::cs_crc32(&mach.rd(nor_buf + 0x400, stock::CS_CRC_OFF));
        if flip_crc {
            crc ^= 1;
        }
        mach.w32(nor_buf + 0x400 + stock::CS_CRC_OFF as u32, crc);
        mach.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
        drp_get(mach)
    };
    let dr_kept = load_dr(&mut m, [0x4B, 0], false)?;
    let dr_bad_crc = load_dr(&mut m, [0x4B, 0], true)?;
    r.eq(
        (drp_init, drp_steps, dr_saved, dr_kept, dr_bad_crc),
        ([0, 0, 0, 0], vec![0x05, 0x15, 0x75, 0x73, 0x6B, 0x4B], vec![0x4B, 0], [3, 1, 2, 0x4B], [0, 0, 0, 0]),
        "cs.drp knee/shape/limit round-trip, persist at NOR 0x5BE, & reset on CRC mismatch",
    );

    // 2. m5_dgain_hook vs qv_dgain_hook across iso 100/200/400/1600, off/dr200/dr400, fast shutter + ipc_pack latching
    let mut gm = b.mach(0);
    gm.load_nv_defaults();
    gm.call(b.sym("shutter_boot_sync"), &[])?;
    let job_va = 0xA093_0000u32;
    let meta_a = 0xA093_1000u32;
    let meta_b = 0xA093_3000u32;
    let meta_unlatched = 0xA093_5000u32;
    let rgb_va = 0xA093_7000u32;
    let stock_rgb_va = 0xA093_7010u32;
    let rows_out_va = 0xA093_7020u32;
    let cmd_va = 0xA093_7100u32;
    gm.wr(meta_a, &[0u8; 0x1000]);
    gm.wr(meta_b, &[0u8; 0x1000]);
    gm.wr(meta_unlatched, &[0u8; 0x1000]);
    gm.w8(cap_av_idx, 6);
    gm.stub_on(mech_fn | 1, |_| Some(0));
    gm.stub_on(us_rows_fn | 1, |_| Some(0));
    gm.stub_on(b.sym("stock_row_pclk"), |_| Some(4521));

    let us_rows_hk = b.sym("us_to_exp_rows_hook");
    let roll_wrap = b.sym("roll_shutter_wrap");
    let mech_gate = b.sym("mech_shutter_gate");
    let m5_dg_hk = b.sym("m5_dgain_hook");
    let qv_dg_hk = b.sym("qv_dgain_hook");
    let stub_exp_us = Rc::new(std::cell::Cell::new(0u32));
    {
        let se = Rc::clone(&stub_exp_us);
        gm.stub_on(roll_fn | 1, move |cpu| {
            let saved_r = cpu.r;
            let saved_flags = (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb);
            cpu.r[0] = rows_out_va;
            cpu.r[1] = se.get();
            cpu.r[2] = 1;
            cpu.r[14] = END | 1;
            cpu.branch_exchange(us_rows_hk | 1);
            let _ = cpu.run(END, 100_000);
            cpu.r = saved_r;
            (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb) = saved_flags;
            Some(0)
        });
    }
    let call_dgain = |mach: &mut Machine,
                      hk: u32,
                      meta_reg: usize,
                      mva: u32,
                      iso: u32|
     -> Result<[u16; 3], String> {
        let sp = STACK.1 - 0x400;
        mach.cpu.r[0] = rgb_va;
        mach.cpu.r[1] = iso;
        mach.cpu.r[meta_reg] = mva;
        mach.cpu.r[13] = sp;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(hk | 1);
        mach.cpu.run(END, 100_000)?;
        Ok([mach.u16(rgb_va), mach.u16(rgb_va + 2), mach.u16(rgb_va + 4)])
    };
    let scale_ref = |reg: u16, k_q16: u32| -> [u16; 3] {
        let v = (((reg as u32 + 1) * k_q16 + 0x8000) >> 16).clamp(2, 0x10000);
        let rg = (v - 1) as u16;
        let b_gain = ((rg as u32) + 1) >> 1;
        let bv = if b_gain >= 2 { (b_gain - 1) as u16 } else { 1 };
        [rg, rg, bv]
    };

    let mut dr_dgain_bad = Vec::new();
    for &dr in &[0u32, 1, 2, 3, 4, 5] {
        gm.call(b.sym("iq_set_dr_mode"), &[dr])?;
        for &iso in &[100u32, 200, 400, 1600] {
            gm.w16(meta_a + 0xEFC, iso as u16);
            gm.w8(meta_a + 0xF36, 0x58); // 1/60s
            gm.cpu.w32(job_va + 100, meta_a);
            gm.call(mech_gate, &[job_va])?;
            gm.call(iso_dgain_fn | 1, &[stock_rgb_va, iso])?;
            let stock_rgb = [
                gm.u16(stock_rgb_va),
                gm.u16(stock_rgb_va + 2),
                gm.u16(stock_rgb_va + 4),
            ];
            let m5_rgb = call_dgain(&mut gm, m5_dg_hk, 5, meta_a, iso)?;
            let qv_rgb = call_dgain(&mut gm, qv_dg_hk, 6, meta_a, iso)?;
            // DR200+/DR400+ (4/5) share DR200/DR400 gain and ISO gating; DR100+ (3) keeps the ISO gain
            let exp_dr = match ([0, 1, 2, 0, 1, 2][dr as usize], iso) {
                (1, i) if i >= 200 => 1u32,
                (2, i) if i >= 400 => 2u32,
                (2, i) if i >= 200 => 1u32,
                _ => 0u32,
            };
            let exp_m5 = match exp_dr {
                1 => scale_ref(stock_rgb[0], 0x8000),
                2 => scale_ref(stock_rgb[0], 0x4000),
                _ => stock_rgb,
            };
            if qv_rgb != stock_rgb || m5_rgb != exp_m5 {
                dr_dgain_bad.push((dr, iso, m5_rgb, exp_m5, qv_rgb, stock_rgb));
            }
        }
    }
    r.eq(
        dr_dgain_bad,
        vec![],
        "m5_dgain_hook applies DR200/DR200+ (0.5x) / DR400/DR400+ (0.25x) with exact B=(R+1)/2-1 while qv_dgain_hook stays unshifted",
    );

    // combined fast electronic shutter (1/8000s, k_roll < 1.0) + dr200/dr400 + post-release tone_curve mutation latch
    gm.w16(meta_b + 0xEFC, 400);
    gm.w8(meta_b + 0xF36, 0xA0); // 1/8000s -> rows=2, actual_pclk=9042, target=7813 -> k_q16=56627
    gm.cpu.w32(job_va + 100, meta_b);
    stub_exp_us.set(120);
    gm.call(b.sym("iq_set_dr_mode"), &[0])?;
    gm.call(roll_wrap, &[job_va])?;
    let qv_fast_std = call_dgain(&mut gm, qv_dg_hk, 6, meta_b, 400)?;
    let m5_fast_std = call_dgain(&mut gm, m5_dg_hk, 5, meta_b, 400)?;

    let mut combo_bad = Vec::new();
    let k_roll_8000 = ((7813u32 << 16) + (9042u32 >> 1)) / 9042u32;
    gm.call(iso_dgain_fn | 1, &[stock_rgb_va, 400])?;
    let stock_r400 = gm.u16(stock_rgb_va);
    for (dr, shift, k_comb) in [
        (1u32, 1u32, (k_roll_8000 + 1) >> 1),
        (2u32, 2u32, (k_roll_8000 + 2) >> 2),
        (3u32, 0u32, k_roll_8000),
        (4u32, 1u32, (k_roll_8000 + 1) >> 1),
        (5u32, 2u32, (k_roll_8000 + 2) >> 2),
    ] {
        gm.call(b.sym("iq_set_dr_mode"), &[dr])?;
        gm.call(roll_wrap, &[job_va])?;
        // mutate dr_mode after release; latched cap_ring dr_shift still governs m5_dgain and ipc_pack
        gm.call(b.sym("iq_set_dr_mode"), &[0])?;
        let qv_c = call_dgain(&mut gm, qv_dg_hk, 6, meta_b, 400)?;
        let m5_c = call_dgain(&mut gm, m5_dg_hk, 5, meta_b, 400)?;
        let exp_m5 = scale_ref(stock_r400, k_comb);
        // invoke ipc_pack via ipc_cmd20 with meta = meta_b + 0xf60
        let ipc_meta = meta_b + 0xF60;
        gm.wr(ipc_meta + 0x1D, &[1u8, 3u8]);
        gm.w32(STACK.1 + 0x04, 0);
        gm.w32(STACK.1 + 0x14, ipc_meta);
        gm.wr(cmd_va, &[0u8; 0x36]);
        gm.run_slice(
            s.ipc_cmd20,
            s.ipc_cmd20 + 6,
            1_000_000,
            STACK.1,
            &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)],
        )?;
        let ipc_dr = (gm.u8(cmd_va + 0x31) as u32 >> 6) & 3;
        let ipc_fit = gm.u8(cmd_va + 0x32) as u32;
        if qv_fast_std[0] >= stock_r400
            || qv_c != qv_fast_std
            || m5_fast_std != qv_fast_std
            || m5_c != exp_m5
            || ipc_dr != shift
            || ipc_fit != u32::from(dr >= 3)
        {
            combo_bad.push((dr, shift, ipc_dr, m5_c, exp_m5, qv_c));
        }
    }
    // mech_shutter_gate also latches dr_shift across post-release dr_mode change
    gm.call(b.sym("iq_set_dr_mode"), &[2])?;
    gm.w16(meta_a + 0xEFC, 400);
    gm.w8(meta_a + 0xF36, 0x58);
    gm.cpu.w32(job_va + 100, meta_a);
    gm.call(mech_gate, &[job_va])?;
    gm.call(b.sym("iq_set_dr_mode"), &[0])?;
    let m5_mech_latched = call_dgain(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    let ipc_meta_a = meta_a + 0xF60;
    gm.wr(ipc_meta_a + 0x1D, &[1u8, 3u8]);
    gm.w32(STACK.1 + 0x04, 0);
    gm.w32(STACK.1 + 0x14, ipc_meta_a);
    gm.wr(cmd_va, &[0u8; 0x36]);
    gm.run_slice(
        s.ipc_cmd20,
        s.ipc_cmd20 + 6,
        1_000_000,
        STACK.1,
        &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)],
    )?;
    let mech_dr = (gm.u8(cmd_va + 0x31) as u32 >> 6) & 3;
    if m5_mech_latched != scale_ref(stock_r400, 0x4000) || mech_dr != 2 {
        combo_bad.push((
            2,
            2,
            mech_dr,
            m5_mech_latched,
            scale_ref(stock_r400, 0x4000),
            [0; 3],
        ));
    }
    // unlatched fallback in ipc_pack reads iso from meta - 0x64: DR400 @ 400, DR100+ @ 100,
    // DR200+ @ 100 -> DR100+ (shift 0 + fit), DR400+ @ 200 -> DR200+ (shift 1 + fit)
    let mut fb_bad = Vec::new();
    for (dr, iso, exp_shift, exp_fit) in [(2u32, 400u16, 2u32, 0u32), (3, 100, 0, 1), (4, 100, 0, 1), (5, 200, 1, 1)] {
        gm.call(b.sym("iq_set_dr_mode"), &[dr])?;
        gm.w16(meta_unlatched + 0xEFC, iso);
        let ipc_unlatched = meta_unlatched + 0xF60;
        gm.wr(ipc_unlatched + 0x1D, &[1u8, 3u8]);
        gm.w32(STACK.1 + 0x04, 0);
        gm.w32(STACK.1 + 0x14, ipc_unlatched);
        gm.wr(cmd_va, &[0u8; 0x36]);
        gm.run_slice(
            s.ipc_cmd20,
            s.ipc_cmd20 + 6,
            1_000_000,
            STACK.1,
            &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)],
        )?;
        let fb = ((gm.u8(cmd_va + 0x31) as u32 >> 6) & 3, gm.u8(cmd_va + 0x32) as u32);
        if fb != (exp_shift, exp_fit) {
            fb_bad.push((dr, iso, fb));
        }
    }
    r.eq(
        (combo_bad, fb_bad),
        (vec![], vec![]),
        "Fast shutter + DR200/DR400/DR100+/DR200+/DR400+ composes cleanly, latches shift + fit across post-release tone change in m5_dgain & ipc_pack, and unlatched ipc_pack falls back to ISO (DR100+ ungated)",
    );

    // 3. extended timed long exposure (45s..600s) gating, shutter mode force, tv_to_sec f32 bits, exif_tv_rat_hook
    let mut lm = b.mach(0);
    lm.load_nv_defaults();
    let cur_emode = Rc::new(std::cell::Cell::new(0u32));
    let cur_esub = Rc::new(std::cell::Cell::new(1u32));
    let cur_tv = Rc::new(std::cell::Cell::new(0u32));
    let close_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let em = Rc::clone(&cur_emode);
        lm.stub_on(b.sym("stock_get_expo_mode"), move |_| Some(em.get()));
    }
    {
        let es = Rc::clone(&cur_esub);
        lm.stub_on(b.sym("stock_get_expo_sub"), move |_| Some(es.get()));
    }
    {
        let tv = Rc::clone(&cur_tv);
        lm.stub_on(b.sym("stock_nv_get_tv"), move |_| Some(tv.get()));
    }
    lm.stub_on(b.sym("stock_flash_active"), |_| Some(0));
    lm.stub_on(b.sym("stock_get_shutter_mode"), |_| Some(0));
    {
        let cc = Rc::clone(&close_calls);
        lm.stub_on(b.sym("stock_shutter_close"), move |_| {
            cc.set(cc.get() + 1);
            Some(0)
        });
    }

    lm.call(b.sym("iq_set_long_exp"), &[5])?; // 180s
    let mut gate_got = Vec::new();
    for &(em, sub) in &[
        (0u32, 1u32),
        (5, 1),
        (9, 1),
        (1, 0),
        (2, 2),
        (3, 3),
        (4, 1),
        (8, 1),
    ] {
        cur_emode.set(em);
        cur_esub.set(sub);
        gate_got.push(lm.call(b.sym("long_exp_active_idx"), &[])?);
    }
    cur_emode.set(0);
    cur_esub.set(1);
    cur_tv.set(1); // 25s (faster than 30s anchor) -> must gate off
    gate_got.push(lm.call(b.sym("long_exp_active_idx"), &[])?);
    cur_tv.set(0);
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    gate_got.push(lm.call(b.sym("long_exp_active_idx"), &[])?);
    r.eq(
        gate_got,
        vec![5, 5, 5, 0, 0, 0, 0, 0, 0, 0],
        "long_exp_active_idx gates strictly to M/S still mode at tv_idx==0 (30s) and blocks P/A/Movie/Playback/faster-Tv/Off",
    );

    // Native shutter dial dec/inc stepping past 30s (0..9 -> 30s..600s) + native LV OSD string lookup
    let ae_ui_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let ac = Rc::clone(&ae_ui_calls);
        lm.stub_on(b.sym("stock_ae_solve_ui"), move |_| {
            ac.set(ac.get() + 1);
            Some(0)
        });
    }
    cur_emode.set(0);
    cur_esub.set(1); // M mode
    cur_tv.set(0);
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    let mut osd_labels = Vec::new();
    let mut wid_vals = Vec::new();
    let fake_stock_tbl = 0xA07F_0000u32;
    lm.stub_on(b.sym("stock_tv_wid_get"), {
        let tv = Rc::clone(&cur_tv);
        move |_| Some(tv.get())
    });
    for _ in 0..10 {
        lm.call(b.sym("long_exp_dial_dec"), &[])?;
        let wid_v = lm.call(b.sym("tv_wid_get_hook"), &[])?;
        wid_vals.push(wid_v);
        let ent = lm.call(b.sym("tv_osd_entry"), &[wid_v, fake_stock_tbl])?;
        let sp = lm.u32(ent + 4);
        let mut s_out = String::new();
        for k in 0..8u32 {
            let ch = lm.u8(sp + k);
            if ch == 0 { break; }
            s_out.push(ch as char);
        }
        osd_labels.push(s_out);
    }
    let dec_clamped = lm.call(b.sym("iq_get_long_exp"), &[])?;
    let mut inc_consumed = 0u32;
    for _ in 0..10 {
        inc_consumed += lm.call(b.sym("long_exp_dial_inc"), &[])?;
    }
    let wid_back_30 = lm.call(b.sym("tv_wid_get_hook"), &[])?;
    let back_to_30 = lm.call(b.sym("tv_osd_entry"), &[wid_back_30, fake_stock_tbl])?;
    let at_25 = lm.call(b.sym("tv_osd_entry"), &[1, fake_stock_tbl])?;
    // stale long_exp cleared by long_exp_clear() so dialing down into 30s lands on 30s first
    lm.call(b.sym("iq_set_long_exp"), &[4])?;
    lm.call(b.sym("long_exp_clear"), &[])?;
    let cleared_idx = lm.call(b.sym("iq_get_long_exp"), &[])?;
    let exp_wid: Vec<u32> = (1u32..=9).chain(std::iter::once(9)).map(|i| i << 8).collect();
    r.eq(
        (dec_clamped, inc_consumed, wid_back_30, back_to_30 == fake_stock_tbl, at_25 == fake_stock_tbl + 8, cleared_idx, wid_vals, osd_labels),
        (
            9,
            9,
            0,
            true,
            true,
            0,
            exp_wid,
            vec!["45s", "60s", "90s", "120s", "180s", "240s", "300s", "480s", "600s", "600s"]
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        ),
        "native shutter dial steps 30s..600s..30s w/ distinct tv_wid_get_hook values per click & tv_osd_entry labels",
    );

    // shutter_mode_hook forces mechanical shutter over Electronic when long_exp is active; roll_close_hook closes leaf
    lm.call(b.sym("nv_set_shutter_type"), &[1])?; // Electronic
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    let sm_es = lm.call(b.sym("shutter_mode_hook"), &[])?;
    close_calls.set(0);
    lm.call(b.sym("roll_close_hook"), &[1])?;
    let cc_es = close_calls.get();

    lm.call(b.sym("iq_set_long_exp"), &[3])?; // 90s in m
    let sm_le = lm.call(b.sym("shutter_mode_hook"), &[])?;
    close_calls.set(0);
    lm.call(b.sym("roll_close_hook"), &[1])?;
    let cc_le = close_calls.get();
    r.eq(
        (sm_es, cc_es, sm_le, cc_le),
        (3, 0, 0, 1),
        "Long Exp Timer forces mechanical shutter in shutter_mode_hook & closes leaf in roll_close_hook",
    );

    // long_exp_tv_to_sec_hook exact IEEE-754 f32 bits and exif_tv_rat_hook meta[0xF36]=0x08 + (secs*10)/10
    let presets: &[(u32, u32, u16)] = &[
        (1, 0x4234_0000, 45),
        (2, 0x4270_0000, 60),
        (3, 0x42B4_0000, 90),
        (4, 0x42F0_0000, 120),
        (5, 0x4334_0000, 180),
        (6, 0x4370_0000, 240),
        (7, 0x4396_0000, 300),
        (8, 0x43F0_0000, 480),
        (9, 0x4416_0000, 600),
    ];
    let le_meta = 0xA093_8000u32;
    let le_out = le_meta + 0xF70;
    let mut le_hook_bad = Vec::new();
    for &(idx, exp_f32, secs) in presets {
        lm.call(b.sym("iq_set_long_exp"), &[idx])?;
        let got_f32 = lm.call(b.sym("long_exp_tv_to_sec_hook"), &[0x58])?;
        lm.w8(le_meta + 0xF36, 0x90);
        lm.w16(le_out, 0);
        lm.w32(le_out + 4, 0x1234_56AB);
        lm.call(b.sym("exif_tv_rat_hook"), &[0x90, le_out])?;
        let got_code = lm.u8(le_meta + 0xF36);
        let got_num = lm.u16(le_out);
        let got_den_w = lm.u32(le_out + 4);
        if got_f32 != exp_f32
            || got_code != 0x08
            || got_num != secs * 10
            || got_den_w != ((10 << 8) | 0xAB)
        {
            le_hook_bad.push((idx, got_f32, exp_f32, got_code, got_num, got_den_w));
        }
    }
    // off: long_exp_tv_to_sec_hook delegates to stock_tv_to_sec, exif_tv_rat_hook preserves 1/5000..1/8000s
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    let stock_1s = lm.call(tv_to_sec_fn | 1, &[0x38])?;
    let hook_1s = lm.call(b.sym("long_exp_tv_to_sec_hook"), &[0x38])?;
    let mut fast_rat_bad = Vec::new();
    for &(code, den) in &[(0x9Bu32, 5000u32), (0x9D, 6000), (0xA0, 8000)] {
        lm.w8(le_meta + 0xF36, code as u8);
        lm.w16(le_out, 0);
        lm.w32(le_out + 4, 0x0000_005A);
        lm.call(b.sym("exif_tv_rat_hook"), &[code, le_out])?;
        if lm.u8(le_meta + 0xF36) != code as u8
            || lm.u16(le_out) != 1
            || lm.u32(le_out + 4) != ((den << 8) | 0x5A)
        {
            fast_rat_bad.push(code);
        }
    }
    r.eq(
        (le_hook_bad, hook_1s == stock_1s, fast_rat_bad),
        (vec![], true, vec![]),
        "long_exp_tv_to_sec_hook emits exact f32 bits for 45s..600s and exif_tv_rat_hook sets meta[0xF36]=0x08 + (secs*10)/10 while preserving 1/5000..1/8000s when Off",
    );

    Ok(())
}
