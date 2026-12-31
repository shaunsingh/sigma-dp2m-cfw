//! The M5's 64 Mbit x16 NOR, boot sectors on both ends (VA 0x40000..0x840000, 0x800000 = the chip's 0): JEDEC commands, status reads
//! while busy, programming that only clears bits, & power cuts that leave cells half done.
//! 4 banks as in the S29JL064 (same sectors): code can run from one while another is busy. the DP1M's chip has these at
//! least as far as stock needs them, its driver runs from the 3rd & writes to the 1st (custom WB) & the 2nd, up to the end
//! (Camfile.bin, 0x100000..0x3FFFFF). the 4th while running from the 3rd: works on the DP1M, sector 0x78

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};

pub const NOR_VA: u32 = 0x0004_0000;
pub const NOR_LEN: usize = 0x80_0000;
/// `busy` count of an op that never ends: only a reset gets out
const HUNG: u32 = u32::MAX;

/// 64 KB sectors, 8 KB ones in the chip's first & last 64 KB. the last ones: seen on a DP1M, stock doesn't know them
pub const fn sector(va: u32) -> (u32, u32) {
    let size = if matches!(va >> 16, 0x7F | 0x80) { 0x2000 } else { 0x1_0000 };
    (va & !(size - 1), size)
}

const fn bank(va: u32) -> u8 {
    match (va & 0x7F_FFFF) >> 20 {
        0 => 0,
        1..=3 => 1,
        4..=6 => 2,
        _ => 3,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Read,
    Unlock1,
    Unlock2,
    Program,
    Erase,
    Erase1,
    Erase2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NorOp {
    Program(u32, u16),
    /// first address of the sector
    Erase(u32),
}

#[derive(Clone)]
pub struct Nor {
    data: Vec<u8>,
    state: State,
    /// status reads left, data bit 7 of the running op
    busy: Cell<(u32, bool)>,
    /// where it runs
    busy_va: u32,
    rng: Cell<u64>,
    /// halfword -> bits that read as anything
    weak: HashMap<u32, u16>,
    /// every op started so far
    pub ops: Vec<NorOp>,
    /// power goes away during this op (index into `ops`)
    pub cut_at: Option<usize>,
    /// programming these halfwords fails this many times. sector + 1: erasing it does
    pub bad: HashMap<u32, u32>,
    /// programming these works, but this many times they read as anything afterwards
    pub fades: HashMap<u32, u32>,
    /// status reads the next erases take on top of the few they need here
    pub slow: VecDeque<u32>,
}

impl Nor {
    /// `image` starts @ [`NOR_VA`]
    pub fn new(image: &[u8], seed: u64) -> Self {
        assert_eq!(image.len(), NOR_LEN);
        Self {
            data: image.to_vec(),
            state: State::Read,
            busy: Cell::new((0, false)),
            busy_va: 0,
            rng: Cell::new(seed | 1),
            weak: HashMap::new(),
            ops: Vec::new(),
            cut_at: None,
            bad: HashMap::new(),
            fades: HashMap::new(),
            slow: VecDeque::new(),
        }
    }

    /// what's in the cells
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// as if a cut had left these bits undecided
    pub fn weaken(&mut self, va: u32, bits: u16) {
        self.weak.insert(va, bits);
    }

    /// other content, no op
    pub fn patch(&mut self, va: u32, v: &[u8]) {
        let o = (va - NOR_VA) as usize;
        self.data[o..o + v.len()].copy_from_slice(v);
    }

    /// half written halfwords in a range
    pub fn weak_in(&self, va: u32, len: u32) -> usize {
        self.weak.keys().filter(|k| (va..va + len).contains(k)).count()
    }

    /// power is back. `cut_at` stays, for the next cut
    pub fn power_on(&mut self) {
        self.state = State::Read;
        self.busy.set((0, false));
        self.ops.clear();
    }

    pub(super) const fn contains(va: u32) -> bool {
        va >= NOR_VA && va < NOR_VA + NOR_LEN as u32
    }

    fn rand(&self) -> u64 {
        let mut x = self.rng.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.set(x);
        x
    }

    fn cell(&self, va: u32) -> u16 {
        let o = (va - NOR_VA) as usize;
        u16::from_be_bytes([self.data[o], self.data[o + 1]])
    }

    fn set_cell(&mut self, va: u32, v: u16) {
        let o = (va - NOR_VA) as usize;
        self.data[o..o + 2].copy_from_slice(&v.to_be_bytes());
    }

    fn halfword(&self, va: u32) -> u16 {
        let (left, dq7) = self.busy.get();
        if left > 0 && bank(va) == bank(self.busy_va) {
            self.busy.set((if left == HUNG { left } else { left - 1 }, dq7));
            return (self.rand() as u16 & !0x80) | (u16::from(!dq7) << 7);
        }
        let v = self.cell(va);
        if self.weak.is_empty() {
            return v;
        }
        let m = self.weak.get(&va).copied().unwrap_or(0);
        (v & !m) | (self.rand() as u16 & m)
    }

    pub(super) fn read<const N: usize>(&self, va: u32) -> [u8; N] {
        let mut out = [0; N];
        if N == 1 {
            out[0] = self.halfword(va & !1).to_be_bytes()[(va & 1) as usize];
        }
        for (b, a) in out.as_chunks_mut::<2>().0.iter_mut().zip((va..).step_by(2)) {
            *b = self.halfword(a).to_be_bytes();
        }
        out
    }

    /// a bus write. Err: something the firmware must not do, or the power cut
    pub(super) fn write(&mut self, va: u32, v: &[u8]) -> Result<(), String> {
        let &[hi, lo] = v else { return Err(format!("{} B write to NOR @ {va:#08x}", v.len())) };
        let v = u16::from_be_bytes([hi, lo]);
        if self.busy.get().0 == HUNG && v == 0xF0 {
            self.busy.set((0, false));
        }
        if self.busy.get().0 > 0 {
            return Err(format!("NOR write {v:#06x} @ {va:#08x} while busy"));
        }
        let cmd = (va >> 1) & 0x7FF;
        self.state = match (self.state, cmd, v) {
            (State::Program, _, _) => {
                self.start(NorOp::Program(va, v))?;
                State::Read
            }
            (State::Erase2, _, 0x30) => {
                self.start(NorOp::Erase(sector(va).0))?;
                State::Read
            }
            // stock's driver ends every sector w/ 0x90, 0xF0. no unlock in front of the 1st: ignored
            (_, _, 0xF0) | (State::Read, _, 0x90) => State::Read,
            (State::Read, 0x555, 0xAA) => State::Unlock1,
            (State::Unlock1, 0x2AA, 0x55) => State::Unlock2,
            (State::Unlock2, 0x555, 0xA0) => State::Program,
            (State::Unlock2, 0x555, 0x80) => State::Erase,
            (State::Erase, 0x555, 0xAA) => State::Erase1,
            (State::Erase1, 0x2AA, 0x55) => State::Erase2,
            _ => return Err(format!("bad NOR command {v:#06x} @ {va:#08x}")),
        };
        Ok(())
    }

    /// ops of an earlier run w/o running it again. the last one gets cut
    pub fn replay_cut(&mut self, ops: &[NorOp]) {
        self.cut_at = Some(self.ops.len() + ops.len() - 1);
        let last = ops.iter().map(|&op| self.start(op)).last();
        assert_eq!(last, Some(Err("power cut".into())));
    }

    fn start(&mut self, op: NorOp) -> Result<(), String> {
        let cut = self.cut_at == Some(self.ops.len());
        self.ops.push(op);
        let (NorOp::Program(va, _) | NorOp::Erase(va)) = op;
        self.busy_va = va;
        match op {
            NorOp::Program(va, v) => {
                let old = self.cell(va);
                if v & !old != 0 {
                    return Err(format!("NOR program {v:#06x} over {old:#06x} @ {va:#08x}"));
                }
                if cut {
                    // the bits on their way to 0 may have got anywhere: from all of them undecided to just the last one
                    let mut m = old & !v;
                    for _ in 0..self.rand() % 5 {
                        m &= self.rand() as u16;
                    }
                    let kept = self.rand() as u16 & m;
                    self.set_cell(va, v | kept);
                    if self.rand() & 3 != 0 && m != 0 {
                        self.weak.insert(va, m);
                    }
                    return Err("power cut".into());
                }
                if let Some(n) = self.bad.get_mut(&va).filter(|n| **n > 0) {
                    *n -= 1;
                    self.busy.set((HUNG, v & 0x80 != 0));
                    return Ok(());
                }
                self.set_cell(va, v);
                if let Some(m) = self.weak.get_mut(&va) {
                    *m &= v;
                    if *m == 0 {
                        self.weak.remove(&va);
                    }
                }
                if let Some(n) = self.fades.get_mut(&va).filter(|n| **n > 0) {
                    *n -= 1;
                    self.weak.insert(va, 0xFF);
                }
                self.busy.set((1 + self.rand() as u32 % 3, v & 0x80 != 0));
            }
            NorOp::Erase(base) => {
                let (_, size) = sector(base);
                if cut {
                    self.cut_erase(base, size);
                    return Err("power cut".into());
                }
                if let Some(n) = self.bad.get_mut(&(base + 1)).filter(|n| **n > 0) {
                    *n -= 1;
                    self.busy.set((HUNG, true));
                    return Ok(());
                }
                let o = (base - NOR_VA) as usize;
                self.data[o..o + size as usize].fill(0xFF);
                self.weak.retain(|k, _| !(base..base + size).contains(k));
                let slow = self.slow.pop_front().unwrap_or(0);
                self.busy.set((3 + self.rand() as u32 % 5 + slow, true));
            }
        }
        Ok(())
    }

    /// an erase programs everything to 0 first, then pulls the whole sector up
    fn cut_erase(&mut self, base: u32, size: u32) {
        let kind = self.rand() % 5;
        for va in (base..base + size).step_by(2) {
            let r = self.rand();
            match kind {
                0 => self.set_cell(va, 0),
                1 if r & 1 != 0 => self.set_cell(va, 0),
                2 => {
                    self.set_cell(va, r as u16);
                    self.weak.insert(va, 0xFFFF);
                }
                3 => {
                    // reads as erased, mostly
                    self.set_cell(va, 0xFFFF);
                    if r.is_multiple_of(64) {
                        self.weak.insert(va, 1 << ((r >> 8) & 15));
                    }
                }
                _ => {} // hadn't started
            }
        }
    }
}
