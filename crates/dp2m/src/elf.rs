//! minimal ELF32 big-endian reader: sections & symbols of a linked image

pub struct Section<'a> {
    pub name: String,
    pub kind: u32,
    pub flags: u32,
    pub addr: u32,
    pub lma: u32,
    pub data: &'a [u8],
    pub size: u32,
}

pub struct Symbol {
    pub name: String,
    pub value: u32,
    pub size: u32,
    pub info: u8,
    pub shndx: u16,
}

pub const SHT_NOBITS: u32 = 8;
pub const SHF_ALLOC: u32 = 2;
pub const SHF_EXECINSTR: u32 = 4;
pub const STT_OBJECT: u8 = 1;

pub struct Elf<'a> {
    pub sections: Vec<Section<'a>>,
    pub symbols: Vec<Symbol>,
}

fn be32(b: &[u8], o: usize) -> Result<u32, String> {
    let s = b.get(o..o + 4).ok_or_else(|| format!("ELF truncated at offset {o:#x}"))?;
    Ok(u32::from_be_bytes(s.try_into().unwrap()))
}

fn be16(b: &[u8], o: usize) -> Result<usize, String> {
    let s = b.get(o..o + 2).ok_or_else(|| format!("ELF truncated at offset {o:#x}"))?;
    Ok(u16::from_be_bytes(s.try_into().unwrap()) as usize)
}

fn cstr(b: &[u8], o: usize) -> Result<String, String> {
    let tail = b.get(o..).ok_or_else(|| format!("ELF string offset {o:#x} out of range"))?;
    let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

impl<'a> Elf<'a> {
    pub fn parse(b: &'a [u8]) -> Result<Self, String> {
        if b.len() < 52 || &b[0..4] != b"\x7fELF" || b[4] != 1 || b[5] != 2 {
            return Err("expected ELF32 big-endian".into());
        }
        let (phoff, phentsize, phnum) = (be32(b, 28)? as usize, be16(b, 42)?, be16(b, 44)?);
        let mut pt_loads: Vec<(usize, u32, u32, usize, u32)> = Vec::new();
        if phnum > 0 {
            if phentsize < 32 {
                return Err("invalid ELF program header size".into());
            }
            for i in 0..phnum {
                let p = phoff
                    .checked_add(i.checked_mul(phentsize).ok_or("ELF phdr offset overflow")?)
                    .ok_or("ELF phdr offset overflow")?;
                if p.checked_add(phentsize).is_none_or(|end| end > b.len()) {
                    return Err(format!("ELF program header {i} out of bounds"));
                }
                if be32(b, p)? == 1 {
                    // PT_LOAD: (p_offset, p_vaddr, p_paddr, p_filesz, p_memsz)
                    pt_loads.push((
                        be32(b, p + 4)? as usize,
                        be32(b, p + 8)?,
                        be32(b, p + 12)?,
                        be32(b, p + 16)? as usize,
                        be32(b, p + 20)?,
                    ));
                }
            }
        }

        let (shoff, shentsize, shnum, shstrndx) =
            (be32(b, 32)? as usize, be16(b, 46)?, be16(b, 48)?, be16(b, 50)?);
        if shentsize < 40 || shstrndx >= shnum {
            return Err("invalid ELF section table header".into());
        }
        let hdr = |i: usize| -> Result<usize, String> {
            let off = shoff
                .checked_add(i.checked_mul(shentsize).ok_or("ELF section offset overflow")?)
                .ok_or("ELF section offset overflow")?;
            if off.checked_add(shentsize).is_none_or(|end| end > b.len()) {
                return Err(format!("ELF section header {i} out of bounds"));
            }
            Ok(off)
        };
        let shstr = be32(b, hdr(shstrndx)? + 16)? as usize;

        let mut sections = Vec::with_capacity(shnum);
        let mut symtab = None;
        for i in 0..shnum {
            let h = hdr(i)?;
            let (kind, flags, addr, off, size) = (
                be32(b, h + 4)?,
                be32(b, h + 8)?,
                be32(b, h + 12)?,
                be32(b, h + 16)? as usize,
                be32(b, h + 20)?,
            );
            let data = if kind == SHT_NOBITS {
                &b[0..0]
            } else {
                let end = off.checked_add(size as usize).ok_or("ELF section size overflow")?;
                b.get(off..end).ok_or_else(|| format!("ELF section {i} out of bounds"))?
            };
            if kind == 2 {
                symtab = Some((off, size as usize, be32(b, h + 24)? as usize));
            }
            let lma = if (flags & SHF_ALLOC) != 0 && kind != SHT_NOBITS && size > 0 {
                pt_loads
                    .iter()
                    .find(|&&(p_off, p_va, _, p_fsz, p_msz)| {
                        off >= p_off
                            && off.saturating_add(size as usize) <= p_off.saturating_add(p_fsz)
                            && addr >= p_va
                            && addr.saturating_add(size) <= p_va.saturating_add(p_msz)
                    })
                    .map_or(addr, |&(_, p_va, p_pa, _, _)| p_pa.wrapping_add(addr.wrapping_sub(p_va)))
            } else {
                addr
            };
            sections.push(Section {
                name: cstr(b, shstr.checked_add(be32(b, h)? as usize).ok_or("ELF name offset overflow")?)?,
                kind,
                flags,
                addr,
                lma,
                data,
                size,
            });
        }

        let mut symbols = Vec::new();
        if let Some((off, size, link)) = symtab {
            if link >= shnum {
                return Err("ELF symtab sh_link out of range".into());
            }
            let strtab = be32(b, hdr(link)? + 16)? as usize;
            let end = off.checked_add(size).ok_or("ELF symtab size overflow")?;
            if end > b.len() {
                return Err("ELF symtab out of bounds".into());
            }
            for s in (off..end).step_by(16).skip(1) {
                if s + 16 > end {
                    break;
                }
                symbols.push(Symbol {
                    name: cstr(b, strtab.checked_add(be32(b, s)? as usize).ok_or("ELF sym name overflow")?)?,
                    value: be32(b, s + 4)?,
                    size: be32(b, s + 8)?,
                    info: b[s + 12],
                    shndx: be16(b, s + 14)? as u16,
                });
            }
        }
        Ok(Self { sections, symbols })
    }

    pub fn section(&self, name: &str) -> Option<&Section<'a>> {
        self.sections.iter().find(|s| s.name == name)
    }

    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::Elf;

    #[test]
    fn truncated_elf_returns_err() {
        let mut buf = vec![0u8; 52];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 1;
        buf[5] = 2;
        buf[32..36].copy_from_slice(&0x100u32.to_be_bytes());
        buf[46..48].copy_from_slice(&40u16.to_be_bytes());
        buf[48..50].copy_from_slice(&2u16.to_be_bytes());
        buf[50..52].copy_from_slice(&1u16.to_be_bytes());
        assert!(Elf::parse(&buf).is_err());
    }

    #[test]
    fn parses_pt_load_lma_distinct_from_vma() {
        let mut buf = vec![0u8; 0x200];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[4] = 1; // ELF32
        buf[5] = 2; // big-endian
        buf[28..32].copy_from_slice(&0x40u32.to_be_bytes()); // e_phoff
        buf[32..36].copy_from_slice(&0x80u32.to_be_bytes()); // e_shoff
        buf[42..44].copy_from_slice(&32u16.to_be_bytes()); // e_phentsize
        buf[44..46].copy_from_slice(&1u16.to_be_bytes()); // e_phnum
        buf[46..48].copy_from_slice(&40u16.to_be_bytes()); // e_shentsize
        buf[48..50].copy_from_slice(&3u16.to_be_bytes()); // e_shnum
        buf[50..52].copy_from_slice(&2u16.to_be_bytes()); // e_shstrndx

        // PT_LOAD at 0x40: off=0x140, vaddr=0x0000_0400, paddr=0xA008_E4F0, filesz=16, memsz=16
        buf[0x40..0x44].copy_from_slice(&1u32.to_be_bytes());
        buf[0x44..0x48].copy_from_slice(&0x140u32.to_be_bytes());
        buf[0x48..0x4C].copy_from_slice(&0x0000_0400u32.to_be_bytes());
        buf[0x4C..0x50].copy_from_slice(&0xA008_E4F0u32.to_be_bytes());
        buf[0x50..0x54].copy_from_slice(&16u32.to_be_bytes());
        buf[0x54..0x58].copy_from_slice(&16u32.to_be_bytes());

        // Section 1 (.itcm) at 0x80 + 40: name=1, SHT_PROGBITS=1, SHF_ALLOC|EXEC=6, addr=0x400, off=0x140, size=16
        let s1 = 0x80 + 40;
        buf[s1..s1 + 4].copy_from_slice(&1u32.to_be_bytes());
        buf[s1 + 4..s1 + 8].copy_from_slice(&1u32.to_be_bytes());
        buf[s1 + 8..s1 + 12].copy_from_slice(&6u32.to_be_bytes());
        buf[s1 + 12..s1 + 16].copy_from_slice(&0x0000_0400u32.to_be_bytes());
        buf[s1 + 16..s1 + 20].copy_from_slice(&0x140u32.to_be_bytes());
        buf[s1 + 20..s1 + 24].copy_from_slice(&16u32.to_be_bytes());

        // Section 2 (.shstrtab) at 0x80 + 80: off=0x160, size=16
        let s2 = 0x80 + 80;
        buf[s2 + 4..s2 + 8].copy_from_slice(&3u32.to_be_bytes());
        buf[s2 + 16..s2 + 20].copy_from_slice(&0x160u32.to_be_bytes());
        buf[s2 + 20..s2 + 24].copy_from_slice(&16u32.to_be_bytes());
        buf[0x160..0x167].copy_from_slice(b"\0.itcm\0");

        let elf = Elf::parse(&buf).expect("parse ELF with PT_LOAD");
        let sec = elf.section(".itcm").expect(".itcm");
        assert_eq!(sec.addr, 0x0000_0400);
        assert_eq!(sec.lma, 0xA008_E4F0);
        assert_eq!(sec.size, 16);
    }
}
