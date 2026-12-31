// MF auto-mag, linear focus ring, distance/DoF HUD, snap focus, AF-S priority, & LCD wake
#include "dp2m.h"
#include "catalog.h"

static struct {
    volatile uint8_t auto_enlarged;
    volatile uint8_t snap_ctx;
    volatile uint8_t snap_fired;
    uint8_t _pad;
    volatile uint16_t idle_ticks;
} focus_state;

// suppress 3s temporary wake on s1/shutter, dial, focus ring & d-pad in disp mode 3
void lcd_wake_hook(void) {
    if (nv_get_lcd_wake() && stock_ui_screen_id() == SCREEN_LV && stock_lv_disp_get() == 3u)
        return;
    stock_temp_mode_wake_3s();
}
HOOK_CALL(M_TEMP_WAKE_RING_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_DIAL1_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_DIAL2_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_S1_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);
HOOK_CALL(M_TEMP_WAKE_KEY_SITE, lcd_wake_hook, M_TEMP_WAKE_OLD);

// auto magnification: mf only (focus_mode == 4); af+mf keeps the stock s1-held loupe
uint32_t focus_auto_enlarge_gate(void) {
    if (stock_get_focus_mode() == 4u && nv_get_mf_enlarge() != 0u) {
        focus_state.auto_enlarged = 1u;
        focus_state.idle_ticks = 0u;
        return 1u;
    }
    return stock_s1_half_pressed() == 1u ? 1u : 0u;
}
HOOK_CALL(M_MF_SPOT_S1_HOOK, focus_auto_enlarge_gate, M_MF_SPOT_S1_OLD);

void focus_mf_idle_ev3_hook(uint32_t ev, uint32_t a1, uint32_t a2, uint32_t a3) {
    if (focus_state.auto_enlarged && nv_get_mf_enlarge() != 0u && REG8(M_MF_SPOT_STATE) == 2u)
        return;
    focus_state.auto_enlarged = 0u;
    focus_state.idle_ticks = 0u;
    stock_mf_spot_post(ev, a1, a2, a3);
}
HOOK_CALL(M_MF_IDLE_EV3_HOOK, focus_mf_idle_ev3_hook, M_MF_SPOT_POST_OLD);

uint32_t focus_mf_tick_hook(int32_t delta) {
    if (REG8(M_MF_SPOT_STATE) != 2u) {
        focus_state.auto_enlarged = 0u;
        focus_state.idle_ticks = 0u;
    } else if (focus_state.auto_enlarged) {
        if (delta != 0) {
            focus_state.idle_ticks = 0u;
        } else {
            uint32_t mode = nv_get_mf_enlarge();
            if (mode >= 1u && mode <= 3u) {
                static const uint16_t lim[4] = { 0u, 33u, 67u, 167u };
                if (++focus_state.idle_ticks >= lim[mode]) {
                    focus_state.auto_enlarged = 0u;
                    focus_state.idle_ticks = 0u;
                    stock_mf_spot_post(3u, 2u, 0u, 0u);
                }
            }
        }
    }
    return stock_mf_tick_mode();
}
HOOK_CALL(M_MF_TICK_TOP_HOOK, focus_mf_tick_hook, M_MF_TICK_MODE_OLD);

void focus_mf_spot_exit_hook(void) {
    if (!focus_state.auto_enlarged) return;
    focus_state.auto_enlarged = 0u;
    focus_state.idle_ticks = 0u;
    stock_mf_spot_st2_ev3();
}
HOOK_WORD(M_MF_SPOT_ST2_EV2, focus_mf_spot_exit_hook, 0x00000000u);
HOOK_WORD(M_MF_SPOT_ST2_EV4, focus_mf_spot_exit_hook, 0x00000000u);

// linear focus ring: irq-safe drain-delta, pure-mf deadband bypass, linear throw with hard-stop clamp
// zero after open: a re-open leaves a stray +-1 that stock clears next, but linear skips that clear
uint32_t focus_ring_open_hook(void) {
    uint32_t r = stock_mf_ring_open();
    *(volatile int32_t *)M_MF_RING_COUNT = 0;
    return r;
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

// live numeric mf distance & dof hud (widget 0x07)
static const uint16_t dof_rect[4] = { 100u, 352u, 440u, 28u };
const uint8_t dp2m_av_f10[16] = { 28, 32, 35, 40, 45, 50, 56, 63, 71, 80, 90, 100, 110, 130, 140, 160 };

static __attribute__((noinline)) char *dof_put_u(char *p, uint32_t v) {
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

uint32_t focus_wid07_key_hook(void) {
    return stock_wid07_key() ^ ((stock_get_lv_av() & 15u) << 24) ^ (iq_get_mf_dof() << 28);
}
HOOK_WORD(M_WID07_KEY_SITE, focus_wid07_key_hook, M_WID07_KEY_OLD);

void focus_wid07_clear_hook(void) {
    stock_osd_rect(dof_rect, 0u, 0u, 0u);
    stock_wid07_clear();
}
HOOK_WORD(M_WID07_CLR_SITE, focus_wid07_clear_hook, M_WID07_CLR_OLD);

void focus_wid07_draw_hook(void) {
    stock_wid07_mf_bar_draw();
    stock_osd_rect(dof_rect, 0u, 0u, 0u);
    if (iq_get_mf_dof() != 0u) return;
    uint32_t av = stock_get_lv_av() & 15u;
    uint32_t ft = stock_mf_unit_get() == 1u;
    uint32_t h_mm = (M_FOCAL_MM * M_FOCAL_MM * 10000u) / ((uint32_t)dp2m_av_f10[av] * 19u);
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

// factory-calibrated full-press snap & dynamic hyperfocal snap
static __attribute__((noinline)) int32_t snap_target_pulse(uint32_t mode) {
    if (mode == 8u) return 0;
    uint32_t mm;
    if (mode == 7u) {
        uint32_t av = stock_get_lv_av() & 15u;
        mm = (M_FOCAL_MM * M_FOCAL_MM * 10000u) / ((uint32_t)dp2m_av_f10[av] * 19u);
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

static uint32_t snap_active(void) {
    return nv_get_snap_focus() != 0u && stock_get_focus_mode() != 4u;
}

// s2 press isr: wake s1 grace wait or abort in-progress af via flg 0x3a bit 1 (stock s1-release abort path)
void snap_s2_isr_hook(void) {
    stock_rls_key_notify();
    if (snap_active() && REG8(M_RLS_STATE + 5u) == 1u && REG8(M_RLS_STATE + 2u) == 0u)
        stock_set_flg(0x3Au, 2u);
}
HOOK_CALL(M_SNAP_S2_ISR_SITE, snap_s2_isr_hook, M_RLS_KEY_NOTIFY_OLD);

// s1 afproc hook: event-driven 70 ms grace wait on flg 0x3a bit 1 (zero polling jitter, wakes on s2 or s1 release)
uint32_t snap_s1_afproc_hook(void) {
    if (snap_active()) {
        uint32_t flg = 0u;
        stock_clr_flg(0x3Au, ~2u);
        if (REG8(M_RLS_STATE + 1u) != 0u || REG8(M_RLS_STATE) == 0u) return 0u;
        stock_twai_flg(0x3Au, 2u, 1u, &flg, 70u);
        stock_clr_flg(0x3Au, ~2u);
        if (REG8(M_RLS_STATE + 1u) != 0u || REG8(M_RLS_STATE) == 0u) return 0u;
    }
    return stock_afproc();
}
HOOK_CALL(M_SNAP_S1_SITE, snap_s1_afproc_hook, M_SNAP_AFPROC_OLD);

uint32_t snap_afproc_hook(void) {
    focus_state.snap_ctx = 1u;
    focus_state.snap_fired = 0u;
    uint32_t r = stock_afproc();
    focus_state.snap_ctx = 0u;
    return r;
}
HOOK_CALL(M_SNAP_S2_SITE_0, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_1, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_2, snap_afproc_hook, M_SNAP_AFPROC_OLD);
HOOK_CALL(M_SNAP_S2_SITE_3, snap_afproc_hook, M_SNAP_AFPROC_OLD);

void snap_af_start_hook(void (*cb)(void)) {
    if (focus_state.snap_ctx && snap_active()) {
        stock_afif_move_abs(snap_target_pulse(nv_get_snap_focus()), 1u);
        focus_state.snap_fired = 1u;
        if (cb) cb();
        return;
    }
    stock_af_start(cb);
}
HOOK_CALL(M_SNAP_AF_START_HOOK, snap_af_start_hook, M_SNAP_AF_START_OLD);

// af-s release priority: gate s2 on af_get_result()==1 when focus priority is selected
uint32_t focus_rls_ready_hook(uint32_t flags) {
    if (m5svc_no_shots()) return 0u;
    if (!stock_rls_ready(flags)) return 0u;
    uint32_t fb = fbrk_s2_intercept();
    if (fb == 1u) return 0u;
    if (fb == 2u) return 1u;
    if (focus_state.snap_fired) {
        focus_state.snap_fired = 0u;
        return 1u;
    }
    if (nv_get_af_priority() != 1u) return 1u;
    if (flags & 0x20u) return 1u;
    if (stock_get_focus_mode() == 4u) return 1u;
    return stock_af_get_result() == 1u ? 1u : 0u;
}
HOOK_CALL(M_S2_RLS_READY_HOOK, focus_rls_ready_hook, M_RLS_READY_OLD);
