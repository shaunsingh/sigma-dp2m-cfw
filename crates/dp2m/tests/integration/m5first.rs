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
const M6M: u32 = 7;
const CARD: u32 = 8;
const CABLE: u32 = 9;
/// & its state
const ST_START: u32 = 1;
const ST_END: u32 = 2;
const ST_NO: u32 = 3;
const ST_M6M: u32 = 4;
/// & what's in its `g`
const G_NO: u32 = 8;
const G_STATE: u32 = 20;
const G_RESULT: u32 = 28;
const G_WROTE: u32 = 32;
const G_TRIES: u32 = 44;
const G_HALF: u32 = 48;
const G_COPY: u32 = 56;

/// what `Cam::call` returns once stock has restarted the camera
const RESTART: u32 = 0x5245_5354;

/// stock's updater: its screen's checks, the directory scan in there, the lone C7xFRM.bin, the task that does it
const UPD: [[u32; 4]; 3] = [
    [0xA005_FF30, 0xA005_FD18, 0xA000_EA8C, 0xA016_997C],
    [0xA005_FD1C, 0xA005_FB04, 0xA000_EAA0, 0xA016_9764],
    [0xA006_0238, 0xA006_0020, 0xA000_EA88, 0xA016_9CC8],
];
/// writes 1 NAND block. what it's made of is as far away from it in all 3: pages, the spare bytes of 1, erase, program
const NAND_BLOCK: [u32; 3] = [0xA012_CE18, 0xA012_CC00, 0xA012_D120];
const NAND_READ: u32 = 0x2064;
const NAND_SPARE: u32 = 0x16D0;
const NAND_ERASE: u32 = 0x3AA8;
const NAND_PROGRAM: u32 = 0x34F8;
const BLOCK: usize = 0x2_0000;
/// where stock's writer picks the copy
const NAND_PICK: [u32; 3] = [0xA000_E96A, 0xA000_E97E, 0xA000_E966];
/// a copy of the M6M: this many blocks, the first 64 good ones are used
const COPY: u32 = 148;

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

/// the M6M's NAND, by physical block
#[derive(Clone, Default)]
struct Nand {
    at: BTreeMap<u32, Vec<u8>>,
    /// marked as such / no mark, but an erase fails
    bad: Vec<u32>,
    worn: Vec<u32>,
    /// reads of this one fail
    mute: Option<u32>,
    /// block, None = erase, NOR ops so far
    log: Vec<(u32, Option<Vec<u8>>, usize)>,
}

impl Nand {
    /// `frm` as stock's writer leaves it in copy 0-2
    fn put(&mut self, frm: &[u8], copy: u32) {
        let list: Vec<u32> = (1 + COPY * copy..).filter(|b| !self.bad.contains(b)).take(64).collect();
        for (k, b) in list.iter().enumerate() {
            self.at.insert(*b, frm[BLOCK * (k + 1)..][..BLOCK].to_vec());
        }
        self.at.insert(0, block0(frm, &list));
    }

    fn read(&self, block: u32, at: usize, n: usize) -> Vec<u8> {
        let mut d = self.at.get(&block).and_then(|d| d.get(at..)).unwrap_or_default().to_vec();
        d.resize(n, 0xFF);
        d
    }

    fn op(&mut self, block: u32, data: Option<&Vec<u8>>) {
        match data {
            None => drop(self.at.remove(&block)),
            Some(d) => assert!(self.at.insert(block, d.clone()).is_none(), "block {block} wasn't empty"),
        }
    }

    /// what the chip's ROM does at power-on: 64 blocks, block 0 knows which ones. is that `frm`
    fn starts(&self, frm: &[u8]) -> bool {
        let Some(ipl) = self.at.get(&0).filter(|d| d.len() == 0x280 && d[..0x200] == frm[..0x200]) else { return false };
        ipl[0x200..].chunks(2).enumerate().all(|(k, b)| {
            let b = u32::from(u16::from_be_bytes([b[0], b[1]]));
            self.at.get(&b).is_some_and(|d| d[..] == frm[BLOCK * (k + 1)..][..BLOCK])
        })
    }
}

/// the header & the list, blank behind that. a DP1M's looks the same
fn block0(frm: &[u8], list: &[u32]) -> Vec<u8> {
    let list = list.iter().flat_map(|b| (*b as u16).to_be_bytes());
    frm[..0x200].iter().copied().chain(list).collect()
}

/// what's in the NAND before: not the same in any block, but that's not where the applet looks
fn before(frm: &[u8]) -> Vec<u8> {
    let mut d = frm.to_vec();
    d[0x1FF] ^= 0xFF;
    for b in d.chunks_mut(BLOCK).skip(1) {
        b[0x8000] ^= 0xFF;
    }
    d
}

/// what the M6M's part sees & does
struct Upd {
    /// C7xFRM.bin
    frm: Option<Vec<u8>>,
    /// what else is on the card
    others: Vec<(&'static str, Vec<u8>)>,
    /// battery level, 4 is what stock wants
    level: u32,
    cable: u32,
    /// the clock, stock's writer picks the copy by it
    tick: u64,
    nand: Nand,
    restarted: bool,
}

impl Upd {
    /// the package's file on the card, something else in `copy` & running
    fn ready(&mut self, frm: &[u8], copy: u32) {
        self.frm = Some(frm.to_vec());
        self.nand.put(&before(frm), copy);
    }
}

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
    upd: Rc<RefCell<Upd>>,
    /// stock's task for updates
    updater: u32,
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
        w.borrow_mut().sems.extend([(0xD, 1), (0xE, 1), (0x16, 1), (0x17, 1), (0x26, 0)]);
        let sym = |n: &str| b.build.sym(n) & !1;
        let own = |n: &str| app.syms[n].va();
        let xfer = sym("stock_m5_xfer");
        let mut link = ([0; 16], (xfer - XFER + TASK) | 1, None, 0);
        link.0[13] = SP - 0x8000;
        let card = Rc::new(RefCell::new(Some(bin)));
        let upd = Rc::new(RefCell::new(Upd { frm: None, others: Vec::new(), level: 4, cable: 0, tick: 0, nand: Nand::default(), restarted: false }));
        let updater = UPD[b.build.img.model as usize][3];
        let mut m = Self { cpu, s3: s3.to_vec(), xfer, entry: 0, g: own("g"), keys: Rc::default(), card, upd, updater, w, link, glitch: None, dumps: 0 };
        for site in [0xA001_D5BE, 0xA001_E12C, 0xA001_D6A6] {
            m.cpu.stub(m.callee(site), None);
        }
        // the line for the M5's log: from the updater, not from the link itself
        m.hook(0xA001_D58E, |c| if c.r[14] < 0xA001_0000 { HookAction::Continue } else { HookAction::Return(None) });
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
        let pos = Rc::new(RefCell::new([0; 3]));
        let (c, u, p) = (Rc::clone(&m.card), Rc::clone(&m.upd), Rc::clone(&pos));
        let frm = b.build.img.model.m6m_filename();
        m.cpu.add_hook(sym("stock_mdf_open"), move |cpu| {
            let fd = match cstr(cpu, cpu.r[0]).strip_prefix("I:\\") {
                Some("DOOM.BIN") if c.borrow().is_some() => 3,
                Some(n) if n == frm && u.borrow().frm.is_some() => 4,
                // just the 1st one
                Some(n) if u.borrow().others.first().is_some_and(|o| o.0 == n && !o.1.is_empty()) => 5,
                _ => return HookAction::Return(Some(!0)),
            };
            p.borrow_mut()[fd - 3] = 0;
            HookAction::Return(Some(fd as u32))
        });
        m.cpu.stub(sym("stock_mdf_close"), Some(0));
        let (p, u) = (Rc::clone(&pos), Rc::clone(&m.upd));
        m.cpu.add_hook(sym("stock_mdf_lseek"), move |c| {
            // from the start, or stock looks how long C7xFRM.bin is
            let at = match (c.r[0], c.r[2]) {
                (3, 0) => c.r[1],
                (4, 0 | 2) => c.r[1] + if c.r[2] == 2 { u.borrow().frm.as_ref().unwrap().len() as u32 } else { 0 },
                x => panic!("lseek {x:?}"),
            };
            p.borrow_mut()[c.r[0] as usize - 3] = at as usize;
            c.w32(c.r[3], at);
            HookAction::Return(Some(0))
        });
        // the update screen has its own way to the same card
        let scan = UPD[b.build.img.model as usize][1];
        let [open, read, close] = [0x82, 0x98, 0xF2].map(|o| bl_target(&m.s3, scan + o) & !1);
        let (u, p) = (Rc::clone(&m.upd), Rc::clone(&pos));
        m.cpu.add_hook(open, move |cpu| {
            let name = cstr(cpu, cpu.r[0]);
            p.borrow_mut()[2] = 0;
            let there = u.borrow().others.iter().any(|o| name.strip_prefix("I:\\") == Some(o.0) && !o.1.is_empty());
            HookAction::Return(Some(if there { 5 } else { !0 }))
        });
        m.cpu.stub(close, Some(0));
        for at in [STUBS + 0x40, b.build.img.model.stock().mdf_read & !1, read] {
            let (card, u, pos) = (Rc::clone(&m.card), Rc::clone(&m.upd), Rc::clone(&pos));
            m.cpu.add_hook(at, move |c| {
                let (card, u, k) = (card.borrow(), u.borrow(), c.r[0] as usize - 3);
                let Some(f) = (if k == 2 { u.others.first().map(|o| &o.1) } else { [&*card, &u.frm][k].as_ref() }) else {
                    return HookAction::Return(Some(!0));
                };
                let p = &mut pos.borrow_mut()[k];
                let n = (c.r[2] as usize).min(f.len().saturating_sub(*p));
                c.write_bytes(c.r[1], &f[*p..*p + n]);
                c.w32(c.r[3], n as u32);
                *p += n;
                HookAction::Return(Some(0))
            });
        }
        m.updater_hooks(b);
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
            let mut h = crc32fast::Hasher::new_with_initial(c.r[2]);
            h.update(&b);
            HookAction::Return(Some(h.finalize()))
        });
        m.load_applet(app);
        m
    }

    /// the loader's part
    fn load_applet(&mut self, app: &App) {
        let be = |o: usize| u32::from_be_bytes(app.bin[o..o + 4].try_into().unwrap());
        let (len, bss) = (be(16) as usize, be(20));
        assert_eq!((be(0), be(8)), (0x4432_4150, LOAD));
        self.cpu.write_bytes(LOAD, &app.bin[..len]);
        self.cpu.write_bytes(LOAD + len as u32, &vec![0; (bss - LOAD) as usize - len]);
        self.entry = be(12);
    }

    /// stock's updater from the screen's checks to the NAND's blocks & the restart
    fn updater_hooks(&mut self, b: &BuiltModel) {
        let model = b.build.img.model;
        let (st, [look, scan, lone, task]) = (model.stock(), UPD[model as usize]);
        let call = |s3: &[u8], site: u32| bl_target(s3, site) & !1;
        // the directory, for both scans: stock has 2 sets of functions for that
        let dir = Rc::new(RefCell::new(0));
        for at in [st.mdf_opendir, call(&self.s3, scan + 0x2A)] {
            let d = Rc::clone(&dir);
            self.cpu.add_hook(at, move |c| {
                *d.borrow_mut() = 0;
                c.w32(c.r[1], 1);
                HookAction::Return(Some(0))
            });
        }
        for at in [st.mdf_readdir, call(&self.s3, scan + 0x40)] {
            let (d, u, card) = (Rc::clone(&dir), Rc::clone(&self.upd), Rc::clone(&self.card));
            self.cpu.add_hook(at, move |c| {
                let u = u.borrow();
                let mut names: Vec<&str> = u.others.iter().map(|o| o.0).collect();
                names.extend(card.borrow().is_some().then_some("DOOM.BIN"));
                names.extend(u.frm.is_some().then_some(model.m6m_filename()));
                let k = d.replace_with(|k| *k + 1);
                let Some(n) = names.get(k) else { return HookAction::Return(Some(1)) };
                c.write_bytes(c.r[1], &[n.as_bytes(), &vec![0; 0x100 - n.len()]].concat());
                HookAction::Return(Some(0))
            });
        }
        for at in [st.mdf_closedir, call(&self.s3, scan + 0x1F6)] {
            self.cpu.stub(at, Some(0));
        }
        // card is there, battery is there, its level, no flash
        for (site, v) in [(2, 2), (0x40, 1), (0x78, 0)] {
            self.cpu.stub(call(&self.s3, look + site), Some(v));
        }
        let u = Rc::clone(&self.upd);
        self.cpu.add_hook(call(&self.s3, look + 0x4A), move |_| HookAction::Return(Some(u.borrow().level)));
        let u = Rc::clone(&self.upd);
        self.cpu.add_hook(b.build.sym("stock_get_cable_flags") & !1, move |c| {
            c.w32(c.r[0], u.borrow().cable);
            HookAction::Return(Some(0))
        });
        // what's on screen, the LED, AF, ring & lens that get parked before, settings & supplies after it
        for f in ["stock_argb_clear", "stock_argb_commit"] {
            self.cpu.stub(b.build.sym(f) & !1, None);
        }
        let run = call(&self.s3, task + 0x1C);
        for site in [look + 0xE4, look + 0xE8, run + 0x30, run + 0x38].into_iter().chain([2, 6, 0xC, 0x10, 0x14, 0x18, 0x28, 0x2C, 0x36].map(|o| task + o)) {
            self.cpu.stub(call(&self.s3, site), Some(0));
        }
        // interrupts & the NAND's pins, caches
        for site in [2, 0x50, 0x28] {
            self.cpu.stub(call(&self.s3, lone + site), None);
        }
        // the clock the writer looks at
        let u = Rc::clone(&self.upd);
        self.cpu.add_hook(call(&self.s3, call(&self.s3, lone + 0x4A) + 0xA), move |c| {
            let t = u.borrow().tick;
            c.w32(c.r[0], (t >> 32) as u32);
            c.w32(c.r[0] + 4, t as u32);
            HookAction::Return(Some(0))
        });
        // the chip: 2 KB pages, 4 sectors each, 64 to a block
        let nand = NAND_BLOCK[model as usize];
        let geo = self.cpu.r32(nand - NAND_READ + 0x10 - 0x72C);
        self.cpu.w8(geo + 4, 4);
        self.cpu.w8(geo + 5, 64);
        let u = Rc::clone(&self.upd);
        self.cpu.add_hook(nand - NAND_READ, move |c| {
            let u = u.borrow();
            if u.nand.mute == Some(c.r[0]) {
                return HookAction::Return(Some(0x20));
            }
            let at = (c.r[1] as usize * 4 + c.r[2] as usize) * 512;
            let d = u.nand.read(c.r[0], at, c.r[3] as usize * 512);
            assert!(at + d.len() <= BLOCK);
            c.write_bytes(c.r32(c.r[13]), &d);
            HookAction::Return(Some(0))
        });
        let u = Rc::clone(&self.upd);
        self.cpu.add_hook(nand - NAND_SPARE, move |c| {
            let mut d = [0xFF; 64];
            if u.borrow().nand.bad.contains(&c.r[0]) {
                d[0] = 0;
            }
            c.write_bytes(c.r[2], &d);
            HookAction::Return(Some(0))
        });
        let (u, w) = (Rc::clone(&self.upd), Rc::clone(&self.w));
        self.cpu.add_hook(nand - NAND_ERASE, move |c| {
            let (mut u, mut w) = (u.borrow_mut(), w.borrow_mut());
            // ~0.1 s for all of a block
            w.sleep(100);
            if u.nand.worn.contains(&c.r[0]) {
                return HookAction::Return(Some(0x40));
            }
            u.nand.op(c.r[0], None);
            u.nand.log.push((c.r[0], None, w.ops.len()));
            HookAction::Return(Some(0))
        });
        let (u, w) = (Rc::clone(&self.upd), Rc::clone(&self.w));
        self.cpu.add_hook(nand - NAND_PROGRAM, move |c| {
            assert_eq!(c.r[1], 0);
            let mut d = vec![0; c.r[2] as usize * 2048];
            c.read_bytes(c.r[3], &mut d);
            if c.r[0] == 0 {
                // 1 page, the rest of it is whatever's behind the list
                d.truncate(0x280);
            }
            let mut u = u.borrow_mut();
            u.nand.op(c.r[0], Some(&d));
            u.nand.log.push((c.r[0], Some(d), w.borrow().ops.len()));
            HookAction::Return(Some(0))
        });
        let (u, w) = (Rc::clone(&self.upd), Rc::clone(&self.w));
        self.cpu.add_hook(call(&self.s3, task + 0x3A), move |_| {
            u.borrow_mut().restarted = true;
            w.borrow_mut().req = Some(MWait::Sleep);
            HookAction::Jump(STOP)
        });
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

    /// `pc` & the link task side by side, up to where the first one's done. `after`: ms before it starts. the updater's task
    /// comes in once it gets its flag
    fn call(&mut self, pc: u32, args: [u32; 3], after: u64) -> Option<u32> {
        let mut regs = vec![[0; 16], self.link.0];
        regs[0][..3].copy_from_slice(&args);
        (regs[0][13], regs[0][14]) = (SP, STOP | 1);
        let start = self.w.borrow().ms + after;
        let (mut pcs, mut waits, mut rets) = (vec![pc, self.link.1], vec![Some(MWait::Delay(start)), self.link.2], vec![args[0], self.link.3]);
        loop {
            if self.w.borrow().cut {
                return None;
            }
            if self.upd.borrow().restarted {
                return Some(RESTART);
            }
            if pcs.len() == 2 && self.w.borrow().flags.get(&2).is_some_and(|f| f & 4 != 0) {
                let mut r = [0; 16];
                (r[13], r[14]) = (SP - 0x4000, STOP | 1);
                regs.push(r);
                pcs.push(self.updater | 1);
                waits.push(None);
                rets.push(0);
            }
            let mut idle = true;
            for k in [1, 2, 0].into_iter().filter(|&k| k < pcs.len()).collect::<Vec<_>>() {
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
                if k == 2 && waits[k].is_none() {
                    self.w.borrow_mut().flags.insert(2, 0);
                }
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

fn cstr(c: &Cpu, va: u32) -> String {
    (va..va + 64).map(|a| c.r8(a)).take_while(|&b| b != 0).map(char::from).collect()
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
        ("vectors", a.b, flip(len + 0x138 + 0xB_FFFD)),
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

/// C7xFRM.bin went to copy 0-2 & the camera starts from that: 64 blocks, bad ones skipped, then block 0 w/ their list
fn check_nand(u: &Upd, frm: &[u8], copy: u32, what: &str) {
    let n = &u.nand;
    let list: Vec<u32> = (1 + COPY * copy..).filter(|b| !n.bad.contains(b) && !n.worn.contains(b)).take(64).collect();
    let want: Vec<u32> = list.iter().copied().chain([0]).flat_map(|b| [b; 2]).collect();
    assert_eq!(n.log.iter().map(|l| l.0).collect::<Vec<_>>(), want, "{what}");
    assert!(n.at[&0] == block0(frm, &list) && n.starts(frm), "{what}");
}

/// the whole package from the applet: the M5, then stock's updater w/ its own code up to the NAND's blocks & the restart
#[test]
fn stocks_updater_takes_over() {
    each(&|i| {
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        let mut armed = i.img.to_vec();
        flasher::put(&mut armed, RESET, &[0, 8]);
        let edit = |base: &[u8], vas: &[u32]| {
            let mut d = base.to_vec();
            for va in vas {
                d[(va - NOR_VA) as usize] ^= 0x5A;
            }
            d
        };
        let cases = [
            ("stock", i.old.to_vec(), i.img, true),
            ("Bank A", edit(i.img, &[0x60_0000]), i.img, true),
            ("core", edit(i.img, &[0x60_0000, 0xE_1234, 0x5C_5788]), &*armed, true),
            ("core w/ the check on", edit(&armed, &[0xE_1234, 0x5C_5788]), &armed, true),
            ("nothing", i.img.to_vec(), i.img, false),
        ];
        for (k, (name, old, want, wrote)) in cases.into_iter().enumerate() {
            let (what, from) = (format!("{:?} {name}", i.model), k as u32 % 3);
            let mut m = Cam::new(i.app, Nor::new(&old, 1));
            {
                let mut u = m.upd.borrow_mut();
                // stock would go for the one that's in use
                u.tick = 3_000_000 * k as u64 + u64::from(from);
                u.nand.bad = [5, 9, 13].into_iter().enumerate().map(|(c, b)| 1 + COPY * c as u32 + b).collect();
                u.ready(frm, from);
            }
            let said = Rc::new(RefCell::new(Vec::new()));
            let l = Rc::clone(&said);
            m.cpu.add_hook(m.xfer, move |c| {
                let mut f = vec![0; (c.r[1] as usize).min(32)];
                c.read_bytes(c.r[0], &mut f);
                l.borrow_mut().extend((f[0] == 0x11).then_some(f));
                HookAction::Continue
            });
            m.open().unwrap();
            assert_eq!((m.g(G_STATE), m.press(KEY_OK)), (ST_START, Some(0)), "{what}");
            assert_eq!((m.g(G_RESULT), m.g(G_STATE), m.g(G_WROTE)), (OK, ST_M6M, u32::from(wrote)), "{what}");
            assert!(m.upd.borrow().nand.log.is_empty() && said.borrow().is_empty(), "{what}");
            assert_eq!(m.g(G_COPY), from + 1, "{what}");
            assert_eq!(m.press(KEY_OK), Some(RESTART), "{what}");
            check_nand(&m.upd.borrow(), frm, (from + 1) % 3, &what);
            let said = said.take();
            assert!(said.len() == 1 && said[0].starts_with(b"\x11\x0eFWUpResult:"), "{what}: {said:x?}");
            let first = m.upd.borrow().nand.log[0].2;
            let (nor, w) = m.off();
            // all of the M5 first, & nothing after that
            println!("{what}: {} s, {} NOR ops, {} after the 1st NAND block", w.ms / 1000, w.ops.len(), w.ops.len() - first);
            assert!(w.ops[first..].is_empty(), "{what}: {:x?}", &w.ops[first..]);
            if wrote {
                check(&nor, want, &old, &what);
            } else {
                assert_eq!(w.ops, [], "{what}");
            }
            assert!(matches!(power_on(nor, 5), Start::Core(_)) || want[(RESET + 1 - NOR_VA) as usize] == 8, "{what}");
        }
    });
}

type Set<'a> = &'a (dyn Fn(&mut Upd) + Sync);

/// stock's updater wouldn't take it, or the file is somebody else's: not a single write, the M5 neither
#[test]
fn rest_gets_checked_first() {
    let model = CameraModel::Dp2m;
    let Some(i) = First::new(model) else { return };
    let frm = i.app.b.pkg[model.s3_off()..].to_vec();
    let edit = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut d = frm.clone();
        f(&mut d);
        d
    };
    for (what, f) in [
        ("damaged", edit(&|d| d[0x81_FFFF] ^= 1)),
        ("cut short", edit(&|d| d.truncate(0x81_0000))),
        ("too long", edit(&|d| d.push(0))),
        ("stock's", i.app.b.stock[model.s3_off()..].to_vec()),
        ("empty", Vec::new()),
    ] {
        let mut m = Cam::new(i.app, Nor::new(i.old, 1));
        m.upd.borrow_mut().frm = Some(f);
        m.open().unwrap();
        assert!(m.g(G_STATE) == ST_NO && m.g(G_NO) != 0, "{what}");
        assert_eq!((m.press(KEY_OK), m.g(G_STATE), m.press(KEY_MENU)), (Some(0), ST_NO, Some(1)), "{what}");
        assert!(m.off().1.ops.is_empty(), "{what}");
    }

    let set = |m: &Cam, f: &dyn Fn(&mut Upd)| f(&mut m.upd.borrow_mut());
    let head = |ver: &[u8]| {
        let mut h = i.app.b.pkg[..0x200].to_vec();
        h[0x10..0x10 + ver.len()].copy_from_slice(ver);
        h
    };
    let (new, old) = (head(b"2.00"), head(b"1.04"));
    let cases: [(&str, u32, Set, Set); 7] = [
        ("package next to it", CARD, &|u| u.others = vec![("DP2MV200.bin", new.clone())], &|u| u.others.clear()),
        ("old package next to it", CARD, &|u| u.others = vec![("DP2MV104.bin", old.clone())], &|u| u.others.clear()),
        ("broken package next to it", CARD, &|u| u.others = vec![("DP2MV200.bin", Vec::new())], &|u| u.others.clear()),
        ("Firm.bin next to it", CARD, &|u| u.others = vec![("IMG.JPG", Vec::new()), ("Firm.bin", Vec::new())], &|u| u.others.clear()),
        ("battery", BATTERY, &|u| u.level = 3, &|u| u.level = 4),
        ("AV cable", CABLE, &|u| u.cable = 1 << 26, &|u| u.cable = 0),
        ("file's gone", M6M, &|u| u.frm = None, &|u| u.frm = Some(frm.clone())),
    ];
    // before the M5's part, then between the 2
    let run = &|(what, want, bad, good): (&str, u32, Set, Set)| {
        let mut m = Cam::new(i.app, Nor::new(i.old, 1));
        set(&m, good);
        set(&m, &|u| u.ready(&frm, 2));
        m.open().unwrap();
        if want != M6M {
            set(&m, bad);
            assert_eq!((m.press(KEY_OK), m.g(G_RESULT), m.g(G_STATE), m.g(G_WROTE)), (Some(0), want, ST_END, 0), "{what}");
            assert!(m.w.borrow().starts[1] == 0 && m.upd.borrow().nand.log.is_empty(), "{what}");
            set(&m, good);
        }
        assert_eq!((m.press(KEY_OK), m.g(G_RESULT), m.g(G_STATE)), (Some(0), OK, ST_M6M), "{what}");
        set(&m, bad);
        assert_eq!((m.press(KEY_OK), m.g(G_RESULT), m.g(G_STATE)), (Some(0), want, ST_M6M), "{what}");
        assert!(m.upd.borrow().nand.log.is_empty(), "{what}");
        set(&m, good);
        if want == BATTERY {
            // or leave it for now
            assert_eq!(m.press(KEY_MENU), Some(1));
        } else {
            assert_eq!(m.press(KEY_OK), Some(RESTART), "{what}");
            check_nand(&m.upd.borrow(), &frm, 0, what);
        }
        check(&m.off().0, i.img, i.old, what);
    };
    std::thread::scope(|s| {
        for c in cases {
            s.spawn(move || run(c));
        }
    });
}

/// the applet at the page for the rest, the M5's part taken as done
fn at_the_rest(i: &First, set: &dyn Fn(&mut Upd)) -> Cam {
    let mut m = Cam::new(i.app, Nor::new(i.img, 1));
    set(&mut m.upd.borrow_mut());
    m.cpu.stub(i.app.syms["run"].va(), Some(OK));
    m.open().unwrap();
    assert_eq!((m.press(KEY_OK), m.g(G_STATE)), (Some(0), ST_M6M));
    m
}

/// power goes away anywhere in stock's NAND writes: up to block 0 the camera starts w/ what it had, after that w/ the new
/// one. whatever the clock says, wherever it runs from
#[test]
fn cut_in_the_rest() {
    each(&|first| {
        let i = &first;
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        let was = before(frm);
        let old = &was;
        std::thread::scope(|s| {
            for (from, tick) in (0..3).flat_map(|f| (0..3).map(move |t| (f, t))) {
                s.spawn(move || {
                    let what = format!("{:?} copy {from}, clock {tick}", i.model);
                    let mut rng = common::seeded_rng(0x3157_6000 + u64::from(from * 3 + tick) + 16 * i.model as u64);
                    let mut m = at_the_rest(i, &|u| {
                        u.tick = u64::from(tick) + 3 * 77_777;
                        // some of them anywhere
                        u.nand.bad = (1..=3 * COPY).filter(|b| b % 29 == tick * 7).collect();
                        u.nand.worn = vec![1 + COPY * ((from + 1) % 3) + 20];
                        u.ready(frm, from);
                    });
                    let start = m.upd.borrow().nand.clone();
                    assert!(start.starts(old) && !start.starts(frm), "{what}");
                    assert_eq!((m.g(G_COPY), m.press(KEY_OK)), (from + 1, Some(RESTART)), "{what}");
                    let u = m.upd.borrow();
                    check_nand(&u, frm, (from + 1) % 3, &what);
                    let used = 1 + COPY * from..1 + COPY * (from + 1);
                    assert!(u.nand.log.iter().all(|l| !used.contains(&l.0)), "{what}");
                    assert_eq!(u.nand.log.len(), 130, "{what}");
                    let mut n = start;
                    for (k, (b, data, _)) in u.nand.log.iter().enumerate() {
                        // between 2 ops, & in the middle of one: some of it is there, the rest is anything
                        assert_eq!(n.starts(old), k < 129, "{what}: cut before op {k}");
                        let mut half = n.clone();
                        let mut d = data.clone().or_else(|| half.at.get(b).cloned()).unwrap_or_else(|| vec![0xFF; BLOCK]);
                        let at = rng.random_range(0..d.len());
                        rng.fill(&mut d[at..]);
                        half.at.insert(*b, d);
                        assert_eq!(half.starts(old), *b != 0, "{what}: cut in op {k}");
                        n.op(*b, data.as_ref());
                    }
                    assert!(n.starts(frm), "{what}");
                });
            }
        });
    });
}

/// a copy that's worn out: the one after it. both of them: nothing happens, it doesn't get near the one in use
#[test]
fn no_room_for_the_rest() {
    each(&|first| {
        let i = &first;
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        for (worn, from) in [(1, 0), (1, 1), (2, 2)] {
            let what = format!("{:?} {worn} worn", i.model);
            let mut m = at_the_rest(i, &|u| {
                u.tick = u64::from(from);
                // 63 good ones aren't enough. stock only moves on if the last one fails, w/ a good one there it's stuck for good
                u.nand.worn = (1..=worn).flat_map(|c| (63..COPY).map(move |b| 1 + COPY * ((from + c) % 3) + b)).collect();
                u.ready(frm, from);
            });
            assert_eq!(m.press(KEY_OK), Some(RESTART), "{what}");
            let n = &m.upd.borrow().nand;
            let used = 1 + COPY * from..1 + COPY * (from + 1);
            assert!(n.log.iter().all(|l| !used.contains(&l.0)), "{what}");
            assert_eq!((n.starts(frm), n.starts(&before(frm))), (worn == 1, worn == 2), "{what}");
            assert_eq!(n.log.iter().any(|l| l.0 == 0), worn == 1, "{what}");
        }
    });
}

/// not what it knows: it says so & stock's writer stays as it is
#[test]
fn cant_tell_the_copy() {
    each(&|first| {
        let i = &first;
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        let (pick, look) = (NAND_PICK[i.model as usize], UPD[i.model as usize][0] - 0xA000_0000);
        let list = |u: &mut Upd, f: &dyn Fn(&mut [u16])| {
            let d = &mut u.nand.at.get_mut(&0).unwrap()[0x200..];
            let mut l: Vec<u16> = d.chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
            f(&mut l);
            d.copy_from_slice(&l.iter().flat_map(|b| b.to_be_bytes()).collect::<Vec<_>>());
        };
        let cases: [(&str, Set); 11] = [
            ("empty", &|u| drop(u.nand.at.remove(&0))),
            ("header", &|u| u.nand.at.get_mut(&0).unwrap()[7] = 0),
            ("block 0 can't be read", &|u| u.nand.mute = Some(0)),
            ("zeros", &|u| list(u, &|l| l.fill(0))),
            ("no list", &|u| list(u, &|l| l.fill(0xFFFF))),
            ("order", &|u| list(u, &|l| l.swap(40, 41))),
            ("twice", &|u| list(u, &|l| l[63] = l[62])),
            ("2 copies", &|u| list(u, &|l| l[63] += 148)),
            ("4th copy", &|u| list(u, &|l| l.iter_mut().for_each(|b| *b += 2 * 148))),
            ("something else runs", &|u| u.nand.at.get_mut(&(149 + (look >> 17))).unwrap()[look as usize % BLOCK] ^= 1),
            ("1 block can't be read", &|u| u.nand.mute = Some(149 + 9)),
        ];
        for (k, (what, f)) in cases.into_iter().enumerate() {
            let what = format!("{:?} {what}", i.model);
            let mut m = at_the_rest(i, &|u| {
                u.tick = 2;
                u.ready(frm, 1);
                f(u);
            });
            assert_eq!((m.g(G_COPY), m.cpu.r16(pick), m.cpu.r16(pick + 0x7A)), (0, 0x2303, 0x2803), "{what}");
            assert!(m.upd.borrow().nand.log.is_empty() && m.w.borrow().sems[&0xE] == 1 && m.w.borrow().sems[&0xD] == 1, "{what}");
            // the clock's choice, as in any update
            if k == 0 {
                assert_eq!(m.press(KEY_OK), Some(RESTART), "{what}");
                check_nand(&m.upd.borrow(), frm, 2, &what);
            }
        }
    });
}

/// MENU at that page, & the applet once more before the camera goes off: it finds its own changes
#[test]
fn rest_later() {
    each(&|first| {
        let i = &first;
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        let mut m = at_the_rest(i, &|u| u.ready(frm, 0));
        assert_eq!((m.g(G_COPY), m.press(KEY_MENU)), (1, Some(1)));
        m.load_applet(i.app);
        m.open().unwrap();
        assert_eq!(m.g(G_COPY), 0);
        m.cpu.start_cache_log();
        assert_eq!((m.press(KEY_OK), m.g(G_STATE), m.g(G_COPY)), (Some(0), ST_M6M, 1));
        // what it changed is out of the data cache, then the old code out of the other one
        let (pick, log) = (NAND_PICK[i.model as usize], m.cpu.stop_cache_log());
        let clean = log.iter().position(|l| l.0 == 12 && l.1 <= pick && l.1 + l.2 >= pick + 0x7C).unwrap();
        assert!(log[clean..].iter().any(|l| l.0 == 15), "{log:x?}");
        assert_eq!(m.press(KEY_OK), Some(RESTART));
        check_nand(&m.upd.borrow(), frm, 1, i.model.name());
    });
}

/// a cut in the M5's part: the M6M's isn't touched, & the next start of the applet does the M5 & offers the rest again
#[test]
fn cut_before_the_rest() {
    each(&|i| {
        let frm = &i.app.b.pkg[i.model.s3_off()..];
        let mut rng = common::seeded_rng(0x3157_5000 + i.model as u64);
        let points: Vec<_> = std::iter::repeat_with(|| rng.random_range(0..i.ops.len())).filter(|k| !i.dead.contains(k)).take(n_cuts(4)).map(|k| (k, k as u64)).collect();
        m5boot::cuts(&points, &|k, seed| {
            let mut m = Cam::new(i.app, Nor::new(i.old, seed));
            m.upd.borrow_mut().ready(frm, k as u32 % 3);
            m.w.borrow_mut().cut_at = Some(k);
            m.open().unwrap();
            let what = format!("{:?} cut @ {k}", i.model);
            assert_eq!(m.press(KEY_OK), None, "{what}");
            assert!(m.upd.borrow().nand.log.is_empty(), "{what}");
            let mut m = Cam::new(i.app, m.off().0);
            m.upd.borrow_mut().ready(frm, k as u32 % 3);
            m.open().unwrap();
            assert_eq!((m.press(KEY_OK), m.g(G_RESULT), m.g(G_STATE)), (Some(0), OK, ST_M6M), "{what}");
            assert_eq!(m.press(KEY_OK), Some(RESTART), "{what}");
            check_nand(&m.upd.borrow(), frm, (k as u32 + 1) % 3, &what);
            check(&m.off().0, i.img, i.old, &what);
        });
    });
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

/// the loader, the applet's pages & stock's own for the rest. the M5's part is taken as done, nobody flashes anything
#[test]
fn camera_hands_over() {
    const ARGB: u32 = 0xA21D_8C00;
    const LOADING: [u32; 3] = [0xA006_0074, 0xA005_FE60, 0xA006_037C]; // stock sits there until the restart
    const STACK: std::ops::Range<u32> = 0xA1FF_B000..0xA200_1000; // sim's
    std::thread::scope(|s| {
        for (model, key0) in CameraModel::ALL.into_iter().zip([0xA07F_B16C, 0xA07F_AA1C, 0xA07F_B54C]) {
            s.spawn(move || {
                let Some(a) = app(model) else { return };
                let (st, [look, scan, ..], s3) = (model.stock(), UPD[model as usize], a.b.build.img.s3());
                let sym = |n: &str| a.b.build.sym(n) & !1;
                let g = a.syms["g"].va();
                let mut cam = Camera::from_package(&a.b.pkg).unwrap();
                cam.mount_sd_file("DOOM.BIN", a.bin.clone());
                cam.mount_sd_file(model.m6m_filename(), a.b.pkg[model.s3_off()..].to_vec());
                let c = cam.cpu_mut();
                for f in ["stock_m5_hold", "stock_m5_nor_write", "stock_m5_nor_dump", "stock_m5_off"] {
                    c.add_hook(sym(f), move |_| panic!("{f}"));
                }
                c.add_hook(a.syms["run"].va(), move |c| {
                    c.w32(g + G_WROTE, 1);
                    HookAction::Return(Some(OK))
                });
                // the test's card has no directory
                let k = Rc::new(RefCell::new(0));
                for at in [st.mdf_opendir, bl_target(s3, scan + 0x2A) & !1] {
                    let k = Rc::clone(&k);
                    c.add_hook(at, move |c| {
                        *k.borrow_mut() = 0;
                        c.w32(c.r[1], 1);
                        HookAction::Return(Some(0))
                    });
                }
                for at in [st.mdf_readdir, bl_target(s3, scan + 0x40) & !1] {
                    let k = Rc::clone(&k);
                    c.add_hook(at, move |c| {
                        let names = ["DOOM.BIN", model.m6m_filename()];
                        let Some(n) = names.get(k.replace_with(|k| *k + 1)) else { return HookAction::Return(Some(1)) };
                        c.write_bytes(c.r[1], &[n.as_bytes(), &vec![0; 0x100 - n.len()]].concat());
                        HookAction::Return(Some(0))
                    });
                }
                for at in [st.mdf_closedir, bl_target(s3, scan + 0x1F6) & !1] {
                    c.stub(at, Some(0));
                }
                for (site, v) in [(2, 2), (0x40, 1), (0x4A, 4), (0x78, 0), (0xE4, 0)] {
                    c.stub(bl_target(s3, look + site) & !1, Some(v));
                }
                // it runs from copy 2
                let mut nand = Nand::default();
                nand.put(&a.b.pkg[model.s3_off()..], 1);
                c.add_hook(sym("stock_nand_raw"), move |c| {
                    let d = nand.read(c.r[0] / 256, c.r[0] as usize % 256 * 512, c.r[1] as usize * 512);
                    c.write_bytes(c.r[2], &d);
                    HookAction::Return(Some(0))
                });
                let flags = Rc::new(RefCell::new(Vec::new()));
                let f = Rc::clone(&flags);
                c.add_hook(sym("stock_set_flg"), move |c| {
                    f.borrow_mut().push((c.r[0], c.r[1]));
                    HookAction::Return(Some(0))
                });
                // stock's page is up, ours is gone. it would stay here
                let planes = Rc::new(RefCell::new(None));
                let p = Rc::clone(&planes);
                c.add_hook(LOADING[model as usize], move |c| {
                    let (mut osd, mut argb) = (vec![0; 640 * 480], vec![0; 640 * 480 * 2]);
                    c.read_bytes(0xA213_0000, &mut osd);
                    c.read_bytes(ARGB, &mut argb);
                    *p.borrow_mut() = Some((osd, argb));
                    HookAction::Jump((LOADING[model as usize] + 0x18) | 1)
                });
                c.write_bytes(STACK.start, &vec![0xA5; STACK.len()]);
                let n = Rc::new(RefCell::new(0));
                let p = Rc::clone(&n);
                // OK, OK, then MENU, each of them let go in between
                cam.run_autonomous_open(0x21, 7, 4_000_000_000, move |c, _| {
                    *p.borrow_mut() += u32::from(c.r[0] == 33);
                    c.w32(key0, match *p.borrow() { 5 | 15 => 3 << 30, 25 => 3 << 20, _ => 0 });
                })
                .unwrap();
                let c = cam.cpu();
                assert!(c.last_error.is_none(), "{:?}", c.last_error);
                assert_eq!(flags.borrow().iter().filter(|f| **f == (2, 4)).count(), 1, "{model:?} {flags:x?}");
                // & stock's writer goes to the 3rd
                let pick = NAND_PICK[model as usize];
                assert_eq!([0, 2, 4, 6, 0x7A].map(|o| c.r16(pick + o)), [0x2302, 0x2200, 0x46C0, 0x46C0, 0x2802], "{model:?}");
                let (osd, argb) = planes.take().expect("stock's page");
                assert!(argb.iter().all(|&b| b == 0) && osd.iter().any(|&b| b != osd[0]), "{model:?}");
                let used = STACK.end - STACK.clone().find(|&a| c.r8(a) != 0xA5).unwrap();
                println!("{model:?}: {used} B of the UI task's stack");
                assert!(used < 0x300C / 2);
                assert_eq!(cam.screen_id(), 0x15);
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
