// NVRAM accessors, bitfield helpers, & boot-time sanitization
#include "dp2m.h"
#include "catalog.h"

#define NV_SETTING(name, addr, after) \
    uint32_t nv_get_##name(void) { return REG8(addr); } \
    void nv_set_##name(uint32_t v) { REG8(addr) = (uint8_t)v; after; }

#define NV_BITS(name, addr, sh, mask) \
    uint32_t nv_get_##name(void) { return ((uint32_t)REG8(addr) >> (sh)) & (mask); } \
    void nv_set_##name(uint32_t v) { \
        REG8(addr) = (uint8_t)((REG8(addr) & ~((mask) << (sh))) | ((v & (mask)) << (sh))); \
    }

#define NV_BITS_CLAMP(name, addr, sh, mask, max) \
    uint32_t nv_get_##name(void) { return ((uint32_t)REG8(addr) >> (sh)) & (mask); } \
    void nv_set_##name(uint32_t v) { \
        if (v > (max)) v = 0u; \
        REG8(addr) = (uint8_t)((REG8(addr) & ~((mask) << (sh))) | (v << (sh))); \
    }

NV_SETTING(color_paper, NV_COLOR_PAPER, stock_lv_refresh())
NV_SETTING(bw_paper, NV_BW_PAPER, stock_lv_refresh())
NV_SETTING(lut_slot, NV_LUT_SLOT, (void)0)
NV_SETTING(duotone_pal, NV_DUOTONE_PAL, stock_lv_refresh())
NV_SETTING(engine, NV_ENGINE, (void)0)
NV_SETTING(grain, NV_GRAIN, (void)0)
NV_SETTING(halation, NV_HALATION, (void)0)
NV_SETTING(fill, NV_FILL, (void)0)
NV_SETTING(minshutter, NV_MINSHUTTER, (void)0)
NV_SETTING(saved_crop, NV_SAVED_CROP, (void)0)
NV_SETTING(cm_effect, NV_CM_EFFECT, stock_lv_refresh())

uint32_t nv_get_none(void) { return 0u; }
void nv_set_none(uint32_t v) { (void)v; }

NV_BITS(peakcol, NV_PEAKCOL, 0u, 3u)
NV_BITS(focus_ring, NV_PEAKCOL, 2u, 3u)
NV_BITS_CLAMP(peak_mode, NV_PEAKCOL, 4u, 3u, 2u)
NV_BITS_CLAMP(center_mark, NV_PEAKCOL, 6u, 3u, 2u)

NV_BITS(peaksens, NV_PEAKSENS, 0u, 3u)
NV_BITS_CLAMP(mf_enlarge, NV_PEAKSENS, 2u, 7u, 4u)
NV_BITS(af_priority, NV_PEAKSENS, 5u, 1u)
NV_BITS(lcd_wake, NV_PEAKSENS, 6u, 1u)

NV_BITS_CLAMP(zebralvl, NV_ZEBRALVL, 0u, 7u, 4u)
NV_BITS(zebra_col, NV_ZEBRALVL, 3u, 3u)
NV_BITS(outer_frame, NV_ZEBRALVL, 5u, 1u)

// map raw 0..2 <-> logical 2..0 so fresh zero NVRAM defaults to EOS
uint32_t nv_get_usb_mode(void) {
    return 2u - ((uint32_t)REG8(NV_ZEBRALVL) >> 6);
}
void nv_set_usb_mode(uint32_t v) {
    uint32_t raw = v <= 2u ? 2u - v : 0u;
    REG8(NV_ZEBRALVL) = (uint8_t)((REG8(NV_ZEBRALVL) & 0x3Fu) | (raw << 6));
}

NV_BITS(exif_meta, NV_EXIF_META, 0u, 1u)
NV_BITS(lens_dist, NV_EXIF_META, 2u, 1u)
NV_BITS_CLAMP(snap_focus, NV_EXIF_META, 4u, 0xFu, 8u)

uint32_t nv_get_long_exp_nr(void) {
    if (REG8(NV_EXIF_META) & 2u) return 1u;
    return (REG8(NV_EXTRA_FX) & 0x80u) ? 2u : 0u;
}
void df_nr_sync(void) { REG8(NV_DF_NR_STOCK) = nv_get_long_exp_nr() == 1u ? 3u : 0u; }
void nv_set_long_exp_nr(uint32_t v) {
    if (v != nv_get_long_exp_nr()) cached_dfs_invalidate();
    REG8(NV_EXIF_META) = (uint8_t)((REG8(NV_EXIF_META) & ~2u) | (v == 1u ? 2u : 0u));
    REG8(NV_EXTRA_FX)  = (uint8_t)((REG8(NV_EXTRA_FX)  & 0x7Fu) | (v == 2u ? 0x80u : 0u));
    df_nr_sync();
}

uint32_t nv_get_shutter_type(void) { return ((uint32_t)REG8(NV_EXIF_META) >> 3) & 1u; }
void nv_set_shutter_type(uint32_t v) {
    REG8(NV_EXIF_META) = (uint8_t)((REG8(NV_EXIF_META) & ~8u) | ((v & 1u) << 3));
    if (!es_fast_active()) tv_clamp_for_mech();
}

NV_BITS(diffusion, NV_EXTRA_FX, 0u, 3u)
NV_BITS_CLAMP(quartz_date, NV_EXTRA_FX, 2u, 7u, 4u)
NV_BITS(vignette, NV_EXTRA_FX, 5u, 3u)

uint32_t qs_slot_valid(uint32_t v) {
    for (uint32_t i = 0u; i + 1u < DP2M_QS_SLOT_LEN; i++)
        if (m_qs_slot_tmpl[i].value == v) return 1u;
    return 0u;
}

void qs_sanitize_nv(uint8_t *nv_base) {
    volatile uint32_t *slots = (volatile uint32_t *)(nv_base + NV_QS_SLOTS_OFF);
    const uint32_t *def = (const uint32_t *)ROM_QS_SLOTS;
    for (uint32_t k = 0u; k < 8u; k++) {
        uint32_t v = slots[k];
        if (!qs_slot_valid(v)) slots[k] = def[k];
    }
    static const uint8_t nv_max[16] = {
        10u, 1u, 3u, 6u, 0xBFu, 4u, 4u, 10u,
        8u, 0x7Fu, 0xBFu, 1u, 10u, 8u, NV_EXIF_META_MAX, NV_EXTRA_FX_MAX,
    };
    for (uint32_t i = 0u; i < 16u; i++)
        if (nv_base[4u + i] > nv_max[i]) nv_base[4u + i] = 0u;
    if (((nv_base[0x08u] >> 4) & 3u) > 2u) nv_base[0x08u] &= 0xCFu;
    if (((nv_base[0x0Du] >> 2) & 7u) > 4u) nv_base[0x0Du] &= 0x63u;
    if ((nv_base[0x0Eu] & 7u) > 4u) nv_base[0x0Eu] &= 0xF8u;
    if ((nv_base[0x13u] & 0x7Fu) > (NV_EXTRA_FX_MAX & 0x7Fu) || ((nv_base[0x13u] >> 2) & 7u) > 4u)
        nv_base[0x13u] = 0u;
}
