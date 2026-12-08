//! Big-endian FR80 interpreter for M5 firmware routines.

use std::cell::Cell;

pub type Handler = Box<dyn FnMut(&mut Emulator) -> u32>;

/// `rp` on entry to [`Emulator::run`]; returning to it ends the run
pub const RETURN: u32 = 0xDEAD_BEEF;

/// no stack red zone on FR80; REALOS delayed-IRQ preemption pushes 84 B below `r15`
pub const STACK_RED_ZONE: u32 = 84;

const TLB_PAGES: usize = 4096; // 256 MB SDRAM window: 0x8000_0000..0x9000_0000 in 64 KB pages
const TLB_NONE: u8 = 0xFF;
const TLB_MULTI: u8 = 0xFE;

pub struct SdramRegion {
    pub base: u32,
    pub data: Vec<u8>,
}

const AFN_BASE: u32 = 0x4016_0000;
const AFN_LEN: u32 = 0x60;

struct AfnDevice {
    regs: [u8; AFN_LEN as usize],
    touches: Cell<u64>,
    warps: u64,
    auto_complete: bool,
    last_error: Option<String>,
}

impl AfnDevice {
    fn new() -> Self {
        Self { regs: [0; AFN_LEN as usize], touches: Cell::new(0), warps: 0, auto_complete: true, last_error: None }
    }

    fn reg16(&self, off: usize) -> u16 {
        u16::from_be_bytes([self.regs[off], self.regs[off + 1]])
    }

    fn reg32(&self, off: usize) -> u32 {
        u32::from_be_bytes(self.regs[off..off + 4].try_into().unwrap())
    }

    fn set16(&mut self, off: usize, value: u16) {
        self.regs[off..off + 2].copy_from_slice(&value.to_be_bytes());
    }

    fn read<const N: usize>(&self, addr: u32) -> Option<[u8; N]> {
        self.touches.set(self.touches.get() + 1);
        let off = addr.checked_sub(AFN_BASE)? as usize;
        let bytes = self.regs.get(off..)?.first_chunk::<N>()?;
        Some(*bytes)
    }

    fn write<const N: usize>(
        &mut self,
        addr: u32,
        bytes: [u8; N],
        clock_stopped: bool,
        sdram: &mut [SdramRegion],
    ) -> Result<bool, String> {
        let Some(off_u32) = addr.checked_sub(AFN_BASE) else { return Ok(false) };
        if off_u32.saturating_add(N as u32) > AFN_LEN {
            return Ok(false);
        }
        self.touches.set(self.touches.get() + 1);
        if clock_stopped {
            return Err(format!("AFN MMIO write while clock stopped @ {addr:#010X}"));
        }
        let off = off_u32 as usize;
        if off == 4 && N == 2 {
            let value = u16::from_be_bytes([bytes[0], bytes[1]]);
            let old = self.reg16(4);
            self.set16(4, (old & !(value & 0x0080)) | (value & 0x8000));
            return Ok(true);
        }
        self.regs[off..off + N].copy_from_slice(&bytes);
        if off == 0 && N == 2 && u16::from_be_bytes([bytes[0], bytes[1]]) & 0x8000 != 0 {
            let reset = bytes;
            self.regs.fill(0);
            self.regs[..2].copy_from_slice(&reset);
        }
        if off == 2 && N == 2 && u16::from_be_bytes([bytes[0], bytes[1]]) & 0xC000 == 0x4000 && self.auto_complete {
            self.warp(sdram)?;
            let status = self.reg16(4) | 0x0080;
            self.set16(4, status);
            self.warps += 1;
        }
        Ok(true)
    }

    fn warp(&mut self, sdram: &mut [SdramRegion]) -> Result<(), String> {
        let ctrl = self.reg16(0x02);
        let cfg40 = self.reg16(0x40);
        let cfg50 = self.reg16(0x50);
        if ctrl & 0x0860 != 0x0860 || cfg40 != 0x04FF || cfg50 & 0x0040 == 0 {
            return Err(format!(
                "AFN invalid FREE-mode MMIO config ctrl={ctrl:#06X} +0x40={cfg40:#06X} +0x50={cfg50:#06X}"
            ));
        }
        let count = self.reg16(0x42) as u32;
        let base = self.reg32(0x44);
        if count == 0 || base & 0x3F != 0 {
            return Err(format!("AFN invalid descriptor list base={base:#010X} count={count}"));
        }
        for index in 0..count {
            let desc = base.checked_add(index * 64).ok_or("AFN descriptor address overflow")?;
            let d = |off: u32| -> Result<Vec<u8>, String> {
                sdram_read(sdram, desc + off, 64 - off as usize)
                    .ok_or_else(|| format!("AFN unmapped descriptor {index} @ {desc:#010X}"))
            };
            let bytes = d(0)?;
            let word = |off: usize| u32::from_be_bytes(bytes[off..off + 4].try_into().unwrap());
            let half = |off: usize| u16::from_be_bytes(bytes[off..off + 2].try_into().unwrap());
            let tile_h = 1u32.checked_shl(u32::from(bytes[0x24])).ok_or("AFN tile height overflow")?;
            let tile_w = 1u32.checked_shl(u32::from(bytes[0x25])).ok_or("AFN tile width overflow")?;
            if tile_h == 0 || tile_w == 0 || bytes[0x24] > 15 || bytes[0x25] > 15 {
                return Err(format!("AFN invalid tile exponent in descriptor {index}"));
            }
            let dst = word(0x20);
            let src = word(0x28);
            let src_stride = u32::from(half(0x2C));
            let win_w = u32::from(half(0x2E));
            let win_h = u32::from(half(0x30));
            let dst_stride = u32::from(half(0x32));
            if src_stride < win_w
                || dst_stride < tile_w
                || win_w < 2
                || win_h < 2
                || win_w > tile_w * 2
                || win_h > tile_h * 2
            {
                return Err(format!(
                    "AFN invalid strides/window in descriptor {index}: win={win_w}x{win_h} tile={tile_w}x{tile_h} src_stride={src_stride}"
                ));
            }
            let src_end = src as u64 + u64::from(win_h - 1) * u64::from(src_stride) + u64::from(win_w);
            let dst_end = dst as u64 + u64::from(tile_h - 1) * u64::from(dst_stride) + u64::from(tile_w);
            if src_end > u64::from(u32::MAX) || dst_end > u64::from(u32::MAX) {
                return Err(format!("AFN address overflow in descriptor {index}"));
            }
            if (src as u64) < dst_end && (dst as u64) < src_end {
                return Err(format!("AFN source/destination overlap in descriptor {index}"));
            }
            let corners: [i64; 8] = core::array::from_fn(|i| i64::from(word(i * 4)));
            for v in 0..tile_h {
                let fy = i64::from((v * 256) / tile_h);
                for u in 0..tile_w {
                    let fx = i64::from((u * 256) / tile_w);
                    let mut q = [0i64; 2];
                    for axis in 0..2 {
                        let top = corners[axis] + (corners[2 + axis] - corners[axis]) * fx / 256;
                        let bottom = corners[4 + axis] + (corners[6 + axis] - corners[4 + axis]) * fx / 256;
                        q[axis] = top + (bottom - top) * fy / 256;
                    }
                    let sx = q[0] >> 8;
                    let sy = q[1] >> 8;
                    let wx = q[0] & 0xFF;
                    let wy = q[1] & 0xFF;
                    if sx < 0
                        || sy < 0
                        || sx >= i64::from(win_w)
                        || sy >= i64::from(win_h)
                        || (wx != 0 && sx + 1 >= i64::from(win_w))
                        || (wy != 0 && sy + 1 >= i64::from(win_h))
                    {
                        return Err(format!(
                            "AFN source sample outside window: descriptor={index} tile=({u},{v}) sample=({sx},{sy}) window={win_w}x{win_h}"
                        ));
                    }
                    let at = |x: i64, y: i64| -> Result<i64, String> {
                        let addr = src as u64 + y as u64 * u64::from(src_stride) + x as u64;
                        sdram_read_byte(sdram, addr as u32)
                            .map(i64::from)
                            .ok_or_else(|| format!("AFN unmapped source read @ {addr:#X}"))
                    };
                    let p00 = at(sx, sy)?;
                    let p10 = if wx == 0 { 0 } else { at(sx + 1, sy)? };
                    let p01 = if wy == 0 { 0 } else { at(sx, sy + 1)? };
                    let p11 = if wx == 0 || wy == 0 { 0 } else { at(sx + 1, sy + 1)? };
                    // The inverse map is ROM-verified; round-half-up sampling is inferred pending silicon measurement.
                    let value = (p00 * (256 - wx) * (256 - wy)
                        + p10 * wx * (256 - wy)
                        + p01 * (256 - wx) * wy
                        + p11 * wx * wy
                        + 32768)
                        >> 16;
                    let out = dst as u64 + u64::from(v) * u64::from(dst_stride) + u64::from(u);
                    sdram_write(sdram, out as u32, value as u8)
                        .ok_or_else(|| format!("AFN unmapped destination write @ {out:#X}"))?;
                }
            }
        }
        Ok(())
    }
}

fn sdram_read(sdram: &[SdramRegion], addr: u32, len: usize) -> Option<Vec<u8>> {
    let region = sdram.iter().find(|r| addr >= r.base && (addr - r.base) as usize <= r.data.len())?;
    let off = (addr - region.base) as usize;
    Some(region.data.get(off..off.checked_add(len)?)?.to_vec())
}

fn sdram_read_byte(sdram: &[SdramRegion], addr: u32) -> Option<u8> {
    let region = sdram.iter().find(|r| addr >= r.base && ((addr - r.base) as usize) < r.data.len())?;
    Some(region.data[(addr - region.base) as usize])
}

fn sdram_write(sdram: &mut [SdramRegion], addr: u32, value: u8) -> Option<()> {
    let region = sdram.iter_mut().find(|r| addr >= r.base && ((addr - r.base) as usize) < r.data.len())?;
    region.data[(addr - region.base) as usize] = value;
    Some(())
}

struct SparseMem {
    pages: Vec<(u32, Box<[u8; 4096]>)>,
    last: Cell<(u32, usize)>,
}

impl SparseMem {
    fn new() -> Self {
        Self { pages: Vec::new(), last: Cell::new((u32::MAX, 0)) }
    }

    #[inline(always)]
    fn find(&self, tag: u32) -> Option<usize> {
        let (last_tag, last_idx) = self.last.get();
        if last_tag == tag {
            return Some(last_idx);
        }
        let i = self.pages.iter().position(|&(t, _)| t == tag)?;
        self.last.set((tag, i));
        Some(i)
    }

    #[inline(always)]
    fn page_mut(&mut self, tag: u32) -> &mut [u8; 4096] {
        let (last_tag, last_idx) = self.last.get();
        if last_tag == tag {
            return &mut self.pages[last_idx].1;
        }
        if let Some(i) = self.pages.iter().position(|&(t, _)| t == tag) {
            self.last.set((tag, i));
            return &mut self.pages[i].1;
        }
        let i = self.pages.len();
        self.pages.push((tag, Box::new([0u8; 4096])));
        self.last.set((tag, i));
        &mut self.pages[i].1
    }

    #[inline(always)]
    fn try_read_cached<const N: usize>(&self, addr: u32) -> Option<[u8; N]> {
        let (last_tag, last_idx) = self.last.get();
        if last_tag == (addr >> 12) {
            let off = (addr & 0xFFF) as usize;
            if let Some(bytes) = self.pages[last_idx].1.get(off..).and_then(<[_]>::first_chunk::<N>) {
                return Some(*bytes);
            }
        }
        None
    }

    #[inline(always)]
    fn try_write_cached<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) -> bool {
        let (last_tag, last_idx) = self.last.get();
        if last_tag == (addr >> 12) {
            let off = (addr & 0xFFF) as usize;
            if let Some(dst) = self.pages[last_idx].1.get_mut(off..).and_then(<[_]>::first_chunk_mut::<N>) {
                *dst = bytes;
                return true;
            }
        }
        false
    }

    #[inline(always)]
    fn r8(&self, addr: u32) -> u8 {
        self.find(addr >> 12).map_or(0, |i| self.pages[i].1[(addr & 0xFFF) as usize])
    }

    #[inline(always)]
    fn w8(&mut self, addr: u32, v: u8) {
        self.page_mut(addr >> 12)[(addr & 0xFFF) as usize] = v;
    }

    #[inline(always)]
    fn r16(&self, addr: u32) -> u16 {
        let off = (addr & 0xFFF) as usize;
        if off < 4095 {
            return self.find(addr >> 12).map_or(0, |i| {
                let p = &self.pages[i].1;
                u16::from_be_bytes([p[off], p[off + 1]])
            });
        }
        ((self.r8(addr) as u16) << 8) | (self.r8(addr.wrapping_add(1)) as u16)
    }

    #[inline(always)]
    fn w16(&mut self, addr: u32, v: u16) {
        let off = (addr & 0xFFF) as usize;
        if off < 4095 {
            let p = self.page_mut(addr >> 12);
            p[off..off + 2].copy_from_slice(&v.to_be_bytes());
            return;
        }
        self.w8(addr, (v >> 8) as u8);
        self.w8(addr.wrapping_add(1), v as u8);
    }

    #[inline(always)]
    fn r32(&self, addr: u32) -> u32 {
        let off = (addr & 0xFFF) as usize;
        if off <= 4092 {
            return self.find(addr >> 12).map_or(0, |i| {
                let p = &self.pages[i].1;
                u32::from_be_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]])
            });
        }
        ((self.r16(addr) as u32) << 16) | (self.r16(addr.wrapping_add(2)) as u32)
    }

    #[inline(always)]
    fn w32(&mut self, addr: u32, v: u32) {
        let off = (addr & 0xFFF) as usize;
        if off <= 4092 {
            let p = self.page_mut(addr >> 12);
            p[off..off + 4].copy_from_slice(&v.to_be_bytes());
            return;
        }
        self.w16(addr, (v >> 16) as u16);
        self.w16(addr.wrapping_add(2), v as u16);
    }
}

pub const CPU_SRAM_BASE: u32 = 0x0000_8000;
pub const CPU_SRAM_LEN: usize = 0x4000;
pub const NOR_FLASH_BASE: u32 = 0x0040_0000;
pub const NOR_FLASH_END: u32 = 0x0080_0000;
pub const WORK_SRAM_BASE: u32 = 0x6A01_0000;
pub const WORK_SRAM_LEN: usize = 0x2_0000;
pub const SFR_TMR0: u32 = 0x0000_004A;
pub const SFR_DCHCR: u32 = 0x0000_03E3;
pub const TMR0_RELOAD: u64 = 0x9E34;

/// per FR80 manual CM71-00101-5E §5.4 and Table A.2-12, instructions prohibited in `:D` delay slots
#[inline(always)]
pub(crate) fn is_illegal_delay_slot_op(op: u16) -> bool {
    let hi8 = (op >> 8) as u8;
    let n1 = ((op >> 4) & 0xF) as u8;
    match hi8 {
        0x07 => op == 0x0790, // ld @r15+, ps
        0x0B..=0x0F
        | 0x1B..=0x1F
        | 0x80
        | 0x81
        | 0x84..=0x86
        | 0x88..=0x8A
        | 0x8C..=0x91
        | 0x94..=0x96
        | 0x98
        | 0x99
        | 0x9B..=0x9E
        | 0xAB
        | 0xAF
        | 0xBB
        | 0xBF
        | 0xD0..=0xFF => true,
        0x97 => n1 <= 7, // jmp, call, ret, reti, div0s/0u/1/2
        0x9F => n1 <= 3 || matches!(n1, 6..=9 | 0xC..=0xF), // jmp/call/ret:d, inte, div3/4s, ldi:32, leave, cop*
        _ => false,
    }
}

#[inline(always)]
fn dchcr_overlap_byte<const N: usize>(addr: u32, bytes: [u8; N]) -> Option<u8> {
    let off = SFR_DCHCR.wrapping_sub(addr) as usize;
    if off < N { Some(bytes[off]) } else { None }
}

#[cold]
#[inline(never)]
fn red_zone_err(addr: u32, sp: u32, pc: u32, is_write: bool) -> String {
    format!(
        "FR80 stack red-zone {} @ 0x{:08X} ({} B below SP=0x{:08X}) @ pc=0x{:06X}: FR80 has no red zone (delayed-IRQ preemption pushes {} B below R15)",
        if is_write { "write" } else { "read" },
        addr,
        sp.wrapping_sub(addr),
        sp,
        pc,
        STACK_RED_ZONE,
    )
}

pub struct Emulator<'a> {
    rom: &'a [u8],
    rom_delta: u32,
    pub r: [u32; 16],
    pub rp: u32,
    pub mdh: u32,
    pub mdl: u32,
    pub flags: (bool, bool, bool, bool), // (N, Z, V, C)
    pub irq_enabled: bool,
    pub ilm: u8,
    pub dchcr: u8,
    pub dcache_present: bool,
    pub dcache_write_through: bool,
    pub virtual_ticks: u64,
    wb_shadow: Option<(u32, u32)>,
    pub cpu_sram: Box<[u8; CPU_SRAM_LEN]>,
    pub work_sram: Box<[u8; WORK_SRAM_LEN]>,
    pub sdram: Vec<SdramRegion>,
    sdram_tlb: [u8; TLB_PAGES],
    sparse: SparseMem,
    afn: AfnDevice,
    /// data accesses per instruction: [sdram (>= 0x8000_0000), nor/rom, on-chip sram]
    pub mem: [u64; 3],
    /// optional per-halfword execution counts over `base..base + 2 * len`
    pub prof: Option<(u32, Vec<u64>)>,
    handlers: Vec<(u32, Option<Handler>)>,
    handler_bloom: u64,
}

impl<'a> Emulator<'a> {
    pub fn new(rom: &'a [u8], rom_delta: u32) -> Self {
        Self {
            rom,
            rom_delta,
            r: [0; 16],
            rp: 0,
            mdh: 0,
            mdl: 0,
            flags: (false, false, false, false),
            irq_enabled: true,
            ilm: 0x1F,
            dchcr: 0,
            dcache_present: true,
            dcache_write_through: true,
            virtual_ticks: 0,
            wb_shadow: None,
            cpu_sram: vec![0u8; CPU_SRAM_LEN].into_boxed_slice().try_into().unwrap(),
            work_sram: vec![0u8; WORK_SRAM_LEN].into_boxed_slice().try_into().unwrap(),
            sdram: Vec::new(),
            sdram_tlb: [TLB_NONE; TLB_PAGES],
            sparse: SparseMem::new(),
            afn: AfnDevice::new(),
            mem: [0; 3],
            prof: None,
            handlers: Vec::new(),
            handler_bloom: 0,
        }
    }

    pub fn map_sdram(&mut self, base: u32, size: usize) -> usize {
        let idx = self.sdram.len();
        self.sdram.push(SdramRegion { base, data: vec![0u8; size] });
        if size > 0 && base >= 0x8000_0000 {
            let first = ((base - 0x8000_0000) >> 16) as usize;
            let last = ((base.saturating_add(size as u32 - 1) - 0x8000_0000) >> 16) as usize;
            if first < TLB_PAGES {
                for slot in &mut self.sdram_tlb[first..=last.min(TLB_PAGES - 1)] {
                *slot = if *slot == TLB_NONE && idx < TLB_MULTI as usize {
                    idx as u8
                } else {
                    TLB_MULTI
                };
                }
            }
        }
        idx
    }

    /// Number of AFN MMIO accesses and completed hardware warps.
    pub fn afn_stats(&self) -> (u64, u64) {
        (self.afn.touches.get(), self.afn.warps)
    }

    /// Error recorded by a direct MMIO write; instruction-driven writes return the error instead.
    pub fn afn_last_error(&self) -> Option<&str> {
        self.afn.last_error.as_deref()
    }

    /// Test hook for exercising the firmware's bounded polling timeout.
    pub fn afn_set_auto_complete(&mut self, enabled: bool) {
        self.afn.auto_complete = enabled;
    }

    pub fn set_handler<F>(&mut self, va: u32, f: F)
    where
        F: FnMut(&mut Emulator) -> u32 + 'static,
    {
        self.handler_bloom |= 1u64 << ((va >> 1) & 63);
        if let Some(slot) = self.handlers.iter_mut().find(|(a, _)| *a == va) {
            slot.1 = Some(Box::new(f));
        } else {
            self.handlers.push((va, Some(Box::new(f))));
        }
    }

    #[inline(always)]
    fn sdram_region_idx(&self, addr: u32) -> Option<usize> {
        let pg = (addr.wrapping_sub(0x8000_0000) >> 16) as usize;
        if pg < TLB_PAGES {
            let slot = self.sdram_tlb[pg];
            if slot < TLB_MULTI {
                return Some(slot as usize);
            }
            if slot == TLB_NONE {
                return None;
            }
        }
        self.find_sdram_region(addr)
    }

    #[cold]
    fn find_sdram_region(&self, addr: u32) -> Option<usize> {
        self.sdram.iter().position(|reg| {
            let off = addr.wrapping_sub(reg.base) as usize;
            addr >= reg.base && off < reg.data.len()
        })
    }

    // Keep the sparse/MMIO search out of the instruction decoder's hot paths.
    #[cold]
    #[inline(never)]
    fn read_sparse<const N: usize>(&self, addr: u32) -> [u8; N] {
        let mut bytes = [0; N];
        if let Some(bytes) = self.afn.read::<N>(addr) {
            return bytes;
        }
        if N == 1 && addr == SFR_DCHCR {
            bytes[0] = self.dchcr;
            return bytes;
        }
        if N == 2 && addr == SFR_TMR0 {
            let tmr = (TMR0_RELOAD - (self.virtual_ticks % (TMR0_RELOAD + 1))) as u16;
            bytes.copy_from_slice(&tmr.to_be_bytes());
            return bytes;
        }
        match N {
            1 => bytes[0] = self.sparse.r8(addr),
            2 => bytes.copy_from_slice(&self.sparse.r16(addr).to_be_bytes()),
            4 => bytes.copy_from_slice(&self.sparse.r32(addr).to_be_bytes()),
            _ => unreachable!(),
        }
        bytes
    }

    #[inline(always)]
    fn rom_bytes<const N: usize>(&self, addr: u32) -> Option<&[u8; N]> {
        let off = addr.checked_sub(self.rom_delta)? as usize;
        self.rom.get(off..)?.first_chunk()
    }

    #[inline(always)]
    fn read_bytes<const N: usize>(&self, addr: u32) -> [u8; N] {
        if addr >= 0x8000_0000 {
            if let Some(i) = self.sdram_region_idx(addr) {
                let reg = &self.sdram[i];
                if let Some(off) = addr.checked_sub(reg.base)
                    && let Some(bytes) = reg.data.get(off as usize..).and_then(<[_]>::first_chunk::<N>)
                {
                    return *bytes;
                }
            }
        } else if (CPU_SRAM_BASE..CPU_SRAM_BASE + CPU_SRAM_LEN as u32).contains(&addr) {
            let off = (addr - CPU_SRAM_BASE) as usize;
            if let Some(bytes) = self.cpu_sram.get(off..).and_then(<[_]>::first_chunk::<N>) {
                return *bytes;
            }
        } else if (WORK_SRAM_BASE..WORK_SRAM_BASE + WORK_SRAM_LEN as u32).contains(&addr) {
            let off = (addr - WORK_SRAM_BASE) as usize;
            if let Some(bytes) = self.work_sram.get(off..).and_then(<[_]>::first_chunk::<N>) {
                return *bytes;
            }
        } else if let Some(bytes) = self.rom_bytes(addr) {
            return *bytes;
        }
        self.read_sparse(addr)
    }

    #[cold]
    #[inline(never)]
    fn write_sparse<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        let clock_stopped = self.sparse.r16(0x5000_000A) & 0x8000 != 0;
        match self.afn.write(addr, bytes, clock_stopped, &mut self.sdram) {
            Ok(true) => return,
            Ok(false) => {}
            Err(err) => {
                self.afn.last_error = Some(err);
                return;
            }
        }
        if N == 1 && addr == SFR_DCHCR {
            let v = bytes[0];
            if !self.dcache_present {
                self.dchcr = 0;
            } else {
                if v & 0x02 != 0
                    && !self.dcache_write_through
                    && let Some((wb_addr, old_val)) = self.wb_shadow.take()
                {
                    self.write_sdram_raw_u32(wb_addr, old_val);
                }
                // bit 1 (FLSH) is self-clearing; bit 0 (ENAB) latches
                self.dchcr = v & 0x01;
            }
            return;
        }
        match N {
            1 => self.sparse.w8(addr, bytes[0]),
            2 => self.sparse.w16(addr, u16::from_be_bytes([bytes[0], bytes[1]])),
            4 => self.sparse.w32(addr, u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            _ => unreachable!(),
        }
    }

    #[cold]
    fn write_sdram_raw_u32(&mut self, addr: u32, val: u32) {
        if let Some(i) = self.sdram_region_idx(addr) {
            let reg = &mut self.sdram[i];
            if let Some(off) = addr.checked_sub(reg.base)
                && let Some(dst) = reg.data.get_mut(off as usize..).and_then(<[_]>::first_chunk_mut::<4>)
            {
                *dst = val.to_be_bytes();
            }
        }
    }

    #[inline(always)]
    fn write_bytes<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        if addr >= 0x8000_0000 {
            if let Some(i) = self.sdram_region_idx(addr) {
                let reg = &mut self.sdram[i];
                if let Some(off) = addr.checked_sub(reg.base)
                    && let Some(dst) = reg.data.get_mut(off as usize..).and_then(<[_]>::first_chunk_mut::<N>)
                {
                    if N == 4 && !self.dcache_write_through && (self.dchcr & 1 != 0) && self.wb_shadow.is_none() {
                        let old = u32::from_be_bytes([dst[0], dst[1], dst[2], dst[3]]);
                        self.wb_shadow = Some((addr, old));
                    }
                    *dst = bytes;
                    return;
                }
            }
        } else if (CPU_SRAM_BASE..CPU_SRAM_BASE + CPU_SRAM_LEN as u32).contains(&addr) {
            let off = (addr - CPU_SRAM_BASE) as usize;
            if let Some(dst) = self.cpu_sram.get_mut(off..).and_then(<[_]>::first_chunk_mut::<N>) {
                *dst = bytes;
                return;
            }
        } else if (WORK_SRAM_BASE..WORK_SRAM_BASE + WORK_SRAM_LEN as u32).contains(&addr) {
            let off = (addr - WORK_SRAM_BASE) as usize;
            if let Some(dst) = self.work_sram.get_mut(off..).and_then(<[_]>::first_chunk_mut::<N>) {
                *dst = bytes;
                return;
            }
        }
        self.write_sparse(addr, bytes);
    }

    #[inline(always)]
    pub fn r8(&self, addr: u32) -> u8 {
        self.read_bytes::<1>(addr)[0]
    }

    #[inline(always)]
    pub fn w8(&mut self, addr: u32, v: u8) {
        self.write_bytes(addr, [v]);
    }

    #[inline(always)]
    pub fn r16(&self, addr: u32) -> u16 {
        u16::from_be_bytes(self.read_bytes(addr))
    }

    #[inline(always)]
    pub fn w16(&mut self, addr: u32, v: u16) {
        self.write_bytes(addr, v.to_be_bytes());
    }

    #[inline(always)]
    pub fn r32(&self, addr: u32) -> u32 {
        u32::from_be_bytes(self.read_bytes(addr))
    }

    #[inline(always)]
    pub fn w32(&mut self, addr: u32, v: u32) {
        self.write_bytes(addr, v.to_be_bytes());
    }

    #[cold]
    #[inline(never)]
    fn fetch_slow<const N: usize>(&self, pc: u32) -> [u8; N] {
        if pc >= 0x8000_0000 {
            self.read_bytes(pc)
        } else {
            self.read_sparse(pc)
        }
    }

    #[cold]
    #[inline(never)]
    fn read_sparse_emu<const N: usize>(&self, addr: u32, virtual_ticks: u64) -> [u8; N] {
        let mut bytes = [0; N];
        if let Some(bytes) = self.afn.read::<N>(addr) {
            return bytes;
        }
        if N == 1 && addr == SFR_DCHCR {
            bytes[0] = self.dchcr;
            return bytes;
        }
        if N == 2 && addr == SFR_TMR0 {
            let tmr = (TMR0_RELOAD - (virtual_ticks % (TMR0_RELOAD + 1))) as u16;
            bytes.copy_from_slice(&tmr.to_be_bytes());
            return bytes;
        }
        match N {
            1 => bytes[0] = self.sparse.r8(addr),
            2 => bytes.copy_from_slice(&self.sparse.r16(addr).to_be_bytes()),
            4 => bytes.copy_from_slice(&self.sparse.r32(addr).to_be_bytes()),
            _ => unreachable!(),
        }
        bytes
    }

    #[cold]
    #[inline(never)]
    fn read_sdram_slow<const N: usize>(&self, addr: u32, virtual_ticks: u64) -> [u8; N] {
        if let Some(i) = self.find_sdram_region(addr) {
            let reg = &self.sdram[i];
            if let Some(off) = addr.checked_sub(reg.base)
                && let Some(bytes) = reg.data.get(off as usize..).and_then(<[_]>::first_chunk::<N>)
            {
                return *bytes;
            }
        }
        self.read_sparse_emu(addr, virtual_ticks)
    }

    #[cold]
    #[inline(never)]
    fn write_sparse_emu<const N: usize>(&mut self, addr: u32, bytes: [u8; N], pc: u32) -> Result<(), String> {
        let clock_stopped = self.sparse.r16(0x5000_000A) & 0x8000 != 0;
        if self.afn.write(addr, bytes, clock_stopped, &mut self.sdram)? {
            return Ok(());
        }
        if addr < NOR_FLASH_END && addr.saturating_add(N as u32) > NOR_FLASH_BASE {
            return Err(format!(
                "FR80 illegal {}B write to NOR Flash @ 0x{:08X} (pc=0x{:06X}): NOR ROM (0x{:08X}..0x{:08X}) is read-only",
                N, addr, pc, NOR_FLASH_BASE, NOR_FLASH_END
            ));
        }
        if let Some(v) = dchcr_overlap_byte(addr, bytes) {
            if v != 0 {
                return Err(format!(
                    "FR80 DCHCR (0x03E3) non-zero write 0x{:02X} via {}B store @ 0x{:08X} (pc=0x{:06X}): forbidden by FR80 §5.4.6 (aliases REALOS kernel RAM 0x0000_8000..0x0000_BFFF)",
                    v, N, addr, pc
                ));
            }
            self.dchcr = 0;
            if N == 1 {
                return Ok(());
            }
        }
        match N {
            1 => self.sparse.w8(addr, bytes[0]),
            2 => self.sparse.w16(addr, u16::from_be_bytes([bytes[0], bytes[1]])),
            4 => self.sparse.w32(addr, u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            _ => unreachable!(),
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn write_sdram_slow<const N: usize>(&mut self, addr: u32, bytes: [u8; N], pc: u32) -> Result<(), String> {
        if let Some(i) = self.find_sdram_region(addr) {
            let reg = &mut self.sdram[i];
            if let Some(off) = addr.checked_sub(reg.base)
                && let Some(dst) = reg.data.get_mut(off as usize..).and_then(<[_]>::first_chunk_mut::<N>)
            {
                *dst = bytes;
                return Ok(());
            }
        }
        self.write_sparse_emu(addr, bytes, pc)
    }

    #[inline(always)]
    fn emu_read<const N: usize>(&self, addr: u32, mem: &mut [u64; 3], virtual_ticks: &mut u64, sdram_ticks: u64) -> [u8; N] {
        if addr >= 0x8000_0000 {
            mem[0] += 1;
            *virtual_ticks = virtual_ticks.wrapping_add(sdram_ticks);
            let pg = ((addr - 0x8000_0000) >> 16) as usize;
            if pg < TLB_PAGES {
                let slot = self.sdram_tlb[pg];
                if slot < TLB_MULTI {
                    let reg = &self.sdram[slot as usize];
                    let off = addr.wrapping_sub(reg.base) as usize;
                    if addr >= reg.base
                        && let Some(bytes) = reg.data.get(off..).and_then(<[_]>::first_chunk::<N>)
                    {
                        return *bytes;
                    }
                    return self.read_sparse_emu(addr, *virtual_ticks);
                }
                if slot == TLB_NONE {
                    if let Some(bytes) = self.sparse.try_read_cached::<N>(addr) {
                        return bytes;
                    }
                    return self.read_sparse_emu(addr, *virtual_ticks);
                }
            }
            return self.read_sdram_slow(addr, *virtual_ticks);
        }
        let cpu_off = addr.wrapping_sub(CPU_SRAM_BASE) as usize;
        if cpu_off < CPU_SRAM_LEN {
            mem[2] += 1;
            if let Some(bytes) = self.cpu_sram.get(cpu_off..).and_then(<[_]>::first_chunk::<N>) {
                return *bytes;
            }
            return self.read_sparse_emu(addr, *virtual_ticks);
        }
        let work_off = addr.wrapping_sub(WORK_SRAM_BASE) as usize;
        if work_off < WORK_SRAM_LEN {
            mem[2] += 1;
            if let Some(bytes) = self.work_sram.get(work_off..).and_then(<[_]>::first_chunk::<N>) {
                return *bytes;
            }
            return self.read_sparse_emu(addr, *virtual_ticks);
        }
        if let Some(bytes) = self.rom_bytes::<N>(addr) {
            mem[1] += 1;
            return *bytes;
        }
        if addr >= self.rom_delta && (addr - self.rom_delta) < self.rom.len() as u32 {
            mem[1] += 1;
        }
        self.read_sparse_emu(addr, *virtual_ticks)
    }

    #[inline(always)]
    fn emu_write<const N: usize>(
        &mut self,
        addr: u32,
        bytes: [u8; N],
        mem: &mut [u64; 3],
        virtual_ticks: &mut u64,
        sdram_ticks: u64,
        pc: u32,
    ) -> Result<(), String> {
        if addr >= 0x8000_0000 {
            mem[0] += 1;
            *virtual_ticks = virtual_ticks.wrapping_add(sdram_ticks);
            let pg = ((addr - 0x8000_0000) >> 16) as usize;
            if pg < TLB_PAGES {
                let slot = self.sdram_tlb[pg];
                if slot < TLB_MULTI {
                    let reg = &mut self.sdram[slot as usize];
                    let off = addr.wrapping_sub(reg.base) as usize;
                    if addr >= reg.base
                        && let Some(dst) = reg.data.get_mut(off..).and_then(<[_]>::first_chunk_mut::<N>)
                    {
                        *dst = bytes;
                        return Ok(());
                    }
                    return self.write_sparse_emu(addr, bytes, pc);
                }
                if slot == TLB_NONE {
                    if self.sparse.try_write_cached(addr, bytes) {
                        return Ok(());
                    }
                    return self.write_sparse_emu(addr, bytes, pc);
                }
            }
            return self.write_sdram_slow(addr, bytes, pc);
        }
        let cpu_off = addr.wrapping_sub(CPU_SRAM_BASE) as usize;
        if cpu_off < CPU_SRAM_LEN {
            mem[2] += 1;
            if let Some(dst) = self.cpu_sram.get_mut(cpu_off..).and_then(<[_]>::first_chunk_mut::<N>) {
                *dst = bytes;
                return Ok(());
            }
            return self.write_sparse_emu(addr, bytes, pc);
        }
        let work_off = addr.wrapping_sub(WORK_SRAM_BASE) as usize;
        if work_off < WORK_SRAM_LEN {
            mem[2] += 1;
            if let Some(dst) = self.work_sram.get_mut(work_off..).and_then(<[_]>::first_chunk_mut::<N>) {
                *dst = bytes;
                return Ok(());
            }
            return self.write_sparse_emu(addr, bytes, pc);
        }
        if addr >= self.rom_delta && (addr - self.rom_delta) < self.rom.len() as u32 {
            mem[1] += 1;
        }
        self.write_sparse_emu(addr, bytes, pc)
    }

    pub fn run(&mut self, start_va: u32, max_steps: u64) -> Result<u64, String> {
        match (self.prof.is_some(), self.handler_bloom != 0) {
            (false, false) => self.run_loop::<false, false>(start_va, max_steps),
            (false, true) => self.run_loop::<false, true>(start_va, max_steps),
            (true, false) => self.run_loop::<true, false>(start_va, max_steps),
            (true, true) => self.run_loop::<true, true>(start_va, max_steps),
        }
    }

    #[inline(never)]
    fn run_loop<const PROF: bool, const HANDLERS: bool>(&mut self, start_va: u32, max_steps: u64) -> Result<u64, String> {
        let rom = self.rom;
        let rom_delta = self.rom_delta;
        let valid_rom_len = rom.len().min(((1u64 << 32) - rom_delta as u64) as usize);
        let valid_rom = &rom[..valid_rom_len];
        let mut pc = start_va;
        let mut r = self.r;
        let mut rp = RETURN;
        let mut mdh = self.mdh;
        let mut mdl = self.mdl;
        let (mut fl_n, mut fl_z, mut fl_v, mut fl_c) = self.flags;
        let mut mem = self.mem;
        let mut virtual_ticks = self.virtual_ticks;
        let sdram_ticks = if self.dchcr & 1 != 0 { 2 } else { 12 };
        let mut steps = 0u64;
        let mut delay_pc: Option<u32> = None;

        macro_rules! flush_state {
            () => {
                self.r = r;
                self.rp = rp;
                self.mdh = mdh;
                self.mdl = mdl;
                self.flags = (fl_n, fl_z, fl_v, fl_c);
                self.mem = mem;
                self.virtual_ticks = virtual_ticks;
            };
        }
        macro_rules! fetch_bytes {
            ($p:expr, $n:literal) => {{
                let off = ($p).wrapping_sub(rom_delta) as usize;
                if let Some(bytes) = valid_rom.get(off..).and_then(<[_]>::first_chunk::<$n>) {
                    *bytes
                } else {
                    self.fetch_slow::<$n>($p)
                }
            }};
        }
        macro_rules! check_red_zone {
            ($addr:expr, $is_write:expr) => {{
                let a: u32 = $addr;
                if r[15].wrapping_sub(a).wrapping_sub(1) < STACK_RED_ZONE && r[15] >= STACK_RED_ZONE {
                    flush_state!();
                    return Err(red_zone_err(a, r[15], pc.wrapping_sub(2), $is_write));
                }
                a
            }};
        }
        macro_rules! rd8 {
            ($addr:expr) => {
                self.emu_read::<1>($addr, &mut mem, &mut virtual_ticks, sdram_ticks)[0] as u32
            };
        }
        macro_rules! rd16 {
            ($addr:expr) => {
                u16::from_be_bytes(self.emu_read::<2>($addr, &mut mem, &mut virtual_ticks, sdram_ticks)) as u32
            };
        }
        macro_rules! rd32 {
            ($addr:expr) => {
                u32::from_be_bytes(self.emu_read::<4>($addr, &mut mem, &mut virtual_ticks, sdram_ticks))
            };
        }
        macro_rules! wr8 {
            ($addr:expr, $val:expr) => {
                if let Err(err) = self.emu_write($addr, [$val as u8], &mut mem, &mut virtual_ticks, sdram_ticks, pc.wrapping_sub(2)) {
                    flush_state!();
                    return Err(err);
                }
            };
        }
        macro_rules! wr16 {
            ($addr:expr, $val:expr) => {
                if let Err(err) = self.emu_write($addr, ($val as u16).to_be_bytes(), &mut mem, &mut virtual_ticks, sdram_ticks, pc.wrapping_sub(2)) {
                    flush_state!();
                    return Err(err);
                }
            };
        }
        macro_rules! wr32 {
            ($addr:expr, $val:expr) => {
                if let Err(err) = self.emu_write($addr, ($val as u32).to_be_bytes(), &mut mem, &mut virtual_ticks, sdram_ticks, pc.wrapping_sub(2)) {
                    flush_state!();
                    return Err(err);
                }
            };
        }
        macro_rules! set_nz {
            ($res:expr) => {{
                let res: u32 = $res;
                fl_n = (res as i32) < 0;
                fl_z = res == 0;
            }};
        }
        macro_rules! add {
            ($dst:expr, $src:expr) => {{
                let (dst, src) = ($dst, $src);
                let (res, carry) = u32::overflowing_add(dst, src);
                fl_c = carry;
                fl_v = (dst as i32).overflowing_add(src as i32).1;
                set_nz!(res);
                res
            }};
        }
        macro_rules! sub {
            ($dst:expr, $src:expr) => {{
                let (dst, src) = ($dst, $src);
                let (res, borrow) = u32::overflowing_sub(dst, src);
                fl_c = borrow;
                fl_v = (dst as i32).overflowing_sub(src as i32).1;
                set_nz!(res);
                res
            }};
        }

        while steps < max_steps {
            if pc == RETURN {
                flush_state!();
                return Ok(steps);
            }
            if HANDLERS
                && (self.handler_bloom >> ((pc >> 1) & 63)) & 1 != 0
                && let Some(idx) = self.handlers.iter().position(|(a, _)| *a == pc)
                && let Some(mut h) = self.handlers[idx].1.take()
            {
                flush_state!();
                let next_pc = h(self);
                self.handlers[idx].1 = Some(h);
                r = self.r;
                rp = self.rp;
                mdh = self.mdh;
                mdl = self.mdl;
                (fl_n, fl_z, fl_v, fl_c) = self.flags;
                mem = self.mem;
                virtual_ticks = self.virtual_ticks;
                pc = next_pc;
                continue;
            }
            if PROF
                && let Some((base, counts)) = &mut self.prof
                && let Some(c) = counts.get_mut((pc.wrapping_sub(*base) / 2) as usize)
            {
                *c += 1;
            }
            let op = u16::from_be_bytes(fetch_bytes!(pc, 2));
            pc = pc.wrapping_add(2);
            steps += 1;
            virtual_ticks = virtual_ticks.wrapping_add(1);

            let in_delay = delay_pc.take();
            let hi8 = (op >> 8) as u8;
            let lo8 = op as u8;
            let n1 = ((op >> 4) & 0xF) as usize;
            let n0 = (op & 0xF) as usize;
            if in_delay.is_some() && is_illegal_delay_slot_op(op) {
                flush_state!();
                return Err(format!("illegal FR80 delay-slot op 0x{:04X} @ 0x{:06X}", op, pc.wrapping_sub(2)));
            }

            match hi8 {
                0x00 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]) & !3, false);
                    r[n0] = rd32!(a);
                }
                0x01 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]) & !1, false);
                    r[n0] = rd16!(a);
                }
                0x02 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]), false);
                    r[n0] = rd8!(a);
                }
                0x03 => {
                    let a = r[15].wrapping_add((n1 as u32) * 4);
                    r[n0] = rd32!(a);
                }
                0x04 => {
                    let a = check_red_zone!(r[n1] & !3, false);
                    r[n0] = rd32!(a);
                }
                0x05 => {
                    let a = check_red_zone!(r[n1] & !1, false);
                    r[n0] = rd16!(a);
                }
                0x06 => {
                    let a = check_red_zone!(r[n1], false);
                    r[n0] = rd8!(a);
                }
                0x07 if n1 == 0 => {
                    let a = r[15];
                    r[15] = r[15].wrapping_add(4);
                    r[n0] = rd32!(a);
                }
                0x07 if n1 == 8 && n0 == 1 => {
                    let a = r[15];
                    rp = rd32!(a);
                    r[15] = r[15].wrapping_add(4);
                }
                0x0F => {
                    let a = r[15].wrapping_sub(4);
                    wr32!(a, r[14]);
                    r[14] = a;
                    r[15] = r[15].wrapping_sub((lo8 as u32) * 4);
                }
                0x10 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]) & !3, true);
                    wr32!(a, r[n0]);
                }
                0x11 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]) & !1, true);
                    wr16!(a, r[n0]);
                }
                0x12 => {
                    let a = check_red_zone!(r[n1].wrapping_add(r[13]), true);
                    wr8!(a, r[n0]);
                }
                0x13 => {
                    let a = r[15].wrapping_add((n1 as u32) * 4);
                    wr32!(a, r[n0]);
                }
                0x14 => {
                    let a = check_red_zone!(r[n1] & !3, true);
                    wr32!(a, r[n0]);
                }
                0x15 => {
                    let a = check_red_zone!(r[n1] & !1, true);
                    wr16!(a, r[n0]);
                }
                0x16 => {
                    let a = check_red_zone!(r[n1], true);
                    wr8!(a, r[n0]);
                }
                0x17 if n1 == 0 => {
                    let val = r[n0];
                    r[15] = r[15].wrapping_sub(4);
                    wr32!(r[15], val);
                }
                0x17 if n1 == 8 && n0 == 1 => {
                    r[15] = r[15].wrapping_sub(4);
                    wr32!(r[15], rp);
                }
                0x20..=0x2F => {
                    let d = (((op >> 4) as u8 as i8) as i32) * 4;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), false);
                    r[n0] = rd32!(a);
                }
                0x30..=0x3F => {
                    let d = (((op >> 4) as u8 as i8) as i32) * 4;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), true);
                    wr32!(a, r[n0]);
                }
                0x40..=0x4F => {
                    let d = (((op >> 4) as u8 as i8) as i32) * 2;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), false);
                    r[n0] = rd16!(a);
                }
                0x50..=0x5F => {
                    let d = (((op >> 4) as u8 as i8) as i32) * 2;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), true);
                    wr16!(a, r[n0]);
                }
                0x60..=0x6F => {
                    let d = ((op >> 4) as u8 as i8) as i32;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), false);
                    r[n0] = rd8!(a);
                }
                0x70..=0x7F => {
                    let d = ((op >> 4) as u8 as i8) as i32;
                    let a = check_red_zone!(r[14].wrapping_add(d as u32), true);
                    wr8!(a, r[n0]);
                }
                0x1F if op == 0x1F40 => {
                    if r[12] != 0xFFFF_FFAB {
                        flush_state!();
                        return Err(format!("unsupported REALOS syscall {:#X} @ 0x{:06X}", r[12], pc.wrapping_sub(2)));
                    }
                    // dly_tsk(ticks): there is one emulated task, so only virtual time advances.
                    virtual_ticks = virtual_ticks.wrapping_add(u64::from(r[4]));
                }
                0x82 => {
                    r[n0] &= r[n1];
                    set_nz!(r[n0]);
                }
                0x84 | 0x85 => {
                    let a = r[n0];
                    let old = if hi8 == 0x84 { rd32!(a) } else { rd16!(a) };
                    let value = old & r[n1];
                    if hi8 == 0x84 { wr32!(a, value) } else { wr16!(a, value) }
                    set_nz!(value);
                }
                0x83 => {
                    fl_c &= lo8 & 0x01 != 0;
                    fl_v &= lo8 & 0x02 != 0;
                    fl_z &= lo8 & 0x04 != 0;
                    fl_n &= lo8 & 0x08 != 0;
                    if lo8 & 0x10 == 0 {
                        self.irq_enabled = false;
                    }
                }
                0x87 => {
                    self.ilm = lo8 & 0x1F;
                }
                0x8B => r[n0] = r[n1],
                0x8C | 0x8D => {
                    // FR80 LDM0/LDM1 use bit-reversed register masks relative to STM0/STM1: bit i -> r[base + i]
                    let base = if hi8 == 0x8C { 0 } else { 8 };
                    for i in 0..8usize {
                        if lo8 & (1 << i) != 0 {
                            let a = r[15];
                            r[base + i] = rd32!(a);
                            r[15] = r[15].wrapping_add(4);
                        }
                    }
                }
                0x8E | 0x8F => {
                    let base = if hi8 == 0x8E { 0 } else { 8 };
                    for i in (0..8usize).rev() {
                        if lo8 & (1 << (7 - i)) != 0 {
                            let val = r[base + i];
                            r[15] = r[15].wrapping_sub(4);
                            wr32!(r[15], val);
                        }
                    }
                }
                0x92 => {
                    r[n0] |= r[n1];
                    set_nz!(r[n0]);
                }
                0x94 | 0x95 => {
                    let a = r[n0];
                    let old = if hi8 == 0x94 { rd32!(a) } else { rd16!(a) };
                    let value = old | r[n1];
                    if hi8 == 0x94 { wr32!(a, value) } else { wr16!(a, value) }
                    set_nz!(value);
                }
                0x93 => {
                    fl_c |= lo8 & 0x01 != 0;
                    fl_v |= lo8 & 0x02 != 0;
                    fl_z |= lo8 & 0x04 != 0;
                    fl_n |= lo8 & 0x08 != 0;
                    if lo8 & 0x10 != 0 {
                        self.irq_enabled = true;
                    }
                }
                0x97 => match n1 {
                    0x0 => pc = r[n0],
                    0x1 => {
                        rp = pc;
                        pc = r[n0];
                    }
                    0x2 if n0 == 0 => pc = rp,
                    0x8 => r[n0] = (r[n0] as u8 as i8 as i32) as u32,
                    0x9 => r[n0] &= 0xFF,
                    0xA => r[n0] = (r[n0] as u16 as i16 as i32) as u32,
                    0xB => r[n0] &= 0xFFFF,
                    _ => {
                        flush_state!();
                        return Err(format!("unsupported FR80 op 0x{:04X} @ 0x{:06X}", op, pc.wrapping_sub(2)));
                    }
                },
                0x9A => {
                    r[n0] ^= r[n1];
                    set_nz!(r[n0]);
                }
                0x9B => {
                    r[n0] = ((n1 as u32) << 16) | (u16::from_be_bytes(fetch_bytes!(pc, 2)) as u32);
                    pc = pc.wrapping_add(2);
                }
                0x9F if n1 == 0 => delay_pc = Some(r[n0]),
                0x9F if n1 == 1 => {
                    rp = pc.wrapping_add(2);
                    delay_pc = Some(r[n0]);
                }
                0x9F if op == 0x9F20 => delay_pc = Some(rp),
                0x9F if n1 == 8 => {
                    r[n0] = u32::from_be_bytes(fetch_bytes!(pc, 4));
                    pc = pc.wrapping_add(4);
                }
                0x9F if op == 0x9F90 => {
                    r[15] = r[14];
                    r[14] = rd32!(r[15]);
                    r[15] = r[15].wrapping_add(4);
                }
                0x9F if op == 0x9FA0 => {}
                0xA0 => r[n0] = r[n0].wrapping_add(n1 as u32),
                0xA1 => r[n0] = r[n0].wrapping_add(n1 as u32 | 0xFFFF_FFF0),
                0xA2 => r[n0] = r[n0].wrapping_add(r[n1]),
                0xA3 => {
                    let d = (lo8 as i8 as i32) * 4;
                    r[15] = r[15].wrapping_add(d as u32);
                }
                0xA4 => r[n0] = add!(r[n0], n1 as u32),
                0xA5 => r[n0] = add!(r[n0], n1 as u32 | 0xFFFF_FFF0),
                0xA6 => r[n0] = add!(r[n0], r[n1]),
                0xA8 => { sub!(r[n0], n1 as u32); }
                0xAA => { sub!(r[n0], r[n1]); }
                0xAC => r[n0] = sub!(r[n0], r[n1]),
                0xAB => {
                    let prod = (r[n0] as u64) * (r[n1] as u64);
                    mdh = (prod >> 32) as u32;
                    mdl = prod as u32;
                    fl_n = (mdl as i32) < 0;
                    fl_z = prod == 0;
                    fl_v = mdh != 0;
                }
                0xAF => {
                    let prod = r[n0] as i32 as i64 * r[n1] as i32 as i64;
                    mdh = ((prod as u64) >> 32) as u32;
                    mdl = prod as u32;
                    fl_n = (mdl as i32) < 0;
                    fl_z = prod == 0;
                    fl_v = prod != mdl as i32 as i64;
                }
                0xB0 | 0xB1 | 0xB8 | 0xB9 => {
                    let amount = n1 as u32 + u32::from(hi8 & 1) * 16;
                    let old = r[n0];
                    r[n0] = if hi8 & 8 == 0 { old >> amount } else { ((old as i32) >> amount) as u32 };
                    fl_c = amount != 0 && old.wrapping_shr(amount.wrapping_sub(1)) & 1 != 0;
                    set_nz!(r[n0]);
                }
                0xB4 | 0xB5 => {
                    let amount = n1 as u32 + u32::from(hi8 & 1) * 16;
                    let old = r[n0];
                    r[n0] = old << amount;
                    fl_c = amount != 0 && old.wrapping_shr(32 - amount) & 1 != 0;
                    set_nz!(r[n0]);
                }
                0xB7 if n1 == 4 => r[n0] = mdh,
                0xB7 if n1 == 5 => r[n0] = mdl,
                0xBB => {
                    // muluh rj, ri: unsigned 16x16->32 into mdl; updates n, z and preserves v, c
                    mdl = (r[n0] as u16 as u32) * (r[n1] as u16 as u32);
                    set_nz!(mdl);
                }
                0xBF => {
                    // mulh rj, ri: signed 16x16->32 into mdl; updates n, z and preserves v, c
                    mdl = ((r[n0] as i16 as i32) * (r[n1] as i16 as i32)) as u32;
                    set_nz!(mdl);
                }
                0xC0..=0xCF => r[n0] = ((op >> 4) & 0xFF) as u32,
                0xD0..=0xDF => {
                    let disp = ((((op & 0x7FF) as i32) << 21) >> 21) * 2;
                    let tgt = pc.wrapping_add(disp as u32);
                    if hi8 >= 0xD8 {
                        rp = pc.wrapping_add(2);
                        delay_pc = Some(tgt);
                    } else {
                        rp = pc;
                        pc = tgt;
                    }
                }
                0xE0..=0xFF => {
                    let take = match hi8 & 0xF {
                        0x0 => true,
                        0x2 => fl_z,
                        0x3 => !fl_z,
                        0x4 => fl_c,
                        0x5 => !fl_c,
                        0xA => fl_n ^ fl_v,
                        0xB => !(fl_n ^ fl_v),
                        0xC => fl_z || (fl_n ^ fl_v),
                        0xD => !fl_z && !(fl_n ^ fl_v),
                        0xE => fl_c || fl_z,
                        0xF => !fl_c && !fl_z,
                        _ => {
                            flush_state!();
                            return Err(format!("unsupported Bcc 0x{:04X} @ 0x{:06X}", op, pc.wrapping_sub(2)));
                        }
                    };
                    if take {
                        let disp = (lo8 as i8 as i32) * 2;
                        let tgt = pc.wrapping_add(disp as u32);
                        if hi8 >= 0xF0 {
                            delay_pc = Some(tgt);
                        } else {
                            pc = tgt;
                        }
                    } else if hi8 >= 0xF0 {
                        // still enforce delay-slot legality when a delayed branch is not taken
                        delay_pc = Some(pc.wrapping_add(2));
                    }
                }
                _ => {
                    flush_state!();
                    return Err(format!("unsupported FR80 op 0x{:04X} @ 0x{:06X}", op, pc.wrapping_sub(2)));
                }
            }
            if let Some(tgt) = in_delay {
                pc = tgt;
            }
        }
        flush_state!();
        Err(format!("FR80 step limit ({}) reached @ 0x{:06X}", max_steps, pc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_updates_nzvc() {
        for (op, dst, src, result, expected) in [
            (0xA410u16, 0xFFFF_FFFF, 0, 0, (false, true, false, true)), // ADD #1
            (0xA5F0, 0x8000_0000, 0, 0x7FFF_FFFF, (false, false, true, true)), // ADD2 #-1
            (0xA610, 0x7FFF_FFFF, 1, 0x8000_0000, (true, false, true, false)), // ADD R1
            (0xAC10, 0, 1, 0xFFFF_FFFF, (true, false, false, true)), // SUB R1
            (0xAA10, 0, 1, 0, (true, false, false, true)), // CMP R1
        ] {
            let [a, b] = op.to_be_bytes();
            let rom = [a, b, 0x97, 0x20];
            let mut e = Emulator::new(&rom, 0);
            e.r[..2].copy_from_slice(&[dst, src]);
            e.run(0, 3).unwrap();
            assert_eq!((e.r[0], e.flags), (result, expected), "{op:04x}");
        }
    }

    #[test]
    fn logical_ops_preserve_vc_and_set_nz() {
        for (op, src, result) in [(0x82, 0, 0), (0x92, 0, 0x8000_0000), (0x9A, 0x8000_0000, 0)] {
            let rom = [op, 0x10, 0x97, 0x20];
            let mut e = Emulator::new(&rom, 0);
            e.r[..2].copy_from_slice(&[0x8000_0000, src]);
            e.flags = (false, false, true, true);
            e.run(0, 3).unwrap();
            assert_eq!((e.r[0], e.flags), (result, (result != 0, result == 0, true, true)));
        }
    }

    #[test]
    fn immediate_shifts_set_nzc_preserving_v() {
        for (op, lo, dst, result, carry) in [
            (0xB4, 0, 0x8000_0000, 0x8000_0000, false), // LSL #0 clears C
            (0xB4, 0x10, 0x8000_0000, 0, true), // LSL #1
            (0xB1, 0, 0x0000_8000, 0, true), // LSR2 #16
            (0xB9, 0xF0, 0xC000_0000, 0xFFFF_FFFF, true), // ASR2 #31
        ] {
            let rom = [op, lo, 0x97, 0x20];
            let mut e = Emulator::new(&rom, 0);
            e.r[0] = dst;
            e.flags = (false, false, true, true);
            e.run(0, 3).unwrap();
            assert_eq!((e.r[0], e.flags), (result, ((result as i32) < 0, result == 0, true, carry)));
        }
    }

    #[test]
    fn mul_flags_distinguish_low_word_from_full_product() {
        let rom = [0xAF, 0x10, 0x97, 0x20]; // mul r1, r0; ret
        let mut e = Emulator::new(&rom, 0);
        e.r[..2].copy_from_slice(&[0x8000_0000, 2]);
        e.flags = (true, true, false, true);
        e.run(0, 3).unwrap();
        assert_eq!((e.mdl, e.flags), (0, (false, false, true, true)));
    }

    #[test]
    fn enter_immediate_includes_saved_frame_pointer() {
        let rom = [0x0F, 0x04, 0x8B, 0xF0, 0x9F, 0x90, 0x97, 0x20]; // enter #16; mov sp,r0; leave; ret
        let mut e = Emulator::new(&rom, 0);
        e.r[14..].copy_from_slice(&[0x1234, 0x8000_0020]);
        e.run(0, 5).unwrap();
        assert_eq!(e.r[0], 0x8000_0010);
        assert_eq!(e.r32(0x8000_001C), 0x1234);
        assert_eq!(e.r[14..], [0x1234, 0x8000_0020]);
    }

    #[test]
    fn push_and_pop_sp_use_original_source_and_loaded_destination() {
        let rom = [0x17, 0x0F, 0x07, 0x0F, 0x97, 0x20]; // st sp,@-sp; ld @sp+,sp; ret
        let mut e = Emulator::new(&rom, 0);
        e.r[15] = 0x8000_0020;
        e.run(0, 4).unwrap();
        assert_eq!(e.r32(0x8000_001C), 0x8000_0020);
        assert_eq!(e.r[15], 0x8000_0020);
    }

    #[test]
    fn fetch_and_data_access_counters() {
        const ROM: u32 = 0x0003_BF80;
        const RAM: u32 = 0x8000_0000;
        let rom = [
            0x9F, 0x81, 0x00, 0x03, 0xBF, 0x90, // ldi:32 #ROM+16, r1
            0x04, 0x10, // ld @r1, r0
            0x14, 0x20, // st r0, @r2
            0x04, 0x23, // ld @r2, r3
            0x9F, 0xA0, // nop (or handled)
            0x97, 0x20, // ret
            0x12, 0x34, 0x56, 0x78,
        ];
        for profile in [false, true] {
            for handler in [false, true] {
                let mut emu = Emulator::new(&rom, ROM);
                emu.r[2] = RAM;
                emu.map_sdram(RAM, 4);
                if profile {
                    emu.prof = Some((ROM, vec![0; 10]));
                }
                if handler {
                    emu.set_handler(ROM + 12, |e| {
                        assert_eq!(e.mem, [2, 1, 0]);
                        ROM + 14
                    });
                }
                assert_eq!(emu.run(ROM, 8).unwrap(), if handler { 5 } else { 6 });
                assert_eq!(emu.mem, [2, 1, 0]);
                assert_eq!(emu.r[3], 0x1234_5678);
                if let Some((_, hits)) = emu.prof {
                    assert_eq!(hits, [1, 0, 0, 1, 1, 1, u64::from(!handler), 1, 0, 0]);
                }
            }
        }
    }

    #[test]
    fn mapped_edges_and_fetch_priority() {
        const BASE: u32 = 0x8000_0000;
        let mut emu = Emulator::new(&[0x97, 0x20], BASE);
        emu.map_sdram(BASE, 4);
        emu.w32(BASE, 0xFFFF_FF12);
        assert_eq!(emu.r16(BASE), 0xFFFF); // Data reads prefer SDRAM.
        assert_eq!(emu.run(BASE, 2).unwrap(), 1); // Fetch prefers ROM.

        // An access straddling a region end goes entirely to sparse memory.
        emu.w32(BASE + 3, 0xABCD_EF01);
        assert_eq!(emu.r32(BASE + 3), 0xABCD_EF01);
        assert_eq!(emu.r8(BASE + 3), 0x12);
        assert_eq!(emu.r8(BASE + 4), 0xCD);
    }
    #[test]
    fn sram_regions_and_dchcr_tmr0_ccr_opcodes() {
        // andccr #0xEF ; stb r1, @r2 (DCHCR=0) ; lduh @r3 (TMR0) ; ld @r4 (SDRAM) ; ld @r5 (CPU SRAM) ; ld @r6 (WORK SRAM) ; lduh @r3 (TMR0) ; orccr #0x10 ; ret
        let rom = [
            0x83, 0xEF, // andccr #0xEF (mask IRQs)
            0x16, 0x21, // stb r1, @r2 (DCHCR = 0)
            0x05, 0x37, // lduh @r3, r7 (TMR0 before)
            0x04, 0x48, // ld @r4, r8 (SDRAM)
            0x04, 0x59, // ld @r5, r9 (CPU SRAM)
            0x04, 0x6A, // ld @r6, r10 (WORK SRAM)
            0x05, 0x3B, // lduh @r3, r11 (TMR0 after)
            0x93, 0x10, // orccr #0x10 (restore IRQs)
            0x97, 0x20, // ret
        ];
        let mut e = Emulator::new(&rom, 0);
        e.map_sdram(0x8000_0000, 16);
        e.w32(0x8000_0000, 0xAABB_CCDD);
        e.w32(CPU_SRAM_BASE + 0xF40, 0x1122_3344);
        e.w32(WORK_SRAM_BASE + 0x9D00, 0x5566_7788);
        e.r[1] = 0x00;
        e.r[2] = SFR_DCHCR;
        e.r[3] = SFR_TMR0;
        e.r[4] = 0x8000_0000;
        e.r[5] = CPU_SRAM_BASE + 0xF40;
        e.r[6] = WORK_SRAM_BASE + 0x9D00;
        e.run(0, 32).unwrap();
        assert!(e.irq_enabled, "orccr #0x10 must restore IRQ enable");
        assert_eq!(e.dchcr, 0);
        assert_eq!((e.r[8], e.r[9], e.r[10]), (0xAABB_CCDD, 0x1122_3344, 0x5566_7788));
        assert_eq!(e.mem, [1, 0, 2], "1 SDRAM + 0 NOR + 2 SRAM (MMIO excluded)");
        let dt = (e.r[7] as i32 - e.r[11] as i32).rem_euclid((TMR0_RELOAD + 1) as i32);
        assert!(dt >= 14, "uncached SDRAM read must cost >=14 ticks, got {dt}");
    }

    #[test]
    fn stm_ldm_matches_stock_rom_bit_reversed_masks() {
        // Real stock M5 pairs: STM0 0x8E0E (r4..r6) <-> LDM0 0x8C70; STM1 0x8FC0 (r8..r9) <-> LDM1 0x8D03
        let rom = [
            0x8E, 0x0E, // stm0 (r4, r5, r6)
            0x8F, 0xC0, // stm1 (r8, r9)
            0xC0, 0x04, // ldi:8 #0, r4 (clobber)
            0xC0, 0x05, // ldi:8 #0, r5
            0xC0, 0x06, // ldi:8 #0, r6
            0xC0, 0x08, // ldi:8 #0, r8
            0xC0, 0x09, // ldi:8 #0, r9
            0x8D, 0x03, // ldm1 (r8, r9)
            0x8C, 0x70, // ldm0 (r4, r5, r6)
            0x97, 0x20, // ret
        ];
        let mut e = Emulator::new(&rom, 0);
        e.map_sdram(0x8000_0000, 64);
        e.r[15] = 0x8000_0040;
        e.r[4] = 0x4444_0004;
        e.r[5] = 0x5555_0005;
        e.r[6] = 0x6666_0006;
        e.r[7] = 0x7777_0007;
        e.r[8] = 0x8888_0008;
        e.r[9] = 0x9999_0009;
        e.r[14] = 0xEEEE_000E;
        e.run(0, 32).unwrap();
        assert_eq!(e.r[15], 0x8000_0040);
        assert_eq!(e.r[4], 0x4444_0004);
        assert_eq!(e.r[5], 0x5555_0005);
        assert_eq!(e.r[6], 0x6666_0006);
        assert_eq!(e.r[7], 0x7777_0007, "untouched r7 must not be overwritten");
        assert_eq!(e.r[8], 0x8888_0008);
        assert_eq!(e.r[9], 0x9999_0009);
        assert_eq!(e.r[14], 0xEEEE_000E, "untouched r14 must not be overwritten by LDM1 0x8D03");
    }

    #[test]
    fn dchcr_nonzero_write_traps_immediately() {
        // stb, sth overlapping 0x03E3, and st overlapping 0x03E3 with non-zero byte must trap
        let cases: [([u8; 4], u32, u32); 4] = [
            ([0x16, 0x21, 0x97, 0x20], SFR_DCHCR, 0x01), // stb ENAB
            ([0x16, 0x21, 0x97, 0x20], SFR_DCHCR, 0x02), // stb FLSH
            ([0x15, 0x21, 0x97, 0x20], 0x0000_03E2, 0x0001), // sth overlapping 0x03E3
            ([0x14, 0x21, 0x97, 0x20], 0x0000_03E0, 0x4700_0001), // st overlapping 0x03E3
        ];
        for (rom, addr, val) in cases {
            let mut e = Emulator::new(&rom, 0);
            e.r[1] = val;
            e.r[2] = addr;
            let err = e.run(0, 8).unwrap_err();
            assert!(err.contains("5.4.6"), "missing §5.4.6 reference: {err}");
            assert!(err.contains("0x0000_8000"), "missing REALOS RAM address: {err}");
        }
        // writing zero to DCHCR via word store at 0x03E0 (CARR=0x47, DCHCR=0x00) is legal
        let rom = [0x14, 0x21, 0x97, 0x20];
        let mut e = Emulator::new(&rom, 0);
        e.r[1] = 0x4700_0000;
        e.r[2] = 0x0000_03E0;
        e.run(0, 8).unwrap();
        assert_eq!(e.dchcr, 0);
    }

    #[test]
    fn nor_flash_write_traps_immediately() {
        // stb, sth, st (direct and @(r13, r2) indexed) targeting NOR Flash (0x0040_0000..0x0080_0000) must trap
        let cases: [([u8; 4], u32); 7] = [
            ([0x16, 0x21, 0x97, 0x20], NOR_FLASH_BASE),          // stb at NOR start
            ([0x16, 0x21, 0x97, 0x20], NOR_FLASH_END - 1),       // stb at NOR last byte
            ([0x15, 0x21, 0x97, 0x20], NOR_FLASH_END - 2),       // sth at NOR last halfword
            ([0x15, 0x21, 0x97, 0x20], 0x0075_1A2A),             // sth inside M5 code region
            ([0x14, 0x21, 0x97, 0x20], 0x0075_1A2A),             // st reproducing historical grain_fast r12 clobber
            ([0x14, 0x21, 0x97, 0x20], NOR_FLASH_END - 4),       // st at NOR last word
            ([0x10, 0x21, 0x97, 0x20], NOR_FLASH_BASE),          // st r1, @(r13, r2) indexed into NOR
        ];
        for (rom, addr) in cases {
            let mut e = Emulator::new(&rom, 0);
            e.r[1] = 0xDEAD_BEEF;
            e.r[2] = addr;
            let err = e.run(0, 8).unwrap_err();
            assert!(err.contains("NOR Flash"), "expected NOR Flash trap for {addr:#010x}: {err}");
        }
        // writes just outside NOR Flash (0x003F_FFFC and 0x0080_0000) do not trigger NOR trap
        for addr in [NOR_FLASH_BASE - 4, NOR_FLASH_END] {
            let rom = [0x14, 0x21, 0x97, 0x20];
            let mut e = Emulator::new(&rom, 0);
            e.r[1] = 0x1234_5678;
            e.r[2] = addr;
            e.run(0, 8).unwrap();
        }
    }

    #[test]
    fn delay_slot_legality_traps_in_emulator() {
        // bra:d +2 followed by illegal delay-slot opcodes
        for illegal in [
            0x0F04u16, // enter #16
            0x9F90,    // leave
            0x1F40,    // int #0x40
            0x9730,    // reti
            0x9F30,    // inte
            0x9760,    // div1 r0 (step)
            0x9FC0,    // copop
            0x9B00,    // ldi:20
            0x9F80,    // ldi:32
            0xAF10,    // mul
            0xBF10,    // mulh
            0xBB10,    // muluh
            0xE000,    // bra
            0x9720,    // ret
        ] {
            let [hi, lo] = illegal.to_be_bytes();
            let rom = [0xF0, 0x01, hi, lo, 0x97, 0x20, 0x97, 0x20];
            let mut e = Emulator::new(&rom, 0);
            let err = e.run(0, 8).unwrap_err();
            assert!(err.contains("illegal FR80 delay-slot"), "op {illegal:04x}: {err}");
        }
        // also traps when conditional :d branch is not taken
        let rom = [0xF2, 0x01, 0x9F, 0x90, 0x97, 0x20]; // beq:d (Z=0, not taken) + leave
        let mut e = Emulator::new(&rom, 0);
        assert!(e.run(0, 8).unwrap_err().contains("illegal FR80 delay-slot"));
    }

    #[test]
    fn stack_red_zone_traps_enter72_bug_and_allows_work_sram_verts() {
        // reproduces historical neg.fr80 bug: enter #72 leaves r15 = r14 - 68, so st r0, @(r14, #-72) writes @(r15, #-4)
        let buggy_rom = [
            0x0F, 0x12, // enter #72 (0x12 * 4 = 72 -> r14 = sp-4, r15 = sp-72 = r14-68)
            0x3E, 0xE0, // st r0, @(r14, #-72) (-72/4 = -18 = 0xEE -> 0x3E, 0xE0)
            0x9F, 0x90, // leave
            0x97, 0x20, // ret
        ];
        let mut e = Emulator::new(&buggy_rom, 0);
        e.r[15] = 0x6A01_CC64; // real T06 Work SRAM stack top
        let err = e.run(0, 8).unwrap_err();
        assert!(err.contains("red-zone"), "expected red-zone trap: {err}");

        // fixed enter #76 places @(r14, #-72) at @r15 (0 B below SP) and passes cleanly
        let fixed_rom = [
            0x0F, 0x13, // enter #76 (r15 = r14 - 72)
            0x3E, 0xE0, // st r0, @(r14, #-72)
            0x2E, 0xE1, // ld @(r14, #-72), r1
            0x04, 0x23, // ld @r2, r3 (SCRATCH_SAK_VERTS_SRAM top @ 0x6A01_C804, >= 364 B below SP)
            0x9F, 0x90, // leave
            0x97, 0x20, // ret
        ];
        let mut e = Emulator::new(&fixed_rom, 0);
        e.r[0] = 0xCAFE_BABE;
        e.r[2] = 0x6A01_C804;
        e.r[15] = 0x6A01_C9C0; // after enter #76: r15 = 0x6A01_C974, 368 B above 0x6A01_C804
        e.w32(0x6A01_C804, 0x1357_2468);
        e.run(0, 16).unwrap();
        assert_eq!(e.r[1], 0xCAFE_BABE);
        assert_eq!(e.r[3], 0x1357_2468);
    }

    #[test]
    fn mulh_and_muluh_match_cm71_00101_5e_examples_and_flags() {
        // per CM71-00101-5E pp. 124-127: 16x16->32 into mdl, updates N & Z, preserves V & C, ignores upper 16 bits
        let cases = [
            // manual p.125 example: mulh r2, r3 with 0xFEDC_BA98 * 0x0123_4567 -> 0xED2F_0B28 (N=1, Z=0)
            (0xBFu8, 0x0123_4567u32, 0xFEDC_BA98u32, 0xED2F_0B28u32, (true, false, true, false)),
            // manual p.127 example: muluh r2, r3 with 0xFEDC_BA98 * 0x0123_4567 -> 0x3296_0B28 (N=0, Z=0)
            (0xBB, 0x0123_4567, 0xFEDC_BA98, 0x3296_0B28, (false, false, true, false)),
            // signed min * signed min: (-32768) * (-32768) = +0x4000_0000 (N=0, Z=0, V/C preserved)
            (0xBF, 0xFFFF_8000, 0x1234_8000, 0x4000_0000, (false, false, false, true)),
            // unsigned max * unsigned max: 0xFFFF * 0xFFFF = 0xFFFE_0001 (N=1 because MDL bit 31 is 1!)
            (0xBB, 0x0000_FFFF, 0xABCD_FFFF, 0xFFFE_0001, (true, false, false, true)),
            // signed zero with non-zero upper 16 bits -> MDL=0 (N=0, Z=1, V/C preserved)
            (0xBF, 0xFFFF_0000, 0x1234_5678, 0, (false, true, true, true)),
            // unsigned zero with non-zero upper 16 bits -> MDL=0 (N=0, Z=1, V/C preserved)
            (0xBB, 0xFFFF_0000, 0x1234_5678, 0, (false, true, false, false)),
            // signed negative * positive: (-1) * 1 = -1 (N=1, Z=0)
            (0xBF, 0x0000_FFFF, 0x0000_0001, 0xFFFF_FFFF, (true, false, true, true)),
            // unsigned 0xFFFF * 1 = 0x0000_FFFF (N=0, Z=0)
            (0xBB, 0x0000_FFFF, 0x0000_0001, 0x0000_FFFF, (false, false, true, true)),
        ];
        for (op, ri, rj, expected_mdl, expected_flags) in cases {
            let rom = [op, 0x10, 0x97, 0x20]; // mul[u]h r1, r0; ret
            let mut e = Emulator::new(&rom, 0);
            e.r[0] = ri;
            e.r[1] = rj;
            // seed inverted N/Z and chosen V/C to verify V/C preservation and N/Z update
            e.flags = (!expected_flags.0, !expected_flags.1, expected_flags.2, expected_flags.3);
            e.run(0, 4).unwrap();
            assert_eq!((e.mdl, e.flags), (expected_mdl, expected_flags), "op={op:02x} ri={ri:08x} rj={rj:08x}");
        }
    }

    #[test]
    fn mulh_muluh_addn_and_delayed_branches() {
        use super::super::asm::assemble_file;
        let _ = assemble_file;
        // test mulh (-3 * 5 = -15), muluh (0xFFFF * 2 = 0x1FFFE), addn preserves flags,
        // call:d + ret:d + bne:d delay slot execution
        let rom = [
            0x17, 0x81, // st rp, @-r15
            0xBF, 0x10, // mulh r1, r0 -> mdl = -15
            0xB7, 0x52, // mov mdl, r2
            0xBB, 0x34, // muluh r3, r4 -> mdl = 0x1FFFE
            0xB7, 0x55, // mov mdl, r5
            0xA8, 0x06, // cmp #0, r6 (Z=1 when r6==0)
            0xA0, 0x16, // addn #1, r6 (r6=1, Z stays 1!)
            0xF2, 0x02, // beq:d +4 (taken because Z stayed 1!)
            0xA0, 0x26, // [delay slot] addn #2, r6 -> r6=3
            0xA0, 0x86, // [skipped] addn #8, r6
            0xD8, 0x03, // call:d +6 (rp = pc+4 = after delay slot)
            0xA0, 0x46, // [delay slot] addn #4, r6 -> r6=7
            0x07, 0x81, // ld @r15+, rp
            0x97, 0x20, // ret (exit!)
            // callee @ +28:
            0x9F, 0x20, // ret:d
            0xA0, 0x86, // [delay slot] addn #8, r6 -> r6=15
        ];
        let mut e = Emulator::new(&rom, 0);
        e.map_sdram(0x8000_0000, 64);
        e.r[15] = 0x8000_0040;
        e.r[0] = 0x1234_FFFD; // low16 = -3
        e.r[1] = 0x5678_0005; // low16 = 5
        e.r[3] = 0xABCD_FFFF; // low16 = 65535
        e.r[4] = 0x9999_0002; // low16 = 2
        e.r[6] = 0;
        e.run(0, 32).unwrap();
        assert_eq!(e.r[2] as i32, -15);
        assert_eq!(e.r[5], 0x1_FFFE);
        assert_eq!(e.r[6], 15);
    }

    #[test]
    fn atomic_halfword_rmw_and_dly_tsk_match_stock_afn_sequence() {
        let rom = [
            0x85, 0x10, // andh r1,@r0
            0x9B, 0x01, 0x80, 0x00, // ldi:20 #0x8000,r1
            0x95, 0x10, // orh r1,@r0
            0x1F, 0x40, // int #0x40, r12=dly_tsk
            0x97, 0x20,
        ];
        let mut e = Emulator::new(&rom, 0);
        e.w16(0x5000_000A, 0xF35F);
        e.r[0] = 0x5000_000A;
        e.r[1] = 0xFFFF_7FFF;
        e.r[4] = 10;
        e.r[12] = 0xFFFF_FFAB;
        assert_eq!(e.run(0, 8).unwrap(), 5);
        assert_eq!(e.r16(0x5000_000A), 0xF35F);
        assert_eq!(e.virtual_ticks, 15); // five instruction ticks plus dly_tsk(10)
    }

    #[test]
    fn afn_identity_descriptor_is_pixel_exact_and_sets_w1c_done() {
        let rom = [0x15, 0x01, 0x97, 0x20]; // sth r1,@r0; ret
        let mut e = Emulator::new(&rom, 0);
        let mem = e.map_sdram(0x8000_0000, 0x20000);
        for (i, v) in e.sdram[mem].data[..16].iter_mut().enumerate() {
            *v = i as u8;
        }
        let desc = 0x8001_0000;
        let corners = [0, 0, 512, 0, 0, 512, 512, 512];
        for (i, v) in corners.into_iter().enumerate() {
            e.w32(desc + (i * 4) as u32, v);
        }
        e.w32(desc + 0x20, 0x8000_2000);
        e.w8(desc + 0x24, 1);
        e.w8(desc + 0x25, 1);
        e.w8(desc + 0x26, 1);
        e.w32(desc + 0x28, 0x8000_0000);
        e.w16(desc + 0x2C, 4);
        e.w16(desc + 0x2E, 4);
        e.w16(desc + 0x30, 4);
        e.w16(desc + 0x32, 2);
        e.w16(AFN_BASE + 0x40, 0x04FF);
        e.w16(AFN_BASE + 0x42, 1);
        e.w32(AFN_BASE + 0x44, desc);
        e.w16(AFN_BASE + 0x50, 0x0040);
        e.r[0] = AFN_BASE + 2;
        e.r[1] = 0x4860;
        e.run(0, 4).unwrap();
        assert_eq!(&e.sdram[mem].data[0x2000..0x2004], &[0, 1, 4, 5]);
        assert_ne!(e.r16(AFN_BASE + 4) & 0x80, 0);
        e.w16(AFN_BASE + 4, 0);
        assert_ne!(e.r16(AFN_BASE + 4) & 0x80, 0);
        e.w16(AFN_BASE + 4, 0x80);
        assert_eq!(e.r16(AFN_BASE + 4) & 0x80, 0);
        e.w32(desc + 0x20, 0x8000_0000);
        let err = e.run(0, 4).unwrap_err();
        assert!(err.contains("source/destination overlap"), "{err}");
    }
}
