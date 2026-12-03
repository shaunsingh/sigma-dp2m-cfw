//! Sigma fp & BF color looks (Powder Blue, Warm Gold, 709 Look, DuoTone #1..#9)

use std::sync::OnceLock;

use crate::fp_profiles_data as raw;
use crate::lut::fit_ycc_3dlut_q1;
use crate::pack::rint_even;

pub struct FpColorProfile {
    pub cmcm_q10: [i16; 9],
    pub mck_srgb_q10: Option<[i16; 108]>,
    pub mck_argb_q10: Option<[i16; 108]>,
    pub lut_srgb_raw: [u8; 4096],
    pub lut_argb_raw: [u8; 4096],
    pub lut3d_srgb_q1: Option<[u8; 4131]>,
    pub lut3d_argb_q1: Option<[u8; 4131]>,
    pub meta: [u8; 4],
}

pub struct DuotoneProfile {
    pub cmcm_q10: [i16; 9],
    pub lut_srgb_raw: [u8; 4096],
    pub lut_argb_raw: [u8; 4096],
    pub toner_cb_cr: [u8; 512],
    pub meta: [u8; 4],
}

pub struct FpProfiles {
    pub color: [FpColorProfile; 3],    // Powder Blue (220), Warm Gold (221), 709 Look (222)
    pub duotone: [DuotoneProfile; 8],  // DuoTone palettes 223..=230
}

// linear sRGB <-> AdobeRGB (D65) primary conversion matrices
const M_SRGB_TO_ARGB: [[f64; 3]; 3] = [
    [0.715146, 0.284856, 0.000000],
    [0.000000, 1.000000, 0.000000],
    [0.000000, 0.041166, 0.958839],
];
const M_ARGB_TO_SRGB: [[f64; 3]; 3] = [
    [1.398355, -0.398355, 0.000000],
    [0.000000, 1.000000, 0.000000],
    [0.000000, -0.042933, 1.042933],
];

fn srgb_eotf(y: f64) -> f64 {
    let y = y.clamp(0.0, 1.0);
    if y <= 0.04045 { y / 12.92 } else { ((y + 0.055) / 1.055).powf(2.4) }
}

fn srgb_oetf(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

fn argb_eotf(y: f64) -> f64 {
    y.clamp(0.0, 1.0).powf(563.0 / 256.0)
}

fn argb_oetf(x: f64) -> f64 {
    x.clamp(0.0, 1.0).powf(256.0 / 563.0)
}

fn mat_inv3(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    [
        [(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
        [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
        [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det],
    ]
}

fn mat_mul3(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn mat_vec(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn eval_curve65(c: &[f64; 65], x: f64) -> f64 {
    let pos = x.clamp(0.0, 1.0) * 64.0;
    let i = (pos.floor() as usize).min(63);
    let f = pos - i as f64;
    c[i] * (1.0 - f) + c[i + 1] * f
}

fn inv_curve65(c: &[f64; 65], y: f64) -> f64 {
    let mut lo = 0usize;
    let mut hi = 64usize;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if c[mid] < y {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        return 0.0;
    }
    let (y0, y1) = (c[lo - 1], c[lo]);
    let t = if y1 <= y0 { 0.0 } else { (y - y0) / (y1 - y0) };
    ((lo - 1) as f64 + t) / 64.0
}

fn rgb_to_hsv(rgb: [f64; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let df = mx - mn;
    let h = if df < 1e-12 {
        0.0
    } else if (mx - r).abs() < 1e-12 {
        (60.0 * ((g - b) / df)).rem_euclid(360.0)
    } else if (mx - g).abs() < 1e-12 {
        (60.0 * ((b - r) / df) + 120.0).rem_euclid(360.0)
    } else {
        (60.0 * ((r - g) / df) + 240.0).rem_euclid(360.0)
    };
    let s = if mx < 1e-12 { 0.0 } else { df / mx };
    (h, s, mx)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [(r + m).clamp(0.0, 1.0), (g + m).clamp(0.0, 1.0), (b + m).clamp(0.0, 1.0)]
}

fn apply_hsv_lut(rgb: [f64; 3], tbl: &[[f64; 3]; 24], inv: bool) -> [f64; 3] {
    let (h, s, v) = rgb_to_hsv(rgb);
    if s < 1e-6 {
        return rgb;
    }
    if !inv {
        let hf = (h / 15.0).rem_euclid(24.0);
        let i0 = (hf.floor() as usize) % 24;
        let i1 = (i0 + 1) % 24;
        let fr = hf - hf.floor();
        let (a0, a1) = (tbl[i0], tbl[i1]);
        let dh = a0[0] * (1.0 - fr) + a1[0] * fr;
        let ss = a0[1] * (1.0 - fr) + a1[1] * fr;
        let vs = a0[2] * (1.0 - fr) + a1[2] * fr;
        return hsv_to_rgb((h + dh).rem_euclid(360.0), (s * ss).clamp(0.0, 1.0), (v * (1.0 + (vs - 1.0) * s)).clamp(0.0, 1.0));
    }
    let mut h2 = h;
    for _ in 0..32 {
        let hf = (h2 / 15.0).rem_euclid(24.0);
        let j0 = (hf.floor() as usize) % 24;
        let j1 = (j0 + 1) % 24;
        let fr = hf - hf.floor();
        let dh = tbl[j0][0] * (1.0 - fr) + tbl[j1][0] * fr;
        let mut err = (h - (h2 + dh)).rem_euclid(360.0);
        if err > 180.0 {
            err -= 360.0;
        }
        if err.abs() < 1e-9 {
            break;
        }
        h2 = (h2 + 0.5 * err).rem_euclid(360.0);
    }
    let hf = (h2 / 15.0).rem_euclid(24.0);
    let j0 = (hf.floor() as usize) % 24;
    let j1 = (j0 + 1) % 24;
    let fr = hf - hf.floor();
    let ss = tbl[j0][1] * (1.0 - fr) + tbl[j1][1] * fr;
    let vs = tbl[j0][2] * (1.0 - fr) + tbl[j1][2] * fr;
    let s2 = (s / ss.max(1e-3)).clamp(0.0, 1.0);
    let v2 = (v / (1.0 + (vs - 1.0) * s2).max(1e-3)).clamp(0.0, 1.0);
    hsv_to_rgb(h2, s2, v2)
}

/// Evaluate authentic Sigma fp relative-to-Standard transform in sRGB `[0, 1]^3`.
fn eval_fp_rel_srgb(
    rgb: [f64; 3],
    m_rel: [[f64; 3]; 3],
    curves: [&[f64; 65]; 3],
    hsv_m: &[[f64; 3]; 24],
) -> [f64; 3] {
    let u = apply_hsv_lut(rgb, &raw::FP_HSV_STD, true);
    let lin = [
        inv_curve65(&raw::FP_CURVE_STD_65, u[0]),
        inv_curve65(&raw::FP_CURVE_STD_65, u[1]),
        inv_curve65(&raw::FP_CURVE_STD_65, u[2]),
    ];
    let lin2 = mat_vec(m_rel, lin);
    let g = [
        eval_curve65(curves[0], lin2[0]),
        eval_curve65(curves[1], lin2[1]),
        eval_curve65(curves[2], lin2[2]),
    ];
    apply_hsv_lut(g, hsv_m, false)
}

fn eval_fp_rel_argb(
    rgb_a: [f64; 3],
    m_rel: [[f64; 3]; 3],
    curves: [&[f64; 65]; 3],
    hsv_m: &[[f64; 3]; 24],
) -> [f64; 3] {
    let lin_a = [argb_eotf(rgb_a[0]), argb_eotf(rgb_a[1]), argb_eotf(rgb_a[2])];
    let lin_s = mat_vec(M_ARGB_TO_SRGB, lin_a);
    let srgb_in = [srgb_oetf(lin_s[0]), srgb_oetf(lin_s[1]), srgb_oetf(lin_s[2])];
    let srgb_out = eval_fp_rel_srgb(srgb_in, m_rel, curves, hsv_m);
    let lin_s_out = [srgb_eotf(srgb_out[0]), srgb_eotf(srgb_out[1]), srgb_eotf(srgb_out[2])];
    let lin_a_out = mat_vec(M_SRGB_TO_ARGB, lin_s_out);
    [argb_oetf(lin_a_out[0]), argb_oetf(lin_a_out[1]), argb_oetf(lin_a_out[2])]
}

/// Upsample 257-pt `[0, 1]` linear curve to 4096-entry `[0, 2.0]` DP2M raw LUT (`2048 = 1.0`), monotonic.
fn upsample_257_to_4096(src: &[u8; 257]) -> [u8; 4096] {
    let mut out = [0u8; 4096];
    let mut prev = 0u8;
    for (i, slot) in out.iter_mut().enumerate() {
        let x = (i as f64 / 2048.0).clamp(0.0, 1.0);
        let pos = x * 256.0;
        let k = (pos.floor() as usize).min(255);
        let f = pos - k as f64;
        let v = rint_even(src[k] as f64 * (1.0 - f) + src[k + 1] as f64 * f).clamp(0.0, 255.0) as u8;
        prev = prev.max(v);
        *slot = prev;
    }
    out
}

/// Upsample 257-pt sRGB LUT directly in float to AdobeRGB (gamma 256/563) 4096-entry LUT (avoids 8-bit double quantization).
fn upsample_257_to_4096_argb(src: &[u8; 257]) -> [u8; 4096] {
    let mut out = [0u8; 4096];
    let mut prev = 0u8;
    for (i, slot) in out.iter_mut().enumerate() {
        let x = (i as f64 / 2048.0).clamp(0.0, 1.0);
        let pos = x * 256.0;
        let k = (pos.floor() as usize).min(255);
        let f = pos - k as f64;
        let s_f = (src[k] as f64 * (1.0 - f) + src[k + 1] as f64 * f) / 255.0;
        let v = rint_even(argb_oetf(srgb_eotf(s_f)) * 255.0).clamp(0.0, 255.0) as u8;
        prev = prev.max(v);
        *slot = prev;
    }
    out
}

/// Transform 12-sector Q10 MCAS from sRGB to AdobeRGB primaries, preserving exact row sum 1024.
fn mcas_srgb_to_argb(mck_s: &[i16; 108]) -> [i16; 108] {
    let mut out = [0i16; 108];
    for s in 0..12 {
        let mut m = [[0.0; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                m[r][c] = mck_s[s * 9 + r * 3 + c] as f64 / 1024.0;
            }
        }
        let ma = mat_mul3(mat_mul3(M_SRGB_TO_ARGB, m), M_ARGB_TO_SRGB);
        for r in 0..3 {
            let mut off_sum = 0i32;
            for c in 0..3 {
                if c != r {
                    let v = rint_even(ma[r][c] * 1024.0).clamp(-1024.0, 1024.0) as i32;
                    out[s * 9 + r * 3 + c] = v as i16;
                    off_sum += v;
                }
            }
            out[s * 9 + r * 3 + r] = (1024 - off_sum).clamp(-2048, 2048) as i16;
        }
    }
    out
}

pub fn fp_profiles() -> &'static FpProfiles {
    static CELL: OnceLock<FpProfiles> = OnceLock::new();
    CELL.get_or_init(build_profiles)
}

fn build_profiles() -> FpProfiles {
    let m_std_inv = mat_inv3(raw::FP_STD_MAT);
    let m_rel_pb = mat_mul3(raw::FP_PB_MAT, m_std_inv);
    let m_rel_wg = mat_mul3(raw::FP_WG_MAT, m_std_inv);

    let pb_curves = [&raw::FP_CURVE_PB_65, &raw::FP_CURVE_PB_65, &raw::FP_CURVE_PB_65];
    let wg_curves = [&raw::FP_CURVE_WG_R_65, &raw::FP_CURVE_WG_G_65, &raw::FP_CURVE_WG_B_65];

    // solve the 4 17x9x9x3 Q1 3D LUTs in parallel (Powder Blue & Warm Gold, sRGB & AdobeRGB)
    let (pb_3d_s, pb_3d_a, wg_3d_s, wg_3d_a) = std::thread::scope(|s| {
        let h0 = s.spawn(|| fit_ycc_3dlut_q1(|rgb| eval_fp_rel_srgb(rgb, m_rel_pb, pb_curves, &raw::FP_HSV_PB)));
        let h1 = s.spawn(|| fit_ycc_3dlut_q1(|rgb| eval_fp_rel_argb(rgb, m_rel_pb, pb_curves, &raw::FP_HSV_PB)));
        let h2 = s.spawn(|| fit_ycc_3dlut_q1(|rgb| eval_fp_rel_srgb(rgb, m_rel_wg, wg_curves, &raw::FP_HSV_WG)));
        let h3 = s.spawn(|| fit_ycc_3dlut_q1(|rgb| eval_fp_rel_argb(rgb, m_rel_wg, wg_curves, &raw::FP_HSV_WG)));
        (h0.join().unwrap(), h1.join().unwrap(), h2.join().unwrap(), h3.join().unwrap())
    });

    let pb_lut_s = upsample_257_to_4096(&raw::POWDER_BLUE_LUT_SRGB_257);
    let wg_lut_s = upsample_257_to_4096(&raw::WARM_GOLD_LUT_SRGB_257);
    let l709_lut_s = upsample_257_to_4096(&raw::LOOK_709_LUT_SRGB_257);

    let color = [
        FpColorProfile {
            cmcm_q10: raw::POWDER_BLUE_CMCM_Q10,
            mck_srgb_q10: Some(raw::POWDER_BLUE_MCK_SRGB_Q10),
            mck_argb_q10: Some(mcas_srgb_to_argb(&raw::POWDER_BLUE_MCK_SRGB_Q10)),
            lut_srgb_raw: pb_lut_s,
            lut_argb_raw: upsample_257_to_4096_argb(&raw::POWDER_BLUE_LUT_SRGB_257),
            lut3d_srgb_q1: Some(pb_3d_s),
            lut3d_argb_q1: Some(pb_3d_a),
            meta: [22, 0, 56, 1],
        },
        FpColorProfile {
            cmcm_q10: raw::WARM_GOLD_CMCM_Q10,
            mck_srgb_q10: Some(raw::WARM_GOLD_MCK_SRGB_Q10),
            mck_argb_q10: Some(mcas_srgb_to_argb(&raw::WARM_GOLD_MCK_SRGB_Q10)),
            lut_srgb_raw: wg_lut_s,
            lut_argb_raw: upsample_257_to_4096_argb(&raw::WARM_GOLD_LUT_SRGB_257),
            lut3d_srgb_q1: Some(wg_3d_s),
            lut3d_argb_q1: Some(wg_3d_a),
            meta: [26, 0, 72, 2],
        },
        FpColorProfile {
            cmcm_q10: raw::LOOK_709_CMCM_Q10,
            mck_srgb_q10: None,
            mck_argb_q10: None,
            lut_srgb_raw: l709_lut_s,
            lut_argb_raw: upsample_257_to_4096_argb(&raw::LOOK_709_LUT_SRGB_257),
            lut3d_srgb_q1: None,
            lut3d_argb_q1: None,
            meta: [20, 1, 40, 1],
        },
    ];

    let duotone = std::array::from_fn(|k| {
        let p = &raw::DUOTONE_RAW[k];
        let [wr, wg, wb] = p.luma_q10;
        let cmcm_q10 = [wr, wg, wb, wr, wg, wb, wr, wg, wb];
        let lut_srgb_raw = upsample_257_to_4096(&p.lut_257);
        let lut_argb_raw = upsample_257_to_4096_argb(&p.lut_257);
        let mut toner_cb_cr = [0u8; 512];
        for y in 0..256 {
            toner_cb_cr[y * 2] = p.toner_cb[y] as u8;
            toner_cb_cr[y * 2 + 1] = p.toner_cr[y] as u8;
        }
        DuotoneProfile {
            cmcm_q10,
            lut_srgb_raw,
            lut_argb_raw,
            toner_cb_cr,
            meta: [34, 2, 56, 1],
        }
    });

    FpProfiles { color, duotone }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CC24: [[u8; 3]; 24] = [
        [115, 82, 68], [194, 150, 130], [98, 122, 157], [87, 108, 67], [133, 128, 177], [103, 189, 170],
        [214, 126, 44], [80, 91, 166], [193, 90, 99], [94, 60, 108], [157, 188, 64], [224, 163, 46],
        [56, 61, 150], [70, 148, 73], [175, 54, 60], [231, 199, 31], [187, 86, 149], [8, 133, 161],
        [243, 243, 242], [200, 200, 200], [160, 160, 160], [122, 122, 121], [85, 85, 85], [52, 52, 52],
    ];

    fn rgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
        let (r, g, b) = (srgb_eotf(rgb[0]), srgb_eotf(rgb[1]), srgb_eotf(rgb[2]));
        let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
        let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
        let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
        let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
        let (fx, fy, fz) = (f(x), f(y), f(z));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    fn delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
        let (la, lb) = (rgb_to_lab(a), rgb_to_lab(b));
        ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt()
    }

    fn eval_ycc_3dlut(rgb: [f64; 3], lut: &[u8; 4131]) -> [f64; 3] {
        let (r, g, b) = (rgb[0] * 255.0, rgb[1] * 255.0, rgb[2] * 255.0);
        let ycc = [
            (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 255.0),
            (-0.168736 * r - 0.331264 * g + 0.5 * b + 128.0).clamp(0.0, 255.0),
            (0.5 * r - 0.418688 * g - 0.081312 * b + 128.0).clamp(0.0, 255.0),
        ];
        let iy = ((ycc[0] / 16.0).floor() as usize).min(15);
        let icb = ((ycc[1] / 32.0).floor() as usize).min(7);
        let icr = ((ycc[2] / 32.0).floor() as usize).min(7);
        let fx = (ycc[0] - iy as f64 * 16.0) / 16.0;
        let fy = (ycc[1] - icb as f64 * 32.0) / 32.0;
        let fz = (ycc[2] - icr as f64 * 32.0) / 32.0;
        let (sy, scb, scr) = (81usize, 9usize, 1usize);
        let p0 = iy * sy + icb * scb + icr * scr;
        let p3 = p0 + sy + scb + scr;
        let (d1, d2, a, bb, c) = if fx >= fy && fy >= fz {
            (sy, sy + scb, fx, fy, fz)
        } else if fx >= fz && fz > fy {
            (sy, sy + scr, fx, fz, fy)
        } else if fz > fx && fx >= fy {
            (scr, sy + scr, fz, fx, fy)
        } else if fz >= fy && fy > fx {
            (scr, scb + scr, fz, fy, fx)
        } else if fy > fz && fz >= fx {
            (scb, scb + scr, fy, fz, fx)
        } else {
            (scb, sy + scb, fy, fx, fz)
        };
        let idx = [p0, p0 + d1, p0 + d2, p3];
        let w = [1.0 - a, a - bb, bb - c, c];
        let mut o = [0.0; 3];
        for ch in 0..3 {
            let delta: f64 = (0..4).map(|k| w[k] * (lut[idx[k] * 3 + ch] as i8 as f64) * 0.5).sum();
            o[ch] = (ycc[ch] + delta).clamp(0.0, 255.0);
        }
        let (yy, cb, cr) = (o[0], o[1] - 128.0, o[2] - 128.0);
        [
            ((yy + 1.402 * cr) / 255.0).clamp(0.0, 1.0),
            ((yy - 0.344136 * cb - 0.714136 * cr) / 255.0).clamp(0.0, 1.0),
            ((yy + 1.772 * cb) / 255.0).clamp(0.0, 1.0),
        ]
    }

    #[test]
    fn fp_profiles_color_science_and_invariants() {
        let p = fp_profiles();
        let m_std_inv = mat_inv3(raw::FP_STD_MAT);
        let m_rel_pb = mat_mul3(raw::FP_PB_MAT, m_std_inv);
        let m_rel_wg = mat_mul3(raw::FP_WG_MAT, m_std_inv);
        let pb_c = [&raw::FP_CURVE_PB_65; 3];
        let wg_c = [&raw::FP_CURVE_WG_R_65, &raw::FP_CURVE_WG_G_65, &raw::FP_CURVE_WG_B_65];

        // 1. Powder Blue & Warm Gold 3D LUT CC24 accuracy
        let mut pb_sum = 0.0;
        let mut wg_sum = 0.0;
        for c in CC24 {
            let rgb = [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0];
            let pb_tgt = eval_fp_rel_srgb(rgb, m_rel_pb, pb_c, &raw::FP_HSV_PB);
            let pb_got = eval_ycc_3dlut(rgb, p.color[0].lut3d_srgb_q1.as_ref().unwrap());
            pb_sum += delta_e(pb_got, pb_tgt);

            let wg_tgt = eval_fp_rel_srgb(rgb, m_rel_wg, wg_c, &raw::FP_HSV_WG);
            let wg_got = eval_ycc_3dlut(rgb, p.color[1].lut3d_srgb_q1.as_ref().unwrap());
            wg_sum += delta_e(wg_got, wg_tgt);
        }
        assert!(pb_sum / 24.0 < 4.5, "Powder Blue 3D LUT mean dE = {:.2}", pb_sum / 24.0);
        assert!(wg_sum / 24.0 < 4.5, "Warm Gold 3D LUT mean dE = {:.2}", wg_sum / 24.0);

        // 2. 709 Look preserves neutral gray and matches ITU-R BT.709 OETF
        let l709 = &p.color[2];
        for row in 0..3 {
            let sum: i32 = (0..3).map(|col| l709.cmcm_q10[row * 3 + col] as i32).sum();
            assert!((1023..=1025).contains(&sum), "709 Look row {row} sum = {sum}");
        }
        for i in [0usize, 128, 512, 1024, 2048] {
            let x = i as f64 / 2048.0;
            let oetf = if x < 0.018 { 4.5 * x } else { 1.099 * x.powf(0.45) - 0.099 };
            let got = l709.lut_srgb_raw[i] as f64 / 255.0;
            assert!((got - oetf).abs() < 0.015, "709 OETF mismatch at x={x}: got={got:.4}, exp={oetf:.4}");
        }

        // 3. Monotonicity & MCAS row-sum invariants across all 11 modes
        for c in &p.color {
            assert!(c.lut_srgb_raw.windows(2).all(|w| w[0] <= w[1]));
            assert!(c.lut_argb_raw.windows(2).all(|w| w[0] <= w[1]));
            if let Some(ma) = &c.mck_argb_q10 {
                for s in 0..12 {
                    for r in 0..3 {
                        let sum: i32 = (0..3).map(|col| ma[s * 9 + r * 3 + col] as i32).sum();
                        assert_eq!(sum, 1024, "AdobeRGB MCAS sector {s} row {r} sum = {sum}");
                    }
                }
            }
        }
        for (k, d) in p.duotone.iter().enumerate() {
            assert!(d.lut_srgb_raw.windows(2).all(|w| w[0] <= w[1]), "DuoTone {k} sRGB LUT non-monotonic");
            assert!(d.lut_argb_raw.windows(2).all(|w| w[0] <= w[1]), "DuoTone {k} ARGB LUT non-monotonic");
            let row_sum: i32 = d.cmcm_q10[0] as i32 + d.cmcm_q10[1] as i32 + d.cmcm_q10[2] as i32;
            assert_eq!(row_sum, 1024, "DuoTone {k} luma row sum = {row_sum}");
            let max_chroma = d.toner_cb_cr.iter().map(|&b| (b as i8).unsigned_abs()).max().unwrap_or(0);
            assert!(max_chroma >= 25, "DuoTone {k} toner chroma too weak ({max_chroma})");
        }
    }
}
