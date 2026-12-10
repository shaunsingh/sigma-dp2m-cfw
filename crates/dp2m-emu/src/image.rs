//! Merrill firmware containers (DP1M / DP2M / DP3M), ELF/symbol helpers, and PNG output

use std::collections::BTreeMap;
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{self, Write};
use std::path::Path;

use crate::stock::{self, StockMap};

pub const C78_MAGIC: &[u8] = b"FUJITSU!";
pub const C78_LEN: usize = 0x0082_0000;
pub const S2_LEN: usize = 0x0088_4080;
pub const IPL_LEN: usize = 0x0002_0000;
pub const BASE: u32 = 0xA000_0000;
pub const S3_LEN: usize = 0x0080_0000;
pub const END: u32 = BASE + S3_LEN as u32;
pub const SDRAM_END: u32 = 0xB000_0000;

pub const VERSION_FIELDS: [usize; 3] = [0x10, 0x30, 0x40];

/// Spartan-6 FPGA sync word (`0xAA99_5566`) inside S3 (never modified by payload)
const FPGA_SYNC_WORD: [u8; 4] = [0xAA, 0x99, 0x55, 0x66];
const FPGA_SYNC_OFF_DP1M: usize = 0x0017_91F4;
const FPGA_SYNC_OFF_DP2M: usize = 0x0017_9010;
const FPGA_SYNC_OFF_DP3M: usize = 0x0017_95D0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraModel {
    Dp1m,
    Dp2m,
    Dp3m,
}

impl CameraModel {
    pub const ALL: [Self; 3] = [Self::Dp1m, Self::Dp2m, Self::Dp3m];

    pub fn from_pkg_bytes(raw: &[u8]) -> Option<Self> {
        if raw.starts_with(b"SIGMA.CODP1M") {
            Some(Self::Dp1m)
        } else if raw.starts_with(b"SIGMA.CODP2M") {
            Some(Self::Dp2m)
        } else if raw.starts_with(b"SIGMA.CODP3M") {
            Some(Self::Dp3m)
        } else {
            None
        }
    }

    pub fn from_s3_bytes(s3: &[u8]) -> Option<Self> {
        if s3.len() < S3_LEN {
            return None;
        }
        if s3[FPGA_SYNC_OFF_DP1M..FPGA_SYNC_OFF_DP1M + 4] == FPGA_SYNC_WORD {
            Some(Self::Dp1m)
        } else if s3[FPGA_SYNC_OFF_DP2M..FPGA_SYNC_OFF_DP2M + 4] == FPGA_SYNC_WORD {
            Some(Self::Dp2m)
        } else if s3[FPGA_SYNC_OFF_DP3M..FPGA_SYNC_OFF_DP3M + 4] == FPGA_SYNC_WORD {
            Some(Self::Dp3m)
        } else {
            None
        }
    }

    pub fn from_c78_bytes(c78: &[u8]) -> Option<Self> {
        if c78.len() != C78_LEN || !c78.starts_with(C78_MAGIC) {
            return None;
        }
        Self::from_s3_bytes(&c78[IPL_LEN..IPL_LEN + S3_LEN])
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Dp1m => "DP1M",
            Self::Dp2m => "DP2M",
            Self::Dp3m => "DP3M",
        }
    }

    pub const fn pkg_magic(self) -> &'static [u8] {
        match self {
            Self::Dp1m => b"SIGMA.CODP1M",
            Self::Dp2m => b"SIGMA.CODP2M",
            Self::Dp3m => b"SIGMA.CODP3M",
        }
    }

    pub const fn pkg_prefix(self) -> &'static str {
        match self {
            Self::Dp1m => "DP1MV",
            Self::Dp2m => "DP2MV",
            Self::Dp3m => "DP3MV",
        }
    }

    pub const fn m6m_filename(self) -> &'static str {
        match self {
            Self::Dp1m => "C77FRM.bin",
            Self::Dp2m => "C78FRM.bin",
            Self::Dp3m => "C79FRM.bin",
        }
    }

    pub const fn s1_len(self) -> usize {
        match self {
            Self::Dp1m => 0x0092_0000,
            Self::Dp2m | Self::Dp3m => 0x0082_0000,
        }
    }

    pub const fn s2_off(self) -> usize {
        0x80 + self.s1_len()
    }

    pub const fn s3_off(self) -> usize {
        self.s2_off() + S2_LEN
    }

    pub const fn pkg_len(self) -> usize {
        self.s3_off() + C78_LEN
    }

    pub const fn model_name(self) -> &'static str {
        match self {
            Self::Dp1m => "SIGMA DP1 Merrill",
            Self::Dp2m => "SIGMA DP2 Merrill",
            Self::Dp3m => "SIGMA DP3 Merrill",
        }
    }

    pub const fn stock_version(self) -> (u8, u8) {
        match self {
            Self::Dp1m => (1, 4),
            Self::Dp2m => (1, 5),
            Self::Dp3m => (1, 2),
        }
    }

    pub const fn fpga(self) -> (u32, u32) {
        match self {
            Self::Dp1m => (0xA017_91E4, 0xA023_D53E),
            Self::Dp2m => (0xA017_9000, 0xA023_D35A),
            Self::Dp3m => (0xA017_95C0, 0xA023_D91A),
        }
    }

    pub const fn code_end(self) -> u32 {
        self.fpga().0
    }

    pub const fn bss(self) -> u32 {
        match self {
            Self::Dp1m => 0xA07F_C36C,
            Self::Dp2m => 0xA07F_BC1C,
            Self::Dp3m => 0xA07F_C74C,
        }
    }

    pub const fn bss_end(self) -> u32 {
        match self {
            Self::Dp1m => 0xA0A1_FA00,
            Self::Dp2m => 0xA0A1_F398,
            Self::Dp3m => 0xA0A2_2020,
        }
    }

    pub const fn stock(self) -> &'static StockMap {
        stock::for_model(self)
    }
}

impl std::fmt::Display for CameraModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone)]
pub struct Package {
    pub model: CameraModel,
    pub raw: Vec<u8>,
}

impl Package {
    pub fn from_bytes(raw: Vec<u8>) -> Result<Self, String> {
        let model = CameraModel::from_pkg_bytes(&raw)
            .ok_or_else(|| "not a Merrill (DP1M/DP2M/DP3M) updater package".to_owned())?;
        if raw.len() < model.pkg_len() {
            return Err(format!("truncated {} updater package", model.name()));
        }
        let s3_off = u32::from_le_bytes(raw[0x64..0x68].try_into().expect("4-byte s3 offset")) as usize;
        if s3_off != model.s3_off() {
            return Err(format!(
                "unexpected {} package S3 offset {s3_off:#x} (expected {:#x})",
                model.name(),
                model.s3_off()
            ));
        }
        Ok(Self { model, raw })
    }

    pub fn field(&self, off: usize, n: usize) -> String {
        let s = &self.raw[off..off + n];
        let end = s.iter().position(|&b| b == 0).unwrap_or(n);
        s[..end].iter().map(|&b| b as char).collect()
    }

    pub fn versions(&self) -> [String; 3] {
        VERSION_FIELDS.map(|o| self.field(o, 16))
    }

    pub fn version(&self) -> String {
        self.field(VERSION_FIELDS[0], 16)
    }

    pub fn date(&self) -> String {
        self.field(0x50, 8)
    }

    pub fn c78_off(&self) -> usize {
        u32::from_le_bytes(self.raw[0x64..0x68].try_into().expect("4-byte s3 offset")) as usize
    }

    pub fn flags(&self) -> u8 {
        self.raw[0x70]
    }

    pub fn segments(&self) -> [(&'static str, usize, usize); 4] {
        [
            ("header", 0, 0x80),
            ("bridge", 0x80, self.model.s1_len()),
            ("m5", self.model.s2_off(), S2_LEN),
            ("m6m", self.c78_off(), C78_LEN),
        ]
    }

    pub fn segment(&self, name: &str) -> &[u8] {
        let (_, off, len) = self.segments().into_iter().find(|(n, _, _)| *n == name).expect("known segment");
        &self.raw[off..off + len]
    }
}

#[derive(Clone)]
pub struct Image {
    pub model: CameraModel,
    pub c78: Vec<u8>,
    pub pkg: Option<Package>,
}

impl Image {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_bytes(raw)
    }

    pub fn from_bytes(raw: Vec<u8>) -> Result<Self, String> {
        if CameraModel::from_pkg_bytes(&raw).is_some() {
            let pkg = Package::from_bytes(raw)?;
            let model = pkg.model;
            let c78 = pkg.segment("m6m").to_vec();
            return Ok(Self { model, c78, pkg: Some(pkg) });
        }
        let model = CameraModel::from_c78_bytes(&raw)
            .ok_or_else(|| "not a Merrill package or C77/C78/C79FRM.bin".to_owned())?;
        Ok(Self { model, c78: raw, pkg: None })
    }

    #[inline]
    pub const fn stock(&self) -> &'static StockMap {
        self.model.stock()
    }

    #[inline]
    pub const fn fpga(&self) -> (u32, u32) {
        self.model.fpga()
    }

    #[inline]
    pub const fn code_end(&self) -> u32 {
        self.model.code_end()
    }

    #[inline]
    pub const fn bss(&self) -> u32 {
        self.model.bss()
    }

    #[inline]
    pub fn s3(&self) -> &[u8] {
        &self.c78[IPL_LEN..IPL_LEN + S3_LEN]
    }

    #[inline]
    pub fn rd(&self, va: u32, n: usize) -> &[u8] {
        let o = (va - BASE) as usize;
        &self.s3()[o..o + n]
    }

    #[inline]
    pub fn u8(&self, va: u32) -> u8 {
        self.s3()[(va - BASE) as usize]
    }

    #[inline]
    pub fn u16(&self, va: u32) -> u16 {
        let o = (va - BASE) as usize;
        u16::from_be_bytes([self.s3()[o], self.s3()[o + 1]])
    }

    #[inline]
    pub fn u32(&self, va: u32) -> u32 {
        let o = (va - BASE) as usize;
        u32::from_be_bytes(self.s3()[o..o + 4].try_into().expect("4-byte u32"))
    }

    pub fn cstr(&self, va: u32, max: usize) -> String {
        let o = (va - BASE) as usize;
        let lim = max.min(S3_LEN - o);
        let slice = &self.s3()[o..o + lim];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(lim);
        String::from_utf8_lossy(&slice[..end]).into_owned()
    }

    pub fn bl_target(&self, va: u32) -> Option<u32> {
        let hi = self.u16(va) as u32;
        let lo = self.u16(va + 2) as u32;
        if (hi & 0xF800) != 0xF000 || (lo & 0xE800) != 0xE800 {
            return None;
        }
        let off = ((hi & 0x7FF) << 12) | ((lo & 0x7FF) << 1);
        let sext = ((off << 9) as i32) >> 9;
        let t = va.wrapping_add(4).wrapping_add(sext as u32);
        Some(if (lo & 0xF800) == 0xE800 { t & !3 } else { t })
    }

    pub fn arm_bl_target(&self, va: u32) -> Option<u32> {
        let w = self.u32(va);
        if (w & 0xFF00_0000) != 0xEB00_0000 {
            return None;
        }
        let off = (((w & 0x00FF_FFFF) as i32) << 8) >> 6;
        Some(va.wrapping_add(8).wrapping_add(off as u32))
    }

    pub fn text_at(&self, va: u32, min_len: usize) -> Option<String> {
        if !(BASE..END).contains(&va) {
            return None;
        }
        let s = self.cstr(va, 80);
        (s.len() >= min_len && s.bytes().all(|b| (32..127).contains(&b))).then_some(s)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Sym {
    pub addr: u32,
    pub size: u32,
    pub is_data: bool,
}

impl Sym {
    #[inline]
    pub fn va(self) -> u32 {
        if self.is_data { self.addr } else { self.addr & !1 }
    }
}

/// parse `m6m.syms` (`"<hex_addr> <dec_size> <name> [D|T]"`), dropping ELF `$a/$t/$d` mapping symbols
pub fn load_syms(path: &Path) -> Result<BTreeMap<String, Sym>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(a), Some(n), Some(name)) = (it.next(), it.next(), it.next()) else { continue };
        if name.starts_with('$') {
            continue;
        }
        let addr = u32::from_str_radix(a, 16).map_err(|_| format!("bad sym addr '{a}'"))?;
        let size = n.parse::<u32>().map_err(|_| format!("bad sym size '{n}'"))?;
        let is_data = it.next() == Some("D");
        out.insert(name.to_owned(), Sym { addr, size, is_data });
    }
    Ok(out)
}

/// extract a named section from a big-endian 32-bit ELF (`m6m.elf`)
#[cfg(not(target_arch = "wasm32"))]
pub fn elf_section<'a>(raw: &'a [u8], want: &[u8]) -> Result<&'a [u8], String> {
    use object::read::elf::{FileHeader, SectionHeader};
    let hdr = object::elf::FileHeader32::<object::BigEndian>::parse(raw)
        .map_err(|e| format!("ELF header: {e}"))?;
    let endian = hdr.endian().map_err(|e| format!("ELF endian: {e}"))?;
    let sections = hdr.sections(endian, raw).map_err(|e| format!("ELF sections: {e}"))?;
    let (_, sh) = sections
        .section_by_name(endian, want)
        .ok_or_else(|| format!("ELF section {:?} not found", String::from_utf8_lossy(want)))?;
    sh.data(endian, raw)
        .map_err(|e| format!("ELF section {:?}: {e}", String::from_utf8_lossy(want)))
}

/// encode an RGB8 PNG
#[cfg(not(target_arch = "wasm32"))]
pub fn write_rgb_png(
    out: impl Write,
    width: u32,
    height: u32,
    pixels: &[[u8; 3]],
) -> io::Result<()> {
    if (width as usize).checked_mul(height as usize) != Some(pixels.len()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid RGB PNG dimensions"));
    }
    let mut enc = png::Encoder::new(out, width, height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Default);
    enc.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
    let mut writer = enc.write_header().map_err(io::Error::other)?;
    writer.write_image_data(pixels.as_flattened()).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elf_section_rejects_truncated_and_sym_preserves_odd_data_va() {
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(elf_section(b"", b".text").is_err());
            assert!(elf_section(b"\x7fELFshort", b".text").is_err());
        }
        let data_even = Sym { addr: 0xA026_737E, size: 1, is_data: true };
        let data_odd = Sym { addr: 0xA026_737F, size: 1, is_data: true };
        let thumb_fn = Sym { addr: 0xA005_A59F, size: 32, is_data: false };
        assert_eq!(data_even.va(), 0xA026_737E);
        assert_eq!(data_odd.va(), 0xA026_737F);
        assert_eq!(thumb_fn.va(), 0xA005_A59E);
    }
}
