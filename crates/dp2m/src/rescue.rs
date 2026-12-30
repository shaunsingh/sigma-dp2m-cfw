//! builds a complete M5 NOR image for one camera: firmware + the per-body data from its M6M NAND (`M6MCAL.BIN`,
//! written by `firmware/rescue`). for an external programmer; nothing here or in the applet flashes anything

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use dp2m_emu::image::CameraModel;

use crate::m5::{self, S2_LEN};

const SEC: usize = 512;
const NAND_LEN: usize = 0x4E00 * SEC;
const DUMP_LEN: usize = NAND_LEN + SEC;

/// `Firm.bin[FIRM_NOR..]` is written to `VA 0x00040000..0x00840000`; chip address = `VA & 0x7FFFFF`
const FIRM_NOR: usize = 0x4080;
const NOR_VA: usize = 0x0004_0000;
pub const NOR_LEN: usize = 0x0080_0000;

const CAM_VA: usize = 0x0010_0000;
const CAM_LEN: usize = 0x0038_0000;
/// stock pads the camfile w/ 0xFF up to here in both copies
const CAM_USED: usize = 0x0030_0000;
const ADJ_VA: usize = 0x0080_6000;
const ADJ_LEN: usize = 0x2000;
const WB_VA: usize = 0x0080_4000;

/// (bank, copy, first sector, sectors), same table as `rescue.c`
const REGIONS: [(u32, u32, usize, usize); 8] = [
    (0, 0, 0x0000, 0x0004),
    (0, 1, 0x0100, 0x0004),
    (1, 0, 0x0200, 0x0010),
    (1, 1, 0x0300, 0x0010),
    (2, 0, 0x0400, 0x1C00),
    (2, 1, 0x2000, 0x1C00),
    (3, 0, 0x3C00, 0x0900),
    (3, 1, 0x4500, 0x0900),
];

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().expect("4 bytes"))
}

const fn chip(va: usize) -> usize {
    va & (NOR_LEN - 1)
}

/// `[u32 len][FCMb...]`, returns `len + 4`
fn camfile_len(b: &[u8]) -> Option<usize> {
    let len = be32(b, 0) as usize;
    (&b[4..8] == b"FCMb" && (0x1000..=CAM_USED - 4).contains(&len)).then_some(len + 4)
}

pub struct NandDump<'a> {
    data: &'a [u8],
    pub model: u32,
    bad: [u32; 8],
}

impl<'a> NandDump<'a> {
    pub fn parse(raw: &'a [u8]) -> Result<Self, String> {
        if raw.len() != DUMP_LEN {
            return Err(format!("NAND dump is {} B, expected {DUMP_LEN} (copy interrupted?)", raw.len()));
        }
        let (data, t) = raw.split_at(NAND_LEN);
        if &t[..4] != b"D2NV" || be32(t, 4) != 1 || be32(t, 12) as usize != NAND_LEN || be32(t, 20) != 8 {
            return Err("not an M6MCAL.BIN dump".into());
        }
        if crc32fast::hash(data) != be32(t, 16) {
            return Err("NAND dump CRC mismatch, copy it from the card again".into());
        }
        let mut bad = [0u32; 8];
        for (i, &(bank, copy, sec, cnt)) in REGIONS.iter().enumerate() {
            let r = 24 + i * 24;
            if (be32(t, r), be32(t, r + 4), be32(t, r + 8) as usize, be32(t, r + 12) as usize) != (bank, copy, sec, cnt) {
                return Err(format!("NAND dump: unexpected region table (bank {bank} copy {copy})"));
            }
            bad[i] = be32(t, r + 16);
        }
        Ok(Self { data, model: be32(t, 8), bad })
    }

    fn copy(&self, i: usize) -> &'a [u8] {
        let (_, _, sec, cnt) = REGIONS[i];
        &self.data[sec * SEC..(sec + cnt) * SEC]
    }

    /// the usable copy of a bank: stock reads copy 1 & falls back to copy 2
    fn bank(&self, bank: usize, valid: impl Fn(&[u8]) -> bool, log: &mut String) -> Result<&'a [u8], String> {
        let (a, b) = (2 * bank, 2 * bank + 1);
        let ok = [a, b].map(|i| self.bad[i] == 0 && valid(self.copy(i)));
        let state = match ok {
            [true, true] if self.copy(a) == self.copy(b) => "both copies readable & identical",
            [true, true] => "copies DIFFER, using copy 1 like stock",
            [true, false] => "copy 2 unusable, using copy 1",
            [false, true] => "copy 1 unusable, using copy 2",
            [false, false] => return Err(format!("NAND bank {bank}: neither copy is usable")),
        };
        let _ = writeln!(log, "  NAND bank {bank}: {state}");
        Ok(self.copy(if ok[0] { a } else { b }))
    }
}

/// `Firm.bin` out of an updater package, or as is
fn firm_of(fw: &[u8]) -> Result<(Option<CameraModel>, &[u8]), String> {
    let (model, firm) = match CameraModel::from_pkg_bytes(fw) {
        Some(m) if fw.len() == m.pkg_len() => (Some(m), &fw[m.s2_off()..m.s2_off() + S2_LEN]),
        _ if fw.len() == S2_LEN => (None, fw),
        _ => return Err("firmware is neither a DPxMVxxx.bin package nor a Firm.bin".into()),
    };
    if &firm[..16] != b"SIGMA.CODSLRSD15" || m5::stored_checksum(firm) != m5::m5_checksum(firm) {
        return Err("M5 image header or checksum is wrong".into());
    }
    Ok((model, firm))
}

/// 8 MB in chip order, big endian halfwords (D15..D8 first)
pub fn nor_image(fw: &[u8], nand: &NandDump, log: &mut String) -> Result<Vec<u8>, String> {
    let (model, firm) = firm_of(fw)?;
    if let Some(m) = model.filter(|m| m.name() != format!("DP{}M", nand.model)) {
        return Err(format!("firmware is for a {}, the NAND dump is from a DP{}M", m.name(), nand.model));
    }
    let mut va_order = firm[FIRM_NOR..FIRM_NOR + NOR_LEN].to_vec();

    let cam = nand.bank(2, |b| camfile_len(b).is_some(), log)?;
    let n = camfile_len(cam).expect("checked by bank()");
    let at = CAM_VA - NOR_VA;
    let stock_n = camfile_len(&va_order[at..]);
    let _ = writeln!(
        log,
        "  camfile: {n} B{}",
        if stock_n == Some(n) && va_order[at..at + n] == cam[..n] { ", IDENTICAL to the one in the firmware (not per-body?)" } else { "" }
    );
    // stock erases only the 64 KB sectors it needs, the rest of the region is 0 in every firmware (DP1M: same bytes)
    let erased = n.next_multiple_of(0x1_0000);
    va_order[at..at + erased].fill(0xFF);
    va_order[at + erased..at + CAM_LEN].fill(0);
    va_order[at..at + n].copy_from_slice(&cam[..n]);

    let adj = nand.bank(1, |b| b.iter().any(|&v| v != 0 && v != 0xFF), log)?;
    va_order[ADJ_VA - NOR_VA..ADJ_VA - NOR_VA + ADJ_LEN].copy_from_slice(&adj[..ADJ_LEN]);

    // custom WB only lives in the NOR. it stays as in the firmware (0, the M5 doesn't check it), so set one before using it

    let mut out = vec![0u8; NOR_LEN];
    let head = NOR_LEN - NOR_VA;
    out[chip(NOR_VA)..].copy_from_slice(&va_order[..head]);
    out[..NOR_VA].copy_from_slice(&va_order[head..]);
    Ok(out)
}

/// what region of the NOR a VA belongs to
const fn region(va: usize) -> &'static str {
    match va {
        CAM_VA..0x0048_0000 => "camfile",
        WB_VA..ADJ_VA => "custom WB",
        ADJ_VA..0x0080_8000 => "AdjustData",
        _ => "firmware",
    }
}

/// compares w/ a dump the M5 made of itself (`M5NOR.BIN`, VA order). returns bytes that differ outside custom WB
pub fn compare(image: &[u8], dump: &[u8], log: &mut String) -> Result<usize, String> {
    if dump.len() != NOR_LEN {
        return Err(format!("NOR dump is {} B, expected {NOR_LEN}", dump.len()));
    }
    let mut runs: Vec<(usize, usize, usize)> = Vec::new(); // first VA, last VA, bytes
    for (i, &d) in dump.iter().enumerate() {
        let va = NOR_VA + i;
        if image[chip(va)] == d {
            continue;
        }
        match runs.last_mut() {
            Some(r) if va - r.1 <= 64 && region(r.0) == region(va) => {
                r.1 = va;
                r.2 += 1;
            }
            _ => runs.push((va, va, 1)),
        }
    }
    let bad = runs.iter().filter(|r| region(r.0) != "custom WB").map(|r| r.2).sum();
    for name in ["firmware", "camfile", "AdjustData", "custom WB"] {
        let (n, bytes) = runs.iter().filter(|r| region(r.0) == name).fold((0, 0), |a, r| (a.0 + 1, a.1 + r.2));
        let _ = writeln!(log, "  {name:<10} {}", if n == 0 { "same".into() } else { format!("{bytes} B differ in {n} places") });
    }
    for r in runs.iter().take(24) {
        let (i, c) = (r.0 - NOR_VA, chip(r.0));
        let k = (r.1 - r.0 + 1).min(8);
        let _ = writeln!(
            log,
            "    VA {:#010x}..{:#010x} {:<10} {:>7} B  image {:02x?} camera {:02x?}",
            r.0, r.1 + 1, region(r.0), r.2, &image[c..c + k], &dump[i..i + k]
        );
    }
    if runs.len() > 24 {
        let _ = writeln!(log, "    ... {} more", runs.len() - 24);
    }
    Ok(bad)
}

pub fn run(fw: &Path, nand: &Path, nor: Option<&Path>, out: &Path) -> Result<(), String> {
    let read = |p: &Path| fs::read(p).map_err(|e| format!("read {}: {e}", p.display()));
    let (fw, nand) = (read(fw)?, read(nand)?);
    let dump = NandDump::parse(&nand)?;
    let mut log = format!("DP{}M\n", dump.model);
    let img = nor_image(&fw, &dump, &mut log);
    print!("{log}");
    let img = img?;

    fs::create_dir_all(out).map_err(|e| format!("mkdir {}: {e}", out.display()))?;
    let swapped: Vec<u8> = img.as_chunks::<2>().0.iter().flat_map(|h| [h[1], h[0]]).collect();
    for (name, data) in [("m5nor-be.bin", &img), ("m5nor-le.bin", &swapped)] {
        let p = out.join(name);
        fs::write(&p, data).map_err(|e| format!("write {}: {e}", p.display()))?;
        println!("  wrote {} ({} B, crc32 {:08x})", p.display(), data.len(), crc32fast::hash(data));
    }
    println!("  right byte order: the programmer shows words 4643 4d62 (\"FCMb\") at word address 080002");

    if let Some(p) = nor {
        let mut log = String::from("image vs. the camera's own NOR:\n");
        let bad = compare(&img, &read(p)?, &mut log);
        print!("{log}");
        match bad? {
            0 => println!("  OK, only custom WB may differ"),
            n => println!("  {n} B differ outside custom WB"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn firm() -> Vec<u8> {
        let mut f: Vec<u8> = (0..S2_LEN).map(|i| if i < FIRM_NOR + NOR_LEN { (i / 512 + i) as u8 } else { 0 }).collect();
        f[..16].copy_from_slice(b"SIGMA.CODSLRSD15");
        f[0x4C..0x50].fill(0);
        let sum = m5::m5_checksum(&f);
        f[0x4C..0x50].copy_from_slice(&sum.to_be_bytes());
        f
    }

    fn nand_dump(cam: &[u8], bad: [u32; 8]) -> Vec<u8> {
        let mut d = vec![0xFFu8; NAND_LEN];
        for c in [0x400, 0x2000] {
            d[c * SEC..c * SEC + 4].copy_from_slice(&(cam.len() as u32).to_be_bytes());
            d[c * SEC + 4..c * SEC + 4 + cam.len()].copy_from_slice(cam);
        }
        for c in [0x200, 0x300] {
            d[c * SEC..c * SEC + ADJ_LEN].fill(0xA5);
        }
        seal(d, bad)
    }

    fn seal(mut d: Vec<u8>, bad: [u32; 8]) -> Vec<u8> {
        let mut t = vec![0u8; SEC];
        t[..4].copy_from_slice(b"D2NV");
        for (off, v) in [(4, 1), (8, 2), (12, NAND_LEN as u32), (16, crc32fast::hash(&d)), (20, 8)] {
            t[off..off + 4].copy_from_slice(&u32::to_be_bytes(v));
        }
        for (i, r) in REGIONS.iter().enumerate() {
            for (k, v) in [r.0, r.1, r.2 as u32, r.3 as u32, bad[i]].into_iter().enumerate() {
                t[24 + i * 24 + k * 4..28 + i * 24 + k * 4].copy_from_slice(&v.to_be_bytes());
            }
        }
        d.extend(t);
        d
    }

    fn camfile() -> Vec<u8> {
        let mut c = b"FCMb".to_vec();
        c.extend((0..0x5000u32).map(|i| (i * 7) as u8));
        c
    }

    #[test]
    fn image_is_chip_ordered_and_carries_the_nand_data() {
        let (f, cam) = (firm(), camfile());
        let raw = nand_dump(&cam, [0; 8]);
        let img = nor_image(&f, &NandDump::parse(&raw).unwrap(), &mut String::new()).unwrap();
        assert_eq!(img.len(), NOR_LEN);
        // documented mapping, outside the per-body regions
        assert_eq!(img[0x04_0000..0x10_0000], f[0x4080..0xC_4080]);
        assert_eq!(img[0x48_0000..], f[0x44_4080..0x7C_4080]);
        assert_eq!(img[..0x4000], f[0x7C_4080..0x7C_8080]);
        assert_eq!(img[0x8000..0x4_0000], f[0x7C_C080..0x80_4080]);
        assert_eq!(img[0x10_0000..0x10_0004], (cam.len() as u32).to_be_bytes());
        assert_eq!(img[0x10_0004..0x10_0004 + cam.len()], cam[..]);
        assert!(img[0x10_0004 + cam.len()..0x11_0000].iter().all(|&b| b == 0xFF));
        assert!(img[0x11_0000..0x48_0000].iter().all(|&b| b == 0));
        assert!(img[0x6000..0x8000].iter().all(|&b| b == 0xA5));

        // the camera's own dump is VA ordered: 0x40000.. then the first 256 KB of the chip
        let mut dump = [&img[NOR_VA..], &img[..NOR_VA]].concat();
        assert_eq!(compare(&img, &dump, &mut String::new()), Ok(0));
        dump[WB_VA - NOR_VA] ^= 1;
        assert_eq!(compare(&img, &dump, &mut String::new()), Ok(0));
        dump[ADJ_VA - NOR_VA] ^= 1;
        dump[0] ^= 1;
        assert_eq!(compare(&img, &dump, &mut String::new()), Ok(2));
    }

    #[test]
    fn falls_back_to_copy_2_and_refuses_bad_dumps() {
        let (f, cam) = (firm(), camfile());
        // copy 1 has unreadable sectors
        let mut raw = nand_dump(&cam, [0, 0, 0, 0, 3, 0, 0, 0]);
        raw.truncate(NAND_LEN);
        raw[0x400 * SEC + 0x1000..0x400 * SEC + 0x1200].fill(0xFF);
        let raw = seal(raw, [0, 0, 0, 0, 3, 0, 0, 0]);
        let img = nor_image(&f, &NandDump::parse(&raw).unwrap(), &mut String::new()).unwrap();
        assert_eq!(img[0x10_0004..0x10_0004 + cam.len()], cam[..]);

        let both = nand_dump(&cam, [0, 0, 0, 0, 1, 1, 0, 0]);
        assert!(nor_image(&f, &NandDump::parse(&both).unwrap(), &mut String::new()).is_err());
        let blank = seal(vec![0xFF; NAND_LEN], [0; 8]);
        assert!(nor_image(&f, &NandDump::parse(&blank).unwrap(), &mut String::new()).is_err());

        let mut flipped = nand_dump(&cam, [0; 8]);
        flipped[0x400 * SEC + 100] ^= 1;
        assert!(NandDump::parse(&flipped).is_err());
        assert!(NandDump::parse(&flipped[..NAND_LEN]).is_err());
        let mut bad_firm = f;
        bad_firm[0x5000] ^= 1;
        let raw = nand_dump(&cam, [0; 8]);
        assert!(nor_image(&bad_firm, &NandDump::parse(&raw).unwrap(), &mut String::new()).is_err());
    }
}
