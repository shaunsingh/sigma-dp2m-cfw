//! static ARM946E-S and FR80 hardware-constraint auditors

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::elf::{self, Elf};
use crate::m6m::model::{ITCM, ModelSpec};

#[path = "audit_m5.rs"]
mod m5_binary;
pub use m5_binary::{M5AuditReport, audit_m5_image, enforce_m5_audit};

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
    pub depth_complete: bool,
    pub external_calls: usize,
    pub calls: usize,
    pub aligned_8_at_calls: bool,
    pub unaligned_call_vas: Vec<u32>,
    pub stack_errors: Vec<String>,
    pub worst_chain: Vec<(String, u32)>,
}

#[derive(Clone, Debug)]
pub struct StackSkip {
    pub va: u32,
    pub records: usize,
    pub category: &'static str,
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
    pub stack_skipped: Vec<StackSkip>,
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
            0xB000 | 0xB400 | 0xB500 | 0xBC00 | 0xBD00 | 0xBE00 => return (2, None), // ADD/SUB SP, PUSH/POP, BKPT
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

/// static control-flow analysis of stack frames, call alignment, and direct callees
#[derive(Clone, Debug)]
enum StackFlow {
    Next,
    Branch { target: u32, conditional: bool },
    Switch(Vec<u32>),
    Return { conditional: bool },
}

#[derive(Clone, Copy, Debug)]
enum StackCall {
    None,
    Direct(u32),
    Indirect,
}

#[derive(Clone, Debug)]
struct StackInsn {
    next: u32,
    sp_delta: i32,
    cond: u8,
    conditional: bool,
    flow: StackFlow,
    call: StackCall,
}

#[derive(Debug)]
struct StackBlock {
    start: u32,
    max_delta: i32,
    calls: Vec<(u32, i32, StackCall)>,
    edges: Vec<(u32, i32)>,
    return_deltas: Vec<i32>,
    tail_targets: Vec<(u32, i32)>,
}

#[derive(Clone, Debug)]
struct FunctionStack {
    local_frame: u32,
    calls: usize,
    indirect_calls: usize,
    unaligned_calls: Vec<u32>,
    callees: Vec<(u32, u32)>, // (callee_va, max SP depth at call/tail-call site)
    errors: Vec<String>,
}

const MAX_STACK_STATES_PER_BLOCK: usize = 16;

// stock DP1M (0xA0168A3E/0xA0168A52) and DP2M (0xA0168826/0xA016883A) execute 4 B push {lr} before HOOK_CALL
const SP_MOD4_ENTRY_HOOKS: &[&str] = &["af_near_limit_hook", "af_far_limit_hook"];

// mid-function HOOK_BL/switch8 hooks in hooks.S that enter after a stock caller's push and pop that frame on early return
const CALLER_EPILOGUE_HOOKS: &[(&str, i32)] = &[
    ("iso50_clamp_1", 4),
    ("iso50_clamp_2", 4),
    ("tv_idx_to_code_hook", 4),
    ("tv_idx_to_q16_hook", 4),
    ("menu_hook", 8),
    ("str_hook", 16),
    ("bkt5_hook", 16),
    ("icon_hook", 16),
    ("expo_switch_hook", 16),
];

fn caller_epilogue_frame(name: &str) -> i32 {
    CALLER_EPILOGUE_HOOKS
        .iter()
        .find(|&&(n, _)| n == name)
        .map_or(0, |&(_, frame)| frame)
}

fn analyze_function_stack(
    va: u32,
    size: u32,
    is_thumb: bool,
    bytes: &[u8],
    map_marks: &BTreeMap<u32, MapKind>,
    entry_sp_mod8: i32,
    caller_frame: i32,
) -> Result<FunctionStack, String> {
    let end = va.checked_add(size).ok_or("function address overflow")?;
    let mut insns = BTreeMap::new();
    let mut errors = BTreeSet::new();
    let mut off = 0usize;
    let mut cur_kind = if is_thumb { MapKind::Thumb } else { MapKind::Arm };
    while off < bytes.len() && off < size as usize {
        let pc = va + off as u32;
        if let Some(&kind) = map_marks.get(&pc) {
            cur_kind = kind;
        }
        if cur_kind == MapKind::Data {
            let next = map_marks
                .range((pc + 1)..)
                .next()
                .map_or(end, |(&next, _)| next.min(end));
            off = (next - va) as usize;
            continue;
        }
        let mut insn = StackInsn {
            next: pc + if cur_kind == MapKind::Arm { 4 } else { 2 },
            sp_delta: 0,
            cond: 0xE,
            conditional: false,
            flow: StackFlow::Next,
            call: StackCall::None,
        };
        match cur_kind {
            MapKind::Data => unreachable!(),
            MapKind::Thumb => {
                if off + 2 > bytes.len() {
                    break;
                }
                let hw = u16::from_be_bytes([bytes[off], bytes[off + 1]]);
                if (hw & 0xF800) == 0xF000 && off + 4 <= bytes.len() {
                    let lo = u16::from_be_bytes([bytes[off + 2], bytes[off + 3]]);
                    let is_bl = (lo & 0xF800) == 0xF800;
                    let is_blx = (lo & 0xF801) == 0xE800;
                    if is_bl || is_blx {
                        let imm = (((u32::from(hw & 0x7FF) << 12) | (u32::from(lo & 0x7FF) << 1)) as i32) << 9 >> 9;
                        let target = (pc + 4).wrapping_add(imm as u32);
                        insn.next = pc + 4;
                        insn.call = StackCall::Direct(if is_blx { target & !3 } else { target & !1 });
                    }
                } else if (hw & 0xFE00) == 0xB400 {
                    let regs = (hw & 0x00FF).count_ones() + u32::from((hw >> 8) & 1);
                    insn.sp_delta = (regs * 4) as i32;
                } else if (hw & 0xFF80) == 0xB080 {
                    insn.sp_delta = i32::from(hw & 0x7F) * 4;
                } else if (hw & 0xFF80) == 0xB000 {
                    insn.sp_delta = -i32::from(hw & 0x7F) * 4;
                } else if (hw & 0xFE00) == 0xBC00 {
                    let regs = (hw & 0x00FF).count_ones() + u32::from((hw >> 8) & 1);
                    insn.sp_delta = -((regs * 4) as i32);
                    if hw & 0x0100 != 0 {
                        insn.flow = StackFlow::Return { conditional: false };
                    }
                } else if (hw & 0xFF80) == 0x4780 {
                    insn.call = StackCall::Indirect;
                } else if (hw & 0xFF80) == 0x4700 || hw == 0x46F7 {
                    insn.flow = StackFlow::Return { conditional: false };
                } else if (hw & 0xF000) == 0xD000 && hw & 0x0F00 != 0x0F00 {
                    let imm = i32::from((hw & 0xFF) as u8 as i8) * 2;
                    insn.conditional = true;
                    insn.flow = StackFlow::Branch {
                        target: (pc + 4).wrapping_add(imm as u32),
                        conditional: true,
                    };
                } else if (hw & 0xF800) == 0xE000 {
                    let imm = ((i32::from(hw & 0x7FF) << 21) >> 20) as u32;
                    insn.flow = StackFlow::Branch {
                        target: (pc + 4).wrapping_add(imm),
                        conditional: false,
                    };
                } else if (hw & 0xFF00) == 0x4400 {
                    let rd = (hw & 7) | ((hw >> 4) & 8);
                    if rd == 13 {
                        errors.insert(format!("{pc:#010x}: unsupported dynamic Thumb SP write"));
                    } else if rd == 15 && map_marks.get(&(pc + 2)) == Some(&MapKind::Data) {
                        // Thumb-1 relative switch table: add pc, rM followed by $d byte/halfword offset table
                        let tbl_start = pc + 2;
                        let tbl_end = map_marks
                            .range((tbl_start + 1)..)
                            .next()
                            .map_or(end, |(&next, _)| next.min(end));
                        let prev_ldrh = off >= 4
                            && (u16::from_be_bytes([bytes[off - 4], bytes[off - 3]]) & 0xF800) == 0x8800;
                        let mut targets = BTreeSet::new();
                        let t0 = (tbl_start - va) as usize;
                        let t1 = ((tbl_end - va) as usize).min(bytes.len());
                        if prev_ldrh {
                            let mut k = t0;
                            while k + 2 <= t1 {
                                let step = u16::from_be_bytes([bytes[k], bytes[k + 1]]) as u32;
                                let tgt = (pc + 4).wrapping_add(step * 2);
                                if tgt >= tbl_end && tgt < end && (tgt & 1) == 0 {
                                    targets.insert(tgt);
                                }
                                k += 2;
                            }
                        } else {
                            for &b in &bytes[t0..t1] {
                                let tgt = (pc + 4).wrapping_add(u32::from(b) * 2);
                                if tgt >= tbl_end && tgt < end && (tgt & 1) == 0 {
                                    targets.insert(tgt);
                                }
                            }
                        }
                        if targets.is_empty() {
                            errors.insert(format!("{pc:#010x}: empty Thumb switch table at {tbl_start:#010x}"));
                        } else {
                            insn.flow = StackFlow::Switch(targets.into_iter().collect());
                        }
                    }
                } else if (hw & 0xFF00) == 0x4600 {
                    let rd = (hw & 7) | ((hw >> 4) & 8);
                    if rd == 13 {
                        errors.insert(format!("{pc:#010x}: unsupported dynamic Thumb SP write"));
                    } else if rd == 15 && map_marks.get(&(pc + 2)) == Some(&MapKind::Data) {
                        // Thumb-1 absolute switch table: mov pc, rM followed by $d 32-bit target table
                        let tbl_start = (pc + 2 + 3) & !3;
                        let tbl_end = map_marks
                            .range((pc + 3)..)
                            .next()
                            .map_or(end, |(&next, _)| next.min(end));
                        let mut targets = BTreeSet::new();
                        let mut k = (tbl_start.saturating_sub(va)) as usize;
                        let t1 = ((tbl_end - va) as usize).min(bytes.len());
                        while k + 4 <= t1 {
                            let raw = u32::from_be_bytes(bytes[k..k + 4].try_into().unwrap());
                            let tgt = raw & !1;
                            if tgt >= tbl_end && tgt < end {
                                targets.insert(tgt);
                            }
                            k += 4;
                        }
                        if targets.is_empty() {
                            errors.insert(format!("{pc:#010x}: empty Thumb absolute switch table at {tbl_start:#010x}"));
                        } else {
                            insn.flow = StackFlow::Switch(targets.into_iter().collect());
                        }
                    }
                }
            }
            MapKind::Arm => {
                if off + 4 > bytes.len() {
                    break;
                }
                let w = u32::from_be_bytes(bytes[off..off + 4].try_into().unwrap());
                let cond = w >> 28;
                let conditional = cond != 0xE && cond != 0xF;
                insn.cond = cond as u8;
                insn.conditional = conditional;
                if (w & 0x0FFF_0000) == 0x092D_0000 {
                    insn.sp_delta = ((w & 0xFFFF).count_ones() * 4) as i32;
                } else if (w & 0x0FFF_0000) == 0x08BD_0000 {
                    insn.sp_delta = -(((w & 0xFFFF).count_ones() * 4) as i32);
                    if w & 0x8000 != 0 {
                        insn.flow = StackFlow::Return { conditional };
                    }
                } else if (w & 0x0FFF_0000) == 0x052D_0000 {
                    // STR rT, [sp, #-imm12]!
                    insn.sp_delta = (w & 0xFFF) as i32;
                } else if (w & 0x0FFF_0000) == 0x049D_0000 {
                    // LDR rT, [sp], #+imm12
                    insn.sp_delta = -((w & 0xFFF) as i32);
                    if ((w >> 12) & 0xF) == 15 {
                        insn.flow = StackFlow::Return { conditional };
                    }
                } else if (w & 0x0FFF_F000) == 0x024D_D000 {
                    let imm = (w & 0xFF).rotate_right(((w >> 8) & 0xF) * 2);
                    insn.sp_delta = imm as i32;
                } else if (w & 0x0FFF_F000) == 0x028D_D000 {
                    let imm = (w & 0xFF).rotate_right(((w >> 8) & 0xF) * 2);
                    insn.sp_delta = -(imm as i32);
                } else if (w & 0xFE00_0000) == 0xFA00_0000 || (cond != 0xF && (w & 0x0F00_0000) == 0x0B00_0000) {
                    let imm24 = ((w & 0x00FF_FFFF) as i32) << 8 >> 6;
                    let h = if cond == 0xF { ((w >> 24) & 1) * 2 } else { 0 };
                    let target = (pc + 8).wrapping_add(imm24 as u32).wrapping_add(h);
                    insn.call = StackCall::Direct(target & !1);
                } else if (w & 0x0FFF_FFF0) == 0x012F_FF30 {
                    insn.call = StackCall::Indirect;
                } else if (w & 0x0F7F_F000) == 0x051F_F000 {
                    // ARM PC-relative jump: ldr pc, [pc, #+-imm12] (e.g. ITCM trampoline ldr pc, [pc, #-4])
                    let imm12 = w & 0xFFF;
                    let pool_va = if (w & 0x0080_0000) != 0 {
                        (pc + 8).wrapping_add(imm12)
                    } else {
                        (pc + 8).wrapping_sub(imm12)
                    };
                    if pool_va >= va && pool_va + 4 <= va + bytes.len() as u32 {
                        let p = (pool_va - va) as usize;
                        let target = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) & !1;
                        insn.flow = StackFlow::Branch { target, conditional };
                    } else {
                        errors.insert(format!("{pc:#010x}: ARM ldr pc pool {pool_va:#010x} outside function"));
                    }
                } else if (w & 0x0FFF_FFF0) == 0x012F_FF10 || (w & 0x0FFF_FFFF) == 0x01A0_F00E {
                    insn.flow = StackFlow::Return { conditional };
                } else if cond != 0xF && (w & 0x0F00_0000) == 0x0A00_0000 {
                    let imm = ((w & 0x00FF_FFFF) as i32) << 8 >> 6;
                    insn.flow = StackFlow::Branch {
                        target: (pc + 8).wrapping_add(imm as u32),
                        conditional,
                    };
                } else if cond != 0xF
                    && (w & 0x0C00_0000) == 0
                    && (w & 0x0190_0000) != 0x0100_0000
                    && ((w >> 12) & 0xF) == 13
                {
                    errors.insert(format!("{pc:#010x}: unsupported dynamic ARM SP write"));
                } else if cond != 0xF && (w & 0x0C10_0000) == 0x0410_0000 && ((w >> 12) & 0xF) == 13 {
                    errors.insert(format!("{pc:#010x}: unsupported ARM load into SP"));
                }
            }
        }
        let next_pc = insn.next;
        insns.insert(pc, insn);
        off = (next_pc - va) as usize;
    }

    let is_fused_cond_sp_branch = |insn: &StackInsn| -> Option<(u32, u32)> {
        if !insn.conditional || insn.sp_delta == 0 || !matches!(insn.flow, StackFlow::Next) {
            return None;
        }
        let next = insns.get(&insn.next)?;
        if next.conditional
            && next.cond == insn.cond
            && let StackFlow::Branch { target, conditional: true } = next.flow
        {
            return Some((target, next.next));
        }
        None
    };

    let mut starts = BTreeSet::from([va]);
    for insn in insns.values() {
        match &insn.flow {
            StackFlow::Next => {
                if is_fused_cond_sp_branch(insn).is_none()
                    && insn.conditional
                    && insn.sp_delta != 0
                    && insn.next < end
                {
                    starts.insert(insn.next);
                }
            }
            StackFlow::Branch { target, conditional } => {
                if *target >= va && *target < end {
                    starts.insert(*target);
                }
                if *conditional && insn.next < end {
                    starts.insert(insn.next);
                }
            }
            StackFlow::Switch(targets) => {
                for &target in targets {
                    if target >= va && target < end {
                        starts.insert(target);
                    }
                }
            }
            StackFlow::Return { conditional } => {
                if *conditional && insn.next < end {
                    starts.insert(insn.next);
                }
            }
        }
    }

    let starts: Vec<u32> = starts.into_iter().collect();
    let mut blocks = Vec::new();
    for &start in &starts {
        let mut pc = start;
        let mut cur_delta = 0i32;
        let mut block = StackBlock {
            start,
            max_delta: 0,
            calls: Vec::new(),
            edges: Vec::new(),
            return_deltas: Vec::new(),
            tail_targets: Vec::new(),
        };
        loop {
            if pc != start && starts.binary_search(&pc).is_ok() {
                block.edges.push((pc, cur_delta));
                break;
            }
            let Some(insn) = insns.get(&pc) else {
                errors.insert(format!("{pc:#010x}: control flow reaches undecoded data or function boundary"));
                break;
            };
            if insn.conditional {
                match &insn.flow {
                    StackFlow::Return { .. } => {
                        let taken_delta = cur_delta + insn.sp_delta;
                        block.max_delta = block.max_delta.max(taken_delta);
                        block.return_deltas.push(taken_delta);
                        if insn.next >= end {
                            errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                        } else {
                            block.edges.push((insn.next, cur_delta));
                        }
                        break;
                    }
                    StackFlow::Branch { target, .. } => {
                        if *target >= va && *target < end {
                            block.edges.push((*target, cur_delta));
                        } else {
                            block.tail_targets.push((*target, cur_delta));
                        }
                        if insn.next >= end {
                            errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                        } else {
                            block.edges.push((insn.next, cur_delta));
                        }
                        break;
                    }
                    StackFlow::Switch(targets) => {
                        for &target in targets {
                            block.edges.push((target, cur_delta));
                        }
                        break;
                    }
                    StackFlow::Next => {
                        if !matches!(insn.call, StackCall::None) {
                            block.calls.push((pc, cur_delta, insn.call));
                        }
                        if insn.sp_delta != 0 {
                            let taken_delta = cur_delta + insn.sp_delta;
                            block.max_delta = block.max_delta.max(taken_delta);
                            if let Some((target, fallthrough)) = is_fused_cond_sp_branch(insn) {
                                if target >= va && target < end {
                                    block.edges.push((target, taken_delta));
                                } else {
                                    block.tail_targets.push((target, taken_delta));
                                }
                                if fallthrough >= end {
                                    errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                                } else {
                                    block.edges.push((fallthrough, cur_delta));
                                }
                                break;
                            }
                            if insn.next >= end {
                                errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                            } else {
                                block.edges.push((insn.next, cur_delta));
                                block.edges.push((insn.next, taken_delta));
                            }
                            break;
                        }
                        if insn.next >= end {
                            errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                            break;
                        }
                        pc = insn.next;
                    }
                }
            } else {
                cur_delta += insn.sp_delta;
                block.max_delta = block.max_delta.max(cur_delta);
                if !matches!(insn.call, StackCall::None) {
                    block.calls.push((pc, cur_delta, insn.call));
                }
                match &insn.flow {
                    StackFlow::Next => {
                        if insn.next >= end {
                            errors.insert(format!("{pc:#010x}: control flow falls off function end {end:#010x}"));
                            break;
                        }
                        pc = insn.next;
                    }
                    StackFlow::Branch { target, .. } => {
                        if *target >= va && *target < end {
                            block.edges.push((*target, cur_delta));
                        } else {
                            block.tail_targets.push((*target, cur_delta));
                        }
                        break;
                    }
                    StackFlow::Switch(targets) => {
                        for &target in targets {
                            block.edges.push((target, cur_delta));
                        }
                        break;
                    }
                    StackFlow::Return { .. } => {
                        block.return_deltas.push(cur_delta);
                        break;
                    }
                }
            }
        }
        block.edges.sort_unstable();
        block.edges.dedup();
        blocks.push(block);
    }

    let block_indices: BTreeMap<u32, usize> = blocks.iter().enumerate().map(|(i, b)| (b.start, i)).collect();
    let mut states: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); blocks.len()];
    let mut work = VecDeque::from([(0usize, 0i32)]);
    let mut local_frame = 0u32;
    let mut unaligned = BTreeSet::new();
    while let Some((index, entry_delta)) = work.pop_front() {
        if states[index].contains(&entry_delta) {
            continue;
        }
        if states[index].len() >= MAX_STACK_STATES_PER_BLOCK {
            return Err(format!(
                "stack state limit exceeded at {:#010x} ({MAX_STACK_STATES_PER_BLOCK} deltas)",
                blocks[index].start
            ));
        }
        if !states[index].is_empty() {
            errors.insert(format!(
                "{:#010x}: conflicting join SP deltas {:?} and {entry_delta}",
                blocks[index].start, states[index]
            ));
        }
        states[index].insert(entry_delta);
        let block = &blocks[index];
        local_frame = local_frame.max((entry_delta + block.max_delta).max(0) as u32);
        for &ret_delta in &block.return_deltas {
            let exit_delta = entry_delta + ret_delta;
            if exit_delta < -caller_frame {
                errors.insert(format!("{:#010x}: SP rises above entry by {} B", block.start, -exit_delta));
            }
        }
        for &(target, tail_delta) in &block.tail_targets {
            let exit_delta = entry_delta + tail_delta;
            if exit_delta < 0 {
                errors.insert(format!(
                    "{:#010x}: SP rises above entry by {} B before tail call {target:#010x}",
                    block.start, -exit_delta
                ));
            }
        }
        for &(pc, relative, call) in &block.calls {
            let intra_fn = matches!(call, StackCall::Direct(target) if target >= va && target < end && target != va);
            if !intra_fn && (entry_sp_mod8 + entry_delta + relative) & 7 != 0 {
                unaligned.insert(pc);
            }
            if let StackCall::Direct(target) = call
                && target == va
                && block.tail_targets.iter().any(|&(t, _)| t == target)
            {
                errors.insert(format!("{pc:#010x}: ambiguous direct tail call"));
            }
        }
        for &(successor, edge_delta) in &block.edges {
            let exit_delta = entry_delta + edge_delta;
            if exit_delta < 0 {
                errors.insert(format!("{:#010x}: SP rises above entry by {} B", block.start, -exit_delta));
            }
            let Some(&next) = block_indices.get(&successor) else {
                errors.insert(format!("{successor:#010x}: branch target has no decoded instruction"));
                continue;
            };
            work.push_back((next, exit_delta));
        }
    }

    let reachable = |i: usize| !states[i].is_empty();
    let calls = blocks
        .iter()
        .enumerate()
        .filter(|&(i, _)| reachable(i))
        .map(|(_, b)| b.calls.len())
        .sum();
    let indirect_calls = blocks
        .iter()
        .enumerate()
        .filter(|&(i, _)| reachable(i))
        .flat_map(|(_, b)| &b.calls)
        .filter(|&&(_, _, call)| matches!(call, StackCall::Indirect))
        .count();
    // analyze any intra-function local assembly helpers (bl .Llocal inside va..end) and track exact
    // SP depth at every direct call / tail-call site so sibling paths never overcount stack depth
    let mut intra_targets = BTreeSet::new();
    let mut external_callees: BTreeMap<u32, u32> = BTreeMap::new();
    for (i, b) in blocks.iter().enumerate() {
        if !reachable(i) {
            continue;
        }
        for &(_, relative, call) in &b.calls {
            if let StackCall::Direct(target) = call {
                let call_sp = states[i].iter().map(|&d| (d + relative).max(0) as u32).max().unwrap_or(0);
                if target >= va && target < end && target != va {
                    intra_targets.insert((target, call_sp));
                } else {
                    external_callees
                        .entry(target)
                        .and_modify(|d| *d = (*d).max(call_sp))
                        .or_insert(call_sp);
                }
            }
        }
        for &(t, tail_delta) in &b.tail_targets {
            let tail_sp = states[i].iter().map(|&d| (d + tail_delta).max(0) as u32).max().unwrap_or(0);
            external_callees
                .entry(t)
                .and_modify(|d| *d = (*d).max(tail_sp))
                .or_insert(tail_sp);
        }
    }
    for (sub_va, caller_depth) in intra_targets {
        let sub_off = (sub_va - va) as usize;
        if sub_off < bytes.len() {
            let sub_thumb = map_marks
                .range(..=sub_va)
                .next_back()
                .map_or(is_thumb, |(_, &k)| k == MapKind::Thumb);
            if let Ok(sub) = analyze_function_stack(
                sub_va,
                end - sub_va,
                sub_thumb,
                &bytes[sub_off..],
                map_marks,
                (entry_sp_mod8 + caller_depth as i32) & 7,
                0,
            ) {
                local_frame = local_frame.max(caller_depth.saturating_add(sub.local_frame));
                unaligned.extend(sub.unaligned_calls);
                for (callee, sub_sp) in sub.callees {
                    let combined = caller_depth.saturating_add(sub_sp);
                    external_callees
                        .entry(callee)
                        .and_modify(|d| *d = (*d).max(combined))
                        .or_insert(combined);
                }
                errors.extend(sub.errors);
            }
        }
    }
    let callees = external_callees.into_iter().collect();
    Ok(FunctionStack {
        local_frame,
        calls,
        indirect_calls,
        unaligned_calls: unaligned.into_iter().collect(),
        callees,
        errors: errors.into_iter().collect(),
    })
}

/// audit a linked `m6m.elf` against all ARM946E-S hardware constraints
type FnCache = HashMap<u32, Result<FunctionStack, String>>;

struct DepthSummary {
    max_depth: u32,
    complete: bool,
    external_calls: usize,
    unaligned_calls: BTreeSet<u32>,
    errors: BTreeSet<String>,
    chain: Vec<(u32, u32)>,
}

fn summarize_call_depth(va: u32, cache: &FnCache, visiting: &mut Vec<u32>) -> DepthSummary {
    if visiting.contains(&va) {
        let cycle_frame = match cache.get(&va) {
            Some(Ok(f)) => f.local_frame,
            _ => 0,
        };
        return DepthSummary {
            max_depth: cycle_frame,
            complete: false,
            external_calls: 0,
            unaligned_calls: BTreeSet::new(),
            errors: BTreeSet::new(),
            chain: vec![(va, cycle_frame)],
        };
    }
    let Some(entry) = cache.get(&va) else {
        return DepthSummary {
            max_depth: 0,
            complete: false,
            external_calls: 1,
            unaligned_calls: BTreeSet::new(),
            errors: BTreeSet::new(),
            chain: Vec::new(),
        };
    };
    let function = match entry {
        Ok(f) => f,
        Err(e) => {
            let mut errors = BTreeSet::new();
            errors.insert(format!("{va:#010x}: {e}"));
            return DepthSummary {
                max_depth: 0,
                complete: false,
                external_calls: 0,
                unaligned_calls: BTreeSet::new(),
                errors,
                chain: Vec::new(),
            };
        }
    };
    visiting.push(va);
    let mut complete = function.indirect_calls == 0;
    let mut external_calls = function.indirect_calls;
    let mut unaligned_calls: BTreeSet<u32> = function.unaligned_calls.iter().copied().collect();
    let mut errors: BTreeSet<String> = function.errors.iter().cloned().collect();
    let mut best_depth = function.local_frame;
    let mut best_chain = vec![(va, function.local_frame)];
    for &(callee, call_sp) in &function.callees {
        let sub = summarize_call_depth(callee, cache, visiting);
        complete &= sub.complete;
        external_calls += sub.external_calls;
        unaligned_calls.extend(sub.unaligned_calls);
        errors.extend(sub.errors);
        let cand = call_sp.saturating_add(sub.max_depth);
        if cand > best_depth {
            best_depth = cand;
            let mut chain = Vec::with_capacity(1 + sub.chain.len());
            chain.push((va, call_sp));
            chain.extend(sub.chain);
            best_chain = chain;
        }
    }
    visiting.pop();
    DepthSummary {
        max_depth: best_depth,
        complete,
        external_calls,
        unaligned_calls,
        errors,
        chain: best_chain,
    }
}
pub fn audit_m6m_elf(elf_bytes: &[u8], spec: &ModelSpec) -> Result<M6mAuditReport, String> {
    let elf = Elf::parse(elf_bytes)?;

    // 1. M6M flash cave (charged by LMA), ITCM overlay (checked by VMA), & payload .bss usage
    let mut used_map: HashMap<&'static str, u32> = HashMap::new();
    let mut unplaced_sections: Vec<String> = Vec::new();
    let mut exec_in_hle: Vec<String> = Vec::new();
    let mut itcm_used: u32 = 0;
    let itcm_limit: u32 = ITCM.1 - ITCM.0;
    let mut itcm_errors: Vec<String> = Vec::new();
    let mut bss_start = u32::MAX;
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

    // 2. Linker veneer/thunk check + per-section ARM mapping symbols ($a/$t/$d) + ITCM no-data rule
    let mut veneers = Vec::new();
    let mut sec_marks: HashMap<usize, BTreeMap<u32, MapKind>> = HashMap::new();
    let mut data_ranges: Vec<(u32, u32)> = Vec::new();
    let mut sym_by_va: BTreeMap<u32, (&str, u32, bool, usize)> = BTreeMap::new();
    let exec_ranges: Vec<(u32, u32, usize)> = elf
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| (s.flags & elf::SHF_EXECINSTR) != 0 && s.size > 0)
        .map(|(i, s)| (s.addr, s.addr.saturating_add(s.size), i))
        .collect();
    let find_exec_sec = |va: u32| -> Option<usize> {
        exec_ranges
            .iter()
            .find(|&&(lo, hi, _)| va >= lo && va < hi)
            .map(|&(_, _, idx)| idx)
    };
    for s in &elf.symbols {
        let shndx = s.shndx as usize;
        let alloc_sec = elf
            .sections
            .get(shndx)
            .is_some_and(|sec| (sec.flags & elf::SHF_ALLOC) != 0);
        let va = s.value & !1;
        let in_itcm = alloc_sec && va >= ITCM.0 && va < ITCM.1;
        let in_code_space = s.value >= 0xA000_0000 || in_itcm;
        if is_veneer_name(&s.name) {
            veneers.push(format!("{} @ {:#010x}", s.name, s.value));
        }
        if let Some(k) = mapping_kind(&s.name) {
            if alloc_sec {
                if k == MapKind::Data && in_itcm {
                    itcm_errors.push(format!(
                        "mapping symbol '{}' ($d data/literal pool) placed in single-port ITCM @ {va:#010x}",
                        s.name
                    ));
                }
                sec_marks.entry(shndx).or_default().insert(va, k);
            }
        } else if (s.info & 0x0F) == elf::STT_OBJECT && s.size > 0 && alloc_sec {
            if va < ITCM.1 {
                itcm_errors.push(format!("data object '{}' ({} B) placed in single-port ITCM @ {va:#010x}", s.name, s.size));
            } else if s.value >= 0xA000_0000 {
                data_ranges.push((s.value, s.value.saturating_add(s.size)));
            }
        } else if !s.name.is_empty() && s.size > 0 && in_code_space && find_exec_sec(va).is_some() {
            sym_by_va.insert(va, (&s.name, s.size, (s.value & 1) != 0, shndx));
        }
    }

    // 3. ARMv5TE-only opcode audit across every SHF_EXECINSTR section (scoped per section)
    let empty_marks = BTreeMap::new();
    let mut arm_insns = 0usize;
    let mut thumb_insns = 0usize;
    let mut bad_opcodes = Vec::new();
    for (shndx, sec) in elf
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| (s.flags & elf::SHF_EXECINSTR) != 0 && s.size > 0)
    {
        let marks = sec_marks.get(&shndx).unwrap_or(&empty_marks);
        let mut off = 0usize;
        let mut cur_kind = marks
            .range(..=sec.addr)
            .next_back()
            .map_or(MapKind::Thumb, |(_, &k)| k);
        while off < sec.data.len() {
            let va = sec.addr + off as u32;
            if let Some(&k) = marks.get(&va) {
                cur_kind = k;
            }
            if let Some(&(_, end_va)) = data_ranges.iter().find(|&&(lo, hi)| va >= lo && va < hi) {
                let target = end_va.min(sec.addr + sec.size);
                off = ((target - sec.addr) as usize).max(off + 2);
                continue;
            }
            match cur_kind {
                MapKind::Data => {
                    let next_mark = marks.range((va + 1)..).next().map(|(&a, _)| a);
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
                    let next = (off + 4 <= sec.data.len()).then(|| u16::from_be_bytes([sec.data[off + 2], sec.data[off + 3]]));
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

    // 4. .dp2m.hooks section integrity: required, whole 16B records, kind/S3 bounds, zero overlaps
    let mut hooks = HookAudit { total: 0, by_kind: [0; 6], overlaps: Vec::new(), invalid: Vec::new() };
    let mut hook_code_targets: BTreeMap<u32, bool> = BTreeMap::new();
    let mut skip_counts: BTreeMap<(u32, &'static str), usize> = BTreeMap::new();
    if let Some(sec) = elf.section(".dp2m.hooks") {
        let (chunks, rem) = sec.data.as_chunks::<16>();
        if !rem.is_empty() {
            hooks.invalid.push(format!(".dp2m.hooks has {} trailing byte(s) (must be 16B records)", rem.len()));
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for chunk in chunks {
            let kind = u32::from_be_bytes(chunk[0..4].try_into().unwrap());
            let site = u32::from_be_bytes(chunk[4..8].try_into().unwrap());
            let target = u32::from_be_bytes(chunk[8..12].try_into().unwrap());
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
            let target_va = target & !1;
            match kind {
                1 | 2 | 5 => {
                    if find_exec_sec(target_va).is_some() {
                        hook_code_targets.entry(target_va).or_insert((target & 1) != 0);
                    } else {
                        *skip_counts.entry((target_va, "external")).or_insert(0) += 1;
                    }
                }
                3 => {
                    if find_exec_sec(target_va).is_some() {
                        hook_code_targets.entry(target_va).or_insert((target & 1) != 0);
                    } else {
                        *skip_counts.entry((target, "word")).or_insert(0) += 1;
                    }
                }
                4 => {
                    *skip_counts.entry((site, "half")).or_insert(0) += 1;
                }
                _ => {}
            }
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

    // helper to read bytes for any ELF symbol VA inside a specific section
    let slice_in_sec = |shndx: usize, target_va: u32, len: u32| -> Option<&[u8]> {
        let sec = elf.sections.get(shndx)?;
        if (sec.flags & elf::SHF_ALLOC) == 0 || sec.kind == elf::SHT_NOBITS || target_va < sec.addr {
            return None;
        }
        let rel = (target_va - sec.addr) as usize;
        let end = rel.checked_add(len as usize)?;
        (end <= sec.data.len()).then(|| &sec.data[rel..end])
    };

    // 5. Static stack-depth & 8-byte SP alignment audit on every .dp2m.hooks code target
    let mut fn_cache: FnCache = HashMap::new();
    for (&fva, &(nm, fsz, is_t, shndx)) in &sym_by_va {
        if let Some(bytes) = slice_in_sec(shndx, fva, fsz) {
            let marks = sec_marks.get(&shndx).unwrap_or(&empty_marks);
            let entry_sp_mod8 = if SP_MOD4_ENTRY_HOOKS.contains(&nm) { 4 } else { 0 };
            let caller_frame = caller_epilogue_frame(nm);
            fn_cache.insert(fva, analyze_function_stack(fva, fsz, is_t, bytes, marks, entry_sp_mod8, caller_frame));
        }
    }

    let mut hot_hooks = Vec::new();
    for (&va, &target_thumb) in &hook_code_targets {
        let shndx = find_exec_sec(va).ok_or_else(|| format!("hook target {va:#010x} not in executable section"))?;
        let sec = &elf.sections[shndx];
        let sec_end = sec.addr.saturating_add(sec.size);
        let (name, size, is_thumb) = if let Some(&(nm, sz, is_t, _)) = sym_by_va.get(&va) {
            (nm.to_owned(), sz, is_t)
        } else {
            let sym_match = elf
                .symbols
                .iter()
                .find(|s| !s.name.is_empty() && !s.name.starts_with('$') && (s.value & !1) == va && s.shndx as usize == shndx);
            let nm = sym_match.map_or_else(|| format!("hook_{va:#010x}"), |s| s.name.clone());
            let is_t = sym_match.map_or(target_thumb, |s| (s.value & 1) != 0);
            let next_va = elf
                .symbols
                .iter()
                .filter(|s| {
                    !s.name.is_empty()
                        && !s.name.starts_with('$')
                        && s.shndx as usize == shndx
                        && (s.value & !1) > va
                })
                .map(|s| s.value & !1)
                .min()
                .unwrap_or(sec_end)
                .min(sec_end);
            (nm, (next_va - va).min(256), is_t)
        };
        if let std::collections::hash_map::Entry::Vacant(e) = fn_cache.entry(va) {
            let bytes = slice_in_sec(shndx, va, size)
                .ok_or_else(|| format!("cannot slice '{name}' @ {va:#010x} ({size} B)"))?;
            let marks = sec_marks.get(&shndx).unwrap_or(&empty_marks);
            let entry_sp_mod8 = if SP_MOD4_ENTRY_HOOKS.contains(&name.as_str()) { 4 } else { 0 };
            let caller_frame = caller_epilogue_frame(&name);
            e.insert(analyze_function_stack(va, size, is_thumb, bytes, marks, entry_sp_mod8, caller_frame));
        }
        let (local_frame, calls) = match fn_cache.get(&va) {
            Some(Ok(f)) => (f.local_frame, f.calls),
            _ => (0, 0),
        };
        let summary = summarize_call_depth(va, &fn_cache, &mut Vec::new());
        let unaligned_call_vas: Vec<u32> = summary.unaligned_calls.into_iter().collect();
        let worst_chain = summary
            .chain
            .into_iter()
            .map(|(fva, bytes)| {
                let fname = sym_by_va
                    .get(&fva)
                    .map_or_else(|| format!("{fva:#010x}"), |&(nm, _, _, _)| nm.to_owned());
                (fname, bytes)
            })
            .collect();
        hot_hooks.push(StackAudit {
            name,
            va,
            size,
            is_thumb,
            local_frame,
            max_depth: summary.max_depth,
            depth_complete: summary.complete,
            external_calls: summary.external_calls,
            calls,
            aligned_8_at_calls: unaligned_call_vas.is_empty(),
            unaligned_call_vas,
            stack_errors: summary.errors.into_iter().collect(),
            worst_chain,
        });
    }
    let stack_skipped: Vec<StackSkip> = skip_counts
        .into_iter()
        .map(|((va, category), records)| StackSkip { va, records, category })
        .collect();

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
        stack_skipped,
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
        if !h.stack_errors.is_empty() {
            return Err(format!(
                "{}: hook '{}' stack analysis error(s): {:?}",
                r.model, h.name, h.stack_errors
            ));
        }
        if !h.aligned_8_at_calls {
            return Err(format!(
                "{}: hook '{}' SP not 8-byte aligned at calls {:x?}",
                r.model, h.name, h.unaligned_call_vas
            ));
        }
        if h.max_depth > 256 {
            let chain: Vec<String> = h.worst_chain.iter().map(|(n, b)| format!("{n}({b})")).collect();
            return Err(format!(
                "{}: hook '{}' static stack depth {} > 256 B: {}",
                r.model,
                h.name,
                h.max_depth,
                chain.join(" -> ")
            ));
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
        .first().map_or_else(|| root.join("out"), std::path::PathBuf::from);
    let elf_path = if out_dir.is_file() {
        std::borrow::Cow::Borrowed(out_dir.as_path())
    } else if out_dir.join("m6m/m6m.elf").is_file() {
        std::borrow::Cow::Owned(out_dir.join("m6m/m6m.elf"))
    } else {
        std::borrow::Cow::Owned(out_dir.join("m6m.elf"))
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

    let (mut skip_word, mut skip_half, mut skip_ext) = (0usize, 0usize, 0usize);
    for s in &rep.stack_skipped {
        match s.category {
            "word" => skip_word += s.records,
            "half" => skip_half += s.records,
            _ => skip_ext += s.records,
        }
        let _ = s.va;
    }
    println!(
        "\n== Hook Static Stack & 8-Byte SP Alignment ({} code targets; skipped: {} word, {} half, {} external)",
        rep.hot_hooks.len(),
        skip_word,
        skip_half,
        skip_ext
    );
    for h in &rep.hot_hooks {
        let depth_tag = if h.depth_complete { "" } else { "+" };
        println!(
            "  {:<28} {:#010x} {:<5} {:4} B  frame={:<3} B  depth={:<3}{} B  calls={:<2}  ext={:<2}  8B={}",
            h.name,
            h.va,
            if h.is_thumb { "Thumb" } else { "ARM" },
            h.size,
            h.local_frame,
            h.max_depth,
            depth_tag,
            h.calls,
            h.external_calls,
            if h.aligned_8_at_calls { "OK" } else { "FAIL" }
        );
    }

    enforce_m6m_audit(&rep)?;
    let firm_path = out_dir.join("Firm.bin");
    let stock_path = crate::default_stock_path(root, model);
    if out_dir.is_file() {
        println!("\n  M5 FR80  : skipped (ELF-only input)");
    } else if !firm_path.is_file() {
        println!("\n  M5 FR80  : skipped (no {})", firm_path.display());
    } else if !stock_path.is_file() {
        println!("\n  M5 FR80  : skipped (no stock ROM at {})", stock_path.display());
    } else {
        let stock = crate::read(&stock_path)?;
        let (stock_model, stock_s2) = crate::m5::extract_stock_s2(&stock)?;
        if stock_model != Some(model) {
            return Err(format!("{} is not a stock {} package", stock_path.display(), model.name()));
        }
        let manifest = crate::m5::m5_build_manifest_in(stock_s2, &root.join("firmware/m5"), &crate::Config::default())?;
        let report = audit_m5_image(model.name(), &crate::read(&firm_path)?, stock_s2, &manifest)?;
        print_m5_summary(&report);
        for slot in &report.slots {
            println!("    {:<23} {:7}/{:<7} B  ({} B free)", slot.name, slot.used, slot.limit, slot.free());
        }
        enforce_m5_audit(&report)?;
    }
    println!("\nAUDIT: PASS");
    Ok(())
}

pub fn print_m5_summary(r: &M5AuditReport) {
    println!(
        "  M5 FR80 ({}): {} instructions, {} hooks, Bank A {}/{} B ({} B free), Bank B {} B diff, tail {} B diff, checksum {}",
        r.model, r.insns_checked, r.hook_sites_checked, r.bank_a_used, r.bank_a_limit,
        r.bank_a_limit.saturating_sub(r.bank_a_used), r.bank_b_diff_bytes, r.tail_diff_bytes,
        if r.checksum_ok { "OK" } else { "FAIL" }
    );
    println!(
        "    errors: {} delay-slot, {} r13, {} DCHCR/SRAM, {} stack, {} overlap, {} unreachable, {} hook, {} target",
        r.delay_slot_errors.len(), r.reg_hazard_errors.len(), r.dchcr_and_sram_errors.len(),
        r.stack_balance_errors.len(), r.overlap_errors.len(), r.unreachable_sections.len(),
        r.hook_errors.len(), r.target_errors.len()
    );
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
            let p = std::env::var_os(env_key).map_or_else(|| root.join(rel), PathBuf::from);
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
    fn stack_analyzer_handles_conditional_arm_return_and_sp_mod4_entry() {
        let empty = BTreeMap::new();
        // ARM: STMFD sp!, {r4, lr}; LDMEQFD sp!, {r4, pc}; BL +0x10; LDMFD sp!, {r4, pc}
        let mut arm_fn = Vec::new();
        for w in [0xE92D_4010u32, 0x08BD_8010, 0xEB00_0004, 0xE8BD_8010] {
            arm_fn.extend_from_slice(&w.to_be_bytes());
        }
        let fs = analyze_function_stack(0xA005_0000, arm_fn.len() as u32, false, &arm_fn, &empty, 0, 0)
            .expect("conditional ARM return should analyze cleanly");
        assert_eq!(fs.local_frame, 8);
        assert_eq!(fs.calls, 1);
        assert!(fs.unaligned_calls.is_empty(), "fallthrough BL must see +8 SP, got {:x?}", fs.unaligned_calls);
        assert!(fs.errors.is_empty(), "unexpected errors: {:?}", fs.errors);

        // Thumb entry with SP % 8 == 4 (stock caller pushed {lr} before HOOK_CALL):
        // 4 B push {lr}; bl +8; pop {pc} -> SP realigned to 0 mod 8 at BL (PASS)
        let mut t4 = Vec::new();
        for hw in [0xB500u16, 0xF000, 0xF804, 0xBD00] {
            t4.extend_from_slice(&hw.to_be_bytes());
        }
        let fs_ok = analyze_function_stack(0xA005_1000, t4.len() as u32, true, &t4, &empty, 4, 0)
            .expect("sp_mod4 4B push should analyze");
        assert_eq!(fs_ok.local_frame, 4);
        assert!(fs_ok.unaligned_calls.is_empty(), "4B push at SP%8==4 must realign to 0 mod 8");
        assert!(fs_ok.errors.is_empty(), "unexpected errors: {:?}", fs_ok.errors);

        // 8 B push {r3, lr}; bl +8; pop {r3, pc} -> SP stays 4 mod 8 at BL (FAIL)
        let mut t8 = Vec::new();
        for hw in [0xB508u16, 0xF000, 0xF804, 0xBD08] {
            t8.extend_from_slice(&hw.to_be_bytes());
        }
        let fs_bad = analyze_function_stack(0xA005_1100, t8.len() as u32, true, &t8, &empty, 4, 0)
            .expect("sp_mod4 8B push should analyze");
        assert_eq!(fs_bad.local_frame, 8);
        assert_eq!(fs_bad.unaligned_calls, vec![0xA005_1102]);

        // ARM absolute ITCM trampoline: ldr pc, [pc, #-4]; .word 0x00000400 (with $d at +4)
        let mut tramp = Vec::new();
        tramp.extend_from_slice(&0xE51F_F004u32.to_be_bytes());
        tramp.extend_from_slice(&0x0000_0400u32.to_be_bytes());
        let tramp_marks = BTreeMap::from([(0xA010_0000, MapKind::Arm), (0xA010_0004, MapKind::Data)]);
        let fs_tramp = analyze_function_stack(0xA010_0000, 8, false, &tramp, &tramp_marks, 0, 0)
            .expect("ITCM trampoline should analyze cleanly");
        assert_eq!(fs_tramp.local_frame, 0);
        assert_eq!(fs_tramp.callees, vec![(0x0000_0400, 0)]);
        assert!(fs_tramp.errors.is_empty(), "unexpected trampoline errors: {:?}", fs_tramp.errors);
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
