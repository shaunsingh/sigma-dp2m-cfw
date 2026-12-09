//! m5 updater simulation & capture benchmarks

use std::collections::HashMap;
use std::path::Path;

use dp2m_emu::fr80;

use super::verify::{
    run_driver, run_driver_with_scratch, run_engine, run_post, verify_m5, Ycc, COLOR_TEST_MODE, SCRATCH_BASE,
    SCRATCH_LEN, SCRATCH_STRENGTH,
};
use super::{
    m5_checksum, pack_lut1d_512, stored_checksum, unpack_lut1d_512, va_off, CHECKSUM_START, FP_MODE_COUNT,
    NEG_FLAT_COUNT, NOR_END_OFF, S2_LEN, VA_BANK_A_START, VA_BANK_A_USED_END, VA_NOR_END,
    VA_GRAIN_FAST, VA_GRAIN_FAST_END, VA_SCATTER_FAST, VA_SCATTER_FAST_END, VA_YCC_END, VA_YCC_SUB,
};
use crate::catalog::{PACKED_BW0, PACKED_BW_FLAT0, PACKED_DUOTONE0, PACKED_NEG_FLAT0};
use crate::config::BwBlackPoint;
use crate::fp::fp_profiles;
use crate::pack::{
    build_flat_neg_lut_argb, build_flat_neg_lut_srgb, calibrate_lut_dp2m, resolve_bw_luts, FilmPack,
};

/// stock M5Slave updater "Overwrite Normal Camfile" (0x0049_580A) preserves VA 0x0010_0000..0x0048_0000
pub const M5_UPDATER_KEEP_START: u32 = 0x0010_0000;
pub const M5_UPDATER_KEEP_END: u32 = 0x0048_0000;
pub const M5_BANK_B_START: u32 = 0x0038_0000;
pub const M5_BANK_B_END: u32 = 0x0048_0000;

/// full-res Merrill capture pairs: (4704 * 3136) / 2 = 7,375,872 pixel-pairs
pub const FULL_RES_PAIRS: f64 = (4704.0 * 3136.0) / 2.0;

#[derive(Clone, Debug)]
pub struct M5FlashStats {
    pub bank_a_used: u32,
    pub bank_a_limit: u32,
    pub bank_a_free: u32,
    pub bank_b_diff_bytes: usize,
    pub updater_keep_diff_bytes: usize,
    pub tail_diff_bytes: usize,
    pub checksum_ok: bool,
}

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
pub struct HalationSeamStats {
    pub label: &'static str,
    pub y_ratio_8x8: f64,
    pub y_ratio_16x16: f64,
    pub cr_ratio_8x8: f64,
    pub cr_ratio_16x16: f64,
    pub y_max_edge_step_16: u8,
    pub cr_max_edge_step_16: u8,
}

#[derive(Debug, Clone)]
pub struct HdfSeamStats {
    pub label: &'static str,
    pub y_ratio_8x8: f64,
    pub y_ratio_16x16: f64,
    pub cb_ratio_16x16: f64,
    pub cr_ratio_16x16: f64,
    pub y_max_edge_step_16: u8,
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

#[derive(Clone, Debug)]
pub struct M5BenchSuite {
    pub rows: Vec<M5BenchRow>,
    pub prof_fx6: Vec<Fr80Hotspot>,
    pub prof_fx7: Vec<Fr80Hotspot>,
}

#[derive(Clone, Debug)]
pub struct Fr80Hotspot {
    pub label: String,
    pub va: u32,
    pub insns_per_pair: f64,
    pub pct: f64,
}

/// simulate physical M5Slave stock updater (0x0049_580A): stock 0x0010_0000..0x0048_0000 survives untouched
pub fn simulate_m5_stock_updater(built_s2: &[u8], stock_s2: &[u8]) -> Vec<u8> {
    assert_eq!(built_s2.len(), S2_LEN);
    assert_eq!(stock_s2.len(), S2_LEN);
    let mut flashed = built_s2.to_vec();
    let lo = va_off(M5_UPDATER_KEEP_START);
    let hi = va_off(M5_UPDATER_KEEP_END);
    flashed[lo..hi].copy_from_slice(&stock_s2[lo..hi]);
    flashed
}

/// audit Bank A usage, Bank B zero-diff, updater-preserved range, tail invariance, and checksum
pub fn m5_flash_stats(built_s2: &[u8], stock_s2: &[u8]) -> M5FlashStats {
    let bank_a_limit = VA_NOR_END - VA_BANK_A_START;
    let bank_a_used = VA_BANK_A_USED_END - VA_BANK_A_START;
    let bank_a_free = VA_NOR_END.saturating_sub(VA_BANK_A_USED_END);

    let diff_count = |lo: usize, hi: usize| -> usize {
        built_s2[lo..hi]
            .iter()
            .zip(&stock_s2[lo..hi])
            .filter(|(a, b)| a != b)
            .count()
    };

    let bank_b_diff_bytes = diff_count(va_off(M5_BANK_B_START), va_off(M5_BANK_B_END));
    let updater_keep_diff_bytes = diff_count(va_off(M5_UPDATER_KEEP_START), va_off(M5_UPDATER_KEEP_END));
    let tail_diff_bytes = diff_count(NOR_END_OFF, S2_LEN);
    let checksum_ok = built_s2.len() >= CHECKSUM_START && stored_checksum(built_s2) == m5_checksum(built_s2);

    M5FlashStats {
        bank_a_used,
        bank_a_limit,
        bank_a_free,
        bank_b_diff_bytes,
        updater_keep_diff_bytes,
        tail_diff_bytes,
        checksum_ok,
    }
}

/// verify built Firm.bin after simulated stock M5Slave updater flash
pub fn verify_m5_post_stock_updater(built_s2: &[u8], stock_s2: &[u8]) -> Result<M5FlashStats, String> {
    let stats = m5_flash_stats(built_s2, stock_s2);
    if stats.bank_b_diff_bytes != 0 {
        return Err(format!("Bank B (0x380000..0x480000) modified by {} bytes", stats.bank_b_diff_bytes));
    }
    if stats.updater_keep_diff_bytes != 0 {
        return Err(format!(
            "M5 updater-preserved range (0x100000..0x480000) modified by {} bytes",
            stats.updater_keep_diff_bytes
        ));
    }
    if stats.tail_diff_bytes != 0 {
        return Err(format!("M5 tail >= 0x800000 modified by {} bytes", stats.tail_diff_bytes));
    }
    if !stats.checksum_ok {
        return Err("M5 checksum mismatch".into());
    }
    let post_flash = simulate_m5_stock_updater(built_s2, stock_s2);
    if post_flash != built_s2 {
        return Err("post-updater Firm.bin diverged from built Firm.bin".into());
    }
    verify_m5(&post_flash)?;
    Ok(stats)
}

/// measure exact 1D LUT quantization error of 512 B packed format vs exact 4096 B across all recipes
pub fn measure_lut1d_packing_error(stock_s2: &[u8], pack: &FilmPack) -> Lut1dErrorStats {
    let stock_std = &stock_s2[va_off(0x0054_CC94)..va_off(0x0054_CC94) + 4096];
    let stock_bw = &stock_s2[va_off(0x0055_2C94)..va_off(0x0055_2C94) + 4096];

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
    let flat_s = calibrate_lut_dp2m(&build_flat_neg_lut_srgb(), stock_std);
    let flat_a = calibrate_lut_dp2m(&build_flat_neg_lut_argb(), stock_std);
    check("flat_neg_srgb".into(), &flat_s);
    check("flat_neg_argb".into(), &flat_a);
    let _ = (stock_bw, NEG_FLAT_COUNT);
    let fp = fp_profiles();
    for (i, c) in fp.color.iter().enumerate() {
        check(format!("fp_color_{i}_srgb"), &calibrate_lut_dp2m(&c.lut_srgb_raw, stock_std));
        check(format!("fp_color_{i}_argb"), &calibrate_lut_dp2m(&c.lut_argb_raw, stock_std));
    }
    for (i, d) in fp.duotone.iter().enumerate() {
        check(format!("duotone_{i}_srgb"), &calibrate_lut_dp2m(&d.lut_srgb_raw, stock_std));
        check(format!("duotone_{i}_argb"), &calibrate_lut_dp2m(&d.lut_argb_raw, stock_std));
    }
    let _ = FP_MODE_COUNT;

    Lut1dErrorStats {
        lut_count,
        total_entries,
        max_lsb_err: max_err,
        rms_lsb_err: (sq_sum as f64 / total_entries.max(1) as f64).sqrt(),
        nonzero_err_pct: 100.0 * (nz_count as f64) / (total_entries.max(1) as f64),
        worst_lut_name: worst_name,
    }
}

/// smooth highlight-gradient + bright-disc frame (zero pre-existing block boundaries) for halation seam testing
fn synth_halation_gradient(w: u32, h: u32) -> Ycc {
    let mut y = vec![0u8; (w * h) as usize];
    let cb = vec![128u8; (w / 2 * h) as usize];
    let cr = vec![128u8; (w / 2 * h) as usize];
    let cx = (w as f64) * 0.5;
    let cy = (h as f64) * 0.5;
    for r in 0..h {
        for x in 0..w {
            let dx = (x as f64) - cx;
            let dy = (r as f64) - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            // smooth radial falloff around a bright highlight disc + gentle linear background ramp
            let bg = 28.0 + 40.0 * (x as f64 / w as f64) + 20.0 * (r as f64 / h as f64);
            let disc = if dist <= 18.0 {
                255.0
            } else {
                255.0 * (-(dist - 18.0) / 14.0).exp()
            };
            y[(r * w + x) as usize] = bg.max(disc).clamp(0.0, 255.0).round() as u8;
        }
    }
    Ycc { w, h, p: [y, cb, cr] }
}

/// compute mean & max step ratio across `blk`-aligned boundaries vs interior adjacent pixels
fn block_edge_ratio(plane: &[u8], w: usize, h: usize, blk: usize) -> (f64, f64, f64, u8) {
    let (mut edge_sum, mut edge_n) = (0u64, 0u64);
    let (mut int_sum, mut int_n) = (0u64, 0u64);
    let mut max_edge = 0u8;

    // horizontal steps (vertical boundaries x % blk == 0)
    for r in 2..h.saturating_sub(2) {
        let row = &plane[r * w..(r + 1) * w];
        for x in 2..w.saturating_sub(2) {
            let d = row[x].abs_diff(row[x - 1]);
            if x % blk == 0 {
                edge_sum += u64::from(d);
                edge_n += 1;
                max_edge = max_edge.max(d);
            } else {
                int_sum += u64::from(d);
                int_n += 1;
            }
        }
    }
    // vertical steps (horizontal boundaries r % blk == 0)
    for r in 2..h.saturating_sub(2) {
        for x in 2..w.saturating_sub(2) {
            let d = plane[r * w + x].abs_diff(plane[(r - 1) * w + x]);
            if r % blk == 0 {
                edge_sum += u64::from(d);
                edge_n += 1;
                max_edge = max_edge.max(d);
            } else {
                int_sum += u64::from(d);
                int_n += 1;
            }
        }
    }

    let mean_edge = edge_sum as f64 / edge_n.max(1) as f64;
    let mean_int = int_sum as f64 / int_n.max(1) as f64;
    let ratio = if mean_int < 1e-6 { 1.0 } else { mean_edge / mean_int };
    (ratio, mean_edge, mean_int, max_edge)
}

/// measure 8x8 and 16x16 MCU block-boundary discontinuity introduced by FR80 halation on highlight gradients
pub fn measure_halation_mcu_discontinuity(firm: &[u8]) -> Result<Vec<HalationSeamStats>, String> {
    let img = synth_halation_gradient(256, 128);
    let mut out = Vec::new();
    // halo_lvl in p1d[14:13]: 0=Auto, 3=High; fx=4 (halation only)
    for &(label, halo_lvl) in &[("Halation Auto", 0u32), ("Halation High", 3u32)] {
        let p1d = (halo_lvl << 13) | (4 << 2) | 1;
        let shot = run_driver(firm, COLOR_TEST_MODE, p1d, &img, None, true)?;
        let res = shot.out.ok_or("halation driver did not produce output")?;
        let (y8, _, _, _) = block_edge_ratio(&res.p[0], 256, 128, 8);
        let (y16, _, _, y_max16) = block_edge_ratio(&res.p[0], 256, 128, 16);
        // Cr is 4:2:2 (half width), so 8px luma = 4px Cr and 16px luma = 8px Cr
        let (cr8, _, _, _) = block_edge_ratio(&res.p[2], 128, 128, 4);
        let (cr16, _, _, cr_max16) = block_edge_ratio(&res.p[2], 128, 128, 8);
        out.push(HalationSeamStats {
            label,
            y_ratio_8x8: y8,
            y_ratio_16x16: y16,
            cr_ratio_8x8: cr8,
            cr_ratio_16x16: cr16,
            y_max_edge_step_16: y_max16,
            cr_max_edge_step_16: cr_max16,
        });
    }
    Ok(out)
}

/// measure 8x8 & 16x16 block-boundary discontinuity + neutral-white chroma fidelity for GR HDF & Halation+HDF
pub fn measure_hdf_mcu_discontinuity(firm: &[u8]) -> Result<Vec<HdfSeamStats>, String> {
    let img = synth_halation_gradient(256, 128);
    let mut out = Vec::new();
    for &(label, p1d) in &[
        ("GR HDF 1/4", (2 << 19) | 1),
        ("GR HDF 1/2", (3 << 19) | 1),
        ("Halation Auto + GR HDF 1/4", (2 << 19) | (4 << 2) | 1),
    ] {
        let shot = run_driver(firm, COLOR_TEST_MODE, p1d, &img, None, true)?;
        let res = shot.out.ok_or("hdf driver did not produce output")?;
        let (y8, _, _, _) = block_edge_ratio(&res.p[0], 256, 128, 8);
        let (y16, _, _, y_max16) = block_edge_ratio(&res.p[0], 256, 128, 16);
        let (cb16, _, _, _) = block_edge_ratio(&res.p[1], 128, 128, 8);
        let (cr16, _, _, _) = block_edge_ratio(&res.p[2], 128, 128, 8);
        let max_cb_dev = res.p[1].iter().map(|&v| v.abs_diff(128)).max().unwrap_or(0);
        let max_cr_dev = res.p[2].iter().map(|&v| v.abs_diff(128)).max().unwrap_or(0);
        out.push(HdfSeamStats {
            label,
            y_ratio_8x8: y8,
            y_ratio_16x16: y16,
            cb_ratio_16x16: cb16,
            cr_ratio_16x16: cr16,
            y_max_edge_step_16: y_max16,
            max_cb_dev,
            max_cr_dev,
        });
    }
    Ok(out)
}

/// benchmark FR80 capture pipelines on 256x128 synthetic frame + per-routine hotspot breakdown
pub fn bench_m5_captures(firm: &[u8], asm_dir: &Path) -> Result<M5BenchSuite, String> {
    let img = Ycc::synth(256, 128);
    let pairs = (img.w as f64 * img.h as f64) / 2.0;

    // (label, cm, p1d, strength)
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
            let (_, steps, mem) = run_engine(firm, call, &img, None).map_err(|e| format!("{label} eng: {e}"))?;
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
        let srpp = sram as f64 / pairs;
        let spp = sdram as f64 / pairs;
        let rpp = rom as f64 / pairs;
        let has_pass = drv.call.is_some() || drv.post.is_some();
        // extrapolate to 4704x3136: engine scales with pixel-pairs, driver pyramid scales ~3x (772k insns)
        let full_res_m = (ipp * FULL_RES_PAIRS + 772_506.0 * f64::from(u8::from(has_pass))) / 1e6;
        rows.push(M5BenchRow {
            label,
            driver_insns: drv.steps,
            insns_per_pair: ipp,
            sram_per_pair: srpp,
            sdram_per_pair: spp,
            rom_per_pair: rpp,
            full_res_m_insns: full_res_m,
        });
    }

    // per-routine hotspot profile for fx=6 (HW + Halo + Grain) and fx=7 (3D + Halo + Grain)
    let mut labels = fr80::assemble_file_labels(&asm_dir.join("ycc.fr80"), VA_YCC_SUB, &HashMap::new())
        .map_err(|e| e.to_string())?
        .1;
    labels.insert(0, (VA_YCC_SUB, "<entry>".into()));

    let profile_fx = |fx: u32, bank_a: bool| -> Result<Vec<Fr80Hotspot>, String> {
        let p1d = (fx << 2) | 1;
        let drv = run_driver(firm, COLOR_TEST_MODE, p1d, &img, None, false)?;
        let call = drv.call.ok_or("expected ycc engine call for profile")?;
        let mut hits = Vec::new();
        let (lo, hi) = if bank_a {
            (VA_GRAIN_FAST, VA_SCATTER_FAST_END)
        } else {
            (VA_YCC_SUB, VA_YCC_END)
        };
        let (_, steps, _) = super::verify::run_engine_range(firm, &call, &img, Some((lo, hi, &mut hits)))?;
        let mut out = Vec::new();
        if bank_a {
            for &(start, end, name) in &[
                (VA_SCATTER_FAST, VA_SCATTER_FAST_END, "scatter_fast (Bank A)"),
                (VA_GRAIN_FAST, VA_GRAIN_FAST_END, "grain_fast (Bank A)"),
            ] {
                let n: u64 = hits[((start - lo) / 2) as usize..((end - lo) / 2) as usize].iter().sum();
                let pct = 100.0 * (n as f64) / (steps.max(1) as f64);
                if pct >= 1.0 {
                    out.push(Fr80Hotspot {
                        label: name.into(),
                        va: start,
                        insns_per_pair: n as f64 / pairs,
                        pct,
                    });
                }
            }
        } else {
            for (k, (va, name)) in labels.iter().enumerate() {
                let end = labels.get(k + 1).map_or(VA_YCC_END, |l| l.0);
                let n: u64 = hits[((va - VA_YCC_SUB) / 2) as usize..((end - VA_YCC_SUB) / 2) as usize].iter().sum();
                let pct = 100.0 * (n as f64) / (steps.max(1) as f64);
                if pct >= 1.0 {
                    out.push(Fr80Hotspot {
                        label: name.clone(),
                        va: *va,
                        insns_per_pair: n as f64 / pairs,
                        pct,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.pct.partial_cmp(&a.pct).unwrap_or(std::cmp::Ordering::Equal));
        Ok(out)
    };

    let prof_fx6 = profile_fx(6, true)?;
    let prof_fx7 = profile_fx(7, false)?;
    Ok(M5BenchSuite { rows, prof_fx6, prof_fx7 })
}
