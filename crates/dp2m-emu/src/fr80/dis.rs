//! Big-endian FR disassembler for M5 firmware.

use std::fmt::Write;

const CC: [&str; 16] = [
    "ra", "no", "eq", "ne", "c", "nc", "n", "p",
    "v", "nv", "lt", "ge", "le", "gt", "ls", "hi",
];

fn dr_name(n: u8) -> &'static str {
    match n {
        0 => "TBR",
        1 => "RP",
        2 => "SSP",
        3 => "USP",
        4 => "MDH",
        5 => "MDL",
        _ => "DR?",
    }
}

fn dis_one(buf: &[u8], off: usize, va: u32) -> (usize, String) {
    if off + 2 > buf.len() {
        return (2, ".hword ???".to_owned());
    }
    let op = u16::from_be_bytes([buf[off], buf[off + 1]]);
    let hi8 = (op >> 8) as u8;
    let lo8 = (op & 0xFF) as u8;
    let n3 = ((op >> 12) & 0xF) as u8;
    let n2 = ((op >> 8) & 0xF) as u8;
    let n1 = ((op >> 4) & 0xF) as u8;
    let n0 = (op & 0xF) as u8;

    let s8 = |v: u8| -> i32 { (v as i8) as i32 };
    let s11 = |v: u16| -> i32 {
        let x = v & 0x7FF;
        if x & 0x400 != 0 { x as i32 - 2048 } else { x as i32 }
    };

    if hi8 == 0x9F && n1 == 0x8 {
        let imm = if off + 6 <= buf.len() {
            u32::from_be_bytes([buf[off + 2], buf[off + 3], buf[off + 4], buf[off + 5]])
        } else {
            0
        };
        return (6, format!("ldi:32   #0x{imm:08x}, r{n0}"));
    }
    if hi8 == 0x9B {
        let lo = if off + 4 <= buf.len() {
            u16::from_be_bytes([buf[off + 2], buf[off + 3]]) as u32
        } else {
            0
        };
        return (4, format!("ldi:20   #0x{:05x}, r{}", ((n1 as u32) << 16) | lo, n0));
    }
    if n3 == 0xC {
        return (2, format!("ldi:8    #0x{:02x}, r{}", (n2 << 4) | n1, n0));
    }
    if n3 == 0xD {
        let disp = s11((((n2 & 7) as u16) << 8) | lo8 as u16) * 2;
        let tgt = (va as i64 + 2 + disp as i64) as u32;
        let mnem = if n2 & 8 != 0 { "call:d" } else { "call" };
        return (2, format!("{mnem:<8} 0x{tgt:06x}"));
    }
    if n3 == 0xE || n3 == 0xF {
        let tgt = (va as i64 + 2 + (s8(lo8) * 2) as i64) as u32;
        let suf = if n3 == 0xF { ":d" } else { "" };
        return (2, format!("b{}{:<6} 0x{:06x}", CC[n2 as usize], suf, tgt));
    }
    if (2..=7).contains(&n3) {
        let size = (n3 >> 1) - 1;
        let disp = s8((n2 << 4) | n1) * (4 >> size);
        let mnemonic = ["ld", "st", "lduh", "sth", "ldub", "stb"][(n3 - 2) as usize];
        return if n3 & 1 == 0 {
            (2, format!("{mnemonic:<8} @(r14, #{disp}), r{n0}"))
        } else {
            (2, format!("{mnemonic:<8} r{n0}, @(r14, #{disp})"))
        };
    }

    let text = match hi8 {
        0x00 => format!("ld       @(r13, r{n1}), r{n0}"),
        0x01 => format!("lduh     @(r13, r{n1}), r{n0}"),
        0x02 => format!("ldub     @(r13, r{n1}), r{n0}"),
        0x03 => format!("ld       @(r15, #{}), r{}", (n1 as u32) * 4, n0),
        0x04 => format!("ld       @r{n1}, r{n0}"),
        0x05 => format!("lduh     @r{n1}, r{n0}"),
        0x06 => format!("ldub     @r{n1}, r{n0}"),
        0x07 if n1 == 0 => format!("ld       @r15+, r{n0}"),
        0x07 if n1 == 8 => format!("ld       @r15+, {}", dr_name(n0)),
        0x0F => format!("enter    #0x{:x}", (lo8 as u32) * 4),
        0x10 => format!("st       r{n0}, @(r13, r{n1})"),
        0x11 => format!("sth      r{n0}, @(r13, r{n1})"),
        0x12 => format!("stb      r{n0}, @(r13, r{n1})"),
        0x13 => format!("st       r{}, @(r15, #{})", n0, (n1 as u32) * 4),
        0x14 => format!("st       r{n0}, @r{n1}"),
        0x15 => format!("sth      r{n0}, @r{n1}"),
        0x16 => format!("stb      r{n0}, @r{n1}"),
        0x17 if n1 == 0 => format!("st       r{n0}, @-r15"),
        0x17 if n1 == 8 => format!("st       {}, @-r15", dr_name(n0)),
        0x80 | 0x81 => format!("band{}    #{n1}, @r{n0}", if hi8 == 0x80 { 'l' } else { 'h' }),
        0x90 | 0x91 => format!("bor{}     #{n1}, @r{n0}", if hi8 == 0x90 { 'l' } else { 'h' }),
        0x88 | 0x89 => format!("btst{}    #{n1}, @r{n0}", if hi8 == 0x88 { 'l' } else { 'h' }),
        0x82 => format!("and      r{n1}, r{n0}"),
        0x83 => format!("andccr   #0x{lo8:02x}"),
        0x87 => format!("stilm    #0x{lo8:02x}"),
        0x8B => format!("mov      r{n1}, r{n0}"),
        0x92 => format!("or       r{n1}, r{n0}"),
        0x93 => format!("orccr    #0x{lo8:02x}"),
        0x97 => match n1 {
            0x0 => format!("jmp      @r{n0}"),
            0x1 => format!("call     @r{n0}"),
            0x2 if n0 == 0 => "ret".to_owned(),
            0x8 => format!("extsb    r{n0}"),
            0x9 => format!("extub    r{n0}"),
            0xA => format!("extsh    r{n0}"),
            0xB => format!("extuh    r{n0}"),
            _ => format!(".hword   0x{op:04x}"),
        },
        0x9A => format!("eor      r{n1}, r{n0}"),
        0x9F if n1 == 0 => format!("jmp:d    @r{n0}"),
        0x9F if n1 == 1 => format!("call:d   @r{n0}"),
        0x9F if op == 0x9F20 => "ret:d".to_owned(),
        0x9F if op == 0x9F90 => "leave".to_owned(),
        0x9F if op == 0x9FA0 => "nop".to_owned(),
        0xA0 => format!("addn     #{n1}, r{n0}"),
        0xA1 => format!("addn2    #{}, r{}", (n1 as i32) - 16, n0),
        0xA2 => format!("addn     r{n1}, r{n0}"),
        0xA3 => format!("addsp    #{}", s8(lo8) * 4),
        0xA4 => format!("add      #{n1}, r{n0}"),
        0xA5 => format!("add2     #{}, r{}", (n1 as i32) - 16, n0),
        0xA6 => format!("add      r{n1}, r{n0}"),
        0xA8 => format!("cmp      #{n1}, r{n0}"),
        0xAA => format!("cmp      r{n1}, r{n0}"),
        0xAC => format!("sub      r{n1}, r{n0}"),
        0xAF => format!("mul      r{n1}, r{n0}"),
        0xB0 => format!("lsr      #{n1}, r{n0}"),
        0xB1 => format!("lsr2     #{}, r{}", (n1 as u32) + 16, n0),
        0xB4 => format!("lsl      #{n1}, r{n0}"),
        0xB5 => format!("lsl2     #{}, r{}", (n1 as u32) + 16, n0),
        0xB3 => format!("mov      r{}, {}", n0, dr_name(n1)),
        0xB7 => format!("mov      {}, r{}", dr_name(n1), n0),
        0xB8 => format!("asr      #{n1}, r{n0}"),
        0xB9 => format!("asr2     #{}, r{}", (n1 as u32) + 16, n0),
        0xBB => format!("muluh    r{n1}, r{n0}"),
        0xBF => format!("mulh     r{n1}, r{n0}"),
        _ => format!(".hword   0x{op:04x}"),
    };
    (2, text)
}

pub fn dis_range(buf: &[u8], va_start: u32, va_end: u32, delta: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut va = va_start.max(delta);
    while va < va_end {
        let off = (va - delta) as usize;
        if off >= buf.len() {
            break;
        }
        let (sz, text) = dis_one(buf, off, va);
        let mut hex = String::with_capacity(sz * 2);
        for b in &buf[off..(off + sz).min(buf.len())] {
            let _ = write!(hex, "{b:02x}");
        }
        out.push(format!("  0x{va:06x}: {hex:<12}  {text}"));
        va += sz as u32;
    }
    out
}
