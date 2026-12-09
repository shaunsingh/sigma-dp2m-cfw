// favorite color modes: Setup P1 > Color Modes (0x29) cycles On -> Favorite -> Off per mode; favorites lead the
// Color Mode menu in their saved order, and while at least one exists the QS & AEL Hold + Dial cycle only them
// (+ the current mode); Setup P4 > Other Settings > Favorite Color Modes (screen 0x2B) reorders or removes them
#include "dp2m.h"
#include "catalog.h"

#define CM_CACHE_MAGIC 0x434D4332u /* "CMC2" */
/* split by free space: menu table in CODE beside menu_lookup, row lookups in EOS, Color Modes edits in APPLET,
 * the Favorites screen in MCAS (opener in X3F) */
#define CMF_CODE   __attribute__((section(".code_text.cmfav"), noinline))
#define CMF_EOS    __attribute__((section(".eos_text.cmfav"), noinline))
#define CMF_APPLET __attribute__((section(".applet.text.cmfav"), noinline))
#define CMF_X3F    __attribute__((section(".x3f_text.cmfav"), noinline))

enum { FV_LIST, FV_PICK, FV_MOVE };

static struct {
    volatile uint32_t magic;
    uint32_t key[4]; /* mask lo, mask hi, current mode, QS / LV favorites-only */
    struct menu_row rows[64];
} cm_cache;

static struct {
    uint16_t sel, prev, top, full, mode, pick;
} fv;

/* the stock picker needs a stock row id & reads the current value through row.get: none is "current" */
CMF_X3F static uint32_t fv_act_get(void) {
    return 0xFFu;
}

static const struct menu_row fv_act[3] = {
    { DP2M_VALUE_ROW_ID, DP2M_VALUE_ROW_FLAGS, 0u, (uint32_t)SID_FAV_MOVE << 16, 0u, fv_act_get, 0, 0 },
    { DP2M_VALUE_ROW_ID, DP2M_VALUE_ROW_FLAGS, 0u, (uint32_t)SID_FAV_DEL << 16, 1u, fv_act_get, 0, 0 },
};

CMF_EOS void cm_cache_drop(void) {
    cm_cache.magic = 0u;
}

CMF_EOS static uint32_t cm_rows(void) {
    uint32_t n = 0u;
    while (n < 63u && (m_9[n].id || m_9[n].flags || m_9[n].sid)) n++;
    return n;
}

CMF_EOS static int32_t cm_row_of(uint32_t v) {
    for (uint32_t i = 0u, n = cm_rows(); i < n; i++)
        if (m_9[i].value == v) return (int32_t)i;
    return -1;
}

CMF_EOS static int32_t fav_pos(const uint8_t *f, uint32_t v) {
    for (uint32_t k = 0u; k < CM_FAV_MAX && f[k]; k++)
        if (f[k] == v) return (int32_t)k;
    return -1;
}

CMF_APPLET static uint32_t fav_count(const uint8_t *f) {
    uint32_t k = 0u;
    while (k < CM_FAV_MAX && f[k]) k++;
    return k;
}

CMF_APPLET static void fav_del(uint8_t *f, uint32_t k) {
    for (; k + 1u < CM_FAV_MAX; k++) f[k] = f[k + 1u];
    f[CM_FAV_MAX - 1u] = 0u;
    cm_cache_drop();
}

// Color Mode menu 0x09: favorites in saved order, then the visible rows (Standard & the current mode always);
// on QS & LV (AEL Hold + Dial) with favorites: only them + the current mode, appended last so a step off it
// keeps the favorites' indices
CMF_CODE const struct menu_row *cm_filtered_table(void) {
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

// boot (NOR load; ui_boot_reset drops the menu cache): keep visible, distinct color modes of m_9 in order
CMF_APPLET void cm_fav_sanitize(void) {
    uint8_t *f = cm_fav_buf();
    uint32_t n = 0u;
    for (uint32_t k = 0u; k < CM_FAV_MAX && f[k]; k++) {
        int32_t r = cm_row_of(f[k]);
        if (r >= 0 && cm_row_enabled((uint32_t)r) && fav_pos(f, f[k]) == (int32_t)k) f[n++] = f[k];
    }
    memset(f + n, 0, CM_FAV_MAX - n);
}

// Color Modes value: 0 Off (hidden), 1 On, 2 Favorite
CMF_APPLET uint32_t cm_row_state(uint32_t idx) {
    if (!cm_row_enabled(idx)) return 0u;
    return fav_pos(cm_fav_list(), m_9[idx].value) >= 0 ? 2u : 1u;
}

// OK on a Color Modes row: On -> Favorite -> Off -> On (Standard On <-> Favorite; full list skips Favorite);
// returns 1 when the mode just got hidden
CMF_APPLET uint32_t cm_row_cycle(uint32_t idx) {
    uint8_t *f = cm_fav_buf();
    uint32_t v = m_9[idx].value;
    int32_t k = fav_pos(f, v);
    cm_cache_drop();
    if (k >= 0) {
        fav_del(f, (uint32_t)k);
    } else if (!cm_row_enabled(idx)) {
        cm_row_toggle(idx);
        return 0u;
    } else {
        uint32_t n = fav_count(f);
        if (n < CM_FAV_MAX) {
            f[n] = (uint8_t)v;
            return 0u;
        }
    }
    if (v == 3u) return 0u;
    cm_row_toggle(idx);
    return 1u;
}

static void fv_draw(void) {
    uint32_t lang = stock_get_lang();
    const uint8_t *f = cm_fav_list();
    uint32_t n = fav_count(f);
    if (fv.sel >= n) fv.sel = (uint16_t)(n ? n - 1u : 0u);
    uint32_t top = fv.top;
    if (fv.sel < top) top = fv.sel;
    else if (fv.sel >= top + 6u) top = fv.sel - 5u;
    uint32_t full = fv.full || top != fv.top || !n;
    fv.top = (uint16_t)top;
    if (full) {
        li_frame(lang, SID_FAVS, n && fv.mode != FV_MOVE ? 6u : 0u);
        if (!n || fv.mode == FV_MOVE) li_ok_guide(lang);
        fv.full = 0u;
    }
    if (!n) {
        li_text(lang, stock_ui_string(SID_FAV_NONE, lang), 200u);
        li_text(lang, stock_ui_string(SID_FAV_HINT, lang), 240u);
    } else {
        for (uint32_t slot = 0u, i = top; slot < 6u && i < n; slot++, i++) {
            if (!full && i != fv.sel && i != fv.prev) continue;
            int32_t r = cm_row_of(f[i]);
            uint32_t on = fv.mode != FV_LIST && i == fv.sel;
            const char *val = on && fv.mode == FV_MOVE ? stock_ui_string(SID_FAV_MOVE, lang) : "";
            stock_draw_menu_row(slot, i == fv.sel, 1u, 1u, r < 0 ? "" : stock_ui_string(m_9[r].sid >> 16, lang),
                                val, 0u, 4u, on);
        }
        fv.prev = fv.sel;
        if (fv.mode == FV_PICK) stock_draw_picker(fv_act, fv.sel - top, fv.pick, 4u);
    }
    stock_osd_commit();
}

// list: OK -> [Move, Remove]; Move: Up/Down carry the mode, any other D-pad key / OK / MENU drops it
static void fv_key(uint32_t ev) {
    uint8_t *f = cm_fav_buf();
    uint32_t n = fav_count(f), s = fv.sel;
    if (!n) {
        sub_nav_exit(ev <= 6u ? 6u : ev);
        return;
    }
    if (fv.mode == FV_MOVE && (ev == 2u || ev == 3u)) {
        uint32_t t = ev == 2u ? s - 1u : s + 1u;
        if (t >= n) return;
        uint8_t v = f[s];
        f[s] = f[t];
        f[t] = v;
        fv.sel = (uint16_t)t;
        cm_cache_drop();
    } else if (fv.mode == FV_MOVE && ev <= 6u) {
        fv.mode = FV_LIST;
        fv.full = 1u;
    } else if (ev == 1u || ev == 5u) {
        if (fv.mode == FV_LIST) {
            fv.mode = FV_PICK;
            fv.pick = 0u;
        } else {
            if (fv.pick) fav_del(f, s);
            fv.mode = fv.pick ? FV_LIST : FV_MOVE;
            fv.full = 1u;
        }
    } else if (ev == 2u || ev == 3u) {
        if (fv.mode == FV_PICK) fv.pick ^= 1u;
        else fv.sel = (uint16_t)(ev == 2u ? (s ? s - 1u : n - 1u) : (s + 1u < n ? s + 1u : 0u));
    } else if (ev == 4u || ev == 6u) {
        if (fv.mode == FV_LIST) {
            if (ev == 6u) sub_nav_exit(ev);
            return;
        }
        fv.mode = FV_LIST;
        fv.full = 1u;
    } else {
        sub_nav_exit(ev);
        return;
    }
    fv_draw();
}

CMF_X3F uint32_t cm_fav_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)cm_fav_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_CM_FAV);
    return 0u;
}

uint32_t cm_fav_screen(uint32_t msg, uint32_t arg) {
    if (msg == 5u) {
        fv_key(arg);
    } else if (msg == 4u && arg <= 3u) {
        if (arg <= 1u) {
            fv.sel = fv.prev = fv.top = 0u;
            fv.mode = FV_LIST;
        }
        fv.full = 1u;
        fv_draw();
    }
    return 0u;
}
