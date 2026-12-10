//! m5slave (fujitsu fr80 BE, `Firm.bin`) firmware builder

use std::collections::HashMap;
use std::path::Path;

pub mod audit;
pub mod bench;
pub mod quartz;
mod verify;
pub use verify::verify_m5;

use dp2m_emu::fr80::{assemble_file, assemble_sections};
use dp2m_emu::image::CameraModel;

use crate::catalog::{
    FILM_MODE0, MONO_FILTER_Q7, PACKED_TRUE_MONO, PACKED_BW0, PACKED_BW_FLAT0, PACKED_DUOTONE0, PACKED_FP0, PACKED_MAX,
    PACKED_NEG_FLAT0, PACKED_SD0,
};
use crate::config::{BwBlackPoint, Config};
use crate::fp::fp_profiles;
use crate::pack::{
    build_argb_std_lut, build_flat_neg_cmcm, build_flat_neg_lut_argb, build_flat_neg_lut_srgb, build_mcas_struct,
    build_neg_affine_q8, calibrate_lut_dp2m, resolve_bw_luts, rint_even, FilmPack,
};

pub const S2_LEN: usize = 0x0088_4080;
pub const DELTA: u32 = 0x0003_BF80;

pub const NOR_END_OFF: usize = va_off(0x0080_0000);
const CHECKSUM_START: usize = 0x80;
const CHECKSUM_END: usize = CHECKSUM_START + 0x80_0000;
const CHECKSUM_FIELD: std::ops::Range<usize> = 0x4C..0x50;
const MCAS_STRIDE: u32 = 0x200;
const LUT3D_STRIDE: usize = 0x1028;
const LUT1D_PACKED_STRIDE: usize = 512;

/// pack monotone 4096-entry 1D tone LUT losslessly into 512 B: 256 x big-endian u16 value counts
pub(crate) fn pack_lut1d_512(lut: &[u8]) -> [u8; LUT1D_PACKED_STRIDE] {
    assert!(lut.len() >= 4096, "pack_lut1d_512: expected >= 4096 entries, got {}", lut.len());
    let mut counts = [0u16; 256];
    let mut prev = 0u8;
    for (i, &v) in lut[..4096].iter().enumerate() {
        assert!(
            v >= prev,
            "pack_lut1d_512: non-monotonic 1D LUT at index {i} ({prev} -> {v}); run-length packing requires non-decreasing curves"
        );
        prev = v;
        counts[v as usize] += 1;
    }
    let mut out = [0u8; LUT1D_PACKED_STRIDE];
    for (v, &c) in counts.iter().enumerate() {
        out[v * 2..v * 2 + 2].copy_from_slice(&c.to_be_bytes());
    }
    out
}

/// expand 512 B run-length 1D tone LUT back to 4096 entries (bit-exact with FR80 str_blend_lut1d)
pub(crate) fn unpack_lut1d_512(packed: &[u8]) -> [u8; 4096] {
    let mut out = [0u8; 4096];
    let mut pos = 0usize;
    for v in 0..256usize {
        let c = u16::from_be_bytes([packed[v * 2], packed[v * 2 + 1]]) as usize;
        let end = (pos + c).min(4096);
        out[pos..end].fill(v as u8);
        pos = end;
    }
    out
}

// DP2 Quattro 2.03 CMCM entry 10 (DP2QV203.BIN @ 0x4796B0), Q16 -> Q10
pub(crate) const DP2Q_TEAL_ORANGE_CMCM_Q10: [i16; 9] = [1092, 59, -127, 257, 392, 375, -17, -43, 1084];

// Q8 color mode effect alpha indexed by raw NVRAM enum: 0=0 (1.0x), 1..5=+1..+5 (1.1x..1.5x), 6..10=-1..-5 (0.85x..0.25x)
pub(crate) const EFFECT_ALPHA_Q8: [u16; 11] = [256, 282, 307, 333, 358, 384, 218, 179, 141, 102, 64];

// stock DP2M color mode CMCMs (cm=4..8: Vivid, Neutral, Portrait, Landscape, FOV Classic Blue) from ROM 0xA07AF6B0..0xA07AF740
pub(crate) const STOCK_CMCM_Q10: [[i16; 9]; 5] = [
    [1331, -246, -61, -41, 1147, -82, -20, -82, 1126], // Vivid
    [911, 112, 20, 26, 974, 24, 31, 11, 983],          // Neutral
    [971, 86, -33, 6, 1015, 3, 7, 62, 983],            // Portrait
    [1267, -124, -119, -2, 1156, -130, 4, 4, 1016],    // Landscape
    [1591, 366, -933, 376, 1529, -881, 126, 181, 717], // FOV Classic Blue
];

// flash map (< 0x00800000 = 8 MB NOR limit)
const VA_MATRIX_HOOK: u32 = 0x005D_0000;
const VA_LUTSEL_HOOK: u32 = 0x005D_0180;
const VA_MCAS_HOOK: u32 = 0x005D_0200;
const VA_CS_SET_HOOK: u32 = 0x005D_0300;
const VA_CS_EXF_HOOK: u32 = 0x005D_0320;
const VA_IPC_UNPK_HOOK: u32 = 0x005D_0340;
const VA_SPATIAL_DRV: u32 = 0x005D_1500;

fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let n = std::thread::available_parallelism().map_or(1, std::num::NonZero::get).min(items.len().max(1));
    if n <= 1 {
        return items.iter().map(f).collect();
    }
    let chunk = items.len().div_ceil(n);
    std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|ch| s.spawn(|| ch.iter().map(&f).collect::<Vec<_>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("worker thread panicked")).collect()
    })
}
const VA_HALO_OPT_LUT: u32 = 0x005D_2000;
const VA_GRAIN_ENVS: u32 = 0x005D_2100;
const VA_MODE_META: u32 = 0x005D_2400;
const VA_MONO_TABLE: u32 = 0x005D_2800;
const VA_MCAS_IDENT: u32 = 0x005D_2900;
const VA_SD_PATH_TMPL: u32 = 0x005D_2B00;
const VA_FX_LEVELS: u32 = 0x005D_2B10;
const VA_CLAMP_LUT: u32 = 0x005D_2C00;
const VA_CMCM_TABLE: u32 = 0x005D_3000;
const VA_CROP_SIZES: u32 = 0x005D_4900;
const VA_CROP_TABLE: u32 = 0x005D_4910;
const VA_CROP_GRID: u32 = 0x005D_49D0;
const VA_CROP_LOOKUP: u32 = 0x005D_49E0;
const VA_CROP_ENC_HOOK: u32 = 0x005D_4A40;
const VA_CROP_PREV_HOOK: u32 = 0x005D_4B40;
const VA_EXIF_CS_HOOK: u32 = 0x005D_4C80;
const VA_MCAS_SRGB: u32 = 0x005D_5000;

/// 3:2 capture sizes (high, med, low1, low2) for saved-photo crop
pub(crate) const CROP_SIZES: [(u16, u16); 4] = [(4704, 3136), (3264, 2176), (2336, 1568), (1632, 1088)];
/// isotropic pyramid (gw, gh) for crop_mode 0..=6 (gw even for 2-column SWAR blur)
pub(crate) const CROP_GRIDS: [(u8, u8); 7] = [(80, 53), (80, 34), (80, 45), (54, 53), (62, 53), (72, 53), (76, 53)];

/// crop rect `[x, y, w, h]` for mode 1..=6 (21:9, 16:9, 1:1, 7:6, 4:3, A Size)
/// keeps `x % 32 == 0` (cb/cr 16 B aligned), `w % 32 == 0`, `y % 8 == 0`, `h % 16 == 0`
pub(crate) const fn crop_rect(w: u16, h: u16, mode: u32) -> Option<[u16; 4]> {
    let (num, den): (u32, u32) = match mode {
        1 => (21, 9),
        2 => (16, 9),
        3 => (1, 1),
        4 => (7, 6),
        5 => (4, 3),
        6 => (99, 70),
        _ => return None,
    };
    let (wu, hu) = (w as u32, h as u32);
    if num * 2 > den * 3 {
        let ch = ((wu * den + num * 8) / (num * 16)) * 16;
        let ch = if ch > hu { hu } else { ch };
        let cy = (((hu - ch) / 2) / 8) * 8;
        Some([0, cy as u16, w, ch as u16])
    } else {
        let cw = ((hu * num + den * 16) / (den * 32)) * 32;
        let cw = if cw > wu { wu } else { cw };
        let cx = (((wu - cw) / 2) / 32) * 32;
        Some([cx as u16, 0, cw as u16, h])
    }
}
const VA_BANK_A_START: u32 = 0x005D_0000;
const VA_MCAS_ARGB: u32 = 0x005E_7000;
const VA_LUTS_SRGB: u32 = 0x005F_9000;
const VA_LUTS_ARGB: u32 = 0x0061_1000;
const VA_BW_TONER_40: u32 = 0x0062_9000;
const VA_LUT3D_SRGB: u32 = 0x0062_E000;
const VA_LUT3D_ARGB: u32 = 0x006B_4000;
const VA_NEG_META_SUB: u32 = 0x0073_A000;
pub(super) const VA_NEG_INV_SUB: u32 = 0x0073_A100;
const VA_NEG_AFFINE: u32 = 0x0073_A6E0;
const VA_NEG_CMCM_TABLE: u32 = 0x0073_A700;
const VA_NEG_LUTS_SRGB: u32 = 0x0073_AA00;
const VA_NEG_LUTS_ARGB: u32 = 0x0073_D400;
const VA_STR_ALPHA_Q8: u32 = 0x0073_FE00;
const VA_STOCK_CMCM_Q10: u32 = 0x0073_FE20;
const VA_ARGB_STD_LUT: u32 = 0x0074_0000;
const VA_STR_CS_SET: u32 = 0x0074_1000;
const VA_STR_BLEND_CMCM: u32 = 0x0074_1040;
const VA_STR_BLEND_MONO: u32 = 0x0074_1240;
const VA_STR_BLEND_LUT1D: u32 = 0x0074_1340;
const VA_STR_BLEND_MCAS: u32 = 0x0074_1540;
const VA_STR_SAK_EXPAND: u32 = 0x0074_16C0;
const VA_STR_BLEND_TONER: u32 = 0x0074_1880;
pub(super) const VA_STR_SEPIA_SCALE: u32 = 0x0074_1980;
const VA_STR_FP_SPATIAL: u32 = 0x0074_1B00;
const VA_STR_CODE_END: u32 = 0x0074_1C00;
const VA_HDF_OPT_LUT: u32 = 0x0074_AC00;
const VA_HDF_LEVELS: u32 = 0x0074_AD00;
const VA_IPC_UNPK_EXT: u32 = 0x0074_AD20;
const VA_SCATTER_BLUR121: u32 = 0x0074_AE00;
const VA_SCATTER_BLUR5SYM: u32 = 0x0074_B000;
const VA_SCATTER_HDF_PYR: u32 = 0x0074_B280;
pub(super) const VA_QUARTZ_IMPRINT: u32 = 0x0074_C000;
const VA_QUARTZ_LUT: u32 = 0x0074_C800;
const VA_QUARTZ_GLYPHS: u32 = 0x0074_CC00;
pub(super) const VA_GRAIN_FAST: u32 = 0x0075_0E00;
pub(super) const VA_GRAIN_FAST_END: u32 = 0x0075_2000;
pub(super) const VA_SCATTER_FAST: u32 = 0x0075_2000;
pub(super) const VA_SCATTER_FAST_END: u32 = 0x0075_3000;
pub(super) const VA_YCC_SUB: u32 = 0x0075_3000;
pub(super) const VA_YCC_END: u32 = 0x0075_5000;
const VA_FP_CMCM_TABLE: u32 = 0x0075_5000;
const VA_FP_MCAS_SRGB: u32 = 0x0075_5200;
const VA_FP_MCAS_ARGB: u32 = 0x0075_5A00;
const VA_FP_LUT3D_SRGB: u32 = 0x0075_6200;
const VA_FP_LUT3D_ARGB: u32 = 0x0075_A2A0;
const VA_FP_LUTS_SRGB: u32 = 0x0075_E400;
const VA_FP_LUTS_ARGB: u32 = 0x0075_FE00;
const VA_FP_TONER: u32 = 0x0076_1800;
pub(super) const VA_CMCM_INVG_Q10: u32 = 0x0076_2800;
pub(super) const VA_SGAIN_BUILD_HOOK: u32 = 0x0076_2A00;
pub(super) const VA_SGAIN_MOD_HOOK: u32 = 0x0076_2BE0;
pub(super) const VA_VIG_COEFFS: u32 = 0x0076_2CE0;
pub(super) const VA_AFN_HOOK: u32 = 0x0076_2D00;
pub(super) const VA_AFN_SIZES: u32 = 0x0076_4000;
pub(super) const VA_AFN_PROFILE: u32 = 0x0076_4100;
pub(super) const VA_IQ_IPC_EXT: u32 = 0x0076_4200;
pub(super) const VA_IQ_HN_STAGE: u32 = 0x0076_4280;
pub(super) const VA_IQ_HN_GET0: u32 = 0x0076_42C0;
pub(super) const VA_IQ_HN_GET1: u32 = 0x0076_4320;
pub(super) const VA_IQ_YNR_HOOK: u32 = 0x0076_4400;
pub(super) const VA_IQ_SPR_HOOK: u32 = 0x0076_4500;
pub(super) const VA_IQ_SHARP_HOOK: u32 = 0x0076_4600;
pub(super) const VA_IQ_CONTRAST_HOOK: u32 = 0x0076_4800;
pub(super) const VA_IQ_LUT1D_COMMIT: u32 = 0x0076_4860;
pub(super) const VA_IQ_TONER_LUT1D: u32 = 0x0076_4980;
const VA_IQ_TONER_LUT1D_END: u32 = 0x0076_4C00;
pub(super) const VA_AFN_ROT_LUT: u32 = 0x0076_4C00;
pub(super) const VA_IQ_DR_IDX: u32 = 0x0076_4D00;
const VA_IQ_DR_IDX_END: u32 = 0x0076_8D00;
pub(super) const VA_BTOP_Q7: u32 = 0x0076_8D00;
const VA_MATRIX_BODY: u32 = 0x0076_8E00;
const VA_MATRIX_BODY_END: u32 = 0x0076_9100;
pub(super) const VA_IQ_DR_FIT: u32 = 0x0076_9100;
const VA_IQ_DR_FIT_END: u32 = 0x0076_9400;
pub(super) const VA_IQ_DR_TBL: u32 = 0x0076_9400;
pub(super) const VA_IQ_LOG2: u32 = VA_IQ_DR_TBL + 0x40;
const VA_IQ_DR_TBL_END: u32 = VA_IQ_LOG2 + 4096 * 2;
const VA_NOR_END: u32 = 0x0080_0000;
const NEG_FLAT_COUNT: usize = 21; // 16 color negatives (199..=214) + 5 B&W (215..=219)
const FP_MODE_COUNT: usize = 13; // 5 FP/BF color (220..=224) + 8 DuoTone palettes (225..=232)
const VA_BANK_A_USED_END: u32 = VA_IQ_DR_TBL_END;

pub(super) const AFN_SIZES: [(u32, u32); 4] = [(4704, 3136), (3264, 2176), (2336, 1568), (1632, 1088)];

/// afn2 lens distortion profiles: [k1, k2, k3, zoom] in signed Q30 (normalized to active-format half diagonal)
pub(super) fn afn_profile(model: CameraModel) -> [u32; 4] {
    match model {
        CameraModel::Dp1m => [(-47_115_620i32) as u32, 45_217_277, (-18_785_337i32) as u32, 0x4000_0000],
        CameraModel::Dp2m => [(-7_662_921i32) as u32, (-20_131_855i32) as u32, 10_359_623, 0x4000_0000],
        CameraModel::Dp3m => [12_112_139, (-15_754_459i32) as u32, 16_509_207, 0x3F3D_FDE3],
    }
}

/// 32-entry Q30 rotation LUT for |roll_q| 0..=31 (0..=5.0 deg), scaled by 3:2 inscribed zoom 1/(cos+1.5*sin)
pub(super) fn build_afn_rot_lut() -> [(i32, i32); 32] {
    let mut out = [(0i32, 0i32); 32];
    for (q, slot) in out.iter_mut().enumerate() {
        let theta = (q as f64) * (5.0_f64 / 31.0).to_radians();
        let (s, c) = theta.sin_cos();
        let z = 1.0 / (c + 1.5 * s);
        let cq = (z * c * 1_073_741_824.0).round() as i32;
        let sq = (z * s * 1_073_741_824.0).round() as i32;
        *slot = (cq, sq);
    }
    out
}

pub(super) fn afn_size_record(index: usize) -> [u32; 12] {
    let (w, h) = AFN_SIZES[index];
    let (cx, cy) = (w / 2, h / 2);
    let rn2 = (((1u64 << 38) + u64::from(cx * cx + cy * cy) / 2) / u64::from(cx * cx + cy * cy)) as u32;
    let (cols, rows) = (w.div_ceil(64), h.div_ceil(128));
    let tpp = cols * rows;
    [w, h, cx, cy, rn2, w * h, (w / 2) * h, (w / 2) * h, tpp, cols, rows, tpp * 64]
}

/// Q10 positive radial optical lift coefficients for hardware SpatialGain: 0=Off, 1..=3=+10%/+20%/+30%
pub(super) const VIG_COEFFS_Q10: [i16; 4] = [0, 102, 205, 307];

/// 12-bit linear-light gamma lut indices for dr200 and dr400, with a c1 shoulder
pub(super) fn build_iq_dr_idx() -> [[u16; 4096]; 2] {
    let mut out = [[0u16; 4096]; 2];
    for ((gain, knee), table) in [(2.0_f64, 0.45_f64), (4.0, 0.30)].into_iter().zip(&mut out) {
        let s = (gain - knee) / (1.0 - knee);
        let mut prev = 0u16;
        for (i, slot) in table.iter_mut().enumerate() {
            let x = gain * (i as f64 / 4095.0);
            let y = if x <= knee {
                x
            } else {
                let w = (x - knee) / (gain - knee);
                knee + (1.0 - knee) * (s * w) / (1.0 + (s - 1.0) * w)
            };
            let q = (y * 4095.0).round().clamp(f64::from(prev), 4095.0) as u16;
            *slot = q;
            prev = q;
        }
    }
    out
}

/// DR+ knee as a Q10 fraction of W: [1..7] = 30..90%, [8..10] = Auto for DR100+/200+/400+ (50/45/30%),
/// [0] unused (Auto), [11] pads the table to 0x18 B. Auto isn't tuned on photos; DP1M shots only showed the
/// setting takes effect (70% vs Auto, Standard, ISO 400)
pub(super) const DR_KNEE_Q10: [u16; 12] = [0, 307, 410, 512, 614, 717, 819, 922, 512, 461, 307, 307];
/// DR+ highlight limit 0 / -1/4 / -1/2 / -1 EV: log2 in Q12 (output space) & 2^-x in Q10 (follow curve).
/// on DP1M shots (ISO 400) a set -1 EV fits better than no limit, not proven
pub(super) const DR_LIMIT_LOG_Q12: [u16; 4] = [0, 1024, 2048, 4096];
pub(super) const DR_LIMIT_MUL_Q10: [u16; 4] = [1024, 861, 724, 512];
/// shoulder c per shape: 0 Moderate, 1 Even, 2 Soft (3 Follow Curve doesn't use it). only Moderate is checked
/// on photos: w/ knee 70% it alone predicts the clipped 252/253 plateaus of DR200+/DR400+ on a DP1M (Portra 400
/// + Endura, HW engine, ISO 400); Even / Soft / Follow Curve not shot
pub(super) const DR_SHAPE_C: [u16; 4] = [1, 0, 3, 0];

/// `VA_IQ_DR_TBL` image as u16s: knee t[0..12], limit log2 t[12..16], 2^-x t[16..20], shape c t[20..24] (byte
/// offsets 0x00/0x18/0x20/0x28), then round(log2(i) * 4096) at t[0x20..] = byte 0x40 = `VA_IQ_LOG2`
pub(super) fn build_iq_dr_tbl() -> Vec<u16> {
    let mut t = vec![0u16; 0x20 + 4096];
    t[..12].copy_from_slice(&DR_KNEE_Q10);
    t[12..16].copy_from_slice(&DR_LIMIT_LOG_Q12);
    t[16..20].copy_from_slice(&DR_LIMIT_MUL_Q10);
    t[20..24].copy_from_slice(&DR_SHAPE_C);
    for i in 1..4096usize {
        t[0x20 + i] = ((i as f64).log2() * 4096.0).round() as u16;
    }
    t
}

/// DR100+/DR200+/DR400+ (`level` 0/1/2): 12-bit index -> 8-bit out, bit-exact reference for FR80 `iq_dr_fit`
/// (math in hooks/iq.fr80); `params` = [2:0] knee, [4:3] shape, [6:5] highlight limit
pub(super) fn build_iq_dr_fit_lut(lut: &[u8], level: u32, params: u32) -> [u8; 4096] {
    let tbl = build_iq_dr_tbl();
    let log2 = &tbl[0x20..];
    let (knee, shape, limit) = (params & 7, (params >> 3) & 3, ((params >> 5) & 3) as usize);
    let tv = lut[4095];
    let w = lut[..4096].iter().position(|&v| v == tv).unwrap_or(4095) as u32;
    let kq = u32::from(DR_KNEE_Q10[if knee == 0 { 8 + level as usize } else { knee as usize }]);
    let k = (w * kq) >> 10;
    let mut out = [0u8; 4096];
    if shape == 3 {
        let x_top = ((4095u32 << level) * u32::from(DR_LIMIT_MUL_Q10[limit])) >> 10;
        let (a, b) = (w as i32 - k as i32, x_top as i32 - k as i32);
        let r = if b > a { (((b - a) as u32) << 16) / b as u32 } else { 0 };
        let mut prev = 0u32;
        for (i, slot) in out.iter_mut().enumerate() {
            let x = (i as u32) << level;
            let y = if x <= k {
                x
            } else {
                let d = x - k;
                let den = (a as u32).wrapping_add((d.wrapping_mul(r)) >> 16);
                let n = d.wrapping_mul(a as u32).wrapping_add(den >> 1);
                k.wrapping_add(n.checked_div(den).unwrap_or(u32::MAX))
            };
            prev = y.max(prev).min(w);
            *slot = lut[prev as usize];
        }
        return out;
    }
    let k = k.max(1); // K = 0 (W <= 3) -> 1 so log2 K stays defined (table[0] = 0 = log2 1)
    let lk = i32::from(lut[k as usize]);
    let delta = i32::from(tv) - lk;
    let log_k = i32::from(log2[k as usize]);
    let log_x = i32::from(log2[4095]) + ((level as i32) << 12) - i32::from(DR_LIMIT_LOG_Q12[limit]);
    let range = (log_x - log_k).max(256) as u32;
    let inv = (1u32 << 24).div_ceil(range);
    let c = u32::from(DR_SHAPE_C[shape as usize]);
    let base = log_k - ((level as i32) << 12);
    for (i, slot) in out.iter_mut().enumerate() {
        let x = (i as u32) << level;
        if x <= k {
            *slot = lut[x as usize];
            continue;
        }
        let num = (i32::from(log2[i]) - base).max(0) as u32;
        let u = (num.wrapping_mul(inv) >> 8).min(0x10000);
        let g = if c == 0 { u >> 4 } else { ((u * (1 + c)) << 12) / (0x10000 + c * u) };
        *slot = (lk + ((delta * g as i32 + 2048) >> 12)) as u8;
    }
    out
}

/// 3-row mean CMCM row sum in Q10 (matching FR80 str_blend_cmcm), fallback 1024 outside [256, 4096]
pub(super) fn cmcm_gain_q10(mat: &[i16; 9]) -> i32 {
    let s: i32 = mat.iter().map(|&v| i32::from(v)).sum();
    let g = (s * 10_923 + 16_384) >> 15;
    if (256..=4096).contains(&g) { g } else { 1024 }
}

/// Q10 inverse mean CMCM row gain for gain-aligned 1D LUT strength blending (1024 = unity)
pub(super) fn cmcm_inv_gain_q10(mat: &[i16; 9]) -> u16 {
    let g = cmcm_gain_q10(mat);
    ((1024 * 1024 + g / 2) / g).clamp(256, 4096) as u16
}

const fn va_off(va: u32) -> usize {
    (va - DELTA) as usize
}

fn ldi32_r12(dst: u32) -> [u8; 6] {
    let b = dst.to_be_bytes();
    [0x9F, 0x8C, b[0], b[1], b[2], b[3]]
}

fn byte_sum(buf: &[u8]) -> u32 {
    buf.iter().map(|&b| b as u32).fold(0, u32::wrapping_add)
}

pub fn m5_checksum(buf: &[u8]) -> u32 {
    byte_sum(&buf[CHECKSUM_START..])
}

pub fn stored_checksum(buf: &[u8]) -> u32 {
    u32::from_be_bytes(buf[CHECKSUM_FIELD].try_into().expect("4-byte checksum"))
}

fn check_nor_tables(pack: &FilmPack) -> Result<(), String> {
    // verify all data tables stay ordered, non-overlapping, and inside their free NOR banks
    let total_modes = (PACKED_SD0 - FILM_MODE0) as usize + 8;
    let meta_modes = (PACKED_MAX - FILM_MODE0 + 1) as usize;
    let mcas_slots = 10 + pack.color_recipes.len();
    let lut3d_slots = pack.color_recipes.len();
    let bw_slots = pack.bw_recipes.len();
    let check_ordered = |tables: &[(&str, u32, usize)], limit_name: &str, limit_va: u32| -> Result<(), String> {
        for i in 0..tables.len() {
            let (name, va, len) = tables[i];
            if !(VA_BANK_A_START..VA_NOR_END).contains(&va) {
                return Err(format!("M5 table {name} ({va:#08x}) outside Bank A ({VA_BANK_A_START:#08x}..{VA_NOR_END:#08x})"));
            }
            let end = va.checked_add(len as u32).ok_or_else(|| format!("M5 table {name} overflows u32"))?;
            let (next_name, next_va) = tables.get(i + 1).map_or((limit_name, limit_va), |&(n, v, _)| (n, v));
            if end > next_va {
                return Err(format!("M5 table {name} ({va:#08x}..{end:#08x}) overlaps {next_name} ({next_va:#08x})"));
            }
        }
        Ok(())
    };
    let bank_a_tables: &[(&str, u32, usize)] = &[
        ("halo_opt_lut", VA_HALO_OPT_LUT, pack.rom_halo_lut.len()),
        ("grain_envs", VA_GRAIN_ENVS, pack.rom_grain_envs.len()),
        ("mode_meta", VA_MODE_META, meta_modes * 4),
        ("mono_table", VA_MONO_TABLE, MONO_FILTER_Q7.len() * 20),
        ("mcas_ident", VA_MCAS_IDENT, 0x1AE),
        ("sd_path_tmpl", VA_SD_PATH_TMPL, 12),
        ("fx_levels", VA_FX_LEVELS, 8),
        ("clamp_lut", VA_CLAMP_LUT, 1024),
        ("cmcm_table", VA_CMCM_TABLE, total_modes * 32),
        ("crop_sizes", VA_CROP_SIZES, CROP_SIZES.len() * 4),
        ("crop_table", VA_CROP_TABLE, CROP_SIZES.len() * 6 * 8),
        ("crop_grid", VA_CROP_GRID, CROP_GRIDS.len() * 2),
    ];
    check_ordered(bank_a_tables, "crop_lookup", VA_CROP_LOOKUP)?;
    let bank_a_bulk: &[(&str, u32, usize)] = &[
        ("mcas_srgb", VA_MCAS_SRGB, mcas_slots * MCAS_STRIDE as usize),
        ("mcas_argb", VA_MCAS_ARGB, mcas_slots * MCAS_STRIDE as usize),
        ("luts_srgb", VA_LUTS_SRGB, total_modes * LUT1D_PACKED_STRIDE),
        ("luts_argb", VA_LUTS_ARGB, total_modes * LUT1D_PACKED_STRIDE),
        ("bw_toner_40", VA_BW_TONER_40, bw_slots * 512),
        ("lut3d_srgb", VA_LUT3D_SRGB, lut3d_slots * LUT3D_STRIDE),
        ("lut3d_argb", VA_LUT3D_ARGB, lut3d_slots * LUT3D_STRIDE),
        ("neg_meta_sub", VA_NEG_META_SUB, (VA_NEG_INV_SUB - VA_NEG_META_SUB) as usize),
        ("neg_inv_sub", VA_NEG_INV_SUB, (VA_NEG_AFFINE - VA_NEG_INV_SUB) as usize),
        ("neg_affine", VA_NEG_AFFINE, 21),
        ("neg_cmcm_table", VA_NEG_CMCM_TABLE, NEG_FLAT_COUNT * 32),
        ("neg_luts_srgb", VA_NEG_LUTS_SRGB, NEG_FLAT_COUNT * LUT1D_PACKED_STRIDE),
        ("neg_luts_argb", VA_NEG_LUTS_ARGB, NEG_FLAT_COUNT * LUT1D_PACKED_STRIDE),
        ("str_alpha_q8", VA_STR_ALPHA_Q8, EFFECT_ALPHA_Q8.len() * 2),
        ("stock_cmcm_q10", VA_STOCK_CMCM_Q10, STOCK_CMCM_Q10.len() * 32),
        ("argb_std_lut", VA_ARGB_STD_LUT, 4096),
        ("str_helper", VA_STR_CS_SET, (VA_STR_CODE_END - VA_STR_CS_SET) as usize),
        ("hdf_opt_lut", VA_HDF_OPT_LUT, 256),
        ("hdf_levels", VA_HDF_LEVELS, 4),
        ("ipc_unpack_ext", VA_IPC_UNPK_EXT, (VA_SCATTER_BLUR121 - VA_IPC_UNPK_EXT) as usize),
        ("scatter", VA_SCATTER_BLUR121, (VA_QUARTZ_IMPRINT - VA_SCATTER_BLUR121) as usize),
        ("quartz_imprint", VA_QUARTZ_IMPRINT, (VA_QUARTZ_LUT - VA_QUARTZ_IMPRINT) as usize),
        ("quartz_lut", VA_QUARTZ_LUT, 1024),
        ("quartz_glyphs", VA_QUARTZ_GLYPHS, quartz::QUARTZ_GLYPH_COUNT * quartz::QUARTZ_GLYPH_W * quartz::QUARTZ_GLYPH_H),
        ("grain_fast", VA_GRAIN_FAST, (VA_GRAIN_FAST_END - VA_GRAIN_FAST) as usize),
        ("scatter_fast", VA_SCATTER_FAST, (VA_SCATTER_FAST_END - VA_SCATTER_FAST) as usize),
        ("ycc", VA_YCC_SUB, (VA_YCC_END - VA_YCC_SUB) as usize),
        ("fp_cmcm_table", VA_FP_CMCM_TABLE, FP_MODE_COUNT * 32),
        ("fp_mcas_srgb", VA_FP_MCAS_SRGB, 4 * MCAS_STRIDE as usize),
        ("fp_mcas_argb", VA_FP_MCAS_ARGB, 4 * MCAS_STRIDE as usize),
        ("fp_lut3d_srgb", VA_FP_LUT3D_SRGB, 4 * LUT3D_STRIDE),
        ("fp_lut3d_argb", VA_FP_LUT3D_ARGB, 4 * LUT3D_STRIDE),
        ("fp_luts_srgb", VA_FP_LUTS_SRGB, FP_MODE_COUNT * LUT1D_PACKED_STRIDE),
        ("fp_luts_argb", VA_FP_LUTS_ARGB, FP_MODE_COUNT * LUT1D_PACKED_STRIDE),
        ("fp_toner", VA_FP_TONER, 8 * 512),
        ("cmcm_invg_q10", VA_CMCM_INVG_Q10, 256 * 2),
        ("sgain_build_hook", VA_SGAIN_BUILD_HOOK, (VA_SGAIN_MOD_HOOK - VA_SGAIN_BUILD_HOOK) as usize),
        ("sgain_mod_hook", VA_SGAIN_MOD_HOOK, (VA_VIG_COEFFS - VA_SGAIN_MOD_HOOK) as usize),
        ("vig_coeffs", VA_VIG_COEFFS, VIG_COEFFS_Q10.len() * 2),
        ("afn_sizes", VA_AFN_SIZES, AFN_SIZES.len() * 48),
        ("afn_profile", VA_AFN_PROFILE, 20),
        ("iq_hooks", VA_IQ_IPC_EXT, (VA_IQ_TONER_LUT1D - VA_IQ_IPC_EXT) as usize),
        ("iq_toner_lut1d", VA_IQ_TONER_LUT1D, (VA_IQ_TONER_LUT1D_END - VA_IQ_TONER_LUT1D) as usize),
        ("afn_rot_lut", VA_AFN_ROT_LUT, 32 * 8),
        ("iq_dr_idx", VA_IQ_DR_IDX, 2 * 4096 * 2),
        ("btop_q7", VA_BTOP_Q7, 20),
        ("matrix_body", VA_MATRIX_BODY, (VA_MATRIX_BODY_END - VA_MATRIX_BODY) as usize),
        ("iq_dr_fit", VA_IQ_DR_FIT, (VA_IQ_DR_FIT_END - VA_IQ_DR_FIT) as usize),
        ("iq_dr_tbl", VA_IQ_DR_TBL, (VA_IQ_DR_TBL_END - VA_IQ_DR_TBL) as usize),
    ];
    check_ordered(bank_a_bulk, "NOR_END", VA_NOR_END)?;
    Ok(())
}

fn check_stock_instructions(buf: &[u8]) -> Result<(), String> {
    let checks: &[(u32, &[u8])] = &[
        (0x004D_3EC8, &[0x9F, 0x85, 0x3F, 0x33, 0x33, 0x33]), // 0.70f JPEG budget (PREVIEW_Y at 0x80FB0580)
        (0x004D_738E, &[0x9F, 0x8C, 0x00, 0x4D, 0x3E, 0x82]), // stock call to 0x4D3E82 (HW JPEG encode)
        (0x004D_7398, &[0x9F, 0x8C, 0x00, 0x4D, 0x7F, 0x9E]), // stock call to 0x4D7F9E
        // dead T01 boot task stack in 1-cycle CPU SRAM (0x0000_8F3C..0x0000_96EC, identical DP1M/DP2M/DP3M)
        (0x0048_0020, &[0x00, 0x48, 0x30, 0xD8, 0x00, 0x00, 0x96, 0xEC]),
        (0x0048_0D48, &[0x00, 0x00, 0x8F, 0x3C]),
        // T06 capture task 12 KB stack in Milbeaut Work SRAM (0x6A01_9C64..0x6A01_CC64, identical DP1M/DP2M/DP3M)
        (0x0048_0094, &[0x6A, 0x01, 0x9C, 0x64]),
        (0x0048_00AC, &[0x00, 0x4D, 0x7C, 0x00, 0x6A, 0x01, 0xCC, 0x64]),
        // FR80 cache init (CARR=0x47, ICHCR=0x02->0x01, DCHCR=0x00) & REALOS TMR0 init (0x9E34 -> 0x0048, 0x1B -> 0x004E)
        (0x0048_3050, &[0x9B, 0x00, 0x03, 0xE0, 0xC4, 0x71, 0x16, 0x01, 0x9B, 0x00, 0x03, 0xE7, 0xC0, 0x21, 0x16, 0x01, 0xC0, 0x11, 0x16, 0x01, 0x9B, 0x00, 0x03, 0xE3, 0xC0, 0x01]),
        (0x0048_307E, &[0x9B, 0x0D, 0x9E, 0x34, 0x19, 0x24, 0xC1, 0xBD, 0x19, 0x27]),
    ];
    for &(va, expected) in checks {
        if &buf[va_off(va)..va_off(va) + expected.len()] != expected {
            return Err(format!("stock firmware invariant mismatch @ {va:#08x}"));
        }
    }
    Ok(())
}

fn scale_meta(mut meta: [u8; 4], cfg: &Config) -> [u8; 4] {
    let (g, h) = (cfg.m5.grain_scale, cfg.m5.halo_scale);
    // grain_amp > 64 underflows per-lane grain bias (1024 - 15 * scale >= 0)
    meta[0] = rint_even((meta[0] as f64) * g).clamp(0.0, 64.0) as u8;
    if (h - 1.0).abs() > 1e-9 {
        meta[2] = rint_even((meta[2] as f64) * h).clamp(0.0, 255.0) as u8;
    }
    meta
}

struct Mode<'a> {
    cmcm: [i16; 9],
    lut_s: &'a [u8],
    lut_a: &'a [u8],
    meta: [u8; 4],
}
/// kind of stock ROM patch recorded in [`M5HookSite`]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum M5HookKind {
    /// 6-byte `ldi:32 #dst, r12` replacement at a stock call site
    Ldi32R12,
    /// 8-byte `ldi:32 #dst, r12; jmp @r12` inline redirect
    InlineJmpR12,
    /// inline machine-code patch (no Bank A target)
    InlineCode,
}

/// assembled FR80 code section placed into NOR flash
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M5CodeRegion {
    pub name: &'static str,
    pub va: u32,
    pub limit: u32,
    pub len: u32,
}

/// fixed Bank A data table region
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M5DataRegion {
    pub name: &'static str,
    pub va: u32,
    pub limit: u32,
    pub len: u32,
}

/// stock ROM hook patch site verified against stock bytes
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M5HookSite {
    pub name: &'static str,
    pub site_va: u32,
    pub expect_bytes: Vec<u8>,
    pub patch_bytes: Vec<u8>,
    pub target_va: Option<u32>,
    pub kind: M5HookKind,
}

/// execution lifetime phase bitmask for scratch overlap auditing
pub struct ScratchPhase;

impl ScratchPhase {
    pub const IPC: u8 = 1 << 0;
    pub const STAGE2: u8 = 1 << 1;
    pub const STAGE4_AFN: u8 = 1 << 2;
    pub const SPATIAL_DRIVER: u8 = 1 << 3;
    pub const YCC_ENGINE: u8 = 1 << 4;
    pub const SCATTER_FAST: u8 = 1 << 5;
    pub const NEG_INV: u8 = 1 << 6;
}

/// phase-tagged CPU SRAM, Work SRAM, or SDRAM scratch allocation
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M5ScratchSlot {
    pub name: &'static str,
    pub va: u32,
    pub len: u32,
    pub phases: u8,
}

/// `.equ` symbol parsed from `firmware/m5/addrs.inc`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M5EquSymbol {
    pub name: String,
    pub va: u32,
}

/// single-source M5Slave build manifest shared by `build_m5` and the FR80 static auditor
#[derive(Clone, Debug)]
pub struct M5BuildManifest {
    pub bank_a_start: u32,
    pub bank_a_used_end: u32,
    pub nor_end: u32,
    pub code_regions: Vec<M5CodeRegion>,
    pub bank_b_code_regions: Vec<M5CodeRegion>,
    pub data_regions: Vec<M5DataRegion>,
    pub hook_sites: Vec<M5HookSite>,
    pub entry_points: Vec<u32>,
    pub scratch_slots: Vec<M5ScratchSlot>,
    pub equ_symbols: Vec<M5EquSymbol>,
}

fn hook_sites_spec() -> Vec<M5HookSite> {
    let ldi_sites: &[(&str, u32, [u8; 6], u32)] = &[
        ("matrix_cm", 0x004D_3770, [0x9F, 0x8C, 0x00, 0x53, 0xC1, 0x78], VA_MATRIX_HOOK),
        ("matrix_std", 0x004D_3782, [0x9F, 0x8C, 0x00, 0x53, 0xBE, 0xF0], VA_MATRIX_HOOK),
        ("lutsel", 0x004E_6414, [0x9F, 0x8C, 0x00, 0x49, 0x50, 0xE0], VA_LUTSEL_HOOK),
        ("mcas", 0x004E_6424, [0x9F, 0x8C, 0x00, 0x4B, 0x35, 0x46], VA_MCAS_HOOK),
        ("cs_set", 0x004D_C8F6, [0x9F, 0x8C, 0x00, 0x49, 0x76, 0x74], VA_CS_SET_HOOK),
        ("cs_exf", 0x004D_76E2, [0x9F, 0x8C, 0x00, 0x4D, 0x4F, 0xF4], VA_CS_EXF_HOOK),
        ("ipc_unpack", 0x004E_2862, [0x9F, 0x8C, 0x00, 0x4D, 0xCC, 0x48], VA_IPC_UNPK_HOOK),
        ("exif_cs", 0x0051_47C4, [0x9F, 0x8C, 0x00, 0x51, 0x2E, 0x30], VA_EXIF_CS_HOOK),
        ("spatial_drv", 0x004D_7222, [0x9F, 0x8C, 0x00, 0x4D, 0xD5, 0x5C], VA_SPATIAL_DRV),
        ("crop_enc", 0x004D_4120, [0x9F, 0x8C, 0x00, 0x4D, 0x84, 0x96], VA_CROP_ENC_HOOK),
        ("crop_prev", 0x004D_73D2, [0x9F, 0x8C, 0x00, 0x4D, 0x38, 0xAA], VA_CROP_PREV_HOOK),
        ("sgain_build", 0x004E_94BA, [0x9F, 0x8C, 0x00, 0x53, 0xDD, 0xE4], VA_SGAIN_BUILD_HOOK),
        ("sgain_mod", 0x0054_6D06, [0x9F, 0x8C, 0x00, 0x53, 0x07, 0xD6], VA_SGAIN_MOD_HOOK),
        ("iq_hn_stage", 0x004D_6EE0, [0x9F, 0x8C, 0x00, 0x54, 0x19, 0xBC], VA_IQ_HN_STAGE),
        ("iq_ynr", 0x0049_7810, [0x9F, 0x8C, 0x00, 0x4B, 0x28, 0xC4], VA_IQ_YNR_HOOK),
        ("iq_spr", 0x004E_5C42, [0x9F, 0x8C, 0x00, 0x53, 0x1C, 0xFC], VA_IQ_SPR_HOOK),
        ("iq_sharp", 0x004E_60B2, [0x9F, 0x8C, 0x00, 0x49, 0x7F, 0x24], VA_IQ_SHARP_HOOK),
        ("iq_contrast", 0x004D_C884, [0x9F, 0x8C, 0x00, 0x49, 0x79, 0xA0], VA_IQ_CONTRAST_HOOK),
    ];
    let mut out = Vec::with_capacity(ldi_sites.len() + 3);
    for &(name, site_va, expected, dst) in ldi_sites {
        out.push(M5HookSite {
            name,
            site_va,
            expect_bytes: expected.to_vec(),
            patch_bytes: ldi32_r12(dst).to_vec(),
            target_va: Some(dst),
            kind: M5HookKind::Ldi32R12,
        });
    }
    // inline 8 B jump patches at HN threshold getters (0x540A70 & 0x540A90, single caller 0x540E28 across all 3 models)
    let hn_get_orig: [u8; 8] = [0xCA, 0x00, 0xAF, 0x07, 0x9F, 0x81, 0x00, 0x57];
    for (name, site_va, dst) in [
        ("iq_hn_get0", 0x0054_0A70u32, VA_IQ_HN_GET0),
        ("iq_hn_get1", 0x0054_0A90u32, VA_IQ_HN_GET1),
    ] {
        let mut patch = Vec::with_capacity(8);
        patch.extend_from_slice(&ldi32_r12(dst));
        patch.extend_from_slice(&[0x97, 0x0C]); // jmp @r12
        out.push(M5HookSite {
            name,
            site_va,
            expect_bytes: hn_get_orig.to_vec(),
            patch_bytes: patch,
            target_va: Some(dst),
            kind: M5HookKind::InlineJmpR12,
        });
    }
    // inline x3f exif/makernote cs mask @ 0x514680
    let x3f_orig: [u8; 22] = [
        0xa8, 0x10, 0xe2, 0x09, 0x20, 0x50, 0xc9, 0x4d, 0x00, 0x00, 0xa8,
        0x20, 0xe2, 0x04, 0x20, 0x50, 0xc0, 0x11, 0xc9, 0x4d, 0x10, 0x01,
    ];
    let x3f_patch: [u8; 22] = [
        0xc0, 0x31, 0x82, 0x10, 0xa8, 0x20, 0xe2, 0x01, 0xc0, 0x10, 0x20,
        0x51, 0xc9, 0x4d, 0x10, 0x10, 0x9f, 0xa0, 0x9f, 0xa0, 0x9f, 0xa0,
    ];
    out.push(M5HookSite {
        name: "x3f_cs_mask",
        site_va: 0x0051_4680,
        expect_bytes: x3f_orig.to_vec(),
        patch_bytes: x3f_patch.to_vec(),
        target_va: None,
        kind: M5HookKind::InlineCode,
    });
    out
}

fn bank_a_data_regions() -> Vec<M5DataRegion> {
    let total_modes = (PACKED_SD0 - FILM_MODE0) as u32 + 8;
    let meta_modes = u32::from(PACKED_MAX - FILM_MODE0) + 1;
    let color_slots = 132u32;
    let mcas_slots = 10 + color_slots;
    let bw_slots = 40u32;
    let reg = |name: &'static str, va: u32, len: u32, limit: u32| M5DataRegion { name, va, limit, len };
    vec![
        reg("halo_opt_lut", VA_HALO_OPT_LUT, 256, VA_GRAIN_ENVS),
        reg("grain_envs", VA_GRAIN_ENVS, 768, VA_MODE_META),
        reg("mode_meta", VA_MODE_META, meta_modes * 4, VA_MONO_TABLE),
        reg("mono_table", VA_MONO_TABLE, (MONO_FILTER_Q7.len() * 20) as u32, VA_MCAS_IDENT),
        reg("mcas_ident", VA_MCAS_IDENT, 0x1AE, VA_SD_PATH_TMPL),
        reg("sd_path_tmpl", VA_SD_PATH_TMPL, 12, VA_FX_LEVELS),
        reg("fx_levels", VA_FX_LEVELS, 8, VA_CLAMP_LUT),
        reg("clamp_lut", VA_CLAMP_LUT, 1024, VA_CMCM_TABLE),
        reg("cmcm_table", VA_CMCM_TABLE, total_modes * 32, VA_CROP_SIZES),
        reg("crop_sizes", VA_CROP_SIZES, (CROP_SIZES.len() * 4) as u32, VA_CROP_TABLE),
        reg("crop_table", VA_CROP_TABLE, (CROP_SIZES.len() * 6 * 8) as u32, VA_CROP_GRID),
        reg("crop_grid", VA_CROP_GRID, (CROP_GRIDS.len() * 2) as u32, VA_CROP_LOOKUP),
        reg("mcas_srgb", VA_MCAS_SRGB, mcas_slots * MCAS_STRIDE, VA_MCAS_ARGB),
        reg("mcas_argb", VA_MCAS_ARGB, mcas_slots * MCAS_STRIDE, VA_LUTS_SRGB),
        reg("luts_srgb", VA_LUTS_SRGB, total_modes * LUT1D_PACKED_STRIDE as u32, VA_LUTS_ARGB),
        reg("luts_argb", VA_LUTS_ARGB, total_modes * LUT1D_PACKED_STRIDE as u32, VA_BW_TONER_40),
        reg("bw_toner_40", VA_BW_TONER_40, bw_slots * 512, VA_LUT3D_SRGB),
        reg("lut3d_srgb", VA_LUT3D_SRGB, color_slots * LUT3D_STRIDE as u32, VA_LUT3D_ARGB),
        reg("lut3d_argb", VA_LUT3D_ARGB, color_slots * LUT3D_STRIDE as u32, VA_NEG_META_SUB),
        reg("neg_affine", VA_NEG_AFFINE, 21, VA_NEG_CMCM_TABLE),
        reg("neg_cmcm_table", VA_NEG_CMCM_TABLE, (NEG_FLAT_COUNT * 32) as u32, VA_NEG_LUTS_SRGB),
        reg("neg_luts_srgb", VA_NEG_LUTS_SRGB, (NEG_FLAT_COUNT * LUT1D_PACKED_STRIDE) as u32, VA_NEG_LUTS_ARGB),
        reg("neg_luts_argb", VA_NEG_LUTS_ARGB, (NEG_FLAT_COUNT * LUT1D_PACKED_STRIDE) as u32, VA_STR_ALPHA_Q8),
        reg("str_alpha_q8", VA_STR_ALPHA_Q8, (EFFECT_ALPHA_Q8.len() * 2) as u32, VA_STOCK_CMCM_Q10),
        reg("stock_cmcm_q10", VA_STOCK_CMCM_Q10, (STOCK_CMCM_Q10.len() * 32) as u32, VA_ARGB_STD_LUT),
        reg("argb_std_lut", VA_ARGB_STD_LUT, 4096, VA_STR_CS_SET),
        reg("hdf_opt_lut", VA_HDF_OPT_LUT, 256, VA_HDF_LEVELS),
        reg("hdf_levels", VA_HDF_LEVELS, 4, VA_IPC_UNPK_EXT),
        reg("quartz_lut", VA_QUARTZ_LUT, 1024, VA_QUARTZ_GLYPHS),
        reg(
            "quartz_glyphs",
            VA_QUARTZ_GLYPHS,
            (quartz::QUARTZ_GLYPH_COUNT * quartz::QUARTZ_GLYPH_W * quartz::QUARTZ_GLYPH_H) as u32,
            VA_GRAIN_FAST,
        ),
        reg("fp_cmcm_table", VA_FP_CMCM_TABLE, (FP_MODE_COUNT * 32) as u32, VA_FP_MCAS_SRGB),
        reg("fp_mcas_srgb", VA_FP_MCAS_SRGB, 4 * MCAS_STRIDE, VA_FP_MCAS_ARGB),
        reg("fp_mcas_argb", VA_FP_MCAS_ARGB, 4 * MCAS_STRIDE, VA_FP_LUT3D_SRGB),
        reg("fp_lut3d_srgb", VA_FP_LUT3D_SRGB, (4 * LUT3D_STRIDE) as u32, VA_FP_LUT3D_ARGB),
        reg("fp_lut3d_argb", VA_FP_LUT3D_ARGB, (4 * LUT3D_STRIDE) as u32, VA_FP_LUTS_SRGB),
        reg("fp_luts_srgb", VA_FP_LUTS_SRGB, (FP_MODE_COUNT * LUT1D_PACKED_STRIDE) as u32, VA_FP_LUTS_ARGB),
        reg("fp_luts_argb", VA_FP_LUTS_ARGB, (FP_MODE_COUNT * LUT1D_PACKED_STRIDE) as u32, VA_FP_TONER),
        reg("fp_toner", VA_FP_TONER, 8 * 512, VA_CMCM_INVG_Q10),
        reg("cmcm_invg_q10", VA_CMCM_INVG_Q10, 256 * 2, VA_SGAIN_BUILD_HOOK),
        reg("vig_coeffs", VA_VIG_COEFFS, (VIG_COEFFS_Q10.len() * 2) as u32, VA_AFN_HOOK),
        reg("afn_sizes", VA_AFN_SIZES, (AFN_SIZES.len() * 48) as u32, VA_AFN_PROFILE),
        reg("afn_profile", VA_AFN_PROFILE, 20, VA_IQ_IPC_EXT),
        reg("afn_rot_lut", VA_AFN_ROT_LUT, 32 * 8, VA_IQ_DR_IDX),
        reg("iq_dr_idx", VA_IQ_DR_IDX, 2 * 4096 * 2, VA_IQ_DR_IDX_END),
        reg("btop_q7", VA_BTOP_Q7, 20, VA_MATRIX_BODY),
        reg("iq_dr_tbl", VA_IQ_DR_TBL, VA_IQ_DR_TBL_END - VA_IQ_DR_TBL, VA_IQ_DR_TBL_END),
    ]
}

fn scratch_slots_spec() -> Vec<M5ScratchSlot> {
    use ScratchPhase as P;
    let s = |name: &'static str, va: u32, len: u32, phases: u8| M5ScratchSlot { name, va, len, phases };
    vec![
        // 1-cycle CPU-local SRAM (dead T01 boot stack 0x0000_8F3C..0x0000_96EC)
        s("SCRATCH_CLAMP_LUT", 0x0000_8F40, 1024, P::SPATIAL_DRIVER | P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_GRAIN_SCALE", 0x0000_9340, 256, P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_BLUR_LINE", 0x0000_9440, 256, P::YCC_ENGINE),
        s("SCRATCH_HDF_CB_1D", 0x0000_9540, 84, P::YCC_ENGINE),
        s("SCRATCH_HDF_CR_1D", 0x0000_9594, 84, P::YCC_ENGINE),
        s("SCRATCH_SF_CBCR_1D", 0x0000_94E4, 324, P::SCATTER_FAST),
        s("SCRATCH_FAST_FRAME_YCC", 0x0000_95F0, 208, P::YCC_ENGINE),
        s("SCRATCH_FAST_FRAME_SF", 0x0000_9638, 136, P::SCATTER_FAST),
        s("SCRATCH_NEG_CLAMP_CB", 0x0000_9340, 256, P::NEG_INV),
        s("SCRATCH_NEG_CLAMP_CR", 0x0000_9440, 256, P::NEG_INV),
        // on-chip Work SRAM (NOR-flasher SRAM 0x6A01_0000..0x6A01_04D8 + stage[4] 0x6A01_9D00..0x6A01_C800)
        s("SCRATCH_TONER_BUF", 0x6A01_0000, 512, P::STAGE2),
        s("SCRATCH_NEG_Y00", 0x6A01_0000, 1024, P::NEG_INV),
        s("SCRATCH_NEG_YM", 0x6A01_9D00, 1024, P::NEG_INV),
        s("SCRATCH_NEG_CB", 0x6A01_A100, 2048, P::NEG_INV),
        s("SCRATCH_NEG_CR", 0x6A01_A900, 2048, P::NEG_INV),
        s("SCRATCH_SF_ROW_CACHE", 0x6A01_0200, 480, P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_C41_WORK", 0x6A01_0400, 136, P::YCC_ENGINE),
        s("SCRATCH_SAK_VERTS_SRAM", 0x6A01_9D00, 5508, P::YCC_ENGINE),
        s("SCRATCH_SAK_CR_SRAM", 0x6A01_B284, 1377, P::YCC_ENGINE),
        s("SCRATCH_SAK_CACHE_SRAM", 0x6A01_B800, 4096, P::YCC_ENGINE),
        // SDRAM scratch (0x8010_0000..0x8017_6BC0)
        s("SCRATCH_HALO_GRID", 0x8010_0000, 0x1100, P::SPATIAL_DRIVER | P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_HALO_CORE", 0x8010_1100, 0x1100, P::SPATIAL_DRIVER | P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_FILL_GRID", 0x8010_2200, 0x1100, P::SPATIAL_DRIVER | P::YCC_ENGINE),
        s("SCRATCH_SD_LUT", 0x8010_3500, 0x1028, P::SPATIAL_DRIVER),
        s("SCRATCH_SD_NREAD", 0x8010_4540, 4, P::SPATIAL_DRIVER),
        s("SCRATCH_CROP_MODE", 0x8010_4544, 4, P::SPATIAL_DRIVER),
        s("SCRATCH_STRENGTH", 0x8010_4548, 4, P::IPC | P::STAGE2 | P::SPATIAL_DRIVER | P::YCC_ENGINE),
        s("SCRATCH_QUARTZ_DATE", 0x8010_454C, 4, P::IPC | P::SPATIAL_DRIVER),
        s("SCRATCH_SD_PATH", 0x8010_4550, 16, P::SPATIAL_DRIVER),
        s("SCRATCH_VIG_MODE", 0x8010_47E0, 4, P::STAGE2),
        s("SCRATCH_VIG_MAGIC", 0x8010_47E4, 4, P::STAGE2),
        s("SCRATCH_VIG_CACHED", 0x8010_47E8, 4, P::STAGE2),
        s("SCRATCH_VIG_EFF", 0x8010_47EC, 4, P::STAGE2),
        s("SCRATCH_SAK_STR", 0x8010_47F4, 4, P::SPATIAL_DRIVER),
        s("SCRATCH_SAK_MAGIC", 0x8010_47F8, 8, P::SPATIAL_DRIVER),
        s("SCRATCH_IQ_ACTIVE", 0x8010_4800, 4, P::STAGE2),
        s("SCRATCH_JOB_IQ", 0x8010_4840, 64, P::IPC | P::STAGE2),
        s("SCRATCH_RGB_LUT_R", 0x8010_5000, 4096, P::STAGE2),
        s("SCRATCH_RGB_LUT_G", 0x8010_6000, 4096, P::STAGE2),
        s("SCRATCH_RGB_LUT_B", 0x8010_7000, 4096, P::STAGE2),
        s("SCRATCH_TONER_RGB", 0x8010_8000, 768, P::STAGE2),
        s("SCRATCH_DR_LUT1D", 0x8010_9000, 4096, P::STAGE2),
        s("SCRATCH_SAK_VERTS", 0x8010_C800, 5508, P::SPATIAL_DRIVER | P::YCC_ENGINE),
        s("SCRATCH_SAK_CR", 0x8010_DD84, 1377, P::SPATIAL_DRIVER | P::YCC_ENGINE),
        s("SCRATCH_LUT1D_BUF", 0x8011_0000, 4096, P::STAGE2),
        s("SCRATCH_MAT_TMP", 0x8011_1200, 32, P::STAGE2),
        s("SCRATCH_HDF_CB", 0x8011_1300, 4352, P::SPATIAL_DRIVER | P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_HDF_CR", 0x8011_2400, 4352, P::SPATIAL_DRIVER | P::YCC_ENGINE | P::SCATTER_FAST),
        s("SCRATCH_AFN_CACHE", 0x8012_0000, 64, P::STAGE4_AFN),
        s("SCRATCH_AFN_DESC", 0x8012_0040, 5550 * 64, P::STAGE4_AFN),
    ]
}

fn parse_m5_addrs_equs(asm_dir: &Path) -> Result<Vec<M5EquSymbol>, String> {
    let path = asm_dir.join("addrs.inc");
    let src = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for (idx, raw) in src.lines().enumerate() {
        let code = raw.split("//").next().unwrap_or("").trim();
        let Some(rest) = code.strip_prefix(".equ") else {
            continue;
        };
        let Some((name, val_str)) = rest.trim().split_once(',') else {
            return Err(format!("addrs.inc:{}: malformed .equ '{code}'", idx + 1));
        };
        let val_str = val_str.trim();
        let va = if let Some(hex) = val_str.strip_prefix("0x").or_else(|| val_str.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16)
        } else {
            val_str.parse::<u32>()
        }
        .map_err(|_| format!("addrs.inc:{}: bad .equ value '{val_str}'", idx + 1))?;
        out.push(M5EquSymbol { name: name.trim().to_owned(), va });
    }
    Ok(out)
}

struct AssembledBankA {
    sections: Vec<(M5CodeRegion, Vec<u8>)>,
    matrix_bytes: usize,
    lutsel_bytes: usize,
    mcas_bytes: usize,
    misc_bytes: usize,
    crop_bytes: usize,
    ycc_bytes: usize,
    drv_bytes: usize,
    afn_bytes: usize,
    neg_bytes: usize,
    str_bytes: usize,
    scatter_bytes: usize,
    quartz_bytes: usize,
}

fn assemble_bank_a(asm_dir: &Path) -> Result<AssembledBankA, String> {
    let empty = HashMap::new();
    let mat_vas = HashMap::from([
        ("matrix_stub".into(), VA_MATRIX_HOOK),
        ("matrix_body".into(), VA_MATRIX_BODY),
    ]);
    let mut mat_secs = assemble_sections(&asm_dir.join("hooks/matrix.fr80"), &mat_vas, &empty)
        .map_err(|e| format!("hooks/matrix.fr80: {e}"))?;
    let lut_code = assemble_file(&asm_dir.join("hooks/lutsel.fr80"), VA_LUTSEL_HOOK, &empty)
        .map_err(|e| format!("hooks/lutsel.fr80: {e}"))?;
    let mcas_code = assemble_file(&asm_dir.join("hooks/mcas.fr80"), VA_MCAS_HOOK, &empty)
        .map_err(|e| format!("hooks/mcas.fr80: {e}"))?;
    let misc_vas = HashMap::from([
        ("cs_set".into(), VA_CS_SET_HOOK),
        ("cs_exf".into(), VA_CS_EXF_HOOK),
        ("ipc_unpack".into(), VA_IPC_UNPK_HOOK),
        ("ipc_unpack_ext".into(), VA_IPC_UNPK_EXT),
        ("exif_cs".into(), VA_EXIF_CS_HOOK),
    ]);
    let mut misc = assemble_sections(&asm_dir.join("hooks/exif.fr80"), &misc_vas, &empty)
        .map_err(|e| format!("hooks/exif.fr80: {e}"))?;
    let crop_vas = HashMap::from([
        ("crop_lookup".into(), VA_CROP_LOOKUP),
        ("crop_enc".into(), VA_CROP_ENC_HOOK),
        ("crop_prev".into(), VA_CROP_PREV_HOOK),
    ]);
    let mut crop = assemble_sections(&asm_dir.join("hooks/crop.fr80"), &crop_vas, &empty)
        .map_err(|e| format!("hooks/crop.fr80: {e}"))?;
    let ycc_code = assemble_file(&asm_dir.join("ycc.fr80"), VA_YCC_SUB, &empty)
        .map_err(|e| format!("ycc.fr80: {e}"))?;
    let drv_code = assemble_file(&asm_dir.join("spatial.fr80"), VA_SPATIAL_DRV, &empty)
        .map_err(|e| format!("spatial.fr80: {e}"))?;
    let afn_code = assemble_file(&asm_dir.join("hooks/afn.fr80"), VA_AFN_HOOK, &empty)
        .map_err(|e| format!("hooks/afn.fr80: {e}"))?;
    let neg_vas = HashMap::from([
        ("neg_meta".into(), VA_NEG_META_SUB),
        ("neg_inv".into(), VA_NEG_INV_SUB),
    ]);
    let mut neg = assemble_sections(&asm_dir.join("neg.fr80"), &neg_vas, &empty)
        .map_err(|e| format!("neg.fr80: {e}"))?;
    let str_vas = HashMap::from([
        ("str_cs_set".into(), VA_STR_CS_SET),
        ("str_blend_cmcm".into(), VA_STR_BLEND_CMCM),
        ("str_blend_mono".into(), VA_STR_BLEND_MONO),
        ("str_blend_lut1d".into(), VA_STR_BLEND_LUT1D),
        ("str_blend_mcas".into(), VA_STR_BLEND_MCAS),
        ("str_sak_expand".into(), VA_STR_SAK_EXPAND),
        ("str_blend_toner".into(), VA_STR_BLEND_TONER),
        ("str_sepia_scale".into(), VA_STR_SEPIA_SCALE),
        ("str_fp_spatial".into(), VA_STR_FP_SPATIAL),
    ]);
    let mut str_code = assemble_sections(&asm_dir.join("strength.fr80"), &str_vas, &empty)
        .map_err(|e| format!("strength.fr80: {e}"))?;
    let scatter_vas = HashMap::from([
        ("blur_121".into(), VA_SCATTER_BLUR121),
        ("blur_5tap_sym".into(), VA_SCATTER_BLUR5SYM),
        ("hdf_pyr".into(), VA_SCATTER_HDF_PYR),
        ("scatter_fast".into(), VA_SCATTER_FAST),
        ("grain_fast".into(), VA_GRAIN_FAST),
    ]);
    let mut scatter_code = assemble_sections(&asm_dir.join("scatter.fr80"), &scatter_vas, &empty)
        .map_err(|e| format!("scatter.fr80: {e}"))?;
    let quartz_code = assemble_file(&asm_dir.join("quartz.fr80"), VA_QUARTZ_IMPRINT, &empty)
        .map_err(|e| format!("quartz.fr80: {e}"))?;
    let sgain_vas = HashMap::from([
        ("sgain_build_hook".into(), VA_SGAIN_BUILD_HOOK),
        ("sgain_mod_hook".into(), VA_SGAIN_MOD_HOOK),
    ]);
    let mut sgain = assemble_sections(&asm_dir.join("hooks/sgain.fr80"), &sgain_vas, &empty)
        .map_err(|e| format!("hooks/sgain.fr80: {e}"))?;
    let iq_vas = HashMap::from([
        ("iq_ipc_ext".into(), VA_IQ_IPC_EXT),
        ("iq_hn_stage".into(), VA_IQ_HN_STAGE),
        ("iq_hn_get0".into(), VA_IQ_HN_GET0),
        ("iq_hn_get1".into(), VA_IQ_HN_GET1),
        ("iq_ynr_hook".into(), VA_IQ_YNR_HOOK),
        ("iq_spr_hook".into(), VA_IQ_SPR_HOOK),
        ("iq_sharp_hook".into(), VA_IQ_SHARP_HOOK),
        ("iq_contrast_hook".into(), VA_IQ_CONTRAST_HOOK),
        ("iq_lut1d_commit".into(), VA_IQ_LUT1D_COMMIT),
        ("iq_toner_lut1d".into(), VA_IQ_TONER_LUT1D),
        ("iq_dr_fit".into(), VA_IQ_DR_FIT),
    ]);
    let mut iq_code = assemble_sections(&asm_dir.join("hooks/iq.fr80"), &iq_vas, &empty)
        .map_err(|e| format!("hooks/iq.fr80: {e}"))?;

    let take = |map: &mut HashMap<String, Vec<u8>>, file: &str, sec: &str| -> Result<Vec<u8>, String> {
        map.remove(sec).ok_or_else(|| format!("{file}: missing {sec} section"))
    };
    let matrix_bytes = mat_secs.values().map(Vec::len).sum();
    let lutsel_bytes = lut_code.len();
    let mcas_bytes = mcas_code.len();
    let misc_bytes = misc.values().map(Vec::len).sum();
    let crop_bytes = crop.values().map(Vec::len).sum();
    let ycc_bytes = ycc_code.len();
    let drv_bytes = drv_code.len();
    let afn_bytes = afn_code.len();
    let neg_bytes = neg.values().map(Vec::len).sum();
    let str_bytes = str_code.values().map(Vec::len).sum();
    let scatter_bytes = scatter_code.values().map(Vec::len).sum();
    let quartz_bytes = quartz_code.len();

    let raw: Vec<(&'static str, u32, u32, Vec<u8>)> = vec![
        ("hook_matrix", VA_MATRIX_HOOK, VA_LUTSEL_HOOK, take(&mut mat_secs, "hooks/matrix.fr80", "matrix_stub")?),
        ("matrix_body", VA_MATRIX_BODY, VA_MATRIX_BODY_END, take(&mut mat_secs, "hooks/matrix.fr80", "matrix_body")?),
        ("hook_lutsel", VA_LUTSEL_HOOK, VA_MCAS_HOOK, lut_code),
        ("hook_mcas", VA_MCAS_HOOK, VA_CS_SET_HOOK, mcas_code),
        ("cs_set", VA_CS_SET_HOOK, VA_CS_EXF_HOOK, take(&mut misc, "hooks/exif.fr80", "cs_set")?),
        ("cs_exf", VA_CS_EXF_HOOK, VA_IPC_UNPK_HOOK, take(&mut misc, "hooks/exif.fr80", "cs_exf")?),
        ("ipc_unpack", VA_IPC_UNPK_HOOK, VA_SPATIAL_DRV, take(&mut misc, "hooks/exif.fr80", "ipc_unpack")?),
        ("ycc", VA_YCC_SUB, VA_YCC_END, ycc_code),
        ("spatial", VA_SPATIAL_DRV, VA_HALO_OPT_LUT, drv_code),
        ("afn", VA_AFN_HOOK, VA_AFN_SIZES, afn_code),
        ("crop_lookup", VA_CROP_LOOKUP, VA_CROP_ENC_HOOK, take(&mut crop, "hooks/crop.fr80", "crop_lookup")?),
        ("crop_enc", VA_CROP_ENC_HOOK, VA_CROP_PREV_HOOK, take(&mut crop, "hooks/crop.fr80", "crop_enc")?),
        ("crop_prev", VA_CROP_PREV_HOOK, VA_EXIF_CS_HOOK, take(&mut crop, "hooks/crop.fr80", "crop_prev")?),
        ("exif_cs", VA_EXIF_CS_HOOK, VA_MCAS_SRGB, take(&mut misc, "hooks/exif.fr80", "exif_cs")?),
        ("neg_meta", VA_NEG_META_SUB, VA_NEG_INV_SUB, take(&mut neg, "neg.fr80", "neg_meta")?),
        ("neg_inv", VA_NEG_INV_SUB, VA_NEG_AFFINE, take(&mut neg, "neg.fr80", "neg_inv")?),
        ("str_cs_set", VA_STR_CS_SET, VA_STR_BLEND_CMCM, take(&mut str_code, "strength.fr80", "str_cs_set")?),
        ("str_blend_cmcm", VA_STR_BLEND_CMCM, VA_STR_BLEND_MONO, take(&mut str_code, "strength.fr80", "str_blend_cmcm")?),
        ("str_blend_mono", VA_STR_BLEND_MONO, VA_STR_BLEND_LUT1D, take(&mut str_code, "strength.fr80", "str_blend_mono")?),
        ("str_blend_lut1d", VA_STR_BLEND_LUT1D, VA_STR_BLEND_MCAS, take(&mut str_code, "strength.fr80", "str_blend_lut1d")?),
        ("str_blend_mcas", VA_STR_BLEND_MCAS, VA_STR_SAK_EXPAND, take(&mut str_code, "strength.fr80", "str_blend_mcas")?),
        ("str_sak_expand", VA_STR_SAK_EXPAND, VA_STR_BLEND_TONER, take(&mut str_code, "strength.fr80", "str_sak_expand")?),
        ("str_blend_toner", VA_STR_BLEND_TONER, VA_STR_SEPIA_SCALE, take(&mut str_code, "strength.fr80", "str_blend_toner")?),
        ("str_sepia_scale", VA_STR_SEPIA_SCALE, VA_STR_FP_SPATIAL, take(&mut str_code, "strength.fr80", "str_sepia_scale")?),
        ("str_fp_spatial", VA_STR_FP_SPATIAL, VA_STR_CODE_END, take(&mut str_code, "strength.fr80", "str_fp_spatial")?),
        ("ipc_unpack_ext", VA_IPC_UNPK_EXT, VA_SCATTER_BLUR121, take(&mut misc, "hooks/exif.fr80", "ipc_unpack_ext")?),
        ("blur_121", VA_SCATTER_BLUR121, VA_SCATTER_BLUR5SYM, take(&mut scatter_code, "scatter.fr80", "blur_121")?),
        ("blur_5tap_sym", VA_SCATTER_BLUR5SYM, VA_SCATTER_HDF_PYR, take(&mut scatter_code, "scatter.fr80", "blur_5tap_sym")?),
        ("hdf_pyr", VA_SCATTER_HDF_PYR, VA_QUARTZ_IMPRINT, take(&mut scatter_code, "scatter.fr80", "hdf_pyr")?),
        ("quartz_imprint", VA_QUARTZ_IMPRINT, VA_QUARTZ_LUT, quartz_code),
        ("grain_fast", VA_GRAIN_FAST, VA_GRAIN_FAST_END, take(&mut scatter_code, "scatter.fr80", "grain_fast")?),
        ("scatter_fast", VA_SCATTER_FAST, VA_SCATTER_FAST_END, take(&mut scatter_code, "scatter.fr80", "scatter_fast")?),
        ("sgain_build_hook", VA_SGAIN_BUILD_HOOK, VA_SGAIN_MOD_HOOK, take(&mut sgain, "hooks/sgain.fr80", "sgain_build_hook")?),
        ("sgain_mod_hook", VA_SGAIN_MOD_HOOK, VA_VIG_COEFFS, take(&mut sgain, "hooks/sgain.fr80", "sgain_mod_hook")?),
        ("iq_ipc_ext", VA_IQ_IPC_EXT, VA_IQ_HN_STAGE, take(&mut iq_code, "hooks/iq.fr80", "iq_ipc_ext")?),
        ("iq_hn_stage", VA_IQ_HN_STAGE, VA_IQ_HN_GET0, take(&mut iq_code, "hooks/iq.fr80", "iq_hn_stage")?),
        ("iq_hn_get0", VA_IQ_HN_GET0, VA_IQ_HN_GET1, take(&mut iq_code, "hooks/iq.fr80", "iq_hn_get0")?),
        ("iq_hn_get1", VA_IQ_HN_GET1, VA_IQ_YNR_HOOK, take(&mut iq_code, "hooks/iq.fr80", "iq_hn_get1")?),
        ("iq_ynr_hook", VA_IQ_YNR_HOOK, VA_IQ_SPR_HOOK, take(&mut iq_code, "hooks/iq.fr80", "iq_ynr_hook")?),
        ("iq_spr_hook", VA_IQ_SPR_HOOK, VA_IQ_SHARP_HOOK, take(&mut iq_code, "hooks/iq.fr80", "iq_spr_hook")?),
        ("iq_sharp_hook", VA_IQ_SHARP_HOOK, VA_IQ_CONTRAST_HOOK, take(&mut iq_code, "hooks/iq.fr80", "iq_sharp_hook")?),
        ("iq_contrast_hook", VA_IQ_CONTRAST_HOOK, VA_IQ_LUT1D_COMMIT, take(&mut iq_code, "hooks/iq.fr80", "iq_contrast_hook")?),
        ("iq_lut1d_commit", VA_IQ_LUT1D_COMMIT, VA_IQ_TONER_LUT1D, take(&mut iq_code, "hooks/iq.fr80", "iq_lut1d_commit")?),
        ("iq_toner_lut1d", VA_IQ_TONER_LUT1D, VA_IQ_TONER_LUT1D_END, take(&mut iq_code, "hooks/iq.fr80", "iq_toner_lut1d")?),
        ("iq_dr_fit", VA_IQ_DR_FIT, VA_IQ_DR_FIT_END, take(&mut iq_code, "hooks/iq.fr80", "iq_dr_fit")?),
    ];
    let mut sections = Vec::with_capacity(raw.len());
    for (name, va, limit, code) in raw {
        if va < VA_BANK_A_START || limit > VA_NOR_END {
            return Err(format!("M5Slave {name} ({va:#08x}..{limit:#08x}) outside Bank A"));
        }
        if code.len() > (limit - va) as usize {
            return Err(format!("M5Slave {name} ({} B) overflows slot 0x{va:06X}..0x{limit:06X}", code.len()));
        }
        sections.push((M5CodeRegion { name, va, limit, len: code.len() as u32 }, code));
    }
    Ok(AssembledBankA {
        sections,
        matrix_bytes,
        lutsel_bytes,
        mcas_bytes,
        misc_bytes,
        crop_bytes,
        ycc_bytes,
        drv_bytes,
        afn_bytes,
        neg_bytes,
        str_bytes,
        scatter_bytes,
        quartz_bytes,
    })
}

pub fn extract_stock_s2(stock_firm: &[u8]) -> Result<(Option<CameraModel>, &[u8]), String> {
    if stock_firm.len() == S2_LEN && &stock_firm[0..16] == b"SIGMA.CODSLRSD15" {
        return Ok((None, stock_firm));
    }
    let model = CameraModel::from_pkg_bytes(stock_firm)
        .ok_or_else(|| "stock firmware is neither a raw Firm.bin nor a Merrill (DP1M/DP2M/DP3M) package".to_owned())?;
    let s2_off = model.s2_off();
    if stock_firm.len() < s2_off + S2_LEN {
        return Err(format!("{} package too small for M5Slave section", model.name()));
    }
    let s2_stock = &stock_firm[s2_off..s2_off + S2_LEN];
    if &s2_stock[0..16] != b"SIGMA.CODSLRSD15" {
        return Err("unexpected M5Slave header magic".into());
    }
    Ok((Some(model), s2_stock))
}

fn manifest_from_parts(
    code_regions: Vec<M5CodeRegion>,
    hook_sites: Vec<M5HookSite>,
    equ_symbols: Vec<M5EquSymbol>,
) -> M5BuildManifest {
    let mut entry_points = Vec::new();
    for site in &hook_sites {
        if let Some(dst) = site.target_va
            && !entry_points.contains(&dst)
        {
            entry_points.push(dst);
        }
    }
    M5BuildManifest {
        bank_a_start: VA_BANK_A_START,
        bank_a_used_end: VA_BANK_A_USED_END,
        nor_end: VA_NOR_END,
        code_regions,
        bank_b_code_regions: Vec::new(),
        data_regions: bank_a_data_regions(),
        hook_sites,
        entry_points,
        scratch_slots: scratch_slots_spec(),
        equ_symbols,
    }
}

#[cfg(test)]
fn default_m5_asm_dir() -> std::path::PathBuf {
    let local = Path::new("firmware/m5");
    if local.join("addrs.inc").is_file() {
        return local.to_path_buf();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/m5")
}

/// build the single-source M5Slave audit manifest from an explicit `firmware/m5` directory
pub fn m5_build_manifest_in(stock_firm: &[u8], asm_dir: &Path, _cfg: &Config) -> Result<M5BuildManifest, String> {
    let (_, s2_stock) = extract_stock_s2(stock_firm)?;
    check_stock_instructions(s2_stock)?;
    let hook_sites = hook_sites_spec();
    for site in &hook_sites {
        let o = va_off(site.site_va);
        if s2_stock[o..o + site.expect_bytes.len()] != site.expect_bytes[..] {
            return Err(format!("hook site '{}' mismatch @ 0x{:06X}", site.name, site.site_va));
        }
    }
    let assembled = assemble_bank_a(asm_dir)?;
    let code_regions = assembled.sections.into_iter().map(|(r, _)| r).collect();
    let equ_symbols = parse_m5_addrs_equs(asm_dir)?;
    Ok(manifest_from_parts(code_regions, hook_sites, equ_symbols))
}

/// build the single-source M5Slave audit manifest (accepts either a full Merrill firmware package or raw `Firm.bin`)
#[cfg(test)]
pub fn m5_build_manifest(stock_firm: &[u8], cfg: &Config) -> Result<M5BuildManifest, String> {
    m5_build_manifest_in(stock_firm, &default_m5_asm_dir(), cfg)
}

pub fn build_m5(fw_raw: &[u8], pack: &FilmPack, asm_dir: &Path, cfg: &Config) -> Result<Vec<u8>, String> {
    build_m5_with_manifest(fw_raw, pack, asm_dir, cfg).map(|(s2, _)| s2)
}

pub fn build_m5_with_manifest(
    fw_raw: &[u8],
    pack: &FilmPack,
    asm_dir: &Path,
    cfg: &Config,
) -> Result<(Vec<u8>, M5BuildManifest), String> {
    let (model, s2_stock) = extract_stock_s2(fw_raw)?;
    let model = model.ok_or_else(|| "stock firmware is not a Merrill (DP1M/DP2M/DP3M) package".to_owned())?;
    let mut s2 = s2_stock.to_vec();

    if s2[va_off(VA_BANK_A_START)..va_off(VA_NOR_END)].iter().any(|&b| b != 0) {
        return Err("M5Slave Bank A free flash (0x5D0000..0x800000) is not zero".into());
    }

    check_stock_instructions(&s2)?;

    let hook_sites = hook_sites_spec();
    for site in &hook_sites {
        let o = va_off(site.site_va);
        if s2[o..o + site.expect_bytes.len()] != site.expect_bytes[..] {
            return Err(format!("hook site '{}' ({:?}) mismatch @ 0x{:06X}", site.name, site.kind, site.site_va));
        }
        s2[o..o + site.patch_bytes.len()].copy_from_slice(&site.patch_bytes);
    }

    // iso 50 jpeg highlight-neutralization + nr calibration (stock slot 0 was left untuned across dp1m/dp2m/dp3m):
    // 1. hn b2y alpha ramp (0x5728b0/950/9f0[0]): scale iso 100 (1200,950) by 0.5x -> (600,475) for fpga 0x01ff gain
    let hn_orig: [u8; 8] = [0x04, 0xB0, 0x03, 0xB6, 0x00, 0x00, 0x00, 0x01];
    let hn_patch: [u8; 8] = [0x02, 0x58, 0x01, 0xDB, 0x00, 0x00, 0x00, 0x01];
    for va in [0x0057_28B0u32, 0x0057_2950, 0x0057_29F0] {
        let o = va_off(va);
        if s2[o..o + 8] != hn_orig {
            return Err(format!("ISO 50 HN table mismatch @ 0x{va:06X}"));
        }
        s2[o..o + 8].copy_from_slice(&hn_patch);
    }
    // 2. mbch mode-0 chroma nr table (0x5c5788[0]): fix stray (6,5) -> (1,1) matching iso 100..6400
    let mbch_orig: [u8; 4] = [0x00, 0x06, 0x00, 0x05];
    let mbch_patch: [u8; 4] = [0x00, 0x01, 0x00, 0x01];
    let mo = va_off(0x005C_5788);
    if s2[mo..mo + 4] != mbch_orig {
        return Err("ISO 50 MBch table mismatch @ 0x5C5788".into());
    }
    s2[mo..mo + 4].copy_from_slice(&mbch_patch);
    // 3. spr spatial nr .data init (0x0c5dc0 -> 0x80005dc0[0]): replace [1,1,3,3] stub with calibrated -1 ev floor
    let spr_orig: [u8; 28] = [
        1, 1, 3, 3, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0,
        1, 1, 3, 3, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let spr_patch: [u8; 28] = [
        6, 6, 14, 14, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0,
        18, 9, 18, 9, 1, 3, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let so = va_off(0x000C_5DC0);
    if s2[so..so + 28] != spr_orig {
        return Err("ISO 50 SPR NR table mismatch @ 0x0C5DC0".into());
    }
    s2[so..so + 28].copy_from_slice(&spr_patch);

    let assembled = assemble_bank_a(asm_dir)?;
    let mut code_regions = Vec::with_capacity(assembled.sections.len());
    for (region, code) in assembled.sections {
        let o = va_off(region.va);
        s2[o..o + code.len()].copy_from_slice(&code);
        code_regions.push(region);
    }
    let equ_symbols = parse_m5_addrs_equs(asm_dir)?;
    let manifest = manifest_from_parts(code_regions, hook_sites, equ_symbols);
    println!(
        "  [M5Slave FR80] matrix={}B, lutsel={}B, mcas={}B, ipc/exif={}B, crop={}B, ycc={}B, spatial={}B, afn={}B, neg={}B, strength={}B, scatter={}B, quartz={}B | Bank A {}/{} B ({} KiB free), Bank B 0 B",
        assembled.matrix_bytes,
        assembled.lutsel_bytes,
        assembled.mcas_bytes,
        assembled.misc_bytes,
        assembled.crop_bytes,
        assembled.ycc_bytes,
        assembled.drv_bytes,
        assembled.afn_bytes,
        assembled.neg_bytes,
        assembled.str_bytes,
        assembled.scatter_bytes,
        assembled.quartz_bytes,
        manifest.bank_a_used_end - manifest.bank_a_start,
        manifest.nor_end - manifest.bank_a_start,
        (manifest.nor_end - manifest.bank_a_used_end) / 1024
    );

    check_nor_tables(pack)?;

    for (si, &(w, h)) in CROP_SIZES.iter().enumerate() {
        let so = va_off(VA_CROP_SIZES + (si as u32) * 4);
        s2[so..so + 2].copy_from_slice(&w.to_be_bytes());
        s2[so + 2..so + 4].copy_from_slice(&h.to_be_bytes());
        for mode in 1..=6u32 {
            let r = crop_rect(w, h, mode).unwrap();
            let to = va_off(VA_CROP_TABLE + ((si as u32) * 6 + (mode - 1)) * 8);
            for (k, v) in r.iter().enumerate() {
                s2[to + k * 2..to + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
            }
        }
    }
    for (m, &(gw, gh)) in CROP_GRIDS.iter().enumerate() {
        let go = va_off(VA_CROP_GRID + (m as u32) * 2);
        s2[go] = gw;
        s2[go + 1] = gh;
    }

    // 384 zeros + 256 identity + 384 0xFF -> supports signed index [-384..+639] with zero underflow
    let mut clamp_tbl = [0u8; 1024];
    for i in 0..256 {
        clamp_tbl[384 + i] = i as u8;
    }
    clamp_tbl[640..].fill(255);
    s2[va_off(VA_CLAMP_LUT)..va_off(VA_CLAMP_LUT) + 1024].copy_from_slice(&clamp_tbl);
    s2[va_off(VA_HALO_OPT_LUT)..va_off(VA_HALO_OPT_LUT) + 256].copy_from_slice(&pack.rom_halo_lut);
    s2[va_off(VA_GRAIN_ENVS)..va_off(VA_GRAIN_ENVS) + 768].copy_from_slice(&pack.rom_grain_envs);
    s2[va_off(VA_SD_PATH_TMPL)..va_off(VA_SD_PATH_TMPL) + 12].copy_from_slice(b"D:\\LUT1.BIN\0");
    let fx_levels = [
        0u8,
        cfg.m5.grain_levels[0].clamp(1, 64),
        cfg.m5.grain_levels[1].clamp(1, 64),
        cfg.m5.grain_levels[2].clamp(1, 64),
        0u8,
        cfg.m5.halo_levels[0].max(1),
        cfg.m5.halo_levels[1].max(1),
        cfg.m5.halo_levels[2].max(1),
    ];
    s2[va_off(VA_FX_LEVELS)..va_off(VA_FX_LEVELS) + 8].copy_from_slice(&fx_levels);
    for (i, &c) in VIG_COEFFS_Q10.iter().enumerate() {
        let vo = va_off(VA_VIG_COEFFS + (i as u32) * 2);
        s2[vo..vo + 2].copy_from_slice(&c.to_be_bytes());
    }
    for (i, record) in (0..AFN_SIZES.len()).map(afn_size_record).enumerate() {
        for (j, value) in record.iter().enumerate() {
            let off = va_off(VA_AFN_SIZES + (i * 48 + j * 4) as u32);
            s2[off..off + 4].copy_from_slice(&value.to_be_bytes());
        }
    }
    s2[va_off(VA_AFN_PROFILE)..va_off(VA_AFN_PROFILE) + 4].copy_from_slice(b"AFN2");
    for (i, value) in afn_profile(model).iter().enumerate() {
        let off = va_off(VA_AFN_PROFILE + 4 + (i * 4) as u32);
        s2[off..off + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (q, &(cq, sq)) in build_afn_rot_lut().iter().enumerate() {
        let off = va_off(VA_AFN_ROT_LUT + (q as u32) * 8);
        s2[off..off + 4].copy_from_slice(&cq.to_be_bytes());
        s2[off + 4..off + 8].copy_from_slice(&sq.to_be_bytes());
    }
    let dr_start = va_off(VA_IQ_DR_IDX);
    let dr_end = va_off(VA_IQ_DR_IDX_END);
    for (dst, idx) in s2[dr_start..dr_end].as_chunks_mut::<2>().0.iter_mut().zip(build_iq_dr_idx().into_iter().flatten()) {
        *dst = idx.to_be_bytes();
    }
    let tbl_start = va_off(VA_IQ_DR_TBL);
    for (dst, v) in s2[tbl_start..va_off(VA_IQ_DR_TBL_END)].as_chunks_mut::<2>().0.iter_mut().zip(build_iq_dr_tbl()) {
        *dst = v.to_be_bytes();
    }
    // direct Q7 pure Foveon top-silicon photodiode matrix [0, 0, 128] (header 0x0200 + 9 x i16 BE)
    {
        let to = va_off(VA_BTOP_Q7);
        s2[to] = 0x02;
        s2[to + 1] = 0x00;
        let top_row: [i16; 9] = [0, 0, 128, 0, 0, 128, 0, 0, 128];
        for (j, v) in top_row.iter().enumerate() {
            s2[to + 2 + j * 2..to + 4 + j * 2].copy_from_slice(&v.to_be_bytes());
        }
    }
    s2[va_off(VA_HDF_OPT_LUT)..va_off(VA_HDF_OPT_LUT) + 256].copy_from_slice(&quartz::build_hdf_opt_lut());
    s2[va_off(VA_HDF_LEVELS)..va_off(VA_HDF_LEVELS) + 4].copy_from_slice(&quartz::HDF_LEVELS);
    s2[va_off(VA_QUARTZ_LUT)..va_off(VA_QUARTZ_LUT) + 1024].copy_from_slice(&quartz::build_quartz_lut());
    let qz_atlas = quartz::build_quartz_atlas();
    s2[va_off(VA_QUARTZ_GLYPHS)..va_off(VA_QUARTZ_GLYPHS) + qz_atlas.len()].copy_from_slice(&qz_atlas);
    let (aff_a, aff_b) = build_neg_affine_q8(cfg.m5.neg_mask.base, cfg.m5.neg_mask.dmax);
    let aff_off = va_off(VA_NEG_AFFINE);
    for (k, v) in aff_a.iter().enumerate() {
        s2[aff_off + k * 2..aff_off + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
    }
    s2[aff_off + 18..aff_off + 21].copy_from_slice(&aff_b);

    for (i, &(wr, wg, wb)) in MONO_FILTER_Q7.iter().enumerate() {
        let o = va_off(VA_MONO_TABLE + (i as u32) * 20);
        s2[o] = 0x02;
        s2[o + 1] = 0x00;
        let row = [wr, wg, wb, wr, wg, wb, wr, wg, wb];
        for (k, &v) in row.iter().enumerate() {
            s2[o + 2 + k * 2..o + 4 + k * 2].copy_from_slice(&v.to_be_bytes());
        }
    }

    let stock_std_lut = &s2_stock[va_off(0x0054_CC94)..va_off(0x0054_CC94) + 4096];
    let stock_bw_lut = &s2_stock[va_off(0x0055_2C94)..va_off(0x0055_2C94) + 4096];
    let stock_mcb = &s2_stock[va_off(0x0057_1368)..va_off(0x0057_1368) + 32];
    let stock_mcid = &s2_stock[va_off(0x0057_139C)..va_off(0x0057_139C) + 20];
    let argb_std_lut = build_argb_std_lut(stock_std_lut);
    for (k, &a) in EFFECT_ALPHA_Q8.iter().enumerate() {
        let ao = va_off(VA_STR_ALPHA_Q8 + (k as u32) * 2);
        s2[ao..ao + 2].copy_from_slice(&a.to_be_bytes());
    }
    for (k, mat) in STOCK_CMCM_Q10.iter().enumerate() {
        let co = va_off(VA_STOCK_CMCM_Q10 + (k as u32) * 32);
        for (j, v) in mat.iter().enumerate() {
            s2[co + j * 2..co + j * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
    s2[va_off(VA_ARGB_STD_LUT)..va_off(VA_ARGB_STD_LUT) + 4096].copy_from_slice(&argb_std_lut);

    let eye_q10: [i16; 9] = [1024, 0, 0, 0, 1024, 0, 0, 0, 1024];
    let mut ident_mck = [0i16; 108];
    for s in 0..12 {
        ident_mck[s * 9..s * 9 + 9].copy_from_slice(&eye_q10);
    }
    let ident_rec = build_mcas_struct(&ident_mck, stock_mcb, stock_mcid);
    s2[va_off(VA_MCAS_IDENT)..va_off(VA_MCAS_IDENT) + 0x1AE].copy_from_slice(&ident_rec);

    let write_mcas = |s2: &mut [u8], idx: usize, s: &[u8; 0x1AE], a: &[u8; 0x1AE]| {
        for (base, record) in [(VA_MCAS_SRGB, s), (VA_MCAS_ARGB, a)] {
            s2[va_off(base + idx as u32 * MCAS_STRIDE)..][..record.len()].copy_from_slice(record);
        }
    };

    let write_mode = |s2: &mut [u8], idx: usize, m: &Mode| {
        let co = va_off(VA_CMCM_TABLE + (idx as u32) * 32);
        for (k, v) in m.cmcm.iter().enumerate() {
            s2[co + k * 2..co + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
        let ls = va_off(VA_LUTS_SRGB + (idx * LUT1D_PACKED_STRIDE) as u32);
        let la = va_off(VA_LUTS_ARGB + (idx * LUT1D_PACKED_STRIDE) as u32);
        s2[ls..ls + LUT1D_PACKED_STRIDE].copy_from_slice(&pack_lut1d_512(&m.lut_s[..4096]));
        s2[la..la + LUT1D_PACKED_STRIDE].copy_from_slice(&pack_lut1d_512(&m.lut_a[..4096]));
        let mo = va_off(VA_MODE_META + (idx as u32) * 4);
        s2[mo..mo + 4].copy_from_slice(&scale_meta(m.meta, cfg));
    };

    let color = |cmcm, meta| Mode { cmcm, lut_s: stock_std_lut, lut_a: &argb_std_lut, meta };
    let mono = |meta| Mode { cmcm: eye_q10, lut_s: stock_bw_lut, lut_a: stock_bw_lut, meta };
    let quattro = [
        color(pack.dp2q_cmcm_4[0], [24, 0, 48, 0]),
        color(pack.dp2q_cmcm_4[1], [30, 0, 72, 0]),
        color(pack.dp2q_cmcm_4[2], [26, 0, 88, 2]),
        color(pack.dp2q_cmcm_4[3], [26, 0, 48, 0]),
        color(DP2Q_TEAL_ORANGE_CMCM_Q10, [32, 0, 80, 0]),
        mono([38, 2, 56, 1]),
        mono([38, 2, 56, 1]),
        mono([40, 2, 60, 1]),
        mono([42, 2, 64, 1]),
        mono([36, 2, 52, 1]),
    ];
    let teal_orange_mcas = build_mcas_struct(&pack.dp2q_to_mcas, stock_mcb, stock_mcid);
    for (idx, m) in quattro.iter().enumerate() {
        write_mode(&mut s2, idx, m);
        let record = if idx == 4 { &teal_orange_mcas } else { &ident_rec };
        write_mcas(&mut s2, idx, record, record);
    }

    let color_cal = par_map(&pack.color_recipes, |r| {
        (
            calibrate_lut_dp2m(&r.lut_srgb_raw, stock_std_lut),
            calibrate_lut_dp2m(&r.lut_argb_raw, stock_std_lut),
            build_mcas_struct(&r.mck_srgb_q10, stock_mcb, stock_mcid),
            build_mcas_struct(&r.mck_argb_q10, stock_mcb, stock_mcid),
        )
    });
    for ((c_i, r), (ls, la, ms, ma)) in pack.color_recipes.iter().enumerate().zip(&color_cal) {
        let idx = quattro.len() + c_i;
        write_mode(&mut s2, idx, &Mode { cmcm: r.cmcm_q10, lut_s: ls, lut_a: la, meta: r.meta });
        write_mcas(&mut s2, idx, ms, ma);
        let so = va_off(VA_LUT3D_SRGB + (c_i * LUT3D_STRIDE) as u32);
        let ao = va_off(VA_LUT3D_ARGB + (c_i * LUT3D_STRIDE) as u32);
        // the engine reads 3d lut bytes biased (s8 ^ 0x80) to skip sign extension
        for (o, lut) in [(so, &r.lut3d_srgb_q1), (ao, &r.lut3d_argb_q1)] {
            s2[o..o + lut.len()].iter_mut().zip(lut).for_each(|(d, &s)| *d = s ^ 0x80);
        }
    }

    let bw_bpc = cfg.m5.bw_black_point == BwBlackPoint::Display;
    let bw_cal = par_map(&pack.bw_recipes, |r| {
        let (s, a) = resolve_bw_luts(r, bw_bpc);
        (calibrate_lut_dp2m(&s, stock_std_lut), calibrate_lut_dp2m(&a, stock_std_lut))
    });
    for ((bw_i, r), (ls, la)) in pack.bw_recipes.iter().enumerate().zip(&bw_cal) {
        write_mode(&mut s2, (PACKED_BW0 - FILM_MODE0) as usize + bw_i, &Mode { cmcm: r.cmcm_q10, lut_s: ls, lut_a: la, meta: r.meta });
        let to = va_off(VA_BW_TONER_40 + (bw_i * 512) as u32);
        s2[to..to + 512].copy_from_slice(&r.toner_cb_cr);
    }

    let sd = Mode { cmcm: eye_q10, lut_s: stock_std_lut, lut_a: &argb_std_lut, meta: cfg.m5.sd_lut_defaults.meta() };
    for s_i in 0..8 {
        write_mode(&mut s2, (PACKED_SD0 - FILM_MODE0) as usize + s_i, &sd);
    }

    // paperless negative modes 199..=214 (16 color negs) and 215..=219 (5 B&W silver) in Bank A
    let flat_lut_s = pack_lut1d_512(&calibrate_lut_dp2m(&build_flat_neg_lut_srgb(), stock_std_lut));
    let flat_lut_a = pack_lut1d_512(&calibrate_lut_dp2m(&build_flat_neg_lut_argb(), stock_std_lut));
    let mut write_neg_flat = |slot: usize, packed: u8, cmcm: [i16; 9], meta: [u8; 4]| {
        let co = va_off(VA_NEG_CMCM_TABLE + (slot as u32) * 32);
        for (k, v) in cmcm.iter().enumerate() {
            s2[co + k * 2..co + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
        let ls = va_off(VA_NEG_LUTS_SRGB + (slot * LUT1D_PACKED_STRIDE) as u32);
        let la = va_off(VA_NEG_LUTS_ARGB + (slot * LUT1D_PACKED_STRIDE) as u32);
        s2[ls..ls + LUT1D_PACKED_STRIDE].copy_from_slice(&flat_lut_s);
        s2[la..la + LUT1D_PACKED_STRIDE].copy_from_slice(&flat_lut_a);
        let mo = va_off(VA_MODE_META + ((packed - FILM_MODE0) as u32) * 4);
        s2[mo..mo + 4].copy_from_slice(&scale_meta(meta, cfg));
    };
    for k in 0..16usize {
        let recs = &pack.color_recipes[4 + k * 8..4 + (k + 1) * 8];
        let cmcm = build_flat_neg_cmcm(recs);
        write_neg_flat(k, PACKED_NEG_FLAT0 + k as u8, cmcm, recs[0].meta);
    }
    for k in 0..5usize {
        let r = &pack.bw_recipes[k * 8];
        write_neg_flat(16 + k, PACKED_BW_FLAT0 + k as u8, r.cmcm_q10, r.meta);
    }

    // Sigma fp & BF color looks (220..=224) and DuoTone palettes (225..=232) in Bank A
    let fp = fp_profiles();
    let write_fp_mode = |s2: &mut [u8], slot: usize, packed: u8, cmcm: [i16; 9], lut_s: &[u8; 4096], lut_a: &[u8; 4096], meta: [u8; 4]| {
        let co = va_off(VA_FP_CMCM_TABLE + (slot as u32) * 32);
        for (k, v) in cmcm.iter().enumerate() {
            s2[co + k * 2..co + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
        let ls = va_off(VA_FP_LUTS_SRGB + (slot * LUT1D_PACKED_STRIDE) as u32);
        let la = va_off(VA_FP_LUTS_ARGB + (slot * LUT1D_PACKED_STRIDE) as u32);
        s2[ls..ls + LUT1D_PACKED_STRIDE].copy_from_slice(&pack_lut1d_512(lut_s));
        s2[la..la + LUT1D_PACKED_STRIDE].copy_from_slice(&pack_lut1d_512(lut_a));
        let mo = va_off(VA_MODE_META + ((packed - FILM_MODE0) as u32) * 4);
        s2[mo..mo + 4].copy_from_slice(&scale_meta(meta, cfg));
    };
    for (k, c) in fp.color.iter().enumerate() {
        let ls = calibrate_lut_dp2m(&c.lut_srgb_raw, stock_std_lut);
        let la = calibrate_lut_dp2m(&c.lut_argb_raw, stock_std_lut);
        write_fp_mode(&mut s2, k, PACKED_FP0 + k as u8, c.cmcm_q10, &ls, &la, c.meta);
        if let (Some(ms_q10), Some(ma_q10)) = (&c.mck_srgb_q10, &c.mck_argb_q10) {
            let ms = build_mcas_struct(ms_q10, stock_mcb, stock_mcid);
            let ma = build_mcas_struct(ma_q10, stock_mcb, stock_mcid);
            s2[va_off(VA_FP_MCAS_SRGB + (k as u32) * MCAS_STRIDE)..][..ms.len()].copy_from_slice(&ms);
            s2[va_off(VA_FP_MCAS_ARGB + (k as u32) * MCAS_STRIDE)..][..ma.len()].copy_from_slice(&ma);
        }
        if let (Some(l3s), Some(l3a)) = (&c.lut3d_srgb_q1, &c.lut3d_argb_q1) {
            let so = va_off(VA_FP_LUT3D_SRGB + (k * LUT3D_STRIDE) as u32);
            let ao = va_off(VA_FP_LUT3D_ARGB + (k * LUT3D_STRIDE) as u32);
            for (o, lut) in [(so, l3s), (ao, l3a)] {
                s2[o..o + lut.len()].iter_mut().zip(lut).for_each(|(d, &s)| *d = s ^ 0x80);
            }
        }
    }
    for (k, d) in fp.duotone.iter().enumerate() {
        let ls = calibrate_lut_dp2m(&d.lut_srgb_raw, stock_std_lut);
        let la = calibrate_lut_dp2m(&d.lut_argb_raw, stock_std_lut);
        write_fp_mode(&mut s2, 5 + k, PACKED_DUOTONE0 + k as u8, d.cmcm_q10, &ls, &la, d.meta);
        let to = va_off(VA_FP_TONER + (k as u32) * 512);
        s2[to..to + 512].copy_from_slice(&d.toner_cb_cr);
    }
    // BTOP (top-layer Foveon photodiode B&W, packed 233) spatial grain/halo defaults (B&W profile)
    {
        let mo = va_off(VA_MODE_META + ((PACKED_TRUE_MONO - FILM_MODE0) as u32) * 4);
        s2[mo..mo + 4].copy_from_slice(&scale_meta([38, 2, 56, 1], cfg));
    }

    // 256 x u16 Q10 inverse mean CMCM row gain table for gain-aligned 1D LUT strength blending
    let mut inv_g = [1024u16; 256];
    for (idx, m) in quattro.iter().enumerate().take(5) {
        inv_g[FILM_MODE0 as usize + idx] = cmcm_inv_gain_q10(&m.cmcm);
    }
    for (c_i, r) in pack.color_recipes.iter().enumerate() {
        inv_g[FILM_MODE0 as usize + quattro.len() + c_i] = cmcm_inv_gain_q10(&r.cmcm_q10);
    }
    for k in 0..16usize {
        let recs = &pack.color_recipes[4 + k * 8..4 + (k + 1) * 8];
        inv_g[PACKED_NEG_FLAT0 as usize + k] = cmcm_inv_gain_q10(&build_flat_neg_cmcm(recs));
    }
    for (k, c) in fp.color.iter().enumerate() {
        inv_g[PACKED_FP0 as usize + k] = cmcm_inv_gain_q10(&c.cmcm_q10);
    }
    let inv_off = va_off(VA_CMCM_INVG_Q10);
    for (k, &v) in inv_g.iter().enumerate() {
        s2[inv_off + k * 2..inv_off + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
    }

    // stock M5 updater ("Overwrite Normal Camfile" @ 0x0049580A) preserves VA 0x00100000..0x00480000 from old NOR
    if s2[va_off(0x0010_0000)..va_off(0x0048_0000)] != s2_stock[va_off(0x0010_0000)..va_off(0x0048_0000)] {
        return Err("CRITICAL: modified bytes in preserved Bank B region (VA 0x00100000..0x00480000)".into());
    }
    if s2[NOR_END_OFF..] != s2_stock[NOR_END_OFF..] {
        return Err("CRITICAL: modified bytes at VA >= 0x800000 (exceeds 8 MB NOR flash)".into());
    }

    let csum = m5_checksum(&s2);
    s2[CHECKSUM_FIELD].copy_from_slice(&csum.to_be_bytes());
    let nor8_sum = byte_sum(&s2[CHECKSUM_START..CHECKSUM_END]);
    if csum != nor8_sum {
        return Err(format!("CRITICAL: 8 MB checksum mismatch ({csum:#010x} != {nor8_sum:#010x})"));
    }

    Ok((s2, manifest))
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    #[test]
    fn m5_build_manifest_invariants_and_non_overlap() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("data/DP2MV105.bin");
        let cfg = Config::default();
        let m_pkg = m5_build_manifest(&fw, &cfg).expect("manifest from full package");
        let model = CameraModel::from_pkg_bytes(&fw).unwrap();
        let raw_s2 = &fw[model.s2_off()..model.s2_off() + S2_LEN];
        let m_raw = m5_build_manifest(raw_s2, &cfg).expect("manifest from raw Firm.bin");

        assert_eq!(m_pkg.code_regions, m_raw.code_regions);
        assert_eq!(m_pkg.data_regions, m_raw.data_regions);
        assert_eq!(m_pkg.hook_sites, m_raw.hook_sites);
        assert_eq!(m_pkg.entry_points, m_raw.entry_points);
        assert_eq!(m_pkg.scratch_slots, m_raw.scratch_slots);
        assert_eq!(m_pkg.equ_symbols, m_raw.equ_symbols);

        assert_eq!(m_pkg.code_regions.len(), 45); // + iq_dr_fit (DR100+/DR200+/DR400+ shoulder)
        assert_eq!(m_pkg.bank_b_code_regions, []);
        assert_eq!(m_pkg.hook_sites.len(), 21);
        assert_eq!(m_pkg.entry_points.len(), 19);
        assert!(m_pkg.equ_symbols.len() >= 100);

        // every Bank A code + data region must be ordered, within Bank A, and non-overlapping
        let mut spans: Vec<(&str, u32, u32)> = Vec::new();
        for r in &m_pkg.code_regions {
            assert!(r.va >= m_pkg.bank_a_start && r.limit <= m_pkg.nor_end, "code {} out of Bank A", r.name);
            assert!(r.va + r.len <= r.limit && r.len > 0, "code {} size invalid", r.name);
            spans.push((r.name, r.va, r.va + r.len));
        }
        for r in &m_pkg.data_regions {
            assert!(r.va >= m_pkg.bank_a_start && r.limit <= m_pkg.nor_end, "data {} out of Bank A", r.name);
            assert!(r.va + r.len <= r.limit && r.len > 0, "data {} size invalid", r.name);
            spans.push((r.name, r.va, r.va + r.len));
        }
        spans.sort_by_key(|&(_, va, _)| va);
        for pair in spans.windows(2) {
            let (n0, _, e0) = pair[0];
            let (n1, s1, _) = pair[1];
            assert!(e0 <= s1, "Bank A overlap: {n0} ends at {e0:#08x} > {n1} at {s1:#08x}");
        }

        // every hook site target_va must land on the exact start of a placed Bank A code region
        for site in &m_pkg.hook_sites {
            if let Some(dst) = site.target_va {
                assert!(
                    m_pkg.code_regions.iter().any(|r| r.va == dst),
                    "hook site '{}' target {dst:#08x} not in code_regions",
                    site.name
                );
            }
        }

        // phase-tagged scratch slots with any overlapping phase bit must be disjoint
        for (i, a) in m_pkg.scratch_slots.iter().enumerate() {
            let a_end = a.va + a.len;
            for b in &m_pkg.scratch_slots[i + 1..] {
                if (a.phases & b.phases) == 0 {
                    continue;
                }
                let b_end = b.va + b.len;
                assert!(
                    a_end <= b.va || b_end <= a.va,
                    "scratch overlap in shared phase {:#x}: {} ({:#010x}..{:#010x}) vs {} ({:#010x}..{:#010x})",
                    a.phases & b.phases,
                    a.name,
                    a.va,
                    a_end,
                    b.name,
                    b.va,
                    b_end
                );
            }
        }
    }
}
