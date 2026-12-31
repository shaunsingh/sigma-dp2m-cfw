//! first install of the M5's part by the applet in `dp2m installer`'s DOOM.BIN (rescue/install.c), w/ the real code on
//! both ends of the link: the applet & the M6M's link task here, stock's M5 link & main task there (its NOR write & dump
//! commands), then the rescue program. both kernels, DMA, card & power switch are the test's

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;

use dp2m_emu::arm9::{Cpu, HookAction};
use dp2m_emu::fr80::Emulator;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp};
use dp2m_emu::fr80::sio::Sio;
use dp2m_emu::image::{CameraModel, Sym, load_syms};
use dp2m_emu::sim::Camera;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common::{self, BuiltModel};
use super::flasher;
use super::m5boot::{self, RESET, Start, n_cuts, power_on, starts};
use super::m5rescue::{self, Rescue};
use super::updater::bl_target;

const SECTOR: u32 = 0x1_0000;
const LOG: u32 = 0x9_0000;
const VECTORS: u32 = 0xF_0000;
/// instructions per ms
const SPEED: u64 = 20_000;
const TICK: u64 = 500;

/// stock's REALOS w/ the 2 tasks that matter here, on an M5 that started w/ its core
struct Core {
    e: Emulator<'static>,
    tasks: [Task; 2],
    cur: usize,
    flags: HashMap<u32, u32>,
    /// instructions
    t: u64,
    /// what it sent over the image port
    dump: Option<Vec<u8>>,
    cut: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wait {
    No,
    /// flag, pattern, until (instructions)
    Flag(u32, u32, u64),
    Delay(u64),
    Sleep,
}

#[derive(Clone)]
struct Task {
    r: [u32; 16],
    rp: u32,
    md: [u32; 2],
    flags: (bool, bool, bool, bool),
    irq: bool,
    pc: u32,
    wait: Wait,
}

const LINK_TASK: u32 = 0x004E_2C08;
const MAIN_LOOP: u32 = 0x0048_CAD4;
const MAIN_ID: u32 = 0x0B;
const IRQ_RX: u32 = 0x004C_EC52;
const IRQ_TX: u32 = 0x004C_EBB6;
const IRQ_SP: u32 = 0x8007_D000;
const E_TMOUT: u32 = -85i32 as u32;

impl Core {
    fn new(nor: Nor) -> Self {
        let mut e = Emulator::new(&[], 0);
        e.nor = Some(nor);
        e.sio = Some(Sio::default());
        e.map_sdram(0x8000_0000, 0x20_0000);
        e.map_sdram(0x8800_0000, 0x10_0000);
        e.map_sdram(0x8900_0000, NOR_LEN);
        for a in (0..0xA610).step_by(4) {
            let w = e.r32(0xC_0000 + a);
            e.w32(0x8000_0000 + a, w);
        }
        e.trap_syscalls = true;
        // messages
        for f in [0x48_3E68, 0x53_24A8, 0x48_C55C] {
            e.set_handler(f, |c| c.rp);
        }
        // signed & unsigned divide, modulo
        e.set_handler(0x53_0B94, |c| {
            c.r[4] /= c.r[5];
            c.rp
        });
        e.set_handler(0x53_06C2, |c| {
            c.r[4] = (c.r[4] as i32 / c.r[5] as i32) as u32;
            c.rp
        });
        e.set_handler(0x53_0842, |c| {
            c.r[4] = (c.r[4] as i32 % c.r[5] as i32) as u32;
            c.rp
        });
        // the task behind the image port
        e.set_handler(0x4E_92B0, |c| {
            assert_eq!((c.r[4], c.r[5]), (0x8900_0000, NOR_LEN as u32));
            c.w32(0x8010_0000, 1);
            c.rp
        });
        let task = |pc, sp: u32| {
            let mut r = [0; 16];
            (r[14], r[15]) = (sp, sp - 0x114);
            Task { r, rp: 0, md: [0; 2], flags: (false, false, false, false), irq: true, pc, wait: Wait::No }
        };
        Self {
            e,
            tasks: [task(LINK_TASK, 0x8007_F000), task(MAIN_LOOP, 0x8007_E000)],
            cur: 2,
            flags: HashMap::new(),
            t: 0,
            dump: None,
            cut: false,
        }
    }

    fn save(&mut self) {
        if let Some(t) = self.tasks.get_mut(self.cur) {
            let e = &self.e;
            (t.r, t.rp, t.md, t.flags, t.irq, t.pc) = (e.r, e.rp, [e.mdh, e.mdl], e.flags, e.irq_enabled, e.pc);
        }
    }

    fn load(&mut self, k: usize) {
        let (e, t) = (&mut self.e, &self.tasks[k]);
        (e.r, e.rp, [e.mdh, e.mdl], e.flags, e.irq_enabled, e.pc) = (t.r, t.rp, t.md, t.flags, t.irq, t.pc);
        self.cur = k;
    }

    fn flag(&self, id: u32) -> u32 {
        self.flags.get(&id).copied().unwrap_or(0)
    }

    /// from task or interrupt
    fn syscall(&mut self) -> Wait {
        let e = &mut self.e;
        let (code, [r4, r5, r6, r7]) = (e.r[12] as i32, [e.r[4], e.r[5], e.r[6], e.r[7]]);
        e.r[12] = 0;
        match code {
            -48 => *self.flags.entry(r4).or_default() |= r5,
            -47 => *self.flags.entry(r4).or_default() &= r5,
            -46 | -170 => {
                assert!(r7 == 2, "mode {r7}");
                return Wait::Flag(r5, r6, if code == -46 { u64::MAX } else { self.t + u64::from(e.r[13]) * SPEED });
            }
            -44 => {
                let v = self.flags.get(&r5).copied().unwrap_or(0);
                e.w32(r4 + 8, v);
            }
            -39 => {
                if r4 == MAIN_ID && self.tasks[1].wait == Wait::Sleep {
                    self.tasks[1].wait = Wait::No;
                }
            }
            -38 => return Wait::Sleep,
            -85 => return Wait::Delay(self.t + u64::from(r4) * SPEED),
            // semaphore 0x23 around the reply queue: no task gets interrupted by the other in there
            -53 | -55 => {}
            _ => panic!("syscall {code} @ {:#x}", e.pc),
        }
        Wait::No
    }

    fn run(&mut self) -> Result<(), String> {
        let r = self.e.resume(TICK);
        self.t += TICK;
        r.map(|_| ())
    }

    fn irq(&mut self, f: u32) {
        self.save();
        let e = &mut self.e;
        (e.r[4], e.r[15], e.rp, e.pc) = (1, IRQ_SP, dp2m_emu::fr80::emu::RETURN, f);
        while let Err(err) = self.run() {
            if Emulator::at_syscall(&err) {
                assert_eq!(self.syscall(), Wait::No);
            } else {
                assert!(Emulator::at_step_limit(&err), "{err}");
            }
        }
        if self.cur < 2 {
            self.load(self.cur);
        }
    }

    fn step(&mut self) {
        if self.cut {
            return;
        }
        if self.cur == 2 || self.e.irq_enabled {
            let s = self.e.sio.as_ref().unwrap();
            let (scr, ssr, fcr) = (s.regs()[0], self.e.r8(0x72), s.regs()[12]);
            if scr & 0x10 != 0 && ssr & 4 != 0 {
                self.irq(IRQ_RX);
            } else if scr & 8 != 0 && fcr & 4 != 0 && !s.gated() {
                // not while stock fills the FIFO: its handler would call that sent
                self.irq(IRQ_TX);
            }
        }
        // link task first
        for k in 0..2 {
            let ready = match self.tasks[k].wait {
                Wait::No => true,
                Wait::Flag(id, ptn, _) if self.flag(id) & ptn != 0 => {
                    let v = self.flag(id);
                    self.wake(k, 0, Some(v));
                    true
                }
                Wait::Flag(_, _, t) if self.t >= t => {
                    self.wake(k, E_TMOUT, None);
                    true
                }
                Wait::Delay(t) if self.t >= t => true,
                _ => false,
            };
            // nobody else runs w/ interrupts off
            if self.cur < 2 && self.cur != k && !self.e.irq_enabled {
                continue;
            }
            if !ready {
                continue;
            }
            self.tasks[k].wait = Wait::No;
            if self.cur != k {
                self.save();
                self.load(k);
            }
            match self.run().unwrap_err() {
                err if Emulator::at_syscall(&err) => {
                    self.tasks[k].wait = self.syscall();
                    if self.tasks[k].wait != Wait::No {
                        self.save();
                        self.cur = 2;
                    }
                }
                err if err == "power cut" => self.cut = true,
                err => assert!(Emulator::at_step_limit(&err), "task {k}: {err}"),
            }
            if self.e.r32(0x8010_0000) != 0 {
                self.e.w32(0x8010_0000, 0);
                self.dump = Some(self.e.sdram[2].data.clone());
            }
            return;
        }
        self.t += TICK;
    }

    fn wake(&mut self, k: usize, r12: u32, ptn: Option<u32>) {
        let t = &mut self.tasks[k];
        t.r[12] = r12;
        if let Some(p) = ptn {
            t.r[13] = p;
        }
        t.wait = Wait::No;
    }
}

#[expect(clippy::large_enum_variant, reason = "one per camera")]
enum On {
    Core(Core),
    Rescue(Box<Rescue>),
}

impl On {
    fn e(&mut self) -> &mut Emulator<'static> {
        match self {
            Self::Core(c) => &mut c.e,
            Self::Rescue(r) => &mut r.e,
        }
    }

    fn cut(&self) -> bool {
        match self {
            Self::Core(c) => c.cut,
            Self::Rescue(r) => r.cut,
        }
    }

    fn sleep(&mut self, ms: u64) {
        match self {
            Self::Core(c) => {
                let end = c.t + ms * SPEED;
                while c.t < end && !c.cut && !m5rescue::runs(&c.e) {
                    c.step();
                }
            }
            Self::Rescue(r) => r.sleep(ms),
        }
    }
}

/// from the M5's supply to the M6M's kernel objects
#[derive(Default)]
struct World {
    nor: Option<Nor>,
    on: Option<On>,
    /// it started w/: core, rescue program
    starts: [u32; 2],
    ms: u64,
    edges: u32,
    sems: HashMap<u32, i32>,
    flags: HashMap<u32, u32>,
    /// somebody has to wait
    req: Option<MWait>,
    wakes: u32,
    /// every NOR op so far
    ops: Vec<NorOp>,
    /// power goes away during this one
    cut_at: Option<usize>,
    cut: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum MWait {
    Flag(u32, u32, u64),
    Delay(u64),
    Sem(u32, u64),
    Sleep,
}

impl World {
    fn power(&mut self, on: bool) {
        if on && self.on.is_none() && !self.cut {
            let mut nor = self.nor.take().unwrap();
            nor.cut_at = None;
            let start = power_on(nor, self.ms | 1);
            let mut on = match start {
                Start::Core(nor) => On::Core(Core::new(nor)),
                Start::Rescue(mut r) => {
                    r.speed = SPEED;
                    On::Rescue(r)
                }
            };
            self.starts[usize::from(matches!(on, On::Rescue(_)))] += 1;
            on.e().nor.as_mut().unwrap().cut_at = self.cut_at.map(|k| k - self.ops.len());
            self.on = Some(on);
            self.edges = 0;
        } else if !on && let Some(mut m5) = self.on.take() {
            let nor = m5.e().nor.take().unwrap();
            self.ops.extend_from_slice(&nor.ops);
            self.nor = Some(nor);
        }
    }

    fn after(&mut self) {
        let Some(on) = &mut self.on else { return };
        if on.cut() {
            self.cut = true;
            self.power(false);
            return;
        }
        if let On::Core(c) = on
            && m5rescue::runs(&c.e)
        {
            let Some(On::Core(mut c)) = self.on.take() else { unreachable!() };
            c.e.trap_syscalls = false;
            self.on = Some(On::Rescue(Box::new(Rescue::on(c.e, SPEED))));
        }
        let e = self.on.as_mut().unwrap().e().sio.as_ref().unwrap().edges;
        if e != self.edges {
            self.edges = e;
            *self.flags.entry(0x35).or_default() |= 1;
        }
    }

    fn sleep(&mut self, ms: u64) {
        self.ms += ms;
        if let Some(on) = &mut self.on {
            on.sleep(ms);
        }
        self.after();
    }

    fn clock(&mut self, b: &[u8]) -> Vec<u8> {
        let Some(on) = &mut self.on else { return vec![0xFF; b.len()] };
        let r = on.e().sio.as_mut().unwrap().clock(b);
        if let On::Core(c) = on {
            c.step();
        }
        self.after();
        r
    }

    fn lines(&mut self) -> u32 {
        let Some(on) = &mut self.on else { return 0 };
        match on {
            On::Core(c) => c.step(),
            On::Rescue(r) => r.step(),
        }
        self.after();
        let Some(on) = &mut self.on else { return 0 };
        let e = on.e();
        u32::from(e.sio.as_ref().unwrap().ready()) | (u32::from(e.r8(0x5A7) & 0x20 != 0) << 1)
    }
}

const LOAD: u32 = 0xA1CC_0000;
const FB: u32 = 0xA1E0_0000;
const API: u32 = 0xA1FD_0000;
const STUBS: u32 = 0xA1FD_8000;
const SP: u32 = 0xA1FF_0000;
const STOP: u32 = 0xA1FF_FF00;
const DUMP: u32 = 0xA531_32C0;
const GPIO: u32 = 0x9000_1000;
const TIMEOUT: u32 = -50i32 as u32;
/// DP1M's, see m5link.rs
const XFER: u32 = 0xA001_DEC0;
const TASK: u32 = 0xA001_DA18;
const KEY_OK: u32 = 1;
const KEY_MENU: u32 = 1 << 5;

/// install.c's result
const OK: u32 = 0;
const FILE: u32 = 1;
const BATTERY: u32 = 3;
const LINK: u32 = 4;
/// & what's in its `g`
const G_NO: u32 = 8;
const G_STATE: u32 = 20;
const G_RESULT: u32 = 28;
const G_WROTE: u32 = 32;
const G_TRIES: u32 = 44;
const G_HALF: u32 = 48;

/// what `dp2m installer` makes of the built package
struct App {
    b: &'static BuiltModel,
    bin: Vec<u8>,
    syms: BTreeMap<String, Sym>,
}

fn app(model: CameraModel) -> Option<&'static App> {
    static APPS: [OnceLock<Option<App>>; 3] = [const { OnceLock::new() }; 3];
    APPS[model as usize]
        .get_or_init(|| {
            let b = common::built_model(model)?;
            let dir = std::env::temp_dir().join(format!("dp2m-installer-{model:?}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let pkg = dir.join(format!("{}200.bin", model.pkg_prefix()));
            std::fs::write(&pkg, &b.pkg).unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_dp2m")).arg("installer").arg(&pkg).arg("--out").arg(&dir).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let bin = std::fs::read(dir.join("DOOM.BIN")).unwrap();
            assert!(std::fs::read(dir.join(model.m6m_filename())).unwrap() == b.pkg[model.s3_off()..]);
            let syms = load_syms(&dir.join("installer/installer.syms")).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            Some(App { b, bin, syms })
        })
        .as_ref()
}

type Glitch = dyn FnMut(usize, &mut Vec<u8>);

struct Cam {
    cpu: Cpu,
    s3: Vec<u8>,
    xfer: u32,
    entry: u32,
    /// its `g`
    g: u32,
    keys: Rc<RefCell<u32>>,
    /// what's on the card
    card: Rc<RefCell<Option<Vec<u8>>>>,
    w: Rc<RefCell<World>>,
    /// the link task: registers, pc, what it waits for, what it gets from there
    link: ([u32; 16], u32, Option<MWait>, u32),
    /// sees every NOR dump on its way over
    glitch: Option<Box<Glitch>>,
    dumps: usize,
}

impl Cam {
    fn new(app: &'static App, nor: Nor) -> Self {
        Self::load(app, app.b, app.bin.clone(), nor)
    }

    /// `b`: the camera
    fn load(app: &'static App, b: &'static BuiltModel, bin: Vec<u8>, nor: Nor) -> Self {
        let s3 = b.build.img.s3();
        let mut cpu = Cpu::new();
        cpu.load_s3(s3);
        cpu.stub_range(0xA007_0000, 0xA007_8000, Some(0));
        let w = Rc::new(RefCell::new(World { nor: Some(nor), ..World::default() }));
        w.borrow_mut().sems.extend([(0x16, 1), (0x17, 1), (0x26, 0)]);
        let sym = |n: &str| b.build.sym(n) & !1;
        let own = |n: &str| app.syms[n].va();
        let xfer = sym("stock_m5_xfer");
        let mut link = ([0; 16], (xfer - XFER + TASK) | 1, None, 0);
        link.0[13] = SP - 0x8000;
        let card = Rc::new(RefCell::new(Some(bin)));
        let mut m = Self { cpu, s3: s3.to_vec(), xfer, entry: 0, g: own("g"), keys: Rc::default(), card, w, link, glitch: None, dumps: 0 };
        for site in [0xA001_D5BE, 0xA001_E12C, 0xA001_D6A6, 0xA001_D58E] {
            m.cpu.stub(m.callee(site), None);
        }
        // kernel
        let wait = |w: &Rc<RefCell<World>>, r| {
            w.borrow_mut().req = Some(r);
            HookAction::Jump(STOP)
        };
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_wai_sem"), move |c| {
            let id = c.r[0];
            let mut g = l.borrow_mut();
            let n = g.sems.get_mut(&id).unwrap_or_else(|| panic!("semaphore {id:#x}"));
            if *n > 0 {
                *n -= 1;
                return HookAction::Return(Some(0));
            }
            drop(g);
            wait(&l, MWait::Sem(id, u64::MAX))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_twai_sem"), move |c| {
            let t = l.borrow().ms + u64::from(c.r[1]);
            wait(&l, MWait::Sem(c.r[0], t))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_sig_sem"), move |c| {
            *l.borrow_mut().sems.entry(c.r[0]).or_default() += 1;
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_dly_tsk"), move |c| {
            let t = l.borrow().ms + u64::from(c.r[0]);
            wait(&l, MWait::Delay(t))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_twai_flg"), move |c| {
            let (id, ptn, ms) = (c.r[0], c.r[1], c.r32_be(c.r[13]));
            assert!((1..=10_000).contains(&ms), "waits {ms} ms");
            let t = l.borrow().ms + u64::from(ms);
            wait(&l, MWait::Flag(id, ptn, t))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_clr_flg"), move |c| {
            *l.borrow_mut().flags.entry(c.r[0]).or_default() &= c.r[1];
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_set_flg"), move |c| {
            *l.borrow_mut().flags.entry(c.r[0]).or_default() |= c.r[1];
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.w);
        // "written" stays set, see stock's 0xA001_D732
        m.w.borrow_mut().flags.insert(0x3E, 1);
        let n = Rc::clone(&m.w);
        m.cpu.add_hook(sym("stock_m5_nor_write"), move |_| {
            assert_eq!(n.borrow().flags[&0x3E] & 1, 0, "wouldn't wait for the M5");
            HookAction::Continue
        });
        m.hook(0xA001_D668, move |c| {
            l.borrow_mut().wakes += u32::from(c.r[0] == 8);
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.w);
        m.hook(0xA001_DA50, move |_| {
            let mut g = l.borrow_mut();
            if g.wakes > 0 {
                g.wakes -= 1;
                return HookAction::Return(Some(0));
            }
            drop(g);
            wait(&l, MWait::Sleep)
        });
        // serial blocks
        let l = Rc::clone(&m.w);
        m.hook(0xA001_DCCA, move |c| {
            let mut b = vec![0; c.r[2] as usize];
            c.read_bytes(c.r[1], &mut b);
            l.borrow_mut().clock(&b);
            HookAction::Return(Some(0))
        });
        let l = Rc::clone(&m.w);
        m.hook(0xA001_DCA0, move |c| {
            let b = l.borrow_mut().clock(&vec![0xFF; c.r[2] as usize]);
            c.write_bytes(c.r[1], &b);
            HookAction::Return(Some(0))
        });
        // the code behind these runs as well
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(m.at(0xA001_D594), move |_| {
            l.borrow_mut().power(true);
            HookAction::Continue
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(m.at(0xA001_D6A0), move |_| {
            l.borrow_mut().power(false);
            HookAction::Continue
        });
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(m.at(0xA001_D704), move |c| {
            let v = l.borrow_mut().lines();
            c.w32(GPIO, c.r32(GPIO) & !3 | v);
            HookAction::Continue
        });
        // card
        let pos = Rc::new(RefCell::new(0));
        let c = Rc::clone(&m.card);
        m.cpu.add_hook(sym("stock_mdf_open"), move |_| HookAction::Return(Some(if c.borrow().is_some() { 3 } else { !0 })));
        m.cpu.stub(sym("stock_mdf_close"), Some(0));
        let p = Rc::clone(&pos);
        m.cpu.add_hook(sym("stock_mdf_lseek"), move |c| {
            assert_eq!((c.r[0], c.r[2]), (3, 0));
            *p.borrow_mut() = c.r[1] as usize;
            c.w32(c.r[3], c.r[1]);
            HookAction::Return(Some(0))
        });
        let file = Rc::clone(&m.card);
        m.cpu.add_hook(STUBS + 0x40, move |c| {
            let (mut p, f) = (pos.borrow_mut(), file.borrow());
            let Some(f) = f.as_ref() else { return HookAction::Return(Some(!0)) };
            let n = (c.r[2] as usize).min(f.len().saturating_sub(*p));
            c.write_bytes(c.r[1], &f[*p..*p + n]);
            c.w32(c.r[3], n as u32);
            *p += n;
            HookAction::Return(Some(0))
        });
        // the rest
        for f in ["stock_m5_jobs_cnt", "stock_cap_pending_any"] {
            m.cpu.stub(sym(f), Some(0));
        }
        m.cpu.add_hook(sym("stock_bat_mv"), |c| {
            c.w16(c.r[0], 4000);
            HookAction::Return(Some(0))
        });
        // applet.h
        for (a, v) in [(0, 1), (4, 1), (8, FB), (12, STUBS + 1), (24, STUBS + 0x21), (28, STUBS + 0x31), (52, STUBS + 0x41)] {
            m.cpu.w32(API + a, v);
        }
        m.cpu.stub(STUBS, None);
        let l = Rc::clone(&m.w);
        m.cpu.add_hook(STUBS + 0x20, move |c| {
            let t = l.borrow().ms + u64::from(c.r[0]);
            wait(&l, MWait::Delay(t))
        });
        let k = Rc::clone(&m.keys);
        m.cpu.add_hook(STUBS + 0x30, move |c| {
            c.w32(c.r[0], *k.borrow());
            HookAction::Return(None)
        });
        // these would take the emulator a while
        m.cpu.stub(own("draw"), None);
        m.cpu.add_hook(own("crc32"), |c| {
            let mut b = vec![0; c.r[1] as usize];
            c.read_bytes(c.r[0], &mut b);
            HookAction::Return(Some(crc32fast::hash(&b)))
        });
        // the loader's part
        let be = |o: usize| u32::from_be_bytes(app.bin[o..o + 4].try_into().unwrap());
        let (len, bss) = (be(16) as usize, be(20));
        assert_eq!((be(0), be(8)), (0x4432_4150, LOAD));
        m.cpu.write_bytes(LOAD, &app.bin[..len]);
        m.cpu.write_bytes(LOAD + len as u32, &vec![0; (bss - LOAD) as usize - len]);
        m.entry = be(12);
        m
    }

    fn g(&self, off: u32) -> u32 {
        self.cpu.r32(self.g + off)
    }

    /// 1 = it wants to leave
    fn step(&mut self) -> Option<u32> {
        self.call(self.entry, [API, 1, 0], 0)
    }

    /// up to its start page. whatever's wrong up to there has nothing to do w/ the M5
    fn open(&mut self) -> Option<()> {
        // the link task has been there since the camera started
        assert_eq!(self.call(self.entry, [API, 0, 0], 200)?, 0);
        while self.g(G_STATE) == 0 {
            assert_eq!(self.step()?, 0);
        }
        assert_eq!(self.step()?, 0);
        assert_eq!(self.w.borrow().ops, []);
        Some(())
    }

    fn press(&mut self, key: u32) -> Option<u32> {
        *self.keys.borrow_mut() = 0;
        assert_eq!(self.step()?, 0);
        *self.keys.borrow_mut() = key;
        self.step()
    }

    /// open it, OK -> its result. None: power cut
    fn run(&mut self) -> Option<u32> {
        self.open()?;
        assert_eq!((self.g(G_STATE), self.g(G_NO)), (1, 0));
        assert_eq!(self.press(KEY_OK)?, 0);
        assert_eq!(self.g(G_STATE), 2);
        let r = self.g(G_RESULT);
        assert!(r != OK || self.g(G_HALF) == 0);
        assert_eq!(self.press(KEY_MENU)?, 1 - self.g(G_HALF), "result {r}");
        Some(r)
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

    /// `pc` & the link task side by side, up to where the first one's done. `after`: ms before it starts
    fn call(&mut self, pc: u32, args: [u32; 3], after: u64) -> Option<u32> {
        let mut regs = [[0; 16], self.link.0];
        regs[0][..3].copy_from_slice(&args);
        (regs[0][13], regs[0][14]) = (SP, STOP | 1);
        let start = self.w.borrow().ms + after;
        let (mut pcs, mut waits, mut rets) = ([pc, self.link.1], [Some(MWait::Delay(start)), self.link.2], [args[0], self.link.3]);
        loop {
            if self.w.borrow().cut {
                return None;
            }
            let mut idle = true;
            for k in [1, 0] {
                let ready = {
                    let mut g = self.w.borrow_mut();
                    match waits[k] {
                        None => Some(rets[k]),
                        Some(MWait::Flag(id, ptn, _)) if g.flags.get(&id).is_some_and(|f| f & ptn != 0) => Some(0),
                        Some(MWait::Flag(_, _, t)) if g.ms >= t => Some(TIMEOUT),
                        Some(MWait::Delay(t)) if g.ms >= t => Some(rets[k]),
                        Some(MWait::Sem(id, _)) if g.sems[&id] > 0 => {
                            *g.sems.get_mut(&id).unwrap() -= 1;
                            Some(0)
                        }
                        Some(MWait::Sem(_, t)) if g.ms >= t => Some(TIMEOUT),
                        Some(MWait::Sleep) if g.wakes > 0 => {
                            g.wakes -= 1;
                            Some(0)
                        }
                        _ => None,
                    }
                };
                let Some(r0) = ready else { continue };
                idle = false;
                self.cpu.r = regs[k];
                self.cpu.r[0] = r0;
                self.cpu.branch_exchange(pcs[k]);
                self.cpu.run(STOP, 1_000_000_000).unwrap_or_else(|e| panic!("task {k}: {e}"));
                regs[k] = self.cpu.r;
                pcs[k] = regs[k][14];
                rets[k] = 0;
                waits[k] = self.w.borrow_mut().req.take();
                if waits[k].is_none() {
                    assert_eq!((k, self.cpu.r[13]), (0, SP), "the link task never ends");
                    self.link = (regs[1], pcs[1], waits[1], rets[1]);
                    return (!self.w.borrow().cut).then_some(self.cpu.r[0]);
                }
                break;
            }
            if idle {
                let mut g = self.w.borrow_mut();
                g.sleep(1);
                assert!(g.ms < 3_600_000, "waits {waits:x?}, lr {:x?}, users & pause {:08x}, power {:x}, wakes {} sems {:?} flags {:x?}, M5 {}", pcs, self.cpu.r32(0xA07A_FAB4), self.cpu.r32(0x9000_1028), g.wakes, g.sems, g.flags, match &g.on { None => "off", Some(On::Core(_)) => "core", _ => "rescue" });
                if let Some(On::Core(c)) = &mut g.on
                    && let Some(mut d) = c.dump.take()
                {
                    drop(g);
                    if let Some(f) = &mut self.glitch {
                        f(self.dumps, &mut d);
                    }
                    self.dumps += 1;
                    self.cpu.write_bytes(DUMP, &d);
                    *self.w.borrow_mut().flags.entry(0x3E).or_default() |= 0x40;
                }
            }
        }
    }

    /// the NOR once everything's off, w/ all that happened to it
    fn off(self) -> (Nor, World) {
        let mut w = self.w.take();
        w.power(false);
        (w.nor.take().unwrap(), w)
    }
}

fn sec(img: &[u8], s: u32) -> &[u8] {
    &img[((s << 16) - NOR_VA) as usize..][..SECTOR as usize]
}

/// calibration & custom WB
fn own(img: &[u8]) -> [&[u8]; 2] {
    [&img[0x10_0000 - 0x4_0000..0x48_0000 - 0x4_0000], &img[0x80_0000 - 0x4_0000..]]
}

/// everything as in `img`, the log says so as well, nothing undecided & what belongs to the camera is still there
fn check(nor: &Nor, img: &[u8], before: &[u8], what: &str) {
    for k in (4..0x10).chain(0x48..0x80).filter(|&k| k != LOG >> 16) {
        assert!(sec(nor.data(), k) == sec(img, k), "{what}: sector {k:#x}");
    }
    assert!(own(nor.data()) == own(before), "{what}: calibration");
    assert_eq!(nor.weak_in(NOR_VA, LOG - NOR_VA) + nor.weak_in(LOG + SECTOR, 0x84_0000 - LOG - SECTOR), 0, "{what}: weak");
    // or blank: the rescue program starts over if there's no entry it can use
    assert!(flasher::ended(nor), "{what}: log");
}

/// from stock, nobody interferes
struct First {
    app: &'static App,
    model: CameraModel,
    old: &'static [u8],
    img: &'static [u8],
    ops: &'static [NorOp],
    /// the vectors get erased, the reset vector is back
    dead: std::ops::RangeInclusive<usize>,
}

impl First {
    fn new(model: CameraModel) -> Option<Self> {
        static OPS: [OnceLock<Vec<NorOp>>; 3] = [const { OnceLock::new() }; 3];
        let app = app(model)?;
        let b = app.b;
        let (old, img) = (&b.stock[model.s2_off() + 0x4080..][..NOR_LEN], &b.firm[0x4080..][..NOR_LEN]);
        let ops = OPS[model as usize].get_or_init(|| {
            let mut m = Cam::new(app, Nor::new(old, 1));
            assert_eq!(m.run(), Some(OK), "{model:?}");
            assert_eq!(m.g(G_WROTE), 1);
            let (nor, w) = m.off();
            println!("{model:?}: {} s, {} NOR ops", w.ms / 1000, w.ops.len());
            check(&nor, img, old, "stock to built");
            assert!(matches!(power_on(nor.clone(), 5), Start::Core(_)));
            // again: nothing to do
            let mut m = Cam::new(app, nor);
            assert_eq!((m.run(), m.g(G_WROTE), m.off().1.ops.len()), (Some(OK), 0, 0), "{model:?}");
            w.ops
        });
        let e = ops.iter().position(|o| *o == NorOp::Erase(VECTORS)).expect("vectors");
        assert!(!ops[e + 1..].contains(&NorOp::Erase(VECTORS)));
        Some(Self { app, model, old, img, ops, dead: e..=e + SECTOR as usize / 2 })
    }

    fn cut(&self, k: usize, seed: u64) -> (Nor, String) {
        let mut nor = Nor::new(self.old, seed);
        nor.replay_cut(&self.ops[..=k]);
        nor.cut_at = None;
        // the end of a sector: just one bit that can't decide, so it may well look complete
        if self.last(k) && let NorOp::Program(va, v) = self.ops[k] && v != 0xFFFF {
            nor.patch(va, &v.to_be_bytes());
            nor.weaken(va, 1 << v.trailing_ones());
        }
        (nor, format!("{:?} cut @ op {k}/{} {:x?}, seed {seed}", self.model, self.ops.len(), self.ops[k]))
    }

    fn last(&self, k: usize) -> bool {
        k > *self.dead.end() && matches!(self.ops[k], NorOp::Program(va, _) if va % SECTOR == SECTOR - 2 && va >> 16 != VECTORS >> 16)
    }

    /// around every erase & everything the vectors & the log get
    fn marks(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.ops.iter().enumerate().flat_map(|(k, o)| match *o {
            NorOp::Erase(_) => vec![k.saturating_sub(1), k, k + 1],
            NorOp::Program(va, _) if k > *self.dead.end() && (va >> 16 == VECTORS >> 16 || va >> 16 == LOG >> 16) => vec![k; 6],
            NorOp::Program(..) => vec![],
        }).filter(|k| !self.dead.contains(k)).collect();
        v.extend([self.dead.start() - 1, self.dead.end() + 1, self.ops.len() - 1]);
        v
    }
}

fn each(f: &(impl Fn(First) + Sync)) {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            s.spawn(move || First::new(model).map(f));
        }
    });
}

/// stock's core up to the vectors' erase, the rescue program or a whole core from their last halfword on
#[test]
fn cut_anywhere_starts() {
    each(&|i| {
        let mut rng = common::seeded_rng(0x3157_0000 + i.model as u64);
        let mut points = i.marks();
        points.extend(std::iter::repeat_with(|| rng.random_range(0..i.ops.len())).take(n_cuts(24)).filter(|k| !i.dead.contains(k)));
        let points: Vec<_> = points.into_iter().map(|k| (k, rng.random())).collect();
        m5boot::cuts(&points, &|k, seed| {
            let (nor, what) = i.cut(k, seed);
            let mut rng = StdRng::seed_from_u64(seed);
            let n = starts(&nor, &[if k < *i.dead.start() { i.old } else { i.img }], &mut rng, &what);
            assert!(n == 0 || k > *i.dead.end(), "{what}");
        });
    });
}

/// & the installer goes on from there, w/ more cuts on the way
#[test]
fn cut_anywhere_goes_on() {
    each(&|i| {
        let mut rng = common::seeded_rng(0x3157_1000 + i.model as u64);
        let marks = i.marks();
        let steps: Vec<usize> = (i.dead.end() + 1..i.ops.len()).filter(|&k| matches!(i.ops[k], NorOp::Program(RESET, _))).collect();
        let ends: Vec<usize> = (0..i.ops.len()).filter(|&k| i.last(k) && matches!(i.ops[k], NorOp::Program(_, v) if v != 0xFFFF)).collect();
        let points: Vec<_> = (0..n_cuts(8)).map(|j| {
            let k = loop {
                let k = match j % 4 {
                    0 => steps[rng.random_range(0..steps.len())],
                    1 => ends[rng.random_range(0..ends.len())],
                    2 => marks[rng.random_range(0..marks.len())],
                    _ => rng.random_range(0..i.ops.len()),
                };
                if !i.dead.contains(&k) {
                    break k;
                }
            };
            (k, rng.random())
        }).collect();
        m5boot::cuts(&points, &|k, seed| {
            let mut rng = StdRng::seed_from_u64(seed);
            let (mut nor, what) = i.cut(k, seed);
            for round in 0..4 {
                let mut m = Cam::new(i.app, nor);
                // not while the vectors are gone
                if round < 3 && k > *i.dead.end() && rng.random_ratio(2, 3) {
                    let at = if rng.random() { rng.random_range(0..6) } else { rng.random_range(0..400_000) };
                    m.w.borrow_mut().cut_at = Some(at);
                }
                let r = m.run();
                let w;
                (nor, w) = m.off();
                if r.is_some() {
                    assert_eq!(r, Some(OK), "{what}, round {round}, {} ops", w.ops.len());
                    check(&nor, i.img, i.old, &what);
                    assert_eq!(starts(&nor, &[i.img], &mut rng, &what), 0, "{what}");
                    return;
                }
                starts(&nor, &[i.img], &mut rng, &what);
            }
            panic!("{what}: never ends");
        });
    });
}

/// erases that take as long as on a camera (4M ~1.5 s), or longer than stock's sender waits. the vectors go just once
#[test]
fn slow_erases() {
    let i = First::new(CameraModel::Dp2m).unwrap();
    let mut nor = Nor::new(i.old, 1);
    nor.slow = [2_000_000, 4_000_000, 14_000_000, 14_000_000].into();
    let mut m = Cam::new(i.app, nor);
    assert_eq!(m.run(), Some(OK));
    let (nor, w) = m.off();
    println!("{} s, {} erases", w.ms / 1000, w.ops.iter().filter(|o| matches!(o, NorOp::Erase(_))).count());
    check(&nor, i.img, i.old, "slow");
    assert_eq!(w.ops.iter().filter(|o| **o == NorOp::Erase(VECTORS)).count(), 1);
}

/// built, the reset vector still on SEC_KEY, some of the core & Bank A from another build
fn last_step_missing(img: &[u8]) -> Vec<u8> {
    let mut old = img.to_vec();
    for va in [0xE_1234, 0x5C_5788, 0x60_0000, 0x78_0010u32] {
        old[(va - NOR_VA) as usize] ^= 0x5A;
    }
    flasher::put(&mut old, 0x68_2B88, &[0x9B, 0x8C, 0x2B, 0x88, 0x97, 0x0C]);
    flasher::put(&mut old, RESET, &[0, 0x68]);
    flasher::put(&mut old, LOG, &[0; 4]);
    old
}

/// an SD update w/ that: both the way in & the core get written, so the check has to stay on
#[test]
fn flasher_doesnt_need_the_last_step() {
    each(&|i| {
        let old = last_step_missing(i.img);
        let (nor, done) = flasher::update(Nor::new(&old, 1), i.img);
        assert!(done);
        let mut want = i.img.to_vec();
        flasher::put(&mut want, RESET, &[0, 8]);
        check(&nor, &want, &old, "flasher");
        let ops = nor.ops;
        assert_eq!(ops[..2], [NorOp::Program(RESET, 0x48), NorOp::Program(RESET, 8)]);
        let mut rng = common::seeded_rng(0x3157_2000 + i.model as u64);
        let points: Vec<_> = (0..n_cuts(24)).map(|j| (if j < 8 { j % 4 } else { rng.random_range(0..ops.len()) }, rng.random())).collect();
        m5boot::cuts(&points, &|k, seed| {
            let mut nor = Nor::new(&old, seed);
            nor.replay_cut(&ops[..=k]);
            nor.cut_at = None;
            let mut rng = StdRng::seed_from_u64(seed);
            let what = format!("{:?} flasher cut @ op {k}/{}, seed {seed}", i.model, ops.len());
            starts(&nor, &[&old, i.img], &mut rng, &what);
            // whoever is there: update again or rescue
            nor = match power_on(nor, seed) {
                Start::Core(nor) => {
                    let (nor, done) = flasher::update(nor, i.img);
                    assert!(done, "{what}");
                    nor
                }
                Start::Rescue(mut r) => {
                    let mut m = Cam::new(i.app, r.e.nor.take().unwrap());
                    assert_eq!(m.run(), Some(OK), "{what}");
                    m.off().0
                }
            };
            assert_eq!(starts(&nor, &[i.img], &mut rng, &what), 0, "{what}");
            for k in (4..0x10).chain(0x48..0x80).filter(|&k| k != LOG >> 16 && k != VECTORS >> 16) {
                assert!(sec(nor.data(), k) == sec(i.img, k), "{what}: sector {k:#x}");
            }
        });
    });
}

/// the M5 has the service already: straight to the check, for good
#[test]
fn next_update_leaves_the_check_on() {
    each(&|i| {
        let mut armed = i.img.to_vec();
        flasher::put(&mut armed, RESET, &[0, 8]);
        // Bank A only: the vector is nobody's business
        for (vector, core, want) in [(0x48, false, i.img), (0x48, true, &armed), (8, false, &armed), (8, true, &armed)] {
            let mut old = i.img.to_vec();
            for va in [0x60_0000, 0x7F_0002u32].iter().chain([0xE_1234, 0x5C_5788].iter().filter(|_| core)) {
                old[(va - NOR_VA) as usize] ^= 0x5A;
            }
            flasher::put(&mut old, RESET, &[0, vector]);
            let what = format!("{:?} {vector:#x}, core {core}", i.model);
            let mut m = Cam::new(i.app, Nor::new(&old, 1));
            assert_eq!(m.run(), Some(OK), "{what}");
            let (nor, w) = m.off();
            if vector == 8 || core {
                check(&nor, want, &old, &what);
            } else {
                assert!(nor.data() == want, "{what}");
            }
            let ops = &w.ops;
            let arm = ops.iter().position(|o| *o == NorOp::Program(RESET, 8));
            let first = ops.iter().position(|o| matches!(*o, NorOp::Erase(va) if va < 0xF_0000 || va >> 16 == 0x5C));
            assert_eq!(first.is_some(), core, "{what}");
            assert!(!core || vector == 8 || arm < first, "{what}: {arm:?} {first:?}");
            assert!(!ops.contains(&NorOp::Erase(VECTORS)));
            // a cut anywhere
            let mut rng = common::seeded_rng(0x3157_3000 + i.model as u64);
            for _ in 0..n_cuts(12) {
                let k = rng.random_range(0..ops.len());
                let mut nor = Nor::new(&old, rng.random());
                nor.replay_cut(&ops[..=k]);
                nor.cut_at = None;
                starts(&nor, &[&old, i.img], &mut rng, &format!("{what}, cut @ {k}"));
            }
        }
    });
}

/// back on stock's firmware w/ the check on: dp2m's flasher has put it there & leaves the vector & the check alone. so
/// does the installer, & there isn't a moment when a cut is the end
#[test]
fn stock_on_top_of_the_check() {
    each(&|i| {
        let mut old = i.img.to_vec();
        flasher::put(&mut old, RESET, &[0, 8]);
        flasher::put(&mut old, LOG, &[0; 4]);
        let (nor, done) = flasher::update(Nor::new(&old, 1), i.old);
        assert!(done);
        old = nor.data().to_vec();
        for s in (4..0x10).chain(0x48..0x80).filter(|&s| s != LOG >> 16) {
            let is = if s == 8 { i.img } else { i.old };
            assert!(sec(&old, s)[..0xFFFC] == sec(is, s)[..0xFFFC], "{s:#x}");
        }
        let mut want = i.img.to_vec();
        flasher::put(&mut want, RESET, &[0, 8]);
        let mut m = Cam::new(i.app, Nor::new(&old, 1));
        assert_eq!(m.run(), Some(OK), "{:?}", i.model);
        let (nor, w) = m.off();
        check(&nor, &want, &old, "stock w/ the check");
        assert!(!w.ops.iter().any(|o| matches!(*o, NorOp::Erase(va) if [8, 0xF].contains(&(va >> 16)))));

        let ops = &w.ops;
        let mut rng = common::seeded_rng(0x3157_4000 + i.model as u64);
        let points: Vec<_> = (0..n_cuts(8)).map(|j| (if j < 4 { j } else { rng.random_range(0..ops.len()) }, rng.random())).collect();
        m5boot::cuts(&points, &|k, seed| {
            let mut nor = Nor::new(&old, seed);
            nor.replay_cut(&ops[..=k]);
            nor.cut_at = None;
            let mut rng = StdRng::seed_from_u64(seed);
            let what = format!("{:?} stock w/ the check, cut @ op {k}/{}, seed {seed}", i.model, ops.len());
            starts(&nor, &[i.old, i.img], &mut rng, &what);
            let mut m = Cam::new(i.app, nor);
            assert_eq!(m.run(), Some(OK), "{what}");
            check(&m.off().0, &want, &old, &what);
        });
    });
}

/// up to its start page, w/ a word on what's wrong. it never gets to the M5
#[test]
fn installer_refuses() {
    let model = CameraModel::Dp1m;
    let Some(a) = app(model) else { return };
    let stock = &a.b.stock[model.s2_off() + 0x4080..][..NOR_LEN];
    let len = u32::from_be_bytes(a.bin[16..20].try_into().unwrap()) as usize;
    let flip = |at: usize| {
        let mut b = a.bin.clone();
        b[at] ^= 0x10;
        b
    };
    let other = common::built_model(CameraModel::Dp2m).unwrap();
    for (what, b, bin) in [
        ("another camera", other, a.bin.clone()),
        ("header", a.b, flip(len + 12)),
        ("CRC table", a.b, flip(len + 100)),
        ("last sector", a.b, flip(a.bin.len() - 1)),
        ("vectors", a.b, flip(len + 0x130 + 0xB_FFFD)),
        ("cut short", a.b, a.bin[..a.bin.len() - 512].to_vec()),
        ("just the applet", a.b, a.bin[..len].to_vec()),
    ] {
        let mut m = Cam::load(a, b, bin, Nor::new(stock, 1));
        m.open().unwrap();
        assert!(m.g(G_STATE) == 3 && m.g(G_NO) != 0, "{what}");
        assert_eq!((m.press(KEY_OK), m.g(G_STATE)), (Some(0), 3), "{what}");
        assert_eq!(m.press(KEY_MENU), Some(1), "{what}");
        assert!(m.off().1.ops.is_empty(), "{what}");
    }
    // these can be put right
    let mut m = Cam::new(a, Nor::new(stock, 1));
    m.open().unwrap();
    let card = m.card.take();
    assert_eq!((m.press(KEY_OK), m.g(G_RESULT)), (Some(0), FILE));
    *m.card.borrow_mut() = card;
    let mv = Rc::new(RefCell::new(3640));
    let v = Rc::clone(&mv);
    m.cpu.add_hook(a.b.build.sym("stock_bat_mv") & !1, move |c| {
        c.w16(c.r[0], *v.borrow());
        HookAction::Return(Some(0))
    });
    assert_eq!((m.press(KEY_OK), m.g(G_RESULT)), (Some(0), BATTERY));
    *mv.borrow_mut() = 4000;
    // a shot that's never done
    let jobs = Rc::new(RefCell::new(1));
    let j = Rc::clone(&jobs);
    m.cpu.add_hook(a.b.build.sym("stock_m5_jobs_cnt") & !1, move |_| HookAction::Return(Some(*j.borrow())));
    assert_eq!((m.press(KEY_OK), m.g(G_RESULT)), (Some(0), 2));
    *jobs.borrow_mut() = 0;
    let w = m.w.borrow();
    assert!(w.starts == [1, 0] && w.ops.is_empty() && m.g(G_WROTE) == 0, "{:?}", w.starts);
}

/// the 1st packages w/ a rescue program: that one would leave the reset vector on sector `0x78`, w/ no way on from there
#[test]
fn older_package_is_refused() {
    let model = CameraModel::Dp2m;
    let Some(b) = common::built_model(model) else { return };
    let dir = std::env::temp_dir().join(format!("dp2m-installer-old-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut pkg = b.pkg.clone();
    let rescue = model.s2_off() + 0x4080 + 0x4_0000;
    let at = pkg[rescue..][..0x1_0000].windows(6).position(|w| w == [0xC1, 0x0B, 0xC6, 0x81, 0xAA, 0x17]).unwrap();
    pkg.swap(rescue + at, rescue + at + 1); // same checksum
    let f = dir.join("DP2MV200.bin");
    std::fs::write(&f, &pkg).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dp2m")).arg("installer").arg(&f).arg("--out").arg(&dir).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    let made = dir.join("DOOM.BIN").exists() || dir.join(model.m6m_filename()).exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!out.status.success() && !made && said.contains("newer build"), "{said}");
}

/// the M6M's part goes in first, by stock's updater (or ours, same code) w/ nothing but C7xFRM.bin on the card. all the M5
/// hears of it is a line for its log
#[test]
fn m6m_goes_in_on_its_own() {
    // update, NAND writer, users of the link
    let at = [[0xA000_ED46u32, 0xA000_E958, 0xA07A_FAB6], [0xA000_ED26, 0xA000_E96C, 0xA07A_F366], [0xA000_ED42, 0xA000_E954, 0xA07A_FE96]];
    for (model, [run, nand, users]) in CameraModel::ALL.into_iter().zip(at) {
        let Some(a) = app(model) else { continue };
        let frm = &a.b.pkg[model.s3_off()..];
        for from in [&a.b.stock, &a.b.pkg] {
            let mut cam = Camera::from_package(from).unwrap();
            cam.mount_sd_file(model.m6m_filename(), frm.to_vec());
            let s3 = &from[model.s3_off() + 0x2_0000..];
            assert_eq!(s3[(run - 0xA000_0000) as usize..][..8], [0xB5, 0x30, 0xB0, 0x85, 0x21, 0x14, 0x46, 0x68]);
            let c = cam.cpu_mut();
            // stock looks for the exact name, the applet may be there already
            let mut names = [model.m6m_filename(), "DOOM.BIN"].into_iter();
            c.add_hook(model.stock().mdf_readdir, move |c| {
                let Some(n) = names.next() else { return HookAction::Return(Some(1)) };
                c.write_bytes(c.r[1], &[n.as_bytes(), &vec![0; 0x230 - n.len()]].concat());
                HookAction::Return(Some(0))
            });
            let sym = |n: &str| a.b.build.sym(n) & !1;
            c.add_hook(sym("stock_m5_hold"), move |c| {
                c.w16(users, c.r16(users) + 1);
                HookAction::Return(Some(0))
            });
            let said = Rc::new(RefCell::new(Vec::new()));
            let l = Rc::clone(&said);
            c.add_hook(sym("stock_m5_xfer"), move |c| {
                let mut f = vec![0; c.r[1] as usize];
                c.read_bytes(c.r[0], &mut f);
                l.borrow_mut().push(f);
                HookAction::Return(Some(0))
            });
            c.add_hook(sym("stock_m5_nor_write"), |_| panic!("NOR"));
            let wrote = Rc::new(RefCell::new(Vec::new()));
            let w = Rc::clone(&wrote);
            c.add_hook(nand, move |c| {
                let mut b = vec![0; 0x82_0000];
                c.read_bytes(c.r[3], &mut b);
                w.borrow_mut().push(((c.r[0] - c.r[3], c.r[1]), b));
                HookAction::Return(Some(0))
            });
            c.call(run | 1, &[], &[], 0xA1FF_0000, 100_000_000).unwrap();
            let wrote = wrote.borrow();
            assert_eq!(wrote.len(), 1, "{model:?}");
            assert!(wrote[0].0 == (0x2_0000, 0x80_0000) && wrote[0].1 == frm, "{model:?}: {:x?}", wrote[0].0);
            let said = said.borrow();
            assert!(said.len() == 1 && said[0].starts_with(b"\x11\x0eFWUpResult:0"), "{model:?}: {said:x?}");
        }
    }
}

/// the firmware's own loader w/ a file that has more in it than the applet: the start page, MENU, back to live view
#[test]
fn camera_opens_the_installer() {
    std::thread::scope(|s| {
        for (model, key0) in CameraModel::ALL.into_iter().zip([0xA07F_B16C, 0xA07F_AA1C, 0xA07F_B54C]) {
            s.spawn(move || {
                let Some(a) = app(model) else { return };
                let mut cam = Camera::from_package(&a.b.pkg).unwrap();
                cam.mount_sd_file("DOOM.BIN", a.bin.clone());
                // nobody gets to the M5
                for f in ["stock_m5_hold", "stock_m5_nor_write", "stock_m5_nor_dump", "stock_m5_off"] {
                    cam.cpu_mut().add_hook(a.b.build.sym(f) & !1, move |_| panic!("{f} before OK"));
                }
                let polls = Rc::new(RefCell::new(0));
                let n = Rc::clone(&polls);
                cam.run_autonomous_open(0x21, 7, 4_000_000_000, move |c, _| {
                    // only the start page sleeps for 33 ms
                    *n.borrow_mut() += u32::from(c.r[0] == 33);
                    c.w32(key0, if *n.borrow() == 5 { 3 << 20 } else { 0 });
                })
                .unwrap();
                let c = cam.cpu();
                assert!(c.last_error.is_none(), "{:?}", c.last_error);
                assert_eq!((c.r32(a.syms["g"].va() + G_STATE), c.r32(a.syms["g"].va() + G_NO)), (1, 0), "{model:?}");
                assert!(*polls.borrow() >= 5 && cam.screen_id() == 0x15 && cam.open_sd_fds() == 0, "{model:?}");
            });
        }
    });
}

/// not at the 1st try, but it stays at it
#[test]
fn installer_tries_again() {
    let model = CameraModel::Dp1m;
    let Some(i) = First::new(model) else { return };
    let at = |va: u32| (va - NOR_VA) as usize;
    // what the way in & the vectors read back as
    let mut m = Cam::new(i.app, Nor::new(i.old, 1));
    m.glitch = Some(Box::new(move |k, d| match k {
        1 => d[at(0x8_1234)] ^= 1,
        3..=15 => d[at(RESET + 1)] ^= 0x10,
        _ => {}
    }));
    assert_eq!((m.run(), m.g(G_TRIES)), (Some(OK), 0));
    let (nor, w) = m.off();
    check(&nor, i.img, i.old, "glitches");
    let erases = |va: u32| w.ops.iter().filter(|o| **o == NorOp::Erase(va)).count();
    assert_eq!((erases(0x8_0000), erases(VECTORS)), (2, 14));

    // the card's out in the middle of it, & somebody turns the camera off before that. keys all the time
    let mut m = Cam::new(i.app, Nor::new(i.old, 1));
    let (sent, back) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(0)));
    let sym = |n: &str| i.app.b.build.sym(n) & !1;
    let (w, card) = (Rc::clone(&m.w), Rc::clone(&m.card));
    let (msg, bin) = (0xA1FC_0000, i.app.bin.clone());
    m.cpu.w8(msg + 8, 6);
    m.cpu.w8(msg + 0x28, 5);
    m.cpu.add_hook(sym("stock_prcv_mbx"), {
        let mut n = 0;
        move |c| {
            assert_eq!(c.r[0], 0x11);
            n += 1;
            let ms = w.borrow().ms;
            if ms > 40_000 && ms < 60_000 {
                *card.borrow_mut() = None;
            }
            let m = match n {
                50 => msg,
                _ if n % 7 == 0 => msg + 0x20,
                _ => return HookAction::Return(Some(TIMEOUT)),
            };
            c.w32(c.r[1], m);
            HookAction::Return(Some(0))
        }
    });
    let b = Rc::clone(&back);
    m.cpu.add_hook(sym("stock_rel_mpf"), move |c| {
        assert_eq!((c.r[0], c.r[1]), (0x10, msg + 0x20));
        *b.borrow_mut() += 1;
        HookAction::Return(Some(0))
    });
    let s = Rc::clone(&sent);
    m.cpu.add_hook(sym("stock_snd_mbx"), move |c| {
        s.borrow_mut().push((c.r[0], c.r[1]));
        HookAction::Return(Some(0))
    });
    // half done, so MENU doesn't do anything
    assert_eq!((m.run(), m.g(G_HALF)), (Some(FILE), 1));
    assert!(*sent.borrow() == [(0x11, msg)] && *back.borrow() > 100, "{sent:?} {back:?}");
    *m.card.borrow_mut() = Some(bin);
    m.w.borrow_mut().ms = 60_000;
    assert_eq!((m.press(KEY_OK), m.g(G_RESULT), m.g(G_HALF)), (Some(0), OK, 0));
    assert_eq!(m.press(KEY_MENU), Some(1));
    check(&m.off().0, i.img, i.old, "card out");

    // an M5 that never gets ready
    let mut m = Cam::new(i.app, Nor::new(i.old, 1));
    m.cpu.stub(sym("stock_m5_busy"), Some(1));
    assert_eq!((m.run(), m.g(G_HALF), m.g(G_WROTE)), (Some(LINK), 0, 0));
}
