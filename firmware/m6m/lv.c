// live view: film CMCM @ live CCMatrix, film tone curve, mono routing & YCC plane capture
#include "dp2m.h"
#include "catalog.h"

volatile struct lv_planes lv_planes; /* written by lv_ycap_hook */

#define GAMMA_MAGIC 0x474D4131u
#define MCAS_MAGIC  0x4D434153u

static struct {
    volatile uint32_t magic;      /* volatile defeats GlobalOpt 1-byte narrowing on dirty boot .bss */
    const void *lut;              /* stock gamma for the current LV mode */
    uint32_t sz;
    uint32_t applied;             /* packed mode the B2Y gamma/MCAS currently holds */
    volatile uint32_t mcas_magic; /* MCAS_MAGIC when mcas_buf header is valid & MCAS is programmed */
    uint8_t mcas_idx;             /* programmed dp2m_lv_mcas index when mcas_magic == MCAS_MAGIC */
} gamma;
static uint8_t gamma_buf[1024] __attribute__((aligned(4)));

/* Im_B2Y_Ctrl_Multi_Axis (0xA009C3EC) parameter block: 0x1A8 B */
struct b2y_mcas {
    uint8_t  mcid[20];    /* +0x00 -> 0x60020540..0x6002054C */
    uint16_t mcyc[6];     /* +0x14 -> 0x60020506..0x60020510 (9-bit signed BT.601 Cb/Cr) */
    uint16_t mcb[16];     /* +0x20 -> 0x60020520..0x6002053E (sector boundary slopes) */
    int16_t  sec[12][15]; /* +0x40 -> 0x60020560 + s*0x20 (9 Q10 MCK + 6 MCL=0) */
};
_Static_assert(sizeof(struct b2y_mcas) == 0x1A8, "b2y_mcas size");
static struct b2y_mcas mcas_buf __attribute__((aligned(4)));

void lv_boot_reset(void) {
    gamma.magic = 0;
    gamma.lut = 0;
    gamma.sz = 0;
    gamma.applied = 0;
    gamma.mcas_magic = 0;
    gamma.mcas_idx = 0xFFu;
}

static const struct lv_look *look_of(uint32_t packed) {
    return (packed - FILM_MODE0 <= PACKED_MAX - FILM_MODE0) ? &dp2m_lv_looks[packed - FILM_MODE0] : 0;
}

static void mcas_fill_hdr(void) {
    static const uint8_t mcid[20] = { 0,1,2,3,3,3,4,5,6,6,6,7,8,9,9,9,10,11,0,0 };
    static const uint16_t mcyc[6] = { 0x01D5, 0x01AB, 0x0080, 0x0080, 0x0195, 0x01EB };
    static const uint16_t mcb4[4] = { 0x0800, 0x0512, 0x02ED, 0x02ED };
    memcpy(mcas_buf.mcid, mcid, sizeof mcid);
    memcpy(mcas_buf.mcyc, mcyc, sizeof mcyc);
    for (uint32_t i = 0; i < 16; i++) mcas_buf.mcb[i] = mcb4[i & 3u];
}

__attribute__((noinline, target("arm")))
static void mcas_unpack_arm(const int8_t * restrict q, int16_t * restrict d) {
    for (uint32_t s = 12u; s; s--, q += 6, d += 15) {
        int32_t o0 = (int32_t)q[0] * 8, o1 = (int32_t)q[1] * 8;
        d[0] = (int16_t)(1024 - o0 - o1); d[1] = (int16_t)o0; d[2] = (int16_t)o1;
        o0 = (int32_t)q[2] * 8; o1 = (int32_t)q[3] * 8;
        d[3] = (int16_t)o0; d[4] = (int16_t)(1024 - o0 - o1); d[5] = (int16_t)o1;
        o0 = (int32_t)q[4] * 8; o1 = (int32_t)q[5] * 8;
        d[6] = (int16_t)o0; d[7] = (int16_t)o1; d[8] = (int16_t)(1024 - o0 - o1);
        d[9] = 0; d[10] = 0; d[11] = 0; d[12] = 0; d[13] = 0; d[14] = 0;
    }
}

static void mcas_apply(const struct lv_look *l, uint32_t force, uint32_t no_mcas) {
    if (l && (l->flags & LV_MCAS) && !no_mcas) {
        uint8_t idx = l->aux;
        if (gamma.mcas_magic == MCAS_MAGIC) {
            if (!force && gamma.mcas_idx == idx) return;
        } else {
            mcas_fill_hdr();
        }
        mcas_unpack_arm(dp2m_lv_mcas[idx], mcas_buf.sec[0]);
        stock_b2y_set_mcas(1, &mcas_buf);
        gamma.mcas_idx = idx;
        gamma.mcas_magic = MCAS_MAGIC;
    } else if (gamma.mcas_magic == MCAS_MAGIC) {
        memset(mcas_buf.sec, 0, sizeof mcas_buf.sec);
        for (uint32_t s = 0; s < 12; s++) {
            mcas_buf.sec[s][0] = 1024;
            mcas_buf.sec[s][4] = 1024;
            mcas_buf.sec[s][8] = 1024;
        }
        /* program identity MCK before clearing MCID so sector-0 fallback stays identity */
        stock_b2y_set_mcas(1, &mcas_buf);
        stock_b2y_set_mcas(0, &mcas_buf);
        gamma.mcas_magic = 0;
        gamma.mcas_idx = 0xFFu;
    }
}

// knots at x = 0..128 step 16, 192..384 step 64, 512..1023 step 128 -> 256 BE words
__attribute__((noinline, target("arm")))
static void expand_knots(const uint8_t *k, uint32_t *out) {
    static const uint8_t shift[3] = { 4, 6, 7 }, count[3] = { 8, 4, 5 };
    for (uint32_t seg = 0; seg < 3; seg++) {
        uint32_t sh = shift[seg], words = 1u << (sh - 2u);
        for (uint32_t i = 0; i < count[seg]; i++, k++) {
            int32_t y0 = k[0], dy = (int32_t)k[1] - y0;
            int32_t acc = (y0 << sh) + (int32_t)(1u << (sh - 1u));
            for (uint32_t w = 0; w < words; w++) {
                uint32_t p0 = (uint8_t)(acc >> sh); acc += dy;
                uint32_t p1 = (uint8_t)(acc >> sh); acc += dy;
                uint32_t p2 = (uint8_t)(acc >> sh); acc += dy;
                uint32_t p3 = (uint8_t)(acc >> sh); acc += dy;
                *out++ = p0 << 24 | p1 << 16 | p2 << 8 | p3;
            }
        }
    }
}

static void gamma_apply(uint32_t packed, uint32_t no_mcas, uint32_t force) {
    const struct lv_look *l = look_of(packed);
    if (force || gamma.magic != GAMMA_MAGIC || (gamma.applied & 0xFFu) != packed) {
        if (l && (l->flags & LV_KNOTS)) {
            expand_knots(l->knots, (uint32_t *)(void *)gamma_buf);
            stock_b2y_set_gamma(0, gamma_buf, sizeof gamma_buf);
        } else if (gamma.magic == GAMMA_MAGIC && gamma.lut) {
            stock_b2y_set_gamma(0, gamma.lut, gamma.sz);
        }
    }
    mcas_apply(l, force, no_mcas);
    gamma.applied = packed | (no_mcas << 8);
}

// 0xA0039890: stock programs gamma only on LV mode change (ch 0; GMACTL bit 0 stays clear)
void lv_gamma_hook(uint32_t ch, const void *lut, uint32_t sz) {
    (void)ch;
    gamma.magic = GAMMA_MAGIC;
    gamma.lut = lut;
    gamma.sz = sz;
    uint32_t cm = stock_get_cm();
    gamma_apply(packed_cm(cm), color_paper_off(cm), 1u);
}
HOOK_CALL(M_LV_GAMMA_SITE, lv_gamma_hook, M_B2Y_GAMMA_OLD);

// 0xA003A1E6: runs on LV mode change or color-dirty (mode/paper setters), so tone curve/MCAS/tint follow live
void lv_mono_hook(uint32_t lv_mode, uint32_t cm) {
    uint32_t packed = packed_cm(cm), no_mcas = color_paper_off(cm);
    const struct film_info *f = film_of(cm);
    if (f) cm = f->mono ? 2u : 3u;
    stock_lv_mono(lv_mode, cm);
    const struct lv_look *l = look_of(packed);
    if (l && (l->flags & LV_TINT)) {
        const int8_t *t = dp2m_bw_tint[l->aux];
        uint8_t cfg[8] = { 0, 1, 0, 0, 0, 0, (uint8_t)t[0], (uint8_t)t[1] };
        stock_b2y_set_mono(cfg);
    }
    if (gamma.magic != GAMMA_MAGIC || (packed | (no_mcas << 8)) != gamma.applied) gamma_apply(packed, no_mcas, 0u);
}
HOOK_CALL(M_LV_MONO_SITE, lv_mono_hook, M_LV_MONO_OLD);

// per-frame ARM 3x3 q10 film CMCM x signed 12-bit live q7 CCMatrix (zero stack spills, ARMv5TE smlabb)
__attribute__((noinline, target("arm")))
static void lv_cmcm_mul_arm(const int16_t * restrict cm, const uint16_t * restrict rw, uint16_t * restrict out) {
    for (uint32_t j = 0; j < 3u; j++, rw++, out++) {
        int32_t c0 = (int32_t)((uint32_t)rw[0] << 20) >> 20;
        int32_t c1 = (int32_t)((uint32_t)rw[3] << 20) >> 20;
        int32_t c2 = (int32_t)((uint32_t)rw[6] << 20) >> 20;
        const int16_t *r = cm;
        for (uint32_t i = 0; i < 3u; i++, r += 3) {
            int32_t v = (r[0] * c0 + r[1] * c1 + r[2] * c2 + 512) >> 10;
            if (v > 2047) v = 2047; else if (v < -2047) v = -2047;
            out[i * 3u] = (uint16_t)v & 0x0FFFu;
        }
    }
}

// 0xA003A20A (every refresh): q10 film CMCM x live q7 CCMatrix, BT.601 Y row; mono films write q7 weights directly
void lv_cmcm_hook(uint32_t lv_mode, uint32_t cm) {
    const struct lv_look *l = look_of(packed_cm(cm));
    if (!l || !(l->flags & (LV_CMCM | LV_MONO_Q7))) {
        stock_lv_cmcm(lv_mode, cm);
        return;
    }
    uint16_t m[14];
    m[9] = 0x004D; m[10] = 0x0096; m[11] = 0x001D; m[12] = 2u << 8; m[13] = 0;
    if (l->flags & LV_MONO_Q7) {
        for (int k = 0; k < 9; k++) m[k] = (uint16_t)l->cmcm[k] & 0x0FFFu;
    } else {
        uint8_t raw[36] __attribute__((aligned(2)));
        if (lv_mode == 7u) stock_get_lv_cc7(raw);
        else stock_get_lv_ccn(raw);
        lv_cmcm_mul_arm(l->cmcm, (const uint16_t *)(const void *)(raw + 10), m);
    }
    stock_b2y_set_mat(m);
}
HOOK_CALL(M_LV_CMCM_SITE, lv_cmcm_hook, M_LV_CMCM_OLD);
