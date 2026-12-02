// LV HUD for grid modes 7..17: level, aspect masks, focus peaking, zebras, RGB histogram, false color (IRE)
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
#define GRID_LAST        17u

#define RGBA4(r, g, b, a) ((uint16_t)(((r) << 12) | ((g) << 8) | ((b) << 4) | (a)))
#define MCAS_TEXT   __attribute__((section(".lv_mcas")))
#define LV_TEXT     __attribute__((section(".lv_text")))
#define APPLET_TEXT __attribute__((section(".applet.text")))
#define HUD_CTRL    __attribute__((noinline, minsize))

/* hud_arm.S */
void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px);
void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr);
uint32_t peaking_scan_row_arm(const uint32_t *p, uint32_t c1, uint32_t d1, const uint32_t *state);
uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh);
uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase);
uint32_t draw_false_color_arm(const uint8_t *Y);

static int is_frame_grid(uint32_t m) {
    return (m >= GRID_PEAK && m <= GRID_HIST) || m == GRID_FALSE_COLOR;
}

static int is_full_frame_grid(uint32_t m) {
    return m == GRID_PEAK || m == GRID_PEAK_LVL || m == GRID_ZEBRA || m == GRID_FALSE_COLOR;
}

static int plane_ok(uint32_t a) {
    return !(a & 3u) && (a - 0xA0800000u <= 0x0F800000u - FB_W * LV_H);
}

// 16-byte aligned zero rects hit the Milbeaut 2D DMA fast path (0xA00B1870) inside stock_fill_rect
static __attribute__((noinline)) void clear_dma(uint16_t x, uint16_t y, uint16_t w, uint16_t h) {
    const uint16_t rect[4] = { x, y, w, h }, zero[4] = { 0, 0, 0, 0 };
    hw_dcache_sync();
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
    hud.magic = HUD_TILT_MAGIC;
}

static HUD_CTRL void hud_ensure(void) {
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

// widget 0x14 dirty key: tilt for level modes, half-rate frame count for per-frame overlays
LV_TEXT __attribute__((minsize))
uint32_t grid_widget_get(void) {
    uint32_t m = stock_get_grid();
    if (m - GRID_LEVEL > GRID_LAST - GRID_LEVEL || stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u)
        return m;
    if (is_frame_grid(m))
        return m << 16 | ((lv_planes.fcnt >> 1) & 0xFFFFu);
    struct tilt t = read_tilt();
    return m << 16 | t.portrait << 8 | (uint32_t)((t.slope + 64) & 0xFF);
}
HOOK_WORD(M_GRID_WIDGET_SITE, grid_widget_get, M_GET_GRID_OLD);

static MCAS_TEXT HUD_CTRL void clear_level_box(uint32_t portrait, uint32_t ny0, uint32_t ny1) {
    if (hud.lvl_port == 0u && portrait) {
        fill_argb(208u, hud.lvl_y0, 224u, hud.lvl_y1 - hud.lvl_y0, 0u);
        stock_flush_rect(208, (int32_t)hud.lvl_y0, 432, (int32_t)hud.lvl_y1);
    }
    if (portrait || hud.lvl_port == 1u) {
        fill_argb(256u, 108u, 128u, 208u, 0u);
        stock_flush_rect(256, 108, 384, 316);
    }
    if (!portrait) {
        uint32_t cy0 = hud.lvl_port == 1u ? ny0 : hud.lvl_y0;
        uint32_t cy1 = hud.lvl_port == 1u ? ny1 : hud.lvl_y1;
        if (hud.lvl_port != 1u)
            fill_argb(208u, cy0, 224u, cy1 - cy0, 0u);
        stock_flush_rect(208, (int32_t)(cy0 < ny0 ? cy0 : ny0),
                         432, (int32_t)(cy1 > ny1 ? cy1 : ny1));
    }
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
    if (clear) clear_level_box(t.portrait, ny0, ny1);
    if (!t.portrait) {
        fill_argb(210, 210, 24, 5, 0x000Au); fill_argb(211, 211, 22, 3, fg);
        fill_argb(406, 210, 24, 5, 0x000Au); fill_argb(407, 211, 22, 3, fg);
        fill_argb(318, 207, 5, 11, 0x0009u); fill_argb(319, 208, 3, 9, fg);
    } else {
        fill_argb(318, 108, 5, 24, 0x000Au); fill_argb(319, 109, 3, 22, fg);
        fill_argb(318, 292, 5, 24, 0x000Au); fill_argb(319, 293, 3, 22, fg);
        fill_argb(315, 210, 11, 5, 0x0009u); fill_argb(316, 211, 9, 3, fg);
    }
    int32_t span = t.portrait ? 68 : 72;
    for (int32_t d = -span; d < span; d += 4) {
        if (d >= -8 && d < 8) continue;
        int32_t o = ((d + 2) * t.slope) >> 6;
        o = o < -54 ? -54 : o > 54 ? 54 : o;
        if (!t.portrait) {
            uint32_t px = (uint32_t)(320 + d), py = (uint32_t)(211 + o);
            fill_argb(px, py - 1, 4, 5, 0x0009u); fill_argb(px, py, 4, 3, fg);
        } else {
            uint32_t px = (uint32_t)(319 + o), py = (uint32_t)(212 + d);
            fill_argb(px - 1, py, 5, 4, 0x0009u); fill_argb(px, py, 3, 4, fg);
        }
    }
    hud.lvl_port = (uint8_t)t.portrait;
    hud.lvl_slope = (int8_t)t.slope;
    if (!t.portrait) {
        hud.lvl_y0 = (uint16_t)ny0;
        hud.lvl_y1 = (uint16_t)ny1;
    }
    return 1u;
}

__attribute__((always_inline, target("arm")))
static inline void fill_col(uint32_t **col, uint32_t n, uint32_t px) {
    uint32_t *p = *col, px2 = px | (px << 16);
    for (; n; n--, p -= FB_W / 2u) *p = px2;
    *col = p;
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
static uint32_t hist_buf[HIST_WORDS] __attribute__((aligned(32)));

__attribute__((noinline, target("arm")))
static uint32_t sum_u32(const uint32_t *p, uint32_t n)
    __attribute__((enable_if(n >= 1u, "sum_u32 requires compile-time n >= 1"))) {
    uint32_t s = 0;
#pragma clang loop unroll(disable)
    do { s += *p++; } while (--n);
    return s;
}

__attribute__((noinline, target("arm")))
void draw_histogram_arm(const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr) {
    hud_hist_accum(hist_buf, Yp, Cb, Cr);
    uint32_t *hy = hist_buf;
    uint32_t *hr = hist_buf + HIST_BINS + HIST_PAD_R;
    uint32_t *hg = hist_buf + HIST_BINS + HIST_STR_R + HIST_PAD_G;
    uint32_t *hb = hist_buf + HIST_BINS + HIST_STR_R + HIST_STR_G + HIST_PAD_B;

    if (Cb && Cr) {
        hr[0]  += sum_u32(hr - HIST_PAD_R, HIST_PAD_R);
        hr[63] += sum_u32(hr + HIST_BINS,  HIST_PAD_R);
        hg[0]  += sum_u32(hg - HIST_PAD_G, HIST_PAD_G);
        hg[63] += sum_u32(hg + HIST_BINS,  HIST_PAD_G);
        hb[0]  += sum_u32(hb - HIST_PAD_B, HIST_PAD_B);
        hb[63] += sum_u32(hb + HIST_BINS,  HIST_PAD_B);
    }
    uint32_t peak = 24u;
    for (uint32_t i = 0; i < 64u; i++) {
        uint32_t yv = hy[i];
        uint32_t vr = (hr[i] += yv), vg = (hg[i] += yv), vb = (hb[i] += yv);
        if (i >= 2u && i < 62u) {
            if (vr > peak) peak = vr;
            if (vg > peak) peak = vg;
            if (vb > peak) peak = vb;
        }
    }

    /* exact reciprocal for min(48, (v * 48) / peak) over peak in [24, 4108], v < peak */
    uint32_t inv = ((48u << 24) + peak - 1u) / peak;

    enum { HX = 492, HY = 354, HW = 136, HH = 58 };
    fill_argb(HX, HY + 1, HW, HH - 2, 0x000Bu);
    fill_argb(HX, HY, HW, 1, 0xBBBCu);
    fill_argb(HX, HY + HH - 1, HW, 1, 0xBBBCu);
    uint16_t *fb = ARGB_FB;
    uint16_t *row = fb + (HY + 1u) * FB_W + HX;
    for (uint32_t dy = HH - 2u; dy; dy--, row += FB_W) {
        row[0] = 0xBBBCu;
        row[HW - 1] = 0xBBBCu;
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
        fill_col(&col, h0, m0 | m1 | m2 | 14u);
        fill_col(&col, h1 - h0, m1 | m2 | 14u);
        fill_col(&col, h2 - h1, m2 | 14u);
    }
    if ((uint32_t)hr[63] + hg[63] + hb[63] > 180u) {
        uint16_t *p = fb + (HY + 2u) * FB_W + HX + HW - 3u;
        for (uint32_t dy = HH - 4u; dy; dy--, p += FB_W)
            p[0] = p[1] = 0xF11F;
    }
}

static void draw_histogram(void) {
    /* lv_ycap_hook (hooks.S) writes y, cb, cr then bumps fcnt */
    uint32_t y, cb, cr, f;
    do {
        f = lv_planes.fcnt;
        y = lv_planes.y;
        cb = lv_planes.cb;
        cr = lv_planes.cr;
    } while (lv_planes.fcnt != f);
    if (!plane_ok(y)) return;
    /* shared hist_buf: skip nested draws from preempting tasks; explicit .data keeps init != 0 */
    static volatile uint8_t hist_free __attribute__((section(".data.hist_free"))) = 1u;
    if (!hist_free) return;
    hist_free = 0u;
    draw_histogram_arm((const uint8_t *)y,
                       plane_ok(cb) ? (const uint8_t *)cb : 0,
                       plane_ok(cr) ? (const uint8_t *)cr : 0);
    hist_free = 1u;
    stock_flush_rect(492, 354, 492 + 136, 354 + 58);
}

static const struct mask { uint8_t grid, vertical, alpha, size; } masks[] = {
    { 8, 0, 10, 74 }, { 9, 0, 10, 31 }, { 10, 1, 10, 107 }, { 15, 1, 9, 70 }, { 16, 1, 9, 37 },
};

static HUD_CTRL uint32_t draw_mask(uint32_t m, uint32_t force) {
    for (uint32_t i = 0; i < sizeof masks / sizeof *masks; i++) {
        const struct mask *k = &masks[i];
        if (k->grid != m) continue;
        uint32_t s = k->size;
        uint16_t bg = k->alpha, line = RGBA4(15, 15, 15, 12);
        uint32_t lidx = k->vertical ? s : s * FB_W;
        /* mask never overlaps the center level clear box; skip 190 KB refill on tilt jitter when intact */
        if (!force && ARGB_FB[0] == bg && ARGB_FB[FB_W * LV_H - 1u] == bg && ARGB_FB[lidx] == line)
            return 0u;
        if (k->vertical) {
            fill_argb(0, 0, s, LV_H, bg);        fill_argb(FB_W - s, 0, s, LV_H, bg);
            fill_argb(s, 0, 1, LV_H, line);      fill_argb(FB_W - s - 1, 0, 1, LV_H, line);
            stock_flush_rect(0, 0, (int32_t)(s + 1), LV_H);
            stock_flush_rect((int32_t)(FB_W - s - 1), 0, FB_W, LV_H);
        } else {
            fill_argb(0, 0, FB_W, s, bg);        fill_argb(0, LV_H - s, FB_W, s, bg);
            fill_argb(0, s, FB_W, 1, line);      fill_argb(0, LV_H - s - 1, FB_W, 1, line);
            stock_flush_rect(0, 0, FB_W, (int32_t)(s + 1));
            stock_flush_rect(0, (int32_t)(LV_H - s - 1), FB_W, LV_H);
        }
        return 1u;
    }
    return 0u;
}

__attribute__((always_inline, target("arm")))
static inline void peak_store(int32_t gx, int32_t gy, uint32_t *o0, uint32_t on, uint32_t thresh) {
    int32_t g = (gx < 0 ? -gx : gx) + (gy < 0 ? -gy : gy);
    if ((uint32_t)g >= thresh) {
        o0[0] = on;
        o0[FB_W / 2u] = on;
    }
}

__attribute__((used, noinline, target("arm")))
void peaking_pair_slow(const uint8_t * restrict r0, uint32_t * restrict o0a, uint32_t on, uint32_t thresh) {
    const uint8_t * restrict r1 = r0 + 2u * FB_W;
    const uint8_t * restrict r2 = r0 + 4u * FB_W;
    const uint8_t * restrict r3 = r0 + 6u * FB_W;
    uint32_t * restrict o0b = o0a + FB_W;
    /* adjacent calls share two samples, keeping cross-group bytes live for at most three calls */
    int32_t c_m = r1[-4], c1 = r1[0], d0 = r2[-2];
    peak_store(c_m - c1, (int32_t)r0[-2] - d0, o0a + 0, on, thresh);       /* A0 */
    int32_t d2 = r2[2];
    peak_store(d0  - d2, c1 - (int32_t)r3[0],  o0b + 1, on, thresh);       /* B1 */
    int32_t c3 = r1[4];
    peak_store(c1  - c3, (int32_t)r0[2] - d2,  o0a + 2, on, thresh);       /* A2 */
    int32_t d_p = r2[6];
    peak_store(d2  - d_p, c3 - (int32_t)r3[4], o0b + 3, on, thresh);       /* B3 */
    int32_t c0 = r1[-2], c2 = r1[2], d1 = r2[0];
    peak_store(c0  - c2, (int32_t)r0[0] - d1,  o0a + 1, on, thresh);       /* A1 */
    int32_t d_m = r2[-4];
    peak_store(d_m - d1, c0 - (int32_t)r3[-2], o0b + 0, on, thresh);       /* B0 */
    int32_t c_p = r1[6], d3 = r2[4];
    peak_store(c2  - c_p,(int32_t)r0[4] - d3,  o0a + 3, on, thresh);       /* A3 */
    peak_store(d1  - d3, c2 - (int32_t)r3[2],  o0b + 2, on, thresh);       /* B2 */
}

// per-frame overlays run in ARM mode on a DMA-zeroed ARGB back-buffer; only active edge/zebra pixels write SDRAM
__attribute__((noinline, target("arm")))
uint32_t draw_peaking_arm(const uint8_t *Y, uint32_t on, uint32_t thresh) {
    _Static_assert(((LV_H - 4u) / 2u) % 2u == 0u, "peaking row-pair count must be even");
    if (!thresh) thresh = 1u;
    uint32_t bias, smask;
    if (thresh > 64u)      { bias = 0x00200020u; smask = 0xFFC0FFC0u; }
    else if (thresh > 32u) { bias = 0x00100010u; smask = 0xFFE0FFE0u; }
    else if (thresh > 16u) { bias = 0x00080008u; smask = 0xFFF0FFF0u; }
    else                   { bias = 0x00000000u; smask = 0xFFFFFFFFu; }

    const uint32_t *r0 = (const uint32_t *)(const void *)Y;
    uint32_t *f0a = (uint32_t *)(void *)(ARGB_FB + 2u * FB_W);
    uint32_t state[7] = { 0, 0, bias, smask, on, thresh, 0 };
    uint32_t cur_y0 = 0u, cur_y1 = 0u, y = 2u;
    for (uint32_t pairs = (LV_H - 4u) / 4u; pairs; pairs--, y += 4u, r0 += 4u * FB_W / 4u, f0a += 4u * FB_W / 2u) {
        const uint32_t *r1 = r0 + 2u * FB_W / 4u;
        const uint32_t *r2 = r0 + 4u * FB_W / 4u;
        const uint32_t *r3 = r0 + 6u * FB_W / 4u;
        uint32_t *f0b = f0a + FB_W;
        const uint32_t mask = 0x00FF00FFu;

        uint32_t u0 = mask & (r0[0] >> 8), u1 = mask & (r0[1] >> 8);
        uint32_t c0 = mask & (r1[0] >> 8), c1 = mask & (r1[1] >> 8);
        uint32_t d0 = mask & (r2[0] >> 8), d1 = mask & (r2[1] >> 8);
        uint32_t e0 = mask & (r3[0] >> 8), e1 = mask & (r3[1] >> 8);

        /* left border x = 2, 4 for row A (y) and row B (y+2) */
        peak_store((int32_t)(c0 >> 16)   - (int32_t)(c1 >> 16),   (int32_t)(u0 & 0xFFu) - (int32_t)(d0 & 0xFFu), f0a + 1, on, thresh);
        peak_store((int32_t)(c0 & 0xFFu) - (int32_t)(c1 & 0xFFu), (int32_t)(u1 >> 16)   - (int32_t)(d1 >> 16),   f0a + 2, on, thresh);
        peak_store((int32_t)(d0 >> 16)   - (int32_t)(d1 >> 16),   (int32_t)(c0 & 0xFFu) - (int32_t)(e0 & 0xFFu), f0b + 1, on, thresh);
        peak_store((int32_t)(d0 & 0xFFu) - (int32_t)(d1 & 0xFFu), (int32_t)(c1 >> 16)   - (int32_t)(e1 >> 16),   f0b + 2, on, thresh);

        state[0] = (u1 + bias) - d1;
        state[1] = (c1 + bias) - e1;
        state[6] = (uint32_t)((uintptr_t)(f0a + 3u) + ((FB_W / 4u - 2u) / 2u) * 16u);
        uint32_t hit = peaking_scan_row_arm(r0 + 2, c1, d1, state);
        if (hit | f0a[1] | f0a[2] | f0b[1] | f0b[2]) {
            if (!cur_y1) cur_y0 = y;
            cur_y1 = y + 4u;
        }
    }
    return (cur_y0 << 16) | cur_y1;
}

static uint32_t draw_peaking(const uint8_t *Y) {
    static const uint16_t color[4] = { 0xF11E, 0xFE1E, 0xFFFE, 0x111E }; /* red, yellow, white, black */
    uint32_t pcol = REG8(NV_PEAKCOL);
    if (pcol > 3u) pcol = 0u;
    uint32_t on = color[pcol];
    uint32_t sens = REG8(NV_PEAKSENS);
    if (sens > 3u) sens = 0u;
    if (sens == 3u) sens = REG8(MF_SPOT_ACTIVE) ? 1u : 0u; /* Auto: High during 4x/8x MF Magnify, Med at 1x */
    uint32_t thresh = sens == 1u ? 24u : sens == 2u ? 72u : PEAKING_THRESH;
    return draw_peaking_arm(Y, on | on << 16, thresh);
}

static uint32_t draw_zebras(const uint8_t *Y) {
    uint32_t lvl = REG8(NV_ZEBRALVL);
    if (lvl > 3u) lvl = 0u;
    uint32_t phase = lv_planes.fcnt & 7u;
    if (lvl == 3u) return draw_zebras_dual_arm(Y, phase);
    uint32_t thresh = lvl == 1u ? 230u : lvl == 2u ? 252u : ZEBRA_THRESH;
    return draw_zebras_arm(Y, phase, thresh);
}

/* 6 Foveon-calibrated IRE exposure zones (pre-doubled RGBA4444 pairs in .lv.fc, 256 B):
 *   0..2   (0..5% IRE)   Violet 0x61FD (crushed shadow / Foveon noise floor)
 *   3..6   (5..11% IRE)  Blue   0x17FB (deep shadow detail)
 *   27..30 (42..48% IRE) Green  0x1E3C (18% middle gray / Zone V)
 *   36..41 (56..66% IRE) Pink   0xF7BC (skin tone / Zone VI)
 *   56..59 (88..94% IRE) Yellow 0xFE1C (Foveon +0.3 EV highlight knee)
 *   60..63 (94..100%)    Red    0xF11E (clipped highlight)
 */
__attribute__((section(".lv.fc")))
const uint32_t fc_lut32[64] = {
    0x61FD61FDu, 0x61FD61FDu, 0x61FD61FDu, 0x17FB17FBu, 0x17FB17FBu, 0x17FB17FBu, 0x17FB17FBu, 0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0u,          0u,          0x1E3C1E3Cu, 0x1E3C1E3Cu, 0x1E3C1E3Cu, 0x1E3C1E3Cu, 0u,
    0u,          0u,          0u,          0u,          0xF7BCF7BCu, 0xF7BCF7BCu, 0xF7BCF7BCu, 0xF7BCF7BCu,
    0xF7BCF7BCu, 0xF7BCF7BCu, 0u,          0u,          0u,          0u,          0u,          0u,
    0u,          0u,          0u,          0u,          0u,          0u,          0u,          0u,
    0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xFE1CFE1Cu, 0xF11EF11Eu, 0xF11EF11Eu, 0xF11EF11Eu, 0xF11EF11Eu,
};

__attribute__((noinline, minsize, section(".lv_text.fc_ui")))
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

static HUD_CTRL void grid_draw(uint32_t m, uint32_t changed) {
    hud_ensure();
    if (!is_full_frame_grid(m)) {
        uint32_t dirty = draw_mask(m, changed);
        dirty |= draw_level(!changed, changed);
        if (m == GRID_HIST) {
            draw_histogram();
            /* flush hist writes + drop stale B2Y Y/Cb/Cr lines */
            hw_dcache_sync();
        } else if (dirty) {
            hw_dcache_clean();
        }
        return;
    }
    uint32_t y = lv_planes.y;
    if (!plane_ok(y)) return;
    const uint8_t *Yp = (const uint8_t *)y;
    uint32_t py0 = changed ? 0u : hud.ov_y0;
    uint32_t py1 = changed ? LV_H : hud.ov_y1;
    if (py0 < py1)
        clear_dma(0u, (uint16_t)py0, FB_W, (uint16_t)(py1 - py0));
    else
        hw_dcache_sync();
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
    hud.ov_y0 = (uint16_t)(band >> 16);
    hud.ov_y1 = (uint16_t)(band & 0xFFFFu);
    uint32_t u = union_band((py0 << 16) | py1, band);
    uint32_t uy0 = u >> 16, uy1 = u & 0xFFFFu;
    if (uy0 < uy1) {
        hw_dcache_clean();
        stock_flush_rect(0, (int32_t)uy0, FB_W, (int32_t)uy1);
    }
}

__attribute__((minsize))
void hud_boot_reset(void) {
    prev_grid = 0xFFu;
    hud_reset_state();
}

static MCAS_TEXT HUD_CTRL void draw_stock_grid(uint32_t m) {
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
    hw_dcache_clean();
}

MCAS_TEXT __attribute__((minsize)) void hud_qs_preview(void) {
    if (stock_lv_active() != 1u) return;
    hud_ensure();
    uint32_t m = stock_get_grid();
    if (m == 0u) {
        clear_dma(0, 0, FB_W, LV_H);
    } else if (m < GRID_LEVEL) {
        draw_stock_grid(m);
    } else if (m <= GRID_LAST) {
        if (!is_full_frame_grid(m))
            clear_dma(0, 0, FB_W, LV_H);
        hud.lvl_port = 0xFFu;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_H;
        grid_draw(m, 1u);
    }
    prev_grid = 0xFFu;
}

MCAS_TEXT __attribute__((minsize)) void hud_qs_clear(void) {
    clear_dma(0, 0, FB_W, LV_H);
    prev_grid = 0xFFu;
    hud_reset_state();
}

__attribute__((minsize))
void grid_draw_hook(uint32_t arg) {
    boot_mark(10u);
    uint32_t m = stock_get_grid();
    if (m - GRID_LEVEL > GRID_LAST - GRID_LEVEL) {
        if (m != prev_grid && stock_ui_screen_id() == SCREEN_LV && stock_lv_active() == 1u) {
            if (prev_grid - GRID_LEVEL <= GRID_LAST - GRID_LEVEL)
                clear_dma(0, 0, FB_W, LV_H);
            prev_grid = (uint8_t)m;
            hud_ensure();
            hud.lvl_port = 0xFFu;
            hud.ov_y0 = 0u;
            hud.ov_y1 = LV_H;
        }
        stock_grid_draw(arg);
        return;
    }
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u) return;
    if (is_full_frame_grid(m) && !plane_ok(lv_planes.y)) return;
    hud_ensure();
    uint32_t changed = (m != prev_grid);
    if (changed) {
        if (!is_full_frame_grid(m))
            clear_dma(0, 0, FB_W, LV_H);
        prev_grid = (uint8_t)m;
        hud.lvl_port = 0xFFu;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_H;
    }
    grid_draw(m, changed);
}
HOOK_CALL(M_GRID_DRAW1_SITE, grid_draw_hook, M_GRID_DRAW_OLD);
HOOK_CALL(M_GRID_DRAW2_SITE, grid_draw_hook, M_GRID_DRAW_OLD);
