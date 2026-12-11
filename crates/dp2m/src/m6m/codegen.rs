//! M6M C codegen for strings, menus, films, & LV looks

use std::fmt::Write;

use dp2m_emu::stock::{
    MENU_AE_ETTR, MENU_AEL_CUSTOM, MENU_AEL_HOLD, MENU_AEL_TAP, MENU_AF_PRIORITY, MENU_AUTO_HORIZON,
    MENU_CENTER_MARK, MENU_CHROMA_NR, MENU_CM_EFFECT, MENU_DIFFUSION, MENU_DISP_POWER, MENU_DR_KNEE, MENU_DR_LIMIT,
    MENU_DR_SHAPE, MENU_ENGINE, MENU_EXIF_META,
    MENU_FBRK, MENU_FBRK_ARM, MENU_FBRK_COUNT, MENU_FBRK_DIR, MENU_FBRK_STEP, MENU_FILL,
    MENU_FILM_PAGE, MENU_FOCUSING, MENU_FOCUS_RING, MENU_GRAIN, MENU_HALATION, MENU_IQ_PIPE,
    MENU_LCD_WAKE, MENU_LONG_EXP_NR, MENU_LUMA_NR, MENU_LV_OVERLAYS, MENU_LV_SETTINGS, MENU_MF_DOF,
    MENU_MF_ENLARGE, MENU_MINSHUTTER, MENU_NIGHT_LV, MENU_OUTER_FRAME, MENU_PAPER, MENU_PAPER_CLS0,
    MENU_ASPECT, MENU_EXPOSURE_HUD, MENU_LEVEL, MENU_PEAKCOL, MENU_PEAKSENS, MENU_PEAK_LVL, MENU_PEAK_MODE, MENU_PEAK_ON, MENU_POCKET_LOCK, MENU_QS_CAPTION, MENU_QS_COPY, MENU_QUARTZ_DATE,
    MENU_SAVED_CROP, MENU_SHARP_MODE, MENU_SNAP_FOCUS, MENU_TONE_CURVE, MENU_USB_MODE,
    MENU_VIGNETTE, MENU_X3F_COMPAT, MENU_ZEBRALVL, MENU_ZEBRA_COL,
};

use crate::catalog::{
    self, FilmKind, Paper, FILMS, FILM_MODE0, GRIDS, GRID_MODE0, PACKED_BW0, PACKED_BW_FLAT0,
    PACKED_DUOTONE0, PACKED_DUOTONE_END, PACKED_FP0, PACKED_MAX, PACKED_NEG0, PACKED_NEG_FLAT0, PACKED_TRUE_MONO,
};
use crate::config::{BwBlackPoint, Config};
use crate::fp::fp_profiles;
use crate::pack::{
    build_flat_neg_cmcm, build_flat_neg_lut_srgb, bw_paper_tint, norm_lv_cmcm, pack_lv_18_knots, pack_lv_mcas_q7,
    resolve_bw_luts, FilmPack,
};

use super::model::ModelSpec;
use super::{read_u32s, S3};

const SID0: u32 = 672;
// stock (localized) strings
const SID_OFF: u32 = 0x05;
const SID_ON: u32 = 0x06;
const SID_ISO50: u32 = 53;
const SID_AUTO: u32 = 85;
const SID_USB_MODE: u32 = 319;
const SID_AF_LIMIT: u32 = 354;
const SID_LCD_BRIGHTNESS: u32 = 409;
const SID_LCD_OFF: u32 = 411;
const SID_AUTO_POWER_OFF: u32 = 419;
const SID_DATE_TIME: u32 = 361;
const SID_GRID: u32 = 399;
const SID_SOUND_SETTINGS: u32 = 428;
const SID_VIDEO_MODE: u32 = 443;
const SID_IMAGER_TEMP: u32 = 463;
const SID_SHUTTER_MODE: u32 = 465;
const SID_SCREENSHOT_AEL: u32 = 507;
const SID_SHUTTER_COUNT: u32 = 508;

// row ids of added slot items: unused ids above custom menus (0x120..0x140) and below ISO50_ROW_ID (0x157)
const QS_ROW0: u32 = 0x141;

// Lens & Shutter custom menu IDs and semantic aliases for pruned IQ menus
const MENU_LENS_DIST: u32 = 0x13E;
const MENU_SHUTTER_TYPE: u32 = 0x13F;
const MENU_LENS_SHUTTER: u32 = 0x140;
const MENU_DR_MODE: u32 = MENU_TONE_CURVE;
const MENU_HL_PROTECT: u32 = MENU_AE_ETTR;

// label icons rendered on camera from string index (class + index): 110x70 QS value, 54x42 QS strip,
// 76x26 OSD, 51x31 MODE screen, 35x20 LV widget, 42x34 QS item
const ICON_LABEL_L: u32 = 0x400;
const ICON_LABEL_S: u32 = 0x800;
const ICON_LABEL_OSD: u32 = 0xC00;
const ICON_LABEL_MODE: u32 = 0x1000;
const ICON_LABEL_WIDGET: u32 = 0x1400;
const ICON_LABEL_QS: u32 = 0x1800;

// stock ISO 50 row metadata: unused row id 0x157 (outside 0xA004B650's 0x159..0x16B loop) + stock ISO 50 icons
const ISO50_ROW_ID: u32 = 0x0157;
const ISO50_ICON_W1: u32 = 0x0100_012B; // enabled | 110x70 QS "ISO 50"
const ISO50_ICON_W2: u32 = 0x0070_0175; // 89x24 OSD "ISO 50" << 16 | 54x42 strip/menu "ISO 50"
const DP2M_DEFAULT_MIN_SHUTTER_Q16: u32 = 0x0005_AAAA;

#[derive(Clone, Copy)]
enum Fp {
    Null,
    Addr(u32),
    Sym(&'static str),
}

#[derive(Clone, Copy)]
struct Row {
    w: [u32; 5],
    get: Fp,
    set: Fp,
    extra: Fp,
}

impl Row {
    fn stock(w: [u32; 8]) -> Self {
        let fp = |v| if v == 0 { Fp::Null } else { Fp::Addr(v) };
        Self { w: [w[0], w[1], w[2], w[3], w[4]], get: fp(w[5]), set: fp(w[6]), extra: fp(w[7]) }
    }

    fn page(submenu: u32, sid: u32) -> Self {
        Self { w: [submenu, 0x0100_0000, 0, sid << 16, 0], get: Fp::Null, set: Fp::Null, extra: Fp::Null }
    }
}

struct Strings(Vec<String>);

impl Strings {
    fn add(&mut self, s: &str) -> u32 {
        self.0.push(s.to_owned());
        SID0 + self.0.len() as u32 - 1
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(i) = self.0.iter().position(|x| x == s) {
            return SID0 + i as u32;
        }
        self.add(s)
    }
}

pub struct Generated {
    pub header: String,
    pub source: String,
    pub stats: String,
}

fn stock_rows(s3: &S3, va: u32, min: usize) -> Result<Vec<[u32; 8]>, String> {
    let mut rows = Vec::new();
    let max = (s3.len() - super::s3_off(va)) / 32;
    for i in 0..max as u32 {
        let row = read_u32s::<8>(s3, va + i * 32);
        if row == [0; 8] {
            return if rows.len() >= min { Ok(rows) } else {
                Err(format!("stock menu @ {va:#010x} has fewer than {min} rows"))
            };
        }
        rows.push(row);
    }
    Err(format!("stock menu @ {va:#010x} lacks a zero terminator"))
}

fn write_csv<T: std::fmt::Display>(out: &mut String, xs: &[T]) {
    for (i, x) in xs.iter().enumerate() {
        if i != 0 {
            out.push(',');
        }
        let _ = write!(out, "{x}");
    }
}

pub fn generate(s3: &S3, spec: &ModelSpec, pack: &FilmPack, cfg: &Config) -> Result<Generated, String> {
    const DUO_KNOT_YS: [usize; 17] = [0, 16, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 255];
    const STD_KNOT_XS: [usize; 18] = [0, 16, 32, 48, 64, 80, 96, 112, 128, 192, 256, 320, 384, 512, 640, 768, 896, 1023];
    let mut st = Strings(Vec::new());
    let mut menus: Vec<(u32, &'static str, Vec<Row>)> = Vec::new();
    let mut hooks = String::new();
    let sm = &spec.menus;

    // film labels first: string index == label icon index
    let film_sid: Vec<u32> = FILMS.iter().map(|f| st.add(f.label)).collect();

    let color = stock_rows(s3, sm.color, 7)?;
    let (vivid, bw) = (color[1], color[6]);
    let mut color_rows: Vec<Row> = color.iter().copied().map(Row::stock).collect();
    for (i, f) in FILMS.iter().enumerate().filter(|(_, f)| cfg.film_enabled(f.slug)) {
        let t = if f.kind.is_mono() { bw } else { vivid };
        let si = film_sid[i] - SID0;
        color_rows.push(Row::stock([
            t[0],
            0x0100_0000 | (ICON_LABEL_L + si),
            ((ICON_LABEL_OSD + si) << 16) | (ICON_LABEL_S + si),
            film_sid[i] << 16,
            FILM_MODE0 as u32 + i as u32,
            t[5],
            t[6],
            0,
        ]));
    }
    menus.push((0x09, ".lv2.menu.color", color_rows));

    let grid = stock_rows(s3, sm.grid, 2)?;
    let gt = grid[1];
    let value_row = |sid: u32, value: u32, get: Fp, set: Fp| Row { w: [gt[0], gt[1], 0, sid << 16, value], get, set, extra: Fp::Null };
    let mut grid_rows: Vec<Row> = grid.iter().copied().map(Row::stock).collect();
    for (i, g) in GRIDS.iter().enumerate() {
        let sid = st.add(g.label);
        if cfg.grid_enabled(g.slug) {
            grid_rows.push(value_row(sid, GRID_MODE0 as u32 + i as u32, Fp::Addr(gt[5]), Fp::Addr(gt[6])));
        }
    }
    menus.push((spec.menu_grid, ".menu.grid", grid_rows));

    if cfg.m6m.iso50 {
        let iso_1ev = stock_rows(s3, sm.iso_1ev, 2)?;
        let iso_3ev = stock_rows(s3, sm.iso_3ev, 1)?;
        let mut iso50 = iso_1ev[1];
        iso50[0] = ISO50_ROW_ID;
        iso50[1] = ISO50_ICON_W1;
        iso50[2] = ISO50_ICON_W2;
        iso50[3] = SID_ISO50 << 16;
        iso50[4] = 1;
        for (name, sec, stock, va, pool) in [
            ("iso_1ev", ".menu.iso_1ev", &iso_1ev, sm.iso_1ev, sm.iso_pool),
            ("iso_3ev", ".menu.iso_3ev", &iso_3ev, sm.iso_3ev, sm.iso_pool + 4),
        ] {
            let mut rows: Vec<Row> = stock.iter().copied().map(Row::stock).collect();
            rows.insert(1, Row::stock(iso50));
            menus.push((0, sec, rows));
            let _ = writeln!(hooks, "HOOK_WORD({pool:#X}, m_{name}, {va:#X});");
        }

        let min_1ev = stock_rows(s3, sm.iso_min_1ev, 1)?;
        let min_3ev = stock_rows(s3, sm.iso_min_3ev, 1)?;
        let mut min50 = min_1ev[0];
        min50[0] = ISO50_ROW_ID;
        min50[1] = ISO50_ICON_W1;
        min50[2] = ISO50_ICON_W2;
        min50[3] = SID_ISO50 << 16;
        min50[4] = 1;
        for (name, sec, stock, va, pool) in [
            ("iso_min_1ev", ".qsmenu.iso_min_1ev", &min_1ev, sm.iso_min_1ev, sm.iso_min_pool),
            ("iso_min_3ev", ".qsmenu.iso_min_3ev", &min_3ev, sm.iso_min_3ev, sm.iso_min_pool + 4),
        ] {
            let mut rows: Vec<Row> = stock.iter().copied().map(Row::stock).collect();
            rows.insert(0, Row::stock(min50));
            menus.push((0, sec, rows));
            let _ = writeln!(hooks, "HOOK_WORD({pool:#X}, m_{name}, {va:#X});");
        }
    }

    // paper menus by class: none / color / bw / lut / duotone; titles are contiguous so UI picks title0 + class
    let paper_title = st.add("Print Paper");
    for t in ["Print Paper", "Darkroom Paper", "LUT Slot", "DuoTone Palette"] {
        st.add(t);
    }
    // paper auto labels: fallback at paper_auto, then contiguous 8 color + 8 bw + 8 lut + 8 duotone ("Auto: <Paper>")
    let paper_auto = st.add("Paper Auto");
    for papers in [catalog::COLOR_PAPERS, catalog::BW_PAPERS, catalog::LUT_SLOTS, catalog::DUOTONE_PALETTES] {
        for p in papers {
            st.add(&format!("Auto: {}", p.label));
        }
    }
    let paper_sets: [(Option<&[Paper]>, &str); 5] = [
        (None, "none"),
        (Some(catalog::COLOR_PAPERS), "color_paper"),
        (Some(catalog::BW_PAPERS), "bw_paper"),
        (Some(catalog::LUT_SLOTS), "lut_slot"),
        (Some(catalog::DUOTONE_PALETTES), "duotone_pal"),
    ];
    let sid_flat_scan = st.intern("Flat Scan");
    let sid_raw_neg = st.intern("Raw Negative");
    let mut paper_str0 = [0u32; 4];
    for (cls, (papers, nv)) in paper_sets.iter().enumerate() {
        let (get, set) = (Fp::Sym(nv_get(nv)), Fp::Sym(nv_set(nv)));
        let mut rows = vec![value_row(if cls == 0 { SID_OFF } else { paper_auto }, 0, get, set)];
        if cls == 1 || cls == 2 {
            rows.push(value_row(sid_flat_scan, 9, get, set));
            rows.push(value_row(sid_raw_neg, 10, get, set));
        }
        for (k, p) in papers.unwrap_or(&[]).iter().enumerate() {
            let sid = st.add(p.label);
            if k == 0 {
                paper_str0[cls - 1] = sid - SID0;
            } else {
                debug_assert_eq!(sid - SID0, paper_str0[cls - 1] + k as u32);
            }
            rows.push(value_row(sid, k as u32 + 1, get, set));
        }
        let sec = if cls == 4 { ".qsmenu.menu" } else { ".data.menu" };
        menus.push((MENU_PAPER_CLS0 + cls as u32, sec, rows));
    }

    let mut setting = |id: u32, nv: &'static str, labels: &[u32]| {
        let rows = labels
            .iter()
            .enumerate()
            .map(|(v, &sid)| value_row(sid, v as u32, Fp::Sym(nv_get(nv)), Fp::Sym(nv_set(nv))))
            .collect();
        menus.push((id, ".data.menu", rows));
    };
    let engine = [st.add("HW (Fast)"), st.add("3D Spectral (Slow)")];
    setting(MENU_ENGINE, "engine", &engine);
    let fx_lvls = [SID_OFF, SID_AUTO, st.intern("Low"), st.intern("Medium"), st.intern("High")];
    setting(MENU_GRAIN, "grain", &fx_lvls);
    setting(MENU_HALATION, "halation", &fx_lvls);
    let fill = [SID_OFF, st.add("+0.5"), st.add("+1.0"), st.add("-0.5")];
    setting(MENU_FILL, "fill", &fill);
    let minsh = [spec.autoiso_label, "1/15s", "1/30s", "1/60s", "1/125s", "1/250s", "1/500s"].map(|s| st.add(s));
    setting(MENU_MINSHUTTER, "minshutter", &minsh);
    let peak = ["Red", "Yellow", "White", "Black"].map(|s| st.add(s));
    setting(MENU_PEAKCOL, "peakcol", &peak);
    let zebralvl = ["95% IRE", "90% IRE", "100% IRE", "Dual", "70% IRE"].map(|s| st.add(s));
    setting(MENU_ZEBRALVL, "zebralvl", &zebralvl);

    let t_engine = st.add("Film Engine");
    let t_grain = st.add("Film Grain");
    let t_halation = st.add("Halation");
    let t_fill = st.add("X3 Fill Light");
    let t_minsh = st.add("Slowest Shutter Limit");
    let t_peak = st.add("Focus Peaking Color");
    let t_peaksens = st.add("Focus Peaking");
    let t_peak_lvl = st.add("Focus Peaking Level");
    let t_zebralvl = st.add("Zebra Pattern Level");
    setting(MENU_SAVED_CROP, "saved_crop", &[SID_OFF, SID_ON]);
    setting(MENU_EXIF_META, "exif_meta", &[SID_ON, SID_OFF]);
    let t_exif_meta = st.add("Extended EXIF");
    let t_cm_effect = st.add("Filter Strength");
    let eff_rows: Vec<Row> = [
        ("-1.0", 10u32), ("-0.8", 9), ("-0.6", 8), ("-0.4", 7), ("-0.2", 6), ("$0.0", 0),
        ("+0.2", 1), ("+0.4", 2), ("+0.6", 3), ("+0.8", 4), ("+1.0", 5),
    ]
    .into_iter()
    .map(|(lbl, val)| value_row(st.intern(lbl), val, Fp::Sym(nv_get("cm_effect")), Fp::Sym(nv_set("cm_effect"))))
    .collect();
    menus.push((MENU_CM_EFFECT, ".qsmenu.menu", eff_rows));
    let peaking_rows: Vec<Row> = [SID_OFF, st.intern("Low"), st.intern("Medium"), st.intern("High"), SID_AUTO]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_peaking"), Fp::Sym("iq_set_peaking")))
        .collect();
    menus.push((MENU_PEAKSENS, ".menu.extra", peaking_rows));
    let peak_on_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_peaking_on"), Fp::Sym("iq_set_peaking_on")))
        .collect();
    menus.push((MENU_PEAK_ON, ".hif_rodata.menu", peak_on_rows));
    let peak_lvl_rows: Vec<Row> = [st.intern("Low"), st.intern("Medium"), st.intern("High"), SID_AUTO]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_peak_level"), Fp::Sym("iq_set_peak_level")))
        .collect();
    menus.push((MENU_PEAK_LVL, ".hif_rodata.menu", peak_lvl_rows));
    let diff_rows: Vec<Row> = [SID_OFF, st.add("1/8"), st.add("1/4"), st.add("1/2")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("diffusion")), Fp::Sym(nv_set("diffusion"))))
        .collect();
    menus.push((MENU_DIFFUSION, ".menu.extra", diff_rows));
    let sid_qdate0 = st.add("'YY MM DD");
    let qdate_rows: Vec<Row> = [SID_OFF, sid_qdate0, st.add("YYYY MM DD"), st.add("MM DD 'YY"), st.add("DD MM 'YY")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("quartz_date")), Fp::Sym(nv_set("quartz_date"))))
        .collect();
    menus.push((MENU_QUARTZ_DATE, ".lv2.menu", qdate_rows));
    let vig_rows: Vec<Row> = [
        (SID_OFF, 0u32),
        (st.add("+1"), 1),
        (st.add("+2"), 2),
        (st.add("+3"), 3),
    ]
    .into_iter()
    .map(|(sid, val)| value_row(sid, val, Fp::Sym(nv_get("vignette")), Fp::Sym(nv_set("vignette"))))
    .collect();
    menus.push((MENU_VIGNETTE, ".mbch2b_rodata.menu", vig_rows));
    let long_exp_nr_rows: Vec<Row> = [SID_AUTO, SID_OFF, st.add("Cached")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("long_exp_nr")), Fp::Sym(nv_set("long_exp_nr"))))
        .collect();
    menus.push((MENU_LONG_EXP_NR, ".mbch2b_rodata.menu", long_exp_nr_rows));
    let lens_dist_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("lens_dist")), Fp::Sym(nv_set("lens_dist"))))
        .collect();
    menus.push((MENU_LENS_DIST, ".mbch2b_rodata.menu", lens_dist_rows));
    let shutter_type_rows: Vec<Row> = [st.add("Mechanical"), st.add("Electronic")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("shutter_type")), Fp::Sym(nv_set("shutter_type"))))
        .collect();
    menus.push((MENU_SHUTTER_TYPE, ".mbch2b_rodata.menu", shutter_type_rows));
    let t_diffusion = st.add("Highlight Diffusion");
    let t_lens_shutter = st.add("Lens & Shutter");
    let t_vignette = st.add("Vignetting");
    let t_lens_dist = st.add("Distortion Correction");
    let t_shutter_type = SID_SHUTTER_MODE;
    let t_long_exp_nr = st.add("Long Exposure NR");
    let t_qdate = st.add("Quartz Date");
    let t_hdf_qs = st.intern("Diffusion");
    let t_shutter_qs = st.intern("Shutter");
    let t_date_qs = st.intern("Date");
    let t_saved_crop = st.add("Match LV Mask");
    let t_grid_qs = st.intern("Grid");
    let t_mask_qs = st.intern("LV Mask");
    let t_cfx_qs = st.intern("FFX");
    let t_dr_qs = st.intern("DR");
    let t_auto_horizon = st.add("Auto Horizon");
    let auto_horizon_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_auto_horizon"), Fp::Sym("iq_set_auto_horizon")))
        .collect();
    menus.push((MENU_AUTO_HORIZON, ".mbch2b_rodata.menu", auto_horizon_rows));
    let ls_rows = vec![
        Row::page(MENU_VIGNETTE, t_vignette),
        Row::page(MENU_LENS_DIST, t_lens_dist),
        Row::page(MENU_SHUTTER_TYPE, t_shutter_type),
        Row::page(MENU_LONG_EXP_NR, t_long_exp_nr),
        Row::page(MENU_AUTO_HORIZON, t_auto_horizon),
    ];
    let ls_row_count = ls_rows.len() as u32;
    menus.push((MENU_LENS_SHUTTER, ".mbch2b_rodata.menu", ls_rows));
    let t_iq_pipe = st.add("Image Processing");
    let t_chroma_nr = st.add("Chroma NR");
    let t_luma_nr = st.add("Luma NR");
    let t_sharp_mode = st.add("Sharpness Mode");
    let t_dr_mode = st.add("Dynamic Range");
    let t_hl_protect = st.add("Highlight Protect");
    let chroma_nr_rows: Vec<Row> = ["Standard", "Off", "Low", "High"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(if v == 1 { SID_OFF } else { st.intern(lbl) }, v as u32, Fp::Sym("iq_get_chroma_nr"), Fp::Sym("iq_set_chroma_nr")))
        .collect();
    menus.push((MENU_CHROMA_NR, ".rec1_rodata.menu", chroma_nr_rows));
    let luma_nr_rows: Vec<Row> = ["Standard", "Off", "Low", "High"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(if v == 1 { SID_OFF } else { st.intern(lbl) }, v as u32, Fp::Sym("iq_get_luma_nr"), Fp::Sym("iq_set_luma_nr")))
        .collect();
    menus.push((MENU_LUMA_NR, ".rec1_rodata.menu", luma_nr_rows));
    let sharp_mode_rows: Vec<Row> = ["Standard", "Off", "Anti-Halo", "Clarity"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(if v == 1 { SID_OFF } else { st.intern(lbl) }, v as u32, Fp::Sym("iq_get_sharp_mode"), Fp::Sym("iq_set_sharp_mode")))
        .collect();
    menus.push((MENU_SHARP_MODE, ".rec1_rodata.menu", sharp_mode_rows));
    let dr_mode_rows: Vec<Row> = [
        SID_OFF,
        st.intern("DR200"),
        st.intern("DR400"),
        st.intern("DR100+"),
        st.intern("DR200+"),
        st.intern("DR400+"),
    ]
    .into_iter()
    .enumerate()
    .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_dr_mode"), Fp::Sym("iq_set_dr_mode")))
    .collect();
    menus.push((MENU_DR_MODE, ".rec1_rodata.menu", dr_mode_rows));
    // DR+ params (cs.drp, global): knee Auto / 30..90% of the curve's white index, shoulder shape, highlight limit
    let t_dr_knee = st.add("DR+ Knee");
    let t_dr_shape = st.add("DR+ Shoulder");
    let t_dr_limit = st.add("DR+ Highlight Limit");
    let mut dr_knee_rows = vec![value_row(SID_AUTO, 0, Fp::Sym("iq_get_dr_knee"), Fp::Sym("iq_set_dr_knee"))];
    for (v, pct) in (1u32..).zip(["30%", "40%", "50%", "60%", "70%", "80%", "90%"]) {
        dr_knee_rows.push(value_row(st.intern(pct), v, Fp::Sym("iq_get_dr_knee"), Fp::Sym("iq_set_dr_knee")));
    }
    menus.push((MENU_DR_KNEE, ".rec1_rodata.menu", dr_knee_rows));
    // listed weakest -> strongest; Moderate is stored as 0 so a reset lands on it
    let dr_shape_rows: Vec<Row> = [("Even", 1u32), ("Moderate", 0), ("Soft", 2), ("Follow Curve", 3)]
        .into_iter()
        .map(|(name, v)| value_row(st.intern(name), v, Fp::Sym("iq_get_dr_shape"), Fp::Sym("iq_set_dr_shape")))
        .collect();
    menus.push((MENU_DR_SHAPE, ".rec1_rodata.menu", dr_shape_rows));
    let dr_limit_rows: Vec<Row> = ["0 EV", "-0.25 EV", "-0.5 EV", "-1.0 EV"]
        .into_iter()
        .enumerate()
        .map(|(v, name)| value_row(st.intern(name), v as u32, Fp::Sym("iq_get_dr_limit"), Fp::Sym("iq_set_dr_limit")))
        .collect();
    menus.push((MENU_DR_LIMIT, ".rec1_rodata.menu", dr_limit_rows));
    let hl_protect_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_hl_protect"), Fp::Sym("iq_set_hl_protect")))
        .collect();
    menus.push((MENU_HL_PROTECT, ".rec1_rodata.menu", hl_protect_rows));
    let t_x3f_compat = st.add("X3F Compatibility Mode");
    let x3f_compat_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_x3f_compat"), Fp::Sym("iq_set_x3f_compat")))
        .collect();
    menus.push((MENU_X3F_COMPAT, ".rec1_rodata.menu", x3f_compat_rows));
    let t_grid_lines = st.add("Grid Lines");
    let iq_rows = vec![
        Row::page(MENU_CHROMA_NR, t_chroma_nr),
        Row::page(MENU_LUMA_NR, t_luma_nr),
        Row::page(MENU_SHARP_MODE, t_sharp_mode),
        Row::page(MENU_DR_MODE, t_dr_mode),
        Row::page(MENU_DR_KNEE, t_dr_knee),
        Row::page(MENU_DR_SHAPE, t_dr_shape),
        Row::page(MENU_DR_LIMIT, t_dr_limit),
        Row::page(MENU_HL_PROTECT, t_hl_protect),
        Row::page(MENU_X3F_COMPAT, t_x3f_compat),
    ];
    let iq_row_count = iq_rows.len() as u32;
    menus.push((MENU_IQ_PIPE, ".rec1_rodata.menu", iq_rows));
    menus.push((
        MENU_FILM_PAGE,
        ".rec1_rodata.menu",
        vec![
            Row::page(MENU_PAPER, paper_title),
            Row::page(MENU_ENGINE, t_engine),
            Row::page(MENU_GRAIN, t_grain),
            Row::page(MENU_DIFFUSION, t_diffusion),
            Row::page(MENU_HALATION, t_halation),
            Row::page(MENU_FILL, t_fill),
        ],
    ));

    let t_aspect = st.add("Aspect Mask");
    let aspect_rows: Vec<Row> = [
        SID_OFF,
        st.add("21:9 XPan"),
        st.add("16:9 Cinema"),
        st.add("1:1 Square"),
        st.add("7:6"),
        st.add("4:3"),
        st.add("A Size"),
    ]
    .into_iter()
    .enumerate()
    .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_aspect"), Fp::Sym("iq_set_aspect")))
    .collect();
    menus.push((MENU_ASPECT, ".menu.extra", aspect_rows));
    let t_level = st.add("Electronic Level");
    let level_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_level"), Fp::Sym("iq_set_level")))
        .collect();
    menus.push((MENU_LEVEL, ".menu.extra", level_rows));
    let t_exp_hud = st.add("Exposure Assist");
    let exp_hud_rows: Vec<Row> = [
        SID_OFF,
        st.add("Zebra Pattern"),
        st.add("RGB Histogram"),
        st.add("False Color (IRE)"),
        st.add("Luma Waveform"),
    ]
    .into_iter()
    .enumerate()
    .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_meter"), Fp::Sym("iq_set_meter")))
    .collect();
    menus.push((MENU_EXPOSURE_HUD, ".menu.extra", exp_hud_rows));
    let t_aspect_qs = st.intern("Aspect");
    let t_level_qs = st.intern("Level");
    let t_peak_qs = st.intern("Peaking");
    let t_meter_qs = st.intern("Assist");

    let qs_items = [
        (MENU_CM_EFFECT, t_cm_effect, t_cfx_qs),
        (MENU_PAPER, paper_title, paper_title),
        (MENU_ENGINE, t_engine, t_engine),
        (MENU_GRAIN, t_grain, t_grain),
        (MENU_HALATION, t_halation, t_halation),
        (MENU_FILL, t_fill, t_fill),
        (spec.menu_grid, SID_GRID, t_grid_qs),
        (MENU_ASPECT, t_aspect, t_aspect_qs),
        (MENU_LEVEL, t_level, t_level_qs),
        (MENU_PEAKSENS, t_peaksens, t_peak_qs),
        (MENU_EXPOSURE_HUD, t_exp_hud, t_meter_qs),
        (MENU_SAVED_CROP, t_saved_crop, t_mask_qs),
        (MENU_DIFFUSION, t_diffusion, t_hdf_qs),
        (MENU_QUARTZ_DATE, t_qdate, t_date_qs),
        (MENU_SHUTTER_TYPE, t_shutter_type, t_shutter_qs),
        (MENU_DR_MODE, t_dr_mode, t_dr_qs),
    ];
    if QS_ROW0 + qs_items.len() as u32 > ISO50_ROW_ID {
        return Err("qs_items row IDs collide with ISO50_ROW_ID (0x157)".into());
    }
    let qs_labels = |menu_id: u32, val: u32, sid: u32, st: &mut Strings| -> Result<(u32, u32), String> {
        let pair: Option<(&str, &str)> = match menu_id {
            id if id == MENU_PAPER_CLS0 => Some(("Paper Off", "Off")),
            id if (MENU_PAPER_CLS0 + 1..=MENU_PAPER_CLS0 + 4).contains(&id) => match val {
                0 => return Ok((paper_auto - SID0, st.intern("Auto") - SID0)),
                9 => Some(("Flat Scan", "Flat")),
                10 => Some(("Raw Neg", "Neg")),
                _ => None,
            },
            MENU_ENGINE => Some(match val {
                0 => ("Engine Fast", "HW Fast"),
                1 => ("Engine 3D", "3D Spec"),
                other => return Err(format!("unexpected MENU_ENGINE value {other}")),
            }),
            MENU_GRAIN => Some(match val {
                0 => ("Grain Off", "Off"),
                1 => ("Grain Auto", "Auto"),
                2 => ("Grain Low", "Low"),
                3 => ("Grain Med", "Med"),
                4 => ("Grain High", "High"),
                other => return Err(format!("unexpected MENU_GRAIN value {other}")),
            }),
            MENU_HALATION => Some(match val {
                0 => ("Halo Off", "Off"),
                1 => ("Halo Auto", "Auto"),
                2 => ("Halo Low", "Low"),
                3 => ("Halo Med", "Med"),
                4 => ("Halo High", "High"),
                other => return Err(format!("unexpected MENU_HALATION value {other}")),
            }),
            MENU_FILL => Some(match val {
                0 => ("Fill Off", "Off"),
                1 => ("Fill +0.5", "+0.5"),
                2 => ("Fill +1.0", "+1.0"),
                3 => ("Fill -0.5", "-0.5"),
                other => return Err(format!("unexpected MENU_FILL value {other}")),
            }),
            MENU_CM_EFFECT => Some(match val {
                10 => ("FFX -1.0", "-1.0"),
                9 => ("FFX -0.8", "-0.8"),
                8 => ("FFX -0.6", "-0.6"),
                7 => ("FFX -0.4", "-0.4"),
                6 => ("FFX -0.2", "-0.2"),
                0 => ("FFX 0.0", "0.0"),
                1 => ("FFX +0.2", "+0.2"),
                2 => ("FFX +0.4", "+0.4"),
                3 => ("FFX +0.6", "+0.6"),
                4 => ("FFX +0.8", "+0.8"),
                5 => ("FFX +1.0", "+1.0"),
                other => return Err(format!("unexpected MENU_CM_EFFECT value {other}")),
            }),
            MENU_SAVED_CROP => Some(match val {
                0 => ("Mask Off", "Off"),
                1 => ("Mask On", "On"),
                other => return Err(format!("unexpected MENU_SAVED_CROP value {other}")),
            }),
            MENU_DIFFUSION => Some(match val {
                0 => ("Diff Off", "Off"),
                1 => ("Diff 1/8", "1/8"),
                2 => ("Diff 1/4", "1/4"),
                3 => ("Diff 1/2", "1/2"),
                other => return Err(format!("unexpected MENU_DIFFUSION value {other}")),
            }),
            MENU_QUARTZ_DATE => Some(match val {
                0 => ("Date Off", "Off"),
                1 => ("'YY MM DD", "'YY"),
                2 => ("YYYY MM DD", "YYYY"),
                3 => ("MM DD 'YY", "MM DD"),
                4 => ("DD MM 'YY", "DD MM"),
                other => return Err(format!("unexpected MENU_QUARTZ_DATE value {other}")),
            }),

            MENU_SHUTTER_TYPE => Some(match val {
                0 => ("Shutter Mech", "Mech"),
                1 => ("Shutter Elec", "Elec"),
                other => return Err(format!("unexpected MENU_SHUTTER_TYPE value {other}")),
            }),
            MENU_DR_MODE => Some(match val {
                0 => ("DR Off", "Off"),
                1 => ("DR200", "DR200"),
                2 => ("DR400", "DR400"),
                3 => ("DR100+", "DR100+"),
                4 => ("DR200+", "DR200+"),
                5 => ("DR400+", "DR400+"),
                other => return Err(format!("unexpected MENU_DR_MODE value {other}")),
            }),
            id if id == spec.menu_grid => Some(match val {
                0 => ("Grid Off", "Off"),
                1 => ("Grid W4", "W4"),
                2 => ("Grid B4", "B4"),
                3 => ("Grid W9", "W9"),
                4 => ("Grid B9", "B9"),
                5 => ("Grid W16", "W16"),
                6 => ("Grid B16", "B16"),
                7 => ("Grid Diagonal", "Diag"),
                other => return Err(format!("unexpected grid value {other}")),
            }),
            MENU_ASPECT => Some(match val {
                0 => ("Aspect Off", "Off"),
                1 => ("Aspect 21:9", "21:9"),
                2 => ("Aspect 16:9", "16:9"),
                3 => ("Aspect 1:1", "1:1"),
                4 => ("Aspect 7:6", "7:6"),
                5 => ("Aspect 4:3", "4:3"),
                6 => ("Aspect A", "A Size"),
                other => return Err(format!("unexpected MENU_ASPECT value {other}")),
            }),
            MENU_LEVEL => Some(match val {
                0 => ("Level Off", "Off"),
                1 => ("Level On", "On"),
                other => return Err(format!("unexpected MENU_LEVEL value {other}")),
            }),
            MENU_PEAKSENS => Some(match val {
                0 => ("Peak Off", "Off"),
                1 => ("Peak Low", "Low"),
                2 => ("Peak Med", "Med"),
                3 => ("Peak High", "High"),
                4 => ("Peak Auto", "Auto"),
                other => return Err(format!("unexpected MENU_PEAKSENS value {other}")),
            }),
            MENU_EXPOSURE_HUD => Some(match val {
                0 => ("Assist Off", "Off"),
                1 => ("Zebra", "Zebra"),
                2 => ("RGB Hist", "Hist"),
                3 => ("False Color", "IRE"),
                4 => ("Waveform", "Wave"),
                other => return Err(format!("unexpected MENU_EXPOSURE_HUD value {other}")),
            }),
            _ => None,
        };
        if let Some((tile, strip)) = pair {
            Ok((st.intern(tile) - SID0, st.intern(strip) - SID0))
        } else {
            let si = sid.checked_sub(SID0).ok_or("QS value without a dp2m label")?;
            Ok((si, si))
        }
    };
    // qs copies mirror their base menus with tile/strip label icons; ui.c materializes them in RAM
    let mut qs_copy_descs: Vec<(u32, u32)> = Vec::new();
    let mut qs_copy_icons: Vec<(u32, u32)> = Vec::new();
    let mut qs_copy_max_rows: usize = 0;
    for (id, _, rows) in &menus {
        let is_paper_cls = (MENU_PAPER_CLS0..=MENU_PAPER_CLS0 + 4).contains(id);
        if !(qs_items.iter().any(|q| q.0 == *id) || is_paper_cls) {
            continue;
        }
        qs_copy_descs.push((id | MENU_QS_COPY, qs_copy_icons.len() as u32));
        qs_copy_max_rows = qs_copy_max_rows.max(rows.len() + 1);
        for r in rows {
            qs_copy_icons.push(qs_labels(*id, r.w[4], r.w[3] >> 16, &mut st)?);
        }
    }

    // 8 stock + 8 extended QS slot menus share identical rows except get/set; ui.c materializes them in RAM
    let mut qs_slot_gs = [[0u32; 2]; 8];
    let mut qs_slot_tmpl = Vec::new();
    for (k, &va) in sm.qs_slots.iter().enumerate() {
        let slot = stock_rows(s3, va, 1)?;
        qs_slot_gs[k] = [slot[0][5], slot[0][6]];
        if k == 0 {
            qs_slot_tmpl = slot.iter().copied().map(Row::stock).collect();
            for (j, &(id, title, icon_sid)) in qs_items.iter().enumerate() {
                let icon = 0x0100_0000 | (ICON_LABEL_QS + icon_sid - SID0);
                qs_slot_tmpl.push(Row::stock([QS_ROW0 + j as u32, icon, 0, title << 16, id | MENU_QS_COPY, 0, 0, 0]));
            }
        }
    }
    let qs_slot_len = qs_slot_tmpl.len() + 1;
    menus.push((0, ".qsmenu.qs_slot_tmpl", qs_slot_tmpl));

    let page = |va: u32, add: &[Row]| -> Result<Vec<Row>, String> {
        let mut rows: Vec<Row> = stock_rows(s3, va, 1)?.into_iter().map(Row::stock).collect();
        rows.extend_from_slice(add);
        Ok(rows)
    };
    let shoot_p2_stock = stock_rows(s3, sm.shoot_p2, 1)?;
    let mut cm_row = Row::stock(
        shoot_p2_stock
            .iter()
            .copied()
            .find(|w| w[0] == 0x09)
            .ok_or("missing Color Mode row (0x09) in Shoot P2")?,
    );
    cm_row.extra = Fp::Sym("cm_filter_screen_open");
    let mut shoot_p2_rows = vec![cm_row];
    shoot_p2_rows.extend(shoot_p2_stock.into_iter().filter(|w| w[0] != 0x09).map(Row::stock));
    menus.push((0x0F, ".data.menu", shoot_p2_rows));
    // Shoot P4 (0x10): 5 stock rows + Match LV Mask right under Grid Segment Display (Screen 0x23)
    let mut shoot_p3_rows: Vec<Row> = stock_rows(s3, sm.shoot_p3, 1)?.into_iter().map(Row::stock).collect();
    let grid_idx = shoot_p3_rows
        .iter()
        .position(|r| (r.w[3] >> 16) == SID_GRID)
        .ok_or("missing Grid Segment Display row (sid 399) in Shoot P4")?;
    shoot_p3_rows[grid_idx] = Row {
        w: [0x116, 0x0100_0000, 0, SID_GRID << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("overlay_screen_open"),
    };
    shoot_p3_rows.insert(grid_idx + 1, Row::page(MENU_SAVED_CROP, t_saved_crop));
    menus.push((0x10, ".data.menu", shoot_p3_rows));
    // Shoot P5 (0x11): 5 stock rows (including Speed Priority AF) + Focus Settings (0x22, absorbs AF Limit Mode)
    let shoot_p4_stock = stock_rows(s3, sm.shoot_p4, 1)?;
    let af_limit_row = Row::stock(
        shoot_p4_stock
            .iter()
            .copied()
            .find(|w| (w[3] >> 16) == SID_AF_LIMIT)
            .ok_or("missing AF Limit Mode row (sid 354) in Shoot P5")?,
    );
    let t_focusing = st.add("Focus Settings");
    let t_focus_ring = st.add("Focus Ring Control");
    let t_mf_enlarge = st.add("Auto Magnification");
    let t_peak_mode = st.add("Focus Peaking Mode");
    let t_mf_dof = st.add("MF Distance / DoF");
    let t_af_priority = st.add("AF-S Priority");
    let t_snap_focus = st.add("Snap Focus");
    let mut shoot_p4_rows: Vec<Row> = shoot_p4_stock
        .into_iter()
        .filter(|w| (w[3] >> 16) != SID_AF_LIMIT)
        .map(Row::stock)
        .collect();
    shoot_p4_rows.push(Row {
        w: [0x115, 0x0100_0000, 0, t_focusing << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("focus_screen_open"),
    });
    menus.push((0x11, ".menu", shoot_p4_rows));
    let focus_ring_rows: Vec<Row> = ["Standard", "Linear Fast", "Linear Medium", "Linear Fine"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym(nv_get("focus_ring")), Fp::Sym(nv_set("focus_ring"))))
        .collect();
    menus.push((MENU_FOCUS_RING, ".menu", focus_ring_rows));
    let mf_enlarge_rows: Vec<Row> = [SID_OFF, st.add("1 sec."), st.add("2 sec."), st.add("5 sec."), st.add("Hold")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("mf_enlarge")), Fp::Sym(nv_set("mf_enlarge"))))
        .collect();
    menus.push((MENU_MF_ENLARGE, ".menu", mf_enlarge_rows));
    let peak_mode_rows: Vec<Row> = ["Always", "MF Only"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.add(lbl), v as u32, Fp::Sym(nv_get("peak_mf_only")), Fp::Sym(nv_set("peak_mf_only"))))
        .collect();
    menus.push((MENU_PEAK_MODE, ".menu", peak_mode_rows));
    let mf_dof_rows: Vec<Row> = [SID_ON, SID_OFF]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("mf_dof")), Fp::Sym(nv_set("mf_dof"))))
        .collect();
    menus.push((MENU_MF_DOF, ".qsmenu.menu", mf_dof_rows));
    let af_priority_rows: Vec<Row> = ["Release", "Focus"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.add(lbl), v as u32, Fp::Sym(nv_get("af_priority")), Fp::Sym(nv_set("af_priority"))))
        .collect();
    menus.push((MENU_AF_PRIORITY, ".data.menu", af_priority_rows));
    let snap_focus_rows: Vec<Row> = [
        SID_OFF,
        st.add("1.0m"),
        st.add("1.5m"),
        st.add("2.0m"),
        st.add("2.5m"),
        st.add("3.0m"),
        st.add("5.0m"),
        st.add("Hyperfocal"),
        st.add("INF"),
    ]
    .into_iter()
    .enumerate()
    .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("nv_get_snap_focus"), Fp::Sym("nv_set_snap_focus")))
    .collect();
    menus.push((MENU_SNAP_FOCUS, ".data.menu", snap_focus_rows));
    let t_fbrk = st.add("Focus Bracketing");
    let t_fbrk_start = st.add("Start Stack");
    let t_fbrk_arm = st.add("Shutter Trigger");
    let t_fbrk_step = st.add("Step Size");
    let t_fbrk_count = st.add("Shots");
    let t_fbrk_dir = st.add("Direction");
    let fbrk_arm_rows: Vec<Row> = [SID_OFF, st.add("Armed")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("fbrk_get_armed"), Fp::Sym("fbrk_set_armed")))
        .collect();
    menus.push((MENU_FBRK_ARM, ".data.menu", fbrk_arm_rows));
    let fbrk_step_rows: Vec<Row> = ["Fine (0.5x)", "Medium (1.0x)", "Wide (1.5x)", "Fixed 10p"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.add(lbl), v as u32, Fp::Sym("iq_get_fbrk_step"), Fp::Sym("iq_set_fbrk_step")))
        .collect();
    menus.push((MENU_FBRK_STEP, ".data.menu", fbrk_step_rows));
    let fbrk_count_rows: Vec<Row> = ["3", "5", "7", "10", "15"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym("iq_get_fbrk_count"), Fp::Sym("iq_set_fbrk_count")))
        .collect();
    menus.push((MENU_FBRK_COUNT, ".menu", fbrk_count_rows));
    let fbrk_dir_rows: Vec<Row> = ["Far (+)", "Near (-)", "Both (+/-)"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.add(lbl), v as u32, Fp::Sym("iq_get_fbrk_dir"), Fp::Sym("iq_set_fbrk_dir")))
        .collect();
    menus.push((MENU_FBRK_DIR, ".menu", fbrk_dir_rows));
    let fbrk_rows = vec![
        Row {
            w: [0x11B, 0x0100_0000, 0, t_fbrk_start << 16, 0],
            get: Fp::Null,
            set: Fp::Null,
            extra: Fp::Sym("fbrk_start_now"),
        },
        Row::page(MENU_FBRK_ARM, t_fbrk_arm),
        Row::page(MENU_FBRK_STEP, t_fbrk_step),
        Row::page(MENU_FBRK_COUNT, t_fbrk_count),
        Row::page(MENU_FBRK_DIR, t_fbrk_dir),
    ];
    let fbrk_row_count = fbrk_rows.len() as u32;
    menus.push((MENU_FBRK, ".menu", fbrk_rows));
    let focus_rows = vec![
        af_limit_row,
        Row::page(MENU_FOCUS_RING, t_focus_ring),
        Row::page(MENU_MF_ENLARGE, t_mf_enlarge),
        Row::page(MENU_PEAK_MODE, t_peak_mode),
        Row::page(MENU_MF_DOF, t_mf_dof),
        Row::page(MENU_AF_PRIORITY, t_af_priority),
        Row::page(MENU_SNAP_FOCUS, t_snap_focus),
        Row {
            w: [0x11A, 0x0100_0000, 0, t_fbrk << 16, 0],
            get: Fp::Null,
            set: Fp::Null,
            extra: Fp::Sym("fbrk_screen_open"),
        },
    ];
    let focus_row_count = focus_rows.len() as u32;
    menus.push((MENU_FOCUSING, ".data.menu", focus_rows));
    let t_outer_frame = st.add("Outer Frame");
    let t_zebra_col = st.add("Zebra Pattern Color");
    let t_center_mark = st.add("Center Mark");
    let t_lcd_wake = st.add("LCD Wake Delay");
    let t_usb_mode = SID_USB_MODE;
    let outer_frame_rows: Vec<Row> = ["Semi-transparent", "Black"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym(nv_get("outer_frame")), Fp::Sym(nv_set("outer_frame"))))
        .collect();
    menus.push((MENU_OUTER_FRAME, ".qsmenu.menu", outer_frame_rows));
    let zebra_col_rows: Vec<Row> = ["Orange", "Red", "Yellow", "White"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym(nv_get("zebra_col")), Fp::Sym(nv_set("zebra_col"))))
        .collect();
    menus.push((MENU_ZEBRA_COL, ".qsmenu.menu", zebra_col_rows));
    let center_mark_rows: Vec<Row> = [SID_OFF, st.intern("Dot"), st.intern("Cross")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym(nv_get("center_mark")), Fp::Sym(nv_set("center_mark"))))
        .collect();
    menus.push((MENU_CENTER_MARK, ".menu", center_mark_rows));
    let lcd_wake_rows: Vec<Row> = ["3 sec.", "0 sec."]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym(nv_get("lcd_wake")), Fp::Sym(nv_set("lcd_wake"))))
        .collect();
    menus.push((MENU_LCD_WAKE, ".menu", lcd_wake_rows));
    let usb_modes: &[(&str, u32)] = if cfg.m6m.eos_tether {
        &[("EOS", 2), ("PTP", 1), ("MSC", 0)]
    } else {
        &[("MSC", 0), ("PTP", 1)]
    };
    let usb_mode_rows: Vec<Row> = usb_modes
        .iter()
        .map(|&(lbl, v)| value_row(st.intern(lbl), v, Fp::Sym(nv_get("usb_mode")), Fp::Sym(nv_set("usb_mode"))))
        .collect();
    menus.push((MENU_USB_MODE, ".menu", usb_mode_rows));
    let t_night_lv = st.add("Night Vision LV");
    let night_lv_rows: Vec<Row> = [SID_OFF, st.add("+2 EV"), st.add("+4 EV"), st.add("Astro 3fps")]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_night_lv"), Fp::Sym("iq_set_night_lv")))
        .collect();
    menus.push((MENU_NIGHT_LV, ".menu", night_lv_rows));
    // zh QS caption box: under the cross, or lower-left / upper-left corner
    let t_qs_caption = st.add("QS Caption");
    let qs_caption_rows: Vec<Row> = ["Below Cross", "Lower Left", "Upper Left"]
        .into_iter()
        .enumerate()
        .map(|(v, lbl)| value_row(st.intern(lbl), v as u32, Fp::Sym("iq_get_qs_cap_pos"), Fp::Sym("iq_set_qs_cap_pos")))
        .collect();
    menus.push((MENU_QS_CAPTION, ".menu", qs_caption_rows));
    // Grid Segment Display submenu (Screen 0x23): 6 top-level overlay toggles/selectors
    let lv_overlay_rows = vec![
        Row::page(spec.menu_grid, t_grid_lines),
        Row::page(MENU_ASPECT, t_aspect),
        Row::page(MENU_LEVEL, t_level),
        Row::page(MENU_PEAK_ON, t_peaksens),
        Row::page(MENU_EXPOSURE_HUD, t_exp_hud),
        Row::page(MENU_CENTER_MARK, t_center_mark),
    ];
    let lv_row_count = lv_overlay_rows.len() as u32;
    menus.push((MENU_LV_OVERLAYS, ".menu", lv_overlay_rows));
    // Live View settings submenu (Screen 0x24): overlay style/tuning + Night Vision LV
    let t_lv_settings = st.add("Live View");
    let lv_settings_rows = vec![
        Row::page(MENU_OUTER_FRAME, t_outer_frame),
        Row::page(MENU_ZEBRALVL, t_zebralvl),
        Row::page(MENU_ZEBRA_COL, t_zebra_col),
        Row::page(MENU_PEAK_LVL, t_peak_lvl),
        Row::page(MENU_PEAKCOL, t_peak),
        Row::page(MENU_NIGHT_LV, t_night_lv),
    ];
    let lv_set_row_count = lv_settings_rows.len() as u32;
    menus.push((MENU_LV_SETTINGS, ".mbch2b_rodata.menu", lv_settings_rows));
    // Setup P1 (0x14): 3 stock rows + Live View (0x24) + LCD Wake Delay + USB Mode
    let setup_p1_stock = stock_rows(s3, sm.setup_p1, 1)?;
    let sound_row = Row::stock(
        setup_p1_stock
            .iter()
            .copied()
            .find(|w| (w[3] >> 16) == SID_SOUND_SETTINGS)
            .ok_or("missing Sound Settings row in Setup P1")?,
    );
    let mut setup_p1_rows: Vec<Row> = setup_p1_stock
        .into_iter()
        .filter(|w| (w[3] >> 16) != SID_SOUND_SETTINGS)
        .map(Row::stock)
        .collect();
    setup_p1_rows.push(Row {
        w: [0x11C, 0x0100_0000, 0, t_lv_settings << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("lv_settings_screen_open"),
    });
    setup_p1_rows.push(Row::page(MENU_LCD_WAKE, t_lcd_wake));
    setup_p1_rows.push(Row::page(MENU_USB_MODE, t_usb_mode));
    menus.push((0x14, ".data.menu", setup_p1_rows));
    // Setup P2 (0x15): File Name, File Numbering, Extended EXIF, Image Processing (0x26), Lens & Shutter (0x25), Display & Power (0x2B)
    let t_disp_power = st.add("Display & Power");
    let t_pocket_lock = st.add("Pocket Lock");
    let pocket_lock_rows: Vec<Row> = [SID_OFF, SID_ON]
        .into_iter()
        .enumerate()
        .map(|(v, sid)| value_row(sid, v as u32, Fp::Sym("iq_get_pocket_lock"), Fp::Sym("iq_set_pocket_lock")))
        .collect();
    menus.push((MENU_POCKET_LOCK, ".hif_rodata.menu", pocket_lock_rows));
    let setup_p2_stock = stock_rows(s3, sm.setup_p2, 5)?;
    let is_disp_power_row = |w: &[u32; 8]| matches!(w[3] >> 16, SID_LCD_BRIGHTNESS | SID_LCD_OFF | SID_AUTO_POWER_OFF);
    let mut disp_power_rows: Vec<Row> = setup_p2_stock
        .iter()
        .copied()
        .filter(is_disp_power_row)
        .map(Row::stock)
        .collect();
    disp_power_rows.push(Row::page(MENU_POCKET_LOCK, t_pocket_lock));
    disp_power_rows.push(Row::page(MENU_QS_CAPTION, t_qs_caption));
    let dp_row_count = disp_power_rows.len() as u32;
    menus.push((MENU_DISP_POWER, ".qsmenu.menu", disp_power_rows));
    let mut setup_p2_rows: Vec<Row> = setup_p2_stock
        .into_iter()
        .filter(|w| !is_disp_power_row(w))
        .map(Row::stock)
        .collect();
    setup_p2_rows.push(Row::page(MENU_EXIF_META, t_exif_meta));
    setup_p2_rows.push(Row {
        w: [0x119, 0x0100_0000, 0, t_iq_pipe << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("iq_screen_open"),
    });
    setup_p2_rows.push(Row {
        w: [0x118, 0x0100_0000, 0, t_lens_shutter << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("lens_shutter_screen_open"),
    });
    setup_p2_rows.push(Row {
        w: [0x117, 0x0100_0000, 0, t_disp_power << 16, 0],
        get: Fp::Null,
        set: Fp::Null,
        extra: Fp::Sym("disp_power_screen_open"),
    });
    menus.push((0x15, ".data.menu", setup_p2_rows));
    let mut setup_p3_rows: Vec<Row> = stock_rows(s3, sm.setup_p3, 1)?.into_iter().map(Row::stock).collect();
    let vid_idx = setup_p3_rows
        .iter()
        .position(|r| (r.w[3] >> 16) == SID_VIDEO_MODE)
        .ok_or("missing Video Mode row in Setup P3")?;
    setup_p3_rows[vid_idx] = sound_row;
    let dt_idx = setup_p3_rows
        .iter()
        .position(|r| (r.w[3] >> 16) == SID_DATE_TIME)
        .ok_or("missing Date / Time row in Setup P3")?;
    setup_p3_rows.insert(dt_idx + 1, Row::page(MENU_QUARTZ_DATE, t_qdate));
    menus.push((0x16, ".data.menu", setup_p3_rows));
    // Color Modes screen strings (Import .cube LUT at row 0, Favorite badge)
    let sid_cm_fav = st.add("Favorite");
    let t_lut_import = st.add("Import .cube LUT");
    let sid_li_msg0 = st.add("Saved to");
    for (k, m) in ["Not a valid 3D .cube file", "LUT too large (max 65^3)", "Out of memory", "SD card read error", "SD card write error"]
        .into_iter()
        .enumerate()
    {
        let sid = st.add(m);
        debug_assert_eq!(sid, sid_li_msg0 + 1 + k as u32);
    }
    let sid_li_none = st.add("No .cube files in the SD card root");
    let sid_li_busy = st.add("Converting...");
    // Setup P4 (0x17): 2 stock rows + Imager Temp / Shutter Count / AEL Screenshot (+ DOOM when enabled)
    let doom_entry = cfg.m6m.doom;
    let mut setup_p4_add = vec![
        Row::page(spec.menu_imager_temp, SID_IMAGER_TEMP),
        Row::page(spec.menu_shutter_count, SID_SHUTTER_COUNT),
        Row::page(spec.menu_screenshot_ael, SID_SCREENSHOT_AEL),
    ];
    if doom_entry {
        let t_doom = st.add("DOOM");
        setup_p4_add.push(Row {
            w: [0x114, 0x0100_0000, 0, t_doom << 16, 0],
            get: Fp::Null,
            set: Fp::Null,
            extra: Fp::Sym("doom_open"),
        });
    }
    menus.push((0x17, ".data.menu", page(sm.setup_p4, &setup_p4_add)?));
    menus.push((
        spec.menu_iso_auto,
        ".menu.iso_auto",
        page(sm.iso_auto, &[Row::page(MENU_MINSHUTTER, t_minsh)])?,
    ));

    let bkt = stock_rows(s3, sm.bkt_order, 1)?;
    let mut bkt_rows: Vec<Row> = bkt.iter().copied().map(Row::stock).collect();
    if cfg.m6m.bkt5 {
        for (v, label) in [(4, "5-Shot: 0 / - / +"), (6, "5-Shot: - / 0 / +"), (7, "5-Shot: + / 0 / -")] {
            bkt_rows.push(value_row(st.add(label), v, Fp::Addr(bkt[0][5]), Fp::Addr(bkt[0][6])));
        }
    }
    menus.push((0x28, ".data.menu", bkt_rows));

    // AEL Button Settings (menu 0x23): keep 3 stock rows + append Custom (value=3 -> opens Screen 0x28)
    let t_ael_custom = st.add("AEL Custom");
    let t_ael_tap = st.add("Tap Toggle");
    let t_ael_hold = st.add("Hold + Dial");
    let ael_stock = stock_rows(s3, sm.ael_btn, 3)?;
    let mut ael_btn_rows: Vec<Row> = ael_stock.iter().copied().map(Row::stock).collect();
    ael_btn_rows.push(Row {
        w: [0x011A, 0x0100_0000, 0, st.intern("Custom") << 16, 3],
        get: Fp::Addr(ael_stock[0][5]),
        set: Fp::Addr(ael_stock[0][6]),
        extra: Fp::Sym("ael_custom_screen_open"),
    });
    menus.push((0x23, ".data.menu", ael_btn_rows));

    // Tap Toggle (binary shooting toggles: 0=Off or 2-row menu ID)
    let ael_tap_items: &[(u32, u32)] = &[
        (0, SID_OFF),
        (MENU_SHUTTER_TYPE, t_shutter_type),
        (MENU_SAVED_CROP, t_saved_crop),
        (MENU_LEVEL, t_level),
        (MENU_ENGINE, t_engine),
        (MENU_LENS_DIST, t_lens_dist),
        (MENU_AUTO_HORIZON, t_auto_horizon),
        (MENU_HL_PROTECT, t_hl_protect),
        (MENU_LONG_EXP_NR, t_long_exp_nr),
        (MENU_PEAK_MODE, t_peak_mode),
        (MENU_MF_DOF, t_mf_dof),
        (MENU_AF_PRIORITY, t_af_priority),
        (MENU_OUTER_FRAME, t_outer_frame),
        (MENU_LCD_WAKE, t_lcd_wake),
    ];
    let ael_tap_rows: Vec<Row> = ael_tap_items
        .iter()
        .map(|&(val, sid)| value_row(sid, val, Fp::Sym("ael_get_tap"), Fp::Sym("ael_set_tap")))
        .collect();
    menus.push((MENU_AEL_TAP, ".rec1_rodata.menu", ael_tap_rows));

    // Hold + Dial (multi-choice QS & shooting items: 0=Off, stock QS items, custom QS & IQ menus)
    let mut ael_hold_rows: Vec<Row> = vec![
        value_row(SID_OFF, 0, Fp::Sym("ael_get_hold"), Fp::Sym("ael_set_hold")),
    ];
    for w in stock_rows(s3, sm.qs_slots[0], 1)? {
        let menu_id = w[4];
        let sid = w[3] >> 16;
        if menu_id != 0 && sid != 0 {
            ael_hold_rows.push(value_row(sid, menu_id, Fp::Sym("ael_get_hold"), Fp::Sym("ael_set_hold")));
        }
    }
    for &(menu_id, sid) in &[
        (MENU_CM_EFFECT, t_cm_effect),
        (MENU_PAPER, paper_title),
        (MENU_GRAIN, t_grain),
        (MENU_HALATION, t_halation),
        (MENU_FILL, t_fill),
        (spec.menu_grid, SID_GRID),
        (MENU_ASPECT, t_aspect),
        (MENU_PEAKSENS, t_peaksens),
        (MENU_EXPOSURE_HUD, t_exp_hud),
        (MENU_DIFFUSION, t_diffusion),
        (MENU_QUARTZ_DATE, t_qdate),
        (MENU_DR_MODE, t_dr_mode),
        (MENU_NIGHT_LV, t_night_lv),
    ] {
        ael_hold_rows.push(value_row(sid, menu_id, Fp::Sym("ael_get_hold"), Fp::Sym("ael_set_hold")));
    }
    menus.push((MENU_AEL_HOLD, ".rec1_rodata.menu", ael_hold_rows));

    let ael_custom_rows = vec![
        Row::page(MENU_AEL_TAP, t_ael_tap),
        Row::page(MENU_AEL_HOLD, t_ael_hold),
    ];
    let ael_row_count = ael_custom_rows.len() as u32;
    menus.push((MENU_AEL_CUSTOM, ".data.menu", ael_custom_rows));

    // exposure modes F1/F2 (9, 10) as copies of C3; the "F1"/"F2" strings label their icons like the stock "C1" glyphs
    let expo = stock_rows(s3, sm.expo, 1)?;
    let c3 = *expo.iter().find(|w| w[4] == 7).ok_or("stock exposure menu 0x05 has no C3 row")?;
    let mut expo_rows: Vec<Row> = expo.iter().copied().map(Row::stock).collect();
    let mut c_label = [0; 2];
    for (k, (text, label)) in [("Custom F1", "F1"), ("Custom F2", "F2")].into_iter().enumerate() {
        let sid = st.add(text);
        c_label[k] = st.add(label);
        let si = c_label[k] - SID0;
        expo_rows.push(Row::stock([
            c3[0],
            0x0100_0000 | (ICON_LABEL_L + si),
            ((ICON_LABEL_MODE + si) << 16) | (ICON_LABEL_S + si),
            sid << 16,
            9 + k as u32,
            c3[5],
            c3[6],
            c3[7],
        ]));
    }
    menus.push((0x05, ".data.menu", expo_rows));

    let sid_qs1 = st.add("QS1");
    let _ = [st.add("QS2"), st.add("QS3"), st.add("QS4")];

    let LvLooks { looks, mcas, bw_tints } = lv_looks(s3, sm.lv_gamma, pack, cfg.m5.bw_black_point)?;
    let films = film_infos(pack, cfg);

    let mut h = String::new();
    let _ = writeln!(h, "// generated by dp2m; do not edit\n#pragma once\n#ifdef __ASSEMBLER__\n#define DP2M_U(x) x\n#else\n#define DP2M_U(x) x##u\n#endif");
    for (name, v) in [
        ("MENU_PAPER", MENU_PAPER),
        ("MENU_PAPER_CLS0", MENU_PAPER_CLS0),
        ("MENU_FILM_PAGE", MENU_FILM_PAGE),
        ("MENU_ENGINE", MENU_ENGINE),
        ("MENU_GRAIN", MENU_GRAIN),
        ("MENU_HALATION", MENU_HALATION),
        ("MENU_FILL", MENU_FILL),
        ("MENU_SAVED_CROP", MENU_SAVED_CROP),
        ("MENU_CM_EFFECT", MENU_CM_EFFECT),
        ("MENU_EXIF_META", MENU_EXIF_META),
        ("MENU_DIFFUSION", MENU_DIFFUSION),
        ("MENU_QUARTZ_DATE", MENU_QUARTZ_DATE),
        ("MENU_FOCUSING", MENU_FOCUSING),
        ("MENU_FOCUS_RING", MENU_FOCUS_RING),
        ("MENU_MF_ENLARGE", MENU_MF_ENLARGE),
        ("MENU_PEAK_MODE", MENU_PEAK_MODE),
        ("MENU_MF_DOF", MENU_MF_DOF),
        ("MENU_AF_PRIORITY", MENU_AF_PRIORITY),
        ("MENU_SNAP_FOCUS", MENU_SNAP_FOCUS),
        ("MENU_LV_OVERLAYS", MENU_LV_OVERLAYS),
        ("MENU_LV_SETTINGS", MENU_LV_SETTINGS),
        ("MENU_DISP_POWER", MENU_DISP_POWER),
        ("MENU_PEAK_ON", MENU_PEAK_ON),
        ("MENU_PEAK_LVL", MENU_PEAK_LVL),
        ("MENU_OUTER_FRAME", MENU_OUTER_FRAME),
        ("MENU_ZEBRA_COL", MENU_ZEBRA_COL),
        ("MENU_CENTER_MARK", MENU_CENTER_MARK),
        ("MENU_LCD_WAKE", MENU_LCD_WAKE),
        ("MENU_USB_MODE", MENU_USB_MODE),
        ("MENU_VIGNETTE", MENU_VIGNETTE),
        ("MENU_LONG_EXP_NR", MENU_LONG_EXP_NR),
        ("MENU_LENS_DIST", MENU_LENS_DIST),
        ("MENU_SHUTTER_TYPE", MENU_SHUTTER_TYPE),
        ("MENU_LENS_SHUTTER", MENU_LENS_SHUTTER),
        ("MENU_CHROMA_NR", MENU_CHROMA_NR),
        ("MENU_LUMA_NR", MENU_LUMA_NR),
        ("MENU_SHARP_MODE", MENU_SHARP_MODE),
        ("MENU_DR_MODE", MENU_DR_MODE),
        ("MENU_DR_KNEE", MENU_DR_KNEE),
        ("MENU_DR_SHAPE", MENU_DR_SHAPE),
        ("MENU_DR_LIMIT", MENU_DR_LIMIT),
        ("MENU_IQ_PIPE", MENU_IQ_PIPE),
        ("MENU_AUTO_HORIZON", MENU_AUTO_HORIZON),
        ("MENU_NIGHT_LV", MENU_NIGHT_LV),
        ("MENU_FBRK", MENU_FBRK),
        ("MENU_FBRK_ARM", MENU_FBRK_ARM),
        ("MENU_FBRK_STEP", MENU_FBRK_STEP),
        ("MENU_FBRK_COUNT", MENU_FBRK_COUNT),
        ("MENU_FBRK_DIR", MENU_FBRK_DIR),
        ("MENU_HL_PROTECT", MENU_HL_PROTECT),
        ("MENU_AEL_CUSTOM", MENU_AEL_CUSTOM),
        ("MENU_AEL_TAP", MENU_AEL_TAP),
        ("MENU_AEL_HOLD", MENU_AEL_HOLD),
        ("MENU_POCKET_LOCK", MENU_POCKET_LOCK),
        ("MENU_X3F_COMPAT", MENU_X3F_COMPAT),
        ("MENU_ASPECT", MENU_ASPECT),
        ("MENU_LEVEL", MENU_LEVEL),
        ("MENU_PEAKSENS", MENU_PEAKSENS),
        ("MENU_EXPOSURE_HUD", MENU_EXPOSURE_HUD),
        ("MENU_QS_COPY", MENU_QS_COPY),
        ("MENU_QS3_SLOT0", 0x330u32),
        ("SID_FOCUSING", t_focusing),
        ("SID_LV_OVERLAYS", SID_GRID),
        ("SID_LV_SETTINGS", t_lv_settings),
        ("SID_DISP_POWER", t_disp_power),
        ("SID_LENS_SHUTTER", t_lens_shutter),
        ("SID_IQ_PIPE", t_iq_pipe),
        ("SID_FBRK", t_fbrk),
        ("SID_AEL_CUSTOM", t_ael_custom),
        ("SID_CM_EFFECT", t_cm_effect),
        ("SID_LUT_IMPORT", t_lut_import),
        ("SID_LI_MSG0", sid_li_msg0),
        ("SID_LI_NONE", sid_li_none),
        ("SID_LI_BUSY", sid_li_busy),
        ("SID_CM_FAV", sid_cm_fav),
        ("SID_PAPER_TITLE", paper_title),
        ("SID_PAPER_AUTO", paper_auto),
        ("SID_F1", c_label[0]),
        ("SID_F2", c_label[1]),
        ("SID_QS1", sid_qs1),
        ("ICON_LABEL_L", ICON_LABEL_L),
        ("ICON_LABEL_S", ICON_LABEL_S),
        ("ICON_LABEL_OSD", ICON_LABEL_OSD),
        ("ICON_LABEL_MODE", ICON_LABEL_MODE),
        ("ICON_LABEL_WIDGET", ICON_LABEL_WIDGET),
        ("ICON_LABEL_QS", ICON_LABEL_QS),
        ("PACKED_NEG0", PACKED_NEG0 as u32),
        ("PACKED_BW0", PACKED_BW0 as u32),
        ("PACKED_NEG_FLAT0", PACKED_NEG_FLAT0 as u32),
        ("PACKED_BW_FLAT0", PACKED_BW_FLAT0 as u32),
        ("PACKED_FP0", PACKED_FP0 as u32),
        ("PACKED_DUOTONE0", PACKED_DUOTONE0 as u32),
        ("PACKED_DUOTONE_END", PACKED_DUOTONE_END as u32),
        ("PACKED_TRUE_MONO", PACKED_TRUE_MONO as u32),
        ("PACKED_MAX", PACKED_MAX as u32),
        ("DP2M_N_STRINGS", st.0.len() as u32),
        ("DP2M_VALUE_ROW_ID", gt[0]),
        ("DP2M_VALUE_ROW_FLAGS", gt[1]),
        ("DP2M_QS_SLOT_LEN", qs_slot_len as u32),
        ("PEAKING_THRESH", cfg.m6m.peaking_threshold),
        ("ZEBRA_THRESH", cfg.m6m.zebra_threshold as u32),
        ("DOOM_ENABLED", doom_entry as u32),
        ("DP2M_SDLUT_META", u32::from_be_bytes(cfg.m5.sd_lut_defaults.meta())),
        ("DP2M_FOCUS_ROWS", focus_row_count),
        ("DP2M_LV_ROWS", lv_row_count),
        ("DP2M_LV_SET_ROWS", lv_set_row_count),
        ("DP2M_DP_ROWS", dp_row_count),
        ("DP2M_LS_ROWS", ls_row_count),
        ("DP2M_IQ_ROWS", iq_row_count),
        ("DP2M_FBRK_ROWS", fbrk_row_count),
        ("DP2M_AEL_ROWS", ael_row_count),
        ("DP2M_QS_COPY_COUNT", qs_copy_descs.len() as u32),
        ("DP2M_QS_COPY_MAX_ROWS", qs_copy_max_rows as u32),
        ("EXIF_STR_COLOR_PAPER0", paper_str0[0]),
        ("EXIF_STR_BW_PAPER0", paper_str0[1]),
        ("EXIF_STR_LUT0", paper_str0[2]),
        ("EXIF_STR_DUOTONE0", paper_str0[3]),
        ("EXIF_STR_FLAT_SCAN", sid_flat_scan - SID0),
        ("EXIF_STR_RAW_NEG", sid_raw_neg - SID0),
        ("EXIF_STR_QDATE0", sid_qdate0 - SID0),
    ] {
        let _ = writeln!(h, "#define {name} DP2M_U({v})");
    }
    let mut c = String::new();
    let _ = writeln!(c, "// generated by dp2m; do not edit\n#include \"dp2m.h\"\n#include \"catalog.h\"\n");
    let _ = writeln!(c, "#define G(x) ((uint32_t (*)(void))(x))\n#define S(x) ((void (*)(uint32_t))(x))");
    if doom_entry {
        let _ = writeln!(c, "uint32_t doom_open(void);");
    }
    let _ = writeln!(c, "uint32_t focus_screen_open(void);
uint32_t overlay_screen_open(void);
uint32_t lv_settings_screen_open(void);
uint32_t disp_power_screen_open(void);
uint32_t lens_shutter_screen_open(void);
uint32_t iq_screen_open(void);
uint32_t fbrk_screen_open(void);
uint32_t fbrk_start_now(void);
uint32_t fbrk_get_armed(void);
void fbrk_set_armed(uint32_t);
uint32_t ael_custom_screen_open(void);
uint32_t cm_filter_screen_open(void);
uint32_t lutimp_open(void);
uint32_t ael_get_tap(void);
void ael_set_tap(uint32_t);
uint32_t ael_get_hold(void);
void ael_set_hold(uint32_t);");
    for &(nv, get, set) in NV_SETTINGS {
        let _ = nv;
        let _ = writeln!(c, "uint32_t {get}(void);\nvoid {set}(uint32_t);");
    }

    let strs = &st.0;
    if strs.len() > (ICON_LABEL_S - ICON_LABEL_L) as usize {
        return Err(format!("{} strings overflow the label icon index (class << 10 | string index)", strs.len()));
    }
    let _ = writeln!(c, "\nconst char __attribute__((section(\".mbch1_rodata.strpool\"))) dp2m_string_pool[] =");
    let (pool, str_offs) = suffix_pool(strs.iter().map(String::as_str), "dp2m_string_pool", 0xFFFF)?;
    for s in &pool {
        let _ = writeln!(c, "    \"{}\\0\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    }
    let _ = writeln!(c, ";");
    let _ = writeln!(c, "const uint16_t dp2m_string_off[] __attribute__((section(\".hif_rodata.stroff\"))) = {{");
    for chunk in str_offs.chunks(16) {
        c.push_str("    ");
        for &o in chunk {
            let _ = write!(c, "{o}, ");
        }
        c.push('\n');
    }
    let _ = writeln!(c, "}};\nconst uint32_t dp2m_string_count = {};", strs.len());
    // Simplified Chinese (lang 7) suffix-shared pool & offset table loaded from data/zh.tsv
    let (zh_map, zh_stock_src) = parse_zh_tsv();
    let zh_resolved: Vec<Option<String>> = strs
        .iter()
        .map(|s| {
            if let Some(&zh) = zh_map.get(s.as_str()) {
                return Some(zh.to_owned());
            }
            if let Some(rest) = s.strip_prefix("Auto: ") {
                let inner = zh_map.get(rest).copied().unwrap_or(rest);
                return Some(format!("自动: {inner}"));
            }
            None
        })
        .collect();
    let zh_all_iter = zh_resolved
        .iter()
        .filter_map(|o| o.as_deref())
        .chain(zh_stock_src.iter().map(|&(_, v)| v));
    let (zh_pool, zh_flat_offs) = suffix_pool(zh_all_iter, "dp2m_zh_pool", 0xFFFE)?;
    let mut zh_idx = 0usize;
    let mut zh_offs: Vec<u16> = Vec::with_capacity(strs.len());
    for o in &zh_resolved {
        if o.is_some() {
            zh_offs.push(zh_flat_offs[zh_idx]);
            zh_idx += 1;
        } else {
            zh_offs.push(0xFFFF);
        }
    }
    let zh_stock_offs: Vec<(u16, u16)> = zh_stock_src
        .iter()
        .map(|&(sid, _)| {
            let off = zh_flat_offs[zh_idx];
            zh_idx += 1;
            (sid, off)
        })
        .collect();
    let _ = writeln!(c, "\nconst char __attribute__((section(\".menu.zhpool\"))) dp2m_zh_pool[] =");
    for s in &zh_pool {
        let _ = writeln!(c, "    \"{}\\0\"", c_octal_escape(s));
    }
    let _ = writeln!(c, ";");
    let _ = writeln!(c, "const uint16_t dp2m_zh_off[] __attribute__((section(\".lv2.zhoff\"))) = {{");
    for chunk in zh_offs.chunks(16) {
        c.push_str("    ");
        for &o in chunk {
            let _ = write!(c, "{o}, ");
        }
        c.push('\n');
    }
    let _ = writeln!(c, "}};");
    let _ = writeln!(c, "const struct zh_stock dp2m_zh_stock[] __attribute__((section(\".mbch2a_rodata.zhstock\"))) = {{");
    for &(sid, off) in &zh_stock_offs {
        let _ = writeln!(c, "    {{ {sid}, {off} }},");
    }
    let _ = writeln!(c, "}};\nconst uint32_t dp2m_zh_stock_count = {};", zh_stock_offs.len());

    let _ = writeln!(c, "\nconst struct film_info dp2m_films[] = {{");
    for (f, info) in FILMS.iter().zip(&films) {
        let _ = writeln!(c, "    {{ {}, {}, {}, {} }}, /* {} */", info[0], info[1], info[2], info[3], f.slug);
    }
    let _ = writeln!(c, "}};\nconst uint32_t dp2m_film_count = {};", FILMS.len());

    let _ = writeln!(c, "\nconst struct lv_look dp2m_lv_looks[] __attribute__((section(\".lv\"))) = {{");
    for (p, l) in looks.iter().enumerate() {
        c.push_str("    { {");
        write_csv(&mut c, &l.0);
        c.push_str("}, {");
        write_csv(&mut c, &l.1);
        let _ = writeln!(c, "}}, {}, {} }}, /* {} */", l.2, l.3, p + FILM_MODE0 as usize);
    }
    let _ = writeln!(c, "}};");

    let _ = writeln!(c, "\nconst int8_t dp2m_bw_tint[8][2] __attribute__((section(\".lv2\"))) = {{");
    for (p, t) in bw_tints.iter().enumerate() {
        let _ = writeln!(c, "    {{ {}, {} }}, /* tint {} */", t[0], t[1], p);
    }
    let _ = writeln!(c, "}};");

    let fp = fp_profiles();
    let _ = writeln!(c, "\nconst int8_t dp2m_duotone_lut[8][17][2] __attribute__((section(\".lv2\"))) = {{");
    for (k, d) in fp.duotone.iter().enumerate() {
        c.push_str("    { ");
        for (i, &y) in DUO_KNOT_YS.iter().enumerate() {
            if i != 0 {
                c.push_str(", ");
            }
            let cb = d.toner_cb_cr[y * 2] as i8;
            let cr = d.toner_cb_cr[y * 2 + 1] as i8;
            let _ = write!(c, "{{{cb},{cr}}}");
        }
        let _ = writeln!(c, " }}, /* duotone {k} */");
    }
    let _ = writeln!(c, "}};");

    let stock_lv_g = super::read(s3, sm.lv_gamma, 1024);
    let std_knots: [u8; 18] = STD_KNOT_XS.map(|x| stock_lv_g[x]);
    c.push_str("\nconst uint8_t dp2m_lv_std_knots[18] __attribute__((section(\".hif_rodata.stdk\"))) = { ");
    write_csv(&mut c, &std_knots);
    let _ = writeln!(c, " }};");

    let _ = writeln!(c, "\nconst int8_t dp2m_lv_mcas[{}][72] __attribute__((section(\".hif_rodata.mcas\"))) = {{", mcas.len());
    for (i, q) in mcas.iter().enumerate() {
        c.push_str("    { ");
        write_csv(&mut c, q);
        let _ = writeln!(c, " }}, /* {i} */");
    }
    let _ = writeln!(c, "}};");

    let mut tv_arr = cfg.m6m.min_shutter_q16;
    if tv_arr[0] == DP2M_DEFAULT_MIN_SHUTTER_Q16 {
        tv_arr[0] = spec.autoiso_default_q16;
    }
    let tv: Vec<String> = tv_arr.iter().map(|v| format!("{v:#010X}")).collect();
    let _ = writeln!(c, "\nconst uint32_t dp2m_tv_min_q16[7] = {{ {} }};", tv.join(", "));
    let _ = writeln!(c, "\nconst uint32_t dp2m_qs_slot_gs[8][2] = {{");
    for [g, s] in qs_slot_gs {
        let _ = writeln!(c, "    {{ {g:#010X}u, {s:#010X}u }},");
    }
    let _ = writeln!(c, "}};");
    let _ = writeln!(c, "\nconst struct qs_copy_desc dp2m_qs_copies[{}] __attribute__((section(\".qsmenu.copies\"))) = {{", qs_copy_descs.len());
    for (id, off) in &qs_copy_descs {
        let _ = writeln!(c, "    {{ {id:#X}u, {off}u }},");
    }
    let _ = writeln!(c, "}};");
    let _ = writeln!(c, "\nconst struct qs_icon_pair dp2m_qs_icons[{}] __attribute__((section(\".qsmenu.copies\"))) = {{", qs_copy_icons.len());
    for (t, s) in &qs_copy_icons {
        let _ = writeln!(c, "    {{ {t}u, {s}u }},");
    }
    let _ = writeln!(c, "}};");

    // menus ship packed (pack_menu: ~5 KB vs ~18 KB of 32-byte rows on DP1M) & menus_unpack rebuilds the RAM
    // tables m_* at boot; readable rows stay behind as a comment for Generated::parse & the codegen tests
    let mut rows_total = 0;
    let mut map_entries: Vec<(u32, String)> = Vec::new();
    let mut menu_fns: Vec<String> = vec!["0".to_owned()];
    let mut packs = String::new();
    let mut ram = String::new();
    for (id, section, rows) in &menus {
        let name = if *id == 0 {
            section
                .trim_start_matches(".lv_text.menu.")
                .trim_start_matches(".applet.menu.")
                .trim_start_matches(".qsmenu.")
                .trim_start_matches(".menu.")
                .trim_start_matches(".data.")
                .to_owned()
        } else {
            format!("{id:x}")
        };
        let fp = |f: Fp, cast: &str| match f {
            Fp::Null => "0".to_owned(),
            Fp::Addr(a) => format!("{cast}({a:#010X})"),
            Fp::Sym(s) => s.to_owned(),
        };
        let _ = writeln!(c, "\n/* struct menu_row m_{name}[] = {{");
        for r in rows {
            let _ = writeln!(
                c,
                "    {{ {:#X}, {:#X}, {:#X}, {:#X}, {}, {}, {}, {} }},",
                r.w[0], r.w[1], r.w[2], r.w[3], r.w[4], fp(r.get, "G"), fp(r.set, "S"), fp(r.extra, "G")

            );
        }
        let _ = writeln!(c, "    {{ 0 }},\n}}; */");
        let bytes = pack_menu(rows, &mut menu_fns)?;
        let _ = writeln!(c, "static const uint8_t mp_{name}[] __attribute__((section(\"{section}.{name}\"))) = {{");
        for chunk in bytes.chunks(16) {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:#04X}")).collect();
            let _ = writeln!(c, "    {},", hex.join(", "));
        }
        let _ = writeln!(c, "}};");
        let _ = writeln!(ram, "DP2M_MENU_RAM(m_{name}, {});", rows.len() + 1);
        let _ = writeln!(packs, "    {{ m_{name}, mp_{name} }},");
        rows_total += rows.len() + 1;
        if *id != 0 {
            map_entries.push((*id, name));
        }
    }
    if menu_fns.len() > 256 {
        return Err(format!("menu_pack: {} menu functions exceed the 8-bit index", menu_fns.len()));
    }
    c.push('\n');
    c.push_str(&ram);
    let _ = writeln!(c, "\nconst void *const dp2m_menu_fn[] __attribute__((section(\".mbch1_rodata.menufn\"))) = {{");
    for f in &menu_fns {
        let _ = writeln!(c, "    (const void *){f},");
    }
    let _ = writeln!(c, "}};");
    let _ = writeln!(c, "\nconst struct menu_pack dp2m_menu_packs[] __attribute__((section(\".rec1_rodata.menupack\"))) = {{");
    c.push_str(&packs);
    let _ = writeln!(c, "    {{ 0, 0 }},\n}};");
    map_entries.sort_by_key(|(id, _)| *id);
    let mut map = String::from("\nconst struct menu_map dp2m_menus[] = {\n");
    for (id, name) in &map_entries {
        let _ = writeln!(map, "    {{ {id:#X}, 0, m_{name} }},");
    }
    let _ = writeln!(map, "    {{ 0, 0, 0 }},\n}};\nconst uint32_t dp2m_menu_count = {}u;", map_entries.len());
    c.push_str(&map);
    c.push('\n');
    c.push_str(&hooks);

    let stats = format!(
        "strings={} menus={} rows={} films={}/{} grids={}/{}",
        strs.len(),
        menus.len(),
        rows_total,
        FILMS.iter().filter(|f| cfg.film_enabled(f.slug)).count(),
        FILMS.len(),
        GRIDS.iter().filter(|g| cfg.grid_enabled(g.slug)).count(),
        GRIDS.len()
    );
    Ok(Generated { header: h, source: c, stats })
}

/// one menu -> the record `menus_unpack` decodes (format next to it in ui.c); symbols in get/set/extra are
/// interned into `fns` (`dp2m_menu_fn`, [0] = NULL) & referenced by 1-byte index
fn pack_menu(rows: &[Row], fns: &mut Vec<String>) -> Result<Vec<u8>, String> {
    #[derive(Clone, Copy, PartialEq)]
    enum V {
        Num(u32),
        Fn(usize),
    }
    let n = u8::try_from(rows.len()).map_err(|_| format!("menu_pack: {} rows exceed 255", rows.len()))?;
    let mut fn_index = |e: String| -> usize {
        fns.iter().position(|f| *f == e).unwrap_or_else(|| {
            fns.push(e);
            fns.len() - 1
        })
    };
    let mut cols: Vec<Vec<V>> = vec![Vec::new(); 8];
    for r in rows {
        for (f, &w) in r.w.iter().enumerate() {
            cols[f].push(V::Num(w));
        }
        for (f, p) in [r.get, r.set, r.extra].into_iter().enumerate() {
            cols[5 + f].push(match p {
                Fp::Null => V::Num(0),
                Fp::Addr(a) => V::Num(a),
                Fp::Sym(s) => V::Fn(fn_index(s.to_owned())),
            });
        }
    }
    // one symbol in a field -> the whole field goes through dp2m_menu_fn (stock addresses become G()/S() entries)
    for (f, col) in cols.iter_mut().enumerate().skip(5) {
        if col.iter().any(|v| matches!(v, V::Fn(_))) {
            let cast = if f == 6 { "S" } else { "G" };
            for v in col.iter_mut() {
                if let V::Num(a) = *v {
                    *v = V::Fn(if a == 0 { 0 } else { fn_index(format!("{cast}({a:#010X})")) });
                }
            }
        }
    }
    let width = |v: u32| (0..4u8).find(|&w| u64::from(v) < 1u64 << (8 * u32::from(w))).unwrap_or(4);
    let (mut desc, mut shm) = (0u32, 0u8);
    let mut consts = Vec::new();
    let mut fields: Vec<(u8, bool, Vec<V>)> = Vec::new();
    for (f, col) in cols.iter().enumerate() {
        let is_fn = matches!(col.first(), Some(V::Fn(_)));
        // shift16: numeric field w/ a zero low half in every row (sid, most flags) is stored >> 16
        let shift = !is_fn && col.iter().all(|v| matches!(v, V::Num(x) if x.trailing_zeros() >= 16)) && col.iter().any(|v| *v != V::Num(0));
        let vals: Vec<V> = col.iter().map(|&v| match v {
            V::Num(x) if shift => V::Num(x >> 16),
            other => other,
        }).collect();
        let code = if is_fn { 5 } else { vals.iter().map(|v| if let V::Num(x) = v { width(*x) } else { 1 }).max().unwrap_or(0) };
        let per_row = vals.windows(2).any(|w| w[0] != w[1]);
        desc |= (u32::from(code) | if per_row { 8 } else { 0 }) << (28 - 4 * f);
        if shift {
            shm |= 1 << f;
        }
        if !per_row {
            consts.push((code, vals.first().copied().unwrap_or(V::Num(0))));
        }
        fields.push((code, per_row, vals));
    }
    let put = |out: &mut Vec<u8>, code: u8, v: V| match v {
        V::Fn(i) => out.push(i as u8),
        V::Num(x) => out.extend_from_slice(&x.to_be_bytes()[4 - usize::from(code)..]),
    };
    let mut out = vec![n];
    out.extend_from_slice(&desc.to_be_bytes());
    out.push(shm);
    for (code, v) in consts {
        put(&mut out, code, v);
    }
    for k in 0..rows.len() {
        for (code, per_row, vals) in &fields {
            if *per_row {
                put(&mut out, *code, vals[k]);
            }
        }
    }
    Ok(out)
}

const NV_SETTINGS: &[(&str, &str, &str)] = &[
    ("color_paper", "nv_get_color_paper", "nv_set_color_paper"),
    ("bw_paper", "nv_get_bw_paper", "nv_set_bw_paper"),
    ("lut_slot", "nv_get_lut_slot", "nv_set_lut_slot"),
    ("duotone_pal", "nv_get_duotone_pal", "nv_set_duotone_pal"),
    ("engine", "nv_get_engine", "nv_set_engine"),
    ("grain", "nv_get_grain", "nv_set_grain"),
    ("halation", "nv_get_halation", "nv_set_halation"),
    ("fill", "nv_get_fill", "nv_set_fill"),
    ("minshutter", "nv_get_minshutter", "nv_set_minshutter"),
    ("diffusion", "nv_get_diffusion", "nv_set_diffusion"),
    ("quartz_date", "nv_get_quartz_date", "nv_set_quartz_date"),
    ("vignette", "nv_get_vignette", "nv_set_vignette"),
    ("long_exp_nr", "nv_get_long_exp_nr", "nv_set_long_exp_nr"),
    ("lens_dist", "nv_get_lens_dist", "nv_set_lens_dist"),
    ("shutter_type", "nv_get_shutter_type", "nv_set_shutter_type"),
    ("peakcol", "nv_get_peakcol", "nv_set_peakcol"),
    ("peaksens", "nv_get_peaksens", "nv_set_peaksens"),
    ("zebralvl", "nv_get_zebralvl", "nv_set_zebralvl"),
    ("saved_crop", "nv_get_saved_crop", "nv_set_saved_crop"),
    ("cm_effect", "nv_get_cm_effect", "nv_set_cm_effect"),
    ("exif_meta", "nv_get_exif_meta", "nv_set_exif_meta"),
    ("focus_ring", "nv_get_focus_ring", "nv_set_focus_ring"),
    ("mf_enlarge", "nv_get_mf_enlarge", "nv_set_mf_enlarge"),
    ("peak_mf_only", "nv_get_peak_mf_only", "nv_set_peak_mf_only"),
    ("mf_dof", "nv_get_mf_dof", "nv_set_mf_dof"),
    ("af_priority", "nv_get_af_priority", "nv_set_af_priority"),
    ("outer_frame", "nv_get_outer_frame", "nv_set_outer_frame"),
    ("zebra_col", "nv_get_zebra_col", "nv_set_zebra_col"),
    ("center_mark", "nv_get_center_mark", "nv_set_center_mark"),
    ("lcd_wake", "nv_get_lcd_wake", "nv_set_lcd_wake"),
    ("usb_mode", "nv_get_usb_mode", "nv_set_usb_mode"),
    ("none", "nv_get_none", "nv_set_none"),
];

/// String pool with suffix sharing: longest strings placed first, any string ending an already-placed string shares its tail
fn parse_zh_tsv() -> (std::collections::BTreeMap<&'static str, &'static str>, Vec<(u16, &'static str)>) {
    let mut map = std::collections::BTreeMap::new();
    let mut stock = Vec::new();
    let mut in_stock = false;
    for raw in include_str!("../../../../data/zh.tsv").lines() {
        let line = raw.trim();
        // comment = '#' w/o a tab; DuoTone names like "#1 Navy/Orange" are entries
        if line.is_empty() || (line.starts_with('#') && !line.contains('\t')) {
            continue;
        }
        if line == "[stock]" {
            in_stock = true;
            continue;
        }
        let Some((k, v)) = line.split_once('\t') else {
            panic!("malformed data/zh.tsv line: {line}");
        };
        if in_stock {
            stock.push((k.parse::<u16>().expect("stock sid u16"), v));
        } else {
            map.insert(k, v);
        }
    }
    (map, stock)
}

fn c_octal_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x20..=0x7E => out.push(char::from(b)),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out
}
fn suffix_pool<'a>(
    strs: impl Iterator<Item = &'a str>,
    what: &str,
    max_off: usize,
) -> Result<(Vec<&'a str>, Vec<u16>), String> {
    let strs: Vec<&str> = strs.collect();
    let mut order: Vec<usize> = (0..strs.len()).collect();
    order.sort_by(|&a, &b| strs[b].len().cmp(&strs[a].len()).then(a.cmp(&b)));
    let mut placed: Vec<(usize, &str)> = Vec::new();
    let mut offs = vec![0u16; strs.len()];
    let mut len = 0usize;
    for i in order {
        let s = strs[i];
        let off = if let Some(&(o, p)) = placed.iter().find(|(_, p)| p.ends_with(s)) {
            o + p.len() - s.len()
        } else {
            let start = len;
            placed.push((start, s));
            len += s.len() + 1;
            start
        };
        offs[i] = u16::try_from(off)
            .ok()
            .filter(|&o| usize::from(o) <= max_off)
            .ok_or_else(|| format!("{what} exceeds {max_off} B ({off} B)"))?;
    }
    Ok((placed.into_iter().map(|(_, s)| s).collect(), offs))
}

fn nv_get(nv: &str) -> &'static str {
    NV_SETTINGS.iter().find(|&&(k, _, _)| k == nv).unwrap_or_else(|| panic!("unknown NV setting: {nv}")).1
}

fn nv_set(nv: &str) -> &'static str {
    NV_SETTINGS.iter().find(|&&(k, _, _)| k == nv).unwrap_or_else(|| panic!("unknown NV setting: {nv}")).2
}

/// `[packed base, paper class, (off_base << 4) | auto_paper, mono]` per film
fn film_infos(pack: &FilmPack, cfg: &Config) -> Vec<[u8; 4]> {
    FILMS
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let sub = catalog::films_of(f.kind).position(|(j, _)| j == i).expect("film index in kind");
            let cls = match f.kind {
                FilmKind::Negative => 1,
                FilmKind::BwSilver => 2,
                FilmKind::SdLut => 3,
                FilmKind::Duotone => 4,
                _ => 0,
            };
            let (off_base, default) = if f.kind == FilmKind::Negative {
                let p = pack.neg_default_paper[sub];
                (p, if p == 5 { 6 } else { p }) // off uses stock neutral base; auto maps 2383 -> 2393
            } else {
                (0, 0)
            };
            let auto = cfg.film_paper(f.slug).unwrap_or(default);
            [catalog::packed_mode(i, 0), cls, (off_base << 4) | (auto & 7), f.kind.is_mono() as u8]
        })
        .collect()
}

type Look = ([i16; 9], [u8; 18], u8, u8);

struct LvLooks {
    looks: Vec<Look>,
    mcas: Vec<[i8; 72]>,
    bw_tints: [[i8; 2]; 8],
}

const LV_CMCM: u8 = 1;
const LV_MONO_Q7: u8 = 2;
const LV_KNOTS: u8 = 4;
const LV_MCAS: u8 = 8;
const LV_TINT: u8 = 16;

/// one look per packed mode 9..=232, plus quantized 12-sector MCAS and B&W paper tints
fn lv_looks(s3: &S3, lv_gamma_va: u32, pack: &FilmPack, bw_black_point: BwBlackPoint) -> Result<LvLooks, String> {
    let stock_lv = super::read(s3, lv_gamma_va, 1024);
    let fp = fp_profiles();
    let with = |cmcm: &[i16; 9], curve: &[u8; 4096], extra_flags: u8, aux: u8| -> Look {
        let (m, g) = norm_lv_cmcm(cmcm);
        (m, pack_lv_18_knots(curve, stock_lv, g), LV_CMCM | LV_KNOTS | extra_flags, aux)
    };
    let mut out: Vec<Look> = vec![([0; 9], [0; 18], 0, 0); (PACKED_MAX - FILM_MODE0 + 1) as usize];
    let at = |p: u8| (p - FILM_MODE0) as usize;

    let mut mcas: Vec<[i8; 72]> = Vec::with_capacity(1 + pack.color_recipes.len() + 4);
    mcas.push(pack_lv_mcas_q7(&pack.dp2q_to_mcas));
    for r in &pack.color_recipes {
        mcas.push(pack_lv_mcas_q7(&r.mck_srgb_q10));
    }
    let fp_mcas_base = mcas.len() as u8;
    for c in &fp.color[..4] {
        mcas.push(pack_lv_mcas_q7(c.mck_srgb_q10.as_ref().expect("fp color mck")));
    }

    let mut bw_tints = [[0i8; 2]; 8];
    for (p, slot) in bw_tints.iter_mut().enumerate() {
        let base = &pack.bw_recipes[p].toner_cb_cr;
        for k in 1..5usize {
            if pack.bw_recipes[k * 8 + p].toner_cb_cr != *base {
                return Err(format!("B&W paper {p} toner differs on stock {k}"));
            }
        }
        *slot = bw_paper_tint(base);
    }

    for (i, m) in pack.dp2q_cmcm_4.iter().enumerate() {
        out[at(FILM_MODE0 + i as u8)] = (*m, [0; 18], LV_CMCM, 0);
    }
    out[at(FILM_MODE0 + 4)] = (crate::m5::DP2Q_TEAL_ORANGE_CMCM_Q10, [0; 18], LV_CMCM | LV_MCAS, 0);
    for (i, &(r, g, b)) in catalog::MONO_FILTER_Q7.iter().enumerate() {
        let (fi, _) = catalog::films_of(FilmKind::OpticalMono).nth(i).expect("optical mono film");
        out[at(catalog::packed_mode(fi, 0))] = ([r, g, b, r, g, b, r, g, b], [0; 18], LV_MONO_Q7, 0);
    }
    for (k, (fi, _)) in catalog::films_of(FilmKind::Reversal).enumerate() {
        let r = &pack.color_recipes[k];
        let mcas_idx = (1 + k) as u8;
        out[at(catalog::packed_mode(fi, 0))] = with(&r.cmcm_q10, &r.lut_srgb_raw, LV_MCAS, mcas_idx);
    }
    for (k, (fi, _)) in catalog::films_of(FilmKind::Negative).enumerate() {
        for p in 0..8u8 {
            let rec_idx = 4 + k * 8 + p as usize;
            let r = &pack.color_recipes[rec_idx];
            let mcas_idx = (1 + rec_idx) as u8;
            out[at(catalog::packed_mode(fi, p))] = with(&r.cmcm_q10, &r.lut_srgb_raw, LV_MCAS, mcas_idx);
        }
    }
    // same srgb tone lut as the m5 capture so the lv black floor tracks :bw-black-point
    let bw_bpc = bw_black_point == BwBlackPoint::Display;
    for (k, (fi, _)) in catalog::films_of(FilmKind::BwSilver).enumerate() {
        for p in 0..8u8 {
            let r = &pack.bw_recipes[k * 8 + p as usize];
            let has_tint = bw_tints[p as usize][0] != 0 || bw_tints[p as usize][1] != 0;
            let extra = if has_tint { LV_TINT } else { 0 };
            let (lut_s, _) = resolve_bw_luts(r, bw_bpc);
            out[at(catalog::packed_mode(fi, p))] = with(&r.cmcm_q10, &lut_s, extra, if has_tint { p } else { 0 });
        }
    }
    // paperless flat viewfinder previews for Flat Scan (9) & Raw Negative (10): modes 199..=219
    let flat_lut = build_flat_neg_lut_srgb();
    for (k, (fi, _)) in catalog::films_of(FilmKind::Negative).enumerate() {
        let recs = &pack.color_recipes[4 + k * 8..4 + (k + 1) * 8];
        let cmcm = build_flat_neg_cmcm(recs);
        out[at(catalog::packed_flat_mode(fi).expect("flat mode for film"))] = with(&cmcm, &flat_lut, 0, 0);
    }
    for (k, (fi, _)) in catalog::films_of(FilmKind::BwSilver).enumerate() {
        let r = &pack.bw_recipes[k * 8];
        out[at(catalog::packed_flat_mode(fi).expect("flat mode for film"))] = with(&r.cmcm_q10, &flat_lut, 0, 0);
    }
    // Sigma fp & BF color looks (220..=224) and DuoTone palettes (225..=232)
    for (k, c) in fp.color.iter().enumerate() {
        let (extra, aux) = if c.mck_srgb_q10.is_some() {
            (LV_MCAS, fp_mcas_base + k as u8)
        } else {
            (0, 0)
        };
        out[at(PACKED_FP0 + k as u8)] = with(&c.cmcm_q10, &c.lut_srgb_raw, extra, aux);
    }
    for (k, d) in fp.duotone.iter().enumerate() {
        out[at(PACKED_DUOTONE0 + k as u8)] = with(&d.cmcm_q10, &d.lut_srgb_raw, 0, 0);
    }
    // True Mono (233): pure top-layer Foveon photodiode B&W (direct Q7 [0, 0, 128])
    out[at(PACKED_TRUE_MONO)] = ([0, 0, 128, 0, 0, 128, 0, 0, 128], [0; 18], LV_MONO_Q7, 0);
    for (i, l) in out.iter().enumerate() {
        if l.2 & LV_KNOTS != 0 && !l.1.windows(2).all(|w| w[0] <= w[1]) {
            return Err(format!("non-monotonic LV knots for packed mode {}", i + FILM_MODE0 as usize));
        }
    }
    Ok(LvLooks { looks: out, mcas, bw_tints })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_cfg(name: &str, src: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("dp2m-cg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{name}.fnl"));
        std::fs::write(&p, src).unwrap();
        let cfg = Config::load(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        cfg
    }

    fn menu_values(source: &str, name: &str) -> Vec<u8> {
        dp2m_emu::verify::Generated::parse(source).unwrap().menus[name]
            .iter().map(|row| row[4].parse().unwrap()).collect()
    }

    #[test]
    fn zh_tsv_keeps_hash_prefixed_entries() {
        let (map, stock) = parse_zh_tsv();
        assert_eq!(map.get("#1 Navy/Orange"), Some(&"#1 藏青/橙"));
        assert_eq!(map.get("#9 Midnight/Pink"), Some(&"#9 午夜蓝/粉"));
        assert!(!map.keys().any(|k| k.starts_with("# ")), "header comments must not become entries");
        assert_eq!(stock.len(), 5);
    }

    #[test]
    fn codegen_default_catalog_and_configured_subsets() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("stock DP2MV105.bin");
        let model = dp2m_emu::image::CameraModel::Dp2m;
        let spec = ModelSpec::for_model(model);
        let s3 = &fw[model.s3_off() + super::super::S3_IN_C78..model.s3_off() + super::super::C78_LEN];
        let pack = FilmPack::load(&root.join("data/filmpack.bin")).expect("filmpack.bin");

        let cfg_all = Config::load(&root.join("dp2m.example.fnl")).expect("load the default build config");
        let n_films = crate::catalog::FILMS.len();
        let gen_all = generate(s3, spec, &pack, &cfg_all).expect("codegen full film catalog");
        let want_stats = format!("films={n_films}/{n_films} grids=1/1");
        assert!(gen_all.stats.contains(&want_stats), "stats={}", gen_all.stats);
        assert!(cfg_all.m6m.eos_tether, "example config must enable eos-tether by default");
        let parsed_all = dp2m_emu::verify::Generated::parse(&gen_all.source).unwrap();
        assert_eq!(parsed_all.menus["m_f"][0][7], "cm_filter_screen_open", "Shoot P2 Color Mode opens integrated Color Mode screen");
        assert_eq!(parsed_all.menus["m_15"].len(), 6, "Setup P2 must have 6 rows (File Name, File Numbering, Extended EXIF, Image Processing, Lens & Shutter, Display & Power)");
        assert_eq!(parsed_all.menus["m_15"][2][0], format!("{MENU_EXIF_META:#X}"));
        assert_eq!(parsed_all.menus["m_15"][3][7], "iq_screen_open");
        assert_eq!(parsed_all.menus["m_15"][4][7], "lens_shutter_screen_open");
        assert_eq!(parsed_all.menus["m_15"][5][7], "disp_power_screen_open");
        assert_eq!(parsed_all.menus["m_13d"].len(), 5, "Display & Power (0x13D) must have LCD Brightness, LCD Off, Auto Power Off, Pocket Lock, QS Caption");
        assert_eq!(parsed_all.menus["m_13d"][3][0], format!("{MENU_POCKET_LOCK:#X}"));
        assert_eq!(parsed_all.menus["m_13d"][4][0], format!("{MENU_QS_CAPTION:#X}"));
        assert_eq!(parsed_all.menus["m_10"].len(), 6, "Shoot P4 must have 5 stock rows + Match LV Mask under Grid Segment Display");
        assert_eq!(parsed_all.menus["m_10"][2][7], "overlay_screen_open");
        assert_eq!(parsed_all.menus["m_10"][3][0], format!("{MENU_SAVED_CROP:#X}"));
        assert_eq!(parsed_all.menus["m_11"].len(), 6, "Shoot P5 must have 5 stock rows (incl. Speed Priority AF) + Focus Settings");
        assert_eq!(parsed_all.menus["m_11"][5][7], "focus_screen_open");
        assert!(!parsed_all.menus.contains_key("m_13"), "Play P2 must stay stock (unpatched)");
        assert_eq!(parsed_all.menus["m_14"].len(), 6, "Setup P1 must include Live View, LCD Wake Delay, USB Mode");
        assert_eq!(parsed_all.menus["m_14"][3][7], "lv_settings_screen_open");
        assert_eq!(parsed_all.menus["m_14"][4][0], format!("{MENU_LCD_WAKE:#X}"));
        assert_eq!(parsed_all.menus["m_18c"].len(), 6, "Live View (0x18C) must have 6 overlay config rows");
        assert_eq!(parsed_all.menus["m_175"].len(), 9, "Image Processing must have 9 rows (DR+ Knee / Shoulder / Highlight Limit after DR)");
        assert_eq!(parsed_all.menus["m_175"].last().expect("iq rows")[0], format!("{MENU_X3F_COMPAT:#X}"));
        assert_eq!(parsed_all.menus["m_140"].len(), 5, "MENU_LENS_SHUTTER must have 5 rows (no Long Exp Timer)");
        assert_eq!(parsed_all.menus["m_135"].len(), 6, "Grid Segment Display submenu must have 6 overlay rows");
        assert_eq!(parsed_all.menus["m_190"].len(), 3, "QS Caption must offer Below Cross / Lower Left / Upper Left");
        assert_eq!(parsed_all.menus["m_17"].len(), 6, "Setup P4 must have 5 rows + DOOM");
        assert_eq!(parsed_all.menus["m_17"][5][7], "doom_open");
        assert_eq!(parsed_all.menus["m_186"].len(), 7, "MENU_ASPECT must hold Off + 6 aspect masks");
        assert_eq!(parsed_all.menus["m_187"].len(), 2, "MENU_LEVEL must hold Off/On");
        assert_eq!(parsed_all.menus["m_188"].len(), 5, "MENU_EXPOSURE_HUD must hold Off + 4 exposure assists");
        assert_eq!(parsed_all.menus["m_13a"].len(), 3, "default USB Mode must include MSC/PTP/EOS");
        assert!(!parsed_all.menus.contains_key("m_180"), "MENU_BW_FILTER must be retired");
        assert!(!parsed_all.menus.contains_key("m_174"), "MENU_RGB_LUT must be retired");
        assert!(!parsed_all.menus.contains_key("m_176"), "MENU_TCA must be retired");
        let mut all_values = vec![3, 4, 5, 6, 7, 8, 2, 1];
        all_values.extend(FILM_MODE0..FILM_MODE0 + FILMS.len() as u8);
        assert_eq!(menu_values(&gen_all.source, "m_9"), all_values);
        let gen_rust_default = generate(s3, spec, &pack, &Config::default()).expect("codegen Rust fallback");
        assert_eq!(menu_values(&gen_rust_default.source, "m_9"), all_values);
        let work = std::env::temp_dir().join(format!("dp2m-m6m40-{}", std::process::id()));
        let c78 = super::super::build_m6m(&fw, &pack, &root.join("firmware/m6m"), &work, &cfg_all)
            .expect("link all 43 films + 14 grids within M6M payload regions");
        assert_eq!(c78.len(), super::super::C78_LEN);
        let _ = std::fs::remove_dir_all(&work);

        let cfg_no_eos = load_cfg("no-eos", "{:m6m {:eos-tether false}}");
        assert!(!cfg_no_eos.m6m.eos_tether);
        let gen_no_eos = generate(s3, spec, &pack, &cfg_no_eos).expect("codegen without eos-tether");
        let parsed_no_eos = dp2m_emu::verify::Generated::parse(&gen_no_eos.source).unwrap();
        assert_eq!(parsed_no_eos.menus["m_13a"].len(), 2, "USB Mode without eos-tether must have MSC/PTP only");

        let cfg_sub = load_cfg(
            "sub",
            "{:films {:mono-red-25 false :rollei-retro-80s {:enabled false}}
              :m6m {:grids {:diagonal false}}}",
        );
        let gen_sub = generate(s3, spec, &pack, &cfg_sub).expect("codegen subset films and grids");
        assert!(gen_sub.stats.contains("films=40/42 grids=0/1"), "stats={}", gen_sub.stats);
        all_values.retain(|v| !matches!(v, 23 | 49));
        assert_eq!(menu_values(&gen_sub.source, "m_9"), all_values);
        let grids = menu_values(&gen_sub.source, "m_37");
        assert!(!grids.contains(&7));
    }

    #[test]
    fn lv_bw_black_point_matches_m5_capture_floor() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("stock DP2MV105.bin");
        let model = dp2m_emu::image::CameraModel::Dp2m;
        let spec = ModelSpec::for_model(model);
        let s3 = &fw[model.s3_off() + super::super::S3_IN_C78..model.s3_off() + super::super::C78_LEN];
        let pack = FilmPack::load(&root.join("data/filmpack.bin")).expect("filmpack.bin");
        let display = lv_looks(s3, spec.menus.lv_gamma, &pack, BwBlackPoint::Display).unwrap();
        let print = lv_looks(s3, spec.menus.lv_gamma, &pack, BwBlackPoint::Print).unwrap();
        let at = |p: u8| (p - FILM_MODE0) as usize;
        for (k, r) in pack.bw_recipes.iter().enumerate() {
            let p = PACKED_BW0 + k as u8;
            let (d, q) = (&display.looks[at(p)].1, &print.looks[at(p)].1);
            assert_eq!(d[0], 0, "bw_{k} display lv black knot");
            assert_eq!(q[0], r.lut_srgb_raw[0], "bw_{k} print lv black knot");
            assert_eq!((d[17], q[17]), (q[17], r.lut_srgb_raw[4095].min(q[17])), "bw_{k} lv white knot moved");
        }
        assert_eq!(print.looks[at(PACKED_BW0)].1[0], 29, "Tri-X 400 Neutral Fiber print floor");
        // only the 40 B&W silver looks depend on the black point
        for (i, (d, q)) in display.looks.iter().zip(&print.looks).enumerate() {
            if !(at(PACKED_BW0)..at(PACKED_BW0) + 40).contains(&i) {
                assert_eq!(d, q, "packed {} changed with bw-black-point", i + FILM_MODE0 as usize);
            }
        }
    }
}
