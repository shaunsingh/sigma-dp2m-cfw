// reusable submenu engine with per-screen cursor preservation (supports nested 0x22 -> 0x27) & color mode filter (0x29)
#include "dp2m.h"
#include "catalog.h"

#define SUB_SLOTS 7u /* 0=focus, 1=overlays, 2=lens_shutter, 3=iq, 4=fbrk, 5=ael_custom, 6=other */
#define SUB_MAGIC 0x53554231u /* "SUB1" */

struct sub_state {
    uint16_t full_redraw;
    uint16_t in_picker;
    uint16_t sel_row;
    uint16_t prev_sel;
    uint16_t top;
    uint16_t picker_cnt;
    uint16_t picker_sel;
    uint16_t menu_id;
    uint16_t title_sid;
    uint16_t n_rows;
    const struct menu_row *picker_tbl;
};

static volatile uint32_t sub_magic;
static struct sub_state sub_states[SUB_SLOTS];

static struct {
    uint16_t full_redraw;
    uint16_t sel;
    uint16_t prev_sel;
    uint16_t top;
    uint16_t n_rows;
} cm_scr;

static void sub_ensure(void) {
    if (sub_magic != SUB_MAGIC) {
        memset(sub_states, 0, sizeof sub_states);
        memset(&cm_scr, 0, sizeof cm_scr);
        sub_magic = SUB_MAGIC;
    }
}

void submenu_boot_reset(void) {
    memset(sub_states, 0, sizeof sub_states);
    memset(&cm_scr, 0, sizeof cm_scr);
    sub_magic = SUB_MAGIC;
}

static void sub_draw_picker(struct sub_state *st) {
    const struct menu_row *tbl = stock_get_menu_table(st->menu_id);
    uint32_t lang = stock_get_lang();
    uint32_t row = st->sel_row;
    uint32_t slot = row >= st->top ? (row - st->top) : 0u;
    const char *lbl = stock_ui_string(tbl[row].sid >> 16, lang);
    const char *val = stock_menu_val_str(tbl, row);
    uint32_t icon = stock_menu_pk_icon(tbl, row);
    stock_draw_menu_row(slot, 1u, 1u, 1u, lbl, val, icon, 4u, 1u);
    stock_draw_picker(st->picker_tbl, slot, st->picker_sel, 4u);
    stock_osd_commit();
}

static void sub_draw_list(struct sub_state *st) {
    uint32_t lang = stock_get_lang();
    uint32_t top = st->top;
    if (st->sel_row < top) top = st->sel_row;
    else if (st->sel_row >= top + 6u) top = st->sel_row - 5u;
    if (st->n_rows <= 6u) top = 0u;
    else if (top > (uint32_t)st->n_rows - 6u) top = (uint32_t)st->n_rows - 6u;
    uint32_t full = (st->full_redraw == 1u) || (top != st->top);
    st->top = (uint16_t)top;
    if (full) {
        stock_osd_clear_bg(0x98u);
        stock_draw_title_bar(stock_ui_string(st->title_sid, lang), 0x24u, 0x25u);
        stock_qs_draw_bar_bg(6u, 0u);
        st->full_redraw = 0u;
    }
    const struct menu_row *tbl = stock_get_menu_table(st->menu_id);
    uint32_t vis = st->n_rows - top;
    if (vis > 6u) vis = 6u;
    for (uint32_t slot = 0u; slot < vis; slot++) {
        uint32_t i = top + slot;
        if (!full && i != st->sel_row && i != st->prev_sel) continue;
        const char *lbl = stock_ui_string(tbl[i].sid >> 16, lang);
        const char *val = stock_menu_val_str(tbl, i);
        uint32_t icon = stock_menu_row_icon(tbl, i);
        stock_draw_menu_row(slot, i == st->sel_row ? 1u : 0u, 1u, 1u, lbl, val, icon, 4u, 0u);
    }
    st->prev_sel = st->sel_row;
    stock_osd_commit();
}

static __attribute__((noinline)) void sub_nav_exit(uint32_t ev) {
    if (ev == 6u) {
        stock_screen_post(3u, 0u);
    } else if (ev == 9u) {
        stock_screen_post(2u, SCREEN_LV);
        stock_screen_post(1u, SCREEN_QS);
    } else if (ev == 10u) {
        stock_screen_post(2u, SCREEN_LV);
        stock_open_play();
    } else if (ev == 12u) {
        if (stock_get_expo_mode() == 8u) stock_movie_exit();
        else { stock_screen_post(2u, SCREEN_LV); stock_lv_goto(); }
    }
}

static void sub_key(struct sub_state *st, uint32_t ev) {
    if (st->sel_row >= st->n_rows) st->sel_row = 0u;
    if (ev == 1u || ev == 5u) {
        if (st->in_picker == 1u) {
            const struct menu_row *e = &st->picker_tbl[st->picker_sel];
            uint32_t has_extra = e->extra != 0;
            if (e->set) e->set(e->value);
            if (e->extra) e->extra();
            st->full_redraw = 1u;
            st->in_picker = 0u;
            if (!has_extra) sub_draw_list(st);
        } else {
            const struct menu_row *tbl = stock_get_menu_table(st->menu_id);
            if (tbl[st->sel_row].extra) {
                tbl[st->sel_row].extra();
                return;
            }
            const struct menu_row *ptbl = stock_get_menu_table(tbl[st->sel_row].id & 0xFFFFu);
            uint32_t cnt = ptbl ? stock_menu_count(ptbl) : 0u;
            if (!cnt) return;
            int32_t cur = stock_menu_cur_idx(ptbl);
            if (cur < 0 || (uint32_t)cur >= cnt) cur = 0;
            st->picker_tbl = ptbl;
            st->picker_cnt = (uint16_t)cnt;
            st->picker_sel = (uint16_t)cur;
            st->in_picker = 1u;
            sub_draw_picker(st);
        }
    } else if (ev == 2u) {
        if (st->in_picker == 1u) {
            st->picker_sel = st->picker_sel ? (uint16_t)(st->picker_sel - 1u)
                                            : (uint16_t)(st->picker_cnt - 1u);
            sub_draw_picker(st);
        } else {
            st->sel_row = st->sel_row ? (uint16_t)(st->sel_row - 1u)
                                      : (uint16_t)(st->n_rows - 1u);
            sub_draw_list(st);
        }
    } else if (ev == 3u) {
        if (st->in_picker == 1u) {
            st->picker_sel = (uint16_t)(st->picker_sel + 1u);
            if (st->picker_sel >= st->picker_cnt) st->picker_sel = 0u;
            sub_draw_picker(st);
        } else {
            st->sel_row = (uint16_t)(st->sel_row + 1u);
            if (st->sel_row >= st->n_rows) st->sel_row = 0u;
            sub_draw_list(st);
        }
    } else if (ev == 4u || (ev == 6u && st->in_picker == 1u)) {
        if (st->in_picker == 1u) {
            st->full_redraw = 1u;
            st->in_picker = 0u;
            sub_draw_list(st);
        }
    } else {
        sub_nav_exit(ev);
    }
}

static uint32_t sub_screen(uint32_t slot, uint32_t msg, uint32_t arg, uint32_t menu_id, uint32_t title_sid, uint32_t n_rows) {
    sub_ensure();
    struct sub_state *st = &sub_states[slot];
    st->menu_id = (uint16_t)menu_id;
    st->title_sid = (uint16_t)title_sid;
    st->n_rows = (uint16_t)n_rows;
    if (msg == 5u) {
        sub_key(st, arg);
    } else if (msg == 4u) {
        if (arg == 0u || arg == 1u) {
            st->full_redraw = 1u;
            st->in_picker = 0u;
            st->sel_row = 0u;
            st->top = 0u;
            sub_draw_list(st);
        } else if (arg == 2u || arg == 3u) {
            st->full_redraw = 1u;
            if (st->in_picker == 1u && st->picker_tbl) sub_draw_picker(st);
            else sub_draw_list(st);
        }
    }
    return 0u;
}

#define SUB_SCREEN_DEF(open_fn, scr_fn, scr_id, slot, menu_id, title_sid, n_rows) \
    uint32_t scr_fn(uint32_t msg, uint32_t arg) {                                 \
        return sub_screen(slot, msg, arg, menu_id, title_sid, n_rows);            \
    }                                                                             \
    uint32_t open_fn(void) {                                                      \
        volatile uint32_t keep = (uint32_t)(uintptr_t)scr_fn;                     \
        (void)keep;                                                               \
        stock_screen_post(1u, scr_id);                                            \
        return 0u;                                                                \
    }

SUB_SCREEN_DEF(focus_screen_open,        focus_screen,        SCREEN_FOCUSING,     0u, MENU_FOCUSING,     SID_FOCUSING,     DP2M_FOCUS_ROWS)
SUB_SCREEN_DEF(overlay_screen_open,      overlay_screen,      SCREEN_LV_OVERLAYS,  1u, MENU_LV_OVERLAYS,  SID_LV_OVERLAYS,  DP2M_LV_ROWS)
SUB_SCREEN_DEF(lens_shutter_screen_open, lens_shutter_screen, SCREEN_LENS_SHUTTER, 2u, MENU_LENS_SHUTTER, SID_LENS_SHUTTER, DP2M_LS_ROWS)
SUB_SCREEN_DEF(iq_screen_open,           iq_screen,           SCREEN_IQ_PIPE,      3u, MENU_IQ_PIPE,      SID_IQ_PIPE,      DP2M_IQ_ROWS)
SUB_SCREEN_DEF(fbrk_screen_open,         fbrk_screen,         SCREEN_FBRK,         4u, MENU_FBRK,         SID_FBRK,         DP2M_FBRK_ROWS)
SUB_SCREEN_DEF(ael_custom_screen_open,   ael_custom_screen,   SCREEN_AEL_CUSTOM,   5u, MENU_AEL_CUSTOM,   SID_AEL_CUSTOM,   DP2M_AEL_ROWS)
SUB_SCREEN_DEF(other_screen_open,        other_screen,        SCREEN_OTHER,        6u, MENU_OTHER,        SID_OTHER,        DP2M_OTHER_ROWS)

// color modes visibility toggle screen (screen 0x29)
static void cm_filter_draw(uint32_t force_cur) {
    uint32_t n = cm_scr.n_rows;
    if (!n) return;
    if (cm_scr.sel >= n) cm_scr.sel = 0u;
    uint32_t top = cm_scr.top;
    if (cm_scr.sel < top) top = cm_scr.sel;
    else if (cm_scr.sel >= top + 6u) top = cm_scr.sel - 5u;
    if (n <= 6u) top = 0u;
    else if (top > n - 6u) top = n - 6u;
    uint32_t full = (cm_scr.full_redraw == 1u) || (top != cm_scr.top);
    cm_scr.top = (uint16_t)top;
    uint32_t lang = stock_get_lang();
    if (full) {
        stock_osd_clear_bg(0x98u);
        stock_draw_title_bar(stock_ui_string(SID_CM_FILTER, lang), 0x24u, 0x25u);
        stock_qs_draw_bar_bg(6u, 0u);
        cm_scr.full_redraw = 0u;
    }
    uint32_t vis = n - top;
    if (vis > 6u) vis = 6u;
    for (uint32_t slot = 0u; slot < vis; slot++) {
        uint32_t i = top + slot;
        if (!full && !(force_cur && i == cm_scr.sel) && i != cm_scr.sel && i != cm_scr.prev_sel) continue;
        const char *lbl = stock_ui_string(m_9[i].sid >> 16, lang);
        const char *val = stock_ui_string(cm_row_enabled(i) ? 0x06u : 0x05u, lang);
        stock_draw_menu_row(slot, i == cm_scr.sel ? 1u : 0u, m_9[i].value != 3u ? 1u : 0u, 1u, lbl, val, 0u, 4u, 0u);
    }
    cm_scr.prev_sel = cm_scr.sel;
    stock_osd_commit();
}

uint32_t cm_filter_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)cm_filter_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_CM_FILTER);
    return 0u;
}

uint32_t cm_filter_screen(uint32_t msg, uint32_t arg) {
    sub_ensure();
    uint32_t n = 0u;
    while (n < 63u && (m_9[n].id || m_9[n].flags || m_9[n].sid)) n++;
    cm_scr.n_rows = (uint16_t)n;
    if (msg == 5u && n) {
        if (cm_scr.sel >= n) cm_scr.sel = 0u;
        if (arg == 1u || arg == 5u) {
            uint32_t idx = cm_scr.sel;
            if (m_9[idx].value != 3u) {
                uint32_t was_on = cm_row_enabled(idx);
                cm_row_toggle(idx);
                if (was_on && stock_get_cm() == m_9[idx].value && m_9[idx].set)
                    m_9[idx].set(3u);
                cm_filter_draw(1u);
            }
        } else if (arg == 2u) {
            cm_scr.sel = cm_scr.sel ? (uint16_t)(cm_scr.sel - 1u) : (uint16_t)(n - 1u);
            cm_filter_draw(0u);
        } else if (arg == 3u) {
            cm_scr.sel = (uint16_t)(cm_scr.sel + 1u);
            if (cm_scr.sel >= n) cm_scr.sel = 0u;
            cm_filter_draw(0u);
        } else if (arg == 4u) {
            cm_scr.sel = cm_scr.sel >= 6u ? (uint16_t)(cm_scr.sel - 6u) : 0u;
            cm_filter_draw(0u);
        } else {
            sub_nav_exit(arg);
        }
    } else if (msg == 4u) {
        if (arg == 0u || arg == 1u) {
            cm_scr.sel = 0u;
            cm_scr.prev_sel = 0u;
            cm_scr.top = 0u;
        }
        if (arg <= 3u) {
            cm_scr.full_redraw = 1u;
            cm_filter_draw(0u);
        }
    }
    return 0u;
}
