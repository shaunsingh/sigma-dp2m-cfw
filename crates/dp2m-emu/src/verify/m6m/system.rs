use std::fs;

use super::super::{Build, Report};

pub(super) fn check_updater_and_package(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let ver = b.pkg.version();
    let mut parts = ver.split('.');
    let maj: u8 = parts
        .next()
        .unwrap_or("0")
        .parse()
        .map_err(|_| "bad major ver")?;
    let mi: u8 = parts
        .next()
        .unwrap_or("0")
        .parse()
        .map_err(|_| "bad minor ver")?;
    r.eq(
        b.img.rd(s.version_imm, 4),
        &[0x22, maj, 0x23, mi][..],
        format!("'Current version' immediates = {maj}.{mi:02}"),
    );
    for va in s.updater_banners {
        let old = b.stock.cstr(va, 64);
        let new = b.img.cstr(va, 64);
        let slot = (old.len() + 4) & !3;
        let mut padded = new.as_bytes().to_vec();
        padded.resize(slot, 0);
        let ok = old.contains("Debug Write")
            && !new.is_empty()
            && new != old
            && b.img.rd(va, slot) == padded.as_slice()
            && b.img.rd(va + slot as u32, 4) == b.stock.rd(va + slot as u32, 4);
        r.check(ok, format!("updater banner {va:#x}: {old:?} -> {new:?}"));
    }

    let spkg = b.stock.pkg.as_ref().ok_or_else(|| {
        format!(
            "stock firmware must be a {} package",
            b.pkg.model.pkg_prefix()
        )
    })?;
    r.eq(
        b.pkg_name.as_str(),
        &format!("{}{maj}{mi:02}.bin", b.pkg.model.pkg_prefix()),
        "package file name matches the version",
    );
    let vs = b.pkg.versions();
    let ver_ok = vs[0] == vs[1] && vs[1] == vs[2] && ver.len() == 4 && ver.as_bytes()[1] == b'.';
    r.check(ver_ok, format!("header versions {vs:?}"));
    let date = b.pkg.date();
    r.check(
        date.len() == 8 && date.starts_with("20") && date.bytes().all(|c| c.is_ascii_digit()),
        format!("header date {date}"),
    );
    r.eq(
        (b.pkg.raw.len(), b.pkg.flags(), b.pkg.c78_off()),
        (spkg.raw.len(), spkg.flags(), spkg.c78_off()),
        "size, stage flags, M6M segment offset = stock",
    );
    let diff_hdr: Vec<usize> = (0..0x80)
        .filter(|&i| {
            !(0x10..0x20).contains(&i) && !(0x30..0x58).contains(&i) && b.pkg.raw[i] != spkg.raw[i]
        })
        .collect();
    r.eq(
        diff_hdr,
        vec![],
        "header bytes outside version/date = stock",
    );
    r.check(
        b.pkg.segment("bridge") == spkg.segment("bridge"),
        "bridge M6M segment is stock",
    );
    let firm = fs::read(b.dir.join("Firm.bin")).map_err(|e| format!("read Firm.bin: {e}"))?;
    r.check(
        b.pkg.segment("m5") == firm.as_slice(),
        "M5 segment = Firm.bin",
    );
    r.check(
        b.pkg.segment("m6m") == b.img.c78.as_slice(),
        format!("M6M segment = {}", b.pkg.model.m6m_filename()),
    );
    Ok(())
}
