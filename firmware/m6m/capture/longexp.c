// native shutter-dial long exposure (45s..600s past 30s in M/S), >60s F20 wake fix, [OK] early-close & cached DFS
#include "dp2m.h"

#define LEXP_MAGIC       0x4C455850u /* "LEXP" */
#define LEXP_EXIF_MAGIC  0x4C455846u /* "LEXF" */
#define CACHED_DFS_MAGIC 0x43444653u
#define CACHED_DFS_TTL_MS 300000u
#define DARK_CACHE_SEM   0x2A
#define PSAVE_LEXP_MASK  0x20000000u

static const uint32_t long_exp_f32[9] = {
    0x42340000u, 0x42700000u, 0x42B40000u, 0x42F00000u, 0x43340000u,
    0x43700000u, 0x43960000u, 0x43F00000u, 0x44160000u,
};
static const uint16_t long_exp_secs[9] = {
    45u, 60u, 90u, 120u, 180u, 240u, 300u, 480u, 600u,
};
struct tv_osd_row {
    uint32_t id;
    const char *str;
};
static const struct tv_osd_row long_exp_osd[9] = {
    { 0u, "45s" }, { 0u, "60s" }, { 0u, "90s" }, { 0u, "120s" }, { 0u, "180s" },
    { 0u, "240s" }, { 0u, "300s" }, { 0u, "480s" }, { 0u, "600s" },
};

static struct {
    uint32_t magic;
    uint32_t target_ms;
    uint32_t start_ms;
    uint32_t phase;      /* 1 = light exposure, 2 = dark-frame nr */
    uint32_t exif_magic;
    uint8_t *exif_rat;   /* meta + 0xF70 saved by exif_tv_rat_hook */
} lexp;

struct {
    uint32_t magic;
    uint32_t exp_us;
    uint32_t iso;
    uint32_t ms;
} cached_dfs;

void cached_dfs_invalidate(void) {
    cached_dfs.magic = 0u;
}

// stock asserts GPIO 0x90001034 bit 3 (DDR3 self-refresh) during long-exposure dark lookup itself;
// FPGA DDR3 VTT power-off (M_FPGA_VTT_OFF_SITE), Playback, mode, boot & NR changes invalidate cached_dfs
HOOK_CALL(M_FPGA_VTT_OFF_SITE, cached_dfs_invalidate, M_FPGA_VTT_OFF_OLD);

__attribute__((minsize))
void dark_cache_commit_hook(struct dark_cache_slot *key, uint32_t slot) {
    stock_dark_cache_commit(key, slot);
    if (nv_get_long_exp_nr() == 2u && key &&
        key->exp_us >= 2500000u && key->exp_us <= 600000000u) {
        cached_dfs.exp_us = key->exp_us;
        cached_dfs.iso = stock_iso_get();
        cached_dfs.ms = app_get_ms();
        cached_dfs.magic = CACHED_DFS_MAGIC;
    } else {
        cached_dfs_invalidate();
    }
}
HOOK_CALL(M_DARK_CACHE_COMMIT_SITE, dark_cache_commit_hook, M_DARK_CACHE_COMMIT_OLD);

__attribute__((section(".code_text"), minsize))
int32_t dark_cache_lookup_hook(struct dark_cache_slot *key, int32_t cur_temp, uint32_t *slot_out) {
    if (nv_get_long_exp_nr() != 2u || !key || !slot_out ||
        key->exp_us < 2500000u || key->exp_us > 600000000u) {
        cached_dfs_invalidate();
        return stock_dark_cache_lookup(key, cur_temp, slot_out);
    }

    uint32_t iso = stock_iso_get();
    uint32_t now = app_get_ms();
    uint32_t ttl_ms = CACHED_DFS_TTL_MS + (key->exp_us / 1000u);
    uint32_t stride = key->size == 1u ? 4u : key->size == 5u ? 1u : 2u;
    if (cached_dfs.magic == CACHED_DFS_MAGIC && cached_dfs.exp_us == key->exp_us &&
        cached_dfs.iso == iso && (uint32_t)(now - cached_dfs.ms) <= ttl_ms) {
        if (stock_wai_sem(DARK_CACHE_SEM) != 0) {
            cached_dfs_invalidate();
            return -1;
        }

        struct dark_cache_slot *tbl = (struct dark_cache_slot *)M_DARK_CACHE_TABLE;
        uint32_t best = 4u, best_dt = 3u;
        for (uint32_t i = 0u; i < 4u; i += stride) {
            if (!stock_dark_cache_match(key, i) || tbl[i].rmode != key->rmode) continue;
            uint32_t k = 0u;
            while (k < stride && tbl[i + k].owner == 0xFFFFFFFFu) k++;
            if (k != stride) continue;

            int32_t temp = tbl[i].temp_c;
            if (cur_temp < temp - 2 || cur_temp > temp + 2) continue;
            uint32_t dt = (uint32_t)(cur_temp < temp ? temp - cur_temp : cur_temp - temp);
            if (dt < best_dt) {
                best_dt = dt;
                best = i;
            }
        }
        if (best < 4u) {
            for (uint32_t k = 0u; k < stride; k++) tbl[best + k].owner = key->owner;
            memcpy(key, &tbl[best], 16u);
            *slot_out = best;
            stock_sig_sem(DARK_CACHE_SEM);
            return 0;
        }
        stock_sig_sem(DARK_CACHE_SEM);
    }

    cached_dfs_invalidate();
    return -1;
}
HOOK_CALL(M_DARK_CACHE_SITE, dark_cache_lookup_hook, M_DARK_CACHE_OLD);

void lexp_boot_reset(void) {
    cached_dfs_invalidate();
    lexp.magic = 0u;
    lexp.exif_magic = 0u;
    lexp.exif_rat = 0;
}

void lexp_save_exif_rat(uint8_t *out) {
    lexp.exif_rat = out;
    lexp.exif_magic = LEXP_EXIF_MAGIC;
}

uint32_t long_exp_f32_for(uint32_t idx) {
    return (idx >= 1u && idx <= 9u) ? long_exp_f32[idx - 1u] : 0u;
}

uint16_t long_exp_secs_for(uint32_t idx) {
    return (idx >= 1u && idx <= 9u) ? long_exp_secs[idx - 1u] : 0u;
}

static uint32_t long_exp_mode_ok(void) {
    uint32_t emode = stock_get_expo_mode();
    if (emode == 4u || emode == 8u) return 0u;
    uint32_t sub = stock_get_expo_sub();
    return (sub == 1u || sub == 4u) ? 1u : 0u;
}

// active in M or S when shutter dial is stepped past 30" (tv_idx == 0)
uint32_t long_exp_active_idx(void) {
    uint32_t idx = iq_get_long_exp();
    if (idx == 0u || idx > 9u) return 0u;
    if (!long_exp_mode_ok()) return 0u;
    return stock_nv_get_tv() == 0u ? idx : 0u;
}

void long_exp_clear(void) {
    if (iq_get_long_exp() != 0u) iq_set_long_exp(0u);
}

// dial slower at 30" -> step 30s -> 45s..600s
void long_exp_dial_dec(void) {
    if (!long_exp_mode_ok()) return;
    uint32_t idx = iq_get_long_exp();
    if (idx < 9u) {
        iq_set_long_exp(idx + 1u);
        stock_ae_solve_ui();
    }
}

// dial faster at tv_idx == 0: step 600s -> ... -> 45s -> 30s; returns 1 if consumed
uint32_t long_exp_dial_inc(void) {
    uint32_t idx = iq_get_long_exp();
    if (idx == 0u || !long_exp_mode_ok()) return 0u;
    iq_set_long_exp(idx - 1u);
    stock_ae_solve_ui();
    return 1u;
}

// encode active long-exp step in high byte so stock LV widget dirty-check redraws on every dial click
uint32_t tv_wid_get_hook(void) {
    uint32_t tv = stock_tv_wid_get();
    if (tv == 0u) {
        uint32_t idx = long_exp_active_idx();
        if (idx != 0u) return idx << 8;
    }
    return tv;
}
HOOK_CALL(M_TV_WID_GET_SITE, tv_wid_get_hook, M_TV_WID_GET_OLD);

// native LV OSD shutter string table lookup (returns stock_tbl[tv_idx] or "45s".."600s")
const void *tv_osd_entry(uint32_t tv_idx, const void *stock_tbl) {
    uint32_t idx = tv_idx >> 8;
    if (idx >= 1u && idx <= 9u) return &long_exp_osd[idx - 1u];
    if (tv_idx == 0u) {
        idx = long_exp_active_idx();
        if (idx != 0u) return &long_exp_osd[idx - 1u];
    }
    return (const uint8_t *)stock_tbl + (tv_idx << 3);
}

uint32_t long_exp_tv_to_sec_hook(uint32_t tv_code) {
    uint32_t idx = long_exp_active_idx();
    if (idx != 0u) return long_exp_f32[idx - 1u];
    return stock_tv_to_sec(tv_code);
}
HOOK_CALL(M_MECH_TV_SITE, long_exp_tv_to_sec_hook, M_TV_TO_SEC_OLD);
HOOK_CALL(M_CAP_PREP_TV_SITE, long_exp_tv_to_sec_hook, M_TV_TO_SEC_OLD);

static uint32_t lexp_f32_us_to_ms(uint32_t bits) {
    if (bits & 0x80000000u) return 0u;
    int32_t exp = (int32_t)((bits >> 23) & 0xFFu) - 127;
    if (exp < 0) return 0u;
    if (exp >= 31) return 600000u;
    uint32_t sig = (bits & 0x007FFFFFu) | 0x00800000u;
    uint32_t us = exp >= 23 ? (sig << (uint32_t)(exp - 23)) : (sig >> (uint32_t)(23 - exp));
    return us / 1000u;
}

static uint32_t u32_to_f32(uint32_t v) {
    if (!v) return 0u;
    uint32_t exp = 0u;
    for (uint32_t t = v; t > 1u; t >>= 1) exp++;
    uint32_t frac = exp > 23u ? ((v + (1u << (exp - 24u))) >> (exp - 23u)) : (v << (23u - exp));
    if (frac >= (1u << 24)) { frac >>= 1; exp++; }
    return ((exp + 127u) << 23) | (frac & 0x007FFFFFu);
}

// patch exif rational, makernote rational, integer us (meta+0x48), and dark-frame f32 us (meta+0xee8)
static void lexp_patch_exif_actual(uint32_t act_ms) {
    if (lexp.exif_magic != LEXP_EXIF_MAGIC || !lexp.exif_rat) return;
    uint32_t act_ds = (act_ms + 50u) / 100u;
    if (act_ds == 0u) act_ds = 1u;
    if (act_ds > 6000u) act_ds = 6000u;
    uint32_t act_us = act_ms * 1000u;
    uint8_t *out = lexp.exif_rat;
    *(uint16_t *)out = (uint16_t)act_ds;
    uint32_t w4 = (*(uint32_t *)(out + 4u) & 0xFFu) | (10u << 8);
    *(uint32_t *)(out + 4u) = w4;
    uint32_t w0 = *(uint32_t *)out;
    *(uint32_t *)(out - 0x28u) = w0;
    *(uint32_t *)(out - 0x24u) = w4;
    *(uint32_t *)(out - 0xF28u) = act_us;
    *(uint32_t *)(out - 0x88u) = u32_to_f32(act_us);
}

static uint32_t lexp_pwr_start_common(uint32_t f32_us, uint32_t phase) {
    lexp.phase = phase;
    lexp.target_ms = lexp_f32_us_to_ms(f32_us);
    lexp.start_ms = app_get_ms();
    lexp.magic = LEXP_MAGIC;
    return stock_imager_pwr_start(f32_us);
}

uint32_t long_exp_pwr_start_light(uint32_t f32_us) {
    return lexp_pwr_start_common(f32_us, 1u);
}
HOOK_CALL(M_MECH_PWR_START_SITE, long_exp_pwr_start_light, M_IMAGER_PWR_START_OLD);

uint32_t long_exp_pwr_start_dark(uint32_t f32_us) {
    return lexp_pwr_start_common(f32_us, 2u);
}
HOOK_CALL(M_DARK_PWR_START_SITE, long_exp_pwr_start_dark, M_IMAGER_PWR_START_OLD);

// extended (>30s) exposure wait: bypass stock 60s timeout & allow race-free [OK] early close without drawing over LV
void long_exp_pwr_wait(void) {
    if (lexp.magic != LEXP_MAGIC || lexp.target_ms < 35000u) {
        lexp.magic = 0u;
        stock_imager_pwr_wait();
        return;
    }

    stock_psave_inhibit(PSAVE_LEXP_MASK);
    uint32_t ok_prev = (REG32(M_KEY0) >> 30) & 3u;
    uint32_t max_ms = lexp.target_ms + 5000u;
    uint32_t flgptn = 0u;
    uint32_t early = 0u;

    for (;;) {
        uint32_t elapsed = app_get_ms() - lexp.start_ms;
        uint32_t ok_now = (REG32(M_KEY0) >> 30) & 3u;
        if (lexp.phase == 1u && ok_now != 0u && ok_prev == 0u &&
            elapsed >= 500u && elapsed + 350u < lexp.target_ms) {
            early = 1u;
            break;
        }
        ok_prev = ok_now;

        flgptn = 0u;
        if (stock_timer_start(0x3Bu, 0x0Eu, 1u, &flgptn, 150u) == 0) break;
        if (elapsed >= max_ms) break;
    }

    stock_psave_release(PSAVE_LEXP_MASK);
    lexp.magic = 0u;

    if (early != 0u) {
        stock_alarm_stop(6u);
        stock_imager_pwr_wake();
        stock_dly_tsk(50u);
        uint32_t psr = hw_irq_save();
        stock_tmr32_stop(1u);
        hw_irq_restore(psr);
        uint32_t sh_flg = 0u;
        if (stock_pol_flg(0x40u, 0x1000u, 1u, &sh_flg) != 0) {
            uint32_t act_ms = app_get_ms() - lexp.start_ms;
            stock_shutter_close_isr();
            lexp_patch_exif_actual(act_ms);
        }
        lexp.exif_magic = 0u;
        return;
    }

    if (lexp.phase == 1u) lexp.exif_magic = 0u;
    if ((flgptn & 4u) == 0u) {
        stock_imager_pwr_wake();
        stock_alarm_stop(6u);
    }
}
HOOK_CALL(M_MECH_PWR_WAIT_SITE, long_exp_pwr_wait, M_IMAGER_PWR_WAIT_OLD);
HOOK_CALL(M_DARK_PWR_WAIT_SITE, long_exp_pwr_wait, M_IMAGER_PWR_WAIT_OLD);
