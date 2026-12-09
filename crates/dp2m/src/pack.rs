//! zero-dep reader for `data/film_pack.bin` (D2MP v1) + dp2m lut calibration, lv 18-knot packing, mcas structs

use std::fs;
use std::path::Path;

pub struct ColorRecipe {
    pub cmcm_q10: [i16; 9],
    pub mck_srgb_q10: [i16; 108],
    pub mck_argb_q10: [i16; 108],
    pub lut_srgb_raw: [u8; 4096],
    pub lut_argb_raw: [u8; 4096],
    pub lut3d_srgb_q1: [u8; 4131],
    pub lut3d_argb_q1: [u8; 4131],
    pub meta: [u8; 4], // [grain_amp, grain_profile, halo_gain, halo_tint]
}

pub struct BwRecipe {
    pub cmcm_q10: [i16; 9],
    pub lut_srgb_raw: [u8; 4096],
    pub lut_argb_raw: [u8; 4096],
    pub toner_cb_cr: [u8; 512],
    pub meta: [u8; 4],
}

pub struct FilmPack {
    pub dp2q_cmcm_4: [[i16; 9]; 4],
    pub dp2q_to_mcas: [i16; 108],
    pub neg_default_paper: [u8; 16],
    pub rom_halo_lut: [u8; 256],
    pub rom_grain_envs: [u8; 768],
    pub color_recipes: Vec<ColorRecipe>,   // 132
    pub bw_recipes: Vec<BwRecipe>,         // 40
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err(format!("unexpected EOF in film_pack at offset {}", self.pos));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.read_bytes(4)?.try_into().unwrap()))
    }

    fn read_i16_array<const N: usize>(&mut self) -> Result<[i16; N], String> {
        let raw = self.read_bytes(N * 2)?;
        let mut out = [0i16; N];
        for i in 0..N {
            out[i] = i16::from_be_bytes([raw[i * 2], raw[i * 2 + 1]]);
        }
        Ok(out)
    }

    fn read_u8_array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let raw = self.read_bytes(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(raw);
        Ok(out)
    }
}

impl FilmPack {
    pub fn load(path: &Path) -> Result<Self, String> {
        let buf = fs::read(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        let mut c = Cursor { buf: &buf, pos: 0 };
        if c.read_bytes(4)? != b"D2MP" {
            return Err("bad D2MP magic in film_pack.bin".into());
        }
        let version = c.read_u32()?;
        let n_color = c.read_u32()? as usize;
        let n_bw = c.read_u32()? as usize;
        let n_neg = c.read_u32()? as usize;
        let n_rev = c.read_u32()? as usize;
        let n_bw_stocks = c.read_u32()? as usize;
        let _reserved = c.read_u32()?;
        if version != 1 || n_color != 132 || n_bw != 40 || n_neg != 16 || n_rev != 4 || n_bw_stocks != 5 {
            return Err(format!(
                "unsupported D2MP header: v={version} color={n_color} bw={n_bw}"
            ));
        }

        let dp2q_cmcm_4 = [
            c.read_i16_array::<9>()?,
            c.read_i16_array::<9>()?,
            c.read_i16_array::<9>()?,
            c.read_i16_array::<9>()?,
        ];
        let dp2q_to_mcas = c.read_i16_array::<108>()?;
        let neg_default_paper = c.read_u8_array::<16>()?;
        let rom_halo_lut = c.read_u8_array::<256>()?;
        let rom_grain_envs = c.read_u8_array::<768>()?;

        let mut color_recipes = Vec::with_capacity(n_color);
        for _ in 0..n_color {
            color_recipes.push(ColorRecipe {
                cmcm_q10: c.read_i16_array::<9>()?,
                mck_srgb_q10: c.read_i16_array::<108>()?,
                mck_argb_q10: c.read_i16_array::<108>()?,
                lut_srgb_raw: c.read_u8_array::<4096>()?,
                lut_argb_raw: c.read_u8_array::<4096>()?,
                lut3d_srgb_q1: c.read_u8_array::<4131>()?,
                lut3d_argb_q1: c.read_u8_array::<4131>()?,
                meta: c.read_u8_array::<4>()?,
            });
        }

        // skip legacy 20x4096 B LV curves + 20x18 B LV CMCMs (computed directly from color_recipes)
        c.read_bytes(20 * (4096 + 9 * 2))?;

        let mut bw_recipes = Vec::with_capacity(n_bw);
        for _ in 0..n_bw {
            bw_recipes.push(BwRecipe {
                cmcm_q10: c.read_i16_array::<9>()?,
                lut_srgb_raw: c.read_u8_array::<4096>()?,
                lut_argb_raw: c.read_u8_array::<4096>()?,
                toner_cb_cr: c.read_u8_array::<512>()?,
                meta: c.read_u8_array::<4>()?,
            });
        }

        if c.pos != buf.len() {
            return Err(format!("trailing {} bytes in film_pack.bin", buf.len() - c.pos));
        }

        Ok(Self {
            dp2q_cmcm_4,
            dp2q_to_mcas,
            neg_default_paper,
            rom_halo_lut,
            rom_grain_envs,
            color_recipes,
            bw_recipes,
        })
    }
}

// round half-to-even for parity w/ numpy rint
#[inline]
pub fn rint_even(x: f64) -> f64 {
    x.round_ties_even()
}

#[inline]
fn srgb_eotf(f: f64) -> f64 {
    if f <= 0.04045 {
        f / 12.92
    } else {
        ((f + 0.055) / 1.055).powf(2.4)
    }
}

// de-staircase an 8-bit stock srgb gamma lut into a C1 monotonic linear-input curve reaching 2.0 at the top
fn destaircase_stock_lut(stock_lut: &[u8]) -> Vec<f64> {
    let n = stock_lut.len();
    if n == 0 {
        return Vec::new();
    }
    let sat_idx = stock_lut.iter().position(|&v| v == 255);
    let end_idx = sat_idx.unwrap_or(n);

    // plateau midpoints (i_mid, srgb_eotf(v / 255)) for each distinct u8 run below sat_idx
    let mut kx = Vec::with_capacity(258);
    let mut ky = Vec::with_capacity(258);
    let mut i = 0usize;
    while i < end_idx {
        let v = stock_lut[i];
        let mut j = i + 1;
        while j < end_idx && stock_lut[j] == v {
            j += 1;
        }
        let mid = 0.5 * ((i + j - 1) as f64);
        let y_raw = srgb_eotf((v as f64) / 255.0);
        let y = ky.last().copied().map_or(y_raw, |prev: f64| y_raw.max(prev));
        if kx.is_empty() && mid > 0.0 {
            kx.push(0.0);
            ky.push(y);
        }
        kx.push(mid);
        ky.push(y);
        i = j;
    }
    if let Some(sat) = sat_idx
        && sat > 0
    {
        let edge_x = (sat as f64) - 0.5;
        let prev_v = stock_lut[sat - 1];
        let edge_y_raw = srgb_eotf(((prev_v as f64) + 0.5) / 255.0);
        let edge_y = ky.last().copied().map_or(edge_y_raw, |prev| edge_y_raw.max(prev));
        if kx.last().is_none_or(|&last_x| edge_x > last_x) {
            kx.push(edge_x);
            ky.push(edge_y);
        }
    }

    let mut x_lin = vec![0.0f64; n];
    let m = kx.len();
    let m0 = if m >= 2 {
        // fritsch-carlson monotone cubic hermite (pchip) preserves exact monotonicity
        let mut h = Vec::with_capacity(m - 1);
        let mut d = Vec::with_capacity(m - 1);
        for k in 0..(m - 1) {
            let hk = kx[k + 1] - kx[k];
            h.push(hk);
            d.push(((ky[k + 1] - ky[k]) / hk).max(0.0));
        }
        let mut slopes = vec![0.0f64; m];
        slopes[0] = d[0];
        slopes[m - 1] = d[m - 2];
        for k in 1..(m - 1) {
            if d[k - 1] > 0.0 && d[k] > 0.0 {
                let w1 = 2.0 * h[k] + h[k - 1];
                let w2 = h[k] + 2.0 * h[k - 1];
                slopes[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
            }
        }
        let mut p = 0usize;
        for (idx, slot) in x_lin.iter_mut().enumerate().take(end_idx) {
            let xi = idx as f64;
            while p + 1 < m && kx[p + 1] < xi {
                p += 1;
            }
            if p + 1 >= m || xi <= kx[p] {
                *slot = ky[p];
            } else {
                let t = (xi - kx[p]) / h[p];
                let t2 = t * t;
                let t3 = t2 * t;
                *slot = (2.0 * t3 - 3.0 * t2 + 1.0) * ky[p]
                    + (t3 - 2.0 * t2 + t) * h[p] * slopes[p]
                    + (-2.0 * t3 + 3.0 * t2) * ky[p + 1]
                    + (t3 - t2) * h[p] * slopes[p + 1];
            }
        }
        slopes[m - 1]
    } else if m == 1 {
        x_lin[..end_idx].fill(ky[0]);
        0.0
    } else {
        0.0
    };

    // smooth C1 monotonic shoulder ramp above sat_idx reaching x_lin[n - 1] = 2.0
    if let Some(sat) = sat_idx {
        if sat == 0 {
            let denom = (n.saturating_sub(1)).max(1) as f64;
            for (k, slot) in x_lin.iter_mut().enumerate() {
                *slot = 1.0 + (k as f64) / denom;
            }
        } else if sat + 1 < n {
            let x0 = *kx.last().unwrap();
            let y0 = *ky.last().unwrap();
            let span = ((n - 1) as f64) - x0;
            let dy = (2.0 - y0).max(0.0);
            let a = (m0 * span).clamp(0.0, 2.0 * dy);
            let b = dy - a;
            for (k, slot) in x_lin.iter_mut().enumerate().skip(sat) {
                let t = ((k as f64) - x0) / span;
                *slot = y0 + a * t + b * t * t;
            }
        } else {
            x_lin[sat] = 1.0;
        }
    }

    for k in 1..n {
        if x_lin[k] < x_lin[k - 1] {
            x_lin[k] = x_lin[k - 1];
        }
    }
    x_lin
}

pub fn calibrate_lut_dp2m(lut4096: &[u8; 4096], stock_std_lut: &[u8]) -> [u8; 4096] {
    let x_lin = destaircase_stock_lut(&stock_std_lut[..4096]);
    let mut out = [0u8; 4096];
    for i in 0..4096 {
        let v = interp_4096(x_lin[i], lut4096);
        out[i] = rint_even(v).clamp(0.0, 255.0) as u8;
    }
    out
}

pub fn build_argb_std_lut(stock_std_lut: &[u8]) -> [u8; 4096] {
    let mut out = [0u8; 4096];
    let inv_gamma = 256.0 / 563.0;
    for i in 0..4096 {
        let x = srgb_eotf((stock_std_lut[i] as f64) / 255.0);
        let y = x.clamp(0.0, 1.0).powf(inv_gamma) * 255.0;
        out[i] = rint_even(y).clamp(0.0, 255.0) as u8;
    }
    out
}

/// display black-point compensation for B&W silver: rescales the encoded paper floor `lut[0]` to code 0
/// in the srgb-encoded lightness domain, then re-encodes the same luminance in adobergb
pub fn bw_display_bpc_luts(lut_srgb_raw: &[u8; 4096]) -> ([u8; 4096], [u8; 4096]) {
    let inv_gamma = 256.0 / 563.0;
    let (mut p0, mut p1) = (f64::from(lut_srgb_raw[0]) / 255.0, f64::from(lut_srgb_raw[4095]) / 255.0);
    if p1 <= p0 {
        (p0, p1) = (0.0, 1.0);
    }
    let mut srgb = [0u8; 4096];
    let mut argb = [0u8; 4096];
    for i in 0..4096 {
        let p = ((f64::from(lut_srgb_raw[i]) / 255.0 - p0) / (p1 - p0)).clamp(0.0, 1.0);
        srgb[i] = rint_even(p * 255.0).clamp(0.0, 255.0) as u8;
        argb[i] = rint_even(srgb_eotf(p).clamp(0.0, 1.0).powf(inv_gamma) * 255.0).clamp(0.0, 255.0) as u8;
        if i > 0 {
            srgb[i] = srgb[i].max(srgb[i - 1]);
            argb[i] = argb[i].max(argb[i - 1]);
        }
    }
    (srgb, argb)
}

/// (srgb, adobergb) raw B&W tone luts: display bpc, or the pack's paper-floor luts untouched
pub fn resolve_bw_luts(r: &BwRecipe, display_bpc: bool) -> ([u8; 4096], [u8; 4096]) {
    if display_bpc {
        bw_display_bpc_luts(&r.lut_srgb_raw)
    } else {
        (r.lut_srgb_raw, r.lut_argb_raw)
    }
}
// normalize q10 cmcm so mean row sum == 1024 (preserves 10-bit lv snr); lut compensates at x_lin[i * gain]
pub fn norm_lv_cmcm(mat: &[i16; 9]) -> ([i16; 9], f64) {
    let r0 = (mat[0] as f64) + (mat[1] as f64) + (mat[2] as f64);
    let r1 = (mat[3] as f64) + (mat[4] as f64) + (mat[5] as f64);
    let r2 = (mat[6] as f64) + (mat[7] as f64) + (mat[8] as f64);
    let mut gain = ((r0 + r1 + r2) / 3.0) / 1024.0;
    if !(0.25..=4.0).contains(&gain) {
        gain = 1.0;
    }
    let mut out = [0i16; 9];
    for i in 0..9 {
        out[i] = rint_even((mat[i] as f64) / gain).clamp(-2047.0, 2047.0) as i16;
    }
    (out, gain)
}

const LV_KNOT_XS: [usize; 18] = [
    0, 16, 32, 48, 64, 80, 96, 112,
    128, 192, 256, 320,
    384, 512, 640, 768, 896, 1023,
];

// segment (x_start, shift) matching firmware/m6m/lv.c expand_knots
const LV_SEGS: [(usize, u32); 17] = [
    (0, 4), (16, 4), (32, 4), (48, 4), (64, 4), (80, 4), (96, 4), (112, 4),
    (128, 6), (192, 6), (256, 6), (320, 6),
    (384, 7), (512, 7), (640, 7), (768, 7), (896, 7),
];

// exact firmware/m6m/lv.c expand_knots error over one segment, pruning above max_bound
#[inline]
fn lv_seg_err(y0: u8, y1: u8, x0: usize, sh: u32, target: &[u8; 1024], max_bound: u8) -> Option<(u8, u32)> {
    let dy = (y1 as i32) - (y0 as i32);
    let mut acc = ((y0 as i32) << sh) + (1i32 << (sh - 1));
    let mut max_err = 0u8;
    let mut sum_sq = 0u32;
    let len = 1usize << sh;
    for s in 0..len {
        let v = (acc >> sh) as u8;
        acc += dy;
        let d = v.abs_diff(target[x0 + s]);
        if d > max_bound {
            return None;
        }
        if d > max_err {
            max_err = d;
        }
        sum_sq += (d as u32) * (d as u32);
    }
    Some((max_err, sum_sq))
}

fn sample_x_lin_scaled(x_lin: &[f64], i: usize, gain: f64) -> f64 {
    let max_i = x_lin.len().saturating_sub(1);
    let pos = ((i as f64) * gain).clamp(0.0, max_i as f64);
    let i0 = (pos.floor() as usize).min(max_i.saturating_sub(1));
    let frac = pos - (i0 as f64);
    x_lin[i0] * (1.0 - frac) + x_lin[i0 + 1] * frac
}

pub fn pack_lv_18_knots(lut4096: &[u8; 4096], stock_lv_lut1024: &[u8], gain: f64) -> [u8; 18] {
    const DP_RAD: u8 = 12;
    const CD_RAD: u8 = 16;
    const SPAN: usize = (DP_RAD as usize) * 2 + 1;
    let x_lin = destaircase_stock_lut(&stock_lv_lut1024[..1024]);
    let mut target = [0u8; 1024];
    for (i, slot) in target.iter_mut().enumerate() {
        let v = interp_4096(sample_x_lin_scaled(&x_lin, i, gain), lut4096);
        *slot = rint_even(v).clamp(0.0, 255.0) as u8;
    }

    let mut init = [0u8; 18];
    for (k, &x_idx) in LV_KNOT_XS.iter().enumerate() {
        init[k] = target[x_idx];
    }
    for k in 1..18 {
        init[k] = init[k].max(init[k - 1]);
    }

    // exact bounded monotonic dp over interior knots minimizing (max_abs_err, sum_sq_err)
    // endpoints knots[0] and knots[17] remain anchored to target[0] and target[1023]

    let mut lo = [0u8; 18];
    let mut hi = [0u8; 18];
    lo[0] = init[0];
    hi[0] = init[0];
    lo[17] = init[17];
    hi[17] = init[17];
    for j in 1..17 {
        lo[j] = init[j].saturating_sub(DP_RAD).max(init[0]);
        hi[j] = init[j].saturating_add(DP_RAD).min(init[17]);
    }

    let mut prev_score = [(u8::MAX, u32::MAX); SPAN];
    prev_score[0] = (0, 0);
    let mut back = [[0u8; SPAN]; 18];

    for seg in 0..17 {
        let (x0, sh) = LV_SEGS[seg];
        let mut cur_score = [(u8::MAX, u32::MAX); SPAN];
        let prev_cnt = (hi[seg] - lo[seg]) as usize + 1;
        let cur_cnt = (hi[seg + 1] - lo[seg + 1]) as usize + 1;
        for c_idx in 0..cur_cnt {
            let v1 = lo[seg + 1] + (c_idx as u8);
            let mut best = (u8::MAX, u32::MAX);
            let mut best_p = 0u8;
            for (p_idx, &(pm, ps)) in prev_score.iter().enumerate().take(prev_cnt) {
                let v0 = lo[seg] + (p_idx as u8);
                if v0 > v1 {
                    break;
                }
                if pm > best.0 {
                    continue;
                }
                if let Some((sm, ss)) = lv_seg_err(v0, v1, x0, sh, &target, best.0) {
                    let cand = (pm.max(sm), ps.saturating_add(ss));
                    if cand < best {
                        best = cand;
                        best_p = p_idx as u8;
                    }
                }
            }
            cur_score[c_idx] = best;
            back[seg + 1][c_idx] = best_p;
        }
        prev_score = cur_score;
    }

    let mut knots = init;
    if prev_score[0].0 < u8::MAX {
        let mut idx = 0usize;
        knots[17] = lo[17];
        for j in (1..=17).rev() {
            let p_idx = back[j][idx] as usize;
            knots[j - 1] = lo[j - 1] + (p_idx as u8);
            idx = p_idx;
        }
    }

    // bounded monotonic coordinate-descent polish over +-CD_RAD
    for _ in 0..6 {
        let mut changed = false;
        for j in 1..17 {
            let l = knots[j - 1].max(init[j].saturating_sub(CD_RAD));
            let r = knots[j + 1].min(init[j].saturating_add(CD_RAD));
            let (x_l, sh_l) = LV_SEGS[j - 1];
            let (x_r, sh_r) = LV_SEGS[j];
            let mut best_v = knots[j];
            let mut best_score = (u8::MAX, u32::MAX, u8::MAX);
            for v in l..=r {
                if let (Some((ml, sl)), Some((mr, sr))) = (
                    lv_seg_err(knots[j - 1], v, x_l, sh_l, &target, best_score.0),
                    lv_seg_err(v, knots[j + 1], x_r, sh_r, &target, best_score.0),
                ) {
                    let cand = (ml.max(mr), sl + sr, v.abs_diff(init[j]));
                    if cand < best_score {
                        best_score = cand;
                        best_v = v;
                    }
                }
            }
            if best_v != knots[j] {
                knots[j] = best_v;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    knots
}

fn interp_4096(x: f64, lut: &[u8; 4096]) -> f64 {
    let pos = x * 2048.0;
    if pos <= 0.0 {
        return lut[0] as f64;
    }
    if pos >= 4095.0 {
        return lut[4095] as f64;
    }
    let i0 = pos.floor() as usize;
    let frac = pos - (i0 as f64);
    (lut[i0] as f64) * (1.0 - frac) + (lut[i0 + 1] as f64) * frac
}

pub fn pack_lv_mcas_q7(mck_q10: &[i16; 108]) -> [i8; 72] {
    let mut out = [0i8; 72];
    let mut dst = 0;
    for s in 0..12 {
        let base = s * 9;
        for r in 0..3 {
            for c in 0..3 {
                if c == r {
                    continue;
                }
                let q = rint_even((mck_q10[base + r * 3 + c] as f64) / 8.0).clamp(-128.0, 127.0) as i8;
                out[dst] = q;
                dst += 1;
            }
        }
    }
    out
}

// mean signed (cb, cr) offset over midtones Y=32..=224 for B2Y flat mono toning
pub fn bw_paper_tint(toner_cb_cr: &[u8; 512]) -> [i8; 2] {
    let (mut cb, mut cr) = (0i32, 0i32);
    for y in 32..=224 {
        cb += toner_cb_cr[y * 2] as i8 as i32;
        cr += toner_cb_cr[y * 2 + 1] as i8 as i32;
    }
    let n = (224 - 32 + 1) as f64;
    [
        rint_even((cb as f64) / n).clamp(-128.0, 127.0) as i8,
        rint_even((cr as f64) / n).clamp(-128.0, 127.0) as i8,
    ]
}

pub fn build_mcas_struct(mck_q10: &[i16; 108], stock_mcb: &[u8], stock_mcid: &[u8]) -> [u8; 0x1AE] {
    let mut buf = [0u8; 0x1AE];
    buf[0x000..0x014].copy_from_slice(&stock_mcid[0..20]);
    buf[0x026..0x046].copy_from_slice(&stock_mcb[0..32]);
    for s in 0..12 {
        let off = 0x046 + s * 0x1E;
        for k in 0..9 {
            let v = mck_q10[s * 9 + k].to_be_bytes();
            buf[off + k * 2] = v[0];
            buf[off + k * 2 + 1] = v[1];
        }
    }
    buf
}

// continuous flat paperless negative tone curve in srgb [0..1] on x_lin in [0..2.0]
fn flat_neg_srgb_f64(i: usize) -> f64 {
    let x = (i as f64) / 2048.0;
    // soft michaelis-menten shoulder compression: comp(0.18)=0.18 (midgrey parity), comp(2.0)=0.94 (+1 ev rolloff)
    let comp = (1.614 * x) / (x + 1.434);
    let y_srgb = if comp <= 0.0031308 {
        12.92 * comp
    } else {
        1.055 * comp.powf(1.0 / 2.4) - 0.055
    };
    (6.0 + 244.0 * y_srgb.clamp(0.0, 1.0)) / 255.0
}

/// flat paperless negative tone curve on x_lin in [0..2.0] (4096 entries, x_lin = i / 2048.0):
/// soft H&D toe + wide latitude + gentle highlight shoulder (y(0)~6, y(0.18)~116, y(1.0)~226, y(2.0)~250)
pub fn build_flat_neg_lut_srgb() -> [u8; 4096] {
    let mut out = [0u8; 4096];
    let mut prev = 0u8;
    for (i, slot) in out.iter_mut().enumerate() {
        let v = rint_even(flat_neg_srgb_f64(i) * 255.0).clamp(0.0, 255.0) as u8;
        prev = prev.max(v);
        *slot = prev;
    }
    out
}

/// adobergb counterpart of the flat paperless negative tone curve (direct float conversion avoids double quantization)
pub fn build_flat_neg_lut_argb() -> [u8; 4096] {
    let inv_gamma = 256.0 / 563.0;
    let mut out = [0u8; 4096];
    let mut prev = 0u8;
    for (i, slot) in out.iter_mut().enumerate() {
        let x = srgb_eotf(flat_neg_srgb_f64(i).clamp(0.0, 1.0));
        let v = rint_even(x.clamp(0.0, 1.0).powf(inv_gamma) * 255.0).clamp(0.0, 255.0) as u8;
        prev = prev.max(v);
        *slot = prev;
    }
    out
}

/// paperless negative CMCM: element-wise median of gain-normalized paper CMCMs, re-normalized to row-sum 1024
pub fn build_flat_neg_cmcm(recipes: &[ColorRecipe]) -> [i16; 9] {
    let normed: Vec<[i16; 9]> = recipes.iter().map(|r| norm_lv_cmcm(&r.cmcm_q10).0).collect();
    let mut med = [0i16; 9];
    for j in 0..9 {
        let mut col: Vec<i16> = normed.iter().map(|m| m[j]).collect();
        col.sort_unstable();
        let n = col.len();
        med[j] = if n % 2 == 1 {
            col[n / 2]
        } else {
            i32::midpoint(col[n / 2 - 1] as i32, col[n / 2] as i32) as i16
        };
    }
    norm_lv_cmcm(&med).0
}

/// exact BT.601 YCbCr Q8 3x3 affine transform + offset for C-41/ECN-2 orange-masked negative inversion:
/// RGB_neg[c] = base[c] - ((base[c] - dmax[c]) / 255) * RGB[c]
pub fn build_neg_affine_q8(base: [u8; 3], dmax: [u8; 3]) -> ([i16; 9], [u8; 3]) {
    const M_RGB2YCC: [[f64; 3]; 3] = [
        [0.299, 0.587, 0.114],
        [-0.168736, -0.331264, 0.5],
        [0.5, -0.418688, -0.081312],
    ];
    const M_YCC2RGB: [[f64; 3]; 3] = [
        [1.0, 0.0, 1.402],
        [1.0, -0.344136, -0.714136],
        [1.0, 1.772, 0.0],
    ];
    let slope = [
        -((base[0] as f64) - (dmax[0] as f64)) / 255.0,
        -((base[1] as f64) - (dmax[1] as f64)) / 255.0,
        -((base[2] as f64) - (dmax[2] as f64)) / 255.0,
    ];
    let mut a_q8 = [0i16; 9];
    for i in 0..3 {
        for j in 0..3 {
            let mut sum = 0.0;
            for k in 0..3 {
                sum += M_RGB2YCC[i][k] * slope[k] * M_YCC2RGB[k][j];
            }
            a_q8[i * 3 + j] = rint_even(sum * 256.0).clamp(-32768.0, 32767.0) as i16;
        }
    }
    let mut b = [0u8; 3];
    for i in 0..3 {
        let mut sum = if i == 0 { 0.0 } else { 128.0 };
        for k in 0..3 {
            sum += M_RGB2YCC[i][k] * (base[k] as f64);
        }
        b[i] = rint_even(sum).clamp(0.0, 255.0) as u8;
    }
    (a_q8, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dp2m_emu::image::{Package, IPL_LEN, S3_LEN};

    fn expand_lv_knots(knots: &[u8; 18]) -> [u8; 1024] {
        let mut out = [0u8; 1024];
        for (seg, &(x0, sh)) in LV_SEGS.iter().enumerate() {
            let y0 = knots[seg] as i32;
            let dy = (knots[seg + 1] as i32) - y0;
            let mut acc = (y0 << sh) + (1i32 << (sh - 1));
            for s in 0..(1usize << sh) {
                out[x0 + s] = (acc >> sh) as u8;
                acc += dy;
            }
        }
        out
    }

    fn srgb_oetf(x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    }

    fn argb_eotf(a: f64) -> f64 {
        a.clamp(0.0, 1.0).powf(563.0 / 256.0)
    }

    #[test]
    fn bw_display_bpc_maps_paper_floor_to_black_with_luminance_parity() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let pack = FilmPack::load(&root.join("data/film_pack.bin")).expect("load film_pack");
        assert_eq!(pack.bw_recipes.len(), 40);
        let parity = |s: &[u8; 4096], a: &[u8; 4096]| {
            (0..4096).map(|i| (srgb_eotf(f64::from(s[i]) / 255.0) - argb_eotf(f64::from(a[i]) / 255.0)).abs()).fold(0.0, f64::max)
        };
        let half_lsb = |y: f64, code: u8, eotf: &dyn Fn(f64) -> f64| {
            let lo = eotf((f64::from(code) - 0.5).max(0.0) / 255.0);
            let hi = eotf((f64::from(code) + 0.5).min(255.0) / 255.0);
            (lo - 1e-9..=hi + 1e-9).contains(&y)
        };
        for (k, r) in pack.bw_recipes.iter().enumerate() {
            let (s, a) = resolve_bw_luts(r, true);
            assert_eq!((s, a), bw_display_bpc_luts(&r.lut_srgb_raw));
            assert!(r.lut_srgb_raw[0] > 0, "bw_{k} pack floor already at 0");
            assert_eq!((s[0], a[0]), (0, 0), "bw_{k} display black");
            assert_eq!((s[4095], a[4095]), (255, 255), "bw_{k} display white");
            assert!(s.windows(2).all(|w| w[0] <= w[1]), "bw_{k} srgb non-monotonic");
            assert!(a.windows(2).all(|w| w[0] <= w[1]), "bw_{k} argb non-monotonic");
            // both encodings round the same continuous luminance, so parity is bounded by 8-bit quantization
            let (p0, p1) = (f64::from(r.lut_srgb_raw[0]) / 255.0, f64::from(r.lut_srgb_raw[4095]) / 255.0);
            for i in 0..4096 {
                let y = srgb_eotf(((f64::from(r.lut_srgb_raw[i]) / 255.0 - p0) / (p1 - p0)).clamp(0.0, 1.0));
                assert!(half_lsb(y, s[i], &srgb_eotf), "bw_{k}[{i}] srgb {} off nearest code", s[i]);
                assert!(half_lsb(y, a[i], &argb_eotf), "bw_{k}[{i}] argb {} off nearest code", a[i]);
            }
            let d = parity(&s, &a);
            assert!(d <= 0.009 && d <= parity(&r.lut_srgb_raw, &r.lut_argb_raw) + 1e-3, "bw_{k} srgb/argb luminance parity {d}");
        }

        // tri-x 400 neutral fiber: shadows open from the 29 paper floor, upper mids barely move
        let trix = &pack.bw_recipes[0];
        let (s, a) = resolve_bw_luts(trix, true);
        assert_eq!((trix.lut_srgb_raw[0], trix.lut_srgb_raw[20], trix.lut_srgb_raw[368]), (29, 62, 180));
        assert_eq!((s[0], s[20], s[368]), (0, 37, 170));
        assert_eq!(a[0], 0);

        // :print keeps the pack luts bit-for-bit
        for r in &pack.bw_recipes {
            assert_eq!(resolve_bw_luts(r, false), (r.lut_srgb_raw, r.lut_argb_raw));
        }
        assert_eq!(resolve_bw_luts(&pack.bw_recipes[0], false).0[0], 29);
        assert_eq!(resolve_bw_luts(&pack.bw_recipes[8], false).0[0], 47);

        // degenerate flat lut passes through instead of dividing by zero
        let (fs, fa) = bw_display_bpc_luts(&[90u8; 4096]);
        assert!(fs.iter().all(|&v| v == 90) && fa.windows(2).all(|w| w[0] == w[1]));
    }
    #[test]
    fn calibrate_lut_destaircases_and_recovers_highlight_headroom() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = fs::read(root.join("data/DP2MV105.bin")).expect("read DP2MV105.bin");
        let pkg = Package::from_bytes(fw).expect("parse DP2MV105.bin");
        let s2 = pkg.segment("m5");
        let stock_std = &s2[0x0051_0D14..0x0051_0D14 + 4096];
        let pack = FilmPack::load(&root.join("data/film_pack.bin")).expect("load film_pack");

        // de-staircased x_lin is strictly non-decreasing and reaches full 2.0 domain
        let x_lin = destaircase_stock_lut(stock_std);
        assert!(x_lin.windows(2).all(|w| w[0] <= w[1]));
        assert!((x_lin[4095] - 2.0).abs() < 1e-12, "x_lin[4095]={}", x_lin[4095]);

        // identity srgb curve matches stock_std within <= 1 lsb on [0..2700] and stays monotone
        let mut ident_srgb = [0u8; 4096];
        for (i, slot) in ident_srgb.iter_mut().enumerate() {
            *slot = rint_even(srgb_oetf((i as f64) / 2048.0) * 255.0).clamp(0.0, 255.0) as u8;
        }
        let cal_id = calibrate_lut_dp2m(&ident_srgb, stock_std);
        assert!(cal_id.windows(2).all(|w| w[0] <= w[1]));
        let max_id_diff = (0..2700).map(|i| cal_id[i].abs_diff(stock_std[i])).max().unwrap();
        assert!(max_id_diff <= 1, "identity diff {max_id_diff} > 1 lsb");
        assert_eq!(cal_id[2700], 255);

        // zero >= 2 lsb artificial staircase cliffs for i >= 256 across all color + bw + flat luts
        let mut all_luts: Vec<(&str, &[u8; 4096])> = Vec::new();
        for r in &pack.color_recipes {
            all_luts.push(("color_s", &r.lut_srgb_raw));
            all_luts.push(("color_a", &r.lut_argb_raw));
        }
        for r in &pack.bw_recipes {
            all_luts.push(("bw_s", &r.lut_srgb_raw));
            all_luts.push(("bw_a", &r.lut_argb_raw));
        }
        let flat_s = build_flat_neg_lut_srgb();
        let flat_a = build_flat_neg_lut_argb();
        all_luts.push(("flat_s", &flat_s));
        all_luts.push(("flat_a", &flat_a));

        for (tag, raw) in all_luts {
            let cal = calibrate_lut_dp2m(raw, stock_std);
            assert!(cal.windows(2).all(|w| w[0] <= w[1]), "{tag} non-monotonic");
            let max_step = cal[256..].windows(2).map(|w| w[1] - w[0]).max().unwrap();
            assert!(max_step <= 1, "{tag} has artificial cliff {max_step} lsb for i >= 256");
        }

        // highlight headroom recovered on ektachrome 100 (color 2), kodachrome 64 (3), gold 200 (46),
        // vision3 50d (81), vision3 500t (104), pro 400h (111), and flat scan
        for idx in [2usize, 3, 46, 81, 104, 111] {
            let cal = calibrate_lut_dp2m(&pack.color_recipes[idx].lut_srgb_raw, stock_std);
            assert_eq!(cal[4095], 255, "color_{idx} failed to reach full white headroom");
        }
        let cal_flat = calibrate_lut_dp2m(&flat_s, stock_std);
        assert!(cal_flat[4095] >= 243, "flat scan ceiling too low: {}", cal_flat[4095]);
    }

    #[test]
    fn pack_lv_18_knots_minimax_caps_shadow_toe_error() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fw = fs::read(root.join("data/DP2MV105.bin")).expect("read DP2MV105.bin");
        let pkg = Package::from_bytes(fw).expect("parse DP2MV105.bin");
        let c78 = pkg.segment("m6m");
        let s3 = &c78[IPL_LEN..IPL_LEN + S3_LEN];
        let stock_lv = &s3[0x0026_8A14..0x0026_8A14 + 1024];
        let pack = FilmPack::load(&root.join("data/film_pack.bin")).expect("load film_pack");

        let x_lin = destaircase_stock_lut(stock_lv);
        let mut worst_err = 0u8;
        let mut worst_sample = 0u8;
        let mut sq_minimax = 0u64;
        let mut sq_sample = 0u64;
        let mut total = 0usize;

        let mut eval_one = |lut: &[u8; 4096], cmcm: &[i16; 9]| {
            let (_, gain) = norm_lv_cmcm(cmcm);
            let mut target = [0u8; 1024];
            for (i, slot) in target.iter_mut().enumerate() {
                *slot = rint_even(interp_4096(sample_x_lin_scaled(&x_lin, i, gain), lut)).clamp(0.0, 255.0) as u8;
            }
            let knots = pack_lv_18_knots(lut, stock_lv, gain);
            assert!(knots.windows(2).all(|w| w[0] <= w[1]), "lv knots non-monotonic");
            assert_eq!(knots[0], target[0], "lv knot[0] must preserve black floor");
            assert_eq!(knots[17], target[1023], "lv knot[17] must preserve highlight ceiling");

            let sample_knots: [u8; 18] = LV_KNOT_XS.map(|x| target[x]);
            let exp_mm = expand_lv_knots(&knots);
            let exp_sp = expand_lv_knots(&sample_knots);
            for i in 0..1024 {
                let d_mm = exp_mm[i].abs_diff(target[i]);
                let d_sp = exp_sp[i].abs_diff(target[i]);
                worst_err = worst_err.max(d_mm);
                worst_sample = worst_sample.max(d_sp);
                sq_minimax += u64::from(d_mm) * u64::from(d_mm);
                sq_sample += u64::from(d_sp) * u64::from(d_sp);
                total += 1;
            }
        };

        for r in &pack.color_recipes {
            eval_one(&r.lut_srgb_raw, &r.cmcm_q10);
        }
        for r in &pack.bw_recipes {
            eval_one(&r.lut_srgb_raw, &r.cmcm_q10);
        }
        assert!(worst_sample >= 10, "expected baseline >= 10 lsb, got {worst_sample}");
        assert!(worst_err <= 7, "minimax worst error {worst_err} > 7 lsb");
        assert!(sq_minimax < sq_sample, "minimax rms did not beat direct sampling");
        assert_eq!(total, 172 * 1024);

        // Warm Gold (gain=1.1097) LV highlight knot 12 (x=384) must not clip early to 255,
        // and all 5 fp/BF/709 modes must track M5's calibrated 1D LUT within stock LV-vs-M5 shoulder delta
        let s2 = pkg.segment("m5");
        let stock_std = &s2[0x0051_0D14..0x0051_0D14 + 4096];
        let fp = crate::fp::fp_profiles();
        for (idx, name) in [(0, "Powder Blue"), (1, "Warm Gold"), (2, "Rich"), (3, "Calm"), (4, "709 Look")] {
            let c = &fp.color[idx];
            let (_, gain) = norm_lv_cmcm(&c.cmcm_q10);
            let knots = pack_lv_18_knots(&c.lut_srgb_raw, stock_lv, gain);
            let lv_exp = expand_lv_knots(&knots);
            let m5_cal = calibrate_lut_dp2m(&c.lut_srgb_raw, stock_std);
            if idx == 1 {
                assert!(knots[12] < 250, "Warm Gold LV knot 12 clipped early: {}", knots[12]);
            }
            for &x in &[32usize, 64, 128, 192, 256, 320, 384] {
                let m5_i = (((x * 4) as f64) * gain).round().clamp(0.0, 4095.0) as usize;
                let stock_diff = (stock_lv[x] as i32) - (stock_std[x * 4] as i32);
                let mode_diff = (lv_exp[x] as i32) - (m5_cal[m5_i] as i32);
                assert!(
                    (mode_diff - stock_diff).abs() <= 4,
                    "{name} LV vs M5 mismatch at x={x}: lv={} m5={} (diff={mode_diff}, stock_diff={stock_diff})",
                    lv_exp[x],
                    m5_cal[m5_i]
                );
            }
        }
    }
}
