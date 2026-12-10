//! sigma fp & bf color looks (powder blue, warm gold, rich, calm, 709 look, duotone #1..#9)

use std::sync::OnceLock;

struct DuotoneRaw {
    luma_q10: [i16; 3],
    lut_257: [u8; 257],
    toner_cb: [i8; 256],
    toner_cr: [i8; 256],
}

struct FpData {
    fp_std_mat: [[f64; 3]; 3],
    fp_pb_mat: [[f64; 3]; 3],
    fp_wg_mat: [[f64; 3]; 3],
    fp_hsv_std: [[f64; 3]; 24],
    fp_hsv_pb: [[f64; 3]; 24],
    fp_hsv_wg: [[f64; 3]; 24],
    fp_curve_std_65: [f64; 65],
    fp_curve_pb_65: [f64; 65],
    fp_curve_wg_r_65: [f64; 65],
    fp_curve_wg_g_65: [f64; 65],
    fp_curve_wg_b_65: [f64; 65],
    powder_blue_cmcm_q10: [i16; 9],
    powder_blue_lut_srgb_257: [u8; 257],
    warm_gold_cmcm_q10: [i16; 9],
    warm_gold_lut_srgb_257: [u8; 257],
    look_709_cmcm_q10: [i16; 9],
    look_709_lut_srgb_257: [u8; 257],
    duotone_raw: [DuotoneRaw; 8],
    bf_curve_std_raw_65: [u16; 65],
    bf_curve_rich_raw_65: [u16; 65],
    bf_curve_calm_raw_65: [u16; 65],
    bf_std_cc0_q8: [i16; 9],
    bf_rich_cc0_q8: [i16; 9],
    bf_calm_cc0_q8: [i16; 9],
    bf_std_mac_lv1_q10: [[i16; 9]; 12],
    bf_rich_mac_lv1_q10: [[i16; 9]; 12],
    bf_calm_mac_lv1_q10: [[i16; 9]; 12],
}

fn fp_data() -> &'static FpData {
    static CELL: OnceLock<FpData> = OnceLock::new();
    CELL.get_or_init(load_fp_data)
}

struct Bin<'a>(&'a [u8]);

impl Bin<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().expect("fixed byte slice")
    }
    fn f64(&mut self) -> f64 { f64::from_le_bytes(self.take()) }
    fn i16(&mut self) -> i16 { i16::from_le_bytes(self.take()) }
    fn u16(&mut self) -> u16 { u16::from_le_bytes(self.take()) }
    fn f64_arr<const N: usize>(&mut self) -> [f64; N] { std::array::from_fn(|_| self.f64()) }
    fn f64_mat<const R: usize, const C: usize>(&mut self) -> [[f64; C]; R] { std::array::from_fn(|_| self.f64_arr()) }
    fn i16_arr<const N: usize>(&mut self) -> [i16; N] { std::array::from_fn(|_| self.i16()) }
    fn i16_mat<const R: usize, const C: usize>(&mut self) -> [[i16; C]; R] { std::array::from_fn(|_| self.i16_arr()) }
    fn u16_arr<const N: usize>(&mut self) -> [u16; N] { std::array::from_fn(|_| self.u16()) }
    fn i8_arr<const N: usize>(&mut self) -> [i8; N] { self.take::<N>().map(|b| b as i8) }
}

fn load_fp_data() -> FpData {
    let mut b = Bin(include_bytes!("../../../data/fp.bin"));
    assert_eq!(&b.take::<8>(), b"D2FP\x01\x00\x00\x00", "bad data/fp.bin header");
    let data = FpData {
        fp_std_mat: b.f64_mat(),
        fp_pb_mat: b.f64_mat(),
        fp_wg_mat: b.f64_mat(),
        fp_hsv_std: b.f64_mat(),
        fp_hsv_pb: b.f64_mat(),
        fp_hsv_wg: b.f64_mat(),
        fp_curve_std_65: b.f64_arr(),
        fp_curve_pb_65: b.f64_arr(),
        fp_curve_wg_r_65: b.f64_arr(),
        fp_curve_wg_g_65: b.f64_arr(),
        fp_curve_wg_b_65: b.f64_arr(),
        powder_blue_cmcm_q10: b.i16_arr(),
        powder_blue_lut_srgb_257: b.take(),
        warm_gold_cmcm_q10: b.i16_arr(),
        warm_gold_lut_srgb_257: b.take(),
        look_709_cmcm_q10: b.i16_arr(),
        look_709_lut_srgb_257: b.take(),
        duotone_raw: std::array::from_fn(|_| DuotoneRaw {
            luma_q10: b.i16_arr(),
            lut_257: b.take(),
            toner_cb: b.i8_arr(),
            toner_cr: b.i8_arr(),
        }),
        bf_curve_std_raw_65: b.u16_arr(),
        bf_curve_rich_raw_65: b.u16_arr(),
        bf_curve_calm_raw_65: b.u16_arr(),
        bf_std_cc0_q8: b.i16_arr(),
        bf_rich_cc0_q8: b.i16_arr(),
        bf_calm_cc0_q8: b.i16_arr(),
        bf_std_mac_lv1_q10: b.i16_mat(),
        bf_rich_mac_lv1_q10: b.i16_mat(),
        bf_calm_mac_lv1_q10: b.i16_mat(),
    };
    assert!(b.0.is_empty(), "trailing bytes in data/fp.bin");
    data
}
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
    pub color: Vec<FpColorProfile>,    // Powder Blue (220), Warm Gold (221), Rich (222), Calm (223), 709 Look (224)
    pub duotone: [DuotoneProfile; 8],  // DuoTone palettes 225..=232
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
        let mid = usize::midpoint(lo, hi);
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

/// sigma fp relative-to-standard transform in sRGB `[0, 1]^3`
fn eval_fp_rel_srgb(
    rgb: [f64; 3],
    m_rel: [[f64; 3]; 3],
    curves: [&[f64; 65]; 3],
    hsv_m: &[[f64; 3]; 24],
) -> [f64; 3] {
    let u = apply_hsv_lut(rgb, &fp_data().fp_hsv_std, true);
    let lin = [
        inv_curve65(&fp_data().fp_curve_std_65, u[0]),
        inv_curve65(&fp_data().fp_curve_std_65, u[1]),
        inv_curve65(&fp_data().fp_curve_std_65, u[2]),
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

/// upsample 257-pt `[0, 1]` curve to monotonic 4096-entry `[0, 2.0]` dp2m raw LUT (`2048 = 1.0`)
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

/// upsample 257-pt sRGB LUT in float to AdobeRGB (gamma 256/563) 4096-entry LUT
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

fn norm_bf_curve(raw_c: &[u16; 65]) -> [f64; 65] {
    std::array::from_fn(|i| raw_c[i] as f64 / 16383.0)
}

fn norm_mat3_i16(m: &[i16; 9]) -> [[f64; 3]; 3] {
    std::array::from_fn(|r| {
        let row = [m[r * 3] as f64, m[r * 3 + 1] as f64, m[r * 3 + 2] as f64];
        let sum = row[0] + row[1] + row[2];
        [row[0] / sum, row[1] / sum, row[2] / sum]
    })
}

/// milbeaut m20v 12-sector CbCr boundaries (0, 45, 90, 117, ..., 333 deg)
const BF_MAC_BOUNDS_DEG: [f64; 13] = [
    0.0, 45.0, 90.0, 117.0, 144.0, 171.0, 198.0, 225.0, 252.0, 279.0, 306.0, 333.0, 360.0,
];

fn bf_mac_sector(rgb: [f64; 3]) -> usize {
    let cb = -0.168736 * rgb[0] - 0.331264 * rgb[1] + 0.5 * rgb[2];
    let cr = 0.5 * rgb[0] - 0.418688 * rgb[1] - 0.081312 * rgb[2];
    let ang = cr.atan2(cb).to_degrees().rem_euclid(360.0);
    for g in 0..12 {
        if ang >= BF_MAC_BOUNDS_DEG[g] && ang < BF_MAC_BOUNDS_DEG[g + 1] {
            return g;
        }
    }
    11
}

/// exact dp2m b2y MCAS 12-sector selector matching stock MCID & MCB ([0x800, 0x512, 0x2ED, 0x2ED])
/// sector s covers post-CMCM BT.601 CbCr hue wedge ((s-1)*30, s*30] deg (s=0: 330..360, s=5: 120..150)
fn dp2m_mcas_sector(rgb: [f64; 3]) -> usize {
    const MCID: [usize; 20] = [0, 1, 2, 3, 3, 3, 4, 5, 6, 6, 6, 7, 8, 9, 9, 9, 10, 11, 0, 0];
    let cb = -0.168736 * rgb[0] - 0.331264 * rgb[1] + 0.5 * rgb[2];
    let cr = 0.5 * rgb[0] - 0.418688 * rgb[1] - 0.081312 * rgb[2];
    let (acb, acr) = (cb.abs(), cr.abs());
    let denom = acb + acr;
    if denom < 1e-12 {
        return 0;
    }
    let (q, num) = if cb >= 0.0 && cr >= 0.0 {
        (0usize, acb)
    } else if cb < 0.0 && cr >= 0.0 {
        (1usize, acr)
    } else if cb < 0.0 && cr < 0.0 {
        (2usize, acb)
    } else {
        (3usize, acr)
    };
    let ratio = num / denom;
    let bin = if ratio >= 1.0 - 1e-9 {
        0usize
    } else if ratio >= (0x0512 as f64) / 2048.0 {
        1usize
    } else if ratio >= (0x02ED as f64) / 2048.0 {
        2usize
    } else {
        4usize
    };
    MCID[q * 5 + bin]
}

struct BfModeCtx {
    curve: [f64; 65],
    cc0_inv: [[f64; 3]; 3],
    mac_inv: [[[f64; 3]; 3]; 12],
}

impl BfModeCtx {
    fn new() -> Self {
        let std_cc0 = norm_mat3_i16(&fp_data().bf_std_cc0_q8);
        let std_mac: [[[f64; 3]; 3]; 12] = std::array::from_fn(|s| norm_mat3_i16(&fp_data().bf_std_mac_lv1_q10[s]));
        Self {
            curve: norm_bf_curve(&fp_data().bf_curve_std_raw_65),
            cc0_inv: mat_inv3(std_cc0),
            mac_inv: std::array::from_fn(|s| mat_inv3(std_mac[s])),
        }
    }

    /// per-sector relative matrix M_rel[g] = (CC0_mode * MAC_mode[g]) * (CC0_std * MAC_std[g])^-1
    fn rel_sectors(&self, mode_cc0: [[f64; 3]; 3], mode_mac: &[[[f64; 3]; 3]; 12]) -> [[[f64; 3]; 3]; 12] {
        std::array::from_fn(|g| mat_mul3(mat_mul3(mode_cc0, mode_mac[g]), mat_mul3(self.mac_inv[g], self.cc0_inv)))
    }

    /// resolve BF M20V sector and pre-MAC sensor vector from linear standard RGB
    fn resolve_sector(&self, y_lin: [f64; 3]) -> (usize, [f64; 3]) {
        let v_std = mat_vec(self.cc0_inv, y_lin);
        for (g, &mac_inv) in self.mac_inv.iter().enumerate() {
            let cand = mat_vec(mac_inv, v_std);
            if bf_mac_sector(cand) == g {
                return (g, cand);
            }
        }
        let g = bf_mac_sector(v_std);
        (g, mat_vec(self.mac_inv[g], v_std))
    }
}

/// sigma bf relative-to-standard transform in sRGB `[0, 1]^3` (exact Fr2y MAC -> CC0 -> sRGB -> Tone order)
fn eval_bf_rel_srgb(
    rgb: [f64; 3],
    ctx: &BfModeCtx,
    mode_c: &[f64; 65],
    mode_cc0: [[f64; 3]; 3],
    mode_mac: &[[[f64; 3]; 3]; 12],
) -> [f64; 3] {
    let g_in = [
        inv_curve65(&ctx.curve, rgb[0]),
        inv_curve65(&ctx.curve, rgb[1]),
        inv_curve65(&ctx.curve, rgb[2]),
    ];
    let y_lin = [srgb_eotf(g_in[0]), srgb_eotf(g_in[1]), srgb_eotf(g_in[2])];
    let (g_hit, s) = ctx.resolve_sector(y_lin);
    let y_m = mat_vec(mode_cc0, mat_vec(mode_mac[g_hit], s));
    [
        eval_curve65(mode_c, srgb_oetf(y_m[0])),
        eval_curve65(mode_c, srgb_oetf(y_m[1])),
        eval_curve65(mode_c, srgb_oetf(y_m[2])),
    ]
}

fn eval_bf_rel_argb(
    rgb_a: [f64; 3],
    ctx: &BfModeCtx,
    mode_c: &[f64; 65],
    mode_cc0: [[f64; 3]; 3],
    mode_mac: &[[[f64; 3]; 3]; 12],
) -> [f64; 3] {
    let lin_a = [argb_eotf(rgb_a[0]), argb_eotf(rgb_a[1]), argb_eotf(rgb_a[2])];
    let lin_s = mat_vec(M_ARGB_TO_SRGB, lin_a);
    let srgb_in = [srgb_oetf(lin_s[0]), srgb_oetf(lin_s[1]), srgb_oetf(lin_s[2])];
    let srgb_out = eval_bf_rel_srgb(srgb_in, ctx, mode_c, mode_cc0, mode_mac);
    let lin_s_out = [srgb_eotf(srgb_out[0]), srgb_eotf(srgb_out[1]), srgb_eotf(srgb_out[2])];
    let lin_a_out = mat_vec(M_SRGB_TO_ARGB, lin_s_out);
    [argb_oetf(lin_a_out[0]), argb_oetf(lin_a_out[1]), argb_oetf(lin_a_out[2])]
}

/// quantize one Q10 MCAS row with exact row sum 1024 and +1.5x strength headroom inside signed 12-bit
fn quantize_mcas_row(row: [f64; 3], r: usize) -> [i16; 3] {
    let (c0, c1) = match r {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let mut o0 = rint_even(row[c0] * 1024.0).clamp(-1024.0, 1024.0) as i32;
    let mut o1 = rint_even(row[c1] * 1024.0).clamp(-1024.0, 1024.0) as i32;
    // keep diag = 1024 - round(1.5*o0) - round(1.5*o1) <= 2047 at +5 strength
    if o0 + o1 < -680 {
        let scale = -680.0 / (o0 + o1) as f64;
        o0 = rint_even(o0 as f64 * scale) as i32;
        o1 = rint_even(o1 as f64 * scale) as i32;
        while o0 + o1 < -680 {
            if o0 < o1 { o0 += 1; } else { o1 += 1; }
        }
    }
    let mut out = [0i16; 3];
    out[c0] = o0 as i16;
    out[c1] = o1 as i16;
    out[r] = (1024 - o0 - o1) as i16;
    out
}

/// factor BF M_rel into CMCM and residual MCAS remapped onto dp2m's uniform 30-deg post-CMCM sectors
fn bf_factor_cmcm_mck(ctx: &BfModeCtx, sectors: &[[[f64; 3]; 3]; 12]) -> ([i16; 9], [i16; 108]) {
    const N_ANG: usize = 360;
    const N_SUB: usize = 30;
    let mut avg = [[0.0; 3]; 3];
    for deg in 0..N_ANG {
        let rad = (deg as f64 + 0.5).to_radians();
        let (cb, cr) = (0.25 * rad.cos(), 0.25 * rad.sin());
        let y_lin = [0.5 + 1.402 * cr, 0.5 - 0.344136 * cb - 0.714136 * cr, 0.5 + 1.772 * cb];
        let (g, _) = ctx.resolve_sector(y_lin);
        for r in 0..3 {
            for c in 0..3 {
                avg[r][c] += sectors[g][r][c] / (N_ANG as f64);
            }
        }
    }
    let mut cmcm_q10 = [0i16; 9];
    let mut cmcm_f = [[0.0; 3]; 3];
    for r in 0..3 {
        let q = quantize_mcas_row(avg[r], r);
        for c in 0..3 {
            cmcm_q10[r * 3 + c] = q[c];
            cmcm_f[r][c] = q[c] as f64 / 1024.0;
        }
    }
    let cmcm_inv = mat_inv3(cmcm_f);
    let mut mck_q10 = [0i16; 108];
    for s in 0..12 {
        // dp2m sector s covers post-CMCM angles ((s-1)*30, s*30] mod 360
        let a0 = ((s as f64 - 1.0) * 30.0).rem_euclid(360.0);
        let mut acc = [[0.0; 3]; 3];
        for k in 0..N_SUB {
            let deg = (a0 + (k as f64 + 0.5) * (30.0 / N_SUB as f64)).rem_euclid(360.0);
            let rad = deg.to_radians();
            let (cb, cr) = (0.25 * rad.cos(), 0.25 * rad.sin());
            let v_post = [0.5 + 1.402 * cr, 0.5 - 0.344136 * cb - 0.714136 * cr, 0.5 + 1.772 * cb];
            debug_assert_eq!(dp2m_mcas_sector(v_post), s);
            let y_lin = mat_vec(cmcm_inv, v_post);
            let (g, _) = ctx.resolve_sector(y_lin);
            let res = mat_mul3(sectors[g], cmcm_inv);
            for r in 0..3 {
                for c in 0..3 {
                    acc[r][c] += res[r][c] / (N_SUB as f64);
                }
            }
        }
        for r in 0..3 {
            let q = quantize_mcas_row(acc[r], r);
            for c in 0..3 {
                mck_q10[s * 9 + r * 3 + c] = q[c];
            }
        }
    }
    (cmcm_q10, mck_q10)
}

fn mat3_from_q10(m: &[i16; 9]) -> [[f64; 3]; 3] {
    std::array::from_fn(|r| std::array::from_fn(|c| m[r * 3 + c] as f64 / 1024.0))
}

fn mck_from_q10(m: &[i16; 108]) -> [[[f64; 3]; 3]; 12] {
    std::array::from_fn(|s| std::array::from_fn(|r| std::array::from_fn(|c| m[s * 9 + r * 3 + c] as f64 / 1024.0)))
}

fn eval_lut4096_f64(lut: &[u8; 4096], x: f64) -> f64 {
    let pos = x * 2048.0;
    if pos <= 0.0 {
        return lut[0] as f64 / 255.0;
    }
    if pos >= 4095.0 {
        return lut[4095] as f64 / 255.0;
    }
    let i0 = pos.floor() as usize;
    let f = pos - i0 as f64;
    (lut[i0] as f64 * (1.0 - f) + lut[i0 + 1] as f64 * f) / 255.0
}

fn inv_lut4096_f64(lut: &[u8; 4096], y: f64) -> f64 {
    let target = (y * 255.0).clamp(0.0, 255.0);
    if target <= lut[0] as f64 {
        return 0.0;
    }
    if target >= lut[2048] as f64 {
        return 1.0;
    }
    let (mut lo, mut hi) = (0usize, 2048usize);
    while lo < hi {
        let mid = usize::midpoint(lo, hi);
        if (lut[mid] as f64) < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        return 0.0;
    }
    let (y0, y1) = (lut[lo - 1] as f64, lut[lo] as f64);
    if y1 <= y0 {
        return lo as f64 / 2048.0;
    }
    ((lo - 1) as f64 + (target - y0) / (y1 - y0)) / 2048.0
}

/// fit 12-sector Q10 MCAS aligned to dp2m's uniform 30-deg post-CMCM sectors for an fp mode
fn fit_fp_mcas_dp2m(
    cmcm_q10: &[i16; 9],
    lut_raw: &[u8; 4096],
    eval_ref: impl Fn([f64; 3]) -> [f64; 3],
) -> [i16; 108] {
    let cmcm = mat3_from_q10(cmcm_q10);
    let mut bins: [Vec<([f64; 3], [f64; 3])>; 12] = std::array::from_fn(|_| Vec::new());
    for ir in 1..16 {
        for ig in 1..16 {
            for ib in 1..16 {
                let rgb = [ir as f64 / 16.0, ig as f64 / 16.0, ib as f64 / 16.0];
                let v = mat_vec(cmcm, [srgb_eotf(rgb[0]), srgb_eotf(rgb[1]), srgb_eotf(rgb[2])]);
                if v[0].min(v[1]).min(v[2]) < 0.005 || v[0].max(v[1]).max(v[2]) > 0.98 {
                    continue;
                }
                let cb = -0.168736 * v[0] - 0.331264 * v[1] + 0.5 * v[2];
                let cr = 0.5 * v[0] - 0.418688 * v[1] - 0.081312 * v[2];
                if cb * cb + cr * cr < 1e-4 {
                    continue;
                }
                let tgt = eval_ref(rgb);
                let tl = [
                    inv_lut4096_f64(lut_raw, tgt[0]),
                    inv_lut4096_f64(lut_raw, tgt[1]),
                    inv_lut4096_f64(lut_raw, tgt[2]),
                ];
                bins[dp2m_mcas_sector(v)].push((v, tl));
            }
        }
    }
    let mut mck = [0i16; 108];
    for (s, samples) in bins.iter().enumerate() {
        for r in 0..3 {
            let (c0, c1) = match r {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            let (mut a00, mut a01, mut a11, mut b0, mut b1) = (0.08, 0.0, 0.08, 0.0, 0.0);
            for &(v, tl) in samples {
                let (d0, d1, rhs) = (v[c0] - v[r], v[c1] - v[r], tl[r] - v[r]);
                a00 += d0 * d0;
                a01 += d0 * d1;
                a11 += d1 * d1;
                b0 += d0 * rhs;
                b1 += d1 * rhs;
            }
            let det = a00 * a11 - a01 * a01;
            let (o0, o1) = if det.abs() > 1e-12 {
                ((a11 * b0 - a01 * b1) / det, (a00 * b1 - a01 * b0) / det)
            } else {
                (0.0, 0.0)
            };
            let mut row = [0.0; 3];
            row[c0] = o0;
            row[c1] = o1;
            row[r] = 1.0 - o0 - o1;
            let q = quantize_mcas_row(row, r);
            for c in 0..3 {
                mck[s * 9 + r * 3 + c] = q[c];
            }
        }
    }
    mck
}

/// evaluate quantized m5 HW stage (EOTF -> CMCM -> dp2m 12-sector MCAS -> 4096-pt 1D LUT)
fn eval_hw_stage(
    rgb: [f64; 3],
    is_argb: bool,
    cmcm: &[[f64; 3]; 3],
    mck: &[[[f64; 3]; 3]; 12],
    lut_raw: &[u8; 4096],
) -> ([f64; 3], bool) {
    let lin = if is_argb {
        [argb_eotf(rgb[0]), argb_eotf(rgb[1]), argb_eotf(rgb[2])]
    } else {
        [srgb_eotf(rgb[0]), srgb_eotf(rgb[1]), srgb_eotf(rgb[2])]
    };
    let v = mat_vec(*cmcm, lin);
    let vm = mat_vec(mck[dp2m_mcas_sector(v)], v);
    let clipped = vm[0].min(vm[1]).min(vm[2]) < 0.0 || vm[0].max(vm[1]).max(vm[2]) > 1.0;
    (
        [
            eval_lut4096_f64(lut_raw, vm[0]),
            eval_lut4096_f64(lut_raw, vm[1]),
            eval_lut4096_f64(lut_raw, vm[2]),
        ],
        clipped,
    )
}


/// pin neutral-axis spine (Cb=128, Cr=128 -> icb=4, icr=4) to zero chroma delta for exact gray invariance
fn pin_neutral_spine(mut lut: [u8; 4131]) -> [u8; 4131] {
    for iy in 0..17 {
        let base = (iy * 81 + 4 * 9 + 4) * 3;
        lut[base + 1] = 0;
        lut[base + 2] = 0;
    }
    lut
}

/// 257-pt sRGB HW fast-path tone LUT for BF relative curve c_rel(srgb_oetf(x))
fn bf_lut_srgb_257(std_c: &[f64; 65], mode_c: &[f64; 65]) -> [u8; 257] {
    let mut out = [0u8; 257];
    let mut prev = 0u8;
    for (k, slot) in out.iter_mut().enumerate() {
        let u = srgb_oetf(k as f64 / 256.0);
        let y = eval_curve65(mode_c, inv_curve65(std_c, u));
        let v = rint_even(y * 255.0).clamp(0.0, 255.0) as u8;
        prev = prev.max(v);
        *slot = prev;
    }
    out
}

/// transform 12-sector Q10 MCAS from sRGB to AdobeRGB primaries (row sum 1024)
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
            let q = quantize_mcas_row(ma[r], r);
            for c in 0..3 {
                out[s * 9 + r * 3 + c] = q[c];
            }
        }
    }
    out
}

pub fn fp_profiles() -> &'static FpProfiles {
    static CELL: OnceLock<FpProfiles> = OnceLock::new();
    CELL.get_or_init(build_profiles)
}

fn build_profiles() -> FpProfiles {
    let m_std_inv = mat_inv3(fp_data().fp_std_mat);
    let m_rel_pb = mat_mul3(fp_data().fp_pb_mat, m_std_inv);
    let m_rel_wg = mat_mul3(fp_data().fp_wg_mat, m_std_inv);

    let pb_curves = [&fp_data().fp_curve_pb_65, &fp_data().fp_curve_pb_65, &fp_data().fp_curve_pb_65];
    let wg_curves = [&fp_data().fp_curve_wg_r_65, &fp_data().fp_curve_wg_g_65, &fp_data().fp_curve_wg_b_65];

    let bf_ctx = BfModeCtx::new();
    let bf_rich_c = norm_bf_curve(&fp_data().bf_curve_rich_raw_65);
    let bf_calm_c = norm_bf_curve(&fp_data().bf_curve_calm_raw_65);
    let bf_rich_cc0 = norm_mat3_i16(&fp_data().bf_rich_cc0_q8);
    let bf_calm_cc0 = norm_mat3_i16(&fp_data().bf_calm_cc0_q8);
    let bf_rich_mac: [[[f64; 3]; 3]; 12] = std::array::from_fn(|s| norm_mat3_i16(&fp_data().bf_rich_mac_lv1_q10[s]));
    let bf_calm_mac: [[[f64; 3]; 3]; 12] = std::array::from_fn(|s| norm_mat3_i16(&fp_data().bf_calm_mac_lv1_q10[s]));
    let bf_rich_rel = bf_ctx.rel_sectors(bf_rich_cc0, &bf_rich_mac);
    let bf_calm_rel = bf_ctx.rel_sectors(bf_calm_cc0, &bf_calm_mac);

    // build quantized HW stages (CMCM + dp2m 30-deg MCAS + 1D LUT) before fitting residual 3D LUTs
    let (rich_cmcm, rich_mck_s) = bf_factor_cmcm_mck(&bf_ctx, &bf_rich_rel);
    let (calm_cmcm, calm_mck_s) = bf_factor_cmcm_mck(&bf_ctx, &bf_calm_rel);
    let rich_lut_257 = bf_lut_srgb_257(&bf_ctx.curve, &bf_rich_c);
    let calm_lut_257 = bf_lut_srgb_257(&bf_ctx.curve, &bf_calm_c);

    let pb_lut_s = upsample_257_to_4096(&fp_data().powder_blue_lut_srgb_257);
    let pb_lut_a = upsample_257_to_4096_argb(&fp_data().powder_blue_lut_srgb_257);
    let wg_lut_s = upsample_257_to_4096(&fp_data().warm_gold_lut_srgb_257);
    let wg_lut_a = upsample_257_to_4096_argb(&fp_data().warm_gold_lut_srgb_257);
    let rich_lut_s = upsample_257_to_4096(&rich_lut_257);
    let rich_lut_a = upsample_257_to_4096_argb(&rich_lut_257);
    let calm_lut_s = upsample_257_to_4096(&calm_lut_257);
    let calm_lut_a = upsample_257_to_4096_argb(&calm_lut_257);
    let l709_lut_s = upsample_257_to_4096(&fp_data().look_709_lut_srgb_257);

    let pb_mck_s = fit_fp_mcas_dp2m(&fp_data().powder_blue_cmcm_q10, &pb_lut_s, |rgb| {
        eval_fp_rel_srgb(rgb, m_rel_pb, pb_curves, &fp_data().fp_hsv_pb)
    });
    let pb_mck_a = mcas_srgb_to_argb(&pb_mck_s);
    let wg_mck_s = fit_fp_mcas_dp2m(&fp_data().warm_gold_cmcm_q10, &wg_lut_s, |rgb| {
        eval_fp_rel_srgb(rgb, m_rel_wg, wg_curves, &fp_data().fp_hsv_wg)
    });
    let wg_mck_a = mcas_srgb_to_argb(&wg_mck_s);
    let rich_mck_a = mcas_srgb_to_argb(&rich_mck_s);
    let calm_mck_a = mcas_srgb_to_argb(&calm_mck_s);

    let pb_cmcm_f = mat3_from_q10(&fp_data().powder_blue_cmcm_q10);
    let wg_cmcm_f = mat3_from_q10(&fp_data().warm_gold_cmcm_q10);
    let rich_cmcm_f = mat3_from_q10(&rich_cmcm);
    let calm_cmcm_f = mat3_from_q10(&calm_cmcm);
    let pb_mck_sf = mck_from_q10(&pb_mck_s);
    let pb_mck_af = mck_from_q10(&pb_mck_a);
    let wg_mck_sf = mck_from_q10(&wg_mck_s);
    let wg_mck_af = mck_from_q10(&wg_mck_a);
    let rich_mck_sf = mck_from_q10(&rich_mck_s);
    let rich_mck_af = mck_from_q10(&rich_mck_a);
    let calm_mck_sf = mck_from_q10(&calm_mck_s);
    let calm_mck_af = mck_from_q10(&calm_mck_a);

    // solve all 8 17x9x9x3 Q1 residual 3D LUTs on top of HW stage in parallel (PB, WG, Rich, Calm x sRGB & AdobeRGB)
    let (pb_3d_s, pb_3d_a, wg_3d_s, wg_3d_a, rich_3d_s, rich_3d_a, calm_3d_s, calm_3d_a) = std::thread::scope(|s| {
        let h0 = s.spawn(|| {
            crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, false, &pb_cmcm_f, &pb_mck_sf, &pb_lut_s),
                |rgb| eval_fp_rel_srgb(rgb, m_rel_pb, pb_curves, &fp_data().fp_hsv_pb),
            )
        });
        let h1 = s.spawn(|| {
            crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, true, &pb_cmcm_f, &pb_mck_af, &pb_lut_a),
                |rgb| eval_fp_rel_argb(rgb, m_rel_pb, pb_curves, &fp_data().fp_hsv_pb),
            )
        });
        let h2 = s.spawn(|| {
            crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, false, &wg_cmcm_f, &wg_mck_sf, &wg_lut_s),
                |rgb| eval_fp_rel_srgb(rgb, m_rel_wg, wg_curves, &fp_data().fp_hsv_wg),
            )
        });
        let h3 = s.spawn(|| {
            crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, true, &wg_cmcm_f, &wg_mck_af, &wg_lut_a),
                |rgb| eval_fp_rel_argb(rgb, m_rel_wg, wg_curves, &fp_data().fp_hsv_wg),
            )
        });
        let h4 = s.spawn(|| {
            pin_neutral_spine(crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, false, &rich_cmcm_f, &rich_mck_sf, &rich_lut_s),
                |rgb| eval_bf_rel_srgb(rgb, &bf_ctx, &bf_rich_c, bf_rich_cc0, &bf_rich_mac),
            ))
        });
        let h5 = s.spawn(|| {
            pin_neutral_spine(crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, true, &rich_cmcm_f, &rich_mck_af, &rich_lut_a),
                |rgb| eval_bf_rel_argb(rgb, &bf_ctx, &bf_rich_c, bf_rich_cc0, &bf_rich_mac),
            ))
        });
        let h6 = s.spawn(|| {
            pin_neutral_spine(crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, false, &calm_cmcm_f, &calm_mck_sf, &calm_lut_s),
                |rgb| eval_bf_rel_srgb(rgb, &bf_ctx, &bf_calm_c, bf_calm_cc0, &bf_calm_mac),
            ))
        });
        let h7 = s.spawn(|| {
            pin_neutral_spine(crate::lut::fit_ycc_residual_3dlut_q1(
                |rgb| eval_hw_stage(rgb, true, &calm_cmcm_f, &calm_mck_af, &calm_lut_a),
                |rgb| eval_bf_rel_argb(rgb, &bf_ctx, &bf_calm_c, bf_calm_cc0, &bf_calm_mac),
            ))
        });
        (
            h0.join().expect("fp worker"),
            h1.join().expect("fp worker"),
            h2.join().expect("fp worker"),
            h3.join().expect("fp worker"),
            h4.join().expect("fp worker"),
            h5.join().expect("fp worker"),
            h6.join().expect("fp worker"),
            h7.join().expect("fp worker"),
        )
    });

    let color = vec![
        FpColorProfile {
            cmcm_q10: fp_data().powder_blue_cmcm_q10,
            mck_srgb_q10: Some(pb_mck_s),
            mck_argb_q10: Some(pb_mck_a),
            lut_srgb_raw: pb_lut_s,
            lut_argb_raw: pb_lut_a,
            lut3d_srgb_q1: Some(pb_3d_s),
            lut3d_argb_q1: Some(pb_3d_a),
            meta: [22, 0, 56, 1],
        },
        FpColorProfile {
            cmcm_q10: fp_data().warm_gold_cmcm_q10,
            mck_srgb_q10: Some(wg_mck_s),
            mck_argb_q10: Some(wg_mck_a),
            lut_srgb_raw: wg_lut_s,
            lut_argb_raw: wg_lut_a,
            lut3d_srgb_q1: Some(wg_3d_s),
            lut3d_argb_q1: Some(wg_3d_a),
            meta: [26, 0, 72, 2],
        },
        FpColorProfile {
            cmcm_q10: rich_cmcm,
            mck_srgb_q10: Some(rich_mck_s),
            mck_argb_q10: Some(rich_mck_a),
            lut_srgb_raw: rich_lut_s,
            lut_argb_raw: rich_lut_a,
            lut3d_srgb_q1: Some(rich_3d_s),
            lut3d_argb_q1: Some(rich_3d_a),
            meta: [24, 0, 56, 1],
        },
        FpColorProfile {
            cmcm_q10: calm_cmcm,
            mck_srgb_q10: Some(calm_mck_s),
            mck_argb_q10: Some(calm_mck_a),
            lut_srgb_raw: calm_lut_s,
            lut_argb_raw: calm_lut_a,
            lut3d_srgb_q1: Some(calm_3d_s),
            lut3d_argb_q1: Some(calm_3d_a),
            meta: [22, 0, 48, 1],
        },
        FpColorProfile {
            cmcm_q10: fp_data().look_709_cmcm_q10,
            mck_srgb_q10: None,
            mck_argb_q10: None,
            lut_srgb_raw: l709_lut_s,
            lut_argb_raw: upsample_257_to_4096_argb(&fp_data().look_709_lut_srgb_257),
            lut3d_srgb_q1: None,
            lut3d_argb_q1: None,
            meta: [20, 1, 40, 1],
        },
    ];

    let duotone = std::array::from_fn(|k| {
        let p = &fp_data().duotone_raw[k];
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
        let m_std_inv = mat_inv3(fp_data().fp_std_mat);
        let m_rel_pb = mat_mul3(fp_data().fp_pb_mat, m_std_inv);
        let m_rel_wg = mat_mul3(fp_data().fp_wg_mat, m_std_inv);
        let pb_c = [&fp_data().fp_curve_pb_65; 3];
        let wg_c = [&fp_data().fp_curve_wg_r_65, &fp_data().fp_curve_wg_g_65, &fp_data().fp_curve_wg_b_65];

        let eval_prof_hw = |prof: &FpColorProfile, rgb: [f64; 3], is_argb: bool| -> [f64; 3] {
            let cmcm = mat3_from_q10(&prof.cmcm_q10);
            let mck = mck_from_q10(if is_argb {
                prof.mck_argb_q10.as_ref().unwrap()
            } else {
                prof.mck_srgb_q10.as_ref().unwrap()
            });
            let lut = if is_argb { &prof.lut_argb_raw } else { &prof.lut_srgb_raw };
            eval_hw_stage(rgb, is_argb, &cmcm, &mck, lut).0
        };
        let eval_prof_3d = |prof: &FpColorProfile, rgb: [f64; 3], is_argb: bool| -> [f64; 3] {
            let hw = eval_prof_hw(prof, rgb, is_argb);
            let l3 = if is_argb {
                prof.lut3d_argb_q1.as_ref().unwrap()
            } else {
                prof.lut3d_srgb_q1.as_ref().unwrap()
            };
            eval_ycc_3dlut(hw, l3)
        };

        // powder blue & warm gold: full HW + residual 3D LUT CC24 accuracy (sRGB & AdobeRGB) + zero double-application
        let (mut pb_s, mut pb_a, mut wg_s, mut wg_a) = (0.0, 0.0, 0.0, 0.0);
        for c in CC24 {
            let rgb = [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0];
            pb_s += delta_e(eval_prof_3d(&p.color[0], rgb, false), eval_fp_rel_srgb(rgb, m_rel_pb, pb_c, &fp_data().fp_hsv_pb));
            pb_a += delta_e(eval_prof_3d(&p.color[0], rgb, true), eval_fp_rel_argb(rgb, m_rel_pb, pb_c, &fp_data().fp_hsv_pb));
            wg_s += delta_e(eval_prof_3d(&p.color[1], rgb, false), eval_fp_rel_srgb(rgb, m_rel_wg, wg_c, &fp_data().fp_hsv_wg));
            wg_a += delta_e(eval_prof_3d(&p.color[1], rgb, true), eval_fp_rel_argb(rgb, m_rel_wg, wg_c, &fp_data().fp_hsv_wg));
        }
        assert!(pb_s / 24.0 < 4.5, "Powder Blue sRGB HW+3D mean dE = {:.2}", pb_s / 24.0);
        assert!(pb_a / 24.0 < 4.5, "Powder Blue ARGB HW+3D mean dE = {:.2}", pb_a / 24.0);
        assert!(wg_s / 24.0 < 4.5, "Warm Gold sRGB HW+3D mean dE = {:.2}", wg_s / 24.0);
        assert!(wg_a / 24.0 < 5.2, "Warm Gold ARGB HW+3D mean dE = {:.2}", wg_a / 24.0);

        // mid-gray double-application guard (PB luma lift & WG warm chroma must not double)
        let pb_mid_ref = crate::lut::rgb_to_ycbcr(eval_fp_rel_srgb([0.5; 3], m_rel_pb, pb_c, &fp_data().fp_hsv_pb));
        let pb_mid_got = crate::lut::rgb_to_ycbcr(eval_prof_3d(&p.color[0], [0.5; 3], false));
        assert!((pb_mid_got[0] - pb_mid_ref[0]).abs() < 4.0, "PB mid-gray Y double-applied: got={} ref={}", pb_mid_got[0], pb_mid_ref[0]);
        let wg_mid_ref = crate::lut::rgb_to_ycbcr(eval_fp_rel_srgb([0.5; 3], m_rel_wg, wg_c, &fp_data().fp_hsv_wg));
        let wg_mid_got = crate::lut::rgb_to_ycbcr(eval_prof_3d(&p.color[1], [0.5; 3], false));
        assert!(
            (wg_mid_got[1] - wg_mid_ref[1]).abs() < 4.0 && (wg_mid_got[2] - wg_mid_ref[2]).abs() < 4.0,
            "WG mid-gray chroma double-applied: got={wg_mid_got:?} ref={wg_mid_ref:?}"
        );

        // sigma bf Rich & Calm: neutral-gray invariance, curve anchors, DP2M MCAS sector parity, and HW+3D CC24 accuracy
        let bf_std_c = norm_bf_curve(&fp_data().bf_curve_std_raw_65);
        let bf_rich_c = norm_bf_curve(&fp_data().bf_curve_rich_raw_65);
        let bf_calm_c = norm_bf_curve(&fp_data().bf_curve_calm_raw_65);
        for (name, c) in [("Std", &bf_std_c), ("Rich", &bf_rich_c), ("Calm", &bf_calm_c)] {
            assert!(c.iter().all(|&v| (0.0..=1.0).contains(&v)), "BF {name} curve out of [0, 1]");
            assert!(c.windows(2).all(|w| w[0] <= w[1]), "BF {name} curve non-monotonic");
        }
        let rich_mid = eval_curve65(&bf_rich_c, inv_curve65(&bf_std_c, 0.50));
        let calm_q1 = eval_curve65(&bf_calm_c, inv_curve65(&bf_std_c, 0.25));
        let calm_mid = eval_curve65(&bf_calm_c, inv_curve65(&bf_std_c, 0.50));
        assert!((rich_mid - 0.4878).abs() < 0.002, "Rich c_rel(0.50) = {rich_mid:.4}");
        assert!((calm_q1 - 0.4161).abs() < 0.002, "Calm c_rel(0.25) = {calm_q1:.4}");
        assert!((calm_mid - 0.5534).abs() < 0.002, "Calm c_rel(0.50) = {calm_mid:.4}");

        let bf_ctx = BfModeCtx::new();
        let bf_rich_cc0 = norm_mat3_i16(&fp_data().bf_rich_cc0_q8);
        let bf_calm_cc0 = norm_mat3_i16(&fp_data().bf_calm_cc0_q8);
        let bf_rich_mac: [[[f64; 3]; 3]; 12] = std::array::from_fn(|s| norm_mat3_i16(&fp_data().bf_rich_mac_lv1_q10[s]));
        let bf_calm_mac: [[[f64; 3]; 3]; 12] = std::array::from_fn(|s| norm_mat3_i16(&fp_data().bf_calm_mac_lv1_q10[s]));

        // bright orange (186, 110, 16) in Calm HW must stay warm muted orange (never B > G pink)
        let chair = [186.0 / 255.0, 110.0 / 255.0, 16.0 / 255.0];
        let calm_chair_ref = eval_bf_rel_srgb(chair, &bf_ctx, &bf_calm_c, bf_calm_cc0, &bf_calm_mac);
        let calm_chair_hw = eval_prof_hw(&p.color[3], chair, false);
        assert!(
            calm_chair_hw[0] > calm_chair_hw[1] && calm_chair_hw[1] > calm_chair_hw[2],
            "Calm HW orange chair turned non-orange: {:?}",
            calm_chair_hw.map(|v| v * 255.0)
        );
        for ch in 0..3 {
            assert!(
                (calm_chair_hw[ch] - calm_chair_ref[ch]).abs() * 255.0 < 6.0,
                "Calm HW chair ch {ch} mismatch: hw={:.1} ref={:.1}",
                calm_chair_hw[ch] * 255.0,
                calm_chair_ref[ch] * 255.0
            );
        }

        for (idx, name, curve, cc0, mac, hw_ring_lim) in [
            (2usize, "Rich", &bf_rich_c, bf_rich_cc0, &bf_rich_mac, 12.0f64),
            (3usize, "Calm", &bf_calm_c, bf_calm_cc0, &bf_calm_mac, 5.0f64),
        ] {
            let prof = &p.color[idx];
            // neutral gray invariance across 0..1 in both sRGB & AdobeRGB (full HW + 3D LUT)
            for step in 0..=16 {
                let g = step as f64 / 16.0;
                let os = eval_bf_rel_srgb([g, g, g], &bf_ctx, curve, cc0, mac);
                let oa = eval_bf_rel_argb([g, g, g], &bf_ctx, curve, cc0, mac);
                assert!((os[0] - os[1]).abs() < 1e-12 && (os[1] - os[2]).abs() < 1e-12, "BF {name} sRGB gray cast at {g}: {os:?}");
                assert!((oa[0] - oa[1]).abs() < 1e-5 && (oa[1] - oa[2]).abs() < 1e-5, "BF {name} ARGB gray cast at {g}: {oa:?}");
                let l3s = eval_prof_3d(prof, [g, g, g], false);
                let l3a = eval_prof_3d(prof, [g, g, g], true);
                assert!(
                    (l3s[0] - l3s[1]).abs() <= 0.01 && (l3s[1] - l3s[2]).abs() <= 0.01,
                    "BF {name} sRGB HW+3D gray cast at {g}: {l3s:?}"
                );
                assert!(
                    (l3a[0] - l3a[1]).abs() <= 0.01 && (l3a[1] - l3a[2]).abs() <= 0.01,
                    "BF {name} ARGB HW+3D gray cast at {g}: {l3a:?}"
                );
                assert!(
                    (l3s[0] - os[0]).abs() * 255.0 < 5.0,
                    "BF {name} sRGB gray luma double-applied at {g}: got={:.1} ref={:.1}",
                    l3s[0] * 255.0,
                    os[0] * 255.0
                );
            }
            // CMCM row sums == 1024
            for row in 0..3 {
                let sum: i32 = (0..3).map(|col| prof.cmcm_q10[row * 3 + col] as i32).sum();
                assert_eq!(sum, 1024, "BF {name} CMCM row {row} sum = {sum}");
            }
            // 36-hue ring across all 12 DP2M sectors (sRGB HW path matches BF reference)
            let mut ring_err = 0.0;
            for step in 0..36 {
                let rad = (step as f64 * 10.0).to_radians();
                let (cb, cr) = (0.22 * rad.cos(), 0.22 * rad.sin());
                let rgb = [
                    (0.5 + 1.402 * cr).clamp(0.0, 1.0),
                    (0.5 - 0.344136 * cb - 0.714136 * cr).clamp(0.0, 1.0),
                    (0.5 + 1.772 * cb).clamp(0.0, 1.0),
                ];
                let r = eval_bf_rel_srgb(rgb, &bf_ctx, curve, cc0, mac);
                let h = eval_prof_hw(prof, rgb, false);
                ring_err += ((h[0] - r[0]).powi(2) + (h[1] - r[1]).powi(2) + (h[2] - r[2]).powi(2)).sqrt() * 255.0;
            }
            assert!(
                ring_err / 36.0 < hw_ring_lim,
                "BF {name} HW 36-hue ring mean RGB err = {:.2} >= {hw_ring_lim}",
                ring_err / 36.0
            );
            // full HW + residual 3D LUT CC24 accuracy on both sRGB & AdobeRGB
            let (mut de_s, mut de_a, mut max_s, mut max_a) = (0.0, 0.0, 0.0f64, 0.0f64);
            for c in CC24 {
                let rgb = [c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0];
                let ds = delta_e(eval_prof_3d(prof, rgb, false), eval_bf_rel_srgb(rgb, &bf_ctx, curve, cc0, mac));
                de_s += ds;
                max_s = max_s.max(ds);

                let da = delta_e(eval_prof_3d(prof, rgb, true), eval_bf_rel_argb(rgb, &bf_ctx, curve, cc0, mac));
                de_a += da;
                max_a = max_a.max(da);
            }
            assert!(de_s / 24.0 < 3.5, "BF {name} sRGB HW+3D mean dE = {:.2} (max {max_s:.2})", de_s / 24.0);
            assert!(de_a / 24.0 < 3.5, "BF {name} ARGB HW+3D mean dE = {:.2} (max {max_a:.2})", de_a / 24.0);
        }

        // residual 3D LUTs must stay predominantly unsaturated (well inside Q1 +-63 clamp)
        for (idx, name) in [(0, "PB"), (1, "WG"), (2, "Rich"), (3, "Calm")] {
            for (tag, lut) in [
                ("sRGB", p.color[idx].lut3d_srgb_q1.as_ref().unwrap()),
                ("ARGB", p.color[idx].lut3d_argb_q1.as_ref().unwrap()),
            ] {
                let clamped = lut.iter().filter(|&&b| (b as i8).unsigned_abs() >= 126).count();
                assert!(clamped < 60, "{name} {tag} residual 3D LUT over-clamped: {clamped} entries at +-63");
            }
        }

        // 709 look neutral gray + BT.709 OETF
        let l709 = &p.color[4];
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

        // monotonicity & MCAS row-sum / signed 12-bit invariants across all 13 modes
        for c in &p.color {
            assert!(c.lut_srgb_raw.windows(2).all(|w| w[0] <= w[1]));
            assert!(c.lut_argb_raw.windows(2).all(|w| w[0] <= w[1]));
            for (tag, mck) in [("sRGB", &c.mck_srgb_q10), ("AdobeRGB", &c.mck_argb_q10)] {
                if let Some(m) = mck {
                    for s in 0..12 {
                        for r in 0..3 {
                            let sum: i32 = (0..3).map(|col| m[s * 9 + r * 3 + col] as i32).sum();
                            assert_eq!(sum, 1024, "{tag} MCAS sector {s} row {r} sum = {sum}");
                            for col in 0..3 {
                                let v = m[s * 9 + r * 3 + col];
                                if col == r {
                                    assert!((-2047..=2047).contains(&v), "{tag} MCAS diag {v} out of range");
                                } else {
                                    assert!((-1024..=1024).contains(&v), "{tag} MCAS off-diag {v} out of range");
                                }
                            }
                        }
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
