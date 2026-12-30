//! stock updater fixes: M5 NOR flasher retry source & bridge M6M (stage 2) patches

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use dp2m_emu::arm9::{Cpu, HookAction};
use dp2m_emu::fr80::Emulator;
use dp2m_emu::fr80::emu::RETURN;
use dp2m_emu::image::{CameraModel, IPL_LEN};

use super::common;

// ---- M5 NOR flasher (copied to 0x6A010000 & run from there) ----

const FLASHER_VA: u32 = 0x0057_1438;
const FLASHER_RAM: u32 = 0x6A01_0000;
const FLASHER_LEN: usize = 0x800;
const M5_DELTA: u32 = 0x0003_BF80;
const NOR: u32 = 0x0004_0000;
const OLD_NOR: u32 = 0x8600_0000;
const NEW_IMG: u32 = 0x8800_0000;
const IMG_HDR: u32 = 0x4080;
/// halfwords programmed in the test, stock does 0x400000
const PROG_HW: u32 = 0x200;

const fn fl(va: u32) -> u32 {
    va - FLASHER_VA + FLASHER_RAM
}

const fn old_hw(i: u32) -> u16 {
    0x1000 | i as u16
}

const fn new_hw(i: u32) -> u16 {
    0x5000 | i as u16
}

/// runs the flasher w/ one bad halfword in the first `bad_passes` passes -> (reported success, passes, NOR == new image)
fn run_flasher(firm: &[u8], bad_passes: u32) -> (bool, u32, bool) {
    let o = (FLASHER_VA - M5_DELTA) as usize;
    let mut code = firm[o..o + FLASHER_LEN].to_vec();
    let count = (0x0057_14DA - FLASHER_VA) as usize;
    assert_eq!(code[count..count + 4], 0x0040_0000u32.to_be_bytes(), "halfword count immediate");
    code[count..count + 4].copy_from_slice(&PROG_HW.to_be_bytes());

    let mut e = Emulator::new(&code, FLASHER_RAM);
    e.map_sdram(0x8008_0000, 0x1000);
    e.map_sdram(OLD_NOR, 0x1_0000);
    e.map_sdram(NEW_IMG, 0x1_0000);
    for i in 0..0x4000 {
        e.w16(OLD_NOR + i * 2, old_hw(i));
    }
    for i in 0..PROG_HW {
        e.w16(NEW_IMG + IMG_HDR + i * 2, new_hw(i));
    }
    e.r[15] = 0x8008_0800;

    // command cycles go to the chip, not into the array
    for va in [0x0057_152C, 0x0057_1538, 0x0057_1544, 0x0057_1550, 0x0057_155C, 0x0057_1608, 0x0057_1614, 0x0057_1620] {
        e.set_handler(fl(va), move |_| fl(va + 2));
    }
    let passes = Rc::new(Cell::new(0u32));
    let p = Rc::clone(&passes);
    e.set_handler(fl(0x0057_1568), move |c| {
        assert_eq!(c.r[1], 0x10, "chip erase command");
        p.set(p.get() + 1);
        for i in 0..PROG_HW {
            c.w16(NOR + i * 2, 0xFFFF);
        }
        fl(0x0057_156A)
    });
    let p = Rc::clone(&passes);
    e.set_handler(fl(0x0057_16BA), move |c| {
        if p.get() <= bad_passes {
            c.w16(NOR + 0x40, 0);
        }
        fl(0x0057_16BC)
    });
    e.set_handler(fl(0x0057_18D4), |c| c.rp); // delay
    let ok = Rc::new(Cell::new(None));
    for (va, res) in [(0x0057_17AE, true), (0x0057_1866, false)] {
        let ok = Rc::clone(&ok);
        e.set_handler(fl(va), move |_| {
            ok.set(Some(res));
            RETURN
        });
    }
    e.run(fl(0x0057_147C), 2_000_000).expect("flasher run");
    let good = (0..PROG_HW).all(|i| e.r16(NOR + i * 2) == new_hw(i));
    (ok.get().expect("flasher reached an end"), passes.get(), good)
}

#[test]
fn m5_flasher_retry_programs_the_new_image() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let stock = &b.stock[model.s2_off()..];
        assert_eq!(run_flasher(stock, 0), (true, 1, true), "{}: stock, clean pass", model.name());
        assert_eq!(run_flasher(stock, 1), (true, 2, false), "{}: stock retry reports success on garbage", model.name());
        assert_eq!(run_flasher(&b.firm, 0), (true, 1, true), "{}: clean pass", model.name());
        assert_eq!(run_flasher(&b.firm, 1), (true, 2, true), "{}: 2nd pass", model.name());
        assert_eq!(run_flasher(&b.firm, 2), (true, 3, true), "{}: 3rd pass", model.name());
        assert_eq!(run_flasher(&b.firm, 3), (false, 3, false), "{}: gives up", model.name());
    }
}

// ---- bridge M6M ----

const M5_GPIO: u32 = 0x9000_1000;
const SP: u32 = 0xA1FF_0000;
const ERASING_OFF: u32 = 0x18;

struct Bridge {
    m5_wait: [u32; 3],
    launch: u32,
    run: u32,
    err: u32,
    cave: u32,
    ram_check: u32,
    sio_busy: u32,
    dly: u32,
    scan: u32,
    pkg: u32,
    upd_run: u32,
    bat_mv: u32,
    bat_soc: u32,
    pwr_hold: u32,
    pwr_release: u32,
    boot_mv: u32,
    ui_lang: u32,
    draw_text: u32,
}

const fn addrs(model: CameraModel) -> Bridge {
    match model {
        CameraModel::Dp1m => Bridge {
            m5_wait: [0xA001_BBE4, 0xA001_BE00, 0xA001_BE38],
            launch: 0xA001_B7DC,
            run: 0xA016_7D28,
            err: 0xA016_7D56,
            cave: 0xA000_CC6C,
            ram_check: 0xA07C_01DC,
            sio_busy: 0xA007_4874,
            dly: 0xA007_1CBC,
            scan: 0xA000_D100,
            pkg: 0xA000_D25E,
            upd_run: 0xA000_D434,
            bat_mv: 0xA000_EE44,
            bat_soc: 0xA000_EE88,
            pwr_hold: 0xA003_E584,
            pwr_release: 0xA003_E5B2,
            boot_mv: 0xA07E_F6B2,
            ui_lang: 0xA016_63A2,
            draw_text: 0xA003_F6F0,
        },
        CameraModel::Dp2m => Bridge {
            m5_wait: [0xA001_BBB8, 0xA001_BDD4, 0xA001_BE0C],
            launch: 0xA001_B7B0,
            run: 0xA016_7530,
            err: 0xA016_755E,
            cave: 0xA000_CC74,
            ram_check: 0xA07A_D6FC,
            sio_busy: 0xA007_48AC,
            dly: 0xA007_1CD4,
            scan: 0xA000_D108,
            pkg: 0xA000_D266,
            upd_run: 0xA000_D43C,
            bat_mv: 0xA000_EE4C,
            bat_soc: 0xA000_EE90,
            pwr_hold: 0xA003_E59C,
            pwr_release: 0xA003_E5CA,
            boot_mv: 0xA07D_CBCA,
            ui_lang: 0xA016_5BAA,
            draw_text: 0xA003_F708,
        },
        CameraModel::Dp3m => Bridge {
            m5_wait: [0xA001_BDD4, 0xA001_BFF0, 0xA001_C028],
            launch: 0xA001_B9CC,
            run: 0xA016_7654,
            err: 0xA016_7682,
            cave: 0xA000_CE54,
            ram_check: 0xA07A_D7FC,
            sio_busy: 0xA007_49BC,
            dly: 0xA007_1DE4,
            scan: 0xA000_D2E8,
            pkg: 0xA000_D442,
            upd_run: 0xA000_D618,
            bat_mv: 0xA000_F028,
            bat_soc: 0xA000_F06C,
            pwr_hold: 0xA003_E75C,
            pwr_release: 0xA003_E78A,
            boot_mv: 0xA07D_CCCA,
            ui_lang: 0xA016_5C7E,
            draw_text: 0xA003_F8C8,
        },
    }
}

/// B746-style M5 update entry & upload fn sit at a fixed distance from the launch call / callee
const M5_UPDATE_BACK: u32 = 0x6A;
const M5_UPLOAD_BACK: u32 = 0x6E;

fn bl_target(s3: &[u8], va: u32) -> u32 {
    let o = (va - 0xA000_0000) as usize;
    let w = u32::from_be_bytes(s3[o..o + 4].try_into().unwrap());
    let off = ((((w >> 16) & 0x7FF) << 12) | ((w & 0x7FF) << 1)) as i32;
    let t = (va + 4).wrapping_add(((off << 9) >> 9) as u32);
    if w & 0x1800 == 0x0800 { t & !3 } else { t | 1 }
}

fn slice(pkg: &[u8], model: CameraModel) -> &[u8] {
    &pkg[0x80 + IPL_LEN..model.s2_off()]
}

/// bridge code w/ the kernel stubbed; `slept` sums dly_tsk
fn bridge_cpu(s3: &[u8], a: &Bridge) -> (Cpu, Rc<Cell<u64>>) {
    let mut cpu = Cpu::new();
    cpu.load_s3(s3);
    cpu.stub_range(0xA007_0000, 0xA007_6000, Some(0));
    let slept = Rc::new(Cell::new(0u64));
    let s = Rc::clone(&slept);
    cpu.add_hook(a.dly, move |c| {
        s.set(s.get() + u64::from(c.r[0]));
        HookAction::Return(Some(0))
    });
    (cpu, slept)
}

#[test]
fn bridge_patch_stays_in_its_lane() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        let (stock, built) = (&b.stock[0x80..model.s2_off()], &b.pkg[0x80..model.s2_off()]);
        assert_eq!(stock[..IPL_LEN], built[..IPL_LEN], "{}: IPL is stock", model.name());
        let mut ok: Vec<(u32, u32)> = vec![(a.cave, a.cave + 0x190), (a.launch + 0xC, a.launch + 0xE), (a.launch + 0x46, a.launch + 0x48)];
        ok.extend(a.m5_wait.iter().chain(&[a.launch, a.run, a.err]).map(|&s| (s, s + 4)));
        for (i, _) in stock.iter().zip(built).enumerate().skip(IPL_LEN).filter(|(_, (x, y))| x != y) {
            let va = 0xA000_0000 + (i - IPL_LEN) as u32;
            assert!(ok.iter().any(|&(lo, hi)| (lo..hi).contains(&va)), "{}: unexpected change @ {va:#010x}", model.name());
        }
    }
}

#[test]
fn bridge_m5_wait_is_bounded() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        for (pkg, bounded) in [(&b.stock, false), (&b.pkg, true)] {
            let s3 = slice(pkg, model);
            for site in a.m5_wait {
                // dead M5: ready line never comes back
                let (mut cpu, slept) = bridge_cpu(s3, &a);
                cpu.w32(M5_GPIO, 2);
                let r = cpu.call(bl_target(s3, site), &[], &[], SP, 1_000_000);
                assert_eq!(r.is_ok(), bounded, "{} {site:#x}: {r:?}", model.name());
                if bounded {
                    assert_eq!(slept.get(), 10_000, "{}: 10 s", model.name());
                }
                // M5 ready after 25 polls
                let (mut cpu, slept) = bridge_cpu(s3, &a);
                let left = Cell::new(25u32);
                cpu.add_hook(a.sio_busy, move |_| {
                    left.set(left.get().saturating_sub(1));
                    HookAction::Return(Some(u32::from(left.get() > 0)))
                });
                cpu.call(bl_target(s3, site), &[], &[], SP, 1_000_000).expect("wait returns");
                assert_eq!(slept.get(), 24, "{}: no extra wait", model.name());
            }
        }
    }
}

/// real M5 update fn w/ the SIO upload stubbed & an M5 that takes the launch command, then goes quiet
#[test]
fn bridge_waits_eight_minutes_for_the_m5() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        let stock_launch = bl_target(slice(&b.stock, model), a.launch) & !1;
        for (pkg, want_ms, want_flag) in [(&b.stock, 121 * 1000, 0), (&b.pkg, 241 * 2000, 1)] {
            let s3 = slice(pkg, model);
            for done_after in [None, Some(300_000u64)] {
                let (mut cpu, slept) = bridge_cpu(s3, &a);
                let upd = a.launch - M5_UPDATE_BACK;
                for off in [0x14, 0x18, 0x38, 0x3E, 0x8C, 0xA0, 0xC6] {
                    cpu.stub(bl_target(s3, upd + off), Some(1)); // hold, M5 get, read, close, open, seek, M5 put
                }
                cpu.stub(stock_launch - M5_UPLOAD_BACK, Some(0));
                cpu.stub(stock_launch, Some(0));
                cpu.w32(M5_GPIO, 2);
                let (s, ms) = (Rc::clone(&slept), done_after.unwrap_or(u64::MAX));
                cpu.add_hook(a.dly, move |c| {
                    s.set(s.get() + u64::from(c.r[0]));
                    if s.get() >= ms {
                        c.w32(M5_GPIO, 0);
                    }
                    HookAction::Return(Some(0))
                });
                let path = 0xA1FE_0000;
                cpu.write_bytes(path, b"I:\\x\0");
                let (ok, _) = cpu.call(upd | 1, &[8, path, 0x82_0000], &[], SP, 1_000_000).expect("M5 update returns");
                let fixed = want_flag == 1;
                assert_eq!(ok, u32::from(done_after.is_some() && fixed), "{}: result", model.name());
                assert_eq!(slept.get(), if fixed { done_after.unwrap_or(want_ms) } else { want_ms }, "{}: wait", model.name());
                assert_eq!(cpu.r32(a.ram_check + ERASING_OFF), want_flag, "{}: erasing flag", model.name());
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Case {
    kind: u32,
    mv: Option<u32>,
    soc: Option<u32>,
    boot_mv: u16,
    pkg_rc: u32,
    erasing: u32,
}

/// (result, calls made, power hold released)
fn stage2(s3: &[u8], a: &Bridge, k: Case) -> (u32, Vec<&'static str>, bool) {
    let (mut cpu, _) = bridge_cpu(s3, a);
    let log = Rc::new(RefCell::new(Vec::new()));
    let held = Rc::new(Cell::new(0u32));
    cpu.add_hook(a.scan, move |c| {
        if k.kind & 8 != 0 {
            c.write_bytes(c.r[0], b"I:\\DP2MV200.bin\0");
        }
        HookAction::Return(Some(k.kind))
    });
    let l = Rc::clone(&log);
    let flag = a.ram_check + ERASING_OFF;
    cpu.add_hook(a.pkg, move |c| {
        assert_eq!(c.r[0], 8);
        assert_eq!(c.read_cstr(c.r[1], 20), "I:\\DP2MV200.bin");
        l.borrow_mut().push("pkg");
        c.w32(flag, k.erasing);
        HookAction::Return(Some(k.pkg_rc))
    });
    let l = Rc::clone(&log);
    cpu.add_hook(a.upd_run, move |_| {
        l.borrow_mut().push("run");
        HookAction::Return(Some(k.pkg_rc))
    });
    let bat = |v: Option<u32>, wide: bool| {
        move |c: &mut Cpu| {
            if let Some(v) = v {
                if wide { c.w16(c.r[0], v as u16) } else { c.w8(c.r[0], v as u8) }
            }
            HookAction::Return(Some(if v.is_some() { 0 } else { 5 }))
        }
    };
    cpu.add_hook(a.bat_mv, bat(k.mv, true));
    cpu.add_hook(a.bat_soc, bat(k.soc, false));
    let h = Rc::clone(&held);
    cpu.add_hook(a.pwr_hold, move |c| {
        h.set(h.get() | c.r[0]);
        HookAction::Return(None)
    });
    let h = Rc::clone(&held);
    cpu.add_hook(a.pwr_release, move |c| {
        h.set(h.get() & !c.r[0]);
        HookAction::Return(None)
    });
    cpu.w16(a.boot_mv, k.boot_mv);
    cpu.w32(flag, 0xFFFF_FFFF);
    let (rc, _) = cpu.call(bl_target(s3, a.run), &[], &[], SP, 100_000).expect("stage 2 returns");
    (rc, log.take(), held.get() == 0)
}

#[test]
fn bridge_stage2_results() {
    const OK: Case = Case { kind: 8, mv: Some(3900), soc: Some(80), boot_mv: 3900, pkg_rc: 0, erasing: 1 };
    let cases: &[(&str, Case, u32, &[&str])] = &[
        ("package", OK, 0, &["pkg"]),
        ("package + C7xFRM.bin", Case { kind: 9, ..OK }, 0, &["pkg"]),
        ("package + Firm.bin", Case { kind: 10, ..OK }, 0, &["pkg"]),
        ("package + both", Case { kind: 11, ..OK }, 0, &["pkg"]),
        ("C7x_M6M5.bin", Case { kind: 4, ..OK }, 0, &["run"]),
        ("C7xFRM.bin", Case { kind: 1, ..OK }, 0, &["run"]),
        ("no card / file", Case { kind: 0, ..OK }, 4, &[]),
        ("Firm.bin only", Case { kind: 2, ..OK }, 4, &[]),
        ("Firm.bin + C7xFRM.bin", Case { kind: 3, ..OK }, 4, &[]),
        ("M6M write failed", Case { pkg_rc: 1, ..OK }, 1, &["pkg"]),
        ("M5 refused upload", Case { pkg_rc: 2, erasing: 0, ..OK }, 2, &["pkg"]),
        ("M5 went quiet", Case { pkg_rc: 2, erasing: 1, ..OK }, 6, &["pkg"]),
        ("low cell", Case { mv: Some(3399), ..OK }, 5, &[]),
        ("low soc", Case { mv: Some(3500), soc: Some(49), ..OK }, 5, &[]),
        ("sagging but charged", Case { mv: Some(3500), soc: Some(50), ..OK }, 0, &["pkg"]),
        ("no soc", Case { mv: Some(3650), soc: None, ..OK }, 0, &["pkg"]),
        ("no soc, low", Case { mv: Some(3649), soc: None, ..OK }, 5, &[]),
        ("no gauge, boot reading ok", Case { mv: None, soc: None, ..OK }, 0, &["pkg"]),
        ("no gauge, boot reading low", Case { mv: None, soc: None, boot_mv: 3300, ..OK }, 5, &[]),
    ];
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        for &(name, k, rc, calls) in cases {
            let got = stage2(slice(&b.pkg, model), &a, k);
            assert_eq!(got, (rc, calls.to_vec(), rc == 0), "{} {name}", model.name());
        }
    }
}

/// stock reports these as "Firmware update is complete." w/o having written anything
#[test]
fn stock_bridge_reports_complete_without_flashing() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        let s3 = slice(&b.stock, model);
        for kind in [0u32, 2, 3, 9, 10, 11] {
            let (mut cpu, _) = bridge_cpu(s3, &a);
            cpu.stub(a.scan, Some(kind));
            cpu.stub(a.pwr_hold, None);
            cpu.stub(a.pwr_release, None);
            cpu.add_hook(a.pkg, |_| panic!("stock flashes w/ a mixed card"));
            let (rc, _) = cpu.call(bl_target(s3, a.run), &[], &[], SP, 100_000).expect("stock returns");
            assert_eq!(rc, 0, "{} kind {kind}", model.name());
        }
    }
}

#[test]
fn bridge_error_screen_adds_a_hint() {
    let hints = [
        (1u32, None),
        (2, None),
        (3, None),
        (4, Some("No Firmware update file on memory card.")),
        (5, Some("Battery Empty")),
        (6, Some("Don't remove the battery yet!\u{a0}Wait 10 minutes first.")),
    ];
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let a = addrs(model);
        let s3 = slice(&b.pkg, model);
        for (code, want) in hints {
            let (mut cpu, _) = bridge_cpu(s3, &a);
            let log = Rc::new(RefCell::new(Vec::new()));
            let l = Rc::clone(&log);
            cpu.add_hook(bl_target(&b.stock[0x80 + IPL_LEN..], a.err), move |c| {
                l.borrow_mut().push(format!("err {}", c.r[0]));
                HookAction::Return(None)
            });
            let l = Rc::clone(&log);
            cpu.add_hook(a.draw_text, move |c| {
                let (mut s, mut rect) = (Vec::new(), [0u8; 8]);
                while c.r8(c.r[0] + s.len() as u32) != 0 {
                    s.push(c.r8(c.r[0] + s.len() as u32));
                }
                c.read_bytes(c.r[1], &mut rect);
                assert_eq!(rect, [0, 40, 1, 107, 2, 48, 0, 96], "x 40, y 363, 560 x 96 like the 2/2 screen");
                assert_eq!([c.r[2], c.r[3], c.r32(c.r[13]), c.r32(c.r[13] + 4), c.r32(c.r[13] + 8)], [0x28, 5, 0, 0x22, 1]);
                l.borrow_mut().push(String::from_utf8(s).unwrap());
                HookAction::Return(None)
            });
            let l = Rc::clone(&log);
            cpu.add_hook(a.draw_text + 0x262, move |_| {
                l.borrow_mut().push("show".into());
                HookAction::Return(None)
            });
            cpu.stub(a.ui_lang, Some(0));
            cpu.call(bl_target(s3, a.err), &[code], &[], SP, 100_000).expect("error screen returns");
            let mut seq = vec![format!("err {code}")];
            seq.extend(want.iter().flat_map(|h| [(*h).to_owned(), "show".to_owned()]));
            assert_eq!(log.take(), seq, "{}", model.name());
        }
    }
}
