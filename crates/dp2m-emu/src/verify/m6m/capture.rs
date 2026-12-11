use std::cell::RefCell;
use std::rc::Rc;

use crate::image::END;
use crate::machine::{Machine, SCRATCH, STACK};

use super::super::{Build, Report};
use super::model_addrs;

pub(super) fn check_ael_screenshot(b: &Build, r: &mut Report) -> Result<(), String> {
    use crate::arm9::HookAction;
    #[derive(Default)]
    struct IoLog {
        create_rc: i32,
        write_fail_at: Option<usize>,
        created: Vec<(String, u32)>,
        writes: Vec<(i32, u32, u32)>,
        closed: Vec<i32>,
    }
    let s = b.img.stock();

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let io = Rc::new(RefCell::new(IoLog {
        create_rc: 7,
        ..IoLog::default()
    }));

    m.cpu.add_hook(s.rtc_get, |cpu| {
        let p = cpu.r[0];
        cpu.w16(p, 2026);
        cpu.w8(p + 2, 11);
        cpu.w8(p + 3, 29);
        cpu.w8(p + 4, 14);
        cpu.w8(p + 5, 5);
        cpu.w8(p + 6, 9);
        cpu.w8(p + 7, 0);
        HookAction::Return(Some(0))
    });
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_create, move |cpu| {
            let mut s = Vec::new();
            let mut a = cpu.r[0];
            while s.len() < 64 {
                let c = cpu.r8(a);
                if c == 0 {
                    break;
                }
                s.push(c);
                a += 1;
            }
            let path = String::from_utf8_lossy(&s).into_owned();
            let mut st = io.borrow_mut();
            st.created.push((path, cpu.r[1]));
            HookAction::Return(Some(st.create_rc as u32))
        });
    }
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_write, move |cpu| {
            let mut st = io.borrow_mut();
            let idx = st.writes.len();
            st.writes.push((cpu.r[0] as i32, cpu.r[1], cpu.r[2]));
            if st.write_fail_at == Some(idx) {
                HookAction::Return(Some(-1i32 as u32))
            } else {
                cpu.w32(cpu.r[3], cpu.r[2]);
                HookAction::Return(Some(0))
            }
        });
    }
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_close, move |cpu| {
            io.borrow_mut().closed.push(cpu.r[0] as i32);
            HookAction::Return(Some(0))
        });
    }

    // Active screen = 0x10 (non-LV menu); stub its handler so Off test returns cleanly
    m.w8(s.screen_stack, 0x10);
    let h10 = m.u32(s.screen_stack + 8 + 0x10 * 4);
    m.cpu.add_hook(h10, |_| HookAction::Return(Some(0)));

    // 1. Setting Off (0): pressing AEL (event=5, key=8) must not touch SD
    m.w8(s.ael_en, 0);
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    r.check(
        io.borrow().created.is_empty() && io.borrow().writes.is_empty(),
        "AEL screenshot Off: pressing AEL key performs no SD I/O",
    );

    // 2. Setting On (1): pressing AEL saves I:\2026-11-29_14_05_09.bmp (BMP hdr + active OSD FB) and closes fd
    let exp_fb = m.call(s.osd_fb | 1, &[])?;
    m.w8(s.ael_en, 1);
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.eq(
            st.created.as_slice(),
            &[("I:\\2026-11-29_14_05_09.bmp".to_owned(), 0u32)],
            "AEL screenshot On: creates SD-rooted BMP path with RTC timestamp",
        );
        r.eq(
            st.writes.as_slice(),
            &[(7, s.bmp_hdr, 0x436), (7, exp_fb, 0x4B000)],
            "AEL screenshot On: writes 1078 B BMP header + 307200 B active OSD buffer",
        );
        r.eq(
            st.closed.as_slice(),
            &[7],
            "AEL screenshot On: closes fd after write",
        );
    }

    // 3. Header write failure: skips FB write AND still closes fd (no leak)
    {
        let mut st = io.borrow_mut();
        st.created.clear();
        st.writes.clear();
        st.closed.clear();
        st.write_fail_at = Some(0);
    }
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.check(
            st.writes.len() == 1 && st.closed == [7],
            "AEL screenshot header write failure: skips FB write and closes fd",
        );
    }

    // 4. Create failure (e.g. no card / write-protect): skips write and close
    {
        let mut st = io.borrow_mut();
        st.created.clear();
        st.writes.clear();
        st.closed.clear();
        st.create_rc = -30;
        st.write_fail_at = None;
    }
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.check(
            st.created.len() == 1 && st.writes.is_empty() && st.closed.is_empty(),
            "AEL screenshot create failure (-30): bails cleanly with no write/close",
        );
    }
    Ok(())
}

fn check_cached_dfs(b: &Build, r: &mut Report) -> Result<(), String> {
    use std::cell::Cell;

    use crate::image::CameraModel::{Dp1m, Dp2m, Dp3m};

    const EXP: u32 = 4_000_000;
    const KEY: u32 = SCRATCH;
    const OUT: u32 = SCRATCH + 16;
    const OWNER: u32 = 0x1234;
    const FREE: u32 = u32::MAX;
    const GPIO: u32 = 0x9000_1034;
    const MISS: u32 = u32::MAX;
    let inv = b.sym("cached_dfs_invalidate");

    let (site, commit_site, vtt_site, table) = match b.img.model {
        Dp1m => (0xA003_BF4A, 0xA003_C100, 0xA001_3C82, 0xA07B_0F7C),
        Dp2m => (0xA003_BD32, 0xA003_BEEE, 0xA001_3C42, 0xA07B_082C),
        Dp3m => (0xA003_C244, 0xA003_C3FC, 0xA001_3C7A, 0xA07B_135C),
    };
    let hook = b.sym("dark_cache_lookup_hook");
    let commit_hook = b.sym("dark_cache_commit_hook");
    r.eq(b.img.bl_target(site), Some(hook), "dark-cache lookup BL points to dark_cache_lookup_hook");
    r.eq(b.img.bl_target(commit_site), Some(commit_hook), "dark-cache commit BL points to dark_cache_commit_hook");
    r.eq(b.img.bl_target(vtt_site), Some(inv), "FPGA VTT PWR OFF BL points to cached_dfs_invalidate");

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let stock_calls = Rc::new(RefCell::new(Vec::new()));
    let commit_calls = Rc::new(Cell::new(0u32));
    let iso = Rc::new(Cell::new(100));
    let ms = Rc::new(Cell::new(1000u32));
    let sem = Rc::new(RefCell::new(Vec::new()));
    let wait_result = Rc::new(Cell::new(0));
    let scan_locked = Rc::new(Cell::new(true));
    {
        let calls = Rc::clone(&stock_calls);
        m.stub_on(b.sym("stock_dark_cache_lookup"), move |cpu| {
            let args = [cpu.r[0], cpu.r[1], cpu.r[2]];
            calls.borrow_mut().push(args);
            Some(if args[0] != 0 && cpu.r32(args[0] + 8) < 2_500_000 { 7 } else { MISS })
        });
        let cc = Rc::clone(&commit_calls);
        m.stub_on(b.sym("stock_dark_cache_commit"), move |_| {
            cc.set(cc.get() + 1);
            Some(0)
        });
        let cur_iso = Rc::clone(&iso);
        m.stub_on(b.sym("stock_iso_get"), move |_| Some(cur_iso.get()));
        let now = Rc::clone(&ms);
        m.stub_on(b.sym("app_get_ms"), move |_| Some(now.get()));
        let wait = Rc::clone(&sem);
        let result = Rc::clone(&wait_result);
        m.stub_on(b.sym("stock_wai_sem"), move |cpu| {
            wait.borrow_mut().push((true, cpu.r[0]));
            Some(result.get())
        });
        let signal = Rc::clone(&sem);
        m.stub_on(b.sym("stock_sig_sem"), move |cpu| {
            signal.borrow_mut().push((false, cpu.r[0]));
            Some(0)
        });
        let sem = Rc::clone(&sem);
        let locked = Rc::clone(&scan_locked);
        m.stub_on(b.sym("stock_dark_cache_match"), move |cpu| {
            locked.set(locked.get() && sem.borrow().last() == Some(&(true, 0x2A)));
            let key = cpu.r[0];
            let slot = table + cpu.r[1] * 16;
            Some(u32::from(cpu.r32(key + 8) == cpu.r32(slot + 8) && cpu.r8(key + 13) == cpu.r8(slot + 13)))
        });
    }

    let seed_key = |m: &mut Machine, exp, size| {
        m.wr(KEY, &[0; 16]);
        m.w32(KEY + 4, OWNER);
        m.w32(KEY + 8, exp);
        m.w8(KEY + 12, 3);
        m.w8(KEY + 13, size);
        m.w32(OUT, 0xABCD);
    };
    let seed_slot = |m: &mut Machine, i, exp, size, temp| {
        let va = table + i * 16;
        m.wr(va, &[0; 16]);
        m.w8(va, temp);
        m.w32(va + 4, FREE);
        m.w32(va + 8, exp);
        m.w8(va + 12, 3);
        m.w8(va + 13, size);
        m.w8(va + 14, 28 + i as u8);
        m.w8(va + 15, 1);
    };
    let lookup = |m: &mut Machine, temp: i32| m.call(hook, &[KEY, temp as u32, OUT]);
    let set_nr = b.sym("nv_set_long_exp_nr");
    let dfs_sym = b.sym_info("cached_dfs");
    let reset = |m: &mut Machine| {
        m.cpu.fill_bytes(dfs_sym.va(), 0, dfs_sym.size as usize);
    };

    m.w32(GPIO, 0);
    for nr in [0, 1] {
        m.call(set_nr, &[nr])?;
        seed_key(&mut m, EXP, 2);
        let rc = lookup(&mut m, -5)?;
        r.eq((rc, m.u32(OUT)), (MISS, 0xABCD), format!("NR {nr} delegates the 4 s miss"));
    }
    m.call(set_nr, &[2])?;
    seed_key(&mut m, 2_499_999, 2);
    r.eq(lookup(&mut m, -5)?, 7, "Cached below 2.5 s returns the stock result");
    seed_key(&mut m, 600_000_001, 2);
    r.eq(lookup(&mut m, -5)?, MISS, "Cached above 600 s delegates to stock");
    r.eq(m.call(hook, &[0, 0, OUT])?, MISS, "Cached null key delegates to stock");
    r.eq(m.call(hook, &[KEY, 0, 0])?, MISS, "Cached null output delegates to stock");
    r.eq(
        stock_calls.borrow().as_slice(),
        &[[KEY, -5i32 as u32, OUT]; 4].into_iter().chain([[0, 0, OUT], [KEY, 0, 0]]).collect::<Vec<_>>(),
        "dark-cache bypass passes arguments through unchanged",
    );
    r.check(sem.borrow().is_empty(), "dark-cache bypass does not take the semaphore");
    stock_calls.borrow_mut().clear();

    for (exp, size, stride, best) in [(EXP, 2, 2, 2), (2_500_000, 1, 4, 0), (600_000_000, 5, 1, 3)] {
        reset(&mut m);
        m.wr(table, &[0; 64]);
        ms.set(u32::MAX - 123);
        seed_key(&mut m, exp, size);
        r.eq(lookup(&mut m, -5)?, MISS, format!("Cached {exp} us cold miss does not arm before commit"));
        for i in 0..4 {
            seed_slot(&mut m, i, exp, size, if i == best { -7i8 as u8 } else { -8i8 as u8 });
        }
        // aborted dark capture before dc_commit must stay uncached
        r.eq(lookup(&mut m, -5)?, MISS, format!("Cached {exp} us uncommitted dark capture never hits"));
        m.call(commit_hook, &[KEY, best])?;
        // the exact idle ttl endpoint (300 s + exp_ms) remains valid across a tick wrap
        ms.set(ms.get().wrapping_add(300_000 + exp / 1000));
        let rc = lookup(&mut m, -5)?;
        let va = table + best * 16;
        let owners: Vec<_> = (0..4).map(|i| m.u32(table + i * 16 + 4)).collect();
        let expected: Vec<_> = (0..4).map(|i| if (best..best + stride).contains(&i) { OWNER } else { FREE }).collect();
        r.eq((rc, m.u32(OUT), owners), (0, best, expected), format!("Cached {exp} us hit claims only stride {stride}"));
        r.eq(m.rd(KEY, 16), m.rd(va, 16), "Cached hit copies the complete descriptor");
        r.eq(sem.take(), vec![(true, 0x2A), (false, 0x2A)], "Cached hit acquires and releases stock semaphore 0x2A");
    }

    for case in ["thermal +3 C", "thermal -3 C", "ISO", "exposure", "TTL", "busy head", "busy sibling",
        "playback invalidate", "mode", "size", "semaphore failure", "nearest"] {
        reset(&mut m);
        // stock holds GPIO 0x90001034 bit 3 = 1 (0x3F DDR3 self-refresh) during long-exp dark lookup
        m.w32(GPIO, 0x3F);
        iso.set(100);
        ms.set(1000);
        wait_result.set(0);
        seed_key(&mut m, EXP, 2);
        lookup(&mut m, -5)?;
        m.call(commit_hook, &[KEY, 0])?;
        for i in 0..4 {
            seed_slot(&mut m, i, EXP, 2, -7i8 as u8);
        }
        m.w8(table + 32, -8i8 as u8);
        let mut temp = -5;
        match case {
            "thermal +3 C" => temp = -4,
            "thermal -3 C" => temp = -11,
            "ISO" => iso.set(200),
            "exposure" => seed_key(&mut m, 8_000_000, 2),
            "TTL" => ms.set(1000 + 300_000 + EXP / 1000 + 1),
            "busy head" => m.w32(table + 4, 1),
            "busy sibling" => m.w32(table + 16 + 4, 1),
            "playback invalidate" => { m.call(inv, &[])?; }
            "mode" => m.w8(table + 12, 4),
            "size" => m.w8(table + 13, 5),
            "semaphore failure" => wait_result.set(MISS),
            "nearest" => m.w8(table + 32, -5i8 as u8),
            _ => unreachable!(),
        }
        let key_before = m.rd(KEY, 16);
        let tbl_before = m.rd(table, 64);
        let rc = lookup(&mut m, temp)?;
        let log = sem.take();
        if case == "nearest" {
            r.eq((rc, m.u32(OUT)), (0, 2), "Cached picks the nearest qualifying slot under DDR3 self-refresh (GPIO=0x3F)");
            r.eq(log, vec![(true, 0x2A), (false, 0x2A)], "nearest hit releases semaphore");
        } else {
            r.eq((rc, m.u32(OUT), m.rd(KEY, 16), m.rd(table, 64)), (MISS, 0xABCD, key_before, tbl_before),
                format!("Cached {case} fails closed without changing the descriptor or owners"));
            let expected = match case {
                "ISO" | "exposure" | "TTL" | "playback invalidate" => vec![],
                "semaphore failure" => vec![(true, 0x2A)],
                _ => vec![(true, 0x2A), (false, 0x2A)],
            };
            r.eq(log, expected, format!("Cached {case} semaphore discipline"));
            if case == "playback invalidate" {
                // re-committing after invalidation arms the cache again
                m.call(commit_hook, &[KEY, 0])?;
                r.eq(lookup(&mut m, -5)?, 0, "lookup after re-commit hits");
                let _ = sem.take();
            }
        }
    }
    r.check(commit_calls.get() > 0, "dark_cache_commit_hook forwards every commit to stock");
    r.check(stock_calls.borrow().is_empty(), "Cached in-range lookups never delegate");
    r.check(scan_locked.get(), "all cache scans run under stock semaphore 0x2A");
    Ok(())
}

fn check_cached_dfs_exif(b: &Build, r: &mut Report) -> Result<(), String> {
    let mut m = b.mach(0);
    m.load_nv_defaults();
    let nv = b.img.stock().nv_block;
    let job = SCRATCH;
    m.wr(job, &[0; 0xE0]);
    let meta = SCRATCH + 0x240;
    let desc = b.sym("g_exif_buf");
    for snap in [false, true] {
        let mut got = Vec::new();
        for extra in [0x73, 0xF3] {
            m.w8(nv + 0x13, if snap { 0 } else { extra });
            if snap {
                m.call(b.sym("exif_snap_record"), &[meta, 0, u32::from(extra) << 16])?;
            }
            let mode = m.call(b.sym("exif_prepare"), &[job, 1])?;
            got.push((mode, m.cstr(desc, 120)));
            m.call(b.sym("exif_restore"), &[mode])?;
        }
        r.eq(&got[0], &got[1], format!("Cached bit does not change EXIF description (snapshot={snap})"));
        r.check(got[0].0 == 1 && ["HDF 1/2", "Vig +3", "Date "].iter().all(|tag| got[0].1.contains(tag)),
            format!("EXIF retains HDF, Quartz Date and Vignette: {:?}", got[0].1));
    }
    Ok(())
}

pub(super) fn check_advanced_capture(b: &Build, r: &mut Report) -> Result<(), String> {
    check_cached_dfs(b, r)?;
    check_cached_dfs_exif(b, r)?;
    let mut m = b.mach(0);
    m.load_nv_defaults();

    // 1. NVRAM bitfield persistence in per-slot iq_cur[2] + global prefs without affecting iq_pipe_word()
    m.call(b.sym("iq_set_chroma_nr"), &[2])?;
    m.call(b.sym("iq_set_auto_horizon"), &[1])?;
    m.call(b.sym("iq_set_night_lv"), &[3])?;
    m.call(b.sym("iq_set_fbrk_step"), &[2])?;
    m.call(b.sym("iq_set_fbrk_count"), &[4])?;
    m.call(b.sym("iq_set_fbrk_dir"), &[2])?;
    m.call(b.sym("iq_set_hl_protect"), &[1])?;
    m.call(b.sym("iq_set_mf_dof"), &[1])?;
    let pd_rt = (
        m.call(b.sym("iq_pipe_word"), &[])?,
        m.call(b.sym("iq_get_auto_horizon"), &[])?,
        m.call(b.sym("iq_get_night_lv"), &[])?,
        m.call(b.sym("iq_get_fbrk_step"), &[])?,
        m.call(b.sym("iq_get_fbrk_count"), &[])?,
        m.call(b.sym("iq_get_fbrk_dir"), &[])?,
        m.call(b.sym("iq_get_hl_protect"), &[])?,
        m.call(b.sym("iq_get_mf_dof"), &[])?,
    );
    m.call(b.sym("iq_set_mf_dof"), &[0])?;
    r.eq(
        pd_rt,
        (2, 1, 3, 2, 4, 2, 1, 1),
        "Advanced capture NVRAM fields round-trip in iq_cur/prefs without perturbing iq_pipe_word() (0x3F)",
    );
    let mut cap_rt = vec![m.call(b.sym("iq_get_x3f_compat"), &[])?];
    for v in [3u32, 2, 1, 0] {
        m.call(b.sym("iq_set_qs_cap_pos"), &[v])?;
        cap_rt.push(m.call(b.sym("iq_get_qs_cap_pos"), &[])?);
    }
    m.call(b.sym("iq_set_qs_cap_pos"), &[3])?;
    cap_rt.push(m.call(b.sym("iq_get_qs_cap_pos"), &[])?);
    cap_rt.push(m.call(b.sym("iq_get_fbrk_dir"), &[])?);
    cap_rt.push(m.call(b.sym("iq_get_night_lv"), &[])?);
    cap_rt.push(m.call(b.sym("iq_get_x3f_compat"), &[])?);
    m.call(b.sym("iq_set_qs_cap_pos"), &[0])?;
    r.eq(
        cap_rt,
        vec![1, 3, 2, 1, 0, 3, 2, 3, 1],
        "QS Caption round-trips 0..3 (Auto/Below/LowerLeft/UpperLeft) in prefs [12:11] w/o perturbing neighbors (X3F Compat default On)",
    );
    // verify qs_draw_caption across lang=0 (English) & lang=7 (Chinese): Auto = Chinese Below Cross / English Off; 1..3 draw in any lang
    {
        let mut qm = b.mach(0);
        qm.load_nv_defaults();
        let lang_cell = Rc::new(std::cell::Cell::new(0u32));
        let rects = Rc::new(std::cell::RefCell::new(Vec::<[u16; 4]>::new()));
        let texts = Rc::new(std::cell::Cell::new(0u32));
        let lc = Rc::clone(&lang_cell);
        qm.stub_on(b.sym("stock_get_lang"), move |_| Some(lc.get()));
        qm.stub_on(b.sym("stock_qs_draw"), |_| Some(0));
        let rc = Rc::clone(&rects);
        qm.stub_on(b.sym("stock_osd_rect"), move |cpu| {
            let p = cpu.r[0];
            rc.borrow_mut().push([cpu.r16(p), cpu.r16(p + 2), cpu.r16(p + 4), cpu.r16(p + 6)]);
            Some(0)
        });
        let tc = Rc::clone(&texts);
        qm.stub_on(b.sym("stock_text"), move |_| {
            tc.set(tc.get() + 1);
            Some(0)
        });
        let mut cap_draw = Vec::new();
        for (lang, pos) in [(0u32, 0u32), (0, 1), (0, 2), (0, 3), (7, 0)] {
            lang_cell.set(lang);
            qm.call(b.sym("iq_set_qs_cap_pos"), &[pos])?;
            rects.borrow_mut().clear();
            texts.set(0);
            qm.call(b.sym("qs_draw_open"), &[])?;
            cap_draw.push((rects.borrow().first().copied(), texts.get()));
        }
        r.eq(
            cap_draw,
            vec![
                (None, 0),
                (Some([150, 358, 340, 32]), 1),
                (Some([6, 318, 224, 64]), 2),
                (Some([6, 8, 224, 64]), 2),
                (Some([150, 358, 340, 32]), 1),
            ],
            "qs_draw_caption renders Auto in Chinese (Below Cross), stays off for English Auto, & draws 1..3 in English",
        );
    }

    // 2. Interval Timer Pro: fast floor, trampoline, busy deferral, and INF OSD formatter
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[0])?;
    let fl_mech = m.call(b.sym("intv_fast_floor"), &[4])?;
    m.call(b.sym("nv_set_shutter_type"), &[1])?; // Electronic shutter
    let fl_es_1 = m.call(b.sym("intv_fast_floor"), &[1])?;
    let fl_es_4 = m.call(b.sym("intv_fast_floor"), &[4])?;
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[1])?; // Mechanical + DF-NR Off
    let fl_nr = m.call(b.sym("intv_fast_floor"), &[1])?;
    // Exercise intv_min_sec_hook trampoline directly
    m.stub_on(b.sym("stock_intv_extra"), |_| Some(2));
    let call_min_tramp = |mach: &mut Machine, ceil_tv: u32| -> Result<(u32, u32), String> {
        mach.cpu.r[0] = ceil_tv;
        mach.cpu.r[1] = ceil_tv * 2;
        mach.cpu.r[13] = STACK.1 - 0x400;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(b.sym("intv_min_sec_hook") | 1);
        mach.cpu.run(END, 100_000)?;
        let res = mach.cpu.r[0].wrapping_add(mach.cpu.r[1]).wrapping_add(5);
        Ok((res, mach.cpu.r[1]))
    };
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[0])?;
    let (tr_mech, tr_mech_r1) = call_min_tramp(&mut m, 4)?; // 2 + 8 + 5 = 15s stock
    m.call(b.sym("nv_set_shutter_type"), &[1])?;
    let (tr_es1, _) = call_min_tramp(&mut m, 1)?; // 1s
    let (tr_es4, _) = call_min_tramp(&mut m, 4)?; // 5s
    // Busy deferral in intv_next_shot_hook
    let next_cnt = Rc::new(std::cell::Cell::new(0u32));
    let busy_flag = Rc::new(std::cell::Cell::new(1u32));
    {
        let nc = Rc::clone(&next_cnt);
        m.stub_on(b.sym("stock_intv_next"), move |_| {
            nc.set(nc.get() + 1);
            Some(0)
        });
        let bf = Rc::clone(&busy_flag);
        m.stub_on(b.sym("stock_busy_check"), move |_| Some(bf.get()));
        m.stub_on(b.sym("stock_cap_pending_any"), |_| Some(0));
    }
    m.call(b.sym("intv_next_shot_hook"), &[])?;
    let calls_when_busy = next_cnt.get();
    busy_flag.set(0);
    m.call(b.sym("intv_next_shot_hook"), &[])?;
    let calls_when_idle = next_cnt.get();
    // Unlimited OSD counter + sprintf ("00/INF", "07/INF", "123/INF")
    let cnt_val = Rc::new(std::cell::Cell::new(0u32));
    {
        let cv = Rc::clone(&cnt_val);
        m.stub_on(b.sym("stock_intv_cnt_get"), move |_| Some(cv.get()));
    }
    let osd_inf = m.call(b.sym("intv_osd_cnt_hook"), &[])?;
    cnt_val.set(9);
    let osd_fin = m.call(b.sym("intv_osd_cnt_hook"), &[])?;
    let sbuf = SCRATCH + 0x600;
    let fmt_inf = |mach: &mut Machine, rem: u32| -> Result<String, String> {
        mach.call(b.sym("intv_osd_sprintf_hook"), &[sbuf, 0, rem, 0])?;
        let mut out = String::new();
        for i in 0..16u32 {
            let ch = mach.u8(sbuf + i);
            if ch == 0 {
                break;
            }
            out.push(ch as char);
        }
        Ok(out)
    };
    let s0 = fmt_inf(&mut m, 0xFFFF)?;
    let s7 = fmt_inf(&mut m, 0xFFFF - 7)?;
    let s123 = fmt_inf(&mut m, 0xFFFF - 123)?;
    r.eq(
        ([fl_mech, fl_es_1, fl_es_4, fl_nr, tr_mech, tr_mech_r1, tr_es1, tr_es4, calls_when_busy, calls_when_idle, osd_inf, osd_fin], [s0, s7, s123]),
        ([0, 1, 5, 1, 15, 8, 1, 5, 0, 1, 0xFFFF, 9], ["00/INF".into(), "07/INF".into(), "123/INF".into()]),
        "Interval Timer Pro: 1s floor, ES/NR-Off trampoline, busy deferral, and INF OSD counter/formatter",
    );

    // 3. Night-Vision / Astro Focus LV: LV-only FPGA dgain, PRO LV gain, 333ms exposure clamp, free-run FramePer
    let dg_in = SCRATCH + 0x700;
    let dg_seen = Rc::new(RefCell::new(Vec::<([u16; 3], u32)>::new()));
    {
        let ds = Rc::clone(&dg_seen);
        m.stub_on(b.sym("stock_fpga_set_dgain"), move |cpu| {
            let p = cpu.r[0];
            ds.borrow_mut()
                .push(([cpu.r16(p), cpu.r16(p + 2), cpu.r16(p + 4)], cpu.r[1]));
            Some(0)
        });
    }
    // hle ratio check uses DP2M Foveon LV DGAIN ratios (R=0x07FF, G=0x07FF, B=0x03FF) to catch magenta cast
    for (i, v) in [0x07FFu16, 0x07FF, 0x03FF].into_iter().enumerate() {
        m.cpu.w16(dg_in + (i as u32) * 2, v);
    }
    m.call(b.sym("iq_set_night_lv"), &[0])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("iq_set_night_lv"), &[1])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("iq_set_night_lv"), &[3])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 0])?; // still capture target=0 MUST pass unmodified!
    r.eq(
        dg_seen.borrow().clone(),
        vec![
            ([0x07FF, 0x07FF, 0x03FF], 1),
            ([0x0FFE, 0x0FFE, 0x07FE], 1),
            ([0x0FFE, 0x0FFE, 0x07FE], 1),
            ([0x07FF, 0x07FF, 0x03FF], 0),
        ],
        "Night LV FPGA dgain: ratio-preserving 2x ceiling (no magenta cast) for target=1; still target=0 untouched",
    );

    // PRO LV gain hook (ratio-preserving) + 333ms exposure clamp + FPGA_SetFramePer free-run trampolines
    let pro_va = SCRATCH + 0x720;
    for (i, v) in [0x01C8u16, 0x010A, 0x010A, 0x0000].into_iter().enumerate() {
        m.cpu.w16(pro_va + (i as u32) * 2, v);
    }
    m.call(b.sym("iq_set_night_lv"), &[2])?; // 4x (0x01C8*4 = 0x0720 <= 0x07FF -> exact 4x on all 4 channels!)
    m.cpu.r[0] = 0x016B;
    m.cpu.r[1] = 0x12345678;
    m.cpu.r[5] = pro_va;
    m.cpu.r[13] = STACK.1 - 0x400;
    m.cpu.r[14] = END | 1;
    m.cpu.branch_exchange(b.sym("nv_pro_lv_gain_hook") | 1);
    m.cpu.run(END, 100_000)?;
    let pro_got = (
        m.cpu.r[0],
        m.cpu.r[1],
        [
            m.u16(pro_va),
            m.u16(pro_va + 2),
            m.u16(pro_va + 4),
            m.u16(pro_va + 6),
        ],
    );
    let call_exp_tramp =
        |mach: &mut Machine, mode: u32, r4_val: u32| -> Result<(u32, bool), String> {
            mach.call(b.sym("iq_set_night_lv"), &[mode])?;
            mach.cpu.r[4] = r4_val;
            mach.cpu.r[13] = STACK.1 - 0x400;
            mach.cpu.r[14] = END | 1;
            mach.cpu.branch_exchange(b.sym("nv_lv_exp_clamp_hook") | 1);
            mach.cpu.run(END, 100_000)?;
            Ok((mach.cpu.r[0], mach.cpu.c))
        };
    let (exp_norm, c_norm) = call_exp_tramp(&mut m, 2, 200_000)?; // 200ms > 100ms -> C=1
    let (exp_astro, c_astro) = call_exp_tramp(&mut m, 3, 200_000)?; // 200ms < 333ms -> C=0
    let call_fper_tramp = |mach: &mut Machine, mode: u32| -> Result<(u32, u32), String> {
        mach.call(b.sym("iq_set_night_lv"), &[mode])?;
        mach.cpu.r[5] = 0x04;
        mach.cpu.r[13] = STACK.1 - 0x400;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(b.sym("nv_fpga_fper_hook") | 1);
        mach.cpu.run(END, 100_000)?;
        Ok((mach.cpu.r[5], mach.cpu.r[1]))
    };
    let fper_norm = call_fper_tramp(&mut m, 2)?;
    let fper_astro = call_fper_tramp(&mut m, 3)?;
    r.eq(
        (pro_got, exp_norm, c_norm, exp_astro, c_astro, fper_norm, fper_astro),
        (
            (1, 0x12345678, [0x0720, 0x0428, 0x0428, 0x05AC]),
            100_000,
            true,
            333_000,
            false,
            (0x24, 205),
            (0x84, 0),
        ),
        "Astro LV: PRO 4x gain (0x07FF clamp + r1 preserved), 333ms exposure limit, free-run FramePer",
    );

    // 4. 4-orientation Auto-Horizon roll_q (deadband, sign, pitch guard, +/-31 clamp, Off=0)
    let ax_val = Rc::new(std::cell::Cell::new(0u32));
    let ay_val = Rc::new(std::cell::Cell::new(64u32));
    {
        let ax = Rc::clone(&ax_val);
        let ay = Rc::clone(&ay_val);
        m.stub_on(b.sym("stock_accel_x"), move |_| Some(ax.get()));
        m.stub_on(b.sym("stock_accel_y"), move |_| Some(ay.get()));
    }
    m.call(b.sym("iq_set_auto_horizon"), &[0])?;
    let r_off = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    m.call(b.sym("iq_set_auto_horizon"), &[1])?;
    ax_val.set(3); // ~2.68 deg landscape -> roll_q = round(355*3/64) = +17
    let r_pos = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    ax_val.set((-3i8) as u8 as u32); // -17
    let r_neg = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    ax_val.set(20); // >5 deg -> clamped +31
    let r_clamp = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    ax_val.set(64);
    ay_val.set((-3i8) as u8 as u32); // portrait +90 deg -> num = -ay = +3 -> +17
    let r_port = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    ax_val.set(10);
    ay_val.set(10); // pitch guard den=10 < 24 -> 0
    let r_pitch = m.call(b.sym("auto_horizon_sample_roll_q"), &[])? as i8;
    m.call(b.sym("iq_set_auto_horizon"), &[0])?;
    r.eq(
        (r_off, r_pos, r_neg, r_clamp, r_port, r_pitch),
        (0, 17, -17, 31, 17, 0),
        "auto_horizon_sample_roll_q: Off=0, landscape +/-17, +/-31 clamp, portrait +17, pitch guard den<24=0",
    );

    // 5. Focus Bracketing end-to-end: Screen 0x27, fbrk_start_now, fbrk_s2_intercept, fbrk_worker (Far & Both + restore)
    let flg_events = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let moves = Rc::new(RefCell::new(Vec::<(i32, u32)>::new()));
    let caps = Rc::new(RefCell::new(Vec::<u8>::new()));
    let cur_pos = Rc::new(std::cell::Cell::new(-200i32));
    {
        let fe = Rc::clone(&flg_events);
        m.stub_on(b.sym("stock_set_flg"), move |cpu| {
            fe.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
        let mv = Rc::clone(&moves);
        let cp = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_afif_move_abs"), move |cpu| {
            let target = cpu.r[0] as i32;
            mv.borrow_mut().push((target, cpu.r[1]));
            cp.set(target);
            Some(0)
        });
        let cp2 = Rc::clone(&cur_pos);
        m.stub_on(
            b.sym("stock_focus_get_pos"),
            move |_| Some(cp2.get() as u32),
        );
        let cap_log = Rc::clone(&caps);
        let fbrk_va = b.syms.get("fbrk").map_or(0, |s| s.va());
        m.stub_on(b.sym("stock_cap_trigger"), move |cpu| {
            // fbrk.triggering (offset 5) MUST be 1 inside stock_cap_trigger() so focus_rls_ready_hook(0) passes through
            let trig = if fbrk_va != 0 { cpu.r8(fbrk_va + 5) } else { 1 };
            cap_log.borrow_mut().push(trig);
            Some(0)
        });
        m.stub_on(b.sym("stock_get_lv_av"), |_| Some(0)); // f/2.8
        m.stub_on(b.sym("stock_s1_half_pressed"), |_| Some(0));
        m.stub_on(b.sym("stock_m5_jobs_cnt"), |_| Some(0));
        m.stub_on(b.sym("stock_dly_tsk"), |_| Some(0));
        m.stub_on(b.sym("stock_psave_inhibit"), |_| Some(0));
        m.stub_on(b.sym("stock_psave_release"), |_| Some(0));
        m.stub_on(b.sym("stock_screen_post"), |_| Some(0));
        m.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
    }
    if let Some(fs) = b.syms.get("fbrk") { m.cpu.fill_bytes(fs.va(), 0, fs.size as usize); }
    m.call(b.sym("iq_set_fbrk_step"), &[3])?; // Fixed 10 pulses
    m.call(b.sym("iq_set_fbrk_count"), &[0])?; // 3 shots
    m.call(b.sym("iq_set_fbrk_dir"), &[0])?; // Far (+)
    m.call(b.sym("fbrk_set_armed"), &[1])?;
    let s2_hit = m.call(b.sym("fbrk_s2_intercept"), &[])?;
    let armed_after = m.call(b.sym("fbrk_get_armed"), &[])?;
    // Run capture worker via intv_start_or_fbrk_hook
    m.call(b.sym("intv_start_or_fbrk_hook"), &[])?;
    let far_moves = moves.borrow().clone();
    let far_caps = caps.borrow().len();
    let pos_after_far = cur_pos.get();
    // Both (+/-) mode with backlash pre-takeup and restore
    moves.borrow_mut().clear();
    caps.borrow_mut().clear();
    m.call(b.sym("iq_set_fbrk_dir"), &[2])?;
    m.call(b.sym("fbrk_start_now"), &[])?;
    m.call(b.sym("intv_start_or_fbrk_hook"), &[])?;
    let both_moves = moves.borrow().clone();
    let both_caps = caps.borrow().len();
    let pos_after_both = cur_pos.get();
    let all_trig_ok = caps.borrow().iter().all(|&t| t == 1);
    r.eq(
        (s2_hit, armed_after, flg_events.borrow().clone(), far_caps, far_moves, pos_after_far, both_caps, both_moves, pos_after_both, all_trig_ok),
        (
            1,
            0,
            vec![(0x43, 0x08), (0x43, 0x08)],
            3,
            vec![(-190, 1), (-180, 1), (-200, 1)],
            -200,
            3,
            vec![(-218, 1), (-210, 1), (-200, 1), (-190, 1), (-200, 1)],
            -200,
            true,
        ),
        "Focus Bracketing: S2/Menu launch -> flg 0x43 bit 3, Far (+10p) & Both (-10/0/+10 with backlash) stacks, auto-restore start_pos, triggering gate",
    );
    // Regression check: focus_rls_ready_hook(0) allows internal stock_cap_trigger() when fbrk.running=1 && fbrk.triggering=1
    // (even with AF Focus Priority enabled & AF unlocked), while external S2 (triggering=0) aborts & blocks!
    if let Some(fbrk_s) = b.syms.get("fbrk") {
        let fva = fbrk_s.va();
        m.stub_on(b.sym("stock_rls_ready"), |_| Some(1));
        m.cpu.w8(fva + 3, 1); // running = 1
        m.cpu.w8(fva + 4, 0); // abort = 0
        m.cpu.w8(fva + 5, 1); // triggering = 1 (internal fbrk_worker shot)
        let allow_internal = m.call(b.sym("focus_rls_ready_hook"), &[0])?;
        let abort_after_internal = m.cpu.r8(fva + 4);
        m.cpu.w8(fva + 5, 0); // triggering = 0 (external user S2 press)
        let block_external = m.call(b.sym("focus_rls_ready_hook"), &[0x20])?;
        let abort_after_external = m.cpu.r8(fva + 4);
        m.cpu.fill_bytes(fva, 0, fbrk_s.size as usize);
        r.eq(
            (allow_internal, abort_after_internal, block_external, abort_after_external),
            (1, 0, 0, 1),
            "Focus Bracketing: internal shot passes focus_rls_ready_hook without self-abort; external S2 aborts",
        );
    }

    // 6. Auto-ETTR / Highlight-Weighted AE (256-bin hardware Y histogram + ae_meter_ev_hook)
    let a = model_addrs(b.img.model).capture;
    let (hw_hist_256, hw_hist_lv1, hw_hist_lv2, ae_lock_addr, ae_meter_site) = (
        a.hw_hist_256,
        a.hw_hist_lv1,
        a.hw_hist_lv2,
        a.ae_lock_addr,
        a.ae_meter_site,
    );
    r.eq(
        (
            b.img.bl_target(hw_hist_lv1),
            b.img.bl_target(hw_hist_lv2),
            b.img.bl_target(ae_meter_site),
        ),
        (
            Some(b.sym("ettr_hw_hist_hook")),
            Some(b.sym("ettr_hw_hist_hook")),
            Some(b.sym("ae_meter_ev_hook")),
        ),
        "Auto-ETTR BL hooks: LV1/LV2 -> ettr_hw_hist_hook, AE meter -> ae_meter_ev_hook",
    );

    let mut me = b.mach(0);
    me.load_nv_defaults();
    let s1_flag = Rc::new(std::cell::Cell::new(0u32));
    let expo_sub = Rc::new(std::cell::Cell::new(3u32)); // Aperture Priority (A)
    let expo_mode = Rc::new(std::cell::Cell::new(2u32)); // A
    let base_ev = Rc::new(std::cell::Cell::new(0x000A_0000u32)); // EV 10.0 Q16
    {
        let s1 = Rc::clone(&s1_flag);
        me.stub_on(b.sym("stock_s1_half_pressed"), move |_| Some(s1.get()));
        let es = Rc::clone(&expo_sub);
        me.stub_on(b.sym("stock_get_expo_sub"), move |_| Some(es.get()));
        let em = Rc::clone(&expo_mode);
        me.stub_on(b.sym("stock_get_expo_mode"), move |_| Some(em.get()));
        let ev = Rc::clone(&base_ev);
        me.stub_on(b.sym("stock_ae_meter_ev"), move |_| Some(ev.get()));
        me.stub_on(b.sym("stock_hw_hist_sync"), |_| Some(0));
    }
    let write_hist = |mach: &mut Machine, bin: usize, count: u32| {
        mach.cpu.fill_bytes(hw_hist_256, 0, 256 * 4);
        mach.w32(hw_hist_256 + (bin as u32) * 4, count);
    };

    me.call(b.sym("ettr_reset"), &[])?;
    me.call(b.sym("iq_set_night_lv"), &[0])?;
    me.w8(ae_lock_addr + 1, 0);
    me.w32(ae_lock_addr + 8, 0);

    // Off (mode 0): trim stays 0 and ae_meter_ev_hook passes base EV untouched
    me.call(b.sym("iq_set_hl_protect"), &[0])?;
    write_hist(&mut me, 254, 10_000);
    me.call(b.sym("ettr_hw_hist_hook"), &[0, 640, 426])?;
    let t_off = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;
    let ev_off = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;

    // Highlight Protect (mode 1): clipped highlight (bin 254) steps +0x2800/frame, clamps at +3.0 EV (+0x30000);
    // deadband (bin 240) holds steady; dark frame (bin 100) pulls back down to 0 and never goes negative
    me.call(b.sym("iq_set_hl_protect"), &[1])?;
    write_hist(&mut me, 254, 10_000);
    let t_hl_1 = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_hl_1 = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    for _ in 0..30 {
        me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    }
    let t_hl_max = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;
    write_hist(&mut me, 240, 10_000);
    let t_hl_db = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;

    // S1 half-press and AE-Lock freeze trim while keeping frozen trim active in ae_meter_ev_hook
    write_hist(&mut me, 100, 10_000);
    s1_flag.set(1);
    let t_s1_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    s1_flag.set(0);
    me.w8(ae_lock_addr + 1, 1);
    let t_ael_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_ael_kept = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    me.w8(ae_lock_addr + 1, 0);

    // Factory EV override (ae_lock_addr + 8 != 0): freezes step AND bypasses ae_meter_ev_hook
    me.w32(ae_lock_addr + 8, 0x000B_0000);
    let t_ovr_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_ovr_bypass = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    me.w32(ae_lock_addr + 8, 0);

    // Dark scene returns to 0 (downward-only, no negative lift)
    write_hist(&mut me, 100, 10_000);
    for _ in 0..30 {
        me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    }
    let t_hl_dark = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;

    // Bypass & reset in Manual (expo_sub==1), Movie (expo_mode==4), Playback (expo_mode==8), Night-LV (!=0)
    write_hist(&mut me, 254, 10_000);
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    expo_sub.set(1); // Manual
    let t_manual = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    expo_sub.set(3); // Aperture Priority again
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    expo_mode.set(4); // Movie
    let t_movie = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    expo_mode.set(2);
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    me.call(b.sym("iq_set_night_lv"), &[1])?;
    let t_night = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    me.call(b.sym("iq_set_night_lv"), &[0])?;
    me.call(b.sym("iq_set_hl_protect"), &[0])?;

    r.eq(
        [
            t_off, ev_off, t_hl_1, ev_hl_1, t_hl_max, t_hl_db, t_s1_hold, t_ael_hold, ev_ael_kept,
            t_ovr_hold, ev_ovr_bypass, t_hl_dark, t_manual, t_movie, t_night,
        ],
        [
            0, 0x000A_0000, 0x2800, 0x000A_2800, 0x0003_0000, 0x0003_0000, 0x0003_0000,
            0x0003_0000, 0x000D_0000, 0x0003_0000, 0x000A_0000, 0, 0, 0, 0,
        ],
        "Highlight Protect: pullback (+3 EV), deadband, downward-only floor, S1/AEL freeze+preserve, override/M/Movie/Night bypass",
    );

    Ok(())
}
