//! M5 NOR flasher (m5 flasher.fr80): only what differs gets written, & until the core's turn the M5 still starts

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use dp2m_emu::fr80::emu::RETURN;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp, sector};
use dp2m_emu::fr80::{Emulator, WORK_SRAM_BASE};
use dp2m_emu::image::CameraModel;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common;

const FLASHER: (u32, u32) = (0x0057_1438, 0x800);
const ENTRY: u32 = WORK_SRAM_BASE + 0x44;
const IMAGE: u32 = 0x8800_4080;
const READY: u32 = 0x5A7;
const VECTORS: u32 = 0xF_0000;
const RESCUE: u32 = 0x8_0000;
const LOG: u32 = 0x9_0000;
const RESET: u32 = 0xF_FFFC;

pub(crate) fn sectors() -> impl Iterator<Item = (u32, u32)> {
    let mut va = NOR_VA;
    std::iter::from_fn(move || {
        let s = (va < NOR_VA + NOR_LEN as u32).then(|| sector(va))?;
        va += s.1;
        Some(s)
    })
}

pub(crate) fn at(img: &[u8], (va, len): (u32, u32)) -> &[u8] {
    &img[(va - NOR_VA) as usize..][..len as usize]
}

pub(crate) fn put(img: &mut [u8], va: u32, v: &[u8]) {
    img[(va - NOR_VA) as usize..][..v.len()].copy_from_slice(v);
}

/// the M5 needs these to start & to take the next update
fn core(va: u32) -> bool {
    matches!(va >> 16, 0x04..=0x0F | 0x48..=0x5C)
}

fn bank_a(va: u32) -> bool {
    (0x5D_0000..0x80_0000).contains(&va)
}

/// the installed firmware's flasher w/ `new` uploaded, chip timeout & the pause at the end cut short. false: power cut
pub(crate) fn update(mut nor: Nor, new: &[u8]) -> (Nor, bool) {
    nor.power_on();
    let mut code = at(nor.data(), FLASHER).to_vec();
    for (old, new) in [([0x9F, 0x8C, 8, 0, 0, 0], [0x9F, 0x8C, 0, 0, 0x10, 0]), ([0x9F, 0x80, 1, 0, 0, 0], [0x9F, 0x80, 0, 0, 0, 1])] {
        let i = code.windows(6).position(|w| w == old).expect("delay literal");
        code[i..i + 6].copy_from_slice(&new);
    }
    let bye = code.windows(4).position(|w| w == [0x9B, 0x01, 0x05, 0xA7]).expect("ready line") + 12;
    let mut e = Emulator::new(&code, WORK_SRAM_BASE);
    e.nor = Some(nor);
    e.map_sdram(0x8008_0000, 0x1000);
    e.map_sdram(0x8800_0000, 0x4080 + NOR_LEN);
    e.sdram[1].data[(IMAGE - 0x8800_0000) as usize..].copy_from_slice(new);
    e.w8(READY, 0x20);
    e.r[15] = 0x8008_0800;
    let done = Rc::new(Cell::new(false));
    let d = Rc::clone(&done);
    e.set_handler(WORK_SRAM_BASE + bye as u32, move |c| {
        assert_eq!(c.r8(READY), 0, "ready line low");
        assert_eq!(c.r32(0x600), 0x0004_0171, "bus read only again");
        assert_eq!(c.r8(0x5A6) & 0x80, 0x80);
        d.set(true);
        RETURN
    });
    match e.run(ENTRY, 4_000_000_000) {
        Ok(_) => assert!(done.get(), "flasher returned"),
        Err(e) if e == "power cut" => {}
        Err(e) => panic!("{e}"),
    }
    (e.nor.take().unwrap(), done.get())
}

fn erased(nor: &Nor) -> Vec<u32> {
    nor.ops.iter().filter_map(|o| if let NorOp::Erase(va) = o { Some(*va) } else { None }).collect()
}

fn assert_installed(nor: &Nor, new: &[u8], what: &str) {
    assert!(ended(nor), "{what}: log");
    for s in sectors().filter(|s| ![VECTORS, LOG].contains(&s.0)) {
        assert!(at(nor.data(), s) == at(new, s), "{what}: sector {:#08x} isn't the new image's", s.0);
        assert_eq!(nor.weak_in(s.0, s.1), 0, "{what}: half written cells in {:#08x}", s.0);
    }
}

/// core write log, see boot.fr80: {begin, end}, the last one that has begun counts
pub(crate) fn log(nor: &Nor) -> Vec<(u16, u16)> {
    let h = |b: &[u8]| u16::from_be_bytes([b[0], b[1]]);
    at(nor.data(), (LOG, 0x400)).chunks(4).map(|e| (h(e), h(&e[2..]))).collect()
}

pub(crate) fn ended(nor: &Nor) -> bool {
    log(nor).iter().rfind(|e| e.0 == 0).is_none_or(|e| e.1 == 0)
}

pub(crate) struct Images {
    pub(crate) built: Vec<u8>,
    /// a later build: a few bytes here & there
    pub(crate) next: Vec<u8>,
    pub(crate) stock: Vec<u8>,
}

pub(crate) fn images(model: CameraModel) -> Option<Images> {
    let b = common::built_model(model)?;
    let nor = |s2: &[u8]| s2[0x4080..0x4080 + NOR_LEN].to_vec();
    let (built, stock) = (nor(&b.firm), nor(&b.stock[model.s2_off()..]));
    let mut next = built.clone();
    for va in [0x4_0010, 0x5_0002, 0x8_0004, 0xC_5DC0, 0x48_2B88, 0x4E_14E0, 0x5C_5788, 0x5D_1000, 0x60_0000, 0x73_A000, 0x75_1234, 0x76_B500, 0x7A_0000, 0x7F_0002, 0x7F_9876u32] {
        next[(va - NOR_VA) as usize] ^= 0x5A;
    }
    Some(Images { built, next, stock })
}

/// side by side, they're slow
fn for_models(f: fn(CameraModel, &Images)) {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            s.spawn(move || images(model).map(|i| f(model, &i)));
        }
    });
}

#[test]
fn m5_update_writes_what_differs() {
    for_models(|model, i| {
        assert!(at(&i.built, (VECTORS, 0x1_0000)) == at(&i.stock, (VECTORS, 0x1_0000)), "never written, so no build may change it");
        // calibration that's another one than the image's: the stock updater merges it, but it's the image that counts
        let mut own = i.next.clone();
        put(&mut own, 0x12_3456, &[1, 2, 3, 4]);
        put(&mut own, 0x80_6000, &[5; 64]);
        for (name, new) in [("same", &i.built), ("next", &i.next), ("own calibration", &own), ("stock", &i.stock)] {
            let name = format!("{} -> {name}", model.name());
            let (nor, done) = update(Nor::new(&i.built, 7), new);
            assert!(done);
            assert_installed(&nor, new, &name);
            let want: Vec<u32> = sectors().filter(|&s| s.0 != LOG && at(&i.built, s) != at(new, s)).map(|s| s.0).collect();
            let got = erased(&nor);
            println!("{name}: {} sectors, {} of the core", got.len(), got.iter().filter(|&&s| core(s)).count());
            assert_eq!(got.len(), want.len(), "{name}: once each");
            assert_eq!(got.iter().copied().collect::<BTreeSet<_>>(), want.into_iter().collect(), "{name}");
            // Bank A first, core last
            let class = |va: u32| if bank_a(va) { 0 } else { 1 + u32::from(core(va)) };
            assert!(got.is_sorted_by_key(|&va| class(va)), "{name}: {got:x?}");
            // marked right before the first core sector & after the last
            let marks: Vec<usize> = (0..nor.ops.len()).filter(|&i| matches!(nor.ops[i], NorOp::Program(va, _) if sector(va).0 == LOG)).collect();
            if got.iter().any(|&s| core(s)) {
                let first = nor.ops.iter().position(|o| matches!(*o, NorOp::Erase(va) if core(va))).unwrap();
                assert_eq!(marks, [first - 1, nor.ops.len() - 1], "{name}");
                assert_eq!((nor.ops[marks[0]], nor.ops[marks[1]]), (NorOp::Program(LOG, 0), NorOp::Program(LOG + 2, 0)));
            } else {
                assert!(marks.is_empty(), "{name}");
            }
            for op in &nor.ops {
                let NorOp::Program(va, _) = *op else { continue };
                if sector(va).0 == LOG {
                    continue;
                }
                assert!(class(va) != 1 || got.contains(&sector(va).0), "{name}: calibration @ {va:#x}");
                assert_ne!(sector(va).0, VECTORS);
            }
        }
    });
}

/// the way back in stays once the reset vector points at it
#[test]
fn m5_update_keeps_the_rescue_program_that_boots() {
    let i = images(CameraModel::Dp2m).unwrap();
    let mut old = i.built.clone();
    put(&mut old, RESET, &[0x00, 0x08]);
    let (nor, done) = update(Nor::new(&old, 7), &i.stock);
    assert!(done);
    for s in [(RESCUE, 0x1_0000), (VECTORS, 0x1_0000)] {
        assert!(at(nor.data(), s) == at(&old, s));
    }
    assert!(!nor.ops.iter().any(|o| matches!(*o, NorOp::Program(va, _) | NorOp::Erase(va) if [RESCUE, VECTORS].contains(&sector(va).0))));
}

/// power goes at any moment: what's left takes the update again, & w/o a core sector in the works the M5 has its old one
#[test]
fn m5_update_can_be_cut_short() {
    // more by hand
    let n: usize = std::env::var("DP2M_NOR_CUTS").map_or(12, |s| s.parse().expect("DP2M_NOR_CUTS"));
    for (k, model) in CameraModel::ALL.into_iter().enumerate() {
        let Some(i) = images(model) else { continue };
        let ops = update(Nor::new(&i.built, 3), &i.next).0.ops;
        let mut rng = common::seeded_rng(0x4E4F_5200 + k as u64);
        // a third right around an erase
        let erases: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| matches!(o, NorOp::Erase(_))).map(|(i, _)| i).collect();
        let points: Vec<(usize, u64)> = (0..n).map(|j| {
            let p = if j % 3 == 0 { erases[rng.random_range(0..erases.len())] + j % 2 } else { rng.random_range(0..ops.len()) };
            (p, rng.random())
        }).collect();
        let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(8);
        std::thread::scope(|s| {
            for t in 0..threads {
                let (i, ops, points) = (&i, &ops, &points);
                s.spawn(move || points.iter().skip(t).step_by(threads).for_each(|&(p, seed)| cut(i, &ops[..=p], seed)));
            }
        });
    }
}

fn cut(i: &Images, ops: &[NorOp], seed: u64) {
    let mut rng = StdRng::seed_from_u64(seed);
    let what = format!("cut @ op {}, seed {seed}", ops.len() - 1);
    let mut nor = Nor::new(&i.built, rng.random());
    nor.replay_cut(ops);
    let (NorOp::Program(at_va, _) | NorOp::Erase(at_va)) = *ops.last().unwrap();
    if !core(at_va) || at_va >> 16 == LOG >> 16 && ops.iter().rposition(|o| matches!(*o, NorOp::Erase(va) if core(va))).is_none() {
        for s in sectors().filter(|s| core(s.0) && s.0 != LOG) {
            assert!(at(nor.data(), s) == at(&i.built, s) && nor.weak_in(s.0, s.1) == 0, "{what}: core sector {:#x}", s.0);
        }
    }
    for round in 0.. {
        nor.cut_at = (round < 2 && rng.random_ratio(1, 3)).then(|| rng.random_range(0..1_000_000));
        let done;
        (nor, done) = update(nor, &i.next);
        if done {
            break;
        }
    }
    assert_installed(&nor, &i.next, &what);
}

/// a sector's last halfword before a cut: reads right when it gets compared, & wrong some other day
#[test]
fn m5_update_doesnt_trust_half_written_cells() {
    let i = images(CameraModel::Dp2m).unwrap();
    // stock leaves the end of 0x56 erased, so there it's further up
    let last = |s: u32| (s..s + 0x1_0000).step_by(2).rev().map(|va| (va, u16::from_be_bytes(at(&i.next, (va, 2)).try_into().unwrap()))).find(|h| h.1 != 0xFFFF);
    let ends: Vec<_> = [0x4_0000, 0x56_0000, 0x5D_0000, 0x7F_0000].into_iter().map(|s| last(s).unwrap()).collect();
    assert!(ends[1].0 < 0x56_FFFE);
    let mut unnoticed = 0;
    for seed in 0..8 {
        let mut nor = Nor::new(&i.next, seed * 77 + 5);
        for &(va, v) in &ends {
            nor.weaken(va, 1 << (!v).trailing_zeros());
        }
        let (nor, done) = update(nor, &i.next);
        assert!(done);
        assert_installed(&nor, &i.next, "weak ends");
        unnoticed += 4 - erased(&nor).len();
    }
    assert!((4..=28).contains(&unnoticed), "{unnoticed}/32 read right at first");
}

/// a halfword that won't program or a sector that won't erase: the chip hangs until it's reset, & the sector starts over
#[test]
fn m5_update_retries_bad_cells() {
    let i = images(CameraModel::Dp2m).unwrap();
    let mut nor = Nor::new(&i.built, 5);
    for (va, n) in [(0x48_2B88, 3), (0x4E_0001, 2), (0x60_0002, 1)] {
        nor.bad.insert(va, n);
    }
    // reads right at first
    nor.fades.insert(0x60_0004, 1);
    let (nor, done) = update(nor, &i.next);
    assert!(done);
    assert!(nor.bad.values().all(|&n| n == 0), "{:?}", nor.bad);
    assert!(nor.fades.values().all(|&n| n == 0), "nothing went there");
    assert_installed(&nor, &i.next, "bad cells");
}
