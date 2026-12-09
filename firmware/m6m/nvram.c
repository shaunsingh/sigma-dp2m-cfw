// nvram setting accessors, bitfield clamping, and qs slot sanitization
#include "dp2m.h"
#include "catalog.h"

static __attribute__((noinline)) uint32_t nv_bits_get(uint32_t addr, uint32_t hi, uint32_t shift, uint32_t mask) {
    uint32_t b = REG8(addr);
    return b <= hi ? ((b >> shift) & mask) : 0u;
}

static __attribute__((noinline)) void nv_bits_set(uint32_t addr, uint32_t hi, uint32_t shift, uint32_t mask, uint32_t v) {
    uint32_t b = REG8(addr);
    if (b > hi) b = 0u;
    REG8(addr) = (uint8_t)((b & ~(mask << shift)) | ((v & mask) << shift));
}

#define NV_SETTING(name, addr, max, after)                                             \
    uint32_t nv_get_##name(void) { uint32_t v = REG8(addr); return v <= (max) ? v : 0u; } \
    void nv_set_##name(uint32_t v) { REG8(addr) = (uint8_t)v; after; }

NV_SETTING(color_paper, NV_COLOR_PAPER, 10u, stock_lv_refresh())
NV_SETTING(bw_paper, NV_BW_PAPER, 10u, stock_lv_refresh())
NV_SETTING(lut_slot, NV_LUT_SLOT, 8u, (void)0)
NV_SETTING(duotone_pal, NV_DUOTONE_PAL, 8u, stock_lv_refresh())
NV_SETTING(engine, NV_ENGINE, 1u, (void)0)
NV_SETTING(grain, NV_GRAIN, 4u, (void)0)
NV_SETTING(halation, NV_HALATION, 4u, (void)0)
NV_SETTING(fill, NV_FILL, 3u, (void)0)
NV_SETTING(minshutter, NV_MINSHUTTER, 6u, (void)0)
NV_SETTING(saved_crop, NV_SAVED_CROP, 1u, (void)0)
NV_SETTING(cm_effect, NV_CM_EFFECT, 10u, stock_lv_refresh())

uint32_t nv_get_none(void) { return 0u; }
void nv_set_none(uint32_t v) { (void)v; }

uint32_t nv_get_peakcol(void) { return nv_bits_get(NV_PEAKCOL, 0xBFu, 0u, 3u); }
void nv_set_peakcol(uint32_t v) { nv_bits_set(NV_PEAKCOL, 0xBFu, 0u, 3u, v); }
uint32_t nv_get_focus_ring(void) { return nv_bits_get(NV_PEAKCOL, 0xBFu, 2u, 3u); }
void nv_set_focus_ring(uint32_t v) { nv_bits_set(NV_PEAKCOL, 0xBFu, 2u, 3u, v); }
uint32_t nv_get_peak_mf_only(void) { return nv_bits_get(NV_PEAKCOL, 0xBFu, 4u, 1u); }
void nv_set_peak_mf_only(uint32_t v) { nv_bits_set(NV_PEAKCOL, 0xBFu, 4u, 1u, v); }
uint32_t nv_get_mf_dof(void) { return nv_bits_get(NV_PEAKCOL, 0xBFu, 5u, 1u); }
void nv_set_mf_dof(uint32_t v) { nv_bits_set(NV_PEAKCOL, 0xBFu, 5u, 1u, v); }
uint32_t nv_get_center_mark(void) { uint32_t v = nv_bits_get(NV_PEAKCOL, 0xBFu, 6u, 3u); return v <= 2u ? v : 0u; }
void nv_set_center_mark(uint32_t v) { nv_bits_set(NV_PEAKCOL, 0xBFu, 6u, 3u, v <= 2u ? v : 0u); }

uint32_t nv_get_peaksens(void) { return nv_bits_get(NV_PEAKSENS, 0x7Fu, 0u, 3u); }
void nv_set_peaksens(uint32_t v) { nv_bits_set(NV_PEAKSENS, 0x7Fu, 0u, 3u, v); }
uint32_t nv_get_mf_enlarge(void) { uint32_t v = nv_bits_get(NV_PEAKSENS, 0x7Fu, 2u, 7u); return v <= 4u ? v : 0u; }
void nv_set_mf_enlarge(uint32_t v) { nv_bits_set(NV_PEAKSENS, 0x7Fu, 2u, 7u, v <= 4u ? v : 0u); }
uint32_t nv_get_af_priority(void) { return nv_bits_get(NV_PEAKSENS, 0x7Fu, 5u, 1u); }
void nv_set_af_priority(uint32_t v) { nv_bits_set(NV_PEAKSENS, 0x7Fu, 5u, 1u, v); }
uint32_t nv_get_lcd_wake(void) { return nv_bits_get(NV_PEAKSENS, 0x7Fu, 6u, 1u); }
void nv_set_lcd_wake(uint32_t v) { nv_bits_set(NV_PEAKSENS, 0x7Fu, 6u, 1u, v); }

uint32_t nv_get_zebralvl(void) { uint32_t v = nv_bits_get(NV_ZEBRALVL, 0xBFu, 0u, 7u); return v <= 4u ? v : 0u; }
void nv_set_zebralvl(uint32_t v) { nv_bits_set(NV_ZEBRALVL, 0xBFu, 0u, 7u, v <= 4u ? v : 0u); }
uint32_t nv_get_zebra_col(void) { return nv_bits_get(NV_ZEBRALVL, 0xBFu, 3u, 3u); }
void nv_set_zebra_col(uint32_t v) { nv_bits_set(NV_ZEBRALVL, 0xBFu, 3u, 3u, v); }
uint32_t nv_get_outer_frame(void) { return nv_bits_get(NV_ZEBRALVL, 0xBFu, 5u, 1u); }
void nv_set_outer_frame(uint32_t v) { nv_bits_set(NV_ZEBRALVL, 0xBFu, 5u, 1u, v); }
uint32_t nv_get_usb_mode(void) {
    uint32_t v = nv_bits_get(NV_ZEBRALVL, 0xBFu, 6u, 3u);
#if DP2M_EOS_TETHER
    return v <= 2u ? v : 0u;
#else
    return v <= 1u ? v : 0u;
#endif
}
void nv_set_usb_mode(uint32_t v) {
#if DP2M_EOS_TETHER
    nv_bits_set(NV_ZEBRALVL, 0xBFu, 6u, 3u, v <= 2u ? v : 0u);
#else
    nv_bits_set(NV_ZEBRALVL, 0xBFu, 6u, 3u, v <= 1u ? v : 0u);
#endif
}

uint32_t nv_get_exif_meta(void) { return nv_bits_get(NV_EXIF_META, NV_EXIF_META_MAX, 0u, 1u); }
void nv_set_exif_meta(uint32_t v) { nv_bits_set(NV_EXIF_META, NV_EXIF_META_MAX, 0u, 1u, v); }
uint32_t nv_get_long_exp_nr(void) {
    if (nv_bits_get(NV_EXIF_META, NV_EXIF_META_MAX, 1u, 1u)) return 1u;
    return (extra_fx_byte() & 0x80u) ? 2u : 0u;
}
void df_nr_sync(void) { REG8(NV_DF_NR_STOCK) = nv_get_long_exp_nr() == 1u ? 3u : 0u; }
void nv_set_long_exp_nr(uint32_t v) {
    if (v != nv_get_long_exp_nr()) cached_dfs_invalidate();
    nv_bits_set(NV_EXIF_META, NV_EXIF_META_MAX, 1u, 1u, v == 1u);
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0x7Fu) | (v == 2u ? 0x80u : 0u));
    df_nr_sync();
}
uint32_t nv_get_lens_dist(void) { return nv_bits_get(NV_EXIF_META, NV_EXIF_META_MAX, 2u, 1u); }
void nv_set_lens_dist(uint32_t v) { nv_bits_set(NV_EXIF_META, NV_EXIF_META_MAX, 2u, 1u, v); }
uint32_t nv_get_shutter_type(void) { return nv_bits_get(NV_EXIF_META, NV_EXIF_META_MAX, 3u, 1u); }
void nv_set_shutter_type(uint32_t v) {
    nv_bits_set(NV_EXIF_META, NV_EXIF_META_MAX, 3u, 1u, v);
    if (!es_fast_active()) tv_clamp_for_mech();
}
uint32_t nv_get_snap_focus(void) { uint32_t v = nv_bits_get(NV_EXIF_META, NV_EXIF_META_MAX, 4u, 0xFu); return v <= 8u ? v : 0u; }
void nv_set_snap_focus(uint32_t v) { nv_bits_set(NV_EXIF_META, NV_EXIF_META_MAX, 4u, 0xFu, v <= 8u ? v : 0u); }

__attribute__((noinline)) uint32_t extra_fx_byte(void) {
    uint32_t v = REG8(NV_EXTRA_FX);
    if ((v & 0x7Fu) > (NV_EXTRA_FX_MAX & 0x7Fu) || ((v >> 2) & 7u) > 4u) return 0u;
    return v;
}

uint32_t nv_get_diffusion(void) { return extra_fx_byte() & 3u; }
void nv_set_diffusion(uint32_t v) { REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0xFCu) | (v & 3u)); }
uint32_t nv_get_quartz_date(void) { return (extra_fx_byte() >> 2) & 7u; }
void nv_set_quartz_date(uint32_t v) {
    if (v > 4u) v = 0u;
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0xE3u) | (v << 2));
}
uint32_t nv_get_vignette(void) { return (extra_fx_byte() >> 5) & 3u; }
void nv_set_vignette(uint32_t v) {
    if (v > 3u) v = 0u;
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0x9Fu) | (v << 5));
}

uint32_t qs_slot_valid(uint32_t v) {
    for (uint32_t i = 0u; i + 1u < DP2M_QS_SLOT_LEN; i++)
        if (m_qs_slot_tmpl[i].value == v) return 1u;
    return 0u;
}

// migrate v2.0 custom qs ids (0x2f0..0x2fa -> 0x320..0x32a) and sanitize bitfields
void qs_sanitize_nv(uint8_t *nv_base) {
    volatile uint32_t *slots = (volatile uint32_t *)(nv_base + NV_QS_SLOTS_OFF);
    const uint32_t *def = (const uint32_t *)ROM_QS_SLOTS;
    for (uint32_t k = 0u; k < 8u; k++) {
        uint32_t v = slots[k];
        if (v >= 0x2F0u && v <= 0x2FAu) v += 0x30u;
        if (!qs_slot_valid(v)) v = def[k];
        slots[k] = v;
    }
    if (nv_base[0x08u] > 0xBFu) nv_base[0x08u] = 0u;
    uint32_t ps = nv_base[0x0Du];
    if (ps > 0x7Fu) nv_base[0x0Du] = 0u;
    else if (((ps >> 2) & 7u) > 4u) nv_base[0x0Du] = (uint8_t)(ps & 0x63u);
    uint32_t zl = nv_base[0x0Eu];
    if (zl > 0xBFu) nv_base[0x0Eu] = 0u;
    else if ((zl & 7u) > 4u) nv_base[0x0Eu] = (uint8_t)(zl & 0xF8u);
    if (nv_base[0x12u] > NV_EXIF_META_MAX) nv_base[0x12u] = 0u;
    uint32_t efx = nv_base[0x13u];
    if ((efx & 0x7Fu) > (NV_EXTRA_FX_MAX & 0x7Fu) || ((efx >> 2) & 7u) > 4u)
        nv_base[0x13u] = 0u;
}
