//! dp2m.fnl config loader & validator

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mlua::{Lua, LuaSerdeExt, Table, Value};
use serde::Deserialize;

use dp2m_emu::image::CameraModel;

use crate::catalog::{self, FilmKind, Paper};

const FENNEL: &str = include_str!("../lua/fennel.lua");

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub firmware: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub pack: Option<PathBuf>,
    pub verify: bool,
    /// `major.minor` shown by stock updater & "Current version" (`>= model stock version`, `<= 9.99`)
    pub version: String,
    pub films: BTreeMap<String, FilmCfg>,
    pub m5: M5Cfg,
    pub m6m: M6mCfg,
    pub sd: SdCfg,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum FilmCfg {
    Enabled(bool),
    Spec {
        #[serde(default = "yes")]
        enabled: bool,
        paper: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct M5Cfg {
    pub grain_scale: f64,
    pub halo_scale: f64,
    pub grain_levels: [u8; 3],
    pub halo_levels: [u8; 3],
    pub neg_mask: NegMaskCfg,
    pub sd_lut_defaults: SdLutCfg,
    /// B&W silver black point: `:display` maps paper Dmax to code 0, `:print` keeps the paper floor
    pub bw_black_point: BwBlackPoint,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct NegMaskCfg {
    pub base: [u8; 3],
    pub dmax: [u8; 3],
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct SdLutCfg {
    pub grain: u8,
    pub grain_profile: GrainProfile,
    pub halo: u8,
    pub halo_tint: HaloTint,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GrainProfile {
    Negative,
    Slide,
    Bw,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HaloTint {
    Crimson,
    Neutral,
    Amber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BwBlackPoint {
    #[default]
    Display,
    Print,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
#[expect(clippy::struct_excessive_bools, reason = "independent build feature toggle flags")]
pub struct M6mCfg {
    pub iso50: bool,
    pub bkt5: bool,
    pub doom: bool,
    /// enable Canon EOS live tethering over USB (set false to reclaim ~20 KB flash)
    pub eos_tether: bool,
    pub peaking_threshold: u32,
    pub zebra_threshold: u8,
    /// APEX Tv Q16 for Auto(stock), 1/15 .. 1/500
    pub min_shutter_q16: [u32; 7],
    pub grids: BTreeMap<String, bool>,
    /// opt-in CLI-only (--boot-trace): never active in default builds
    #[serde(skip)]
    pub boot_trace: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct SdCfg {
    pub mount: Option<PathBuf>,
    /// copy `DP2MVxxx.bin` (stock updater path)
    pub package: bool,
    /// copy loose `Firm.bin` / `C78FRM.bin` (debug updater path, no version check)
    pub firm: bool,
    pub c78: bool,
}

fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            firmware: None,
            out_dir: None,
            pack: None,
            verify: true,
            version: "2.00".into(),
            films: BTreeMap::new(),
            m5: M5Cfg::default(),
            m6m: M6mCfg::default(),
            sd: SdCfg::default(),
        }
    }
}

impl Default for M5Cfg {
    fn default() -> Self {
        Self {
            grain_scale: 1.0,
            halo_scale: 1.0,
            grain_levels: [18, 32, 52],
            halo_levels: [44, 96, 180],
            neg_mask: NegMaskCfg::default(),
            sd_lut_defaults: SdLutCfg::default(),
            bw_black_point: BwBlackPoint::Display,
        }
    }
}

impl Default for NegMaskCfg {
    fn default() -> Self {
        // balanced 8-bit scan C-41 orange mask: preserves ~100 blue levels for clean inversion
        Self { base: [244, 168, 108], dmax: [16, 12, 8] }
    }
}

impl Default for SdLutCfg {
    fn default() -> Self {
        Self { grain: 24, grain_profile: GrainProfile::Negative, halo: 64, halo_tint: HaloTint::Crimson }
    }
}

impl Default for M6mCfg {
    fn default() -> Self {
        Self {
            iso50: true,
            bkt5: true,
            doom: true,
            eos_tether: true,
            peaking_threshold: 44,
            zebra_threshold: 242,
            min_shutter_q16: [0x0005_AAAA, 0x0004_0000, 0x0005_0000, 0x0006_0000, 0x0007_0000, 0x0008_0000, 0x0009_0000],
            grids: BTreeMap::new(),
            boot_trace: false,
        }
    }
}

impl Default for SdCfg {
    fn default() -> Self {
        Self { mount: None, package: true, firm: false, c78: false }
    }
}

impl SdLutCfg {
    /// D2ML header order: grain_amp, grain_profile, halo_gain, halo_tint
    pub fn meta(&self) -> [u8; 4] {
        [self.grain.min(64), self.grain_profile as u8, self.halo, self.halo_tint as u8]
    }
}

impl Config {
    /// omitted films stay enabled
    pub fn film_enabled(&self, slug: &str) -> bool {
        match self.films.get(slug) {
            Some(FilmCfg::Enabled(b)) => *b,
            Some(FilmCfg::Spec { enabled, .. }) => *enabled,
            None => true,
        }
    }

    /// 0-based auto paper (`None` keeps pack default)
    pub fn film_paper(&self, slug: &str) -> Option<u8> {
        match self.films.get(slug) {
            Some(FilmCfg::Spec { paper: Some(p), .. }) => {
                let (_, f) = catalog::film(slug)?;
                catalog::paper_index(f.kind.papers()?, p)
            }
            _ => None,
        }
    }

    pub fn grid_enabled(&self, slug: &str) -> bool {
        self.m6m.grids.get(slug).copied().unwrap_or(true)
    }

    /// `(major, minor)` as parsed by stock updater (`strtoul` on both halves)
    pub fn version_pair(&self) -> Result<(u8, u8), String> {
        self.version_pair_min((1, 2))
    }

    pub fn version_pair_for(&self, model: CameraModel) -> Result<(u8, u8), String> {
        self.version_pair_min(model.stock_version())
    }

    fn version_pair_min(&self, min: (u8, u8)) -> Result<(u8, u8), String> {
        let bad = || format!("version '{}' must be 'major.minor' in {}.{:02}..=9.99 (e.g. \"2.00\")", self.version, min.0, min.1);
        let (a, b) = self.version.split_once('.').ok_or_else(bad)?;
        let v = (a.parse::<u8>().map_err(|_| bad())?, b.parse::<u8>().map_err(|_| bad())?);
        if v < min || v.0 > 9 || b.len() != 2 {
            return Err(bad());
        }
        Ok(v)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let lua = Lua::new();
        let err = |e: mlua::Error| format!("{}: {e}", path.display());
        let fennel: Table = lua.load(FENNEL).set_name("@fennel.lua").eval().map_err(err)?;
        let loaded: Table = lua.globals().get::<Table>("package").and_then(|p| p.get("loaded")).map_err(err)?;
        loaded.set("fennel", &fennel).map_err(err)?;
        lua.globals().set("dp2m", catalog_table(&lua).map_err(err)?).map_err(err)?;

        let dofile: mlua::Function = fennel.get("dofile").map_err(err)?;
        let value: Value = dofile.call(path.to_string_lossy().as_ref()).map_err(err)?;
        let cfg: Self = lua.from_value(value).map_err(err)?;
        cfg.validate().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), String> {
        self.version_pair()?;
        for (slug, f) in &self.films {
            let (_, film) = catalog::film(slug).ok_or_else(|| format!("unknown film :{slug}"))?;
            if let FilmCfg::Spec { paper: Some(p), .. } = f {
                let papers = film.kind.papers().ok_or_else(|| format!(":{slug} takes no :paper"))?;
                catalog::paper_index(papers, p).ok_or_else(|| format!(":{slug} has no paper :{p}"))?;
            }
        }
        for slug in self.m6m.grids.keys() {
            if !catalog::GRIDS.iter().any(|g| g.slug == slug) {
                return Err(format!("unknown grid :{slug}"));
            }
        }
        if !(0.0..=4.0).contains(&self.m5.grain_scale) || !(0.0..=4.0).contains(&self.m5.halo_scale) {
            return Err("m5 grain/halo scales must be within 0..4".into());
        }
        if self.m5.sd_lut_defaults.grain > 64 {
            return Err(format!("m5 sd-lut-defaults.grain must be in 0..=64 (got {})", self.m5.sd_lut_defaults.grain));
        }
        if !(142..=255).contains(&self.m6m.zebra_threshold) {
            return Err(format!("m6m zebra-threshold must be in 142..=255 (got {})", self.m6m.zebra_threshold));
        }
        if !(1..=255).contains(&self.m6m.peaking_threshold) {
            return Err(format!("m6m peaking-threshold must be in 1..=255 (got {})", self.m6m.peaking_threshold));
        }
        if self.m5.grain_levels.iter().any(|&v| !(1..=64).contains(&v)) {
            return Err("m5 grain-levels must each be within 1..=64".into());
        }
        if self.m5.halo_levels.contains(&0) {
            return Err("m5 halo-levels must each be within 1..=255".into());
        }
        for c in 0..3 {
            if self.m5.neg_mask.base[c] <= self.m5.neg_mask.dmax[c]
                || self.m5.neg_mask.base[c] - self.m5.neg_mask.dmax[c] < 16
            {
                return Err("m5 neg-mask base must exceed dmax by at least 16 per channel".into());
            }
        }
        Ok(())
    }
}

/// `dp2m` global catalog for computed configs (`(icollect [_ f (ipairs dp2m.films)] ...)`)
fn catalog_table(lua: &Lua) -> mlua::Result<Table> {
    let papers = |list: &[Paper]| -> mlua::Result<Table> {
        let rows: Vec<Table> = list
            .iter()
            .map(|p| lua.create_table_from([("slug", p.slug), ("label", p.label)]))
            .collect::<mlua::Result<_>>()?;
        lua.create_sequence_from(rows)
    };
    let film_rows: Vec<Table> = catalog::FILMS
        .iter()
        .map(|f| lua.create_table_from([("slug", f.slug), ("label", f.label), ("kind", f.kind.key())]))
        .collect::<mlua::Result<_>>()?;
    let films = lua.create_sequence_from(film_rows)?;
    let grid_rows: Vec<Table> = catalog::GRIDS
        .iter()
        .map(|g| lua.create_table_from([("slug", g.slug), ("label", g.label)]))
        .collect::<mlua::Result<_>>()?;
    let grids = lua.create_sequence_from(grid_rows)?;
    let paper_sets = lua.create_table()?;
    for kind in [FilmKind::Negative, FilmKind::BwSilver, FilmKind::SdLut, FilmKind::Duotone] {
        paper_sets.set(kind.key(), papers(kind.papers().expect("paper set for kind"))?)?;
    }
    let t = lua.create_table()?;
    t.set("films", films)?;
    t.set("papers", paper_sets)?;
    t.set("grids", grids)?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_str(src: &str) -> Result<Config, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("dp2m-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{}.fnl", SEQ.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&p, src).unwrap();
        let r = Config::load(&p);
        let _ = std::fs::remove_file(&p);
        r
    }

    #[test]
    fn example_template_loads() {
        let cfg = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dp2m.example.fnl")).unwrap();
        assert!(cfg.verify && cfg.m6m.iso50 && cfg.m6m.bkt5);
        assert_eq!(cfg.version_pair().unwrap(), (2, 0));
        for film in catalog::FILMS {
            assert!(cfg.film_enabled(film.slug), "default film :{} is hidden", film.slug);
        }
        assert_eq!(cfg.film_paper("portra-400"), catalog::paper_index(catalog::COLOR_PAPERS, "portra-endura"));
        assert_eq!(cfg.m5.sd_lut_defaults.meta(), [24, 0, 64, 0]);
        assert_eq!(cfg.m5.bw_black_point, BwBlackPoint::Display);
    }

    #[test]
    fn bw_black_point_defaults_to_display_and_parses_print() {
        assert_eq!(Config::default().m5.bw_black_point, BwBlackPoint::Display);
        assert_eq!(load_str("{:m5 {:grain-scale 1.0}}").unwrap().m5.bw_black_point, BwBlackPoint::Display);
        assert_eq!(load_str("{:m5 {:bw-black-point :display}}").unwrap().m5.bw_black_point, BwBlackPoint::Display);
        assert_eq!(load_str("{:m5 {:bw-black-point :print}}").unwrap().m5.bw_black_point, BwBlackPoint::Print);
        assert!(load_str("{:m5 {:bw-black-point :paper}}").is_err());
        assert!(load_str("{:m5 {:bw-black-point true}}").is_err());
    }

    #[test]
    fn omitted_films_are_enabled_and_explicit_overrides_are_preserved() {
        for cfg in [Config::default(), load_str("{}").unwrap()] {
            for film in catalog::FILMS {
                assert!(cfg.film_enabled(film.slug));
                assert_eq!(cfg.film_paper(film.slug), None);
            }
        }

        let cfg = load_str(
            "{:films {:mono-red-25 false
                      :portra-160 {:enabled false :paper :portra-endura}
                      :kodak-trix-400 {:paper :selenium-tone}}}",
        )
        .unwrap();
        let hidden: Vec<_> = catalog::FILMS
            .iter()
            .filter(|f| !cfg.film_enabled(f.slug))
            .map(|f| f.slug)
            .collect();
        assert_eq!(hidden, ["mono-red-25", "portra-160"]);
        assert_eq!(cfg.film_paper("portra-160"), Some(3));
        assert_eq!(cfg.film_paper("kodak-trix-400"), Some(1));
    }

    #[test]
    fn programmatic_config_uses_catalog() {
        let cfg = load_str(
            "{:films (collect [_ f (ipairs dp2m.films)] (values f.slug (not= f.kind :mono)))
                :m5 {:grain-scale (/ 1 2)}}",
        )
        .unwrap();
        assert!(!cfg.film_enabled("mono-red-25") && cfg.film_enabled("velvia-100"));
        assert!((cfg.m5.grain_scale - 0.5).abs() < 1e-12);
    }

    #[test]
    fn rejects_typos_and_bad_papers() {
        assert!(load_str("{:verfy true}").is_err());
        assert!(load_str("{:films {:velvia-100 {:paper :kodak-2383}}}").is_err());
        assert!(load_str("{:films {:kodak-trix-400 {:paper :kodak-2383}}}").is_err());
        assert!(load_str("{:films {:kodak-trix-400 {:paper :selenium-tone}}}").is_ok());
        assert!(load_str("{:version \"1.01\"}").is_err());
        assert!(load_str("{:version \"10.00\"}").is_err());
        let v104 = load_str("{:version \"1.04\"}").unwrap();
        assert!(v104.version_pair_for(CameraModel::Dp1m).is_ok());
        assert!(v104.version_pair_for(CameraModel::Dp2m).is_err());
        assert!(v104.version_pair_for(CameraModel::Dp3m).is_ok());
        assert!(load_str("{:m6m {:zebra-threshold 141}}").is_err());
        assert!(load_str("{:m6m {:zebra-threshold 256}}").is_err());
        assert!(load_str("{:m6m {:zebra-threshold 142}}").is_ok());
        assert!(load_str("{:m6m {:zebra-threshold 255}}").is_ok());
        assert!(load_str("{:m6m {:peaking-threshold 0}}").is_err());
        assert!(load_str("{:m6m {:peaking-threshold 256}}").is_err());
        assert!(load_str("{:m6m {:peaking-threshold 1}}").is_ok());
        assert!(load_str("{:m6m {:peaking-threshold 255}}").is_ok());
        assert!(load_str("{:m5 {:sd-lut-defaults {:grain 65}}}").is_err());
        assert!(load_str("{:m5 {:sd-lut-defaults {:grain 64}}}").is_ok());
        assert!(load_str("{:m5 {:grain-levels [0 32 52]}}").is_err());
        assert!(load_str("{:m5 {:grain-levels [18 32 65]}}").is_err());
        assert!(load_str("{:m5 {:halo-levels [0 96 180]}}").is_err());
        assert!(load_str("{:m5 {:neg-mask {:base [100 100 100] :dmax [90 90 90]}}}").is_err());
        let ok = load_str("{:m5 {:grain-levels [16 32 48] :halo-levels [40 90 170] :neg-mask {:base [240 144 72] :dmax [24 18 12]}}}").unwrap();
        assert_eq!(ok.m5.grain_levels, [16, 32, 48]);
        assert_eq!(ok.m5.halo_levels, [40, 90, 170]);
        assert_eq!(ok.m5.neg_mask.base, [240, 144, 72]);
        assert_eq!(ok.m5.neg_mask.dmax, [24, 18, 12]);
    }
}
