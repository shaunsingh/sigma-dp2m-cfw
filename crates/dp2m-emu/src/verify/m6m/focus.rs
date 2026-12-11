use std::cell::RefCell;
use std::rc::Rc;

use crate::machine::Machine;
use crate::stock;

use super::super::{Build, Report, read_rows_mach};

pub(super) fn check_af_limit(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let Some(af) = s.af_limit else {
        // DP3M ships with adjustable AF Limit Mode (Screen 0x1C) already unlocked in stock ROM
        r.eq(
            b.img.u32(0xA07E_FC98),
            0xA004_3109,
            "DP3M stock AF Limit Mode -> On poster untouched",
        );
        let mut m = b.mach(0);
        m.load_nv_defaults();
        r.eq(
            m.ui_string(658, 0)?.as_deref(),
            Some("0.226m/0.741ft"),
            "DP3M stock MFD sid 658 (0.226m/0.741ft) untouched",
        );
        return Ok(());
    };

    let nv_focus_mode = s.nv_block + 0x73;
    let nv_af_limit_en = s.nv_block + 0x85;
    let nv_custom_near = s.nv_block + 0x96;
    let nv_custom_far = s.nv_block + 0x98;

    r.eq(
        b.img.u32(af.menu_on_extra),
        af.screen_1c_poster,
        "AF Limit Mode -> On extra ptr targets stock Screen 0x1C poster",
    );
    r.eq(
        b.img.bl_target(af.near_hook),
        Some(b.sym("af_near_limit_hook")),
        "get_af_near_limit BL -> af_near_limit_hook",
    );
    r.eq(
        b.img.bl_target(af.far_hook),
        Some(b.sym("af_far_limit_hook")),
        "get_af_far_limit BL -> af_far_limit_hook",
    );

    // all 4 AF Limit NVRAM fields sit inside NV_CUR (NV_BLOCK+0x3C..+0xC8), so C1..C3/F1..F2 persist them
    let slot_range = (s.nv_block + 0x3C)..(s.nv_block + 0x3C + 0x8C);
    r.check(
        [
            nv_focus_mode,
            nv_af_limit_en,
            nv_custom_near,
            nv_custom_far + 1,
        ]
        .into_iter()
        .all(|a| slot_range.contains(&a)),
        "AF Limit NVRAM fields lie inside custom slot NV_CUR (+0x3C..+0xC8)",
    );

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let mfd = af.mfd_pulse;

    // focus mode != 1 (3=AF, 4=MF): returns stock (mfd, 0) regardless of NV custom bounds
    m.w16(nv_custom_near, (-349i16) as u16);
    m.w16(nv_custom_far, (-80i16) as u16);
    for (mode, label) in [(3u8, "AF"), (4, "MF")] {
        m.w8(nv_focus_mode, mode);
        let near = m.call(af.get_af_near, &[])? as i32;
        let far = m.call(af.get_af_far, &[])? as i32;
        r.eq(
            (near, far),
            (mfd, 0),
            format!("AF Limit inactive ({label}): stock bounds ({mfd}, 0)"),
        );
    }

    // focus mode == 1 (AF Limit active): valid, swapped, degenerate, and out-of-range mechanical MFD clamp cases
    m.w8(nv_focus_mode, 1);
    let cases = [
        (mfd as i16, 0i16, mfd, 0i32, "stock defaults (mfd..0)"),
        (-349, -80, -349, -80, "custom (-349..-80)"),
        (
            mfd as i16,
            (mfd + 1) as i16,
            mfd,
            mfd + 1,
            "closest stop pair (mfd..mfd+1)",
        ),
        (-80, 0, -80, 0, "furthest stop pair (-80..0)"),
        (
            -80,
            -357,
            -357,
            -80,
            "swapped near/far sorted to (-357..-80)",
        ),
        (
            -5000,
            -2000,
            mfd,
            mfd + 1,
            "corrupt below MFD clamped to (mfd..mfd+1)",
        ),
        (
            500,
            1000,
            -40,
            0,
            "corrupt above infinity clamped to (-40..0)",
        ),
        (
            -164,
            -164,
            -164,
            -163,
            "equal stops keep near < far (-164..-163)",
        ),
        (-10, -10, -40, -10, "above near cap clamped to (-40..-10)"),
    ];
    for (raw_n, raw_f, exp_n, exp_f, label) in cases {
        m.w16(nv_custom_near, raw_n as u16);
        m.w16(nv_custom_far, raw_f as u16);
        let near = m.call(af.get_af_near, &[])? as i32;
        let far = m.call(af.get_af_far, &[])? as i32;
        r.check(
            near == exp_n && far == exp_f && (mfd..=-40).contains(&near) && near < far && far <= 0,
            format!("AF Limit active {label}: got ({near}, {far}), expected ({exp_n}, {exp_f})"),
        );
    }
    Ok(())
}

pub(super) fn check_focusing(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let f = s.focus;
    let mut m = b.mach(0);
    m.load_nv_defaults();

    // 1. Shoot P5 (0x11) and MENU_FOCUSING (0x12F) layout
    let p4_ptr = m.menu_table(0x11)?;
    let p4 = read_rows_mach(&m, p4_ptr, 16);
    r.eq(p4.len(), 6, "Shoot P5 (0x11) retains exact 6 rows");
    let unmapped_sentinel = m.menu_table(0x114)?;
    r.check(
        p4.iter().any(|row| row.sid() == 355)
            && !p4.iter().any(|row| row.sid() == 354)
            && p4[5].extra() == (b.sym("focus_screen_open") | 1)
            && m.ui_string(p4[5].sid(), 0)?.as_deref() == Some("Focus Settings")
            && m.menu_table(p4[5].id())? == unmapped_sentinel,
        "Shoot P5 keeps Speed Priority AF in stock slot and places Focus Settings launcher at row 5",
    );
    let fm_ptr = m.menu_table(stock::MENU_FOCUSING)?;
    let fm = read_rows_mach(&m, fm_ptr, 16);
    let fm_sids: Vec<Option<String>> = fm
        .iter()
        .map(|row| m.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let fm_lens: Vec<usize> = fm
        .iter()
        .map(|row| {
            let ptr = m.menu_table(row.id())?;
            Ok(read_rows_mach(&m, ptr, 16).len())
        })
        .collect::<Result<_, String>>()?;
    r.eq(
        (
            fm.len(),
            fm_sids[0].as_deref(),
            fm_sids[1].as_deref(),
            fm_sids[2].as_deref(),
            fm_sids[3].as_deref(),
            fm_sids[4].as_deref(),
            fm_sids[5].as_deref(),
            fm_sids[6].as_deref(),
            fm_sids.get(7).and_then(|s| s.as_deref()),
            fm_lens,
        ),
        (
            8,
            Some("AF Limit Mode"),
            Some("Focus Ring Control"),
            Some("Auto Magnification"),
            Some("Focus Peaking Mode"),
            Some("MF Distance / DoF"),
            Some("AF-S Priority"),
            Some("Snap Focus"),
            Some("Focus Bracketing"),
            vec![2, 4, 5, 3, 2, 2, 9, 1],
        ),
        "MENU_FOCUSING (0x12F) has 8 rows (AF Limit Mode at row 0) with option counts [2, 4, 5, 3, 2, 2, 9, 1]",
    );

    // 1b. Grid Segment Display submenu (MENU_LV_OVERLAYS = 0x135, Screen 0x23)
    let ov_ptr = m.menu_table(stock::MENU_LV_OVERLAYS)?;
    let ov = read_rows_mach(&m, ov_ptr, 16);
    let ov_sids: Vec<Option<String>> = ov
        .iter()
        .map(|row| m.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let ov_lens: Vec<usize> = ov
        .iter()
        .map(|row| {
            let ptr = m.menu_table(row.id())?;
            Ok(read_rows_mach(&m, ptr, 16).len())
        })
        .collect::<Result<_, String>>()?;
    let ov_names: Vec<Option<&str>> = ov_sids.iter().map(|s| s.as_deref()).collect();
    r.eq(
        (ov.len(), ov_names, ov_lens),
        (
            6,
            vec![
                Some("Grid Lines"),
                Some("Aspect Mask"),
                Some("Electronic Level"),
                Some("Focus Peaking"),
                Some("Exposure Assist"),
                Some("Center Mark"),
            ],
            vec![8, 7, 2, 2, 5, 3],
        ),
        "Grid Segment Display submenu (0x135) has 6 overlay toggle/selector rows",
    );
    let lvs_ptr = m.menu_table(stock::MENU_LV_SETTINGS)?;
    let lvs = read_rows_mach(&m, lvs_ptr, 16);
    let lvs_sids: Vec<Option<String>> = lvs
        .iter()
        .map(|row| m.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let lvs_lens: Vec<usize> = lvs
        .iter()
        .map(|row| {
            let ptr = m.menu_table(row.id())?;
            Ok(read_rows_mach(&m, ptr, 16).len())
        })
        .collect::<Result<_, String>>()?;
    let lvs_names: Vec<Option<&str>> = lvs_sids.iter().map(|s| s.as_deref()).collect();
    r.eq(
        (lvs.len(), lvs_names, lvs_lens),
        (
            6,
            vec![
                Some("Outer Frame"),
                Some("Zebra Pattern Level"),
                Some("Zebra Pattern Color"),
                Some("Focus Peaking Level"),
                Some("Focus Peaking Color"),
                Some("Night Vision LV"),
            ],
            vec![2, 5, 4, 4, 4, 4],
        ),
        "Live View settings submenu (0x18C) has 6 overlay config rows",
    );
    // Focus Peaking On/Off preserves Focus Peaking Level
    m.call(b.sym("iq_set_peak_level"), &[2])?; // High
    m.call(b.sym("iq_set_peaking_on"), &[0])?; // Off
    let pk_off = (m.call(b.sym("iq_peaking_on"), &[])?, m.call(b.sym("iq_get_peak_level"), &[])?, m.call(b.sym("iq_get_peaking"), &[])?);
    m.call(b.sym("iq_set_peaking_on"), &[1])?; // On
    let pk_on = (m.call(b.sym("iq_peaking_on"), &[])?, m.call(b.sym("iq_get_peak_level"), &[])?, m.call(b.sym("iq_get_peaking"), &[])?);
    m.call(b.sym("iq_set_peaking_on"), &[0])?;
    r.eq((pk_off, pk_on), ((0, 2, 0), (1, 2, 3)), "Focus Peaking On/Off toggle preserves chosen Focus Peaking Level");

    // 1c. OK Shortcut factory default -> Magnify (0x0006)
    r.eq(
        (
            b.stock.u16(s.nv_defaults + 0x100),
            b.img.u16(s.nv_defaults + 0x100),
        ),
        (0x0000, 0x0006),
        "NV_DEFAULTS + 0x100 (OK Shortcut) patched from None (0) to Magnify (6)",
    );

    // 2. qs_sanitize_nv handles erased NOR 0xFF and out-of-range mf_enlarge / zebralvl
    let san = b.sym("qs_sanitize_nv");
    let nv_zebralvl = s.nv_peaksens + 1;
    m.w8(s.nv_peakcol, 0xFF);
    m.w8(s.nv_peaksens, 0xFF);
    m.w8(nv_zebralvl, 0xFF);
    m.call(san, &[s.nv_block])?;
    r.eq(
        (m.u8(s.nv_peakcol), m.u8(s.nv_peaksens), m.u8(nv_zebralvl)),
        (0, 0, 0),
        "qs_sanitize_nv clears 0xFF in NV_PEAKCOL, NV_PEAKSENS, and NV_ZEBRALVL",
    );
    m.w8(s.nv_peakcol, (2 << 6) | (3 << 4) | 3);
    m.w8(s.nv_peaksens, (1 << 6) | (1 << 5) | (6 << 2) | 2);
    m.w8(nv_zebralvl, (1 << 5) | (2 << 3) | 6);
    m.call(san, &[s.nv_block])?;
    r.eq(
        (m.u8(s.nv_peakcol), m.u8(s.nv_peaksens), m.u8(nv_zebralvl)),
        ((2 << 6) | 3, (1 << 6) | (1 << 5) | 2, (1 << 5) | (2 << 3)),
        "qs_sanitize_nv clears OOB peak_mode=3, mf_enlarge=6, & zebralvl=6 while preserving packed neighbor fields",
    );
    m.w8(s.nv_peakcol, 0);
    m.w8(s.nv_peaksens, 0);
    m.w8(nv_zebralvl, 0);

    // 3. Auto Magnification hooks (#1): gate, ev3 decoupling, 3s/5s countdown, Hold, S1 exit
    let focus_sym = b.sym_info("focus_state");
    let reset = |m: &mut Machine| m.cpu.fill_bytes(focus_sym.va(), 0, focus_sym.size as usize);
    let gate = b.sym("focus_auto_enlarge_gate");
    let ev3 = b.sym("focus_mf_idle_ev3_hook");
    let tick = b.sym("focus_mf_tick_hook");
    let set_enlarge = b.sym("nv_set_mf_enlarge");

    let s1_held = Rc::new(std::cell::Cell::new(0u32));
    let fmode = Rc::new(std::cell::Cell::new(4u32)); // 4 = pure MF, 3 = AF
    let posts = Rc::new(RefCell::new(Vec::<(u32, u32, u32, u32)>::new()));
    {
        let c = Rc::clone(&s1_held);
        m.stub_on(b.sym("stock_s1_half_pressed"), move |_| Some(c.get()));
    }
    {
        let c = Rc::clone(&fmode);
        m.stub_on(b.sym("stock_get_focus_mode"), move |_| Some(c.get()));
    }
    {
        let p = Rc::clone(&posts);
        m.stub_on(b.sym("stock_mf_spot_post"), move |cpu| {
            p.borrow_mut()
                .push((cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3]));
            Some(0)
        });
    }
    m.stub_on(b.sym("stock_mf_tick_mode"), |_| Some(1));

    reset(&mut m);
    m.call(set_enlarge, &[0])?;
    r.eq(
        m.call(gate, &[])?,
        0,
        "Auto Magnification Off: ring turn does not auto-enlarge in MF",
    );
    s1_held.set(1);
    r.eq(
        m.call(gate, &[])?,
        1,
        "Auto Magnification Off: S1 half-press still passes stock gate",
    );
    s1_held.set(0);

    m.call(set_enlarge, &[1])?; // 1s
    fmode.set(3); // AF
    r.eq(
        m.call(gate, &[])?,
        0,
        "Auto Magnification 1s: does not trigger in AF",
    );
    fmode.set(4); // MF

    // exact Sigma fp v5.0 durations: 1s (33 ticks), 2s (67 ticks), 5s (167 ticks) @ 30ms; stock 1.35s ev3 suppressed
    for (mode, exp_ticks, lbl) in [
        (1u32, 33u32, "1s"),
        (2u32, 67u32, "2s"),
        (3u32, 167u32, "5s"),
    ] {
        reset(&mut m);
        m.call(set_enlarge, &[mode])?;
        r.eq(
            m.call(gate, &[])?,
            1,
            format!("Auto Magnification {lbl}: arms auto-enlarge in pure MF"),
        );
        m.w8(f.mf_spot_state, 2);
        posts.borrow_mut().clear();
        for t in 1..exp_ticks {
            if t == 45 {
                // stock 1.35s motor sleep fires ev3 at tick 45 -> suppressed while tick hook owns duration
                m.call(ev3, &[3, 2, 0, 0])?;
            }
            m.call(tick, &[0])?;
        }
        r.eq(
            posts.borrow().len(),
            0,
            format!(
                "Auto Magnification {lbl}: still magnified at tick {}",
                exp_ticks - 1
            ),
        );
        m.call(tick, &[0])?;
        r.eq(
            posts.borrow().clone(),
            vec![(3, 2, 0, 0)],
            format!("Auto Magnification {lbl}: posts ev3 on exact tick {exp_ticks}"),
        );
    }

    // ring re-turn resets idle counter; S1 half-press exit (state != 2) clears state cleanly; Hold never auto-exits
    reset(&mut m);
    m.call(set_enlarge, &[2])?; // 2s = 67 ticks
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    for _ in 0..50 {
        m.call(tick, &[0])?;
    }
    m.call(tick, &[2])?; // ring moved -> reset idle tick counter to 0
    for _ in 0..66 {
        m.call(tick, &[0])?;
    }
    r.eq(
        posts.borrow().len(),
        0,
        "Auto Magnification: ring movement resets 2s idle counter",
    );
    m.w8(f.mf_spot_state, 4); // exited via S1 half-press
    for _ in 0..80 {
        m.call(tick, &[0])?;
    }
    r.eq(
        posts.borrow().len(),
        0,
        "Auto Magnification: exiting State 2 (S1 half-press) clears countdown without spurious ev3",
    );

    reset(&mut m);
    m.call(set_enlarge, &[4])?; // Hold
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(ev3, &[3, 2, 0, 0])?;
    for _ in 0..200 {
        m.call(tick, &[0])?;
    }
    r.eq(
        posts.borrow().len(),
        0,
        "Auto Magnification Hold: stays magnified across 200 idle ticks",
    );

    // State 2 OK (ev2) and S1 half-press down (ev4) exit pure-MF auto-magnification immediately, no-op in stock AF+MF
    let exit_hook = b.sym("focus_mf_spot_exit_hook");
    let st2_ev2_slot = b.img.u32(f.mf_spot_st2_ev2);
    let st2_ev4_slot = b.img.u32(f.mf_spot_st2_ev4);
    r.eq(
        (st2_ev2_slot, st2_ev4_slot),
        (exit_hook | 1, exit_hook | 1),
        "MF_Spot_Task State 2 ev2 (OK) and ev4 (S1 down) slots point to focus_mf_spot_exit_hook",
    );
    let st2_ev3_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let c = Rc::clone(&st2_ev3_calls);
        m.stub_on(f.mf_spot_st2_ev3, move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    // OK press (ev2) during active Hold auto-magnification exits via stock st2_ev3 and clears g_auto_enlarged
    m.call(st2_ev2_slot & !1, &[])?;
    r.eq(
        st2_ev3_calls.get(),
        1,
        "Auto Magnification: OK (ev2) exits immediately via stock st2_ev3",
    );
    m.call(st2_ev2_slot & !1, &[])?;
    r.eq(
        st2_ev3_calls.get(),
        1,
        "Auto Magnification: OK (ev2) after exit is a no-op (g_auto_enlarged cleared)",
    );

    // S1 half-press down (ev4) during active auto-magnification exits via stock st2_ev3 and clears g_auto_enlarged
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    m.call(st2_ev4_slot & !1, &[])?;
    r.eq(
        st2_ev3_calls.get(),
        2,
        "Auto Magnification: S1 half-press down (ev4) exits immediately via stock st2_ev3",
    );
    m.call(st2_ev4_slot & !1, &[])?;
    r.eq(
        st2_ev3_calls.get(),
        2,
        "Auto Magnification: S1 down (ev4) after exit is a no-op (g_auto_enlarged cleared)",
    );

    // AF modes (3=AF, 1=AF Limit, and any non-MF value): Auto Magnification never arms; the gate stays stock
    // (S1 held passes, so AF+MF keeps its S1-held loupe)
    let mut af_bad = Vec::new();
    for fm in [0u32, 1, 2, 3] {
        fmode.set(fm);
        for s1 in [0u32, 1] {
            s1_held.set(s1);
            for mode in 0u32..=4 {
                reset(&mut m);
                m.call(set_enlarge, &[mode])?;
                let got = m.call(gate, &[])?;
                let armed = m.u8(focus_sym.va());
                if got != s1 || armed != 0 {
                    af_bad.push((fm, s1, mode, got, armed));
                }
            }
        }
    }
    r.eq(
        af_bad,
        vec![],
        "Auto Magnification: never arms in AF/AF-Limit (mode 0..=4); gate returns stock S1 state",
    );
    // confirm g_auto_enlarged was not armed in AF+MF (ev2/ev4 remain no-ops and ev3 passes through to stock)
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(st2_ev2_slot & !1, &[])?;
    m.call(st2_ev4_slot & !1, &[])?;
    m.call(ev3, &[3, 2, 0, 0])?;
    r.eq(
        (st2_ev3_calls.get(), posts.borrow().clone()),
        (2, vec![(3, 2, 0, 0)]),
        "Auto Magnification in AF+MF: g_auto_enlarged stays clear (ev2/ev4 no-ops, ev3 passes through)",
    );

    // MF (focus_mode == 4) with Auto-Mag Off + S1 held: passes stock gate without arming g_auto_enlarged
    fmode.set(4);
    s1_held.set(1);
    reset(&mut m);
    m.call(set_enlarge, &[0])?;
    r.eq(
        m.call(gate, &[])?,
        1,
        "MF with Auto-Mag Off + S1 held: passes stock gate without arming g_auto_enlarged",
    );
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(st2_ev2_slot & !1, &[])?;
    m.call(st2_ev4_slot & !1, &[])?;
    m.call(ev3, &[3, 2, 0, 0])?;
    r.eq(
        (st2_ev3_calls.get(), posts.borrow().clone()),
        (2, vec![(3, 2, 0, 0)]),
        "MF with Auto-Mag Off + S1 held: ev2/ev4 are no-ops and stock 1.35s ev3 passes through",
    );

    // MF (focus_mode == 4) with Auto-Mag 2s + S1 held: still arms g_auto_enlarged and honors exact duration
    reset(&mut m);
    m.call(set_enlarge, &[2])?; // 2s = 67 ticks
    r.eq(
        m.call(gate, &[])?,
        1,
        "MF with Auto-Mag 2s + S1 held: arms g_auto_enlarged",
    );
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    for t in 1..67u32 {
        if t == 45 {
            m.call(ev3, &[3, 2, 0, 0])?;
        }
        m.call(tick, &[0])?;
    }
    r.eq(
        posts.borrow().len(),
        0,
        "MF with Auto-Mag 2s + S1 held: suppresses stock 1.35s ev3 and holds to tick 66",
    );
    m.call(tick, &[0])?;
    r.eq(
        posts.borrow().clone(),
        vec![(3, 2, 0, 0)],
        "MF with Auto-Mag 2s + S1 held: exits on exact tick 67",
    );
    s1_held.set(0);
    fmode.set(4);
    m.call(set_enlarge, &[0])?;

    // 4. Linear Focus Ring hooks (#2): Standard delegation, atomic SVC #7/#6 drain, pure-MF deadband bypass, clamping
    let ring_open = b.sym("focus_ring_open_hook");
    let ring_clr = b.sym("focus_ring_clear_hook");
    let ring_get = b.sym("focus_ring_drain_count");
    let deadband = b.sym("focus_deadband_gate");
    let move_mf = b.sym("focus_move_mf_hook");
    let set_ring = b.sym("nv_set_focus_ring");

    let stock_calls = Rc::new(RefCell::new((
        0u32,
        0u32,
        0u32,
        0u32,
        Vec::<i32>::new(),
        Vec::<(u32, u32, u32)>::new(),
    )));
    let cur_pos = Rc::new(std::cell::Cell::new(0i32));
    {
        // a ring re-open leaves a stray +-1 in the count on hardware (issue #12)
        let c = Rc::clone(&stock_calls);
        let cnt = f.mf_ring_count;
        m.stub_on(b.sym("stock_mf_ring_open"), move |cpu| {
            c.borrow_mut().0 += 1;
            cpu.w32(cnt, 1);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&stock_calls);
        m.stub_on(b.sym("stock_mf_ring_clear"), move |_| {
            c.borrow_mut().1 += 1;
            Some(0)
        });
    }
    {
        let c = Rc::clone(&stock_calls);
        m.stub_on(b.sym("stock_mf_ring_get"), move |_| {
            c.borrow_mut().2 += 1;
            Some(7)
        });
    }
    {
        let c = Rc::clone(&stock_calls);
        m.stub_on(b.sym("stock_mf_afmf_guard"), move |_| {
            c.borrow_mut().3 += 1;
            Some(1)
        });
    }
    {
        let c = Rc::clone(&stock_calls);
        m.stub_on(b.sym("stock_afif_move_mf"), move |cpu| {
            c.borrow_mut().4.push(cpu.r[0] as i32);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&stock_calls);
        let p = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_afif_move_relative"), move |cpu| {
            let (dir, mag, wait) = (cpu.r[0], cpu.r[1], cpu.r[2]);
            c.borrow_mut().5.push((dir, mag, wait));
            let signed = if dir == 1 { mag as i32 } else { -(mag as i32) };
            p.set(p.get() + signed);
            Some(0)
        });
    }
    {
        let p = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_focus_get_pos"), move |_| Some(p.get() as u32));
    }

    // Standard (0): delegates 100% to stock
    m.call(set_ring, &[0])?;
    m.call(ring_clr, &[])?;
    let g_stock = m.call(ring_get, &[])?;
    let db_stock = m.call(deadband, &[])?;
    m.call(move_mf, &[5])?;
    r.eq(
        (
            stock_calls.borrow().1,
            stock_calls.borrow().2,
            g_stock,
            db_stock,
            stock_calls.borrow().4.clone(),
        ),
        (1, 1, 7, 1, vec![5]),
        "Focus Ring Standard (0): delegates clear/get/deadband/move to stock",
    );

    // Linear Fast/Med/Fine (1..3): open zeroes stale count, clear is no-op, drain atomically swaps to 0, pure-MF bypasses deadband
    m.call(set_ring, &[2])?; // Linear Med
    m.w32(f.mf_ring_count, 42);
    m.call(ring_open, &[])?;
    r.eq(
        (m.u32(f.mf_ring_count), stock_calls.borrow().0),
        (0, 1),
        "focus_ring_open_hook zeroes the count after stock open (stale and re-open stray counts dropped)",
    );
    m.w32(f.mf_ring_count, (-13i32) as u32);
    let clr_before = stock_calls.borrow().1;
    m.call(ring_clr, &[])?;
    r.eq(
        (stock_calls.borrow().1, m.u32(f.mf_ring_count) as i32),
        (clr_before, -13),
        "Linear focus_ring_clear_hook preserves queued ticks",
    );
    let drained = m.call(ring_get, &[])? as i32;
    r.eq(
        (drained, m.u32(f.mf_ring_count)),
        (-13, 0),
        "Linear focus_ring_drain_count atomically drains count via SVC #7/#6",
    );

    fmode.set(4); // pure MF -> deadband bypassed
    let db_mf = m.call(deadband, &[])?;
    fmode.set(3); // AF+MF -> stock 4-tick deadband preserved
    let db_af = m.call(deadband, &[])?;
    r.eq(
        (db_mf, db_af),
        (0, 1),
        "Linear focus_deadband_gate bypasses deadband in pure MF and preserves it in AF+MF",
    );

    // Velocity independence & exact hard-stop clamping across Fast/Med/Fine
    for (mode, k, lbl) in [
        (1u32, f.k_fast, "Fast"),
        (2u32, f.k_med, "Med"),
        (3u32, f.k_fine, "Fine"),
    ] {
        m.call(set_ring, &[mode])?;
        cur_pos.set(-200);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[6])?; // burst of +6 ticks
        let pos_burst = cur_pos.get();
        cur_pos.set(-200);
        for _ in 0..6 {
            m.call(move_mf, &[1])?;
        } // 6 single ticks
        let pos_split = cur_pos.get();
        r.eq(
            (pos_burst, pos_split),
            (-200 + 6 * k, -200 + 6 * k),
            format!("Linear {lbl}: burst +6 == 6x(+1) = {:+} pulses", 6 * k),
        );

        // negative direction + hard near clamp
        cur_pos.set(f.hard_near + 3);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[(-10i32) as u32])?;
        r.eq(
            (cur_pos.get(), stock_calls.borrow().5.clone()),
            (f.hard_near, vec![(2, 3, 1)]),
            format!(
                "Linear {lbl}: clamps cleanly at hard_near ({})",
                f.hard_near
            ),
        );
        // already at hard near -> zero-pulse move skipped
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[(-10i32) as u32])?;
        r.eq(
            stock_calls.borrow().5.len(),
            0,
            format!("Linear {lbl}: skips redundant move at hard_near"),
        );

        // positive direction + hard far clamp (avoids stock ROM Focus_ClampMove bug)
        cur_pos.set(f.hard_far - 2);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[10])?;
        r.eq(
            (cur_pos.get(), stock_calls.borrow().5.clone()),
            (f.hard_far, vec![(1, 2, 1)]),
            format!("Linear {lbl}: clamps cleanly at hard_far ({})", f.hard_far),
        );
    }
    m.call(set_ring, &[0])?;

    // 5. Focus Peaking Mode: Always (0), MF Only (1), Zoom Only (2)
    let grid_hook = b.sym("grid_draw_hook");
    let lv_planes = b.sym("lv_planes");
    let set_pm = b.sym("nv_set_peak_mode");
    let y_plane = 0xA260_0000u32;
    let mut y_data = vec![20u8; 640 * 424];
    for row in 100..140usize {
        for col in 160..320usize {
            y_data[row * 640 + col] = if (col & 4) == 0 { 230 } else { 20 };
        }
    }
    m.wr(y_plane, &y_data);
    m.w32(lv_planes, y_plane);
    m.w32(lv_planes + 4, y_plane);
    m.w32(lv_planes + 8, y_plane);
    m.w32(lv_planes + 12, 1);
    m.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
    m.stub_on(b.sym("stock_lv_active"), |_| Some(1));
    m.stub_on(b.sym("stock_flush_rect"), |_| Some(0));
    m.stub_on(b.sym("stock_grid_draw"), |_| Some(0));
    m.call(b.sym("iq_set_peaking"), &[2])?; // Focus Peaking Medium

    let count_argb_nz = |m: &Machine| -> usize {
        m.rd(stock::ARGB_FB, 640 * 424 * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|&&px| px != [0, 0])
            .count()
    };

    // Always (0) in AF -> draws peaking
    m.call(set_pm, &[0])?;
    fmode.set(3);
    m.w8(s.mf_spot_active, 0);
    m.call(grid_hook, &[0])?;
    let nz_always_af = count_argb_nz(&m);
    r.check(
        nz_always_af > 100,
        format!("Peaking Display Always in AF renders peaking ({nz_always_af} px)"),
    );

    // MF Only (1) in AF -> cleanly clears previous peaking to 0 px
    m.call(set_pm, &[1])?;
    m.call(grid_hook, &[0])?;
    let nz_mfonly_af = count_argb_nz(&m);
    r.eq(
        nz_mfonly_af,
        0,
        "Peaking Display MF Only in AF clears and hides peaking (0 px)",
    );

    // MF Only (1) in pure MF -> renders peaking
    fmode.set(4);
    m.call(grid_hook, &[0])?;
    let nz_mfonly_mf = count_argb_nz(&m);
    r.check(
        nz_mfonly_mf > 100,
        format!("Peaking Display MF Only in pure MF renders peaking ({nz_mfonly_mf} px)"),
    );

    // MF Only (1) in AF+MF magnification (MF_SPOT_ACTIVE=1) -> renders peaking
    fmode.set(3);
    m.w8(s.mf_spot_active, 1);
    m.call(grid_hook, &[0])?;
    let nz_mfonly_afmf = count_argb_nz(&m);
    r.check(
        nz_mfonly_afmf > 100,
        format!(
            "Peaking Display MF Only during AF+MF magnify renders peaking ({nz_mfonly_afmf} px)"
        ),
    );

    // Zoom Only (2): suppressed at 1x even in pure MF, active during magnified loupe (MF_SPOT_ACTIVE=1)
    m.call(set_pm, &[2])?;
    m.w8(s.mf_spot_active, 0);
    m.w8(s.zoom_active, 0);
    fmode.set(4);
    m.call(grid_hook, &[0])?;
    let nz_zoom_mf1x = count_argb_nz(&m);
    fmode.set(3);
    m.call(grid_hook, &[0])?;
    let nz_zoom_af1x = count_argb_nz(&m);
    fmode.set(4);
    m.w8(s.mf_spot_active, 1);
    m.call(grid_hook, &[0])?;
    let nz_zoom_loupe = count_argb_nz(&m);
    m.w8(s.mf_spot_active, 0);
    m.call(set_pm, &[0])?;
    r.check(
        nz_zoom_mf1x == 0 && nz_zoom_af1x == 0 && nz_zoom_loupe > 100,
        format!(
            "Focus Peaking Zoom Only: 1x MF={nz_zoom_mf1x} px, 1x AF={nz_zoom_af1x} px, loupe={nz_zoom_loupe} px"
        ),
    );

    // 6. Live Numeric MF Distance & DoF HUD (widget 0x07)
    let key_hook = b.sym("focus_wid07_key_hook");
    let clr_hook = b.sym("focus_wid07_clear_hook");
    let draw_hook = b.sym("focus_wid07_draw_hook");
    let set_dof = b.sym("iq_set_mf_dof");
    r.eq(
        (
            b.img.u32(f.wid07_key_site),
            b.img.u32(f.wid07_clr_site),
            b.img.bl_target(f.wid07_draw_hook),
        ),
        (key_hook | 1, clr_hook | 1, Some(draw_hook)),
        "widget 0x07 key/clear/draw hooks wired to focus_wid07_*_hook",
    );

    // Unstubbed real-ROM stock_get_lv_av check: must read *(u32*)lv_av_ram >> 16 across 0..15
    let lv_av_sym = b.sym("stock_get_lv_av");
    let saved_av = m.u32(f.lv_av_ram);
    let mut bad_av = Vec::new();
    for av in 0..16u32 {
        m.w32(f.lv_av_ram, av << 16);
        let got = m.call(lv_av_sym, &[])?;
        if got != av {
            bad_av.push((av, got));
        }
    }
    m.w32(f.lv_av_ram, saved_av);
    r.eq(
        bad_av,
        vec![],
        "unstubbed real-ROM stock_get_lv_av reads *(u32*)lv_av_ram >> 16 across 0..15",
    );

    let lv_av = Rc::new(std::cell::Cell::new(0u32)); // 0 = f/2.8, 15 = f/16
    let mf_unit = Rc::new(std::cell::Cell::new(0u32)); // 0 = m, 1 = ft
    let dist_f64 = Rc::new(std::cell::Cell::new(1200.0f64));
    let bar_draws = Rc::new(std::cell::Cell::new(0u32));
    let clr_calls = Rc::new(std::cell::Cell::new(0u32));
    let rect_clears = Rc::new(RefCell::new(Vec::<(u16, u16, u16, u16)>::new()));
    let drawn_texts = Rc::new(RefCell::new(Vec::<String>::new()));

    m.stub_on(b.sym("stock_wid07_key"), |_| Some(0x0012_3456));
    {
        let c = Rc::clone(&clr_calls);
        m.stub_on(b.sym("stock_wid07_clear"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&bar_draws);
        m.stub_on(b.sym("stock_wid07_mf_bar_draw"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&lv_av);
        m.stub_on(b.sym("stock_get_lv_av"), move |_| Some(c.get()));
    }
    {
        let c = Rc::clone(&mf_unit);
        m.stub_on(b.sym("stock_mf_unit_get"), move |_| Some(c.get()));
    }
    {
        let d = Rc::clone(&dist_f64);
        // Big-endian ARM AAPCS double return: r0 = high word, r1 = low word; exercises real stock_d2i via focus_dist_mm
        m.stub_on(b.sym("stock_lens_dist_mm_f64"), move |cpu| {
            let bits = d.get().to_bits();
            cpu.r[0] = (bits >> 32) as u32;
            cpu.r[1] = bits as u32;
            Some(cpu.r[0])
        });
    }
    {
        let rc = Rc::clone(&rect_clears);
        m.stub_on(b.sym("stock_osd_rect"), move |cpu| {
            let p = cpu.r[0];
            let x = cpu.r16_be(p);
            let y = cpu.r16_be(p + 2);
            let w = cpu.r16_be(p + 4);
            let h = cpu.r16_be(p + 6);
            rc.borrow_mut().push((x, y, w, h));
            Some(0)
        });
    }
    {
        let dt = Rc::clone(&drawn_texts);
        m.stub_on(b.sym("stock_text"), move |cpu| {
            let mut s = String::new();
            for ptr in (cpu.r[1]..).take(48) {
                let ch = cpu.r8(ptr);
                if ch == 0 {
                    break;
                }
                s.push(ch as char);
            }
            dt.borrow_mut().push(s);
            Some(0)
        });
    }

    // key_hook invalidates on aperture change and mf_dof toggle
    m.call(set_dof, &[0])?;
    lv_av.set(0);
    let k0 = m.call(key_hook, &[])?;
    lv_av.set(9); // f/8
    let k_av = m.call(key_hook, &[])?;
    m.call(set_dof, &[1])?;
    let k_off = m.call(key_hook, &[])?;
    r.check(
        k0 != k_av && k_av != k_off,
        "focus_wid07_key_hook invalidates cache on aperture and MF DoF toggle",
    );

    // clear_hook clears dof_rect and delegates to stock_wid07_clear
    rect_clears.borrow_mut().clear();
    m.call(clr_hook, &[])?;
    r.eq(
        (clr_calls.get(), rect_clears.borrow().clone()),
        (1, vec![(100, 352, 440, 28)]),
        "focus_wid07_clear_hook wipes dof_rect transparently and calls stock_wid07_clear",
    );

    // draw_hook with MF DoF Off (1): draws stock bar, wipes dof_rect, emits no text
    drawn_texts.borrow_mut().clear();
    m.call(draw_hook, &[])?;
    r.eq(
        (bar_draws.get(), drawn_texts.borrow().len()),
        (1, 0),
        "MF DoF Off: draws stock bar and emits no DoF text",
    );

    // draw_hook with MF DoF On (0): metric mid, metric INF, feet mid, aperture f/16 DoF widening
    m.call(set_dof, &[0])?;
    lv_av.set(0); // f/2.8
    mf_unit.set(0); // m
    dist_f64.set(1200.0);
    drawn_texts.borrow_mut().clear();
    m.call(draw_hook, &[])?;
    let txt_m_f28 = drawn_texts.borrow().last().cloned().unwrap_or_default();

    lv_av.set(15); // f/16
    m.call(draw_hook, &[])?;
    let txt_m_f16 = drawn_texts.borrow().last().cloned().unwrap_or_default();

    lv_av.set(0);
    dist_f64.set(150_000.0); // INF
    m.call(draw_hook, &[])?;
    let txt_m_inf = drawn_texts.borrow().last().cloned().unwrap_or_default();

    mf_unit.set(1); // ft
    dist_f64.set(1200.0);
    m.call(draw_hook, &[])?;
    let txt_ft = drawn_texts.borrow().last().cloned().unwrap_or_default();

    r.check(
        txt_m_f28.starts_with("1.20m [")
            && txt_m_f28.ends_with(']')
            && txt_m_f16.starts_with("1.20m [")
            && txt_m_f16 != txt_m_f28
            && txt_m_inf.starts_with("INF [")
            && txt_m_inf.ends_with("-INF]")
            && txt_ft.starts_with("3.9ft [")
            && txt_ft.ends_with("ft]"),
        format!("MF Distance/DoF HUD formats m/f2.8={txt_m_f28:?} m/f16={txt_m_f16:?} inf={txt_m_inf:?} ft={txt_ft:?}"),
    );

    // 7. AF-S Priority (Release vs Focus)
    let rls_hook = b.sym("focus_rls_ready_hook");
    let set_afp = b.sym("nv_set_af_priority");
    r.eq(
        b.img.bl_target(f.s2_rls_hook),
        Some(rls_hook),
        "S2 release-ready call site BL -> focus_rls_ready_hook",
    );
    let stock_rls = Rc::new(std::cell::Cell::new(1u32));
    let af_res = Rc::new(std::cell::Cell::new(0u32));
    {
        let c = Rc::clone(&stock_rls);
        m.stub_on(b.sym("stock_rls_ready"), move |_| Some(c.get()));
    }
    {
        let c = Rc::clone(&af_res);
        m.stub_on(b.sym("stock_af_get_result"), move |_| Some(c.get()));
    }

    fmode.set(3); // AF-S
    m.call(set_afp, &[0])?; // Release priority (default)
    af_res.set(0);
    let r_rel_nolock = m.call(rls_hook, &[0])?;
    m.call(set_afp, &[1])?; // Focus priority
    let r_foc_nolock = m.call(rls_hook, &[0])?;
    af_res.set(1); // AF locked
    let r_foc_locked = m.call(rls_hook, &[0])?;
    af_res.set(0);
    let r_foc_flags20 = m.call(rls_hook, &[0x20])?; // bypass on flags & 0x20
    fmode.set(4); // MF bypass
    let r_foc_mf = m.call(rls_hook, &[0])?;
    fmode.set(3);
    stock_rls.set(0); // stock not ready -> always 0
    af_res.set(1);
    let r_not_ready = m.call(rls_hook, &[0])?;
    m.call(set_afp, &[0])?;
    r.eq(
        (r_rel_nolock, r_foc_nolock, r_foc_locked, r_foc_flags20, r_foc_mf, r_not_ready),
        (1, 0, 1, 1, 1, 0),
        "AF-S Priority: Release allows shutter without lock; Focus gates on AF_GetResult()==1 with flags&0x20/MF bypasses",
    );

    // 8. LCD Wake (t) (3s / 0s): all 5 non-escape TEMP_MODE_WAKE_3S sites -> lcd_wake_hook
    let wake_hook = b.sym("lcd_wake_hook");
    let set_wake = b.sym("nv_set_lcd_wake");
    let all_wired = f
        .temp_wake_sites
        .iter()
        .all(|&site| b.img.bl_target(site) == Some(wake_hook));
    r.check(
        all_wired,
        "all 5 non-escape TEMP_MODE_WAKE_3S call sites BL -> lcd_wake_hook",
    );
    // Unstubbed real-ROM stock_lv_disp_get check across disp modes 0..3 on a fresh Machine (m has stock_mf_tick_mode stubbed at the same ROM address)
    let disp_get_sym = b.sym("stock_lv_disp_get");
    {
        let mut mu = b.mach(0);
        mu.load_nv_defaults();
        let mut bad_disp = Vec::new();
        for d in 0..4u8 {
            mu.w8(s.nv_display_mode, d);
            let got = mu.call(disp_get_sym, &[])?;
            if got != u32::from(d) {
                bad_disp.push((d, got));
            }
        }
        r.eq(
            bad_disp,
            vec![],
            "unstubbed real-ROM stock_lv_disp_get reads NV_DISPLAY_MODE across 0..3",
        );
    }

    let wake_calls = Rc::new(std::cell::Cell::new(0u32));
    let ui_scr = Rc::new(std::cell::Cell::new(0x15u32));
    let lv_disp = Rc::new(std::cell::Cell::new(3u32));
    {
        let c = Rc::clone(&wake_calls);
        m.stub_on(b.sym("stock_temp_mode_wake_3s"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    {
        let c = Rc::clone(&ui_scr);
        m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(c.get()));
    }
    {
        let c = Rc::clone(&lv_disp);
        m.stub_on(disp_get_sym, move |_| Some(c.get()));
    }

    m.call(set_wake, &[0])?;
    m.call(wake_hook, &[])?; // t = 3s -> calls stock
    let c_3s = wake_calls.get();
    m.call(set_wake, &[1])?;
    m.call(wake_hook, &[])?; // t = 0s + SCREEN_LV + disp==3 -> suppressed
    let c_0s = wake_calls.get();
    lv_disp.set(0);
    m.call(wake_hook, &[])?; // t = 0s + SCREEN_LV + disp==0 -> calls stock
    let c_disp0 = wake_calls.get();
    lv_disp.set(3);
    ui_scr.set(0x1B);
    m.call(wake_hook, &[])?; // t = 0s + Menu + disp==3 -> calls stock
    let c_menu = wake_calls.get();
    m.call(set_wake, &[0])?;
    r.eq(
        (c_3s, c_0s, c_disp0, c_menu),
        (1, 1, 2, 3),
        "LCD Wake (t) = 0s suppresses TEMP_MODE_WAKE_3S only when SCREEN_LV && disp==3",
    );

    // Factory-calibrated Full-Press Snap Focus & Dynamic Hyperfocal Snap (real-ROM binary search + S2 hook flow)
    let mm_to_pulse = b.sym("focus_mm_to_pulse");
    let snap_afproc = b.sym("snap_afproc_hook");
    let snap_af_start = b.sym("snap_af_start_hook");
    let set_snap = b.sym("nv_set_snap_focus");
    let get_snap = b.sym("nv_get_snap_focus");
    {
        let mut mu = b.mach(0);
        mu.load_nv_defaults();
        // Exercise real unstubbed stock_i2d + stock_lens_dist_to_pulse binary search across 1.0m..5.0m
        let dists = [1000u32, 1500, 2000, 2500, 3000, 5000];
        let mut pulses = Vec::new();
        for &d in &dists {
            let p = mu.call(mm_to_pulse, &[d])? as i32;
            pulses.push(p);
        }
        let strictly_increasing =
            pulses.windows(2).all(|w| w[0] < w[1]) && pulses[0] < 0 && pulses.last().is_some_and(|&p| p < 0);
        r.check(
            strictly_increasing,
            format!("unstubbed real-ROM focus_mm_to_pulse(1.0m..5.0m) strictly monotonic negative pulses: {pulses:?}"),
        );

        let moved: Rc<RefCell<Vec<(i32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        let stock_af_calls = Rc::new(std::cell::Cell::new(0u32));
        let cb_calls = Rc::new(std::cell::Cell::new(0u32));
        let snap_fmode = Rc::new(std::cell::Cell::new(3u32)); // AF-S
        let snap_av = Rc::new(std::cell::Cell::new(6u32)); // f/5.6
        let snap_af_res = Rc::new(std::cell::Cell::new(0u32));
        // Synthetic callback at scratch Thumb address (bx lr = 0x4770)
        let cb_va = 0xA300_1000u32;
        mu.w16(cb_va, 0x4770);
        {
            let c = Rc::clone(&cb_calls);
            mu.stub_on(cb_va | 1, move |_| {
                c.set(c.get() + 1);
                Some(0)
            });
        }
        {
            let mv = Rc::clone(&moved);
            mu.stub_on(b.sym("stock_afif_move_abs"), move |cpu| {
                mv.borrow_mut().push((cpu.r[0] as i32, cpu.r[1]));
                Some(0)
            });
        }
        {
            let c = Rc::clone(&stock_af_calls);
            mu.stub_on(b.sym("stock_af_start"), move |_| {
                c.set(c.get() + 1);
                Some(0)
            });
        }
        {
            let fm = Rc::clone(&snap_fmode);
            mu.stub_on(b.sym("stock_get_focus_mode"), move |_| Some(fm.get()));
        }
        {
            let av = Rc::clone(&snap_av);
            mu.stub_on(b.sym("stock_get_lv_av"), move |_| Some(av.get()));
        }
        mu.stub_on(b.sym("stock_rls_ready"), |_| Some(1));
        {
            let r_af = Rc::clone(&snap_af_res);
            mu.stub_on(b.sym("stock_af_get_result"), move |_| Some(r_af.get()));
        }
        // Wire stock_afproc stub to invoke snap_af_start_hook(cb_va | 1), mirroring S2 straight-through
        let af_start_va = snap_af_start;
        mu.stub_on(b.sym("stock_afproc"), move |cpu| {
            let saved_lr = cpu.r[14];
            let saved_sp = cpu.r[13];
            let _ = cpu.call(af_start_va | 1, &[cb_va | 1], &[], saved_sp - 0x40, 200_000);
            cpu.r[13] = saved_sp;
            cpu.r[14] = saved_lr;
            Some(0)
        });

        mu.call(set_snap, &[4])?; // 2.5m
        r.eq(
            mu.call(get_snap, &[])?,
            4,
            "nv_set_snap_focus(4) round-trips through NV_EXIF_META[7:4]",
        );

        // Half-press S1 (direct snap_af_start_hook outside snap_afproc_hook) must run stock AF
        mu.call(snap_af_start, &[cb_va | 1])?;
        r.eq(
            (stock_af_calls.get(), moved.borrow().len(), cb_calls.get()),
            (1, 0, 0),
            "Snap Focus half-press (g_snap_ctx==0) runs stock AF",
        );

        // Full-press S2 through snap_afproc_hook with Snap=2.5m moves lens directly and invokes cb
        mu.call(snap_afproc, &[])?;
        r.eq(
            (stock_af_calls.get(), moved.borrow().clone(), cb_calls.get()),
            (1, vec![(pulses[3], 1)], 1),
            "Snap Focus full-press 2.5m moves directly to calibrated pulse without stock AF and invokes callback",
        );

        // AF-S Priority = Focus bypasses stale AF_GetResult()==0 once after Snap Focus, then re-arms
        mu.call(set_afp, &[1])?;
        let r_after_snap = mu.call(rls_hook, &[0])?;
        let r_next_af = mu.call(rls_hook, &[0])?;
        r.eq(
            (r_after_snap, r_next_af),
            (1, 0),
            "Snap Focus bypasses AF-S Focus Priority once (g_snap_fired) and re-arms for next AF shot",
        );

        // Dynamic Hyperfocal Snap (mode=7): stopping down from f/2.8 to f/11 moves focus closer (more negative pulse)
        moved.borrow_mut().clear();
        mu.call(set_snap, &[7])?;
        snap_av.set(0); // f/2.8
        mu.call(snap_afproc, &[])?;
        snap_av.set(12); // f/11
        mu.call(snap_afproc, &[])?;
        let hyp_f28 = moved.borrow()[0].0;
        let hyp_f11 = moved.borrow()[1].0;
        r.check(
            hyp_f11 < hyp_f28 && hyp_f28 <= 0,
            format!(
                "Dynamic Hyperfocal Snap tracks live aperture: f/2.8={hyp_f28}, f/11={hyp_f11}"
            ),
        );

        // INF (mode=8) drives pulse 0; MF mode (focus_mode==4) never overrides MF
        moved.borrow_mut().clear();
        mu.call(set_snap, &[8])?;
        mu.call(snap_afproc, &[])?;
        snap_fmode.set(4);
        mu.call(snap_afproc, &[])?;
        r.eq(
            (moved.borrow().clone(), stock_af_calls.get()),
            (vec![(0, 1)], 2),
            "Snap Focus INF drives pulse 0; MF mode (4) bypasses Snap Focus",
        );

        // S1 grace wait (snap_s1_afproc_hook) & S2 ISR abort (snap_s2_isr_hook) across issue #15 scenarios
        let snap_s1 = b.sym("snap_s1_afproc_hook");
        let snap_s2_isr = b.sym("snap_s2_isr_hook");
        let rls_va = b.img.stock().rls_state;
        let key_notifies = Rc::new(std::cell::Cell::new(0u32));
        let flg_sets = Rc::new(std::cell::RefCell::new(Vec::<(u32, u32)>::new()));
        let flg_clrs = Rc::new(std::cell::RefCell::new(Vec::<(u32, u32)>::new()));
        let twai_calls = Rc::new(std::cell::RefCell::new(Vec::<(u32, u32, u32, u32)>::new()));
        let twai_s2_fires = Rc::new(std::cell::Cell::new(false));
        let afproc_direct = Rc::new(std::cell::Cell::new(0u32));
        {
            let kn = Rc::clone(&key_notifies);
            mu.stub_on(b.sym("stock_rls_key_notify"), move |_| {
                kn.set(kn.get() + 1);
                Some(0)
            });
            let fs = Rc::clone(&flg_sets);
            mu.stub_on(b.sym("stock_set_flg"), move |cpu| {
                fs.borrow_mut().push((cpu.r[0], cpu.r[1]));
                Some(0)
            });
            let fc = Rc::clone(&flg_clrs);
            mu.stub_on(b.sym("stock_clr_flg"), move |cpu| {
                fc.borrow_mut().push((cpu.r[0], cpu.r[1]));
                Some(0)
            });
            let tc = Rc::clone(&twai_calls);
            let tf = Rc::clone(&twai_s2_fires);
            mu.stub_on(b.sym("stock_twai_flg"), move |cpu| {
                let ms = cpu.r32(cpu.r[13]);
                tc.borrow_mut().push((cpu.r[0], cpu.r[1], cpu.r[2], ms));
                if tf.get() {
                    cpu.w8(rls_va + 1, 1); // S2 closed during grace window
                    cpu.w32(cpu.r[3], 2);
                    Some(0)
                } else {
                    Some(-50i32 as u32) // E_TMOUT
                }
            });
            let ad = Rc::clone(&afproc_direct);
            mu.stub_on(b.sym("stock_afproc"), move |_| {
                ad.set(ad.get() + 1);
                Some(1)
            });
        }
        // 1) fast full press: S2 arrives during 70 ms twai_flg wait -> returns 0 w/o stock_afproc
        snap_fmode.set(3);
        mu.call(set_snap, &[3])?; // 2.0m
        mu.wr(rls_va, &[1, 0, 0, 0, 0, 1]); // s1=1, s2=0, af_done=0, state=1
        twai_s2_fires.set(true);
        let r_fast = mu.call(snap_s1, &[])?;
        let af_fast = afproc_direct.get();
        let twai_fast = twai_calls.borrow().clone();
        // 2) half-press timeout: S1 held past 70 ms -> falls through to stock_afproc (returns 1)
        mu.wr(rls_va, &[1, 0, 0, 0, 0, 1]);
        twai_s2_fires.set(false);
        let r_half = mu.call(snap_s1, &[])?;
        let af_half = afproc_direct.get();
        // 3) S1 already released or S2 already down -> skips twai_flg & stock_afproc immediately
        twai_calls.borrow_mut().clear();
        mu.wr(rls_va, &[0, 0, 0, 0, 0, 1]);
        let r_rel = mu.call(snap_s1, &[])?;
        let twai_rel = twai_calls.borrow().len();
        // 4) Snap Off -> bypasses twai_flg directly to stock_afproc
        mu.call(set_snap, &[0])?;
        mu.wr(rls_va, &[1, 0, 0, 0, 0, 1]);
        let r_off = mu.call(snap_s1, &[])?;
        let twai_off = twai_calls.borrow().len();
        // 5) S2 ISR mid-AF (state=1, af_done=0) sets flg 0x3A bit 1; locked AF (af_done=1) or MF does not
        mu.call(set_snap, &[3])?;
        flg_sets.borrow_mut().clear();
        mu.wr(rls_va, &[1, 1, 0, 0, 0, 1]); // mid-AF
        mu.call(snap_s2_isr, &[])?;
        mu.wr(rls_va, &[1, 1, 1, 0, 0, 1]); // AF already locked
        mu.call(snap_s2_isr, &[])?;
        snap_fmode.set(4); // MF
        mu.wr(rls_va, &[1, 1, 0, 0, 0, 1]);
        mu.call(snap_s2_isr, &[])?;
        r.eq(
            (r_fast, af_fast, twai_fast, r_half, af_half, r_rel, twai_rel, r_off, twai_off, key_notifies.get(), flg_sets.borrow().clone()),
            (0, 0, vec![(0x3A, 2, 1, 70)], 1, 1, 0, 0, 1, 0, 3, vec![(0x3A, 2)]),
            "Snap Focus S1 grace window wakes on S2 / skips AF, falls through on half-press timeout, & S2 ISR aborts only un-locked AF via flg 0x3A bit 1",
        );
        mu.call(set_snap, &[0])?;
    }
    Ok(())
}
