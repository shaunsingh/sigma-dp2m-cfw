// LV HUD for grid modes 7..20: level, aspect masks, focus peaking, zebras, RGB histogram, false color (IRE), diagonal, luma waveform, & center mark
#include "dp2m.h"
#include "catalog.h"

#define FB_W 640u
#define LV_H 424u
#define GRID_LEVEL       7u
#define GRID_PEAK        11u
#define GRID_PEAK_LVL    12u
#define GRID_ZEBRA       13u
#define GRID_HIST        14u
#define GRID_FALSE_COLOR 17u
#define GRID_DIAGONAL    19u
#define GRID_WAVEFORM    20u
#define GRID_LAST        20u

#define RGBA4(r, g, b, a) ((uint16_t)(((r) << 12) | ((g) << 8) | ((b) << 4) | (a)))
#define MCAS_TEXT
#define LV_TEXT
#define CODE_TEXT
#define APPLET_TEXT
#define HUD_CTRL    __attribute__((noinline, minsize))

/* hud_arm.S */
void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px);
uint32_t *hist_fill_col_arm(uint32_t *col, uint32_t n, uint32_t px);
void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr);
void peaking_pair_slow(const uint8_t *r0, uint32_t *o0a, uint32_t on, uint32_t thresh);
uint32_t peaking_scan_row_arm(const uint32_t *r0, uint32_t *f0a, const uint32_t *state);
uint32_t peaking_blit_mask_arm(const uint8_t *mask, uint32_t *argb_fb, uint32_t on_pair);
uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh, uint32_t col);
uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase, uint32_t col);
uint32_t draw_zebras_band_arm(const uint8_t *Y, uint32_t phase, uint32_t col);
uint32_t draw_false_color_arm(const uint8_t *Y);
uint32_t hud_wave_draw_arm(uint8_t *wave_buf, const uint8_t *Yp);

static int is_frame_grid(uint32_t m) {
    return (m >= GRID_PEAK && m <= GRID_HIST) || m == GRID_FALSE_COLOR || m == GRID_WAVEFORM;
}

static int is_full_frame_grid(uint32_t m) {
    return m == GRID_PEAK || m == GRID_PEAK_LVL || m == GRID_ZEBRA || m == GRID_FALSE_COLOR;
}

static int plane_ok(uint32_t a) {
    return !(a & 3u) && (a - SDRAM_LV_MIN <= SDRAM_LV_SPAN - FB_W * LV_H);
}

static MCAS_TEXT HUD_CTRL uint32_t peak_suppressed(void) {
    return nv_get_peak_mf_only() && stock_get_focus_mode() != 4u && !REG8(MF_SPOT_ACTIVE);
}

// clean ARGB_FB sub-box via SWI 12 when < 384 cache lines (~12 KB), else SWI 9
static MCAS_TEXT HUD_CTRL void clean_argb_box(uint32_t x, uint32_t y0, uint32_t w, uint32_t y1) {
    if (y0 >= y1 || !w) return;
    uint32_t bytes = w * 2u;
    if ((y1 - y0) * ((bytes + 63u) >> 5) < 384u) {
        for (uint32_t y = y0; y < y1; y++)
            hw_dcache_clean_range(&ARGB_FB[y * FB_W + x], bytes);
    } else {
        hw_dcache_clean();
    }
}

// 16-byte aligned zero rects hit the Milbeaut 2D DMA fast path (0xA00B1870) inside stock_fill_rect
static LV_TEXT __attribute__((noinline)) void clear_dma(uint16_t x, uint16_t y, uint16_t w, uint16_t h) {
    const uint16_t rect[4] = { x, y, w, h }, zero[4] = { 0, 0, 0, 0 };
    if ((uint32_t)w * (uint32_t)h <= 4096u) {
        uint32_t bytes = (uint32_t)w * 2u;
        for (uint32_t r = y; r < (uint32_t)y + h; r++)
            hw_dcache_clean_inv_range(&ARGB_FB[r * FB_W + x], bytes);
    } else {
        hw_dcache_sync();
    }
    stock_fill_rect(rect, zero);
}

struct tilt { uint32_t portrait; int32_t slope; }; /* slope q6, |slope| <= 38; |slope| <= 2 snapped to 0 */

#define HUD_TILT_MAGIC 0x48554431u
#define TILT_POLL_MS   60u

static uint8_t prev_grid __attribute__((section(".data.prev_grid"))) = 0xFFu;
static struct {
    volatile uint32_t magic; /* HUD_TILT_MAGIC once initialized on this boot */
    uint32_t tilt_ms;        /* app_get_ms() of last I2C accel sample */
    uint8_t  tilt_valid;     /* 1 once cached_port/cached_slope are valid */
    uint8_t  cached_port;
    int8_t   cached_slope;
    uint8_t  lvl_port;       /* 0xFF = none, 0 = landscape, 1 = portrait */
    int8_t   lvl_slope;      /* last drawn slope */
    uint16_t lvl_y0;         /* landscape clear/flush top row */
    uint16_t lvl_y1;         /* landscape clear/flush bottom row */
    uint16_t ov_y0;          /* full-frame overlay active top row */
    uint16_t ov_y1;          /* full-frame overlay active bottom row */
    uint8_t  prev_cm;        /* last drawn center mark (0..2, 0xFF = uninitialized) */
} hud;

static APPLET_TEXT HUD_CTRL void hud_reset_state(void) {
    hud.tilt_valid = 0u;
    hud.tilt_ms = 0u;
    hud.cached_port = 0u;
    hud.cached_slope = 0;
    hud.lvl_port = 0xFFu;
    hud.lvl_slope = 0;
    hud.lvl_y0 = 156u;
    hud.lvl_y1 = 270u;
    hud.ov_y0 = 0u;
    hud.ov_y1 = LV_H;
    hud.prev_cm = 0xFFu;
    hud.magic = HUD_TILT_MAGIC;
}

static APPLET_TEXT HUD_CTRL void hud_ensure(void) {
    if (hud.magic != HUD_TILT_MAGIC) hud_reset_state();
}

static MCAS_TEXT HUD_CTRL uint32_t union_band(uint32_t a, uint32_t b) {
    uint32_t a0 = a >> 16, a1 = a & 0xFFFFu;
    uint32_t b0 = b >> 16, b1 = b & 0xFFFFu;
    if (a0 >= a1) return b;
    if (b0 >= b1) return a;
    uint32_t y0 = a0 < b0 ? a0 : b0;
    uint32_t y1 = a1 > b1 ? a1 : b1;
    return (y0 << 16) | y1;
}

static MCAS_TEXT HUD_CTRL struct tilt read_tilt(void) {
    hud_ensure();
    uint32_t now = app_get_ms();
    if (hud.tilt_valid && (uint32_t)(now - hud.tilt_ms) < TILT_POLL_MS)
        return (struct tilt){ hud.cached_port, hud.cached_slope };
    int32_t ax = (int8_t)stock_accel_x(), ay = (int8_t)stock_accel_y();
    int32_t abs_x = ax < 0 ? -ax : ax, abs_y = ay < 0 ? -ay : ay;
    uint32_t portrait = abs_x > abs_y;
    int32_t num = portrait ? ay : ax, den = portrait ? abs_x : abs_y;
    if (den < 16) den = 16;
    int32_t neg = num < 0;
    uint32_t q = ((uint32_t)(neg ? -num : num) << 6) / (uint32_t)den;
    int32_t slope = 0;
    if (q > 2u) {
        if (q > 38u) q = 38u;
        slope = neg ? -(int32_t)q : (int32_t)q;
        if (hud.lvl_port == portrait && hud.lvl_slope != 0) {
            int32_t diff = slope - hud.lvl_slope;
            if (diff >= -1 && diff <= 1) slope = hud.lvl_slope;
        }
    }
    hud.cached_port = (uint8_t)portrait;
    hud.cached_slope = (int8_t)slope;
    hud.tilt_ms = now;
    hud.tilt_valid = 1u;
    return (struct tilt){ portrait, slope };
}

// widget 0x14 dirty key: tilt for level, 30 Hz peaking, 15 Hz false color, 7.5 Hz zebra/hist/waveform, 0 Hz suppressed MF-only peaking, static diagonal
MCAS_TEXT __attribute__((minsize))
uint32_t grid_widget_get(void) {
    uint32_t m = stock_get_grid();
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u || stock_lv_disp_get() == 3u)
        return m;
    uint32_t cm = nv_get_center_mark();
    if (m - GRID_LEVEL > GRID_LAST - GRID_LEVEL)
        return cm ? ((cm << 24) | m) : m;
    if (m == GRID_DIAGONAL)
        return (cm << 24) | (m << 16);
    if (is_frame_grid(m)) {
        if ((m == GRID_PEAK || m == GRID_PEAK_LVL) && peak_suppressed()) {
            if (m == GRID_PEAK) return (cm << 24) | (m << 16) | 0x8000u;
        } else {
            uint32_t sh = (m == GRID_ZEBRA || m == GRID_HIST || m == GRID_WAVEFORM) ? 2u : m == GRID_FALSE_COLOR ? 1u : 0u;
            return (cm << 24) | (m << 16) | ((lv_planes.fcnt >> sh) & 0x7FFFu);
        }
    }
    struct tilt t = read_tilt();
    return (cm << 24) | (m << 16) | (t.portrait << 8) | (uint32_t)((t.slope + 64) & 0xFF);
}
HOOK_WORD(M_GRID_WIDGET_SITE, grid_widget_get, M_GET_GRID_OLD);

static MCAS_TEXT HUD_CTRL void erase_level_box(uint32_t portrait) {
    if (hud.lvl_port == 0u && portrait)
        fill_argb(208u, hud.lvl_y0, 224u, hud.lvl_y1 - hud.lvl_y0, 0u);
    if (portrait || hud.lvl_port == 1u)
        fill_argb(256u, 108u, 128u, 208u, 0u);
    if (!portrait && hud.lvl_port != 1u)
        fill_argb(208u, hud.lvl_y0, 224u, hud.lvl_y1 - hud.lvl_y0, 0u);
}

static APPLET_TEXT HUD_CTRL void flush_level_box(uint32_t portrait, uint32_t ny0, uint32_t ny1) {
    if (!portrait && hud.lvl_port != 1u) {
        uint32_t fy0 = hud.lvl_y0 < ny0 ? hud.lvl_y0 : ny0;
        uint32_t fy1 = hud.lvl_y1 > ny1 ? hud.lvl_y1 : ny1;
        clean_argb_box(208u, fy0, 224u, fy1);
        stock_flush_rect(208, (int32_t)fy0, 432, (int32_t)fy1);
        return;
    }
    hw_dcache_clean();
    if (hud.lvl_port == 0u && portrait)
        stock_flush_rect(208, (int32_t)hud.lvl_y0, 432, (int32_t)hud.lvl_y1);
    if (portrait || hud.lvl_port == 1u)
        stock_flush_rect(256, 108, 384, 316);
    if (!portrait)
        stock_flush_rect(208, (int32_t)ny0, 432, (int32_t)ny1);
}

static HUD_CTRL uint32_t draw_level(uint32_t clear, uint32_t force) {
    struct tilt t = read_tilt();
    uint16_t fg = (t.slope == 0) ? RGBA4(1, 15, 3, 14) : RGBA4(15, 15, 15, 14);
    /* sample outer wings (outside the stock center AF bracket 292..348 x 193..231) */
    uint32_t s0 = t.portrait ? (110u * FB_W + 320u) : (212u * FB_W + 212u);
    uint32_t s1 = t.portrait ? (310u * FB_W + 320u) : (212u * FB_W + 420u);
    if (clear && !force && hud.lvl_port == t.portrait && hud.lvl_slope == t.slope &&
        ARGB_FB[s0] == fg && ARGB_FB[s1] == fg)
        return 0u;
    uint32_t ny0 = 156u, ny1 = 270u;
    if (!t.portrait) {
        uint32_t a = (uint32_t)(t.slope < 0 ? -t.slope : t.slope);
        uint32_t r = (70u * a + 63u) >> 6;
        if (r > 54u) r = 54u;
        if (r < 3u) r = 3u;
        ny0 = 210u - r;
        ny1 = 215u + r;
    }
    if (clear) erase_level_box(t.portrait);
    static const uint16_t wings[2][3][4] = {
        { {210, 210, 24, 5}, {406, 210, 24, 5}, {318, 207, 5, 11} },
        { {318, 108, 5, 24}, {318, 292, 5, 24}, {315, 210, 11, 5} },
    };
    for (uint32_t i = 0; i < 3u; i++) {
        const uint16_t *w = wings[t.portrait][i];
        fill_argb(w[0], w[1], w[2], w[3], i == 2u ? 0x0009u : 0x000Au);
        fill_argb(w[0] + 1u, w[1] + 1u, w[2] - 2u, w[3] - 2u, fg);
    }
    int32_t span = t.portrait ? 68 : 72;
    for (int32_t d = -span; d < span; d += 4) {
        if (d >= -8 && d < 8) continue;
        int32_t o = ((d + 2) * t.slope) >> 6;
        o = o < -54 ? -54 : o > 54 ? 54 : o;
        uint32_t p = t.portrait;
        uint32_t px = (uint32_t)(p ? 319 + o : 320 + d);
        uint32_t py = (uint32_t)(p ? 212 + d : 211 + o);
        fill_argb(px - p, py - (1u - p), 4u + p, 5u - p, 0x0009u);
        fill_argb(px, py, 4u - p, 3u + p, fg);
    }
    if (clear) flush_level_box(t.portrait, ny0, ny1);
    hud.lvl_port = (uint8_t)t.portrait;
    hud.lvl_slope = (int8_t)t.slope;
    if (!t.portrait) {
        hud.lvl_y0 = (uint16_t)ny0;
        hud.lvl_y1 = (uint16_t)ny1;
    }
    return 1u;
}

/* static non-reentrant histogram scratch in .bss (528 words, 8-word aligned for stmia zeroing)
 * exact BT.601 unclipped bin ranges for Y,Cb,Cr in 0..255 (cb,cr in -128..127, >>8 then >>2):
 *   R: Y + ((cr*359)>>8) in [-180..433] -> [-45..108] (pad 45 below/above 0..63)
 *   G: Y - ((cb*88+cr*183)>>8) in [-134..391] -> [-34..97] (pad 34 below/above 0..63)
 *   B: Y + ((cb*454)>>8) in [-227..480] -> [-57..120] (pad 57 below/above 0..63)
 */
enum {
    HIST_BINS  = 64u,
    HIST_PAD_R = 45u,
    HIST_PAD_G = 34u,
    HIST_PAD_B = 57u,
    HIST_STR_R = HIST_BINS + 2u * HIST_PAD_R,
    HIST_STR_G = HIST_BINS + 2u * HIST_PAD_G,
    HIST_STR_B = HIST_BINS + 2u * HIST_PAD_B,
    HIST_WORDS = 528u,
};
_Static_assert(HIST_WORDS == HIST_BINS + HIST_STR_R + HIST_STR_G + HIST_STR_B,
               "hist_buf size must equal Y + padded R/G/B bins");
_Static_assert(HIST_WORDS % 8u == 0u, "hist_buf must be a multiple of 8 words for stmia zeroing");
_Static_assert(HIST_PAD_R >= 45u && HIST_PAD_G >= 34u && HIST_PAD_B >= 57u,
               "hist_buf pad constants below BT.601 unclipped chroma bounds");
// shared non-reentrant scratch for histogram (2112 B) and luma waveform (8192 B)
static union {
    uint32_t hist[HIST_WORDS];
    uint8_t  wave[128u * 64u];
} hud_scratch __attribute__((aligned(32)));
static volatile uint8_t hud_buf_free __attribute__((section(".data.hud_buf_free"))) = 1u;

static MCAS_TEXT __attribute__((noinline))
uint32_t sum_u32(const uint32_t *p, uint32_t n)
    __attribute__((enable_if(n >= 1u, "sum_u32 requires compile-time n >= 1"))) {
    uint32_t s = 0;
#pragma clang loop unroll(disable)
    do { s += *p++; } while (--n);
    return s;
}

__attribute__((noinline))
static void draw_histogram_body(uint32_t has_chroma) {
    uint32_t *hy = hud_scratch.hist;
    uint32_t *hr = hud_scratch.hist + HIST_BINS + HIST_PAD_R;
    uint32_t *hg = hud_scratch.hist + HIST_BINS + HIST_STR_R + HIST_PAD_G;
    uint32_t *hb = hud_scratch.hist + HIST_BINS + HIST_STR_R + HIST_STR_G + HIST_PAD_B;

    if (has_chroma) {
        hr[0]  += sum_u32(hr - HIST_PAD_R, HIST_PAD_R);
        hr[63] += sum_u32(hr + HIST_BINS,  HIST_PAD_R);
        hg[0]  += sum_u32(hg - HIST_PAD_G, HIST_PAD_G);
        hg[63] += sum_u32(hg + HIST_BINS,  HIST_PAD_G);
        hb[0]  += sum_u32(hb - HIST_PAD_B, HIST_PAD_B);
        hb[63] += sum_u32(hb + HIST_BINS,  HIST_PAD_B);
    }
    uint32_t peak = 24u;
    if (!has_chroma) {
        for (uint32_t i = 0; i < 64u; i++) {
            uint32_t yv = hy[i];
            hr[i] = hg[i] = hb[i] = yv;
            if (i >= 2u && i < 62u && yv > peak) peak = yv;
        }
    } else {
        for (uint32_t i = 2u; i < 62u; i++) {
            uint32_t vr = hr[i], vg = hg[i], vb = hb[i];
            if (vr > peak) peak = vr;
            if (vg > peak) peak = vg;
            if (vb > peak) peak = vb;
        }
    }

    /* exact reciprocal for min(48, (v * 48) / peak) over peak in [24, 4108], v < peak */
    uint32_t inv = ((48u << 24) + peak - 1u) / peak;

    enum { HX = 492, HY = 354, HW = 136, HH = 58 };
    uint16_t bdr = ettr_get_trim_q16() != 0 ? 0xFD2Eu : 0xBBBCu;
    fill_argb(HX, HY + 1, HW, HH - 2, 0x000Bu);
    fill_argb(HX, HY, HW, 1, bdr);
    fill_argb(HX, HY + HH - 1, HW, 1, bdr);
    uint16_t *fb = ARGB_FB;
    uint16_t *row = fb + (HY + 1u) * FB_W + HX;
    for (uint32_t dy = HH - 2u; dy; dy--, row += FB_W) {
        row[0] = bdr;
        row[HW - 1] = bdr;
    }
    uint16_t *gp = fb + (HY + 2u) * FB_W + HX + 34u;
#pragma clang loop unroll(disable)
    for (uint32_t dy = (HH - 4u) / 2u; dy; dy--, gp += 2u * FB_W) {
        gp[0] = 0x5559u;
        gp[32] = 0x5559u;
        gp[64] = 0x5559u;
    }
    uint32_t *col0 = (uint32_t *)(void *)(fb + (HY + HH - 5u) * FB_W + HX + 4u);
    for (uint32_t i = 0; i < 64u; i++, col0++) {
        uint32_t vr = hr[i], vg = hg[i], vb = hb[i];
        uint32_t h0 = vr >= peak ? 48u : (vr * inv) >> 24;
        uint32_t h1 = vg >= peak ? 48u : (vg * inv) >> 24;
        uint32_t h2 = vb >= peak ? 48u : (vb * inv) >> 24;
        if (!(h0 | h1 | h2)) continue;
        uint32_t m0 = 14u << 12, m1 = 14u << 8, m2 = 15u << 4, t;
        if (h0 > h1) { t = h0; h0 = h1; h1 = t; t = m0; m0 = m1; m1 = t; }
        if (h1 > h2) { t = h1; h1 = h2; h2 = t; t = m1; m1 = m2; m2 = t; }
        if (h0 > h1) { t = h0; h0 = h1; h1 = t; t = m0; m0 = m1; m1 = t; }
        uint32_t *col = col0;
        col = hist_fill_col_arm(col, h0, m0 | m1 | m2 | 14u);
        col = hist_fill_col_arm(col, h1 - h0, m1 | m2 | 14u);
        hist_fill_col_arm(col, h2 - h1, m2 | 14u);
    }
    if ((uint32_t)hr[63] + hg[63] + hb[63] > 180u) {
        uint16_t *p = fb + (HY + 2u) * FB_W + HX + HW - 3u;
        for (uint32_t dy = HH - 4u; dy; dy--, p += FB_W)
            p[0] = p[1] = 0xF11F;
    }
}

__attribute__((noinline, target("arm")))
void draw_histogram_arm(const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr) {
    uint32_t has_chroma = (Cb != 0 && Cr != 0);
    hud_hist_accum(hud_scratch.hist, Yp, Cb, Cr);
    draw_histogram_body(has_chroma);
    __asm__ volatile("" ::: "memory");
}

static CODE_TEXT HUD_CTRL void draw_histogram(void) {
    /* lv_ycap_hook (hooks.S) writes y, cb, cr then bumps fcnt */
    uint32_t y, cb, cr, f;
    do {
        f = lv_planes.fcnt;
        y = lv_planes.y;
        cb = lv_planes.cb;
        cr = lv_planes.cr;
    } while (lv_planes.fcnt != f);
    if (!plane_ok(y)) return;
    uint32_t irq = hw_irq_save();
    uint8_t busy = !hud_buf_free;
    if (!busy) hud_buf_free = 0u;
    hw_irq_restore(irq);
    if (busy) return;
    /* drop stale cached B2Y Y/Cb/Cr lines before reading DMA planes */
    hw_dcache_sync();
    draw_histogram_arm((const uint8_t *)y,
                       plane_ok(cb) ? (const uint8_t *)cb : 0,
                       plane_ok(cr) ? (const uint8_t *)cr : 0);
    hud_buf_free = 1u;
    hw_dcache_clean();
    stock_flush_rect(492, 354, 492 + 136, 354 + 58);
}

static CODE_TEXT HUD_CTRL void draw_waveform(void) {
    uint32_t y, f;
    do {
        f = lv_planes.fcnt;
        y = lv_planes.y;
    } while (lv_planes.fcnt != f);
    if (!plane_ok(y)) return;
    uint32_t irq = hw_irq_save();
    uint8_t busy = !hud_buf_free;
    if (!busy) hud_buf_free = 0u;
    hw_irq_restore(irq);
    if (busy) return;
    hw_dcache_sync();
    enum { WX = 368, WY = 342, WW = 260, WH = 70 };
    fill_argb(WX + 1u, WY + 1u, WW - 2u, 2u, 0x000Bu);
    fill_argb(WX + 1u, WY + WH - 3u, WW - 2u, 2u, 0x000Bu);
    fill_argb(WX + 1u, WY + 3u, 1u, 64u, 0x000Bu);
    fill_argb(WX + WW - 2u, WY + 3u, 1u, 64u, 0x000Bu);
    uint32_t clip = hud_wave_draw_arm(hud_scratch.wave, (const uint8_t *)y);
    hud_buf_free = 1u;
    uint16_t bdr = clip > 24u ? 0xF22Fu : ettr_get_trim_q16() != 0 ? 0xFD2Eu : 0xBBBCu;
    fill_argb(WX, WY, WW, 1u, bdr);
    fill_argb(WX, WY + WH - 1u, WW, 1u, bdr);
    uint16_t *row = ARGB_FB + (WY + 1u) * FB_W + WX;
    for (uint32_t dy = WH - 2u; dy; dy--, row += FB_W) {
        row[0] = bdr;
        row[WW - 1u] = bdr;
    }
    clean_argb_box(WX, WY, WW, WY + WH);
    stock_flush_rect(WX, WY, WX + WW, WY + WH);
}

static const struct mask { uint8_t grid, vertical, alpha, size; } masks[] = {
    { 8, 0, 10, 74 }, { 9, 0, 10, 31 }, { 10, 1, 10, 107 }, { 15, 1, 9, 70 }, { 16, 1, 9, 37 }, { 18, 1, 9, 20 },
};

static HUD_CTRL uint32_t draw_mask(uint32_t m, uint32_t force) {
    for (uint32_t i = 0; i < sizeof masks / sizeof *masks; i++) {
        const struct mask *k = &masks[i];
        if (k->grid != m) continue;
        uint32_t s = k->size;
        uint16_t bg = nv_get_outer_frame() ? 0x000Fu : k->alpha, line = RGBA4(15, 15, 15, 12);
        uint32_t lidx = k->vertical ? s : s * FB_W;
        /* mask never overlaps the center level clear box; skip 190 KB refill on tilt jitter when intact */
        if (!force && ARGB_FB[0] == bg && ARGB_FB[FB_W * LV_H - 1u] == bg && ARGB_FB[lidx] == line)
            return 0u;
        uint32_t v = k->vertical;
        uint32_t w0 = v ? s : FB_W, h0 = v ? LV_H : s;
        fill_argb(0, 0, w0, h0, bg);
        fill_argb(v ? FB_W - s : 0, v ? 0 : LV_H - s, w0, h0, bg);
        fill_argb(v ? s : 0, v ? 0 : s, v ? 1u : FB_W, v ? LV_H : 1u, line);
        fill_argb(v ? FB_W - s - 1u : 0, v ? 0 : LV_H - s - 1u, v ? 1u : FB_W, v ? LV_H : 1u, line);
        hw_dcache_clean();
        stock_flush_rect(0, 0, (int32_t)(v ? s + 1u : FB_W), (int32_t)(v ? LV_H : s + 1u));
        stock_flush_rect((int32_t)(v ? FB_W - s - 1u : 0), (int32_t)(v ? 0 : LV_H - s - 1u), FB_W, LV_H);
        return 1u;
    }
    return 0u;
}

static uint32_t peak_state[6]; /* rewritten completely on every draw_peaking_arm entry */

static HUD_CTRL void peaking_init_state(uint32_t *state, uint32_t on, uint32_t thresh) {
    if (!thresh) thresh = 1u;
    uint32_t bias = 0u, delta = 0u, sm_fast = 0xFFFFFFFFu, sm_ex = 0xFFFFFFFFu;
    if (thresh > 2u) {
        uint32_t b = (thresh - 1u) >> 1;
        if (b > 255u) b = 255u;
        uint32_t m = 2u;
        while (m <= (b << 1)) m <<= 1;
        uint32_t d = (m - 1u) - (b << 1);
        uint32_t sf = 0xFFFFu & ~((m >> 1) - 1u);
        uint32_t se = 0xFFFFu & ~(m - 1u);
        bias    = (b << 16) | b;
        delta   = (d << 16) | d;
        sm_fast = (sf << 16) | sf;
        sm_ex   = (se << 16) | se;
    }
    state[0] = bias; state[1] = sm_fast; state[2] = sm_ex;
    state[3] = on;   state[4] = thresh;  state[5] = delta;
}

// per-frame overlays run in ARM mode on a DMA-zeroed ARGB back-buffer; only active edge/zebra pixels write SDRAM
__attribute__((noinline, target("arm")))
uint32_t draw_peaking_arm(const uint8_t *Y, uint32_t on, uint32_t thresh) {
    _Static_assert(((LV_H - 4u) / 2u) % 2u == 0u, "peaking row-pair count must be even");
    uint32_t *state = peak_state;
    peaking_init_state(state, on, thresh);
    const uint32_t *r0 = (const uint32_t *)(const void *)Y;
    uint32_t *f0a = (uint32_t *)(void *)(ARGB_FB + 2u * FB_W);
    uint32_t cur_y0 = 0u, cur_y1 = 0u;
    for (uint32_t y = 2u; y < LV_H - 2u; y += 4u, r0 += 4u * FB_W / 4u, f0a += 4u * FB_W / 2u) {
        if (peaking_scan_row_arm(r0, f0a, state)) {
            if (!cur_y1) cur_y0 = y;
            cur_y1 = y + 4u;
        }
    }
    return (cur_y0 << 16) | cur_y1;
}

// Im_REC0 Edge_Out writes a 640x212 signed 3x3 Laplacian (rows 0, 2, 4, ... via src pitch 1280) through
// a 256-entry threshold LUT; the CPU only reads hw_peak_mask so no dirty line can overwrite DMA output
#define PEAK_HW_FAIL 0xFFFFFFFFu
#define REC_K(v)     ((uint16_t)((uint32_t)(v) & 0x3FFu))

static uint8_t hw_peak_mask[FB_W * (LV_H / 2u)] __attribute__((aligned(32)));
static uint8_t hw_peak_lut[256] __attribute__((aligned(4)));
static uint8_t hw_peak_lut_thr;

static LV_TEXT HUD_CTRL uint32_t draw_peaking_hw(const uint8_t *Y, uint32_t on_pair, uint32_t thr) {
    if ((uint32_t)Y & 15u) return PEAK_HW_FAIL;
    /* tmout 0 polls REC0ch; Playback/QV ownership leaves it busy */
    if (stock_rec_open(0u, 0) != 0) return PEAK_HW_FAIL;
    int32_t err = stock_rec_init(0u);
    if (!err) {
        const struct im_rec_cmn cmn = {
            .mode = 7u, .src_fmt = 2u, .dst_fmt = 0u, .opt = 0x4000u,
            .hstep = 0x1000u, .vstep = 0x1000u, .w = FB_W, .h = LV_H / 2u,
            .src_pit0 = FB_W * 2u, .dst_pit0 = FB_W,
        };
        err = stock_rec_ctrl_common(0u, &cmn);
    }
    if (!err) {
        /* mode 7 scales kern[5] by 4: +4*384 vs 8 * -192 sums to 0 on flat luma */
        const uint16_t n = REC_K(-192);
        const struct im_rec_edge_out eo = {
            .kern = { n, n, n, 0, n, 384u, n, 0, n, n, n, 0, 0, 0, 0, 0 },
            .src_addr = (uint32_t)Y & 0x7FFFFFFFu,
            .dst_addr = (uint32_t)hw_peak_mask & 0x7FFFFFFFu,
            .p0 = 0xFFu, .p1 = 0xFFu, .bias = 0x80u,
        };
        err = stock_rec_ctrl_edge_out(0u, &eo);
    }
    if (!err) {
        if (hw_peak_lut_thr != thr) {
            for (uint32_t i = 0; i < 256u; i++) {
                uint32_t d = i >= 128u ? i - 128u : 128u - i;
                hw_peak_lut[i] = d >= thr ? 0xFFu : 0x00u;
            }
            hw_peak_lut_thr = (uint8_t)thr;
        }
        /* stock_rec_init resets LUT SRAM; Set_Lut_Tbl copies by CPU load */
        const uint8_t *const tbls[4] = { hw_peak_lut, 0, 0, 0 };
        err = stock_rec_set_lut_tbl(0u, tbls);
    }
    if (!err) err = stock_rec_start_sync(0u);
    stock_rec_close(0u);
    if (err) return PEAK_HW_FAIL;
    hw_dcache_sync();
    return peaking_blit_mask_arm(hw_peak_mask, (uint32_t *)(void *)ARGB_FB, on_pair);
}

static LV_TEXT HUD_CTRL uint32_t draw_peaking(const uint8_t *Y) {
    if (peak_suppressed())
        return 0u;
    static const uint16_t color[4] = { 0xF11E, 0xFE1E, 0xFFFE, 0x111E }; /* red, yellow, white, black */
    uint32_t pcol_raw = REG8(NV_PEAKCOL);
    uint32_t pcol = pcol_raw <= 0xBFu ? (pcol_raw & 3u) : 0u;
    uint32_t on = color[pcol];
    uint32_t sens_raw = REG8(NV_PEAKSENS);
    uint32_t sens = sens_raw <= 0x7Fu ? (sens_raw & 3u) : 0u;
    if (sens == 3u) sens = REG8(MF_SPOT_ACTIVE) ? 1u : 0u; /* auto: high in 4x/8x MF magnify, med at 1x */
    /* hw thresholds are |Laplacian| in Edge_Out LSBs (calibrated on DP2M LV silicon: 44 -> 10/15/22), sw are |gx| + |gy| */
    uint32_t hw_thr = (PEAKING_THRESH * (sens == 1u ? 10u : sens == 2u ? 22u : 15u) + 22u) / 44u;
    if (hw_thr < 2u) hw_thr = 2u;
    else if (hw_thr > 120u) hw_thr = 120u;
    uint32_t band = draw_peaking_hw(Y, on | on << 16, hw_thr);
    if (band != PEAK_HW_FAIL) return band;
    uint32_t thresh = sens == 1u ? 24u : sens == 2u ? 72u : PEAKING_THRESH;
    return draw_peaking_arm(Y, on | on << 16, thresh);
}

static MCAS_TEXT HUD_CTRL uint32_t draw_zebras(const uint8_t *Y) {
    uint32_t raw = REG8(NV_ZEBRALVL);
    if (raw > 0xBFu) raw = 0u;
    uint32_t lvl = raw & 7u;
    if (lvl > 4u) lvl = 0u;
    uint32_t col = (raw >> 3) & 3u;
    uint32_t phase = (lv_planes.fcnt >> 2) & 7u;
    if (lvl == 4u) return draw_zebras_band_arm(Y, phase, col);
    if (lvl == 3u) return draw_zebras_dual_arm(Y, phase, col);
    uint32_t thresh = lvl == 1u ? 230u : lvl == 2u ? 252u : ZEBRA_THRESH;
    return draw_zebras_arm(Y, phase, thresh, col);
}

/* 6 Sigma fp calibrated IRE zones (pre-doubled RGBA4444 pairs in .lv2.fc, 256 B):
 *   0..1   (0..3.1%)    Violet 0x61FD (crushed shadow)
 *   2..6   (3.1..10.9%) Blue   0x17FB (deep shadow detail)
 *   25..28 (39.2..45.1%) Green 0x1E3C (18% middle gray)
 *   35..40 (54.9..63.9%) Pink  0xF7BC (+1 stop / skin tone)
 *   57..61 (89.4..96.9%) Yellow 0xFE1C (highlight knee)
 *   62..63 (97.3..100%)  Red   0xF11E (clipped highlight)
 */
__attribute__((section(".lv2.fc")))
const uint32_t fc_lut32[64] = {
    0x61FD61FDu, 0x61FD61FDu, 0x17FB17FBu, 0x17FB17FBu, 0x17FB17FBu, 0x17FB17FBu, 0x17FB17FBu, 0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0x1E3C1E3Cu, 0x1E3C1E3Cu, 0x1E3C1E3Cu, 0x1E3C1E3Cu, 0u,          0u,          0u,
    0u,          0u,          0u,          0xF7BCF7BCu, 0xF7BCF7BCu, 0xF7BCF7BCu, 0xF7BCF7BCu, 0xF7BCF7BCu,
    0xF7BCF7BCu, 0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xF11EF11Eu, 0xF11EF11Eu,
};

__attribute__((noinline, minsize))
static uint32_t draw_false_color(const uint8_t *Y) {
    static const uint16_t scale[6] = { 0xF11F, 0xFE1F, 0xF7BF, 0x1E3F, 0x17FF, 0x61FF };
    uint32_t band = draw_false_color_arm(Y);
    /* compact 6-zone IRE scale bar on the right edge (Red top -> Violet bottom) */
    fill_argb(622, 114, 12, 196, 0x000Du);
    fill_argb(622, 114, 12, 1, 0xBBBCu);
    fill_argb(622, 309, 12, 1, 0xBBBCu);
    for (uint32_t i = 0; i < 6u; i++)
        fill_argb(624, 117u + i * 32u, 8, 30, scale[i]);
    return union_band(band, (114u << 16) | 310u);
}

static MCAS_TEXT HUD_CTRL void draw_center_mark(uint32_t cm) {
    if (cm == 1u) {
        fill_argb(317u, 209u, 6u, 6u, RGBA4(0, 0, 0, 10));
        fill_argb(318u, 210u, 4u, 4u, RGBA4(15, 15, 15, 14));
    } else if (cm == 2u) {
        fill_argb(314u, 213u, 15u, 1u, 0x000Au);
        fill_argb(321u, 206u, 1u, 15u, 0x000Au);
        fill_argb(313u, 212u, 15u, 1u, 0xFFFEu);
        fill_argb(320u, 205u, 1u, 15u, 0xFFFEu);
    }
}

static MCAS_TEXT HUD_CTRL void draw_diagonal(uint32_t cm, uint32_t force) {
    const uint16_t line = RGBA4(15, 15, 15, 12), shad = RGBA4(0, 0, 0, 8);
    if (!force && ARGB_FB[0] == line && ARGB_FB[FB_W * (LV_H - 1u)] == line)
        return;
    for (uint32_t x = 0u; x < FB_W; x++) {
        uint32_t y0 = (x * (LV_H - 1u) + (FB_W - 1u) / 2u) / (FB_W - 1u);
        uint32_t y1 = (LV_H - 1u) - y0;
        if (y0 + 1u < LV_H) ARGB_FB[(y0 + 1u) * FB_W + x] = shad;
        if (y1 > 0u) ARGB_FB[(y1 - 1u) * FB_W + x] = shad;
        ARGB_FB[y0 * FB_W + x] = line;
        ARGB_FB[y1 * FB_W + x] = line;
    }
    draw_center_mark(cm);
    hw_dcache_clean();
    stock_flush_rect(0, 0, FB_W, LV_H);
}

static MCAS_TEXT HUD_CTRL void flush_center_mark(uint32_t cm) {
    draw_center_mark(cm);
    clean_argb_box(312u, 204u, 20u, 222u);
    stock_flush_rect(312, 204, 332, 222);
}

// caller has already cleaned & invalidated D-cache (hw_dcache_sync)
static MCAS_TEXT __attribute__((noinline)) void clear_dma_band(uint16_t y, uint16_t h) {
    static const uint16_t zero[4] = { 0, 0, 0, 0 };
    const uint16_t rect[4] = { 0u, y, FB_W, h };
    stock_fill_rect(rect, zero);
}

static MCAS_TEXT HUD_CTRL void grid_draw(uint32_t m, uint32_t changed, uint32_t cm) {
    hud_ensure();
    if (m == GRID_DIAGONAL) {
        draw_diagonal(cm, changed);
        return;
    }
    if (!is_full_frame_grid(m)) {
        (void)draw_mask(m, changed);
        uint32_t lvl_dirty = draw_level(!changed, changed);
        if (cm && (lvl_dirty || changed))
            flush_center_mark(cm);
        if (m == GRID_HIST)
            draw_histogram();
        else if (m == GRID_WAVEFORM)
            draw_waveform();
        return;
    }
    uint32_t sup = (m == GRID_PEAK || m == GRID_PEAK_LVL) && peak_suppressed();
    uint32_t py0 = changed ? 0u : hud.ov_y0;
    uint32_t py1 = changed ? LV_H : hud.ov_y1;
    if (sup) {
        if (m == GRID_PEAK_LVL && !changed && py0 >= py1) {
            uint32_t lvl_dirty = draw_level(1u, 0u);
            if (cm && lvl_dirty) flush_center_mark(cm);
            return;
        }
        uint32_t band = 0u;
        if (py0 < py1)
            clear_dma(0u, (uint16_t)py0, FB_W, (uint16_t)(py1 - py0));
        if (m == GRID_PEAK_LVL) {
            draw_level(0u, 1u);
            uint32_t ly0 = hud.lvl_port ? 108u : hud.lvl_y0;
            uint32_t ly1 = hud.lvl_port ? 316u : hud.lvl_y1;
            band = (ly0 << 16) | ly1;
        }
        hud.ov_y0 = 0u;
        hud.ov_y1 = 0u;
        if (cm) {
            draw_center_mark(cm);
            band = union_band(band, (204u << 16) | 222u);
        }
        uint32_t u = union_band((py0 << 16) | py1, band);
        uint32_t uy0 = u >> 16, uy1 = u & 0xFFFFu;
        if (uy0 < uy1) {
            if (band && py0 >= py1 && m == GRID_PEAK)
                clean_argb_box(312u, 204u, 20u, 222u);
            else if (band)
                hw_dcache_clean();
            stock_flush_rect(0, (int32_t)uy0, FB_W, (int32_t)uy1);
        }
        return;
    }
    uint32_t y = lv_planes.y;
    if (!plane_ok(y)) return;
    const uint8_t *Yp = (const uint8_t *)y;
    if (m == GRID_PEAK_LVL && py0 >= py1 && hud.lvl_port != 0xFFu) {
        py0 = hud.lvl_port ? 108u : hud.lvl_y0;
        py1 = hud.lvl_port ? 316u : hud.lvl_y1;
    }
    // clean & invalidate full D-cache so both ARGB DMA clear and DMA-written Yp read are coherent
    hw_dcache_sync();
    if (py0 < py1) clear_dma_band((uint16_t)py0, (uint16_t)(py1 - py0));
    uint32_t band;
    if (m == GRID_ZEBRA) {
        band = draw_zebras(Yp);
    } else if (m == GRID_FALSE_COLOR) {
        band = draw_false_color(Yp);
    } else {
        band = draw_peaking(Yp);
        if (m == GRID_PEAK_LVL) {
            draw_level(0u, 1u);
            uint32_t ly0 = hud.lvl_port ? 108u : hud.lvl_y0;
            uint32_t ly1 = hud.lvl_port ? 316u : hud.lvl_y1;
            band = union_band(band, (ly0 << 16) | ly1);
        }
    }
    if (cm) {
        draw_center_mark(cm);
        band = union_band(band, (204u << 16) | 222u);
    }
    hud.ov_y0 = (uint16_t)(band >> 16);
    hud.ov_y1 = (uint16_t)(band & 0xFFFFu);
    uint32_t u = union_band((py0 << 16) | py1, band);
    uint32_t uy0 = u >> 16, uy1 = u & 0xFFFFu;
    if (uy0 < uy1) {
        hw_dcache_clean();
        stock_flush_rect(0, (int32_t)uy0, FB_W, (int32_t)uy1);
    }
}

APPLET_TEXT __attribute__((minsize))
void hud_boot_reset(void) {
    prev_grid = 0xFFu;
    hw_peak_lut_thr = 0u;
    hud_reset_state();
}

static MCAS_TEXT HUD_CTRL void draw_stock_grid(uint32_t m, uint32_t cm) {
    uint32_t n = (m + 1u) >> 1;
    uint32_t dx = 636u / (n + 1u), dy = LV_H / (n + 1u);
    uint32_t thick = (m & 1u) ? 4u : 2u;
    clear_dma(0, 0, FB_W, LV_H);
    for (uint32_t i = 1u; i <= n; i++) {
        uint32_t x = i * dx, y = i * dy;
        fill_argb(0, y, FB_W, thick, 0xFFF8u);
        fill_argb(x, 0, thick, LV_H, 0xFFF8u);
        if (!(m & 1u)) {
            fill_argb(0, y + 2u, FB_W, 2u, 0x0008u);
            fill_argb(x + 2u, 0, 2u, LV_H, 0x0008u);
        }
    }
    if (cm) draw_center_mark(cm);
    hw_dcache_clean();
}

MCAS_TEXT __attribute__((minsize)) void hud_qs_preview(void) {
    if (stock_lv_active() != 1u) return;
    hud_ensure();
    uint32_t m = stock_get_grid();
    uint32_t cm = nv_get_center_mark();
    if (m == 0u) {
        clear_dma(0, 0, FB_W, LV_H);
        if (cm) {
            draw_center_mark(cm);
            clean_argb_box(312u, 204u, 20u, 222u);
        }
    } else if (m < GRID_LEVEL) {
        draw_stock_grid(m, cm);
    } else if (m <= GRID_LAST) {
        if (!is_full_frame_grid(m))
            clear_dma(0, 0, FB_W, LV_H);
        hud.lvl_port = 0xFFu;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_H;
        grid_draw(m, 1u, cm);
    }
    prev_grid = 0xFFu;
    hud.prev_cm = 0xFFu;
}

APPLET_TEXT __attribute__((minsize)) void hud_qs_clear(void) {
    clear_dma(0, 0, FB_W, LV_H);
    prev_grid = 0xFFu;
    hud_reset_state();
}

MCAS_TEXT __attribute__((minsize))
void grid_draw_hook(uint32_t arg) {
    boot_mark(10u);
    uint32_t m = stock_get_grid();
    uint32_t cm = nv_get_center_mark();
    if (m - GRID_LEVEL > GRID_LAST - GRID_LEVEL) {
        if (stock_ui_screen_id() == SCREEN_LV && stock_lv_active() == 1u) {
            hud_ensure();
            uint32_t m_chg = (m != prev_grid);
            uint32_t cm_chg = (cm != hud.prev_cm);
            if (m_chg) {
                if (prev_grid >= GRID_LEVEL && prev_grid <= GRID_LAST)
                    clear_dma(0, 0, FB_W, LV_H);
                prev_grid = (uint8_t)m;
                hud.lvl_port = 0xFFu;
                hud.ov_y0 = 0u;
                hud.ov_y1 = LV_H;
            } else if (cm_chg && hud.prev_cm != 0u && hud.prev_cm != 0xFFu) {
                clear_dma(312u, 204u, 32u, 18u);
                stock_flush_rect(312, 204, 344, 222);
            }
            hud.prev_cm = (uint8_t)cm;
            stock_grid_draw(arg);
            if (cm) flush_center_mark(cm);
            return;
        }
        stock_grid_draw(arg);
        return;
    }
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u || stock_lv_disp_get() == 3u) return;
    if (is_full_frame_grid(m) && !((m == GRID_PEAK || m == GRID_PEAK_LVL) && peak_suppressed()) && !plane_ok(lv_planes.y)) return;
    hud_ensure();
    uint32_t changed = (m != prev_grid || cm != hud.prev_cm);
    if (changed) {
        if (!is_full_frame_grid(m))
            clear_dma(0, 0, FB_W, LV_H);
        prev_grid = (uint8_t)m;
        hud.prev_cm = (uint8_t)cm;
        hud.lvl_port = 0xFFu;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_H;
    }
    grid_draw(m, changed, cm);
}
HOOK_CALL(M_GRID_DRAW1_SITE, grid_draw_hook, M_GRID_DRAW_OLD);
HOOK_CALL(M_GRID_DRAW2_SITE, grid_draw_hook, M_GRID_DRAW_OLD);

MCAS_TEXT __attribute__((minsize))
void af_box_save_hook(const uint16_t *rect) {
    stock_af_box_save(rect);
    uint32_t cm = nv_get_center_mark();
    if (cm && stock_ui_screen_id() == SCREEN_LV && stock_lv_active() == 1u)
        flush_center_mark(cm);
}
HOOK_CALL(M_AF_BOX_SAVE_SITE, af_box_save_hook, M_AF_BOX_SAVE_OLD);
