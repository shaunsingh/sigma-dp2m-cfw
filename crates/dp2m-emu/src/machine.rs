//! ARM926EJ-S firmware harness with M6M hardware and uITRON hooks.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::arm9::{Cpu, HookAction, RET_SENTINEL};
use crate::image::{BASE, Image};
use crate::stock;

pub const RAM_END: u32 = 0xA400_0000;
pub const STACK: (u32, u32) = (0xA1FF_0000, 0xA200_1000);
pub const SCRATCH: u32 = 0xA2B0_0000;

/// Addresses of logged writes not fully inside any allowed `[lo, hi)` range.
pub fn outside(writes: &[(u32, u32)], allowed: &[(u32, u32)]) -> Vec<u32> {
    let mut out = BTreeSet::new();
    for &(a, n) in writes {
        let end = a.saturating_add(n);
        if !allowed.iter().any(|&(lo, hi)| a >= lo && end <= hi) {
            out.insert(a);
        }
    }
    out.into_iter().collect()
}

pub struct Machine {
    pub cpu: Cpu,
    pub img: Image,
}

impl Machine {
    pub fn new(img: &Image, lang: u32) -> Self {
        let mut cpu = Cpu::new();
        cpu.load_s3(img.s3());
        stock::boot_itcm(&mut cpu, img.s3(), img.stock(), STACK.1);

        let s = img.stock();
        cpu.stub_range(stock::UITRON.0, stock::UITRON.1, Some(0));
        crate::sim::install_im_rec(&mut cpu, &crate::sim::im_rec_fns(img.model));
        crate::sim::install_kernel_and_dma_hooks(&mut cpu, s);
        // leave get_tim returning 0 without writing *tp so unit tests drive app_get_ms via tick_fallback
        cpu.stub(s.get_tim, Some(0));

        cpu.stub(s.get_lang, Some(lang));
        cpu.add_hook(s.read_boot_keys, |c| {
            c.w32(c.r[0], 0);
            HookAction::Return(Some(0))
        });

        // Neutral font scale (1, 1); screens set their own
        cpu.w32(s.font_scale, 1);
        cpu.w32(s.font_scale + 4, 1);

        Self { cpu, img: img.clone() }
    }

    pub fn stock(&self) -> &'static stock::StockMap {
        self.img.stock()
    }

    pub fn load_nv_defaults(&mut self) {
        let s = self.img.stock();
        self.cpu.write_bytes(s.nv_block, self.img.rd(s.nv_defaults, stock::NV_LEN));
        // invoke nv_reset so patched images also execute nv_reset_copy -> cs_reset & df_nr_sync
        let _ = self.call(s.nv_reset, &[]);
    }

    pub fn rd(&self, va: u32, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        self.cpu.read_bytes(va, &mut buf);
        buf
    }

    pub fn u8(&self, va: u32) -> u8 { self.cpu.r8(va) }
    pub fn u16(&self, va: u32) -> u16 { self.cpu.r16_be(va) }
    pub fn u32(&self, va: u32) -> u32 { self.cpu.r32_be(va) }
    pub fn w8(&mut self, va: u32, v: u8) { self.cpu.w8(va, v); }
    pub fn w16(&mut self, va: u32, v: u16) { self.cpu.w16(va, v); }
    pub fn w32(&mut self, va: u32, v: u32) { self.cpu.w32(va, v); }
    pub fn wr(&mut self, va: u32, data: &[u8]) { self.cpu.write_bytes(va, data); }

    pub fn cstr(&self, va: u32, max: usize) -> String {
        self.cpu.read_cstr(va, max)
    }

    pub fn call(&mut self, va: u32, args: &[u32]) -> Result<u32, String> {
        self.call_ext(va, args, &[], 50_000_000)
    }

    pub fn call_ext(&mut self, va: u32, args: &[u32], stack: &[u32], count: u64) -> Result<u32, String> {
        let (r0, _) = self.cpu.call(va | 1, args, stack, STACK.1, count)?;
        Ok(r0)
    }

    pub fn run_slice(&mut self, start: u32, until: u32, count: u64, sp: u32, regs: &[(usize, u32)]) -> Result<(), String> {
        self.cpu.r[13] = sp;
        self.cpu.r[14] = RET_SENTINEL | 1;
        for &(i, v) in regs {
            self.cpu.r[i] = v;
        }
        self.cpu.branch_exchange(start | 1);
        self.cpu.run(until, count)?;
        Ok(())
    }

    pub fn stub(&mut self, va: u32, ret: Option<u32>) {
        self.cpu.stub(va, ret);
    }

    pub fn stub_on(&mut self, va: u32, mut f: impl FnMut(&mut Cpu) -> Option<u32> + 'static) {
        self.cpu.add_hook(va, move |c| HookAction::Return(f(c)));
    }

    pub fn watch(&mut self, va: u32, mut f: impl FnMut(&mut Cpu) + 'static) {
        self.cpu.add_hook(va, move |c| {
            f(c);
            HookAction::Continue
        });
    }

    pub fn ui_string(&mut self, sid: u32, lang: u32) -> Result<Option<String>, String> {
        let va = self.img.stock().ui_string;
        let p = self.call_ext(va, &[sid, lang], &[], 100_000)?;
        Ok((BASE..0xB000_0000).contains(&p).then(|| self.cstr(p, 256)))
    }

    pub fn menu_table(&mut self, mid: u32) -> Result<u32, String> {
        let va = self.img.stock().get_menu_table;
        self.call_ext(va, &[mid], &[], 100_000)
    }

    /// Renders `s` via the stock BP4 font engine (`rect.y >= 480` is offscreen).
    pub fn text(&mut self, s: &str, px: u32, style: u32, rect: [u16; 4], lang: u32) -> Result<Vec<u8>, String> {
        let st = self.img.stock();
        let mut rbuf = [0u8; 8];
        for (i, &v) in rect.iter().enumerate() {
            rbuf[i * 2..i * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
        self.wr(SCRATCH, &rbuf);
        let mut sb: Vec<u8> = s.bytes().collect();
        sb.push(0);
        self.wr(SCRATCH + 8, &sb);
        self.call_ext(
            st.text_draw,
            &[lang, SCRATCH + 8, u32::MAX, px],
            &[5, 0, 1, SCRATCH, style, 0],
            50_000_000,
        )?;
        Ok(self.rd(st.line_buf, stock::LINE_W * stock::LINE_ROWS))
    }
}

pub type NorWriteLog = Rc<RefCell<Vec<(u32, u32, Vec<u8>)>>>;

/// Virtual NOR bank 0 + malloc stub matching stock `NV_LOAD` / `NV_FLUSH`.
pub struct Nor {
    pub data: Rc<RefCell<Vec<u8>>>,
    pub writes: NorWriteLog,
}

impl Nor {
    pub const BUF: u32 = 0xA1E0_0000;

    pub fn install(m: &mut Machine) -> Self {
        let s = m.stock();
        let data = Rc::new(RefCell::new(vec![0u8; 0x800]));
        let writes = Rc::new(RefCell::new(Vec::new()));
        m.stub(s.malloc, Some(Self::BUF));
        m.stub(s.free, None);
        for &(va, ret) in &[
            (s.rec_counter_set, None),
            (s.rec_counter_get, Some(0)),
            (s.nv_sync, None),
            (s.nv_busy, Some(0)),
        ] {
            m.stub(va, ret);
        }
        let dr = Rc::clone(&data);
        m.stub_on(s.nor_read, move |c| {
            let (off, n, buf) = (c.r[0] as usize, c.r[1] as usize, c.r[2]);
            let d = dr.borrow();
            if off + n <= d.len() {
                c.write_bytes(buf, &d[off..off + n]);
            }
            None
        });
        let wr = Rc::clone(&writes);
        m.stub_on(s.nor_write, move |c| {
            let (off, n, buf) = (c.r[0], c.r[1], c.r[2]);
            let mut tmp = vec![0u8; n as usize];
            c.read_bytes(buf, &mut tmp);
            wr.borrow_mut().push((off, n, tmp));
            None
        });
        Self { data, writes }
    }
}
