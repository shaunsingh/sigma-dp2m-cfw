//! Assembler for the M5 firmware hooks.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct AsmError {
    pub loc: String,
    pub msg: String,
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.loc, self.msg)
    }
}

impl std::error::Error for AsmError {}

fn err(loc: &str, msg: impl Into<String>) -> AsmError {
    AsmError { loc: loc.to_owned(), msg: msg.into() }
}

const BRA: u8 = 0xE0;
const BEQ: u8 = 0xE2;
const BNE: u8 = 0xE3;
const BLO: u8 = 0xE4;
const BHS: u8 = 0xE5;
const BLT: u8 = 0xEA;
const BGE: u8 = 0xEB;
const BLE: u8 = 0xEC;
const BGT: u8 = 0xED;
const BLS: u8 = 0xEE;
const BHI: u8 = 0xEF;

fn cc_from_name(name: &str) -> Option<u8> {
    match name {
        "bra" => Some(BRA),
        "beq" => Some(BEQ),
        "bne" => Some(BNE),
        "blo" | "bc" => Some(BLO),
        "bhs" | "bnc" => Some(BHS),
        "blt" => Some(BLT),
        "bge" => Some(BGE),
        "ble" => Some(BLE),
        "bgt" => Some(BGT),
        "bls" => Some(BLS),
        "bhi" => Some(BHI),
        _ => None,
    }
}

fn invert_cc(cc: u8) -> Option<u8> {
    Some(match cc {
        BEQ => BNE,
        BNE => BEQ,
        BLO => BHS,
        BHS => BLO,
        BLT => BGE,
        BGE => BLT,
        BLE => BGT,
        BGT => BLE,
        BLS => BHI,
        BHI => BLS,
        _ => return None,
    })
}

#[derive(Clone)]
struct MacroDef {
    params: Vec<String>,
    body: Vec<(String, String)>,
}

struct Preproc {
    consts: HashMap<String, i64>,
    macros: HashMap<String, MacroDef>,
    lines: Vec<(String, String)>,
    macro_uid: usize,
}

impl Preproc {
    fn new<S: std::hash::BuildHasher>(extra_consts: &HashMap<String, i64, S>) -> Self {
        Self {
            consts: extra_consts.iter().map(|(k, &v)| (k.clone(), v)).collect(),
            macros: HashMap::new(),
            lines: Vec::new(),
            macro_uid: 0,
        }
    }

    fn feed(&mut self, src: &str, name: &str, base_dir: Option<&Path>) -> Result<(), AsmError> {
        let raw_lines: Vec<&str> = src.lines().collect();
        let mut idx = 0;
        while idx < raw_lines.len() {
            let loc = format!("{}:{}", name, idx + 1);
            let line = strip_comment(raw_lines[idx]).trim();
            idx += 1;
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix(".include") {
                let inc = rest.trim().trim_matches('"');
                let dir = base_dir.ok_or_else(|| err(&loc, ".include requires file context"))?;
                let path = dir.join(inc);
                let text = fs::read_to_string(&path)
                    .map_err(|e| err(&loc, format!("cannot read include '{}': {}", path.display(), e)))?;
                self.feed(&text, inc, path.parent())?;
                continue;
            }
            if let Some(rest) = line.strip_prefix(".equ") {
                let Some((name, expr)) = rest.split_once(',') else {
                    return Err(err(&loc, "expected `.equ NAME, EXPR`"));
                };
                let val = eval_expr(expr, &self.consts).map_err(|m| err(&loc, m))?;
                self.consts.insert(name.trim().to_owned(), val);
                continue;
            }
            if let Some(rest) = line.strip_prefix(".macro") {
                let mut toks = rest.split_whitespace();
                let mname = toks.next().ok_or_else(|| err(&loc, "missing macro name"))?.to_owned();
                let param_str = rest.trim()[mname.len()..].trim();
                let params: Vec<String> = if param_str.is_empty() {
                    Vec::new()
                } else {
                    param_str.split(',').map(|s| s.trim().to_owned()).collect()
                };
                let mut body = Vec::new();
                let mut closed = false;
                while idx < raw_lines.len() {
                    let bloc = format!("{}:{}", name, idx + 1);
                    let bline = strip_comment(raw_lines[idx]).trim();
                    idx += 1;
                    if bline == ".endm" {
                        closed = true;
                        break;
                    }
                    if !bline.is_empty() {
                        body.push((bloc, bline.to_owned()));
                    }
                }
                if !closed {
                    return Err(err(&loc, format!("unterminated .macro {mname}")));
                }
                self.macros.insert(mname, MacroDef { params, body });
                continue;
            }
            if let Some(rest) = line.strip_prefix(".rept") {
                let mut stream = Vec::with_capacity(raw_lines.len() - idx);
                for (j, rl) in raw_lines[idx..].iter().enumerate() {
                    stream.push((format!("{}:{}", name, idx + j + 1), strip_comment(rl).trim().to_owned()));
                }
                let consumed = self.expand_rept(&loc, rest.trim(), &stream)?;
                idx += consumed;
                continue;
            }
            self.expand_line(&loc, line)?;
        }
        Ok(())
    }

    fn expand_rept(&mut self, loc: &str, count_expr: &str, rest: &[(String, String)]) -> Result<usize, AsmError> {
        let count = eval_expr(count_expr, &self.consts).map_err(|m| err(loc, m))?;
        let mut body = Vec::new();
        let mut depth = 1usize;
        let mut consumed = 0usize;
        for (bloc, bline) in rest {
            consumed += 1;
            if bline.starts_with(".rept") {
                depth += 1;
            } else if bline == ".endr" {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            if !bline.is_empty() {
                body.push((bloc.clone(), bline.clone()));
            }
        }
        if depth != 0 {
            return Err(err(loc, "unterminated .rept"));
        }
        for rep_i in 0..count {
            let i_str = rep_i.to_string();
            for (bloc, bline) in &body {
                let expanded = bline.replace("\\i", &i_str);
                self.expand_line(bloc, &expanded)?;
            }
        }
        Ok(consumed)
    }

    fn expand_line(&mut self, loc: &str, line: &str) -> Result<(), AsmError> {
        if line.contains(';') {
            for part in line.split(';') {
                let p = part.trim();
                if !p.is_empty() {
                    self.expand_line(loc, p)?;
                }
            }
            return Ok(());
        }
        let first = line.split_whitespace().next().unwrap_or("");
        if let Some(mdef) = self.macros.get(first).cloned() {
            let arg_str = line[first.len()..].trim();
            let args: Vec<&str> = if arg_str.is_empty() {
                Vec::new()
            } else {
                arg_str.split(',').map(str::trim).collect()
            };
            if args.len() != mdef.params.len() {
                return Err(err(
                    loc,
                    format!("macro {} expects {} args, got {}", first, mdef.params.len(), args.len()),
                ));
            }
            self.macro_uid += 1;
            let uid = self.macro_uid.to_string();
            let subst: Vec<(String, String)> = mdef
                .body
                .iter()
                .map(|(bloc, bline)| {
                    let mut s = bline.replace("\\@", &uid);
                    for (p, a) in mdef.params.iter().zip(args.iter()) {
                        s = s.replace(&format!("\\{p}"), a);
                    }
                    (format!("{loc} -> {bloc}"), s)
                })
                .collect();
            let mut bi = 0;
            while bi < subst.len() {
                let (bloc, s) = &subst[bi];
                bi += 1;
                if let Some(rest) = s.strip_prefix(".rept") {
                    bi += self.expand_rept(bloc, rest.trim(), &subst[bi..])?;
                    continue;
                }
                self.expand_line(bloc, s)?;
            }
            return Ok(());
        }
        self.lines.push((loc.to_owned(), line.to_owned()));
        Ok(())
    }
}

fn strip_comment(line: &str) -> &str {
    // # only strips at line start since #imm is immediate syntax
    let mut s = line;
    if let Some(i) = s.find("//") {
        s = &s[..i];
    }
    if s.trim_start().starts_with('#') {
        return "";
    }
    s
}

fn eval_expr(expr: &str, syms: &HashMap<String, i64>) -> Result<i64, String> {
    let s = expr.trim().trim_start_matches('#').trim();
    if s.is_empty() {
        return Err("empty expression".to_owned());
    }
    let bytes = s.as_bytes();
    let mut terms: Vec<(i64, &str)> = Vec::new();
    let mut start = 0usize;
    let mut sign = 1i64;
    let mut i = 0usize;
    while i < bytes.len() {
        if i == start && (bytes[i] == b'+' || bytes[i] == b'-') {
            if bytes[i] == b'-' {
                sign = -sign;
            }
            i += 1;
            start = i;
            continue;
        }
        if bytes[i] == b'+' || bytes[i] == b'-' {
            terms.push((sign, s[start..i].trim()));
            sign = if bytes[i] == b'-' { -1 } else { 1 };
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    terms.push((sign, s[start..].trim()));

    let mut acc = 0i64;
    for (sgn, tok) in terms {
        let v = parse_atom(tok, syms)?;
        acc += sgn * v;
    }
    Ok(acc)
}

fn parse_atom(tok: &str, syms: &HashMap<String, i64>) -> Result<i64, String> {
    if tok.starts_with('\'') && tok.ends_with('\'') && tok.len() == 3 {
        return Ok(tok.as_bytes()[1] as i64);
    }
    if let Some(hex) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).map_err(|_| format!("bad hex '{tok}'"));
    }
    if let Ok(v) = tok.parse::<i64>() {
        return Ok(v);
    }
    if let Some(&v) = syms.get(tok) {
        return Ok(v);
    }
    Err(format!("unknown symbol or immediate '{tok}'"))
}

fn parse_reg(tok: &str) -> Result<u8, String> {
    let t = tok.trim();
    if t == "sp" {
        return Ok(15);
    }
    if t == "fp" {
        return Ok(14);
    }
    let rest = t.strip_prefix('r').ok_or_else(|| format!("expected register, got '{tok}'"))?;
    let n: u8 = rest.parse().map_err(|_| format!("invalid register '{tok}'"))?;
    if n > 15 {
        return Err(format!("register out of range '{tok}'"));
    }
    Ok(n)
}

fn split_operands(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_owned());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_owned());
    }
    out
}

enum MemAddr {
    AtReg(u8),
    IdxR13(u8),
    FpDisp(i64),
    SpDisp(i64),
    PushSp,
    PopSp,
}

fn parse_mem(op: &str, syms: &HashMap<String, i64>) -> Result<MemAddr, String> {
    let s = op.trim();
    if s == "@-r15" || s == "@-sp" {
        return Ok(MemAddr::PushSp);
    }
    if s == "@r15+" || s == "@sp+" {
        return Ok(MemAddr::PopSp);
    }
    let inner = s.strip_prefix('@').ok_or_else(|| format!("expected @mem, got '{op}'"))?;
    if let Some(paren) = inner.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        let Some((base, offset)) = paren.split_once(',').filter(|(_, offset)| !offset.contains(',')) else {
            return Err(format!("bad memory operand '{op}'"));
        };
        return match base.trim() {
            "r13" => Ok(MemAddr::IdxR13(parse_reg(offset)?)),
            "r14" | "fp" => Ok(MemAddr::FpDisp(eval_expr(offset, syms)?)),
            "r15" | "sp" => Ok(MemAddr::SpDisp(eval_expr(offset, syms)?)),
            _ => Err(format!("unsupported indexed memory '{op}'")),
        };
    }
    Ok(MemAddr::AtReg(parse_reg(inner)?))
}

enum Item {
    Label { loc: String, name: String },
    Bytes { loc: String, bytes: Vec<u8> },
    Branch { loc: String, cc: u8, target: String },
    BranchFar { loc: String, cc: u8, target: String },
    JmpFar { loc: String, target: String },
    CallRel { loc: String, target: String, delayed: bool },
    CallFar { loc: String, target: String },
}

fn item_loc(it: &Item) -> &str {
    match it {
        Item::Label { loc, .. }
        | Item::Bytes { loc, .. }
        | Item::Branch { loc, .. }
        | Item::BranchFar { loc, .. }
        | Item::JmpFar { loc, .. }
        | Item::CallRel { loc, .. }
        | Item::CallFar { loc, .. } => loc,
    }
}

fn is_delayed_item(it: &Item) -> bool {
    match it {
        Item::Branch { cc, .. } => *cc >= 0xF0,
        Item::CallRel { delayed, .. } => *delayed,
        Item::Bytes { bytes, .. } => bytes.len() == 2 && bytes[0] == 0x9F && (bytes[1] >> 4) <= 2,
        _ => false,
    }
}

pub fn assemble_file<S: std::hash::BuildHasher>(
    path: &Path,
    base_va: u32,
    extra_consts: &HashMap<String, i64, S>,
) -> Result<Vec<u8>, AsmError> {
    assemble_file_labels(path, base_va, extra_consts).map(|(b, _)| b)
}

/// Assembled bytes plus every label's VA, in address order.
pub type Labelled = (Vec<u8>, Vec<(u32, String)>);

/// [`assemble_file`] plus every label's VA, in address order
pub fn assemble_file_labels<S: std::hash::BuildHasher>(
    path: &Path,
    base_va: u32,
    extra_consts: &HashMap<String, i64, S>,
) -> Result<Labelled, AsmError> {
    let src = fs::read_to_string(path)
        .map_err(|e| err(&path.display().to_string(), format!("read error: {e}")))?;
    let mut pp = Preproc::new(extra_consts);
    pp.feed(&src, &path.display().to_string(), path.parent())?;
    let (bytes, labels) = assemble_lines(&pp.lines, base_va, &pp.consts)?;
    let mut labels: Vec<_> = labels.into_iter().map(|(l, va)| (va, l)).collect();
    labels.sort();
    Ok((bytes, labels))
}

pub fn assemble_sections<S1: std::hash::BuildHasher, S2: std::hash::BuildHasher>(
    path: &Path,
    section_vas: &HashMap<String, u32, S1>,
    extra_consts: &HashMap<String, i64, S2>,
) -> Result<HashMap<String, Vec<u8>>, AsmError> {
    let src = fs::read_to_string(path)
        .map_err(|e| err(&path.display().to_string(), format!("read error: {e}")))?;
    let mut pp = Preproc::new(extra_consts);
    pp.feed(&src, &path.display().to_string(), path.parent())?;

    let mut buckets: HashMap<&str, Vec<(String, String)>> = HashMap::new();
    let mut cur_sec = None;
    for (loc, line) in pp.lines {
        if let Some(rest) = line.strip_prefix(".section") {
            let name = rest.trim();
            let Some((key, _)) = section_vas.get_key_value(name) else {
                return Err(err(&loc, format!("unknown section '{name}'")));
            };
            cur_sec = Some(key.as_str());
            continue;
        }
        let sec = cur_sec
            .ok_or_else(|| err(&loc, "instruction outside `.section` block"))?;
        buckets.entry(sec).or_default().push((loc, line));
    }

    let mut sec_order: Vec<(&String, u32)> = section_vas.iter().map(|(k, &v)| (k, v)).collect();
    sec_order.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = HashMap::new();
    for (name, va) in sec_order {
        let lines = buckets.remove(name.as_str()).unwrap_or_default();
        let bytes = assemble_lines(&lines, va, &pp.consts)?.0;
        out.insert(name.clone(), bytes);
    }
    Ok(out)
}

#[cfg(test)]
fn assemble_str(
    src: &str,
    base_va: u32,
    extra_consts: &HashMap<String, i64>,
) -> Result<Vec<u8>, AsmError> {
    let mut pp = Preproc::new(extra_consts);
    pp.feed(src, "<inline>", None)?;
    Ok(assemble_lines(&pp.lines, base_va, &pp.consts)?.0)
}

fn assemble_lines(
    lines: &[(String, String)],
    base_va: u32,
    consts: &HashMap<String, i64>,
) -> Result<(Vec<u8>, HashMap<String, u32>), AsmError> {
    let mut items: Vec<Item> = Vec::new();
    for (loc, raw_line) in lines {
        let mut line = raw_line.as_str();
        while let Some(colon) = line.find(':') {
            let candidate = line[..colon].trim();
            let after = line[colon + 1..].trim_start();
            let is_suffix = (candidate.eq_ignore_ascii_case("ldi")
                && (after.starts_with('8') || after.starts_with("20") || after.starts_with("32")))
                || ((after.starts_with('d') || after.starts_with('D'))
                    && after[1..].chars().next().is_none_or(|c| c.is_whitespace() || c == ';'));
            if !candidate.is_empty() && !candidate.contains(char::is_whitespace) && !is_suffix {
                items.push(Item::Label { loc: loc.clone(), name: candidate.to_owned() });
                line = line[colon + 1..].trim();
            } else {
                break;
            }
        }
        if line.is_empty() {
            continue;
        }
        items.push(encode_stmt(loc, line, consts)?);
    }

    // enforce FR80 CM71-00101-5E §5.4 delay-slot legality before relaxation
    for i in 0..items.len() {
        if !is_delayed_item(&items[i]) {
            continue;
        }
        let next = items[i + 1..].iter().find(|it| !matches!(it, Item::Label { .. }));
        match next {
            None => {
                return Err(err(item_loc(&items[i]), "missing delay-slot instruction after `:d` branch"));
            }
            Some(Item::Bytes { loc, bytes }) => {
                if bytes.len() != 2 {
                    return Err(err(loc, "multi-word instruction is illegal in FR80 `:d` delay slot"));
                }
                let op = u16::from_be_bytes([bytes[0], bytes[1]]);
                if super::emu::is_illegal_delay_slot_op(op) {
                    return Err(err(
                        loc,
                        format!("illegal FR80 `:d` delay-slot instruction (0x{op:04X})"),
                    ));
                }
            }
            Some(other) => {
                return Err(err(
                    item_loc(other),
                    "branch/call instruction is illegal in FR80 `:d` delay slot",
                ));
            }
        }
    }

    let mut labels: HashMap<String, u32> = HashMap::new();
    // Monotone relaxation: start at worst-case .far sizes and shrink in-range jumps/calls to 2 B until fixpoint.
    // Shrinking only decreases distances between any two addresses, so convergence is guaranteed.
    loop {
        labels.clear();
        let mut pos = base_va;
        for it in &items {
            match it {
                Item::Label { loc, name } => {
                    if labels.insert(name.clone(), pos).is_some() {
                        return Err(err(loc, format!("duplicate label '{name}'")));
                    }
                }
                Item::Bytes { bytes: b, .. } => pos += b.len() as u32,
                Item::Branch { .. } | Item::CallRel { .. } => pos += 2,
                Item::BranchFar { .. } => pos += 10,
                Item::JmpFar { .. } | Item::CallFar { .. } => pos += 8,
            }
        }
        let mut shrunk = false;
        let mut cur = base_va;
        for it in &mut items {
            let sz = match it {
                Item::Label { .. } => 0,
                Item::Bytes { bytes: b, .. } => b.len() as u32,
                Item::Branch { .. } | Item::CallRel { .. } => 2,
                Item::BranchFar { loc, cc, target } => {
                    if let Some(&tgt) = labels.get(target) {
                        let disp = (tgt as i64) - ((cur as i64) + 2);
                        if disp % 2 == 0 && (-256..=254).contains(&disp) {
                            let cond = *cc;
                            let loc = std::mem::take(loc);
                            let target = std::mem::take(target);
                            *it = Item::Branch { loc, cc: cond, target };
                            shrunk = true;
                        }
                    }
                    10
                }
                Item::JmpFar { loc, target } => {
                    if let Some(&tgt) = labels.get(target) {
                        let disp = (tgt as i64) - ((cur as i64) + 2);
                        if disp % 2 == 0 && (-256..=254).contains(&disp) {
                            let loc = std::mem::take(loc);
                            let target = std::mem::take(target);
                            *it = Item::Branch { loc, cc: BRA, target };
                            shrunk = true;
                        }
                    }
                    8
                }
                Item::CallFar { loc, target } => {
                    if let Some(&tgt) = labels.get(target) {
                        let disp = (tgt as i64) - ((cur as i64) + 2);
                        if disp % 2 == 0 && (-2048..=2046).contains(&disp) {
                            let loc = std::mem::take(loc);
                            let target = std::mem::take(target);
                            *it = Item::CallRel { loc, target, delayed: false };
                            shrunk = true;
                        }
                    }
                    8
                }
            };
            cur += sz;
        }
        if !shrunk {
            break;
        }
    }
    let pos = items.iter().fold(base_va, |p, it| {
        p + match it {
            Item::Label { .. } => 0,
            Item::Bytes { bytes: b, .. } => b.len() as u32,
            Item::Branch { .. } | Item::CallRel { .. } => 2,
            Item::BranchFar { .. } => 10,
            Item::JmpFar { .. } | Item::CallFar { .. } => 8,
        }
    });

    let mut out = Vec::with_capacity((pos - base_va) as usize);
    let mut cur = base_va;
    for it in &items {
        match it {
            Item::Label { .. } => {}
            Item::Bytes { bytes: b, .. } => {
                out.extend_from_slice(b);
                cur += b.len() as u32;
            }
            Item::Branch { loc, cc, target } => {
                let tgt = *labels
                    .get(target)
                    .ok_or_else(|| err(loc, format!("undefined label '{target}'")))?;
                let disp = (tgt as i64) - ((cur as i64) + 2);
                if disp % 2 != 0 || !(-256..=254).contains(&disp) {
                    return Err(err(
                        loc,
                        format!("short branch to '{target}' out of range (disp={disp}); use .far"),
                    ));
                }
                out.push(*cc);
                out.push(((disp / 2) as i8) as u8);
                cur += 2;
            }
            Item::BranchFar { loc, cc, target } => {
                let tgt = *labels
                    .get(target)
                    .ok_or_else(|| err(loc, format!("undefined label '{target}'")))?;
                let inv = invert_cc(*cc).ok_or_else(|| err(loc, "cannot invert branch cc"))?;
                out.push(inv);
                out.push(4);
                out.extend_from_slice(&[0x9F, 0x8C]);
                out.extend_from_slice(&tgt.to_be_bytes());
                out.extend_from_slice(&[0x97, 0x0C]);
                cur += 10;
            }
            Item::JmpFar { loc, target } => {
                let tgt = *labels
                    .get(target)
                    .ok_or_else(|| err(loc, format!("undefined label '{target}'")))?;
                out.extend_from_slice(&[0x9F, 0x8C]);
                out.extend_from_slice(&tgt.to_be_bytes());
                out.extend_from_slice(&[0x97, 0x0C]);
                cur += 8;
            }
            Item::CallRel { loc, target, delayed } => {
                let tgt = *labels
                    .get(target)
                    .ok_or_else(|| err(loc, format!("undefined label '{target}'")))?;
                let disp = (tgt as i64) - ((cur as i64) + 2);
                if disp % 2 != 0 || !(-2048..=2046).contains(&disp) {
                    return Err(err(
                        loc,
                        format!("short call to '{target}' out of range (disp={disp}); use call.far"),
                    ));
                }
                let base = if *delayed { 0xD800u16 } else { 0xD000u16 };
                let op = base | (((disp / 2) as u16) & 0x07FF);
                out.extend_from_slice(&op.to_be_bytes());
                cur += 2;
            }
            Item::CallFar { loc, target } => {
                let tgt = *labels
                    .get(target)
                    .ok_or_else(|| err(loc, format!("undefined label '{target}'")))?;
                out.extend_from_slice(&[0x9F, 0x8C]);
                out.extend_from_slice(&tgt.to_be_bytes());
                out.extend_from_slice(&[0x97, 0x1C]);
                cur += 8;
            }
        }
    }
    Ok((out, labels))
}

fn encode_stmt(loc: &str, line: &str, syms: &HashMap<String, i64>) -> Result<Item, AsmError> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let mnem = parts.next().unwrap().to_lowercase();
    let rest = parts.next().unwrap_or("").trim();
    let ops = split_operands(rest);
    let e = |m: String| err(loc, m);

    if mnem == ".hword" {
        if ops.len() != 1 {
            return Err(e("expected one halfword".into()));
        }
        let value = eval_expr(&ops[0], syms).map_err(e)?;
        if !(0..=0xFFFF).contains(&value) {
            return Err(e(format!("halfword {value} out of range")));
        }
        return Ok(Item::Bytes { loc: loc.to_owned(), bytes: (value as u16).to_be_bytes().to_vec() });
    }
    let take_target = |mut ops: Vec<String>| -> Result<String, AsmError> {
        if ops.len() != 1 {
            return Err(e("expected 1 target label".into()));
        }
        Ok(ops.swap_remove(0))
    };
    if mnem == "jmp.far" || mnem == "bra.far" {
        return Ok(Item::JmpFar { loc: loc.to_owned(), target: take_target(ops)? });
    }
    if mnem == "call" && ops.len() == 1 && !ops[0].starts_with('@') {
        return Ok(Item::CallRel { loc: loc.to_owned(), target: take_target(ops)?, delayed: false });
    }
    if mnem == "call:d" && ops.len() == 1 && !ops[0].starts_with('@') {
        return Ok(Item::CallRel { loc: loc.to_owned(), target: take_target(ops)?, delayed: true });
    }
    if mnem == "call.far" {
        return Ok(Item::CallFar { loc: loc.to_owned(), target: take_target(ops)? });
    }
    if let Some(base) = mnem.strip_suffix(".far")
        && let Some(cc) = cc_from_name(base)
    {
        return Ok(Item::BranchFar { loc: loc.to_owned(), cc, target: take_target(ops)? });
    }
    if let Some(base) = mnem.strip_suffix(":d")
        && let Some(cc) = cc_from_name(base)
    {
        return Ok(Item::Branch { loc: loc.to_owned(), cc: cc + 0x10, target: take_target(ops)? });
    }
    if let Some(cc) = cc_from_name(&mnem) {
        return Ok(Item::Branch { loc: loc.to_owned(), cc, target: take_target(ops)? });
    }

    let bytes: Vec<u8> = match mnem.as_str() {
        "nop" => vec![0x9F, 0xA0],
        "ret" => vec![0x97, 0x20],
        "ret:d" => vec![0x9F, 0x20],
        "leave" => vec![0x9F, 0x90],
        "andccr" | "orccr" | "stilm" => {
            let imm = eval_expr(&ops[0], syms).map_err(e)?;
            if !(0..=255).contains(&imm) {
                return Err(e(format!("{mnem} immediate {imm} out of [0..255]")));
            }
            let op = match mnem.as_str() {
                "andccr" => 0x83,
                "orccr" => 0x93,
                _ => 0x87,
            };
            vec![op, imm as u8]
        }
        "enter" => {
            let sz = eval_expr(&ops[0], syms).map_err(e)?;
            if sz % 4 != 0 || !(4..=1020).contains(&sz) {
                return Err(e(format!("invalid enter size {sz}")));
            }
            vec![0x0F, (sz / 4) as u8]
        }
        "addsp" => {
            let d = eval_expr(&ops[0], syms).map_err(e)?;
            if d % 4 != 0 || !(-512..=508).contains(&d) {
                return Err(e(format!("invalid addsp {d}")));
            }
            vec![0xA3, ((d / 4) as i8) as u8]
        }
        "ldi:8" => {
            let imm = eval_expr(&ops[0], syms).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            if !(0..=255).contains(&imm) {
                return Err(e(format!("ldi:8 immediate {imm} out of [0..255]")));
            }
            let u = imm as u8;
            vec![0xC0 | (u >> 4), ((u & 0xF) << 4) | dst]
        }
        "ldi:20" => {
            let imm = eval_expr(&ops[0], syms).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            if !(0..=0xF_FFFF).contains(&imm) {
                return Err(e(format!("ldi:20 immediate {imm} out of 20-bit range")));
            }
            let u = imm as u32;
            vec![0x9B, (((u >> 16) as u8) << 4) | dst, ((u >> 8) & 0xFF) as u8, (u & 0xFF) as u8]
        }
        "ldi:32" => {
            let imm = eval_expr(&ops[0], syms).map_err(e)? as u32;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            let mut v = vec![0x9F, 0x80 | dst];
            v.extend_from_slice(&imm.to_be_bytes());
            v
        }
        "mov" => {
            if ops[0].eq_ignore_ascii_case("mdl") || ops[0].eq_ignore_ascii_case("mdh") {
                let dst = parse_reg(&ops[1]).map_err(e)?;
                vec![0xB7, if ops[0].eq_ignore_ascii_case("mdl") { 0x50 | dst } else { 0x40 | dst }]
            } else {
                let src = parse_reg(&ops[0]).map_err(e)?;
                let dst = parse_reg(&ops[1]).map_err(e)?;
                vec![0x8B, (src << 4) | dst]
            }
        }
        "add" | "addn" => {
            let is_n = mnem == "addn";
            if ops[0].starts_with('#') {
                let u4 = eval_expr(&ops[0], syms).map_err(e)?;
                let dst = parse_reg(&ops[1]).map_err(e)?;
                if !(0..=15).contains(&u4) {
                    return Err(e(format!("{mnem} #u4 out of range: {u4}")));
                }
                vec![if is_n { 0xA0 } else { 0xA4 }, ((u4 as u8) << 4) | dst]
            } else {
                let src = parse_reg(&ops[0]).map_err(e)?;
                let dst = parse_reg(&ops[1]).map_err(e)?;
                vec![if is_n { 0xA2 } else { 0xA6 }, (src << 4) | dst]
            }
        }
        "add2" | "addn2" => {
            let neg = eval_expr(&ops[0], syms).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            if !(-16..=-1).contains(&neg) {
                return Err(e(format!("{mnem} immediate {neg} out of [-16..-1]")));
            }
            vec![if mnem == "addn2" { 0xA1 } else { 0xA5 }, (((neg + 16) as u8) << 4) | dst]
        }
        "sub" | "mul" | "mulh" | "muluh" | "and" | "or" | "eor" => {
            let op = match mnem.as_str() {
                "sub" => 0xAC,
                "mul" => 0xAF,
                "mulh" => 0xBF,
                "muluh" => 0xBB,
                "and" => 0x82,
                "or" => 0x92,
                _ => 0x9A,
            };
            let src = parse_reg(&ops[0]).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            vec![op, (src << 4) | dst]
        }
        "cmp" => {
            if ops[0].starts_with('#') {
                let u4 = eval_expr(&ops[0], syms).map_err(e)?;
                let dst = parse_reg(&ops[1]).map_err(e)?;
                if !(0..=15).contains(&u4) {
                    return Err(e(format!("cmp #u4 out of range: {u4}")));
                }
                vec![0xA8, ((u4 as u8) << 4) | dst]
            } else {
                let src = parse_reg(&ops[0]).map_err(e)?;
                let dst = parse_reg(&ops[1]).map_err(e)?;
                vec![0xAA, (src << 4) | dst]
            }
        }
        // fr80 shifts (silicon-verified @ 0x4D3F72): 0xB0=LSR 0xB4=LSL 0xB8=ASR
        "lsr" | "lsl" | "asr" => {
            let u4 = eval_expr(&ops[0], syms).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            if !(0..=15).contains(&u4) {
                return Err(e(format!("{mnem} #u4 out of range: {u4}")));
            }
            let op = match mnem.as_str() {
                "lsr" => 0xB0,
                "lsl" => 0xB4,
                _ => 0xB8,
            };
            vec![op, ((u4 as u8) << 4) | dst]
        }
        // *2 forms shift by 16..31 (stock b1f1 lsr2 #31 @ 0x4D3F6E)
        "lsr2" | "lsl2" | "asr2" => {
            let n = eval_expr(&ops[0], syms).map_err(e)?;
            let dst = parse_reg(&ops[1]).map_err(e)?;
            if !(16..=31).contains(&n) {
                return Err(e(format!("{mnem} #n out of [16..31]: {n}")));
            }
            let op = match mnem.as_str() {
                "lsr2" => 0xB1,
                "lsl2" => 0xB5,
                _ => 0xB9,
            };
            vec![op, (((n - 16) as u8) << 4) | dst]
        }
        "extsb" => vec![0x97, 0x80 | parse_reg(&ops[0]).map_err(e)?],
        "extub" => vec![0x97, 0x90 | parse_reg(&ops[0]).map_err(e)?],
        "extsh" => vec![0x97, 0xA0 | parse_reg(&ops[0]).map_err(e)?],
        "extuh" => vec![0x97, 0xB0 | parse_reg(&ops[0]).map_err(e)?],
        "jmp" => {
            let r = parse_reg(ops[0].trim_start_matches('@')).map_err(e)?;
            vec![0x97, r]
        }
        "jmp:d" => {
            let r = parse_reg(ops[0].trim_start_matches('@')).map_err(e)?;
            vec![0x9F, r]
        }
        "call" => {
            let r = parse_reg(ops[0].trim_start_matches('@')).map_err(e)?;
            vec![0x97, 0x10 | r]
        }
        "call:d" => {
            let r = parse_reg(ops[0].trim_start_matches('@')).map_err(e)?;
            vec![0x9F, 0x10 | r]
        }
        "ld" => {
            let mem = parse_mem(&ops[0], syms).map_err(e)?;
            if ops[1].eq_ignore_ascii_case("rp") {
                match mem {
                    MemAddr::PopSp => vec![0x07, 0x81],
                    _ => return Err(e("ld into RP only supports @r15+".into())),
                }
            } else {
                let dst = parse_reg(&ops[1]).map_err(e)?;
                match mem {
                    MemAddr::AtReg(b) => vec![0x04, (b << 4) | dst],
                    MemAddr::IdxR13(b) => {
                        if dst == 13 {
                            return Err(e("avoid `ld @(r13, Rx), r13` (dst == index register)".into()));
                        }
                        vec![0x00, (b << 4) | dst]
                    }
                    MemAddr::FpDisp(d) => {
                        if d % 4 != 0 || !(-512..=508).contains(&d) {
                            return Err(e(format!("fp disp {d} out of range")));
                        }
                        let s8 = ((d / 4) as i8) as u8;
                        vec![0x20 | (s8 >> 4), ((s8 & 0xF) << 4) | dst]
                    }
                    MemAddr::SpDisp(d) => {
                        if d % 4 != 0 || !(0..=60).contains(&d) {
                            return Err(e(format!("sp disp {d} out of range")));
                        }
                        vec![0x03, (((d / 4) as u8) << 4) | dst]
                    }
                    MemAddr::PopSp => vec![0x07, dst],
                    MemAddr::PushSp => return Err(e("cannot ld from @-r15".into())),
                }
            }
        }
        "lduh" => {
            let dst = parse_reg(&ops[1]).map_err(e)?;
            match parse_mem(&ops[0], syms).map_err(e)? {
                MemAddr::AtReg(b) => vec![0x05, (b << 4) | dst],
                MemAddr::IdxR13(b) => {
                    if dst == 13 {
                        return Err(e("avoid `lduh @(r13, Rx), r13` (dst == index register)".into()));
                    }
                    vec![0x01, (b << 4) | dst]
                }
                _ => return Err(e("unsupported lduh addressing mode".into())),
            }
        }
        "ldub" => {
            let dst = parse_reg(&ops[1]).map_err(e)?;
            match parse_mem(&ops[0], syms).map_err(e)? {
                MemAddr::AtReg(b) => vec![0x06, (b << 4) | dst],
                MemAddr::IdxR13(b) => {
                    if dst == 13 {
                        return Err(e("avoid `ldub @(r13, Rx), r13` (dst == index register)".into()));
                    }
                    vec![0x02, (b << 4) | dst]
                }
                _ => return Err(e("unsupported ldub addressing mode".into())),
            }
        }
        "st" => {
            let mem = parse_mem(&ops[1], syms).map_err(e)?;
            if ops[0].eq_ignore_ascii_case("rp") {
                match mem {
                    MemAddr::PushSp => vec![0x17, 0x81],
                    _ => return Err(e("st RP only supports @-r15".into())),
                }
            } else {
                let src = parse_reg(&ops[0]).map_err(e)?;
                match mem {
                    MemAddr::AtReg(b) => vec![0x14, (b << 4) | src],
                    MemAddr::IdxR13(b) => vec![0x10, (b << 4) | src],
                    MemAddr::FpDisp(d) => {
                        if d % 4 != 0 || !(-512..=508).contains(&d) {
                            return Err(e(format!("fp disp {d} out of range")));
                        }
                        let s8 = ((d / 4) as i8) as u8;
                        vec![0x30 | (s8 >> 4), ((s8 & 0xF) << 4) | src]
                    }
                    MemAddr::SpDisp(d) => {
                        if d % 4 != 0 || !(0..=60).contains(&d) {
                            return Err(e(format!("sp disp {d} out of range")));
                        }
                        vec![0x13, (((d / 4) as u8) << 4) | src]
                    }
                    MemAddr::PushSp => vec![0x17, src],
                    MemAddr::PopSp => return Err(e("cannot st to @r15+".into())),
                }
            }
        }
        "sth" => {
            let src = parse_reg(&ops[0]).map_err(e)?;
            match parse_mem(&ops[1], syms).map_err(e)? {
                MemAddr::AtReg(b) => vec![0x15, (b << 4) | src],
                MemAddr::IdxR13(b) => vec![0x11, (b << 4) | src],
                _ => return Err(e("unsupported sth addressing mode".into())),
            }
        }
        "stb" => {
            let src = parse_reg(&ops[0]).map_err(e)?;
            match parse_mem(&ops[1], syms).map_err(e)? {
                MemAddr::AtReg(b) => vec![0x16, (b << 4) | src],
                MemAddr::IdxR13(b) => vec![0x12, (b << 4) | src],
                _ => return Err(e("unsupported stb addressing mode".into())),
            }
        }
        _ => return Err(e(format!("unknown mnemonic '{mnem}'"))),
    };
    Ok(Item::Bytes { loc: loc.to_owned(), bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_encodings_match_fr80_silicon() {
        let empty = HashMap::new();
        assert_eq!(assemble_str("asr #1, r0", 0, &empty).unwrap(), vec![0xB8, 0x10]);
        assert_eq!(assemble_str("lsr #1, r0", 0, &empty).unwrap(), vec![0xB0, 0x10]);
        assert_eq!(assemble_str("lsl #1, r0", 0, &empty).unwrap(), vec![0xB4, 0x10]);
        assert_eq!(assemble_str("lsr2 #31, r1", 0, &empty).unwrap(), vec![0xB1, 0xF1]);
        assert_eq!(assemble_str("lsl2 #24, r2", 0, &empty).unwrap(), vec![0xB5, 0x82]);
        assert!(assemble_str("lsr2 #15, r0", 0, &empty).is_err());
    }

    #[test]
    fn rejects_indexed_loads_into_r13() {
        let empty = HashMap::new();
        for insn in ["ld @(r13, r0), r13", "lduh @(r13, r2), r13", "ldub @(r13, r3), r13"] {
            assert!(assemble_str(insn, 0, &empty).is_err(), "must reject {insn}");
        }
    }

    #[test]
    fn call_rel11_matches_stock_firm() {
        // stock Firm.bin @ 0x4d37d8: d73c calls 0x4d3652 (disp = -0x188)
        let empty = HashMap::new();
        let mut src = String::from("tgt:\n");
        for _ in 0..195 {
            src.push_str("nop\n");
        }
        src.push_str("call tgt\n");
        let b = assemble_str(&src, 0x004D_3652, &empty).unwrap();
        assert_eq!(&b[b.len() - 2..], &[0xD7, 0x3C]);
    }

    #[test]
    fn mulh_muluh_encodings_match_cm71_00101_5e() {
        let empty = HashMap::new();
        // per CM71-00101-5E pp. 125, 127: mulh r2, r3 = 0xBF23; muluh r2, r3 = 0xBB23
        assert_eq!(assemble_str("mulh r2, r3", 0, &empty).unwrap(), vec![0xBF, 0x23]);
        assert_eq!(assemble_str("muluh r2, r3", 0, &empty).unwrap(), vec![0xBB, 0x23]);
    }

    #[test]
    fn delay_slot_legality_enforced_at_assemble_time() {
        let empty = HashMap::new();
        // legal 1-word non-branch / load / store / alu / ldi:8 delay slots
        for legal in [
            "tgt:\nbra:d tgt\nnop",
            "tgt:\nbne:d tgt\nadd #1, r0",
            "tgt:\ncall:d tgt\nmov r1, r2",
            "ret:d\nld @r15+, r8",
            "jmp:d @r0\nldi:8 #7, r1",
            "call:d @r0\nstb r0, @(r13, r4)",
        ] {
            assert!(assemble_str(legal, 0, &empty).is_ok(), "should allow: {legal}");
        }
        // illegal delay slots per CM71-00101-5E §5.4
        for illegal in [
            "tgt:\nbra:d tgt\nldi:32 #0x12345678, r0",
            "tgt:\nbra:d tgt\nldi:20 #0x12345, r0",
            "tgt:\nbra:d tgt\nbra tgt",
            "tgt:\nbne:d tgt\nbeq tgt",
            "tgt:\nbra:d tgt\ncall tgt",
            "tgt:\ncall:d tgt\nret",
            "ret:d\nleave",
            "ret:d\nenter #16",
            "ret:d\nmul r1, r0",
            "ret:d\nmulh r1, r0",
            "ret:d\nmuluh r1, r0",
            "tgt:\nbra:d tgt\njmp.far tgt",
            "tgt:\nbra:d tgt\n",
        ] {
            assert!(assemble_str(illegal, 0, &empty).is_err(), "should reject: {illegal}");
        }
    }
}
