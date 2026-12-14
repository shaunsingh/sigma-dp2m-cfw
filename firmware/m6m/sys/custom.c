// F1/F2 custom modes, CRC-32 NOR extension record, & pocket lock
#include "dp2m.h"
#include "catalog.h"

#define EXPO_MOVIE    4u
#define EXPO_C1       5u
#define EXPO_PLAYBACK 8u
#define EXPO_F1       9u
#define NO_SLOT       0xFFu

#define NV_CUR        (M_NV_BLOCK + 0x3Cu)
#define NV_SLOTS      (M_NV_BLOCK + 0x194u)
#define ROM_CUR       (M_NV_DEFAULTS + 0x3Cu)
#define SLOT_SZ       0x8Cu
#define NOR_REC       0x400u /* bank 0 offset; stock record ends at 0x3E4 */
#define CS_MAGIC      0x44324D32u /* "D2M2" */
#define CS_PREFS_DEF  (1u << 10)
#define AEL_TAP_DEF   MENU_SHUTTER_TYPE
#define AEL_HOLD_DEF  0x0001u
#define FX_RAW_N      13u
#define FX_FOCUS_IDX  13u
#define FX_IQ0_IDX    14u /* [1:0]=chroma_nr, [3:2]=luma_nr, [5:4]=sharp, [7:6]=dr (0 Off, 1 DR200, 2 DR400, 3 DR100+) */
#define FX_IQ1_IDX    15u /* [0]=auto_horizon, [1]=hl_protect, [5:2]=long_exp(0..9), [6]=DR+ fit (DR200+/DR400+), [7]=mf_dof off */
#define FX_N          16u
#define FOCUS_MASK    0x3Cu
#define LABEL(cls, sid) ((cls) + (sid) - DP2M_SID0)

static const uint8_t fx_off[FX_RAW_N] = {
    NV_COLOR_PAPER - NV_COLOR_PAPER, NV_ENGINE - NV_COLOR_PAPER,   NV_FILL - NV_COLOR_PAPER,
    NV_MINSHUTTER - NV_COLOR_PAPER,  NV_GRAIN - NV_COLOR_PAPER,    NV_HALATION - NV_COLOR_PAPER,
    NV_BW_PAPER - NV_COLOR_PAPER,    NV_LUT_SLOT - NV_COLOR_PAPER, NV_SAVED_CROP - NV_COLOR_PAPER,
    NV_CM_EFFECT - NV_COLOR_PAPER,   NV_DUOTONE_PAL - NV_COLOR_PAPER,
    NV_EXIF_META - NV_COLOR_PAPER,   NV_EXTRA_FX - NV_COLOR_PAPER,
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

// NOR bank 0 extension record guarded by head magic & IEEE CRC-32
static struct {
    uint32_t magic;
    uint8_t  slot[2][SLOT_SZ];
    uint8_t  fx[5][FX_N];
    uint8_t  fx_bak[FX_N];
    uint16_t qs[8];
    uint8_t  iq_cur[2];
    uint16_t prefs;
    uint16_t ael_tap;
    uint16_t ael_hold;
    uint32_t cm_mask_lo;
    uint32_t cm_mask_hi;
    uint8_t  fav[CM_FAV_MAX];
    uint16_t ov;
    uint8_t  drp;      /* DR+ shoulder: [2:0] knee, [4:3] shape, [6:5] highlight limit */
    uint8_t  drp_pad;
    int8_t   wb[4];    /* custom WB: Kelvin step, G/M, A/B, source (see wb.c) */
    uint32_t crc32;
} cs;
_Static_assert(sizeof cs == 0x1C8u, "cs layout size mismatch");
_Static_assert(NOR_REC + sizeof cs <= 0x800u, "cs record exceeds NOR bank 0");

static uint32_t cs_crc(uint32_t n) {
    return crc32_update(0xFFFFFFFFu, (const uint8_t *)&cs, n) ^ 0xFFFFFFFFu;
}
#define CS_CRC_LEN (sizeof cs - sizeof cs.crc32)

static __attribute__((noinline)) uint32_t cslot(uint32_t mode) {
    return mode - EXPO_C1 < 3u ? mode - EXPO_C1 : mode - EXPO_F1 < 2u ? mode - EXPO_F1 + 3u : NO_SLOT;
}

static void cs_reset(void) {
    memset(&cs, 0, sizeof cs);
    cs.magic = CS_MAGIC;
    memcpy(cs.slot[0], (const void *)ROM_CUR, SLOT_SZ);
    memcpy(cs.slot[1], (const void *)ROM_CUR, SLOT_SZ);
    memcpy(cs.qs, qs_ext_def, sizeof cs.qs);
    cs.prefs = CS_PREFS_DEF;
    cs.ael_tap = (uint16_t)AEL_TAP_DEF;
    cs.ael_hold = (uint16_t)AEL_HOLD_DEF;
    cs.cm_mask_lo = 0xFFFFFFFFu;
    cs.cm_mask_hi = 0xFFFFFFFFu;
    cs.crc32 = cs_crc(CS_CRC_LEN);
}

// per-slot shooting IQ bits: chroma_nr | luma_nr | sharp
uint32_t iq_pipe_word(void) {
    return (uint32_t)(cs.iq_cur[0] & 0x3Fu);
}

#define CS_BITS(get_fn, set_fn, field, ty, sh, mask, after) \
    uint32_t get_fn(void) { return ((uint32_t)cs.field >> (sh)) & (mask); } \
    void set_fn(uint32_t v) { \
        cs.field = (ty)((cs.field & ~((mask) << (sh))) | ((v & (mask)) << (sh))); \
        after; \
    }

#define CS_BOOL(get_fn, set_fn, field, ty, sh, after) \
    uint32_t get_fn(void) { return ((uint32_t)cs.field >> (sh)) & 1u; } \
    void set_fn(uint32_t v) { \
        cs.field = (ty)((cs.field & ~(1u << (sh))) | ((v ? 1u : 0u) << (sh))); \
        after; \
    }

#define CS_BITS_CLAMP(get_fn, set_fn, field, ty, sh, mask, max) \
    uint32_t get_fn(void) { return ((uint32_t)cs.field >> (sh)) & (mask); } \
    void set_fn(uint32_t v) { \
        if (v > (max)) v = 0u; \
        cs.field = (ty)((cs.field & ~((mask) << (sh))) | (v << (sh))); \
    }

CS_BITS(iq_get_chroma_nr, iq_set_chroma_nr, iq_cur[0], uint8_t, 0u, 3u, (void)0)
CS_BITS(iq_get_luma_nr, iq_set_luma_nr, iq_cur[0], uint8_t, 2u, 3u, (void)0)
CS_BITS(iq_get_sharp_mode, iq_set_sharp_mode, iq_cur[0], uint8_t, 4u, 3u, (void)0)
CS_BOOL(iq_get_auto_horizon, iq_set_auto_horizon, iq_cur[1], uint8_t, 0u, (void)0)
CS_BOOL(iq_get_hl_protect, iq_set_hl_protect, iq_cur[1], uint8_t, 1u, ettr_reset())
CS_BITS_CLAMP(iq_get_long_exp, iq_set_long_exp, iq_cur[1], uint8_t, 2u, 0xFu, 9u)
CS_BOOL(iq_get_mf_dof, iq_set_mf_dof, iq_cur[1], uint8_t, 7u, (void)0)

// DR menu value: 0 Off, 1 DR200, 2 DR400, 3 DR100+, 4 DR200+, 5 DR400+
uint32_t iq_get_dr_level(void) { uint32_t v = (uint32_t)cs.iq_cur[0] >> 6; return v <= 2u ? v : 0u; }
uint32_t iq_get_dr_mode(void) {
    uint32_t v = (uint32_t)cs.iq_cur[0] >> 6;
    return v - 1u < 2u && ((cs.iq_cur[1] >> 6) & 1u) ? v + 3u : v;
}
uint32_t iq_get_dr_fit(void) { return iq_get_dr_mode() >= 3u; }
void iq_set_dr_mode(uint32_t v) {
    if (v > 5u) v = 0u;
    uint32_t lo = v > 3u ? v - 3u : v;
    cs.iq_cur[0] = (uint8_t)((cs.iq_cur[0] & 0x3Fu) | (lo << 6));
    cs.iq_cur[1] = (uint8_t)((cs.iq_cur[1] & ~0x40u) | (v > 3u ? 0x40u : 0u));
}

uint32_t iq_dr_params(void) { return cs.drp & 0x7Fu; }
CS_BITS(iq_get_dr_knee, iq_set_dr_knee, drp, uint8_t, 0u, 7u, (void)0)
CS_BITS(iq_get_dr_shape, iq_set_dr_shape, drp, uint8_t, 3u, 3u, (void)0)
CS_BITS(iq_get_dr_limit, iq_set_dr_limit, drp, uint8_t, 5u, 3u, (void)0)

CS_BITS(iq_get_night_lv, iq_set_night_lv, prefs, uint16_t, 0u, 3u, (void)0)
CS_BITS(iq_get_fbrk_step, iq_set_fbrk_step, prefs, uint16_t, 2u, 3u, (void)0)
CS_BITS_CLAMP(iq_get_fbrk_count, iq_set_fbrk_count, prefs, uint16_t, 4u, 7u, 4u)
CS_BITS_CLAMP(iq_get_fbrk_dir, iq_set_fbrk_dir, prefs, uint16_t, 7u, 3u, 2u)
CS_BOOL(iq_get_pocket_lock, iq_set_pocket_lock, prefs, uint16_t, 9u, (void)0)
CS_BOOL(iq_get_x3f_compat, iq_set_x3f_compat, prefs, uint16_t, 10u, (void)0)
CS_BITS(iq_get_qs_cap_pos, iq_set_qs_cap_pos, prefs, uint16_t, 11u, 3u, (void)0)
CS_BOOL(iq_get_mute_dial, iq_set_mute_dial, prefs, uint16_t, 13u, (void)0)

CS_BITS_CLAMP(iq_get_aspect, iq_set_aspect, ov, uint16_t, 0u, 7u, 6u)
CS_BOOL(iq_get_level, iq_set_level, ov, uint16_t, 3u, (void)0)
CS_BOOL(iq_peaking_on, iq_set_peaking_on, ov, uint16_t, 4u, (void)0)
CS_BITS_CLAMP(iq_get_meter, iq_set_meter, ov, uint16_t, 5u, 7u, 4u)

uint32_t iq_get_peak_level(void) {
    uint32_t s = nv_get_peaksens();
    return s == 2u ? 0u : s == 0u ? 1u : s == 1u ? 2u : 3u;
}
void iq_set_peak_level(uint32_t v) {
    if (v > 3u) v = 1u;
    nv_set_peaksens(v == 0u ? 2u : v == 1u ? 0u : v == 2u ? 1u : 3u);
}
uint32_t iq_get_peaking(void) {
    return iq_peaking_on() ? iq_get_peak_level() + 1u : 0u;
}
void iq_set_peaking(uint32_t v) {
    if (!v || v > 4u) {
        iq_set_peaking_on(0u);
        return;
    }
    iq_set_peaking_on(1u);
    iq_set_peak_level(v - 1u);
}

void cm_mask_get(uint32_t *lo, uint32_t *hi) {
    *lo = cs.cm_mask_lo;
    *hi = cs.cm_mask_hi;
}

uint32_t cm_row_enabled(uint32_t idx) {
    if (idx >= 63u) return 0u;
    if (m_9[idx].value == 3u) return 1u;
    return (idx < 32u ? cs.cm_mask_lo >> idx : cs.cm_mask_hi >> (idx - 32u)) & 1u;
}

void cm_row_toggle(uint32_t idx) {
    if (idx >= 63u || m_9[idx].value == 3u) return;
    if (idx < 32u) cs.cm_mask_lo ^= 1u << idx;
    else cs.cm_mask_hi ^= 1u << (idx - 32u);
}

const uint8_t *cm_fav_list(void) { return cs.fav; }
uint8_t *cm_fav_buf(void) { return cs.fav; }

int8_t *wb_cfg(void) { return cs.wb; }

#define BOOT_KEY_AEL    (1u << 28)
#define BOOT_KEY_QS     (1u << 27)
#define BOOT_KEY_MODE   (1u << 19)
#define BOOT_KEY_RIGHT  (1u << 23)
#define BOOT_KEY_MENU   (1u << 26)
#define BOOT_KEY_DISP   (1u << 31)
#define BOOT_SAFE_MASK  (BOOT_KEY_MENU | BOOT_KEY_DISP)
#define BOOT_USB_MASK   (BOOT_KEY_MENU | BOOT_KEY_RIGHT)
#define BOOT_EMERG_MASK (BOOT_KEY_QS | BOOT_KEY_MODE)

// nv_init_load overwrites boot_mode w/ 0 before M_BOOT_POCKET_SITE; snapshot PLAY-wake in nv_load_copy
static uint8_t boot_play_wake;

static void boot_blink_led(uint32_t count, uint32_t ms) {
    for (uint32_t i = 0u; i < count; i++) {
        REG32(GPIO_LED_REG) |= 0x10u;
        stock_dly_tsk(ms);
        REG32(GPIO_LED_REG) &= ~0x10u;
        stock_dly_tsk(ms);
    }
}

static uint32_t pocket_unlock_keys(uint32_t keys) {
    return (keys & BOOT_KEY_AEL) != 0u
        || (keys & BOOT_EMERG_MASK) == BOOT_EMERG_MASK
        || (keys & BOOT_SAFE_MASK) == BOOT_SAFE_MASK
        || (keys & BOOT_USB_MASK) == BOOT_USB_MASK;
}

// pocket lock runs in BootMain after nv_load_copy & before LCD/lens/FPGA bringup;
// AEL, PLAY boot, Safe Mode, & stock QS+MODE emergency flasher always pass through
uint32_t boot_pocket_lock_hook(void) {
    if (iq_get_pocket_lock() != 0u && boot_play_wake == 0u && stock_boot_mode_get() == 0u) {
        uint32_t keys = 0u;
        stock_read_boot_keys(&keys);
        if (!pocket_unlock_keys(keys)) {
            stock_dly_tsk(20u);
            stock_read_boot_keys(&keys);
            if (!pocket_unlock_keys(keys)) {
                boot_blink_led(2u, 70u);
                stock_pmic_power_off();
                for (;;) stock_dly_tsk(100u);
            }
        }
    }
    return stock_boot_early_init();
}
HOOK_CALL(M_BOOT_POCKET_SITE, boot_pocket_lock_hook, M_BOOT_POCKET_OLD);

uint32_t ael_get_tap(void) { return cs.ael_tap; }
void ael_set_tap(uint32_t v) { cs.ael_tap = (uint16_t)v; }
uint32_t ael_get_hold(void) { return cs.ael_hold; }
void ael_set_hold(uint32_t v) { cs.ael_hold = (uint16_t)v; }

uint32_t qs_ext_get(uint32_t i) { return cs.qs[i]; }
static void qs_ext_set(uint32_t i, uint32_t v) { cs.qs[i] = (uint16_t)v; }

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
    return (uint8_t)(((REG8(NV_PEAKCOL) >> 2) & 0x0Fu) | (((REG8(NV_PEAKSENS) >> 2) & 0x0Fu) << 4));
}

static void focus_apply_byte(uint8_t f) {
    REG8(NV_PEAKCOL)  = (uint8_t)((REG8(NV_PEAKCOL)  & ~FOCUS_MASK) | (((uint32_t)f & 0x0Fu) << 2));
    REG8(NV_PEAKSENS) = (uint8_t)((REG8(NV_PEAKSENS) & ~FOCUS_MASK) | ((((uint32_t)f >> 4) & 0x0Fu) << 2));
}

static void fx_capture(uint8_t *dst) {
    for (uint32_t i = 0u; i < FX_RAW_N; i++) dst[i] = REG8(NV_COLOR_PAPER + fx_off[i]);
    dst[FX_FOCUS_IDX] = focus_pack_cur();
    dst[FX_IQ0_IDX] = cs.iq_cur[0];
    dst[FX_IQ1_IDX] = cs.iq_cur[1];
}

static void fx_apply(const uint8_t *src) {
    cached_dfs_invalidate();
    for (uint32_t i = 0u; i < FX_RAW_N; i++) REG8(NV_COLOR_PAPER + fx_off[i]) = src[i];
    focus_apply_byte(src[FX_FOCUS_IDX]);
    cs.iq_cur[0] = src[FX_IQ0_IDX];
    cs.iq_cur[1] = src[FX_IQ1_IDX];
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
    return cs.slot[i == 4u ? 1u : 0u];
}

static void slot_load(uint32_t i) {
    memcpy((void *)NV_CUR, slot_ptr(i), SLOT_SZ);
    if (i < 5u) fx_apply(cs.fx[i]);
}

void slot_save(uint32_t i) {
    if (i < 5u) {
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
        stock_cur_restore();
        fx_apply(cs.fx_bak);
        stock_cur_apply();
        if (mode != EXPO_MOVIE) stock_lv_refresh();
    }
    if (mode != EXPO_MOVIE) stock_still_apply();
}

void expo_boot_reload(void) {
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

// wait for first ADC scan before reading boot keys (all-0 cache decodes as held keys on DP1M)
__attribute__((section(".data_text.boot_keys"))) static void boot_adc_wait(void) {
    for (uint32_t i = 0u; i < 25u; i++) {
        uint32_t a = 0u, b = 0u, c = 0u;
        stock_adc_read(0u, &a);
        stock_adc_read(2u, &b);
        stock_adc_read(4u, &c);
        if ((a | b | c) != 0u) {
            stock_dly_tsk(20u);
            return;
        }
        stock_dly_tsk(4u);
    }
}

// 0=normal, 1=Safe Mode (MENU+DISP debounced), 2=emergency flasher (QS+MODE)
__attribute__((section(".data_text.boot_keys"))) static uint32_t boot_recovery_mode(void) {
    uint32_t keys = 0u;
    stock_read_boot_keys(&keys);
    if ((keys & BOOT_EMERG_MASK) == BOOT_EMERG_MASK) return 2u;
    if ((keys & BOOT_SAFE_MASK) != BOOT_SAFE_MASK) return 0u;
    stock_dly_tsk(20u);
    keys = 0u;
    stock_read_boot_keys(&keys);
    return (keys & BOOT_SAFE_MASK) == BOOT_SAFE_MASK ? 1u : 0u;
}

// boot-only -> DATA (.data_text) to keep CODE free
__attribute__((section(".data_text.nv_load"))) void nv_load_copy(void *dst, const uint8_t *src, uint32_t n) {
    menus_unpack();
    // skip redundant store on power-wake so nv_load_copy stays write-silent outside NVRAM/cs
    uint8_t pw = stock_boot_mode_get() != 0u;
    if (boot_play_wake != pw) boot_play_wake = pw;
    memcpy(dst, src, n);
    uint8_t *nv = (uint8_t *)dst;
    boot_adc_wait();
    uint32_t rec = boot_recovery_mode();
    if (rec != 0u) {
        if (rec == 1u) {
            memset(nv + 0x04u, 0, 16u);
            nv[0x28u] = 3u;
            nv[0x3Fu] = 3u;
            nv[0x5Bu] = 0u;
            nv[0x64u] = 9u;
            nv[0x77u] = 0u;
            nv[0xF4u] = 5u;
            memcpy(nv + NV_QS_SLOTS_OFF, (const void *)ROM_QS_SLOTS, 32u);
        }
        cs_reset();
        df_nr_sync();
        if (rec == 1u) boot_blink_led(3u, 50u);
        return;
    }
    qs_sanitize_nv(nv);
    if (n > 0x77u && nv[0x77u] >= 8u) nv[0x77u] = 0u;
    for (uint32_t i = 0u; i < 3u; i++) {
        uint32_t off = 0x194u + i * SLOT_SZ + 0x3Bu;
        if (n > off && nv[off] >= 8u) nv[off] = 0u;
    }
    if (n > 0xF4u && nv[0xF4u] > 10u) nv[0xF4u] = 5u;
    memcpy(&cs, src - 0x20 + NOR_REC, sizeof cs);
    if (cs.magic != CS_MAGIC || cs.crc32 != cs_crc(CS_CRC_LEN)) {
        // older records end their CRC where wb[] starts
        uint32_t old;
        memcpy(&old, cs.wb, 4u);
        if (cs.magic == CS_MAGIC && old == cs_crc(offsetof(__typeof__(cs), wb))) memset(cs.wb, 0, sizeof cs.wb);
        else cs_reset();
    }
    df_nr_sync();
}
HOOK_CALL(M_NV_LOAD_SITE, nv_load_copy, M_MEMCPY_OLD);

void nv_flush_write(uint32_t off, uint32_t n, uint8_t *buf) {
    cs.crc32 = cs_crc(CS_CRC_LEN);
    memset(buf + n, 0, NOR_REC - off - n);
    memcpy(buf + NOR_REC - off, &cs, sizeof cs);
    stock_nor_write(off, NOR_REC - off + sizeof cs, buf);
}
HOOK_CALL(M_NV_FLUSH_SITE, nv_flush_write, M_NOR_WRITE_OLD);

void nv_reset_copy(void *dst, const void *src, uint32_t n) {
    memcpy(dst, src, n);
    cs_reset();
    df_nr_sync();
    wb_sync();
    wb_push();
}
HOOK_CALL(M_NV_RESET_SITE, nv_reset_copy, M_MEMCPY_OLD);

__attribute__((section(".applet.text"), minsize, noinline)) static uint32_t fw_eq(const uint8_t *a, const char *b, uint32_t n) {
    for (uint32_t i = 0u; i < n; i++)
        if (a[i] != (uint8_t)b[i]) return 0u;
    return 1u;
}

static uint32_t fw_le32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

static uint32_t fw_be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | (uint32_t)p[3];
}

__attribute__((section(".applet.text"), minsize, noinline)) static uint32_t fw_file_size(int32_t fd) {
    uint32_t sz = 0u;
    return stock_mdf_lseek(fd, 0, 2u, &sz) == 0 ? sz : 0u;
}

__attribute__((section(".applet.text"), minsize, noinline)) static uint32_t fw_read_exact(int32_t fd, uint8_t *buf, uint32_t len) {
    uint32_t got = 0u;
    hw_dcache_sync();
    int32_t rc = stock_mdf_read(fd, buf, len, &got);
    hw_dcache_sync();
    return (rc == 0 || rc == -501) && got == len;
}

// guard QS+MODE early-boot flasher: reject SIGMA.CO renames & truncated C7xFRM.bin before NAND erase
__attribute__((section(".applet.text"), minsize)) uint32_t qs_mode_validate_hook(const char *path) {
    uint32_t ret = stock_fw_validate(path);
    if (!ret) return 0u;
    const uint8_t *buf = (const uint8_t *)M_FW_VALIDATE_BUF;
    uint32_t ok = fw_eq(buf, "FUJITSU!", 8u);
    if (ok) {
        int32_t fd = stock_mdf_open(path, 0u, 0u);
        if (fd < 0) {
            ok = 0u;
        } else {
            ok = fw_file_size(fd) >= 0x20000u + ret;
            stock_mdf_close(fd);
        }
    }
    if (!ok) {
        boot_blink_led(5u, 50u);
        return 0u;
    }
    return ret;
}
HOOK_CALL(M_QS_VALIDATE_SITE, qs_mode_validate_hook, M_FW_VALIDATE_OLD);

// guard Setup > Firmware Update stage-1: verify model, full size, final M6M magic, & M5 checksum before NAND erase
__attribute__((minsize)) uint32_t fw_upd_validate_hook(const char *path) {
    uint32_t ret = stock_fw_validate(path);
    if (!ret) return 0u;
    uint8_t *buf = (uint8_t *)M_FW_VALIDATE_BUF;
    if (!fw_eq(buf, "SIGMA.CO", 8u) || !fw_eq(buf + 0x80u, "FUJITSU!", 8u)) return 0u;
    if (buf[8] != 'D' || buf[9] != 'P' || buf[10] != (uint8_t)M_USB_MODEL_DIGIT || buf[11] != 'M') return 0u;
    if ((buf[0x70u] & 0x31u) != 0x31u) return 0u;

    uint32_t s2_off = 0x20080u + ret;
    uint32_t s3_off = fw_le32(buf + 0x64u);
    if (s3_off <= s2_off + 0x80u || s3_off - s2_off > 0x01000000u) return 0u;

    int32_t fd = stock_mdf_open(path, 0u, 0u);
    if (fd < 0) return 0u;

    uint32_t ok = 0u, pos = 0u;
    if (fw_file_size(fd) >= s3_off + 0x820000u
        && stock_mdf_lseek(fd, (int32_t)s3_off, 0u, &pos) == 0 && pos == s3_off
        && fw_read_exact(fd, buf, 16u) && fw_eq(buf, "FUJITSU!", 8u)
        && stock_mdf_lseek(fd, (int32_t)s2_off, 0u, &pos) == 0 && pos == s2_off
        && fw_read_exact(fd, buf, 0x80u) && fw_eq(buf, "SIGMA.CODSLRSD15", 16u)) {
        uint32_t stored = fw_be32(buf + 0x4Cu);
        uint32_t rem = (s3_off - s2_off) - 0x80u;
        uint32_t sum = 0u;
        ok = 1u;
        while (rem > 0u) {
            uint32_t want = rem > 0x10000u ? 0x10000u : rem;
            if (!fw_read_exact(fd, buf, want)) { ok = 0u; break; }
            const uint32_t *wp = (const uint32_t *)(const void *)buf;
            uint32_t nw = want >> 2;
            for (uint32_t i = 0u; i < nw; i++) {
                uint32_t w = wp[i];
                uint32_t p = (w & 0x00FF00FFu) + ((w >> 8) & 0x00FF00FFu);
                sum += (p & 0xFFFFu) + (p >> 16);
            }
            for (uint32_t i = nw << 2; i < want; i++) sum += buf[i];
            rem -= want;
        }
        if (sum != stored) ok = 0u;
    }
    stock_mdf_close(fd);
    return ok ? ret : 0u;
}
HOOK_CALL(M_UPD_VALIDATE_SITE, fw_upd_validate_hook, M_FW_VALIDATE_OLD);
