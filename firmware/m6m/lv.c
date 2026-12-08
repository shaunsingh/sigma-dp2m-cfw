// live view: film CMCM @ live CCMatrix, film tone curve, mono routing, -5..+5 effect strength & YCC plane capture
#include "dp2m.h"
#include "catalog.h"

volatile struct lv_planes lv_planes; /* written by lv_ycap_hook */

#define GAMMA_MAGIC   0x474D4131u
#define MCAS_MAGIC    0x4D434153u
#define LV_BOOT_MAGIC 0x4C564231u

// Q8 effect alpha indexed by raw NVRAM enum: 0=0 (1.0x), 1..5=+1..+5 (1.1x..1.5x), 6..10=-1..-5 (0.85x..0.25x)
const uint16_t dp2m_effect_alpha_q8[11] = {
    256u, 282u, 307u, 333u, 358u, 384u, 218u, 179u, 141u, 102u, 64u,
};

// stock DP2M color mode CMCMs (cm=4..8: Vivid, Neutral, Portrait, Landscape, FOV Classic Blue)
static const int16_t stock_cmcm_q10[5][9] = {
    { 1331, -246,  -61,  -41, 1147,  -82,  -20,  -82, 1126 },
    {  911,  112,   20,   26,  974,   24,   31,   11,  983 },
    {  971,   86,  -33,    6, 1015,    3,    7,   62,  983 },
    { 1267, -124, -119,   -2, 1156, -130,    4,    4, 1016 },
    { 1591,  366, -933,  376, 1529, -881,  126,  181,  717 },
};

static inline uint32_t lv_effect_str(void) {
    uint32_t s = REG8(NV_CM_EFFECT);
    return s <= 10u ? s : 0u;
}

static struct {
    volatile uint32_t magic;      /* +0x00: volatile defeats GlobalOpt 1-byte narrowing on dirty boot .bss */
    const void *lut;              /* +0x04: stock gamma for the current LV mode */
    uint32_t sz;                  /* +0x08 */
    uint32_t applied;             /* +0x0C: packed | (no_mcas << 8) | (str << 12) currently programmed */
    volatile uint32_t mcas_magic; /* +0x10: MCAS_MAGIC when mcas_buf header is valid & MCAS is programmed */
    uint8_t mcas_idx;             /* +0x14: programmed dp2m_lv_mcas index when mcas_magic == MCAS_MAGIC */
    uint8_t mcas_str;             /* +0x15: programmed effect strength when mcas_magic == MCAS_MAGIC */
    volatile uint32_t boot_magic; /* +0x18: LV_BOOT_MAGIC once initialized on this boot */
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

static struct {
    uint32_t mat_key;   /* 0x80000000 | (lv_mode << 16) | (packed << 8) | str when valid */
    uint32_t bcm_key;   /* 0x80000000 | (packed << 8) | str when bcm[] is valid */
    int16_t  bcm[9];    /* cached blended Q10 CMCM */
    uint16_t raw_cc[9]; /* cached raw[10..27] from last stock_get_lv_cc{7,n} */
} cmcm_cache;

/* NAND-loaded .data boot gate: 1 = fresh boot, 2 = early lv_gamma_hook captured stock LUT, 3 = ready */
static volatile uint8_t lv_boot_state = 1u;

__attribute__((section(".applet.text"), minsize, noinline))
static void lv_force_reset(void) {
    gamma.magic = 0;
    gamma.lut = 0;
    gamma.sz = 0;
    gamma.applied = 0;
    gamma.mcas_magic = 0;
    gamma.mcas_idx = 0xFFu;
    gamma.mcas_str = 0xFFu;
    cmcm_cache.mat_key = 0u;
    cmcm_cache.bcm_key = 0u;
    gamma.boot_magic = LV_BOOT_MAGIC;
}

__attribute__((section(".applet.text"), minsize))
void lv_boot_reset(void) {
    if (lv_boot_state == 2u && gamma.boot_magic == LV_BOOT_MAGIC && gamma.magic == GAMMA_MAGIC) {
        gamma.applied = 0;
        gamma.mcas_magic = 0;
        gamma.mcas_idx = 0xFFu;
        gamma.mcas_str = 0xFFu;
        cmcm_cache.mat_key = 0u;
        cmcm_cache.bcm_key = 0u;
        return;
    }
    lv_force_reset();
}

__attribute__((section(".applet.text"), minsize))
void lv_mark_ready(void) {
    uint8_t was_early = lv_boot_state == 2u;
    cmcm_cache.mat_key = 0u;
    cmcm_cache.bcm_key = 0u;
    lv_boot_state = 3u;
    if (was_early) stock_lv_refresh();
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

static inline int32_t clamp_i32(int32_t v, int32_t lo, int32_t hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

__attribute__((noinline, target("arm")))
static void mcas_unpack_arm(const int8_t * restrict q, int16_t * restrict d, uint32_t alpha) {
    for (uint32_t s = 12u; s; s--, q += 6, d += 15) {
        int32_t o0 = (int32_t)q[0] * 8, o1 = (int32_t)q[1] * 8;
        if (alpha != 256u) {
            o0 = clamp_i32((o0 * (int32_t)alpha + 128) >> 8, -1024, 1024);
            o1 = clamp_i32((o1 * (int32_t)alpha + 128) >> 8, -1024, 1024);
        }
        d[0] = (int16_t)(1024 - o0 - o1); d[1] = (int16_t)o0; d[2] = (int16_t)o1;
        o0 = (int32_t)q[2] * 8; o1 = (int32_t)q[3] * 8;
        if (alpha != 256u) {
            o0 = clamp_i32((o0 * (int32_t)alpha + 128) >> 8, -1024, 1024);
            o1 = clamp_i32((o1 * (int32_t)alpha + 128) >> 8, -1024, 1024);
        }
        d[3] = (int16_t)o0; d[4] = (int16_t)(1024 - o0 - o1); d[5] = (int16_t)o1;
        o0 = (int32_t)q[4] * 8; o1 = (int32_t)q[5] * 8;
        if (alpha != 256u) {
            o0 = clamp_i32((o0 * (int32_t)alpha + 128) >> 8, -1024, 1024);
            o1 = clamp_i32((o1 * (int32_t)alpha + 128) >> 8, -1024, 1024);
        }
        d[6] = (int16_t)o0; d[7] = (int16_t)o1; d[8] = (int16_t)(1024 - o0 - o1);
        d[9] = 0; d[10] = 0; d[11] = 0; d[12] = 0; d[13] = 0; d[14] = 0;
    }
}

static void mcas_apply(const struct lv_look *l, uint32_t force, uint32_t no_mcas, uint32_t str) {
    uint32_t mcas_valid = gamma.boot_magic == LV_BOOT_MAGIC && gamma.mcas_magic == MCAS_MAGIC;
    if (l && (l->flags & LV_MCAS) && !no_mcas) {
        uint8_t idx = l->aux;
        if (mcas_valid) {
            if (!force && gamma.mcas_idx == idx && gamma.mcas_str == str) return;
        } else {
            mcas_fill_hdr();
        }
        mcas_unpack_arm(dp2m_lv_mcas[idx], mcas_buf.sec[0], dp2m_effect_alpha_q8[str]);
        stock_b2y_set_mcas(1, &mcas_buf);
        gamma.mcas_idx = idx;
        gamma.mcas_str = (uint8_t)str;
        gamma.mcas_magic = MCAS_MAGIC;
    } else if (mcas_valid) {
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
        gamma.mcas_str = 0xFFu;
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

static inline uint32_t gamma_str(const struct lv_look *l, uint32_t packed, uint32_t no_mcas, uint32_t str) {
    if (!l || !(l->flags & LV_KNOTS) || no_mcas) return 0u;
    return (packed >= PACKED_DUOTONE0 && packed <= PACKED_DUOTONE_END && str <= 5u) ? 0u : str;
}

static inline uint32_t gamma_key(const struct lv_look *l, uint32_t packed, uint32_t no_mcas, uint32_t str) {
    return packed | (no_mcas << 8) | (gamma_str(l, packed, no_mcas, str) << 12);
}

__attribute__((minsize))
static void gamma_apply(uint32_t packed, uint32_t no_mcas, uint32_t str, uint32_t force) {
    const struct lv_look *l = look_of(packed);
    uint32_t gstr = gamma_str(l, packed, no_mcas, str);
    uint32_t key = gamma_key(l, packed, no_mcas, str);
    uint32_t gamma_valid = gamma.boot_magic == LV_BOOT_MAGIC && gamma.magic == GAMMA_MAGIC;
    if (force || !gamma_valid || gamma.applied != key) {
        if (l && (l->flags & LV_KNOTS)) {
            if (gstr) {
                uint8_t bk[18];
                int32_t alpha = (int32_t)dp2m_effect_alpha_q8[gstr];
                int32_t prev = 0;
                for (uint32_t j = 0; j < 18u; j++) {
                    int32_t b = dp2m_lv_std_knots[j];
                    int32_t v = b + ((alpha * ((int32_t)l->knots[j] - b) + 128) >> 8);
                    v = clamp_i32(v, prev, 255);
                    bk[j] = (uint8_t)v;
                    prev = v;
                }
                expand_knots(bk, (uint32_t *)(void *)gamma_buf);
            } else {
                expand_knots(l->knots, (uint32_t *)(void *)gamma_buf);
            }
            stock_b2y_set_gamma(0, gamma_buf, sizeof gamma_buf);
        } else if (gamma_valid && gamma.lut) {
            stock_b2y_set_gamma(0, gamma.lut, gamma.sz);
        }
        gamma.applied = key;
    }
    mcas_apply(l, force, no_mcas, str);
}

// 0xA0039890: stock programs gamma only on LV mode change (ch 0; GMACTL bit 0 stays clear)
__attribute__((minsize))
void lv_gamma_hook(uint32_t ch, const void *lut, uint32_t sz) {
    boot_mark(2u);
    if (lv_boot_state == 1u || gamma.boot_magic != LV_BOOT_MAGIC) lv_force_reset();
    cmcm_cache.mat_key = 0u;
    cmcm_cache.bcm_key = 0u;
    gamma.magic = GAMMA_MAGIC;
    gamma.lut = lut;
    gamma.sz = sz;
    if (lv_boot_state != 3u) {
        /* defer custom gamma/MCAS until labels_boot completes after WaitLVStabization */
        lv_boot_state = 2u;
        gamma.applied = 0u;
        stock_b2y_set_gamma(ch, lut, sz);
        return;
    }
    uint32_t cm = stock_get_cm();
    gamma_apply(packed_cm(cm), neg_no_paper(cm), lv_effect_str(), 1u);
}
HOOK_CALL(M_LV_GAMMA_SITE, lv_gamma_hook, M_B2Y_GAMMA_OLD);

// 0xA003A1E6: runs on LV mode change or color-dirty (mode/paper/effect setters), so tone curve/MCAS/tint follow live
__attribute__((minsize))
void lv_mono_hook(uint32_t lv_mode, uint32_t cm) {
    boot_mark(3u);
    cmcm_cache.mat_key = 0u;
    cmcm_cache.bcm_key = 0u;
    uint32_t orig_cm = cm;
    const struct film_info *f = film_of(cm);
    if (f) cm = f->mono ? 2u : 3u;
    stock_lv_mono(lv_mode, cm);
    if (lv_boot_state != 3u) return;
    uint32_t packed = packed_cm(orig_cm), no_mcas = neg_no_paper(orig_cm), str = lv_effect_str();
    const struct lv_look *l = look_of(packed);
    int32_t cb = 0, cr = 0, do_tint = 0;
    if (orig_cm == 1u && str) {
        cb = -20; cr = 20; do_tint = 1;
    } else if (l && (l->flags & LV_TINT) && packed < PACKED_DUOTONE0) {
        const int8_t *t = dp2m_bw_tint[l->aux];
        cb = t[0]; cr = t[1]; do_tint = 1;
    }
    if (do_tint) {
        if (str) {
            int32_t alpha = (int32_t)dp2m_effect_alpha_q8[str];
            cb = clamp_i32((cb * alpha + 128) >> 8, -127, 127);
            cr = clamp_i32((cr * alpha + 128) >> 8, -127, 127);
        }
        uint8_t cfg[8] = { 0, 1, 0, 0, 0, 0, (uint8_t)(int8_t)cb, (uint8_t)(int8_t)cr };
        stock_b2y_set_mono(cfg);
    }
    gamma_apply(packed, no_mcas, str, 0u);
}
HOOK_CALL(M_LV_MONO_SITE, lv_mono_hook, M_LV_MONO_OLD);

// per-frame ARM 3x3 q10 film CMCM x signed 12-bit live q7 CCMatrix (zero-wait-state ITCM, ARMv5TE smlabb)
__attribute__((noinline, target("arm"), section(".itcm.lv_cmcm_mul_arm")))
static void lv_cmcm_mul_arm(const int16_t * restrict cm, const uint16_t * restrict rw, uint16_t * restrict out) {
    for (uint32_t j = 0; j < 3u; j++, rw++, out++) {
        int16_t c0 = (int16_t)((int32_t)((uint32_t)rw[0] << 20) >> 20);
        int16_t c1 = (int16_t)((int32_t)((uint32_t)rw[3] << 20) >> 20);
        int16_t c2 = (int16_t)((int32_t)((uint32_t)rw[6] << 20) >> 20);
        const int16_t *r = cm;
        for (uint32_t i = 0; i < 3u; i++, r += 3) {
            int32_t v = (r[0] * c0 + r[1] * c1 + r[2] * c2 + 512) >> 10;
            if (v > 2047) v = 2047; else if (v < -2047) v = -2047;
            out[i * 3u] = (uint16_t)v & 0x0FFFu;
        }
    }
}

// stock cm=4..8 right-multiply: signed 12-bit live q7 CCMatrix @ q10 stock CMCM
__attribute__((noinline, minsize))
static void lv_cmcm_rmul(const uint16_t * restrict rw, const int16_t * restrict cm, uint16_t * restrict out) {
    for (uint32_t i = 0; i < 3u; i++, rw += 3, out += 3) {
        int32_t c0 = ((int32_t)((uint32_t)rw[0] << 20)) >> 20;
        int32_t c1 = ((int32_t)((uint32_t)rw[1] << 20)) >> 20;
        int32_t c2 = ((int32_t)((uint32_t)rw[2] << 20)) >> 20;
        for (uint32_t j = 0; j < 3u; j++) {
            int32_t v = (c0 * cm[j] + c1 * cm[3u + j] + c2 * cm[6u + j] + 512) >> 10;
            out[j] = (uint16_t)clamp_i32(v, -2047, 2047) & 0x0FFFu;
        }
    }
}

__attribute__((noinline, minsize))
static void blend_cmcm_q10(const int16_t *src, int16_t *dst, uint32_t str, uint32_t mono) {
    int32_t alpha = (int32_t)dp2m_effect_alpha_q8[str];
    if (mono) {
        int32_t w0 = clamp_i32(306 + ((alpha * ((int32_t)src[0] - 306) + 128) >> 8), 0, 1024);
        int32_t w2 = clamp_i32(117 + ((alpha * ((int32_t)src[2] - 117) + 128) >> 8), 0, 1024 - w0);
        int32_t w1 = 1024 - w0 - w2;
        for (uint32_t i = 0; i < 3u; i++) {
            dst[i * 3u + 0u] = (int16_t)w0;
            dst[i * 3u + 1u] = (int16_t)w1;
            dst[i * 3u + 2u] = (int16_t)w2;
        }
        return;
    }
    for (uint32_t i = 0; i < 3u; i++) {
        const int16_t *sr = src + i * 3u;
        int16_t *dr = dst + i * 3u;
        int32_t sum = (int32_t)sr[0] + sr[1] + sr[2];
        for (uint32_t j = 0; j < 3u; j++) {
            int32_t id = (i == j) ? 1024 : 0;
            dr[j] = (int16_t)clamp_i32(id + ((alpha * ((int32_t)sr[j] - id) + 128) >> 8), -4095, 4095);
        }
        if (sum == 1024) {
            int32_t d = 1024;
            for (uint32_t j = 0; j < 3u; j++)
                if (j != i) d -= dr[j];
            dr[i] = (int16_t)clamp_i32(d, -4095, 4095);
        }
    }
}

#if DP2M_BW_FILTERS
// normalized q10 wratten b&w optical filter rows (sum == 1024 -> 0.00 ev neutral gray)
static const int16_t bw_flt_cmcm_q10[5][9] = {
    {  430,  563,   31,  430,  563,   31,  430,  563,   31 }, /* Yellow #8 */
    {  666,  358,    0,  666,  358,    0,  666,  358,    0 }, /* Orange #21 */
    {  901,  143,  -20,  901,  143,  -20,  901,  143,  -20 }, /* Red #25 */
    {  143,  819,   62,  143,  819,   62,  143,  819,   62 }, /* Green #11 */
    { 1147,  -61,  -62, 1147,  -61,  -62, 1147,  -61,  -62 }, /* Deep Red #29 */
};
#endif

// 0xA003A20A (every refresh): q10 film CMCM x live q7 CCMatrix, BT.601 Y row; mono films write q7 weights directly
__attribute__((minsize))
void lv_cmcm_hook(uint32_t lv_mode, uint32_t cm) {
    boot_mark(4u);
    if (lv_boot_state != 3u) {
        const struct film_info *f = film_of(cm);
        if (f) cm = f->mono ? 2u : 3u;
        cmcm_cache.mat_key = 0u;
        stock_lv_cmcm(lv_mode, cm);
        return;
    }
    uint32_t str = lv_effect_str();
    uint32_t packed = packed_cm(cm);
    const struct lv_look *l = look_of(packed);
    const struct film_info *fm = film_of(cm);
    uint32_t bw_flt = (cm == 1u || cm == 2u || (fm && fm->mono)) ? iq_get_bw_filter() : 0u;
    const int16_t *cmcm_src = 0;
    uint32_t is_mono_cmcm = 0u;
    uint32_t is_stock = 0u;
    uint32_t is_stock_blend = 0u;
    uint32_t is_top_mono = (bw_flt == 6u) || (bw_flt == 0u && packed == PACKED_BTOP);
    if (is_top_mono) {
        /* direct Q7 pure Foveon top-layer luminance (bypasses CCMatrix) */
#if DP2M_BW_FILTERS
    } else if (bw_flt != 0u) {
        cmcm_src = bw_flt_cmcm_q10[bw_flt - 1u];
        is_mono_cmcm = 1u;
#endif
    } else if (!l || !(l->flags & (LV_CMCM | LV_MONO_Q7))) {
        if (str && cm >= 4u && cm <= 8u) {
            cmcm_src = stock_cmcm_q10[cm - 4u];
            is_stock_blend = 1u;
        } else if (lv_mode == 7u) {
            cmcm_cache.mat_key = 0u;
            stock_lv_cmcm(lv_mode, cm);
            return;
        } else {
            is_stock = 1u;
        }
    } else if (l->flags & LV_CMCM) {
        cmcm_src = l->cmcm;
        is_mono_cmcm = (fm && fm->mono) ? 1u : 0u;
    }

    uint32_t cache_ok = (gamma.boot_magic == LV_BOOT_MAGIC);
    uint32_t mkey = is_stock
        ? (0x40000000u | ((lv_mode & 0x7FFFu) << 16) | (((cm - 1u < 8u) ? cm : 3u) << 8))
        : (0x80000000u | ((lv_mode & 0x7FFFu) << 16) | (packed << 8) | (bw_flt << 4) | str);
    uint16_t m[14];
    if (!cmcm_src && !is_stock) {
        if (cache_ok && cmcm_cache.mat_key == mkey) return;
        if (is_top_mono) {
            for (uint32_t i = 0; i < 3u; i++) {
                m[i * 3u + 0u] = 0u;
                m[i * 3u + 1u] = 0u;
                m[i * 3u + 2u] = 128u;
            }
        } else if (str) {
            int32_t alpha = (int32_t)dp2m_effect_alpha_q8[str];
            int32_t w0 = clamp_i32(38 + ((alpha * ((int32_t)l->cmcm[0] - 38) + 128) >> 8), 0, 128);
            int32_t w2 = clamp_i32(15 + ((alpha * ((int32_t)l->cmcm[2] - 15) + 128) >> 8), 0, 128 - w0);
            int32_t w1 = 128 - w0 - w2;
            for (uint32_t i = 0; i < 3u; i++) {
                m[i * 3u + 0u] = (uint16_t)w0 & 0x0FFFu;
                m[i * 3u + 1u] = (uint16_t)w1 & 0x0FFFu;
                m[i * 3u + 2u] = (uint16_t)w2 & 0x0FFFu;
            }
        } else {
            for (int k = 0; k < 9; k++) m[k] = (uint16_t)l->cmcm[k] & 0x0FFFu;
        }
    } else {
        uint8_t raw[36] __attribute__((aligned(2)));
        if (lv_mode == 7u) stock_get_lv_cc7(raw);
        else stock_get_lv_ccn(raw);
        const uint16_t *cc = (const uint16_t *)(const void *)(raw + 10);
        if (cache_ok && cmcm_cache.mat_key == mkey) {
            uint32_t diff = 0u;
            for (uint32_t k = 0; k < 9u; k++)
                diff |= (uint32_t)(cc[k] ^ cmcm_cache.raw_cc[k]);
            if (!diff) return;
        }
        if (is_stock) {
            cmcm_cache.mat_key = 0u;
            stock_lv_cmcm(lv_mode, cm);
        } else {
            if (str && bw_flt == 0u) {
                uint32_t bkey = 0x80000000u | (packed << 8) | str;
                if (!cache_ok || cmcm_cache.bcm_key != bkey) {
                    blend_cmcm_q10(cmcm_src, cmcm_cache.bcm, str, is_mono_cmcm);
                    if (cache_ok) cmcm_cache.bcm_key = bkey;
                }
                cmcm_src = cmcm_cache.bcm;
            }
            if (is_stock_blend) lv_cmcm_rmul(cc, cmcm_src, m);
            else {
                void (*fn)(const int16_t * restrict, const uint16_t * restrict, uint16_t * restrict) = lv_cmcm_mul_arm;
                __asm__("" : "+r"(fn));
                fn(cmcm_src, cc, m);
            }
        }
        if (cache_ok) memcpy(cmcm_cache.raw_cc, cc, sizeof cmcm_cache.raw_cc);
    }
    if (!is_stock) {
        m[9] = 0x004D; m[10] = 0x0096; m[11] = 0x001D; m[12] = 2u << 8; m[13] = 0;
        stock_b2y_set_mat(m);
    }
    if (cache_ok) cmcm_cache.mat_key = mkey;
}
HOOK_CALL(M_LV_CMCM_SITE, lv_cmcm_hook, M_LV_CMCM_OLD);
