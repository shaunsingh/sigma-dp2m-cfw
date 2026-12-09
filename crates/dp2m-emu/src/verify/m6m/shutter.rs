use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::image::END;
use crate::machine::{Machine, SCRATCH, STACK};

use super::super::{Build, Report, read_rows_mach};
use super::{MENU_LENS_DIST, MENU_LENS_SHUTTER, MENU_SHUTTER_TYPE, model_addrs};

pub(super) fn check_shutter_mode_and_screen25(
    b: &Build,
    r: &mut Report,
    addrs: &BTreeMap<String, u32>,
) -> Result<(), String> {
    let s = b.img.stock();
    let a = model_addrs(b.img.model).shutter;
    let (site, old_getter, cap_state) = (a.mode_site, a.mode_old_getter, a.cap_av_idx);
    let flash_fn = b.sym("stock_flash_active");
    let rolling_fn = b.sym("stock_rolling_shutter");
    let mech_fn = b.sym("stock_mech_shutter_exec");

    // 1. Single-site CaptureExec NV+0x411 hook binding
    let hook_va = b.sym("shutter_mode_hook");
    r.eq(
        (b.stock.bl_target(site), b.img.bl_target(site)),
        (Some(old_getter), Some(hook_va)),
        format!("CaptureExec shutter BL @ {site:#x}: stock {old_getter:#x} -> shutter_mode_hook"),
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();

    // 2. Verify stock_flash_active() ROM helper semantics (0 iff flash_state == 1 detached; 1 for 0/2/3)
    let mut flash_res = Vec::new();
    for raw in [0u8, 1, 2, 3] {
        m.w8(s.flash_state, raw);
        flash_res.push(m.call(flash_fn | 1, &[])?);
    }
    r.eq(
        flash_res,
        vec![1, 0, 1, 1],
        "stock_flash_active() returns 0 iff flash_state == 1 (detached/off), 1 for uninit/charging/ready",
    );

    // 3. Exhaustive shutter_mode_hook behavior across shutter_type x flash_state x stock NV+0x411
    let nv_em = addrs["shutter_type"];
    let nv_411 = s.nv_block + 0x411;
    let mut bad_shut = Vec::new();
    for st in [0u32, 1] {
        m.call(b.sym("nv_set_shutter_type"), &[st])?;
        for fl in [0u8, 1, 2, 3] {
            m.w8(s.flash_state, fl);
            for stock_m in [0u8, 1, 2, 3] {
                m.w8(nv_411, stock_m);
                let got = m.call(hook_va, &[])?;
                let exp = if st == 1 && fl == 1 {
                    3u32
                } else {
                    u32::from(stock_m)
                };
                let after_411 = m.u8(nv_411);
                if got != exp || after_411 != stock_m {
                    bad_shut.push((st, fl, stock_m, got, exp, after_411));
                }
            }
        }
    }
    // Corrupt NV_EXIF_META (> 0x8F) fails closed to untouched stock NV+0x411
    m.w8(s.flash_state, 1);
    m.w8(nv_411, 0);
    for bad_em in [0x98u8, 0xFFu8] {
        m.w8(nv_em, bad_em);
        let got = m.call(hook_va, &[])?;
        if got != 0 || m.u8(nv_411) != 0 {
            bad_shut.push((u32::from(bad_em), 1, 0, got, 0, m.u8(nv_411)));
        }
    }
    r.eq(
        bad_shut,
        vec![],
        "shutter_mode_hook returns 3 iff Electronic && flash inactive, preserves stock NV+0x411 otherwise, fails closed on corrupt NVRAM",
    );

    // 4. Execute the stock CaptureExec ROM branch with HLE shutter stubs (site -> RollingShutter vs MechShutter)
    let path_hit = Rc::new(RefCell::new(Vec::<u8>::new()));
    let hit_r = Rc::clone(&path_hit);
    m.stub_on(rolling_fn | 1, move |_| {
        hit_r.borrow_mut().push(b'R');
        Some(0)
    });
    let hit_m = Rc::clone(&path_hit);
    m.stub_on(mech_fn | 1, move |_| {
        hit_m.borrow_mut().push(b'M');
        Some(0)
    });
    let mut cap_cases = Vec::new();
    for (st, fl, stock_m, exp_hit, exp_cs2) in [
        (0u32, 1u8, 0u8, b'M', 2u8), // Mechanical + flash off -> MechShutter (CS[+2]=2)
        (1u32, 1u8, 0u8, b'R', 1u8), // electronic + flash off -> RollingShutter (CS[+2]=1)
        (1u32, 3u8, 0u8, b'M', 2u8), // Electronic + flash ready -> fallback MechShutter (CS[+2]=2)
        (1u32, 2u8, 0u8, b'M', 2u8), // Electronic + flash charging -> fallback MechShutter (CS[+2]=2)
        (1u32, 0u8, 0u8, b'M', 2u8), // Electronic + flash uninit -> fail-safe MechShutter (CS[+2]=2)
    ] {
        path_hit.borrow_mut().clear();
        m.w8(nv_em, 0);
        m.call(b.sym("nv_set_shutter_type"), &[st])?;
        m.w8(s.flash_state, fl);
        m.w8(nv_411, stock_m);
        m.w8(cap_state + 2, 2); // stock pre-sets CS[+2]=2 (fast) or 5 (slow) before BL
        // Stop right after either BL RollingShutter (site + 0x2A) or BL MechShutter (site + 0x58)
        let stop_va = if exp_hit == b'R' {
            site + 0x2A
        } else {
            site + 0x58
        };
        m.run_slice(
            site,
            stop_va,
            1_000_000,
            STACK.1,
            &[(4, SCRATCH), (5, cap_state), (6, 5), (7, 2)],
        )?;
        let got_hit = path_hit.borrow().first().copied().unwrap_or(0);
        let got_cs2 = m.u8(cap_state + 2);
        if got_hit != exp_hit || got_cs2 != exp_cs2 {
            cap_cases.push((st, fl, got_hit, exp_hit, got_cs2, exp_cs2));
        }
    }
    r.eq(
        cap_cases,
        vec![],
        "HLE CaptureExec ROM branch with stubbed shutter targets routes Electronic+flash-off -> RollingShutter (CS[+2]=1) and Mechanical/flash-active -> MechShutter",
    );

    // 5. Screen 0x25 (Lens & Shutter): verify menu labels, all 4 toggles, wrap, cancel, and persistence
    let mut sm = Machine::new(&b.img, 0);
    sm.load_nv_defaults();
    let ls_ptr = sm.menu_table(MENU_LENS_SHUTTER)?;
    let ls_rows = read_rows_mach(&sm, ls_ptr, 8);
    let ls_titles: Vec<Option<String>> = ls_rows
        .iter()
        .map(|row| sm.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let st_ptr = sm.menu_table(MENU_SHUTTER_TYPE)?;
    let st_rows = read_rows_mach(&sm, st_ptr, 8);
    let st_labels: Vec<Option<String>> = st_rows
        .iter()
        .map(|row| sm.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let ld_ptr = sm.menu_table(MENU_LENS_DIST)?;
    let ld_rows = read_rows_mach(&sm, ld_ptr, 8);
    let ld_labels: Vec<Option<String>> = ld_rows
        .iter()
        .map(|row| sm.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    r.eq(
        (
            ls_titles.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
            st_labels.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
            ld_labels.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
        ),
        (
            vec![
                Some("Vignetting"),
                Some("Distortion Correction"),
                Some("Shutter Mode"),
                Some("Long Exposure NR"),
                Some("Auto Horizon"),
                Some("Long Exp Timer"),
            ],
            vec![Some("Mechanical"), Some("Electronic")],
            vec![Some("Off"), Some("On")],
        ),
        "Screen 0x25 MENU_LENS_SHUTTER rows & Shutter Mode / Distortion Correction labels match native Sigma contract",
    );

    // Stub OSD draw / screen post routines and drive lens_shutter_screen directly
    let posts = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let drawn_rows = Rc::new(RefCell::new(Vec::<(u32, u32, String, String, u32)>::new()));
    let title_seen = Rc::new(RefCell::new(String::new()));
    let commits = Rc::new(std::cell::Cell::new(0u32));
    {
        let p = Rc::clone(&posts);
        sm.stub_on(b.sym("stock_screen_post"), move |cpu| {
            p.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_osd_clear_bg"), |_| Some(0));
    {
        let t = Rc::clone(&title_seen);
        sm.stub_on(b.sym("stock_draw_title_bar"), move |cpu| {
            let mut va = cpu.r[0];
            let mut s = String::new();
            while s.len() < 64 {
                let ch = cpu.r8(va);
                if ch == 0 {
                    break;
                }
                s.push(ch as char);
                va += 1;
            }
            *t.borrow_mut() = s;
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_qs_draw_bar_bg"), |_| Some(0));
    {
        let dr = Rc::clone(&drawn_rows);
        sm.stub_on(b.sym("stock_draw_menu_row"), move |cpu| {
            let read_cstr = |mut va: u32| -> String {
                if va == 0 {
                    return String::new();
                }
                let mut out = String::new();
                while out.len() < 64 {
                    let ch = cpu.r8(va);
                    if ch == 0 {
                        break;
                    }
                    out.push(ch as char);
                    va += 1;
                }
                out
            };
            let idx = cpu.r[0];
            let sel = cpu.r[1];
            let sp = cpu.r[13];
            let lbl = read_cstr(cpu.r32(sp));
            let val = read_cstr(cpu.r32(sp + 4));
            let open = cpu.r32(sp + 16);
            dr.borrow_mut().push((idx, sel, lbl, val, open));
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_draw_picker"), |_| Some(0));
    {
        let c = Rc::clone(&commits);
        sm.stub_on(b.sym("stock_osd_commit"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }

    let ls_open = b.sym("lens_shutter_screen_open");
    let ls_scr = b.sym("lens_shutter_screen");
    sm.call(ls_open, &[])?;
    r.eq(
        posts.borrow().clone(),
        vec![(1, 0x25)],
        "lens_shutter_screen_open posts SCREEN_LENS_SHUTTER (0x25)",
    );
    posts.borrow_mut().clear();

    // Open Screen 0x25 (msg=4, arg=0) -> renders title "Lens & Shutter" and all 6 rows
    sm.call(ls_scr, &[4, 0])?;
    let init_rows: Vec<(u32, u32, String, String)> = drawn_rows
        .borrow()
        .iter()
        .map(|(i, sel, l, v, _)| (*i, *sel, l.clone(), v.clone()))
        .collect();
    r.eq(
        (title_seen.borrow().clone(), init_rows),
        (
            "Lens & Shutter".to_owned(),
            vec![
                (0, 1, "Vignetting".to_owned(), "Off".to_owned()),
                (1, 0, "Distortion Correction".to_owned(), "Off".to_owned()),
                (2, 0, "Shutter Mode".to_owned(), "Mechanical".to_owned()),
                (3, 0, "Long Exposure NR".to_owned(), "Auto".to_owned()),
                (4, 0, "Auto Horizon".to_owned(), "Off".to_owned()),
                (5, 0, "Long Exp Timer".to_owned(), "Off".to_owned()),
            ],
        ),
        "Screen 0x25 open draws title 'Lens & Shutter' and all 6 default rows",
    );

    // Refresh (msg=4, arg=2) redraws cleanly
    let c_before = commits.get();
    sm.call(ls_scr, &[4, 2])?;
    r.check(
        commits.get() > c_before,
        "Screen 0x25 refresh (4, 2) commits OSD",
    );

    // wrap test: up from row 0 wraps to row 6 (scrolled slot 5 = Long Exp Timer); down wraps back to row 0
    drawn_rows.borrow_mut().clear();
    sm.call(ls_scr, &[5, 2])?;
    let sel_after_up = drawn_rows
        .borrow()
        .iter()
        .find(|r| r.1 == 1)
        .map(|r| (r.0, r.2.clone()));
    drawn_rows.borrow_mut().clear();
    sm.call(ls_scr, &[5, 3])?;
    let sel_after_down = drawn_rows
        .borrow()
        .iter()
        .find(|r| r.1 == 1)
        .map(|r| (r.0, r.2.clone()));
    r.eq(
        (sel_after_up, sel_after_down),
        (Some((5, "Long Exp Timer".to_owned())), Some((0, "Vignetting".to_owned()))),
        "Screen 0x25 Up/Down scrolls and wraps cleanly between row 0 (Vignetting) and row 6 (Long Exp Timer)",
    );

    // Toggle all 4 rows via picker keys (plus cancel check on Row 2)
    // Row 0 (Lens Vignette): OK -> Up x2 (-2 = val 5) -> OK
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 2])?;
    sm.call(ls_scr, &[5, 2])?;
    sm.call(ls_scr, &[5, 1])?;
    // Row 1 (Lens Distortion): Down -> OK -> Down (On = 1) -> OK
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    // Row 2 (Shutter Type): Down -> OK -> Down (Electronic = 1) -> OK; then re-open, Down, Left (cancel -> stays 1)
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 4])?; // Left cancels picker
    // Row 3 (Long Exp NR): Down -> OK -> Down (Off = 1) -> OK
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    // Menu pops screen (3, 0)
    sm.call(ls_scr, &[5, 6])?;

    let nv_efx = addrs["vignette"];
    let got_efx_vig = (sm.u8(nv_efx) >> 5) & 3;
    let got_em = sm.u8(nv_em);
    let got_df = sm.u8(s.nv_block + 0x40B);
    let got_411 = sm.u8(nv_411);
    r.eq(
        (got_efx_vig, got_em, got_df, got_411, posts.borrow().clone()),
        (2, 0x0E, 3, 0, vec![(3, 0)]),
        "Screen 0x25 toggles all 4 settings (vig=+2, dist=On, shutter=Electronic, NR=Off -> NV+0x40B=3, NV+0x411=0) and MENU pops",
    );

    // Persistence check: qs_sanitize_nv preserves valid NV_EXIF_META (0x00..=0x8F) & clears >0x8F (0x9E -> 0)
    sm.call(b.sym("qs_sanitize_nv"), &[s.nv_block])?;
    let after_valid_san = sm.u8(nv_em);
    sm.w8(nv_em, 0x9E);
    sm.call(b.sym("qs_sanitize_nv"), &[s.nv_block])?;
    let after_bad_san = sm.u8(nv_em);
    r.eq(
        (after_valid_san, after_bad_san),
        (0x0E, 0x00),
        "qs_sanitize_nv preserves valid NV_EXIF_META (0x00..=0x8F) and clears corrupt >0x8F",
    );

    Ok(())
}

pub(super) fn check_fast_electronic_shutter(
    b: &Build,
    r: &mut Report,
    addrs: &BTreeMap<String, u32>,
) -> Result<(), String> {
    let s = b.img.stock();
    let a = model_addrs(b.img.model).shutter;
    let (
        tv_tbl_stock,
        tv_tbl_lit1,
        tv_flt_stock,
        tv_flt_lit,
        tv_scan1,
        tv_scan5,
        tv_dial_cmp30,
        ae_state,
        clk_state,
        img_state,
        cap_av_idx,
    ) = (
        a.tv_tbl_stock,
        a.tv_tbl_lit1,
        a.tv_flt_stock,
        a.tv_flt_lit,
        a.tv_scan1,
        a.tv_scan5,
        a.tv_dial_cmp30,
        a.ae_state,
        a.clk_state,
        a.img_state,
        a.cap_av_idx,
    );
    let nv_get_tv = b.sym("stock_nv_get_tv");
    let nv_set_tv = b.sym("stock_nv_set_tv");
    let nv_get_av = b.sym("stock_nv_get_av");
    let mech_fn = b.sym("stock_mech_shutter_exec");
    let roll_fn = b.sym("stock_rolling_shutter");
    let us_rows_fn = b.sym("stock_us_to_exp_rows");
    let row_pclk_fn = b.sym("stock_row_pclk");
    let iso_dgain_fn = b.sym("stock_fpga_iso_to_dgain");

    // 1. Static table identity: tv_tbl_ext[0..49] == stock tv_tbl_49, tv_float_tbl_ext[0..52] == stock tv_float_tbl
    let ext_tbl = b.img.u32(tv_tbl_lit1);
    let ext_flt = b.img.u32(tv_flt_lit);
    let tbl_prefix_eq = b.img.rd(ext_tbl, 49 * 20) == b.stock.rd(tv_tbl_stock, 49 * 20);
    let flt_prefix_eq = b.img.rd(ext_flt, 52 * 4) == b.stock.rd(tv_flt_stock, 52 * 4);
    let ext_last_id = b.img.u16(ext_tbl + 54 * 20 + 8);
    let ext_last_den = b.img.u32(ext_tbl + 54 * 20 + 16);
    let ext_flt_tail = [
        b.img.u32(ext_flt + 52 * 4),
        b.img.u32(ext_flt + 53 * 4),
        b.img.u32(ext_flt + 54 * 4),
    ];
    r.eq(
        (tbl_prefix_eq, flt_prefix_eq, ext_last_id, ext_last_den, ext_flt_tail),
        (true, true, 0x36, 8000, [0x394B_2FF5, 0x3921_4518, 0x3900_0000]),
        "Electronic shutter tables: tv_tbl_ext[0..49] & tv_float_tbl_ext[0..52] bit-identical to stock; extended through 0x36 (1/8000s)",
    );

    // 2. Emulated tv_idx_to_code (0xA00016BA), tv_idx_to_q16 (0xA00017D2), q16_to_tv_idx, ae_tv_to_q16, exif_tv_rat_hook
    let mut m = Machine::new(&b.img, 0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    let mut sw_bad = Vec::new();
    for idx in 0x00u32..=0x37 {
        let gc = m.call(0xA000_16BB, &[idx])?;
        let sc = ms.call(0xA000_16BB, &[idx])?;
        let gq = m.call(0xA000_17D3, &[idx])?;
        let sq = ms.call(0xA000_17D3, &[idx])?;
        let exp_c = if idx == 0x36 { 0xA0 } else { sc };
        let exp_q = if idx == 0x36 { 0x000D_0000 } else { sq };
        if gc != exp_c || gq != exp_q {
            sw_bad.push((idx, gc, exp_c, gq, exp_q));
        }
    }
    let q16_to_idx_fn = (tv_scan1 - 0x2A) | 1;
    let tv_to_q16_fn = (tv_scan5 - 0x24) | 1;
    let mut scan_rt = Vec::new();
    for idx in [0x00u32, 0x0F, 0x2E, 0x30, 0x31, 0x33, 0x35, 0x36] {
        let q = m.call(tv_to_q16_fn, &[idx])?;
        let back = m.call(q16_to_idx_fn, &[q])?;
        if back != idx {
            scan_rt.push((idx, q, back));
        }
    }
    let overflow_idx = m.call(q16_to_idx_fn, &[0x0010_0000])?;
    r.eq(
        (sw_bad, scan_rt, overflow_idx),
        (vec![], vec![], 0x36),
        "Electronic shutter codecs: tv_idx_to_code/q16 (0x36 -> 0xA0 / 0xD0000), q16<->idx round-trip 0..0x36, fixed fallback 0x36",
    );

    let exif_buf = SCRATCH + 0x100;
    let exif_fn = b.sym("exif_tv_rat_hook");
    let mut exif_got = Vec::new();
    for (code, exp_den) in [
        (0x90u32, 2000u32),
        (0x98, 4000),
        (0x9B, 5000),
        (0x9D, 6000),
        (0xA0, 8000),
    ] {
        m.cpu.w32(exif_buf, 0xFFFF_FFFF);
        m.cpu.w32(exif_buf + 4, 0x0000_00A5);
        m.call(exif_fn, &[code, exif_buf])?;
        let num = m.u16(exif_buf) as u32;
        let w4 = m.u32(exif_buf + 4);
        exif_got.push((code, num, w4 >> 8, w4 & 0xFF, exp_den));
    }
    r.check(
        exif_got.iter().all(|&(_, num, den, lo, exp_den)| num == 1 && den == exp_den && lo == 0xA5),
        format!("exif_tv_rat_hook writes exact 1/2000..1/8000 packed rationals while preserving low byte: {exif_got:?}"),
    );

    // 3. Mechanical & Electronic+Flash strict safety vs Electronic unlocked (clamp_tv, clamp_av, ae_max_tv, p_prog, dial_inc)
    let nv_em = addrs["shutter_type"];
    let clamp_tv_hk = b.sym("es_clamp_tv_by_av");
    let clamp_av_hk = b.sym("es_clamp_av_by_tv");
    let ae_max_hk = b.sym("es_ae_get_max_tv");
    let ae_p_hk = b.sym("es_ae_p_prog_tv");
    let dial_inc_fn = (tv_dial_cmp30 - 0x14) | 1;
    let tmp_va = SCRATCH + 0x200;

    // Mechanical (st=0, fl=1) and Electronic+Flash (st=1, fl=3) must preserve ALL stock mechanical blade caps!
    let mut mech_bad = Vec::new();
    for (st, fl) in [(0u32, 1u8), (1u32, 3u8)] {
        m.w8(nv_em, (st as u8) << 3);
        m.w8(s.flash_state, fl);
        m.w8(ae_state, 2); // A mode (stock clamp_tv_by_av returns 2 on upper clamp)
        for (av_id, exp_tv) in [(0u32, 0x000A_5555u32), (3, 0x000A_AAAA), (6, 0x000B_0000)] {
            m.cpu.w32(tmp_va, 0x000D_0000); // request 1/8000s
            let clamped = m.call(clamp_tv_hk, &[av_id, tmp_va])?;
            let got_tv = m.u32(tmp_va);
            if clamped != 2 || got_tv != exp_tv {
                mech_bad.push((st, fl, av_id, clamped, got_tv, exp_tv));
            }
        }
        m.w8(ae_state, 3); // S mode (stock clamp_av_by_tv enforces aperture floor in M=1 / S=3)
        m.cpu.w32(tmp_va, 0x0003_0000); // f/2.8
        let av_clamped = m.call(clamp_av_hk, &[0x30, tmp_va])?;
        if av_clamped != 1 || m.u32(tmp_va) != 0x0005_0000 {
            mech_bad.push((st, fl, 0x30, av_clamped, m.u32(tmp_va), 0x0005_0000));
        }
        let max1 = m.call(ae_max_hk, &[1])?;
        let max0 = m.call(ae_max_hk, &[0])?;
        if max1 != 0x000B_2AAA || max0 != 0x0013_2AAA {
            mech_bad.push((st, fl, 99, max1, max0, 0x000B_2AAA));
        }
        let ptv = m.call(ae_p_hk, &[7, 0, 0x0015_0000])?;
        if ptv > 0x000B_0000 {
            mech_bad.push((st, fl, 98, ptv, 0, 0x000B_0000));
        }
    }
    r.eq(
        mech_bad,
        vec![],
        "Electronic shutter safety: Mechanical & Electronic+Flash preserve exact stock leaf-blade limits (1/1250@f/2.8, 1/1600@f/4, 1/2000@f/5.6)",
    );

    // Electronic + flash off (st=1, fl=1): unlocks f/2.8..f/16 up to 1/8000s (0x36)
    m.w8(nv_em, 0x08);
    m.w8(s.flash_state, 1);
    m.w8(ae_state, 2); // A mode
    m.cpu.w32(tmp_va, 0x000D_0000);
    let es_ok_c = m.call(clamp_tv_hk, &[0, tmp_va])?;
    let es_ok_v = m.u32(tmp_va);
    m.cpu.w32(tmp_va, 0x000D_2AAA);
    let es_hi_c = m.call(clamp_tv_hk, &[0, tmp_va])?;
    let es_hi_v = m.u32(tmp_va);
    m.w8(ae_state, 3); // S mode
    m.cpu.w32(tmp_va, 0x0003_0000);
    let es_av_c = m.call(clamp_av_hk, &[0x36, tmp_va])?;
    let es_av_v = m.u32(tmp_va);
    let es_max1 = m.call(ae_max_hk, &[1])?;
    let es_max0 = m.call(ae_max_hk, &[0])?;
    let es_ptv20 = m.call(ae_p_hk, &[7, 0, 0x0014_0000])?;
    let es_ptv21 = m.call(ae_p_hk, &[7, 0, 0x0015_0000])?;
    r.eq(
        (es_ok_c, es_ok_v, es_hi_c, es_hi_v, es_av_c, es_av_v, es_max1, es_max0, es_ptv20, es_ptv21),
        (0, 0x000D_0000, 2, 0x000D_0000, 0, 0x0003_0000, 0x000D_2AAA, 0x0015_2AAA, 0x000C_0000, 0x000D_0000),
        "Electronic shutter mode: f/2.8 unlocked to 1/8000s (0xD0000), AE max=0xD2AAA/0x152AAA, P-mode EV20->1/4000, EV21->1/8000",
    );

    // Real ROM tv_dial_inc stepping through tv_dial_inc_hook + tv_float_tbl_ext
    let mut dm = Machine::new(&b.img, 0);
    dm.load_nv_defaults();
    dm.stub_on(b.sym("stock_ae_solve_ui"), |_| Some(0));
    dm.w8(s.flash_state, 1);
    // Mechanical: dial from 0x30 stays stuck at 0x30
    dm.w8(nv_em, 0x00);
    dm.call(nv_set_tv, &[0x30])?;
    dm.call(dial_inc_fn, &[])?;
    let dial_mech_30 = dm.call(nv_get_tv, &[])?;
    // Electronic: dial from 0x30 steps cleanly 0x31..0x36 and stops at 0x36
    dm.w8(nv_em, 0x08);
    let mut dial_es_seq = Vec::new();
    for _ in 0..8 {
        dm.call(dial_inc_fn, &[])?;
        dial_es_seq.push(dm.call(nv_get_tv, &[])?);
    }
    r.eq(
        (dial_mech_30, dial_es_seq),
        (0x30, vec![0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x36, 0x36]),
        "Real ROM tv_dial_inc: stops at 0x30 (1/2000s) in Mechanical, steps 0x31..0x36 (1/8000s) and stops at 0x36 in Electronic",
    );

    // 4. Two-Layer Mechanical Leaf-Shutter Safety Clamp
    // Layer 1a: toggling nv_set_shutter_type(0) immediately clamps 0x36 to 0x2E/0x2F/0x30 by Av (and leaves Bulb 0x37 untouched!)
    let mut l1_got = Vec::new();
    let cur_av = Rc::new(std::cell::Cell::new(0u32));
    {
        let ca = Rc::clone(&cur_av);
        dm.stub_on(nv_get_av, move |_| Some(ca.get()));
    }
    for (av, start_tv, exp_tv) in [
        (0u32, 0x36u32, 0x2Eu32),
        (3, 0x36, 0x2F),
        (6, 0x36, 0x30),
        (0, 0x37, 0x37),
    ] {
        cur_av.set(av);
        dm.w8(nv_em, 0x08);
        dm.w8(s.flash_state, 1);
        dm.call(nv_set_tv, &[start_tv])?;
        dm.call(b.sym("nv_set_shutter_type"), &[0])?;
        l1_got.push((av, start_tv, dm.call(nv_get_tv, &[])?, exp_tv));
    }
    // Layer 1b: hot-plugging flash while in Electronic 1/8000s @ f/2.8 -> ae_ui_enter_hook clamps to 0x2E immediately
    cur_av.set(0);
    dm.w8(nv_em, 0x08);
    dm.w8(s.flash_state, 1);
    dm.call(nv_set_tv, &[0x36])?;
    dm.w8(s.flash_state, 3); // flash attached!
    dm.call(b.sym("ae_ui_enter_hook"), &[])?;
    let flash_clamped = dm.call(nv_get_tv, &[])?;
    r.check(
        l1_got.iter().all(|&(_, _, got, exp)| got == exp) && flash_clamped == 0x2E,
        format!("Layer 1 mech safety clamp: nv_set_shutter_type(0)={l1_got:?}, flash hot-plug={flash_clamped:#x}"),
    );

    // Layer 2: mech_shutter_gate hard-clamps forged meta[0xF36] = 0xA0 before MechShutterExec
    let mut gm = Machine::new(&b.img, 0);
    gm.load_nv_defaults();
    let job_va = SCRATCH + 0x1000;
    let meta_a = SCRATCH + 0x2000;
    let meta_b = SCRATCH + 0x4000;
    gm.cpu.w32(job_va + 100, meta_a);
    let seen_mech_code = Rc::new(RefCell::new(Vec::<u8>::new()));
    {
        let sc = Rc::clone(&seen_mech_code);
        gm.stub_on(mech_fn | 1, move |cpu| {
            let meta = cpu.r32(cpu.r[0] + 100);
            sc.borrow_mut().push(cpu.r8(meta + 0xF36));
            Some(0)
        });
    }
    let mut l2_got = Vec::new();
    for (av, exp_code, exp_den, exp_us) in [
        (0u8, 0x8Bu8, 1250u32, 750u32),
        (3, 0x8D, 1600, 630),
        (6, 0x90, 2000, 490),
    ] {
        seen_mech_code.borrow_mut().clear();
        gm.w8(cap_av_idx, av);
        gm.w8(meta_a + 0xF36, 0xA0); // forged 1/8000s!
        gm.cpu.w32(meta_a + 0xF74, 0x0000_005A);
        gm.cpu.w32(meta_a + 0x48, 120);
        gm.call(b.sym("mech_shutter_gate"), &[job_va])?;
        let passed = seen_mech_code.borrow().first().copied().unwrap_or(0);
        let rat_den = gm.u32(meta_a + 0xF74) >> 8;
        let mirror_den = gm.u32(meta_a + 0xF4C) >> 8;
        let us = gm.u32(meta_a + 0x48);
        l2_got.push((
            av,
            passed == exp_code && rat_den == exp_den && mirror_den == exp_den && us == exp_us,
        ));
    }
    r.eq(
        l2_got,
        vec![(0, true), (3, true), (6, true)],
        "Layer 2 mech_shutter_gate: hard-clamps forged 1/8000s (0xA0) to 0x8B/0x8D/0x90 + refreshes EXIF & exp_us before MechShutterExec",
    );

    // 5. Sub-row ceil + per-shot burst-safe roll_ring + m5_dgain_hook / qv_dgain_hook photometric accuracy (< 0.005 EV)
    let us_rows_hk = b.sym("us_to_exp_rows_hook");
    let roll_wrap = b.sym("roll_shutter_wrap");
    let m5_dg_hk = b.sym("m5_dgain_hook");
    let qv_dg_hk = b.sym("qv_dgain_hook");
    let rows_out_va = SCRATCH + 0x500;
    let rgb_va = SCRATCH + 0x520;
    let stock_rgb_va = SCRATCH + 0x540;
    let stock_us_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let su = Rc::clone(&stock_us_calls);
        gm.stub_on(us_rows_fn | 1, move |cpu| {
            su.set(su.get() + 1);
            cpu.w32(cpu.r[0], 999);
            Some(0)
        });
    }
    // Cold-boot dirty-.bss guard: before shutter_boot_reset() (during WaitLVStabilization),
    // unzeroed payload .bss (0xFF) MUST NOT cause us_to_exp_rows_hook to dereference roll_active_meta!
    if let (Some(am), Some(mag)) = (
        b.syms.get("roll_active_meta"),
        b.syms.get("roll_active_magic"),
    ) {
        gm.cpu.w32(am.va(), 0xFFFF_FFFF);
        gm.cpu.w32(mag.va(), 0xFFFF_FFFF);
        gm.call(us_rows_hk, &[rows_out_va, 8000, 1])?;
        r.eq(
            (stock_us_calls.get(), gm.u32(rows_out_va)),
            (1, 999),
            "Cold-boot dirty-.bss safety: us_to_exp_rows_hook ignores 0xFFFFFFFF roll_active_meta before labels_boot()",
        );
        stock_us_calls.set(0);
    }
    gm.call(b.sym("shutter_boot_reset"), &[])?;
    // Initialize F20 64 MHz full-res still readout state so real ROM stock_row_pclk(1) returns 4521
    gm.w8(clk_state + 8, 1);
    gm.w8(img_state + 3, 0);
    gm.w8(img_state + 9, 1);
    let pclk1 = gm.call(row_pclk_fn | 1, &[1])?;
    // Live View call (roll_active_meta == NULL) delegates to stock_us_to_exp_rows
    gm.call(us_rows_hk, &[rows_out_va, 120, 1])?;
    let lv_delegated = (stock_us_calls.get(), gm.u32(rows_out_va));
    r.eq(
        (pclk1, lv_delegated),
        (4521, (1, 999)),
        "stock_row_pclk(1)==4521; us_to_exp_rows_hook delegates Live View (outside RollingShutter) to stock",
    );

    // Wire stock_rolling_shutter stub to invoke us_to_exp_rows_hook inside roll_shutter_wrap
    let stub_exp_us = Rc::new(std::cell::Cell::new(0u32));
    {
        let se = Rc::clone(&stub_exp_us);
        gm.stub_on(roll_fn | 1, move |cpu| {
            // Invoke us_to_exp_rows_hook(rows_out_va, exp_us, 1) directly from inside RollingShutter!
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
    let call_dgain_tramp = |mach: &mut Machine,
                            hk: u32,
                            meta_reg: usize,
                            meta_va: u32,
                            iso: u32|
     -> Result<[u16; 3], String> {
        let sp = STACK.1 - 0x400;
        mach.cpu.r[0] = rgb_va;
        mach.cpu.r[1] = iso;
        mach.cpu.r[meta_reg] = meta_va;
        mach.cpu.r[13] = sp;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(hk | 1);
        mach.cpu.run(END, 100_000)?;
        Ok([mach.u16(rgb_va), mach.u16(rgb_va + 2), mach.u16(rgb_va + 4)])
    };

    let speeds: &[(u8, u32, f64, u32)] = &[
        (0x88, 980, 976.5625, 14),
        (0x8B, 780, 775.09375, 11),
        (0x8D, 620, 615.203125, 9),
        (0x90, 490, 488.28125, 7),
        (0x93, 380, 387.546875, 6),
        (0x95, 320, 307.59375, 5),
        (0x98, 240, 244.140625, 4),
        (0x9B, 190, 193.78125, 3),
        (0x9D, 160, 153.796875, 3),
        (0xA0, 120, 122.078125, 2),
    ];
    let mut max_ev_err = 0.0f64;
    let mut dg_bad = Vec::new();
    for &(code, exp_us, target_us, exp_rows) in speeds {
        gm.w8(meta_a + 0xF36, code);
        gm.cpu.w32(job_va + 100, meta_a);
        stub_exp_us.set(exp_us);
        gm.call(roll_wrap, &[job_va])?;
        let got_rows = gm.u32(rows_out_va);
        if got_rows != exp_rows {
            dg_bad.push((code, 0u32, got_rows, exp_rows));
        }
        for &iso in &[50u32, 100, 400, 1600, 6400] {
            gm.call(iso_dgain_fn | 1, &[stock_rgb_va, iso])?;
            let stock_r = gm.u16(stock_rgb_va) as u32;
            let m5_rgb = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, iso)?;
            let qv_rgb = call_dgain_tramp(&mut gm, qv_dg_hk, 6, meta_a, iso)?;
            let exp_b = (((m5_rgb[0] as u32) + 1) >> 1) - 1;
            if m5_rgb != qv_rgb || m5_rgb[0] != m5_rgb[1] || m5_rgb[2] as u32 != exp_b {
                dg_bad.push((code, iso, m5_rgb[0] as u32, exp_b));
            }
            let act_us = (got_rows as f64) * (4521.0 / 64.0);
            let ratio = (act_us * (m5_rgb[0] as f64 + 1.0)) / (target_us * (stock_r as f64 + 1.0));
            let ev_err = ratio.log2().abs();
            if ev_err > max_ev_err {
                max_ev_err = ev_err;
            }
        }
    }
    r.check(
        dg_bad.is_empty() && max_ev_err < 0.005,
        format!("Sub-row ceil + FPGA DGAIN across 1/1000..1/8000s x ISO 50..6400: max error {max_ev_err:.5} EV (< 0.005 EV), bad={dg_bad:?}"),
    );

    // Burst-safe per-shot isolation: interleave meta_a (1/8000s) and meta_b (1/2000s), then clear meta_a via mech_shutter_gate
    gm.w8(meta_a + 0xF36, 0xA0);
    gm.cpu.w32(job_va + 100, meta_a);
    stub_exp_us.set(120);
    gm.call(roll_wrap, &[job_va])?;
    gm.w8(meta_b + 0xF36, 0x90);
    gm.cpu.w32(job_va + 100, meta_b);
    stub_exp_us.set(490);
    gm.call(roll_wrap, &[job_va])?;
    let burst_a = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    let burst_b = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_b, 400)?;
    // Now reuse meta_a in Mechanical mode -> mech_shutter_gate resets meta_a to 1.0x unscaled!
    gm.w8(cap_av_idx, 6);
    gm.w8(meta_a + 0xF36, 0x90);
    gm.cpu.w32(job_va + 100, meta_a);
    gm.call(b.sym("mech_shutter_gate"), &[job_va])?;
    let after_mech_a = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    gm.call(iso_dgain_fn | 1, &[stock_rgb_va, 400])?;
    let stock_400 = [
        gm.u16(stock_rgb_va),
        gm.u16(stock_rgb_va + 2),
        gm.u16(stock_rgb_va + 4),
    ];
    r.check(
        burst_a[0] < burst_b[0] && burst_b[0] < stock_400[0] && after_mech_a == stock_400,
        format!("Burst-safe roll_ring: meta_a(1/8000)={burst_a:?} < meta_b(1/2000)={burst_b:?} < stock={stock_400:?}; Mech reuse restores stock {after_mech_a:?}"),
    );

    Ok(())
}
