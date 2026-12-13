use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::image::END;
use crate::machine::{Machine, SCRATCH, STACK, outside};
use crate::stock;

use super::super::{Build, Report};

pub(super) fn check_hud(
    b: &Build,
    r: &mut Report,
    peakcol_addr: u32,
    peaksens_addr: u32,
    zebralvl_addr: u32,
) -> Result<(), String> {
    let s = b.img.stock();
    let (wget, gdraw) = (b.sym("grid_widget_get"), b.sym("grid_draw_hook"));
    r.eq(
        b.img.u32(s.grid_widget_slot),
        wget | 1,
        "LV widget 0x14 getter -> grid_widget_get",
    );
    r.check(
        b.img.bl_target(s.grid_draw_sites[0]) == Some(gdraw)
            && b.img.bl_target(s.grid_draw_sites[1]) == Some(gdraw),
        "both stock_grid_draw call sites -> grid_draw_hook",
    );
    r.eq(
        b.img.bl_target(s.af_box_save_site),
        Some(b.sym("af_box_save_hook")),
        "AF box save call site BL -> af_box_save_hook",
    );
    r.eq(
        b.img.bl_target(s.argb_clear_site),
        Some(b.sym("argb_clear_hook")),
        "stock_argb_clear fill call site BL -> argb_clear_hook",
    );
    r.eq(
        b.img.u32(s.zoom_draw_slot),
        b.sym("zoom_draw_hook") | 1,
        "LV zoom widget 0x2C draw slot -> zoom_draw_hook",
    );

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let rec_fns: crate::sim::ImRecFns = [
        "stock_rec_open",
        "stock_rec_init",
        "stock_rec_ctrl_common",
        "stock_rec_ctrl_edge_out",
        "stock_rec_set_lut_tbl",
        "stock_rec_start_sync",
        "stock_rec_close",
    ]
    .map(|n| b.sym(n));
    r.eq(
        rec_fns,
        crate::sim::im_rec_fns(b.pkg.model),
        "stock_rec_* symbols match the simulator Im_REC0 entry points",
    );
    let rec = crate::sim::install_im_rec(&mut m.cpu, &rec_fns);
    let st = Rc::new(RefCell::new((
        0x15u32,
        1u32,
        0i8,
        64i8,
        Vec::<u32>::new(),
        0u32,
    )));
    {
        let s = Rc::clone(&st);
        m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(s.borrow().0));
    }
    {
        let s = Rc::clone(&st);
        m.stub_on(b.sym("stock_lv_active"), move |_| Some(s.borrow().1));
    }
    {
        let s = Rc::clone(&st);
        m.stub_on(b.sym("stock_accel_x"), move |_| {
            let mut b = s.borrow_mut();
            b.5 += 1;
            Some(b.2 as u8 as u32)
        });
    }
    {
        let s = Rc::clone(&st);
        m.stub_on(b.sym("stock_accel_y"), move |_| {
            Some(s.borrow().3 as u8 as u32)
        });
    }
    {
        let s = Rc::clone(&st);
        m.stub_on(b.sym("stock_grid_draw"), move |c| {
            s.borrow_mut().4.push(c.r[0]);
            None
        });
    }

    m.w8(s.nv_grid, 3);
    r.eq(
        m.call(wget, &[])?,
        3,
        "grid_widget_get passes stock grid 3 through",
    );
    m.call(gdraw, &[0x1234])?;
    r.eq(
        st.borrow().4.clone(),
        vec![0x1234],
        "grid_draw_hook delegates stock grids 0..6 to stock_grid_draw",
    );
    m.call(gdraw, &[0x5678])?;
    r.eq(
        st.borrow().4.clone(),
        vec![0x1234, 0x5678],
        "grid_draw_hook steady-state stock grid fast path still delegates to stock_grid_draw",
    );

    let set_ov = |m: &mut Machine, mode: u8| -> Result<(), String> {
        m.w8(s.nv_grid, if mode <= 6 { mode } else if mode == 19 { 7 } else { 0 });
        let aspect = match mode {
            8 => 1,
            9 => 2,
            10 => 3,
            15 => 4,
            16 => 5,
            18 => 6,
            _ => 0,
        };
        let level = u32::from(matches!(mode, 7 | 12 | 20));
        let peak = matches!(mode, 11 | 12);
        let meter = match mode {
            13 => 1,
            14 => 2,
            17 => 3,
            20 => 4,
            _ => 0,
        };
        m.call(b.sym("iq_set_aspect"), &[aspect])?;
        m.call(b.sym("iq_set_level"), &[level])?;
        if peak {
            let ps = m.call(b.sym("nv_get_peaksens"), &[])?;
            let pv = match ps {
                2 => 1,
                0 => 2,
                1 => 3,
                _ => 4,
            };
            m.call(b.sym("iq_set_peaking"), &[pv])?;
        } else {
            m.call(b.sym("iq_set_peaking"), &[0])?;
        }
        m.call(b.sym("iq_set_meter"), &[meter])?;
        Ok(())
    };

    set_ov(&mut m, 7)?;
    for (scr, lv) in [(0x1Bu32, 1u32), (0x15, 0)] {
        {
            let mut s = st.borrow_mut();
            s.0 = scr;
            s.1 = lv;
        }
        m.cpu.start_write_log(&[STACK]);
        let k = m.call(wget, &[])?;
        m.call(gdraw, &[SCRATCH])?;
        let log = m.cpu.stop_write_log();
        r.check(
            k == 0 && log.is_empty(),
            format!("HUD inactive when screen={scr:#x} lv_active={lv}: key=grid, zero ARGB writes"),
        );
    }
    {
        let mut s = st.borrow_mut();
        s.0 = 0x15;
        s.1 = 1;
    }

    let lp = b.sym("lv_planes");
    let mut tick_ms = 100u32;
    let bump_tick = |m: &mut Machine, t: &mut u32, delta: u32| {
        *t = t.wrapping_add(delta);
        m.w32(s.tick_fallback, *t);
    };
    bump_tick(&mut m, &mut tick_ms, 60);
    let k0 = m.call(wget, &[])?;
    st.borrow_mut().2 = 2;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_dead = m.call(wget, &[])?;
    st.borrow_mut().2 = 3;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_edge = m.call(wget, &[])?;
    st.borrow_mut().2 = 20;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_tilt = m.call(wget, &[])?;
    {
        let mut s = st.borrow_mut();
        s.2 = 64;
        s.3 = 0;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_port = m.call(wget, &[])?;
    r.check(
        k0 == k_dead && k_edge != k0 && k_tilt != k0 && ((k_port >> 8) & 1) == 1,
        "grid_widget_get tilt: deadband |slope|<=2 matches green level, landscape vs portrait",
    );
    {
        let mut s = st.borrow_mut();
        s.2 = 0;
        s.3 = 64;
    }
    bump_tick(&mut m, &mut tick_ms, 60);

    let mut fkeys = Vec::new();
    let mut fexp = Vec::new();
    for mode in [11u8, 12, 13, 14, 17, 20] {
        let sh = match mode {
            13 | 14 | 20 => 2u32,
            17 => 1,
            _ => 0,
        };
        set_ov(&mut m, mode)?;
        for fc in [4u32, 5, 6, 8] {
            m.w32(lp + 12, fc);
            fkeys.push(m.call(wget, &[])? & 0xFFFF);
            fexp.push((fc >> sh) | 0x8000);
        }
    }
    r.eq(
        fkeys,
        fexp,
        "grid_widget_get: peaking keys on fcnt (30 Hz), false color on fcnt >> 1 (15 Hz), zebra/hist/wave on fcnt >> 2 (7.5 Hz)",
    );

    // DISP == 3 (LCD Off): widget returns grid (0), clears lv_hud_pace, and grid_draw_hook writes zero ARGB
    let nv_disp = s.nv_display_mode;
    let pace_addr = b.sym("lv_hud_pace");
    m.w8(nv_disp, 3);
    set_ov(&mut m, 13)?;
    m.cpu.start_write_log(&[STACK, (pace_addr, pace_addr + 1)]);
    let k_disp3 = m.call(wget, &[])?;
    m.call(gdraw, &[SCRATCH])?;
    let disp3_log = m.cpu.stop_write_log();
    r.check(
        k_disp3 == 0 && m.u8(pace_addr) == 0 && disp3_log.is_empty(),
        "HUD gated off in DISP 3 (LCD Off): key=grid, pace=0, zero ARGB writes",
    );
    m.w8(nv_disp, 0);

    // MF-Only (1) in AF & Zoom-Only (2) at 1x: static 0 Hz key, pace=0, zero SWI 10 wipes
    m.w8(s.nv_block + 0x3CE, 0); // LV_ZOOM_ACTIVE = 0
    m.w8(s.nv_block + 0x3CF, 0); // MF_SPOT_ACTIVE = 0
    set_ov(&mut m, 11)?;
    let mut sup_ok = true;
    for pm in [1u8, 2u8] {
        m.w8(peakcol_addr, pm << 4);
        m.w32(lp + 12, 4);
        let k0 = m.call(wget, &[])?;
        let p0 = m.u8(pace_addr);
        m.w32(lp + 12, 8);
        let k1 = m.call(wget, &[])?;
        m.call(gdraw, &[SCRATCH])?; // initial clear on mode change
        m.cpu.start_cache_log();
        m.call(gdraw, &[SCRATCH])?; // steady-state suppressed call
        let swi10 = m
            .cpu
            .stop_cache_log()
            .into_iter()
            .filter(|&(n, _, _)| n == 10)
            .count();
        sup_ok &= k0.trailing_zeros() >= 16 && k1 == k0 && p0 == 0 && swi10 == 0;
    }
    r.check(
        sup_ok,
        "MF-Only (AF) & Zoom-Only (1x) peaking: static 0 Hz key, pace=0, & zero SWI 10 wipes",
    );
    m.w8(peakcol_addr, 0);

    m.wr(lp, &[0u8; 16]);
    set_ov(&mut m, 11)?;
    m.cpu.start_write_log(&[STACK]);
    m.call(gdraw, &[SCRATCH])?;
    let log = m.cpu.stop_write_log();
    r.check(
        outside(&log, &[(gdraw, END)]).len() <= 1 && log.iter().all(|&(a, _)| a != stock::ARGB_FB),
        "grid_draw_hook skips peaking/zebras when lv_planes.y is unset",
    );

    let (yv, cbv, crv) = (0xA240_0000u32, 0xA245_0000u32, 0xA248_0000u32);
    let mut y_plane = vec![80u8; 640 * 424];
    for y in 0..424usize {
        let row = y * 640;
        y_plane[row + 160..row + 200].fill(200);
        if (40..80).contains(&y) {
            y_plane[row + 40..row + 80].fill(252);
        }
    }
    m.wr(yv, &y_plane);
    m.wr(cbv, &vec![110u8; 320 * 240]);
    m.wr(crv, &vec![160u8; 320 * 240]);
    let mut lp_init = Vec::with_capacity(16);
    for v in [yv, cbv, crv, 4] {
        lp_init.extend_from_slice(&v.to_be_bytes());
    }
    m.wr(lp, &lp_init);

    let px = |m: &Machine, x: usize, y: usize| m.u16(stock::ARGB_FB + ((y * 640 + x) * 2) as u32);
    let draw = |m: &mut Machine, mode: u8| -> Result<(), String> {
        set_ov(m, mode)?;
        m.call(gdraw, &[SCRATCH])?;
        Ok(())
    };

    {
        let mut s = st.borrow_mut();
        s.2 = 0;
        s.3 = 64;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(
        px(&m, 212, 211) == 0x1F3E && px(&m, 319, 211) == 0x1F3E && px(&m, 10, 10) == 0,
        "grid 7 level: green horizon & center tick",
    );
    {
        let mut s = st.borrow_mut();
        s.2 = 20;
        s.5 = 0;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    let _ = m.call(wget, &[])?;
    draw(&mut m, 7)?;
    // immediate post-draw widget poll within < 60ms must NOT perform another I2C accel read
    bump_tick(&mut m, &mut tick_ms, 10);
    let _ = m.call(wget, &[])?;
    r.check(
        px(&m, 212, 211) == 0xFFFE && st.borrow().5 == 1,
        "grid 7 tilted: white horizon & grid_widget_get -> grid_draw_hook shares single I2C accel read",
    );
    // ±2 Q6 hysteresis holds tilted slope steady, exact 0 snaps green, & green holds until q > 4
    {
        let mut s = st.borrow_mut();
        s.2 = 22;
    } // slope 20 -> 22 (+2 Q6)
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_hyst = m.call(wget, &[])?;
    {
        let mut s = st.borrow_mut();
        s.2 = 20;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_base = m.call(wget, &[])?;
    {
        let mut s = st.borrow_mut();
        s.2 = 0;
    } // exact 0 snaps immediately
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_zero = m.call(wget, &[])?;
    draw(&mut m, 7)?; // latch hud.lvl_slope == 0 (green)
    {
        let mut s = st.borrow_mut();
        s.2 = 4;
    } // q=4 stays green
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_green_hold = m.call(wget, &[])?;
    {
        let mut s = st.borrow_mut();
        s.2 = 5;
    } // q=5 breaks out of green
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_green_break = m.call(wget, &[])?;
    r.check(
        k_hyst == k_base
            && k_zero != k_base
            && (k_green_hold & 0xFF) == (k_zero & 0xFF)
            && (k_green_break & 0xFF) != (k_zero & 0xFF),
        "grid 7 tilt hysteresis: ±2 Q6 tilted hold, immediate green snap, & green Schmitt exit",
    );
    {
        let mut s = st.borrow_mut();
        s.2 = 64;
        s.3 = 0;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(
        px(&m, 319, 112) == 0x1F3E && px(&m, 212, 211) == 0,
        "grid 7 portrait: vertical end-cap & landscape wings cleared",
    );
    // 4-orientation horizon sign: ax = +g sin(phi), ay = -g cos(phi) keeps horizon tilt CW for CCW camera roll across 0/90/180/270 deg
    {
        let slope_of = |m: &mut Machine, x: i8, y: i8, tick_ms: &mut u32| -> Result<(u32, i32), String> {
            {
                let mut s = st.borrow_mut();
                s.2 = x;
                s.3 = y;
            }
            bump_tick(m, tick_ms, 60);
            let k = m.call(wget, &[])?;
            let port = (k >> 8) & 1;
            let sl = ((k & 0xFF) as i32) - 64;
            Ok((port, sl))
        };
        let (p0, s0) = slope_of(&mut m, 20, -64, &mut tick_ms)?;     // 0 deg upright, +CCW -> +slope
        let (p180, s180) = slope_of(&mut m, -20, 64, &mut tick_ms)?; // 180 deg inverted, +CCW -> +slope
        let (p90ccw, s90ccw) = slope_of(&mut m, 64, 20, &mut tick_ms)?;  // 90 deg CCW portrait, +CCW -> -slope
        let (p90cw, s90cw) = slope_of(&mut m, -64, -20, &mut tick_ms)?;  // 90 deg CW portrait, +CCW -> -slope
        r.check(
            p0 == 0 && s0 == 20 && p180 == 0 && s180 == 20 && p90ccw == 1 && s90ccw == -20 && p90cw == 1 && s90cw == -20,
            format!("grid 7 4-orientation horizon sign: 0=({p0},{s0}) 180=({p180},{s180}) 90ccw=({p90ccw},{s90ccw}) 90cw=({p90cw},{s90cw})"),
        );
    }
    {
        let mut s = st.borrow_mut();
        s.2 = 0;
        s.3 = 64;
    }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(
        px(&m, 212, 211) == 0x1F3E && px(&m, 319, 112) == 0 && px(&m, 319, 300) == 0,
        "grid 7 portrait -> landscape: horizontal wings restored & portrait wings cleared",
    );

    for (mode, vert, alpha, s) in [
        (8u8, false, 10u16, 74usize),
        (9, false, 10, 31),
        (10, true, 10, 107),
        (15, true, 9, 70),
        (16, true, 9, 37),
        (18, true, 9, 20),
    ] {
        draw(&mut m, mode)?;
        let ok = if vert {
            px(&m, s - 1, 10) == alpha
                && px(&m, s - 1, 425) == alpha
                && px(&m, s, 10) == 0xFFFC
                && px(&m, s, 425) == 0xFFFC
                && px(&m, 640 - s - 1, 10) == 0xFFFC
                && px(&m, s + 4, 10) == 0
        } else {
            px(&m, 10, s - 1) == alpha
                && px(&m, 10, s) == 0xFFFC
                && px(&m, 10, 426 - s - 1) == 0xFFFC
                && px(&m, 10, 425) == alpha
                && px(&m, 10, s + 4) == 0
        };
        r.check(
            ok,
            format!(
                "grid {mode} aspect mask ({} {s}px): matte, 1px white guide, clean interior",
                if vert { "vert" } else { "horiz" }
            ),
        );
    }
    // Outer Frame = Black (1 -> 0x000F) vs Semi-transparent (0 -> k->alpha)
    m.w8(zebralvl_addr, 1 << 5);
    draw(&mut m, 18)?;
    let black_ok = px(&m, 19, 10) == 0x000F
        && px(&m, 20, 10) == 0xFFFC
        && px(&m, 619, 10) == 0xFFFC
        && px(&m, 24, 10) == 0;
    m.w8(zebralvl_addr, 0);
    draw(&mut m, 18)?;
    let semi_ok = px(&m, 19, 10) == 9;
    r.check(
        black_ok && semi_ok,
        "Outer Frame: Black (0x000F) and Semi-transparent (0x0009) switch cleanly on aspect masks",
    );
    // steady-state tilt tick skips static mask refill, but an ARGB_FB wipe triggers full redraw
    m.w16(stock::ARGB_FB + 2, 0x1234);
    draw(&mut m, 18)?;
    let skipped = px(&m, 1, 0) == 0x1234;
    m.w16(stock::ARGB_FB, 0);
    draw(&mut m, 18)?;
    let redrawn = px(&m, 0, 0) == 9 && px(&m, 1, 0) == 9;
    r.check(
        skipped && redrawn,
        "aspect mask skips refill on steady-state tilt ticks and redraws after ARGB_FB wipe",
    );

    // stock_argb_clear (argb_clear_hook) invalidates hud.prev_sig -> widget key flips & mask redraws even w/o probing ARGB_FB[0]
    {
        draw(&mut m, 8)?;
        let k_steady = m.call(wget, &[])?;
        let argb_clear_fn = b.sym("stock_argb_clear");
        let af_rect_va = SCRATCH + 0x10;
        let zero_va = SCRATCH + 0x20;
        m.w16(af_rect_va, 0);
        m.w16(af_rect_va + 2, 0);
        m.w16(af_rect_va + 4, 640);
        m.w16(af_rect_va + 6, 480);
        m.w32(zero_va, 0);
        m.w32(zero_va + 4, 0);
        // simulate DMA clear leaving stale non-zero pixel in CPU view: hook still resets prev_sig & flips widget key
        m.w16(stock::ARGB_FB + 2, 0x1234);
        m.call(b.sym("argb_clear_hook"), &[af_rect_va, zero_va])?;
        let k_after_clear = m.call(wget, &[])?;
        m.w16(stock::ARGB_FB, 10); // stale cache pixel; changed==1 from prev_sig=0 must still redraw
        m.w16(stock::ARGB_FB + 2, 0x1234);
        m.call(gdraw, &[SCRATCH])?;
        let k_restored = m.call(wget, &[])?;
        let hook_ok = argb_clear_fn != 0
            && k_after_clear != k_steady
            && k_restored == k_steady
            && px(&m, 1, 0) == 10
            && px(&m, 10, 425) == 10;
        // AF box erase repair call (rect width < FB_W) repairs punched aspect mask & border on steady-state !full_frame
        m.w16(af_rect_va, 290);
        m.w16(af_rect_va + 2, 70);
        m.w16(af_rect_va + 4, 54);
        m.w16(af_rect_va + 6, 54);
        m.w16(stock::ARGB_FB + ((74 * 640 + 300) * 2) as u32, 0);
        m.call(gdraw, &[af_rect_va])?;
        let af_repair_ok = px(&m, 300, 74) == 0xFFFC && px(&m, 10, 425) == 10;
        r.check(
            hook_ok && af_repair_ok,
            "argb_clear_hook forces widget redraw & AF erase repair restores punched aspect mask",
        );
    }

    m.w16(stock::ARGB_FB, 0xDEAD);
    m.w16(stock::ARGB_FB + ((423 * 640 + 10) * 2) as u32, 0xDEAD);
    let colors_case = |m: &mut Machine| -> Result<Vec<u16>, String> {
        let mut got = Vec::new();
        for c in 0..4u8 {
            m.w8(peakcol_addr, c);
            draw(m, 11)?;
            got.push(px(m, 160, 120));
        }
        m.w8(peakcol_addr, 0);
        Ok(got)
    };
    let runs0 = rec.borrow().runs;
    let got_cols = colors_case(&mut m)?;
    let hw_runs = rec.borrow().runs - runs0;
    r.eq(
        (got_cols, hw_runs),
        (vec![0xF11E, 0xFE1E, 0xFFFE, 0x111E], 4),
        "grid 11 focus peaking: Im_REC0 Edge_Out edge detected across all 4 peaking colors",
    );
    r.check(
        px(&m, 0, 0) == 0 && px(&m, 10, 423) == 0 && px(&m, 300, 120) == 0 && px(&m, 1, 120) == 0,
        "grid 11 focus peaking: 2px border clear & flat background = 0",
    );
    {
        let st = rec.borrow();
        r.check(
            !st.open && st.opens == st.closes && st.rejects == 0,
            format!(
                "grid 11 Im_REC0: every open paired with close ({} / {}), 0 rejected setups",
                st.opens, st.closes
            ),
        );
    }
    // sensitivity cases: (High, Med, Low, Auto 1x, Auto MF) -> expected hit at each probe column
    let sens_case = |m: &mut Machine, cols: [usize; 3]| -> Result<Vec<[bool; 3]>, String> {
        let mut out = Vec::new();
        for (sens, mf) in [(1u8, 0u8), (0, 0), (2, 0), (3, 0), (3, 1)] {
            m.w8(s.mf_spot_active, mf);
            m.w8(peaksens_addr, sens);
            draw(m, 11)?;
            out.push(cols.map(|x| px(m, x, 120) == 0xF11E));
        }
        m.w8(s.mf_spot_active, 0);
        m.w8(peaksens_addr, 0);
        Ok(out)
    };
    // Edge_Out |Laplacian| of a vertical step h is 1.125h: steps straddle High / Med / Low thresholds
    let mut soft_hw = vec![80u8; 640 * 424];
    for row in soft_hw.as_chunks_mut::<640>().0 {
        row[160..200].fill(94);
        row[320..360].fill(101);
        row[480..520].fill(110);
    }
    m.wr(yv, &soft_hw);
    let runs0 = rec.borrow().runs;
    let got = sens_case(&mut m, [160, 320, 480])?;
    let hw_runs = rec.borrow().runs - runs0;
    let (hi, med, lo) = ([true; 3], [false, true, true], [false, false, true]);
    r.eq(
        (got, hw_runs),
        (vec![hi, med, lo, med, hi], 5),
        "grid 11 Im_REC0 sensitivity: High/Med/Low step ordering & Auto MF-magnify boost",
    );
    // Magnified LV (zoom widget 0x2C): zoom_draw_hook runs HW/SW focus peaking on magnified 640x424 Y plane
    {
        let zdraw = b.sym("zoom_draw_hook");
        let z_calls = Rc::new(RefCell::new(0u32));
        let z_log = Rc::clone(&z_calls);
        m.stub_on(b.sym("stock_zoom_draw"), move |_| {
            *z_log.borrow_mut() += 1;
            Some(0)
        });
        let clear_fb = |m: &mut Machine| {
            m.wr(stock::ARGB_FB, &vec![0u8; 640 * 424 * 2]);
        };
        m.w32(lp, yv);
        m.wr(yv, &y_plane);
        m.call(b.sym("iq_set_peaking"), &[2])?; // Medium
        m.w8(peakcol_addr, 0); // Red, Always
        m.w8(s.mf_spot_active, 0);
        // zoom == 0: pass-through only, zero REC0 runs & zero ARGB writes
        m.w8(s.zoom_active, 0);
        clear_fb(&mut m);
        let r0 = rec.borrow().runs;
        m.call(zdraw, &[])?;
        let idle_ok = *z_calls.borrow() == 1 && rec.borrow().runs == r0 && px(&m, 160, 120) == 0;
        // zoom == 1: HW Im_REC0 Edge_Out draws peaking on magnified Y plane
        m.w8(s.zoom_active, 1);
        clear_fb(&mut m);
        let r0 = rec.borrow().runs;
        m.call(zdraw, &[])?;
        let hw_ok = *z_calls.borrow() == 2
            && rec.borrow().runs == r0 + 1
            && px(&m, 160, 120) == 0xF11E
            && px(&m, 300, 120) == 0;
        // zoom == 1 + Auto sensitivity (peaksens=3) + MF-Only / Zoom-Only in AF: boosts to High, renders & sets pace=1
        m.wr(yv, &soft_hw);
        m.w8(peaksens_addr, 3); // Auto
        let mut auto_mf_ok = true;
        for pm in [1u8, 2u8] {
            m.w8(peakcol_addr, pm << 4);
            clear_fb(&mut m);
            m.call(zdraw, &[])?;
            auto_mf_ok &=
                px(&m, 160, 120) == 0xF11E && px(&m, 320, 120) == 0xF11E && m.u8(pace_addr) == 1;
        }
        // zoom == 1 + REC0ch busy: falls back to SW draw_peaking_arm
        m.wr(yv, &y_plane);
        m.w8(peakcol_addr, 0);
        m.w8(peaksens_addr, 0);
        rec.borrow_mut().busy_inject = true;
        clear_fb(&mut m);
        let r0 = rec.borrow().runs;
        m.call(zdraw, &[])?;
        rec.borrow_mut().busy_inject = false;
        let sw_ok = rec.borrow().runs == r0 && px(&m, 160, 120) == 0xF11E;
        // zoom == 1 + DISP == 3 (LCD off): skips peaking draw
        m.w8(s.nv_display_mode, 3);
        clear_fb(&mut m);
        m.call(zdraw, &[])?;
        let disp_ok = px(&m, 160, 120) == 0;
        m.w8(s.nv_display_mode, 0);
        // zoom == 1 + peaking OFF: zero REC0 runs, still invalidates hud state so 1x exit repaints cleanly
        m.call(b.sym("iq_set_peaking"), &[0])?;
        clear_fb(&mut m);
        let r0 = rec.borrow().runs;
        m.call(zdraw, &[])?;
        let off_ok = rec.borrow().runs == r0 && px(&m, 160, 120) == 0;
        m.w8(s.zoom_active, 0);
        r.check(
            idle_ok && hw_ok && auto_mf_ok && sw_ok && disp_ok && off_ok,
            format!(
                "zoom_draw_hook peaking under zoom: idle={idle_ok} hw={hw_ok} auto_mf={auto_mf_ok} sw={sw_ok} disp={disp_ok} off={off_ok}"
            ),
        );
    }
    // REC0ch held by Playback/QV: stock_rec_open times out and draw_peaking_arm renders the same frame
    let mut soft_sw = vec![80u8; 640 * 424];
    for row in soft_sw.as_chunks_mut::<640>().0 {
        row[160..200].fill(116); // step = 36
        row[320..360].fill(144); // step = 64
    }
    rec.borrow_mut().busy_inject = true;
    let (o0, c0, r0) = {
        let st = rec.borrow();
        (st.opens, st.closes, st.runs)
    };
    m.wr(yv, &y_plane);
    let busy_cols = colors_case(&mut m)?;
    m.wr(yv, &soft_sw);
    let busy_sens = sens_case(&mut m, [160, 320, 0])?;
    let busy_untouched = {
        let st = rec.borrow();
        (st.opens, st.closes, st.runs, st.open) == (o0, c0, r0, false)
    };
    rec.borrow_mut().busy_inject = false;
    let (hi2, med2, lo2) = ([true, true, false], [false, true, false], [false; 3]);
    r.eq(
        (busy_cols, busy_sens, busy_untouched),
        (
            vec![0xF11E, 0xFE1E, 0xFFFE, 0x111E],
            vec![hi2, med2, lo2, med2, hi2],
            true,
        ),
        format!(
            "grid 11 Im_REC0 busy ({:#x}): falls back to draw_peaking_arm colors & High/Med/Low thresholds, no close on failed open",
            crate::sim::REC_E_BUSY
        ),
    );
    // unaligned Y never opens REC0ch; a failed start_sync still closes it before the software fallback
    m.wr(yv, &y_plane);
    let o0 = rec.borrow().opens;
    m.w32(lp, yv + 4);
    m.wr(yv + 4, &y_plane);
    draw(&mut m, 11)?;
    let unaligned_ok = rec.borrow().opens == o0 && px(&m, 160, 120) == 0xF11E;
    m.w32(lp, yv);
    m.wr(yv, &y_plane);
    m.stub_on(rec_fns[5], |_| Some(0x0C00_0099));
    let (o0, c0) = {
        let st = rec.borrow();
        (st.opens, st.closes)
    };
    m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
    draw(&mut m, 11)?;
    let start_fail_ok = {
        let st = rec.borrow();
        st.opens == o0 + 1 && st.closes == c0 + 1 && !st.open && px(&m, 160, 120) == 0xF11E
    };
    let _ = crate::sim::install_im_rec(&mut m.cpu, &rec_fns);
    r.check(
        unaligned_ok && start_fail_ok,
        "grid 11 Im_REC0: unaligned Y skips open, failed start_sync closes REC0ch, both fall back to software edges",
    );
    let dense_y: Vec<u8> = (0..424)
        .flat_map(|y| {
            (0..640).map(move |x| {
                let mut n =
                    (x as u32).wrapping_mul(0x045D_9F3B) ^ (y as u32).wrapping_mul(0x27D4_EB2D);
                n ^= n >> 16;
                n as u8
            })
        })
        .collect();

    // Permanent peaking prefilter superset check over adversarial inputs (dense PRNG,
    // impulses at even/odd/border/block-boundary coords, border-only edges, and SWAR bias/borrow
    // threshold boundaries across runtime thresholds 24, 44, 72)
    {
        use crate::arm9::HookAction;
        let peak_even_scalar =
            |y: &[u8], on: u16, thresh: u32| -> (Vec<u8>, BTreeSet<(usize, usize)>) {
                let mut out = vec![0u8; 640 * 424 * 2];
                let mut hit_blocks = BTreeSet::new();
                let mut paint = |row: usize, word: usize| {
                    for rr in [row, row + 1] {
                        for x in [2 * word, 2 * word + 1] {
                            let o = (rr * 640 + x) * 2;
                            out[o..o + 2].copy_from_slice(&on.to_be_bytes());
                        }
                    }
                };
                let hit = |gx: i32, gy: i32| (gx.abs() + gy.abs()) as u32 >= thresh;
                for s in 0..105usize {
                    let (row0, row2, row4, row6) = (
                        4 * s * 640,
                        (4 * s + 2) * 640,
                        (4 * s + 4) * 640,
                        (4 * s + 6) * 640,
                    );
                    // Big-endian (rX[0..1] >> 8) & 0x00FF00FF samples even offsets 0, 2, 4, 6
                    let borders = [
                        (
                            2 + 4 * s,
                            1,
                            i32::from(y[row2]) - i32::from(y[row2 + 4]),
                            i32::from(y[row0 + 2]) - i32::from(y[row4 + 2]),
                        ),
                        (
                            2 + 4 * s,
                            2,
                            i32::from(y[row2 + 2]) - i32::from(y[row2 + 6]),
                            i32::from(y[row0 + 4]) - i32::from(y[row4 + 4]),
                        ),
                        (
                            4 + 4 * s,
                            1,
                            i32::from(y[row4]) - i32::from(y[row4 + 4]),
                            i32::from(y[row2 + 2]) - i32::from(y[row6 + 2]),
                        ),
                        (
                            4 + 4 * s,
                            2,
                            i32::from(y[row4 + 2]) - i32::from(y[row4 + 6]),
                            i32::from(y[row2 + 4]) - i32::from(y[row6 + 4]),
                        ),
                    ];
                    for (row, word, gx, gy) in borders {
                        if hit(gx, gy) {
                            paint(row, word);
                        }
                    }
                    for i in 0..79usize {
                        let base = 4 * s * 640 + 8 + 8 * i;
                        let mut blk_hit = false;
                        for k in 0..4usize {
                            let word = 3 + 4 * i + k;
                            let gx_a = i32::from(y[base - 4 + 2 * k + 1280])
                                - i32::from(y[base + 2 * k + 1280]);
                            let gy_a = i32::from(y[base - 2 + 2 * k])
                                - i32::from(y[base - 2 + 2 * k + 2560]);
                            if hit(gx_a, gy_a) {
                                paint(2 + 4 * s, word);
                                blk_hit = true;
                            }
                            let gx_b = i32::from(y[base - 4 + 2 * k + 2560])
                                - i32::from(y[base + 2 * k + 2560]);
                            let gy_b = i32::from(y[base - 2 + 2 * k + 1280])
                                - i32::from(y[base - 2 + 2 * k + 3840]);
                            if hit(gx_b, gy_b) {
                                paint(4 + 4 * s, word);
                                blk_hit = true;
                            }
                        }
                        if blk_hit {
                            hit_blocks.insert((s, i));
                        }
                    }
                }
                (out, hit_blocks)
            };

        let mut impulse_y = vec![100u8; 640 * 424];
        for &(x, y) in &[
            (0usize, 2usize),
            (1, 2),
            (2, 2),
            (3, 2),
            (4, 2),
            (5, 2),
            (6, 2),
            (8, 6),
            (9, 6),
            (14, 10),
            (15, 10),
            (16, 14),
            (634, 18),
            (636, 22),
            (638, 26),
            (320, 0),
            (320, 420),
            (320, 422),
            (100, 100),
            (101, 100),
        ] {
            impulse_y[y * 640 + x] = 250;
        }
        let mut border_y = vec![80u8; 640 * 424];
        for y in 0..424usize {
            border_y[y * 640] = 200;
            border_y[y * 640 + 4] = 20;
            border_y[y * 640 + 638] = 250;
        }
        let mut adv_frames: Vec<(&str, Vec<u8>, u32)> = vec![
            ("dense PRNG t=24", dense_y.clone(), 24),
            ("dense PRNG t=44", dense_y.clone(), 44),
            ("dense PRNG t=72", dense_y, 72),
            ("impulses t=24", impulse_y.clone(), 24),
            ("impulses t=72", impulse_y, 72),
            ("borders t=24", border_y.clone(), 24),
            ("borders t=72", border_y, 72),
        ];
        for (thresh, bias) in [(24u32, 8i32), (44, 16), (72, 32)] {
            let mut bnd = vec![128u8; 640 * 424];
            let th = thresh as i32;
            let half = th / 2;
            let rem = th - half;
            // Row-pair s=2 (rows 8,10,12,14): exact threshold & SWAR borrow-across-lane boundaries
            let r0 = 8 * 640;
            let r1 = 10 * 640;
            let r2 = 12 * 640;
            let r3 = 14 * 640;
            // Block i=1 (base = 16): horizontal -(th-1), -th, +th
            bnd[r1 + 16] = (128 - (th - 1)) as u8;
            bnd[r1 + 24] = (128 - th) as u8;
            bnd[r1 + 32] = (128 + th) as u8;
            // Block i=5 (base = 48): split |gx|=half, |gy|=rem (and rem-1)
            bnd[r1 + 48] = (128 - half) as u8;
            bnd[r0 + 46] = (128 + rem) as u8;
            bnd[r1 + 56] = (128 - half) as u8;
            bnd[r0 + 54] = (128 + rem - 1) as u8;
            // Block i=9 (base = 80): negative low-lane borrow -(bias+1) with canceling high lane
            bnd[r1 + 78] = (128 - (bias + 1)) as u8;
            bnd[r0 + 78] = (128 + (th - (bias + 1))) as u8;
            // Cross-block dv0a/dv0b negative borrow at base-2 (x = 94 for block i=11, base=96)
            bnd[r0 + 94] = (128 - th) as u8;
            bnd[r3 + 102] = (128 + th) as u8;
            // Extremes 0 vs 255 in adjacent lanes
            bnd[r2 + 120] = 0;
            bnd[r2 + 124] = 255;
            adv_frames.push((
                if thresh == 24 {
                    "swar-bounds t=24"
                } else if thresh == 44 {
                    "swar-bounds t=44"
                } else {
                    "swar-bounds t=72"
                },
                bnd,
                thresh,
            ));
        }
        let mut mp = b.mach(0);
        let called: Rc<RefCell<BTreeSet<(usize, usize)>>> = Rc::new(RefCell::new(BTreeSet::new()));
        {
            let called_c = Rc::clone(&called);
            mp.cpu.add_hook(b.sym("peaking_pair_slow"), move |cpu| {
                let off = cpu.r[0].wrapping_sub(yv) as usize;
                let row = off / 640;
                let col = off % 640;
                if row.is_multiple_of(4) && col >= 8 && (col - 8).is_multiple_of(8) {
                    called_c.borrow_mut().insert((row / 4, (col - 8) / 8));
                }
                HookAction::Continue
            });
        }
        let mut superset_bad: Vec<String> = Vec::new();
        for (name, frame_y, thresh) in &adv_frames {
            called.borrow_mut().clear();
            mp.wr(yv, frame_y);
            mp.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            mp.cpu.call(
                b.sym("draw_peaking_arm"),
                &[yv, 0xF11E_F11E, *thresh],
                &[],
                STACK.1,
                100_000_000,
            )?;
            let got = mp.rd(stock::ARGB_FB, 640 * 424 * 2);
            let (expected, hit_blocks) = peak_even_scalar(frame_y, 0xF11E, *thresh);
            let missed: Vec<_> = hit_blocks.difference(&called.borrow()).copied().collect();
            if !missed.is_empty() {
                superset_bad.push(format!(
                    "{name}: prefilter suppressed {} blocks (first {:?})",
                    missed.len(),
                    missed[0]
                ));
            }
            if got != expected {
                let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
                superset_bad.push(format!("{name}: output mismatch at {diff:?}"));
            }
        }
        r.eq(
            superset_bad,
            Vec::<String>::new(),
            format!("Peaking prefilter superset of writer hits & even-parity oracle across {} adversarial frames (t=24/44/72)", adv_frames.len()),
        );

        // Stage-2 rejection regression: clean mid-band gradient (|gx|=18 in [+11,+21] at thresh=44, b=21, m=64) must NOT invoke peaking_pair_slow
        let mut midband = vec![100u8; 640 * 424];
        for y in 0..424usize {
            let row = y * 640;
            for x in 0..640usize {
                midband[row + x] = if (x & 4) != 0 { 118 } else { 100 };
            }
        }
        called.borrow_mut().clear();
        mp.wr(yv, &midband);
        mp.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        mp.cpu.call(
            b.sym("draw_peaking_arm"),
            &[yv, 0xF11E_F11E, 44],
            &[],
            STACK.1,
            100_000_000,
        )?;
        let got_mid = mp.rd(stock::ARGB_FB, 640 * 424 * 2);
        r.check(
            called.borrow().is_empty() && got_mid.iter().all(|&b| b == 0),
            format!(
                "Peaking stage-2 cleanly rejects mid-band gradients (|g|=18, t=44): {} slow calls",
                called.borrow().len()
            ),
        );
    }
    // peaking_blit_mask_arm vs scalar oracle on a poisoned ARGB plane: rows 1..210 only, x in 2..638, 2px tall
    {
        let mask_va = 0xA250_0000u32;
        let blit_ref = |mask: &[u8], on: u16, poison: u8| -> (Vec<u8>, u32) {
            let mut out = vec![poison; 640 * 424 * 2];
            let (mut y0, mut y1) = (0u32, 0u32);
            for r in 1..211usize {
                let mut hit = false;
                for x in 2..638usize {
                    if mask[r * 640 + x] != 0 {
                        hit = true;
                        for yy in [2 * r, 2 * r + 1] {
                            let o = (yy * 640 + x) * 2;
                            out[o..o + 2].copy_from_slice(&on.to_be_bytes());
                        }
                    }
                }
                if hit {
                    if y1 == 0 {
                        y0 = 2 * r as u32;
                    }
                    y1 = 2 * r as u32 + 2;
                }
            }
            (out, (y0 << 16) | y1)
        };
        let mut sparse = vec![0u8; 640 * 212];
        for &(x, y) in &[(2usize, 1usize), (3, 1), (33, 5), (64, 9), (95, 9), (100, 100), (101, 101), (319, 120), (637, 210)] {
            sparse[y * 640 + x] = 0xFF;
        }
        let dense: Vec<u8> = (0..640 * 212u32)
            .map(|i| {
                let mut n = i.wrapping_mul(0x9E37_79B9);
                n ^= n >> 15;
                if n & 1 == 0 { 0 } else { (n >> 8) as u8 | 1 }
            })
            .collect();
        let mut boundary = vec![0u8; 640 * 212];
        boundary[..640].fill(0xFF);
        boundary[211 * 640..].fill(0xFF);
        for row in boundary.as_chunks_mut::<640>().0 {
            row[0] = 0xFF;
            row[1] = 0xFF;
            row[638] = 0xFF;
            row[639] = 0xFF;
        }
        let mut edge_lanes = vec![0u8; 640 * 212];
        for r in 1..211usize {
            edge_lanes[r * 640 + 2 + (r % 4)] = 0x80;
            edge_lanes[r * 640 + 634 + (r % 4)] = 0x01;
        }
        let empty = vec![0u8; 640 * 212];
        let solid = vec![0xFF; 640 * 212];
        let mut strokes = vec![0u8; 640 * 212];
        for (y, row) in strokes.as_chunks_mut::<640>().0.iter_mut().enumerate() {
            for x in (y % 9..630).step_by(40) {
                row[x..x + 6].fill(0xFF);
            }
        }
        let mut bad = Vec::new();
        for (name, mask) in [
            ("sparse", &sparse),
            ("dense", &dense),
            ("borders", &boundary),
            ("edge lanes", &edge_lanes),
            ("empty", &empty),
            ("solid", &solid),
            ("strokes", &strokes),
        ] {
            m.wr(mask_va, mask);
            m.cpu.fill_bytes(stock::ARGB_FB, 0x5A, 640 * 424 * 2);
            let count_stores = matches!(name, "solid" | "strokes");
            if count_stores { m.cpu.start_write_log(&[STACK]); }
            let (band, steps) = m.cpu.call(
                b.sym("peaking_blit_mask_arm"),
                &[mask_va, stock::ARGB_FB, 0xFE1E_FE1E],
                &[],
                STACK.1,
                100_000_000,
            )?;
            if count_stores {
                let stores = m.cpu.stop_write_log();
                let lit = mask[640..211 * 640].as_chunks::<640>().0.iter()
                    .map(|row| row[2..638].iter().filter(|&&v| v != 0).count()).sum::<usize>();
                let words = stores.iter().filter(|&&(_, size)| size == 4).count();
                r.check(words > 0 && stores.len() + words == lit * 2, format!(
                    "Im_REC {name}: {} stores ({words} word) for {} lit pixels, {steps} ARM instructions", stores.len(), lit * 2
                ));
            }
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let (exp, exp_band) = blit_ref(mask, 0xFE1E, 0x5A);
            if got != exp || band != exp_band {
                bad.push((name, band, exp_band, got.iter().zip(&exp).position(|(g, e)| g != e)));
            }
        }
        r.eq(
            bad,
            vec![],
            "peaking_blit_mask_arm sparse/dense/border/lane/empty masks match scalar oracle & band",
        );
    }

    m.wr(yv, &y_plane);

    draw(&mut m, 12)?;
    r.check(
        px(&m, 160, 120) == 0xF11E && px(&m, 319, 211) == 0x1F3E,
        "grid 12 peaking + level: combines edge overlay and level",
    );

    m.w32(lp + 12, 0);
    draw(&mut m, 13)?;
    let z0 = px(&m, 48, 48);
    m.w32(lp + 12, 8);
    draw(&mut m, 13)?;
    let z2 = px(&m, 48, 48);
    r.check(
        (z0 == 0xF40E || z0 == 0x111A)
            && (z2 == 0xF40E || z2 == 0x111A)
            && z0 != z2
            && px(&m, 300, 200) == 0,
        "grid 13 zebras: highlights >= ZEBRA_THRESH striped, phase shifts on fcnt, midtones = 0",
    );

    // Runtime zebra thresholds (90% Safe = 230, 100% Clip = 252) & Dual Highlight+Shadow (<= 12 cyan)
    let mut z_y = vec![80u8; 640 * 424];
    for y in 40..80usize {
        let row = y * 640;
        z_y[row + 40..row + 80].fill(235); // 90% Safe only
        z_y[row + 120..row + 160].fill(246); // 95% & 90%, below 100%
        z_y[row + 200..row + 240].fill(253); // >= 100% Clip
        z_y[row + 280..row + 320].fill(6); // Crushed shadow <= 12
    }
    m.wr(yv, &z_y);
    m.w32(lp + 12, 0);
    m.w8(zebralvl_addr, 1); // 90% Safe (230)
    draw(&mut m, 13)?;
    let z90_ok = px(&m, 48, 48) != 0 && px(&m, 288, 48) == 0;
    m.w8(zebralvl_addr, 2); // 100% Clip (252)
    draw(&mut m, 13)?;
    let z100_ok = px(&m, 128, 48) == 0 && px(&m, 208, 48) != 0;
    m.w8(zebralvl_addr, 3); // Dual Hi + Lo
    draw(&mut m, 13)?;
    let zh = px(&m, 208, 48);
    let zl0 = px(&m, 288, 48);
    let zl1 = px(&m, 292, 48);
    let zdual_ok = (zh == 0xF40E || zh == 0x111A)
        && ((zl0 == 0x1DFE && zl1 == 0x111A) || (zl0 == 0x111A && zl1 == 0x1DFE))
        && px(&m, 400, 200) == 0;
    m.w8(zebralvl_addr, 0);
    r.check(
        z90_ok && z100_ok && zdual_ok,
        "grid 13 zebra levels: 90% Safe, 100% Clip & Dual Hi(orange)+Lo(cyan)",
    );

    // Full-frame scalar oracle for single Hi zebra (draw_zebras_arm) covering 2x-unrolled A/B
    // block pairs, register-rotated row stripes, all 3 thresholds (230/242/252), phases 0..7,
    // threshold boundaries (thresh-1/thresh), odd-column non-interference, and poisoned FB contract
    let hi_zebra_expected = |y: &[u8], phase: u32, thresh: u8, poison: Option<u8>| {
        let hi = [0xF40Eu16, 0xF40E, 0x111A, 0x111A];
        let phase = phase as usize;
        let mut out = vec![poison.unwrap_or(0); 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            let row = sy / 2;
            for bx in 0..40usize {
                let any_hit = (0..8).any(|k| y[sy * 640 + bx * 16 + 2 * k] >= thresh);
                if !any_hit {
                    continue;
                }
                for k in 0..8 {
                    let sx = bx * 16 + 2 * k;
                    let v = y[sy * 640 + sx];
                    let px = if v >= thresh {
                        hi[(((row + phase) & 3) + ((sx / 2) & 3)) & 3]
                    } else {
                        0
                    };
                    for dy in [sy, sy + 1] {
                        for dx in [sx, sx + 1] {
                            let o = (dy * 640 + dx) * 2;
                            out[o..o + 2].copy_from_slice(&px.to_be_bytes());
                        }
                    }
                }
            }
        }
        out
    };
    let mut hi_bad = Vec::new();
    for (idx, &thresh) in [230u8, 242, 252].iter().enumerate() {
        let mut frame = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for x in 0..640usize {
                // Mix threshold-1, threshold, all-256 luma ramp, and odd-column poison 255
                frame[sy * 640 + x] = if x & 1 == 1 {
                    255
                } else if (x / 16).is_multiple_of(5) {
                    thresh - 1
                } else if (x / 16) % 5 == 1 {
                    thresh
                } else {
                    ((x * 13 + sy * 29 + idx * 7) & 255) as u8
                };
            }
        }
        m.wr(yv, &frame);
        for phase in 0..8u32 {
            m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_zebras_arm"),
                &[yv, phase, u32::from(thresh), 0],
                &[],
                STACK.1,
                100_000_000,
            )?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let expected = hi_zebra_expected(&frame, phase, thresh, Some(0xA5));
            if got != expected {
                hi_bad.push((
                    thresh,
                    phase,
                    got.iter().zip(&expected).position(|(g, e)| g != e),
                ));
            }
        }
    }
    r.eq(hi_bad, vec![], "Single Hi zebra direct full-frame poisoned oracle across thresholds 230/242/252 & phases 0..7");

    m.call(b.sym("hud_qs_clear"), &[])?;
    let dual_expected = |y: &[u8], phase: u32, hi_thresh: u8| {
        let hi = [0xF40Eu16, 0xF40E, 0x111A, 0x111A];
        let lo = [0x1DFEu16, 0x1DFE, 0x111A, 0x111A];
        let phase = phase as usize;
        let mut out = vec![0u8; 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            let row = sy / 2;
            for sx in (0..640).step_by(2) {
                let stripe = (sx / 2) & 3;
                let v = y[sy * 640 + sx];
                let px = if v >= hi_thresh {
                    hi[(((row + phase) & 3) + stripe) & 3]
                } else if v <= 12 {
                    lo[(((424 - row + phase) & 3) + stripe) & 3]
                } else {
                    0
                };
                for dy in [sy, sy + 1] {
                    for dx in [sx, sx + 1] {
                        let o = (dy * 640 + dx) * 2;
                        out[o..o + 2].copy_from_slice(&px.to_be_bytes());
                    }
                }
            }
        }
        out
    };
    let noisy_y: Vec<u8> = (0..640 * 424)
        .map(|i| ((i * 37 + (i / 640) * 101) & 255) as u8)
        .collect();
    m.wr(yv, &noisy_y);
    m.w8(zebralvl_addr, 3);
    for phase in 0..8u32 {
        m.w32(lp + 12, phase << 2);
        draw(&mut m, 13)?;
        let mut got = vec![0u8; 640 * 424 * 2];
        m.cpu.read_bytes(stock::ARGB_FB, &mut got);
        let expected = dual_expected(&noisy_y, phase, 242);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(got == expected, format!("Dual Hi+Lo full-frame reference, phase {phase}, all 256 luma values; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])));
    }
    let low_y: Vec<u8> = (0..640 * 424)
        .map(|i| ((i * 5 + i / 640) % 13) as u8)
        .collect();
    let low_mid_y: Vec<u8> = (0..640 * 424)
        .map(|i| if i % 16 < 8 { (i % 13) as u8 } else { 80 })
        .collect();
    for (name, frame_y) in [("all-low", &low_y), ("low/midtone", &low_mid_y)] {
        m.wr(yv, frame_y);
        for phase in 0..8u32 {
            m.w32(lp + 12, phase << 2);
            draw(&mut m, 13)?;
            let mut got = vec![0u8; 640 * 424 * 2];
            m.cpu.read_bytes(stock::ARGB_FB, &mut got);
            let expected = dual_expected(frame_y, phase, 242);
            let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
            r.check(got == expected, format!("Dual Hi+Lo {name} full-frame reference, phase {phase}; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])));
        }
    }
    // Verify all 4 Zebra Colors (0=Orange, 1=Red, 2=Yellow, 3=White) across single, dual, and 70% Skin band
    {
        let zebra_cols: [u16; 4] = [0xF40E, 0xF11E, 0xFE1E, 0xFFFE];
        let mut col_ok = true;
        let hi_frame = vec![250u8; 640 * 424];
        m.wr(yv, &hi_frame);
        for (c, &exp_px) in zebra_cols.iter().enumerate() {
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_zebras_arm"),
                &[yv, 0, 242, c as u32],
                &[],
                STACK.1,
                100_000_000,
            )?;
            col_ok &= px(&m, 0, 0) == exp_px && px(&m, 4, 0) == 0x111A;
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_zebras_dual_arm"),
                &[yv, 0, c as u32],
                &[],
                STACK.1,
                100_000_000,
            )?;
            col_ok &= px(&m, 0, 0) == exp_px && px(&m, 4, 0) == 0x111A;
        }
        r.check(col_ok, "Zebra Color (Orange/Red/Yellow/White) switches highlight stripe across single & dual kernels");

        // 70% IRE (Skin) band zebra (lvl=4, Y in [164..195]) poisoned full-frame oracle across all 4 colors & phases
        let band_expected = |y: &[u8], phase: u32, col: usize, poison: Option<u8>| {
            let hi = [zebra_cols[col], zebra_cols[col], 0x111A, 0x111A];
            let phase = phase as usize;
            let mut out = vec![poison.unwrap_or(0); 640 * 424 * 2];
            for sy in (0..424).step_by(2) {
                let row = sy / 2;
                for bx in 0..40usize {
                    let any_hit = (0..8).any(|k| {
                        let v = y[sy * 640 + bx * 16 + 2 * k];
                        (164..=195).contains(&v)
                    });
                    if !any_hit {
                        continue;
                    }
                    for k in 0..8 {
                        let sx = bx * 16 + 2 * k;
                        let v = y[sy * 640 + sx];
                        let p = if (164..=195).contains(&v) {
                            hi[(((row + phase) & 3) + ((sx / 2) & 3)) & 3]
                        } else {
                            0
                        };
                        for dy in [sy, sy + 1] {
                            for dx in [sx, sx + 1] {
                                let o = (dy * 640 + dx) * 2;
                                out[o..o + 2].copy_from_slice(&p.to_be_bytes());
                            }
                        }
                    }
                }
            }
            out
        };
        let mut skin_y = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for x in 0..640usize {
                skin_y[sy * 640 + x] = if x & 1 == 1 {
                    180 // unsampled odd column inside band to prove non-interference
                } else {
                    match (x / 16) % 6 {
                        0 => 163, // just below band
                        1 => 164, // exact lower edge
                        2 => 180, // center of 70% IRE skin band
                        3 => 195, // exact upper edge
                        4 => 196, // just above band
                        _ => ((x * 11 + sy * 17) & 255) as u8,
                    }
                };
            }
        }
        m.wr(yv, &skin_y);
        let mut band_bad = Vec::new();
        for c in 0..4usize {
            let phase = (c * 2 + 1) as u32;
            m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_zebras_band_arm"),
                &[yv, phase, c as u32],
                &[],
                STACK.1,
                100_000_000,
            )?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = band_expected(&skin_y, phase, c, Some(0xA5));
            if got != exp {
                band_bad.push((c, got.iter().zip(&exp).position(|(g, e)| g != e)));
            }
        }
        r.eq(band_bad, vec![], "70% IRE (Skin) band zebra (Y in [164..195]) direct poisoned oracle across all 4 colors");

        // Through Grid 13 with NV_ZEBRALVL = (col << 3) | 4
        m.call(b.sym("hud_qs_clear"), &[])?;
        m.w8(zebralvl_addr, (2 << 3) | 4); // Yellow + 70% Skin
        m.w32(lp + 12, 3 << 2);
        draw(&mut m, 13)?;
        let got_g13 = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let exp_g13 = band_expected(&skin_y, 3, 2, None);
        r.check(
            got_g13 == exp_g13,
            "Grid 13 dispatches 70% IRE (Skin) with packed Zebra Color (Yellow)",
        );
        m.w8(zebralvl_addr, 0);
    }

    m.w8(zebralvl_addr, 0);

    // Mode 17: Sigma fp calibrated False Color (IRE) 6 zones + vertical IRE scale bar
    let mut fc_y = vec![80u8; 640 * 424];
    for y in 40..80usize {
        let row = y * 640;
        fc_y[row + 20..row + 60].fill(4); // Violet (0..3.1% IRE, bins 0..1)
        fc_y[row + 80..row + 120].fill(16); // Blue (3.1..10.9% IRE, bins 2..6)
        fc_y[row + 140..row + 180].fill(108); // Green (39.2..45.1% IRE, bins 25..28)
        fc_y[row + 200..row + 240].fill(152); // Pink (54.9..63.9% IRE, bins 35..40)
        fc_y[row + 260..row + 300].fill(236); // Yellow (89.4..96.9% IRE, bins 57..61)
        fc_y[row + 320..row + 360].fill(252); // Red (97.3..100% IRE, bins 62..63)
    }
    m.wr(yv, &fc_y);
    draw(&mut m, 17)?;
    let fc_zones = [
        px(&m, 30, 50),
        px(&m, 90, 50),
        px(&m, 150, 50),
        px(&m, 210, 50),
        px(&m, 270, 50),
        px(&m, 330, 50),
        px(&m, 400, 200),
        px(&m, 626, 124),
        px(&m, 626, 284),
    ];
    r.eq(
        fc_zones,
        [
            0x61FD, 0x17FB, 0x1E3C, 0xF7BC, 0xFE1C, 0xF11E, 0x0000, 0xF11F, 0x61FF,
        ],
        "grid 17 false color: 6 Sigma fp IRE zones, transparent midtones & right-edge legend bar",
    );
    let fc_color = |bin: u8| -> u16 {
        match bin {
            0..=1 => 0x61FD,
            2..=6 => 0x17FB,
            25..=28 => 0x1E3C,
            35..=40 => 0xF7BC,
            57..=61 => 0xFE1C,
            62..=63 => 0xF11E,
            _ => 0,
        }
    };
    let expected_lut: Vec<u32> = (0..64u8)
        .map(|bin| {
            let px = u32::from(fc_color(bin));
            (px << 16) | px
        })
        .collect();
    let actual_lut: Vec<u32> = (0..64u32)
        .map(|i| b.img.u32(b.sym("fc_lut32") + 4 * i))
        .collect();
    r.eq(
        actual_lut,
        expected_lut,
        "false-color LUT matches the six independent IRE zone definitions",
    );

    // Direct oracle with poison: all-zero LUT blocks retain poison; every nonzero block writes
    // all eight words, including zero-valued pixels. This pins the zeroed-FB call contract
    let fc_expected = |y: &[u8], poison: u8| {
        let mut out = vec![poison; 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            for bx in 0..40usize {
                let sample = |k: usize| fc_color(y[sy * 640 + bx * 16 + 2 * k] >> 2);
                if (0..8).all(|k| sample(k) == 0) {
                    continue;
                }
                for k in 0..8 {
                    let sx = bx * 16 + 2 * k;
                    let bytes = sample(k).to_be_bytes();
                    for dy in [sy, sy + 1] {
                        for dx in [sx, sx + 1] {
                            let o = (dy * 640 + dx) * 2;
                            out[o..o + 2].copy_from_slice(&bytes);
                        }
                    }
                }
            }
        }
        out
    };
    let ramp_y: Vec<u8> = (0..640 * 424).map(|i| i as u8).collect();
    let patterns = [
        [20, 20, 3, 3, 20, 20, 3, 3],
        [0, 0, 0, 0, 3, 3, 3, 3],
        [8, 8, 10, 10, 8, 8, 10, 10],
        [14, 14, 15, 15, 14, 14, 15, 15],
        [20, 20, 3, 3, 10, 10, 14, 14],
        [3, 4, 5, 6, 3, 4, 5, 6],
    ];
    let mut patterned_y = vec![80u8; 640 * 424];
    for sy in (0..424).step_by(2) {
        for bx in 0..40usize {
            let pattern = &patterns[(bx + sy / 2) % patterns.len()];
            for k in 0..8 {
                patterned_y[sy * 640 + bx * 16 + 2 * k] =
                    (pattern[k] << 2) | ((bx + k + sy / 2) & 3) as u8;
            }
        }
    }
    let mut one_off_y = vec![80u8; 640 * 424];
    for sy in (0..424).step_by(2) {
        for bx in 0..40usize {
            let k = (bx + sy / 2) & 7;
            one_off_y[sy * 640 + bx * 16 + 2 * k] = 12;
        }
    }
    let fc_frames = [
        ("all 256 luma values", ramp_y),
        ("noisy", noisy_y.clone()),
        (
            "same-zone and adversarial XOR patterns",
            patterned_y.clone(),
        ),
        ("one nonzero sample per block", one_off_y),
        ("all-midtone poison preservation", vec![80; 640 * 424]),
    ];
    for (name, frame_y) in &fc_frames {
        m.wr(yv, frame_y);
        m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
        m.cpu.call(
            b.sym("draw_false_color_arm"),
            &[yv],
            &[],
            STACK.1,
            100_000_000,
        )?;
        let mut got = vec![0u8; 640 * 424 * 2];
        m.cpu.read_bytes(stock::ARGB_FB, &mut got);
        let expected = fc_expected(frame_y, 0xA5);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(
            got == expected,
            format!("False Color direct {name} full-frame poisoned reference; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])),
        );
    }

    m.wr(yv, &y_plane);

    draw(&mut m, 14)?;
    let mut has_bar = false;
    for y in 360..408 {
        for x in 496..624 {
            let p = px(&m, x, y);
            if (p & 0xF) == 14 && (p >> 4) != 0 {
                has_bar = true;
            }
        }
    }
    r.check(
        px(&m, 492, 354) == 0xBBBC && has_bar,
        "grid 14 RGB histogram: frame & bars drawn",
    );
    m.wr(yv, &vec![255u8; 640 * 424]);
    draw(&mut m, 14)?;
    r.eq(
        px(&m, 625, 360),
        0xF11F,
        "grid 14 RGB histogram: highlight clip bar",
    );

    // Independent full-frame scalar oracle for draw_histogram_arm covering extreme BT.601 chroma
    // clamp bounds (R[-45..108], G[-34..97], B[-57..120]), Cr-neutral/gray fast paths, luma-only
    // fallback, and highlight clip-bar threshold 180 vs 181
    let hist_expected = |y: &[u8], cb: Option<&[u8]>, cr: Option<&[u8]>| -> Vec<u8> {
        const HX: usize = 492;
        const HY: usize = 354;
        const HW: usize = 136;
        const HH: usize = 58;
        let mut hr = [0u32; 64];
        let mut hg = [0u32; 64];
        let mut hb = [0u32; 64];
        match (cb, cr) {
            (Some(cb), Some(cr)) => {
                for row in 0..52usize {
                    for col in 0..79usize {
                        let yv = i32::from(y[(4 + row * 8) * 640 + 4 + col * 8]);
                        let cbv = i32::from(cb[(2 + row * 4) * 320 + 2 + col * 4]) - 128;
                        let crv = i32::from(cr[(2 + row * 4) * 320 + 2 + col * 4]) - 128;
                        let r = (yv + ((crv * 359) >> 8)).clamp(0, 255) as usize >> 2;
                        let g = (yv - ((cbv * 88 + crv * 183) >> 8)).clamp(0, 255) as usize >> 2;
                        let b = (yv + ((cbv * 454) >> 8)).clamp(0, 255) as usize >> 2;
                        hr[r] += 1;
                        hg[g] += 1;
                        hb[b] += 1;
                    }
                }
            }
            _ => {
                for row in 0..52usize {
                    for col in 0..79usize {
                        let bin = (y[(4 + row * 8) * 640 + 4 + col * 8] >> 2) as usize;
                        hr[bin] += 1;
                        hg[bin] += 1;
                        hb[bin] += 1;
                    }
                }
            }
        }
        let mut peak = 24u32;
        for i in 2..62 {
            peak = peak.max(hr[i]).max(hg[i]).max(hb[i]);
        }
        let mut out = vec![0u8; 640 * 424 * 2];
        let mut put = |x: usize, y: usize, px: u16| {
            let o = (y * 640 + x) * 2;
            out[o..o + 2].copy_from_slice(&px.to_be_bytes());
        };
        for dy in 1..HH - 1 {
            for dx in 1..HW - 1 {
                put(HX + dx, HY + dy, 0x000B);
            }
        }
        for dx in 0..HW {
            put(HX + dx, HY, 0xBBBC);
            put(HX + dx, HY + HH - 1, 0xBBBC);
        }
        for dy in 1..HH - 1 {
            put(HX, HY + dy, 0xBBBC);
            put(HX + HW - 1, HY + dy, 0xBBBC);
        }
        for dy in (2..HH - 2).step_by(2) {
            for gx in [34usize, 66, 98] {
                put(HX + gx, HY + dy, 0x5559);
            }
        }
        for i in 0..64usize {
            let mut bars = [
                (
                    if hr[i] >= peak {
                        48
                    } else {
                        ((hr[i] * 48) / peak) as usize
                    },
                    14u16 << 12,
                ),
                (
                    if hg[i] >= peak {
                        48
                    } else {
                        ((hg[i] * 48) / peak) as usize
                    },
                    14u16 << 8,
                ),
                (
                    if hb[i] >= peak {
                        48
                    } else {
                        ((hb[i] * 48) / peak) as usize
                    },
                    15u16 << 4,
                ),
            ];
            bars.sort_by_key(|b| b.0);
            let mut cy = HY + HH - 5;
            let segs = [
                (bars[0].0, bars[0].1 | bars[1].1 | bars[2].1 | 0x0E),
                (bars[1].0 - bars[0].0, bars[1].1 | bars[2].1 | 0x0E),
                (bars[2].0 - bars[1].0, bars[2].1 | 0x0E),
            ];
            for (n, c) in segs {
                for _ in 0..n {
                    put(HX + 4 + 2 * i, cy, c);
                    put(HX + 4 + 2 * i + 1, cy, c);
                    cy -= 1;
                }
            }
        }
        if hr[63] + hg[63] + hb[63] > 180 {
            for dy in 2..HH - 2 {
                put(HX + HW - 3, HY + dy, 0xF11F);
                put(HX + HW - 2, HY + dy, 0xF11F);
            }
        }
        out
    };
    {
        // Extreme chroma corners: exercises every negative & positive out-of-range padded bin
        let mut ext_y = vec![0u8; 640 * 424];
        let mut ext_cb = vec![128u8; 320 * 240];
        let mut ext_cr = vec![128u8; 320 * 240];
        let y_vals = [0u8, 1, 64, 128, 192, 254, 255];
        let c_vals = [0u8, 1, 64, 128, 192, 254, 255];
        for row in 0..52usize {
            for col in 0..79usize {
                let idx = row * 79 + col;
                ext_y[(4 + row * 8) * 640 + 4 + col * 8] = y_vals[idx % y_vals.len()];
                ext_cb[(2 + row * 4) * 320 + 2 + col * 4] = c_vals[(idx / 7) % c_vals.len()];
                ext_cr[(2 + row * 4) * 320 + 2 + col * 4] = c_vals[(idx / 49) % c_vals.len()];
            }
        }
        m.wr(yv, &ext_y);
        m.wr(cbv, &ext_cb);
        m.wr(crv, &ext_cr);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.cpu.call(
            b.sym("draw_histogram_arm"),
            &[yv, cbv, crv],
            &[],
            STACK.1,
            100_000_000,
        )?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let exp = hist_expected(&ext_y, Some(&ext_cb), Some(&ext_cr));
        r.check(
            got == exp,
            format!(
                "Histogram full-frame scalar oracle: extreme chroma clamp bounds; first diff {:?}",
                got.iter().zip(&exp).position(|(g, e)| g != e)
            ),
        );

        // Mixed paths (color + Cr-neutral + gray), pure gray, luma-only (Cb=Cr=0), clip bar 180 vs 181
        let mut hist_bad = Vec::new();
        // 1. Mixed color/Cr-neutral/gray with varied bins
        let mut mix_hy = vec![0u8; 640 * 424];
        let mut mix_cb = vec![128u8; 320 * 240];
        let mut mix_cr = vec![128u8; 320 * 240];
        for row in 0..52usize {
            for col in 0..79usize {
                let idx = row * 79 + col;
                mix_hy[(4 + row * 8) * 640 + 4 + col * 8] = ((idx * 17) & 255) as u8;
                match idx % 3 {
                    0 => {} // gray (Cb=128, Cr=128)
                    1 => mix_cb[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 31) & 255) as u8, // Cr=128, Cb!=128
                    _ => {
                        mix_cb[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 23) & 255) as u8;
                        mix_cr[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 41) & 255) as u8;
                    }
                }
            }
        }
        // 2. Pure neutral gray
        let gray_cb = vec![128u8; 320 * 240];
        let gray_cr = vec![128u8; 320 * 240];
        // 3 & 4. Clip-bar exact threshold: 60 white gray samples -> hr[63]+hg[63]+hb[63]=180 (off) vs 61 -> 183 (on)
        let make_clip = |n_white: usize| {
            let mut fy = vec![128u8; 640 * 424];
            for k in 0..n_white {
                let (row, col) = (k / 79, k % 79);
                fy[(4 + row * 8) * 640 + 4 + col * 8] = 252;
            }
            fy
        };
        let clip_180 = make_clip(60);
        let clip_183 = make_clip(61);
        let cases = [
            ("mixed", (&*mix_hy), Some(&*mix_cb), Some(&*mix_cr)),
            ("pure-gray", (&*mix_hy), Some(&*gray_cb), Some(&*gray_cr)),
            ("luma-only", (&*mix_hy), None, None),
            ("clip-180", (&*clip_180), Some(&*gray_cb), Some(&*gray_cr)),
            ("clip-183", (&*clip_183), Some(&*gray_cb), Some(&*gray_cr)),
        ];
        for (name, fy, fcb, fcr) in cases {
            m.wr(yv, fy);
            let (cb_arg, cr_arg) = match (fcb, fcr) {
                (Some(c), Some(r)) => {
                    m.wr(cbv, c);
                    m.wr(crv, r);
                    (cbv, crv)
                }
                _ => (0, 0),
            };
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_histogram_arm"),
                &[yv, cb_arg, cr_arg],
                &[],
                STACK.1,
                100_000_000,
            )?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = hist_expected(fy, fcb, fcr);
            if got != exp {
                hist_bad.push((name, got.iter().zip(&exp).position(|(g, e)| g != e)));
            }
        }
        r.eq(hist_bad, vec![], "Histogram full-frame scalar oracle: mixed/Cr-neutral/gray, pure gray, luma-only & clip-bar 180/183");

        // YUV420 bottom-half chroma regression: stock frame layout packs Cr immediately after 320x240 Cb (+0x12C00)
        // put bright red (Cb=40, Cr=240) in y=260..400 (chroma rows 130..200) and opposite blue in Cr+0x12C00;
        // a YUV422 stride bug would overrun Cb into Cr and corrupt bottom-half RGB bins
        {
            let (y_va, cb_va, cr_va) = (0xA260_0000u32, 0xA264_B000u32, 0xA265_DC00u32);
            let ry = vec![128u8; 640 * 480];
            let mut rcb = vec![128u8; 320 * 240];
            let mut rcr = vec![128u8; 320 * 240];
            for row in 130..200usize {
                rcb[row * 320..(row + 1) * 320].fill(40);
                rcr[row * 320..(row + 1) * 320].fill(240);
            }
            m.wr(y_va, &ry);
            m.wr(cb_va, &rcb);
            m.wr(cr_va, &rcr);
            m.wr(cr_va + 0x1_2C00, &vec![20u8; 320 * 240]);
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(
                b.sym("draw_histogram_arm"),
                &[y_va, cb_va, cr_va],
                &[],
                STACK.1,
                100_000_000,
            )?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = hist_expected(&ry, Some(&rcb), Some(&rcr));
            r.check(
                got == exp,
                "Histogram YUV420 bottom-half chroma (y=260..400) matches exact 320x240 layout without Cb->Cr overrun",
            );
        }

        // Torn-read regression: simulate lv_ycap_hook rotating all 4 lv_planes fields to a new
        // buffer triple right before the cb load or right before the cr load inside draw_histogram
        {
            use std::cell::Cell;
            let (ya, cba, cra) = (0xA240_0000u32, 0xA245_0000u32, 0xA248_0000u32);
            let (yb, cbb, crb) = (0xA250_0000u32, 0xA255_0000u32, 0xA258_0000u32);
            let y_a = vec![64u8; 640 * 424];
            let cb_a = vec![128u8; 320 * 240];
            let cr_a = vec![128u8; 320 * 240];
            let y_b = vec![180u8; 640 * 424];
            let cb_b = vec![40u8; 320 * 240];
            let cr_b = vec![220u8; 320 * 240];
            let exp_b = hist_expected(&y_b, Some(&cb_b), Some(&cr_b));
            let hist_box = |fb: &[u8]| -> Vec<u8> {
                let mut box_px = Vec::with_capacity(136 * 58 * 2);
                for y in 354..412usize {
                    let o = (y * 640 + 492) * 2;
                    box_px.extend_from_slice(&fb[o..o + 136 * 2]);
                }
                box_px
            };
            let exp_box_b = hist_box(&exp_b);
            let gd = b.sym_info("grid_draw_hook");
            let mut scan_ranges = vec![(gd.va(), gd.size)];
            for name in ["grid_draw", "draw_histogram", "lv_snapshot_planes"] {
                if let Some(s) = b.syms.get(name) {
                    scan_ranges.push((s.va(), s.size));
                }
            }
            let mut torn_bad = Vec::new();
            for (tag, imm_op) in [("before-cb", 0x6840u16), ("before-cr", 0x6880u16)] {
                let mut mt = b.mach(0);
                mt.load_nv_defaults();
                mt.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
                mt.stub_on(b.sym("stock_lv_active"), |_| Some(1));
                mt.stub_on(b.sym("stock_accel_x"), |_| Some(0));
                mt.stub_on(b.sym("stock_accel_y"), |_| Some(64));
                mt.call(b.sym("iq_set_meter"), &[2])?;
                mt.wr(ya, &y_a);
                mt.wr(cba, &cb_a);
                mt.wr(cra, &cr_a);
                mt.wr(yb, &y_b);
                mt.wr(cbb, &cb_b);
                mt.wr(crb, &cr_b);
                mt.w32(lp, ya);
                mt.w32(lp + 4, cba);
                mt.w32(lp + 8, cra);
                mt.w32(lp + 12, 10);
                let fired = Rc::new(Cell::new(false));
                for &(start, size) in &scan_ranges {
                    for off in (0..size).step_by(2) {
                        let pc = start + off;
                        let h = b.img.u16(pc);
                        if (h & 0xFFC0) == imm_op {
                            let rn = ((h >> 3) & 7) as usize;
                            let f = Rc::clone(&fired);
                            mt.watch(pc, move |cpu| {
                                if cpu.r[rn] == lp && !f.get() {
                                    f.set(true);
                                    cpu.w32(lp, yb);
                                    cpu.w32(lp + 4, cbb);
                                    cpu.w32(lp + 8, crb);
                                    cpu.w32(lp + 12, 11);
                                }
                            });
                        }
                    }
                }
                mt.call(gdraw, &[SCRATCH])?;
                let got_box = hist_box(&mt.rd(stock::ARGB_FB, 640 * 424 * 2));
                if !fired.get() || got_box != exp_box_b {
                    torn_bad.push((tag, fired.get(), got_box == exp_box_b));
                }
            }
            r.eq(torn_bad, vec![], "Histogram lv_planes re-read loop rejects torn (y, cb, cr) triples across concurrent rotation");
        }

        m.wr(yv, &y_plane);
        m.wr(cbv, &vec![110u8; 320 * 424]);
        m.wr(crv, &vec![160u8; 320 * 424]);
    }

    // Grid 7 (Diagonal): static widget key (no accel poll), crisp corner-to-corner white + 1px shadow, clean off-diagonal
    {
        st.borrow_mut().5 = 0;
        set_ov(&mut m, 19)?;
        let k_diag = m.call(wget, &[])?;
        draw(&mut m, 19)?;
        let diag_ok = k_diag.trailing_zeros() >= 16
            && st.borrow().5 == 0
            && px(&m, 0, 0) == 0xFFFC
            && px(&m, 639, 0) == 0xFFFC
            && px(&m, 320, 213) == 0xFFFC
            && px(&m, 0, 425) == 0xFFFC
            && px(&m, 639, 425) == 0xFFFC
            && px(&m, 100, 67) == 0xFFFC
            && px(&m, 100, 68) == 0x0008
            && px(&m, 320, 40) == 0;
        r.check(diag_ok, "grid 19 Diagonal: static widget key, white + 1px shadow corner-to-corner lines, clean interior");
    }

    // Center Mark (NV_PEAKCOL[7:6]: 0=Off, 1=Dot, 2=Cross) across m==0, level+tilt, zebra, diagonal & af_box_save_hook
    {
        // m==0 + Dot (1)
        m.w8(peakcol_addr, 1 << 6);
        draw(&mut m, 0)?;
        let dot_ok = px(&m, 318, 210) == 0xFFFE
            && px(&m, 321, 213) == 0xFFFE
            && px(&m, 317, 209) == 0x000A
            && px(&m, 313, 212) == 0;
        // m==0 + Cross (2)
        m.w8(peakcol_addr, 2 << 6);
        draw(&mut m, 0)?;
        let cross_ok = px(&m, 320, 212) == 0xFFFE
            && px(&m, 313, 212) == 0xFFFE
            && px(&m, 327, 212) == 0xFFFE
            && px(&m, 320, 205) == 0xFFFE
            && px(&m, 320, 219) == 0xFFFE
            && px(&m, 314, 213) == 0x000A;
        // m==0 + Off (0) cleanly erases center mark
        m.w8(peakcol_addr, 0);
        draw(&mut m, 0)?;
        let erase_ok = px(&m, 320, 212) == 0 && px(&m, 313, 212) == 0 && px(&m, 320, 205) == 0;
        // m==7 (Level) + tilt jitter + Cross: crosshair persists after tilt redraw
        m.w8(peakcol_addr, 2 << 6);
        {
            let mut s = st.borrow_mut();
            s.2 = 0;
            s.3 = 64;
        }
        bump_tick(&mut m, &mut tick_ms, 60);
        draw(&mut m, 7)?;
        {
            let mut s = st.borrow_mut();
            s.2 = 20;
            s.3 = 64;
        }
        bump_tick(&mut m, &mut tick_ms, 60);
        draw(&mut m, 7)?;
        let lvl_ok =
            px(&m, 320, 205) == 0xFFFE && px(&m, 320, 219) == 0xFFFE && px(&m, 313, 212) == 0xFFFE;
        {
            let mut s = st.borrow_mut();
            s.2 = 0;
            s.3 = 64;
        }
        bump_tick(&mut m, &mut tick_ms, 60);
        // m==13 (Zebra full-frame) + Dot: dot overlays zebra frame
        m.w8(peakcol_addr, 1 << 6);
        m.w8(zebralvl_addr, 0);
        m.w32(lp + 12, 2);
        draw(&mut m, 13)?;
        let zeb_ok = px(&m, 320, 212) == 0xFFFE && px(&m, 317, 209) == 0x000A;
        // m==19 (Diagonal) + Cross: both diagonals and crosshair present
        m.w8(peakcol_addr, 2 << 6);
        draw(&mut m, 19)?;
        let dcross_ok =
            px(&m, 0, 0) == 0xFFFC && px(&m, 313, 212) == 0xFFFE && px(&m, 320, 205) == 0xFFFE;
        // af_box_save_hook re-stamps center mark after AF bracket clears center ARGB_FB
        let af_hook = b.sym("af_box_save_hook");
        let af_saves = Rc::new(std::cell::Cell::new(0u32));
        {
            let c = Rc::clone(&af_saves);
            m.stub_on(b.sym("stock_af_box_save"), move |_| {
                c.set(c.get() + 1);
                Some(0)
            });
        }
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.call(af_hook, &[SCRATCH])?;
        let af_on_ok =
            af_saves.get() == 1 && px(&m, 320, 212) == 0xFFFE && px(&m, 313, 212) == 0xFFFE;
        m.w8(peakcol_addr, 0);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.call(af_hook, &[SCRATCH])?;
        let af_off_ok = af_saves.get() == 2 && px(&m, 320, 212) == 0;
        r.check(
            dot_ok && cross_ok && erase_ok && lvl_ok && zeb_ok && dcross_ok && af_on_ok && af_off_ok,
            "Center Mark (Dot/Cross/Off) renders & erases across m==0, level+tilt, zebra, diagonal & af_box_save_hook",
        );
    }

    // Grid 20 (Luma Waveform + Level): independent pixel-exact scalar oracle for hud_wave_draw_arm,
    // density tiers (1 / 2..4 / >=5), shoulder (88..96% IRE) & clip (97..100% IRE) coloring,
    // graticule ticks (0/25/50/75/100% IRE), clip count, and dynamic border tint (gray / amber ETTR / red clip)
    {
        let wave_expected = |y: &[u8]| -> (Vec<u16>, u32) {
            let mut bins = vec![0u8; 64 * 128];
            for row in 0..52usize {
                let sy = 4 + row * 8;
                for col in 0..128usize {
                    let sx = 2 + col * 5;
                    let ire = ((255 - y[sy * 640 + sx]) >> 2) as usize;
                    let slot = &mut bins[ire * 128 + col];
                    if *slot < 15 {
                        *slot += 1;
                    }
                }
            }
            let mut out = vec![0u16; 64 * 256];
            let mut clip_hits = 0u32;
            for r in 0..64usize {
                let hi = if r < 2 {
                    0xF22Fu16
                } else if r < 7 {
                    0xFD2Fu16
                } else {
                    0
                };
                let grat = r.is_multiple_of(16) || r == 63;
                for c in 0..128usize {
                    let cnt = bins[r * 128 + c];
                    let px_col = if cnt == 0 {
                        if grat && c.is_multiple_of(4) {
                            0x5559
                        } else {
                            0x000B
                        }
                    } else if hi != 0 {
                        if r < 2 {
                            clip_hits += u32::from(cnt);
                        }
                        hi
                    } else if cnt >= 5 {
                        0x9FFF
                    } else if cnt >= 2 {
                        0x3E8E
                    } else {
                        0x185C
                    };
                    out[r * 256 + c * 2] = px_col;
                    out[r * 256 + c * 2 + 1] = px_col;
                }
            }
            (out, clip_hits)
        };
        let mut w_y = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for sx in 0..640usize {
                // left quarter: horizontal ramp (density 52 -> >=5, plus shoulder & red clip at right)
                // middle: vertical bands for density 1 and density 3; right: 240 shoulder + 252 clip
                w_y[sy * 640 + sx] = if sx < 160 {
                    ((sx * 255) / 159) as u8
                } else if sx < 320 {
                    if sy < 12 {
                        128
                    } else if sy < 36 {
                        96
                    } else {
                        64
                    }
                } else if sx < 480 {
                    236 // shoulder ire_row = 4 (amber 0xFD2F)
                } else if sy < 20 {
                    252 // clip ire_row = 0 (red 0xF22F), 2 rows x 32 cols = 64 hits (> 24)
                } else {
                    160
                };
            }
        }
        m.wr(yv, &w_y);
        m.call(b.sym("ettr_reset"), &[])?;
        m.call(b.sym("iq_set_hl_protect"), &[0])?;
        draw(&mut m, 20)?;
        let (exp_scope, exp_clip) = wave_expected(&w_y);
        let mut got_scope = vec![0u16; 64 * 256];
        for row in 0..64usize {
            for col in 0..256usize {
                got_scope[row * 256 + col] = px(&m, 370 + col, 345 + row);
            }
        }
        let scope_diff = got_scope.iter().zip(&exp_scope).position(|(g, e)| g != e);
        let red_bdr = px(&m, 368, 342) == 0xF22F && px(&m, 627, 411) == 0xF22F;
        let lvl_with_wave = px(&m, 319, 211) == 0x1F3E;

        // Non-clipping scene: gray border (0xBBBC) when ETTR idle, amber border (0xFD2E) when ETTR trim active
        let mid_y = vec![128u8; 640 * 424];
        m.wr(yv, &mid_y);
        draw(&mut m, 20)?;
        let gray_bdr = px(&m, 368, 342) == 0xBBBC && px(&m, 627, 411) == 0xBBBC;
        // Activate ETTR trim via ettr_step_hist and confirm amber border on both waveform (20) & histogram (14)
        let h_va = SCRATCH + 0x3000;
        m.cpu.fill_bytes(h_va, 0, 256 * 4);
        m.w32(h_va + 254 * 4, 10_000);
        m.w8(s.nv_expo, 2); // A
        m.w8(s.nv_cur, 3); // A
        m.call(b.sym("iq_set_hl_protect"), &[1])?;
        m.call(b.sym("ettr_step_hist"), &[h_va])?;
        draw(&mut m, 20)?;
        let amber_wave = px(&m, 368, 342) == 0xFD2E && px(&m, 627, 411) == 0xFD2E;
        draw(&mut m, 14)?;
        let amber_hist = px(&m, 492, 354) == 0xFD2E;
        m.call(b.sym("iq_set_hl_protect"), &[0])?;
        draw(&mut m, 20)?;
        // Direct kernel clip return value check
        let wbuf = SCRATCH + 0x1000;
        let got_clip = m
            .cpu
            .call(
                b.sym("hud_wave_draw_arm"),
                &[wbuf, yv],
                &[],
                STACK.1,
                10_000_000,
            )?
            .0;
        m.wr(yv, &w_y);
        let got_clip_hi = m
            .cpu
            .call(
                b.sym("hud_wave_draw_arm"),
                &[wbuf, yv],
                &[],
                STACK.1,
                10_000_000,
            )?
            .0;
        m.wr(yv, &y_plane);
        r.check(
            scope_diff.is_none()
                && exp_clip > 24
                && got_clip == 0
                && got_clip_hi == exp_clip
                && red_bdr
                && gray_bdr
                && amber_wave
                && amber_hist
                && lvl_with_wave,
            format!("grid 20 Luma Waveform + Level: 256x64 scope exact vs scalar oracle (diff={scope_diff:?}), clip={got_clip_hi}/{exp_clip}, borders (gray/amber/red) & level"),
        );
    }

    draw(&mut m, 7)?;
    r.check(
        px(&m, 48, 48) == 0
            && px(&m, 160, 120) == 0
            && px(&m, 500, 360) == 0
            && px(&m, 319, 211) == 0x1F3E,
        "HUD transition 20 -> 7 clears outer overlay plane before drawing level",
    );
    draw(&mut m, 0)?;
    r.check(
        m.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&b| b == 0),
        "HUD transition 7 -> 0 clears entire 640x424 RGBA4444 plane",
    );



    // sparse row-band clearing leaves zero stale ghost pixels when highlights/edges move or vanish,
    // skips DMA on empty zebra frames, handles dirty .bss cleanly, and uses tight landscape level clear bands
    {
        let mut ms = b.mach(0);
        ms.load_nv_defaults();
        let ms_rec = crate::sim::install_im_rec(&mut ms.cpu, &rec_fns);
        let fills: Rc<RefCell<Vec<[u16; 4]>>> = Rc::new(RefCell::new(Vec::new()));
        let flushes: Rc<RefCell<Vec<[i32; 4]>>> = Rc::new(RefCell::new(Vec::new()));
        ms.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
        ms.stub_on(b.sym("stock_lv_active"), |_| Some(1));
        let ax = Rc::new(std::cell::Cell::new(0i8));
        {
            let ax = Rc::clone(&ax);
            ms.stub_on(b.sym("stock_accel_x"), move |_| Some(ax.get() as u8 as u32));
        }
        ms.stub_on(b.sym("stock_accel_y"), |_| Some(64));
        {
            let fills_c = Rc::clone(&fills);
            ms.watch(b.sym("stock_fill_rect"), move |cpu| {
                let p = cpu.r[0];
                fills_c.borrow_mut().push([
                    cpu.r16_be(p),
                    cpu.r16_be(p + 2),
                    cpu.r16_be(p + 4),
                    cpu.r16_be(p + 6),
                ]);
            });
        }
        {
            let flushes_c = Rc::clone(&flushes);
            ms.watch(b.sym("stock_flush_rect"), move |cpu| {
                flushes_c.borrow_mut().push([
                    cpu.r[0] as i32,
                    cpu.r[1] as i32,
                    cpu.r[2] as i32,
                    cpu.r[3] as i32,
                ]);
            });
        }
        ms.wr(lp, &lp_init);

        // Zero hud .bss (matching dp2m_itcm_boot) before first draw
        let hud_sym = b.sym_info("hud");
        ms.wr(hud_sym.va(), &vec![0u8; hud_sym.size as usize]);

        // 1. Zebras (mode 13): top band -> bottom band -> vanish -> stay empty (0 DMA)
        let mut z_top = vec![80u8; 640 * 424];
        for y in 40..80usize {
            z_top[y * 640 + 100..y * 640 + 200].fill(252);
        }
        let mut z_bot = vec![80u8; 640 * 424];
        for y in 300..340usize {
            z_bot[y * 640 + 200..y * 640 + 300].fill(252);
        }
        let z_empty = vec![80u8; 640 * 424];

        set_ov(&mut ms, 13)?;
        ms.wr(yv, &z_top);
        ms.call(gdraw, &[SCRATCH])?;
        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.wr(yv, &z_bot);
        ms.call(gdraw, &[SCRATCH])?;
        let top_clean = ms
            .rd(stock::ARGB_FB + (40 * 640 * 2) as u32, 40 * 640 * 2)
            .iter()
            .all(|&v| v == 0);
        let bot_active = ms
            .rd(stock::ARGB_FB + (300 * 640 * 2) as u32, 40 * 640 * 2)
            .iter()
            .any(|&v| v != 0);
        let z_move_band_ok = fills.borrow().as_slice() == [[0, 40, 640, 40]]
            && flushes.borrow().last() == Some(&[0, 40, 640, 340])
            && flushes.borrow().iter().all(|f| f[1] >= 40 && f[3] <= 340);

        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let vanish_clean = ms.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&v| v == 0);
        let z_vanish_band_ok = fills.borrow().as_slice() == [[0, 300, 640, 40]]
            && flushes.borrow().last() == Some(&[0, 300, 640, 340])
            && flushes.borrow().iter().all(|f| f[1] >= 300 && f[3] <= 340);

        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.call(gdraw, &[SCRATCH])?;
        let z_idle_zero_dma = fills.borrow().is_empty() && flushes.borrow().is_empty();
        r.check(
            top_clean && bot_active && z_move_band_ok && vanish_clean && z_vanish_band_ok && z_idle_zero_dma,
            "Zebras sparse row-band: moving/vanishing highlights leave zero ghosts & empty frames issue 0 ARGB DMA",
        );

        // 2. Peaking (mode 11): upper edge band -> lower edge band -> flat scene (0 ghosts)
        let mut p_hi = vec![80u8; 640 * 424];
        for y in 60..96usize {
            p_hi[y * 640 + 160..y * 640 + 200].fill(220);
        }
        let mut p_lo = vec![80u8; 640 * 424];
        for y in 280..316usize {
            p_lo[y * 640 + 320..y * 640 + 360].fill(220);
        }
        set_ov(&mut ms, 11)?;
        ms.wr(yv, &p_hi);
        ms.call(gdraw, &[SCRATCH])?;
        fills.borrow_mut().clear();
        ms.wr(yv, &p_lo);
        ms.call(gdraw, &[SCRATCH])?;
        let p_hi_clean = ms
            .rd(stock::ARGB_FB + (56 * 640 * 2) as u32, 44 * 640 * 2)
            .iter()
            .all(|&v| v == 0);
        let p_lo_active = ms
            .rd(stock::ARGB_FB + (280 * 640 * 2) as u32, 36 * 640 * 2)
            .iter()
            .any(|&v| v != 0);
        let p_sparse_clr = fills.borrow().len() == 1 && fills.borrow()[0][3] < 100;
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let p_vanish_clean = ms.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&v| v == 0);
        r.check(
            p_hi_clean && p_lo_active && p_sparse_clr && p_vanish_clean && ms_rec.borrow().runs == 3,
            "Peaking sparse row-band: moving/vanishing Im_REC0 edges leave zero ghosts with clipped DMA clear",
        );

        // 3. False Color (mode 17): top zone -> bottom zone -> vanish (only legend 114..310 remains)
        let mut fc_top = vec![80u8; 640 * 424];
        for y in 20..44usize {
            fc_top[y * 640 + 40..y * 640 + 120].fill(252);
        }
        let mut fc_bot = vec![80u8; 640 * 424];
        for y in 360..384usize {
            fc_bot[y * 640 + 40..y * 640 + 120].fill(252);
        }
        set_ov(&mut ms, 17)?;
        ms.wr(yv, &fc_top);
        ms.call(gdraw, &[SCRATCH])?;
        ms.wr(yv, &fc_bot);
        ms.call(gdraw, &[SCRATCH])?;
        let fc_top_clean = ms
            .rd(stock::ARGB_FB + (20 * 640 * 2) as u32, 24 * 640 * 2)
            .iter()
            .all(|&v| v == 0);
        let fc_bot_active = ms
            .rd(stock::ARGB_FB + (360 * 640 * 2) as u32, 24 * 640 * 2)
            .iter()
            .any(|&v| v != 0);
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let fc_bot_clean = ms
            .rd(stock::ARGB_FB + (360 * 640 * 2) as u32, 24 * 640 * 2)
            .iter()
            .all(|&v| v == 0);
        let fc_legend_ok = ms.u16(stock::ARGB_FB + ((124 * 640 + 626) * 2) as u32) == 0xF11F;
        r.check(
            fc_top_clean && fc_bot_active && fc_bot_clean && fc_legend_ok,
            "False Color sparse row-band: moving/vanishing zones leave zero ghosts & preserve IRE legend",
        );

        // 4. Landscape level (mode 7): tight [lvl_y0, lvl_y1) flush band near level (11 rows vs 114)
        set_ov(&mut ms, 7)?;
        ms.w32(s.tick_fallback, 500);
        ax.set(0);
        ms.call(gdraw, &[SCRATCH])?;
        flushes.borrow_mut().clear();
        ms.w32(s.tick_fallback, 600);
        ax.set(5); // small tilt past green Schmitt exit: reach = (70*5 + 63) >> 6 = 6 -> [204, 221)
        ms.call(gdraw, &[SCRATCH])?;
        r.check(
            flushes.borrow().len() == 1 && flushes.borrow()[0] == [208, 204, 432, 221],
            format!(
                "Landscape level tight clear/flush band near level: got {:?}",
                flushes.borrow()
            ),
        );

        // 5. Orthogonal composition: 21:9 aspect + level + peaking + RGB histogram simultaneously
        ms.w8(s.nv_grid, 0);
        ms.call(b.sym("iq_set_aspect"), &[1])?;
        ms.call(b.sym("iq_set_level"), &[1])?;
        ms.call(b.sym("iq_set_peaking"), &[2])?;
        ms.call(b.sym("iq_set_meter"), &[2])?;
        ms.wr(yv, &p_hi);
        ms.w32(s.tick_fallback, 800);
        ax.set(0);
        ms.call(gdraw, &[SCRATCH])?;
        let mpx = |x: usize, y: usize| ms.u16(stock::ARGB_FB + ((y * 640 + x) * 2) as u32);
        let mask_ok = mpx(10, 10) == 10 && mpx(10, 74) == 0xFFFC;
        let level_ok = mpx(319, 211) == 0x1F3E;
        let peak_ok = (60..96usize).any(|y| mpx(160, y) != 0);
        let hist_ok = mpx(494, 358) != 0;
        r.check(
            mask_ok && level_ok && peak_ok && hist_ok,
            format!("Orthogonal HUD composition (21:9 + level + peaking + RGB hist): mask={mask_ok} level={level_ok} peak={peak_ok} hist={hist_ok}"),
        );

        // 6. Static grid (thirds) + peaking keeps sparse dynamic DMA band on steady-state frames w/o erasing grid
        ms.call(b.sym("iq_set_aspect"), &[0])?;
        ms.call(b.sym("iq_set_level"), &[0])?;
        ms.call(b.sym("iq_set_meter"), &[0])?;
        ms.w8(s.nv_grid, 3);
        ms.call(b.sym("iq_set_peaking"), &[2])?;
        ms.wr(yv, &p_hi);
        ms.call(gdraw, &[SCRATCH])?;
        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.wr(yv, &p_lo);
        ms.call(gdraw, &[SCRATCH])?;
        let grid_sparse_ok = fills.borrow().len() == 1
            && fills.borrow()[0][3] < 100
            && flushes.borrow().last().is_some_and(|f| f[1] >= 56 && f[3] <= 320)
            && flushes.borrow().iter().all(|f| f[1] >= 56 && f[3] <= 320)
            && px(&ms, 212, 10) == 0xFFF8
            && px(&ms, 212, 76) == 0xFFF8
            && (280..316usize).any(|y| px(&ms, 320, y) != 0);
        r.check(
            grid_sparse_ok,
            format!(
                "Grid + peaking steady-state sparse DMA: fills={:?} flushes={:?} g0={:#x} g1={:#x}",
                fills.borrow(),
                flushes.borrow(),
                px(&ms, 212, 10),
                px(&ms, 212, 76),
            ),
        );
    }

    // Frame-locked LV overlay wakes via lv_ycap_hook -> lv_hud_frame_notify (ref_mbx(0x11) idle gate + cooldown)
    {
        use std::cell::Cell;
        let mut mw = b.mach(0);
        mw.load_nv_defaults();
        let _mw_rec = crate::sim::install_im_rec(&mut mw.cpu, &rec_fns);
        let scr_id = Rc::new(Cell::new(0x15u32));
        let lv_act = Rc::new(Cell::new(1u32));
        let mbx_wtsk = Rc::new(Cell::new(0x19u16));
        let mbx_msg = Rc::new(Cell::new(0u32));
        let mbx_rc = Rc::new(Cell::new(0u32));
        let mbx_calls = Rc::new(Cell::new(0u32));
        let posts: Rc<RefCell<Vec<(u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let c = Rc::clone(&scr_id);
            mw.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(c.get()));
        }
        {
            let c = Rc::clone(&lv_act);
            mw.stub_on(b.sym("stock_lv_active"), move |_| Some(c.get()));
        }
        {
            let w = Rc::clone(&mbx_wtsk);
            let msg = Rc::clone(&mbx_msg);
            let rc = Rc::clone(&mbx_rc);
            let cnt = Rc::clone(&mbx_calls);
            mw.stub_on(b.sym("stock_ref_mbx"), move |cpu| {
                cnt.set(cnt.get() + 1);
                let out = cpu.r[1];
                if cpu.r[0] == 0x11 && rc.get() == 0 {
                    cpu.w16(out, w.get());
                    cpu.w32(out + 4, msg.get());
                }
                Some(rc.get())
            });
        }
        {
            let p = Rc::clone(&posts);
            mw.stub_on(b.sym("stock_screen_post"), move |cpu| {
                p.borrow_mut().push((cpu.r[0], cpu.r[1]));
                Some(0)
            });
        }
        mw.stub_on(b.sym("stock_osd_commit"), |_| Some(0));
        mw.stub_on(b.sym("stock_zoom_draw"), |_| Some(0));
        mw.stub_on(b.sym("stock_flush_rect"), |_| Some(0));
        mw.stub_on(b.sym("stock_accel_x"), |_| Some(0));
        mw.stub_on(b.sym("stock_accel_y"), |_| Some(64));
        mw.stub_on(b.sym("stock_get_focus_mode"), |_| Some(0));

        let pace_va = b.sym("lv_hud_pace");
        let commit_hook = b.sym("ael_lv_commit_hook");
        let leave_lv = b.sym("ael_leave_lv");
        let zdraw = b.sym("zoom_draw_hook");
        let ycap_site = s.lv_ycap + 2;
        let ycap_lit = b
            .stock
            .u32(((ycap_site + 4) & !3) + ((b.stock.u16(ycap_site) & 0xFF) as u32) * 4);
        let p_va = SCRATCH + 0x400;
        mw.w32(p_va, yv);
        mw.w32(p_va + 4, cbv);
        mw.w32(p_va + 8, crv);
        mw.w32(lp + 12, 0);
        mw.w8(pace_va, 0);
        mw.w8(s.nv_display_mode, 0);
        mw.w8(s.zoom_active, 0);
        let mut t_ms = 1000u32;
        mw.w32(s.tick_fallback, t_ms);

        let step_ycap = |m: &mut Machine| -> Result<bool, String> {
            m.run_slice(
                s.lv_ycap,
                s.lv_ycap_end,
                1_000_000,
                STACK.1,
                &[(0, p_va), (1, 0x1357_2468)],
            )?;
            Ok(m.cpu.r[1] == 0x1357_2468 && m.cpu.r[5] == ycap_lit && m.cpu.r[7] == p_va)
        };

        // 1. Idle (pace=0): fast-skip preserves r1/r5/r7, increments fcnt, never calls ref_mbx or posts
        let mut regs_ok = true;
        for _ in 0..4 {
            regs_ok &= step_ycap(&mut mw)?;
        }
        let idle_ok =
            regs_ok && posts.borrow().is_empty() && mbx_calls.get() == 0 && mw.u32(lp + 12) == 4;

        // 2. Peaking (pace=1): wakes every frame when UI task idle in rcv_mbx(0x11) w/ >=10 ms post-commit gap
        set_ov(&mut mw, 11)?;
        mw.call(wget, &[])?;
        let pace1 = mw.u8(pace_va);
        posts.borrow_mut().clear();
        for _ in 0..4 {
            t_ms += 33;
            mw.w32(s.tick_fallback, t_ms);
            regs_ok &= step_ycap(&mut mw)?;
            mw.w32(s.tick_fallback, t_ms + 12);
            mw.call(commit_hook, &[])?;
        }
        let peak_30hz_ok = pace1 == 1
            && regs_ok
            && posts.borrow().len() == 4
            && posts.borrow().iter().all(|&e| e == (4, 2));

        // Never posts when UI task is busy (wtskid==0), mailbox has a queued msg (pk_msg!=0), or ref_mbx errors
        posts.borrow_mut().clear();
        t_ms += 40;
        mw.w32(s.tick_fallback, t_ms);
        mbx_wtsk.set(0);
        regs_ok &= step_ycap(&mut mw)?;
        mbx_wtsk.set(0x19);
        mbx_msg.set(0xA100_1234);
        regs_ok &= step_ycap(&mut mw)?;
        mbx_msg.set(0);
        mbx_rc.set(0xFFFF_FFEF);
        regs_ok &= step_ycap(&mut mw)?;
        mbx_rc.set(0);
        let mbx_gate_ok = posts.borrow().is_empty();

        // Cooldown guard: skips if <10 ms after commit (heavy frame), resumes once >=10 ms elapsed
        posts.borrow_mut().clear();
        mw.w32(s.tick_fallback, t_ms);
        mw.call(commit_hook, &[])?;
        mw.w32(s.tick_fallback, t_ms + 5);
        regs_ok &= step_ycap(&mut mw)?;
        let cool_skip_ok = posts.borrow().is_empty();
        mw.w32(s.tick_fallback, t_ms + 10);
        regs_ok &= step_ycap(&mut mw)?;
        let cool_resume_ok = posts.borrow().as_slice() == [(4, 2)];
        t_ms += 50;
        mw.w32(s.tick_fallback, t_ms);

        // 3. False Color & Level (pace=2): wakes on even frames only (4 frames -> 2 wakes)
        set_ov(&mut mw, 17)?;
        mw.call(wget, &[])?;
        let pace_fc = mw.u8(pace_va);
        set_ov(&mut mw, 7)?;
        mw.call(wget, &[])?;
        let pace_lvl = mw.u8(pace_va);
        mw.w32(lp + 12, 0);
        posts.borrow_mut().clear();
        for _ in 0..4 {
            t_ms += 33;
            mw.w32(s.tick_fallback, t_ms);
            regs_ok &= step_ycap(&mut mw)?;
            mw.w32(s.tick_fallback, t_ms + 10);
            mw.call(commit_hook, &[])?;
        }
        let pace2_ok = pace_fc == 2 && pace_lvl == 2 && posts.borrow().len() == 2;

        // 4. Zebra / Histogram / Waveform (pace=4): wakes every 4th frame (8 frames -> 2 wakes)
        set_ov(&mut mw, 13)?;
        mw.call(wget, &[])?;
        let pace_zeb = mw.u8(pace_va);
        set_ov(&mut mw, 14)?;
        mw.call(wget, &[])?;
        let pace_hist = mw.u8(pace_va);
        set_ov(&mut mw, 20)?;
        mw.call(wget, &[])?;
        let pace_wave = mw.u8(pace_va);
        mw.w32(lp + 12, 0);
        posts.borrow_mut().clear();
        for _ in 0..8 {
            t_ms += 33;
            mw.w32(s.tick_fallback, t_ms);
            regs_ok &= step_ycap(&mut mw)?;
            mw.w32(s.tick_fallback, t_ms + 10);
            mw.call(commit_hook, &[])?;
        }
        let pace4_ok = pace_zeb == 4 && pace_hist == 4 && pace_wave == 4 && posts.borrow().len() == 2;

        // 5. ael_leave_lv clears pace; non-LV / lv_active!=1 / DISP==3 / unzoomed DISP==2 stop wakes
        set_ov(&mut mw, 11)?;
        mw.call(wget, &[])?;
        mw.call(leave_lv, &[])?;
        posts.borrow_mut().clear();
        t_ms += 33;
        mw.w32(s.tick_fallback, t_ms);
        regs_ok &= step_ycap(&mut mw)?;
        let leave_ok = mw.u8(pace_va) == 0 && posts.borrow().is_empty();

        let mut guard_ok = true;
        for (scr, act, disp) in [(0x1Au32, 1u32, 0u8), (0x15, 0, 0), (0x15, 1, 3), (0x15, 1, 2)] {
            scr_id.set(0x15);
            lv_act.set(1);
            mw.w8(s.nv_display_mode, 0);
            mw.w8(s.zoom_active, 0);
            mw.call(wget, &[])?;
            scr_id.set(scr);
            lv_act.set(act);
            mw.w8(s.nv_display_mode, disp);
            posts.borrow_mut().clear();
            t_ms += 33;
            mw.w32(s.tick_fallback, t_ms);
            regs_ok &= step_ycap(&mut mw)?;
            guard_ok &= mw.u8(pace_va) == 0 && posts.borrow().is_empty();
        }
        scr_id.set(0x15);
        lv_act.set(1);

        // 6. Zoomed peaking (including DISP==2): zoom_draw_hook sets pace=1 & wakes when UI idle; peaking OFF stops wakes
        mw.w8(s.nv_display_mode, 2);
        mw.w8(s.zoom_active, 1);
        mw.wr(yv, &y_plane);
        mw.call(b.sym("iq_set_peaking"), &[2])?;
        mw.call(zdraw, &[])?;
        posts.borrow_mut().clear();
        t_ms += 33;
        mw.w32(s.tick_fallback, t_ms);
        regs_ok &= step_ycap(&mut mw)?;
        mw.call(commit_hook, &[])?;
        let zoom_on_ok = mw.u8(pace_va) == 1 && posts.borrow().as_slice() == [(4, 2)];
        mw.call(b.sym("iq_set_peaking"), &[0])?;
        mw.call(zdraw, &[])?;
        posts.borrow_mut().clear();
        t_ms += 33;
        mw.w32(s.tick_fallback, t_ms);
        regs_ok &= step_ycap(&mut mw)?;
        let zoom_off_ok = mw.u8(pace_va) == 0 && posts.borrow().is_empty();
        mw.w8(s.zoom_active, 0);
        mw.w8(s.nv_display_mode, 0);

        r.check(
            regs_ok
                && idle_ok
                && peak_30hz_ok
                && mbx_gate_ok
                && cool_skip_ok
                && cool_resume_ok
                && pace2_ok
                && pace4_ok
                && leave_ok
                && guard_ok
                && zoom_on_ok
                && zoom_off_ok,
            format!(
                "lv_ycap_hook frame-locked LV wakes: regs={regs_ok} idle={idle_ok} peak={peak_30hz_ok} mbx={mbx_gate_ok} cool=({cool_skip_ok},{cool_resume_ok}) pace2={pace2_ok} pace4={pace4_ok} leave={leave_ok} guard={guard_ok} zoom_on={zoom_on_ok} zoom_off={zoom_off_ok}"
            ),
        );
    }
    Ok(())
}

pub(super) fn check_exp_comp(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let read_cstr = |bytes: &[u8]| -> String {
        let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    };

    let mut m = b.mach(0);
    m.load_nv_defaults();
    m.stub_on(s.hw_ae_target, |_| Some(0)); // HW AE target register
    m.stub_on(s.timer_start, |_| Some(0)); // stock_timer_start
    m.stub_on(s.lv_ev_notify, |_| Some(0)); // stock_lv_ev_notify
    m.stub_on(s.ae_solve_ui, |_| Some(0));

    let inc = b.sym("exp_comp_inc");
    let dec = b.sym("exp_comp_dec");
    let clamped = b.sym("ev_get_clamped");
    let exif_steps = b.sym("ev_steps");

    // 1. Step up 0.0 -> +5.0 EV (15 clicks) + 2 extra clicks stay clamped at idx 24 (+5.0)
    m.w8(s.nv_exp_comp, 9);
    m.call(s.ae_sync_ev, &[9])?;
    for _ in 0..17 {
        m.call(inc, &[])?;
    }
    let idx_hi = m.u8(s.nv_exp_comp);
    let live_hi = m.u16(s.ae_live_exp_idx);
    let gain_hi = f32::from_bits(m.u32(s.ae_gain_f32));
    let q16_hi = m.call(s.get_ev_q16 | 1, &[])? as i32;
    let exif_hi = m.call(exif_steps, &[idx_hi as u32])? as i32;
    let clamp_hi = m.call(clamped, &[])?;
    m.call(s.get_ev_f64 | 1, &[])?;
    let ev_hi = f64::from_bits((u64::from(m.cpu.r[0]) << 32) | u64::from(m.cpu.r[1]));
    r.check(
        idx_hi == 24
            && live_hi == 24
            && (ev_hi - 5.0).abs() < 1e-6
            && (gain_hi - 32.0).abs() < 1e-4
            && q16_hi == 0x5_0000
            && exif_hi == 15
            && clamp_hi == 18,
        format!(
            "+5.0 EV step-up & clamp: idx={idx_hi} live={live_hi} ev={ev_hi:.3} gain={gain_hi:.2} q16={q16_hi:#x} exif={exif_hi} flash_clamp={clamp_hi}"
        ),
    );

    // 2. Step down +5.0 -> -5.0 EV (30 clicks) + 2 extra clicks stay clamped at idx 25 (-5.0)
    for _ in 0..32 {
        m.call(dec, &[])?;
    }
    let idx_lo = m.u8(s.nv_exp_comp);
    let live_lo = m.u16(s.ae_live_exp_idx);
    let gain_lo = f32::from_bits(m.u32(s.ae_gain_f32));
    let q16_lo = m.call(s.get_ev_q16 | 1, &[])? as i32;
    let exif_lo = m.call(exif_steps, &[idx_lo as u32])? as i32;
    let clamp_lo = m.call(clamped, &[])?;
    m.call(s.get_ev_f64 | 1, &[])?;
    let ev_lo = f64::from_bits((u64::from(m.cpu.r[0]) << 32) | u64::from(m.cpu.r[1]));
    r.check(
        idx_lo == 25
            && live_lo == 25
            && (ev_lo + 5.0).abs() < 1e-6
            && (gain_lo - 0.03125).abs() < 1e-5
            && q16_lo == -0x5_0000
            && exif_lo == -15
            && clamp_lo == 0,
        format!(
            "-5.0 EV step-down & clamp: idx={idx_lo} live={live_lo} ev={ev_lo:.3} gain={gain_lo:.5} q16={q16_lo:#x} exif={exif_lo} flash_clamp={clamp_lo}"
        ),
    );

    // 3. Round-trip every step -15..+15 in exact monotonic order: idx 25..30, 0..18, 19..24
    let mut seq = Vec::with_capacity(31);
    for step in 0..31 {
        seq.push(m.u8(s.nv_exp_comp));
        if step < 30 {
            m.call(inc, &[])?;
        }
    }
    let expected: Vec<u8> = (25u8..=30).chain(0u8..=24).collect();
    r.eq(
        seq,
        expected,
        "31-step monotonic sweep -5.0..+5.0 EV (idx 25..30, 0..18, 19..24)",
    );

    // 4. Stock EXIF ExposureBias encoder + AEB combine clamp (ev_steps -> ev_exif_combine)
    let exif_combine = b.sym("ev_exif_combine");
    let mut exif_vals = Vec::new();
    for (bkt, idx) in [(0i32, 24u32), (0, 25), (0, 9), (6, 24), (-6, 25)] {
        let steps = m.call(exif_steps, &[idx])?;
        let ev_f32 = f32::from_bits(m.call(exif_combine, &[bkt as u32, steps])?);
        exif_vals.push((ev_f32 * 10.0).round() as i32);
    }
    r.eq(
        exif_vals,
        vec![50, -50, 0, 63, -63],
        "EXIF ExposureBias (ev_exif_combine): +5.0, -5.0, 0.0, and +-5.0+2.0 AEB clamped to +-6.3 EV",
    );

    // 5. Real LV OSD renderer (via ev_osd_str_hook) renders "+5.0" / "-5.0" in P mode
    let drawn: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let log = Rc::clone(&drawn);
        m.stub_on(s.text_draw, move |cpu| {
            let mut buf = [0u8; 16];
            for (i, b) in buf.iter_mut().enumerate() {
                *b = cpu.r8(cpu.r[1].wrapping_add(i as u32));
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            log.borrow_mut()
                .push(String::from_utf8_lossy(&buf[..end]).into_owned());
            Some(0)
        });
    }
    m.stub_on(s.ev_osd_icon_stub, |_| Some(0));
    m.w8(s.nv_cur, 2); // P mode (expo_sub: 1=M, 2=P, 3=A, 4=S)
    for (idx, want) in [(24u8, "+5.0"), (25u8, "-5.0"), (9u8, "$0.0")] {
        drawn.borrow_mut().clear();
        m.w8(s.nv_exp_comp, idx);
        m.call(s.lv_osd_draw | 1, &[])?;
        let got = drawn.borrow().first().cloned().unwrap_or_default();
        r.eq(got.as_str(), want, format!("LV OSD idx {idx} -> {want:?}"));
    }

    // 6. Manual mode (expo_sub = 1): stock underflow/overflow warning preserved
    m.w8(s.nv_cur, 1);
    let warn_ptr = SCRATCH + 0x100;
    let ev_osd = b.sym("ev_osd_str");
    let mut m_ok = true;
    for (idx, want_s, want_w) in [
        (-1i32, "-3.0", 1u32),
        (19i32, "+3.0", 1u32),
        (9i32, "$0.0", 0u32),
    ] {
        let p = m.call(ev_osd, &[idx as u32, warn_ptr])?;
        let s = read_cstr(&m.rd(p, 16));
        let w = m.u32(warn_ptr);
        if s != want_s || w != want_w {
            m_ok = false;
        }
    }
    r.check(
        m_ok,
        "ev_osd_str in Manual mode preserves stock +-3.0 overflow warning",
    );

    // 7. End-to-end native AE solver (A mode, fixed ISO 100, BV 7.0): +-5.0 EV shifts Tv index by exact +-15 third-stops
    let mut ae = b.mach(0);
    ae.stub_on(s.ae_sensor_ev100, |_| Some((7 << 16) as u32));
    ae.stub_on(s.hw_ae_target, |_| Some(0));
    ae.load_nv_defaults();
    ae.w8(s.flash_state, 1);
    ae.call(s.ae_enable_lv_meter, &[1, 1])?;
    let solve_tv_idx = |mach: &mut Machine, ev_idx: u32| -> Result<i32, String> {
        mach.w8(s.nv_cur, 3); // A mode
        mach.w8(s.nv_iso_step, 1); // 1/3 EV
        mach.w8(s.nv_iso, 2); // fixed ISO 100
        mach.w8(s.nv_minshutter, 0);
        mach.call(s.ae_set_mode, &[2])?; // A mode
        mach.call(s.ae_set_iso_step, &[1])?;
        mach.call(s.ae_sync_iso, &[2])?;
        mach.call(s.ae_sync_av, &[])?;
        mach.call(s.ae_sync_tv, &[])?;
        mach.call(s.ae_sync_ev, &[ev_idx])?;
        mach.call(s.ae_solve_ui, &[])?;
        Ok(i32::from(mach.u16(s.ae_out_tv_idx)))
    };
    let tv0 = solve_tv_idx(&mut ae, 9)?;
    let tv_hi = solve_tv_idx(&mut ae, 24)?; // +5.0 EV -> 15 third-stops slower
    let tv_lo = solve_tv_idx(&mut ae, 25)?; // -5.0 EV -> 15 third-stops faster
    r.eq(
        (tv_hi - tv0, tv_lo - tv0),
        (-15, 15),
        format!("native AE solver (A mode, ISO 100, BV 7): Tv0={tv0}, +5EV={tv_hi}, -5EV={tv_lo}"),
    );

    Ok(())
}
