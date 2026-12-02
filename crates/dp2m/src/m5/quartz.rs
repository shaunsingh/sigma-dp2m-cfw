//! build-time tables for GR HDF highlight scatter and Quartz Date Back optical imprinter

/// 256-entry GR HDF optical energy curve: 0 for v <= 176, else round(255 * ((v - 176) / 79)^1.55)
pub(crate) fn build_hdf_opt_lut() -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (v, slot) in lut.iter_mut().enumerate() {
        if v > 176 {
            let t = (v - 176) as f64 / 79.0;
            *slot = (255.0 * t.powf(1.55)).round().clamp(0.0, 255.0) as u8;
        }
    }
    lut
}

/// GR HDF level gains: [Off, 1/8 Subtle, 1/4 GR HDF, 1/2 Strong]
pub(crate) const HDF_LEVELS: [u8; 4] = [0, 128, 205, 255];

pub(crate) const QUARTZ_GLYPH_W: usize = 32;
pub(crate) const QUARTZ_GLYPH_H: usize = 48;
pub(crate) const QUARTZ_GLYPH_COUNT: usize = 11; // '0'..'9' + '\''
pub(crate) const QUARTZ_ATLAS_LEN: usize = QUARTZ_GLYPH_COUNT * QUARTZ_GLYPH_W * QUARTZ_GLYPH_H;

/// 256 x 4 B optical YCbCr phosphor ramp: [target_Y, target_Cb, target_Cr, alpha]
/// models 1990s Sigma SA-9 / Contax T2 amber-orange LED exposure onto color film emulsion
pub(crate) fn build_quartz_lut() -> [u8; 1024] {
    let mut out = [0u8; 1024];
    for i in 1..256usize {
        let t = i as f64 / 255.0;
        // piecewise optical emission ramp in sRGB: deep crimson halo -> quartz orange -> hot amber-gold core
        let (r, g, b, alpha) = if t < 0.35 {
            let u = t / 0.35;
            (
                185.0 + 60.0 * u,
                16.0 + 44.0 * u,
                4.0 + 6.0 * u,
                (0.70 * u.powf(0.85)) * 255.0,
            )
        } else if t < 0.78 {
            let u = (t - 0.35) / 0.43;
            (
                245.0 + 10.0 * u,
                60.0 + 92.0 * u,
                10.0 + 18.0 * u,
                (0.70 + 0.24 * u) * 255.0,
            )
        } else {
            let u = (t - 0.78) / 0.22;
            (
                255.0,
                152.0 + 78.0 * u,
                28.0 + 74.0 * u,
                (0.94 + 0.05 * u) * 255.0,
            )
        };
        let y = (0.299 * r + 0.587 * g + 0.114 * b).round().clamp(0.0, 255.0) as u8;
        let cb = (128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b).round().clamp(0.0, 255.0) as u8;
        let cr = (128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b).round().clamp(0.0, 255.0) as u8;
        let a = alpha.round().clamp(1.0, 255.0) as u8;
        out[i * 4] = y;
        out[i * 4 + 1] = cb;
        out[i * 4 + 2] = cr;
        out[i * 4 + 3] = a;
    }
    out[1] = 128;
    out[2] = 128;
    out
}

fn gaussian_blur_2d(src: &[f64], w: usize, h: usize, sigma: f64) -> Vec<f64> {
    let rad = (sigma * 3.0).ceil() as isize;
    let mut k = Vec::with_capacity((2 * rad + 1) as usize);
    let mut ksum = 0.0;
    for d in -rad..=rad {
        let v = (-(d * d) as f64 / (2.0 * sigma * sigma)).exp();
        k.push(v);
        ksum += v;
    }
    for v in &mut k {
        *v /= ksum;
    }
    let mut tmp = vec![0.0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in k.iter().enumerate() {
                let sx = x as isize + ki as isize - rad;
                if sx >= 0 && (sx as usize) < w {
                    acc += src[y * w + sx as usize] * kv;
                }
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut dst = vec![0.0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in k.iter().enumerate() {
                let sy = y as isize + ki as isize - rad;
                if sy >= 0 && (sy as usize) < h {
                    acc += tmp[sy as usize * w + x] * kv;
                }
            }
            dst[y * w + x] = acc;
        }
    }
    dst
}

/// point-in-chamfered-bar test for authentic 7-segment quartz geometry
fn in_hseg(x: f64, y: f64, x0: f64, x1: f64, yc: f64, half_t: f64) -> bool {
    let dy = (y - yc).abs();
    if dy > half_t {
        return false;
    }
    x >= x0 + dy * 0.85 && x <= x1 - dy * 0.85
}

fn in_vseg(x: f64, y: f64, xc: f64, y0: f64, y1: f64, half_t: f64) -> bool {
    let dx = (x - xc).abs();
    if dx > half_t {
        return false;
    }
    y >= y0 + dx * 0.85 && y <= y1 - dx * 0.85
}

/// 11 x 32 x 48 (16,896 B) pre-bloomed 6.5-deg italic chamfered 7-segment glyph atlas ('0'..'9', '\'')
pub(crate) fn build_quartz_atlas() -> Vec<u8> {
    // 7-segment masks: bit0=a(top), b1=b(tr), b2=c(br), b3=d(bot), b4=e(bl), b5=f(tl), b6=g(mid)
    const SEG_MASKS: [u8; 10] = [
        0b011_1111, // 0
        0b000_0110, // 1
        0b101_1011, // 2
        0b100_1111, // 3
        0b110_0110, // 4
        0b110_1101, // 5
        0b111_1101, // 6
        0b000_0111, // 7
        0b111_1111, // 8
        0b110_1111, // 9
    ];
    let (w, h) = (QUARTZ_GLYPH_W, QUARTZ_GLYPH_H);
    let slant = (6.5f64.to_radians()).tan();
    let (cx, cy) = (w as f64 * 0.5, h as f64 * 0.5);
    let (x_l, x_r) = (8.2, 23.8);
    let (y_t, y_m, y_b) = (9.0, 24.0, 39.0);
    let (half_t, gap) = (1.85, 1.35);

    let mut atlas = vec![0u8; QUARTZ_ATLAS_LEN];
    for g in 0..QUARTZ_GLYPH_COUNT {
        let mut raw = vec![0.0f64; w * h];
        for py in 0..h {
            for px in 0..w {
                // 2x2 supersampling per atlas texel for crisp slanted chamfers
                let mut hit = 0.0;
                for sy in 0..2 {
                    for sx in 0..2 {
                        let fx = px as f64 + 0.25 + 0.5 * sx as f64;
                        let fy = py as f64 + 0.25 + 0.5 * sy as f64;
                        // un-slant back to upright segment frame (top leans right)
                        let ux = fx + (fy - cy) * slant;
                        let uy = fy;
                        let on = if let Some(&m) = SEG_MASKS.get(g) {
                            ((m & 0x01 != 0) && in_hseg(ux, uy, x_l + gap, x_r - gap, y_t, half_t))
                                || ((m & 0x02 != 0) && in_vseg(ux, uy, x_r, y_t + gap, y_m - gap, half_t))
                                || ((m & 0x04 != 0) && in_vseg(ux, uy, x_r, y_m + gap, y_b - gap, half_t))
                                || ((m & 0x08 != 0) && in_hseg(ux, uy, x_l + gap, x_r - gap, y_b, half_t))
                                || ((m & 0x10 != 0) && in_vseg(ux, uy, x_l, y_m + gap, y_b - gap, half_t))
                                || ((m & 0x20 != 0) && in_vseg(ux, uy, x_l, y_t + gap, y_m - gap, half_t))
                                || ((m & 0x40 != 0) && in_hseg(ux, uy, x_l + gap, x_r - gap, y_m, half_t))
                        } else {
                            // apostrophe '\'' centered near top of cell
                            in_vseg(ux, uy, cx, y_t - 0.8, y_t + 8.5, half_t * 1.05)
                        };
                        if on {
                            hit += 0.25;
                        }
                    }
                }
                raw[py * w + px] = hit;
            }
        }
        let core = gaussian_blur_2d(&raw, w, h, 0.80);
        let bloom = gaussian_blur_2d(&raw, w, h, 3.20);
        let base = g * w * h;
        for i in 0..(w * h) {
            let v = (core[i] * 0.92 + bloom[i] * 0.52).clamp(0.0, 1.0);
            // zero-floor tiny tail (< 2/255) so FR80 fast-skip bypasses empty bbox pixels
            let q = (v * 255.0).round() as u8;
            atlas[base + i] = if q >= 3 { q } else { 0 };
        }
    }
    atlas
}
