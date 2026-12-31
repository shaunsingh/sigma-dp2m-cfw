//! NOR service (service.fr80) through the installed link hooks & a NOR chip model

use super::*;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::sync::LazyLock;

const REPLY_SITE: u32 = 0x004E_14DE;
const EXEC_SITE: u32 = 0x004E_2A7A;
const SYM_B2Y_YNR: u32 = 0x004B_28C4;
const SYM_SHARP_TAIL: u32 = 0x0049_7F24;
const PDR_BUSY: u32 = 0x5A7;
const STATE: u32 = 0x8010_A030;
const BANK_A: std::ops::Range<u32> = VA_BANK_A_START..VA_NOR_END;
const OK: u8 = 1;
const REFUSED: u8 = 2;
const BAD_CRC: u8 = 3;
const ERASE: u8 = 4;
const PROGRAM: u8 = 5;
const VERIFY: u8 = 6;

static IMAGE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("data/DP2MV105.bin");
    let pack = FilmPack::load(&root.join("data/filmpack.bin")).unwrap();
    let s2 = build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default()).unwrap();
    s2[va_off(NOR_VA)..][..NOR_LEN].to_vec()
});

fn sector(img: &[u8], sec: u8) -> &[u8] {
    &img[((u32::from(sec) << 16) - NOR_VA) as usize..][..0x1_0000]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Status {
    result: u8,
    seq: u8,
    sector: u8,
    crc: u32,
}

/// a running M5: core code executes out of the chip it writes to
struct M5 {
    e: Emulator<'static>,
    /// the M6M may send any frame again
    twice: bool,
}

impl M5 {
    /// fresh from the switch: SDRAM is noise
    fn on(mut nor: Nor) -> Self {
        nor.power_on();
        let mut e = Emulator::new(&[], 0);
        e.nor = Some(nor);
        e.work_sram.fill(0xA5);
        e.map_sdram(0x8000_0000, 0x20_0000);
        e.sdram[0].data.fill(0xA5);
        e.w8(PDR_BUSY, 0);
        Self { e, twice: false }
    }

    fn new(seed: u64) -> Self {
        Self::on(Nor::new(&IMAGE, seed))
    }

    fn off(self) -> Nor {
        self.e.nor.unwrap()
    }

    fn nor(&mut self) -> &mut Nor {
        self.e.nor.as_mut().unwrap()
    }

    #[expect(clippy::panic_in_result_fn, reason = "Err = power cut")]
    fn frame(&mut self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let e = &mut self.e;
        for (i, &b) in payload.iter().enumerate() {
            e.w8(LINK_RX + i as u32, b);
        }
        let mut reply = Vec::new();
        for _ in 0..=u8::from(self.twice) {
            e.w8(LINK_MSG, 0x6E);
            e.w8(LINK_MSG + 1, payload.len() as u8);
            e.w32(LINK_MSG + 4, LINK_RX);
            for site in [REPLY_SITE, EXEC_SITE] {
                let hook = e.r32(site + 2);
                assert_eq!((e.r16(site), hook >> 16), (0x9F8C, VA_SVC_START >> 16), "hook outside the service sector");
                e.r = std::array::from_fn(|i| 0xC0DE_0000 + i as u32);
                e.r[4] = LINK_MSG;
                e.r[15] = EMU_SP;
                e.run(hook, 100_000_000)?;
                assert!(e.irq_enabled);
                assert_eq!(e.r[15], EMU_SP);
                for i in [8, 9, 10, 11, 14] {
                    assert_eq!(e.r[i], 0xC0DE_0000 + i as u32, "r{i}");
                }
                if site == REPLY_SITE {
                    reply = (0..e.r[4]).map(|i| e.r8(LINK_TX + i)).collect();
                    assert!(reply.len() <= 63, "the M6M only gets one 64 B block");
                    assert_eq!(reply.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0, "{reply:02x?}");
                }
            }
        }
        Ok(reply)
    }

    fn send(&mut self, payload: &[u8]) {
        assert_eq!(self.frame(payload).unwrap(), LP_SEND);
    }

    fn status(&mut self) -> Status {
        let r = self.frame(&[0]).unwrap();
        assert_eq!((r.len(), &r[..3]), (11, &[0xF1, 8, 1][..]), "{r:02x?}");
        Status { result: r[3], seq: r[4], sector: r[5], crc: u32::from_be_bytes(r[6..10].try_into().unwrap()) }
    }

    fn crc(&mut self, sector: u8) -> Status {
        let seq = self.status().seq.wrapping_add(1).max(1);
        self.send(&[2, seq, sector]);
        self.done(seq, sector)
    }

    fn done(&mut self, seq: u8, sector: u8) -> Status {
        let s = self.status();
        assert_eq!((s.seq, s.sector), (seq, sector));
        s
    }

    fn upload(&mut self, data: &[u8]) {
        for (k, c) in data.chunks(240).enumerate() {
            self.send(&[&[1, 0, (k >> 8) as u8, k as u8, 0, 0], c].concat());
        }
    }

    #[expect(clippy::panic_in_result_fn, reason = "Err = power cut")]
    fn write(&mut self, sector: u8, crc: u32) -> Result<Status, String> {
        let seq = self.status().seq.wrapping_add(1).max(1);
        assert_eq!(self.frame(&[&[3, seq, sector, 0][..], &crc.to_be_bytes()].concat())?, LP_SEND);
        Ok(self.done(seq, sector))
    }

    /// what the host does
    fn flash(&mut self, sector: u8, data: &[u8]) -> Result<Status, String> {
        self.upload(data);
        self.write(sector, crc32fast::hash(data))
    }
}

fn noise(rng: &mut StdRng) -> Vec<u8> {
    let mut v = vec![0; 0x1_0000];
    rng.fill(&mut *v);
    v
}

/// everything but `sec` as built
fn assert_rest(nor: &Nor, sec: u8, what: &str) {
    let lo = ((u32::from(sec) << 16) - NOR_VA) as usize;
    let d = nor.data();
    assert!(d[..lo] == IMAGE[..lo] && d[lo + 0x1_0000..] == IMAGE[lo + 0x1_0000..], "{what}: wrote outside {sec:#04x}");
}

fn sectors_hit(ops: &[NorOp]) -> std::collections::BTreeSet<u32> {
    ops.iter().map(|&(NorOp::Program(va, _) | NorOp::Erase(va))| va >> 16).collect()
}

#[test]
fn crc_of_every_sector() {
    let mut m = M5::new(1);
    assert_eq!(m.status(), Status { result: 0, seq: 0, sector: 0, crc: 0 }, "cold SDRAM");
    for sec in 0..=0xFF {
        let s = m.crc(sec);
        if (0x04..=0x7F).contains(&sec) {
            assert_eq!((s.result, s.crc), (OK, crc32fast::hash(sector(&IMAGE, sec))), "{sec:#04x}");
        } else {
            assert_eq!(s.result, REFUSED, "{sec:#04x}");
        }
    }
    assert_eq!(m.nor().ops, []);
}

#[test]
fn writes_one_sector() {
    let mut rng = StdRng::seed_from_u64(2);
    for (sec, twice) in [(0x5D, false), (0x76, true), (0x7F, false)] {
        let mut m = M5::new(2);
        m.twice = twice;
        let new = noise(&mut rng);
        let s = m.flash(sec, &new).unwrap();
        assert_eq!((s.result, s.crc), (OK, crc32fast::hash(&new)));
        assert_eq!(m.nor().ops.iter().filter(|op| matches!(op, NorOp::Erase(_))).count(), if sec == 0x7F { 8 } else { 1 }, "a repeated frame wrote again");
        assert_eq!(m.crc(sec).crc, crc32fast::hash(&new));
        // reads the same, may still be half programmed
        m.nor().ops.clear();
        assert_eq!(m.flash(sec, &new).unwrap().result, OK);
        assert_eq!(m.nor().ops.first(), Some(&NorOp::Erase(u32::from(sec) << 16)));
        let nor = m.off();
        assert!(sector(nor.data(), sec) == new);
        assert_rest(&nor, sec, "write");
    }
}

#[test]
fn busy_line_covers_the_work() {
    for before in [0x10, 0x30] {
        let mut m = M5::new(3);
        m.e.w8(PDR_BUSY, before);
        let seen = Rc::new(RefCell::new(Vec::new()));
        // 1st instruction of the SRAM copy: st RP, @-r15
        let s = Rc::clone(&seen);
        m.e.set_handler(SVC_SRAM, move |c| {
            let (rp, state) = (c.rp, c.r32(STATE + 4));
            s.borrow_mut().push((c.r8(PDR_BUSY), state >> 16));
            c.r[15] -= 4;
            c.w32(c.r[15], rp);
            SVC_SRAM + 2
        });
        assert_eq!(m.flash(0x60, &vec![0x5A; 0x1_0000]).unwrap().result, OK);
        assert_eq!(*seen.borrow(), [(before | 0x20, 0x100)], "busy, no result yet");
        assert_eq!(m.e.r8(PDR_BUSY), before);
    }
}

#[test]
fn refuses_everything_outside_bank_a() {
    let mut m = M5::new(4);
    let new = vec![0x5A; 0x1_0000];
    let crc = crc32fast::hash(&new);
    m.upload(&new);
    for sec in (0..=0xFF).filter(|s| !BANK_A.contains(&(u32::from(*s) << 16))) {
        assert_eq!(m.write(sec, crc).unwrap().result, REFUSED, "{sec:#04x}");
    }
    // the frame before had the right crc
    let seq = m.status().seq + 1;
    m.send(&[3, seq, 0x60]);
    assert_eq!(m.done(seq, 0x60).result, REFUSED);
    // damaged on the way, or never sent
    assert_eq!(m.write(0x60, crc ^ 1).unwrap().result, BAD_CRC);
    m.send(&[1, 0, 1, 16, 0, 0, 0x5B]);
    assert_eq!(m.write(0x60, crc).unwrap().result, BAD_CRC);
    assert_eq!(m.nor().ops, []);
    assert_eq!(M5::new(4).flash(0x60, &new).unwrap().result, OK);
}

#[test]
fn stray_frames_do_no_harm() {
    let mut rng = StdRng::seed_from_u64(5);
    let mut m = M5::new(5);
    // no status asked for since power on: nothing runs
    m.send(&[3, 9, 0x60, 0, 0, 0, 0, 0]);
    m.send(&[2, 9, 0x60]);
    assert_eq!(m.e.r32(STATE + 4), 0xA5A5_A5A5);
    assert_eq!(m.status().result, 0);
    m.upload(&vec![0; 0x1_0000]);
    let zero = crc32fast::hash(&vec![0; 0x1_0000]).to_be_bytes();
    for i in 0..700 {
        let mut p: Vec<u8> = vec![0; rng.random_range(0..=246)];
        rng.fill(&mut *p);
        if let Some(b) = p.first_mut() {
            *b %= 6;
        }
        if i % 4 == 0 {
            // well-formed but for the sector
            p = [&[3, rng.random(), rng.random(), rng.random()][..], &zero].concat();
        }
        let buf = m.e.sdram[0].data.clone();
        m.frame(&p).unwrap();
        for (a, (x, y)) in buf.iter().zip(&m.e.sdram[0].data).enumerate() {
            let va = 0x8000_0000 + a as u32;
            assert!(
                x == y || (STATE..STATE + 12).contains(&va) || (0x8018_0000..0x8019_0000).contains(&va)
                    || (LINK_TX..LINK_TX + 0x300).contains(&va) || (EMU_SP - 0x100..EMU_SP).contains(&va)
                    || (LINK_MSG..LINK_MSG + 8).contains(&va),
                "{p:02x?} changed {va:#x}"
            );
        }
    }
    let nor = m.off();
    let hit = sectors_hit(&nor.ops);
    assert!(!hit.is_empty() && hit.iter().all(|s| BANK_A.contains(&(s << 16))), "{hit:x?}");
    let core = (BANK_A.start - NOR_VA) as usize;
    let end = (BANK_A.end - NOR_VA) as usize;
    assert!(nor.data()[..core] == IMAGE[..core] && nor.data()[end..] == IMAGE[end..]);
}

/// needs the whole "RSCU". w/ it: tests/integration/m5rescue.rs
#[test]
fn rescue_needs_the_magic() {
    let mut m = M5::new(8);
    for (i, seq) in (0..4).zip(1..) {
        let mut p = [4, seq, 0, 0, b'R', b'S', b'C', b'U'];
        p[4 + i] ^= 1;
        m.send(&p);
        m.status();
        m.send(&p);
        assert_eq!(m.done(seq, 0).result, REFUSED, "{p:x?}");
    }
    assert_eq!(m.nor().ops, []);
}

#[test]
fn chip_errors() {
    let mut rng = StdRng::seed_from_u64(6);
    let new = noise(&mut rng);
    let sec = 0x62u8;
    let base = u32::from(sec) << 16;
    let cell = (base..base + 0x1_0000).step_by(2).find(|va| new[(va - base) as usize] != 0xFF).unwrap();
    // a timeout takes 64 M reads, not here
    let quick = |m: &mut M5| {
        let nor = m.nor();
        let at = (VA_SVC_NOR - NOR_VA) as usize;
        let code = &IMAGE[at..at + 0x400];
        let i = code.windows(6).position(|w| w == [0x9F, 0x8C, 4, 0, 0, 0]).expect("timeout");
        nor.patch(VA_SVC_NOR + i as u32 + 2, &[0, 0, 0x10, 0]);
    };
    for (key, times, want) in [(base + 1, 1, OK), (base + 1, 2, ERASE), (cell, 1, OK), (cell, 2, PROGRAM)] {
        let mut m = M5::new(6);
        quick(&mut m);
        m.nor().bad.insert(key, times);
        assert_eq!(m.flash(sec, &new).unwrap().result, want, "{key:#x} x{times}");
        // readable again right away
        let now = crc32fast::hash(sector(m.nor().data(), sec));
        assert_eq!(m.crc(sec).crc, now);
        assert_eq!(m.flash(sec, &new).unwrap().result, OK);
        assert!(sector(m.nor().data(), sec) == new);
    }
    for (times, want) in [(1, OK), (2, VERIFY)] {
        let mut m = M5::new(6);
        m.nor().fades.insert(cell, times);
        assert_eq!(m.flash(sec, &new).unwrap().result, want, "fades x{times}");
    }
}

#[test]
fn power_cut_anywhere_can_be_written_again() {
    let mut rng = StdRng::seed_from_u64(7);
    let sec = 0x76u8;
    let new = noise(&mut rng);
    let mut m = M5::new(7);
    assert_eq!(m.flash(sec, &new).unwrap().result, OK);
    let ops = m.nor().ops.len();
    assert!(ops > 0x7F00);
    let mut cuts = vec![0, 0, 0, 0, 0, 1, 2, ops - 1];
    cuts.resize_with(48, || rng.random_range(0..ops));
    std::thread::scope(|s| {
        for (t, part) in cuts.chunks(cuts.len().div_ceil(6)).enumerate() {
            let image = &new;
            s.spawn(move || {
                for (i, &at) in part.iter().enumerate() {
                    let mut m = M5::new((t * 100 + i) as u64 + 8);
                    m.nor().cut_at = Some(at);
                    assert_eq!(m.flash(sec, image).unwrap_err(), "power cut");
                    let mut nor = m.off();
                    nor.cut_at = None;
                    assert_rest(&nor, sec, "cut");
                    let mut m = M5::on(nor);
                    assert_eq!(m.status().result, 0);
                    assert_eq!(m.crc(0x50).result, OK);
                    assert_eq!(m.flash(sec, image).unwrap().result, OK, "cut @ {at}");
                    let nor = m.off();
                    assert!(sector(nor.data(), sec) == image);
                    assert_eq!(nor.weak_in(u32::from(sec) << 16, 0x1_0000), 0);
                    assert_rest(&nor, sec, "again");
                }
            });
        }
    });
}

/// what the image task's init runs into: iq_sharp & iq_ynr. nothing in there may need Bank A
#[test]
fn starts_with_bank_a_gone() {
    const IQ_INIT: u32 = 0x004E_6074;
    let run = |junk: Option<u8>| {
        let mut m = M5::new(8);
        if let Some(b) = junk {
            m.nor().patch(BANK_A.start, &vec![b; BANK_A.len()]);
        }
        let hits = Rc::new(RefCell::new(Vec::new()));
        for (site, target) in [(0x0049_7810u32, SYM_B2Y_YNR), (0x004E_60B2, SYM_SHARP_TAIL)] {
            assert_eq!(m.e.r32(site + 2) >> 16, VA_SVC_START >> 16);
            let h = Rc::clone(&hits);
            m.e.set_handler(target, move |c| {
                h.borrow_mut().push((target, c.r[4], c.r[5]));
                c.rp
            });
        }
        m.e.sdram[0].data.fill(0);
        m.e.r[15] = EMU_SP;
        m.e.run(IQ_INIT, 5_000_000).unwrap();
        (hits.take(), m.e.sdram[0].data.clone())
    };
    let good = run(None);
    assert_eq!(good.0.len(), 2, "{:x?}", good.0);
    for junk in [0x00, 0xFF, 0x97] {
        assert!(run(Some(junk)) == good, "{junk:#04x}");
    }
}
