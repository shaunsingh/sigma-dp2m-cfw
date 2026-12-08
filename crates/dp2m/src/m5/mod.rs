//! m5slave (fujitsu fr80 BE, `Firm.bin`) firmware builder

use std::collections::HashMap;
use std::path::Path;

pub mod bench;
pub mod quartz;
mod verify;
pub use verify::verify_m5;

use dp2m_emu::fr80::{assemble_file, assemble_sections};
use dp2m_emu::image::CameraModel;

use crate::catalog::{
    FILM_MODE0, MONO_FILTER_Q7, PACKED_BTOP, PACKED_BW0, PACKED_BW_FLAT0, PACKED_DUOTONE0, PACKED_FP0, PACKED_MAX,
    PACKED_NEG_FLAT0, PACKED_SD0,
};
use crate::config::Config;
use crate::fp::fp_profiles;
use crate::pack::{
    build_argb_std_lut, build_flat_neg_cmcm, build_flat_neg_lut_argb, build_flat_neg_lut_srgb, build_mcas_struct,
    build_neg_affine_q8, calibrate_lut_dp2m, rint_even, FilmPack,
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
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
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
pub(super) const VA_SGAIN_MOD_HOOK: u32 = 0x0076_2B00;
pub(super) const VA_VIG_COEFFS: u32 = 0x0076_2C00;
pub(super) const VA_AFN_HOOK: u32 = 0x0076_2D00;
pub(super) const VA_AFN_SIZES: u32 = 0x0076_4000;
pub(super) const VA_AFN_PROFILE: u32 = 0x0076_4100;
pub(super) const VA_IQ_IPC_EXT: u32 = 0x0076_4200;
pub(super) const VA_IQ_MBCH_START: u32 = 0x0076_4280;
pub(super) const VA_IQ_YNR_HOOK: u32 = 0x0076_4300;
pub(super) const VA_IQ_SPR_HOOK: u32 = 0x0076_4400;
pub(super) const VA_IQ_SHARP_HOOK: u32 = 0x0076_4500;
pub(super) const VA_IQ_CONTRAST_HOOK: u32 = 0x0076_4700;
pub(super) const VA_IQ_TONE_LUT_HOOK: u32 = 0x0076_47A0;
pub(super) const VA_IQ_LUT1D_COMMIT: u32 = 0x0076_48C0;
pub(super) const VA_IQ_RGB_XFORM: u32 = 0x0076_4B00;
pub(super) const VA_IQ_TONE_CURVES: u32 = 0x0076_5400;
pub(super) const VA_AFN_ROT_LUT: u32 = 0x0076_B400;
pub(super) const VA_IQ_TONER_LUT1D: u32 = 0x0076_B500;
const VA_IQ_TONER_LUT1D_END: u32 = 0x0076_B800;
pub(super) const VA_IQ_DR_IDX: u32 = 0x0076_B800;
const VA_IQ_DR_IDX_END: u32 = 0x0076_F800;
pub(super) const VA_BW_FLT_CMCM: u32 = 0x0076_F800;
pub(super) const VA_BW_FLT_TOP_Q7: u32 = 0x0076_F8A0;
const VA_MATRIX_BODY: u32 = 0x0076_F900;
const VA_MATRIX_BODY_END: u32 = 0x0076_FC00;
const VA_NOR_END: u32 = 0x0080_0000;
const NEG_FLAT_COUNT: usize = 21; // 16 color negatives (199..=214) + 5 B&W (215..=219)
const FP_MODE_COUNT: usize = 13; // 5 FP/BF color (220..=224) + 8 DuoTone palettes (225..=232)
const VA_BANK_A_USED_END: u32 = VA_MATRIX_BODY_END;

/// wave 3b: normalized q10 wratten b&w optical filter rows (sum == 1024 -> 0.00 ev neutral gray)
pub(super) const BW_FLT_CMCM_Q10: [[i16; 9]; 5] = [
    [430, 563, 31, 430, 563, 31, 430, 563, 31],       // 1: Yellow #8
    [666, 358, 0, 666, 358, 0, 666, 358, 0],          // 2: Orange #21
    [901, 143, -20, 901, 143, -20, 901, 143, -20],    // 3: Red #25
    [143, 819, 62, 143, 819, 62, 143, 819, 62],       // 4: Green #11
    [1147, -61, -62, 1147, -61, -62, 1147, -61, -62], // 5: Deep Red #29
];

pub(super) const AFN_SIZES: [(u32, u32); 4] = [(4704, 3136), (3264, 2176), (2336, 1568), (1632, 1088)];

/// afn2 lens profiles: [k1, k2, k3, zoom, s_cb, s_cr] in signed Q30 (normalized to active-format half diagonal)
pub(super) fn afn_profile(model: CameraModel) -> [u32; 6] {
    match model {
        CameraModel::Dp1m => [
            (-47_115_620i32) as u32, 45_217_277, (-18_785_337i32) as u32, 0x4000_0000,
            0x4000_0000u32.wrapping_sub(322_123), 0x4000_0000u32.wrapping_add(429_497),
        ],
        CameraModel::Dp2m => [
            (-7_662_921i32) as u32, (-20_131_855i32) as u32, 10_359_623, 0x4000_0000,
            0x4000_0000u32.wrapping_sub(214_748), 0x4000_0000u32.wrapping_add(268_435),
        ],
        CameraModel::Dp3m => [
            12_112_139, (-15_754_459i32) as u32, 16_509_207, 0x3F3D_FDE3,
            0x4000_0000u32.wrapping_sub(161_061), 0x4000_0000u32.wrapping_add(161_061),
        ],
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

/// Q10 radial gain coefficients for hardware SpatialGain vignette:
/// 0=Off (stock), 1..=3=Lift +1..+3 (+10%/+20%/+30%), 4..=6=Vig -1..-3 (-15%/-30%/-45%)
pub(super) const VIG_COEFFS_Q10: [i16; 7] = [0, 102, 205, 307, -154, -307, -461];

/// 12-bit (0..=4095) monotonic tone LUT curves: [0] soft (k=0.62, max=0.96), [1] filmic (k=0.48, max=0.91), [2] dr200 (a=0.85, max=0.96)
pub(super) fn build_iq_tone_curves() -> Vec<[u16; 4096]> {
    let mut out = vec![[0u16; 4096]; 3];
    for (mode, curve) in out.iter_mut().enumerate() {
        let mut prev = 0u16;
        for (i, slot) in curve.iter_mut().enumerate() {
            let t = i as f64 / 4095.0;
            let y = match mode {
                0 => {
                    let (k, ymax) = (0.62, 0.96);
                    if t <= k {
                        t
                    } else {
                        let u = (t - k) / (1.0 - k);
                        let s = (1.0 - k) / (ymax - k);
                        k + (ymax - k) * (s * u) / (1.0 + (s - 1.0) * u)
                    }
                }
                1 => {
                    let (k, ymax) = (0.48, 0.91);
                    if t <= k {
                        t
                    } else {
                        let u = (t - k) / (1.0 - k);
                        let s = (1.0 - k) / (ymax - k);
                        k + (ymax - k) * (s * u) / (1.0 + (s - 1.0) * u)
                    }
                }
                _ => {
                    let (a, ymax) = (0.85, 0.96);
                    ((1.0 + a) * t / (1.0 + a * t)) * ymax
                }
            };
            let q = (y * 4095.0).round().clamp(prev as f64, 4095.0) as u16;
            *slot = q;
            prev = q;
        }
    }
    out
}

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

/// monotonic 8-bit R/G/B 1D LUT xforms for GMACTL=0: [0] split, [1] matte (floor 14, ceil 244), [2] matte+split
pub(super) fn build_iq_rgb_xforms() -> [[[u8; 256]; 3]; 3] {
    let mut split = [[0u8; 256]; 3];
    let params = [(-10.0f64, 9.0f64), (1.5, 2.5), (11.0, -10.0)];
    for (ch, &(d_sh, d_hi)) in params.iter().enumerate() {
        let mut prev = 0u8;
        for (v, slot) in split[ch].iter_mut().enumerate() {
            let x = v as f64 / 255.0;
            let w_sh = 4.0 * x * (1.0 - x) * (1.0 - x);
            let w_hi = 4.0 * x * x * (1.0 - x);
            let y = (v as f64 + d_sh * w_sh + d_hi * w_hi).round().clamp(prev as f64, 255.0) as u8;
            *slot = y;
            prev = y;
        }
    }
    let mut matte_1d = [0u8; 256];
    let mut prev = 0u8;
    for (v, slot) in matte_1d.iter_mut().enumerate() {
        let x = v as f64 / 255.0;
        let smooth = 0.88 * x + 0.12 * (3.0 * x * x - 2.0 * x * x * x);
        let y = (14.0 + 230.0 * smooth).round().clamp(prev as f64, 255.0) as u8;
        *slot = y;
        prev = y;
    }
    let matte = [matte_1d, matte_1d, matte_1d];
    let mut both = [[0u8; 256]; 3];
    for ch in 0..3 {
        for v in 0..256usize {
            both[ch][v] = split[ch][matte_1d[v] as usize];
        }
    }
    [split, matte, both]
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
    u32::from_be_bytes(buf[CHECKSUM_FIELD].try_into().unwrap())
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
        ("afn_profile", VA_AFN_PROFILE, 28),
        ("iq_hooks", VA_IQ_IPC_EXT, (VA_IQ_RGB_XFORM - VA_IQ_IPC_EXT) as usize),
        ("iq_rgb_xform", VA_IQ_RGB_XFORM, 3 * 3 * 256),
        ("iq_tone_curves", VA_IQ_TONE_CURVES, 3 * 4096 * 2),
        ("afn_rot_lut", VA_AFN_ROT_LUT, 32 * 8),
        ("iq_toner_lut1d", VA_IQ_TONER_LUT1D, (VA_IQ_TONER_LUT1D_END - VA_IQ_TONER_LUT1D) as usize),
        ("iq_dr_idx", VA_IQ_DR_IDX, 2 * 4096 * 2),
        ("bw_flt_cmcm", VA_BW_FLT_CMCM, BW_FLT_CMCM_Q10.len() * 32),
        ("bw_flt_top_q7", VA_BW_FLT_TOP_Q7, 20),
        ("matrix_body", VA_MATRIX_BODY, (VA_MATRIX_BODY_END - VA_MATRIX_BODY) as usize),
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

pub fn build_m5(fw_raw: &[u8], pack: &FilmPack, asm_dir: &Path, cfg: &Config) -> Result<Vec<u8>, String> {
    let model = CameraModel::from_pkg_bytes(fw_raw)
        .ok_or_else(|| "stock firmware is not a Merrill (DP1M/DP2M/DP3M) package".to_owned())?;
    let s2_off = model.s2_off();
    if fw_raw.len() < s2_off + S2_LEN {
        return Err(format!("{} package too small for M5Slave section", model.name()));
    }
    let s2_stock = &fw_raw[s2_off..s2_off + S2_LEN];
    if &s2_stock[0..16] != b"SIGMA.CODSLRSD15" {
        return Err("unexpected M5Slave header magic".into());
    }
    let mut s2 = s2_stock.to_vec();

    if s2[va_off(VA_BANK_A_START)..va_off(VA_NOR_END)].iter().any(|&b| b != 0) {
        return Err("M5Slave Bank A free flash (0x5D0000..0x800000) is not zero".into());
    }

    check_stock_instructions(&s2)?;

    let sites: &[(u32, [u8; 6], u32)] = &[
        (0x004D_3770, [0x9F, 0x8C, 0x00, 0x53, 0xC1, 0x78], VA_MATRIX_HOOK),
        (0x004D_3782, [0x9F, 0x8C, 0x00, 0x53, 0xBE, 0xF0], VA_MATRIX_HOOK),
        (0x004E_6414, [0x9F, 0x8C, 0x00, 0x49, 0x50, 0xE0], VA_LUTSEL_HOOK),
        (0x004E_6424, [0x9F, 0x8C, 0x00, 0x4B, 0x35, 0x46], VA_MCAS_HOOK),
        (0x004D_C8F6, [0x9F, 0x8C, 0x00, 0x49, 0x76, 0x74], VA_CS_SET_HOOK),
        (0x004D_76E2, [0x9F, 0x8C, 0x00, 0x4D, 0x4F, 0xF4], VA_CS_EXF_HOOK),
        (0x004E_2862, [0x9F, 0x8C, 0x00, 0x4D, 0xCC, 0x48], VA_IPC_UNPK_HOOK),
        (0x0051_47C4, [0x9F, 0x8C, 0x00, 0x51, 0x2E, 0x30], VA_EXIF_CS_HOOK),
        (0x004D_7222, [0x9F, 0x8C, 0x00, 0x4D, 0xD5, 0x5C], VA_SPATIAL_DRV),
        (0x004D_4120, [0x9F, 0x8C, 0x00, 0x4D, 0x84, 0x96], VA_CROP_ENC_HOOK),
        (0x004D_73D2, [0x9F, 0x8C, 0x00, 0x4D, 0x38, 0xAA], VA_CROP_PREV_HOOK),
        (0x004E_94BA, [0x9F, 0x8C, 0x00, 0x53, 0xDD, 0xE4], VA_SGAIN_BUILD_HOOK),
        (0x0054_6D06, [0x9F, 0x8C, 0x00, 0x53, 0x07, 0xD6], VA_SGAIN_MOD_HOOK),
        (0x004D_6D1E, [0x9F, 0x8C, 0x00, 0x4D, 0x56, 0x2C], VA_IQ_MBCH_START),
        (0x004D_6D40, [0x9F, 0x8C, 0x00, 0x4D, 0x56, 0x2C], VA_IQ_MBCH_START),
        (0x0049_7810, [0x9F, 0x8C, 0x00, 0x4B, 0x28, 0xC4], VA_IQ_YNR_HOOK),
        (0x004E_5C42, [0x9F, 0x8C, 0x00, 0x53, 0x1C, 0xFC], VA_IQ_SPR_HOOK),
        (0x004E_60B2, [0x9F, 0x8C, 0x00, 0x49, 0x7F, 0x24], VA_IQ_SHARP_HOOK),
        (0x004D_C884, [0x9F, 0x8C, 0x00, 0x49, 0x79, 0xA0], VA_IQ_CONTRAST_HOOK),
        (0x0049_7966, [0x9F, 0x8C, 0x00, 0x4B, 0x34, 0xB8], VA_IQ_TONE_LUT_HOOK),
    ];
    for &(va, expected, dst) in sites {
        let o = va_off(va);
        if s2[o..o + 6] != expected {
            return Err(format!("hook site mismatch @ 0x{va:06X}"));
        }
        s2[o..o + 6].copy_from_slice(&ldi32_r12(dst));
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
    let xo = va_off(0x0051_4680);
    if s2[xo..xo + 22] != x3f_orig {
        return Err("X3F CS mask site mismatch @ 0x514680".into());
    }
    s2[xo..xo + 22].copy_from_slice(&x3f_patch);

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

    let empty = HashMap::new();
    let mat_vas = HashMap::from([
        ("matrix_stub".into(), VA_MATRIX_HOOK),
        ("matrix_body".into(), VA_MATRIX_BODY),
    ]);
    let mat_secs = assemble_sections(&asm_dir.join("hook_matrix.fr80"), &mat_vas, &empty)
        .map_err(|e| format!("hook_matrix.fr80: {e}"))?;
    let lut_code = assemble_file(&asm_dir.join("hook_lutsel.fr80"), VA_LUTSEL_HOOK, &empty)
        .map_err(|e| format!("hook_lutsel.fr80: {e}"))?;
    let mcas_code = assemble_file(&asm_dir.join("hook_mcas.fr80"), VA_MCAS_HOOK, &empty)
        .map_err(|e| format!("hook_mcas.fr80: {e}"))?;
    let misc_vas = HashMap::from([
        ("cs_set".into(), VA_CS_SET_HOOK),
        ("cs_exf".into(), VA_CS_EXF_HOOK),
        ("ipc_unpack".into(), VA_IPC_UNPK_HOOK),
        ("ipc_unpack_ext".into(), VA_IPC_UNPK_EXT),
        ("exif_cs".into(), VA_EXIF_CS_HOOK),
    ]);
    let misc = assemble_sections(&asm_dir.join("hook_ipc_exif.fr80"), &misc_vas, &empty)
        .map_err(|e| format!("hook_ipc_exif.fr80: {e}"))?;
    let crop_vas = HashMap::from([
        ("crop_lookup".into(), VA_CROP_LOOKUP),
        ("crop_enc".into(), VA_CROP_ENC_HOOK),
        ("crop_prev".into(), VA_CROP_PREV_HOOK),
    ]);
    let crop = assemble_sections(&asm_dir.join("hook_crop.fr80"), &crop_vas, &empty)
        .map_err(|e| format!("hook_crop.fr80: {e}"))?;
    let ycc_code = assemble_file(&asm_dir.join("ycc.fr80"), VA_YCC_SUB, &empty)
        .map_err(|e| format!("ycc.fr80: {e}"))?;
    let drv_code = assemble_file(&asm_dir.join("spatial.fr80"), VA_SPATIAL_DRV, &empty)
        .map_err(|e| format!("spatial.fr80: {e}"))?;
    let afn_code = assemble_file(&asm_dir.join("hook_afn.fr80"), VA_AFN_HOOK, &empty)
        .map_err(|e| format!("hook_afn.fr80: {e}"))?;
    let neg_vas = HashMap::from([
        ("neg_meta".into(), VA_NEG_META_SUB),
        ("neg_inv".into(), VA_NEG_INV_SUB),
    ]);
    let neg = assemble_sections(&asm_dir.join("neg.fr80"), &neg_vas, &empty)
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
    let str_code = assemble_sections(&asm_dir.join("strength.fr80"), &str_vas, &empty)
        .map_err(|e| format!("strength.fr80: {e}"))?;
    let scatter_vas = HashMap::from([
        ("blur_121".into(), VA_SCATTER_BLUR121),
        ("blur_5tap_sym".into(), VA_SCATTER_BLUR5SYM),
        ("hdf_pyr".into(), VA_SCATTER_HDF_PYR),
        ("scatter_fast".into(), VA_SCATTER_FAST),
        ("grain_fast".into(), VA_GRAIN_FAST),
    ]);
    let scatter_code = assemble_sections(&asm_dir.join("scatter.fr80"), &scatter_vas, &empty)
        .map_err(|e| format!("scatter.fr80: {e}"))?;
    let quartz_code = assemble_file(&asm_dir.join("quartz.fr80"), VA_QUARTZ_IMPRINT, &empty)
        .map_err(|e| format!("quartz.fr80: {e}"))?;
    let sgain_vas = HashMap::from([
        ("sgain_build_hook".into(), VA_SGAIN_BUILD_HOOK),
        ("sgain_mod_hook".into(), VA_SGAIN_MOD_HOOK),
    ]);
    let sgain = assemble_sections(&asm_dir.join("hook_sgain.fr80"), &sgain_vas, &empty)
        .map_err(|e| format!("hook_sgain.fr80: {e}"))?;
    let iq_vas = HashMap::from([
        ("iq_ipc_ext".into(), VA_IQ_IPC_EXT),
        ("iq_mbch_start".into(), VA_IQ_MBCH_START),
        ("iq_ynr_hook".into(), VA_IQ_YNR_HOOK),
        ("iq_spr_hook".into(), VA_IQ_SPR_HOOK),
        ("iq_sharp_hook".into(), VA_IQ_SHARP_HOOK),
        ("iq_contrast_hook".into(), VA_IQ_CONTRAST_HOOK),
        ("iq_tone_lut_hook".into(), VA_IQ_TONE_LUT_HOOK),
        ("iq_lut1d_commit".into(), VA_IQ_LUT1D_COMMIT),
        ("iq_toner_lut1d".into(), VA_IQ_TONER_LUT1D),
    ]);
    let iq_code = assemble_sections(&asm_dir.join("hook_iq.fr80"), &iq_vas, &empty)
        .map_err(|e| format!("hook_iq.fr80: {e}"))?;

    let placements: &[(&str, u32, u32, &[u8])] = &[
        ("hook_matrix", VA_MATRIX_HOOK, VA_LUTSEL_HOOK, mat_secs.get("matrix_stub").ok_or("hook_matrix.fr80: missing matrix_stub section")?),
        ("matrix_body", VA_MATRIX_BODY, VA_MATRIX_BODY_END, mat_secs.get("matrix_body").ok_or("hook_matrix.fr80: missing matrix_body section")?),
        ("hook_lutsel", VA_LUTSEL_HOOK, VA_MCAS_HOOK, &lut_code),
        ("hook_mcas", VA_MCAS_HOOK, VA_CS_SET_HOOK, &mcas_code),
        ("cs_set", VA_CS_SET_HOOK, VA_CS_EXF_HOOK, misc.get("cs_set").ok_or("hook_ipc_exif.fr80: missing cs_set section")?),
        ("cs_exf", VA_CS_EXF_HOOK, VA_IPC_UNPK_HOOK, misc.get("cs_exf").ok_or("hook_ipc_exif.fr80: missing cs_exf section")?),
        ("ipc_unpack", VA_IPC_UNPK_HOOK, VA_SPATIAL_DRV, misc.get("ipc_unpack").ok_or("hook_ipc_exif.fr80: missing ipc_unpack section")?),
        ("ycc", VA_YCC_SUB, VA_YCC_END, &ycc_code),
        ("spatial", VA_SPATIAL_DRV, VA_HALO_OPT_LUT, &drv_code),
        ("afn", VA_AFN_HOOK, VA_AFN_SIZES, &afn_code),
        ("crop_lookup", VA_CROP_LOOKUP, VA_CROP_ENC_HOOK, crop.get("crop_lookup").ok_or("hook_crop.fr80: missing crop_lookup section")?),
        ("crop_enc", VA_CROP_ENC_HOOK, VA_CROP_PREV_HOOK, crop.get("crop_enc").ok_or("hook_crop.fr80: missing crop_enc section")?),
        ("crop_prev", VA_CROP_PREV_HOOK, VA_EXIF_CS_HOOK, crop.get("crop_prev").ok_or("hook_crop.fr80: missing crop_prev section")?),
        ("exif_cs", VA_EXIF_CS_HOOK, VA_MCAS_SRGB, misc.get("exif_cs").ok_or("hook_ipc_exif.fr80: missing exif_cs section")?),
        ("neg_meta", VA_NEG_META_SUB, VA_NEG_INV_SUB, neg.get("neg_meta").ok_or("neg.fr80: missing neg_meta section")?),
        ("neg_inv", VA_NEG_INV_SUB, VA_NEG_AFFINE, neg.get("neg_inv").ok_or("neg.fr80: missing neg_inv section")?),
        ("str_cs_set", VA_STR_CS_SET, VA_STR_BLEND_CMCM, str_code.get("str_cs_set").ok_or("strength.fr80: missing str_cs_set")?),
        ("str_blend_cmcm", VA_STR_BLEND_CMCM, VA_STR_BLEND_MONO, str_code.get("str_blend_cmcm").ok_or("strength.fr80: missing str_blend_cmcm")?),
        ("str_blend_mono", VA_STR_BLEND_MONO, VA_STR_BLEND_LUT1D, str_code.get("str_blend_mono").ok_or("strength.fr80: missing str_blend_mono")?),
        ("str_blend_lut1d", VA_STR_BLEND_LUT1D, VA_STR_BLEND_MCAS, str_code.get("str_blend_lut1d").ok_or("strength.fr80: missing str_blend_lut1d")?),
        ("str_blend_mcas", VA_STR_BLEND_MCAS, VA_STR_SAK_EXPAND, str_code.get("str_blend_mcas").ok_or("strength.fr80: missing str_blend_mcas")?),
        ("str_sak_expand", VA_STR_SAK_EXPAND, VA_STR_BLEND_TONER, str_code.get("str_sak_expand").ok_or("strength.fr80: missing str_sak_expand")?),
        ("str_blend_toner", VA_STR_BLEND_TONER, VA_STR_SEPIA_SCALE, str_code.get("str_blend_toner").ok_or("strength.fr80: missing str_blend_toner")?),
        ("str_sepia_scale", VA_STR_SEPIA_SCALE, VA_STR_FP_SPATIAL, str_code.get("str_sepia_scale").ok_or("strength.fr80: missing str_sepia_scale")?),
        ("str_fp_spatial", VA_STR_FP_SPATIAL, VA_STR_CODE_END, str_code.get("str_fp_spatial").ok_or("strength.fr80: missing str_fp_spatial")?),
        ("ipc_unpack_ext", VA_IPC_UNPK_EXT, VA_SCATTER_BLUR121, misc.get("ipc_unpack_ext").ok_or("hook_ipc_exif.fr80: missing ipc_unpack_ext")?),
        ("blur_121", VA_SCATTER_BLUR121, VA_SCATTER_BLUR5SYM, scatter_code.get("blur_121").ok_or("scatter.fr80: missing blur_121")?),
        ("blur_5tap_sym", VA_SCATTER_BLUR5SYM, VA_SCATTER_HDF_PYR, scatter_code.get("blur_5tap_sym").ok_or("scatter.fr80: missing blur_5tap_sym")?),
        ("hdf_pyr", VA_SCATTER_HDF_PYR, VA_QUARTZ_IMPRINT, scatter_code.get("hdf_pyr").ok_or("scatter.fr80: missing hdf_pyr")?),
        ("quartz_imprint", VA_QUARTZ_IMPRINT, VA_QUARTZ_LUT, &quartz_code),
        ("grain_fast", VA_GRAIN_FAST, VA_GRAIN_FAST_END, scatter_code.get("grain_fast").ok_or("scatter.fr80: missing grain_fast")?),
        ("scatter_fast", VA_SCATTER_FAST, VA_SCATTER_FAST_END, scatter_code.get("scatter_fast").ok_or("scatter.fr80: missing scatter_fast")?),
        ("sgain_build_hook", VA_SGAIN_BUILD_HOOK, VA_SGAIN_MOD_HOOK, sgain.get("sgain_build_hook").ok_or("hook_sgain.fr80: missing sgain_build_hook")?),
        ("sgain_mod_hook", VA_SGAIN_MOD_HOOK, VA_VIG_COEFFS, sgain.get("sgain_mod_hook").ok_or("hook_sgain.fr80: missing sgain_mod_hook")?),
        ("iq_ipc_ext", VA_IQ_IPC_EXT, VA_IQ_MBCH_START, iq_code.get("iq_ipc_ext").ok_or("hook_iq.fr80: missing iq_ipc_ext")?),
        ("iq_mbch_start", VA_IQ_MBCH_START, VA_IQ_YNR_HOOK, iq_code.get("iq_mbch_start").ok_or("hook_iq.fr80: missing iq_mbch_start")?),
        ("iq_ynr_hook", VA_IQ_YNR_HOOK, VA_IQ_SPR_HOOK, iq_code.get("iq_ynr_hook").ok_or("hook_iq.fr80: missing iq_ynr_hook")?),
        ("iq_spr_hook", VA_IQ_SPR_HOOK, VA_IQ_SHARP_HOOK, iq_code.get("iq_spr_hook").ok_or("hook_iq.fr80: missing iq_spr_hook")?),
        ("iq_sharp_hook", VA_IQ_SHARP_HOOK, VA_IQ_CONTRAST_HOOK, iq_code.get("iq_sharp_hook").ok_or("hook_iq.fr80: missing iq_sharp_hook")?),
        ("iq_contrast_hook", VA_IQ_CONTRAST_HOOK, VA_IQ_TONE_LUT_HOOK, iq_code.get("iq_contrast_hook").ok_or("hook_iq.fr80: missing iq_contrast_hook")?),
        ("iq_tone_lut_hook", VA_IQ_TONE_LUT_HOOK, VA_IQ_LUT1D_COMMIT, iq_code.get("iq_tone_lut_hook").ok_or("hook_iq.fr80: missing iq_tone_lut_hook")?),
        ("iq_lut1d_commit", VA_IQ_LUT1D_COMMIT, VA_IQ_RGB_XFORM, iq_code.get("iq_lut1d_commit").ok_or("hook_iq.fr80: missing iq_lut1d_commit")?),
        ("iq_toner_lut1d", VA_IQ_TONER_LUT1D, VA_IQ_TONER_LUT1D_END, iq_code.get("iq_toner_lut1d").ok_or("hook_iq.fr80: missing iq_toner_lut1d")?),
    ];
    for &(name, va, limit, code) in placements {
        if va < VA_BANK_A_START || limit > VA_NOR_END {
            return Err(format!("M5Slave {name} ({va:#08x}..{limit:#08x}) outside Bank A"));
        }
        if code.len() > (limit - va) as usize {
            return Err(format!("M5Slave {} ({} B) overflows slot 0x{:06X}..0x{:06X}", name, code.len(), va, limit));
        }
        let o = va_off(va);
        s2[o..o + code.len()].copy_from_slice(code);
    }
    println!(
        "  [M5Slave FR80] matrix={}B, lutsel={}B, mcas={}B, ipc/exif={}B, crop={}B, ycc={}B, spatial={}B, afn={}B, neg={}B, strength={}B, scatter={}B, quartz={}B | Bank A {}/{} B ({} KiB free), Bank B 0 B",
        mat_secs["matrix_stub"].len() + mat_secs["matrix_body"].len(),
        lut_code.len(),
        mcas_code.len(),
        misc.values().map(Vec::len).sum::<usize>(),
        crop.values().map(Vec::len).sum::<usize>(),
        ycc_code.len(),
        drv_code.len(),
        afn_code.len(),
        neg.values().map(Vec::len).sum::<usize>(),
        str_code.values().map(Vec::len).sum::<usize>(),
        scatter_code.values().map(Vec::len).sum::<usize>(),
        quartz_code.len(),
        VA_BANK_A_USED_END - VA_BANK_A_START,
        VA_NOR_END - VA_BANK_A_START,
        (VA_NOR_END - VA_BANK_A_USED_END) / 1024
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
    let rgb_xforms = build_iq_rgb_xforms();
    for (m, chans) in rgb_xforms.iter().enumerate() {
        for (c, tbl) in chans.iter().enumerate() {
            let off = va_off(VA_IQ_RGB_XFORM + ((m * 3 + c) * 256) as u32);
            s2[off..off + 256].copy_from_slice(tbl);
        }
    }
    let tone_curves = build_iq_tone_curves();
    for (m, curve) in tone_curves.iter().enumerate() {
        for (i, &val) in curve.iter().enumerate() {
            let off = va_off(VA_IQ_TONE_CURVES + ((m * 4096 + i) * 2) as u32);
            s2[off..off + 2].copy_from_slice(&val.to_be_bytes());
        }
    }
    let dr_start = va_off(VA_IQ_DR_IDX);
    let dr_end = va_off(VA_IQ_DR_IDX_END);
    for (dst, idx) in s2[dr_start..dr_end].as_chunks_mut::<2>().0.iter_mut().zip(build_iq_dr_idx().into_iter().flatten()) {
        *dst = idx.to_be_bytes();
    }
    for (k, mat) in BW_FLT_CMCM_Q10.iter().enumerate() {
        let bo = va_off(VA_BW_FLT_CMCM + (k as u32) * 32);
        for (j, v) in mat.iter().enumerate() {
            s2[bo + j * 2..bo + j * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
    // direct Q7 pure Foveon top-silicon photodiode matrix [0, 0, 128] (header 0x0200 + 9 x i16 BE)
    {
        let to = va_off(VA_BW_FLT_TOP_Q7);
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

    let bw_cal = par_map(&pack.bw_recipes, |r| {
        (calibrate_lut_dp2m(&r.lut_srgb_raw, stock_std_lut), calibrate_lut_dp2m(&r.lut_argb_raw, stock_std_lut))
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
        let mo = va_off(VA_MODE_META + ((PACKED_BTOP - FILM_MODE0) as u32) * 4);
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

    Ok(s2)
}
