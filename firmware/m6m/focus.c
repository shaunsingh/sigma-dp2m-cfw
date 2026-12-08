#include "dp2m.h"
#include "catalog.h"

#define FOCUS_ROWS   8u
#define OVERLAY_ROWS 6u
#define MCAS_TEXT    __attribute__((section(".lv_mcas")))

/* nvram bitfields packed into global NV_PEAKCOL (+0x08, <=0xBF), NV_PEAKSENS (+0x0D, <=0x7F), NV_ZEBRALVL (+0x0E, <=0xBF) */
static MCAS_TEXT __attribute__((noinline)) uint32_t focus_nv_get(uint32_t addr, uint32_t hi, uint32_t shift, uint32_t mask) {
    uint32_t b = REG8(addr);
    return b <= hi ? ((b >> shift) & mask) : 0u;
}

static MCAS_TEXT __attribute__((noinline)) void focus_nv_set(uint32_t addr, uint32_t hi, uint32_t shift, uint32_t mask, uint32_t v) {
    uint32_t b = REG8(addr);
    if (b > hi) b = 0u;
    REG8(addr) = (uint8_t)((b & ~(mask << shift)) | ((v & mask) << shift));
}

uint32_t nv_get_focus_ring(void) { return focus_nv_get(NV_PEAKCOL, 0xBFu, 2u, 3u); }
void nv_set_focus_ring(uint32_t v) { focus_nv_set(NV_PEAKCOL, 0xBFu, 2u, 3u, v); }
uint32_t nv_get_peak_mf_only(void) { return focus_nv_get(NV_PEAKCOL, 0xBFu, 4u, 1u); }
void nv_set_peak_mf_only(uint32_t v) { focus_nv_set(NV_PEAKCOL, 0xBFu, 4u, 1u, v); }
uint32_t nv_get_mf_dof(void) { return focus_nv_get(NV_PEAKCOL, 0xBFu, 5u, 1u); }
void nv_set_mf_dof(uint32_t v) { focus_nv_set(NV_PEAKCOL, 0xBFu, 5u, 1u, v); }
MCAS_TEXT uint32_t nv_get_center_mark(void) { return focus_nv_get(NV_PEAKCOL, 0xBFu, 6u, 3u); }
MCAS_TEXT void nv_set_center_mark(uint32_t v) { focus_nv_set(NV_PEAKCOL, 0xBFu, 6u, 3u, v <= 2u ? v : 0u); }

uint32_t nv_get_mf_enlarge(void) {
    uint32_t v = focus_nv_get(NV_PEAKSENS, 0x7Fu, 2u, 7u);
    return v <= 4u ? v : 0u;
}

void nv_set_mf_enlarge(uint32_t v) {
    focus_nv_set(NV_PEAKSENS, 0x7Fu, 2u, 7u, v <= 4u ? v : 0u);
}

uint32_t nv_get_af_priority(void) { return focus_nv_get(NV_PEAKSENS, 0x7Fu, 5u, 1u); }
void nv_set_af_priority(uint32_t v) { focus_nv_set(NV_PEAKSENS, 0x7Fu, 5u, 1u, v); }
MCAS_TEXT uint32_t nv_get_lcd_wake(void) { return focus_nv_get(NV_PEAKSENS, 0x7Fu, 6u, 1u); }
MCAS_TEXT void nv_set_lcd_wake(uint32_t v) { focus_nv_set(NV_PEAKSENS, 0x7Fu, 6u, 1u, v); }
uint32_t nv_get_zebra_col(void) { return focus_nv_get(NV_ZEBRALVL, 0xBFu, 3u, 3u); }
void nv_set_zebra_col(uint32_t v) { focus_nv_set(NV_ZEBRALVL, 0xBFu, 3u, 3u, v); }
uint32_t nv_get_outer_frame(void) { return focus_nv_get(NV_ZEBRALVL, 0xBFu, 5u, 1u); }
void nv_set_outer_frame(uint32_t v) { focus_nv_set(NV_ZEBRALVL, 0xBFu, 5u, 1u, v); }
MCAS_TEXT uint32_t nv_get_usb_mode(void) { uint32_t v = focus_nv_get(NV_ZEBRALVL, 0xBFu, 6u, 3u); return v <= 2u ? v : 0u; }
MCAS_TEXT void nv_set_usb_mode(uint32_t v) { focus_nv_set(NV_ZEBRALVL, 0xBFu, 6u, 3u, v <= 2u ? v : 0u); }

/* suppress 3s temporary wake on S1/shutter, dial, focus ring & D-pad in DISP Mode 3 while DISP/MENU/PLAY/QS wake immediately */
MCAS_TEXT void lcd_wake_hook(void) {
    if (nv_get_lcd_wake() && stock_ui_screen_id() == SCREEN_LV && stock_lv_disp_get() == 3u)
        return;
    stock_temp_mode_wake_3s();
}
HOOK_CALL(M_TEMP_WAKE_RING_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_DIAL1_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_DIAL2_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_S1_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_KEY_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);

/* shared submenu engine for Focus Settings (Screen 0x22) and Live View (Screen 0x23) */
static struct {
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
} sub_scr;

static struct {
    uint16_t full_redraw;
    uint16_t sel;
    uint16_t prev_sel;
    uint16_t top;
    uint16_t n_rows;
} cm_scr;

static volatile uint8_t g_auto_enlarged;
static volatile uint16_t g_idle_ticks;
static volatile uint8_t g_snap_ctx;
static volatile uint8_t g_snap_fired;

void focus_boot_reset(void) {
    memset(&sub_scr, 0, sizeof sub_scr);
    memset(&cm_scr, 0, sizeof cm_scr);
    g_auto_enlarged = 0u;
    g_idle_ticks = 0u;
    g_snap_ctx = 0u;
    g_snap_fired = 0u;
}

uint32_t focus_screen(uint32_t msg, uint32_t arg);
uint32_t overlay_screen(uint32_t msg, uint32_t arg);
uint32_t display_screen(uint32_t msg, uint32_t arg);
uint32_t lens_shutter_screen(uint32_t msg, uint32_t arg);

uint32_t focus_screen_open(void) {
    /* keep focus_screen alive under --gc-sections */
    volatile uint32_t keep = (uint32_t)(uintptr_t)focus_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_FOCUSING);
    return 0u;
}

uint32_t overlay_screen_open(void) {
    /* keep overlay_screen alive under --gc-sections */
    volatile uint32_t keep = (uint32_t)(uintptr_t)overlay_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_LV_OVERLAYS);
    return 0u;
}

static void sub_draw_picker(void) {
    const struct menu_row *tbl = stock_get_menu_table(sub_scr.menu_id);
    uint32_t lang = stock_get_lang();
    uint32_t row = sub_scr.sel_row;
    uint32_t slot = row >= sub_scr.top ? (row - sub_scr.top) : 0u;
    const char *lbl = stock_ui_string(tbl[row].sid >> 16, lang);
    const char *val = stock_menu_val_str(tbl, row);
    uint32_t icon = stock_menu_pk_icon(tbl, row);
    stock_draw_menu_row(slot, 1u, 1u, 1u, lbl, val, icon, 4u, 1u);
    stock_draw_picker(sub_scr.picker_tbl, slot, sub_scr.picker_sel, 4u);
    stock_osd_commit();
}

static void sub_draw_list(void) {
    uint32_t lang = stock_get_lang();
    uint32_t top = sub_scr.sel_row >= 6u ? (uint32_t)(sub_scr.sel_row - 5u) : 0u;
    uint32_t full = (sub_scr.full_redraw == 1u) || (top != sub_scr.top);
    sub_scr.top = (uint16_t)top;
    if (full) {
        stock_osd_clear_bg(0x98u);
        stock_draw_title_bar(stock_ui_string(sub_scr.title_sid, lang), 0x24u, 0x25u);
        stock_qs_draw_bar_bg(6u, 0u);
        sub_scr.full_redraw = 0u;
    }
    const struct menu_row *tbl = stock_get_menu_table(sub_scr.menu_id);
    uint32_t vis = sub_scr.n_rows - top;
    if (vis > 6u) vis = 6u;
    for (uint32_t slot = 0u; slot < vis; slot++) {
        uint32_t i = top + slot;
        if (!full && i != sub_scr.sel_row && i != sub_scr.prev_sel) continue;
        const char *lbl = stock_ui_string(tbl[i].sid >> 16, lang);
        const char *val = stock_menu_val_str(tbl, i);
        uint32_t icon = stock_menu_row_icon(tbl, i);
        stock_draw_menu_row(slot, i == sub_scr.sel_row ? 1u : 0u, 1u, 1u, lbl, val, icon, 4u, 0u);
    }
    sub_scr.prev_sel = sub_scr.sel_row;
    stock_osd_commit();
}

static void sub_commit(void) {
    const struct menu_row *e = &sub_scr.picker_tbl[sub_scr.picker_sel];
    if (e->set) e->set(e->value);
    if (e->extra) e->extra();
}

static __attribute__((section(".code_text"), noinline, minsize)) void sub_nav_exit(uint32_t ev) {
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

static void sub_key(uint32_t ev) {
    if (sub_scr.sel_row >= sub_scr.n_rows) sub_scr.sel_row = 0u;
    if (ev == 1u || ev == 5u) {
        if (sub_scr.in_picker == 1u) {
            uint32_t has_extra = sub_scr.picker_tbl[sub_scr.picker_sel].extra != 0;
            sub_commit();
            sub_scr.full_redraw = 1u;
            sub_scr.in_picker = 0u;
            if (!has_extra) sub_draw_list();
        } else {
            const struct menu_row *tbl = stock_get_menu_table(sub_scr.menu_id);
            if (tbl[sub_scr.sel_row].extra) {
                tbl[sub_scr.sel_row].extra();
                return;
            }
            const struct menu_row *ptbl = stock_get_menu_table(tbl[sub_scr.sel_row].id & 0xFFFFu);
            uint32_t cnt = ptbl ? stock_menu_count(ptbl) : 0u;
            if (!cnt) return;
            int32_t cur = stock_menu_cur_idx(ptbl);
            if (cur < 0 || (uint32_t)cur >= cnt) cur = 0;
            sub_scr.picker_tbl = ptbl;
            sub_scr.picker_cnt = (uint16_t)cnt;
            sub_scr.picker_sel = (uint16_t)cur;
            sub_scr.in_picker = 1u;
            sub_draw_picker();
        }
    } else if (ev == 2u) {
        if (sub_scr.in_picker == 1u) {
            sub_scr.picker_sel = sub_scr.picker_sel ? (uint16_t)(sub_scr.picker_sel - 1u)
                                                    : (uint16_t)(sub_scr.picker_cnt - 1u);
            sub_draw_picker();
        } else {
            sub_scr.sel_row = sub_scr.sel_row ? (uint16_t)(sub_scr.sel_row - 1u)
                                              : (uint16_t)(sub_scr.n_rows - 1u);
            sub_draw_list();
        }
    } else if (ev == 3u) {
        if (sub_scr.in_picker == 1u) {
            sub_scr.picker_sel = (uint16_t)(sub_scr.picker_sel + 1u);
            if (sub_scr.picker_sel >= sub_scr.picker_cnt) sub_scr.picker_sel = 0u;
            sub_draw_picker();
        } else {
            sub_scr.sel_row = (uint16_t)(sub_scr.sel_row + 1u);
            if (sub_scr.sel_row >= sub_scr.n_rows) sub_scr.sel_row = 0u;
            sub_draw_list();
        }
    } else if (ev == 4u || (ev == 6u && sub_scr.in_picker == 1u)) {
        if (sub_scr.in_picker == 1u) {
            sub_scr.full_redraw = 1u;
            sub_scr.in_picker = 0u;
            sub_draw_list();
        }
    } else {
        sub_nav_exit(ev);
    }
}

static uint32_t sub_screen(uint32_t msg, uint32_t arg, uint32_t menu_id, uint32_t title_sid, uint32_t n_rows) {
    sub_scr.menu_id = (uint16_t)menu_id;
    sub_scr.title_sid = (uint16_t)title_sid;
    sub_scr.n_rows = (uint16_t)n_rows;
    if (msg == 5u) {
        sub_key(arg);
    } else if (msg == 4u) {
        if (arg == 0u || arg == 1u) {
            sub_scr.full_redraw = 1u;
            sub_scr.in_picker = 0u;
            sub_scr.sel_row = 0u;
            sub_scr.top = 0u;
            sub_draw_list();
        } else if (arg == 2u || arg == 3u) {
            sub_scr.full_redraw = 1u;
            if (sub_scr.in_picker == 1u && sub_scr.picker_tbl) sub_draw_picker();
            else sub_draw_list();
        }
    }
    return 0u;
}

uint32_t focus_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_FOCUSING, SID_FOCUSING, FOCUS_ROWS);
}

uint32_t overlay_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_LV_OVERLAYS, SID_LV_OVERLAYS, OVERLAY_ROWS);
}

__attribute__((section(".x3f_text"), minsize))
uint32_t display_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)display_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_DISPLAY);
    return 0u;
}

__attribute__((section(".x3f_text"), minsize))
uint32_t display_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_DISPLAY_POWER, SID_DISPLAY_POWER, 5u);
}

__attribute__((section(".x3f_text"), minsize))
uint32_t lens_shutter_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)lens_shutter_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_LENS_SHUTTER);
    return 0u;
}

__attribute__((section(".x3f_text"), minsize))
uint32_t lens_shutter_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_LENS_SHUTTER, SID_LENS_SHUTTER, 7u);
}

__attribute__((section(".x3f_text"), minsize))
uint32_t iq_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)iq_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_IQ_PIPE);
    return 0u;
}

__attribute__((section(".x3f_text"), minsize))
uint32_t iq_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_IQ_PIPE, SID_IQ_PIPE, DP2M_IQ_ROWS);
}

__attribute__((section(".code_text"), minsize))
uint32_t fbrk_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)fbrk_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_FBRK);
    return 0u;
}

__attribute__((section(".code_text"), minsize))
uint32_t fbrk_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_FBRK, SID_FBRK, 5u);
}

__attribute__((section(".code_text"), minsize))
uint32_t ael_custom_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)ael_custom_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_AEL_CUSTOM);
    return 0u;
}

__attribute__((section(".code_text"), minsize))
uint32_t ael_custom_screen(uint32_t msg, uint32_t arg) {
    return sub_screen(msg, arg, MENU_AEL_CUSTOM, SID_AEL_CUSTOM, 2u);
}

/* Color Modes visibility toggle screen (Screen 0x29): enable/disable individual Color Modes */
static __attribute__((section(".code_text"), minsize)) void cm_filter_draw(uint32_t force_cur) {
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

__attribute__((section(".code_text"), minsize))
uint32_t cm_filter_screen_open(void) {
    volatile uint32_t keep = (uint32_t)(uintptr_t)cm_filter_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_CM_FILTER);
    return 0u;
}

__attribute__((section(".exif_text"), minsize))
uint32_t cm_filter_screen(uint32_t msg, uint32_t arg) {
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

/* auto magnification: trigger stock MF loupe only in manual focus (focus_mode == 4), decoupled from 1.35s coil sleep */
uint32_t focus_auto_enlarge_gate(void) {
    if (stock_get_focus_mode() != 4u) return 0u;
    if (nv_get_mf_enlarge() != 0u) {
        g_auto_enlarged = 1u;
        g_idle_ticks = 0u;
        return 1u;
    }
    return stock_s1_half_pressed() == 1u ? 1u : 0u;
}
HOOK_CALL(M_MF_SPOT_S1_HOOK, focus_auto_enlarge_gate, M_MF_SPOT_S1_OLD);

void focus_mf_idle_ev3_hook(uint32_t ev, uint32_t a1, uint32_t a2, uint32_t a3) {
    if (g_auto_enlarged && nv_get_mf_enlarge() != 0u && REG8(M_MF_SPOT_STATE) == 2u)
        return; /* tick hook owns exact 1s/2s/5s/Hold duration while motor coil still sleeps at 1.35s */
    g_auto_enlarged = 0u;
    g_idle_ticks = 0u;
    stock_mf_spot_post(ev, a1, a2, a3);
}
HOOK_CALL(M_MF_IDLE_EV3_HOOK, focus_mf_idle_ev3_hook, M_MF_SPOT_POST_OLD);

uint32_t focus_mf_tick_hook(int32_t delta) {
    if (REG8(M_MF_SPOT_STATE) != 2u) {
        g_auto_enlarged = 0u;
        g_idle_ticks = 0u;
    } else if (g_auto_enlarged) {
        if (delta != 0) {
            g_idle_ticks = 0u;
        } else {
            uint32_t mode = nv_get_mf_enlarge();
            if (mode >= 1u && mode <= 3u) {
                static const uint16_t lim[4] = { 0u, 33u, 67u, 167u }; /* 1s, 2s, 5s @ 30ms tick */
                if (++g_idle_ticks >= lim[mode]) {
                    g_auto_enlarged = 0u;
                    g_idle_ticks = 0u;
                    stock_mf_spot_post(3u, 2u, 0u, 0u);
                }
            }
        }
    }
    return stock_mf_tick_mode();
}
HOOK_CALL(M_MF_TICK_TOP_HOOK, focus_mf_tick_hook, M_MF_TICK_MODE_OLD);

/* ok (ev2) and s1 half-press down (ev4) immediately exit MF auto-magnification */
void focus_mf_spot_exit_hook(void) {
    if (!g_auto_enlarged) return;
    g_auto_enlarged = 0u;
    g_idle_ticks = 0u;
    stock_mf_spot_st2_ev3();
}
HOOK_WORD(M_MF_SPOT_ST2_EV2, focus_mf_spot_exit_hook, 0x00000000u);
HOOK_WORD(M_MF_SPOT_ST2_EV4, focus_mf_spot_exit_hook, 0x00000000u);

/* linear focus ring: irq-safe drain-delta, pure-MF deadband bypass, linear throw with hard-stop clamp */
uint32_t focus_ring_open_hook(void) {
    *(volatile int32_t *)M_MF_RING_COUNT = 0;
    return stock_mf_ring_open();
}
HOOK_CALL(M_MF_RING_OPEN_HOOK, focus_ring_open_hook, M_MF_RING_OPEN_OLD);

void focus_ring_clear_hook(void) {
    if (nv_get_focus_ring() == 0u) stock_mf_ring_clear();
}
HOOK_CALL(M_MF_RING_CLR_HOOK, focus_ring_clear_hook, M_MF_RING_CLR_OLD);

int32_t focus_ring_drain_count(void) {
    if (nv_get_focus_ring() == 0u) return stock_mf_ring_get();
    uint32_t psr = hw_irq_save();
    int32_t d = *(volatile int32_t *)M_MF_RING_COUNT;
    *(volatile int32_t *)M_MF_RING_COUNT = 0;
    hw_irq_restore(psr);
    return d;
}
HOOK_CALL(M_MF_RING_GET_HOOK, focus_ring_drain_count, M_MF_RING_GET_OLD);

uint32_t focus_deadband_gate(void) {
    if (nv_get_focus_ring() != 0u && stock_get_focus_mode() == 4u) return 0u;
    return stock_mf_afmf_guard();
}
HOOK_CALL(M_MF_DEADBAND_HOOK, focus_deadband_gate, M_MF_AFMF_GUARD_OLD);

void focus_move_mf_hook(int32_t delta) {
    uint32_t mode = nv_get_focus_ring();
    if (mode == 0u) {
        stock_afif_move_mf(delta);
        return;
    }
    if (delta == 0) return;
    static const int32_t k_tbl[4] = { 0, M_FOCUS_K_FAST, M_FOCUS_K_MED, M_FOCUS_K_FINE };
    int32_t pulses = delta * k_tbl[mode];
    int32_t pos = stock_focus_get_pos();
    int32_t lo = M_FOCUS_HARD_NEAR - pos;
    int32_t hi = M_FOCUS_HARD_FAR - pos;
    if (pulses < lo) pulses = lo;
    if (pulses > hi) pulses = hi;
    if (pulses == 0) return;
    uint32_t dir = pulses > 0 ? 1u : 2u;
    uint32_t mag = (uint32_t)(pulses > 0 ? pulses : -pulses);
    stock_afif_move_relative(dir, mag, 1u);
}
HOOK_CALL(M_AFIF_MOVE_MF_HOOK, focus_move_mf_hook, M_AFIF_MOVE_MF_OLD);

/* live numeric MF distance & DoF HUD (widget 0x07, pure 32-bit integer arithmetic) */
static const uint16_t dof_rect[4] = { 100u, 352u, 440u, 28u };

static __attribute__((section(".lv_text.dof_put_u"), noinline)) char *dof_put_u(char *p, uint32_t v) {
    if (v >= 100u) {
        uint32_t q = v / 100u;
        *p++ = (char)('0' + q);
        v -= q * 100u;
        goto d10;
    }
    if (v >= 10u) {
    d10:;
        uint32_t q = v / 10u;
        *p++ = (char)('0' + q);
        v -= q * 10u;
    }
    *p++ = (char)('0' + v);
    return p;
}

static __attribute__((noinline)) char *dof_fmt(char *p, uint32_t mm, uint32_t ft, uint32_t unit) {
    uint32_t t;
    if (ft) {
        t = (mm * 100u + 1524u) / 3048u;
        if (t >= 1000u) {
            p = dof_put_u(p, (t + 5u) / 10u);
            goto done;
        }
    } else if (mm < 10000u) {
        uint32_t c = (mm + 5u) / 10u;
        uint32_t w = c / 100u;
        uint32_t f = c - w * 100u;
        uint32_t d1 = f / 10u;
        p = dof_put_u(p, w);
        *p++ = '.';
        *p++ = (char)('0' + d1);
        *p++ = (char)('0' + (f - d1 * 10u));
        goto done;
    } else {
        t = (mm + 50u) / 100u;
    }
    {
        uint32_t w = t / 10u;
        p = dof_put_u(p, w);
        *p++ = '.';
        *p++ = (char)('0' + (t - w * 10u));
    }
done:
    if (unit) {
        if (ft) { *p++ = 'f'; *p++ = 't'; }
        else *p++ = 'm';
    }
    return p;
}

static char *dof_puts(char *p, const char *s) {
    while (*s) *p++ = *s++;
    return p;
}

__attribute__((section(".code_text.focus_wid07_key_hook"))) uint32_t focus_wid07_key_hook(void) {
    return stock_wid07_key() ^ ((stock_get_lv_av() & 15u) << 24) ^ (nv_get_mf_dof() << 28);
}
HOOK_WORD(M_WID07_KEY_SITE, focus_wid07_key_hook, M_WID07_KEY_OLD);

__attribute__((section(".code_text.focus_wid07_clear_hook"))) void focus_wid07_clear_hook(void) {
    stock_osd_rect(dof_rect, 0u, 0u, 0u);
    stock_wid07_clear();
}
HOOK_WORD(M_WID07_CLR_SITE, focus_wid07_clear_hook, M_WID07_CLR_OLD);

void focus_wid07_draw_hook(void) {
    stock_wid07_mf_bar_draw();
    stock_osd_rect(dof_rect, 0u, 0u, 0u);
    if (nv_get_mf_dof() != 0u) return;
    static const uint8_t f_x10[16] = { 28, 32, 35, 40, 45, 50, 56, 63, 71, 80, 90, 100, 110, 130, 140, 160 };
    uint32_t av = stock_get_lv_av() & 15u;
    uint32_t ft = stock_mf_unit_get() == 1u;
    uint32_t h_mm = (M_FOCAL_MM * M_FOCAL_MM * 10000u) / ((uint32_t)f_x10[av] * 19u);
    int32_t d = focus_dist_mm();
    char buf[32], *p = buf;
    if (d <= 0 || d >= 99900) {
        p = dof_puts(p, "INF [");
        p = dof_fmt(p, h_mm, ft, 1u);
        p = dof_puts(p, "-INF]");
    } else {
        uint32_t d_mm = (uint32_t)d;
        int32_t df = d - (int32_t)M_FOCAL_MM;
        if (df < 1) df = 1;
        uint32_t s = d_mm >= 65536u ? 1u : 0u;
        uint32_t hd = h_mm * (d_mm >> s);
        uint32_t near_mm = hd / ((h_mm + (uint32_t)df) >> s);
        uint32_t far_inf = (uint32_t)df >= h_mm;
        uint32_t far_mm = 0u;
        if (!far_inf) {
            uint32_t f_den = (h_mm - (uint32_t)df) >> s;
            if (!f_den) f_den = 1u;
            far_mm = hd / f_den;
            if (far_mm >= 99900u) far_inf = 1u;
        }
        p = dof_fmt(p, d_mm, ft, 1u);
        p = dof_puts(p, " [");
        p = dof_fmt(p, near_mm, ft, far_inf);
        *p++ = '-';
        if (far_inf) p = dof_puts(p, "INF");
        else p = dof_fmt(p, far_mm, ft, 1u);
        *p++ = ']';
    }
    *p = 0;
    stock_text(0u, buf, -1, 24u, 6u, 1u, 1u, dof_rect, 0x22u, 0u);
}
HOOK_CALL(M_WID07_DRAW_HOOK, focus_wid07_draw_hook, M_WID07_DRAW_OLD);

/* factory-calibrated Full-Press Snap & Dynamic Hyperfocal Snap (Ricoh GR style) */
static __attribute__((section(".focus.text.snap_target_pulse"), noinline)) int32_t snap_target_pulse(uint32_t mode) {
    if (mode == 8u) return 0;
    uint32_t mm;
    if (mode == 7u) {
        static const uint8_t f_x10[16] = { 28, 32, 35, 40, 45, 50, 56, 63, 71, 80, 90, 100, 110, 130, 140, 160 };
        uint32_t av = stock_get_lv_av() & 15u;
        mm = (M_FOCAL_MM * M_FOCAL_MM * 10000u) / ((uint32_t)f_x10[av] * 19u);
        if (mm < 300u) mm = 300u;
        if (mm > 99000u) mm = 99000u;
    } else {
        static const uint16_t dist_mm[6] = { 1000u, 1500u, 2000u, 2500u, 3000u, 5000u };
        mm = dist_mm[mode - 1u];
    }
    int32_t p = focus_mm_to_pulse((int32_t)mm);
    if (p < M_FOCUS_HARD_NEAR + 4) p = M_FOCUS_HARD_NEAR + 4;
    if (p > M_FOCUS_HARD_FAR - 4) p = M_FOCUS_HARD_FAR - 4;
    return p;
}

__attribute__((section(".focus.text.snap_afproc_hook"))) uint32_t snap_afproc_hook(void) {
    g_snap_ctx = 1u;
    g_snap_fired = 0u;
    uint32_t r = stock_afproc();
    g_snap_ctx = 0u;
    return r;
}
HOOK_CALL(M_SNAP_S2_SITE_0, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_1, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_2, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_3, snap_afproc_hook, M_SNAP_AFPROC_OLD);

__attribute__((section(".focus.text.snap_af_start_hook"))) void snap_af_start_hook(void (*cb)(void)) {
    uint32_t mode = nv_get_snap_focus();
    if (g_snap_ctx && mode != 0u && stock_get_focus_mode() != 4u) {
        stock_afif_move_abs(snap_target_pulse(mode), 1u);
        g_snap_fired = 1u;
        if (cb) cb();
        return;
    }
    stock_af_start(cb);
}
HOOK_CALL(M_SNAP_AF_START_HOOK, snap_af_start_hook, M_SNAP_AF_START_OLD);

/* af-s release priority: gate S2 on AF_GetResult()==1 when Focus priority is selected */
__attribute__((section(".code_text.focus_rls_ready_hook"))) uint32_t focus_rls_ready_hook(uint32_t flags) {
    if (!stock_rls_ready(flags)) return 0u;
    uint32_t fb = fbrk_s2_intercept();
    if (fb == 1u) return 0u;
    if (fb == 2u) return 1u;
    if (g_snap_fired) {
        g_snap_fired = 0u;
        return 1u;
    }
    if (nv_get_af_priority() != 1u) return 1u;
    if (flags & 0x20u) return 1u;
    if (stock_get_focus_mode() == 4u) return 1u;
    return stock_af_get_result() == 1u ? 1u : 0u;
}
HOOK_CALL(M_S2_RLS_READY_HOOK, focus_rls_ready_hook, M_RLS_READY_OLD);
