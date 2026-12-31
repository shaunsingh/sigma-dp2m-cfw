//! the M6M's own link code (final firmware & Sigma's bridge) w/ an M5 that has nothing but the rescue program: from the
//! power switch to the serial blocks it's the real code, the kernel & the serial port's DMA are the test's

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use dp2m_emu::arm9::{Cpu, HookAction};
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor};
use dp2m_emu::image::CameraModel;

use super::common::{self, BuiltModel};
use super::m5boot::{Start, armed, power_on};
use super::m5rescue::Rescue;
use super::updater::{addrs, bl_target, slice};

const M5_DELTA: u32 = 0x0003_BF80;
const SP: u32 = 0xA1FF_0000;
const GPIO: u32 = 0x9000_1000;
const M5_POWER: u32 = 0x9000_1028;
/// addresses in here are the DP1M's: this part of the code is the same everywhere, up to where it's linked
const XFER: u32 = 0xA001_DEC0;
const TASK: u32 = 0xA001_DA18;
const SLP_SITE: u32 = 0xA001_DA50;
const VERSION: u32 = 0xA001_D674;
const HOLD: u32 = 0xA001_D5EE;
const RELEASE: u32 = 0xA001_D57C;
const UPDATE: u32 = 0xA001_D7CA;
const TIMEOUT: u32 = -50i32 as u32;

#[derive(Default)]
struct M5 {
    nor: Option<Nor>,
    on: Option<Box<Rescue>>,
    /// how often it got switched on
    starts: u32,
    ms: u64,
    /// ready edges the flag has been cleared for
    seen: u32,
    sems: HashMap<u32, i32>,
    /// commands that got through
    cmds: Vec<u8>,
    /// somebody woke the link task up
    wakes: u32,
}

impl M5 {
    fn sleep(&mut self, ms: u64) {
        self.ms += ms;
        if let Some(r) = &mut self.on {
            r.sleep(ms);
        }
    }

    fn off(&mut self) {
        if let Some(mut r) = self.on.take() {
            self.nor = r.e.nor.take();
        }
    }

    /// ready, busy
    fn lines(&mut self, c: &mut Cpu) {
        let (ready, busy) = self.on.as_mut().map_or((false, false), |r| (r.sio().ready(), r.busy()));
        c.w32(GPIO, c.r32(GPIO) & !3 | u32::from(ready) | (u32::from(busy) << 1));
    }
}

struct M6m {
    cpu: Cpu,
    s3: Vec<u8>,
    /// where `stock_m5_xfer` is
    xfer: u32,
    m5: Rc<RefCell<M5>>,
    /// link task, asleep
    task: [u32; 16],
}

impl M6m {
    fn new(s3: &[u8], xfer: u32, nor: Nor) -> Self {
        let mut cpu = Cpu::new();
        cpu.load_s3(s3);
        cpu.stub_range(0xA007_0000, 0xA007_8000, Some(0));
        let m5 = Rc::new(RefCell::new(M5 { nor: Some(nor), ..M5::default() }));
        let mut m = Self { cpu, s3: s3.to_vec(), xfer, m5, task: [0; 16] };
        assert_eq!(&m.s3[(m.at(HOLD) - 0xA000_0000) as usize..][..4], [0xB5, 0x1C, 0x20, 0x16], "hold");
        // the camera's own business
        for site in [0xA001_D5BE, 0xA001_E12C, 0xA001_D6A6, 0xA001_D58E] {
            m.cpu.stub(m.callee(site), None);
        }
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D5F2, move |c| {
            // 0x26: the link task steps aside, it's not running here
            if c.r[0] != 0x26 {
                let mut l = l.borrow_mut();
                let n = l.sems.entry(c.r[0]).or_default();
                *n += 1;
                assert_eq!(*n, 1, "deadlock: semaphore {:#x}", c.r[0]);
            }
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D66E, move |c| {
            *l.borrow_mut().sems.entry(c.r[0]).or_default() -= 1;
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D668, move |c| {
            l.borrow_mut().wakes += u32::from(c.r[0] == 8);
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D61E, move |c| {
            l.borrow_mut().sleep(c.r[0].into());
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D634, move |c| {
            let (flag, ms) = (c.r[0], c.r32_be(c.r[13]));
            assert!((1..=10_000).contains(&ms), "waits {ms} ms");
            let mut l = l.borrow_mut();
            for _ in 0..=ms {
                let edges = l.on.as_mut().map_or(0, |r| r.sio().edges);
                if flag == 0x35 && edges != l.seen {
                    l.lines(c);
                    return HookAction::Return(Some(0));
                }
                l.sleep(1);
            }
            l.lines(c);
            HookAction::Return(Some(TIMEOUT))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_D5B6, move |c| {
            if c.r[0] == 0x35 {
                let mut l = l.borrow_mut();
                l.seen = l.on.as_mut().map_or(0, |r| r.sio().edges);
            }
            HookAction::Return(Some(0))
        });
        // serial blocks
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_DCCA, move |c| {
            let mut b = vec![0; c.r[2] as usize];
            c.read_bytes(c.r[1], &mut b);
            if let Some(r) = &mut l.borrow_mut().on {
                r.sio().clock(&b);
            }
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.m5);
        m.hook(0xA001_DCA0, move |c| {
            let n = c.r[2] as usize;
            let mut l = l.borrow_mut();
            let b = l.on.as_mut().map_or(vec![0xFF; n], |r| r.sio().clock(&vec![0xFF; n]));
            if b[0] == 0xF8 {
                l.cmds.push(b[2]);
            }
            c.write_bytes(c.r[1], &b);
            HookAction::Return(Some(0))
        });
        // the code behind these runs as well
        let l = Rc::clone(&m.m5);
        m.cpu.add_hook(m.at(0xA001_D594), move |_| {
            let mut l = l.borrow_mut();
            l.starts += 1;
            let (nor, n) = (l.nor.take().expect("off"), l.starts);
            let Start::Rescue(r) = power_on(nor, n.into()) else { panic!("core") };
            (l.on, l.seen) = (Some(r), 0);
            HookAction::Continue
        });
        let l = Rc::clone(&m.m5);
        m.cpu.add_hook(m.at(0xA001_D6A0), move |_| {
            l.borrow_mut().off();
            HookAction::Continue
        });
        let l = Rc::clone(&m.m5);
        m.cpu.add_hook(m.at(0xA001_D704), move |c| {
            l.borrow_mut().lines(c);
            HookAction::Continue
        });
        m
    }

    fn at(&self, dp1m: u32) -> u32 {
        dp1m - XFER + self.xfer
    }

    fn callee(&self, site: u32) -> u32 {
        bl_target(&self.s3, self.at(site)) & !1
    }

    fn hook(&mut self, site: u32, f: impl FnMut(&mut Cpu) -> HookAction + 'static) {
        self.cpu.add_hook(self.callee(site), f);
    }

    /// file & system calls on the way
    fn files(&mut self) {
        for site in [0xA001_D78C, 0xA001_D7DE, 0xA001_D808, 0xA001_D898, 0xA001_D9D6, 0xA001_D8F4, 0xA001_D922] {
            self.cpu.stub(self.callee(site), Some(0));
        }
        for site in [0xA001_D7F0, 0xA001_D802, 0xA001_D86A, 0xA001_D9AA, 0xA001_D9B2] {
            self.cpu.stub(self.callee(site), Some(u32::from(site < 0xA001_D900)));
        }
    }

    fn word(&self, at: u32) -> u32 {
        let o = (self.at(at) - 0xA000_0000) as usize;
        u32::from_be_bytes(self.s3[o..o + 4].try_into().unwrap())
    }

    /// how many want the M5 on
    fn users(&self) -> u16 {
        self.cpu.r16(self.word(0xA001_D63C) + 2)
    }

    fn on(&self) -> bool {
        let on = self.cpu.r32(M5_POWER) & 4 != 0;
        assert_eq!(on, self.m5.borrow().on.is_some());
        on
    }

    /// r0, ms
    fn call(&mut self, f: u32, args: &[u32]) -> (u32, u64) {
        let t0 = self.m5.borrow().ms;
        let r = self.cpu.call(self.at(f) | 1, args, &[], SP, 40_000_000).unwrap_or_else(|e| panic!("{f:#x}: {e}")).0;
        assert!(self.m5.borrow().sems.values().all(|&n| n == 0), "{f:#x}: {:x?}", self.m5.borrow().sems);
        (r, self.m5.borrow().ms - t0)
    }

    /// the link task, up to where it goes to sleep. ms
    fn task(&mut self, start: bool) -> u64 {
        let t0 = self.m5.borrow().ms;
        let slp = self.callee(SLP_SITE);
        if start {
            self.cpu.r[13] = SP - 0x4000;
            self.cpu.branch_exchange(self.at(TASK) | 1);
        } else {
            // woken up
            self.cpu.r = self.task;
            self.cpu.branch_exchange(self.task[14]);
        }
        self.cpu.run(slp, 40_000_000).expect("link task goes to sleep");
        self.task = self.cpu.r;
        assert!(self.m5.borrow().sems.values().all(|&n| n == 0), "sleeps w/ {:x?}", self.m5.borrow().sems);
        self.m5.borrow().ms - t0
    }
}

/// an M5 that a cut has left w/o a core
fn dead(b: &BuiltModel) -> Nor {
    let mut nor = Nor::new(&armed(&b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN]), 1);
    nor.patch(0x48_0000, &vec![0xFF; 0x15_0000]);
    nor.patch(0x9_0000, &[0, 0]);
    nor
}

fn bridge(b: &BuiltModel, model: CameraModel) -> M6m {
    // the first wait for the busy line is @ 0xA001DC3C
    let xfer = addrs(model).m5_wait[0] + (XFER - 0xA001_DC3C);
    M6m::new(slice(&b.pkg, model), xfer, dead(b))
}

/// both firmwares of all the models
fn each(f: &(impl Fn(&str, M6m) + Sync)) {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            let Some(b) = common::built_model(model) else { continue };
            let fin = b.build.sym("stock_m5_xfer") & !1;
            s.spawn(move || f(&format!("{} final", model.name()), M6m::new(b.build.img.s3(), fin, dead(b))));
            s.spawn(move || f(&format!("{} bridge", model.name()), bridge(b, model)));
        }
    });
}

/// the task that owns the link: asks for the version when the camera starts & switches the M5 off again. later on it
/// doesn't
#[test]
fn camera_starts_w_a_rescue_only_m5() {
    each(&|name, mut m| {
        let ms = m.task(true);
        println!("{name}: link task starts in {ms} ms, commands {:x?}", m.m5.borrow().cmds);
        assert_eq!((m.m5.borrow().starts, m.on(), m.users()), (1, false, 0), "{name}");
        assert_eq!(m.m5.borrow().cmds, [0x86]);
        assert!(ms < 200, "{name}: {ms} ms");
        // somebody wants the M5: polls it a few times & sleeps, still there for the next one
        m.call(HOLD, &[]);
        assert!(m.on());
        // switching it on is what wakes the task up
        assert_eq!((m.m5.borrow().starts, m.m5.borrow().wakes), (2, 2), "{name}");
        let ms = m.task(false);
        assert!(ms < 1000, "{name}: {ms} ms");
        assert_eq!((m.on(), m.users()), (true, 1));
        assert!(m.m5.borrow().cmds[1..].iter().all(|&c| c == 0x83) && m.m5.borrow().cmds.len() == 12, "{name}: {:x?}", m.m5.borrow().cmds);
        // seen on a DP1M: nobody wakes it up any more, so the M5 stays on until the camera is off
        m.call(RELEASE, &[]);
        assert_eq!((m.on(), m.users(), m.m5.borrow().wakes), (true, 0, 2), "{name}");
        m.call(HOLD, &[]);
        m.call(RELEASE, &[]);
        assert_eq!((m.on(), m.users(), m.m5.borrow().wakes, m.m5.borrow().starts), (true, 0, 2, 2), "{name}");
    });
}

/// everything else in there that talks to the M5: comes back, w/ an error, & lets go of it
#[test]
fn every_m5_command_comes_back() {
    each(&|name, mut m| {
        m.files();
        let path = 0xA1FE_0000;
        m.cpu.write_bytes(path, b"I:\\x\0");
        let calls: [(&str, u32, &[u32], u32); 9] = [
            ("version", VERSION, &[], 0),
            ("M5 -> RAM", 0xA001_D732, &[0xA1C0_0000, 0x80_6000, 0x2000], 0),
            ("custom WB", 0xA001_D782, &[], 0),
            ("update, package", UPDATE, &[8, path, 0x82_0000], 0),
            ("update, Firm.bin", UPDATE, &[2, path, 0], 0),
            ("adjust 1", 0xA001_D8A0, &[], 0),
            ("adjust 2", 0xA001_D8E4, &[], 0),
            ("adjust 3", 0xA001_D95E, &[], 0),
            ("lens", 0xA001_D9A8, &[], 0),
        ];
        for (what, f, args, ok) in calls {
            m.cpu.w16(m.word(0xA001_D63C) + 2, 0);
            m.m5.borrow_mut().cmds.clear();
            let (r, ms) = m.call(f, args);
            println!("{name}: {what}: {r:#x} after {ms} ms, commands {:x?}, users {}", m.m5.borrow().cmds, m.users());
            assert!(ms < 15_000, "{name} {what}: {ms} ms");
            assert!(!m.m5.borrow().cmds.is_empty(), "{name} {what}");
            if f == UPDATE {
                assert_eq!((r, m.m5.borrow().cmds.as_slice(), m.users()), (ok, &[0x7F][..], 0), "{name} {what}");
            }
        }
    });
}

/// a shot that has made it to the M5's queue
#[test]
fn a_shot_gets_refused() {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            let Some(b) = common::built_model(model) else { continue };
            s.spawn(move || {
                let xfer = b.build.sym("stock_m5_xfer") & !1;
                let mut m = M6m::new(b.build.img.s3(), xfer, dead(b));
                m.task(true);
                m.call(HOLD, &[]);
                let cmd20 = b.build.sym("lp_cmd20") - m.xfer + XFER;
                m.m5.borrow_mut().cmds.clear();
                let (r, ms) = m.call(cmd20, &[0]);
                assert_ne!(r, 0, "{model:?}");
                assert_eq!((m.m5.borrow().cmds.as_slice(), m.users()), (&[0x20][..], 1), "{model:?}");
                assert!(ms < 1000, "{model:?}: {ms} ms");
                // that's why there aren't any
                assert_eq!(m.cpu.call(b.build.sym("m5svc_no_shots") | 1, &[], &[], SP, 1000).unwrap().0, 1, "{model:?}");
            });
        }
    });
}

/// stage 2 of an SD update, the whole way: a package ends w/ an error & leaves the M6M alone, a card w/ nothing but
/// C7xFRM.bin doesn't need the M5
#[test]
fn bridge_updates_the_m6m_w_a_rescue_only_m5() {
    for model in CameraModel::ALL {
        let Some(b) = common::built_model(model) else { continue };
        let (a, s3) = (addrs(model), slice(&b.pkg, model));
        for (kind, want, cmds) in [(8, 2, &[0x7F][..]), (1, 0, &[])] {
            let mut m = bridge(b, model);
            m.files();
            // LEDs, card & messages
            for site in [a.pkg + 0x16, a.pkg + 0x5A, a.pkg + 0x6A, a.pkg + 0x72, a.pkg + 0x7A, a.upd_run + 0x3E, a.upd_run + 0x46] {
                m.cpu.stub(bl_target(s3, site), Some(0));
            }
            let raw = bl_target(s3, a.upd_run + 0x42) & !1;
            for site in [raw + 0x2A, raw + 0x52] {
                m.cpu.stub(bl_target(s3, site), Some(0));
            }
            m.cpu.stub(bl_target(s3, a.pkg + 0x08), Some(0x10));
            let [find, open, read, close] = [0x1E, 0x36, 0x46, 0x4C].map(|o| bl_target(s3, a.pkg + o));
            m.cpu.stub(find, Some(0x84_0000));
            m.cpu.stub(open, Some(5));
            m.cpu.stub(close, Some(0));
            m.cpu.add_hook(read, |c| {
                if c.r[2] == 0x80 {
                    // package header: both parts are in there
                    c.w8(c.r[1] + 0x70, 0x30);
                }
                HookAction::Return(Some(0))
            });
            let flash = bl_target(s3, a.pkg + 0x1A0);
            assert_eq!(flash, bl_target(s3, raw + 0x4C), "{model:?}");
            let written = Rc::new(RefCell::new(0));
            let w = Rc::clone(&written);
            m.cpu.add_hook(flash, move |_| {
                *w.borrow_mut() += 1;
                HookAction::Return(Some(0))
            });
            m.cpu.add_hook(a.scan, move |c| {
                if kind == 8 {
                    c.write_bytes(c.r[0], b"I:\\DP2MV200.bin\0");
                }
                HookAction::Return(Some(kind))
            });
            m.cpu.add_hook(a.bat_mv, |c| {
                c.w16(c.r[0], 4000);
                HookAction::Return(Some(0))
            });
            m.cpu.add_hook(a.bat_soc, |c| {
                c.w8(c.r[0], 90);
                HookAction::Return(Some(0))
            });
            m.cpu.stub(a.pwr_hold, Some(0));
            m.cpu.stub(a.pwr_release, Some(0));
            let rc = m.cpu.call(bl_target(s3, a.run), &[], &[], SP, 40_000_000).unwrap_or_else(|e| panic!("{model:?} {kind}: {e}")).0;
            println!("{model:?}, scan {kind}: {rc} after {} ms, commands {:x?}", m.m5.borrow().ms, m.m5.borrow().cmds);
            assert_eq!((rc, m.m5.borrow().cmds.as_slice()), (want, cmds), "{model:?} {kind}");
            assert_eq!(*written.borrow(), u32::from(kind == 1), "{model:?} {kind}: M6M");
            assert_eq!(m.m5.borrow().starts, u32::from(kind == 8), "{model:?} {kind}");
            assert!(m.m5.borrow().ms < 15_000);
        }
    }
}
