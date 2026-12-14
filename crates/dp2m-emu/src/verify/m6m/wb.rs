//! custom WB: Kelvin or measured white point + G/M & A/B shift, written into stock preset 6

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::arm9::Cpu;
use crate::machine::Machine;
use crate::stock;

use super::super::{Build, Report, read_rows_mach};
use super::model_addrs;

const SCREEN_WB: u32 = 0x2C;
const SCREEN_WB_MEASURE: u32 = 0x20;

// Kim et al. cubic fit of the Planckian locus, CIE 1931 xy
fn planck(t: f64) -> (f64, f64) {
    let x = if t < 4000.0 {
        -0.266_123_9e9 / t.powi(3) - 0.234_358_9e6 / t.powi(2) + 0.877_695_6e3 / t + 0.179_910
    } else {
        -3.025_846_9e9 / t.powi(3) + 2.107_037_9e6 / t.powi(2) + 0.222_634_7e3 / t + 0.240_390
    };
    let y = if t < 4000.0 {
        -0.954_947_6 * x.powi(3) - 1.374_185_93 * x.powi(2) + 2.091_370_15 * x - 0.167_488_67
    } else {
        3.081_758_0 * x.powi(3) - 5.873_386_70 * x.powi(2) + 3.751_129_97 * x - 0.370_014_83
    };
    (x, y)
}

fn xy_uv((x, y): (f64, f64)) -> (f64, f64) {
    let d = -2.0 * x + 12.0 * y + 3.0;
    (4.0 * x / d, 6.0 * y / d)
}

fn uv_xy((u, v): (f64, f64)) -> (f64, f64) {
    let d = 2.0 * u - 8.0 * v + 4.0;
    (3.0 * u / d, 2.0 * v / d)
}

// locus point at `mired`, moved `duv` along the uv normal (+ = green), in Q16
fn target(mired: f64, duv: f64) -> (i64, i64) {
    let (u, v) = xy_uv(planck(1e6 / mired));
    let (u1, v1) = xy_uv(planck(1e6 / (mired - 0.5)));
    let (u2, v2) = xy_uv(planck(1e6 / (mired + 0.5)));
    let (tu, tv) = (u2 - u1, v2 - v1);
    let l = tu.hypot(tv);
    let (mut nu, mut nv) = (-tv / l, tu / l);
    if nv < 0.0 {
        (nu, nv) = (-nu, -nv);
    }
    let (x, y) = uv_xy((u + duv * nu, v + duv * nv));
    ((x * 65536.0).round() as i64, (y * 65536.0).round() as i64)
}

fn near(got: (u32, u32), want: (i64, i64), tol: i64) -> bool {
    (i64::from(got.0) - want.0).abs() <= tol && (i64::from(got.1) - want.1).abs() <= tol
}

// menu row drawn: (row, selected, label, value)
type Row = (u32, u32, String, String);

// M5 link call: 'h' hold, 's' CWB send (x, y), 'r' release
type Link = (char, f64, f64);

const E_TMOUT: u32 = -50i32 as u32;

// stock NOR id 0x10 stand-in: x = y = 0.5
fn nor_cwb(cpu: &mut Cpu) {
    let buf = cpu.r[2];
    for (i, w) in [0x3FE0_0000u32, 0, 0x3FE0_0000, 0].into_iter().enumerate() {
        cpu.w32(buf + 4 * i as u32, w);
    }
}

fn dbl(cpu: &Cpu, va: u32) -> f64 {
    let mut d = [0u8; 8];
    cpu.read_bytes(va, &mut d);
    f64::from_be_bytes(d)
}

// M5 link stubbed; stock CWB write itself runs through the hooked NOR read
fn stub_link(m: &mut Machine, b: &Build, a: &super::WbAddrs, flg: &Rc<Cell<u32>>) -> Rc<RefCell<Vec<Link>>> {
    let link = Rc::new(RefCell::new(Vec::<Link>::new()));
    for (name, tag) in [("stock_m5_hold", 'h'), ("stock_m5_release", 'r')] {
        let l = Rc::clone(&link);
        m.stub_on(b.sym(name), move |_| {
            l.borrow_mut().push((tag, 0.0, 0.0));
            Some(0)
        });
    }
    {
        let l = Rc::clone(&link);
        m.stub_on(a.cwb_send, move |cpu| {
            l.borrow_mut().push(('s', dbl(cpu, cpu.r[0]), dbl(cpu, cpu.r[1])));
            Some(0)
        });
    }
    {
        let f = Rc::clone(flg);
        m.stub_on(b.sym("stock_twai_flg"), move |_| Some(f.get()));
    }
    m.stub_on(b.sym("stock_nor_read"), |cpu| {
        nor_cwb(cpu);
        Some(0)
    });
    m.stub(a.cwb_pre, Some(0));
    m.stub(a.cwb_post, Some(0));
    m.stub(b.sym("stock_dly_tsk"), Some(0));
    link
}

pub(super) fn check_custom_wb(b: &Build, r: &mut Report) -> Result<(), String> {
    let a = model_addrs(b.img.model).wb;
    let slot = a.presets + 0x30;

    // 1. AWB init & measure call sites, WB list Custom row
    let mut m = b.mach(0);
    let wb_tbl = m.menu_table(6)?;
    // stock menu refresh rewrites the Custom row extra from a const
    m.call(a.custom_refresh, &[])?;
    let wb_rows = read_rows_mach(&m, wb_tbl, 9);
    r.eq(
        (
            b.stock.bl_target(a.boot_site),
            b.img.bl_target(a.boot_site),
            b.stock.bl_target(a.meas_site),
            b.img.bl_target(a.meas_site),
            wb_rows.get(7).map(|w| (w.value(), w.extra())),
            a.custom_extra == wb_tbl + 7 * 32 + 28,
        ),
        (
            Some(b.sym("stock_awb_preset_gains")),
            Some(b.sym("wb_boot_hook")),
            Some(b.sym("stock_awb_meas_store")),
            Some(b.sym("wb_meas_hook")),
            Some((8, b.sym("wb_screen_open") | 1)),
            true,
        ),
        "custom WB: AWB init & measure BLs hooked, WB list Custom (v=8) opens wb_screen after the stock menu refresh",
    );

    m.load_nv_defaults();
    let wb_menu = Rc::new(Cell::new(1u32));
    let picks = Rc::new(RefCell::new(Vec::<u32>::new()));
    let gains = Rc::new(Cell::new(0u32));
    let meas = Rc::new(Cell::new((0u32, 0u32)));
    {
        let v = Rc::clone(&wb_menu);
        m.stub_on(b.sym("stock_wb_get"), move |_| Some(v.get()));
    }
    {
        let p = Rc::clone(&picks);
        m.stub_on(b.sym("stock_awb_preset"), move |cpu| {
            p.borrow_mut().push(cpu.r[0]);
            Some(0)
        });
    }
    {
        let g = Rc::clone(&gains);
        m.stub_on(b.sym("stock_awb_preset_gains"), move |_| {
            g.set(g.get() + 1);
            Some(0)
        });
    }
    {
        let ms = Rc::clone(&meas);
        m.stub_on(b.sym("stock_awb_meas_store"), move |cpu| {
            let (x, y) = ms.get();
            cpu.w32(slot, x);
            cpu.w32(slot + 4, y);
            Some(0)
        });
    }
    let flg = Rc::new(Cell::new(0u32));
    let link = stub_link(&mut m, b, &a, &flg);
    let cfg = m.call(b.sym("wb_cfg"), &[])?;
    let set = |m: &mut Machine, k: i8, gm: i8, ab: i8, src: u8| {
        m.wr(cfg, &[k as u8, gm as u8, ab as u8, src]);
    };
    let rd_slot = |m: &Machine| (m.u32(slot), m.u32(slot + 4));
    let sync = b.sym("wb_sync");

    // 2. nothing touches preset 6 before AWB init has read the measured point
    m.w32(slot, 0x1234);
    m.w32(slot + 4, 0x5678);
    set(&mut m, 0, 0, 0, 1);
    wb_menu.set(8);
    m.call(sync, &[])?;
    let pre = (rd_slot(&m), picks.borrow().len());
    set(&mut m, 0, 0, 0, 0);
    m.w32(slot, 0x5C28);
    m.w32(slot + 4, 0x5C28);
    m.call(b.sym("wb_boot_hook"), &[])?;
    r.eq(
        (pre, rd_slot(&m), gains.get()),
        (((0x1234, 0x5678), 0), (0x5C28, 0x5C28), 1),
        "custom WB: wb_sync idle before AWB init; boot hook keeps the measured point & runs stock preset gains",
    );

    // 3. Kelvin follows the Planckian locus; A/B is 5 mired a step, G/M 0.002 Duv toward green
    let mut bad = Vec::new();
    for kelvin in [2700i32, 3200, 4000, 5000, 5500, 6500, 7500, 9000] {
        let k = (kelvin / 100 - 55) as i8;
        for (gm, ab, tol) in [(0i8, 0i8, 8i64), (0, 2, 8), (0, -9, 8), (0, 9, 8), (1, 0, 16), (-1, -3, 16)] {
            picks.borrow_mut().clear();
            set(&mut m, k, gm, ab, 1);
            m.call(sync, &[])?;
            let want = target(1e6 / f64::from(kelvin) + 5.0 * f64::from(ab), 0.002 * f64::from(gm));
            let got = rd_slot(&m);
            if !near(got, want, tol) || *picks.borrow() != [6] {
                bad.push((kelvin, gm, ab, got, want));
            }
        }
    }
    r.eq(bad, vec![], "custom WB: Kelvin 2700..9000 K + A/B/G/M shift lands on the Planckian target, preset 6 reselected");

    // 4. measured source: no shift keeps the point as is; shifts match Kelvin on the same locus row (5000 K = 200 mired)
    set(&mut m, -5, 0, 0, 1);
    m.call(sync, &[])?;
    let base = rd_slot(&m);
    m.w32(slot, base.0);
    m.w32(slot + 4, base.1);
    set(&mut m, 0, 0, 0, 0);
    m.call(b.sym("wb_boot_hook"), &[])?;
    let mut diff = Vec::new();
    for (gm, ab) in [(0i8, 0i8), (3, -2), (-9, 9), (9, -9)] {
        set(&mut m, -5, gm, ab, 1);
        m.call(sync, &[])?;
        let kv = rd_slot(&m);
        set(&mut m, -5, gm, ab, 0);
        m.call(sync, &[])?;
        let mv = rd_slot(&m);
        if kv != mv || (gm == 0 && ab == 0 && mv != base) {
            diff.push((gm, ab, kv, mv));
        }
    }
    wb_menu.set(1);
    picks.borrow_mut().clear();
    m.call(sync, &[])?;
    r.eq(
        (diff, picks.borrow().len()),
        (vec![], 0),
        "custom WB: measured point (5000 K row) w/ shifts equals 5000 K w/ same shifts; no preset reselect outside Custom",
    );

    // 5. a new measurement becomes the source & drops the shifts, Kelvin is kept
    meas.set((0x5A00, 0x5B00));
    set(&mut m, 10, 3, -2, 1);
    m.call(b.sym("wb_meas_hook"), &[0, 0])?;
    r.eq(
        (m.rd(cfg, 4), rd_slot(&m)),
        (vec![10, 0, 0, 0], (0x5A00, 0x5B00)),
        "custom WB: measure hook switches source to Measured, clears G/M & A/B, keeps the new point",
    );

    // 6. screen 0x2C
    let posts = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let rows = Rc::new(RefCell::new(Vec::<Row>::new()));
    let title = Rc::new(RefCell::new(String::new()));
    {
        let p = Rc::clone(&posts);
        m.stub_on(b.sym("stock_screen_post"), move |cpu| {
            p.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
    }
    m.stub_on(b.sym("stock_osd_clear_bg"), |_| Some(0));
    m.stub_on(b.sym("stock_qs_draw_bar_bg"), |_| Some(0));
    m.stub_on(b.sym("stock_osd_commit"), |_| Some(0));
    {
        let t = Rc::clone(&title);
        m.stub_on(b.sym("stock_draw_title_bar"), move |cpu| {
            *t.borrow_mut() = cpu.read_cstr(cpu.r[0], 64);
            Some(0)
        });
    }
    {
        let dr = Rc::clone(&rows);
        m.stub_on(b.sym("stock_draw_menu_row"), move |cpu| {
            let sp = cpu.r[13];
            let (lbl, val) = (cpu.r32(sp), cpu.r32(sp + 4));
            dr.borrow_mut().push((cpu.r[0], cpu.r[1], cpu.read_cstr(lbl, 64), cpu.read_cstr(val, 64)));
            Some(0)
        });
    }
    let scr = b.sym("wb_screen");
    let shown = |rows: &RefCell<Vec<Row>>| -> Vec<Row> {
        let mut v = rows.borrow().clone();
        v.sort_by_key(|x| x.0);
        v.dedup_by_key(|x| x.0);
        v
    };
    m.call(b.sym("wb_screen_open"), &[])?;
    set(&mut m, 0, 0, 0, 0);
    rows.borrow_mut().clear();
    m.call(scr, &[4, 0])?;
    let opened = shown(&rows);
    let s = |x: &str| x.to_owned();
    r.eq(
        (posts.borrow().clone(), title.borrow().clone(), opened),
        (
            vec![(1, SCREEN_WB)],
            s("Custom WB"),
            vec![
                (0, 1, s("Measure White"), s(">")),
                (1, 0, s("White Point"), s("Measured")),
                (2, 0, s("Color Temp."), s("5500K")),
                (3, 0, s("G/M Shift"), s("0")),
                (4, 0, s("A/B Shift"), s("0")),
            ],
        ),
        "custom WB: screen 0x2C opens on Measure White w/ Measured, 5500K, no shift",
    );

    // Down x2 -> Color Temp., Right +100 K (source -> Kelvin), dial back twice; G/M Left x3; A/B Right x2
    for (msg, arg) in [(5u32, 3u32), (5, 3), (5, 5), (5, 0x20), (5, 0x20), (5, 3), (5, 4), (5, 4), (5, 4), (5, 3), (5, 5), (5, 5)] {
        m.call(scr, &[msg, arg])?;
    }
    rows.borrow_mut().clear();
    m.call(scr, &[4, 2])?;
    let vals: Vec<String> = shown(&rows).into_iter().map(|x| x.3).collect();
    let cfg_now = m.rd(cfg, 4);
    posts.borrow_mut().clear();
    m.call(scr, &[5, 3])?;
    m.call(scr, &[5, 1])?;
    m.call(scr, &[5, 2])?;
    m.call(scr, &[5, 1])?;
    r.eq(
        (vals, cfg_now, posts.borrow().clone()),
        (
            vec![s(">"), s("Kelvin"), s("5400K"), s("G3"), s("B2")],
            vec![(54 - 55) as u8, (-3i8) as u8, 2, 1],
            vec![(1, SCREEN_WB_MEASURE), (3, 0)],
        ),
        "custom WB: screen 0x2C steps Kelvin/G/M/A/B, Kelvin edit picks Kelvin source, OK on Measure White opens stock screen 0x20",
    );

    // 7. NOR record: pre-wb 0x1C4 B record keeps its settings, current record keeps wb[], bad CRC resets
    let nor_buf = 0xA092_0000u32;
    let nv_dst = 0xA092_1000u32;
    // crc_at: CS_WB_OFF = pre-wb layout, CS_CRC_OFF = current; flip corrupts the CRC
    let load = |m: &mut Machine, crc_at: usize, wb: [u8; 4], flip: u32| -> Result<(u32, Vec<u8>), String> {
        let rec = nor_buf + 0x400;
        m.wr(nor_buf, &[0u8; 0x600]);
        m.w32(rec, stock::CS_MAGIC);
        m.w16(rec + stock::CS_PREFS_OFF as u32, 1 << 9);
        if crc_at == stock::CS_CRC_OFF {
            m.wr(rec + stock::CS_WB_OFF as u32, &wb);
        }
        let crc = stock::cs_crc32(&m.rd(rec, crc_at));
        m.w32(rec + crc_at as u32, crc ^ flip);
        m.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
        Ok((m.call(b.sym("iq_get_pocket_lock"), &[])?, m.rd(cfg, 4)))
    };
    let got = (
        load(&mut m, stock::CS_WB_OFF, [0; 4], 0)?,
        load(&mut m, stock::CS_CRC_OFF, [0xFB, 3, 0xFE, 1], 0)?,
        load(&mut m, stock::CS_CRC_OFF, [0xFB, 3, 0xFE, 1], 1)?,
    );
    r.eq(
        got,
        ((1, vec![0; 4]), (1, vec![0xFB, 3, 0xFE, 1]), (0, vec![0; 4])),
        "custom WB: cs load upgrades a 0x1C4 B record w/ wb[] = 0, keeps wb[] in the 0x1C8 B record, resets on bad CRC",
    );

    // 8. stills use M5's own copy of the custom point: preset 6 goes out through stock CWB write
    let q = |(x, y): (u32, u32)| -> Vec<Link> { vec![('h', 0.0, 0.0), ('s', f64::from(x) / 65536.0, f64::from(y) / 65536.0), ('r', 0.0, 0.0)] };
    let push = b.sym("wb_push");
    set(&mut m, -5, 0, 0, 1);
    m.call(sync, &[])?;
    let p0 = rd_slot(&m);
    link.borrow_mut().clear();
    m.call(push, &[])?;
    let first = link.take();
    m.call(push, &[])?;
    let same = link.take();
    set(&mut m, -5, 2, -1, 1);
    m.call(sync, &[])?;
    let p1 = rd_slot(&m);
    flg.set(E_TMOUT);
    m.call(push, &[])?;
    flg.set(0);
    m.call(push, &[])?;
    m.call(push, &[])?;
    let retry = link.take();
    r.eq(
        (b.stock.bl_target(a.cwb_site), b.img.bl_target(a.cwb_site), first, same, retry),
        (Some(b.sym("stock_nor_read")), Some(b.sym("wb_cwb_read")), q(p0), vec![], [q(p1), q(p1)].concat()),
        "custom WB: CWB write's NOR read hooked; wb_push sends preset 6 to M5 once per change & again after a failed write",
    );

    // 9. half-press unwinds the screen stack w/o telling 0x2C: the unwind hook pushes when 0x2C is above the target
    let stack = b.img.stock().screen_stack;
    let switched = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    {
        let sw = Rc::clone(&switched);
        m.stub_on(b.sym("stock_scr_switch"), move |cpu| {
            sw.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
    }
    let mut pushed = Vec::new();
    for (i, (scr, to)) in [(&[0x15u8, 0x1B, 0x2C][..], 0x15u32), (&[0x15, 0x1A, 0x2C, 0x20], 0x1A), (&[0x15, 0x1B, 0x2C], 0x2C), (&[0x15, 0x1B, 0x2C, 0x20], 0x20), (&[0x15, 0x1B], 0x15), (&[0x15, 0x1B, 0x2C], 0x22)].into_iter().enumerate() {
        set(&mut m, -5, (i % 2) as i8 * 2 - 1, i as i8, 1);
        m.call(sync, &[])?;
        let mut st = [0u8; 8];
        st[..scr.len()].copy_from_slice(scr);
        m.wr(stack, &st);
        m.call(b.sym("wb_scr_switch"), &[to, 1])?;
        pushed.push(link.take().len() / 3);
    }
    r.eq(
        (b.stock.bl_target(a.scr_site), b.img.bl_target(a.scr_site), pushed, switched.borrow().len()),
        (Some(b.sym("stock_scr_switch")), Some(b.sym("wb_scr_switch")), vec![1, 1, 0, 0, 0, 0], 6),
        "custom WB: stack unwind pushes only when it closes 0x2C, then runs the stock switch",
    );

    // 10. before AWB init the stock NOR point goes out untouched & wb_push stays idle
    let mut f = b.mach(0);
    let link = stub_link(&mut f, b, &a, &flg);
    f.call(push, &[])?;
    let idle = link.take();
    let ok = f.call(b.sym("stock_cwb_write"), &[])?;
    r.eq(
        (idle, ok, link.take()),
        (vec![], 1, vec![('s', 0.5, 0.5)]),
        "custom WB: before AWB init wb_push is idle & stock CWB write sends NOR id 0x10 as is",
    );
    Ok(())
}
