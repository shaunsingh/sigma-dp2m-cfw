//! The M5's end of the link to the M6M: multi-function serial channel 1 @ 0x70 as a clocked slave w/ both 128 B FIFOs.
//! register bits: same block as in Linux' milbeaut_usio.c, the clocked mode from what the stock driver sets & expects

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

const BASE: u32 = 0x70;
const PORT: u32 = 0x5A7;
const READY: u8 = 0x10;
/// 0x542 bit 3: up while stock sets the transmitter up
const GATE: u32 = 0x543;
const GATE_BIT: u8 = 8;
/// what [`Sio::log`] calls the 2 lines
pub const LOG_READY: u8 = 0xF0;
pub const LOG_GATE: u8 = 0xF1;
const FIFO: usize = 128;

const SCR_UPCL: u8 = 0x80;
const SCR_SLAVE: u8 = 0x40;
const SCR_RXE: u8 = 2;
const SCR_TXE: u8 = 1;
const SMR_MODE: u8 = 0xE0;
const SMR_CLOCKED: u8 = 0x40;
const SMR_SCINV: u8 = 8;
const SMR_MSB_FIRST: u8 = 4;
const SMR_SCKE: u8 = 2;
const SMR_SOE: u8 = 1;
const SSR_REC: u8 = 0x80;
const SSR_ORE: u8 = 8;
const SSR_RDRF: u8 = 4;
const SSR_TDRE: u8 = 2;
const SSR_TBI: u8 = 1;
const FCR_FE: u16 = 3;
const FCR_FCL1: u16 = 4;
const FCR_FCL2: u16 = 8;
const FCR_FDRQ: u16 = 0x400;

#[derive(Default)]
pub struct Sio {
    /// SCR SMR - ESCR - - BGR BGR - - - - FCR1 FCR0 FBYTE2 FBYTE1. the rest is worked out
    regs: [u8; 16],
    overrun: bool,
    rx: RefCell<VecDeque<u8>>,
    /// goes up w/ FBYTE2 bytes in the FIFO, down when it's empty
    rdrf: Cell<bool>,
    tx: VecDeque<u8>,
    /// the byte on its way out: leaves the FIFO before the clock starts
    shift: Option<u8>,
    port: u8,
    gate: bool,
    /// times the ready line went up, that's what the M6M waits for
    pub edges: u32,
    /// (register, bytes) as written, (`LOG_*`, 0 or 1) when a line changes
    pub log: Vec<(u8, Vec<u8>)>,
}

impl Sio {
    /// the M6M gets nothing while the gate is up
    pub fn gated(&self) -> bool {
        self.gate
    }

    pub fn ready(&self) -> bool {
        self.port & READY != 0
    }

    pub(super) fn contains(va: u32) -> bool {
        (BASE..BASE + 16).contains(&va)
    }

    fn fcr(&self) -> u16 {
        u16::from_be_bytes([self.regs[12], self.regs[13]])
    }

    pub(super) fn read(&self, va: u32) -> u8 {
        let r = (va - BASE) as usize;
        match r {
            2 => {
                let mut v = if self.overrun { SSR_ORE } else { 0 };
                v |= if self.rdrf.get() { SSR_RDRF } else { 0 };
                v |= if self.tx.is_empty() { SSR_TDRE } else { 0 };
                v | if self.tx.is_empty() && self.shift.is_none() { SSR_TBI } else { 0 }
            }
            5 => {
                let mut rx = self.rx.borrow_mut();
                let v = rx.pop_front().unwrap_or(0);
                self.rdrf.set(self.rdrf.get() && !rx.is_empty());
                v
            }
            14 => self.rx.borrow().len() as u8,
            15 => self.tx.len() as u8,
            _ => self.regs[r],
        }
    }

    pub(super) fn write(&mut self, va: u32, bytes: &[u8]) -> Result<(), String> {
        self.log.push(((va - BASE) as u8, bytes.to_vec()));
        (va..).zip(bytes).try_for_each(|(a, &b)| self.write_byte((a - BASE) as usize, b))
    }

    fn write_byte(&mut self, r: usize, v: u8) -> Result<(), String> {
        match r {
            0 => {
                self.regs[0] = v & !SCR_UPCL;
                if v & SCR_UPCL != 0 {
                    self.overrun = false;
                    self.rdrf.set(false);
                    self.shift = None;
                }
                self.load();
            }
            2 => self.overrun &= v & SSR_REC == 0,
            5 => {
                if self.tx.len() == FIFO || self.fcr() & FCR_FE != FCR_FE {
                    return Err("link: no room in the TX FIFO".into());
                }
                self.tx.push_back(v);
                if self.tx.len() == FIFO {
                    self.regs[12] &= !(FCR_FDRQ >> 8) as u8;
                }
                self.load();
            }
            13 => {
                let v16 = u16::from(v);
                if v16 & FCR_FCL1 != 0 {
                    self.tx.clear();
                    self.regs[12] |= (FCR_FDRQ >> 8) as u8;
                }
                if v16 & FCR_FCL2 != 0 {
                    self.rx.borrow_mut().clear();
                    self.rdrf.set(false);
                }
                self.regs[13] = v & !(FCR_FCL1 | FCR_FCL2) as u8;
            }
            _ => self.regs[r] = v,
        }
        Ok(())
    }

    fn load(&mut self) {
        if self.regs[0] & SCR_TXE != 0 && self.shift.is_none() {
            self.shift = self.tx.pop_front();
            if self.shift.is_some() && self.tx.is_empty() {
                self.regs[12] |= (FCR_FDRQ >> 8) as u8;
            }
        }
    }

    /// everything written anywhere: the ready line is a port bit next to the busy one
    pub(super) fn watch(&mut self, va: u32, v: u8) {
        if va == PORT {
            let up = v & READY != 0;
            if up != self.ready() {
                self.edges += u32::from(up);
                self.log.push((LOG_READY, vec![up.into()]));
            }
            self.port = v;
        } else if va == GATE && self.gate != (v & GATE_BIT != 0) {
            self.gate = !self.gate;
            self.log.push((LOG_GATE, vec![self.gate.into()]));
        }
    }

    /// the M6M clocks `mosi` in & gets as many bytes back
    pub fn clock(&mut self, mosi: &[u8]) -> Vec<u8> {
        let [scr, smr, _, escr, ..] = self.regs;
        let on = scr & SCR_SLAVE != 0
            && smr & (SMR_MODE | SMR_SCKE) == SMR_CLOCKED
            && escr.trailing_zeros() >= 3
            && self.fcr() & FCR_FE == FCR_FE;
        // wrong edge or bit order: nothing useful comes through
        let wire = |b: u8| {
            let b = if smr & SMR_SCINV != 0 { b.rotate_left(1) } else { b };
            if smr & SMR_MSB_FIRST == 0 { b.reverse_bits() } else { b }
        };
        mosi.iter()
            .map(|&b| {
                if on && scr & SCR_RXE != 0 {
                    let mut rx = self.rx.borrow_mut();
                    if rx.len() == FIFO {
                        self.overrun = true;
                    } else {
                        rx.push_back(wire(b));
                    }
                    if self.regs[14] != 0 && rx.len() >= usize::from(self.regs[14]) {
                        self.rdrf.set(true);
                    }
                }
                let out = if on && scr & SCR_TXE != 0 { self.shift.take() } else { None };
                self.load();
                out.filter(|_| smr & SMR_SOE != 0 && !self.gate).map_or(0xFF, wire)
            })
            .collect()
    }

    /// what the registers were set to
    pub fn regs(&self) -> [u8; 16] {
        self.regs
    }
}
