#include "dp2m.h"
#include "catalog.h"

#define FOCUS_ROWS 4u

/* nvram bitfields packed into reserved upper bits of NV_PEAKCOL (+0x08) and NV_PEAKSENS (+0x0D) */
static inline uint32_t focus_peakcol_byte(void) {
    uint32_t v = REG8(NV_PEAKCOL);
    return v <= 0x1Fu ? v : 0u;
}

static inline uint32_t focus_peaksens_byte(void) {
    uint32_t v = REG8(NV_PEAKSENS);
    return v <= 0x1Fu ? v : 0u;
}

uint32_t nv_get_focus_ring(void) {
    return (focus_peakcol_byte() >> 2) & 3u;
}

void nv_set_focus_ring(uint32_t v) {
    REG8(NV_PEAKCOL) = (uint8_t)((focus_peakcol_byte() & ~0x0Cu) | ((v & 3u) << 2));
}

uint32_t nv_get_peak_mf_only(void) {
    return (focus_peakcol_byte() >> 4) & 1u;
}

void nv_set_peak_mf_only(uint32_t v) {
    REG8(NV_PEAKCOL) = (uint8_t)((focus_peakcol_byte() & ~0x10u) | ((v & 1u) << 4));
}

uint32_t nv_get_mf_enlarge(void) {
    uint32_t v = (focus_peaksens_byte() >> 2) & 7u;
    return v <= 4u ? v : 0u;
}

void nv_set_mf_enlarge(uint32_t v) {
    if (v > 4u) v = 0u;
    REG8(NV_PEAKSENS) = (uint8_t)((focus_peaksens_byte() & ~0x1Cu) | (v << 2));
}

/* Focusing submenu (Screen 0x22) state and MF auto-enlarge runtime state */
static struct {
    uint16_t full_redraw;
    uint16_t in_picker;
    uint16_t sel_row;
    uint16_t picker_cnt;
    uint16_t picker_sel;
    const struct menu_row *picker_tbl;
} focus_scr;

static volatile uint8_t g_auto_enlarged;
static volatile uint16_t g_idle_ticks;

void focus_boot_reset(void) {
    memset(&focus_scr, 0, sizeof focus_scr);
    g_auto_enlarged = 0u;
    g_idle_ticks = 0u;
}

uint32_t focus_screen(uint32_t msg, uint32_t arg);

uint32_t focus_screen_open(void) {
    /* keep focus_screen alive under --gc-sections */
    volatile uint32_t keep = (uint32_t)(uintptr_t)focus_screen;
    (void)keep;
    stock_screen_post(1u, SCREEN_FOCUSING);
    return 0u;
}

static void focus_draw_picker(void) {
    const struct menu_row *tbl = stock_get_menu_table(MENU_FOCUSING);
    uint32_t lang = stock_get_lang();
    uint32_t row = focus_scr.sel_row;
    const char *lbl = stock_ui_string(tbl[row].sid >> 16, lang);
    const char *val = stock_menu_val_str(tbl, row);
    uint32_t icon = stock_menu_pk_icon(tbl, row);
    stock_draw_menu_row(row, 1u, 1u, 1u, lbl, val, icon, 4u, 1u);
    stock_draw_picker(focus_scr.picker_tbl, row, focus_scr.picker_sel, 4u);
    stock_osd_commit();
}

static void focus_draw_list(void) {
    uint32_t lang = stock_get_lang();
    if (focus_scr.full_redraw == 1u) {
        stock_osd_clear_bg(0x98u);
        stock_draw_title_bar(stock_ui_string(SID_FOCUSING, lang), 0x24u, 0x25u);
        stock_qs_draw_bar_bg(6u, 0u);
        focus_scr.full_redraw = 0u;
    }
    const struct menu_row *tbl = stock_get_menu_table(MENU_FOCUSING);
    for (uint32_t i = 0u; i < FOCUS_ROWS; i++) {
        const char *lbl = stock_ui_string(tbl[i].sid >> 16, lang);
        const char *val = stock_menu_val_str(tbl, i);
        uint32_t icon = stock_menu_row_icon(tbl, i);
        stock_draw_menu_row(i, i == focus_scr.sel_row ? 1u : 0u, 1u, 1u, lbl, val, icon, 4u, 0u);
    }
    stock_osd_commit();
}

static void focus_commit(void) {
    const struct menu_row *e = &focus_scr.picker_tbl[focus_scr.picker_sel];
    if (e->set) e->set(e->value);
    if (e->extra) e->extra();
}

static void focus_key(uint32_t ev) {
    if (ev == 1u || ev == 5u) {
        if (focus_scr.in_picker == 1u) {
            uint32_t has_extra = focus_scr.picker_tbl[focus_scr.picker_sel].extra != 0;
            focus_commit();
            focus_scr.full_redraw = 1u;
            focus_scr.in_picker = 0u;
            if (!has_extra) focus_draw_list();
        } else {
            const struct menu_row *tbl = stock_get_menu_table(MENU_FOCUSING);
            const struct menu_row *ptbl = stock_get_menu_table(tbl[focus_scr.sel_row].id & 0xFFFFu);
            uint32_t cnt = ptbl ? stock_menu_count(ptbl) : 0u;
            if (!cnt) return;
            int32_t cur = stock_menu_cur_idx(ptbl);
            if (cur < 0 || (uint32_t)cur >= cnt) cur = 0;
            focus_scr.picker_tbl = ptbl;
            focus_scr.picker_cnt = (uint16_t)cnt;
            focus_scr.picker_sel = (uint16_t)cur;
            focus_scr.in_picker = 1u;
            focus_draw_picker();
        }
    } else if (ev == 2u) {
        if (focus_scr.in_picker == 1u) {
            focus_scr.picker_sel = focus_scr.picker_sel ? (uint16_t)(focus_scr.picker_sel - 1u)
                                                        : (uint16_t)(focus_scr.picker_cnt - 1u);
            focus_draw_picker();
        } else {
            focus_scr.sel_row = focus_scr.sel_row ? (uint16_t)(focus_scr.sel_row - 1u)
                                                  : (uint16_t)(FOCUS_ROWS - 1u);
            focus_draw_list();
        }
    } else if (ev == 3u) {
        if (focus_scr.in_picker == 1u) {
            focus_scr.picker_sel = (uint16_t)(focus_scr.picker_sel + 1u);
            if (focus_scr.picker_sel >= focus_scr.picker_cnt) focus_scr.picker_sel = 0u;
            focus_draw_picker();
        } else {
            focus_scr.sel_row = (uint16_t)(focus_scr.sel_row + 1u);
            if (focus_scr.sel_row >= FOCUS_ROWS) focus_scr.sel_row = 0u;
            focus_draw_list();
        }
    } else if (ev == 4u) {
        if (focus_scr.in_picker == 1u) {
            focus_scr.full_redraw = 1u;
            focus_scr.in_picker = 0u;
            focus_draw_list();
        }
    } else if (ev == 6u) {
        stock_screen_post(3u, 0u);
    } else if (ev == 9u) {
        stock_screen_post(2u, SCREEN_LV);
        stock_screen_post(1u, SCREEN_QS);
    } else if (ev == 10u) {
        stock_screen_post(2u, SCREEN_LV);
        stock_open_play();
    } else if (ev == 12u) {
        if (stock_get_expo_mode() == 8u) {
            stock_movie_exit();
        } else {
            stock_screen_post(2u, SCREEN_LV);
            stock_lv_goto();
        }
    }
}

uint32_t focus_screen(uint32_t msg, uint32_t arg) {
    if (msg == 5u) {
        focus_key(arg);
    } else if (msg == 4u) {
        if (arg == 0u || arg == 3u) {
            focus_scr.full_redraw = 1u;
            focus_scr.in_picker = 0u;
            focus_scr.sel_row = 0u;
            focus_draw_list();
        } else if (arg == 2u) {
            focus_scr.full_redraw = 1u;
            if (focus_scr.in_picker == 1u) focus_draw_picker();
            else focus_draw_list();
        }
    }
    return 0u;
}

/* auto magnification: trigger stock MF loupe on ring turn in pure MF, decoupled from 1.35s motor sleep */
uint32_t focus_auto_enlarge_gate(void) {
    if (stock_s1_half_pressed() == 1u) return 1u;
    if (nv_get_mf_enlarge() != 0u && stock_get_focus_mode() == 4u) {
        g_auto_enlarged = 1u;
        g_idle_ticks = 0u;
        return 1u;
    }
    return 0u;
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

/* ok (ev2) and s1 half-press down (ev4) immediately exit pure-mf auto-magnification while preserving stock af+mf */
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
