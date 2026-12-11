//! m5 capture benchmarks & numerical quality metrics

use super::verify::{
    run_driver, run_driver_with_scratch, run_engine, run_post, Ycc, COLOR_TEST_MODE, SCRATCH_BASE,
    SCRATCH_LEN, SCRATCH_STRENGTH,
};
use super::{pack_lut1d_512, unpack_lut1d_512, va_off};
use crate::catalog::{PACKED_BW0, PACKED_BW_FLAT0, PACKED_DUOTONE0, PACKED_NEG_FLAT0};
use crate::config::BwBlackPoint;
use crate::fp::fp_profiles;
use crate::pack::{
    build_flat_neg_lut_argb, build_flat_neg_lut_srgb, calibrate_lut_dp2m, resolve_bw_luts, FilmPack,
};

/// full-res Merrill capture pairs: (4704 * 3136) / 2 = 7,375,872 pixel-pairs
pub const FULL_RES_PAIRS: f64 = (4704.0 * 3136.0) / 2.0;

#[derive(Clone, Debug)]
pub struct Lut1dErrorStats {
    pub lut_count: usize,
    pub total_entries: usize,
    pub max_lsb_err: u8,
    pub rms_lsb_err: f64,
    pub nonzero_err_pct: f64,
    pub worst_lut_name: String,
}

#[derive(Clone, Debug)]
pub struct SeamStats {
    pub label: &'static str,
    pub y_ratio_8x8: f64,
    pub y_ratio_16x16: f64,
    pub cb_ratio_16x16: f64,
    pub cr_ratio_8x8: f64,
    pub cr_ratio_16x16: f64,
    pub y_max_edge_step_16: u8,
    pub cr_max_edge_step_16: u8,
    pub max_cb_dev: u8,
    pub max_cr_dev: u8,
}

#[derive(Clone, Debug)]
pub struct M5BenchRow {
    pub label: &'static str,
    pub driver_insns: u64,
    pub insns_per_pair: f64,
    pub sram_per_pair: f64,
    pub sdram_per_pair: f64,
    pub rom_per_pair: f64,
    pub full_res_m_insns: f64,
}

/// measure exact 1D LUT quantization error of 512 B packed format vs exact 4096 B across all recipes
pub fn measure_lut1d_packing_error(stock_s2: &[u8], pack: &FilmPack) -> Lut1dErrorStats {
    let stock_std = &stock_s2[va_off(0x0054_CC94)..va_off(0x0054_CC94) + 4096];

    let mut lut_count = 0usize;
    let mut total_entries = 0usize;
    let mut max_err = 0u8;
    let mut sq_sum = 0u64;
    let mut nz_count = 0usize;
    let mut worst_name = String::new();

    let mut check = |name: String, exact: &[u8]| {
        let packed = pack_lut1d_512(exact);
        let expanded = unpack_lut1d_512(&packed);
        lut_count += 1;
        total_entries += 4096;
        for i in 0..4096 {
            let d = exact[i].abs_diff(expanded[i]);
            if d > 0 {
                nz_count += 1;
                sq_sum += u64::from(d) * u64::from(d);
            }
            if d > max_err {
                max_err = d;
                worst_name = format!("{name}[{i}]");
            }
        }
    };

    for (i, r) in pack.color_recipes.iter().enumerate() {
        check(format!("color_{i}_srgb"), &calibrate_lut_dp2m(&r.lut_srgb_raw, stock_std));
        check(format!("color_{i}_argb"), &calibrate_lut_dp2m(&r.lut_argb_raw, stock_std));
    }
    let bw_bpc = BwBlackPoint::default() == BwBlackPoint::Display;
    for (i, r) in pack.bw_recipes.iter().enumerate() {
        let (s, a) = resolve_bw_luts(r, bw_bpc);
        check(format!("bw_{i}_srgb"), &calibrate_lut_dp2m(&s, stock_std));
        check(format!("bw_{i}_argb"), &calibrate_lut_dp2m(&a, stock_std));
    }
    check("flat_neg_srgb".into(), &calibrate_lut_dp2m(&build_flat_neg_lut_srgb(), stock_std));
    check("flat_neg_argb".into(), &calibrate_lut_dp2m(&build_flat_neg_lut_argb(), stock_std));
    let fp = fp_profiles();
    for (i, c) in fp.color.iter().enumerate() {
        check(format!("fp_color_{i}_srgb"), &calibrate_lut_dp2m(&c.lut_srgb_raw, stock_std));
        check(format!("fp_color_{i}_argb"), &calibrate_lut_dp2m(&c.lut_argb_raw, stock_std));
    }
    for (i, d) in fp.duotone.iter().enumerate() {
        check(format!("duotone_{i}_srgb"), &calibrate_lut_dp2m(&d.lut_srgb_raw, stock_std));
        check(format!("duotone_{i}_argb"), &calibrate_lut_dp2m(&d.lut_argb_raw, stock_std));
    }

    Lut1dErrorStats {
        lut_count,
        total_entries,
        max_lsb_err: max_err,
        rms_lsb_err: (sq_sum as f64 / total_entries.max(1) as f64).sqrt(),
        nonzero_err_pct: 100.0 * (nz_count as f64) / (total_entries.max(1) as f64),
        worst_lut_name: worst_name,
    }
}

/// smooth highlight-gradient + bright-disc frame (zero pre-existing block boundaries) for scatter seam testing
fn synth_halation_gradient(w: u32, h: u32) -> Ycc {
    let mut y = vec![0u8; (w * h) as usize];
    let cb = vec![128u8; (w / 2 * h) as usize];
    let cr = vec![128u8; (w / 2 * h) as usize];
    let (cx, cy) = (w as f64 * 0.5, h as f64 * 0.5);
    for r in 0..h {
        for x in 0..w {
            let dist = (x as f64 - cx).hypot(r as f64 - cy);
            let bg = 28.0 + 40.0 * (x as f64 / w as f64) + 20.0 * (r as f64 / h as f64);
            let disc = if dist <= 18.0 { 255.0 } else { 255.0 * (-(dist - 18.0) / 14.0).exp() };
            y[(r * w + x) as usize] = bg.max(disc).clamp(0.0, 255.0).round() as u8;
        }
    }
    Ycc { w, h, p: [y, cb, cr] }
}

/// compute mean step ratio & max edge step across `blk`-aligned boundaries vs interior adjacent pixels
fn block_edge_ratio(plane: &[u8], w: usize, h: usize, blk: usize) -> (f64, u8) {
    let (mut edge_sum, mut edge_n, mut int_sum, mut int_n, mut max_edge) = (0u64, 0u64, 0u64, 0u64, 0u8);
    for r in 2..h.saturating_sub(2) {
        let row = &plane[r * w..(r + 1) * w];
        for x in 2..w.saturating_sub(2) {
            let dh = row[x].abs_diff(row[x - 1]);
            if x % blk == 0 {
                edge_sum += u64::from(dh);
                edge_n += 1;
                max_edge = max_edge.max(dh);
            } else {
                int_sum += u64::from(dh);
                int_n += 1;
            }
            let dv = plane[r * w + x].abs_diff(plane[(r - 1) * w + x]);
            if r % blk == 0 {
                edge_sum += u64::from(dv);
                edge_n += 1;
                max_edge = max_edge.max(dv);
            } else {
                int_sum += u64::from(dv);
                int_n += 1;
            }
        }
    }
    let mean_edge = edge_sum as f64 / edge_n.max(1) as f64;
    let mean_int = int_sum as f64 / int_n.max(1) as f64;
    (if mean_int < 1e-6 { 1.0 } else { mean_edge / mean_int }, max_edge)
}

/// measure 8x8 & 16x16 MCU block-boundary discontinuity across halation & GR HDF scatter modes
pub fn measure_scatter_seams(firm: &[u8]) -> Result<Vec<SeamStats>, String> {
    let img = synth_halation_gradient(256, 128);
    let cases = [
        ("Halation Auto", (4 << 2) | 1),
        ("Halation High", (3 << 13) | (4 << 2) | 1),
        ("GR HDF 1/4", (2 << 19) | 1),
        ("GR HDF 1/2", (3 << 19) | 1),
        ("Halation Auto + GR HDF 1/4", (2 << 19) | (4 << 2) | 1),
    ];
    let mut out = Vec::with_capacity(cases.len());
    for (label, p1d) in cases {
        let shot = run_driver(firm, COLOR_TEST_MODE, p1d, &img, None, true)?;
        let res = shot.out.ok_or("scatter driver did not produce output")?;
        let (y8, _) = block_edge_ratio(&res.p[0], 256, 128, 8);
        let (y16, y_max16) = block_edge_ratio(&res.p[0], 256, 128, 16);
        let (cb16, _) = block_edge_ratio(&res.p[1], 128, 128, 8);
        let (cr8, _) = block_edge_ratio(&res.p[2], 128, 128, 4);
        let (cr16, cr_max16) = block_edge_ratio(&res.p[2], 128, 128, 8);
        out.push(SeamStats {
            label,
            y_ratio_8x8: y8,
            y_ratio_16x16: y16,
            cb_ratio_16x16: cb16,
            cr_ratio_8x8: cr8,
            cr_ratio_16x16: cr16,
            y_max_edge_step_16: y_max16,
            cr_max_edge_step_16: cr_max16,
            max_cb_dev: res.p[1].iter().map(|&v| v.abs_diff(128)).max().unwrap_or(0),
            max_cr_dev: res.p[2].iter().map(|&v| v.abs_diff(128)).max().unwrap_or(0),
        });
    }
    Ok(out)
}

/// benchmark FR80 capture pipelines on 256x128 synthetic frame
pub fn bench_m5_captures(firm: &[u8]) -> Result<Vec<M5BenchRow>, String> {
    let img = Ycc::synth(256, 128);
    let pairs = (img.w as f64 * img.h as f64) / 2.0;

    let cases: &[(&str, u32, u32, u32)] = &[
        ("Standard (stock HW)", 3, 1, 0),
        ("Film HW (no FX)", COLOR_TEST_MODE, 1, 0),
        ("B&W Silver Toner", u32::from(PACKED_BW0) + 1, 1, 0),
        ("Film + Grain (Auto)", COLOR_TEST_MODE, (2 << 2) | 1, 0),
        ("Film + Halation (Auto)", COLOR_TEST_MODE, (4 << 2) | 1, 0),
        ("GR HDF 1/4 (Standalone)", COLOR_TEST_MODE, (2 << 19) | 1, 0),
        ("Halation + GR HDF 1/4", COLOR_TEST_MODE, (2 << 19) | (4 << 2) | 1, 0),
        ("GR HDF 1/4 + Grain", COLOR_TEST_MODE, (2 << 19) | (2 << 2) | 1, 0),
        ("Film + Halo + Grain (HW)", COLOR_TEST_MODE, (6 << 2) | 1, 0),
        ("3D Spectral Slow (fx=1)", COLOR_TEST_MODE, (1 << 2) | 1, 0),
        ("3D + Halo + Grain (fx=7)", COLOR_TEST_MODE, (7 << 2) | 1, 0),
        ("3D + Halo + Grain + Fill", COLOR_TEST_MODE, (1 << 5) | (7 << 2) | 1, 0),
        ("Raw Negative (C-41)", u32::from(PACKED_NEG_FLAT0), (1 << 7) | (1 << 2) | 1, 0),
        ("Raw Negative (B&W)", u32::from(PACKED_BW_FLAT0), (1 << 7) | (1 << 2) | 1, 0),
        ("Stock Sepia + Eff +5", 1, 1, 5),
        ("Color Effect +5 (3D)", COLOR_TEST_MODE, (1 << 2) | 1, 5),
        ("DuoTone #1 +5", u32::from(PACKED_DUOTONE0), 1, 5),
        ("DuoTone #1 + Grain", u32::from(PACKED_DUOTONE0), (2 << 2) | 1, 0),
    ];

    let mut rows = Vec::with_capacity(cases.len());
    for &(label, cm, p1d, strength) in cases {
        let mut sc = vec![0u8; SCRATCH_LEN];
        let str_off = (SCRATCH_STRENGTH - SCRATCH_BASE) as usize;
        sc[str_off..str_off + 4].copy_from_slice(&strength.to_be_bytes());
        let drv = run_driver_with_scratch(firm, cm, p1d, &img, None, false, Some(&sc)).map_err(|e| format!("{label} drv: {e}"))?;
        let (mut eng_insns, mut sdram, mut rom, mut sram) = (0u64, 0u64, 0u64, 0u64);
        if let Some(call) = &drv.call {
            let (_, steps, mem) = run_engine(firm, call, &img).map_err(|e| format!("{label} eng: {e}"))?;
            eng_insns += steps;
            sdram += mem[0];
            rom += mem[1];
            sram += mem[2];
        }
        if let Some(post) = &drv.post {
            let (_, steps, mem) = run_post(firm, post, &img).map_err(|e| format!("{label} post: {e}"))?;
            eng_insns += steps;
            sdram += mem[0];
            rom += mem[1];
            sram += mem[2];
        }
        let ipp = eng_insns as f64 / pairs;
        let has_pass = drv.call.is_some() || drv.post.is_some();
        let full_res_m = (ipp * FULL_RES_PAIRS + 772_506.0 * f64::from(u8::from(has_pass))) / 1e6;
        rows.push(M5BenchRow {
            label,
            driver_insns: drv.steps,
            insns_per_pair: ipp,
            sram_per_pair: sram as f64 / pairs,
            sdram_per_pair: sdram as f64 / pairs,
            rom_per_pair: rom as f64 / pairs,
            full_res_m_insns: full_res_m,
        });
    }
    Ok(rows)
}
