// capture IPC packing, QV/LV DuoTone & crop, playback resize, menu/string lookup, tabs, & AF limit
#include "dp2m.h"
#include "catalog.h"

static uint32_t film_paper(const struct film_info *f) {
    static const uint32_t slot[] = { 0, NV_COLOR_PAPER, NV_BW_PAPER, NV_LUT_SLOT, NV_DUOTONE_PAL };
    if (f->paper_cls - 1u >= 4u) return 0;
    uint32_t p = REG8(slot[f->paper_cls]);
    return (p - 1u < 8u) ? p - 1u : (f->auto_paper & 7u);
}

uint32_t packed_cm(uint32_t cm) {
    const struct film_info *f = film_of(cm);
    if (!f) return cm;
    uint32_t p = neg_paper_val(f);
    if (p == 9u || p == 10u) {
        return f->paper_cls == 1u
            ? PACKED_NEG_FLAT0 + ((uint32_t)(f->packed - PACKED_NEG0) >> 3)
            : PACKED_BW_FLAT0 + ((uint32_t)(f->packed - PACKED_BW0) >> 3);
    }
    return f->packed + film_paper(f);
}

// active aspect mask -> M5 crop enum (0 none, 1=21:9, 2=16:9, 3=1:1, 4=7:6, 5=4:3, 6=A Size)
static uint32_t active_crop_mode(void) {
    return REG8(NV_SAVED_CROP) == 1u ? iq_get_aspect() : 0u;
}

// cmd[5] = packed mode, cmd[6] = (no_paper << 7) | (fill << 5) | (fx << 2) | cs
// cmd[0x0C] = (halo_lvl << 6) | (grain_lvl << 4) | (crop << 1) | adobe_bit
// cmd[0x2E..0x30] 24-bit LE: [18:0]=quartz date, [20:19]=vignette (0..3), [21]=0, [22]=lens dist (1=On), [23]=0
// cmd[0x31..0x32] 16-bit LE: [1:0]=chroma NR, [3:2]=luma NR, [5:4]=sharpness, [7:6]=dr_shift (0..2), [8]=DR+ fit (DR100+ when dr_shift is 0), [15:9]=SD LUT push id (0 none, lut/lutpush.c)
// cmd[0x33]: [5:0]=signed 6-bit latched auto-horizon roll_q (-31..+31), [7:6]=0
// cmd[0x34]: [6:0]=DR+ shoulder params ([2:0] knee, [4:3] shape, [6:5] highlight limit), [7]=0
void ipc_pack(uint8_t *cmd, const uint8_t *meta, uint32_t *cs_slot) {
    uint32_t cm = meta[0x1E];
    uint32_t no_paper = neg_no_paper(cm);
    uint32_t raw_neg = neg_raw_mode(cm);
    uint32_t g = REG8(NV_GRAIN);
    uint32_t h = REG8(NV_HALATION);
    uint32_t eng = REG8(NV_ENGINE);
    uint32_t fill = REG8(NV_FILL);
    uint32_t b0 = no_paper ? raw_neg : eng;
    uint32_t fx = b0 | (uint32_t)(g != 0u) << 1 | (uint32_t)(h != 0u) << 2;
    uint32_t gl = g ? ((g - 1u) & 3u) : 0u;
    uint32_t hl = h ? ((h - 1u) & 3u) : 0u;
    cmd[5] = (uint8_t)packed_cm(cm);
    cmd[6] = (uint8_t)((meta[0x1D] & 3u) | fx << 2 | fill << 5 | no_paper << 7);
    *cs_slot = (*cs_slot & 1u) | (active_crop_mode() << 1) | (gl << 4) | (hl << 6);

    uint32_t efx = REG8(NV_EXTRA_FX);
    uint32_t qd = (efx >> 2) & 7u;
    uint32_t vig = (efx >> 5) & 3u;
    uint32_t qword = (vig << 19) | ((nv_get_lens_dist() & 1u) << 22);
    if (qd - 1u < 4u) {
        uint32_t y = ((uint32_t)meta[-0x22] << 8) | meta[-0x21];
        uint32_t m = meta[-0x20];
        uint32_t d = meta[-0x1F];
        if (y - 2000u > 127u || m - 1u > 11u || d - 1u > 30u) {
            struct { uint16_t y; uint8_t m, d, H, M, S, wday; } t;
            stock_rtc_get(&t);
            y = t.y; m = t.m; d = t.d;
        }
        if (y - 2000u <= 127u && m - 1u <= 11u && d - 1u <= 30u)
            qword |= qd | ((y - 2000u) << 3) | (m << 10) | (d << 14);
    }
    cmd[0x2E] = (uint8_t)(qword & 0xFFu);
    cmd[0x2F] = (uint8_t)((qword >> 8) & 0xFFu);
    cmd[0x30] = (uint8_t)((qword >> 16) & 0xFFu);

    const uint8_t *meta_base = meta - 0xF60u;
    uint32_t iso = *(const uint16_t *)(meta - 0x64u);
    uint32_t dr = cap_ring_get_dr(meta_base, iso);
    uint32_t iq = (iq_pipe_word() & 0x3Fu) | ((dr & 3u) << 6);
    cmd[0x31] = (uint8_t)(iq & 0xFFu);
    cmd[0x32] = (uint8_t)(((dr >> 2) & 1u) | (uint32_t)lp_job_id << 1);
    cmd[0x33] = (uint8_t)((uint32_t)(int32_t)cap_ring_get_roll(meta_base) & 0x3Fu);
    // shift & fit come from the shutter latch since they set the gain; cs.drp only shapes the tone curve,
    // so the live setting at pack time is fine
    cmd[0x34] = (uint8_t)iq_dr_params();
    exif_snap_record(meta, cm, eng | (g << 4) | (h << 8) | (fill << 12) | (efx << 16));
}

// sync exif PixelX/YDimension (job+0x1C/+0x1E) from m5's encoded jpeg sof0
static void sync_exif_dims(uint8_t *job) {
    const uint8_t *buf = *(const uint8_t *const *)job;
    uint32_t len = *(const uint32_t *)(job + 4);
    if (!buf || len < 16u) return;
    hw_dcache_clean_inv_range(buf, len < 32u ? len : 32u);
    uint32_t p = (buf[0] == 0xFFu && buf[1] == 0xD8u) ? 2u : 0u;
    for (uint32_t steps = 0; p + 2u <= len && steps < 64u; steps++) {
        uint32_t rem = len - p;
        hw_dcache_clean_inv_range(buf + p, rem < 16u ? rem : 16u);
        if (buf[p] != 0xFFu) break;
        while (p < len && buf[p] == 0xFFu) p++;
        if (p >= len) break;
        uint8_t m = buf[p++];
        if (m == 0xD8u || m == 0x01u || (m >= 0xD0u && m <= 0xD7u)) continue;
        if (m == 0xDAu || m == 0xD9u || p + 2u > len) break;
        uint32_t seg = ((uint32_t)buf[p] << 8) | buf[p + 1u];
        if (seg < 2u || p + seg > len) break;
        if (m >= 0xC0u && m <= 0xC2u) {
            if (seg >= 9u) {
                uint16_t h = (uint16_t)(((uint32_t)buf[p + 3u] << 8) | buf[p + 4u]);
                uint16_t w = (uint16_t)(((uint32_t)buf[p + 5u] << 8) | buf[p + 6u]);
                if (w && h) {
                    *(uint16_t *)(job + 0x1Cu) = w;
                    *(uint16_t *)(job + 0x1Eu) = h;
                }
            }
            return;
        }
        p += seg;
    }
}

int32_t jpg_save1_hook(uint8_t *job) {
    sync_exif_dims(job);
    uint32_t mode = exif_prepare(job, 1u);
    int32_t rc = stock_jpg_save1(job);
    exif_restore(mode);
    if (rc == 0) eos_notify_captured();
    return rc;
}

int32_t jpg_save2_hook(uint8_t *job) {
    sync_exif_dims(job);
    uint32_t mode = exif_prepare(job, 0u);
    int32_t rc = stock_jpg_save2(job);
    exif_restore(mode);
    if (rc == 0) eos_notify_captured();
    return rc;
}
HOOK_CALL(M_JPG_SAVE1_SITE, jpg_save1_hook, M_JPG_SAVE1_OLD);
HOOK_CALL(M_JPG_SAVE2_SITE, jpg_save2_hook, M_JPG_SAVE2_OLD);

// bracket stock_x3f_save so mn_cm_hook writes stock "Standard" into X3F PROP:CM_DESC & MakerNote when X3F Compatibility Mode is on
uint8_t x3f_compat_active;

int32_t x3f_save_hook(uint8_t *job) {
    x3f_compat_active = (uint8_t)iq_get_x3f_compat();
    int32_t rc = stock_x3f_save(job);
    x3f_compat_active = 0u;
    return rc;
}
HOOK_CALL(M_X3F_SAVE_SITE, x3f_save_hook, M_X3F_SAVE_OLD);

static __attribute__((noinline)) void fill_plane(uint8_t *p, uint32_t stride, uint32_t bw, uint32_t bh, uint8_t val) {
    if (!bw || !bh) return;
    if (bw == stride) {
        memset(p, val, bw * bh);
        return;
    }
    for (; bh; bh--, p += stride)
        memset(p, val, bw);
}

static __attribute__((noinline)) void qv_bar_pair(uint8_t *p, uint32_t stride, uint32_t off2, uint32_t bw, uint32_t bh, uint8_t val) {
    fill_plane(p,        stride, bw, bh, val);
    fill_plane(p + off2, stride, bw, bh, val);
}

static uint32_t duo_lut_key; /* 0x80000000 | (pal << 8) | str when populated */
static uint32_t duo_lut[256]; /* (cb << 16) | cr */

static inline uint32_t qv_planes_ok(const uint32_t *p) {
    return (p[0] - (SDRAM_LV_MIN + QV_Y_BYTES) <= SDRAM_LV_SPAN - QV_Y_BYTES)
        && (p[1] - (SDRAM_LV_MIN + QV_C_BYTES) <= SDRAM_LV_SPAN - QV_C_BYTES)
        && (p[2] - (SDRAM_LV_MIN + QV_C_BYTES) <= SDRAM_LV_SPAN - QV_C_BYTES);
}

static __attribute__((noinline)) void duotone_apply_yuv420(
    uint32_t pal, const uint8_t *y, uint8_t *cb, uint8_t *cr) {
    uint32_t str = REG8(NV_CM_EFFECT);
    uint32_t key = 0x80000000u | (pal << 8) | str;
    if (duo_lut_key != key) {
        int32_t alpha = (int32_t)dp2m_effect_alpha_q8[str];
        const int8_t (*knots)[2] = dp2m_duotone_lut[pal];
        for (uint32_t k = 0; k < 16u; k++) {
            int32_t cb0 = knots[k][0], cb1 = knots[k + 1u][0];
            int32_t cr0 = knots[k][1], cr1 = knots[k + 1u][1];
            for (uint32_t s = 0; s < 16u; s++) {
                uint32_t t = (k == 15u && s == 15u) ? 16u : s;
                int32_t dcb = cb0 + (((cb1 - cb0) * (int32_t)t + 8) >> 4);
                int32_t dcr = cr0 + (((cr1 - cr0) * (int32_t)t + 8) >> 4);
                if (str) {
                    dcb = (dcb * alpha + 128) >> 8;
                    dcr = (dcr * alpha + 128) >> 8;
                }
                if (dcb > 127) dcb = 127; else if (dcb < -127) dcb = -127;
                if (dcr > 127) dcr = 127; else if (dcr < -127) dcr = -127;
                duo_lut[(k << 4) + s] = ((uint32_t)(uint8_t)(128 + dcb) << 16) | (uint8_t)(128 + dcr);
            }
        }
        duo_lut_key = key;
    }
    duotone_yuv420_arm(y, cb, cr, duo_lut);
}

// shared quiescent 640x426 YUV420 post-pass for DuoTone chroma remap & optional QV crop matte
static __attribute__((noinline)) void qv_apply_frame(
    const uint32_t *planes, uint32_t w, uint32_t h, uint32_t crop) {
    stock_qv_black(planes, w, h);
    uint32_t duo = packed_cm(stock_get_cm()) - PACKED_DUOTONE0;
    if (!crop && duo >= 8u) return;
    if (!qv_planes_ok(planes)) return;
    uint32_t do_duo = (duo < 8u) && !((planes[0] | planes[1] | planes[2]) & 3u);
    if (!crop && !do_duo) return;
    uint8_t *y  = (uint8_t *)(planes[0] - QV_Y_BYTES);
    uint8_t *cb = (uint8_t *)(planes[1] - QV_C_BYTES);
    uint8_t *cr = (uint8_t *)(planes[2] - QV_C_BYTES);
    hw_dcache_sync();
    if (do_duo)
        duotone_apply_yuv420(duo, y, cb, cr);
    if (crop) {
        static const struct { uint8_t vert, size; } bars[6] = {
            { 0, 74 }, { 0, 32 }, { 1, 108 }, { 1, 70 }, { 1, 38 }, { 1, 20 },
        };
        uint32_t vert = bars[crop - 1u].vert, s = bars[crop - 1u].size;
        uint32_t bw   = vert ? s : 640u;
        uint32_t bh   = vert ? 426u : s;
        uint32_t off2 = vert ? (640u - s) : (426u - s) * 640u;
        uint32_t coff = off2 >> (vert ? 1u : 2u);
        qv_bar_pair(y,  640u, off2, bw,      bh,      0x00u);
        qv_bar_pair(cb, 320u, coff, bw >> 1, bh >> 1, 0x80u);
        qv_bar_pair(cr, 320u, coff, bw >> 1, bh >> 1, 0x80u);
    }
    hw_dcache_clean();
}

void qv_crop_fill(const uint32_t *planes, uint32_t w, uint32_t h) {
    qv_apply_frame(planes, w, h, active_crop_mode());
}
HOOK_CALL(M_QV_CROP1_SITE, qv_crop_fill, M_QV_BLACK_OLD);
HOOK_CALL(M_QV_CROP2_SITE, qv_crop_fill, M_QV_BLACK_OLD);

void lv_duotone_hook(const uint32_t *planes, uint32_t w, uint32_t h) {
    if (stock_lv_disp_get() == 3u) {
        stock_qv_black(planes, w, h);
        return;
    }
    qv_apply_frame(planes, w, h, 0u);
}
HOOK_CALL(M_LV_DUO1_SITE, lv_duotone_hook, M_QV_BLACK_OLD);
HOOK_CALL(M_LV_DUO2_SITE, lv_duotone_hook, M_QV_BLACK_OLD);
HOOK_CALL(M_LV_DUO3_SITE, lv_duotone_hook, M_QV_BLACK_OLD);

static __attribute__((noinline)) void fill_rect_ycc(
    const struct ycc_desc *d, uint32_t x, uint32_t y, uint32_t w, uint32_t h) {
    uint32_t st = d->stride, cst = st >> 1;
    fill_plane((uint8_t *)d->y  + y * st + x,                st,  w,      h,      0x00u);
    fill_plane((uint8_t *)d->cb + (y >> 1) * cst + (x >> 1), cst, w >> 1, h >> 1, 0x80u);
    fill_plane((uint8_t *)d->cr + (y >> 1) * cst + (x >> 1), cst, w >> 1, h >> 1, 0x80u);
}

static void shift_plane_right(uint8_t *base, uint32_t stride, uint32_t w, uint32_t h, uint32_t dx, uint8_t fill) {
    for (; h; h--, base += stride) {
        for (uint32_t i = w; i; i--) base[i + dx - 1u] = base[i - 1u];
        memset(base, fill, dx);
    }
}

uint32_t pb_hires_resize(const struct ycc_desc *src, uint32_t src_fmt, struct ycc_desc *dst, uint32_t dst_fmt) {
    uint32_t sw = src->w, sh = src->h, dw = dst->w, dh = dst->h;
    uint32_t fw, fh;
    if (sw * dh > dw * sh) {
        fw = dw;
        fh = ((dw * sh + sw) / sw) & ~1u;
        if (fh < 2u) fh = 2u;
        if (fh > dh) fh = dh;
    } else {
        fh = dh;
        fw = ((dh * sw + sh) / sh) & ~1u;
        if (fw < 2u) fw = 2u;
        if (fw > dw) fw = dw;
    }
    uint32_t tx = dw > 128u ? ((dw * 3u) >> 6) : 6u;
    uint32_t ty = dh > 128u ? ((dh * 3u) >> 6) : 6u;
    if (fw + tx >= dw && fh + ty >= dh)
        return stock_pb_resize(src, src_fmt, dst, dst_fmt);

    uint32_t st = dst->stride, cst = st >> 1;
    uint32_t ox = ((dw - fw) >> 1) & ~1u;
    uint32_t oy = ((dh - fh) >> 1) & ((cst & 15u) ? ~3u : ~1u);
    if (dw > 640u) {
        ox = (ox + 16u) & ~31u;
        if (ox > dw - fw) ox = (dw - fw) & ~31u;
    }
    uint32_t ox32 = ox & ~31u, dx = ox - ox32;
    uint32_t std640 = (st == 640u && dst->cb == dst->y + 0x4B000u && dst->cr == dst->cb + 0x12C00u);
    if (std640) stock_pb_clear_buf(dst->y);

    struct ycc_desc saved = *dst;
    dst->w = (uint16_t)fw;
    dst->h = (uint16_t)fh;
    dst->align_w = (uint16_t)((fw + 15u) & ~15u);
    dst->y  += oy * st + ox32;
    dst->cb += (oy >> 1) * cst + (ox32 >> 1);
    dst->cr += (oy >> 1) * cst + (ox32 >> 1);
    uint32_t rc = stock_pb_resize(src, src_fmt, dst, dst_fmt);
    if (rc == 0 && (dx || !std640)) {
        hw_dcache_sync();
        if (dx) {
            shift_plane_right((uint8_t *)dst->y,  st,  fw,      fh,      dx,      0x00u);
            shift_plane_right((uint8_t *)dst->cb, cst, fw >> 1, fh >> 1, dx >> 1, 0x80u);
            shift_plane_right((uint8_t *)dst->cr, cst, fw >> 1, fh >> 1, dx >> 1, 0x80u);
        }
        if (!std640) {
            if (oy)           fill_rect_ycc(&saved, 0u,      0u,      dw,           oy);
            if (oy + fh < dh) fill_rect_ycc(&saved, 0u,      oy + fh, dw,           dh - oy - fh);
            if (ox)           fill_rect_ycc(&saved, 0u,      oy,      ox,           fh);
            if (ox + fw < dw) fill_rect_ycc(&saved, ox + fw, oy,      dw - ox - fw, fh);
        }
        hw_dcache_clean();
    }
    *dst = saved;
    return rc;
}
HOOK_CALL(M_PB_HIRES1_SITE, pb_hires_resize, M_PB_RESIZE_OLD);
HOOK_CALL(M_PB_HIRES2_SITE, pb_hires_resize, M_PB_RESIZE_OLD);

static const char film_tag[] = "Film ";

void mn_film(uint32_t cm, char *tag3d, char *tag59) {
    uint32_t f = cm - FILM_MODE0, tens = (f * 205u) >> 11;
    memset(tag3d, 0, 11);
    memset(tag59, 0, 16);
    memcpy(tag3d, film_tag, 5);
    tag3d[5] = (char)('0' + tens);
    tag3d[6] = (char)('0' + f - 10u * tens);
    const char *s = f < dp2m_film_count ? dp2m_str_at(f) : "";
    for (uint32_t i = 0; i < 15u && s[i]; i++) tag59[i] = s[i];
}

uint32_t pb_film_cm(const char *s) {
    for (uint32_t i = 0; i < 5u; i++)
        if (s[i] != film_tag[i]) return 0;
    uint32_t d0 = (uint32_t)(unsigned char)s[5] - '0';
    if (d0 >= 10u) return 0;
    uint32_t d1 = (uint32_t)(unsigned char)s[6] - '0', f = 10u * d0 + d1;
    return d1 < 10u && f < dp2m_film_count ? FILM_MODE0 + f : 0;
}

// Auto-ISO screen 0x61: 2 -> 3 rows (Upper, Lower, Min Shutter) with wrap-around
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0x00u, 0x2C03u, 0x2C02u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA0u, 0x1E76u, 0x2E00u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA2u, 0xD500u, 0xD012u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA4u, 0x2602u, 0x1E76u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xC6u, 0x1C76u, 0x2E00u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xC8u, 0x2E03u, 0xD101u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCAu, 0xD300u, 0x80A5u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCCu, 0x2600u, 0xE7ECu);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCEu, 0x80A6u, 0x2000u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xD0u, 0xE7EAu, 0x80A0u);
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xD2u, 0x46C0u, 0xE7E9u);

static uint32_t paper_cls(void) {
    const struct film_info *f = film_of(stock_get_cm());
    return f ? f->paper_cls : 0;
}

uint32_t paper_auto_off(void) {
    const struct film_info *f = film_of(stock_get_cm());
    if (!f || f->paper_cls - 1u >= 4u) return 0u;
    return 1u + ((uint32_t)(f->paper_cls - 1u) << 3) + (f->auto_paper & 7u);
}

static uint8_t qs_slots_ready;
static uint32_t qs_copy_ready;
static struct menu_row qs_slots_ram[16][DP2M_QS_SLOT_LEN];
static struct menu_row qs_copy_ram[DP2M_QS_COPY_COUNT][DP2M_QS_COPY_MAX_ROWS];
_Static_assert(DP2M_QS_COPY_COUNT <= 32u, "qs_copy_ready bitmask overflow");

const struct menu_row *qs_slot_table(uint32_t k) {
    if (!qs_slots_ready) {
        for (uint32_t s = 0; s < 16u; s++) {
            uint32_t (*g)(void) = s < 8u ? (uint32_t (*)(void))dp2m_qs_slot_gs[s][0] : qs_ext_get_fn[s - 8u];
            void (*st)(uint32_t) = s < 8u ? (void (*)(uint32_t))dp2m_qs_slot_gs[s][1] : qs_ext_set_fn[s - 8u];
            memcpy(qs_slots_ram[s], m_qs_slot_tmpl, sizeof qs_slots_ram[s]);
            for (uint32_t i = 0; i + 1u < DP2M_QS_SLOT_LEN; i++) {
                qs_slots_ram[s][i].get = g;
                qs_slots_ram[s][i].set = st;
            }
        }
        qs_slots_ready = 1u;
    }
    return qs_slots_ram[k];
}

static __attribute__((noinline)) const struct menu_row *qs_copy_table(uint32_t id) {
    for (uint32_t k = 0u; k < DP2M_QS_COPY_COUNT; k++) {
        if (dp2m_qs_copies[k].id != id) continue;
        if (!(qs_copy_ready & (1u << k))) {
            const struct menu_row *src = menu_lookup(id & ~MENU_QS_COPY);
            uint32_t off = dp2m_qs_copies[k].off;
            uint32_t i = 0u;
            if (src) {
                for (; i + 1u < DP2M_QS_COPY_MAX_ROWS && (src[i].flags || src[i].id); i++) {
                    struct menu_row r = src[i];
                    r.flags = 0x01000000u | (ICON_LABEL_L + dp2m_qs_icons[off + i].tile);
                    r.icons = ICON_LABEL_S + dp2m_qs_icons[off + i].strip;
                    qs_copy_ram[k][i] = r;
                }
            }
            memset(&qs_copy_ram[k][i], 0, sizeof qs_copy_ram[k][i]);
            qs_copy_ready |= (1u << k);
        }
        return qs_copy_ram[k];
    }
    return 0;
}

// packed menu record (codegen pack_menu): [n][desc u32 BE][shm][constant fields][per-row fields, row by row]
// desc = one nibble per menu_row word (id flags icons sid value get set extra, id in [31:28]):
//   bit 3 = varies per row, [2:0] = BE byte width 0..4, or 5 = 1-byte index into dp2m_menu_fn
// shm bit f = field f stored >> 16 (sid & most flags have a zero low half)
// runs from nv_load_copy (early boot reads m_*) & labels_boot (fallback if stock nv_load 2 KB malloc fails);
// m_9[0].id != 0 short-circuits the second call in 3 instructions w/ zero extra .bss
#define MENU_TEXT __attribute__((section(".data_text.menus"), noinline))
static MENU_TEXT uint32_t mp_rd(const uint8_t **pp, uint32_t code) {
    const uint8_t *p = *pp;
    uint32_t v = 0u;
    for (uint32_t k = code == 5u ? 1u : code; k; k--) v = (v << 8) | *p++;
    *pp = p;
    return code == 5u ? (uint32_t)dp2m_menu_fn[v] : v;
}

MENU_TEXT void menus_unpack(void) {
    if (m_9[0].id) return;
    for (const struct menu_pack *e = dp2m_menu_packs; e->dst; e++) {
        const uint8_t *p = e->src;
        uint32_t n = *p++;
        uint32_t desc = mp_rd(&p, 4u);
        uint32_t shm = *p++;
        uint32_t cst[8];
        for (uint32_t f = 0u; f < 8u; f++) {
            uint32_t d = (desc >> (28u - 4u * f)) & 15u;
            if (!(d & 8u)) cst[f] = mp_rd(&p, d) << (((shm >> f) & 1u) << 4);
        }
        uint32_t *w = (uint32_t *)e->dst;
        for (uint32_t r = 0u; r < n; r++) {
            for (uint32_t f = 0u; f < 8u; f++) {
                uint32_t d = (desc >> (28u - 4u * f)) & 15u;
                *w++ = d & 8u ? mp_rd(&p, d & 7u) << (((shm >> f) & 1u) << 4) : cst[f];
            }
        }
        memset(w, 0, sizeof(struct menu_row));
    }
}

const struct menu_row *menu_lookup(uint32_t id) {
    if (id == 0x09u) return cm_filtered_table();
    if (id - M_MENU_QS_SLOT0 < 8u) return qs_slot_table(id - M_MENU_QS_SLOT0);
    if (id - MENU_QS3_SLOT0 < 8u) return qs_slot_table(8u + (id - MENU_QS3_SLOT0));
    if ((id & ~MENU_QS_COPY) == MENU_PAPER) id += MENU_PAPER_CLS0 - MENU_PAPER + paper_cls();
    if (id & MENU_QS_COPY) {
        const struct menu_row *q = qs_copy_table(id);
        if (q) return q;
    }
    uint32_t hi = dp2m_menu_count;
    if (!hi || id < dp2m_menus[0].id || id > dp2m_menus[hi - 1u].id) return 0;
    uint32_t lo = 0u;
    while (lo < hi) {
        uint32_t mid = (lo + hi) >> 1;
        uint32_t mid_id = dp2m_menus[mid].id;
        if (mid_id == id) return dp2m_menus[mid].rows;
        if (mid_id < id) lo = mid + 1u;
        else hi = mid;
    }
    return 0;
}

// stock leaves 84 factory sids (e.g. Setup P4 rows 463/507/508) as " " in languages 2..16; show English instead;
// language 7 (Simplified Chinese) uses dp2m_zh_pool for dp2m menus and the 5 stock overrides
#define UI_LANGS  17u
#define UI_ZH_CN  7u

const char *dp2m_str(uint32_t sid, uint32_t lang) {
#ifdef M_AF_LIMIT_UNLOCK
    if (sid == 658u) return M_AF_MFD_STR;
#endif
    if (sid < DP2M_SID0) {
        if (lang == UI_ZH_CN) {
            for (uint32_t k = 0u; k < dp2m_zh_stock_count; k++)
                if (dp2m_zh_stock[k].sid == sid) return dp2m_zh_pool + dp2m_zh_stock[k].off;
        }
        if (lang - 1u >= UI_LANGS - 1u) return 0;
        const char *const *row = (const char *const *)(M_UI_STR_TBL + sid * (UI_LANGS * 4u));
        const char *s = row[lang];
        return s && s[0] == ' ' && s[1] == '\0' ? row[0] : 0;
    }
    if (sid == SID_PAPER_TITLE) sid += paper_cls();
    else if (sid == SID_PAPER_AUTO) sid += paper_auto_off();
    uint32_t i = sid - DP2M_SID0;
    if (i >= dp2m_string_count) return 0;
    if (lang == UI_ZH_CN) {
        uint32_t off = dp2m_zh_off[i];
        if (off != 0xFFFFu) return dp2m_zh_pool + off;
    }
    return dp2m_str_at(i);
}

// ael screenshot (menu 0xca): add "I:\" and always close fd
void ael_screenshot(void) {
    struct { uint16_t y; uint8_t m, d, H, M, S, wday; } t;
    stock_rtc_get(&t);
    uint32_t y = t.y < 10000u ? t.y : 0u;
    uint32_t c = (y * 5243u) >> 19;
    uint8_t vals[7] = { (uint8_t)c, (uint8_t)(y - 100u * c), t.m, t.d, t.H, t.M, t.S };
    static const char sep[7] = { '\\', 0, '-', '-', '_', '_', '_' };
    char path[32], *p = path;
    *p++ = 'I'; *p++ = ':';
    for (uint32_t i = 0; i < 7u; i++) {
        if (sep[i]) *p++ = sep[i];
        uint32_t v = vals[i] < 100u ? vals[i] : 0u;
        uint32_t d = (v * 205u) >> 11;
        *p++ = (char)('0' + d);
        *p++ = (char)('0' + v - 10u * d);
    }
    memcpy(p, ".bmp", 5);

    int32_t fd = stock_mdf_create(path, 0u);
    if (fd < 0) return;
    uint32_t got = 0u;
    const void *fb = stock_osd_fb();
    hw_dcache_clean();
    if (stock_mdf_write(fd, (const void *)M_BMP_HDR, 0x436u, &got) == 0)
        stock_mdf_write(fd, fb, 0x4B000u, &got);
    stock_mdf_close(fd);
}
HOOK_CALL(M_AEL_SS_SITE, ael_screenshot, M_AEL_SS_OLD);

uint32_t osd_cm(void) {
    return osd_map(stock_get_cm());
}
HOOK_CALL(M_OSD_CM_SITE, osd_cm, M_GET_CM_OLD);

// film page inserted as menu page 2: shoot 0..4, playback 5..6, setup 7..10
uint32_t page_group(uint32_t page) {
    return page < 5u ? 0u : page < 7u ? 1u : 2u;
}
HOOK_CALL(M_MENU_UI_BASE + 0x000u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x028u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x0E8u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x1AAu, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x1ECu, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x3CCu, page_group, M_PAGE_GROUP_OLD);

#define PAGE(i, id)                                \
    HOOK_HALF(M_PAGE_TEMPLATE + 2 * (i), id, 0x0E + (i)); \
    HOOK_HALF(M_PAGE_LIST + 2 * (i), id, (i) < 10 ? 0x0E + (i) : 0)
PAGE(2, MENU_FILM_PAGE);
PAGE(3, 0x10);
PAGE(4, 0x11);
PAGE(5, 0x12);
PAGE(6, 0x13);
PAGE(7, 0x14);
PAGE(8, 0x15);
PAGE(9, 0x16);
PAGE(10, 0x17);
HOOK_HALF(M_MENU_UI_BASE + 0x8F6u, 0x2216, 0x2214);

HOOK_HALF(M_MENU_UI_BASE + 0x56Eu, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x584u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x600u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x618u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x338u, 0x2D0B, 0x2D0A);
HOOK_HALF(M_MENU_UI_BASE + 0x32Eu, 0x3034, 0x3038);

HOOK_HALF(M_MENU_UI_BASE + 0x6EAu, 0x2805, 0x2804);
HOOK_HALF(M_MENU_UI_BASE + 0x6EEu, 0x2806, 0x2805);
HOOK_HALF(M_MENU_UI_BASE + 0x6F2u, 0x2005, 0x2004);
HOOK_HALF(M_MENU_UI_BASE + 0x702u, 0x2805, 0x2804);
HOOK_HALF(M_MENU_UI_BASE + 0x706u, 0x2806, 0x2805);

HOOK_HALF(M_TAB_GEOM + 0x00u, 34, 0x28);
HOOK_HALF(M_TAB_GEOM + 0x04u, 48, 0x34);
HOOK_HALF(M_TAB_GEOM + 0x10u, 32, 0x26);
HOOK_HALF(M_TAB_GEOM + 0x14u, 260, 0xE0);
HOOK_HALF(M_TAB_GEOM + 0x18u, 292, 0x106);
HOOK_HALF(M_TAB_GEOM + 0x1Cu, 104, 0x70);
HOOK_HALF(M_TAB_GEOM + 0x20u, 396, 0x176);
HOOK_HALF(M_TAB_GEOM + 0x24u, 208, 0xE0);
HOOK_HALF(M_TAB_GEOM + 0x28u, 143, 0x84);
HOOK_HALF(M_TAB_GEOM + 0x30u, 325, 0x12A);
HOOK_HALF(M_TAB_GEOM + 0x38u, 481, 0x1D0);

#ifdef M_AF_LIMIT_UNLOCK
#define AF_NEAR_MAX (-40)
HOOK_WORD(M_AF_LIMIT_ROW_EXTRA, M_AF_LIMIT_POSTER, 0x00000000u);

static int32_t af_clamp(int32_t v, int32_t lo, int32_t hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

static void af_custom_bounds(int32_t *near_out, int32_t *far_out) {
    int32_t a = af_clamp(stock_get_custom_near(), M_AF_MFD_PULSE, 0);
    int32_t b = af_clamp(stock_get_custom_far(),  M_AF_MFD_PULSE, 0);
    int32_t lo = a < b ? a : b;
    int32_t hi = a < b ? b : a;
    lo = af_clamp(lo, M_AF_MFD_PULSE, AF_NEAR_MAX);
    hi = af_clamp(hi, lo + 1, 0);
    *near_out = lo;
    *far_out = hi;
}

int32_t af_near_limit_impl(void) {
    if (stock_get_focus_mode() != 1u) return M_AF_MFD_PULSE;
    int32_t near, far;
    af_custom_bounds(&near, &far);
    return near;
}

int32_t af_far_limit_impl(void) {
    if (stock_get_focus_mode() != 1u) return 0;
    int32_t near, far;
    af_custom_bounds(&near, &far);
    return far;
}
#endif
