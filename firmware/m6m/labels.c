// label icons: dp2m strings drawn by the stock font into cached 8bpp tiles in the stock label style
#include "dp2m.h"
#include "catalog.h"

#define ICON_RESULT ((struct icon *)M_ICON_RESULT)
#define LINE_BUF    ((uint8_t *)M_LINE_BUF) /* stock text scratch: cleared on entry, read only within the call */
#define LB_W        640u
#define FONT_SCALE  M_FONT_SCALE            /* stock text width scale {num, den}, set by some screens around text */
#define OSD_DIRTY   M_OSD_DIRTY             /* 8bpp OSD dirty rect; the offscreen text blit still widens it */

_Static_assert(ICON_LABEL_L == 1u << 10 && ICON_LABEL_QS == 6u << 10, "label id = class << 10 | string index");

/* tile indices follow font coverage: 1 solid white .. 15 faint, 16 black outline, 0 transparent */
#define OUTLINE  16u
#define INK_MAX  12u /* fainter edge coverage keeps its grey but does not grow the outline */
#define PX_REF   32u
#define PX_MIN   8u
#define PX_MAX   96u /* keeps rows_of(px) inside the 256-row line buffer */
#define PX_RING2 16u /* 2 px outlines from here */
#define PX_BOLD0 14u /* [PX_BOLD0, PX_BOLD1): 1 px heavier strokes; smaller text would close its counters */
#define PX_BOLD1 24u
#define LEN_MAX  48u
#define TILE_MAX (112u * 70u)
#define ARENA    (512u * 1024u)
#define MAGIC    0x4C41424Cu
#define CM_BW    2u
#define CM_VIVID 4u

enum { LEFT = 1, BOLD = 2 }; /* BOLD: wide, heavier tokens like the stock C1..C3 */
static const struct cls { uint8_t w, h, mx, my, hmax, ring, weight, flags; } classes[] = {
    { 110, 70, 3, 2, 36, 2, 8, 0 },   /* ICON_LABEL_L: QS slot value */
    { 54, 42, 2, 2, 24, 1, 8, 0 },    /* ICON_LABEL_S: QS strip, menu row value */
    { 76, 26, 1, 1, 23, 2, 8, LEFT }, /* ICON_LABEL_OSD: LV color mode, left aligned like stock */
    { 51, 31, 2, 1, 29, 2, 9, BOLD }, /* ICON_LABEL_MODE */
    { 35, 20, 1, 0, 19, 1, 9, BOLD }, /* ICON_LABEL_WIDGET */
    { 42, 34, 2, 2, 20, 1, 8, 0 },    /* ICON_LABEL_QS: Custom QS item */
};
#define N_CLASSES (sizeof classes / sizeof *classes)

/* payload .bss is not zeroed: labels_boot resets the cache, the magic covers lookups before it */
static struct {
    volatile uint32_t magic;
    uint32_t top;
    uint8_t *tile[N_CLASSES][DP2M_N_STRINGS];
} cache;
static uint8_t arena[ARENA] __attribute__((aligned(4)));
static uint8_t scratch[TILE_MAX] __attribute__((aligned(4))); /* first line of a 2-line label, then the outline mask */
static uint8_t cols[LB_W] __attribute__((aligned(4)));

struct box { uint32_t x0, y0, x1, y1; };
static struct {
    struct box b1, b2;
    uint32_t w1, h1, w2, h2, tot, split, bold, r;
} lay;

/* labels_arm.S */
void labels_scan_box_arm(uint32_t rows, uint32_t *cols, uint32_t out[4]);
void labels_outline_r2_row_arm(uint8_t *tr, uint32_t len, const uint8_t *m0, const uint8_t *m1,
                               const uint8_t *m2, const uint8_t *m3, const uint8_t *m4);

static uint32_t min(uint32_t a, uint32_t b) { return a < b ? a : b; }
static uint32_t max(uint32_t a, uint32_t b) { return a > b ? a : b; }
static uint32_t rows_of(uint32_t px) { return px + (px >> 1) + 12u; }

// ink box of s[..n] drawn offscreen (rect y >= 480 leaves the OSD untouched); marks inked columns in cols
__attribute__((noinline, minsize))
static void draw(const struct cls *c, const char *s, int32_t n, uint32_t px, struct box *out) {
    static const uint16_t offscreen[4] = { 0, 600, LB_W, 100 };
    stock_text(0, s, n, px, c->weight, 0, !(c->flags & BOLD), offscreen, 0x21, 0);
    labels_scan_box_arm(rows_of(px), (uint32_t *)(void *)cols, &out->x0);
}

__attribute__((noinline, minsize))
static void put(uint8_t *t, const struct cls *c, int32_t x, int32_t y, const uint8_t *src, uint32_t w, uint32_t h, uint32_t stride) {
    int32_t j0 = y < 0 ? -y : 0;
    int32_t j1 = (int32_t)h;
    if (y + j1 > (int32_t)c->h) j1 = (int32_t)c->h - y;
    int32_t i0 = x < 0 ? -x : 0;
    int32_t i1 = (int32_t)w;
    if (x + i1 > (int32_t)c->w) i1 = (int32_t)c->w - x;
    if (j0 >= j1 || i0 >= i1) return;
    uint32_t cw = c->w, len = (uint32_t)(i1 - i0);
    uint8_t *dst = t + (uint32_t)(y + j0) * cw + (uint32_t)(x + i0);
    const uint8_t *sr = src + (uint32_t)j0 * stride + (uint32_t)i0;
    for (int32_t j = j0; j < j1; j++, dst += cw, sr += stride) {
        for (uint32_t i = 0; i < len; i++) {
            uint8_t v = sr[i];
            if (v) dst[i] = v;
        }
    }
}

// MODE / widget tokens & mid-size text: strokes 1 px heavier; stock outline shapes: r = 1 plus, r = 2 5x5 without corners
__attribute__((noinline, minsize))
static void finish_tile(uint8_t *t, const struct cls *c) {
    uint32_t w = c->w, h = c->h, bold = lay.bold, r = lay.r;
    uint32_t ix0 = lay.b1.x0, iy0 = lay.b1.y0, ix1 = lay.b1.x1, iy1 = lay.b1.y1;
    if (ix0 >= ix1 || iy0 >= iy1) return;
    if (bold) {
        uint32_t bx0 = ix0 + 1u, bx1 = ix1 < w ? ix1 : w - 1u;
        uint8_t *row = t + iy0 * w;
        for (uint32_t y = iy0; y < iy1; y++, row += w) {
            for (uint32_t x = bx1; x >= bx0; x--) {
                uint8_t l = row[x - 1u];
                if ((uint32_t)(l - 1u) < (uint32_t)(row[x] - 1u)) row[x] = l;
            }
        }
        if (ix1 < w) ix1++;
    }
    static const uint8_t z[112] __attribute__((aligned(4))) = { 0 };
    uint32_t oy0 = iy0 > r ? iy0 - r : 0u;
    uint32_t oy1 = iy1 + r < h ? iy1 + r : h;
    uint32_t ox0 = ix0 > r ? ix0 - r : 0u;
    uint32_t ox1 = ix1 + r < w ? ix1 + r : w;
    if (r == 1u) {
        uint8_t *tr = t + oy0 * w;
        for (uint32_t y = oy0; y < oy1; y++, tr += w) {
            const uint8_t *up = (y > iy0) ? tr - w : z;
            const uint8_t *dn = (y + 1u >= iy0 && y + 1u < iy1) ? tr + w : z;
            for (uint32_t x = ox0; x < ox1; x++) {
                if (tr[x]) continue;
                if (((uint32_t)(up[x] - 1u) < INK_MAX) || ((uint32_t)(dn[x] - 1u) < INK_MAX) ||
                    (x && (uint32_t)(tr[x - 1u] - 1u) < INK_MAX) || (x + 1u < w && (uint32_t)(tr[x + 1u] - 1u) < INK_MAX))
                    tr[x] = OUTLINE;
            }
        }
        return;
    }
    uint8_t *m = scratch;
    uint32_t ms = (w + 3u) & ~3u;
    uint32_t ax0 = ox0 & ~3u;
    for (uint32_t y = iy0; y < iy1; y++) {
        const uint8_t *tr = t + y * w;
        uint8_t *mr = m + y * ms;
        uint32_t win = ax0 ? 0u : ((((uint32_t)(tr[0] - 1u) < INK_MAX) << 1) | ((uint32_t)(tr[1] - 1u) < INK_MAX));
        for (uint32_t x = ax0; x < ox1; x++) {
            uint32_t nxt = (x + 2u < w) && ((uint32_t)(tr[x + 2u] - 1u) < INK_MAX);
            win = ((win << 1) | nxt) & 0x1Fu;
            mr[x] = (uint8_t)(win ? ((win & 0x0Eu) ? 3u : 2u) : 0u);
        }
    }
    uint32_t len = ox1 - ax0;
    for (uint32_t y = oy0; y < oy1; y++) {
        uint8_t *tr = t + y * w + ax0;
        const uint8_t *m0 = (y >= iy0 + 2u && y - 2u < iy1) ? m + (y - 2u) * ms + ax0 : z;
        const uint8_t *m1 = (y >= iy0 + 1u && y - 1u < iy1) ? m + (y - 1u) * ms + ax0 : z;
        const uint8_t *m2 = (y >= iy0 && y < iy1) ? m + y * ms + ax0 : z;
        const uint8_t *m3 = (y + 1u >= iy0 && y + 1u < iy1) ? m + (y + 1u) * ms + ax0 : z;
        const uint8_t *m4 = (y + 2u >= iy0 && y + 2u < iy1) ? m + (y + 2u) * ms + ax0 : z;
        labels_outline_r2_row_arm(tr, len, m0, m1, m2, m3, m4);
    }
}

/* film label for the LV color mode icon about to be looked up; 0 = stock icon */
static uint32_t osd_label;
/* NAND-loaded .data boot gate (1 = pre-init, 2 = ready): blocks early SCREEN_LV before labels_boot */
static volatile uint8_t labels_boot_state = 1u;

static void reset(void) {
    memset(&cache, 0, sizeof cache);
    cache.magic = MAGIC;
    osd_label = 0;
}

static uint8_t *alloc(uint32_t n) {
    if (cache.top + n > ARENA) reset(); /* drops every tile: callers blit before the next lookup */
    uint8_t *p = arena + cache.top;
    cache.top += (n + 3u) & ~3u;
    return p;
}

// split after the space whose blank column run gives the largest, then most balanced, 2 lines; 0 = 1 line
__attribute__((noinline, minsize))
static uint32_t best_split(const char *s, const struct box *b, uint32_t aw, uint32_t ah, uint32_t ring, uint32_t *px) {
    static uint16_t g0[LEN_MAX], g1[LEN_MAX];
    uint32_t ng = 0, nsp = 0, split = 0, best = 0;
    for (const char *p = s; *p; p++) nsp += *p == ' ';
    for (uint32_t x = b->x0; x < b->x1 && nsp && ng < LEN_MAX;) {
        uint32_t e = x;
        while (!cols[e]) e++;
        if (e > x) { g0[ng] = (uint16_t)(x - b->x0); g1[ng++] = (uint16_t)(e - b->x0); }
        x = e + 1;
    }
    /* spaces are the nsp widest runs: drop the narrowest until the counts match */
    while (ng > nsp) {
        uint32_t k = 0;
        for (uint32_t j = 1; j < ng; j++) k = g1[j] - g0[j] < g1[k] - g0[k] ? j : k;
        for (ng--; k < ng; k++) { g0[k] = g0[k + 1]; g1[k] = g1[k + 1]; }
    }
    if (ng != nsp) return 0;
    for (uint32_t j = 0, i = 0; j < ng; j++, i++) {
        while (s[i] != ' ') i++;
        uint32_t w = max(g0[j], b->x1 - b->x0 - g1[j]);
        uint32_t p = min((PX_REF * aw) / w, (PX_REF * ((ah - ring - 1u) >> 1)) / (b->y1 - b->y0));
        if (p > *px || (split && p == *px && w < best)) { *px = p; split = i + 1u; best = w; }
    }
    return split;
}

// uppercase and fit text on 1 line or 2 balanced lines; outputs metrics + boxes in lay
__attribute__((noinline, minsize))
static uint32_t fit_layout(const struct cls *c, const char *src) {
    static char s[LEN_MAX];
    uint32_t n = 0, has_sp = 0;
    for (; src[n] && n < LEN_MAX - 1; n++) {
        char ch = src[n];
        if (ch == ' ') has_sp = 1u;
        s[n] = (ch >= 'a' && ch <= 'z') ? (char)(ch - 32) : ch;
    }
    s[n] = 0;

    draw(c, s, -1, PX_REF, &lay.b1);
    if (!lay.b1.y1) return 0u;
    uint32_t bold = 1u, r = c->ring;
    uint32_t aw = c->w - 2u * (c->mx + r) - bold, ah = c->h - 2u * (c->my + r);
    uint32_t px = min((PX_REF * aw) / (lay.b1.x1 - lay.b1.x0), (PX_REF * min(ah, c->hmax - 2u * r)) / (lay.b1.y1 - lay.b1.y0));
    uint32_t split = has_sp ? best_split(s, &lay.b1, aw, ah, r, &px) : 0u;

    uint32_t w1, h1, w2 = 0, h2 = 0, tot;
    uint32_t have_ref = 1u;
    for (px = min(max(px, PX_MIN), PX_MAX);;) {
        r = px >= PX_RING2 ? c->ring : 1u;
        bold = (c->flags & BOLD) || (px >= PX_BOLD0 && px < PX_BOLD1);
        aw = c->w - 2u * (c->mx + r) - bold;
        ah = c->h - 2u * (c->my + r);
        if (!(!split && have_ref && px == PX_REF)) {
            have_ref = 0u;
            draw(c, s, split ? (int32_t)split - 1 : -1, px, &lay.b1);
        }
        w1 = min(lay.b1.x1 - lay.b1.x0, c->w);
        h1 = tot = min(lay.b1.y1 - lay.b1.y0, c->h);
        if (split) {
            for (uint32_t y = 0; y < h1; y++) memcpy(scratch + y * w1, LINE_BUF + (lay.b1.y0 + y) * LB_W + lay.b1.x0, w1);
            draw(c, s + split, -1, px, &lay.b2);
            w2 = min(lay.b2.x1 - lay.b2.x0, c->w);
            h2 = min(lay.b2.y1 - lay.b2.y0, c->h);
            tot += r + 1u + h2;
        }
        uint32_t mw = max(w1, w2);
        if ((mw <= aw && tot <= ah) || px <= PX_MIN) break;
        uint32_t next = px - 1u;
        if (mw > aw) next = min(next, (px * aw) / mw);
        if (tot > ah) next = min(next, (px * ah) / tot);
        px = max(next, PX_MIN);
    }
    lay.w1 = w1; lay.h1 = h1; lay.w2 = w2; lay.h2 = h2;
    lay.tot = tot; lay.split = split; lay.bold = bold; lay.r = r;
    return 1u;
}

// allocate tile, blit fitted line(s), and record final ink box in lay.b1
__attribute__((noinline, minsize))
static uint8_t *compose_tile(const struct cls *c) {
    uint8_t *t = alloc(c->w * c->h);
    memset(t, 0, c->w * c->h);
    uint32_t w1 = lay.w1, h1 = lay.h1, w2 = lay.w2, h2 = lay.h2, split = lay.split, bold = lay.bold, r = lay.r;
    int32_t y0_p = ((int32_t)c->h - (int32_t)lay.tot) / 2, x_l = (int32_t)(c->mx + r);
    int32_t y = y0_p;
    int32_t x1_p = (c->flags & LEFT) ? x_l : ((int32_t)(c->w - w1) - (int32_t)bold) / 2;
    int32_t x2_p = split ? ((c->flags & LEFT) ? x_l : ((int32_t)(c->w - w2) - (int32_t)bold) / 2) : x1_p;
    const uint8_t *last = LINE_BUF + (split ? lay.b2.y0 * LB_W + lay.b2.x0 : lay.b1.y0 * LB_W + lay.b1.x0);
    if (split) {
        put(t, c, x1_p, y, scratch, w1, h1, w1);
        y += (int32_t)(h1 + r + 1u);
    }
    put(t, c, x2_p, y, last, split ? w2 : w1, split ? h2 : h1, LB_W);
    int32_t min_x = split && x1_p < x2_p ? x1_p : x2_p;
    int32_t max_x = x1_p + (int32_t)w1;
    if (split && x2_p + (int32_t)w2 > max_x) max_x = x2_p + (int32_t)w2;
    int32_t max_y = y + (int32_t)(split ? h2 : h1);
    lay.b1.x0 = min_x > 0 ? (uint32_t)min_x : 0u;
    lay.b1.y0 = y0_p > 0 ? (uint32_t)y0_p : 0u;
    lay.b1.x1 = max_x > 0 ? min((uint32_t)max_x, c->w) : 0u;
    lay.b1.y1 = max_y > 0 ? min((uint32_t)max_y, c->h) : 0u;
    return t;
}

// icon lookup for ids >= ICON_LABEL_L (icon_hook); UI task only, as it shares the stock line buffer
__attribute__((minsize))
const struct icon *label_icon(uint32_t id) {
    if (labels_boot_state != 2u) return 0;
    uint32_t k = (id >> 10) - 1u, i = id & 0x3FFu;
    if (i == SID_PAPER_AUTO - DP2M_SID0) i += paper_auto_off();
    if (k >= N_CLASSES || i >= dp2m_string_count) return 0;
    if (cache.magic != MAGIC) reset();
    const struct cls *c = &classes[k];
    uint8_t *t = cache.tile[k][i];
    if (!t) {
        uint32_t num = REG32(FONT_SCALE), den = REG32(FONT_SCALE + 4u);
        uint32_t d0 = REG32(OSD_DIRTY), d1 = REG32(OSD_DIRTY + 4u);
        stock_font_scale(1, 1);
        uint32_t ok = fit_layout(c, dp2m_str_at(i));
        stock_font_scale(num, den);
        REG32(OSD_DIRTY) = d0;
        REG32(OSD_DIRTY + 4u) = d1;
        if (!ok) return 0;
        t = compose_tile(c);
        finish_tile(t, c);
        cache.tile[k][i] = t;
        hw_dcache_clean_range(t, c->w * c->h);
    }
    ICON_RESULT->data = t;
    ICON_RESULT->w = c->w;
    ICON_RESULT->h = c->h;
    return ICON_RESULT;
}

#ifdef DP2M_BOOT_TRACE
/* NAND-loaded .data bitmask (bit 31 keeps it out of .bss, which CRT0 does not zero) */
static volatile uint32_t boot_trace_seen = 0x80000000u;

struct boot_color { uint16_t argb; uint8_t osd; };
static const struct boot_color boot_colors[11] = {
    { 0xFFFFu, 0x07u }, /* 0: nv_load_copy (white) */
    { 0xF22Fu, 0xAAu }, /* 1: af_near_limit_hook (red) */
    { 0xF62Fu, 0x32u }, /* 2: lv_gamma_hook (orange) */
    { 0xFD0Fu, 0x2Fu }, /* 3: lv_mono_hook (yellow) */
    { 0x7F0Fu, 0x35u }, /* 4: lv_cmcm_hook (lime) */
    { 0x0B4Fu, 0x34u }, /* 5: reserved (emerald) */
    { 0x0AFFu, 0x27u }, /* 6: labels_boot entry (cyan) */
    { 0x05FFu, 0x26u }, /* 7: labels_boot exit (blue) */
    { 0xF68Fu, 0x37u }, /* 8: expo_boot_reload (rose pink) */
    { 0xF92Fu, 0x33u }, /* 9: reserved (amber gold) */
    { 0xBDFFu, 0xD4u }, /* 10: grid_draw_hook (lavender) */
};

__attribute__((noinline, minsize))
void boot_mark(uint32_t idx) {
    uint32_t mask = boot_trace_seen;
    if (idx < 11u) {
        uint32_t bit = 1u << idx;
        if (mask & bit) return;
        boot_trace_seen = mask |= bit;
    }
    for (uint32_t j = 0; j < 11u; j++, mask >>= 1) {
        uint32_t off = 8u * 640u + 8u + j * 24u;
        uint8_t *y = SPLASH_Y_FB + off;
        uint8_t *o = OSD0_FB + off;
        uint16_t *a = ARGB_FB + off;
        uint16_t argb = boot_colors[j].argb;
        uint8_t osd = boot_colors[j].osd;
        uint32_t on = mask & 1u;
        for (uint32_t r = 0; r < 22u; r++, y += 640u, o += 640u, a += 640u) {
            if (r < 16u && on) {
                memset(y, 0xFFu, 20u);
                memset(o, osd, 20u);
                for (uint32_t c = 0; c < 20u; c++) a[c] = argb;
            } else if (r >= 18u) {
                memset(y, 0x55u, 20u);
            }
        }
    }
    hw_dcache_clean();
}

/* post-splash repaint after BootMain SD/LED init so early bits + 11-slot ruler show over logo */
__attribute__((section(".lv_text"), minsize))
void boot_sd_hook(void) {
    stock_boot_sd_start();
    boot_mark(11u);
}
HOOK_CALL(M_BOOT_SD_SITE, boot_sd_hook, M_BOOT_SD_OLD);
#endif

// boot init 0xA01689BC: SDRAM may keep decayed .bss across a short power cycle
void labels_boot(void) {
    boot_mark(6u);
    menus_unpack();
    reset();
    lv_boot_reset();
    duo_boot_reset();
    doom_boot_reset();
    ui_boot_reset();
    qs_boot_reset();
    submenu_boot_reset();
    hud_boot_reset();
    focus_boot_reset();
    usb_boot_reset();
    shutter_boot_reset();
    shoot_tools_boot_reset();
    df_nr_sync();
    memset((void *)&lv_planes, 0, sizeof lv_planes);
    stock_disp_init();
    labels_boot_state = 2u;
    lv_mark_ready();
    boot_mark(7u);
}
HOOK_CALL(M_LABELS_BOOT_SITE, labels_boot, M_DISP_INIT_OLD);

// films take the Vivid / B&W case of the stock color mode icon switches; osd_icon then swaps in their label
uint32_t osd_map(uint32_t cm) {
    const struct film_info *f = film_of(cm);
    osd_label = f ? ICON_LABEL_OSD + (cm - FILM_MODE0) : 0; /* film labels are the first strings */
    return f ? (f->mono ? CM_BW : CM_VIVID) : cm;
}

const struct icon *osd_icon(uint32_t id) {
    const struct icon *ic = (labels_boot_state == 2u && cache.magic == MAGIC && osd_label) ? stock_icon(osd_label) : 0;
    osd_label = 0;
    return ic ? ic : stock_icon(id);
}
HOOK_CALL(M_OSD_ICON1_SITE, osd_icon, M_ICON_OLD);
HOOK_CALL(M_OSD_ICON2_SITE, osd_icon, M_ICON_OLD);

// color mode icon drawers without a film case; the label is dropped if the drawer bails before its lookup
void lv_status_cm(uint32_t cm) {
    stock_lv_status_cm(osd_map(cm));
    osd_label = 0;
}
HOOK_CALL(M_LV_STAT_CM_SITE, lv_status_cm, M_LV_STAT_CM_OLD);

// playback detailed info (DISP mode 5); cm is the file's, from its info +0x17
void pb_info_cm(uint32_t cm) {
    stock_pb_info_cm(osd_map(cm));
    osd_label = 0;
}
HOOK_CALL(M_PB_INFO_CM_SITE, pb_info_cm, M_PB_INFO_CM_OLD);
HOOK_CALL(M_OSD_ICON3_SITE, osd_icon, M_ICON_OLD);
