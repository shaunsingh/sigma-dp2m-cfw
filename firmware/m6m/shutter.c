// electronic fast shutter (1/2000s..1/8000s), leaf-shutter safety clamps, sub-row/dr dgain & auto-horizon release latch ring
#include "dp2m.h"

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

static const uint32_t tv_float_tbl_ext[55] = {
    0x42000000u, 0x41CB2FF5u, 0x41A14518u, 0x41800000u, 0x414B2FF5u, 0x41214518u, 0x41000000u, 0x40CB2FF5u,
    0x40A14518u, 0x40800000u, 0x404B2FF5u, 0x40214518u, 0x40000000u, 0x3FCB2FF5u, 0x3FA14518u, 0x3F800000u,
    0x3F4B2FF5u, 0x3F214518u, 0x3F000000u, 0x3ECB2FF5u, 0x3EA14518u, 0x3E800000u, 0x3E4B2FF5u, 0x3E214518u,
    0x3E000000u, 0x3DCB2FF5u, 0x3DA14518u, 0x3D800000u, 0x3D4B2FF5u, 0x3D214518u, 0x3D000000u, 0x3CCB2FF5u,
    0x3CA14518u, 0x3C800000u, 0x3C4B2FF5u, 0x3C214518u, 0x3C000000u, 0x3BCB2FF4u, 0x3BA14519u, 0x3B800000u,
    0x3B4B2FF7u, 0x3B214517u, 0x3B000000u, 0x3ACB2FF2u, 0x3AA1451Bu, 0x3A800004u, 0x3A4B2FF2u, 0x3A21451Bu,
    0x39FFFFF7u, 0x39CB2FF2u, 0x39A1451Bu, 0x3980000Du, 0x394B2FF5u, 0x39214518u, 0x39000000u,
};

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

uint32_t es_fast_active(void) {
    return (nv_get_shutter_type() == 1u && stock_flash_active() == 0u) ? 1u : 0u;
}

static inline uint32_t mech_max_tv_idx(uint32_t av_idx) {
    return (av_idx < 3u) ? 0x2Eu : (av_idx < 6u) ? 0x2Fu : 0x30u;
}

static inline uint32_t mech_max_tv_code(uint32_t av_idx) {
    return (av_idx < 3u) ? 0x8Bu : (av_idx < 6u) ? 0x8Du : 0x90u;
}

uint32_t tv_clamp_nv_for_mech(void) {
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

void tv_clamp_for_mech(void) {
    if (tv_clamp_nv_for_mech()) stock_ae_solve_ui();
}

uint32_t ae_ui_enter_hook(void) {
    if (!es_fast_active()) tv_clamp_nv_for_mech();
    return stock_ae_ui_bkt_mode();
}
HOOK_CALL(M_AE_UI_ENTER_CALL, ae_ui_enter_hook, M_AE_UI_ENTER_OLD);

uint32_t es_clamp_tv_by_av(uint32_t av_id, int32_t *tv_q16) {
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

uint32_t es_clamp_av_by_tv(uint32_t tv_idx, int32_t *av_q16) {
    if (!es_fast_active()) return stock_clamp_av_by_tv(tv_idx, av_q16);
    return 0u;
}
HOOK_CALL(M_CLAMP_AV_BY_TV_C1, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);
HOOK_CALL(M_CLAMP_AV_BY_TV_C2, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);
HOOK_CALL(M_CLAMP_AV_BY_TV_C3, es_clamp_av_by_tv, M_CLAMP_AV_BY_TV_OLD);

int32_t es_ae_get_max_tv(uint32_t flag) {
    if (es_fast_active()) return flag ? 0x000D2AAA : 0x00152AAA;
    return stock_ae_get_max_tv(flag);
}
HOOK_CALL(M_AE_MAX_TV_C1, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C2, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C3, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C4, es_ae_get_max_tv, M_AE_MAX_TV_OLD);
HOOK_CALL(M_AE_MAX_TV_C5, es_ae_get_max_tv, M_AE_MAX_TV_OLD);

int32_t es_ae_p_prog_tv(uint32_t mode, uint32_t sel, int32_t ev_q16) {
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

// silent electronic shutter state (tracks whether RollingShutter skipped post-readout leaf close)
#define ROLL_OPEN_MAGIC 0x524F504Eu /* "ROPN" */
static volatile uint32_t roll_open_magic;

uint32_t shutter_mode_impl(void) {
    roll_open_magic = 0u;
    if (nv_get_shutter_type() == 1u && stock_flash_active() == 0u && long_exp_active_idx() == 0u)
        return 3u;
    return stock_get_shutter_mode();
}

uint32_t roll_close_impl(uint32_t wait_flag) {
    if (nv_get_shutter_type() == 1u && stock_flash_active() == 0u && long_exp_active_idx() == 0u) {
        roll_open_magic = ROLL_OPEN_MAGIC;
        return 0u;
    }
    roll_open_magic = 0u;
    return stock_shutter_close(wait_flag);
}

void dark_pre_close_impl(uint32_t busy) {
    if (roll_open_magic == ROLL_OPEN_MAGIC) {
        roll_open_magic = 0u;
        stock_shutter_close(1u);
    }
    stock_cap_busy_set(busy);
}

// per-shot shutter-release latch ring: sub-row k_q16, dr_shift ([1:0] shift, [2] DR+ fit; 4 = DR100+), and auto-horizon roll_q
#define CAP_RING_N       8u
#define CAP_RING_MAGIC   0x43415031u /* "CAP1" */
#define ROLL_ACTIVE_MAGIC 0x52414354u /* "RACT" */

struct cap_latch {
    const uint8_t *meta;
    uint32_t k_q16;
    uint8_t dr_shift;
    int8_t roll_q;
};

static struct cap_latch cap_ring[CAP_RING_N];
static uint32_t cap_ring_idx;
static volatile uint32_t cap_ring_magic;
static volatile uint32_t roll_active_magic;
static volatile const uint8_t *roll_active_meta;

static uint32_t dr_shift_for_iso(uint32_t iso) {
    uint32_t dr = iq_get_dr_level();
    uint32_t s = dr == 1u ? (iso >= 200u ? 1u : 0u) : dr == 2u ? (iso >= 400u ? 2u : iso >= 200u ? 1u : 0u) : 0u;
    // DR100+ (fit at level 0) keeps the ISO gain; DR200+/DR400+ below their ISO floor fall back to Off
    return s || !dr ? s | (iq_get_dr_fit() << 2) : 0u;
}

static void cap_ring_ensure(void) {
    if (cap_ring_magic != CAP_RING_MAGIC) {
        cap_ring_idx = 0u;
        for (uint32_t i = 0u; i < CAP_RING_N; i++) {
            cap_ring[i].meta = 0;
            cap_ring[i].k_q16 = 0x10000u;
            cap_ring[i].dr_shift = 0u;
            cap_ring[i].roll_q = 0;
        }
        cap_ring_magic = CAP_RING_MAGIC;
    }
}

static void cap_ring_put(const uint8_t *meta, uint32_t k_q16, uint8_t dr_shift, int8_t roll_q) {
    if (!meta) return;
    cap_ring_ensure();
    for (uint32_t i = 0u; i < CAP_RING_N; i++) {
        if (cap_ring[i].meta == meta) {
            cap_ring[i].k_q16 = k_q16;
            cap_ring[i].dr_shift = dr_shift;
            cap_ring[i].roll_q = roll_q;
            return;
        }
    }
    uint32_t slot = cap_ring_idx & (CAP_RING_N - 1u);
    cap_ring_idx = (slot + 1u) & (CAP_RING_N - 1u);
    cap_ring[slot].meta = meta;
    cap_ring[slot].k_q16 = k_q16;
    cap_ring[slot].dr_shift = dr_shift;
    cap_ring[slot].roll_q = roll_q;
}

static void cap_ring_set_k(const uint8_t *meta, uint32_t k_q16) {
    if (!meta) return;
    cap_ring_ensure();
    for (uint32_t i = 0u; i < CAP_RING_N; i++) {
        if (cap_ring[i].meta == meta) {
            cap_ring[i].k_q16 = k_q16;
            return;
        }
    }
    uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
    cap_ring_put(meta, k_q16, (uint8_t)dr_shift_for_iso(iso), auto_horizon_sample_roll_q());
}

static uint32_t cap_ring_get_k(const uint8_t *meta) {
    if (!meta || cap_ring_magic != CAP_RING_MAGIC) return 0x10000u;
    for (uint32_t i = 0u; i < CAP_RING_N; i++)
        if (cap_ring[i].meta == meta) return cap_ring[i].k_q16;
    return 0x10000u;
}

uint32_t cap_ring_get_dr(const uint8_t *meta, uint32_t iso) {
    if (meta && cap_ring_magic == CAP_RING_MAGIC) {
        for (uint32_t i = 0u; i < CAP_RING_N; i++)
            if (cap_ring[i].meta == meta) return cap_ring[i].dr_shift;
    }
    return dr_shift_for_iso(iso);
}

int8_t cap_ring_get_roll(const uint8_t *meta) {
    if (meta && cap_ring_magic == CAP_RING_MAGIC) {
        for (uint32_t i = 0u; i < CAP_RING_N; i++)
            if (cap_ring[i].meta == meta) return cap_ring[i].roll_q;
    }
    return auto_horizon_sample_roll_q();
}

void shutter_boot_reset(void) {
    roll_open_magic = 0u;
    roll_active_magic = 0u;
    roll_active_meta = 0;
    cap_ring_magic = 0u;
    lexp_boot_reset();
    cap_ring_ensure();
    if (!es_fast_active()) tv_clamp_nv_for_mech();
}

// latch dr_shift + auto-horizon roll_q at mechanical shutter release and enforce leaf speed ceiling
uint32_t mech_shutter_gate(uint8_t *job) {
    uint8_t *meta = *(uint8_t **)(job + 100u);
    if (meta) {
        uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
        cap_ring_put(meta, 0x10000u, (uint8_t)dr_shift_for_iso(iso), auto_horizon_sample_roll_q());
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

// latch dr_shift + auto-horizon roll_q at electronic shutter release
uint32_t roll_shutter_wrap(uint8_t *job) {
    const uint8_t *meta = *(const uint8_t **)(job + 100u);
    if (meta) {
        uint32_t iso = *(const uint16_t *)(meta + 0xEFCu);
        cap_ring_put(meta, 0x10000u, (uint8_t)dr_shift_for_iso(iso), auto_horizon_sample_roll_q());
    }
    roll_active_meta = meta;
    roll_active_magic = meta ? ROLL_ACTIVE_MAGIC : 0u;
    uint32_t rc = stock_rolling_shutter(job);
    roll_active_magic = 0u;
    roll_active_meta = 0;
    return rc;
}
HOOK_CALL(M_ROLL_SHUTTER_CALL, roll_shutter_wrap, M_ROLL_SHUTTER_OLD);

static uint32_t exact_apex_pclk(uint32_t tv_code) {
    switch (tv_code) {
        case 0x88u: return 62500u;
        case 0x8Bu: return 49606u;
        case 0x8Du: return 39373u;
        case 0x90u: return 31250u;
        case 0x93u: return 24803u;
        case 0x95u: return 19686u;
        case 0x98u: return 15625u;
        case 0x9Bu: return 12402u;
        case 0x9Du: return  9843u;
        case 0xA0u: return  7813u;
        default:    return 0u;
    }
}

uint32_t us_to_exp_rows_hook(uint32_t *rows_out, uint32_t exp_us, uint32_t mode) {
    if (roll_active_magic != ROLL_ACTIVE_MAGIC)
        return stock_us_to_exp_rows(rows_out, exp_us, mode);
    const uint8_t *meta = (const uint8_t *)roll_active_meta;
    if (!meta || exp_us >= 16384u) {
        if (meta) cap_ring_set_k(meta, 0x10000u);
        return stock_us_to_exp_rows(rows_out, exp_us, mode);
    }
    uint32_t pclk = stock_row_pclk(mode);
    if (pclk < 256u) {
        cap_ring_set_k(meta, 0x10000u);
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
    cap_ring_set_k(meta, k_q16);
    return 0u;
}
HOOK_CALL(M_US_TO_EXP_ROWS_CALL, us_to_exp_rows_hook, M_US_TO_EXP_ROWS_OLD);

static inline uint16_t scale_dgain_reg(uint16_t reg, uint32_t k_q16) {
    uint32_t v = (((uint32_t)reg + 1u) * k_q16 + 0x8000u) >> 16;
    if (v < 2u) v = 2u;
    if (v > 0x10000u) v = 0x10000u;
    return (uint16_t)(v - 1u);
}

void dgain_comp_impl(uint16_t *rgb, uint32_t iso, const uint8_t *meta, uint32_t is_m5) {
    stock_fpga_iso_to_dgain(rgb, iso);
    uint32_t k_q16 = cap_ring_get_k(meta);
    if (is_m5) {
        uint32_t dr = cap_ring_get_dr(meta, iso) & 3u;
        if (dr == 1u) k_q16 = (k_q16 + 1u) >> 1;
        else if (dr == 2u) k_q16 = (k_q16 + 2u) >> 2;
    }
    if (k_q16 != 0x10000u) {
        uint16_t rg = scale_dgain_reg(rgb[0], k_q16);
        rgb[0] = rg;
        rgb[1] = rg;
        uint32_t b_gain = ((uint32_t)rg + 1u) >> 1;
        rgb[2] = (uint16_t)(b_gain >= 2u ? (b_gain - 1u) : 1u);
    }
}

void exif_tv_rat_hook(uint32_t tv_code, uint8_t *out) {
    lexp_save_exif_rat(out);
    uint32_t idx = long_exp_active_idx();
    if (idx != 0u) {
        *(out - 0x3Au) = 0x08u;
        *(uint16_t *)out = (uint16_t)(long_exp_secs_for(idx) * 10u);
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
