// electronic-only fast shutter (1/2000s @ f/2.8..f/4 and 1/2500s..1/8000s at all apertures),
// two-layer mechanical leaf-shutter safety clamp, sub-row ceil + fpga dgain comp, and 45..600s timed long exposure
#include "dp2m.h"

#define FS_TEXT __attribute__((section(".code_text")))
#define FS_COLD __attribute__((section(".x3f_text"), minsize))

// 55-entry tv lookup table (55 x 20 B = 1,100 B in data cave)
// [0..48] match stock tv_tbl_49 (30"..1/2000s); [49..54] extend to 1/2500s..1/8000s (0x31..0x36)
struct tv_entry {
    int32_t tv_q16;
    int32_t th_q16;
    uint16_t id;
    uint16_t pad;
    uint32_t num;
    uint32_t den;
};
_Static_assert(sizeof(struct tv_entry) == 20u, "tv_entry stride must be 20 B");

static const struct tv_entry tv_tbl_ext[55] = {
    { (int32_t)0xFFFB0000u, (int32_t)0xFFFB2AAAu, 0x00u, 0u, 300u, 10u },
    { (int32_t)0xFFFB5556u, (int32_t)0xFFFB8000u, 0x01u, 0u, 250u, 10u },
    { (int32_t)0xFFFBAAABu, (int32_t)0xFFFBD555u, 0x02u, 0u, 200u, 10u },
    { (int32_t)0xFFFC0000u, (int32_t)0xFFFC2AAAu, 0x03u, 0u, 150u, 10u },
    { (int32_t)0xFFFC5556u, (int32_t)0xFFFC8000u, 0x04u, 0u, 130u, 10u },
    { (int32_t)0xFFFCAAABu, (int32_t)0xFFFCD555u, 0x05u, 0u, 100u, 10u },
    { (int32_t)0xFFFD0000u, (int32_t)0xFFFD2AAAu, 0x06u, 0u, 80u, 10u },
    { (int32_t)0xFFFD5556u, (int32_t)0xFFFD8000u, 0x07u, 0u, 60u, 10u },
    { (int32_t)0xFFFDAAABu, (int32_t)0xFFFDD555u, 0x08u, 0u, 50u, 10u },
    { (int32_t)0xFFFE0000u, (int32_t)0xFFFE2AAAu, 0x09u, 0u, 40u, 10u },
    { (int32_t)0xFFFE5556u, (int32_t)0xFFFE8000u, 0x0Au, 0u, 32u, 10u },
    { (int32_t)0xFFFEAAABu, (int32_t)0xFFFED555u, 0x0Bu, 0u, 25u, 10u },
    { (int32_t)0xFFFF0000u, (int32_t)0xFFFF2AAAu, 0x0Cu, 0u, 20u, 10u },
    { (int32_t)0xFFFF5556u, (int32_t)0xFFFF8000u, 0x0Du, 0u, 16u, 10u },
    { (int32_t)0xFFFFAAABu, (int32_t)0xFFFFD555u, 0x0Eu, 0u, 13u, 10u },
    { (int32_t)0x00000000u, (int32_t)0x00002AAAu, 0x0Fu, 0u, 10u, 10u },
    { (int32_t)0x00005555u, (int32_t)0x00008000u, 0x10u, 0u, 8u, 10u },
    { (int32_t)0x0000AAAAu, (int32_t)0x0000D555u, 0x11u, 0u, 6u, 10u },
    { (int32_t)0x00010000u, (int32_t)0x00012AAAu, 0x12u, 0u, 5u, 10u },
    { (int32_t)0x00015555u, (int32_t)0x00018000u, 0x13u, 0u, 4u, 10u },
    { (int32_t)0x0001AAAAu, (int32_t)0x0001D555u, 0x14u, 0u, 3u, 10u },
    { (int32_t)0x00020000u, (int32_t)0x00022AAAu, 0x15u, 0u, 1u, 4u },
    { (int32_t)0x00025555u, (int32_t)0x00028000u, 0x16u, 0u, 1u, 5u },
    { (int32_t)0x0002AAAAu, (int32_t)0x0002D555u, 0x17u, 0u, 1u, 6u },
    { (int32_t)0x00030000u, (int32_t)0x00032AAAu, 0x18u, 0u, 1u, 8u },
    { (int32_t)0x00035555u, (int32_t)0x00038000u, 0x19u, 0u, 1u, 10u },
    { (int32_t)0x0003AAAAu, (int32_t)0x0003D555u, 0x1Au, 0u, 1u, 13u },
    { (int32_t)0x00040000u, (int32_t)0x00042AAAu, 0x1Bu, 0u, 1u, 15u },
    { (int32_t)0x00045555u, (int32_t)0x00048000u, 0x1Cu, 0u, 1u, 20u },
    { (int32_t)0x0004AAAAu, (int32_t)0x0004D555u, 0x1Du, 0u, 1u, 25u },
    { (int32_t)0x00050000u, (int32_t)0x00052AAAu, 0x1Eu, 0u, 1u, 30u },
    { (int32_t)0x00055555u, (int32_t)0x00058000u, 0x1Fu, 0u, 1u, 40u },
    { (int32_t)0x0005AAAAu, (int32_t)0x0005D555u, 0x20u, 0u, 1u, 50u },
    { (int32_t)0x00060000u, (int32_t)0x00062AAAu, 0x21u, 0u, 1u, 60u },
    { (int32_t)0x00065555u, (int32_t)0x00068000u, 0x22u, 0u, 1u, 80u },
    { (int32_t)0x0006AAAAu, (int32_t)0x0006D555u, 0x23u, 0u, 1u, 100u },
    { (int32_t)0x00070000u, (int32_t)0x00072AAAu, 0x24u, 0u, 1u, 125u },
    { (int32_t)0x00075555u, (int32_t)0x00078000u, 0x25u, 0u, 1u, 160u },
    { (int32_t)0x0007AAAAu, (int32_t)0x0007D555u, 0x26u, 0u, 1u, 200u },
    { (int32_t)0x00080000u, (int32_t)0x00082AAAu, 0x27u, 0u, 1u, 250u },
    { (int32_t)0x00085555u, (int32_t)0x00088000u, 0x28u, 0u, 1u, 320u },
    { (int32_t)0x0008AAAAu, (int32_t)0x0008D555u, 0x29u, 0u, 1u, 400u },
    { (int32_t)0x00090000u, (int32_t)0x00092AAAu, 0x2Au, 0u, 1u, 500u },
    { (int32_t)0x00095555u, (int32_t)0x00098000u, 0x2Bu, 0u, 1u, 640u },
    { (int32_t)0x0009AAAAu, (int32_t)0x0009D555u, 0x2Cu, 0u, 1u, 800u },
    { (int32_t)0x0009FFFFu, (int32_t)0x000A2AAAu, 0x2Du, 0u, 1u, 1000u },
    { (int32_t)0x000A5555u, (int32_t)0x000A8000u, 0x2Eu, 0u, 1u, 1250u },
    { (int32_t)0x000AAAAAu, (int32_t)0x000AD555u, 0x2Fu, 0u, 1u, 1600u },
    { (int32_t)0x000B0000u, (int32_t)0x000B2AAAu, 0x30u, 0u, 1u, 2000u },
    { (int32_t)0x000B5555u, (int32_t)0x000B8000u, 0x31u, 0u, 1u, 2500u },
    { (int32_t)0x000BAAAAu, (int32_t)0x000BD555u, 0x32u, 0u, 1u, 3200u },
    { (int32_t)0x000C0000u, (int32_t)0x000C2AAAu, 0x33u, 0u, 1u, 4000u },
    { (int32_t)0x000C5555u, (int32_t)0x000C8000u, 0x34u, 0u, 1u, 5000u },
    { (int32_t)0x000CAAAAu, (int32_t)0x000CD555u, 0x35u, 0u, 1u, 6000u },
    { (int32_t)0x000D0000u, (int32_t)0x000D2AAAu, 0x36u, 0u, 1u, 8000u },
};

// 55-entry ieee-754 f32 exposure seconds table (55 x 4 B = 220 B in data cave)
// [0..51] match stock tv_float_tbl; [52..54] = 2^(-37/3), 2^(-38/3), 2^(-13)
static const uint32_t tv_float_tbl_ext[55] = {
    0x42000000u, 0x41CB2FF5u, 0x41A14518u, 0x41800000u, 0x414B2FF5u, 0x41214518u, 0x41000000u, 0x40CB2FF5u,
    0x40A14518u, 0x40800000u, 0x404B2FF5u, 0x40214518u, 0x40000000u, 0x3FCB2FF5u, 0x3FA14518u, 0x3F800000u,
    0x3F4B2FF5u, 0x3F214518u, 0x3F000000u, 0x3ECB2FF5u, 0x3EA14518u, 0x3E800000u, 0x3E4B2FF5u, 0x3E214518u,
    0x3E000000u, 0x3DCB2FF5u, 0x3DA14518u, 0x3D800000u, 0x3D4B2FF5u, 0x3D214518u, 0x3D000000u, 0x3CCB2FF5u,
    0x3CA14518u, 0x3C800000u, 0x3C4B2FF5u, 0x3C214518u, 0x3C000000u, 0x3BCB2FF4u, 0x3BA14519u, 0x3B800000u,
    0x3B4B2FF7u, 0x3B214517u, 0x3B000000u, 0x3ACB2FF2u, 0x3AA1451Bu, 0x3A800004u, 0x3A4B2FF2u, 0x3A21451Bu,
    0x39FFFFF7u, 0x39CB2FF2u, 0x39A1451Bu, 0x3980000Du, 0x394B2FF5u, 0x39214518u, 0x39000000u,
};

// repoint stock literal pool refs and extend scan loops 49 (0x31) -> 55 (0x37)
// fix stock fallback offset: (15<<6 - 32 + 20 = +0x3B4 = [47].id) -> (17<<6 - 20 + 20 = +0x440 = [54].id)
HOOK_WORD(M_TV_FLOAT_TBL_LIT, tv_float_tbl_ext, M_TV_FLOAT_TBL_OLD);
HOOK_WORD(M_TV_TBL_LIT_1, tv_tbl_ext, M_TV_TBL_OLD);
HOOK_WORD(M_TV_TBL_LIT_2, tv_tbl_ext, M_TV_TBL_OLD);
HOOK_WORD(M_TV_TBL_LIT_3, tv_tbl_ext, M_TV_TBL_OLD);

HOOK_HALF(M_TV_SCAN_1, 0x2937u, 0x2931u);
HOOK_HALF(M_TV_SCAN_1 + 4u, 0x2937u, 0x2931u);
HOOK_HALF(M_TV_SCAN_1 + 8u, 0x2011u, 0x200Fu);
HOOK_HALF(M_TV_SCAN_1 + 14u, 0x3814u, 0x3820u);

HOOK_HALF(M_TV_SCAN_2, 0x2837u, 0x2831u);

HOOK_HALF(M_TV_SCAN_3, 0x2837u, 0x2831u);
HOOK_HALF(M_TV_SCAN_3 + 4u, 0x2837u, 0x2831u);
HOOK_HALF(M_TV_SCAN_3 + 8u, 0x2011u, 0x200Fu);
HOOK_HALF(M_TV_SCAN_3 + 14u, 0x3814u, 0x3820u);

HOOK_HALF(M_TV_SCAN_4, 0x2837u, 0x2831u);
HOOK_HALF(M_TV_SCAN_4 + 4u, 0x2837u, 0x2831u);
HOOK_HALF(M_TV_SCAN_4 + 8u, 0x2011u, 0x200Fu);
HOOK_HALF(M_TV_SCAN_4 + 14u, 0x3814u, 0x3820u);

HOOK_HALF(M_TV_SCAN_5, 0x2937u, 0x2931u);

// fast shutter (>1/2000s & 1/2000s @ f/2.8..f/4) is strictly electronic-only without flash
FS_TEXT uint32_t es_fast_active(void) {
    return (nv_get_shutter_type() == 1u && stock_flash_active() == 0u) ? 1u : 0u;
}

static inline uint32_t mech_max_tv_idx(uint32_t av_idx) {
    return (av_idx < 3u) ? 0x2Eu : (av_idx < 6u) ? 0x2Fu : 0x30u;
}

static inline uint32_t mech_max_tv_code(uint32_t av_idx) {
    return (av_idx < 3u) ? 0x8Bu : (av_idx < 6u) ? 0x8Du : 0x90u;
}

// layer 1 mechanical leaf-shutter clamp: clamp nvram tv_idx (preserving bulb 0x37 / sync 0x38)
// and resync M_AE_STATE+0x08 without calling stock_ae_solve_ui (safe inside ae_solve_ui & boot)
FS_TEXT uint32_t tv_clamp_nv_for_mech(void) {
    uint32_t tv = stock_nv_get_tv();
    if (tv > 0x36u) return 0u;
    uint32_t lim = mech_max_tv_idx(stock_nv_get_av());
    if (tv > lim) {
        stock_nv_set_tv(lim);
        stock_ae_sync_tv_from_nv();
        return 1u;
    }
    return 0u;
}

FS_TEXT void tv_clamp_for_mech(void) {
    if (tv_clamp_nv_for_mech()) stock_ae_solve_ui();
}

// entry hook in stock_ae_solve_ui: clamp illegal tv if flash was hot-plugged or mode flipped
FS_TEXT uint32_t ae_ui_enter_hook(void) {
    if (!es_fast_active()) tv_clamp_nv_for_mech();
    return stock_ae_ui_bkt_mode();
}
HOOK_CALL(M_AE_UI_ENTER_CALL, ae_ui_enter_hook, M_AE_UI_ENTER_OLD);

// ae & dial leaf-shutter bypasses (electronic + no flash only; mechanical/flash delegates to stock)
FS_TEXT uint32_t es_clamp_tv_by_av(uint32_t av_id, int32_t *tv_q16) {
    if (!es_fast_active()) return stock_clamp_tv_by_av(av_id, tv_q16);
    if (REG8(M_AE_STATE) == 3u) return 0u;
    if (*tv_q16 >= 0x000D2AAA) {
        *tv_q16 = 0x000D0000;
        return 2u;
    }
    return 0u;
}
HOOK_CALL(M_CLAMP_TV_BY_AV_C1, es_clamp_tv_by_av, M_CLAMP_TV_BY_AV_OLD);
HOOK_CALL(M_CLAMP_TV_BY_AV_C2, es_clamp_tv_by_av, M_CLAMP_TV_BY_AV_OLD);
HOOK_CALL(M_CLAMP_TV_BY_AV_C3, es_clamp_tv_by_av, M_CLAMP_TV_BY_AV_OLD);
HOOK_CALL(M_CLAMP_TV_BY_AV_C4, es_clamp_tv_by_av, M_CLAMP_TV_BY_AV_OLD);

FS_TEXT uint32_t es_clamp_av_by_tv(uint32_t tv_idx, int32_t *av_q16) {
    if (!es_fast_active()) return stock_clamp_av_by_tv(tv_idx, av_q16);
    return 0u;
}
HOOK_CALL(M_CLAMP_AV_BY_TV_C1, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);
HOOK_CALL(M_CLAMP_AV_BY_TV_C2, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);
HOOK_CALL(M_CLAMP_AV_BY_TV_C3, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);

FS_TEXT int32_t es_ae_get_max_tv(uint32_t flag) {
    if (es_fast_active()) return flag ? 0x000D2AAA : 0x00152AAA;
    return stock_ae_get_max_tv(flag);
}
HOOK_CALL(M_AE_MAX_TV_C1, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C2, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C3, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C4, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C5, es_ae_get_max_tv, M_AE_MAX_TV_OLD);

// p-mode program line above ev 19.0: hold f/16 (0x00080000) and step shutter up to 1/8000s (0x000D0000)
FS_TEXT int32_t es_ae_p_prog_tv(uint32_t mode, uint32_t sel, int32_t ev_q16) {
    int32_t tv = stock_ae_p_prog_tv(mode, sel, ev_q16);
    if (es_fast_active() && ev_q16 > 0x00130000) {
        int32_t fast_tv = ev_q16 - 0x00080000;
        if (fast_tv > 0x000D0000) fast_tv = 0x000D0000;
        if (fast_tv > tv) tv = fast_tv;
    }
    return tv;
}
HOOK_CALL(M_AE_P_PROG_C1, es_ae_p_prog_tv, M_AE_P_PROG_OLD);
HOOK_CALL(M_AE_P_PROG_C2, es_ae_p_prog_tv, M_AE_P_PROG_OLD);
HOOK_CALL(M_AE_P_PROG_C3, es_ae_p_prog_tv, M_AE_P_PROG_OLD);
HOOK_CALL(M_AE_P_PROG_C4, es_ae_p_prog_tv, M_AE_P_PROG_OLD);

// extended timed long exposure (45s..600s) active only in manual still mode (including c1..c3/f1..f2 in m)
static const uint32_t long_exp_f32[9] = {
    0x42340000u, 0x42700000u, 0x42B40000u, 0x42F00000u, 0x43340000u,
    0x43700000u, 0x43960000u, 0x43F00000u, 0x44160000u,
};
static const uint16_t long_exp_secs[9] = {
    45u, 60u, 90u, 120u, 180u, 240u, 300u, 480u, 600u,
};

FS_COLD uint32_t long_exp_active_idx(void) {
    uint32_t idx = iq_get_long_exp();
    if (idx == 0u || idx > 9u) return 0u;
    uint32_t emode = stock_get_expo_mode();
    if (emode == 4u || emode == 8u) return 0u;
    return stock_get_expo_sub() == 1u ? idx : 0u;
}

FS_COLD uint32_t long_exp_tv_to_sec_hook(uint32_t tv_code) {
    uint32_t idx = long_exp_active_idx();
    if (idx != 0u) return long_exp_f32[idx - 1u];
    return stock_tv_to_sec(tv_code);
}
HOOK_CALL(M_MECH_TV_SITE, long_exp_tv_to_sec_hook, M_TV_TO_SEC_OLD);
HOOK_CALL(M_CAP_PREP_TV_SITE, long_exp_tv_to_sec_hook, M_TV_TO_SEC_OLD);

static void lexp_save_exif_rat(uint8_t *out);

// exif exposure time rational hook: timed long exposure (45s..600s) and fast shutter 1/5000..1/8000s
FS_COLD void exif_tv_rat_hook(uint32_t tv_code, uint8_t *out) {
    lexp_save_exif_rat(out);
    uint32_t idx = long_exp_active_idx();
    if (idx != 0u) {
        *(out - 0x3Au) = 0x08u;
        *(uint16_t *)out = (uint16_t)(long_exp_secs[idx - 1u] * 10u);
        uint32_t w = *(uint32_t *)(out + 4u);
        *(uint32_t *)(out + 4u) = (w & 0xFFu) | (10u << 8);
        return;
    }
    uint32_t den = 0u;
    if (tv_code == 0x9Bu) den = 5000u;
    else if (tv_code == 0x9Du) den = 6000u;
    else if (tv_code == 0xA0u) den = 8000u;
    if (den != 0u) {
        *(uint16_t *)out = 1u;
        uint32_t w = *(uint32_t *)(out + 4u);
        *(uint32_t *)(out + 4u) = (w & 0xFFu) | (den << 8);
        return;
    }
    stock_tv_code_to_exif_rat(tv_code, out);
}
HOOK_CALL(M_EXIF_TV_RAT_CALL, exif_tv_rat_hook, M_EXIF_TV_RAT_OLD);

// per-shot sub-row and dr200/dr400 dgain compensation ring (burst-safe, magic-guarded)
#define ROLL_RING_N       8u
#define ROLL_RING_MAGIC   0x524F4C31u /* "ROL1" */
#define ROLL_ACTIVE_MAGIC 0x52414354u /* "RACT" */
struct roll_comp {
    const uint8_t *meta;
    uint32_t k_q16;
    uint8_t dr_shift;
};
static struct roll_comp roll_ring[ROLL_RING_N];
static uint32_t roll_ring_idx;
static volatile uint32_t roll_ring_magic;
static volatile uint32_t roll_active_magic;
static volatile const uint8_t *roll_active_meta;

static FS_COLD uint32_t dr_shift_for_iso(uint32_t iso) {
    uint32_t tc = iq_get_tone_curve();
    if (tc == 3u) return iso >= 200u ? 1u : 0u;
    if (tc == 4u) return iso >= 400u ? 2u : iso >= 200u ? 1u : 0u;
    return 0u;
}

static FS_TEXT void roll_ring_ensure(void) {
    if (roll_ring_magic != ROLL_RING_MAGIC) {
        roll_ring_idx = 0u;
        for (uint32_t i = 0u; i < ROLL_RING_N; i++) {
            roll_ring[i].meta = 0;
            roll_ring[i].k_q16 = 0x10000u;
            roll_ring[i].dr_shift = 0u;
        }
        roll_ring_magic = ROLL_RING_MAGIC;
    }
}

static FS_TEXT void roll_ring_put(const uint8_t *meta, uint32_t k_q16, uint8_t dr_shift) {
    if (!meta) return;
    roll_ring_ensure();
    for (uint32_t i = 0u; i < ROLL_RING_N; i++) {
        if (roll_ring[i].meta == meta) {
            roll_ring[i].k_q16 = k_q16;
            roll_ring[i].dr_shift = dr_shift;
            return;
        }
    }
    uint32_t slot = roll_ring_idx & (ROLL_RING_N - 1u);
    roll_ring_idx = (slot + 1u) & (ROLL_RING_N - 1u);
    roll_ring[slot].meta = meta;
    roll_ring[slot].k_q16 = k_q16;
    roll_ring[slot].dr_shift = dr_shift;
}

static FS_TEXT void roll_ring_set_k(const uint8_t *meta, uint32_t k_q16) {
    if (!meta) return;
    roll_ring_ensure();
    for (uint32_t i = 0u; i < ROLL_RING_N; i++) {
        if (roll_ring[i].meta == meta) {
            roll_ring[i].k_q16 = k_q16;
            return;
        }
    }
    uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
    roll_ring_put(meta, k_q16, (uint8_t)dr_shift_for_iso(iso));
}

static FS_TEXT uint32_t roll_ring_get(const uint8_t *meta) {
    if (!meta || roll_ring_magic != ROLL_RING_MAGIC) return 0x10000u;
    for (uint32_t i = 0u; i < ROLL_RING_N; i++) {
        if (roll_ring[i].meta == meta) return roll_ring[i].k_q16;
    }
    return 0x10000u;
}

FS_COLD uint32_t roll_ring_get_dr(const uint8_t *meta, uint32_t iso) {
    if (meta && roll_ring_magic == ROLL_RING_MAGIC) {
        for (uint32_t i = 0u; i < ROLL_RING_N; i++) {
            if (roll_ring[i].meta == meta) return roll_ring[i].dr_shift;
        }
    }
    return dr_shift_for_iso(iso);
}

static void lexp_boot_reset(void);

FS_TEXT void fast_shutter_boot_reset(void) {
    roll_active_magic = 0u;
    roll_active_meta = 0;
    roll_ring_magic = 0u;
    lexp_boot_reset();
    roll_ring_ensure();
    if (!es_fast_active()) tv_clamp_nv_for_mech();
}

// capture-time mechanical safety gate and per-shot dr_shift latch before MechShutterExec
FS_TEXT uint32_t mech_shutter_gate(uint8_t *job) {
    uint8_t *meta = *(uint8_t **)(job + 100u);
    if (meta) {
        uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
        roll_ring_put(meta, 0x10000u, (uint8_t)dr_shift_for_iso(iso));
        uint32_t av_idx = REG8(M_CAP_AV_IDX);
        uint32_t max_code = mech_max_tv_code(av_idx);
        if (meta[0xF36u] > max_code) {
            meta[0xF36u] = (uint8_t)max_code;
            stock_tv_code_to_exif_rat(max_code, meta + 0xF70u);
            *(uint32_t *)(meta + 0xF48u) = *(uint32_t *)(meta + 0xF70u);
            *(uint32_t *)(meta + 0xF4Cu) = *(uint32_t *)(meta + 0xF74u);
            *(uint32_t *)(meta + 0x48u) = (max_code == 0x8Bu) ? 750u : (max_code == 0x8Du) ? 630u : 490u;
        }
    }
    return stock_mech_shutter_exec(job);
}
HOOK_CALL(M_MECH_SHUTTER_CALL, mech_shutter_gate, M_MECH_SHUTTER_OLD);

// wrap RollingShutter to latch dr_shift and tag active capture meta for us_to_exp_rows_hook
FS_TEXT uint32_t roll_shutter_wrap(uint8_t *job) {
    const uint8_t *meta = *(const uint8_t **)(job + 100u);
    if (meta) {
        uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
        roll_ring_put(meta, 0x10000u, (uint8_t)dr_shift_for_iso(iso));
    }
    roll_active_meta = meta;
    roll_active_magic = meta ? ROLL_ACTIVE_MAGIC : 0u;
    uint32_t rc = stock_rolling_shutter(job);
    roll_active_magic = 0u;
    roll_active_meta = 0;
    return rc;
}
HOOK_CALL(M_ROLL_SHUTTER_CALL, roll_shutter_wrap, M_ROLL_SHUTTER_OLD);

// exact 1/3-ev apex target exposure in 1/64 us ticks (64 mhz pclk) for 1/1000s..1/8000s
static FS_TEXT uint32_t exact_apex_pclk(uint32_t tv_code) {
    switch (tv_code) {
        case 0x88u: return 62500u; /* 1/1000s: 2^-10 s = 976.5625 us */
        case 0x8Bu: return 49606u; /* 1/1250s: 2^(-31/3) s = 775.09 us */
        case 0x8Du: return 39373u; /* 1/1600s: 2^(-32/3) s = 615.20 us */
        case 0x90u: return 31250u; /* 1/2000s: 2^-11 s = 488.28 us */
        case 0x93u: return 24803u; /* 1/2500s: 2^(-34/3) s = 387.55 us */
        case 0x95u: return 19686u; /* 1/3200s: 2^(-35/3) s = 307.60 us */
        case 0x98u: return 15625u; /* 1/4000s: 2^-12 s = 244.14 us */
        case 0x9Bu: return 12402u; /* 1/5000s: 2^(-37/3) s = 193.78 us */
        case 0x9Du: return  9843u; /* 1/6000s: 2^(-38/3) s = 153.80 us */
        case 0xA0u: return  7813u; /* 1/8000s: 2^-13 s = 122.08 us */
        default:    return 0u;
    }
}

// exact integer ceiling row count + sub-row q16 gain factor k_q16 <= 1.0 (zero float, zero clipping)
FS_TEXT uint32_t us_to_exp_rows_hook(uint32_t *rows_out, uint32_t exp_us, uint32_t mode) {
    if (roll_active_magic != ROLL_ACTIVE_MAGIC)
        return stock_us_to_exp_rows(rows_out, exp_us, mode);
    const uint8_t *meta = (const uint8_t *)roll_active_meta;
    if (!meta || exp_us >= 16384u) {
        if (meta) roll_ring_set_k(meta, 0x10000u);
        return stock_us_to_exp_rows(rows_out, exp_us, mode);
    }
    uint32_t pclk = stock_row_pclk(mode);
    if (pclk < 256u) {
        roll_ring_set_k(meta, 0x10000u);
        return stock_us_to_exp_rows(rows_out, exp_us, mode);
    }
    uint32_t target_pclk = exact_apex_pclk(meta[0xF36u]);
    if (target_pclk == 0u) target_pclk = exp_us << 6;
    uint32_t rows = (target_pclk + pclk - 1u) / pclk;
    if (rows == 0u) rows = 1u;
    *rows_out = rows;

    uint32_t actual_pclk = rows * pclk;
    uint32_t k_q16;
    if (target_pclk <= 0xFFFFu) {
        k_q16 = ((target_pclk << 16) + (actual_pclk >> 1)) / actual_pclk;
    } else {
        uint32_t act_s = actual_pclk >> 6;
        if (act_s == 0u) act_s = 1u;
        k_q16 = ((target_pclk << 10) + (act_s >> 1)) / act_s;
    }
    if (k_q16 < 0x2000u) k_q16 = 0x2000u;
    if (k_q16 > 0x10000u) k_q16 = 0x10000u;
    roll_ring_set_k(meta, k_q16);
    return 0u;
}
HOOK_CALL(M_US_TO_EXP_ROWS_CALL, us_to_exp_rows_hook, M_US_TO_EXP_ROWS_OLD);

// long-exposure >60s power-save timeout fix, live countdown hud, [OK] early-close, [DISP] toggle
#define LEXP_TEXT        __attribute__((section(".lv_mcas"), minsize))
#define LEXP_MAGIC       0x4C455850u /* "LEXP" */
#define LEXP_EXIF_MAGIC  0x4C455846u /* "LEXF" */
#define PSAVE_LEXP_MASK  0x20000000u
#define LEXP_FB_W        640u
#define LEXP_PILL_X      120u
#define LEXP_PILL_Y      368u /* visible lv/argb window y=0..423 above opaque osd0 bar 424..479 */
#define LEXP_PILL_W      400u
#define LEXP_PILL_H      40u

struct lexp_state {
    uint32_t magic;
    uint32_t target_ms;
    uint32_t start_ms;
    uint32_t phase;          /* 1 = light exposure, 2 = dark-frame nr */
    uint32_t exif_magic;
    uint8_t *exif_rat;       /* meta + 0xF70 saved by exif_tv_rat_hook */
};
static struct lexp_state lexp;

static LEXP_TEXT void lexp_boot_reset(void) {
    lexp.magic = 0u;
    lexp.exif_magic = 0u;
    lexp.exif_rat = 0;
}

static LEXP_TEXT uint32_t lexp_f32_us_to_ms(uint32_t bits) {
    if (bits & 0x80000000u) return 0u;
    int32_t exp = (int32_t)((bits >> 23) & 0xFFu) - 127;
    if (exp < 0) return 0u;
    if (exp >= 31) return 600000u;
    uint32_t sig = (bits & 0x007FFFFFu) | 0x00800000u;
    uint32_t us = exp >= 23 ? (sig << (uint32_t)(exp - 23)) : (sig >> (uint32_t)(23 - exp));
    return us / 1000u;
}

static const uint8_t lexp_font[23][7] = {
    { 0x0Eu, 0x11u, 0x13u, 0x15u, 0x19u, 0x11u, 0x0Eu }, /* 0 */
    { 0x04u, 0x0Cu, 0x04u, 0x04u, 0x04u, 0x04u, 0x0Eu }, /* 1 */
    { 0x0Eu, 0x11u, 0x01u, 0x02u, 0x04u, 0x08u, 0x1Fu }, /* 2 */
    { 0x0Eu, 0x11u, 0x01u, 0x06u, 0x01u, 0x11u, 0x0Eu }, /* 3 */
    { 0x02u, 0x06u, 0x0Au, 0x12u, 0x1Fu, 0x02u, 0x02u }, /* 4 */
    { 0x1Fu, 0x10u, 0x1Eu, 0x01u, 0x01u, 0x11u, 0x0Eu }, /* 5 */
    { 0x06u, 0x08u, 0x10u, 0x1Eu, 0x11u, 0x11u, 0x0Eu }, /* 6 */
    { 0x1Fu, 0x01u, 0x02u, 0x04u, 0x08u, 0x08u, 0x08u }, /* 7 */
    { 0x0Eu, 0x11u, 0x11u, 0x0Eu, 0x11u, 0x11u, 0x0Eu }, /* 8 */
    { 0x0Eu, 0x11u, 0x11u, 0x0Fu, 0x01u, 0x02u, 0x0Cu }, /* 9 */
    { 0x00u, 0x04u, 0x04u, 0x00u, 0x04u, 0x04u, 0x00u }, /* : */
    { 0x01u, 0x02u, 0x02u, 0x04u, 0x08u, 0x08u, 0x10u }, /* / */
    { 0x1Fu, 0x10u, 0x10u, 0x1Eu, 0x10u, 0x10u, 0x1Fu }, /* E */
    { 0x11u, 0x11u, 0x0Au, 0x04u, 0x0Au, 0x11u, 0x11u }, /* X */
    { 0x1Eu, 0x11u, 0x11u, 0x1Eu, 0x10u, 0x10u, 0x10u }, /* P */
    { 0x1Cu, 0x12u, 0x11u, 0x11u, 0x11u, 0x12u, 0x1Cu }, /* D */
    { 0x0Eu, 0x11u, 0x11u, 0x1Fu, 0x11u, 0x11u, 0x11u }, /* A */
    { 0x1Eu, 0x11u, 0x11u, 0x1Eu, 0x14u, 0x12u, 0x11u }, /* R */
    { 0x11u, 0x12u, 0x14u, 0x18u, 0x14u, 0x12u, 0x11u }, /* K */
    { 0x11u, 0x19u, 0x15u, 0x13u, 0x11u, 0x11u, 0x11u }, /* N */
    { 0x0Eu, 0x11u, 0x11u, 0x11u, 0x11u, 0x11u, 0x0Eu }, /* O */
    { 0x0Fu, 0x10u, 0x10u, 0x0Eu, 0x01u, 0x01u, 0x1Eu }, /* S */
    { 0x1Fu, 0x04u, 0x04u, 0x04u, 0x04u, 0x04u, 0x04u }, /* T */
};

static LEXP_TEXT int32_t lexp_glyph_idx(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    static const char map[] = ":/EXPDARKNOST";
    for (int32_t i = 0; i < 13; i++)
        if (map[i] == c) return 10 + i;
    return -1;
}

static LEXP_TEXT void lexp_draw_str(uint32_t x, uint32_t y, const char *s, uint16_t fg) {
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

static LEXP_TEXT char *lexp_fmt_mmss(char *p, uint32_t sec) {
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

static LEXP_TEXT void lexp_hud_draw(uint32_t phase, uint32_t el_sec, uint32_t tot_sec) {
    uint16_t fg = phase == 2u ? 0x5BFFu : 0xFA3Fu;
    uint16_t bar = phase == 2u ? 0x49EFu : 0xF82Fu;
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, LEXP_PILL_H, 0x000Cu);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, 1u, 0x444Du);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y + LEXP_PILL_H - 1u, LEXP_PILL_W, 1u, 0x444Du);
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, 1u, LEXP_PILL_H, 0x444Du);
    fill_argb(LEXP_PILL_X + LEXP_PILL_W - 1u, LEXP_PILL_Y, 1u, LEXP_PILL_H, 0x444Du);

    char buf[32];
    char *p = buf;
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

static LEXP_TEXT void lexp_hud_clear(void) {
    fill_argb(LEXP_PILL_X, LEXP_PILL_Y, LEXP_PILL_W, LEXP_PILL_H, 0u);
    hw_dcache_clean();
    stock_flush_rect((int32_t)LEXP_PILL_X, (int32_t)LEXP_PILL_Y,
                     (int32_t)(LEXP_PILL_X + LEXP_PILL_W), (int32_t)(LEXP_PILL_Y + LEXP_PILL_H));
    stock_argb_commit();
}

static LEXP_TEXT void lexp_patch_exif_actual(uint32_t act_ms) {
    if (lexp.exif_magic != LEXP_EXIF_MAGIC || !lexp.exif_rat) return;
    uint32_t act_ds = (act_ms + 50u) / 100u;
    if (act_ds == 0u) act_ds = 1u;
    if (act_ds > 6000u) act_ds = 6000u;
    uint8_t *out = lexp.exif_rat;
    *(uint16_t *)out = (uint16_t)act_ds;
    uint32_t w4 = (*(uint32_t *)(out + 4u) & 0xFFu) | (10u << 8);
    *(uint32_t *)(out + 4u) = w4;
    uint32_t w0 = *(uint32_t *)out;
    *(uint32_t *)(out - 0x28u) = w0;
    *(uint32_t *)(out - 0x24u) = w4;
    *(uint32_t *)(out - 0xF28u) = act_ms * 1000u;
}

static LEXP_TEXT uint32_t lexp_pwr_start_common(uint32_t f32_us, uint32_t phase) {
    lexp.phase = phase;
    lexp.target_ms = lexp_f32_us_to_ms(f32_us);
    lexp.start_ms = app_get_ms();
    lexp.magic = LEXP_MAGIC;
    return stock_imager_pwr_start(f32_us);
}

LEXP_TEXT uint32_t long_exp_pwr_start_light(uint32_t f32_us) {
    return lexp_pwr_start_common(f32_us, 1u);
}
HOOK_CALL(M_MECH_PWR_START_SITE, long_exp_pwr_start_light, M_IMAGER_PWR_START_OLD);

LEXP_TEXT uint32_t long_exp_pwr_start_dark(uint32_t f32_us) {
    return lexp_pwr_start_common(f32_us, 2u);
}
HOOK_CALL(M_DARK_PWR_START_SITE, long_exp_pwr_start_dark, M_IMAGER_PWR_START_OLD);

LEXP_TEXT void long_exp_pwr_wait(void) {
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
        lexp_stop_tmr1_atomic();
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
static LEXP_TEXT void lexp_save_exif_rat(uint8_t *out) {
    lexp.exif_rat = out;
    lexp.exif_magic = LEXP_EXIF_MAGIC;
}

static inline uint16_t scale_dgain_reg(uint16_t reg, uint32_t k_q16) {
    uint32_t v = (((uint32_t)reg + 1u) * k_q16 + 0x8000u) >> 16;
    if (v < 2u) v = 2u;
    if (v > 0x10000u) v = 0x10000u;
    return (uint16_t)(v - 1u);
}

// called from m5_dgain_hook (r5=meta, is_m5=1) and qv_dgain_hook (r6=meta, is_m5=0)
FS_TEXT void dgain_comp_impl(uint16_t *rgb, uint32_t iso, const uint8_t *meta, uint32_t is_m5) {
    stock_fpga_iso_to_dgain(rgb, iso);
    uint32_t k_q16 = roll_ring_get(meta);
    if (is_m5) {
        uint32_t dr = roll_ring_get_dr(meta, iso);
        if (dr == 1u) k_q16 = (k_q16 + 1u) >> 1;
        else if (dr == 2u) k_q16 = (k_q16 + 2u) >> 2;
    }
    if (k_q16 != 0x10000u) {
        uint16_t rg = scale_dgain_reg(rgb[0], k_q16);
        rgb[0] = rg;
        rgb[1] = rg;
        // preserve hardware b = (r + 1) / 2 - 1 ratio without rounding drift
        uint32_t b_gain = ((uint32_t)rg + 1u) >> 1;
        rgb[2] = (uint16_t)(b_gain >= 2u ? (b_gain - 1u) : 1u);
    }
}
