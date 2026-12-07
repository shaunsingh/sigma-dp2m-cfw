//! static ARM946E-S (ARMv5TE + Thumb-1) ELF hardware-constraint auditor

use std::collections::{BTreeMap, HashMap};

use crate::elf::{self, Elf};
use crate::m6m::model::{ITCM, ModelSpec};

/// hot hooks checked for static stack frame depth and 8-byte SP alignment at call sites
pub const HOT_HOOK_SYMS: &[&str] = &[
    "lv_gamma_hook",
    "lv_cmcm_hook",
    "qs_idle_poll",
    "app_get_ms",
    "labels_boot",
    "label_icon",
    "expo_boot_reload",
    "nv_load_copy",
    "grid_draw_hook",
    "ipc_pack",
    "usb_scsi_default_hook",
    "usb_scsi_prevent_hook",
    "usb_cable_hook",
    "usb_vbus_hook",
    "usb_ep0_class_req_hook",
    "usb_ptp_reset_hook",
    "ptp_get_num_objects_hook",
    "ptp_get_object_handles_hook",
    "ptp_get_object_info_hook",
    "ptp_send_object_info_hook",
    "ptp_gpo_first_chunk_hook",
    "ptp_get_devinfo_hook",
    "ptp_get_storage_info_hook",
    "ptp_get_object_hook",
    "ptp_get_partial_object_hook",
    "ptp_default_hook",
    "usb_mode_get_hook",
    "usb_attach_banner_hook",
    "usb_lv_conn_hook",
    "eos_jpg_create_hook",
    "usb_fifo_tx_fast",
    "usb_fifo_rx_fast",
];

/// standalone D2AP applet arena base (payload `.bss` must stay strictly below this)
pub const DP2M_APP_LOAD_VA: u32 = 0xA1CC_0000;

/// verified FR80 CPU-local SRAM window (dead T01 boot stack)
pub const M5_CPU_SRAM_MIN: u32 = 0x0000_8F40;
pub const M5_CPU_SRAM_MAX: u32 = 0x0000_96BF;
/// verified Milbeaut Work SRAM windows (idle NOR-flasher SRAM + ephemeral stage[4] T06 stack margin)
/// strictly excludes live runtime ISP/T04/T05 hole 0x6A01_04D8..=0x6A01_9C63
pub const M5_WORK_SRAM_NOR_MIN: u32 = 0x6A01_0000;
pub const M5_WORK_SRAM_NOR_MAX: u32 = 0x6A01_04D7;
pub const M5_WORK_SRAM_T06_MIN: u32 = 0x6A01_9C64;
pub const M5_WORK_SRAM_T06_MAX: u32 = 0x6A01_C807;

fn in_verified_work_sram(val: u32) -> bool {
    (M5_WORK_SRAM_NOR_MIN..=M5_WORK_SRAM_NOR_MAX).contains(&val)
        || (M5_WORK_SRAM_T06_MIN..=M5_WORK_SRAM_T06_MAX).contains(&val)
}
/// forbidden FR80 D-cache control register (enabling D-cache bricks M5 DMA coherency)
pub const M5_DCHCR_ADDR: u32 = 0x03E3;

#[derive(Clone, Debug)]
pub struct CaveStat {
    pub name: &'static str,
    pub used: u32,
    pub limit: u32,
}

impl CaveStat {
    pub fn free(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }
}

#[derive(Clone, Debug)]
pub struct StackAudit {
    pub name: String,
    pub va: u32,
    pub size: u32,
    pub is_thumb: bool,
    pub local_frame: u32,
    pub max_depth: u32,
    pub calls: usize,
    pub aligned_8_at_calls: bool,
    pub unaligned_call_vas: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct HookAudit {
    pub total: usize,
    pub by_kind: [usize; 6], // 1=CALL, 2=BL, 3=WORD, 4=HALF, 5=ARM_CALL
    pub overlaps: Vec<(u32, u32)>,
    pub invalid: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct M6mAuditReport {
    pub model: &'static str,
    pub caves: Vec<CaveStat>,
    pub unplaced_sections: Vec<String>,
    pub exec_in_hle: Vec<String>,
    pub itcm_used: u32,
    pub itcm_limit: u32,
    pub itcm_errors: Vec<String>,
    pub bss_start: u32,
    pub bss_end: u32,
    pub veneers: Vec<String>,
    pub arm_insns_checked: usize,
    pub thumb_insns_checked: usize,
    pub bad_opcodes: Vec<(u32, String)>,
    pub hot_hooks: Vec<StackAudit>,
    pub hooks: HookAudit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MapKind {
    Arm,
    Thumb,
    Data,
}

fn mapping_kind(name: &str) -> Option<MapKind> {
    if name == "$a" || name.starts_with("$a.") {
        Some(MapKind::Arm)
    } else if name == "$t" || name.starts_with("$t.") {
        Some(MapKind::Thumb)
    } else if name == "$d" || name.starts_with("$d.") {
        Some(MapKind::Data)
    } else {
        None
    }
}

/// check whether a 32-bit ARM opcode uses an ARMv6+ instruction invalid on ARM946E-S (ARMv5TE)
fn check_armv5te_arm(w: u32) -> Option<&'static str> {
    let cond = w >> 28;
    if cond == 0xF {
        // ARMv5TE unconditional space: BLX(imm) (bit 27..25=5), PLD (0xF55/0xF5D/0xF75/0xF7D),
        // CDP2/LDC2/STC2/MCR2/MRC2 (bits 27..25 = 6 or 7)
        let top = (w >> 25) & 7;
        if top == 5 || top == 6 || top == 7 {
            return None;
        }
        if (w & 0xFD70_F000) == 0xF550_F000 {
            return None; // PLD
        }
        return Some("ARMv6+ unconditional op (CPS/SETEND/SRS/RFE/etc)");
    }

    let op1 = (w >> 25) & 7;
    // MOVW / MOVT (ARMv6T2): cond 0011 0000 / 0011 0100
    if (w & 0x0FB0_0000) == 0x0300_0000 {
        return Some("ARMv6T2 MOVW/MOVT");
    }
    // Media instructions (op1 == 0b011 && bit 4 == 1): PKH/SADD/SSAT/USAT/SXTB/UXTB/REV/USAD/BFI/UBFX/SDIV/UDIV
    if op1 == 3 && (w & 0x10) != 0 {
        return Some("ARMv6+ media/extract/rev/sat/div");
    }
    // LDREX/STREX (ARMv6): cond 0001 1xxx ... 1001
    if (w & 0x0F80_0FF0) == 0x0180_0090 {
        return Some("ARMv6 LDREX/STREX");
    }
    // UMAAL (ARMv6): cond 0000 0100 ... 1001
    if (w & 0x0FF0_00F0) == 0x0040_0090 {
        return Some("ARMv6 UMAAL");
    }
    None
}

/// check whether a 16-bit Thumb halfword (and optional following halfword) is valid Thumb-1 on ARM946E-S (ARMv5TE)
/// returns `(bytes_consumed, Option<error_reason>)`
fn check_armv5te_thumb(hw: u16, next: Option<u16>) -> (usize, Option<&'static str>) {
    // 32-bit Thumb prefix: 0b11101..0b11111
    if hw >= 0xE800 {
        // Thumb-1 only allows BL (11110 + 11111) and BLX(imm) (11110 + 11101)
        if (hw & 0xF800) == 0xF000 {
            if let Some(lo) = next {
                if (lo & 0xF800) == 0xF800 || (lo & 0xF801) == 0xE800 {
                    return (4, None);
                }
                return (4, Some("Thumb-2 32-bit instruction (non-BL/BLX)"));
            }
            return (2, Some("truncated Thumb BL/BLX prefix"));
        }
        return (2, Some("Thumb-2 32-bit instruction prefix"));
    }
    // ARMv6+ 16-bit Thumb extensions in 0xB000..0xBFFF
    if (hw & 0xF000) == 0xB000 {
        match hw & 0xFF00 {
            0xB000 => return (2, None), // ADD/SUB SP, #imm
            0xB400 | 0xB500 | 0xBC00 | 0xBD00 => return (2, None), // PUSH / POP
            0xBE00 => return (2, None), // BKPT (ARMv5T)
            0xB200 => return (2, Some("ARMv6 Thumb SXTH/SXTB/UXTH/UXTB")),
            0xBA00 => return (2, Some("ARMv6 Thumb REV/REV16/REVSH")),
            0xB600 => return (2, Some("ARMv6 Thumb SETEND/CPS")),
            0xB100 | 0xB300 | 0xB900 | 0xBB00 => return (2, Some("Thumb-2 CBZ/CBNZ")),
            0xBF00 => return (2, Some("Thumb-2 IT/NOP/hints")),
            _ => return (2, Some("unknown 0xBxxx Thumb op")),
        }
    }
    (2, None)
}

fn is_veneer_name(name: &str) -> bool {
    name.contains("Thunk")
        || name.contains("thunk")
        || name.contains("veneer")
        || name.contains("Veneer")
        || name.starts_with("__ARMToThumb")
        || name.starts_with("__ThumbToARM")
}

/// static analysis of a Thumb-1 or ARM function's stack frame, SP 8-byte alignment at calls, and direct callees
fn analyze_function_stack(
    va: u32,
    size: u32,
    is_thumb: bool,
    bytes: &[u8],
    map_marks: &BTreeMap<u32, MapKind>,
) -> (u32, usize, Vec<u32>, Vec<u32>) {
    // returns (local_frame_bytes, call_count, unaligned_call_vas, direct_callee_vas)
    let mut sp_delta: i32 = 0; // bytes pushed/subtracted from entry SP (positive = grown downward)
    let mut max_frame: u32 = 0;
    let mut calls = 0usize;
    let mut unaligned_calls = Vec::new();
    let mut callees = Vec::new();

    let mut off = 0usize;
    let mut cur_kind = if is_thumb { MapKind::Thumb } else { MapKind::Arm };
    while off < bytes.len() && off < size as usize {
        let pc = va + off as u32;
        if let Some(&k) = map_marks.get(&pc) {
            cur_kind = k;
        }
        match cur_kind {
            MapKind::Data => {
                off += 2;
            }
            MapKind::Thumb => {
                if off + 2 > bytes.len() {
                    break;
                }
                let hw = u16::from_be_bytes([bytes[off], bytes[off + 1]]);
                // 32-bit BL / BLX(imm)
                if (hw & 0xF800) == 0xF000 && off + 4 <= bytes.len() {
                    let lo = u16::from_be_bytes([bytes[off + 2], bytes[off + 3]]);
                    let is_bl = (lo & 0xF800) == 0xF800;
                    let is_blx = (lo & 0xF801) == 0xE800;
                    if is_bl || is_blx {
                        calls += 1;
                        if sp_delta & 7 != 0 {
                            unaligned_calls.push(pc);
                        }
                        let imm = (((u32::from(hw & 0x7FF) << 12) | (u32::from(lo & 0x7FF) << 1)) as i32) << 9 >> 9;
                        let target = (pc + 4).wrapping_add(imm as u32);
                        callees.push(if is_blx { target & !3 } else { target & !1 });
                        off += 4;
                        continue;
                    }
                }
                // PUSH {rlist, lr}
                if (hw & 0xFE00) == 0xB400 {
                    let regs = (hw & 0x00FF).count_ones() + u32::from((hw >> 8) & 1);
                    sp_delta += (regs * 4) as i32;
                    max_frame = max_frame.max(sp_delta.max(0) as u32);
                } else if (hw & 0xFF80) == 0xB080 {
                    // SUB sp, #imm7*4
                    sp_delta += i32::from(hw & 0x7F) * 4;
                    max_frame = max_frame.max(sp_delta.max(0) as u32);
                } else if (hw & 0xFF80) == 0xB000 {
                    // ADD sp, #imm7*4 (epilogue or tail adjust)
                    sp_delta = (sp_delta - i32::from(hw & 0x7F) * 4).max(0);
                } else if (hw & 0xFE00) == 0xBC00 {
                    // POP {rlist, pc}
                    let regs = (hw & 0x00FF).count_ones() + u32::from((hw >> 8) & 1);
                    sp_delta = (sp_delta - (regs * 4) as i32).max(0);
                } else if (hw & 0xFF80) == 0x4780 {
                    // BLX Rm
                    calls += 1;
                    if sp_delta & 7 != 0 {
                        unaligned_calls.push(pc);
                    }
                }
                off += 2;
            }
            MapKind::Arm => {
                if off + 4 > bytes.len() {
                    break;
                }
                let w = u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                // STMFD sp!, {regs} (0xE92D_xxxx)
                if (w & 0xFFFF_0000) == 0xE92D_0000 {
                    let regs = (w & 0xFFFF).count_ones();
                    sp_delta += (regs * 4) as i32;
                    max_frame = max_frame.max(sp_delta.max(0) as u32);
                } else if (w & 0xFFFF_0000) == 0xE8BD_0000 {
                    // LDMFD sp!, {regs}
                    let regs = (w & 0xFFFF).count_ones();
                    sp_delta = (sp_delta - (regs * 4) as i32).max(0);
                } else if (w & 0xFFFF_F000) == 0xE24D_D000 {
                    // SUB sp, sp, #rot_imm
                    let imm = (w & 0xFF).rotate_right(((w >> 8) & 0xF) * 2);
                    sp_delta += imm as i32;
                    max_frame = max_frame.max(sp_delta.max(0) as u32);
                } else if (w & 0xFFFF_F000) == 0xE28D_D000 {
                    // ADD sp, sp, #rot_imm
                    let imm = (w & 0xFF).rotate_right(((w >> 8) & 0xF) * 2);
                    sp_delta = (sp_delta - imm as i32).max(0);
                } else if (w & 0x0F00_0000) == 0x0B00_0000 || (w & 0xFE00_0000) == 0xFA00_0000 {
                    // BL / BLX(imm)
                    calls += 1;
                    if sp_delta & 7 != 0 {
                        unaligned_calls.push(pc);
                    }
                    let imm24 = ((w & 0x00FF_FFFF) as i32) << 8 >> 6;
                    let h = if (w >> 28) == 0xF { ((w >> 24) & 1) * 2 } else { 0 };
                    let target = (pc + 8).wrapping_add(imm24 as u32).wrapping_add(h);
                    callees.push(target & !1);
                }
                off += 4;
            }
        }
    }
    (max_frame, calls, unaligned_calls, callees)
}

/// audit a linked `m6m.elf` against all ARM946E-S hardware constraints
pub fn audit_m6m_elf(elf_bytes: &[u8], spec: &ModelSpec) -> Result<M6mAuditReport, String> {
    let elf = Elf::parse(elf_bytes)?;

    // 1. M6M flash cave (charged by LMA), ITCM overlay (checked by VMA), & payload .bss usage
    let mut used_map: HashMap<&'static str, u32> = HashMap::new();
    let mut unplaced_sections: Vec<String> = Vec::new();
    let mut exec_in_hle: Vec<String> = Vec::new();
    let mut itcm_used: u32 = 0;
    let itcm_limit: u32 = ITCM.1 - ITCM.0;
    let mut itcm_errors: Vec<String> = Vec::new();
    let mut bss_start: u32 = u32::MAX;
    let mut bss_end: u32 = 0xA1C0_0000;
    for sec in elf.sections.iter().filter(|s| s.flags & elf::SHF_ALLOC != 0 && s.size > 0) {
        let vma_lo = sec.addr;
        let vma_hi = vma_lo.checked_add(sec.size).ok_or("section VMA overflow")?;
        if sec.kind == elf::SHT_NOBITS {
            bss_start = bss_start.min(vma_lo);
            bss_end = bss_end.max(vma_hi);
            continue;
        }
        let lma_lo = sec.lma;
        let lma_hi = lma_lo.checked_add(sec.size).ok_or("section LMA overflow")?;
        if let Some(reg) = spec.regions.iter().find(|r| lma_lo >= r.1 && lma_hi <= r.2) {
            *used_map.entry(reg.0).or_insert(0) += sec.size;
        } else {
            unplaced_sections.push(format!("{} (LMA {lma_lo:#010x}..{lma_hi:#010x})", sec.name));
        }
        if vma_lo != lma_lo {
            if vma_lo < ITCM.0 || vma_hi > ITCM.1 {
                itcm_errors.push(format!("{} overlay VMA {vma_lo:#010x}..{vma_hi:#010x} outside ITCM", sec.name));
            } else if (sec.flags & elf::SHF_EXECINSTR) == 0 {
                itcm_errors.push(format!("{} non-executable section in ITCM", sec.name));
            } else {
                itcm_used += sec.size;
            }
        }
        if (sec.flags & elf::SHF_EXECINSTR) != 0 && vma_lo < 0xA00B_8000 && vma_hi > 0xA007_0000 {
            exec_in_hle.push(format!("{} (VMA {vma_lo:#010x}..{vma_hi:#010x})", sec.name));
        }
    }
    if bss_start == u32::MAX {
        bss_start = 0xA1C0_0000;
    }
    let caves: Vec<CaveStat> = spec
        .regions
        .iter()
        .map(|&(name, lo, hi)| CaveStat {
            name,
            used: used_map.get(name).copied().unwrap_or(0),
            limit: hi - lo,
        })
        .collect();

    // 2. Linker veneer/thunk check + ARM mapping symbol table ($a/$t/$d) + ITCM no-data-table rule
    let mut veneers = Vec::new();
    let mut map_marks: BTreeMap<u32, MapKind> = BTreeMap::new();
    let mut data_ranges: Vec<(u32, u32)> = Vec::new();
    let mut sym_by_va: HashMap<u32, (&str, u32, bool)> = HashMap::new();
    for s in &elf.symbols {
        let alloc_sec = elf
            .sections
            .get(s.shndx as usize)
            .is_some_and(|sec| (sec.flags & elf::SHF_ALLOC) != 0);
        let va = s.value & !1;
        let in_itcm = alloc_sec && va < ITCM.1 && va >= ITCM.0;
        let in_code_space = s.value >= 0xA000_0000 || in_itcm;
        if is_veneer_name(&s.name) {
            veneers.push(format!("{} @ {:#010x}", s.name, s.value));
        }
        if let Some(k) = mapping_kind(&s.name) {
            if alloc_sec {
                map_marks.insert(va, k);
            }
        } else if (s.info & 0x0F) == elf::STT_OBJECT && s.size > 0 && alloc_sec {
            if va < ITCM.1 {
                itcm_errors.push(format!("data object '{}' ({} B) placed in single-port ITCM @ {va:#010x}", s.name, s.size));
            } else if s.value >= 0xA000_0000 {
                data_ranges.push((s.value, s.value.saturating_add(s.size)));
            }
        } else if !s.name.is_empty() && s.size > 0 && in_code_space {
            sym_by_va.insert(va, (&s.name, s.size, (s.value & 1) != 0));
        }
    }

    // 3. ARMv5TE-only opcode audit across every SHF_EXECINSTR section
    let mut arm_insns = 0usize;
    let mut thumb_insns = 0usize;
    let mut bad_opcodes = Vec::new();
    for sec in elf.sections.iter().filter(|s| (s.flags & elf::SHF_EXECINSTR) != 0 && s.size > 0) {
        let mut off = 0usize;
        // default to Thumb unless a mapping symbol at or before sec.addr says ARM/Data
        let mut cur_kind = map_marks
            .range(..=sec.addr)
            .next_back()
            .map_or(MapKind::Thumb, |(_, &k)| k);
        while off < sec.data.len() {
            let va = sec.addr + off as u32;
            if let Some(&k) = map_marks.get(&va) {
                cur_kind = k;
            }
            if let Some(&(_, end_va)) = data_ranges.iter().find(|&&(lo, hi)| va >= lo && va < hi) {
                let target = end_va.min(sec.addr + sec.size);
                off = ((target - sec.addr) as usize).max(off + 2);
                continue;
            }
            match cur_kind {
                MapKind::Data => {
                    // skip until next mapping mark or end of section
                    let next_mark = map_marks.range((va + 1)..).next().map(|(&a, _)| a);
                    let end_va = next_mark.map_or(sec.addr + sec.size, |a| a.min(sec.addr + sec.size));
                    off = (end_va - sec.addr) as usize;
                }
                MapKind::Arm => {
                    if off + 4 > sec.data.len() {
                        break;
                    }
                    let w = u32::from_be_bytes([sec.data[off], sec.data[off + 1], sec.data[off + 2], sec.data[off + 3]]);
                    arm_insns += 1;
                    if let Some(reason) = check_armv5te_arm(w) {
                        bad_opcodes.push((va, format!("ARM {w:#010x}: {reason}")));
                    }
                    off += 4;
                }
                MapKind::Thumb => {
                    if off + 2 > sec.data.len() {
                        break;
                    }
                    let hw = u16::from_be_bytes([sec.data[off], sec.data[off + 1]]);
                    let next = if off + 4 <= sec.data.len() {
                        Some(u16::from_be_bytes([sec.data[off + 2], sec.data[off + 3]]))
                    } else {
                        None
                    };
                    let (step, err) = check_armv5te_thumb(hw, next);
                    thumb_insns += 1;
                    if let Some(reason) = err {
                        bad_opcodes.push((va, format!("Thumb {hw:#06x}: {reason}")));
                    }
                    off += step;
                }
            }
        }
    }

    // helper to read bytes for any ELF symbol VA
    let slice_at = |target_va: u32, len: u32| -> Option<&[u8]> {
        for sec in &elf.sections {
            if (sec.flags & elf::SHF_ALLOC) != 0 && sec.kind != elf::SHT_NOBITS && target_va >= sec.addr {
                let rel = (target_va - sec.addr) as usize;
                let end = rel + len as usize;
                if end <= sec.data.len() {
                    return Some(&sec.data[rel..end]);
                }
            }
        }
        None
    };

    // 4. Static stack-depth & 8-byte SP alignment audit on hot hooks (with internal call-graph depth)
    let mut local_cache: HashMap<u32, (u32, usize, Vec<u32>, Vec<u32>)> = HashMap::new();
    for (&fva, &(_, fsz, is_t)) in &sym_by_va {
        if let Some(bytes) = slice_at(fva, fsz) {
            local_cache.insert(fva, analyze_function_stack(fva, fsz, is_t, bytes, &map_marks));
        }
    }

    type FnCache = HashMap<u32, (u32, usize, Vec<u32>, Vec<u32>)>;
    fn max_call_depth(va: u32, cache: &FnCache, visiting: &mut Vec<u32>) -> u32 {
        if visiting.contains(&va) {
            return 0;
        }
        let Some((local, _, _, callees)) = cache.get(&va) else {
            return 0;
        };
        visiting.push(va);
        let child = callees
            .iter()
            .map(|&c| max_call_depth(c, cache, visiting))
            .max()
            .unwrap_or(0);
        visiting.pop();
        local + child
    }

    let mut hot_hooks = Vec::new();
    for &hook_name in HOT_HOOK_SYMS {
        let sym = elf
            .symbol(hook_name)
            .ok_or_else(|| format!("hot hook symbol '{hook_name}' missing from m6m.elf"))?;
        let va = sym.value & !1;
        let is_thumb = (sym.value & 1) != 0;
        // assembly functions without .size get bounded by next symbol in same section
        let size = if sym.size > 0 {
            sym.size
        } else {
            let next_va = elf
                .symbols
                .iter()
                .filter(|s| !s.name.is_empty() && !s.name.starts_with('$') && (s.value & !1) > va)
                .map(|s| s.value & !1)
                .min()
                .unwrap_or(va + 64);
            (next_va - va).min(256)
        };
        let bytes = slice_at(va, size).ok_or_else(|| format!("cannot slice '{hook_name}' @ {va:#010x} ({size} B)"))?;
        let (local_frame, calls, unaligned_call_vas, callees) = analyze_function_stack(va, size, is_thumb, bytes, &map_marks);
        local_cache.entry(va).or_insert((local_frame, calls, unaligned_call_vas.clone(), callees));
        let max_depth = max_call_depth(va, &local_cache, &mut Vec::new());
        hot_hooks.push(StackAudit {
            name: hook_name.to_owned(),
            va,
            size,
            is_thumb,
            local_frame,
            max_depth,
            calls,
            aligned_8_at_calls: unaligned_call_vas.is_empty(),
            unaligned_call_vas,
        });
    }

    // 5. .dp2m.hooks section integrity: required, whole 16B records, kind/S3 bounds, zero overlaps
    let mut hooks = HookAudit { total: 0, by_kind: [0; 6], overlaps: Vec::new(), invalid: Vec::new() };
    if let Some(sec) = elf.section(".dp2m.hooks") {
        let (chunks, rem) = sec.data.as_chunks::<16>();
        if !rem.is_empty() {
            hooks.invalid.push(format!(".dp2m.hooks has {} trailing byte(s) (must be 16B records)", rem.len()));
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for chunk in chunks {
            let kind = u32::from_be_bytes(chunk[0..4].try_into().unwrap());
            let site = u32::from_be_bytes(chunk[4..8].try_into().unwrap());
            hooks.total += 1;
            let width = match kind {
                1 | 2 | 3 | 5 => 4u32,
                4 => 2u32,
                _ => {
                    hooks.invalid.push(format!("invalid hook kind {kind} @ {site:#010x}"));
                    continue;
                }
            };
            hooks.by_kind[kind as usize] += 1;
            if site < 0xA000_0000 || site.saturating_add(width) > 0xA080_0000 {
                hooks.invalid.push(format!("hook site {site:#010x} (kind {kind}) outside S3"));
            }
            ranges.push((site, site + width));
        }
        ranges.sort_unstable();
        for w in ranges.windows(2) {
            if w[0].1 > w[1].0 {
                hooks.overlaps.push((w[0].0, w[1].0));
            }
        }
    } else {
        hooks.invalid.push("missing .dp2m.hooks section".to_owned());
    }

    Ok(M6mAuditReport {
        model: spec.model.name(),
        caves,
        unplaced_sections,
        exec_in_hle,
        itcm_used,
        itcm_limit,
        itcm_errors,
        bss_start,
        bss_end,
        veneers,
        arm_insns_checked: arm_insns,
        thumb_insns_checked: thumb_insns,
        bad_opcodes,
        hot_hooks,
        hooks,
    })
}

/// enforce every static hardware constraint on `M6mAuditReport`
pub fn enforce_m6m_audit(r: &M6mAuditReport) -> Result<(), String> {
    if !r.unplaced_sections.is_empty() {
        return Err(format!(
            "{}: SHF_ALLOC section(s) outside declared flash caves (wrong --model?): {:?}",
            r.model, r.unplaced_sections
        ));
    }
    if !r.exec_in_hle.is_empty() {
        return Err(format!(
            "{}: executable section(s) overlap simulator HLE stub range 0xA0070000..0xA00B8000: {:?}",
            r.model, r.exec_in_hle
        ));
    }
    if !r.itcm_errors.is_empty() {
        return Err(format!("{}: ITCM placement violation(s): {:?}", r.model, r.itcm_errors));
    }
    if r.itcm_used >= r.itcm_limit {
        return Err(format!("{}: ITCM has zero headroom ({}/{})", r.model, r.itcm_used, r.itcm_limit));
    }
    if r.bss_start < 0xA1C0_0000 {
        return Err(format!(
            "{}: payload .bss start {:#010x} lies below 0xA1C00000 arena",
            r.model, r.bss_start
        ));
    }
    if r.bss_end > DP2M_APP_LOAD_VA {
        return Err(format!(
            "{}: payload .bss end {:#010x} overlaps D2AP applet arena {DP2M_APP_LOAD_VA:#010x}",
            r.model, r.bss_end
        ));
    }
    if r.hooks.total == 0 {
        return Err(format!("{}: .dp2m.hooks contains zero hook records", r.model));
    }
    if !r.veneers.is_empty() {
        return Err(format!("{}: linker veneers/thunks found: {:?}", r.model, r.veneers));
    }
    if !r.bad_opcodes.is_empty() {
        return Err(format!("{}: non-ARMv5TE opcodes found: {:?}", r.model, &r.bad_opcodes[..r.bad_opcodes.len().min(8)]));
    }
    if r.thumb_insns_checked < 1_000 {
        return Err(format!("{}: ISA audit inspected too few Thumb instructions ({})", r.model, r.thumb_insns_checked));
    }
    if !r.hooks.invalid.is_empty() {
        return Err(format!("{}: invalid .dp2m.hooks records: {:?}", r.model, r.hooks.invalid));
    }
    if !r.hooks.overlaps.is_empty() {
        return Err(format!("{}: overlapping .dp2m.hooks patch sites: {:x?}", r.model, r.hooks.overlaps));
    }
    for c in &r.caves {
        if c.used >= c.limit {
            return Err(format!("{}: cave {} has zero headroom ({}/{})", r.model, c.name, c.used, c.limit));
        }
    }
    for h in &r.hot_hooks {
        if !h.aligned_8_at_calls {
            return Err(format!(
                "{}: hot hook '{}' SP not 8-byte aligned at calls {:x?}",
                r.model, h.name, h.unaligned_call_vas
            ));
        }
        if h.max_depth > 256 {
            return Err(format!("{}: hot hook '{}' static stack depth {} > 256 B", r.model, h.name, h.max_depth));
        }
    }
    Ok(())
}

pub type CaveTopSymbols = (&'static str, Vec<(String, u32, u32)>);

/// top N largest symbols inside each M6M flash cave (for space hillclimbing)
pub fn cave_top_symbols(elf_bytes: &[u8], spec: &ModelSpec, top_n: usize) -> Result<Vec<CaveTopSymbols>, String> {
    let elf = Elf::parse(elf_bytes)?;
    let mut out = Vec::with_capacity(spec.regions.len());
    for &(name, lo, hi) in spec.regions {
        let mut syms: Vec<(String, u32, u32)> = elf
            .symbols
            .iter()
            .filter(|s| !s.name.is_empty() && !s.name.starts_with('$') && s.size > 0)
            .filter_map(|s| {
                let va = s.value & !1;
                (va >= lo && va < hi).then(|| (s.name.clone(), va, s.size))
            })
            .collect();
        syms.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        syms.dedup_by(|a, b| a.1 == b.1 && a.0 == b.0);
        syms.truncate(top_n);
        out.push((name, syms));
    }
    Ok(out)
}

/// CLI entrypoint: `dp2m audit [out_dir] [--top N] [--model dp1m|dp2m|dp3m]`
pub fn run(root: &std::path::Path, args: &[String]) -> Result<(), String> {
    use dp2m_emu::image::CameraModel;
    let a = crate::Args::parse(args, &["--top", "--model"], &[])?;
    let top_n: usize = a.get("--top", 5)?;
    let out_dir = a
        .positional
        .first()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("out"));
    let elf_path = if out_dir.is_file() {
        out_dir.clone()
    } else if out_dir.join("m6m/m6m.elf").is_file() {
        out_dir.join("m6m/m6m.elf")
    } else {
        out_dir.join("m6m.elf")
    };
    let elf_bytes = crate::read(&elf_path)?;

    let model = if let Some(m) = a.value("--model") {
        match m.to_ascii_lowercase().as_str() {
            "dp1m" => CameraModel::Dp1m,
            "dp2m" => CameraModel::Dp2m,
            "dp3m" => CameraModel::Dp3m,
            _ => return Err(format!("unknown --model '{m}' (expected dp1m|dp2m|dp3m)")),
        }
    } else if out_dir.is_dir() {
        crate::detect_out_model(&out_dir)?
    } else {
        CameraModel::Dp2m
    };

    let spec = ModelSpec::for_model(model);
    let rep = audit_m6m_elf(&elf_bytes, spec)?;
    let m5_src = std::fs::read_to_string(root.join("firmware/m5/m5_addrs.inc"))
        .map_err(|e| format!("read m5_addrs.inc: {e}"))?;
    let m5_equs = audit_m5_addrs(&m5_src)?;
    let top = cave_top_symbols(&elf_bytes, spec, top_n)?;

    println!("== dp2m static audit ({}) — {}", rep.model, elf_path.display());
    println!(
        "  ISA     : {} ARM words, {} Thumb halfwords, {} veneers, {} bad opcodes",
        rep.arm_insns_checked,
        rep.thumb_insns_checked,
        rep.veneers.len(),
        rep.bad_opcodes.len()
    );
    println!(
        "  Hooks   : {} total (CALL={}, BL={}, WORD={}, HALF={}, ARM_CALL={}), {} overlaps, {} invalid",
        rep.hooks.total,
        rep.hooks.by_kind[1],
        rep.hooks.by_kind[2],
        rep.hooks.by_kind[3],
        rep.hooks.by_kind[4],
        rep.hooks.by_kind[5],
        rep.hooks.overlaps.len(),
        rep.hooks.invalid.len()
    );
    println!(
        "  .bss    : ends {:#010x} ({} KiB below D2AP arena {DP2M_APP_LOAD_VA:#010x})",
        rep.bss_end,
        DP2M_APP_LOAD_VA.saturating_sub(rep.bss_end) / 1024
    );
    println!(
        "  ITCM    : {}/{} B ({:.1}% used, {} B free, 0 data objects)",
        rep.itcm_used,
        rep.itcm_limit,
        100.0 * (rep.itcm_used as f64) / (rep.itcm_limit.max(1) as f64),
        rep.itcm_limit.saturating_sub(rep.itcm_used)
    );
    println!("  M5 SRAM : {m5_equs} .equ checked (0 DCHCR, all within verified SRAM windows)");

    println!("\n== M6M {}-Cave Budget & Top-{top_n} Symbols", rep.caves.len());
    let (mut tot_used, mut tot_lim) = (0u32, 0u32);
    for (c, (_, syms)) in rep.caves.iter().zip(&top) {
        tot_used += c.used;
        tot_lim += c.limit;
        let pct = 100.0 * (c.used as f64) / (c.limit.max(1) as f64);
        println!("  {:<7} {:6}/{:<6} B  ({:5} B free, {:5.1}%)", c.name, c.used, c.limit, c.free(), pct);
        if top_n > 0 && !syms.is_empty() {
            let parts: Vec<String> = syms.iter().map(|(n, _, sz)| format!("{n}({sz}B)")).collect();
            println!("          top: {}", parts.join(", "));
        }
    }
    println!(
        "  TOTAL   {:6}/{:<6} B  ({:5} B free, {:5.1}%)",
        tot_used,
        tot_lim,
        tot_lim.saturating_sub(tot_used),
        100.0 * (tot_used as f64) / (tot_lim.max(1) as f64)
    );

    println!("\n== Hot-Hook Static Stack & 8-Byte SP Alignment ({} hooks)", rep.hot_hooks.len());
    for h in &rep.hot_hooks {
        println!(
            "  {:<28} {:#010x} {:<5} {:4} B  frame={:<3} B  depth={:<3} B  calls={:<2}  8B={}",
            h.name,
            h.va,
            if h.is_thumb { "Thumb" } else { "ARM" },
            h.size,
            h.local_frame,
            h.max_depth,
            h.calls,
            if h.aligned_8_at_calls { "OK" } else { "FAIL" }
        );
    }

    enforce_m6m_audit(&rep)?;
    println!("\nAUDIT: PASS");
    Ok(())
}

/// audit `firmware/m5/m5_addrs.inc` for forbidden DCHCR (`0x03E3`) references and SRAM bounds
pub fn audit_m5_addrs(src: &str) -> Result<usize, String> {
    let mut equ_count = 0usize;
    for (idx, raw) in src.lines().enumerate() {
        let lineno = idx + 1;
        let lower = raw.to_ascii_lowercase();
        if lower.contains("dchcr") {
            return Err(format!("m5_addrs.inc:{lineno}: forbidden DCHCR reference"));
        }
        let code = raw.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let code_lower = code.to_ascii_lowercase();
        if code_lower.contains("0x03e3") || code_lower.contains("0x3e3") {
            return Err(format!("m5_addrs.inc:{lineno}: forbidden DCHCR address 0x03E3"));
        }
        let Some(rest) = code.strip_prefix(".equ") else {
            continue;
        };
        let rest = rest.trim();
        let Some((name, val_str)) = rest.split_once(',') else {
            return Err(format!("m5_addrs.inc:{lineno}: malformed .equ directive '{code}'"));
        };
        let name = name.trim();
        let val_str = val_str.trim();
        let val = if let Some(hex) = val_str.strip_prefix("0x").or_else(|| val_str.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16)
        } else {
            val_str.parse::<u32>()
        }
        .map_err(|_| format!("m5_addrs.inc:{lineno}: invalid .equ value '{val_str}' for {name}"))?;

        equ_count += 1;
        if val == M5_DCHCR_ADDR {
            return Err(format!("m5_addrs.inc:{lineno}: {name} references forbidden DCHCR ({M5_DCHCR_ADDR:#06x})"));
        }

        let in_cpu_sram_space = (0x0000_2000..0x0001_0000).contains(&val);
        let in_work_sram_space = (0x6A00_0000..0x6A04_0000).contains(&val);
        if name.starts_with("SCRATCH_") {
            if val < 0x0010_0000 {
                // negative-indexed frame top sits at exclusive upper bound M5_CPU_SRAM_MAX + 1
                let hi = if name == "SCRATCH_FAST_FRAME" {
                    M5_CPU_SRAM_MAX + 1
                } else {
                    M5_CPU_SRAM_MAX
                };
                if !(M5_CPU_SRAM_MIN..=hi).contains(&val) {
                    return Err(format!(
                        "m5_addrs.inc:{lineno}: {name} = {val:#010x} outside verified CPU SRAM {M5_CPU_SRAM_MIN:#010x}..={hi:#010x}"
                    ));
                }
            } else if in_work_sram_space {
                if !in_verified_work_sram(val) {
                    return Err(format!(
                        "m5_addrs.inc:{lineno}: {name} = {val:#010x} outside verified Work SRAM ({M5_WORK_SRAM_NOR_MIN:#010x}..={M5_WORK_SRAM_NOR_MAX:#010x} | {M5_WORK_SRAM_T06_MIN:#010x}..={M5_WORK_SRAM_T06_MAX:#010x})"
                    ));
                }
            } else if !(0x8010_0000..0x8050_E000).contains(&val) {
                return Err(format!(
                    "m5_addrs.inc:{lineno}: {name} = {val:#010x} outside verified SRAM/SDRAM scratch windows"
                ));
            }
        } else if in_cpu_sram_space && !(M5_CPU_SRAM_MIN..=M5_CPU_SRAM_MAX).contains(&val) {
            return Err(format!(
                "m5_addrs.inc:{lineno}: {name} = {val:#010x} outside verified CPU SRAM {M5_CPU_SRAM_MIN:#010x}..={M5_CPU_SRAM_MAX:#010x}"
            ));
        } else if in_work_sram_space && !in_verified_work_sram(val) {
            return Err(format!(
                "m5_addrs.inc:{lineno}: {name} = {val:#010x} outside verified Work SRAM ({M5_WORK_SRAM_NOR_MIN:#010x}..={M5_WORK_SRAM_NOR_MAX:#010x} | {M5_WORK_SRAM_T06_MIN:#010x}..={M5_WORK_SRAM_T06_MAX:#010x})"
            ));
        }
    }
    if equ_count == 0 {
        return Err("m5_addrs.inc: no .equ definitions found".into());
    }
    Ok(equ_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::m6m;
    use crate::pack::FilmPack;
    use dp2m_emu::image::CameraModel;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn static_m6m_hardware_constraints_all_models() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let pack = FilmPack::load(&root.join("data/film_pack.bin")).expect("load film_pack");
        let cfg = Config::default();

        let mut models: Vec<(&str, PathBuf)> = vec![("DP2M", root.join("data/DP2MV105.bin"))];
        for (name, env_key, rel) in [
            ("DP1M", "DP1M_FW", "data/ref/DP1MV104.bin"),
            ("DP3M", "DP3M_FW", "data/ref/DP3MV102.bin"),
        ] {
            let p = std::env::var_os(env_key)
                .map(PathBuf::from)
                .unwrap_or_else(|| root.join(rel));
            if p.is_file() {
                models.push((name, p));
            }
        }

        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let base_tmp = std::env::temp_dir().join(format!("dp2m-audit-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&base_tmp).expect("mkdir tmp");

        for (name, fw_path) in models {
            let fw = std::fs::read(&fw_path).unwrap_or_else(|e| panic!("read {name}: {e}"));
            let model = CameraModel::from_pkg_bytes(&fw).expect("Merrill model");
            let work = base_tmp.join(name);
            let _c78 = m6m::build_m6m(&fw, &pack, &root.join("firmware/m6m"), &work, &cfg)
                .unwrap_or_else(|e| panic!("{name}: build_m6m failed: {e}"));
            let elf_bytes = std::fs::read(work.join("m6m.elf")).expect("read m6m.elf");
            let spec = ModelSpec::for_model(model);
            let rep = audit_m6m_elf(&elf_bytes, spec)
                .unwrap_or_else(|e| panic!("{name}: audit_m6m_elf failed: {e}"));
            enforce_m6m_audit(&rep).unwrap_or_else(|e| panic!("{name}: hardware-constraint audit failed:\n{e}"));
            assert!(rep.arm_insns_checked > 100, "{name}: expected ARM instructions checked");
            assert!(rep.thumb_insns_checked > 500, "{name}: expected Thumb instructions checked");
            assert_eq!(rep.caves.len(), spec.regions.len(), "{name}: expected all {} M6M caves", spec.regions.len());
            // auditing an ELF against another Merrill model's cave map must fail (unplaced sections)
            let other = if model == CameraModel::Dp2m { CameraModel::Dp3m } else { CameraModel::Dp2m };
            let bad = audit_m6m_elf(&elf_bytes, ModelSpec::for_model(other)).expect("cross-model parse");
            assert!(
                enforce_m6m_audit(&bad).is_err(),
                "{name} ELF unexpectedly passed static audit under {} cave map",
                other.name()
            );
        }

        let _ = std::fs::remove_dir_all(&base_tmp);
    }

    #[test]
    fn m5_addrs_inc_free_of_dchcr_and_within_verified_sram_bounds() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let src = std::fs::read_to_string(root.join("firmware/m5/m5_addrs.inc")).expect("read m5_addrs.inc");
        let n = audit_m5_addrs(&src).expect("m5_addrs.inc must pass static DCHCR & SRAM bounds audit");
        assert!(n >= 50, "expected >= 50 .equ definitions in m5_addrs.inc, got {n}");

        assert!(audit_m5_addrs(".equ DCHCR, 0x03E3\n").is_err());
        assert!(audit_m5_addrs(".equ REG_FOO, 0x000003E3\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_LOW, 0x00008F3F\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_HI, 0x000096C0\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_WORK_LOW, 0x6A00FFFF\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_WORK_HI, 0x6A01C808\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_OK_CPU, 0x00008F40\n.equ SCRATCH_OK_WORK, 0x6A01C807\n").is_ok());
    }
}
