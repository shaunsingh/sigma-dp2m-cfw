// exposure modes F1/F2 (values 9/10): slots 3/4 live in payload RAM and persist after the stock record in NOR bank 0
#include "dp2m.h"
#include "catalog.h"

#define EXPO_MOVIE    4u
#define EXPO_C1       5u
#define EXPO_PLAYBACK 8u
#define EXPO_F1       9u
#define NO_SLOT       0xFFu

#define NV_CUR   (M_NV_BLOCK + 0x3Cu)    /* shooting settings, the unit a slot stores */
#define NV_SLOTS (M_NV_BLOCK + 0x194u)   /* C1..C3 */
#define ROM_CUR  (M_NV_DEFAULTS + 0x3Cu) /* NVRAM defaults */
#define SLOT_SZ  0x8Cu
#define NOR_REC  0x400u                /* bank 0 offset; the stock record ends at 0x3E4 */
#define CS_MAGIC     0x43344335u       /* "C4C5" */
#define FX04_MAGIC   0x46583034u       /* "FX04" legacy 12-byte FX record */
#define FX05_MAGIC   0x46583035u       /* "FX05" legacy 13-byte FX record */
#define FX_MAGIC     0x46583036u       /* "FX06" 13 FX bytes + 1 packed Focus byte */
#define QS_MAGIC     0x51533034u       /* "QS04" */
#define IQ_MAGIC     0x49513031u       /* "IQ01" m5 hw iq + shooting tools settings */
#define AEL_MAGIC    0x41453031u       /* "AE01" AEL Custom remap (tap toggle + hold+dial) */
#define CM_MAGIC     0x434D3031u       /* "CM01" in-camera Color Mode enable bitmask */
#define AEL_TAP_DEF  MENU_SHUTTER_TYPE /* default Tap Toggle: Shutter Mode */
#define AEL_HOLD_DEF 0x0001u           /* default Hold + Dial: ISO Sensitivity */
#define IQ_PIPE_MASK 0xFFFFFFFFu       /* [9:0]=hw_iq, [10]=tca, [11]=horizon, [13:12]=night_lv, [15:14]=fbrk_step, [18:16]=fbrk_cnt, [20:19]=fbrk_dir, [22:21]=ae_ettr, [23]=dr400, [27:24]=long_exp, [30:28]=bw_filter, [31]=pocket_lock */
#define FX_RAW_N     13u
#define FX_FOCUS_IDX 13u
#define FX_N         14u
#define FOCUS_MASK   0x3Cu             /* bits[5:2] in both NV_PEAKCOL & NV_PEAKSENS */
#define APPLET_TEXT  __attribute__((section(".cqs_text")))

#define LABEL(cls, sid) ((cls) + (sid) - DP2M_SID0)

// per-custom-slot film & shooting settings stored outside stock NV_CUR (offsets from NV_COLOR_PAPER)
static const uint8_t fx_off[FX_RAW_N] = {
    NV_COLOR_PAPER - NV_COLOR_PAPER, NV_ENGINE - NV_COLOR_PAPER,   NV_FILL - NV_COLOR_PAPER,
    NV_MINSHUTTER - NV_COLOR_PAPER,  NV_GRAIN - NV_COLOR_PAPER,    NV_HALATION - NV_COLOR_PAPER,
    NV_BW_PAPER - NV_COLOR_PAPER,    NV_LUT_SLOT - NV_COLOR_PAPER, NV_SAVED_CROP - NV_COLOR_PAPER,
    NV_CM_EFFECT - NV_COLOR_PAPER,   NV_DUOTONE_PAL - NV_COLOR_PAPER,
    NV_EXIF_META - NV_COLOR_PAPER, NV_EXTRA_FX - NV_COLOR_PAPER,
};
static const uint8_t fx_max[FX_RAW_N] __attribute__((section(".qsmenu.fx"))) = {
    10u, 1u, 3u, 6u, 4u, 4u, 10u, 8u, 1u, 10u, 8u, NV_EXIF_META_MAX, NV_EXTRA_FX_MAX,
};
_Static_assert(NV_EXTRA_FX - NV_COLOR_PAPER < 256u, "fx_off exceeds uint8_t range");

// QS3 & QS4 defaults in stock slot order (0=Down, 1=Left, 2=Right, 3=Up per bank)
static const uint16_t qs_ext_def[8] __attribute__((section(".qsmenu.def"))) = {
    MENU_GRAIN | MENU_QS_COPY,      /* QS3 Down:  Film Grain */
    MENU_PAPER | MENU_QS_COPY,      /* QS3 Left:  Print Paper / LUT / DuoTone */
    M_MENU_GRID | MENU_QS_COPY,     /* QS3 Right: Grid / HUD / Aspect Mask */
    MENU_CM_EFFECT | MENU_QS_COPY,  /* QS3 Up:    Color Effect */
    MENU_SAVED_CROP | MENU_QS_COPY, /* QS4 Down:  Match LV Mask */
    MENU_FILL | MENU_QS_COPY,       /* QS4 Left:  X3 Fill Light */
    MENU_ENGINE | MENU_QS_COPY,     /* QS4 Right: Film Engine */
    MENU_HALATION | MENU_QS_COPY,   /* QS4 Up:    Halation */
};

// RAM image of the NOR record (6 * 14 B = 0x54 B -> qs_magic naturally 4-byte aligned at +0x174)
static struct {
    volatile uint32_t magic;
    uint8_t slot[2][SLOT_SZ];
    volatile uint32_t fx_magic;
    uint8_t fx[5][FX_N];               /* C1..C3, F1, F2: 13 FX bytes + 1 packed Focus byte */
    uint8_t fx_bak[FX_N];              /* pre-custom backup */
    volatile uint32_t qs_magic;
    uint16_t qs[8];                    /* QS3 (0..3) & QS4 (4..7) menu IDs */
    volatile uint32_t iq_magic;        /* "IQ01" */
    uint32_t iq_pipe;                  /* M5 HW IQ + shooting tools + Pocket Lock bitfield (IQ_PIPE_MASK, bits [31:0]) */
    volatile uint32_t ael_magic;       /* "AE01" */
    uint16_t ael_tap;                  /* AEL Custom Tap Toggle menu ID (0 = Off) */
    uint16_t ael_hold;                 /* AEL Custom Hold + Dial menu ID (0 = Off) */
    volatile uint32_t cm_magic;        /* "CM01" */
    uint32_t cm_mask_lo;               /* enabled bitmask for m_9 rows 0..31 (1 = enabled) */
    uint32_t cm_mask_hi;               /* enabled bitmask for m_9 rows 32..63 (1 = enabled) */
} cs;
_Static_assert(NOR_REC + sizeof cs <= 0x800u, "cs record exceeds NOR bank 0");
_Static_assert(sizeof cs == 0x1A4u, "unexpected cs record size");

static uint32_t cslot(uint32_t mode) {
    return mode - EXPO_C1 < 3u ? mode - EXPO_C1 : mode - EXPO_F1 < 2u ? mode - EXPO_F1 + 3u : NO_SLOT;
}

static void fx_reset(void) {
    cs.fx_magic = FX_MAGIC;
    memset(cs.fx, 0, sizeof cs.fx);
    memset(cs.fx_bak, 0, sizeof cs.fx_bak);
}

static __attribute__((section(".applet.text"), minsize)) void fx_sanitize(void) {
    for (uint32_t i = 0; i < 6u; i++) {
        uint8_t *s = i < 5u ? cs.fx[i] : cs.fx_bak;
        for (uint32_t j = 0; j < FX_RAW_N; j++)
            if (s[j] > fx_max[j]) s[j] = 0u;
        if (((s[12] >> 2) & 7u) > 4u) s[12] = 0u;
        if (((s[FX_FOCUS_IDX] >> 4) & 7u) > 4u) s[FX_FOCUS_IDX] &= (uint8_t)~0x70u;
    }
}

static APPLET_TEXT void qs_ext_reset(void) {
    cs.qs_magic = QS_MAGIC;
    memcpy(cs.qs, qs_ext_def, sizeof cs.qs);
}

static APPLET_TEXT void qs_ext_sanitize(void) {
    if (cs.qs_magic != QS_MAGIC) {
        qs_ext_reset();
        return;
    }
    for (uint32_t i = 0; i < 8u; i++) {
        uint32_t v = cs.qs[i];
        if (!qs_slot_valid(v)) cs.qs[i] = qs_ext_def[i];
    }
}

static APPLET_TEXT void iq_reset(void) {
    cs.iq_magic = IQ_MAGIC;
    cs.iq_pipe = 0u;
}

static APPLET_TEXT void iq_sanitize(void) {
    if (cs.iq_magic != IQ_MAGIC) {
        iq_reset();
        return;
    }
    cs.iq_pipe &= IQ_PIPE_MASK;
    if (((cs.iq_pipe >> 6) & 3u) != 3u) cs.iq_pipe &= ~(1u << 23);
    if (((cs.iq_pipe >> 16) & 7u) > 4u) cs.iq_pipe &= ~(7u << 16);
    if (((cs.iq_pipe >> 19) & 3u) > 2u) cs.iq_pipe &= ~(3u << 19);
    if (((cs.iq_pipe >> 21) & 3u) > 2u) cs.iq_pipe &= ~(3u << 21);
    if (((cs.iq_pipe >> 24) & 0xFu) > 9u) cs.iq_pipe &= ~(0xFu << 24);
    if (((cs.iq_pipe >> 28) & 7u) > 6u) cs.iq_pipe &= ~(7u << 28);
}

static APPLET_TEXT uint32_t ael_id_valid(uint32_t list_menu, uint32_t id) {
    const struct menu_row *t = menu_lookup(list_menu);
    if (!t) return 0u;
    for (uint32_t i = 0u; t[i].id || t[i].flags || t[i].sid || t[i].get || t[i].set; i++)
        if (t[i].value == id) return 1u;
    return 0u;
}

static APPLET_TEXT void ael_reset(void) {
    cs.ael_magic = AEL_MAGIC;
    cs.ael_tap = (uint16_t)AEL_TAP_DEF;
    cs.ael_hold = (uint16_t)AEL_HOLD_DEF;
}

static APPLET_TEXT void ael_sanitize(void) {
    if (cs.ael_magic != AEL_MAGIC) {
        ael_reset();
        return;
    }
    if (!ael_id_valid(MENU_AEL_TAP, cs.ael_tap)) cs.ael_tap = (uint16_t)AEL_TAP_DEF;
    if (!ael_id_valid(MENU_AEL_HOLD, cs.ael_hold)) cs.ael_hold = (uint16_t)AEL_HOLD_DEF;
}

#define EX_MIN __attribute__((section(".exif_text"), minsize))

static EX_MIN void cm_reset(void) {
    cs.cm_magic = CM_MAGIC;
    cs.cm_mask_lo = 0xFFFFFFFFu;
    cs.cm_mask_hi = 0xFFFFFFFFu;
}

static EX_MIN void cm_sanitize(void) {
    if (cs.cm_magic != CM_MAGIC) {
        cm_reset();
        return;
    }
    /* row 0 is always Standard (value == 3); keep bit 0 set */
    if (m_9[0].value == 3u) cs.cm_mask_lo |= 1u;
}

static __attribute__((section(".applet.text"), minsize)) void cs_reset(void) {
    memset(&cs, 0, sizeof cs);
    cs.magic = CS_MAGIC;
    memcpy(cs.slot[0], (const void *)ROM_CUR, SLOT_SZ);
    memcpy(cs.slot[1], (const void *)ROM_CUR, SLOT_SZ);
    cs.fx_magic = FX_MAGIC;
    qs_ext_reset();
    iq_reset();
    ael_reset();
    cm_reset();
}

// payload RAM is not cleared at boot and the boot load skips the copy if its buffer allocation fails
static void cs_ready(void) {
    if (cs.magic != CS_MAGIC) {
        cs_reset();
        return;
    }
    if (cs.fx_magic != FX_MAGIC) fx_reset();
    if (cs.qs_magic != QS_MAGIC) qs_ext_reset();
    if (cs.iq_magic != IQ_MAGIC) iq_reset();
    if (cs.ael_magic != AEL_MAGIC) ael_reset();
    if (cs.cm_magic != CM_MAGIC) cm_reset();
}

APPLET_TEXT uint32_t iq_pipe_word(void) {
    if (cs.magic != CS_MAGIC || cs.iq_magic != IQ_MAGIC) return 0u;
    return cs.iq_pipe & 0x000003FFu;
}

static APPLET_TEXT __attribute__((noinline)) uint32_t iq_get_field(uint32_t shift, uint32_t mask) {
    if (cs.magic != CS_MAGIC || cs.iq_magic != IQ_MAGIC) return 0u;
    return (cs.iq_pipe >> shift) & mask;
}

static APPLET_TEXT __attribute__((noinline)) void iq_set_field(uint32_t shift, uint32_t mask, uint32_t v) {
    cs_ready();
    cs.iq_pipe = ((cs.iq_pipe & ~(mask << shift)) | ((v & mask) << shift)) & IQ_PIPE_MASK;
}

APPLET_TEXT uint32_t iq_get_chroma_nr(void) { return iq_get_field(0u, 3u); }
APPLET_TEXT void iq_set_chroma_nr(uint32_t v) { iq_set_field(0u, 3u, v); }
APPLET_TEXT uint32_t iq_get_luma_nr(void) { return iq_get_field(2u, 3u); }
APPLET_TEXT void iq_set_luma_nr(uint32_t v) { iq_set_field(2u, 3u, v); }
APPLET_TEXT uint32_t iq_get_sharp_mode(void) { return iq_get_field(4u, 3u); }
APPLET_TEXT void iq_set_sharp_mode(uint32_t v) { iq_set_field(4u, 3u, v); }
APPLET_TEXT uint32_t iq_get_tone_curve(void) {
    uint32_t lo = iq_get_field(6u, 3u);
    return (lo == 3u && iq_get_field(23u, 1u) != 0u) ? 4u : lo;
}
APPLET_TEXT void iq_set_tone_curve(uint32_t v) {
    if (v > 4u) v = 0u;
    cs_ready();
    uint32_t lo = v == 4u ? 3u : v;
    uint32_t hi = v == 4u ? 1u : 0u;
    cs.iq_pipe = ((cs.iq_pipe & ~((3u << 6) | (1u << 23))) | (lo << 6) | (hi << 23)) & IQ_PIPE_MASK;
}
APPLET_TEXT uint32_t iq_get_rgb_lut(void) { return iq_get_field(8u, 3u); }
APPLET_TEXT void iq_set_rgb_lut(uint32_t v) { iq_set_field(8u, 3u, v); }
APPLET_TEXT uint32_t iq_get_tca(void) { return iq_get_field(10u, 1u); }
APPLET_TEXT void iq_set_tca(uint32_t v) { iq_set_field(10u, 1u, v); }
APPLET_TEXT uint32_t iq_get_auto_horizon(void) { return iq_get_field(11u, 1u); }
APPLET_TEXT void iq_set_auto_horizon(uint32_t v) { iq_set_field(11u, 1u, v); }
APPLET_TEXT uint32_t iq_get_night_lv(void) { return iq_get_field(12u, 3u); }
APPLET_TEXT void iq_set_night_lv(uint32_t v) { iq_set_field(12u, 3u, v); }
APPLET_TEXT uint32_t iq_get_fbrk_step(void) { return iq_get_field(14u, 3u); }
APPLET_TEXT void iq_set_fbrk_step(uint32_t v) { iq_set_field(14u, 3u, v); }
APPLET_TEXT uint32_t iq_get_fbrk_count(void) { uint32_t v = iq_get_field(16u, 7u); return v <= 4u ? v : 0u; }
APPLET_TEXT void iq_set_fbrk_count(uint32_t v) { iq_set_field(16u, 7u, v <= 4u ? v : 0u); }
APPLET_TEXT uint32_t iq_get_fbrk_dir(void) { uint32_t v = iq_get_field(19u, 3u); return v <= 2u ? v : 0u; }
APPLET_TEXT void iq_set_fbrk_dir(uint32_t v) { iq_set_field(19u, 3u, v <= 2u ? v : 0u); }
APPLET_TEXT uint32_t iq_get_ae_ettr(void) { uint32_t v = iq_get_field(21u, 3u); return v <= 2u ? v : 0u; }
APPLET_TEXT void iq_set_ae_ettr(uint32_t v) { iq_set_field(21u, 3u, v <= 2u ? v : 0u); ettr_reset(); }
APPLET_TEXT uint32_t iq_get_long_exp(void) { uint32_t v = iq_get_field(24u, 0xFu); return v <= 9u ? v : 0u; }
APPLET_TEXT void iq_set_long_exp(uint32_t v) { iq_set_field(24u, 0xFu, v <= 9u ? v : 0u); }
#if DP2M_BW_FILTERS
APPLET_TEXT uint32_t iq_get_bw_filter(void) { uint32_t v = iq_get_field(28u, 7u); return v <= 6u ? v : 0u; }
APPLET_TEXT void iq_set_bw_filter(uint32_t v) { iq_set_field(28u, 7u, v <= 6u ? v : 0u); stock_lv_refresh(); }
#else
APPLET_TEXT uint32_t iq_get_bw_filter(void) { return 0u; }
#endif
EX_MIN uint32_t iq_get_pocket_lock(void) { return iq_get_field(31u, 1u); }
EX_MIN void iq_set_pocket_lock(uint32_t v) { iq_set_field(31u, 1u, v ? 1u : 0u); }

EX_MIN void cm_mask_get(uint32_t *lo, uint32_t *hi) {
    uint32_t ok = (cs.magic == CS_MAGIC && cs.cm_magic == CM_MAGIC);
    *lo = ok ? cs.cm_mask_lo : 0xFFFFFFFFu;
    *hi = ok ? cs.cm_mask_hi : 0xFFFFFFFFu;
}

EX_MIN uint32_t cm_row_enabled(uint32_t idx) {
    if (idx >= 63u) return 0u;
    if (m_9[idx].value == 3u) return 1u;
    uint32_t lo, hi;
    cm_mask_get(&lo, &hi);
    return (idx < 32u ? lo >> idx : hi >> (idx - 32u)) & 1u;
}

__attribute__((section(".focus.text"), minsize)) void cm_row_toggle(uint32_t idx) {
    if (idx >= 63u || m_9[idx].value == 3u) return;
    cs_ready();
    if (idx < 32u) cs.cm_mask_lo ^= 1u << idx;
    else cs.cm_mask_hi ^= 1u << (idx - 32u);
}

/* Pocket Lock: runs in BootMain right after nv_load_copy() and before LCD/lens/FPGA bringup.
 * Only enforces AEL + Power on POWER-button boot (boot_mode == 0); PLAY recovery boot is never locked. */
EX_MIN uint32_t boot_pocket_lock_hook(void) {
    if (iq_get_pocket_lock() != 0u && stock_boot_mode_get() == 0u) {
        uint32_t keys = 0u;
        stock_read_boot_keys(&keys);
        if ((keys & (1u << 28)) == 0u) {
            stock_dly_tsk(20u);
            stock_read_boot_keys(&keys);
            if ((keys & (1u << 28)) == 0u) {
                stock_pmic_power_off();
                for (;;) stock_dly_tsk(100u);
            }
        }
    }
    return stock_boot_early_init();
}
HOOK_CALL(M_BOOT_POCKET_SITE, boot_pocket_lock_hook, M_BOOT_POCKET_OLD);

APPLET_TEXT uint32_t ael_get_tap(void) {
    if (cs.magic != CS_MAGIC || cs.ael_magic != AEL_MAGIC) return AEL_TAP_DEF;
    return cs.ael_tap;
}
APPLET_TEXT void ael_set_tap(uint32_t v) {
    cs_ready();
    cs.ael_tap = ael_id_valid(MENU_AEL_TAP, v) ? (uint16_t)v : (uint16_t)AEL_TAP_DEF;
}
APPLET_TEXT uint32_t ael_get_hold(void) {
    if (cs.magic != CS_MAGIC || cs.ael_magic != AEL_MAGIC) return AEL_HOLD_DEF;
    return cs.ael_hold;
}
APPLET_TEXT void ael_set_hold(uint32_t v) {
    cs_ready();
    cs.ael_hold = ael_id_valid(MENU_AEL_HOLD, v) ? (uint16_t)v : (uint16_t)AEL_HOLD_DEF;
}

APPLET_TEXT uint32_t qs_ext_get(uint32_t i) {
    cs_ready();
    return i < 8u ? (uint32_t)cs.qs[i] : 0u;
}

APPLET_TEXT void qs_ext_set(uint32_t i, uint32_t v) {
    cs_ready();
    if (i < 8u) cs.qs[i] = (uint16_t)v;
}

#define QS_EXT_THUNK(i)     static APPLET_TEXT uint32_t qs_ext_g##i(void) { return qs_ext_get(i##u); }     static APPLET_TEXT void qs_ext_s##i(uint32_t v) { qs_ext_set(i##u, v); }
QS_EXT_THUNK(0) QS_EXT_THUNK(1) QS_EXT_THUNK(2) QS_EXT_THUNK(3)
QS_EXT_THUNK(4) QS_EXT_THUNK(5) QS_EXT_THUNK(6) QS_EXT_THUNK(7)

uint32_t (*const qs_ext_get_fn[8])(void) __attribute__((section(".qsmenu.gs"))) = {
    qs_ext_g0, qs_ext_g1, qs_ext_g2, qs_ext_g3, qs_ext_g4, qs_ext_g5, qs_ext_g6, qs_ext_g7,
};
void (*const qs_ext_set_fn[8])(uint32_t) __attribute__((section(".qsmenu.gs"))) = {
    qs_ext_s0, qs_ext_s1, qs_ext_s2, qs_ext_s3, qs_ext_s4, qs_ext_s5, qs_ext_s6, qs_ext_s7,
};

// pack/apply the 5 custom Focusing settings (8 bits: NV_PEAKCOL[5:2] in lo, NV_PEAKSENS[5:2] in hi) without touching global overlays/setup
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
    for (uint32_t i = 0; i < FX_RAW_N; i++) dst[i] = REG8(NV_COLOR_PAPER + fx_off[i]);
    dst[FX_FOCUS_IDX] = focus_pack_cur();
}

static void fx_apply(const uint8_t *src) {
    for (uint32_t i = 0; i < FX_RAW_N; i++) REG8(NV_COLOR_PAPER + fx_off[i]) = src[i];
    focus_apply_byte(src[FX_FOCUS_IDX]);
    df_nr_sync();
}

static uint32_t fx_same(const uint8_t *src) {
    for (uint32_t i = 0; i < FX_RAW_N; i++)
        if (REG8(NV_COLOR_PAPER + fx_off[i]) != src[i]) return 0;
    return focus_pack_cur() == src[FX_FOCUS_IDX];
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
HOOK_CALL(M_SLOT_SAVE_SITE, slot_save, M_SLOT_SAVE_OLD); // custom mode setting "Yes"

// slot compare reads slot relative to NVRAM + 0x194: cmp r0,#3; bhs -> bl slot_ptr; r0 -= 0x194
HOOK_BL(M_SLOT_PTR_SITE, slot_ptr, M_SLOT_PTR_EXPECT);
HOOK_HALF(M_SLOT_PTR_H1, 0x38FF, 0x4350);
HOOK_HALF(M_SLOT_PTR_H2, 0x3895, 0x1880);

// backup on entering the custom range from 0..4, restore on leaving it for 0..4; returning from playback (8) only re-applies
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

// stock "is custom" checks only know 5..7
uint32_t expo_mode_c1(void) {
    uint32_t m = stock_get_expo_mode();
    return cslot(m) != NO_SLOT ? EXPO_C1 : m;
}
HOOK_CALL(M_EXPO_C1_S1, expo_mode_c1, M_GET_EXPO_OLD); // LV widget 0x2E visibility
HOOK_CALL(M_EXPO_C1_S2, expo_mode_c1, M_GET_EXPO_OLD); // still-mode apply switch
HOOK_CALL(M_EXPO_C1_S3, expo_mode_c1, M_GET_EXPO_OLD); // widget 0x2E draw: every custom mode takes the C1 path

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
    if (s >= 5u) return 0;
    cs_ready();
    return stock_slot_same(s) && fx_same(cs.fx[s]);
}
HOOK_CALL(M_WIDGET_SAME_SITE, widget_slot_same, M_SLOT_SAME_OLD);

// MODE screen (23): ring Movie, M, S, A, P, C1..C3, F1, F2; the screen keeps its u16 cursor in the word before the cells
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
HOOK_HALF(M_MODE_SCR_BASE + 0x094u, 0x2C0A, 0x2C08); // draw loop
HOOK_HALF(M_MODE_SCR_BASE + 0x0DEu, 0x2109, 0x2107); // cursor max, both directions
HOOK_HALF(M_MODE_SCR_BASE + 0x134u, 0x2109, 0x2107);
HOOK_HALF(M_MODE_SCR_BASE + 0x19Eu, 0x280A, 0x2808); // cursor search on open
// x0 = (X - 8w) / 2 with cell w = 60: X = 640 -> 520 centers 10 cells at 20..620
HOOK_HALF(M_MODE_SCR_BASE + 0x000u, 0x2082, 0x2005);
HOOK_HALF(M_MODE_SCR_BASE + 0x002u, 0x0080, 0x01C0);

// custom mode setting screen (31): 5 slots in 120 px cells from x = 20 (stock 3 x 188 px from 36)
static const uint16_t custom_icons[5] __attribute__((aligned(4))) = {
    0xB4, 0xB5, 0xB6, LABEL(ICON_LABEL_MODE, SID_F1), LABEL(ICON_LABEL_MODE, SID_F2),
};
HOOK_WORD(M_CUST_SCR_BASE + 0x30Au, custom_icons, M_CUST_ICONS_OLD);
HOOK_HALF(M_CUST_SCR_BASE + 0x0C2u, 0x4991, 0xA909); // icons[i] through the pool word, not the 4-entry stack copy
HOOK_HALF(M_CUST_SCR_BASE + 0x13Eu, 0x4872, 0xA809);
HOOK_HALF(M_CUST_SCR_BASE + 0x11Eu, 0x2C05, 0x2C03); // draw loop
HOOK_HALF(M_CUST_SCR_BASE + 0x20Eu, 0x2104, 0x2102); // cursor max, both directions
HOOK_HALF(M_CUST_SCR_BASE + 0x22Cu, 0x2104, 0x2102);
HOOK_HALF(M_CUST_SCR_BASE + 0x000u, 0x2178, 0x21BC); // cursor box
HOOK_HALF(M_CUST_SCR_BASE + 0x006u, 0x3014, 0x3024);
HOOK_HALF(M_CUST_SCR_BASE + 0x01Au, 0x2178, 0x21BC); // left arrow, 6 px outside the box
HOOK_HALF(M_CUST_SCR_BASE + 0x020u, 0x3001, 0x3011);
HOOK_HALF(M_CUST_SCR_BASE + 0x062u, 0x2178, 0x21BC); // right arrow
HOOK_HALF(M_CUST_SCR_BASE + 0x068u, 0x3092, 0x30E6);
HOOK_HALF(M_CUST_SCR_BASE + 0x0AAu, 0x2178, 0x21BC); // icon rect, 58 px centered in the cell
HOOK_HALF(M_CUST_SCR_BASE + 0x0B0u, 0x3033, 0x3065);

// boot load reads the whole 2 KB bank into buf and copies buf + 0x20 into NVRAM
void nv_load_copy(void *dst, const uint8_t *src, uint32_t n) {
    boot_mark(0u);
    memcpy(dst, src, n);
    if (n >= NV_QS_SLOTS_OFF + 32u) qs_sanitize_nv((uint8_t *)dst);
    const uint8_t *raw = src - 0x20 + NOR_REC;
    memcpy(&cs, raw, sizeof cs);
    if (cs.magic == CS_MAGIC && (cs.fx_magic == FX04_MAGIC || cs.fx_magic == FX05_MAGIC)) {
        /* migrate FX04 (12 B, qs@0x168) or FX05 (13 B, qs@0x170) -> FX06 (14 B, qs@0x174) */
        uint32_t old_n = cs.fx_magic == FX04_MAGIC ? 12u : 13u;
        uint32_t old_qoff = cs.fx_magic == FX04_MAGIC ? 0x168u : 0x170u;
        uint32_t old_qsm;
        uint16_t old_qs[8];
        memcpy(&old_qsm, raw + old_qoff, 4u);
        memcpy(old_qs, raw + old_qoff + 4u, sizeof old_qs);
        fx_reset();
        for (uint32_t i = 0; i < 6u; i++)
            memcpy(i < 5u ? cs.fx[i] : cs.fx_bak, raw + 0x120u + i * old_n, old_n);
        cs.qs_magic = old_qsm;
        memcpy(cs.qs, old_qs, sizeof cs.qs);
    }
    cs_ready();
    fx_sanitize();
    qs_ext_sanitize();
    iq_sanitize();
    ael_sanitize();
    cm_sanitize();
    df_nr_sync();
}
HOOK_CALL(M_NV_LOAD_SITE, nv_load_copy, M_MEMCPY_OLD);

// flush writes buf to bank 0 from off = 8: extend over a zeroed gap & the F1/F2 record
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

// camera reset restores the persisted block (incl. C1..C3) from ROM
void nv_reset_copy(void *dst, const void *src, uint32_t n) {
    memcpy(dst, src, n);
    cs_reset();
    df_nr_sync();
}
HOOK_CALL(M_NV_RESET_SITE, nv_reset_copy, M_MEMCPY_OLD);
