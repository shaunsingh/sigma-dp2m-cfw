//! stock-updater DP{1,2,3}MVxxx.bin package builder (bridge M6M -> M5 -> final M6M)

use dp2m_emu::image::CameraModel;

use crate::config::Config;
use crate::m5::S2_LEN;
use crate::m6m::C78_LEN;

const VERSION_FIELDS: [usize; 3] = [0x10, 0x30, 0x40];
const DATE: usize = 0x50;

pub fn file_name(model: CameraModel, cfg: &Config) -> Result<String, String> {
    let (major, minor) = cfg.version_pair_for(model)?;
    Ok(format!("{}{major}{minor:02}.bin", model.pkg_prefix()))
}

pub fn build(stock: &[u8], bridge: &[u8], firm: &[u8], c78: &[u8], cfg: &Config) -> Result<Vec<u8>, String> {
    let model = CameraModel::from_pkg_bytes(stock)
        .ok_or_else(|| "stock package is not a Merrill (DP1M/DP2M/DP3M) updater image".to_owned())?;
    let s3_off = model.s3_off();
    if stock.len() != s3_off + C78_LEN {
        return Err(format!("stock {} package size {} != expected {}", model.name(), stock.len(), s3_off + C78_LEN));
    }
    if u32::from_le_bytes(stock[0x64..0x68].try_into().expect("4-byte offset")) as usize != s3_off || stock[0x70] & 0x31 != 0x31 {
        return Err(format!("unexpected {} package layout (segment offset / stage flags)", model.name()));
    }
    if bridge.len() != model.s1_len() || firm.len() != S2_LEN || c78.len() != C78_LEN {
        return Err("image sizes do not match the package segments".into());
    }
    if &stock[..8] != b"SIGMA.CO" || &bridge[..8] != b"FUJITSU!" || &c78[..8] != b"FUJITSU!" {
        return Err("package segment header magic mismatch".into());
    }
    let (stored, computed) = (crate::m5::stored_checksum(firm), crate::m5::m5_checksum(firm));
    if stored != computed {
        return Err(format!("refusing to pack M5 checksum mismatch ({stored:#010x} != {computed:#010x})"));
    }
    let mut pkg = Vec::with_capacity(stock.len());
    pkg.extend_from_slice(&stock[..0x80]);
    pkg.extend_from_slice(bridge);
    pkg.extend_from_slice(firm);
    pkg.extend_from_slice(c78);

    let (major, minor) = cfg.version_pair_for(model)?;
    let ver = format!("{major}.{minor:02}");
    for off in VERSION_FIELDS {
        pkg[off..off + 16].fill(0);
        pkg[off..off + ver.len()].copy_from_slice(ver.as_bytes());
    }
    let epoch = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.parse().ok());
    let date = build_date(epoch, || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1_767_225_600, |d| d.as_secs() as i64)
    })?;
    pkg[DATE..DATE + 8].copy_from_slice(date.as_bytes());
    Ok(pkg)
}

/// `YYYYMMDD` from `SOURCE_DATE_EPOCH` (>= 2000-01-01; ignores Nix 1980 sentinel) or clock
fn build_date(epoch: Option<i64>, now: impl FnOnce() -> i64) -> Result<String, String> {
    let secs = epoch.filter(|&s| s >= 946_684_800).unwrap_or_else(now);
    // days since 1970-01-01 -> civil date (Hinnant)
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    if !(0..=9999).contains(&y) {
        return Err(format!("build date from epoch {secs} cannot fit the 8-byte package field"));
    }
    Ok(format!("{y:04}{m:02}{d:02}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn epoch_dates() {
        let now = || 1_767_225_600;
        assert_eq!(super::build_date(Some(1_369_353_600), now).unwrap(), "20130524");
        assert_eq!(super::build_date(Some(315_532_800), now).unwrap(), "20260101");
        assert!(super::build_date(Some(i64::MAX), now).is_err());
    }

    #[test]
    fn build_rejects_bad_m5_checksum_and_magic() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let stock = std::fs::read(root.join("data/DP2MV105.bin")).expect("stock DP2MV105.bin");
        let model = dp2m_emu::image::CameraModel::from_pkg_bytes(&stock).expect("DP2M");
        let bridge = &stock[0x80..model.s2_off()];
        let firm = stock[model.s2_off()..model.s2_off() + crate::m5::S2_LEN].to_vec();
        let c78 = stock[model.s3_off()..model.s3_off() + crate::m6m::C78_LEN].to_vec();
        let cfg = crate::config::Config::default();
        assert!(super::build(&stock, bridge, &firm, &c78, &cfg).is_ok());
        let mut bad_firm = firm.clone();
        bad_firm[0x1000] ^= 1;
        assert!(super::build(&stock, bridge, &bad_firm, &c78, &cfg).is_err());
        let mut bad_c78 = c78;
        bad_c78[0] ^= 0xFF;
        assert!(super::build(&stock, bridge, &firm, &bad_c78, &cfg).is_err());
        assert!(super::build(&stock, &bridge[..bridge.len() - 1], &firm, &stock[model.s3_off()..], &cfg).is_err());
    }
}
