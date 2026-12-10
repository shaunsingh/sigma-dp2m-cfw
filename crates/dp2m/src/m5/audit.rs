use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use dp2m_emu::fr80::emu::is_illegal_delay_slot_op;

use crate::m6m::audit::CaveStat;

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

/// audit `firmware/m5/addrs.inc` for forbidden DCHCR (`0x03E3`) references and SRAM bounds
pub fn audit_m5_addrs(src: &str) -> Result<usize, String> {
    let mut equ_count = 0usize;
    for (idx, raw) in src.lines().enumerate() {
        let lineno = idx + 1;
        let lower = raw.to_ascii_lowercase();
        if lower.contains("dchcr") {
            return Err(format!("addrs.inc:{lineno}: forbidden DCHCR reference"));
        }
        let code = raw.split("//").next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let code_lower = code.to_ascii_lowercase();
        if code_lower.contains("0x03e3") || code_lower.contains("0x3e3") {
            return Err(format!("addrs.inc:{lineno}: forbidden DCHCR address 0x03E3"));
        }
        let Some(rest) = code.strip_prefix(".equ") else {
            continue;
        };
        let rest = rest.trim();
        let Some((name, val_str)) = rest.split_once(',') else {
            return Err(format!("addrs.inc:{lineno}: malformed .equ directive '{code}'"));
        };
        let name = name.trim();
        let val_str = val_str.trim();
        let val = if let Some(hex) = val_str.strip_prefix("0x").or_else(|| val_str.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16)
        } else {
            val_str.parse::<u32>()
        }
        .map_err(|_| format!("addrs.inc:{lineno}: invalid .equ value '{val_str}' for {name}"))?;

        equ_count += 1;
        if val == M5_DCHCR_ADDR {
            return Err(format!("addrs.inc:{lineno}: {name} references forbidden DCHCR ({M5_DCHCR_ADDR:#06x})"));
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
                        "addrs.inc:{lineno}: {name} = {val:#010x} outside verified CPU SRAM {M5_CPU_SRAM_MIN:#010x}..={hi:#010x}"
                    ));
                }
            } else if in_work_sram_space {
                if !in_verified_work_sram(val) {
                    return Err(format!(
                        "addrs.inc:{lineno}: {name} = {val:#010x} outside verified Work SRAM ({M5_WORK_SRAM_NOR_MIN:#010x}..={M5_WORK_SRAM_NOR_MAX:#010x} | {M5_WORK_SRAM_T06_MIN:#010x}..={M5_WORK_SRAM_T06_MAX:#010x})"
                    ));
                }
            } else if !(0x8010_0000..0x8050_E000).contains(&val) {
                return Err(format!(
                    "addrs.inc:{lineno}: {name} = {val:#010x} outside verified SRAM/SDRAM scratch windows"
                ));
            }
        } else if in_cpu_sram_space && !(M5_CPU_SRAM_MIN..=M5_CPU_SRAM_MAX).contains(&val) {
            return Err(format!(
                "addrs.inc:{lineno}: {name} = {val:#010x} outside verified CPU SRAM {M5_CPU_SRAM_MIN:#010x}..={M5_CPU_SRAM_MAX:#010x}"
            ));
        } else if in_work_sram_space && !in_verified_work_sram(val) {
            return Err(format!(
                "addrs.inc:{lineno}: {name} = {val:#010x} outside verified Work SRAM ({M5_WORK_SRAM_NOR_MIN:#010x}..={M5_WORK_SRAM_NOR_MAX:#010x} | {M5_WORK_SRAM_T06_MIN:#010x}..={M5_WORK_SRAM_T06_MAX:#010x})"
            ));
        }
    }
    if equ_count == 0 {
        return Err("addrs.inc: no .equ definitions found".into());
    }
    Ok(equ_count)
}
use crate::m5::{self, DELTA, M5BuildManifest, M5HookKind, NOR_END_OFF, S2_LEN};

const BANK_B_START: u32 = 0x0038_0000;
const STOCK_START: u32 = 0x0048_0000;
const BANK_A_START: u32 = 0x005D_0000;
const NOR_END: u32 = NOR_END_OFF as u32 + DELTA;

#[derive(Clone, Debug)]
pub struct M5AuditReport {
    pub model: &'static str,
    pub bank_a_used: u32,
    pub bank_a_limit: u32,
    pub bank_b_diff_bytes: usize,
    pub tail_diff_bytes: usize,
    pub checksum_ok: bool,
    pub hook_sites_checked: usize,
    pub insns_checked: usize,
    pub delay_slot_errors: Vec<String>,
    pub reg_hazard_errors: Vec<String>,
    pub dchcr_and_sram_errors: Vec<String>,
    pub stack_balance_errors: Vec<String>,
    pub overlap_errors: Vec<String>,
    pub unreachable_sections: Vec<&'static str>,
    pub slots: Vec<CaveStat>,
    pub(super) hook_errors: Vec<String>,
    pub(super) target_errors: Vec<String>,
}

pub fn enforce_m5_audit(r: &M5AuditReport) -> Result<(), String> {
    let mut errors = Vec::new();
    for findings in [
        &r.delay_slot_errors, &r.reg_hazard_errors, &r.dchcr_and_sram_errors,
        &r.stack_balance_errors, &r.overlap_errors, &r.hook_errors, &r.target_errors,
    ] {
        errors.extend(findings.iter().cloned());
    }
    for section in &r.unreachable_sections {
        errors.push(format!("unreachable code section {section}"));
    }
    if r.bank_a_used > r.bank_a_limit {
        errors.push(format!("Bank A uses {} B, limit {} B", r.bank_a_used, r.bank_a_limit));
    }
    if r.bank_b_diff_bytes != 0 || r.tail_diff_bytes != 0 {
        errors.push(format!("Bank B: {} B diff, tail: {} B diff", r.bank_b_diff_bytes, r.tail_diff_bytes));
    }
    if !r.checksum_ok {
        errors.push("M5 checksum mismatch".into());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("{} M5 FR80 static audit failed:\n  {}", r.model, errors.join("\n  ")))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Next,
    Jump,
    Cond,
    Call,
    Return,
}

#[derive(Clone, Copy)]
struct Insn {
    va: u32,
    op: u16,
    len: u32,
    imm: Option<u32>,
}

impl Insn {
    fn hi(self) -> u8 { (self.op >> 8) as u8 }
    fn signed_lo(self) -> i32 { i32::from(self.op as i8) }
    fn ri(self) -> u16 { self.op & 15 }
    fn rj(self) -> u16 { (self.op >> 4) & 15 }
    fn end(self) -> u32 { self.va + self.len }

    fn delayed(self) -> bool {
        matches!(self.hi(), 0xD8..=0xDF | 0xF0..=0xFF) || matches!(self.op, 0x9F00..=0x9F20)
    }

    fn flow(self) -> Flow {
        match self.op {
            0x9720 | 0x9730 | 0x9F20 => Flow::Return,
            0x9700..=0x970F | 0x9F00..=0x9F0F | 0xE000..=0xE0FF | 0xF000..=0xF0FF => Flow::Jump,
            0x9710..=0x971F | 0x9F10..=0x9F1F | 0xD000..=0xDFFF => Flow::Call,
            0xE200..=0xEFFF | 0xF200..=0xFFFF => Flow::Cond,
            _ => Flow::Next, // bno never branches but bno:d still has a delay slot
        }
    }

    fn direct_target(self) -> Option<u32> {
        let disp = match self.hi() {
            0xD0..=0xDF => (i32::from((self.op << 5) as i16) >> 5) * 2,
            0xE0..=0xFF => self.signed_lo() * 2,
            _ => return None,
        };
        Some(self.end().wrapping_add_signed(disp))
    }

    fn indirect_reg(self) -> Option<u16> {
        matches!(self.op, 0x9700..=0x971F | 0x9F00..=0x9F1F).then(|| self.ri())
    }
}

fn image_bytes(image: &[u8], va: u32, len: usize) -> Option<&[u8]> {
    let start = va.checked_sub(DELTA)? as usize;
    image.get(start..start.checked_add(len)?)
}

fn decode(name: &str, va: u32, bytes: &[u8], r: &mut M5AuditReport) -> Vec<Insn> {
    let mut insns = Vec::new();
    let mut off = 0;
    while off < bytes.len() {
        let at = va + off as u32;
        let Some(op) = bytes[off..].first_chunk::<2>().copied().map(u16::from_be_bytes) else {
            r.delay_slot_errors.push(format!("{name}: truncated FR80 word at {at:#08x}"));
            break;
        };
        let len = match op {
            0x9F80..=0x9F8F => 6,
            0x9B00..=0x9BFF | 0x9FC0..=0x9FFF => 4,
            _ => 2,
        };
        let Some(raw) = bytes.get(off..off + len) else {
            r.delay_slot_errors.push(format!("{name}: truncated {len}-byte FR80 instruction at {at:#08x}"));
            break;
        };
        let imm = match op {
            0x9B00..=0x9BFF => Some((u32::from((op >> 4) & 15) << 16) | u32::from(u16::from_be_bytes([raw[2], raw[3]]))),
            0x9F80..=0x9F8F => Some(u32::from_be_bytes(raw[2..].try_into().expect("4-byte imm"))),
            _ => None,
        };
        insns.push(Insn { va: at, op, len: len as u32, imm });
        if op >> 8 <= 2 && op & 15 == 13 {
            r.reg_hazard_errors.push(format!("{name}: indexed load writes r13 at {at:#08x} ({op:#06x})"));
        }
        off += len;
    }
    r.insns_checked += insns.len();
    insns
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    BankA,
    BankB,
    Hook,
}

struct Section {
    name: &'static str,
    place: Place,
    range: std::ops::Range<u32>,
    insns: Vec<Insn>,
}

#[derive(Default)]
struct Graph {
    sites: BTreeMap<u32, (usize, usize)>,
    slots: BTreeSet<u32>,
    targets: BTreeMap<u32, Vec<u32>>,
    code_pointers: BTreeMap<u32, u32>,
}

impl Graph {
    fn build(sections: &[Section], image: &[u8], manifest: &M5BuildManifest, r: &mut M5AuditReport) -> Self {
        let mut g = Self::default();
        let mut transfer_loads = Vec::new();
        for (si, s) in sections.iter().enumerate() {
            for (i, &insn) in s.insns.iter().enumerate() {
                g.sites.insert(insn.va, (si, i));
                if insn.delayed() {
                    match s.insns.get(i + 1) {
                        Some(slot) => {
                            g.slots.insert(slot.va);
                            if slot.len != 2 || is_illegal_delay_slot_op(slot.op) {
                                r.delay_slot_errors.push(format!(
                                    "{}: illegal delay slot at {:#08x} ({:#06x}) after {:#08x}",
                                    s.name, slot.va, slot.op, insn.va
                                ));
                            }
                        }
                        None => r.delay_slot_errors.push(format!("{}: missing delay slot at {:#08x}", s.name, insn.end())),
                    }
                }
            }
        }
        for s in sections {
            for (i, &insn) in s.insns.iter().enumerate() {
                if let Some(dst) = insn.direct_target() {
                    g.validate_target(sections, s, insn.va, dst, r);
                    if insn.flow() != Flow::Next {
                        g.targets.insert(insn.va, vec![dst]);
                    }
                } else if let Some(reg) = insn.indirect_reg() {
                    let prev = i.checked_sub(1).map(|p| s.insns[p]);
                    let targets = if let Some(imm) = prev.filter(|p| p.len == 6 && p.ri() == reg).and_then(|p| p.imm) {
                        transfer_loads.push((s.name, insn.va));
                        vec![imm]
                    } else if let Some(targets) = jump_table(&s.insns[..i], reg, image, manifest) {
                        transfer_loads.push((s.name, s.insns[i - 1].va));
                        transfer_loads.push((s.name, insn.va));
                        targets
                    } else {
                        Vec::new()
                    };
                    if targets.is_empty() && s.place != Place::Hook {
                        r.target_errors.push(format!("{}: unresolved register transfer at {:#08x}", s.name, insn.va));
                    }
                    for &dst in &targets {
                        g.validate_target(sections, s, insn.va, dst, r);
                        if s.place == Place::BankA
                            && g.sites.get(&dst).is_some_and(|&(si, _)| sections[si].place == Place::BankB)
                        {
                            r.target_errors.push(format!("{}: indirect transfer at {:#08x} into Bank B at {dst:#08x}", s.name, insn.va));
                        }
                    }
                    g.targets.insert(insn.va, targets);
                }
                if insn.len == 6
                    && let Some(dst) = insn.imm
                    && let Some(&(si, _)) = g.sites.get(&dst)
                    && sections[si].place == Place::BankA
                    && s.insns.get(i + 1).and_then(|op| op.indirect_reg()) != Some(insn.ri())
                {
                    g.validate_target(sections, s, insn.va, dst, r);
                    g.code_pointers.insert(insn.va, dst);
                }
            }
        }
        // an adjacent ldi is not a proven transfer target if control can bypass it
        let alternate_entries: BTreeSet<u32> = g.targets.values().flatten().copied()
            .chain(g.code_pointers.values().copied()).chain(manifest.entry_points.iter().copied()).collect();
        for (name, va) in transfer_loads {
            if alternate_entries.contains(&va) || g.slots.contains(&va) {
                r.target_errors.push(format!("{name}: transfer sequence at {va:#08x} can bypass target load"));
            }
        }
        g
    }

    fn validate_target(&self, sections: &[Section], s: &Section, from: u32, dst: u32, r: &mut M5AuditReport) {
        if self.slots.contains(&dst) {
            r.delay_slot_errors.push(format!("{}: transfer at {from:#08x} targets delay slot {dst:#08x}", s.name));
        }
        let valid = self.sites.get(&dst).is_some_and(|&(si, _)| sections[si].place != Place::Hook)
            || (dst & 1 == 0 && (STOCK_START..BANK_A_START).contains(&dst)
                && (!sections.iter().any(|s| s.range.contains(&dst)) || self.sites.contains_key(&dst)));
        if !valid {
            r.target_errors.push(format!("{}: invalid transfer at {from:#08x} to {dst:#010x}", s.name));
        }
    }

    fn targets(&self, va: u32) -> &[u32] {
        self.targets.get(&va).map_or(&[], Vec::as_slice)
    }

    fn slot(s: &Section, i: usize) -> Option<Insn> {
        s.insns[i].delayed().then(|| s.insns.get(i + 1).copied()).flatten()
    }

    fn fallthrough(s: &Section, i: usize) -> Option<u32> {
        let insn = s.insns[i];
        if matches!(insn.flow(), Flow::Return | Flow::Jump) {
            return None;
        }
        if insn.delayed() {
            return Self::slot(s, i).map(Insn::end);
        }
        Some(insn.end())
    }
}

fn jump_table(before: &[Insn], reg: u16, image: &[u8], manifest: &M5BuildManifest) -> Option<Vec<u32>> {
    let [.., base, load] = before else { return None };
    if base.len != 6 || load.hi() != 0 || load.ri() != reg || ![13, load.rj()].contains(&base.ri()) || load.rj() == 13 {
        return None;
    }
    let va = base.imm?;
    let data = manifest.data_regions.iter().find(|d| d.va == va)?;
    let bytes = image_bytes(image, va, data.len as usize)?;
    if va & 3 != 0 || bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    Some(bytes.as_chunks::<4>().0.iter().copied().map(u32::from_be_bytes).collect())
}

fn find_unreachable(sections: &[Section], g: &Graph, manifest: &M5BuildManifest, r: &mut M5AuditReport) {
    let mut queue = VecDeque::from(manifest.entry_points.clone());
    let mut seen = BTreeSet::new();
    let mut reached = BTreeSet::new();
    for &va in &manifest.entry_points {
        if !g.sites.get(&va).is_some_and(|&(si, _)| sections[si].place != Place::Hook) || g.slots.contains(&va) {
            r.target_errors.push(format!("invalid manifest entry point {va:#08x}"));
        }
    }
    while let Some(va) = queue.pop_front() {
        let Some(&(si, i)) = g.sites.get(&va) else { continue };
        let s = &sections[si];
        if s.place == Place::Hook || g.slots.contains(&va) || !seen.insert(va) {
            continue;
        }
        reached.insert(si);
        queue.extend(g.targets(va));
        queue.extend(Graph::fallthrough(s, i));
        queue.extend(g.code_pointers.get(&va));
        if let Some(slot) = Graph::slot(s, i) {
            queue.extend(g.code_pointers.get(&slot.va));
        }
    }
    r.unreachable_sections.extend(sections.iter().enumerate()
        .filter(|(i, s)| s.place == Place::BankA && !reached.contains(i)).map(|(_, s)| s.name));
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stack {
    delta: i64,
    frames: Vec<i64>,
}

impl Stack {
    fn step(&mut self, op: Insn) -> Result<(), &'static str> {
        if !self.frames.is_empty() && op.hi() != 0x0F && op.op != 0x9F90
            && literal_uses(op).overwritten & (1 << 14) != 0
        {
            return Err("r14 overwritten inside an enter frame");
        }
        match op.op {
            0x0F00..=0x0FFF => {
                self.frames.push(self.delta);
                self.delta -= i64::from(op.op as u8) * 4;
            }
            0x9F90 => self.delta = self.frames.pop().ok_or("leave without enter")?,
            0x1700..=0x170F | 0x1780..=0x178F | 0x1790 | 0x0B00..=0x0BFF => self.delta -= 4,
            0x070F | 0x8D80..=0x8DFF => return Err("stack pointer loaded from memory"),
            0x0700..=0x070E | 0x0780..=0x078F | 0x0790 | 0x1B00..=0x1BFF => self.delta += 4,
            0xA300..=0xA3FF => self.delta += i64::from(op.signed_lo()) * 4,
            0x8C00..=0x8D7F => self.delta += i64::from((op.op as u8).count_ones()) * 4,
            0x8E00..=0x8FFF => self.delta -= i64::from((op.op as u8).count_ones()) * 4,
            _ if register_dest(op) == Some(15) => return Err("unmodeled write to r15"),
            _ => {}
        }
        Ok(())
    }
}

fn check_stack(sections: &[Section], g: &Graph, entries: &[u32], r: &mut M5AuditReport) {
    let mut roots = BTreeSet::from_iter(entries.iter().copied());
    let mut remaining = BTreeSet::new();
    let mut incoming = BTreeSet::new();
    for s in sections.iter().filter(|s| s.place != Place::Hook) {
        remaining.insert(s.range.start);
        for (i, insn) in s.insns.iter().enumerate() {
            if g.slots.contains(&insn.va) {
                continue;
            }
            incoming.extend(Graph::fallthrough(s, i));
            incoming.extend(g.targets(insn.va));
            if insn.flow() == Flow::Call {
                roots.extend(g.targets(insn.va));
            }
            roots.extend(g.code_pointers.get(&insn.va));
        }
    }
    let mut disconnected = g.sites.iter()
        .filter(|&(va, &(si, _))| sections[si].place != Place::Hook && !g.slots.contains(va) && !incoming.contains(va))
        .map(|(&va, _)| va).collect::<BTreeSet<_>>();
    let mut seen = BTreeMap::new();
    let mut queue: VecDeque<_> = roots.into_iter().map(|va| (va, Stack::default())).collect();
    while let Some((va, mut state)) = queue.pop_front().or_else(|| {
        // check disconnected block roots before using section starts for isolated cycles
        disconnected.pop_first().or_else(|| remaining.pop_first()).map(|va| (va, Stack::default()))
    }) {
        let Some(&(si, i)) = g.sites.get(&va) else { continue };
        let s = &sections[si];
        if s.place == Place::Hook || g.slots.contains(&va) {
            continue;
        }
        remaining.remove(&va);
        disconnected.remove(&va);
        if let Some(prior) = seen.get(&va) {
            if prior != &state {
                r.stack_balance_errors.push(format!("{}: inconsistent r15/frame state at {va:#08x}: {prior:?} vs {state:?}", s.name));
            }
            continue;
        }
        seen.insert(va, state.clone());
        let insn = s.insns[i];
        for op in std::iter::once(insn).chain(Graph::slot(s, i)) {
            if let Err(reason) = state.step(op) {
                r.stack_balance_errors.push(format!("{}: {reason} at {:#08x}", s.name, op.va));
            }
        }
        if insn.flow() == Flow::Return && state.delta != 0 {
            r.stack_balance_errors.push(format!("{}: return at {va:#08x} with r15 delta {}", s.name, state.delta));
        }
        if matches!(insn.flow(), Flow::Jump | Flow::Cond) {
            for &dst in g.targets(va) {
                if (STOCK_START..BANK_A_START).contains(&dst) {
                    if state.delta != 0 {
                        r.stack_balance_errors.push(format!("{}: stock tail transfer at {va:#08x} with r15 delta {}", s.name, state.delta));
                    }
                } else {
                    queue.push_back((dst, state.clone()));
                }
            }
        }
        if let Some(next) = Graph::fallthrough(s, i) {
            if g.sites.get(&next).is_some_and(|&(ns, _)| sections[ns].place == s.place) {
                queue.push_back((next, state));
            } else {
                r.stack_balance_errors.push(format!("{}: falls off section at {next:#08x}", s.name));
            }
        }
    }
    for s in sections.iter().filter(|s| s.place != Place::Hook) {
        for (i, &insn) in s.insns.iter().enumerate() {
            if seen.contains_key(&insn.va) || g.slots.contains(&insn.va) {
                continue;
            }
            let stock_tail = matches!(insn.flow(), Flow::Jump | Flow::Cond)
                && g.targets(insn.va).iter().any(|dst| (STOCK_START..BANK_A_START).contains(dst));
            let falls_off = Graph::fallthrough(s, i).is_some_and(|next| next >= s.range.end && !g.sites.contains_key(&next));
            if insn.flow() == Flow::Return || stock_tail || falls_off {
                r.stack_balance_errors.push(format!("{}: no r15 state for exit at {:#08x}", s.name, insn.va));
            }
        }
    }
}

fn check_overlaps(mut spans: Vec<(&str, u32, u32)>, kind: &str, errors: &mut Vec<String>) {
    spans.sort_unstable_by_key(|&(_, start, end)| (start, end));
    for (i, &(name, start, end)) in spans.iter().enumerate() {
        for &(other, other_start, _) in &spans[i + 1..] {
            if other_start >= end {
                break;
            }
            errors.push(format!("{kind} overlap: {name} at {start:#08x} and {other} at {other_start:#08x}"));
        }
    }
}

fn register_dest(op: Insn) -> Option<u16> {
    match op.hi() {
        0x00..=0x06 | 0x20..=0x2F | 0x40..=0x4F | 0x60..=0x6F
        | 0x82 | 0x8B | 0x92 | 0x9A | 0x9B | 0xA0..=0xA2 | 0xA4..=0xA7 | 0xAC..=0xAE
        | 0xB0..=0xB2 | 0xB4..=0xB7 | 0xB8..=0xBA | 0xC0..=0xCF => Some(op.ri()),
        0x07 if op.rj() == 0 => Some(op.ri()),
        0x08..=0x0A => Some(13),
        0x97 if (8..=11).contains(&op.rj()) => Some(op.ri()),
        0x9F if op.len == 6 => Some(op.ri()),
        _ => None,
    }
}

#[derive(Default)]
struct Uses {
    address: u16,
    scalar: u16,
    overwritten: u16,
}

fn literal_uses(op: Insn) -> Uses {
    let ri = 1 << op.ri();
    let rj = 1 << op.rj();
    let mut u = Uses { overwritten: register_dest(op).map_or(0, |r| 1 << r), ..Uses::default() };
    match op.hi() {
        0x00..=0x02 => u.address = rj | (1 << 13),
        0x03 | 0x07 => u.address = 1 << 15,
        0x04..=0x06 => u.address = rj,
        0x0F => u.overwritten |= 1 << 14,
        0x10..=0x12 => { u.address = rj | (1 << 13); u.scalar = ri; }
        0x13 | 0x17 => {
            u.address = 1 << 15;
            if op.hi() == 0x13 || op.rj() == 0 { u.scalar = ri; }
        }
        0x14..=0x16 => { u.address = rj; u.scalar = ri; }
        0x20..=0x2F | 0x40..=0x4F | 0x60..=0x6F => u.address = 1 << 14,
        0x30..=0x3F | 0x50..=0x5F | 0x70..=0x7F => { u.address = 1 << 14; u.scalar = ri; }
        0x84..=0x86 | 0x94..=0x96 | 0x9C..=0x9E => { u.address = ri; u.scalar = rj; }
        0x8C => u.overwritten = op.op & 0xFF,
        0x8D => u.overwritten = op.op << 8,
        0x8E | 0x8F => u.scalar = u16::from((op.op as u8).reverse_bits()) << ((op.hi() & 1) * 8),
        0x82 | 0x92 | 0x9A | 0xA2 | 0xA6 | 0xA7 | 0xAA..=0xAF | 0xB2 | 0xB6 | 0xBA | 0xBB | 0xBF => u.scalar = ri | rj,
        0xA0 | 0xA1 | 0xA4 | 0xA5 | 0xA8 | 0xA9 | 0xB0 | 0xB1 | 0xB4 | 0xB5 | 0xB8 | 0xB9 => u.scalar = ri,
        0x97 | 0x9F if op.indirect_reg().is_some() => u.address = ri,
        0x97 if (8..=11).contains(&op.rj()) => u.scalar = ri,
        0x9F if op.op == 0x9F90 => u.overwritten |= 1 << 14,
        _ => {}
    }
    u
}

fn verified_offset(source: Insn, op: Insn, value: u32, regs: u16) -> bool {
    // fill-grid offset from the halo-grid write pointer, and the two channel 1/2
    // corner offsets from the SpatialGain table pointer, at their decoded use sites
    regs == 1 << 13 && matches!((source.va, value, op.va, op.op),
        (0x5D_1B0A, 0x2200, 0x5D_1B0E, 0x1282)
        | (0x76_2AE2, 0x3E28, 0x76_2AF6, 0x0070)
        | (0x76_2AE6, 0x3F5C, 0x76_2B00, 0x0070))
}

fn verified_frame_use(op: Insn, regs: u16) -> bool {
    if regs != 1 << 14 {
        return false;
    }
    let width = match op.hi() {
        0x20..=0x3F => 4,
        0x40..=0x5F => 2,
        0x60..=0x7F => 1,
        _ => return false,
    };
    let addr = (M5_CPU_SRAM_MAX + 1).wrapping_add_signed(((op.op >> 4) as i8 as i32) * width);
    addr >= M5_CPU_SRAM_MIN && addr <= M5_CPU_SRAM_MAX + 1 - width as u32
}

// follow the loaded value and register copies until overwritten, using actual operand roles
fn literal_is_safe(source: Insn, value: u32, sections: &[Section], g: &Graph) -> Result<(), String> {
    let mut queue = VecDeque::from([(source.end(), 1u16 << source.ri(), Vec::<u32>::new())]);
    let mut visited = BTreeMap::new();
    let mut used = false;
    while let Some((va, mut regs, returns)) = queue.pop_front() {
        let prior: &mut u16 = visited.entry((va, returns.clone())).or_default();
        regs &= !*prior;
        if regs == 0 {
            continue;
        }
        *prior |= regs;
        let Some(&(si, i)) = g.sites.get(&va) else { continue };
        let s = &sections[si];
        let insn = s.insns[i];
        for op in std::iter::once(insn).chain(Graph::slot(s, i)) {
            let u = literal_uses(op);
            let address_regs = regs & u.address;
            if address_regs != 0 {
                if verified_offset(source, op, value, address_regs)
                    || (value == M5_CPU_SRAM_MAX + 1 && source.ri() == 14 && verified_frame_use(op, address_regs))
                {
                    used = true;
                } else {
                    return Err(format!("used as an address at {:#08x} ({:#06x})", op.va, op.op));
                }
            }
            used |= regs & u.scalar != 0;
            let copy = op.hi() == 0x8B && regs & (1 << op.rj()) != 0;
            // an adjustment to a loaded base is still a use of that base
            let adjusted = matches!(op.hi(), 0xA0..=0xA2 | 0xA4..=0xA7 | 0xAC..=0xAE)
                || (matches!(op.hi(), 0xB0 | 0xB4 | 0xB8) && op.rj() == 0);
            let retained = if adjusted { regs & (1 << op.ri()) } else { 0 };
            regs &= !u.overwritten;
            regs |= retained;
            if copy {
                regs |= 1 << op.ri();
            }
        }
        let next = Graph::fallthrough(s, i);
        let mut external = false;
        for &dst in g.targets(va) {
            if g.sites.get(&dst).is_some_and(|&(ts, _)| sections[ts].place != Place::Hook) {
                let mut path = returns.clone();
                if insn.flow() == Flow::Call && let Some(next) = next {
                    if path.contains(&next) {
                        return Err(format!("recursive literal flow at {va:#08x}"));
                    }
                    path.push(next);
                }
                queue.push_back((dst, regs, path));
            } else {
                external = true;
            }
        }
        if insn.flow() == Flow::Return || (insn.flow() == Flow::Jump && external) {
            if let Some((&ret, path)) = returns.split_last() {
                let regs = if external { regs & 0xFF00 } else { regs };
                queue.push_back((ret, regs, path.to_vec()));
            }
        } else if let Some(next) = next && (insn.flow() != Flow::Call || external) {
            // stock calls clobber volatile registers, local calls follow the decoded return path
            let regs = if insn.flow() == Flow::Call { regs & 0xFF00 } else { regs };
            queue.push_back((next, regs, returns));
        }
    }
    if used { Ok(()) } else { Err("no verified scalar or indexed-frame use".into()) }
}

fn check_literals(sections: &[Section], g: &Graph, r: &mut M5AuditReport) {
    for s in sections.iter().filter(|s| s.place == Place::BankA) {
        for &insn in &s.insns {
            let Some(value) = insn.imm else { continue };
            let forbidden_cpu = (0x2000..0x1_0000).contains(&value)
                && !(M5_CPU_SRAM_MIN..=M5_CPU_SRAM_MAX).contains(&value);
            let forbidden_work = (0x6A00_0000..0x6A04_0000).contains(&value) && !in_verified_work_sram(value);
            let reason = if value == M5_DCHCR_ADDR {
                "forbidden DCHCR".into()
            } else if forbidden_work {
                "outside verified Work SRAM".into()
            } else if forbidden_cpu {
                match literal_is_safe(insn, value, sections, g) {
                    Ok(()) => continue,
                    Err(reason) => format!("outside verified CPU SRAM: {reason}"),
                }
            } else {
                continue;
            };
            r.dchcr_and_sram_errors.push(format!("{}: {reason}, immediate {value:#010x} at {:#08x}", s.name, insn.va));
        }
    }
}

pub fn audit_m5_image(
    model: &'static str, s2_built: &[u8], s2_stock: &[u8], manifest: &M5BuildManifest,
) -> Result<M5AuditReport, String> {
    if s2_built.len() != S2_LEN || s2_stock.len() != S2_LEN {
        return Err(format!("{model}: expected two {S2_LEN}-byte M5 images, got {} and {}", s2_built.len(), s2_stock.len()));
    }
    let diff = |range: std::ops::Range<usize>| {
        s2_built[range.clone()].iter().zip(&s2_stock[range]).filter(|(a, b)| a != b).count()
    };
    let mut r = M5AuditReport {
        model,
        bank_a_used: manifest.bank_a_used_end.saturating_sub(manifest.bank_a_start),
        bank_a_limit: manifest.nor_end.saturating_sub(manifest.bank_a_start),
        bank_b_diff_bytes: diff((BANK_B_START - DELTA) as usize..(STOCK_START - DELTA) as usize),
        tail_diff_bytes: diff(NOR_END_OFF..S2_LEN),
        checksum_ok: m5::m5_checksum(s2_built) == m5::stored_checksum(s2_built),
        hook_sites_checked: manifest.hook_sites.len(),
        insns_checked: 0,
        delay_slot_errors: Vec::new(),
        reg_hazard_errors: Vec::new(),
        dchcr_and_sram_errors: Vec::new(),
        stack_balance_errors: Vec::new(),
        overlap_errors: Vec::new(),
        unreachable_sections: Vec::new(),
        slots: Vec::new(),
        hook_errors: Vec::new(),
        target_errors: Vec::new(),
    };
    if manifest.bank_a_start != BANK_A_START || manifest.nor_end != NOR_END || manifest.bank_a_used_end < BANK_A_START {
        r.overlap_errors.push("invalid Bank A manifest bounds".into());
    }
    let mut bank_a = Vec::new();
    let mut sections = Vec::new();
    for (name, va, len, limit, place) in manifest.code_regions.iter()
        .map(|s| (s.name, s.va, s.len, s.limit, Some(Place::BankA)))
        .chain(manifest.data_regions.iter().map(|s| (s.name, s.va, s.len, s.limit, None)))
        .chain(manifest.bank_b_code_regions.iter().map(|s| (s.name, s.va, s.len, s.limit, Some(Place::BankB))))
    {
        let in_a = place != Some(Place::BankB);
        let (lo, hi) = if in_a { (manifest.bank_a_start, manifest.nor_end) } else { (BANK_B_START, STOCK_START) };
        if in_a {
            r.slots.push(CaveStat { name, used: len, limit: limit.saturating_sub(va) });
        }
        let Some(end) = va.checked_add(len) else {
            r.overlap_errors.push(format!("{name}: section end overflows"));
            continue;
        };
        if va < lo || limit > hi || end > limit || len == 0 || (in_a && end > manifest.bank_a_used_end) {
            r.overlap_errors.push(format!("{name}: invalid placement {va:#08x}..{end:#08x} (limit {limit:#08x})"));
        }
        if in_a {
            bank_a.push((name, va, end));
        }
        if let Some(place) = place {
            if va & 1 != 0 {
                r.overlap_errors.push(format!("{name}: unaligned code start {va:#08x}"));
            }
            let Some(bytes) = image_bytes(s2_built, va, len as usize) else {
                r.overlap_errors.push(format!("{name}: missing image bytes"));
                continue;
            };
            sections.push(Section { name, place, range: va..end, insns: decode(name, va, bytes, &mut r) });
        }
    }
    check_overlaps(bank_a, "Bank A", &mut r.overlap_errors);
    check_overlaps(sections.iter().filter(|s| s.place == Place::BankB)
        .map(|s| (s.name, s.range.start, s.range.end)).collect(), "Bank B code", &mut r.overlap_errors);

    let mut hook_spans = Vec::new();
    for h in &manifest.hook_sites {
        let va = h.site_va;
        let len = h.patch_bytes.len();
        let end = va.checked_add(u32::try_from(len).unwrap_or(u32::MAX));
        if va & 1 != 0 || va < STOCK_START || end.is_none_or(|end| end > BANK_A_START)
            || len == 0 || len != h.expect_bytes.len()
        {
            r.hook_errors.push(format!("{}: invalid hook bounds or alignment at {va:#08x}", h.name));
        }
        if image_bytes(s2_stock, va, h.expect_bytes.len()) != Some(h.expect_bytes.as_slice()) {
            r.hook_errors.push(format!("{}: stock expect bytes mismatch at {va:#08x}", h.name));
        }
        let Some(bytes) = image_bytes(s2_built, va, len) else {
            r.hook_errors.push(format!("{}: hook outside built image at {va:#08x}", h.name));
            continue;
        };
        if bytes != h.patch_bytes {
            r.hook_errors.push(format!("{}: built patch bytes mismatch at {va:#08x}", h.name));
        }
        let insns = decode(h.name, va, bytes, &mut r);
        let matches_target = match (h.kind, h.target_va, insns.as_slice()) {
            (M5HookKind::Ldi32R12, Some(dst), [load]) => load.op == 0x9F8C && load.imm == Some(dst),
            (M5HookKind::InlineJmpR12, Some(dst), [load, jmp]) => {
                load.op == 0x9F8C && load.imm == Some(dst) && jmp.op == 0x970C
            }
            (M5HookKind::InlineCode, None, _) => true,
            _ => false,
        };
        if !matches_target || h.target_va.is_some_and(|dst| dst & 1 != 0
            || !sections.iter().any(|s| s.place != Place::Hook && s.range.start == dst))
        {
            r.hook_errors.push(format!("{}: hook target {:?} is not the encoded start of placed code", h.name, h.target_va));
        }
        if let Some(end) = end {
            hook_spans.push((h.name, va, end));
            sections.push(Section { name: h.name, place: Place::Hook, range: va..end, insns });
        }
    }
    check_overlaps(hook_spans, "hook", &mut r.overlap_errors);
    for (i, a) in manifest.scratch_slots.iter().enumerate() {
        let end = u64::from(a.va) + u64::from(a.len);
        if a.len == 0 || a.phases == 0 || end > u64::from(u32::MAX) + 1 {
            r.overlap_errors.push(format!("{}: invalid scratch slot", a.name));
        }
        for b in &manifest.scratch_slots[i + 1..] {
            let b_end = u64::from(b.va) + u64::from(b.len);
            if a.phases & b.phases != 0 && u64::from(a.va) < b_end && u64::from(b.va) < end {
                r.overlap_errors.push(format!("scratch overlap: {} and {} (phases {:#04x})", a.name, b.name, a.phases & b.phases));
            }
        }
    }

    let mut equs = String::new();
    for s in &manifest.equ_symbols {
        let _ = writeln!(equs, ".equ {}, {:#010x}", s.name, s.va);
    }
    if let Err(e) = audit_m5_addrs(&equs) {
        r.dchcr_and_sram_errors.push(e);
    }
    let graph = Graph::build(&sections, s2_built, manifest, &mut r);
    check_literals(&sections, &graph, &mut r);
    check_stack(&sections, &graph, &manifest.entry_points, &mut r);
    find_unreachable(&sections, &graph, manifest, &mut r);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m5::{M5CodeRegion, M5DataRegion, M5EquSymbol, M5HookSite, M5ScratchSlot, ScratchPhase};
    use crate::{Config, FilmPack};
    use std::path::Path;

    #[test]
    fn real_dp2m_firm_passes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = crate::read(&root.join("data/DP2MV105.bin")).unwrap();
        let pack = FilmPack::load(&root.join("data/filmpack.bin")).unwrap();
        let (firm, manifest) = m5::build_m5_with_manifest(&fw, &pack, &root.join("firmware/m5"), &Config::default()).unwrap();
        let (model, stock) = m5::extract_stock_s2(&fw).unwrap();
        let report = audit_m5_image(model.unwrap().name(), &firm, stock, &manifest).unwrap();
        if let Err(err) = enforce_m5_audit(&report) {
            panic!("{err}");
        }
        assert_eq!(report.hook_sites_checked, 21);
        assert!(report.insns_checked > 5_000);
    }

    struct Fixture {
        built: Vec<u8>,
        stock: Vec<u8>,
        manifest: M5BuildManifest,
    }

    fn put(image: &mut [u8], va: u32, bytes: &[u8]) {
        let off = (va - DELTA) as usize;
        image[off..off + bytes.len()].copy_from_slice(bytes);
    }

    impl Fixture {
        fn new(ops: &[u16]) -> Self {
            let mut f = Self {
                built: vec![0; S2_LEN],
                stock: vec![0; S2_LEN],
                manifest: M5BuildManifest {
                    bank_a_start: BANK_A_START,
                    bank_a_used_end: BANK_A_START + 0x1000,
                    nor_end: NOR_END,
                    code_regions: Vec::new(),
                    bank_b_code_regions: Vec::new(),
                    data_regions: Vec::new(),
                    hook_sites: Vec::new(),
                    entry_points: vec![BANK_A_START],
                    scratch_slots: Vec::new(),
                    equ_symbols: vec![M5EquSymbol { name: "SCRATCH_CPU".into(), va: M5_CPU_SRAM_MIN }],
                },
            };
            f.code("entry", BANK_A_START, ops);
            f
        }

        fn code(&mut self, name: &'static str, va: u32, ops: &[u16]) {
            let bytes: Vec<u8> = ops.iter().flat_map(|op| op.to_be_bytes()).collect();
            let end = va + bytes.len() as u32;
            self.manifest.code_regions.push(M5CodeRegion { name, va, len: end - va, limit: end });
            put(&mut self.built, va, &bytes);
        }

        fn repair_checksum(&mut self) {
            let sum = m5::m5_checksum(&self.built);
            self.built[0x4C..0x50].copy_from_slice(&sum.to_be_bytes());
        }

        fn audit(&self) -> M5AuditReport {
            audit_m5_image("fixture", &self.built, &self.stock, &self.manifest).unwrap()
        }

        fn fail_with(&mut self, reason: &str) -> M5AuditReport {
            self.repair_checksum();
            let r = self.audit();
            let err = enforce_m5_audit(&r).unwrap_err();
            assert!(err.contains(reason), "expected {reason:?} in {err}");
            r
        }

        fn pass(&mut self) {
            self.repair_checksum();
            enforce_m5_audit(&self.audit()).unwrap();
        }
    }

    #[test]
    fn checks_all_delay_slot_forms_and_rejects_target_into_slot() {
        for delayed in [0xF002, 0xF202, 0xF102, 0xD802, 0x9F0C, 0x9F1C, 0x9F20] {
            for slot in [&[0x9B00, 0x1234][..], &[0x9F80, 0x1234, 0x5678], &[0x0F04], &[0x9FC0, 0x1234]] {
                let ops = [&[delayed][..], slot, &[0x9720]].concat();
                assert_ne!(Fixture::new(&ops).fail_with("illegal delay slot").delay_slot_errors, [] as [String; 0]);
            }
            Fixture::new(&[delayed]).fail_with("missing delay slot");
        }
        // first branch targets the nop after the delayed branch
        Fixture::new(&[0xE001, 0xF001, 0x9FA0, 0x9720]).fail_with("targets delay slot");
        Fixture::new(&[0x9F80, 0x1234]).fail_with("truncated 6-byte");
    }

    #[test]
    fn checks_indexed_load_hazard_in_banks_and_inline_patches() {
        for op in [0x000D, 0x010D, 0x020D] {
            let r = Fixture::new(&[op, 0x9720]).fail_with("indexed load writes r13");
            assert_eq!(r.reg_hazard_errors.len(), 1);
        }
        let mut f = Fixture::new(&[0x9720]);
        let hazard = [0x00, 0x0D, 0x97, 0x20];
        put(&mut f.stock, BANK_B_START, &hazard);
        put(&mut f.built, BANK_B_START, &hazard);
        f.manifest.bank_b_code_regions.push(M5CodeRegion {
            name: "bank_b", va: BANK_B_START, limit: BANK_B_START + 4, len: 4,
        });
        put(&mut f.built, STOCK_START, &hazard);
        f.manifest.hook_sites.push(M5HookSite {
            name: "inline", site_va: STOCK_START, expect_bytes: vec![0; 4], patch_bytes: hazard.to_vec(),
            target_va: None, kind: M5HookKind::InlineCode,
        });
        let r = f.fail_with("indexed load writes r13");
        assert_eq!(r.reg_hazard_errors.len(), 2);
        assert_eq!(r.bank_b_diff_bytes, 0);
    }

    #[test]
    fn checks_dchcr_sram_and_scalar_use() {
        Fixture::new(&[0x9B00, 0x03E3, 0xAA01, 0x9720]).fail_with("forbidden DCHCR");
        Fixture::new(&[0x9F80, 0, 0x03E3, 0x9720]).fail_with("forbidden DCHCR");
        Fixture::new(&[0x9B00, 0x8000, 0x9720]).fail_with("no verified scalar");
        Fixture::new(&[0x9B00, 0x8000, 0xAA01, 0x8B02, 0x0423, 0x9720]).fail_with("used as an address");
        Fixture::new(&[0x9B00, 0x8000, 0xA440, 0x0401, 0x9720]).fail_with("used as an address");
        Fixture::new(&[0x9F80, 0x6A01, 0x04D8, 0x0401, 0x9720]).fail_with("outside verified Work SRAM");
        Fixture::new(&[0x9B00, 0x8000, 0xAA01, 0x9720]).pass();
        Fixture::new(&[0x9B0E, 0x96C0, 0x2FF0, 0x9720]).pass();
        Fixture::new(&[0x9B0E, 0x96C0, 0x2000, 0x9720]).fail_with("used as an address");
        let mut f = Fixture::new(&[0x9720]);
        f.manifest.equ_symbols[0].va = 0x8F3F;
        f.fail_with("addrs.inc");
    }

    #[test]
    fn checks_stack_epilogues_tail_jumps_and_fallthrough() {
        Fixture::new(&[0x1700, 0x9720]).fail_with("r15 delta -4");
        Fixture::new(&[0x1700, 0x9F20, 0x0700]).pass();
        Fixture::new(&[0x0F08, 0x0F04, 0xA3FA, 0x9F90, 0x9F90, 0x9720]).pass();
        Fixture::new(&[0x0F08, 0xA308, 0x9720]).pass();
        Fixture::new(&[0x8EC0, 0x8F80, 0x8C03, 0x8D01, 0xA3FF, 0xA301, 0x9720]).pass();
        Fixture::new(&[0x0F04, 0x9F8E, 0, 0x2345, 0x9F90, 0x9720]).fail_with("r14 overwritten");
        Fixture::new(&[0xE201, 0x1700, 0x9720]).fail_with("inconsistent r15");
        Fixture::new(&[0x1700, 0x9F8C, 0x0048, 0x0010, 0x970C]).fail_with("stock tail transfer");
        Fixture::new(&[0x1700, 0x9F8C, 0x0048, 0x0010, 0x9F0C, 0x0700]).pass();
        Fixture::new(&[0x9FA0]).fail_with("falls off section");

        let mut f = Fixture::new(&[0x1700]);
        f.code("shared_epilogue", BANK_A_START + 2, &[0x0700, 0x9720]);
        f.pass();
    }

    #[test]
    fn checks_hook_bytes_overlap_and_exact_jump_targets() {
        let mut f = Fixture::new(&[0x9FA0, 0x9720]);
        let mut patch = vec![0x9F, 0x8C];
        patch.extend(BANK_A_START.to_be_bytes());
        patch.extend([0x97, 0x0C]);
        put(&mut f.built, STOCK_START, &patch);
        f.manifest.hook_sites.push(M5HookSite {
            name: "hook", site_va: STOCK_START, expect_bytes: vec![0; 8], patch_bytes: patch,
            target_va: Some(BANK_A_START), kind: M5HookKind::InlineJmpR12,
        });
        f.pass();
        put(&mut f.stock, STOCK_START, &[1]);
        f.fail_with("stock expect bytes mismatch");
        put(&mut f.built, STOCK_START + 5, &[2]);
        f.fail_with("built patch bytes mismatch");
        f.manifest.hook_sites[0].target_va = Some(BANK_A_START + 2);
        f.fail_with("not the encoded start");
        f.manifest.hook_sites.push(f.manifest.hook_sites[0].clone());
        f.fail_with("hook overlap");
        Fixture::new(&[0x9F8C, 0x0048, 1, 0x970C]).fail_with("invalid transfer");
        Fixture::new(&[0x9F8C, 0x8010, 0x1234, 0x970C]).fail_with("invalid transfer");
        Fixture::new(&[0xE203, 0x9F8C, 0x0048, 0, 0x970C]).fail_with("bypass target load");
        Fixture::new(&[0xE001, 0x9F80, 0x1, 0x2, 0x9720]).fail_with("invalid transfer");
    }

    #[test]
    fn checks_bank_b_tail_checksum_and_phase_overlap() {
        let mut f = Fixture::new(&[0x9720]);
        f.repair_checksum();
        put(&mut f.built, BANK_B_START, &[1]);
        let r = f.audit();
        assert!(!r.checksum_ok);
        assert!(enforce_m5_audit(&r).unwrap_err().contains("checksum mismatch"));
        let r = f.fail_with("Bank B: 1 B diff");
        assert_eq!(r.bank_b_diff_bytes, 1);
        assert!(r.checksum_ok);
        put(&mut f.built, BANK_B_START, &[0]);
        f.built[NOR_END_OFF] = 1;
        assert_eq!(f.fail_with("tail: 1 B diff").tail_diff_bytes, 1);
        f.built[NOR_END_OFF] = 0;

        let slot = |name, va, phases| M5ScratchSlot { name, va, len: 16, phases };
        f.manifest.scratch_slots = vec![
            slot("stage2", M5_CPU_SRAM_MIN, ScratchPhase::STAGE2),
            slot("stage4", M5_CPU_SRAM_MIN + 8, ScratchPhase::STAGE4_AFN),
        ];
        f.pass();
        f.manifest.scratch_slots[1].phases |= ScratchPhase::STAGE2;
        f.fail_with("scratch overlap");
        f.manifest.data_regions.push(M5DataRegion { name: "data", va: BANK_A_START, limit: BANK_A_START + 4, len: 4 });
        f.fail_with("Bank A overlap");
        f.manifest.data_regions[0].limit = BANK_A_START + 1;
        f.fail_with("invalid placement");
    }

    #[test]
    fn checks_reachability_from_actual_instructions() {
        let mut f = Fixture::new(&[0x9720, 0x9F8C, 0x005D, 0x0040, 0x970C]);
        f.code("island", BANK_A_START + 0x40, &[0x9720]);
        assert_eq!(f.fail_with("unreachable code section island").unreachable_sections, ["island"]);
        for ops in [
            vec![0xD01F, 0x9720],
            vec![0xE01F],
            vec![0x9F8C, 0x005D, 0x0040, 0x970C],
            vec![0x9F80, 0x005D, 0x0040, 0x9720],
        ] {
            let mut f = Fixture::new(&ops);
            f.code("island", BANK_A_START + 0x40, &[0x9720]);
            f.pass();
        }

        let mut f = Fixture::new(&[0x9F8D, 0x005D, 0x0100, 0x000C, 0x970C]);
        f.code("case_0", BANK_A_START + 0x40, &[0x9720]);
        f.code("case_1", BANK_A_START + 0x80, &[0x9720]);
        let table = BANK_A_START + 0x100;
        f.manifest.data_regions.push(M5DataRegion { name: "table", va: table, limit: table + 8, len: 8 });
        put(&mut f.built, table, &(BANK_A_START + 0x40).to_be_bytes());
        put(&mut f.built, table + 4, &(BANK_A_START + 0x80).to_be_bytes());
        f.pass();
        put(&mut f.built, table + 4, &(BANK_A_START + 0x81).to_be_bytes());
        f.fail_with("invalid transfer");
    }

    #[test]
    fn addrs_inc_free_of_dchcr_and_within_verified_sram_bounds() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let src = std::fs::read_to_string(root.join("firmware/m5/addrs.inc")).expect("read addrs.inc");
        let n = audit_m5_addrs(&src).expect("addrs.inc must pass static DCHCR & SRAM bounds audit");
        assert!(n >= 50, "expected >= 50 .equ definitions in addrs.inc, got {n}");

        assert!(audit_m5_addrs(".equ DCHCR, 0x03E3\n").is_err());
        assert!(audit_m5_addrs(".equ REG_FOO, 0x000003E3\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_LOW, 0x00008F3F\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_HI, 0x000096C0\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_WORK_LOW, 0x6A00FFFF\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_WORK_HI, 0x6A01C808\n").is_err());
        assert!(audit_m5_addrs(".equ SCRATCH_OK_CPU, 0x00008F40\n.equ SCRATCH_OK_WORK, 0x6A01C807\n").is_ok());
    }
}
