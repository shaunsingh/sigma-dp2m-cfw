//! M5 start-up check (m5 boot.fr80) & the core write log: power goes at any moment while somebody writes to the core,
//! then from the reset vector: stock's start only w/ a whole core, else the rescue program, & that one gets it back

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dp2m_emu::fr80::Emulator;
use dp2m_emu::fr80::emu::RETURN;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp, sector};
use dp2m_emu::fr80::sio::Sio;
use dp2m_emu::image::CameraModel;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common;
use super::flasher::{self, Images, at, images, log, put, sectors, update};
use super::m5rescue::{self, Rescue, frame};

pub(crate) const RESET: u32 = 0x000F_FFFC;
const STOCK_START: u32 = 0x0048_2B88;
const STOCK_INIT_END: u32 = 0x0048_2FEA;
const BOOT_TAIL: u32 = 0x0008_3062;
const BUF: u32 = 0x8018_0000;
const LOG: u32 = 0x0009_0000;
const SECTOR: u32 = 0x1_0000;

const OK: u8 = 1;
const REFUSED: u8 = 2;
const BAD_CRC: u8 = 3;
const UNSURE: u8 = 6;

/// what the log guards. not the start-up check & the log itself, nor the vectors
fn core() -> impl Iterator<Item = u8> {
    (0x04..=0x0E).chain(0x48..=0x5C).filter(|s| ![8, 9].contains(s))
}

fn sec(img: &[u8], s: u8) -> &[u8] {
    at(img, (u32::from(s) << 16, SECTOR))
}

pub(crate) fn same_core(nor: &Nor, img: &[u8]) -> bool {
    core().all(|s| sec(nor.data(), s) == sec(img, s) && nor.weak_in(u32::from(s) << 16, SECTOR) == 0)
}

pub(crate) fn armed(img: &[u8]) -> Vec<u8> {
    let mut img = img.to_vec();
    put(&mut img, RESET, &[0, 8]);
    img
}

/// digest the PC sends w/ command 5
pub(crate) fn digest(img: &[u8]) -> u32 {
    core().fold(0, |a, s| a.wrapping_mul(33).wrapping_add(crc32fast::hash(sec(img, s))))
}

#[expect(clippy::large_enum_variant, reason = "never more than a few")]
pub(crate) enum Start {
    /// stock's start code
    Core(Nor),
    Rescue(Box<Rescue>),
}

/// power on: nothing is known about RAM & registers, the CPU goes where the reset vector says
pub(crate) fn power_on(mut nor: Nor, seed: u64) -> Start {
    nor.power_on();
    let mut rng = StdRng::seed_from_u64(seed);
    let mut e = Emulator::new(&[], 0);
    e.nor = Some(nor);
    e.sio = Some(Sio::default());
    e.map_sdram(0x8000_0000, 0x20_0000);
    e.sdram[0].data.fill(rng.random());
    e.work_sram.fill(rng.random());
    e.r.fill_with(|| rng.random());
    // SDRAM controller, ready for its set-up. on a DP1M only after a reset: once it's set up this never comes back & the
    // start hangs, stock's too. so it's no use to start over from a running M5 w/o 0x50000000. chip select 0 isn't in
    // here either, what a reset leaves in there is unknown
    e.w16(0x4007_000A, 0x2000);
    let stock = Rc::new(Cell::new(false));
    let s = Rc::clone(&stock);
    e.set_handler(STOCK_START, move |_| {
        s.set(true);
        RETURN
    });
    let start = e.r32(RESET);
    let r = e.run(start, 50_000);
    if stock.get() {
        assert!(r.as_ref().is_ok_and(|&n| n < 2000), "{r:?}");
        return Start::Core(e.nor.take().unwrap());
    }
    let err = r.unwrap_err();
    assert!(Emulator::at_step_limit(&err), "{err}");
    assert!(m5rescue::runs(&e), "{:#x}", e.pc);
    Start::Rescue(Box::new(Rescue::on(e, 100_000)))
}

/// one command of the rescue program, `None`: power cut. [`UNSURE`]: the sector instead
fn job(m: &mut Rescue, seq: u8, what: u8, s: u8, crc: u32) -> Option<u8> {
    let c = crc.to_be_bytes();
    let r = m.xfer(&frame(0x6E, &[what, seq, s, 0, c[0], c[1], c[2], c[3]]));
    if m.cut {
        return None;
    }
    assert_eq!(r.unwrap()[0], 0xF0);
    m.sleep(1);
    while m.busy() && !m.cut {
        m.sleep(5);
    }
    if m.cut {
        return None;
    }
    let r = m.xfer(&frame(0x6E, &[0])).unwrap();
    assert_eq!((r[0], r[4], r[5]), (0xF1, seq, s));
    if r[3] == UNSURE {
        return Some(r[7]);
    }
    Some(r[3])
}

/// a whole sector. None: power cut
fn write(m: &mut Rescue, seq: u8, img: &[u8], s: u8) -> Option<()> {
    let d = sec(img, s);
    for (a, w) in (BUF..).step_by(4).zip(d.as_chunks::<4>().0) {
        m.e.w32(a, u32::from_be_bytes(*w));
    }
    assert_eq!(job(m, seq, 3, s, crc32fast::hash(d))?, OK, "{s:#x}");
    Some(())
}

/// what `cam m5 flash --rescue` does: the sectors that differ, then the end of the log entry. None: power cut
fn repair(m: &mut Rescue, img: &[u8]) -> Option<()> {
    let mut seq = 0x10;
    for _ in 0..4 {
        for s in (0x5D..=0x7F).chain(core()) {
            // as the CRC command sees it
            let is: Vec<u8> = ((u32::from(s) << 16)..).step_by(4).take(SECTOR as usize / 4).flat_map(|a| m.e.r32(a).to_be_bytes()).collect();
            if is != sec(img, s) {
                seq += 1;
                write(m, seq, img, s)?;
            }
        }
        seq += 2;
        match job(m, seq, 5, 0, digest(img))? {
            OK => return Some(()),
            // one that reads right now & then
            BAD_CRC => {}
            s => write(m, seq + 1, img, s)?,
        }
    }
    panic!("doesn't end");
}

/// entry, {begin, end} from there on, rescue program?
type LogCase = (usize, &'static [(u16, u16)], bool);

/// several times, half written cells read as anything. returns how many starts ended in the rescue program
pub(crate) fn starts(nor: &Nor, ok: &[&[u8]], rng: &mut StdRng, what: &str) -> usize {
    let mut n = 0;
    for _ in 0..3 {
        match power_on(nor.clone(), rng.random()) {
            Start::Core(nor) => assert!(ok.iter().any(|i| same_core(&nor, i)), "{what}: starts w/ a broken core, log {:x?}", tail(&nor)),
            Start::Rescue(_) => n += 1,
        }
    }
    n
}

fn tail(nor: &Nor) -> Vec<(usize, (u16, u16))> {
    log(nor).into_iter().enumerate().filter(|e| e.1 != (0xFFFF, 0xFFFF)).collect::<Vec<_>>().into_iter().rev().take(4).collect()
}

/// from whatever is there to a camera that starts w/ `img` & takes the next update
fn recover(mut nor: Nor, img: &[u8], rng: &mut StdRng, what: &str) {
    let mut rescued = false;
    for round in 0..8 {
        nor.cut_at = (round < 3 && rng.random_ratio(1, 2)).then(|| if rng.random() { rng.random_range(0..4) } else { rng.random_range(0..200_000) });
        nor = match power_on(nor, rng.random()) {
            // a start that has made it can't be taken back by cells that only just read right
            Start::Core(mut nor) if same_core(&nor, img) => {
                nor.cut_at = None;
                let (nor, done) = update(nor, img);
                assert!(done && same_core(&nor, img), "{what}");
                return;
            }
            Start::Core(nor) => {
                let before = nor.data().to_vec();
                let (nor, _) = update(nor, img);
                starts(&nor, &[&before, img], rng, what);
                nor
            }
            Start::Rescue(mut m) => {
                rescued = true;
                let _ = repair(&mut m, img);
                m.e.nor.take().unwrap()
            }
        };
    }
    panic!("{what}: no way back (rescued: {rescued}), log {:x?}", tail(&nor));
}

fn each(f: &(impl Fn(CameraModel, &Images) + Sync)) {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            s.spawn(move || images(model).map(|i| f(model, &i)));
        }
    });
}

/// `points` side by side
pub(crate) fn cuts(points: &[(usize, u64)], f: &(impl Fn(usize, u64) + Sync)) {
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(8);
    std::thread::scope(|s| {
        for t in 0..threads {
            s.spawn(move || points.iter().skip(t).step_by(threads).for_each(|&(p, seed)| f(p, seed)));
        }
    });
}

pub(crate) fn n_cuts(default: usize) -> usize {
    std::env::var("DP2M_NOR_CUTS").map_or(default, |s| s.parse().expect("DP2M_NOR_CUTS"))
}

#[test]
fn boot_reads_the_log() {
    each(&|model, i| {
        const N: u16 = 0xFFFF;
        let img = armed(&i.built);
        let cases: &[LogCase] = &[
            (0, &[], false),
            (0, &[(0, 0)], false),
            (0, &[(0, N)], true),
            (0, &[(0, 0), (0, N)], true),
            (0, &[(0, N), (0, 0)], false),
            (0, &[(0, N), (0, N), (0, 0)], false),
            (0, &[(0, 1)], true),
            (0, &[(0x8000, N)], false),
            (0, &[(0, N), (1, N)], true),
            (0, &[(0, 0), (0x10, N), (0, N)], true),
            (255, &[(0, N)], true),
            (255, &[(0, 0)], false),
            (254, &[(0, N), (0xFFFE, N)], true),
        ];
        for &(from, entries, want) in cases {
            let mut nor = Nor::new(&img, 1);
            assert_eq!(at(nor.data(), (LOG, SECTOR)), vec![0xFF; SECTOR as usize]);
            for (k, e) in entries.iter().enumerate() {
                let va = LOG + (from + k) as u32 * 4;
                nor.patch(va, &e.0.to_be_bytes());
                nor.patch(va + 2, &e.1.to_be_bytes());
            }
            let got = matches!(power_on(nor, 7), Start::Rescue(_));
            assert_eq!(got, want, "{model:?} {from} {entries:x?}");
        }
        // blank sectors were 0 before there was a log
        let mut nor = Nor::new(&img, 1);
        nor.patch(LOG, &vec![0; SECTOR as usize]);
        assert!(matches!(power_on(nor, 7), Start::Core(_)));
        // not armed: nobody asks
        let mut nor = Nor::new(&i.built, 1);
        nor.patch(LOG, &[0, 0]);
        assert!(matches!(power_on(nor, 7), Start::Core(_)));
    });
}

/// all it needs is its own sector, the log & the vector
#[test]
fn boot_starts_the_rescue_program_w_nothing_else_left() {
    each(&|model, i| {
        let img = armed(&i.built);
        let mut nor = Nor::new(&vec![0xA5; NOR_LEN], 3);
        for va in [0x8_0000, 0xF_0000] {
            nor.patch(va, at(&img, (va, SECTOR)));
        }
        nor.patch(LOG, &vec![0xFF; SECTOR as usize]);
        nor.patch(LOG, &[0, 0]);
        let Start::Rescue(mut m) = power_on(nor, 5) else { panic!("{model:?}") };
        assert_eq!(m.xfer(&frame(0x86, &[])).unwrap()[..3], [0xF8, 1, 0x86], "M6M asks for the version when it starts");
        // all the sectors at once, writing them 1 by 1 is m5rescue's
        for s in core().skip(3).chain(0x5E..=0x7F) {
            m.e.nor.as_mut().unwrap().patch(u32::from(s) << 16, sec(&img, s));
        }
        assert_eq!(job(&mut m, 1, 5, 0, digest(&img)), Some(BAD_CRC), "not all there yet");
        repair(&mut m, &img).unwrap();
        let nor = m.e.nor.take().unwrap();
        let Start::Core(nor) = power_on(nor, 6) else { panic!("{model:?}: log {:x?}", tail(m.nor())) };
        assert!(same_core(&nor, &img));
        assert!((0x5D..=0x7F).all(|s| sec(nor.data(), s) == sec(&img, s)));
    });
}

/// same register writes as stock's own start
#[test]
fn boot_sets_the_hardware_up_like_stock() {
    each(&|model, i| {
        let img = armed(&i.built);
        let regs = |va: u32, end: u32| {
            let mut e = Emulator::new(&[], 0);
            e.nor = Some(Nor::new(&img, 1));
            e.sio = Some(Sio::default());
            e.w16(0x4007_000A, 0x2000);
            e.set_handler(end, |_| RETURN);
            e.run(va, 50_000).unwrap();
            let io = (0..0x1000).chain(0x5000_0000..0x5000_0010).chain(0x4000_0000..0x4000_1000).chain(0x4007_0000..0x4007_0070);
            io.map(|a| e.r8(a)).collect::<Vec<_>>()
        };
        let boot = regs(0x8_2C00, BOOT_TAIL);
        assert!(boot == regs(STOCK_START, STOCK_INIT_END), "{model:?}");
        assert!(boot.iter().any(|&b| b != 0));
    });
}

/// an SD update of an armed M5 gets cut
#[test]
fn update_cut_anywhere_starts_or_gets_rescued() {
    let n = n_cuts(24);
    for (k, model) in CameraModel::ALL.into_iter().enumerate() {
        let Some(i) = images(model) else { continue };
        let old = armed(&i.built);
        let (nor, done) = update(Nor::new(&old, 3), &i.next);
        assert!(done);
        let Start::Core(nor) = power_on(nor, 1) else { panic!("{model:?}") };
        assert!(same_core(&nor, &i.next));
        let ops = nor_ops(&Nor::new(&old, 3), &i.next);
        let mut rng = common::seeded_rng(0xB007_0000 + k as u64);
        // the marks, what's right next to them, & anywhere from the core's first erase on
        let marks: Vec<usize> = (0..ops.len()).filter(|&i| matches!(ops[i], NorOp::Program(va, _) if va >> 16 == LOG >> 16)).collect();
        assert_eq!(marks.len(), 2);
        let near = [marks[0], marks[0] + 1, marks[0] + 2, marks[1] - 1, marks[1]];
        let points: Vec<_> = (0..n).map(|j| {
            let p = if j % 3 == 2 { rng.random_range(marks[0]..ops.len()) } else { near[j % near.len()] };
            (p, rng.random())
        }).collect();
        let rescued = {
            let hits = AtomicUsize::new(0);
            cuts(&points, &|p, seed| {
                let mut rng = StdRng::seed_from_u64(seed);
                let what = format!("{model:?} cut @ op {p}/{}, seed {seed}", ops.len());
                let mut nor = Nor::new(&old, rng.random());
                nor.replay_cut(&ops[..=p]);
                nor.cut_at = None;
                let n = starts(&nor, &[&old, &i.next], &mut rng, &what);
                if p > marks[0] && p < marks[1] {
                    assert_eq!(n, 3, "{what}: core isn't whole, always the rescue program");
                }
                hits.fetch_add(usize::from(n > 0), Ordering::Relaxed);
                recover(nor, if rng.random() { &i.next } else { &old }, &mut rng, &what);
            });
            hits.into_inner()
        };
        println!("{model:?}: {} cuts, {rescued} into the rescue program", points.len());
        assert!(rescued > 0 && rescued <= points.len());
    }
}

fn nor_ops(nor: &Nor, img: &[u8]) -> Vec<NorOp> {
    update(nor.clone(), img).0.ops
}

/// the rescue program's own writes get cut
#[test]
fn rescue_cut_anywhere_starts_or_gets_rescued() {
    let n = n_cuts(24);
    let i = images(CameraModel::Dp2m).unwrap();
    let old = armed(&i.built);
    // 1 sector each: a core one & a few that the last run left half done
    let broken = || {
        let mut nor = Nor::new(&old, 5);
        nor.patch(LOG, &[0, 0, 0, 0, 0, 0]);
        nor.patch(0x4B_0000, &vec![0xFF; SECTOR as usize]);
        nor.patch(0x5D_0000, &[0; 256]);
        nor
    };
    let Start::Rescue(mut m) = power_on(broken(), 1) else { panic!() };
    let mut img = old.clone();
    put(&mut img, 0x4B_0000, sec(&old, 0x4C));
    repair(&mut m, &img).unwrap();
    let ops = m.nor().ops.clone();
    let marks: Vec<usize> = (0..ops.len()).filter(|&i| matches!(ops[i], NorOp::Program(va, _) if va >> 16 == LOG >> 16)).collect();
    assert_eq!(marks.iter().map(|&i| ops[i]).collect::<Vec<_>>(), [NorOp::Program(LOG + 8, 0), NorOp::Program(LOG + 10, 0)], "an entry of its own");
    let mut rng = common::seeded_rng(0xB007_1000);
    let points: Vec<_> = (0..n).map(|j| {
        (match j % 4 { 0 => marks[0], 1 => marks[1], 2 => marks[0] + 1, _ => rng.random_range(0..ops.len()) }, rng.random())
    }).collect();
    cuts(&points, &|p, seed| {
        let mut rng = StdRng::seed_from_u64(seed);
        let what = format!("cut @ op {p}/{}, seed {seed}", ops.len());
        let mut nor = broken();
        nor.replay_cut(&ops[..=p]);
        nor.cut_at = None;
        let n = starts(&nor, &[&img], &mut rng, &what);
        assert!(n == 3 || p == marks[1], "{what}");
        recover(nor, &img, &mut rng, &what);
    });
}

/// the log starts over when half of it is used, & a cut in that erase doesn't matter: the core is whole
#[test]
fn log_starts_over() {
    let i = images(CameraModel::Dp2m).unwrap();
    let old = armed(&i.built);
    let used = |n: usize| {
        let mut nor = Nor::new(&old, 9);
        nor.patch(LOG, &vec![0; n * 4]);
        nor
    };
    for (n, entry, erased) in [(1, 1, false), (127, 127, false), (128, 0, true), (256, 0, true)] {
        let ops = nor_ops(&used(n), &i.next);
        let first = ops.iter().position(|o| *o == NorOp::Program(LOG + entry * 4, 0)).expect("begin");
        assert_eq!(first > 0 && ops[first - 1] == NorOp::Erase(LOG), erased, "{n}");
        assert_eq!(*ops.last().unwrap(), NorOp::Program(LOG + entry * 4 + 2, 0));
        if erased {
            let mut rng = common::seeded_rng(0xB007_2000 + n as u64);
            let points: Vec<_> = (0..n_cuts(24)).map(|j| (first - 1 + j % 3, rng.random())).collect();
            cuts(&points, &|p, seed| {
                let mut rng = StdRng::seed_from_u64(seed);
                let mut nor = used(n);
                nor.replay_cut(&ops[..=p]);
                nor.cut_at = None;
                let what = format!("{n} used, cut @ {}, seed {seed}", p + 1 - first);
                starts(&nor, &[&old], &mut rng, &what);
                recover(nor, &i.next, &mut rng, &what);
            });
        }
    }
    // the rescue program: goes on past the middle, starts over once the core is whole
    let d = sec(&old, 0x4B);
    for (n, entry) in [(3, Some(3)), (200, Some(200)), (256, Some(0))] {
        let mut m = Rescue::new(used(n), 100_000);
        for (a, w) in (BUF..).step_by(4).zip(d.as_chunks::<4>().0) {
            m.e.w32(a, u32::from_be_bytes(*w));
        }
        for seq in 1..3 {
            assert_eq!(job(&mut m, seq, 3, 0x4B, crc32fast::hash(d)), Some(OK), "{n}");
        }
        let begun: Vec<usize> = log(m.nor()).iter().enumerate().filter(|(k, e)| e.0 == 0 && (*k >= n || n == 256)).map(|e| e.0).collect();
        assert_eq!(begun, Vec::from_iter(entry), "{n}: one for both");
        assert!(!flasher::ended(m.nor()));
        assert_eq!(job(&mut m, 9, 5, 0, digest(&old)), Some(OK));
        assert!(flasher::ended(m.nor()));
        assert_eq!(log(m.nor()).iter().all(|e| *e == (0xFFFF, 0xFFFF)), n == 200, "{n}");
    }
    // full & still open: that entry will do. erasing it now would forget that the core isn't whole
    let mut nor = used(256);
    nor.patch(LOG + 255 * 4 + 2, &[0xFF, 0xFF]);
    nor.patch(0x4B_0000, &[0xFF; 16]);
    let Start::Rescue(mut m) = power_on(nor, 3) else { panic!() };
    repair(&mut m, &old).unwrap();
    let ops = &m.nor().ops;
    let core = ops.iter().rposition(|o| matches!(*o, NorOp::Program(va, _) if va >> 16 == 0x4B)).expect("core write");
    assert!(ops.iter().position(|o| *o == NorOp::Erase(LOG)).is_none_or(|e| e > core), "log gone w/ the core half done");
    assert!(matches!(power_on(m.e.nor.take().unwrap(), 4), Start::Core(_)));
}

/// power went while the end was being written: may read as anything from now on. the next write in there needs an entry of
/// its own, or a cut in that one looks like an end now & then
#[test]
fn half_an_end_isnt_used_again() {
    let i = images(CameraModel::Dp2m).unwrap();
    let old = armed(&i.built);
    let mut half = Nor::new(&old, 21);
    half.patch(LOG, &[0, 0]);
    half.weaken(LOG + 2, 0xFFFF);
    let mut rng = common::seeded_rng(0xB007_5000);
    let core_erased = |ops: &[NorOp]| ops.iter().position(|o| matches!(*o, NorOp::Erase(va) if va < 0x5D_0000 && va != LOG)).expect("core write");
    let mut check = |ops: &[NorOp], who: &str| {
        let e = core_erased(ops);
        assert!(ops[..e].contains(&NorOp::Program(LOG + 4, 0)), "{who}");
        for _ in 0..8 {
            let mut nor = half.clone();
            nor.replay_cut(&ops[..=e]);
            nor.cut_at = None;
            assert_eq!(starts(&nor, &[], &mut rng, who), 3, "{who}");
        }
    };
    check(&nor_ops(&half, &i.next), "flasher");
    let mut m = Rescue::new(half.clone(), 100_000);
    write(&mut m, 1, &i.next, 0x48).unwrap();
    check(&m.nor().ops, "rescue program");
}

/// a cut right at the end of a sector, & the PC happened to read the right value: no end until it always reads that
#[test]
fn undecided_last_halfword_is_no_end() {
    const LAST: u32 = 0x4B_FFFE;
    let mut img = armed(&images(CameraModel::Dp2m).unwrap().built);
    put(&mut img, LAST, &[0x7F, 0xFE]);
    let mut rng = common::seeded_rng(0xB007_6000);
    let points: Vec<_> = (0..64).map(|p| (p, rng.random())).collect();
    let refused = AtomicUsize::new(0);
    cuts(&points, &|_, seed| {
        let mut nor = Nor::new(&img, seed);
        nor.patch(LOG, &[0, 0]);
        nor.weaken(LAST, 1);
        let Start::Rescue(mut m) = power_on(nor, seed) else { panic!() };
        if job(&mut m, 1, 5, 0, digest(&img)) != Some(OK) {
            refused.fetch_add(1, Ordering::Relaxed);
            write(&mut m, 2, &img, 0x4B).unwrap();
            assert_eq!(job(&mut m, 3, 5, 0, digest(&img)), Some(OK));
        }
        assert_eq!(m.nor().weak_in(LAST, 2), 0, "seed {seed}");
        assert!(matches!(power_on(m.e.nor.take().unwrap(), seed), Start::Core(nor) if same_core(&nor, &img)));
    });
    assert!(refused.into_inner() > 0);
}

#[test]
fn arming() {
    each(&|model, i| {
        let own = crc32fast::hash(sec(&i.built, 8));
        let vector = |m: &Rescue| at(m.nor().data(), (RESET, 4)).to_vec();
        // wants its own sector the way the PC knows it, an ended log & a vector it knows
        let mut m = Rescue::new(Nor::new(&i.built, 1), 100_000);
        assert_eq!(job(&mut m, 1, 6, 0, own ^ 1), Some(BAD_CRC));
        assert_eq!(job(&mut m, 2, 7, 0, own), Some(REFUSED));
        assert_eq!(job(&mut m, 3, 5, 0, digest(&i.built) ^ 1), Some(BAD_CRC));
        assert!(m.nor().ops.iter().all(|o| matches!(*o, NorOp::Program(va, _) if core().any(|s| va >> 16 == s.into()))), "the last halfwords again");
        assert_eq!(vector(&m), [0, 0x48, 0x2B, 0x88]);
        let mut nor = Nor::new(&i.built, 1);
        nor.patch(LOG, &[0, 0]);
        let mut m = Rescue::new(nor, 100_000);
        assert_eq!(job(&mut m, 1, 6, 0, own), Some(REFUSED), "open log");
        assert_eq!(job(&mut m, 2, 5, 0, digest(&i.built)), Some(OK), "the core's fine");
        assert_eq!(job(&mut m, 3, 6, 0, own), Some(OK));
        assert_eq!(vector(&m), [0, 8, 0x2B, 0x88]);
        assert_eq!(job(&mut m, 4, 6, 0, own), Some(OK), "twice");
        assert!(matches!(power_on(m.e.nor.take().unwrap(), 1), Start::Core(_)));
        let mut nor = Nor::new(&i.built, 1);
        nor.patch(RESET + 2, &[0x2B, 0x80]);
        assert_eq!(job(&mut Rescue::new(nor, 100_000), 1, 6, 0, own), Some(REFUSED));
        assert_eq!(job(&mut Rescue::new(Nor::new(&i.built, 1), 100_000), 1, 6, 0x68, crc32fast::hash(sec(&i.built, 0x68))), Some(REFUSED), "not back");

        // cut: the old vector or the new one, both start
        let mut rng = common::seeded_rng(0xB007_3000 + model as u64);
        let mut seen = [0; 2];
        for _ in 0..40 {
            let mut m = Rescue::new(Nor::new(&i.built, rng.random()), 100_000);
            m.e.nor.as_mut().unwrap().cut_at = Some(1);
            assert_eq!(job(&mut m, 1, 6, 0, own), None);
            let mut nor = m.e.nor.take().unwrap();
            nor.cut_at = None;
            assert_eq!(nor.ops, [NorOp::Program(RESET + 2, 0x2B88), NorOp::Program(RESET, 8)]);
            nor.power_on();
            assert_eq!(starts(&nor, &[&i.built], &mut rng, "arming"), 0);
            seen[usize::from(at(nor.data(), (RESET, 2))[1] == 8)] += 1;
            // again, for good
            let mut m = Rescue::new(nor, 100_000);
            assert_eq!(job(&mut m, 1, 6, 0, own), Some(OK));
            assert_eq!((vector(&m), m.nor().weak_in(RESET, 4)), (vec![0, 8, 0x2B, 0x88], 0));
        }
        assert!(seen[0] > 2 && seen[1] > 2, "{seen:?}");
    });
}

/// 1st install: 0x78 -> 0x68 -> 0x48, a bit at a time. the core only in the middle, never the way in itself
#[test]
fn ways_in() {
    each(&|_, i| {
        let mut img = i.built.clone();
        for s in [0x68_0000, 0x78_0000] {
            put(&mut img, s + 0x2B88, &[0x9B, 0x8C, 0x2B, 0x88, 0x97, 0x0C]);
        }
        put(&mut img, RESET, &[0, 0x78]);
        put(&mut img, LOG, &[0, 0]);
        let key = |s: u8| crc32fast::hash(sec(&img, s));
        let Start::Rescue(mut m) = power_on(Nor::new(&img, 1), 1) else { panic!() };
        let mut seq = 0;
        let mut go = |m: &mut Rescue, what, s, crc| {
            seq += 1;
            job(m, seq, what, s, crc).unwrap()
        };
        let put_sec = |m: &mut Rescue, s: u8| {
            for (a, w) in (BUF..).step_by(4).zip(sec(&img, s).as_chunks::<4>().0) {
                m.e.w32(a, u32::from_be_bytes(*w));
            }
            (3, s, key(s))
        };
        let vector = |m: &Rescue| at(m.nor().data(), (RESET, 4)).to_vec();
        for (s, want) in [(0x78, REFUSED), (0x4B, REFUSED), (0x68, OK)] {
            let (what, s, crc) = put_sec(&mut m, s);
            assert_eq!(go(&mut m, what, s, crc), want, "0x78: {s:#x}");
        }
        for (s, crc, want) in [(0x48, key(0x48), REFUSED), (0, key(8), REFUSED), (0x78, key(0x78), REFUSED), (0x68, key(0x68) ^ 1, BAD_CRC)] {
            assert_eq!(go(&mut m, 6, s, crc), want, "0x78 -> {s:#x}");
        }
        assert_eq!(vector(&m), [0, 0x78, 0x2B, 0x88]);
        assert_eq!((go(&mut m, 6, 0x68, key(0x68)), go(&mut m, 6, 0x68, key(0x68))), (OK, OK));
        assert_eq!(vector(&m), [0, 0x68, 0x2B, 0x88]);
        for (s, want) in [(0x68, REFUSED), (0x78, OK), (0x4B, OK)] {
            let (what, s, crc) = put_sec(&mut m, s);
            assert_eq!(go(&mut m, what, s, crc), want, "0x68: {s:#x}");
        }
        assert_eq!(go(&mut m, 6, 0x48, key(0x48)), REFUSED, "open log");
        assert_eq!(go(&mut m, 5, 0, digest(&img)), OK);
        assert_eq!(go(&mut m, 6, 0, key(8)), REFUSED, "2 bits");
        assert_eq!((go(&mut m, 6, 0x48, key(0x48)), go(&mut m, 6, 0x48, key(0x48))), (OK, OK));
        assert_eq!(vector(&m), [0, 0x48, 0x2B, 0x88]);
        for (s, want) in [(0x68, OK), (0x78, OK), (0x4B, REFUSED)] {
            let (what, s, crc) = put_sec(&mut m, s);
            assert_eq!(go(&mut m, what, s, crc), want, "0x48: {s:#x}");
        }
        assert!(matches!(power_on(m.e.nor.take().unwrap(), 1), Start::Core(nor) if same_core(&nor, &img)));
    });
}

/// other firmwares on an armed M5
#[test]
fn armed_takes_any_firmware() {
    each(&|model, i| {
        let old = armed(&i.built);
        // through our flasher: the start-up check, the log & the vector stay
        let (nor, done) = update(Nor::new(&old, 1), &i.stock);
        assert!(done);
        for va in [0x8_0000, 0xF_0000] {
            assert!(at(nor.data(), (va, SECTOR)) == at(&old, (va, SECTOR)));
        }
        let Start::Core(nor) = power_on(nor, 2) else { panic!("{model:?}") };
        assert!(same_core(&nor, &i.stock));
        // stock's erases the chip & programs all of the image. back to where it was
        for img in [&i.stock, &i.built] {
            let mut img = img.clone();
            put(&mut img, 0x12_3456, &[1, 2, 3, 4]);
            assert!(matches!(power_on(Nor::new(&img, 1), 3), Start::Core(_)));
            assert_eq!(at(&img, (RESET, 4)), [0, 0x48, 0x2B, 0x88]);
        }
        // an older one of ours doesn't know the log: a sector of 0 to it. cut or not, the core is whole
        let mut rng = common::seeded_rng(0xB007_4000 + model as u64);
        let mut ops = vec![NorOp::Erase(LOG)];
        ops.extend((0..SECTOR / 2).map(|k| NorOp::Program(LOG + k * 2, 0)));
        for k in 0..12 {
            let mut nor = Nor::new(&old, rng.random());
            nor.replay_cut(&ops[..=if k % 2 == 0 { 0 } else { rng.random_range(0..ops.len()) }]);
            nor.cut_at = None;
            starts(&nor, &[&old], &mut rng, "older flasher");
            recover(nor, &i.next, &mut rng, &format!("{model:?} older flasher, {k}"));
        }
        let mut nor = Nor::new(&old, 1);
        nor.patch(LOG, &vec![0; SECTOR as usize]);
        recover(nor, &i.next, &mut rng, "log of 0");
        // & sectors() has no hole the flasher would miss
        assert_eq!(sectors().map(|s| s.1).sum::<u32>() as usize, NOR_LEN);
        assert_eq!(sector(NOR_VA).0, NOR_VA);
    });
}
