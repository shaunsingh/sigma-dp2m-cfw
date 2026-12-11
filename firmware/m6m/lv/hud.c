// composable LV overlays (grid, aspect mask, level, HW/SW peaking, zebras/hist/false-color/waveform, & center mark)
#include "dp2m.h"
#include "catalog.h"

#define FB_W 640u
#define LV_H 424u
// active LV video extends past 4-row-aligned dynamic kernel height to bottom black UI bar
#define LV_VIEW_H 426u
#define GRID_DIAGONAL 7u
#define GRID_LAST     7u

#define METER_NONE        0u
#define METER_ZEBRA       1u
#define METER_HIST        2u
#define METER_FALSE_COLOR 3u
#define METER_WAVEFORM    4u

#define RGBA4(r, g, b, a) ((uint16_t)(((r) << 12) | ((g) << 8) | ((b) << 4) | (a)))
#define HUD_CTRL    __attribute__((noinline, minsize))

/* arm/hud.S */
void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px);
uint32_t *hist_fill_col_arm(uint32_t *col, uint32_t n, uint32_t px);
void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr);
uint32_t peaking_scan_row_arm(const uint32_t *r0, uint32_t *f0a, const uint32_t *state);
uint32_t peaking_blit_mask_arm(const uint8_t *mask, uint32_t *argb_fb, uint32_t on_pair);
uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh, uint32_t col);
uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase, uint32_t col);
uint32_t draw_zebras_band_arm(const uint8_t *Y, uint32_t phase, uint32_t col);
uint32_t draw_false_color_arm(const uint8_t *Y);
uint32_t hud_wave_draw_arm(uint8_t *wave_buf, const uint8_t *Yp);

struct hud_cfg {
    uint8_t grid;
    uint8_t aspect;
    uint8_t level;
    uint8_t peak;
    uint8_t meter;
    uint8_t cm;
};

static int plane_ok(uint32_t a) {
    return !(a & 3u) && (a - SDRAM_LV_MIN <= SDRAM_LV_SPAN - FB_W * LV_H);
}

static HUD_CTRL uint32_t peak_suppressed(void) {
    uint32_t m = nv_get_peak_mode();
    if (!m || REG8(LV_ZOOM_ACTIVE) || REG8(MF_SPOT_ACTIVE)) return 0u;
    return m == 2u || stock_get_focus_mode() != 4u;
}

static HUD_CTRL struct hud_cfg read_hud_cfg(void) {
    uint32_t g = stock_get_grid();
    struct hud_cfg c = {
        .grid   = (uint8_t)(g <= GRID_LAST ? g : 0u),
        .aspect = (uint8_t)iq_get_aspect(),
        .level  = (uint8_t)iq_get_level(),
        .peak   = (uint8_t)iq_peaking_on(),
        .meter  = (uint8_t)iq_get_meter(),
        .cm     = (uint8_t)nv_get_center_mark(),
    };
    return c;
}

static uint32_t hud_cfg_sig(const struct hud_cfg *c) {
    return 0x80000000u |
           (uint32_t)c->grid |
           ((uint32_t)c->aspect << 3) |
           ((uint32_t)c->level << 6) |
           ((uint32_t)c->peak << 7) |
           ((uint32_t)c->meter << 8) |
           ((uint32_t)c->cm << 11) |
           (nv_get_outer_frame() << 13) |
           (nv_get_peakcol() << 14) |
           (nv_get_peaksens() << 16) |
           (nv_get_zebralvl() << 18) |
           (nv_get_zebra_col() << 21);
}

static uint32_t hud_is_custom(const struct hud_cfg *c) {
    return c->grid == GRID_DIAGONAL || c->aspect || c->level || c->peak || c->meter;
}

// clean ARGB_FB sub-box via SWI 12 when small, else SWI 9
static HUD_CTRL void clean_argb_box(uint32_t x, uint32_t y0, uint32_t w, uint32_t y1) {
    if (y0 >= y1 || !w) return;
    uint32_t bytes = w * 2u;
    if ((y1 - y0) * ((bytes + 63u) >> 5) < 384u) {
        for (uint32_t y = y0; y < y1; y++)
            hw_dcache_clean_range(&ARGB_FB[y * FB_W + x], bytes);
    } else {
        hw_dcache_clean();
    }
}

// 16-byte aligned zero rects hit Milbeaut 2D DMA fast path inside stock_fill_rect
static __attribute__((noinline)) void clear_dma(uint16_t x, uint16_t y, uint16_t w, uint16_t h) {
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

#define TILT_POLL_MS     60u
#define LV_HUD_MIN_GAP_MS 10u

static struct {
    uint32_t prev_sig; /* 0 = uninitialized; bit 31 set once drawn */
    uint32_t tilt_ms;  /* app_get_ms() of last I2C accel sample */
    uint8_t  tilt_valid;
    uint8_t  cached_port;
    int8_t   cached_slope;
    uint8_t  lvl_port; /* 0 = none, 1 = landscape, 2 = portrait */
    int8_t   lvl_slope;
    uint16_t lvl_y0;
    uint16_t lvl_y1;
    uint16_t ov_y0;
    uint16_t ov_y1;
    uint8_t  prev_cm;
    uint8_t  was_custom;
} hud;

// frame-locked (4,2) wake state shared w/ lv_ycap_hook & ael_lv_commit_hook
volatile uint8_t lv_hud_pace;
static volatile uint32_t lv_hud_done_ms;
static volatile uint8_t  lv_hud_done_valid;

static inline void lv_hud_set_pace(uint32_t pace) {
    if (lv_hud_pace != (uint8_t)pace) lv_hud_pace = (uint8_t)pace;
}

__attribute__((minsize))
void lv_hud_commit_done(void) {
    if (lv_hud_pace) {
        lv_hud_done_ms = app_get_ms();
        lv_hud_done_valid = 1u;
    }
}

__attribute__((minsize))
void lv_hud_stop(void) {
    lv_hud_set_pace(0u);
    if (lv_hud_done_valid) lv_hud_done_valid = 0u;
    if (hud.prev_sig) hud.prev_sig = 0u;
}

// only wake when UI task is idle in rcv_mbx(0x11) w/ empty queue so screen_post(5,key) never drops keys
__attribute__((minsize))
void lv_hud_frame_notify(uint32_t fcnt) {
    uint32_t pace = lv_hud_pace;
    if (!pace || (fcnt & (pace - 1u)) != 0u) return;
    uint32_t disp = stock_lv_disp_get();
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u ||
        disp == 3u || (disp == 2u && !REG8(LV_ZOOM_ACTIVE))) {
        lv_hud_pace = 0u;
        lv_hud_done_valid = 0u;
        return;
    }
    struct rmbx mbx = { 0u, 0u, 0u };
    if (stock_ref_mbx(0x11u, &mbx) != 0 || !mbx.wtskid || mbx.pk_msg) return;
    if (lv_hud_done_valid && (uint32_t)(app_get_ms() - lv_hud_done_ms) < LV_HUD_MIN_GAP_MS) return;
    stock_screen_post(4u, 2u);
}

static HUD_CTRL uint32_t union_band(uint32_t a, uint32_t b) {
    uint32_t a0 = a >> 16, a1 = a & 0xFFFFu;
    uint32_t b0 = b >> 16, b1 = b & 0xFFFFu;
    if (a0 >= a1) return b;
    if (b0 >= b1) return a;
    uint32_t y0 = a0 < b0 ? a0 : b0;
    uint32_t y1 = a1 > b1 ? a1 : b1;
    return (y0 << 16) | y1;
}

static HUD_CTRL struct tilt read_tilt(void) {
    uint32_t now = app_get_ms();
    if (hud.tilt_valid && (uint32_t)(now - hud.tilt_ms) < TILT_POLL_MS)
        return (struct tilt){ hud.cached_port, hud.cached_slope };
    int32_t ax = (int8_t)stock_accel_x(), ay = (int8_t)stock_accel_y();
    int32_t abs_x = ax < 0 ? -ax : ax, abs_y = ay < 0 ? -ay : ay;
    uint32_t portrait = abs_x > abs_y;
    uint32_t mag = (uint32_t)(portrait ? abs_y : abs_x);
    uint32_t den = (uint32_t)(portrait ? abs_x : abs_y);
    if (den < 16u) den = 16u;
    // MXC6226XC mounts w/ ax = +g sin(phi), ay = -g cos(phi) -> horizon slope = -num / sden
    int32_t neg = (ax ^ ay) >= 0;
    uint32_t q = (mag << 6) / den;
    int32_t slope = 0;
    if (q > 2u) {
        if (q > 38u) q = 38u;
        slope = neg ? -(int32_t)q : (int32_t)q;
        if (hud.lvl_port == portrait + 1u) {
            int32_t prev = hud.lvl_slope;
            int32_t diff = slope - prev;
            if (prev == 0 ? q <= 4u : (diff >= -2 && diff <= 2)) slope = prev;
        }
    }
    hud.cached_port = (uint8_t)portrait;
    hud.cached_slope = (int8_t)slope;
    hud.tilt_ms = now;
    hud.tilt_valid = 1u;
    return (struct tilt){ portrait, slope };
}

// widget dirty key: rate-limited per active overlay
__attribute__((minsize))
uint32_t grid_widget_get(void) {
    struct hud_cfg c = read_hud_cfg();
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u || stock_lv_disp_get() == 3u) {
        lv_hud_set_pace(0u);
        return c.grid;
    }
    if (!hud_is_custom(&c)) {
        lv_hud_set_pace(0u);
        uint32_t k = c.cm ? ((uint32_t)c.cm << 24) | c.grid : c.grid;
        return (c.cm && !hud.prev_sig) ? (k ^ 0x10000u) : k;
    }
    uint32_t sig = hud_cfg_sig(&c);
    uint32_t pk_act = c.peak && !peak_suppressed();
    uint32_t dyn = 0u;
    uint32_t pace = 0u;
    if (pk_act) {
        dyn = (lv_planes.fcnt & 0x7FFFu) | 0x8000u;
        pace = 1u;
    } else if (c.meter == METER_FALSE_COLOR) {
        dyn = ((lv_planes.fcnt >> 1) & 0x7FFFu) | 0x8000u;
        pace = 2u;
    } else if (c.meter == METER_ZEBRA || c.meter == METER_HIST || c.meter == METER_WAVEFORM) {
        dyn = ((lv_planes.fcnt >> 2) & 0x7FFFu) | 0x8000u;
        pace = 4u;
    } else if (c.level) {
        struct tilt t = read_tilt();
        dyn = (t.portrait << 8) | (uint32_t)((t.slope + 64) & 0xFF);
        pace = 2u;
    }
    lv_hud_set_pace(pace);
    uint32_t key = ((sig ^ (sig >> 16)) << 16) ^ dyn;
    return hud.prev_sig == sig ? key : (key ^ 0x10000u);
}
HOOK_WORD(M_GRID_WIDGET_SITE, grid_widget_get, M_GET_GRID_OLD);

static HUD_CTRL void erase_level_box(uint32_t portrait) {
    uint32_t ly0 = hud.lvl_port == 1u ? hud.lvl_y0 : 156u;
    uint32_t ly1 = hud.lvl_port == 1u ? hud.lvl_y1 : 270u;
    if (hud.lvl_port == 1u && portrait)
        fill_argb(208u, ly0, 224u, ly1 - ly0, 0u);
    if (portrait || hud.lvl_port == 2u)
        fill_argb(256u, 108u, 128u, 208u, 0u);
    if (!portrait && hud.lvl_port != 2u)
        fill_argb(208u, ly0, 224u, ly1 - ly0, 0u);
}

static HUD_CTRL void flush_level_box(uint32_t portrait, uint32_t ny0, uint32_t ny1) {
    uint32_t ly0 = hud.lvl_port == 1u ? hud.lvl_y0 : 156u;
    uint32_t ly1 = hud.lvl_port == 1u ? hud.lvl_y1 : 270u;
    if (!portrait && hud.lvl_port != 2u) {
        uint32_t fy0 = ly0 < ny0 ? ly0 : ny0;
        uint32_t fy1 = ly1 > ny1 ? ly1 : ny1;
        clean_argb_box(208u, fy0, 224u, fy1);
        stock_flush_rect(208, (int32_t)fy0, 432, (int32_t)fy1);
        return;
    }
    hw_dcache_clean();
    if (hud.lvl_port == 1u && portrait)
        stock_flush_rect(208, (int32_t)ly0, 432, (int32_t)ly1);
    if (portrait || hud.lvl_port == 2u)
        stock_flush_rect(256, 108, 384, 316);
    if (!portrait)
        stock_flush_rect(208, (int32_t)ny0, 432, (int32_t)ny1);
}

static HUD_CTRL uint32_t draw_level(uint32_t clear, uint32_t force) {
    struct tilt t = read_tilt();
    uint16_t fg = (t.slope == 0) ? RGBA4(1, 15, 3, 14) : RGBA4(15, 15, 15, 14);
    /* sample outer wings outside stock center AF bracket */
    uint32_t s0 = t.portrait ? (110u * FB_W + 320u) : (212u * FB_W + 212u);
    uint32_t s1 = t.portrait ? (310u * FB_W + 320u) : (212u * FB_W + 420u);
    if (clear && !force && hud.lvl_port == t.portrait + 1u && hud.lvl_slope == t.slope &&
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
    hud.lvl_port = (uint8_t)(t.portrait + 1u);
    hud.lvl_slope = (int8_t)t.slope;
    if (!t.portrait) {
        hud.lvl_y0 = (uint16_t)ny0;
        hud.lvl_y1 = (uint16_t)ny1;
    }
    return 1u;
}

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

static inline __attribute__((always_inline)) void draw_box_border(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t bdr) {
    fill_argb(x, y, w, 1u, bdr);
    fill_argb(x, y + h - 1u, w, 1u, bdr);
    uint16_t *row = ARGB_FB + (y + 1u) * FB_W + x;
    for (uint32_t dy = h - 2u; dy; dy--, row += FB_W) {
        row[0] = bdr;
        row[w - 1u] = bdr;
    }
}

static HUD_CTRL uint32_t lv_snapshot_planes(uint32_t *y_out, uint32_t *cb_out, uint32_t *cr_out) {
    uint32_t y, cb, cr, f;
    do {
        f  = lv_planes.fcnt;
        y  = lv_planes.y;
        cb = lv_planes.cb;
        cr = lv_planes.cr;
    } while (lv_planes.fcnt != f);
    if (!plane_ok(y)) return 0u;
    *y_out = y;
    if (cb_out) *cb_out = cb;
    if (cr_out) *cr_out = cr;
    return 1u;
}

static __attribute__((noinline))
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

    uint32_t inv = ((48u << 24) + peak - 1u) / peak;

    enum { HX = 492, HY = 354, HW = 136, HH = 58 };
    uint16_t bdr = ettr_get_trim_q16() != 0 ? 0xFD2Eu : 0xBBBCu;
    fill_argb(HX, HY + 1, HW, HH - 2, 0x000Bu);
    draw_box_border(HX, HY, HW, HH, bdr);
    uint16_t *fb = ARGB_FB;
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

static HUD_CTRL void draw_histogram(uint32_t sync_and_flush) {
    uint32_t y, cb, cr;
    if (!lv_snapshot_planes(&y, &cb, &cr)) return;
    if (sync_and_flush) hw_dcache_sync();
    draw_histogram_arm((const uint8_t *)y,
                       plane_ok(cb) ? (const uint8_t *)cb : 0,
                       plane_ok(cr) ? (const uint8_t *)cr : 0);
    if (sync_and_flush) {
        hw_dcache_clean();
        stock_flush_rect(492, 354, 492 + 136, 354 + 58);
    }
}

static HUD_CTRL void draw_waveform(uint32_t sync_and_flush) {
    uint32_t y;
    if (!lv_snapshot_planes(&y, 0, 0)) return;
    if (sync_and_flush) hw_dcache_sync();
    enum { WX = 368, WY = 342, WW = 260, WH = 70 };
    fill_argb(WX + 1u, WY + 1u, WW - 2u, 2u, 0x000Bu);
    fill_argb(WX + 1u, WY + WH - 3u, WW - 2u, 2u, 0x000Bu);
    fill_argb(WX + 1u, WY + 3u, 1u, 64u, 0x000Bu);
    fill_argb(WX + WW - 2u, WY + 3u, 1u, 64u, 0x000Bu);
    uint32_t clip = hud_wave_draw_arm(hud_scratch.wave, (const uint8_t *)y);
    uint16_t bdr = clip > 24u ? 0xF22Fu : ettr_get_trim_q16() != 0 ? 0xFD2Eu : 0xBBBCu;
    draw_box_border(WX, WY, WW, WH, bdr);
    if (sync_and_flush) {
        clean_argb_box(WX, WY, WW, WY + WH);
        stock_flush_rect(WX, WY, WX + WW, WY + WH);
    }
}

// aspect mask geometry indexed by aspect 1..6 (21:9, 16:9, 1:1, 7:6, 4:3, A Size)
static const struct mask { uint8_t vertical, alpha, size; } masks[6] = {
    { 0, 10, 74 }, { 0, 10, 31 }, { 1, 10, 107 }, { 1, 9, 70 }, { 1, 9, 37 }, { 1, 9, 20 },
};

static HUD_CTRL void draw_mask_lines(uint32_t aspect) {
    if (aspect - 1u >= 6u) return;
    const struct mask *k = &masks[aspect - 1u];
    uint32_t s = k->size, v = k->vertical;
    uint16_t bg = nv_get_outer_frame() ? 0x000Fu : k->alpha, line = RGBA4(15, 15, 15, 12);
    uint32_t w0 = v ? s : FB_W, h0 = v ? LV_VIEW_H : s;
    fill_argb(0, 0, w0, h0, bg);
    fill_argb(v ? FB_W - s : 0, v ? 0 : LV_VIEW_H - s, w0, h0, bg);
    fill_argb(v ? s : 0, v ? 0 : s, v ? 1u : FB_W, v ? LV_VIEW_H : 1u, line);
    fill_argb(v ? FB_W - s - 1u : 0, v ? 0 : LV_VIEW_H - s - 1u, v ? 1u : FB_W, v ? LV_VIEW_H : 1u, line);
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

static HUD_CTRL uint32_t draw_peaking_hw(const uint8_t *Y, uint32_t on_pair, uint32_t thr) {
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
static HUD_CTRL uint32_t draw_peaking(const uint8_t *Y) {
    if (peak_suppressed()) return 0u;
    static const uint16_t color[4] = { 0xF11E, 0xFE1E, 0xFFFE, 0x111E };
    uint32_t on = color[nv_get_peakcol()];
    uint32_t sens = nv_get_peaksens();
    if (sens == 3u) sens = (REG8(MF_SPOT_ACTIVE) || REG8(LV_ZOOM_ACTIVE)) ? 1u : 0u;
    uint32_t hw_thr = (PEAKING_THRESH * (sens == 1u ? 14u : sens == 2u ? 30u : 21u) + 22u) / 44u;
    if (hw_thr < 2u) hw_thr = 2u;
    else if (hw_thr > 120u) hw_thr = 120u;
    uint32_t band = draw_peaking_hw(Y, on | on << 16, hw_thr);
    if (band != PEAK_HW_FAIL) return band;
    uint32_t thresh = (PEAKING_THRESH * (sens == 1u ? 32u : sens == 2u ? 84u : 56u) + 22u) / 44u;
    return draw_peaking_arm(Y, on | on << 16, thresh);
}

static HUD_CTRL uint32_t draw_zebras(const uint8_t *Y) {
    uint32_t lvl = nv_get_zebralvl();
    uint32_t col = nv_get_zebra_col();
    uint32_t phase = (lv_planes.fcnt >> 2) & 7u;
    if (lvl == 4u) return draw_zebras_band_arm(Y, phase, col);
    if (lvl == 3u) return draw_zebras_dual_arm(Y, phase, col);
    uint32_t thresh = lvl == 1u ? 230u : lvl == 2u ? 252u : ZEBRA_THRESH;
    return draw_zebras_arm(Y, phase, thresh, col);
}

/* 6 Sigma fp calibrated IRE zones (pre-doubled RGBA4444 pairs in .lv2.fc, 256 B) */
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
    fill_argb(622, 114, 12, 196, 0x000Du);
    fill_argb(622, 114, 12, 1, 0xBBBCu);
    fill_argb(622, 309, 12, 1, 0xBBBCu);
    for (uint32_t i = 0; i < 6u; i++)
        fill_argb(624, 117u + i * 32u, 8, 30, scale[i]);
    return union_band(band, (114u << 16) | 310u);
}

static HUD_CTRL void draw_center_mark(uint32_t cm) {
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

static HUD_CTRL void draw_stock_grid_lines(uint32_t m) {
    if (!m || m > 6u) return;
    uint32_t n = (m + 1u) >> 1;
    uint32_t dx = 636u / (n + 1u), dy = LV_H / (n + 1u);
    uint32_t thick = (m & 1u) ? 4u : 2u;
    for (uint32_t i = 1u; i <= n; i++) {
        uint32_t x = i * dx, y = i * dy;
        fill_argb(0, y, FB_W, thick, 0xFFF8u);
        fill_argb(x, 0, thick, LV_VIEW_H, 0xFFF8u);
        if (!(m & 1u)) {
            fill_argb(0, y + 2u, FB_W, 2u, 0x0008u);
            fill_argb(x + 2u, 0, 2u, LV_VIEW_H, 0x0008u);
        }
    }
}

static HUD_CTRL void draw_diagonal_lines(void) {
    const uint16_t line = RGBA4(15, 15, 15, 12), shad = RGBA4(0, 0, 0, 8);
    for (uint32_t x = 0u; x < FB_W; x++) {
        uint32_t y0 = (x * (LV_VIEW_H - 1u) + (FB_W - 1u) / 2u) / (FB_W - 1u);
        uint32_t y1 = (LV_VIEW_H - 1u) - y0;
        if (y0 + 1u < LV_VIEW_H) ARGB_FB[(y0 + 1u) * FB_W + x] = shad;
        if (y1 > 0u) ARGB_FB[(y1 - 1u) * FB_W + x] = shad;
        ARGB_FB[y0 * FB_W + x] = line;
        ARGB_FB[y1 * FB_W + x] = line;
    }
}

static HUD_CTRL void draw_static_layers(const struct hud_cfg *c) {
    if (c->grid == GRID_DIAGONAL) draw_diagonal_lines();
    else if (c->grid) draw_stock_grid_lines(c->grid);
    if (c->aspect) draw_mask_lines(c->aspect);
}

// invalidate D-cache line before probing ARGB_FB[0] so DMA clears are visible to CPU
static HUD_CTRL uint32_t static_wiped(const struct hud_cfg *c) {
    if (!c->aspect && c->grid != GRID_DIAGONAL) return 0u;
    hw_dcache_clean_inv_range(&ARGB_FB[0], 32u);
    return ARGB_FB[0] == 0u;
}

static HUD_CTRL void flush_center_mark(uint32_t cm) {
    draw_center_mark(cm);
    clean_argb_box(312u, 204u, 20u, 222u);
    stock_flush_rect(312, 204, 332, 222);
}

// caller has already cleaned & invalidated D-cache (hw_dcache_sync)
static __attribute__((noinline)) void clear_dma_band(uint16_t y, uint16_t h) {
    static const uint16_t zero[4] = { 0, 0, 0, 0 };
    const uint16_t rect[4] = { 0u, y, FB_W, h };
    stock_fill_rect(rect, zero);
}

// flags: bit0 = changed, bit1 = AF box erase repair
static HUD_CTRL void hud_composite(const struct hud_cfg *c, uint32_t flags) {
    uint32_t pk_act = c->peak && !peak_suppressed();
    uint32_t full_frame = pk_act || c->meter == METER_ZEBRA || c->meter == METER_FALSE_COLOR;
    if (!full_frame) {
        uint32_t clear_all = (flags & 1u) || (c->peak && hud.ov_y0 < hud.ov_y1) || static_wiped(c);
        uint32_t redraw_all = clear_all;
        if (clear_all) {
            clear_dma(0u, 0u, FB_W, LV_VIEW_H);
            hud.lvl_port = 0u;
            hud.ov_y0 = 0u;
            hud.ov_y1 = 0u;
        } else if (flags & 2u) {
            hw_dcache_sync();
            redraw_all = 1u;
        } else {
            uint32_t lvl_dirty = c->level ? draw_level(1u, 0u) : 0u;
            if (lvl_dirty && (c->grid || c->aspect))
                redraw_all = 1u;
            else if (c->cm && lvl_dirty)
                flush_center_mark(c->cm);
        }
        if (redraw_all) {
            draw_static_layers(c);
            if (c->level) draw_level(0u, 1u);
            if (c->cm) draw_center_mark(c->cm);
            hw_dcache_clean();
            stock_flush_rect(0, 0, FB_W, LV_VIEW_H);
        }
        if (c->meter == METER_HIST) draw_histogram(1u);
        else if (c->meter == METER_WAVEFORM) draw_waveform(1u);
        return;
    }

    uint32_t y = lv_planes.y;
    if (!plane_ok(y)) return;
    const uint8_t *Yp = (const uint8_t *)y;
    uint32_t changed = flags || static_wiped(c);
    uint32_t py0 = changed ? 0u : hud.ov_y0;
    uint32_t py1 = changed ? LV_VIEW_H : hud.ov_y1;
    if (c->level && py0 >= py1 && hud.lvl_port != 0u) {
        py0 = hud.lvl_port == 2u ? 108u : hud.lvl_y0;
        py1 = hud.lvl_port == 2u ? 316u : hud.lvl_y1;
    }
    hw_dcache_sync();
    if (py0 < py1) clear_dma_band((uint16_t)py0, (uint16_t)(py1 - py0));

    uint32_t band = 0u;
    if (c->meter == METER_FALSE_COLOR) band = draw_false_color(Yp);
    else if (c->meter == METER_ZEBRA) band = draw_zebras(Yp);
    if (pk_act) band = union_band(band, draw_peaking(Yp));

    if ((c->grid || c->aspect) && (changed || py0 < py1 || band))
        draw_static_layers(c);
    if (c->level) {
        draw_level(0u, 1u);
        uint32_t ly0 = hud.lvl_port == 2u ? 108u : hud.lvl_y0;
        uint32_t ly1 = hud.lvl_port == 2u ? 316u : hud.lvl_y1;
        band = union_band(band, (ly0 << 16) | ly1);
    }
    if (c->cm) {
        draw_center_mark(c->cm);
        band = union_band(band, (204u << 16) | 222u);
    }
    if (c->meter == METER_HIST) {
        draw_histogram(0u);
        band = union_band(band, (354u << 16) | (354u + 58u));
    } else if (c->meter == METER_WAVEFORM) {
        draw_waveform(0u);
        band = union_band(band, (342u << 16) | (342u + 70u));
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

__attribute__((minsize)) void hud_qs_preview(void) {
    if (stock_lv_active() != 1u) return;
    struct hud_cfg c = read_hud_cfg();
    if (!hud_is_custom(&c)) {
        clear_dma(0u, 0u, FB_W, LV_VIEW_H);
        if (c.grid) draw_stock_grid_lines(c.grid);
        if (c.cm) draw_center_mark(c.cm);
        hw_dcache_clean();
        stock_flush_rect(0, 0, FB_W, LV_VIEW_H);
    } else {
        hud.lvl_port = 0u;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_VIEW_H;
        hud_composite(&c, 1u);
    }
    hud.prev_sig = 0u;
    hud.prev_cm = 0u;
    hud.was_custom = 1u;
}

__attribute__((minsize)) void hud_qs_clear(void) {
    clear_dma(0u, 0u, FB_W, LV_VIEW_H);
    memset(&hud, 0, sizeof hud);
}

// track stock full-screen ARGB DMA clears so LV redraws static overlays even if D-cache is stale
__attribute__((minsize))
void argb_clear_hook(const uint16_t *rect, const uint16_t *color) {
    hud.prev_sig = 0u;
    stock_fill_rect(rect, color);
}
HOOK_CALL(M_ARGB_CLEAR_SITE, argb_clear_hook, M_FILL_RECT_OLD);

__attribute__((minsize))
void grid_draw_hook(uint32_t arg) {
    struct hud_cfg c = read_hud_cfg();
    if (!hud_is_custom(&c)) {
        if (stock_ui_screen_id() == SCREEN_LV && stock_lv_active() == 1u) {
            uint32_t sig = hud_cfg_sig(&c);
            uint32_t changed = (sig != hud.prev_sig) || hud.was_custom;
            if (changed) {
                if (hud.was_custom) {
                    clear_dma(0u, 0u, FB_W, LV_VIEW_H);
                } else if (c.cm != hud.prev_cm && hud.prev_cm != 0u) {
                    clear_dma(312u, 204u, 32u, 18u);
                    stock_flush_rect(312, 204, 344, 222);
                }
                hud.prev_sig = sig;
                hud.was_custom = 0u;
                hud.lvl_port = 0u;
                hud.ov_y0 = 0u;
                hud.ov_y1 = LV_VIEW_H;
            }
            hud.prev_cm = c.cm;
            stock_grid_draw(arg);
            if (c.cm) flush_center_mark(c.cm);
            return;
        }
        stock_grid_draw(arg);
        return;
    }
    if (stock_ui_screen_id() != SCREEN_LV || stock_lv_active() != 1u || stock_lv_disp_get() == 3u) return;
    uint32_t sig = hud_cfg_sig(&c);
    uint32_t changed = (sig != hud.prev_sig) || !hud.was_custom;
    if (changed) {
        hud.prev_sig = sig;
        hud.prev_cm = c.cm;
        hud.was_custom = 1u;
        hud.lvl_port = 0u;
        hud.ov_y0 = 0u;
        hud.ov_y1 = LV_VIEW_H;
    }
    uint32_t af_repair = arg >= 0xA0000000u && arg < 0xA4000000u && !(arg & 1u) &&
                         ((uint32_t)((const uint16_t *)arg)[2] - 1u) < (FB_W - 1u);
    hud_composite(&c, changed | (af_repair << 1));
}
HOOK_CALL(M_GRID_DRAW1_SITE, grid_draw_hook, M_GRID_DRAW_OLD);
HOOK_CALL(M_GRID_DRAW2_SITE, grid_draw_hook, M_GRID_DRAW_OLD);

__attribute__((minsize))
void af_box_save_hook(const uint16_t *rect) {
    stock_af_box_save(rect);
    uint32_t cm = nv_get_center_mark();
    if (cm && stock_ui_screen_id() == SCREEN_LV && stock_lv_active() == 1u)
        flush_center_mark(cm);
}
HOOK_CALL(M_AF_BOX_SAVE_SITE, af_box_save_hook, M_AF_BOX_SAVE_OLD);

__attribute__((minsize))
void zoom_draw_hook(void) {
    stock_zoom_draw();
    if (!REG8(LV_ZOOM_ACTIVE)) return;
    hud.prev_sig = 0u;
    hud.was_custom = 1u;
    hud.ov_y0 = 0u;
    hud.ov_y1 = LV_VIEW_H;
    uint32_t active = iq_peaking_on() && !peak_suppressed() &&
                      stock_ui_screen_id() == SCREEN_LV &&
                      stock_lv_active() == 1u &&
                      stock_lv_disp_get() != 3u;
    lv_hud_set_pace(active);
    if (!active) return;
    uint32_t y = lv_planes.y;
    if (!plane_ok(y)) return;
    hw_dcache_sync();
    uint32_t band = draw_peaking((const uint8_t *)y);
    if (band) {
        hw_dcache_clean();
        stock_flush_rect(0, (int32_t)(band >> 16), FB_W, (int32_t)(band & 0xFFFFu));
    }
}
HOOK_WORD(M_ZOOM_DRAW_SITE, zoom_draw_hook, M_ZOOM_DRAW_OLD);
