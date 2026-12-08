// Pillar D: Interval Timer Pro, In-Camera Focus Bracketing, Night-Vision/Astro LV,
//           and Im_AFN Lateral CA + Auto-Horizon IPC packing.
#include "dp2m.h"
#include "catalog.h"

#define PD_TEXT __attribute__((section(".code_text"), minsize))

/* ---------- 1. Interval Timer Pro (Screen 0x3C + runtime floor + unlimited) ---------- */

/* Relax UI 15 s floor -> 1 s (cmp r1,#15 -> #1; movs r1,#15 -> #1) */
HOOK_HALF(M_INTV_15S_CMP_SITE, 0x2901u, 0x290Fu);
HOOK_HALF(M_INTV_15S_MOV_SITE, 0x2101u, 0x210Fu);
/* Allow cnt = 0 (unlimited / INF) in Screen 0x3C spinner bounds table */
HOOK_HALF(M_INTV_MIN_CNT_SITE, 0x0000u, 0x0002u);

/* Called by intv_min_sec_hook (hooks.S): returns 0 to keep stock dark-frame floor,
 * or desired minimum interval (>= 1 s) when Electronic Shutter or DF-NR-Off is active. */
PD_TEXT uint32_t intv_fast_floor(uint32_t ceil_tv) {
    if (nv_get_shutter_type() == 0u && nv_get_long_exp_nr() == 0u)
        return 0u;
    return ceil_tv <= 1u ? 1u : (ceil_tv + 1u);
}

/* Defer interval shot if capture / DRAM pipeline is still busy (protects 1 s cadence). */
PD_TEXT void intv_next_shot_hook(void) {
    if (stock_busy_check() != 0u || stock_cap_pending_any() != 0u)
        return;
    stock_intv_next();
}
HOOK_CALL(M_INTV_NEXT_SITE, intv_next_shot_hook, M_INTV_NEXT_OLD);

/* Keep interval OSD active when target shot count == 0 (unlimited = INF). */
PD_TEXT uint32_t intv_osd_cnt_hook(void) {
    uint32_t c = stock_intv_cnt_get();
    return c ? c : 0xFFFFu;
}
HOOK_CALL(M_INTV_OSD_RUN_SITE, intv_osd_cnt_hook, M_INTV_CNT_GET_OLD);
HOOK_CALL(M_INTV_OSD_ARM_SITE, intv_osd_cnt_hook, M_INTV_CNT_GET_OLD);

/* Format interval shot counter as "NN/INF" when target == 0, else forward to stock sprintf. */
PD_TEXT int32_t intv_osd_sprintf_hook(char *buf, const char *fmt, uint32_t rem, uint32_t tot) {
    if (tot != 0u)
        return stock_sprintf4(buf, fmt, rem, tot);
    uint32_t done = (rem <= 0xFFFFu) ? (0xFFFFu - rem) : 0u;
    char *p = buf;
    if (done >= 100u) {
        uint32_t h = done / 100u;
        *p++ = (char)('0' + (h % 10u));
        done %= 100u;
    }
    uint32_t tens = (done * 205u) >> 11;
    *p++ = (char)('0' + tens);
    *p++ = (char)('0' + (done - tens * 10u));
    *p++ = '/';
    *p++ = 'I';
    *p++ = 'N';
    *p++ = 'F';
    *p = 0;
    return (int32_t)(p - buf);
}
HOOK_CALL(M_INTV_OSD_SPR_SITE, intv_osd_sprintf_hook, M_SPRINTF_OLD);

/* ---------- 2. In-Camera Focus Bracketing / Focus Stacking (Screen 0x27) ---------- */

#define FBRK_MAGIC      0x4642524Bu /* "FBRK" */
#define FBRK_FLG_ID     0x43u
#define FBRK_FLG_BIT    0x08u       /* unused bit 3 of Task 4 event flag 0x43 */
#define FBRK_SAFE_NEAR  (M_FOCUS_HARD_NEAR + 4)
#define FBRK_SAFE_FAR   (M_FOCUS_HARD_FAR - 4)

static struct {
    volatile uint32_t magic;
    volatile uint8_t armed;
    volatile uint8_t req;
    volatile uint8_t running;
    volatile uint8_t abort;
    volatile uint8_t triggering; /* 1 while fbrk_worker() is inside stock_cap_trigger() */
    uint8_t _pad;
    volatile uint16_t settle_ms;
} fbrk;

static PD_TEXT void fbrk_ensure(void) {
    if (fbrk.magic != FBRK_MAGIC) {
        memset(&fbrk, 0, sizeof fbrk);
        fbrk.magic = FBRK_MAGIC;
    }
}

PD_TEXT void pillar_d_boot_reset(void) {
    memset(&fbrk, 0, sizeof fbrk);
    fbrk.magic = FBRK_MAGIC;
    ettr_reset();
}

PD_TEXT uint32_t fbrk_get_armed(void) {
    fbrk_ensure();
    return fbrk.armed ? 1u : 0u;
}

PD_TEXT void fbrk_set_armed(uint32_t v) {
    fbrk_ensure();
    fbrk.armed = v ? 1u : 0u;
}

static PD_TEXT void fbrk_launch(uint16_t settle_ms) {
    fbrk_ensure();
    if (fbrk.running) return;
    fbrk.abort = 0u;
    fbrk.settle_ms = settle_ms;
    fbrk.req = 1u;
    stock_set_flg(FBRK_FLG_ID, FBRK_FLG_BIT);
}

/* Menu row 0 action in Screen 0x27: pop back to LV (keeping imager live) and kick off stack. */
PD_TEXT uint32_t fbrk_start_now(void) {
    fbrk_ensure();
    fbrk.armed = 0u;
    stock_screen_post(2u, SCREEN_LV);
    fbrk_launch(600u);
    return 0u;
}

/* Called from focus_rls_ready_hook (S2 & stock_cap_trigger):
 * returns 2 for fbrk_worker's own internal shot (allow & bypass AF priority),
 * 1 to consume external S2 (abort active stack or launch armed stack),
 * 0 for normal stock S2 handling. */
PD_TEXT uint32_t fbrk_s2_intercept(void) {
    fbrk_ensure();
    if (fbrk.triggering)
        return 2u;
    if (fbrk.running) {
        fbrk.abort = 1u;
        return 1u;
    }
    if (fbrk.armed) {
        fbrk.armed = 0u;
        fbrk_launch(0u);
        return 1u;
    }
    return 0u;
}

/* Any Live View key press immediately aborts a running focus stack. */
PD_TEXT uint32_t fbrk_lv_key_abort_hook(void) {
    if (fbrk.magic == FBRK_MAGIC && fbrk.running)
        fbrk.abort = 1u;
    return stock_lv_active();
}
HOOK_CALL(M_LV_KEY_ABORT_SITE, fbrk_lv_key_abort_hook, M_LV_ACTIVE_OLD);

static PD_TEXT int32_t fbrk_clamp_pos(int32_t p) {
    if (p < FBRK_SAFE_NEAR) return FBRK_SAFE_NEAR;
    if (p > FBRK_SAFE_FAR) return FBRK_SAFE_FAR;
    return p;
}

static PD_TEXT int32_t fbrk_calc_step(void) {
    static const uint8_t n_x10[16] = {
        28u, 32u, 35u, 40u, 45u, 50u, 56u, 63u,
        71u, 80u, 90u, 100u, 110u, 127u, 140u, 160u
    };
    uint32_t mode = iq_get_fbrk_step();
    if (mode == 3u) return 10;
    uint32_t av = stock_get_lv_av();
    if (av >= 16u) av = 15u;
    uint32_t mult = mode + 1u; /* 1=0.5x, 2=1.0x, 3=1.5x */
    uint32_t step = ((uint32_t)M_FBRK_PBASE_X10 * (uint32_t)n_x10[av] * mult + 100u) / 200u;
    if (step < 4u) step = 4u;
    if (step > 240u) step = 240u;
    return (int32_t)step;
}

static PD_TEXT void fbrk_sleep_abortable(uint32_t ms) {
    while (ms > 0u && !fbrk.abort) {
        uint32_t d = ms > 50u ? 50u : ms;
        stock_dly_tsk(d);
        ms -= d;
    }
}

static PD_TEXT void fbrk_worker(void) {
    static const uint8_t shot_tbl[5] = { 3u, 5u, 7u, 10u, 15u };
    fbrk_ensure();
    fbrk.running = 1u;
    stock_psave_inhibit(0x400u);

    uint32_t n_idx = iq_get_fbrk_count();
    if (n_idx > 4u) n_idx = 0u;
    uint32_t n_shots = shot_tbl[n_idx];
    uint32_t dir_mode = iq_get_fbrk_dir();
    int32_t step = fbrk_calc_step();
    /* Wait for menu stack to unwind back to Live View before sampling focus or shooting */
    for (uint32_t w = 0u; w < 60u && !fbrk.abort; w++) {
        if (stock_ui_screen_id() == SCREEN_LV) break;
        stock_dly_tsk(25u);
    }
    if (fbrk.settle_ms)
        fbrk_sleep_abortable(fbrk.settle_ms);

    int32_t start_pos = stock_focus_get_pos();

    int32_t cur_pos = start_pos;
    int32_t dir_sign = (dir_mode == 1u) ? -1 : 1;
    int32_t first_pos = start_pos;
    if (dir_mode == 2u) {
        first_pos = fbrk_clamp_pos(start_pos - (int32_t)(n_shots >> 1) * step);
        if (first_pos != cur_pos && !fbrk.abort) {
            int32_t pre = fbrk_clamp_pos(first_pos - 8);
            if (pre != first_pos) {
                stock_afif_move_abs(pre, 1u);
                fbrk_sleep_abortable(30u);
            }
            if (!fbrk.abort) {
                stock_afif_move_abs(first_pos, 1u);
                fbrk_sleep_abortable(40u);
                cur_pos = first_pos;
            }
        }
    }

    for (uint32_t i = 0u; i < n_shots && !fbrk.abort; i++) {
        /* Wait for pipeline headroom before triggering next capture (max ~15 s) */
        for (uint32_t w = 0u; w < 375u && !fbrk.abort; w++) {
            if (stock_s1_half_pressed() == 0u && stock_cap_pending_any() == 0u &&
                stock_busy_check() == 0u && stock_m5_jobs_cnt() < 5u)
                break;
            stock_dly_tsk(40u);
        }
        if (fbrk.abort) break;

        /* Set rls_state[2] = 1 so cap_trigger skips AF cleanly without touching NVRAM focus mode,
         * and mark fbrk.triggering = 1 so focus_rls_ready_hook passes our own shot through. */
        uint32_t m5_before = stock_m5_jobs_cnt();
        uint8_t saved_rls2 = REG8(M_RLS_STATE + 2u);
        REG8(M_RLS_STATE + 2u) = 1u;
        fbrk.triggering = 1u;
        stock_cap_trigger();
        fbrk.triggering = 0u;
        REG8(M_RLS_STATE + 2u) = saved_rls2;

        /* Wait for capture exposure+readout to complete before stepping or restoring the lens */
        for (uint32_t w = 0u; w < 40u && !fbrk.abort; w++) {
            if (stock_cap_pending_any() != 0u || stock_busy_check() != 0u || stock_m5_jobs_cnt() != m5_before)
                break;
            stock_dly_tsk(25u);
        }
        for (uint32_t w = 0u; w < 400u && !fbrk.abort; w++) {
            if (stock_cap_pending_any() == 0u && stock_busy_check() == 0u)
                break;
            stock_dly_tsk(40u);
        }
        fbrk_sleep_abortable(120u);

        if (i + 1u >= n_shots || fbrk.abort) break;
        int32_t next_pos = fbrk_clamp_pos(first_pos + (int32_t)(i + 1u) * dir_sign * step);
        if (next_pos == cur_pos) break; /* reached mechanical safety margin */
        stock_afif_move_abs(next_pos, 1u);
        cur_pos = next_pos;
        fbrk_sleep_abortable(50u);
    }

    /* Always restore original focus position on completion or abort */
    if (cur_pos != start_pos)
        stock_afif_move_abs(start_pos, 1u);
    fbrk.running = 0u;
    fbrk.abort = 0u;
    stock_psave_release(0x400u);
}

/* Task 4 dispatch hook: runs focus stack when fbrk.req is set, else stock interval_start. */
PD_TEXT void intv_start_or_fbrk_hook(void) {
    fbrk_ensure();
    if (fbrk.req) {
        fbrk.req = 0u;
        fbrk_worker();
        return;
    }
    stock_intv_start();
}
HOOK_CALL(M_INTV_START_SITE, intv_start_or_fbrk_hook, M_INTV_START_OLD);

/* ---------- 3. Opt-In Night-Vision / Astro Focus LV (zero still-capture impact) ---------- */

/* Ratio-preserving Q8 gain scaler: preserves exact R:G:B white balance even when max channel hits ceiling. */
static PD_TEXT void nv_scale_gains(uint16_t *dst, const uint16_t *src, uint32_t n, uint32_t max_val, uint32_t mode) {
    uint32_t mx = 1u;
    for (uint32_t i = 0u; i < n; i++)
        if (src[i] > mx) mx = src[i];
    uint32_t mul = (mode == 1u) ? 512u : 1024u; /* Q8: 2.0x or 4.0x */
    uint32_t cap = (max_val << 8) / mx;
    if (mul > cap) mul = cap;
    for (uint32_t i = 0u; i < n; i++) {
        uint32_t v = ((uint32_t)src[i] * mul) >> 8;
        if (v > max_val) v = max_val;
        dst[i] = (uint16_t)v;
    }
}

/* Hook both LV-only FPGA_SetDGain(rgb, 1) call sites in Imager_LVStartExp. */
PD_TEXT void nv_lv_dgain_hook(uint16_t *rgb, uint32_t target) {
    uint32_t m = iq_get_night_lv();
    if (!m || target != 1u || !rgb) {
        stock_fpga_set_dgain(rgb, target);
        return;
    }
    uint16_t tmp[3];
    nv_scale_gains(tmp, rgb, 3u, 0x0FFFu, m);
    stock_fpga_set_dgain(tmp, 1u);
}
HOOK_CALL(M_LV_DGAIN_SITE1, nv_lv_dgain_hook, M_FPGA_SET_DGAIN_OLD);
HOOK_CALL(M_LV_DGAIN_SITE2, nv_lv_dgain_hook, M_FPGA_SET_DGAIN_OLD);

/* Called by nv_pro_lv_gain_hook (hooks.S): boosts the 4 PRO LV gains ratio-preserving (ceiling 0x07FF). */
PD_TEXT void nv_pro_lv_gain_impl(uint16_t *gains) {
    uint32_t m = iq_get_night_lv();
    if (!m) return;
    nv_scale_gains(gains, gains, 4u, 0x07FFu, m);
}

/* Called by nv_lv_exp_clamp_hook (hooks.S): 333 ms (3 fps) in Astro mode, stock 100 ms otherwise. */
PD_TEXT uint32_t nv_lv_exp_max_impl(void) {
    return iq_get_night_lv() == 3u ? 333000u : 100000u;
}

/* ---------- 4. Im_AFN Lateral CA & Auto-Horizon IPC byte (cmd[0x33]) ---------- */

/* Returns packed cmd[0x33]: bit 0 = tca_en, bits[6:1] = signed 6-bit roll_q (-31..+31), bit 7 = 0. */
PD_TEXT uint8_t afn_ext_pack_byte(void) {
    uint32_t b = iq_get_tca() & 1u;
    if (iq_get_auto_horizon()) {
        int32_t ax = (int8_t)stock_accel_x();
        int32_t ay = (int8_t)stock_accel_y();
        int32_t abs_x = ax < 0 ? -ax : ax;
        int32_t abs_y = ay < 0 ? -ay : ay;
        uint32_t portrait = abs_x > abs_y;
        int32_t den = portrait ? abs_x : abs_y;
        /* Pitch guard: skip rotation when camera is pointed steeply up/down */
        if (den >= 24) {
            /* Match hud.c verified gravity-axis convention for landscape (+ax) and portrait (-ay) */
            int32_t num = portrait ? -ay : ax;
            int32_t neg = num < 0;
            uint32_t mag = (uint32_t)(neg ? -num : num);
            /* roll_q = round(atan(num/den) * 180/pi * 31/5) ~= (355 * mag + den/2) / den */
            uint32_t q = (355u * mag + ((uint32_t)den >> 1)) / (uint32_t)den;
            if (q > 1u) { /* <= 0.16 deg deadband -> 0 */
                if (q > 31u) q = 31u;
                int32_t rq = neg ? -(int32_t)q : (int32_t)q;
                b |= (((uint32_t)rq & 0x3Fu) << 1);
            }
        }
    }
    return (uint8_t)(b & 0x7Fu);
}
/* ---------- 5. hardware 256-bin Y-histogram auto-ettr / highlight-weighted ae ---------- */

#define ETTR_MAGIC        0x45545452u /* "ETTR" */
#define ETTR_TARGET       240u        /* 94.1% ire highlight target */
#define ETTR_DB_LO        234u        /* deadband lower bound */
#define ETTR_DB_HI        244u        /* deadband upper bound */
#define ETTR_GAIN_Q16     200u        /* q16 ev per luma bin (loop gain ~0.23 at y=240, stable at 3-frame lag) */
#define ETTR_STEP_MAX_Q16 0x00002800  /* 0.156 ev/frame slew cap */
#define ETTR_MAX_DARK_Q16 0x00030000  /* +3.0 ev metered (-3.0 ev exposure pullback) */
#define ETTR_MAX_LIFT_Q16 (-0x00018000) /* -1.5 ev metered (+1.5 ev exposure lift in auto-ettr) */

static struct {
    volatile uint32_t magic;
    volatile int32_t trim_q16;
    volatile uint8_t p995;
    uint8_t _pad[3];
} ettr;

static PD_TEXT void ettr_ensure(void) {
    if (ettr.magic != ETTR_MAGIC) {
        ettr.trim_q16 = 0;
        ettr.p995 = 0u;
        ettr.magic = ETTR_MAGIC;
    }
}

PD_TEXT void ettr_reset(void) {
    ettr.trim_q16 = 0;
    ettr.p995 = 0u;
    ettr.magic = ETTR_MAGIC;
}

PD_TEXT int32_t ettr_get_trim_q16(void) {
    ettr_ensure();
    return iq_get_ae_ettr() != 0u ? ettr.trim_q16 : 0;
}

/* closed-loop 99.5th-percentile highlight/ettr trim update from 256-bin hw Y histogram */
PD_TEXT int32_t ettr_step_hist(const uint32_t *hist256) {
    ettr_ensure();
    uint32_t mode = iq_get_ae_ettr();
    uint32_t emode = stock_get_expo_mode();
    if (mode == 0u || iq_get_night_lv() != 0u ||
        stock_get_expo_sub() == 1u || emode == 4u || emode == 8u) {
        ettr.trim_q16 = 0;
        ettr.p995 = 0u;
        return 0;
    }
    if (stock_s1_half_pressed() != 0u || REG8(M_AE_LOCK_ADDR + 1u) != 0u ||
        REG32(M_AE_LOCK_ADDR + 8u) != 0u)
        return ettr.trim_q16;
    if (!hist256)
        return ettr.trim_q16;

    uint32_t total = 0u;
    for (uint32_t i = 0u; i < 256u; i++)
        total += hist256[i];
    if (total < 4096u || total > 0x01000000u)
        return ettr.trim_q16;

    uint32_t cum = 0u;
    uint32_t p995 = 0u;
    for (int32_t i = 255; i >= 0; i--) {
        cum += hist256[(uint32_t)i];
        if (cum * 200u >= total) {
            p995 = (uint32_t)i;
            break;
        }
    }
    ettr.p995 = (uint8_t)p995;

    int32_t trim = ettr.trim_q16;
    int32_t step = 0;
    int32_t lo_lim = (mode == 2u && p995 >= 16u) ? ETTR_MAX_LIFT_Q16 : 0;

    if (p995 >= 253u) {
        step = ETTR_STEP_MAX_Q16;
    } else if (p995 > ETTR_DB_HI) {
        step = (int32_t)((p995 - ETTR_TARGET) * ETTR_GAIN_Q16);
        if (step > ETTR_STEP_MAX_Q16) step = ETTR_STEP_MAX_Q16;
    } else if (p995 < ETTR_DB_LO) {
        if (trim > lo_lim) {
            step = -(int32_t)((ETTR_TARGET - p995) * ETTR_GAIN_Q16);
            if (step < -ETTR_STEP_MAX_Q16) step = -ETTR_STEP_MAX_Q16;
        }
    }

    trim += step;
    if (trim > ETTR_MAX_DARK_Q16) trim = ETTR_MAX_DARK_Q16;
    if (trim < lo_lim) trim = lo_lim;
    ettr.trim_q16 = trim;
    return trim;
}

PD_TEXT void ettr_hw_hist_hook(const uint8_t *y, uint32_t w, uint32_t h) {
    stock_hw_hist_sync(y, w, h);
    ettr_step_hist((const uint32_t *)M_HW_HIST_256);
}
HOOK_CALL(M_HW_HIST_LV1_SITE, ettr_hw_hist_hook, M_HW_HIST_OLD);
HOOK_CALL(M_HW_HIST_LV2_SITE, ettr_hw_hist_hook, M_HW_HIST_OLD);

PD_TEXT int32_t ae_meter_ev_hook(void) {
    int32_t ev = stock_ae_meter_ev();
    ettr_ensure();
    uint32_t emode = stock_get_expo_mode();
    if (ettr.trim_q16 != 0 && iq_get_ae_ettr() != 0u && iq_get_night_lv() == 0u &&
        stock_get_expo_sub() != 1u && emode != 4u && emode != 8u &&
        REG32(M_AE_LOCK_ADDR + 8u) == 0u) {
        ev += ettr.trim_q16;
    }
    return ev;
}
HOOK_CALL(M_AE_METER_EV_SITE, ae_meter_ev_hook, M_AE_METER_EV_OLD);
