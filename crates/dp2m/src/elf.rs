//! minimal ELF32 big-endian reader: sections & symbols of a linked image

pub struct Section<'a> {
    pub name: String,
    pub kind: u32,
    pub flags: u32,
    pub addr: u32,
    pub data: &'a [u8],
    pub size: u32,
}

pub struct Symbol {
    pub name: String,
    pub value: u32,
    pub size: u32,
    pub info: u8,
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
            let (kind, off, size) = (be32(b, h + 4)?, be32(b, h + 16)? as usize, be32(b, h + 20)?);
            let data = if kind == SHT_NOBITS {
                &b[0..0]
            } else {
                let end = off.checked_add(size as usize).ok_or("ELF section size overflow")?;
                b.get(off..end).ok_or_else(|| format!("ELF section {i} out of bounds"))?
            };
            if kind == 2 {
                symtab = Some((off, size as usize, be32(b, h + 24)? as usize));
            }
            sections.push(Section {
                name: cstr(b, shstr.checked_add(be32(b, h)? as usize).ok_or("ELF name offset overflow")?)?,
                kind,
                flags: be32(b, h + 8)?,
                addr: be32(b, h + 12)?,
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
}
