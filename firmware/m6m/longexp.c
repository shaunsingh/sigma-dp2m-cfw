// 45..600s timed long exposure (gated to M/S at 30"/15"), countdown pill hud, [DISP] toggle, and race-free [OK] early-close
#include "dp2m.h"

#define LEXP_MAGIC      0x4C455850u /* "LEXP" */
#define LEXP_EXIF_MAGIC 0x4C455846u /* "LEXF" */
#define CACHED_DFS_MAGIC 0x43444653u
#define CACHED_DFS_TTL_MS 300000u
#define DARK_CACHE_SEM 0x2A
#define PSAVE_LEXP_MASK 0x20000000u
#define LEXP_FB_W       640u
#define LEXP_PILL_X     120u
#define LEXP_PILL_Y     368u
#define LEXP_PILL_W     400u
#define LEXP_PILL_H     40u

static const uint32_t long_exp_f32[9] = {
    0x42340000u, 0x42700000u, 0x42B40000u, 0x42F00000u, 0x43340000u,
    0x43700000u, 0x43960000u, 0x43F00000u, 0x44160000u,
};
static const uint16_t long_exp_secs[9] = {
    45u, 60u, 90u, 120u, 180u, 240u, 300u, 480u, 600u,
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

// only engage in M or S mode when shutter dial is parked at 30" (idx 0) .. 15" (idx 3)
uint32_t long_exp_active_idx(void) {
    uint32_t idx = iq_get_long_exp();
    if (idx == 0u || idx > 9u) return 0u;
    uint32_t emode = stock_get_expo_mode();
    if (emode == 4u || emode == 8u) return 0u;
    uint32_t sub = stock_get_expo_sub();
    if (sub != 1u && sub != 4u) return 0u;
    return stock_nv_get_tv() <= 3u ? idx : 0u;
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

static const uint8_t lexp_font[23][7] = {
    { 0x0Eu, 0x11u, 0x13u, 0x15u, 0x19u, 0x11u, 0x0Eu },
    { 0x04u, 0x0Cu, 0x04u, 0x04u, 0x04u, 0x04u, 0x0Eu },
    { 0x0Eu, 0x11u, 0x01u, 0x02u, 0x04u, 0x08u, 0x1Fu },
    { 0x0Eu, 0x11u, 0x01u, 0x06u, 0x01u, 0x11u, 0x0Eu },
    { 0x02u, 0x06u, 0x0Au, 0x12u, 0x1Fu, 0x02u, 0x02u },
    { 0x1Fu, 0x10u, 0x1Eu, 0x01u, 0x01u, 0x11u, 0x0Eu },
    { 0x06u, 0x08u, 0x10u, 0x1Eu, 0x11u, 0x11u, 0x0Eu },
    { 0x1Fu, 0x01u, 0x02u, 0x04u, 0x08u, 0x08u, 0x08u },
    { 0x0Eu, 0x11u, 0x11u, 0x0Eu, 0x11u, 0x11u, 0x0Eu },
    { 0x0Eu, 0x11u, 0x11u, 0x0Fu, 0x01u, 0x02u, 0x0Cu },
    { 0x00u, 0x04u, 0x04u, 0x00u, 0x04u, 0x04u, 0x00u },
    { 0x01u, 0x02u, 0x02u, 0x04u, 0x08u, 0x08u, 0x10u },
    { 0x1Fu, 0x10u, 0x10u, 0x1Eu, 0x10u, 0x10u, 0x1Fu },
    { 0x11u, 0x11u, 0x0Au, 0x04u, 0x0Au, 0x11u, 0x11u },
    { 0x1Eu, 0x11u, 0x11u, 0x1Eu, 0x10u, 0x10u, 0x10u },
    { 0x1Cu, 0x12u, 0x11u, 0x11u, 0x11u, 0x12u, 0x1Cu },
    { 0x0Eu, 0x11u, 0x11u, 0x1Fu, 0x11u, 0x11u, 0x11u },
    { 0x1Eu, 0x11u, 0x11u, 0x1Eu, 0x14u, 0x12u, 0x11u },
    { 0x11u, 0x12u, 0x14u, 0x18u, 0x14u, 0x12u, 0x11u },
    { 0x11u, 0x19u, 0x15u, 0x13u, 0x11u, 0x11u, 0x11u },
    { 0x0Eu, 0x11u, 0x11u, 0x11u, 0x11u, 0x11u, 0x0Eu },
    { 0x0Fu, 0x10u, 0x10u, 0x0Eu, 0x01u, 0x01u, 0x1Eu },
    { 0x1Fu, 0x04u, 0x04u, 0x04u, 0x04u, 0x04u, 0x04u },
};

static int32_t lexp_glyph_idx(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    static const char map[] = ":/EXPDARKNOST";
    for (int32_t i = 0; i < 13; i++)
        if (map[i] == c) return 10 + i;
    return -1;
}

static void lexp_draw_str(uint32_t x, uint32_t y, const char *s, uint16_t fg) {
    volatile uint16_t *fb = (volatile uint16_t *)ARGB_FB_ADDR;
    for (; *s; s++, x += 12u) {
        int32_t gi = lexp_glyph_idx(*s);
        if (gi < 0) continue;
        const uint8_t *g = lexp_font[gi];
        for (uint32_t r = 0u; r < 7u; r++) {
            uint8_t bits = g[r];
            uint32_t py = y + (r << 1);
            volatile uint16_t *row0 = fb + py * LEXP_FB_W + x;
            volatile uint16_t *row1 = row0 + LEXP_FB_W;
            for (uint32_t c = 0u; c < 5u; c++) {
                if (bits & (0x10u >> c)) {
                    uint32_t cx = c << 1;
                    row0[cx] = fg;
                    row0[cx + 1u] = fg;
                    row1[cx] = fg;
                    row1[cx + 1u] = fg;
                }
            }
        }
    }
}

static char *lexp_fmt_mmss(char *p, uint32_t sec) {
    uint32_t m = sec / 60u;
    uint32_t s = sec - m * 60u;
    if (m > 99u) m = 99u;
    *p++ = (char)('0' + (m / 10u));
    *p++ = (char)('0' + (m % 10u));
    *p++ = ':';
    *p++ = (char)('0' + (s / 10u));
    *p++ = (char)('0' + (s % 10u));
    return p;
}

static void lexp_hud_draw(uint32_t phase, uint32_t el_sec, uint32_t tot_sec) {
    uint16_t fg = phase == 2u ? 0x5BFFu : 0xFA3Fu;
    uint16_t bar = phase == 2u ? 0x49EFu : 0xF82Fu;
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, LEXP_PILL_H, 0x000Cu);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, 1u, 0x444Du);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y + LEXP_PILL_H - 1u, LEXP_PILL_W, 1u, 0x444Du);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, 1u, LEXP_PILL_H, 0x444Du);
    fill_argb(LEXP_PILL_X + LEXP_PILL_W - 1u, LEXP_PILL_Y, 1u, LEXP_PILL_H, 0x444Du);

    char buf[32], *p = buf;
    if (phase == 2u) {
        static const char lbl[] = "DARK NR ";
        for (uint32_t i = 0u; i < 8u; i++) *p++ = lbl[i];
    } else {
        static const char lbl[] = "EXP ";
        for (uint32_t i = 0u; i < 4u; i++) *p++ = lbl[i];
    }
    p = lexp_fmt_mmss(p, el_sec);
    *p++ = '/';
    p = lexp_fmt_mmss(p, tot_sec);
    if (phase == 1u) {
        static const char hint[] = "  OK:STOP";
        for (uint32_t i = 0u; i < 9u; i++) *p++ = hint[i];
    }
    *p = 0;

    uint32_t n = (uint32_t)(p - buf);
    uint32_t tx = LEXP_PILL_X + ((LEXP_PILL_W - n * 12u) >> 1);
    lexp_draw_str(tx, LEXP_PILL_Y + 8u, buf, fg);

    const uint32_t bx = LEXP_PILL_X + 16u;
    const uint32_t bw = LEXP_PILL_W - 32u;
    fill_argb(bx, LEXP_PILL_Y + 30u, bw, 4u, 0x333Du);
    uint32_t fw = tot_sec != 0u ? (bw * el_sec) / tot_sec : 0u;
    if (fw > bw) fw = bw;
    if (fw != 0u) fill_argb(bx, LEXP_PILL_Y + 30u, fw, 4u, bar);

    hw_dcache_clean();
    stock_flush_rect((int32_t)LEXP_PILL_X, (int32_t)LEXP_PILL_Y,
                     (int32_t)(LEXP_PILL_X + LEXP_PILL_W), (int32_t)(LEXP_PILL_Y + LEXP_PILL_H));
    stock_argb_commit();
}

static void lexp_hud_clear(void) {
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, LEXP_PILL_H, 0u);
    hw_dcache_clean();
    stock_flush_rect((int32_t)LEXP_PILL_X, (int32_t)LEXP_PILL_Y,
                     (int32_t)(LEXP_PILL_X + LEXP_PILL_W), (int32_t)(LEXP_PILL_Y + LEXP_PILL_H));
    stock_argb_commit();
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

void long_exp_pwr_wait(void) {
    if (lexp.magic != LEXP_MAGIC || lexp.target_ms < 2000u) {
        lexp.magic = 0u;
        stock_imager_pwr_wait();
        return;
    }

    stock_psave_inhibit(PSAVE_LEXP_MASK);
    uint32_t ok_prev = (REG32(M_KEY0) >> 30) & 3u;
    uint32_t disp_prev = (REG32(M_KEY0) >> 18) & 3u;
    uint32_t hud_hidden = 0u;
    uint32_t hud_drawn = 0u;
    uint32_t last_sec = 0xFFFFFFFFu;
    uint32_t tot_sec = (lexp.target_ms + 500u) / 1000u;
    uint32_t max_ms = lexp.target_ms + 5000u;
    uint32_t flgptn = 0u;
    uint32_t early = 0u;

    for (;;) {
        uint32_t elapsed = app_get_ms() - lexp.start_ms;
        uint32_t el_sec = elapsed / 1000u;
        if (el_sec > tot_sec) el_sec = tot_sec;

        uint32_t disp_now = (REG32(M_KEY0) >> 18) & 3u;
        if (disp_now != 0u && disp_prev == 0u) {
            hud_hidden ^= 1u;
            last_sec = 0xFFFFFFFFu;
            if (hud_hidden != 0u && hud_drawn != 0u) {
                lexp_hud_clear();
                hud_drawn = 0u;
            }
        }
        disp_prev = disp_now;

        if (hud_hidden == 0u && el_sec != last_sec) {
            lexp_hud_draw(lexp.phase, el_sec, tot_sec);
            last_sec = el_sec;
            hud_drawn = 1u;
        }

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

    if (hud_drawn != 0u) lexp_hud_clear();
    stock_psave_release(PSAVE_LEXP_MASK);
    lexp.magic = 0u;

    if (early != 0u) {
        stock_alarm_stop(6u);
        stock_imager_pwr_wake();
        stock_dly_tsk(50u);
        // user-mode-safe irq mask via swi 7 / swi 6 (raw msr cpsr_c is a no-op in arm user mode)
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
