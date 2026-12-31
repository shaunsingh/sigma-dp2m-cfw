//! M5 rescue program (m5 rescue.fr80): on the serial port model, w/ the M6M's sender on the other end.
//! the model itself gets checked w/ the stock driver first

use dp2m_emu::fr80::Emulator;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp};
use dp2m_emu::fr80::sio::{LOG_READY, Sio};
use dp2m_emu::image::CameraModel;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common;

const PORT: u32 = 0x5A7;
const BUSY: u8 = 0x20;
const SP: u32 = 0x8008_0800;
const BUF: u32 = 0x8001_6B04;
const M5_DELTA: u32 = 0x0003_BF80;
const RESCUE: u32 = 0x0008_0000;
const SRAM: u32 = 0x6A01_1000;
const LEN: u32 = 0x800;
const RESET: u32 = 0x000F_FFFC;
const LOG: u32 = 0x0009_0000;
const SECTOR: usize = 0x1_0000;
const TICK: u64 = 500;

const OK: u8 = 1;
const REFUSED: u8 = 2;
const BAD_CRC: u8 = 3;
const PROGRAM: u8 = 5;

type Log = Vec<(u8, Vec<u8>)>;

fn rnd(rng: &mut StdRng) -> Vec<u8> {
    let mut v = vec![0; SECTOR];
    rng.fill(&mut *v);
    v
}

fn sector(img: &[u8], sec: u8) -> &[u8] {
    &img[((usize::from(sec) << 16) - NOR_VA as usize)..][..SECTOR]
}

/// frame as the M6M sends it
pub(crate) fn frame(cmd: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = if cmd < 0x80 { vec![cmd, payload.len() as u8] } else { vec![cmd] };
    f.extend_from_slice(payload);
    f.push(f.iter().fold(0u8, |a, &b| a.wrapping_sub(b)));
    f
}

/// what goes wrong w/ one try: block no., bytes that make it, bits that flip in the first
#[derive(Clone, Copy, Debug)]
struct Glitch {
    block: usize,
    len: usize,
    flip: u8,
}

/// svc_exec started it
pub(crate) fn runs(e: &Emulator) -> bool {
    (SRAM..SRAM + LEN).contains(&e.pc)
}

/// the rescue program running, the M6M's end of the link & the clock both live on
pub(crate) struct Rescue {
    pub(crate) e: Emulator<'static>,
    /// instructions per ms
    pub(crate) speed: u64,
    seen: u32,
    seq: u8,
    glitches: Vec<Glitch>,
    tries: usize,
    /// the power went away
    pub(crate) cut: bool,
}

impl Rescue {
    /// `e` runs it already
    pub(crate) fn on(e: Emulator<'static>, speed: u64) -> Self {
        assert!(runs(&e), "{:#x}", e.pc);
        Self { e, speed, seen: 0, seq: 0, glitches: Vec::new(), tries: 0, cut: false }
    }

    pub(crate) fn new(nor: Nor, speed: u64) -> Self {
        let mut e = Emulator::new(&[], 0);
        for i in 0..LEN {
            e.w8(SRAM + i, nor.data()[(RESCUE + i - NOR_VA) as usize]);
        }
        e.nor = Some(nor);
        e.sio = Some(Sio::default());
        e.map_sdram(0x8018_0000, SECTOR);
        e.w8(PORT, BUSY);
        e.irq_enabled = true;
        e.r[4] = 0x33;
        let err = e.run(SRAM, 1000).unwrap_err();
        assert!(Emulator::at_step_limit(&err), "{err}");
        Self { seq: 0x33, ..Self::on(e, speed) }
    }

    pub(crate) fn sio(&mut self) -> &mut Sio {
        self.e.sio.as_mut().unwrap()
    }

    pub(crate) fn nor(&self) -> &Nor {
        self.e.nor.as_ref().unwrap()
    }

    pub(crate) fn step(&mut self) {
        if self.cut {
            return;
        }
        let err = self.e.resume(TICK).unwrap_err();
        self.cut = err == "power cut";
        assert!(self.cut || Emulator::at_step_limit(&err), "{err}");
    }

    pub(crate) fn sleep(&mut self, ms: u64) {
        for _ in 0..ms * self.speed / TICK {
            self.step();
        }
    }

    pub(crate) fn busy(&mut self) -> bool {
        self.step();
        self.e.r8(PORT) & BUSY != 0
    }

    /// flag 0x35 is set by the edge & cleared before each block
    pub(crate) fn edge(&mut self) -> Option<()> {
        for _ in 0..10 * self.speed / TICK {
            if self.sio().edges != self.seen {
                self.seen = self.sio().edges;
                return Some(());
            }
            self.step();
        }
        None
    }

    fn once(&mut self, f: &[u8]) -> Option<Vec<u8>> {
        let glitch = self.glitches.pop();
        let mut blocks = Vec::new();
        let mut rest = f;
        while !rest.is_empty() {
            let n = if blocks.is_empty() || rest.len() <= 0x40 { 0x40 } else { 0x80 };
            let mut b = vec![0x5A; n];
            let have = n.min(rest.len());
            b[..have].copy_from_slice(&rest[..have]);
            rest = &rest[have..];
            blocks.push(b);
        }
        for (i, b) in blocks.iter_mut().enumerate() {
            self.edge()?;
            if let Some(g) = glitch.filter(|g| g.block == i) {
                b.truncate(g.len);
                if let Some(b) = b.first_mut() {
                    *b ^= g.flip;
                }
            }
            self.sio().clock(b);
        }
        self.edge()?;
        let n = glitch.filter(|g| g.block == blocks.len()).map_or(0x40, |g| g.len);
        let r = self.sio().clock(&vec![0xFF; n]);
        (n == 0x40 && [0xF0, 0xF1, 0xF8].contains(&r[0])).then_some(r)
    }

    /// `stock_m5_xfer`
    pub(crate) fn xfer(&mut self, f: &[u8]) -> Option<Vec<u8>> {
        for _ in 0..6 {
            self.tries += 1;
            if let Some(r) = self.once(f) {
                return Some(r);
            }
            self.sleep(15);
        }
        None
    }

    fn cmd(&mut self, payload: &[u8]) {
        let r = self.xfer(&frame(0x6E, payload)).unwrap();
        assert_eq!(r[..2], [0xF0, 0x10]);
    }

    /// {result, seq, sector}, crc
    fn status(&mut self) -> ([u8; 3], u32) {
        for _ in 0..1_000_000 {
            if !self.busy() {
                break;
            }
        }
        let r = self.xfer(&frame(0x6E, &[0])).unwrap();
        assert_eq!(r[..3], [0xF1, 8, 0x81]);
        assert_eq!(r[..11].iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
        ([r[3], r[4], r[5]], u32::from_be_bytes(r[6..10].try_into().unwrap()))
    }

    fn upload(&mut self, data: &[u8]) {
        for (k, c) in data.chunks(240).enumerate() {
            let k = (k as u16).to_be_bytes();
            self.cmd(&[&[1, 0, k[0], k[1], 0, 0][..], c].concat());
        }
    }

    fn job(&mut self, what: u8, sec: u8, crc: u32) -> (u8, u32) {
        self.seq = self.seq.wrapping_add(1).max(1);
        self.cmd(&[&[what, self.seq, sec, 0][..], &crc.to_be_bytes()].concat());
        self.sleep(2);
        let (s, crc) = self.status();
        assert_eq!(s[1..], [self.seq, sec]);
        (s[0], crc)
    }

    fn write(&mut self, sec: u8, data: &[u8]) -> (u8, u32) {
        self.upload(data);
        self.job(3, sec, crc32fast::hash(data))
    }
}

fn image(model: CameraModel) -> Option<&'static [u8]> {
    common::built_model(model).map(|b| &b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN])
}

/// the stock driver w/o its kernel: event flags & the interrupts are the test's
fn stock(model: CameraModel) -> Option<Emulator<'static>> {
    let b = common::built_model(model)?;
    let image = b.stock[model.s2_off() + 0x4080..][..NOR_LEN].to_vec();
    let mut nor = Nor::new(&image, 1);
    for va in [0x4C_DF3E, 0x4E_1026, 0x4E_1110, 0x4E_11C6] {
        nor.patch(va, &[0x9F, 0xA0]);
    }
    let mut e = Emulator::new(&[], 0);
    e.nor = Some(nor);
    e.sio = Some(Sio::default());
    e.map_sdram(0x8000_0000, 0x10_0000);
    e.r[15] = SP;
    // the divide steps aren't emulated
    e.set_handler(0x53_0B94, |c| {
        c.r[4] /= c.r[5];
        c.rp
    });
    e.set_handler(0x53_06C2, |c| {
        c.r[4] = (c.r[4] as i32 / c.r[5] as i32) as u32;
        c.rp
    });
    e.set_handler(0x53_24A8, |c| {
        let msg: String = (c.r[4]..).map(|a| c.r8(a) as char).take_while(|&b| b != '\0').collect();
        panic!("stock driver: {msg:?} {:#x}", c.r[5]);
    });
    for f in [0x4C_DF20, 0x4C_DFD8] {
        e.r[4] = 1;
        e.run(f, 10_000).unwrap();
    }
    Some(e)
}

fn stock_block(e: &mut Emulator, f: u32, n: u32) {
    e.sio.as_mut().unwrap().log.clear();
    (e.r[4], e.r[5]) = (BUF, n);
    e.run(f, 100_000).unwrap();
    assert_eq!(e.r[4], 0);
    assert!(e.sio.as_ref().unwrap().ready());
}

fn stock_irq(e: &mut Emulator, f: u32) {
    e.r[4] = 1;
    e.run(f, 100_000).unwrap();
}

/// register writes of rx, tx, reset
fn stock_logs(model: CameraModel, n: u32) -> Option<[Log; 3]> {
    let mut e = stock(model)?;
    let data: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
    let log = |e: &mut Emulator| std::mem::take(&mut e.sio.as_mut().unwrap().log);

    stock_block(&mut e, 0x4E_10EA, n);
    e.sio.as_mut().unwrap().clock(&data);
    stock_irq(&mut e, 0x4C_EC52);
    assert_eq!((0..n).map(|i| e.r8(BUF + i)).collect::<Vec<_>>(), data);
    let rx = log(&mut e);

    // the first byte goes out from the start routine, the interrupt fills up the rest
    stock_block(&mut e, 0x4E_1196, n);
    stock_irq(&mut e, 0x4C_EBB6);
    assert_eq!(e.sio.as_mut().unwrap().clock(&vec![0; n as usize]), data);
    stock_irq(&mut e, 0x4C_EBB6);
    let tx = log(&mut e);

    stock_block(&mut e, 0x4E_10EA, n);
    log(&mut e);
    e.run(0x4E_10CE, 10_000).unwrap();
    Some([rx, tx, log(&mut e)])
}

/// up to where the ready line goes up: from there on stock only tidies up what the next set-up resets anyway.
/// data bytes on their own
fn set_up(log: &[(u8, Vec<u8>)]) -> (Vec<u8>, Log) {
    let up = log.iter().position(|l| *l == (LOG_READY, vec![1])).unwrap();
    let data = log.iter().filter(|l| l.0 == 5).map(|l| l.1[0]).collect();
    (data, log[..=up].iter().filter(|l| l.0 != 5).cloned().collect())
}

#[test]
fn port_is_set_up_like_stock() {
    for model in CameraModel::ALL {
        let (Some([rx, tx, reset]), Some(img)) = (stock_logs(model, 64), image(model)) else { continue };
        let [rx128, ..] = stock_logs(model, 128).unwrap();
        let mut m = Rescue::new(Nor::new(img, 1), 100_000);
        assert_eq!(m.edge(), Some(()));
        // nothing comes: reset & again
        m.sio().log.clear();
        while m.sio().log.len() < 100 {
            m.step();
        }
        let log = std::mem::take(&mut m.sio().log);
        assert_eq!(log[..reset.len()], reset, "{model:?}");
        assert_eq!(set_up(&log[reset.len()..]).1, set_up(&rx).1);

        // 64 + 128 in, 64 out
        while !m.sio().ready() {
            m.step();
        }
        m.sio().log.clear();
        m.seen = m.sio().edges - 1;
        assert_eq!(m.xfer(&frame(0x6E, &[1; 180])).unwrap()[..2], [0xF0, 0x10]);
        let log = std::mem::take(&mut m.sio().log);
        let parts: Vec<&[_]> = log.split_inclusive(|l| *l == (LOG_READY, vec![0])).collect();
        assert_eq!(set_up(parts[1]).1, set_up(&rx128).1);
        let (sent, regs) = set_up(parts[2]);
        // stock opens the line w/ 1 byte in & tops up from the interrupt, here they're all in before that
        let (stock_sent, want) = set_up(&tx);
        assert_eq!((sent.len(), stock_sent.len()), (64, 64));
        assert_eq!(regs, want, "{model:?}");
    }
}

fn each_model(f: impl Fn(CameraModel, &'static [u8]) + Sync) {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            if let Some(img) = image(model) {
                let run = &f;
                s.spawn(move || run(model, img));
            }
        }
    });
}

/// the whole core & Bank A gone, itself too: everything comes back
#[test]
fn rescue_needs_nothing_in_the_chip() {
    each_model(|model, img| {
        let mut nor = Nor::new(img, 3);
        nor.patch(RESET, &[0, 8]);
        let vectors = sector(nor.data(), 0x0F).to_vec();
        let mut m = Rescue::new(nor, 100_000);
        let mut want = img.to_vec();
        want[(0xF_0000 - NOR_VA) as usize..][..SECTOR].copy_from_slice(&vectors);
        let writable: Vec<u8> = (0x04..=0x0E).chain(0x48..=0x7F).filter(|&s| s != 8 && s != 9).collect();
        for s in &writable {
            m.e.nor.as_mut().unwrap().patch(u32::from(*s) << 16, &vec![0xA5; SECTOR]);
        }
        m.e.nor.as_mut().unwrap().patch(RESCUE, &[0; LEN as usize]);
        want[(RESCUE - NOR_VA) as usize..][..LEN as usize].fill(0);
        // each kind of sector, all of them would take a while
        let mut left = Vec::new();
        for &s in &writable {
            if [0x04, 0x05, 0x07, 0x0A, 0x0E, 0x48, 0x49, 0x5C, 0x5D, 0x7F].contains(&s) {
                let d = sector(img, s);
                assert_eq!(m.write(s, d), (OK, crc32fast::hash(d)), "{model:?} {s:#x}");
            } else {
                left.push(s);
            }
        }
        for s in left {
            want[((u32::from(s) << 16) - NOR_VA) as usize..][..SECTOR].fill(0xA5);
        }
        // began once, & isn't through
        want[(LOG - NOR_VA) as usize..][..2].fill(0);
        assert!(m.nor().data() == want);
    });
}

#[test]
fn rescue_keeps_out_of_the_core_until_its_armed() {
    each_model(|_, img| {
        let mut m = Rescue::new(Nor::new(img, 4), 100_000);
        let d = rnd(&mut StdRng::seed_from_u64(4));
        let crc = crc32fast::hash(&d);
        m.upload(&d);
        for s in (0..=0xFF).filter(|s| !(0x5D..=0x7F).contains(s)) {
            assert_eq!(m.job(3, s, crc).0, REFUSED, "{s:#x}");
        }
        assert_eq!(m.job(3, 0x5D, crc ^ 1).0, BAD_CRC);
        assert_eq!(m.nor().ops, []);
        assert_eq!(m.job(3, 0x5D, crc), (OK, crc));
        for s in [0x04, 0x0F, 0x47, 0x7F] {
            assert_eq!(m.job(2, s, 0), (OK, crc32fast::hash(sector(img, s))));
        }
        assert_eq!(m.job(2, 3, 0).0, REFUSED);
        assert_eq!(m.job(2, 0x80, 0).0, REFUSED);

        // armed: still never itself, the vectors, the calibration
        m.e.nor.as_mut().unwrap().patch(RESET, &[0, 8]);
        let n = m.nor().ops.len();
        for s in (0..4).chain([8, 9]).chain(0x0F..=0x47).chain(0x80..=0xFF) {
            assert_eq!(m.job(3, s, crc).0, REFUSED, "{s:#x}");
        }
        assert_eq!(m.nor().ops.len(), n);
    });
}

/// lost, cut & damaged blocks: the M6M's 6 tries are enough & nothing runs twice
#[test]
fn rescue_survives_a_bad_link() {
    each_model(|model, img| {
        // the CPU clock isn't known that well
        let speed = match model {
            CameraModel::Dp1m => 40_000,
            CameraModel::Dp2m => 150_000,
            CameraModel::Dp3m => 400_000,
        };
        let mut rng = StdRng::seed_from_u64(model as u64 + 7);
        let mut m = Rescue::new(Nor::new(img, 5), speed);
        let mut want = img.to_vec();
        for sec in [0x5E, 0x66] {
            let d = rnd(&mut rng);
            for (k, c) in d.chunks(240).enumerate() {
                for _ in 0..rng.random_range(0..3) {
                    let len = *[0, 1, rng.random_range(1..64), 63, 0x80].get(rng.random_range(0..5)).unwrap();
                    m.glitches.push(Glitch { block: rng.random_range(0..4), len, flip: rng.random() });
                }
                let k = (k as u16).to_be_bytes();
                let f = frame(0x6E, &[&[1, 0, k[0], k[1], 0, 0][..], c].concat());
                let mut r = m.xfer(&f).unwrap();
                while r[0] == 0xF8 {
                    // got there damaged: that's a reply as well, usb/m5svc.c gives up on it
                    r = m.xfer(&f).unwrap();
                }
                assert_eq!(r[0], 0xF0);
                m.glitches.clear();
                if rng.random_ratio(1, 20) {
                    m.sleep(rng.random_range(0..40));
                }
            }
            let crc = crc32fast::hash(&d);
            assert_eq!(m.job(3, sec, crc), (OK, crc));
            want[((u32::from(sec) << 16) - NOR_VA) as usize..][..SECTOR].copy_from_slice(&d);
            // the reply got lost, so the same frame again: ignored
            let n = m.nor().ops.len();
            let f = frame(0x6E, &[&[3, m.seq, sec, 0][..], &crc.to_be_bytes()].concat());
            assert_eq!(m.xfer(&f).unwrap()[0], 0xF0);
            assert_eq!(m.status().0, [OK, m.seq, sec]);
            assert_eq!(m.nor().ops.len(), n);
        }
        assert!(m.nor().data() == want);
        assert!(m.tries > 600);
    });
}

#[test]
fn rescue_answers_everything() {
    let Some(img) = image(CameraModel::Dp2m) else { return };
    let mut rng = StdRng::seed_from_u64(6);
    let mut m = Rescue::new(Nor::new(img, 6), 100_000);
    // stock commands: "unknown", so the M6M doesn't hang
    for cmd in (0..=0xFF).filter(|&c| c != 0x6E) {
        let n = rng.random_range(0..=246);
        let p: Vec<u8> = std::iter::repeat_with(|| rng.random()).take(n).collect();
        let f = if cmd < 0x80 { frame(cmd, &p) } else { frame(cmd, &[]) };
        let r = m.xfer(&f).unwrap();
        assert_eq!(r[..3], [0xF8, 1, cmd]);
        assert_eq!(r[..4].iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    }
    assert_eq!(m.status().0, [OK, 0x33, 0], "ran one of them");
    // short & odd ones of its own
    for p in [&[][..], &[1], &[1, 0], &[1, 0, 1, 17, 0, 0], &[2, 5], &[3, 5, 0x60], &[1, 0, 0xFF, 0xFF, 0, 0, 1], &[1, 0, 1, 17, 0, 0, 1, 2]] {
        assert_eq!(m.xfer(&frame(0x6E, p)).unwrap()[0], 0xF0, "{p:x?}");
    }
    assert_eq!(m.status().0, [REFUSED, 5, 0x60]);
    m.seq = 5;
    // buffer's last 16 B: 273 * 240 = 0xFFF0
    m.upload(&vec![7; SECTOR]);
    m.cmd(&[&[1, 0, 1, 17, 0, 0][..], &[9; 17]].concat());
    assert_eq!(m.job(3, 0x60, crc32fast::hash(&vec![7; SECTOR])).0, OK);
    // the reply didn't get through: the M6M sends it again, so it doesn't run yet
    let f = frame(0x6E, &[2, m.seq + 1, 0x60]);
    m.glitches.push(Glitch { block: 1, len: 0, flip: 0 });
    assert_eq!(m.once(&f), None);
    m.sleep(40);
    assert_eq!(m.status().0, [OK, m.seq, 0x60]);
    // the M6M waits while the busy line is up
    m.xfer(&f).unwrap();
    assert!((0..100).any(|_| m.busy()));
    m.seq += 1;
    assert_eq!(m.status().0, [OK, m.seq, 0x60]);
    // asked to start again: it's running
    assert_eq!(m.job(4, 0, 0x5253_4355).0, OK);
    assert!(!m.e.irq_enabled);

    // chip errors, w/o the 10 s it gives each
    let code: Vec<u8> = (0..LEN).map(|i| m.e.r8(SRAM + i)).collect();
    let at = code.windows(4).position(|w| w == [4, 0, 0, 0]).unwrap();
    m.e.w32(SRAM + at as u32, 0x1000);
    m.e.nor.as_mut().unwrap().bad.insert(0x61_1234 & !1, 1000);
    let d = rnd(&mut rng);
    assert!(matches!(m.write(0x61, &d).0, PROGRAM | 4 | 6));
    assert!(m.nor().ops.iter().filter(|o| matches!(o, NorOp::Erase(_))).count() >= 2);
    m.e.nor.as_mut().unwrap().bad.clear();
    assert_eq!(m.write(0x61, &d), (OK, crc32fast::hash(&d)));
}
