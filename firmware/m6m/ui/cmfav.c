// integrated Color Mode screen (Shoot P2 > Color Mode, screen 0x29) w/ favorites, visibility, & .cube import
// Left/Right reorders Favorites in place (or pages by 6)
#include "dp2m.h"
#include "catalog.h"

#define CM_CACHE_MAGIC 0x434D4332u /* "CMC2" */
#define CM_ORD_IMPORT  0xFFu
#define SID_COLOR_MODE 93u

static struct {
    volatile uint32_t magic;
    uint32_t key[4]; /* mask lo, mask hi, current mode, QS / LV favorites-only */
    struct menu_row rows[64];
} cm_cache;

static struct {
    uint16_t full, sel, prev, top, n_rows;
    uint8_t ord[64]; /* 0 = CM_ORD_IMPORT, 1..n_rows-1 = m_9 indices */
} cm_scr;

void cm_cache_drop(void) {
    cm_cache.magic = 0u;
}

void cm_boot_reset(void) {
    cm_cache.magic = 0u;
    memset(&cm_scr, 0, sizeof cm_scr);
}

static uint32_t cm_rows(void) {
    uint32_t n = 0u;
    while (n < 63u && (m_9[n].id || m_9[n].flags || m_9[n].sid)) n++;
    return n;
}

static int32_t cm_row_of(uint32_t v) {
    for (uint32_t i = 0u, n = cm_rows(); i < n; i++)
        if (m_9[i].value == v) return (int32_t)i;
    return -1;
}

static int32_t fav_pos(const uint8_t *f, uint32_t v) {
    for (uint32_t k = 0u; k < CM_FAV_MAX && f[k]; k++)
        if (f[k] == v) return (int32_t)k;
    return -1;
}

static uint32_t fav_count(const uint8_t *f) {
    uint32_t k = 0u;
    while (k < CM_FAV_MAX && f[k]) k++;
    return k;
}

static void fav_del(uint8_t *f, uint32_t k) {
    for (; k + 1u < CM_FAV_MAX; k++) f[k] = f[k + 1u];
    f[CM_FAV_MAX - 1u] = 0u;
    cm_cache_drop();
}

// color mode menu 0x09: favorites in saved order, then visible rows (Standard & current mode always);
// on QS & LV (AEL Hold + Dial) with favorites: only favorites + current mode appended last
const struct menu_row *cm_filtered_table(void) {
    uint32_t key[4];
    cm_mask_get(&key[0], &key[1]);
    const uint8_t *f = cm_fav_list();
    if ((key[0] & key[1]) == 0xFFFFFFFFu && !f[0]) return m_9;
    uint32_t cur = stock_get_cm(), scr = stock_ui_screen_id();
    key[2] = cur;
    key[3] = f[0] && (scr == SCREEN_QS || scr == SCREEN_LV);
    uint32_t j = 0u;
    while (j < 4u && cm_cache.key[j] == key[j]) j++;
    if (cm_cache.magic == CM_CACHE_MAGIC && j == 4u) return cm_cache.rows;
    uint32_t out = 0u, n = cm_rows();
    for (j = 0u; j < CM_FAV_MAX + n; j++) {
        int32_t r = j < CM_FAV_MAX ? cm_row_of(f[j]) : (int32_t)(j - CM_FAV_MAX);
        if (r < 0) continue;
        uint32_t v = m_9[r].value;
        if (j >= CM_FAV_MAX) {
            uint32_t en = (uint32_t)r < 32u ? key[0] >> r : key[1] >> (r - 32);
            if (fav_pos(f, v) >= 0 || (v != cur && (key[3] || !((en & 1u) || v == 3u)))) continue;
        }
        if (out < 63u) cm_cache.rows[out++] = m_9[r];
    }
    memset(&cm_cache.rows[out], 0, sizeof cm_cache.rows[out]);
    memcpy(cm_cache.key, key, sizeof key);
    cm_cache.magic = CM_CACHE_MAGIC;
    return cm_cache.rows;
}

// boot (NOR load): keep visible, distinct color modes of m_9 in saved order
void cm_fav_sanitize(void) {
    uint8_t *f = cm_fav_buf();
    uint32_t n = 0u;
    for (uint32_t k = 0u; k < CM_FAV_MAX && f[k]; k++) {
        int32_t r = cm_row_of(f[k]);
        if (r >= 0 && cm_row_enabled((uint32_t)r) && fav_pos(f, f[k]) == (int32_t)k) f[n++] = f[k];
    }
    memset(f + n, 0, CM_FAV_MAX - n);
}

// color mode row state: 0 Off, 1 On, 2 Favorite
uint32_t cm_row_state(uint32_t idx) {
    if (!cm_row_enabled(idx)) return 0u;
    return fav_pos(cm_fav_list(), m_9[idx].value) >= 0 ? 2u : 1u;
}

// set row to target state (0 Off, 1 On, 2 Favorite); returns 1 if now Off
static uint32_t cm_row_set_state(uint32_t idx, uint32_t target) {
    uint8_t *f = cm_fav_buf();
    uint32_t v = m_9[idx].value;
    if (v == 3u && target == 0u) target = 1u;
    int32_t k = fav_pos(f, v);
    cm_cache_drop();
    if (target == 0u) {
        if (k >= 0) fav_del(f, (uint32_t)k);
        if (cm_row_enabled(idx)) cm_row_toggle(idx);
        return 1u;
    }
    if (!cm_row_enabled(idx)) cm_row_toggle(idx);
    if (target == 2u) {
        if (k < 0) {
            uint32_t n = fav_count(f);
            if (n < CM_FAV_MAX) f[n] = (uint8_t)v;
        }
    } else if (k >= 0) {
        fav_del(f, (uint32_t)k);
    }
    return 0u;
}

// cycle row state forward (+1: On->Fav->Off->On) or backward (-1: Fav->On->Off->Fav); Standard toggles On<->Fav
uint32_t cm_row_cycle(uint32_t idx) {
    uint32_t st = cm_row_state(idx);
    uint32_t next = (st == 1u) ? 2u : (st == 2u) ? (m_9[idx].value == 3u ? 1u : 0u) : 1u;
    if (next == 2u && fav_pos(cm_fav_list(), m_9[idx].value) < 0 && fav_count(cm_fav_list()) >= CM_FAV_MAX)
        next = m_9[idx].value == 3u ? 1u : 0u;
    return cm_row_set_state(idx, next);
}

static uint32_t cm_row_step(uint32_t idx, int32_t dir) {
    uint32_t st = cm_row_state(idx);
    uint32_t next;
    if (m_9[idx].value == 3u) {
        next = st == 2u ? 1u : 2u;
    } else if (dir > 0) {
        next = st == 0u ? 1u : st == 1u ? 2u : 0u;
    } else {
        next = st == 2u ? 1u : st == 1u ? 0u : 2u;
    }
    if (next == 2u && fav_pos(cm_fav_list(), m_9[idx].value) < 0 && fav_count(cm_fav_list()) >= CM_FAV_MAX)
        next = dir > 0 && m_9[idx].value != 3u ? 0u : 1u;
    return cm_row_set_state(idx, next);
}

// build display order: row 0 = Import .cube LUT, then Favorites in saved order, then On modes, then Off modes
static void cm_build_order(void) {
    const uint8_t *f = cm_fav_list();
    uint32_t n = cm_rows(), out = 0u;
    cm_scr.ord[out++] = CM_ORD_IMPORT;
    for (uint32_t k = 0u; k < CM_FAV_MAX && f[k] && out < 64u; k++) {
        int32_t r = cm_row_of(f[k]);
        if (r >= 0) cm_scr.ord[out++] = (uint8_t)r;
    }
    for (uint32_t pass = 0u; pass < 2u; pass++) {
        for (uint32_t i = 0u; i < n && out < 64u; i++) {
            if (fav_pos(f, m_9[i].value) >= 0) continue;
            uint32_t en = cm_row_enabled(i) ? 1u : 0u;
            if ((pass == 0u && en) || (pass == 1u && !en))
                cm_scr.ord[out++] = (uint8_t)i;
        }
    }
    cm_scr.n_rows = (uint16_t)out;
}

static void cm_focus_active(void) {
    uint32_t cur = stock_get_cm();
    for (uint32_t i = 1u; i < cm_scr.n_rows; i++) {
        if (m_9[cm_scr.ord[i]].value == cur) {
            cm_scr.sel = (uint16_t)i;
            cm_scr.prev = (uint16_t)i;
            cm_scr.top = i >= 6u ? (uint16_t)(i - 2u) : 0u;
            return;
        }
    }
    cm_scr.sel = cm_scr.prev = cm_scr.top = 0u;
}

static void cm_filter_draw(uint32_t force_cur) {
    uint32_t n = cm_scr.n_rows;
    if (!n) return;
    if (cm_scr.sel >= n) cm_scr.sel = 0u;
    uint32_t top = cm_scr.top;
    if (cm_scr.sel < top) top = cm_scr.sel;
    else if (cm_scr.sel >= top + 6u) top = cm_scr.sel - 5u;
    if (n <= 6u) top = 0u;
    else if (top > n - 6u) top = n - 6u;
    uint32_t full = cm_scr.full || top != cm_scr.top;
    cm_scr.top = (uint16_t)top;
    uint32_t lang = stock_get_lang();
    if (full) {
        li_frame(lang, SID_COLOR_MODE, 6u);
        cm_scr.full = 0u;
    }
    uint32_t vis = n - top;
    if (vis > 6u) vis = 6u;
    for (uint32_t slot = 0u; slot < vis; slot++) {
        uint32_t i = top + slot;
        if (!full && !(force_cur && i == cm_scr.sel) && i != cm_scr.sel && i != cm_scr.prev) continue;
        uint32_t idx = cm_scr.ord[i];
        const char *lbl, *val;
        if (idx == CM_ORD_IMPORT) {
            lbl = stock_ui_string(SID_LUT_IMPORT, lang);
            val = ">";
        } else {
            lbl = stock_ui_string(m_9[idx].sid >> 16, lang);
            uint32_t st = cm_row_state(idx);
            val = stock_ui_string(st == 2u ? SID_CM_FAV : st ? 0x06u : 0x05u, lang);
        }
        stock_draw_menu_row(slot, i == cm_scr.sel ? 1u : 0u, 1u, 1u, lbl, val, 0u, 4u, 0u);
    }
    cm_scr.prev = cm_scr.sel;
    stock_osd_commit();
}

uint32_t cm_filter_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)cm_filter_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_CM_FILTER);
    return 0u;
}

uint32_t cm_filter_screen(uint32_t msg, uint32_t arg) {
    if (!cm_scr.n_rows) cm_build_order();
    uint32_t n = cm_scr.n_rows;
    if (msg == 5u && n) {
        if (cm_scr.sel >= n) cm_scr.sel = 0u;
        uint32_t idx = cm_scr.ord[cm_scr.sel];
        if (arg == 1u) {
            if (idx == CM_ORD_IMPORT) {
                lutimp_open();
                return 0u;
            }
            if (!cm_row_enabled(idx)) {
                cm_row_toggle(idx);
                cm_cache_drop();
            }
            if (m_9[idx].set) m_9[idx].set(m_9[idx].value);
            stock_screen_post(3u, 0u);
        } else if (arg == 0x20u || arg == 0x40u) {
            if (idx == CM_ORD_IMPORT) return 0u;
            if (cm_row_step(idx, arg == 0x40u ? 1 : -1) && stock_get_cm() == m_9[idx].value && m_9[idx].set)
                m_9[idx].set(3u);
            cm_filter_draw(1u);
        } else if (arg == 2u) {
            cm_scr.sel = cm_scr.sel ? (uint16_t)(cm_scr.sel - 1u) : (uint16_t)(n - 1u);
            cm_filter_draw(0u);
        } else if (arg == 3u) {
            cm_scr.sel = (uint16_t)(cm_scr.sel + 1u);
            if (cm_scr.sel >= n) cm_scr.sel = 0u;
            cm_filter_draw(0u);
        } else if (arg == 4u || arg == 5u) {
            if (idx == CM_ORD_IMPORT) {
                if (arg == 5u) lutimp_open();
                return 0u;
            }
            uint8_t *f = cm_fav_buf();
            int32_t pos = fav_pos(f, m_9[idx].value);
            uint32_t nf = fav_count(f);
            if (pos >= 0) {
                uint32_t k = (uint32_t)pos;
                uint32_t t = arg == 4u ? (k ? k - 1u : 0u) : (k + 1u < nf ? k + 1u : nf - 1u);
                if (t != k) {
                    uint8_t tmp = f[k];
                    f[k] = f[t];
                    f[t] = tmp;
                    cm_cache_drop();
                }
                cm_build_order();
                cm_scr.sel = (uint16_t)(1u + t);
                cm_scr.full = 1u;
                cm_filter_draw(0u);
            } else if (arg == 4u) {
                cm_scr.sel = cm_scr.sel >= 6u ? (uint16_t)(cm_scr.sel - 6u) : 0u;
                cm_filter_draw(0u);
            } else {
                cm_scr.sel = cm_scr.sel + 6u < n ? (uint16_t)(cm_scr.sel + 6u) : (uint16_t)(n - 1u);
                cm_filter_draw(0u);
            }
        } else {
            sub_nav_exit(arg);
        }
    } else if (msg == 4u && arg <= 3u) {
        cm_build_order();
        if (arg <= 1u) cm_focus_active();
        cm_scr.full = 1u;
        cm_filter_draw(0u);
    }
    return 0u;
}
