// custom modes f1/f2, per-slot shooting iq (fx07) + global prefs (gl01) nor persistence, and pocket lock
#include "dp2m.h"
#include "catalog.h"

#define EXPO_MOVIE    4u
#define EXPO_C1       5u
#define EXPO_PLAYBACK 8u
#define EXPO_F1       9u
#define NO_SLOT       0xFFu

#define NV_CUR   (M_NV_BLOCK + 0x3Cu)
#define NV_SLOTS (M_NV_BLOCK + 0x194u)
#define ROM_CUR  (M_NV_DEFAULTS + 0x3Cu)
#define SLOT_SZ  0x8Cu
#define NOR_REC  0x400u /* bank 0 offset; stock record ends at 0x3E4 */
#define CS_MAGIC   0x43344335u /* "C4C5" */
#define FX04_MAGIC 0x46583034u /* "FX04" 12 B */
#define FX05_MAGIC 0x46583035u /* "FX05" 13 B */
#define FX06_MAGIC 0x46583036u /* "FX06" 14 B */
#define FX_MAGIC   0x46583037u /* "FX07" 13 FX + 1 Focus + 2 per-slot IQ bytes */
#define QS_MAGIC   0x51533034u /* "QS04" */
#define IQ01_MAGIC 0x49513031u /* legacy "IQ01" */
#define GL_MAGIC   0x474C3031u /* "GL01" active iq_cur[2] + global prefs[16] */
#define AEL_MAGIC  0x41453031u /* "AE01" */
#define CM_MAGIC   0x434D3031u /* "CM01" */
#define FV_MAGIC   0x46563031u /* "FV01" */
#define DR_MAGIC   0x44523031u /* "DR01" DR+ shoulder params */
#define AEL_TAP_DEF  MENU_SHUTTER_TYPE
#define AEL_HOLD_DEF 0x0001u
#define FX_RAW_N     13u
#define FX_FOCUS_IDX 13u
#define FX_IQ0_IDX   14u /* [1:0]=chroma_nr, [3:2]=luma_nr, [5:4]=sharp, [7:6]=dr(0..2) */
#define FX_IQ1_IDX   15u /* [0]=auto_horizon, [1]=hl_protect, [5:2]=long_exp(0..9) */
#define FX_N         16u
#define FOCUS_MASK   0x3Cu
#define GL_PREFS_MASK 0x0FFFu /* [1:0]=night_lv, [3:2]=fbrk_step, [6:4]=fbrk_cnt, [8:7]=fbrk_dir, [9]=pocket_lock, [11:10]=qs_cap_pos */
#define LABEL(cls, sid) ((cls) + (sid) - DP2M_SID0)

static const uint8_t fx_off[FX_RAW_N] = {
    NV_COLOR_PAPER - NV_COLOR_PAPER, NV_ENGINE - NV_COLOR_PAPER,   NV_FILL - NV_COLOR_PAPER,
    NV_MINSHUTTER - NV_COLOR_PAPER,  NV_GRAIN - NV_COLOR_PAPER,    NV_HALATION - NV_COLOR_PAPER,
    NV_BW_PAPER - NV_COLOR_PAPER,    NV_LUT_SLOT - NV_COLOR_PAPER, NV_SAVED_CROP - NV_COLOR_PAPER,
    NV_CM_EFFECT - NV_COLOR_PAPER,   NV_DUOTONE_PAL - NV_COLOR_PAPER,
    NV_EXIF_META - NV_COLOR_PAPER,   NV_EXTRA_FX - NV_COLOR_PAPER,
};
static const uint8_t fx_max[FX_RAW_N] __attribute__((section(".qsmenu.fx"))) = {
    10u, 1u, 3u, 6u, 4u, 4u, 10u, 8u, 1u, 10u, 8u, NV_EXIF_META_MAX, NV_EXTRA_FX_MAX,
};
_Static_assert(NV_EXTRA_FX - NV_COLOR_PAPER < 256u, "fx_off exceeds uint8_t range");

static const uint16_t qs_ext_def[8] __attribute__((section(".qsmenu.def"))) = {
    MENU_GRAIN | MENU_QS_COPY,
    MENU_PAPER | MENU_QS_COPY,
    M_MENU_GRID | MENU_QS_COPY,
    MENU_CM_EFFECT | MENU_QS_COPY,
    MENU_SAVED_CROP | MENU_QS_COPY,
    MENU_FILL | MENU_QS_COPY,
    MENU_ENGINE | MENU_QS_COPY,
    MENU_HALATION | MENU_QS_COPY,
};

// nor bank 0 extension record (6 * 16 B = 0x60 B -> natural 4-byte alignment throughout)
static struct {
    volatile uint32_t magic;
    uint8_t slot[2][SLOT_SZ];
    volatile uint32_t fx_magic;
    uint8_t fx[5][FX_N];          /* C1..C3, F1, F2 */
    uint8_t fx_bak[FX_N];         /* pre-custom backup */
    volatile uint32_t qs_magic;
    uint16_t qs[8];               /* QS3 (0..3) & QS4 (4..7) */
    volatile uint32_t gl_magic;   /* "GL01" */
    uint8_t iq_cur[2];            /* active shooting IQ/DR/Horizon/HL/LongExp */
    uint16_t prefs;               /* global camera prefs (night_lv, fbrk, pocket_lock, qs_cap_pos) */
    volatile uint32_t ael_magic;  /* "AE01" */
    uint16_t ael_tap;
    uint16_t ael_hold;
    volatile uint32_t cm_magic;   /* "CM01" */
    uint32_t cm_mask_lo;
    uint32_t cm_mask_hi;
    volatile uint32_t fav_magic;  /* "FV01" */
    uint8_t fav[CM_FAV_MAX];      /* favorite color mode values in Color Mode menu order, 0-terminated */
    volatile uint32_t dr_magic;   /* "DR01" */
    uint8_t drp[4];               /* [0]: DR+ shoulder [2:0] knee, [4:3] shape, [6:5] highlight limit; [1..3] = 0 */
} cs;
_Static_assert(NOR_REC + sizeof cs <= 0x800u, "cs record exceeds NOR bank 0");

static __attribute__((noinline)) uint32_t cslot(uint32_t mode) {
    return mode - EXPO_C1 < 3u ? mode - EXPO_C1 : mode - EXPO_F1 < 2u ? mode - EXPO_F1 + 3u : NO_SLOT;
}

/* iq_cur[0][7:6] = 0 Off, 1 DR200, 2 DR400, 3 DR100+ (older firmware sanitizes 3 to Off);
   iq_cur[1] bit 6 = DR200+/DR400+ white-point fit, kept only while iq_cur[0] holds DR200/DR400 */
static void iq_pair_sanitize(uint8_t p[2]) {
    p[1] &= ((p[0] >> 6) - 1u) < 2u ? 0x7Fu : 0x3Fu;
    if (((p[1] >> 2) & 0xFu) > 9u) p[1] &= 0x43u;
}

static void fx_reset(void) {
    cs.fx_magic = FX_MAGIC;
    memset(cs.fx, 0, sizeof cs.fx);
    memset(cs.fx_bak, 0, sizeof cs.fx_bak);
}

static void fx_sanitize(void) {
    for (uint32_t i = 0u; i < 6u; i++) {
        uint8_t *s = i < 5u ? cs.fx[i] : cs.fx_bak;
        for (uint32_t j = 0u; j < FX_RAW_N; j++)
            if (s[j] > fx_max[j]) s[j] = 0u;
        if (((s[12] >> 2) & 7u) > 4u) s[12] = 0u;
        if (((s[FX_FOCUS_IDX] >> 4) & 7u) > 4u) s[FX_FOCUS_IDX] &= (uint8_t)~0x70u;
        iq_pair_sanitize(&s[FX_IQ0_IDX]);
    }
}

static void qs_ext_reset(void) {
    cs.qs_magic = QS_MAGIC;
    memcpy(cs.qs, qs_ext_def, sizeof cs.qs);
}

static void qs_ext_sanitize(void) {
    if (cs.qs_magic != QS_MAGIC) {
        qs_ext_reset();
        return;
    }
    for (uint32_t i = 0u; i < 8u; i++)
        if (!qs_slot_valid(cs.qs[i])) cs.qs[i] = qs_ext_def[i];
}

static __attribute__((noinline)) void gl_reset(void) {
    cs.gl_magic = GL_MAGIC;
    cs.iq_cur[0] = 0u;
    cs.iq_cur[1] = 0u;
    cs.prefs = 0u;
}

static void gl_sanitize(void) {
    if (cs.gl_magic != GL_MAGIC) {
        gl_reset();
        return;
    }
    iq_pair_sanitize(cs.iq_cur);
    cs.prefs &= GL_PREFS_MASK;
    if (((cs.prefs >> 4) & 7u) > 4u) cs.prefs &= (uint16_t)~(7u << 4);
    if (((cs.prefs >> 7) & 3u) > 2u) cs.prefs &= (uint16_t)~(3u << 7);
    if (((cs.prefs >> 10) & 3u) > 2u) cs.prefs &= (uint16_t)~(3u << 10);
}

static uint32_t ael_id_valid(uint32_t list_menu, uint32_t id) {
    const struct menu_row *t = menu_lookup(list_menu);
    if (!t) return 0u;
    for (uint32_t i = 0u; t[i].id || t[i].flags || t[i].sid || t[i].get || t[i].set; i++)
        if (t[i].value == id) return 1u;
    return 0u;
}

static __attribute__((noinline)) void ael_reset(void) {
    cs.ael_magic = AEL_MAGIC;
    cs.ael_tap = (uint16_t)AEL_TAP_DEF;
    cs.ael_hold = (uint16_t)AEL_HOLD_DEF;
}

static void ael_sanitize(void) {
    if (cs.ael_magic != AEL_MAGIC) {
        ael_reset();
        return;
    }
    if (!ael_id_valid(MENU_AEL_TAP, cs.ael_tap)) cs.ael_tap = (uint16_t)AEL_TAP_DEF;
    if (!ael_id_valid(MENU_AEL_HOLD, cs.ael_hold)) cs.ael_hold = (uint16_t)AEL_HOLD_DEF;
}

static __attribute__((noinline)) void cm_reset(void) {
    cs.cm_magic = CM_MAGIC;
    cs.cm_mask_lo = 0xFFFFFFFFu;
    cs.cm_mask_hi = 0xFFFFFFFFu;
}

static void cm_sanitize(void) {
    if (cs.cm_magic != CM_MAGIC) {
        cm_reset();
        return;
    }
    if (m_9[0].value == 3u) cs.cm_mask_lo |= 1u;
}

static __attribute__((noinline)) void fav_reset(void) {
    cs.fav_magic = FV_MAGIC;
    memset(cs.fav, 0, sizeof cs.fav);
}

static __attribute__((noinline)) void dr_reset(void) {
    cs.dr_magic = DR_MAGIC;
    memset(cs.drp, 0, sizeof cs.drp);
}

static void cs_reset(void) {
    memset(&cs, 0, sizeof cs);
    cs.magic = CS_MAGIC;
    memcpy(cs.slot[0], (const void *)ROM_CUR, SLOT_SZ);
    memcpy(cs.slot[1], (const void *)ROM_CUR, SLOT_SZ);
    cs.fx_magic = FX_MAGIC;
    qs_ext_reset();
    gl_reset();
    ael_reset();
    cm_reset();
    fav_reset();
    dr_reset();
}

// payload SDRAM .bss is not zeroed across resets and boot load can skip copy; re-init on magic mismatch
static void cs_ready(void) {
    if (cs.magic != CS_MAGIC) {
        cs_reset();
        return;
    }
    if (cs.fx_magic != FX_MAGIC) fx_reset();
    if (cs.qs_magic != QS_MAGIC) qs_ext_reset();
    if (cs.gl_magic != GL_MAGIC) gl_reset();
    if (cs.ael_magic != AEL_MAGIC) ael_reset();
    if (cs.cm_magic != CM_MAGIC) cm_reset();
    if (cs.fav_magic != FV_MAGIC) fav_reset();
    if (cs.dr_magic != DR_MAGIC) dr_reset();
}

// per-slot shooting IQ bits [5:0]: chroma_nr[1:0] | luma_nr[3:2] | sharp[5:4]
uint32_t iq_pipe_word(void) {
    if (cs.magic != CS_MAGIC || cs.gl_magic != GL_MAGIC) return 0u;
    return (uint32_t)(cs.iq_cur[0] & 0x3Fu);
}

static __attribute__((noinline)) uint32_t iq_cur_get(uint32_t idx, uint32_t shift, uint32_t mask) {
    if (cs.magic != CS_MAGIC || cs.gl_magic != GL_MAGIC) return 0u;
    return ((uint32_t)cs.iq_cur[idx] >> shift) & mask;
}

static __attribute__((noinline)) void iq_cur_set(uint32_t idx, uint32_t shift, uint32_t mask, uint32_t v) {
    cs_ready();
    cs.iq_cur[idx] = (uint8_t)((cs.iq_cur[idx] & ~(mask << shift)) | ((v & mask) << shift));
}

static __attribute__((noinline)) uint32_t gl_pref_get(uint32_t shift, uint32_t mask) {
    if (cs.magic != CS_MAGIC || cs.gl_magic != GL_MAGIC) return 0u;
    return ((uint32_t)cs.prefs >> shift) & mask;
}

static __attribute__((noinline)) void gl_pref_set(uint32_t shift, uint32_t mask, uint32_t v) {
    cs_ready();
    cs.prefs = (uint16_t)(((cs.prefs & ~(mask << shift)) | ((v & mask) << shift)) & GL_PREFS_MASK);
}

uint32_t iq_get_chroma_nr(void) { return iq_cur_get(0u, 0u, 3u); }
void iq_set_chroma_nr(uint32_t v) { iq_cur_set(0u, 0u, 3u, v); }
uint32_t iq_get_luma_nr(void) { return iq_cur_get(0u, 2u, 3u); }
void iq_set_luma_nr(uint32_t v) { iq_cur_set(0u, 2u, 3u, v); }
uint32_t iq_get_sharp_mode(void) { return iq_cur_get(0u, 4u, 3u); }
void iq_set_sharp_mode(uint32_t v) { iq_cur_set(0u, 4u, 3u, v); }
// Dynamic Range menu value 0 Off, 1 DR200, 2 DR400, 3 DR100+, 4 DR200+, 5 DR400+ (+ = shoulder fitted to the
// curve's white point; DR100+ keeps the ISO gain, so it has no ISO gating)
uint32_t iq_get_dr_level(void) { uint32_t v = iq_cur_get(0u, 6u, 3u); return v <= 2u ? v : 0u; }
uint32_t iq_get_dr_mode(void) {
    uint32_t v = iq_cur_get(0u, 6u, 3u);
    return v - 1u < 2u && iq_cur_get(1u, 6u, 1u) ? v + 3u : v;
}
uint32_t iq_get_dr_fit(void) { return iq_get_dr_mode() >= 3u; }
void iq_set_dr_mode(uint32_t v) {
    if (v > 5u) v = 0u;
    iq_cur_set(0u, 6u, 3u, v > 3u ? v - 3u : v);
    iq_cur_set(1u, 6u, 1u, v > 3u);
}

// DR+ shoulder params (DR01, sent in ipc cmd[0x34]): knee 0 Auto, 1..7 = 30..90% of the curve's white index;
// shape 0 Moderate, 1 Even, 2 Soft, 3 Follow Curve; highlight limit 0, -1/4, -1/2, -1 EV below the 12-bit top.
// Placed in the X3F cave: CODE is full
#define DRP_TEXT __attribute__((section(".x3f_text.drp")))
static DRP_TEXT __attribute__((noinline)) uint32_t drp_get(uint32_t shift, uint32_t mask) {
    if (cs.magic != CS_MAGIC || cs.dr_magic != DR_MAGIC) return 0u;
    return ((uint32_t)cs.drp[0] >> shift) & mask;
}
static DRP_TEXT __attribute__((noinline)) void drp_set(uint32_t shift, uint32_t mask, uint32_t v) {
    cs_ready();
    if (v > mask) v = 0u;
    cs.drp[0] = (uint8_t)((cs.drp[0] & ~(mask << shift)) | (v << shift));
}
DRP_TEXT uint32_t iq_dr_params(void) { return drp_get(0u, 0x7Fu); }
DRP_TEXT uint32_t iq_get_dr_knee(void) { return drp_get(0u, 7u); }
DRP_TEXT void iq_set_dr_knee(uint32_t v) { drp_set(0u, 7u, v); }
DRP_TEXT uint32_t iq_get_dr_shape(void) { return drp_get(3u, 3u); }
DRP_TEXT void iq_set_dr_shape(uint32_t v) { drp_set(3u, 3u, v); }
DRP_TEXT uint32_t iq_get_dr_limit(void) { return drp_get(5u, 3u); }
DRP_TEXT void iq_set_dr_limit(uint32_t v) { drp_set(5u, 3u, v); }
uint32_t iq_get_auto_horizon(void) { return iq_cur_get(1u, 0u, 1u); }
void iq_set_auto_horizon(uint32_t v) { iq_cur_set(1u, 0u, 1u, v); }
uint32_t iq_get_hl_protect(void) { return iq_cur_get(1u, 1u, 1u); }
void iq_set_hl_protect(uint32_t v) { iq_cur_set(1u, 1u, 1u, v); ettr_reset(); }
uint32_t iq_get_long_exp(void) { uint32_t v = iq_cur_get(1u, 2u, 0xFu); return v <= 9u ? v : 0u; }
void iq_set_long_exp(uint32_t v) { iq_cur_set(1u, 2u, 0xFu, v <= 9u ? v : 0u); }

uint32_t iq_get_night_lv(void) { return gl_pref_get(0u, 3u); }
void iq_set_night_lv(uint32_t v) { gl_pref_set(0u, 3u, v); }
uint32_t iq_get_fbrk_step(void) { return gl_pref_get(2u, 3u); }
void iq_set_fbrk_step(uint32_t v) { gl_pref_set(2u, 3u, v); }
uint32_t iq_get_fbrk_count(void) { uint32_t v = gl_pref_get(4u, 7u); return v <= 4u ? v : 0u; }
void iq_set_fbrk_count(uint32_t v) { gl_pref_set(4u, 7u, v <= 4u ? v : 0u); }
uint32_t iq_get_fbrk_dir(void) { uint32_t v = gl_pref_get(7u, 3u); return v <= 2u ? v : 0u; }
void iq_set_fbrk_dir(uint32_t v) { gl_pref_set(7u, 3u, v <= 2u ? v : 0u); }
uint32_t iq_get_pocket_lock(void) { return gl_pref_get(9u, 1u); }
void iq_set_pocket_lock(uint32_t v) { gl_pref_set(9u, 1u, v ? 1u : 0u); }
uint32_t iq_get_qs_cap_pos(void) { uint32_t v = gl_pref_get(10u, 3u); return v <= 2u ? v : 0u; }
void iq_set_qs_cap_pos(uint32_t v) { gl_pref_set(10u, 3u, v <= 2u ? v : 0u); }

__attribute__((noinline)) void cm_mask_get(uint32_t *lo, uint32_t *hi) {
    uint32_t ok = (cs.magic == CS_MAGIC && cs.cm_magic == CM_MAGIC);
    *lo = ok ? cs.cm_mask_lo : 0xFFFFFFFFu;
    *hi = ok ? cs.cm_mask_hi : 0xFFFFFFFFu;
}

uint32_t cm_row_enabled(uint32_t idx) {
    if (idx >= 63u) return 0u;
    if (m_9[idx].value == 3u) return 1u;
    uint32_t lo, hi;
    cm_mask_get(&lo, &hi);
    return (idx < 32u ? lo >> idx : hi >> (idx - 32u)) & 1u;
}

void cm_row_toggle(uint32_t idx) {
    if (idx >= 63u || m_9[idx].value == 3u) return;
    cs_ready();
    if (idx < 32u) cs.cm_mask_lo ^= 1u << idx;
    else cs.cm_mask_hi ^= 1u << (idx - 32u);
}

// favorite color modes (cmfav.c): read-only view (all zero before the record loads) & the writable record
__attribute__((section(".x3f_text.cmfav"))) const uint8_t *cm_fav_list(void) {
    static const uint8_t none[CM_FAV_MAX];
    return cs.magic == CS_MAGIC && cs.fav_magic == FV_MAGIC ? cs.fav : none;
}

uint8_t *cm_fav_buf(void) {
    cs_ready();
    return cs.fav;
}

// pocket lock: runs in BootMain right after nv_load_copy and before LCD/lens/FPGA bringup;
// require AEL + Power on power-button boot (PLAY recovery boot always unlocked);
// flash green status LED twice (70 ms) before PMIC power-off so accidental presses never look dead
uint32_t boot_pocket_lock_hook(void) {
    if (iq_get_pocket_lock() != 0u && stock_boot_mode_get() == 0u) {
        uint32_t keys = 0u;
        stock_read_boot_keys(&keys);
        if ((keys & (1u << 28)) == 0u) {
            stock_dly_tsk(20u);
            stock_read_boot_keys(&keys);
            if ((keys & (1u << 28)) == 0u) {
                for (uint32_t i = 0u; i < 2u; i++) {
                    REG32(GPIO_LED_REG) |= 0x10u;
                    stock_dly_tsk(70u);
                    REG32(GPIO_LED_REG) &= ~0x10u;
                    stock_dly_tsk(70u);
                }
                stock_pmic_power_off();
                for (;;) stock_dly_tsk(100u);
            }
        }
    }
    return stock_boot_early_init();
}
HOOK_CALL(M_BOOT_POCKET_SITE, boot_pocket_lock_hook, M_BOOT_POCKET_OLD);

uint32_t ael_get_tap(void) {
    if (cs.magic != CS_MAGIC || cs.ael_magic != AEL_MAGIC) return AEL_TAP_DEF;
    return cs.ael_tap;
}
void ael_set_tap(uint32_t v) {
    cs_ready();
    cs.ael_tap = ael_id_valid(MENU_AEL_TAP, v) ? (uint16_t)v : (uint16_t)AEL_TAP_DEF;
}
uint32_t ael_get_hold(void) {
    if (cs.magic != CS_MAGIC || cs.ael_magic != AEL_MAGIC) return AEL_HOLD_DEF;
    return cs.ael_hold;
}
void ael_set_hold(uint32_t v) {
    cs_ready();
    cs.ael_hold = ael_id_valid(MENU_AEL_HOLD, v) ? (uint16_t)v : (uint16_t)AEL_HOLD_DEF;
}

__attribute__((noinline)) uint32_t qs_ext_get(uint32_t i) {
    cs_ready();
    return i < 8u ? (uint32_t)cs.qs[i] : 0u;
}
__attribute__((noinline)) void qs_ext_set(uint32_t i, uint32_t v) {
    cs_ready();
    if (i < 8u) cs.qs[i] = (uint16_t)v;
}

#define QS_EXT_THUNK(i) \
    static uint32_t qs_ext_g##i(void) { return qs_ext_get(i##u); } \
    static void qs_ext_s##i(uint32_t v) { qs_ext_set(i##u, v); }
QS_EXT_THUNK(0) QS_EXT_THUNK(1) QS_EXT_THUNK(2) QS_EXT_THUNK(3)
QS_EXT_THUNK(4) QS_EXT_THUNK(5) QS_EXT_THUNK(6) QS_EXT_THUNK(7)

uint32_t (*const qs_ext_get_fn[8])(void) __attribute__((section(".qsmenu.gs"))) = {
    qs_ext_g0, qs_ext_g1, qs_ext_g2, qs_ext_g3, qs_ext_g4, qs_ext_g5, qs_ext_g6, qs_ext_g7,
};
void (*const qs_ext_set_fn[8])(uint32_t) __attribute__((section(".qsmenu.gs"))) = {
    qs_ext_s0, qs_ext_s1, qs_ext_s2, qs_ext_s3, qs_ext_s4, qs_ext_s5, qs_ext_s6, qs_ext_s7,
};

static uint8_t focus_pack_cur(void) {
    uint32_t pc = REG8(NV_PEAKCOL);
    uint32_t ps = REG8(NV_PEAKSENS);
    uint32_t lo = pc <= 0xBFu ? ((pc >> 2) & 0x0Fu) : 0u;
    uint32_t hi = ps <= 0x7Fu ? ((ps >> 2) & 0x0Fu) : 0u;
    if ((hi & 7u) > 4u) hi &= ~7u;
    return (uint8_t)(lo | (hi << 4));
}

static void focus_apply_byte(uint8_t f) {
    uint32_t pc = REG8(NV_PEAKCOL);
    uint32_t ps = REG8(NV_PEAKSENS);
    if (pc > 0xBFu) pc = 0u;
    if (ps > 0x7Fu) ps = 0u;
    uint32_t hi = ((uint32_t)f >> 4) & 0x0Fu;
    if ((hi & 7u) > 4u) hi &= ~7u;
    REG8(NV_PEAKCOL)  = (uint8_t)((pc & ~FOCUS_MASK) | (((uint32_t)f & 0x0Fu) << 2));
    REG8(NV_PEAKSENS) = (uint8_t)((ps & ~FOCUS_MASK) | (hi << 2));
}

static void fx_capture(uint8_t *dst) {
    for (uint32_t i = 0u; i < FX_RAW_N; i++) dst[i] = REG8(NV_COLOR_PAPER + fx_off[i]);
    dst[FX_FOCUS_IDX] = focus_pack_cur();
    dst[FX_IQ0_IDX] = cs.iq_cur[0];
    dst[FX_IQ1_IDX] = cs.iq_cur[1];
}

static void fx_apply(const uint8_t *src) {
    for (uint32_t i = 0u; i < FX_RAW_N; i++) REG8(NV_COLOR_PAPER + fx_off[i]) = src[i];
    focus_apply_byte(src[FX_FOCUS_IDX]);
    cs.iq_cur[0] = src[FX_IQ0_IDX];
    cs.iq_cur[1] = src[FX_IQ1_IDX];
    iq_pair_sanitize(cs.iq_cur);
    ettr_reset();
    df_nr_sync();
}

static uint32_t fx_same(const uint8_t *src) {
    for (uint32_t i = 0u; i < FX_RAW_N; i++)
        if (REG8(NV_COLOR_PAPER + fx_off[i]) != src[i]) return 0u;
    return focus_pack_cur() == src[FX_FOCUS_IDX]
        && cs.iq_cur[0] == src[FX_IQ0_IDX]
        && cs.iq_cur[1] == src[FX_IQ1_IDX];
}

uint8_t *slot_ptr(uint32_t i) {
    if (i < 3u) return (uint8_t *)NV_SLOTS + i * SLOT_SZ;
    cs_ready();
    return cs.slot[i == 4u ? 1u : 0u];
}

static void slot_load(uint32_t i) {
    cs_ready();
    memcpy((void *)NV_CUR, slot_ptr(i), SLOT_SZ);
    if (i < 5u) fx_apply(cs.fx[i]);
}

void slot_save(uint32_t i) {
    if (i < 5u) {
        cs_ready();
        memcpy(slot_ptr(i), (const void *)NV_CUR, SLOT_SZ);
        fx_capture(cs.fx[i]);
    }
}
HOOK_CALL(M_SLOT_SAVE_SITE, slot_save, M_SLOT_SAVE_OLD);

HOOK_BL(M_SLOT_PTR_SITE, slot_ptr, M_SLOT_PTR_EXPECT);
HOOK_HALF(M_SLOT_PTR_H1, 0x38FF, 0x4350);
HOOK_HALF(M_SLOT_PTR_H2, 0x3895, 0x1880);

void expo_switch(uint32_t old, uint32_t mode) {
    uint32_t s = cslot(mode);
    uint32_t from_custom = cslot(old) != NO_SLOT;
    if (s != NO_SLOT) {
        if (old != EXPO_PLAYBACK) {
            cs_ready();
            if (!from_custom) {
                stock_cur_backup();
                fx_capture(cs.fx_bak);
            }
            slot_load(s);
        }
        stock_cur_apply();
        stock_lv_refresh();
        return;
    }
    if (mode == EXPO_PLAYBACK) return;
    if (mode == EXPO_MOVIE) stock_movie_apply();
    if (from_custom) {
        cs_ready();
        stock_cur_restore();
        fx_apply(cs.fx_bak);
        stock_cur_apply();
        if (mode != EXPO_MOVIE) stock_lv_refresh();
    }
    if (mode != EXPO_MOVIE) stock_still_apply();
}

void expo_boot_reload(void) {
    boot_mark(8u);
    uint32_t s = cslot(stock_get_expo_mode());
    if (s != NO_SLOT) slot_load(s);
}
HOOK_CALL(M_EXPO_BOOT_SITE, expo_boot_reload, M_EXPO_BOOT_OLD);

uint32_t expo_mode_c1(void) {
    uint32_t m = stock_get_expo_mode();
    return cslot(m) != NO_SLOT ? EXPO_C1 : m;
}
HOOK_CALL(M_EXPO_C1_S1, expo_mode_c1, M_GET_EXPO_OLD);
HOOK_CALL(M_EXPO_C1_S2, expo_mode_c1, M_GET_EXPO_OLD);
HOOK_CALL(M_EXPO_C1_S3, expo_mode_c1, M_GET_EXPO_OLD);

static const uint16_t widget_icons[5] = {
    0xB7, 0xB8, 0xB9, LABEL(ICON_LABEL_WIDGET, SID_F1), LABEL(ICON_LABEL_WIDGET, SID_F2),
};

const void *widget_icon(void) {
    uint32_t s = cslot(stock_get_expo_mode());
    return s < 5u ? stock_icon(widget_icons[s]) : 0;
}
HOOK_CALL(M_WIDGET_ICON_SITE, widget_icon, M_ICON_OLD);

uint32_t widget_slot_same(void) {
    uint32_t s = cslot(stock_get_expo_mode());
    if (s >= 5u) return 0u;
    cs_ready();
    return stock_slot_same(s) && fx_same(cs.fx[s]);
}
HOOK_CALL(M_WIDGET_SAME_SITE, widget_slot_same, M_SLOT_SAME_OLD);

struct mode_cell {
    uint32_t mode;
    uint16_t icon, pad;
};
static struct {
    uint16_t cursor, pad;
    struct mode_cell cell[11];
} mode_strip = { .cell = {
    { 4, 0xAF, 0 }, { 0, 0xB0, 0 }, { 1, 0xB1, 0 }, { 2, 0xB2, 0 }, { 3, 0xB3, 0 },
    { 5, 0xB4, 0 }, { 6, 0xB5, 0 }, { 7, 0xB6, 0 },
    { 9, LABEL(ICON_LABEL_MODE, SID_F1), 0 }, { 10, LABEL(ICON_LABEL_MODE, SID_F2), 0 },
} };
HOOK_WORD(M_MODE_SCR_BASE + 0x26Eu, mode_strip.cell, M_MODE_STRIP_OLD);
HOOK_HALF(M_MODE_SCR_BASE + 0x094u, 0x2C0A, 0x2C08);
HOOK_HALF(M_MODE_SCR_BASE + 0x0DEu, 0x2109, 0x2107);
HOOK_HALF(M_MODE_SCR_BASE + 0x134u, 0x2109, 0x2107);
HOOK_HALF(M_MODE_SCR_BASE + 0x19Eu, 0x280A, 0x2808);
HOOK_HALF(M_MODE_SCR_BASE + 0x000u, 0x2082, 0x2005);
HOOK_HALF(M_MODE_SCR_BASE + 0x002u, 0x0080, 0x01C0);

static const uint16_t custom_icons[5] __attribute__((aligned(4))) = {
    0xB4, 0xB5, 0xB6, LABEL(ICON_LABEL_MODE, SID_F1), LABEL(ICON_LABEL_MODE, SID_F2),
};
HOOK_WORD(M_CUST_SCR_BASE + 0x30Au, custom_icons, M_CUST_ICONS_OLD);
HOOK_HALF(M_CUST_SCR_BASE + 0x0C2u, 0x4991, 0xA909);
HOOK_HALF(M_CUST_SCR_BASE + 0x13Eu, 0x4872, 0xA809);
HOOK_HALF(M_CUST_SCR_BASE + 0x11Eu, 0x2C05, 0x2C03);
HOOK_HALF(M_CUST_SCR_BASE + 0x20Eu, 0x2104, 0x2102);
HOOK_HALF(M_CUST_SCR_BASE + 0x22Cu, 0x2104, 0x2102);
HOOK_HALF(M_CUST_SCR_BASE + 0x000u, 0x2178, 0x21BC);
HOOK_HALF(M_CUST_SCR_BASE + 0x006u, 0x3014, 0x3024);
HOOK_HALF(M_CUST_SCR_BASE + 0x01Au, 0x2178, 0x21BC);
HOOK_HALF(M_CUST_SCR_BASE + 0x020u, 0x3001, 0x3011);
HOOK_HALF(M_CUST_SCR_BASE + 0x062u, 0x2178, 0x21BC);
HOOK_HALF(M_CUST_SCR_BASE + 0x068u, 0x3092, 0x30E6);
HOOK_HALF(M_CUST_SCR_BASE + 0x0AAu, 0x2178, 0x21BC);
HOOK_HALF(M_CUST_SCR_BASE + 0x0B0u, 0x3033, 0x3065);

// boot load: migrate legacy fx04/fx05/fx06 + iq01 records into fx07 + gl01 seamlessly
__attribute__((section(".data_text.nv_load"))) void nv_load_copy(void *dst, const uint8_t *src, uint32_t n) {
    menus_unpack(); /* first boot use of the menu tables (cm_fav_sanitize reads m_9) */
    boot_mark(0u);
    memcpy(dst, src, n);
    if (n >= NV_QS_SLOTS_OFF + 32u) qs_sanitize_nv((uint8_t *)dst);
    const uint8_t *raw = src - 0x20 + NOR_REC;
    memcpy(&cs, raw, sizeof cs);
    if (cs.magic == CS_MAGIC &&
        (cs.fx_magic == FX04_MAGIC || cs.fx_magic == FX05_MAGIC || cs.fx_magic == FX06_MAGIC)) {
        uint32_t old_n = cs.fx_magic == FX04_MAGIC ? 12u : cs.fx_magic == FX05_MAGIC ? 13u : 14u;
        uint32_t old_qoff = cs.fx_magic == FX04_MAGIC ? 0x168u : cs.fx_magic == FX05_MAGIC ? 0x170u : 0x174u;
        uint32_t old_qsm = 0u;
        uint16_t old_qs[8];
        memcpy(&old_qsm, raw + old_qoff, 4u);
        memcpy(old_qs, raw + old_qoff + 4u, sizeof old_qs);

        uint32_t old_iqm = 0u, old_iq = 0u;
        uint32_t old_aelm = 0u, old_cmm = 0u, old_lo = 0xFFFFFFFFu, old_hi = 0xFFFFFFFFu;
        uint16_t old_tap = (uint16_t)AEL_TAP_DEF, old_hold = (uint16_t)AEL_HOLD_DEF;
        if (cs.fx_magic == FX06_MAGIC) {
            memcpy(&old_iqm, raw + 0x188u, 4u);
            memcpy(&old_iq, raw + 0x18Cu, 4u);
            memcpy(&old_aelm, raw + 0x190u, 4u);
            memcpy(&old_tap, raw + 0x194u, 2u);
            memcpy(&old_hold, raw + 0x196u, 2u);
            memcpy(&old_cmm, raw + 0x198u, 4u);
            memcpy(&old_lo, raw + 0x19Cu, 4u);
            memcpy(&old_hi, raw + 0x1A0u, 4u);
        }

        fx_reset();
        for (uint32_t i = 0u; i < 6u; i++) {
            uint8_t *slot_dst = i < 5u ? cs.fx[i] : cs.fx_bak;
            memcpy(slot_dst, raw + 0x120u + i * old_n, old_n);
            /* old fx04/05/06 inverted distortion bit (0=on) -> clear to default off (0) on migration */
            if (old_n >= 12u) slot_dst[11] &= (uint8_t)~0x04u;
            if (old_n >= 13u && slot_dst[12] > NV_EXTRA_FX_MAX) slot_dst[12] &= 0x1Fu;
        }
        if (n > 0x12u) ((uint8_t *)dst)[0x12u] &= (uint8_t)~0x04u;
        cs.qs_magic = old_qsm;
        memcpy(cs.qs, old_qs, sizeof cs.qs);
        gl_reset();
        if (old_iqm == IQ01_MAGIC) {
            uint32_t dr = ((old_iq >> 6) & 3u) == 3u ? (((old_iq >> 23) & 1u) ? 2u : 1u) : 0u;
            uint32_t hl = ((old_iq >> 21) & 3u) != 0u ? 1u : 0u;
            uint32_t lexp = (old_iq >> 24) & 0xFu;
            if (lexp > 9u) lexp = 0u;
            cs.iq_cur[0] = (uint8_t)((old_iq & 0x3Fu) | (dr << 6));
            cs.iq_cur[1] = (uint8_t)(((old_iq >> 11) & 1u) | (hl << 1) | (lexp << 2));
            cs.prefs = (uint16_t)(
                (((old_iq >> 12) & 3u) << 0) |
                (((old_iq >> 14) & 3u) << 2) |
                (((old_iq >> 16) & 7u) << 4) |
                (((old_iq >> 19) & 3u) << 7) |
                (((old_iq >> 31) & 1u) << 9)
            );
            for (uint32_t i = 0u; i < 6u; i++) {
                uint8_t *slot_dst = i < 5u ? cs.fx[i] : cs.fx_bak;
                slot_dst[FX_IQ0_IDX] = cs.iq_cur[0];
                slot_dst[FX_IQ1_IDX] = cs.iq_cur[1];
            }
        }
        if (old_aelm == AEL_MAGIC) {
            cs.ael_magic = AEL_MAGIC;
            cs.ael_tap = old_tap;
            cs.ael_hold = old_hold;
        } else {
            ael_reset();
        }
        if (old_cmm == CM_MAGIC) {
            cs.cm_magic = CM_MAGIC;
            cs.cm_mask_lo = old_lo;
            cs.cm_mask_hi = old_hi;
        } else {
            cm_reset();
        }
    }
    cs_ready();
    fx_sanitize();
    qs_ext_sanitize();
    gl_sanitize();
    ael_sanitize();
    cm_sanitize();
    cm_fav_sanitize();
    cs.drp[0] &= 0x7Fu;
    memset(&cs.drp[1], 0, 3u);
    df_nr_sync();
}
HOOK_CALL(M_NV_LOAD_SITE, nv_load_copy, M_MEMCPY_OLD);

void nv_flush_write(uint32_t off, uint32_t n, uint8_t *buf) {
    if (off > NOR_REC || n > NOR_REC - off) {
        stock_nor_write(off, n, buf);
        return;
    }
    cs_ready();
    memset(buf + n, 0, NOR_REC - off - n);
    memcpy(buf + NOR_REC - off, &cs, sizeof cs);
    stock_nor_write(off, NOR_REC - off + sizeof cs, buf);
}
HOOK_CALL(M_NV_FLUSH_SITE, nv_flush_write, M_NOR_WRITE_OLD);

void nv_reset_copy(void *dst, const void *src, uint32_t n) {
    memcpy(dst, src, n);
    cs_reset();
    df_nr_sync();
}
HOOK_CALL(M_NV_RESET_SITE, nv_reset_copy, M_MEMCPY_OLD);
