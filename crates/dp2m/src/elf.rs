//! big-endian ELF32 section & symbol reader

use object::elf::{FileHeader32, PT_LOAD};
use object::read::elf::{FileHeader, ProgramHeader, SectionHeader, Sym as ElfSym};
use object::BigEndian;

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

pub const SHT_NOBITS: u32 = object::elf::SHT_NOBITS;
pub const SHF_ALLOC: u32 = object::elf::SHF_ALLOC;
pub const SHF_EXECINSTR: u32 = object::elf::SHF_EXECINSTR;
pub const STT_OBJECT: u8 = object::elf::STT_OBJECT;

pub struct Elf<'a> {
    pub sections: Vec<Section<'a>>,
    pub symbols: Vec<Symbol>,
}

impl<'a> Elf<'a> {
    pub fn parse(b: &'a [u8]) -> Result<Self, String> {
        let hdr = FileHeader32::<BigEndian>::parse(b).map_err(|e| format!("ELF header: {e}"))?;
        let endian = hdr.endian().map_err(|e| format!("ELF endian: {e}"))?;
        let phdrs = hdr.program_headers(endian, b).map_err(|e| format!("ELF phdrs: {e}"))?;
        let pt_loads: Vec<_> = phdrs
            .iter()
            .filter(|p| p.p_type(endian) == PT_LOAD)
            .map(|p| {
                (
                    p.p_offset(endian) as usize,
                    p.p_vaddr(endian),
                    p.p_paddr(endian),
                    p.p_filesz(endian) as usize,
                    p.p_memsz(endian),
                )
            })
            .collect();

        let sh_table = hdr.sections(endian, b).map_err(|e| format!("ELF sections: {e}"))?;
        let mut sections = Vec::with_capacity(sh_table.len());
        for sh in sh_table.iter() {
            let name = String::from_utf8_lossy(
                sh_table.section_name(endian, sh).map_err(|e| format!("ELF section name: {e}"))?,
            )
            .into_owned();
            let kind = sh.sh_type(endian);
            let flags = sh.sh_flags(endian);
            let addr = sh.sh_addr(endian);
            let size = sh.sh_size(endian);
            let off = sh.sh_offset(endian) as usize;
            let data = if kind == SHT_NOBITS {
                &b[0..0]
            } else {
                sh.data(endian, b).map_err(|e| format!("ELF section '{name}': {e}"))?
            };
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
            sections.push(Section { name, kind, flags, addr, lma, data, size });
        }

        let mut symbols = Vec::new();
        let symtab = sh_table
            .symbols(endian, b, object::elf::SHT_SYMTAB)
            .map_err(|e| format!("ELF symtab: {e}"))?;
        let strtab = symtab.strings();
        for sym in symtab.symbols().iter().skip(1) {
            let name = String::from_utf8_lossy(
                sym.name(endian, strtab).map_err(|e| format!("ELF sym name: {e}"))?,
            )
            .into_owned();
            symbols.push(Symbol {
                name,
                value: sym.st_value(endian),
                size: sym.st_size(endian),
                info: sym.st_info(),
                shndx: sym.st_shndx(endian),
            });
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
        buf[6] = 1; // EV_CURRENT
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
