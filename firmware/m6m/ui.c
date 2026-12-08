// settings, menus, strings, capture IPC packing & the Film menu page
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
    if (REG8(NV_SAVED_CROP) != 1u) return 0u;
    switch (stock_get_grid()) {
    case 8u:  return 1u;
    case 9u:  return 2u;
    case 10u: return 3u;
    case 15u: return 4u;
    case 16u: return 5u;
    case 18u: return 6u;
    default:  return 0u;
    }
}

static uint32_t extra_fx_byte(void) {
    uint32_t v = REG8(NV_EXTRA_FX);
    if (v > NV_EXTRA_FX_MAX || ((v >> 2) & 7u) > 4u || ((v >> 5) & 7u) > 6u) return 0u;
    return v;
}

// cmd[5] = packed mode, cmd[6] = (no_paper << 7) | (fill << 5) | (fx << 2) | cs (fx b0 = raw_neg when no_paper)
// cmd[0x0C] = (halo_lvl << 6) | (grain_lvl << 4) | (crop << 1) | adobe_bit
// cmd[0x2E..0x30] = 3-byte LE: [18:0]=quartz date, [21:19]=vignette (0..6), [22]=lens distortion (cmd[0x30] bit 6), [23]=0
__attribute__((section(".x3f_text"), minsize))
void ipc_pack(uint8_t *cmd, const uint8_t *meta, uint32_t *cs_slot) {
    uint32_t cm = meta[0x1E];
    uint32_t no_paper = neg_no_paper(cm);
    uint32_t raw_neg = neg_raw_mode(cm);
    uint32_t g = REG8(NV_GRAIN); if (g > 4u) g = 0u;
    uint32_t h = REG8(NV_HALATION); if (h > 4u) h = 0u;
    uint32_t eng = REG8(NV_ENGINE); if (eng > 1u) eng = 0u;
    uint32_t fill = REG8(NV_FILL); if (fill > 3u) fill = 0u;
    uint32_t b0 = no_paper ? raw_neg : eng;
    uint32_t fx = b0 | (uint32_t)(g != 0u) << 1 | (uint32_t)(h != 0u) << 2;
    uint32_t gl = g ? ((g - 1u) & 3u) : 0u;
    uint32_t hl = h ? ((h - 1u) & 3u) : 0u;
    cmd[5] = (uint8_t)packed_cm(cm);
    cmd[6] = (uint8_t)((meta[0x1D] & 3u) | fx << 2 | fill << 5 | no_paper << 7);
    *cs_slot = (*cs_slot & 1u) | (active_crop_mode() << 1) | (gl << 4) | (hl << 6);

    uint32_t efx = extra_fx_byte();
    uint32_t qd = (efx >> 2) & 7u;
    uint32_t vig = (efx >> 5) & 7u;
    uint32_t qword = (vig << 19) | ((nv_get_lens_dist() ^ 1u) << 22);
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
    uint32_t iso = *(const uint16_t *)(meta - 0x64u);
    uint32_t dr = roll_ring_get_dr(meta - 0xF60u, iso);
    const struct film_info *mf = film_of(cm);
    uint32_t bw_flt = (cm == 1u || cm == 2u || (mf && mf->mono)) ? iq_get_bw_filter() : 0u;
    uint32_t iq = iq_pipe_word() | ((dr & 3u) << 10) | ((bw_flt & 7u) << 12);
    cmd[0x31] = (uint8_t)(iq & 0xFFu);
    cmd[0x32] = (uint8_t)((iq >> 8) & 0xFFu);
    cmd[0x33] = afn_ext_pack_byte();
    cmd[0x34] = 0u;
    exif_snap_record(meta, cm, eng | (g << 4) | (h << 8) | (fill << 12) | (efx << 16));
}

// sync exif PixelX/YDimension (job+0x1C/+0x1E) from m5's encoded jpeg sof0 (x3f bypasses these)
static EXIF_TEXT void sync_exif_dims(uint8_t *job) {
    if (!job) return;
    const uint8_t *buf = *(const uint8_t *const *)job;
    uint32_t len = *(const uint32_t *)(job + 4);
    if (!buf || len < 16u) return;
    /* m5/dma wrote buf in cacheable SDRAM; clean+invalidate only header marker lines */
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

EXIF_TEXT int32_t jpg_save1_hook(uint8_t *job) {
    sync_exif_dims(job);
    uint32_t mode = exif_prepare(job, 1u);
    int32_t rc = stock_jpg_save1(job);
    exif_restore(mode);
    if (rc == 0) eos_notify_captured();
    return rc;
}

EXIF_TEXT int32_t jpg_save2_hook(uint8_t *job) {
    sync_exif_dims(job);
    uint32_t mode = exif_prepare(job, 0u);
    int32_t rc = stock_jpg_save2(job);
    exif_restore(mode);
    if (rc == 0) eos_notify_captured();
    return rc;
}
HOOK_CALL(M_JPG_SAVE1_SITE, jpg_save1_hook, M_JPG_SAVE1_OLD);
HOOK_CALL(M_JPG_SAVE2_SITE, jpg_save2_hook, M_JPG_SAVE2_OLD);

#define LV_TEXT __attribute__((section(".lv_text")))

static LV_TEXT __attribute__((noinline)) void fill_plane(uint8_t *p, uint32_t stride, uint32_t bw, uint32_t bh, uint8_t val) {
    if (!bw || !bh) return;
    if (bw == stride) {
        memset(p, val, bw * bh);
        return;
    }
    for (; bh; bh--, p += stride)
        memset(p, val, bw);
}

static LV_TEXT __attribute__((noinline)) void qv_bar_pair(uint8_t *p, uint32_t stride, uint32_t off2, uint32_t bw, uint32_t bh, uint8_t val) {
    fill_plane(p,        stride, bw, bh, val);
    fill_plane(p + off2, stride, bw, bh, val);
}

#define DUO_LUT_MAGIC 0x44554F31u
static volatile uint32_t duo_lut_magic;
static uint32_t duo_lut_key;
static uint32_t duo_lut[256]; /* (cb << 16) | cr */

__attribute__((section(".applet.text"), minsize))
void duo_boot_reset(void) {
    duo_lut_magic = 0u;
    duo_lut_key = 0u;
}

static inline uint32_t qv_planes_ok(const uint32_t *p) {
    return (p[0] - (SDRAM_LV_MIN + QV_Y_BYTES) <= SDRAM_LV_SPAN - QV_Y_BYTES)
        && (p[1] - (SDRAM_LV_MIN + QV_C_BYTES) <= SDRAM_LV_SPAN - QV_C_BYTES)
        && (p[2] - (SDRAM_LV_MIN + QV_C_BYTES) <= SDRAM_LV_SPAN - QV_C_BYTES);
}

static __attribute__((noinline, minsize, section(".lv_mcas"))) void duotone_apply_yuv420(
    uint32_t pal, const uint8_t *y, uint8_t *cb, uint8_t *cr) {
    uint32_t str = REG8(NV_CM_EFFECT);
    if (str > 10u) str = 0u;
    uint32_t key = (pal << 8) | str;
    if (duo_lut_magic != DUO_LUT_MAGIC || duo_lut_key != key) {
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
        duo_lut_magic = DUO_LUT_MAGIC;
    }
    duotone_yuv420_arm(y, cb, cr, duo_lut);
}

// shared quiescent 640x426 YUV420 post-pass for DuoTone chroma remap & optional QV crop matte
static LV_TEXT __attribute__((noinline)) void qv_apply_frame(
    const uint32_t *planes, uint32_t w, uint32_t h, uint32_t crop) {
    stock_qv_black(planes, w, h);
    uint32_t duo = packed_cm(stock_get_cm()) - PACKED_DUOTONE0;
    if ((!crop && duo >= 8u) || !planes || w != 640u || h != 54u) return;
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

// matte post-capture quick-preview 640x426 YUV420 frame w/ active crop mask & DuoTone toner
LV_TEXT void qv_crop_fill(const uint32_t *planes, uint32_t w, uint32_t h) {
    qv_apply_frame(planes, w, h, active_crop_mode());
}
HOOK_CALL(M_QV_CROP1_SITE, qv_crop_fill, M_QV_BLACK_OLD);
HOOK_CALL(M_QV_CROP2_SITE, qv_crop_fill, M_QV_BLACK_OLD);

// tear-free live view DuoTone 2-color chroma remap on quiescent YUV420 back-buffer before DISP flip
__attribute__((section(".lv_mcas"))) void lv_duotone_hook(const uint32_t *planes, uint32_t w, uint32_t h) {
    if (stock_lv_disp_get() == 3u) {
        stock_qv_black(planes, w, h);
        return;
    }
    qv_apply_frame(planes, w, h, 0u);
}
HOOK_CALL(M_LV_DUO1_SITE, lv_duotone_hook, M_QV_BLACK_OLD);
HOOK_CALL(M_LV_DUO2_SITE, lv_duotone_hook, M_QV_BLACK_OLD);
HOOK_CALL(M_LV_DUO3_SITE, lv_duotone_hook, M_QV_BLACK_OLD);

static LV_TEXT __attribute__((noinline)) void fill_rect_ycc(
    const struct ycc_desc *d, uint32_t x, uint32_t y, uint32_t w, uint32_t h) {
    uint32_t st = d->stride, cst = st >> 1;
    fill_plane((uint8_t *)d->y  + y * st + x,                st,  w,      h,      0x00u);
    fill_plane((uint8_t *)d->cb + (y >> 1) * cst + (x >> 1), cst, w >> 1, h >> 1, 0x80u);
    fill_plane((uint8_t *)d->cr + (y >> 1) * cst + (x >> 1), cst, w >> 1, h >> 1, 0x80u);
}

// stage-2 sharp playback & zoom resize: preserve aspect of cropped jpegs inside dst box with black bars
LV_TEXT uint32_t pb_hires_resize(const struct ycc_desc *src, uint32_t src_fmt, struct ycc_desc *dst, uint32_t dst_fmt) {
    if (!src || !dst || !src->w || !src->h || !dst->w || !dst->h)
        return stock_pb_resize(src, src_fmt, dst, dst_fmt);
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
    // skip near-matching ratios (covers 3:2 zoom buffers rounded to 32 px)
    uint32_t tx = dw > 128u ? (dw >> 4) : 8u;
    uint32_t ty = dh > 128u ? (dh >> 4) : 8u;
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

// maker note: tag 0x3D (11 B, parsed back by playback) "Film NN", tag 0x59 (15 B) the film name; NUL padded,
// as both buffers are static templates; no stock name prefixes "Film", so stock reads 0
static const char film_tag[] = "Film ";

EXIF_TEXT void mn_film(uint32_t cm, char *tag3d, char *tag59) {
    uint32_t f = cm - FILM_MODE0, tens = (f * 205u) >> 11; /* f / 10 for f < 1029 */
    memset(tag3d, 0, 11);
    memset(tag59, 0, 16);
    memcpy(tag3d, film_tag, 5);
    tag3d[5] = (char)('0' + tens);
    tag3d[6] = (char)('0' + f - 10u * tens);
    const char *s = f < dp2m_film_count ? dp2m_str_at(f) : ""; /* film labels are the first strings */
    for (uint32_t i = 0; i < 15u && s[i]; i++) tag59[i] = s[i];
}

LV_TEXT uint32_t pb_film_cm(const char *s) {
    for (uint32_t i = 0; i < 5u; i++)
        if (s[i] != film_tag[i]) return 0;
    uint32_t d0 = (uint32_t)(unsigned char)s[5] - '0';
    if (d0 >= 10u) return 0;
    uint32_t d1 = (uint32_t)(unsigned char)s[6] - '0', f = 10u * d0 + d1;
    return d1 < 10u && f < dp2m_film_count ? FILM_MODE0 + f : 0;
}

#define NV_SETTING(name, addr, max, after)                                             \
    uint32_t nv_get_##name(void) { uint32_t v = REG8(addr); return v <= (max) ? v : 0; } \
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
static inline uint32_t peakcol_byte(void) { uint32_t v = REG8(NV_PEAKCOL); return v <= 0xBFu ? v : 0u; }
static inline uint32_t peaksens_byte(void) { uint32_t v = REG8(NV_PEAKSENS); return v <= 0x7Fu ? v : 0u; }
static inline uint32_t zebralvl_byte(void) { uint32_t v = REG8(NV_ZEBRALVL); return v <= 0xBFu ? v : 0u; }
uint32_t nv_get_peakcol(void) { return peakcol_byte() & 3u; }
void nv_set_peakcol(uint32_t v) { REG8(NV_PEAKCOL) = (uint8_t)((peakcol_byte() & ~3u) | (v & 3u)); }
uint32_t nv_get_peaksens(void) { return peaksens_byte() & 3u; }
void nv_set_peaksens(uint32_t v) { REG8(NV_PEAKSENS) = (uint8_t)((peaksens_byte() & ~3u) | (v & 3u)); }
uint32_t nv_get_zebralvl(void) { uint32_t v = zebralvl_byte() & 7u; return v <= 4u ? v : 0u; }
void nv_set_zebralvl(uint32_t v) { if (v > 4u) v = 0u; REG8(NV_ZEBRALVL) = (uint8_t)((zebralvl_byte() & ~7u) | v); }
NV_SETTING(saved_crop, NV_SAVED_CROP, 1u, (void)0)
NV_SETTING(cm_effect, NV_CM_EFFECT, 10u, stock_lv_refresh())

#define APPLET_TEXT __attribute__((section(".applet.text")))
#define QS_TEXT __attribute__((section(".qs_text")))
#define CQS_TEXT __attribute__((section(".cqs_text")))
#define LV_TEXT     __attribute__((section(".lv_text")))
#define FOCUS_TEXT  __attribute__((section(".focus.text")))
#define X3F_TEXT    __attribute__((section(".x3f_text"), minsize))

static inline uint32_t exif_meta_byte(void) {
    uint32_t v = REG8(NV_EXIF_META);
    return v <= NV_EXIF_META_MAX ? v : 0u;
}

X3F_TEXT uint32_t nv_get_exif_meta(void) {
    return exif_meta_byte() & 1u;
}

X3F_TEXT void nv_set_exif_meta(uint32_t v) {
    REG8(NV_EXIF_META) = (uint8_t)((exif_meta_byte() & 0xFEu) | (v & 1u));
}

X3F_TEXT uint32_t nv_get_long_exp_nr(void) {
    return (exif_meta_byte() >> 1) & 1u;
}

#define ROLL_OPEN_MAGIC 0x524F504Eu /* "ROPN": RollingShutter skipped post-readout leaf close */
static volatile uint32_t roll_open_magic;

X3F_TEXT void shutter_boot_reset(void) {
    roll_open_magic = 0u;
    fast_shutter_boot_reset();
}

X3F_TEXT void df_nr_sync(void) {
    REG8(NV_DF_NR_STOCK) = nv_get_long_exp_nr() ? 3u : 0u;
}

X3F_TEXT void nv_set_long_exp_nr(uint32_t v) {
    REG8(NV_EXIF_META) = (uint8_t)((exif_meta_byte() & 0xFDu) | ((v & 1u) << 1));
    df_nr_sync();
}

X3F_TEXT uint32_t nv_get_lens_dist(void) {
    return (exif_meta_byte() >> 2) & 1u;
}

X3F_TEXT void nv_set_lens_dist(uint32_t v) {
    REG8(NV_EXIF_META) = (uint8_t)((exif_meta_byte() & 0xFBu) | ((v & 1u) << 2));
}

X3F_TEXT uint32_t nv_get_shutter_type(void) {
    return (exif_meta_byte() >> 3) & 1u;
}

X3F_TEXT void nv_set_shutter_type(uint32_t v) {
    REG8(NV_EXIF_META) = (uint8_t)((exif_meta_byte() & 0xF7u) | ((v & 1u) << 3));
    if (!es_fast_active()) tv_clamp_for_mech();
}

X3F_TEXT uint32_t nv_get_snap_focus(void) {
    return exif_meta_byte() >> 4;
}

X3F_TEXT void nv_set_snap_focus(uint32_t v) {
    if (v > 8u) v = 0u;
    REG8(NV_EXIF_META) = (uint8_t)((exif_meta_byte() & 0x0Fu) | (v << 4));
}

X3F_TEXT uint32_t shutter_mode_impl(void) {
    roll_open_magic = 0u;
    if (nv_get_shutter_type() == 1u && stock_flash_active() == 0u && long_exp_active_idx() == 0u)
        return 3u;
    return stock_get_shutter_mode();
}

// silent electronic shutter: skip post-readout leaf close unless flash or long exposure timer is active
X3F_TEXT uint32_t roll_close_impl(uint32_t wait_flag) {
    if (nv_get_shutter_type() == 1u && stock_flash_active() == 0u && long_exp_active_idx() == 0u) {
        roll_open_magic = ROLL_OPEN_MAGIC;
        return 0u;
    }
    roll_open_magic = 0u;
    return stock_shutter_close(wait_flag);
}

X3F_TEXT void dark_pre_close_impl(uint32_t busy) {
    if (roll_open_magic == ROLL_OPEN_MAGIC) {
        roll_open_magic = 0u;
        stock_shutter_close(1u);
    }
    stock_cap_busy_set(busy);
}

X3F_TEXT uint32_t nv_get_diffusion(void) {
    return extra_fx_byte() & 3u;
}

X3F_TEXT void nv_set_diffusion(uint32_t v) {
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0xFCu) | (v & 3u));
}

X3F_TEXT uint32_t nv_get_quartz_date(void) {
    return (extra_fx_byte() >> 2) & 7u;
}

X3F_TEXT void nv_set_quartz_date(uint32_t v) {
    if (v > 4u) v = 0u;
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0xE3u) | (v << 2));
}

X3F_TEXT uint32_t nv_get_vignette(void) {
    return (extra_fx_byte() >> 5) & 7u;
}

X3F_TEXT void nv_set_vignette(uint32_t v) {
    if (v > 6u) v = 0u;
    REG8(NV_EXTRA_FX) = (uint8_t)((extra_fx_byte() & 0x1Fu) | (v << 5));
}

// screen 61 (0x3D, Auto ISO Settings): stock hardcodes 2 rows (Lower/Upper limit) and a 2-row UP/DOWN toggle;
// extend draw loop and UP/DOWN cursor wrap to 3 rows (Lower limit, Upper limit, Min Shutter)
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0x00u, 0x2C03u, 0x2C02u); // cmp r4, #3
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA0u, 0x1E76u, 0x2E00u); // UP: subs r6, r6, #1
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA2u, 0xD500u, 0xD012u); //     bpl +2
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xA4u, 0x2602u, 0x1E76u); //     movs r6, #2 (wrap 0 -> 2)
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xC6u, 0x1C76u, 0x2E00u); // DOWN: adds r6, r6, #1
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xC8u, 0x2E03u, 0xD101u); //       cmp r6, #3
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCAu, 0xD300u, 0x80A5u); //       blo +2
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCCu, 0x2600u, 0xE7ECu); //       movs r6, #0 (wrap 2 -> 0)
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xCEu, 0x80A6u, 0x2000u); //       strh r6, [r4, #4]
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xD0u, 0xE7EAu, 0x80A0u); //       b draw_screen61
HOOK_HALF(M_ISO_AUTO_SCR_BASE + 0xD2u, 0x46C0u, 0xE7E9u); //       nop

uint32_t nv_get_none(void) { return 0; }
void nv_set_none(uint32_t v) { (void)v; }

static uint32_t paper_cls(void) {
    const struct film_info *f = film_of(stock_get_cm());
    return f ? f->paper_cls : 0;
}

uint32_t paper_auto_off(void) {
    const struct film_info *f = film_of(stock_get_cm());
    if (!f || f->paper_cls - 1u >= 4u) return 0u;
    return 1u + ((uint32_t)(f->paper_cls - 1u) << 3) + (f->auto_paper & 7u);
}

#define QS_SLOT_MAGIC 0x5153534Cu /* "QSSL" */
#define QS_COPY_MAGIC 0x51534350u /* "QSCP" */
static volatile uint32_t qs_slots_magic;
static volatile uint32_t qs_copy_magic;
static uint32_t qs_copy_ready;
static volatile uint32_t cqs_ext_magic;
static struct menu_row qs_slots_ram[16][DP2M_QS_SLOT_LEN];
static struct menu_row qs_copy_ram[DP2M_QS_COPY_COUNT][DP2M_QS_COPY_MAX_ROWS];
static struct menu_row cqs_ext_rows[2][5];
_Static_assert(DP2M_QS_COPY_COUNT <= 32u, "qs_copy_ready bitmask overflow");

/* QS 4-bank & live-preview auto-hide state (in .bss, guarded by 32-bit magic for dirty cold boot) */
#define QS_IDLE_MS  1800u
#define QS_UI_MAGIC 0x51535532u /* "QSU2" */
static struct {
    volatile uint32_t magic;
    volatile uint8_t overview;
    volatile uint8_t hidden;
    uint8_t hud_active;
    volatile uint8_t restore_armed;
    volatile uint32_t hide_ms;
    uint8_t bank;
    uint8_t slot[4];
} qs_ui;

static inline void qs_ui_reset_state(void) {
    qs_ui.overview = 1u;
    qs_ui.hidden = 0u;
    qs_ui.hud_active = 0u;
    qs_ui.restore_armed = 0u;
    qs_ui.hide_ms = 0u;
    qs_ui.bank = 0u;
    qs_ui.slot[0] = qs_ui.slot[1] = qs_ui.slot[2] = qs_ui.slot[3] = 0u;
    qs_ui.magic = QS_UI_MAGIC;
}

static __attribute__((noinline)) void qs_ui_ensure(void) {
    if (qs_ui.magic != QS_UI_MAGIC) qs_ui_reset_state();
}

LV_TEXT uint32_t qs_slot_valid(uint32_t v) {
    for (uint32_t i = 0; i + 1u < DP2M_QS_SLOT_LEN; i++)
        if (m_qs_slot_tmpl[i].value == v) return 1u;
    return 0u;
}

// migrate v2.0 custom qs ids (0x2f0..0x2fa -> 0x320..0x32a) and replace unknown/corrupt slots with stock defaults
FOCUS_TEXT void qs_sanitize_nv(uint8_t *nv_base) {
    volatile uint32_t *slots = (volatile uint32_t *)(nv_base + NV_QS_SLOTS_OFF);
    const uint32_t *def = (const uint32_t *)ROM_QS_SLOTS;
    for (uint32_t k = 0; k < 8u; k++) {
        uint32_t v = slots[k];
        if (v >= 0x2F0u && v <= 0x2FAu) v += 0x30u;
        if (!qs_slot_valid(v)) v = def[k];
        slots[k] = v;
    }
    if (nv_base[0x08u] > 0xBFu)
        nv_base[0x08u] = 0u;
    uint32_t ps = nv_base[0x0Du];
    if (ps > 0x7Fu) {
        nv_base[0x0Du] = 0u;
    } else if (((ps >> 2) & 7u) > 4u) {
        nv_base[0x0Du] = (uint8_t)(ps & 0x63u);
    }
    uint32_t zl = nv_base[0x0Eu];
    if (zl > 0xBFu) {
        nv_base[0x0Eu] = 0u;
    } else if ((zl & 7u) > 4u) {
        nv_base[0x0Eu] = (uint8_t)(zl & 0xF8u);
    }
    if (nv_base[0x12u] > NV_EXIF_META_MAX)
        nv_base[0x12u] = 0u;
    uint32_t efx = nv_base[0x13u];
    if (efx > NV_EXTRA_FX_MAX) {
        nv_base[0x13u] = 0u;
    } else if (((efx >> 2) & 7u) > 4u) {
        nv_base[0x13u] = (uint8_t)(efx & 0xE3u);
    }
}

#define AEL_ST_MAGIC 0x41455331u /* "AES1" */
static struct {
    uint32_t magic;
    uint8_t held;
    uint8_t dialed;
    uint8_t toast_on;
    uint8_t toast_lang;
    uint32_t toast_ms;
    char toast_buf[52];
} ael_st;

#define CM_CACHE_MAGIC 0x434D4331u /* "CMC1" */
static struct {
    uint32_t magic;
    uint32_t lo;
    uint32_t hi;
    uint32_t cur;
    struct menu_row rows[64];
} cm_cache;

static inline void ael_st_ready(void) {
    if (ael_st.magic != AEL_ST_MAGIC) {
        memset(&ael_st, 0, sizeof ael_st);
        ael_st.magic = AEL_ST_MAGIC;
    }
}

LV_TEXT void qs_slots_reset(void) {
    qs_slots_magic = 0;
    qs_copy_magic = 0;
    cqs_ext_magic = 0;
    cm_cache.magic = 0;
    memset(&ael_st, 0, sizeof ael_st);
    exif_reset();
    qs_ui_reset_state();
    qs_sanitize_nv((uint8_t *)M_NV_BLOCK);
}

static __attribute__((section(".exif_text"), noinline, minsize)) const struct menu_row *cm_filtered_table(void) {
    uint32_t lo, hi;
    cm_mask_get(&lo, &hi);
    if (lo == 0xFFFFFFFFu && hi == 0xFFFFFFFFu) return m_9;
    uint32_t cur = stock_get_cm();
    if (cm_cache.magic == CM_CACHE_MAGIC && cm_cache.lo == lo && cm_cache.hi == hi && cm_cache.cur == cur)
        return cm_cache.rows;
    uint32_t out = 0u;
    for (uint32_t i = 0u; i < 63u && (m_9[i].id || m_9[i].flags || m_9[i].sid); i++) {
        uint32_t en = i < 32u ? ((lo >> i) & 1u) : ((hi >> (i - 32u)) & 1u);
        if (en || m_9[i].value == 3u || m_9[i].value == cur)
            cm_cache.rows[out++] = m_9[i];
    }
    memset(&cm_cache.rows[out], 0, sizeof cm_cache.rows[out]);
    cm_cache.lo = lo;
    cm_cache.hi = hi;
    cm_cache.cur = cur;
    cm_cache.magic = CM_CACHE_MAGIC;
    return cm_cache.rows;
}

static LV_TEXT const struct menu_row *qs_slot_table(uint32_t k) {
    if (qs_slots_magic != QS_SLOT_MAGIC) {
        for (uint32_t s = 0; s < 16u; s++) {
            uint32_t (*g)(void) = s < 8u ? (uint32_t (*)(void))dp2m_qs_slot_gs[s][0] : qs_ext_get_fn[s - 8u];
            void (*st)(uint32_t) = s < 8u ? (void (*)(uint32_t))dp2m_qs_slot_gs[s][1] : qs_ext_set_fn[s - 8u];
            memcpy(qs_slots_ram[s], m_qs_slot_tmpl, sizeof qs_slots_ram[s]);
            for (uint32_t i = 0; i + 1u < DP2M_QS_SLOT_LEN; i++) {
                qs_slots_ram[s][i].get = g;
                qs_slots_ram[s][i].set = st;
            }
        }
        qs_slots_magic = QS_SLOT_MAGIC;
    }
    return qs_slots_ram[k];
}

static EXIF_NOINL const struct menu_row *qs_copy_table(uint32_t id) {
    if (qs_copy_magic != QS_COPY_MAGIC) {
        qs_copy_ready = 0u;
        qs_copy_magic = QS_COPY_MAGIC;
    }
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

const struct menu_row *menu_lookup(uint32_t id) {
    if (id == 0x09u) return cm_filtered_table();
    if (id >= 0x2F0u && id <= 0x2FAu) id += 0x30u;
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

const char *dp2m_str(uint32_t sid, uint32_t lang) {
    (void)lang;
#ifdef M_AF_LIMIT_UNLOCK
    if (sid == 658u) return M_AF_MFD_STR; // model mfd (stock shares dp3m 0.226m/0.741ft)
#endif
    if (sid == SID_PAPER_TITLE) sid += paper_cls();
    else if (sid == SID_PAPER_AUTO) sid += paper_auto_off();
    uint32_t i = sid - DP2M_SID0;
    return i < dp2m_string_count ? dp2m_str_at(i) : 0;
}

// ael screenshot (menu 0xca): stock 0xa004a7f6 omits "I:\" (hits read-only nand A:) and leaks fd on error
__attribute__((section(".focus.text"), minsize))
void ael_screenshot(void) {
    struct { uint16_t y; uint8_t m, d, H, M, S, wday; } t;
    stock_rtc_get(&t);
    uint32_t y = t.y < 10000u ? t.y : 0u;
    uint32_t c = (y * 5243u) >> 19; /* y / 100 for y < 10000 */
    uint8_t vals[7] = { (uint8_t)c, (uint8_t)(y - 100u * c), t.m, t.d, t.H, t.M, t.S };
    static const char sep[7] = { '\\', 0, '-', '-', '_', '_', '_' };
    char path[32], *p = path;
    *p++ = 'I'; *p++ = ':';
    for (uint32_t i = 0; i < 7u; i++) {
        if (sep[i]) *p++ = sep[i];
        uint32_t v = vals[i] < 100u ? vals[i] : 0u;
        uint32_t d = (v * 205u) >> 11; /* v / 10 for v < 100 */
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

// LV info icon: films show their own label (osd_map)
__attribute__((section(".lv_mcas"))) uint32_t osd_cm(void) {
    return osd_map(stock_get_cm());
}
HOOK_CALL(M_OSD_CM_SITE, osd_cm, M_GET_CM_OLD);

// film page inserted as menu page 2: shoot 0..4, playback 5..6, setup 7..10
__attribute__((section(".lv_mcas"))) uint32_t page_group(uint32_t page) {
    return page < 5u ? 0u : page < 7u ? 1u : 2u;
}
HOOK_CALL(M_MENU_UI_BASE + 0x000u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x028u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x0E8u, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x1AAu, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x1ECu, page_group, M_PAGE_GROUP_OLD);
HOOK_CALL(M_MENU_UI_BASE + 0x3CCu, page_group, M_PAGE_GROUP_OLD);

// page lists 0x0E 0x0F FILM 0x10..0x17: menu entry copies the template at state + 0x14 over
// the live list at + 0x3C, so both change and the copy grows to 11 pages (template slot 10 held factory page 0x18)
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

// page stepping wraps at index 10, tab strip draws 11 tabs 52 px apart
HOOK_HALF(M_MENU_UI_BASE + 0x56Eu, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x584u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x600u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x618u, 0x210A, 0x2109);
HOOK_HALF(M_MENU_UI_BASE + 0x338u, 0x2D0B, 0x2D0A);
HOOK_HALF(M_MENU_UI_BASE + 0x32Eu, 0x3034, 0x3038);

// playback mode (expo 8) pins the menu to the playback pages, now 5..6
HOOK_HALF(M_MENU_UI_BASE + 0x6EAu, 0x2805, 0x2804);
HOOK_HALF(M_MENU_UI_BASE + 0x6EEu, 0x2806, 0x2805);
HOOK_HALF(M_MENU_UI_BASE + 0x6F2u, 0x2005, 0x2004);
HOOK_HALF(M_MENU_UI_BASE + 0x702u, 0x2805, 0x2804);
HOOK_HALF(M_MENU_UI_BASE + 0x706u, 0x2806, 0x2805);

// tab geometry: first tab {x,y,w,h}, group headers & group icons for 5/2/4 pages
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

#define MCAS_TEXT __attribute__((section(".lv_mcas")))

static const uint8_t qs_slot_to_k[4] __attribute__((section(".qsmenu.tbl"))) = { 3u, 1u, 2u, 0u }; /* Up, Left, Right, Down */
static const uint8_t qs_accent[4] __attribute__((section(".qsmenu.tbl"))) = { 0x27u, 0x33u, 0x34u, 0x2Bu }; /* Blue, Orange, Green, Red */

static QS_TEXT uint32_t qs_slot_get_raw(uint32_t bank, uint32_t slot) {
    if (bank > 3u || slot > 3u) return 0u;
    uint32_t k = bank * 4u + qs_slot_to_k[slot];
    return k < 8u ? ((uint32_t (*)(void))dp2m_qs_slot_gs[k][0])() : qs_ext_get(k - 8u);
}

static QS_TEXT uint32_t qs_slot_menu_id(uint32_t bank, uint32_t slot) {
    return qs_slot_get_raw(bank, slot) & ~MENU_QS_COPY;
}

static QS_TEXT uint32_t qs_is_preview_item(uint32_t id) {
    return id == 0x06u || id == 0x09u || id == 0x0Au || id == 0x0Bu ||
           id == 0x0Cu || id == M_MENU_GRID || id == MENU_PAPER || id == MENU_CM_EFFECT;
}

static QS_TEXT const struct icon *qs_slot_icon(uint32_t bank, uint32_t slot) {
    if (bank > 3u || slot > 3u) return 0;
    const struct menu_row *r = qs_slot_table(bank * 4u + qs_slot_to_k[slot]);
    if (!r) return 0;
    int32_t idx = stock_menu_cur_idx(r);
    if (idx < 0 || !r[idx].id) return 0;
    return stock_icon(r[idx].flags & 0xFFFFu);
}

static QS_TEXT const struct icon *qs_bank_icon(uint32_t bank) {
    return stock_icon(ICON_LABEL_MODE + (SID_QS1 - DP2M_SID0) + (bank & 3u));
}

static CQS_TEXT void qs_draw_slot_icon(uint32_t bank, uint32_t slot) {
    const struct icon *ic = qs_slot_icon(bank, slot);
    if (ic) stock_osd_blit(ic->data, 12, 439, ic->w, ic->h, 0xC8u, 0xB9u, 1u, 1u);
}

static uint32_t cm_effect_to_pos(uint32_t v) {
    return v <= 5u ? 5u + v : v <= 10u ? 10u - v : 5u;
}

static uint32_t pos_to_cm_effect(uint32_t pos) {
    return pos >= 5u ? pos - 5u : 10u - pos;
}

// 11-step (-1.0..±0.0..+1.0) slider ticks, pointer icon 0x95 & value text shared by Picture Settings & QS
static void draw_effect_slider(
    int32_t x0, int32_t y_bot, uint32_t cur, uint32_t orig, uint32_t mark_col, uint16_t vx, uint16_t vy) {
    static const char vals[] = "-1.0-0.8-0.6-0.4-0.2$0.0+0.2+0.4+0.6+0.8+1.0";
    for (uint32_t i = 0; i <= 10u; i++) {
        uint32_t th = (i == 5u) ? 26u : 18u;
        uint16_t t[4] = { (uint16_t)(x0 + (int32_t)(i * 18u)), (uint16_t)(y_bot - (int32_t)th), 4u, (uint16_t)th };
        uint32_t c = (i == orig) ? mark_col : 0xC8u;
        stock_osd_rect(t, c, c, 0u);
    }
    const struct icon *pt = stock_icon(0x95u);
    if (pt) {
        int32_t py = y_bot - ((cur == 5u) ? 26 : 18) - (int32_t)pt->h - 2;
        stock_osd_blit(pt->data, x0 - 5 + (int32_t)(cur * 18u), py, pt->w, pt->h, 0xC8u, 0xB9u, 1u, 1u);
    }
    uint16_t vr[4] = { vx, vy, 70u, 40u };
    stock_text(0u, vals + cur * 4u, 4, 40u, 3u, 1u, 1u, vr, 0x1004u, 1u);
}

static CQS_TEXT void qs_draw_tab_lines(uint32_t bank) {
    static const uint8_t hi[4]  __attribute__((section(".qsmenu.tbl"))) = { 0x27u, 0x33u, 0x35u, 0x2Bu };
    static const uint8_t lo[4]  __attribute__((section(".qsmenu.tbl"))) = { 0x26u, 0x32u, 0x34u, 0x2Au };
    static const uint8_t dhi[4] __attribute__((section(".qsmenu.tbl"))) = { 0x25u, 0x31u, 0x34u, 0x29u };
    static const uint8_t dlo[4] __attribute__((section(".qsmenu.tbl"))) = { 0x24u, 0x30u, 0x02u, 0x28u };
    for (uint32_t i = 0; i < 4u; i++) {
        uint32_t act = (i == bank);
        uint32_t c0 = act ? hi[i] : dhi[i];
        uint32_t c1 = act ? lo[i] : dlo[i];
        uint16_t r0[4] = { (uint16_t)(i * 160u), 428u, 160u, 2u };
        uint16_t r1[4] = { (uint16_t)(i * 160u), 430u, 160u, 2u };
        stock_osd_rect(r0, c0, c0, 0u);
        stock_osd_rect(r1, c1, c1, 0u);
    }
}

static CQS_TEXT void qs_draw_effect_slider(uint32_t bank, uint32_t slot) {
    stock_qs_draw_bar_bg(0u, 0u);
    if (qs_ui.overview) qs_draw_tab_lines(bank & 3u);
    qs_draw_slot_icon(bank, slot);
    uint32_t pos = cm_effect_to_pos(REG8(NV_CM_EFFECT));
    draw_effect_slider(210, 470, pos, pos, qs_accent[bank & 3u], 424u, 434u);
}

// borderless right-edge 4-slot d-pad guide beside live view (x=550..639, y=92..332)
static CQS_TEXT void qs_draw_dpad_bar(uint32_t bank, uint32_t slot) {
    uint32_t accent = qs_accent[bank & 3u];
    for (uint32_t i = 0; i < 4u; i++) {
        int32_t y0 = (int32_t)(92u + i * 62u);
        uint32_t act = (i == slot);
        uint32_t fg = act ? 0xC8u : 0xA8u;
        uint32_t bg = act ? 0xB9u : 0x99u;
        const struct icon *ar = stock_icon(REG32(M_QS_STATE + 0x9Cu + i * 4u) & 0xFFFFu);
        if (ar) {
            int32_t ax = 558 + (int32_t)((20u - ar->w) >> 1);
            int32_t ay = y0 + (int32_t)((54u - ar->h) >> 1);
            stock_osd_blit(ar->data, ax, ay, ar->w, ar->h, fg, bg, 1u, 1u);
        }
        const struct icon *ic = qs_slot_icon(bank, i);
        if (ic) {
            int32_t iy = y0 + (int32_t)((54u - ic->h) >> 1);
            stock_osd_blit(ic->data, 584, iy, ic->w, ic->h, fg, bg, 1u, 1u);
        }
        if (act) {
            uint16_t bar[4] = { 634u, (uint16_t)y0, 6u, 54u };
            stock_osd_rect(bar, accent, accent, 0u);
        }
    }
}

static CQS_TEXT void qs_draw_mini_cross(uint32_t bank, uint32_t slot) {
    static const uint16_t pos[4][2] = {
        { 604, 438 }, { 594, 448 }, { 614, 448 }, { 604, 458 },
    };
    uint32_t accent = qs_accent[bank & 3u];
    for (uint32_t i = 0; i < 4u; i++) {
        uint16_t b[4] = { (uint16_t)(pos[i][0] - 1u), (uint16_t)(pos[i][1] - 1u), 10u, 10u };
        uint16_t r[4] = { pos[i][0], pos[i][1], 8u, 8u };
        stock_osd_rect(b, 0xC8u, 0xC8u, 0u);
        uint32_t fill = (i == slot) ? accent : 0xB9u;
        stock_osd_rect(r, fill, fill, 0u);
    }
}

// 4-bank slot lookup: explicit page != 0 honors direct calls (tests); Screen 0x1A keeps page == 0 and routes via qs_ui.bank
CQS_TEXT const struct menu_row *qs_slot_rows_hook(uint32_t page, uint32_t slot) {
    uint32_t bank = page ? page : (qs_ui.magic == QS_UI_MAGIC ? (uint32_t)(qs_ui.bank & 3u) : 0u);
    if (bank > 3u || slot > 3u) return 0;
    return stock_get_menu_table(qs_slot_get_raw(bank, slot) & 0xFFFFu);
}
HOOK_HALF(M_QS_SLOT_ROWS, 0xB510u, 0x0002u);
HOOK_BL(M_QS_SLOT_ROWS + 2u, qs_slot_rows_hook, 0x2000B510u);
HOOK_HALF(M_QS_SLOT_ROWS + 6u, 0xBD10u, 0x2A00u);

// center D-pad cross icon table lookup in Screen 0x1A -> active bank's slot table
CQS_TEXT const struct menu_row *qs_center_cfg_table(uint32_t cfg_id) {
    uint32_t k = cfg_id - M_MENU_QS_SLOT0;
    if (k < 4u && qs_ui.magic == QS_UI_MAGIC) k += (uint32_t)(qs_ui.bank & 3u) * 4u;
    return k < 16u ? qs_slot_table(k) : stock_get_menu_table(cfg_id);
}
HOOK_CALL(M_QS_CENTER_CFG_HOOK, qs_center_cfg_table, M_MENU_GET_OLD);

// 4-bank tab bar (QS1 Blue | QS2 Orange | QS3 Green | QS4 Red) replacing stock 2-tab bar
CQS_TEXT void qs_draw_page_tabs_hook(void) {
    uint32_t bank = qs_ui.magic == QS_UI_MAGIC ? (uint32_t)(qs_ui.bank & 3u) : 0u;
    stock_osd_rect((const uint16_t *)(M_QS_STATE + 0x0Cu), 0x15u, 0x15u, 0u);
    stock_osd_rect((const uint16_t *)(M_QS_STATE + 0x14u), 0x0Fu, 0x0Fu, 0u);
    qs_draw_tab_lines(bank);
    for (uint32_t i = 0; i < 4u; i++) {
        uint32_t act = (i == bank);
        const struct icon *ic = qs_bank_icon(i);
        if (ic) {
            int32_t ix = (int32_t)(i * 160u) + (int32_t)((160u - ic->w) >> 1);
            int32_t iy = 391 + (int32_t)((35u - ic->h) >> 1);
            stock_osd_blit(ic->data, ix, iy, ic->w, ic->h, act ? 0xC8u : 0xA8u, act ? 0xB9u : 0x99u, 1u, 1u);
        }
    }
}
HOOK_CALL(M_QS_TABS_HOOK, qs_draw_page_tabs_hook, M_QS_TABS_EXPECT);

APPLET_TEXT void qs_idle_poll(void) {
    if (qs_ui.magic != QS_UI_MAGIC || !qs_ui.restore_armed) return;
    if (!qs_ui.hidden) {
        qs_ui.restore_armed = 0u;
        return;
    }
    if ((uint32_t)(app_get_ms() - qs_ui.hide_ms) >= QS_IDLE_MS) {
        qs_ui.restore_armed = 0u;
        qs_ui.overview = 1u;
        stock_screen_post(4u, 2u);
    }
}

QS_TEXT void qs_key_hook(uint32_t key) {
    qs_ui_ensure();
    uint32_t bank = qs_ui.bank & 3u;
    if (key == 9u) {
        qs_ui.slot[bank] = (uint8_t)REG16(M_QS_STATE + 8u);
        bank = (bank + 1u) & 3u;
        qs_ui.bank = (uint8_t)bank;
        REG16(M_QS_STATE + 4u) = 1u; /* stock bics 1, page -> stores 0 */
        REG16(M_QS_STATE + 6u) = 0u;
        REG16(M_QS_STATE + 8u) = qs_ui.slot[bank];
        qs_ui.restore_armed = 0u;
        qs_ui.overview = 1u;
        stock_qs_key_handler(9u);
        return;
    }
    REG16(M_QS_STATE + 4u) = 0u;
    if (key == 0x20u || key == 0x40u) {
        uint32_t slot = REG16(M_QS_STATE + 8u);
        if (qs_is_preview_item(qs_slot_menu_id(bank, slot))) {
            qs_ui.hide_ms = app_get_ms();
            qs_ui.overview = 0u;
            qs_ui.restore_armed = 1u;
        } else {
            qs_ui.restore_armed = 0u;
            qs_ui.overview = 1u;
        }
    } else if (key >= 2u && key <= 5u) {
        qs_ui.restore_armed = 0u;
        qs_ui.overview = 1u;
    }
    stock_qs_key_handler(key);
    qs_ui.slot[bank] = (uint8_t)REG16(M_QS_STATE + 8u);
}
HOOK_CALL(M_QS_KEY_HOOK, qs_key_hook, M_QS_KEY_EXPECT);

APPLET_TEXT void qs_close_hook(uint32_t arg) {
    qs_ui_ensure();
    qs_ui.restore_armed = 0u;
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    qs_ui.hidden = 0u;
    qs_ui.overview = 1u;
    stock_qs_close_sub(arg);
}
HOOK_CALL(M_QS_CLOSE_HOOK, qs_close_hook, M_QS_CLOSE_EXPECT);

QS_TEXT void qs_draw_open(void) {
    qs_ui_ensure();
    qs_ui.restore_armed = 0u;
    qs_ui.overview = 1u;
    qs_ui.hidden = 0u;
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    uint32_t bank = qs_ui.bank & 3u;
    REG16(M_QS_STATE + 4u) = 0u;
    REG16(M_QS_STATE + 8u) = qs_ui.slot[bank];
    stock_qs_draw();
    if (qs_slot_menu_id(bank, qs_ui.slot[bank]) == MENU_CM_EFFECT) qs_draw_effect_slider(bank, qs_ui.slot[bank]);
}
HOOK_CALL(M_QS_DRAW_OPEN_HOOK, qs_draw_open, M_QS_DRAW_EXPECT);

QS_TEXT void qs_draw_hook(void) {
    qs_ui_ensure();
    uint32_t bank = qs_ui.bank & 3u;
    REG16(M_QS_STATE + 4u) = 0u;
    uint32_t slot = REG16(M_QS_STATE + 8u);
    qs_ui.slot[bank] = (uint8_t)slot;
    uint32_t id = qs_slot_menu_id(bank, slot);
    if (!qs_ui.overview && qs_is_preview_item(id)) {
        uint8_t hkey = (uint8_t)(0x80u | (bank << 2) | (slot & 3u));
        if (qs_ui.hidden != hkey) {
            stock_osd_clear();
            qs_draw_dpad_bar(bank, slot);
            qs_ui.hidden = hkey;
        }
        stock_menu_refresh_flags();
        if (id == MENU_CM_EFFECT) {
            qs_draw_effect_slider(bank, slot);
        } else {
            stock_qs_draw_bottom();
            if (id < 0x0Au || id > 0x0Cu) qs_draw_slot_icon(bank, slot);
        }
        qs_draw_mini_cross(bank, slot);
        if (id == M_MENU_GRID) {
            hud_qs_preview();
            qs_ui.hud_active = 1u;
        } else if (qs_ui.hud_active) {
            hud_qs_clear();
            qs_ui.hud_active = 0u;
        }
        return;
    }
    if (qs_ui.hidden) {
        stock_osd_clear();
        qs_ui.hidden = 0u;
    }
    if (qs_ui.hud_active) {
        hud_qs_clear();
        qs_ui.hud_active = 0u;
    }
    stock_qs_draw();
    if (id == MENU_CM_EFFECT) qs_draw_effect_slider(bank, slot);
}
HOOK_CALL(M_QS_DRAW_HOOK, qs_draw_hook, M_QS_DRAW_EXPECT);

// custom QS (Screen 0x44): extend bank selector from QS1..QS2 to QS1..QS4
CQS_TEXT const struct menu_row *cqs_page_table_hook(uint32_t id) {
    (void)id;
    uint32_t bank = REG8(M_CQS_STATE + 1u) & 3u;
    if (bank < 2u) return stock_get_menu_table((M_MENU_QS_SLOT0 - 2u) + bank);
    if (cqs_ext_magic != QS_SLOT_MAGIC) {
        const struct menu_row *base = stock_get_menu_table(M_MENU_QS_SLOT0 - 2u);
        for (uint32_t b = 0; b < 2u; b++) {
            memcpy(cqs_ext_rows[b], base, sizeof cqs_ext_rows[b]);
            for (uint32_t s = 0; s < 4u; s++)
                cqs_ext_rows[b][s].id = MENU_QS3_SLOT0 + b * 4u + qs_slot_to_k[s];
        }
        cqs_ext_magic = QS_SLOT_MAGIC;
    }
    return cqs_ext_rows[bank - 2u];
}
HOOK_CALL(M_CQS_DRAW_TBL_HOOK, cqs_page_table_hook, M_MENU_GET_OLD);
HOOK_CALL(M_CQS_KEY_TBL_HOOK, cqs_page_table_hook, M_MENU_GET_OLD);

CQS_TEXT const struct icon *cqs_bank_icon_hook(uint32_t id) {
    (void)id;
    return qs_bank_icon(REG8(M_CQS_STATE + 1u));
}
HOOK_CALL(M_CQS_ICON_HOOK, cqs_bank_icon_hook, M_ICON_OLD);

CQS_TEXT void cqs_key_hook(uint32_t key) {
    if (REG8(M_CQS_STATE) == 0u && REG16(M_CQS_STATE + 4u) == 0u) {
        uint32_t bank = REG8(M_CQS_STATE + 1u) & 3u;
        if (key == 4u || key == 0x20u) {
            REG8(M_CQS_STATE + 1u) = (uint8_t)((bank + 3u) & 3u);
            REG16(M_CQS_STATE + 2u) = 1u;
            stock_cqs_draw();
            return;
        }
        if (key == 5u || key == 0x40u) {
            REG8(M_CQS_STATE + 1u) = (uint8_t)((bank + 1u) & 3u);
            REG16(M_CQS_STATE + 2u) = 1u;
            stock_cqs_draw();
            return;
        }
    }
    stock_cqs_key(key);
}
HOOK_CALL(M_CQS_KEY_HOOK, cqs_key_hook, M_CQS_KEY_EXPECT);

// picture settings (Screen 0x43): extend panel height 192 -> 248 and append Row 3 (Color Effect -5..+5)
static struct {
    uint8_t orig;
    uint8_t cur;
} pic_eff;

HOOK_HALF(M_PIC_BG_RECT + 6u, 248u, 192u);

static __attribute__((section(".applet.text"), minsize, noinline)) void pic_eff_sync(void) {
    uint8_t p = (uint8_t)cm_effect_to_pos(REG8(NV_CM_EFFECT));
    pic_eff.orig = p;
    pic_eff.cur = p;
}

__attribute__((section(".applet.text"), minsize)) void pic_open_hook(void) {
    stock_pic_open();
    if (REG32(M_PIC_STATE + 4u) > 3u) REG32(M_PIC_STATE + 4u) = 0u;
    pic_eff_sync();
}
HOOK_CALL(M_PIC_BASE + 0x18Eu, pic_open_hook, M_PIC_BASE + 0x1A4u);

void pic_draw_hook(void) {
    if (pic_eff.cur > 10u || pic_eff.orig > 10u) pic_eff_sync();
    uint16_t box[4] = { 12u, 298u, 289u, 56u };
    if (REG32(M_PIC_STATE + 4u) == 3u)
        stock_osd_focus_box(box, 4u);
    else
        stock_osd_rect(box, 0x16u, 0x16u, 0u);
    uint16_t tr[4] = { 36u, 306u, 208u, 40u };
    stock_text(0u, "Color Effect", 12, 40u, 5u, 0u, 1u, tr, 0x21u, 0u);
    const struct icon *ic = stock_icon(0x9Bu);
    if (ic) {
        int32_t ix = 247 + ((32 - (int32_t)ic->w) >> 1);
        int32_t iy = 310 + ((32 - (int32_t)ic->h) >> 1);
        stock_osd_blit(ic->data, ix, iy, ic->w, ic->h, 0xC8u, 0xB9u, 1u, 1u);
    }
    draw_effect_slider(331, 340, pic_eff.cur, pic_eff.orig, 0x2Au, 536u, 307u);
    stock_osd_commit();
}
HOOK_CALL(M_PIC_BASE + 0x54u, pic_draw_hook, M_OSD_COMMIT_OLD);

void pic_key_hook(uint32_t key) {
    if (pic_eff.cur > 10u || pic_eff.orig > 10u) pic_eff_sync();
    uint32_t row = REG32(M_PIC_STATE + 4u);
    if (key == 2u) {
        REG32(M_PIC_STATE + 4u) = row ? row - 1u : 3u;
        stock_pic_draw();
        return;
    }
    if (key == 3u) {
        REG32(M_PIC_STATE + 4u) = row < 3u ? row + 1u : 0u;
        stock_pic_draw();
        return;
    }
    if (row == 3u && (key == 4u || key == 0x20u)) {
        if (pic_eff.cur > 0u) {
            pic_eff.cur--;
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.cur));
            stock_pic_draw();
        }
        return;
    }
    if (row == 3u && (key == 5u || key == 0x40u)) {
        if (pic_eff.cur < 10u) {
            pic_eff.cur++;
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.cur));
            stock_pic_draw();
        }
        return;
    }
    if (key == 1u) {
        if (pic_eff.cur != pic_eff.orig) {
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.cur));
            pic_eff.orig = pic_eff.cur;
        }
    } else if (key == 6u || key == 9u || key == 0xAu || key == 0xCu) {
        if (pic_eff.cur != pic_eff.orig) {
            pic_eff.cur = pic_eff.orig;
            nv_set_cm_effect(pos_to_cm_effect(pic_eff.orig));
        }
    }
    stock_pic_key(key);
}
HOOK_CALL(M_PIC_BASE + 0x176u, pic_key_hook, M_PIC_BASE + 0x5Au);

#ifdef M_AF_LIMIT_UNLOCK
// adjustable af limit (screen 0x1c): wire menu 0x39 row 1 extra to stock screen 0x1c poster
// and hook get_af_near_limit / get_af_far_limit to return clamped nv+0x96 / nv+0x98 when active
#define AF_NEAR_MAX (-40) // infinity-side cap for near limit (preserves near < far <= 0; dp1m 2m=-42, dp2m 2m=-80)

HOOK_WORD(M_AF_LIMIT_ROW_EXTRA, M_AF_LIMIT_POSTER, 0x00000000u);

static MCAS_TEXT int32_t af_clamp(int32_t v, int32_t lo, int32_t hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

static MCAS_TEXT void af_custom_bounds(int32_t *near_out, int32_t *far_out) {
    int32_t a = af_clamp(stock_get_custom_near(), M_AF_MFD_PULSE, 0);
    int32_t b = af_clamp(stock_get_custom_far(),  M_AF_MFD_PULSE, 0);
    int32_t lo = a < b ? a : b;
    int32_t hi = a < b ? b : a;
    lo = af_clamp(lo, M_AF_MFD_PULSE, AF_NEAR_MAX);
    hi = af_clamp(hi, lo + 1, 0);
    *near_out = lo;
    *far_out = hi;
}

#ifndef DP2M_BOOT_TRACE
MCAS_TEXT
#endif
int32_t af_near_limit_impl(void) {
    boot_mark(1u);
    if (stock_get_focus_mode() != 1u) return M_AF_MFD_PULSE;
    int32_t near, far;
    af_custom_bounds(&near, &far);
    return near;
}

MCAS_TEXT int32_t af_far_limit_impl(void) {
    if (stock_get_focus_mode() != 1u) return 0;
    int32_t near, far;
    af_custom_bounds(&near, &far);
    return far;
}
#endif

// AEL "Custom" button remap (menu 0x23 value 3 -> Screen 0x28):
// - Tap AEL on Live View: toggle assigned binary shooting setting (ael_tap)
// - Hold AEL + Rear Dial on Live View: step assigned multi-choice QS/shooting setting (ael_hold)
// Both actions show a 1.4 s OSD0 status pill in the empty top-center band (x=128..512, y=44..76),
// repainted before every LV OSD commit so (4,0)/(4,2)/(4,3) widget refreshes never erase it.
static const uint16_t ael_toast_box[4] = { 128u, 44u, 384u, 32u };
static const uint16_t ael_toast_in[4]  = { 130u, 46u, 380u, 28u };
static const uint16_t ael_toast_txt[4] = { 136u, 46u, 368u, 28u };

static CQS_TEXT void ael_draw_toast(void) {
    stock_osd_rect(ael_toast_box, 0x27u, 0x27u, 0u);
    stock_osd_rect(ael_toast_in, 0x16u, 0x16u, 0u);
    stock_text(ael_st.toast_lang, ael_st.toast_buf, -1, 24u, 5u, 0u, 1u, ael_toast_txt, 0x22u, 0u);
}

static inline uint32_t ael_phys_held(void) {
    return ((REG32(M_KEY0) >> 16) & 3u) != 0u;
}

static CQS_TEXT const char *ael_item_name(uint32_t list_menu, uint32_t id, uint32_t lang) {
    const struct menu_row *t = menu_lookup(list_menu);
    if (!t) return 0;
    for (uint32_t i = 0u; t[i].id || t[i].flags || t[i].sid || t[i].get || t[i].set; i++)
        if (t[i].value == id) return stock_ui_string(t[i].sid >> 16, lang);
    return 0;
}

static CQS_TEXT char *ael_append(char *p, char *end, const char *s) {
    if (!s) return p;
    while (*s && p < end) *p++ = *s++;
    return p;
}

static CQS_TEXT void ael_step_menu(uint32_t list_menu, uint32_t menu_id, int32_t dir) {
    if (!menu_id) return;
    const struct menu_row *tbl = stock_get_menu_table(menu_id);
    if (!tbl) return;
    uint32_t cnt = stock_menu_count(tbl);
    if (cnt < 2u) return;
    int32_t cur = stock_menu_cur_idx(tbl);
    if (cur < 0 || (uint32_t)cur >= cnt) cur = 0;
    uint32_t next = (uint32_t)cur;
    for (uint32_t k = 0u; k < cnt; k++) {
        next = dir > 0 ? (next + 1u < cnt ? next + 1u : 0u)
                       : (next > 0u ? next - 1u : cnt - 1u);
        if ((tbl[next].flags & 0x01000000u) && tbl[next].set) break;
    }
    if (!tbl[next].set) return;
    tbl[next].set(tbl[next].value);
    stock_menu_refresh_flags();
    if (menu_id == M_MENU_GRID) stock_grid_draw(0u);

    uint32_t lang = stock_get_lang();
    const char *name = ael_item_name(list_menu, menu_id, lang);
    uint32_t vsid = tbl[next].sid >> 16;
    const char *val = vsid ? stock_ui_string(vsid, lang) : 0;
    char *p = ael_st.toast_buf;
    char *end = ael_st.toast_buf + sizeof ael_st.toast_buf - 1u;
    p = ael_append(p, end, name);
    if (val && *val) {
        if (p != ael_st.toast_buf) p = ael_append(p, end, ": ");
        p = ael_append(p, end, val);
    }
    *p = 0;
    if (p != ael_st.toast_buf) {
        ael_st.toast_lang = (uint8_t)lang;
        ael_st.toast_on = 1u;
        ael_st.toast_ms = app_get_ms();
        ael_draw_toast();
        stock_osd_commit();
    }
}

CQS_TEXT void ael_leave_lv(void) {
    ael_st_ready();
    ael_st.held = 0u;
    ael_st.dialed = 0u;
    ael_st.toast_on = 0u;
}

CQS_TEXT void ael_idle_poll(void) {
    ael_st_ready();
    if (ael_st.held && !ael_phys_held()) {
        uint32_t dialed = ael_st.dialed;
        ael_st.held = 0u;
        ael_st.dialed = 0u;
        if (!dialed && stock_ael_get() == 3u)
            ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1);
    }
    if (ael_st.toast_on && (app_get_ms() - ael_st.toast_ms) >= 1400u) {
        ael_st.toast_on = 0u;
        stock_osd_rect(ael_toast_box, 0u, 0u, 0u);
        stock_osd_commit();
    }
}

CQS_TEXT void lv_key_hook(uint32_t key) {
    ael_st_ready();
    if (stock_ael_get() == 3u) {
        if (key == 0x08u) {
            uint32_t hold_id = ael_get_hold();
            if (!ael_phys_held()) {
                ael_st.held = 0u;
                ael_st.dialed = 0u;
                ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1);
            } else if (!ael_st.held) {
                ael_st.held = 1u;
                if (!hold_id) {
                    ael_st.dialed = 1u;
                    ael_step_menu(MENU_AEL_TAP, ael_get_tap(), 1);
                } else {
                    ael_st.dialed = 0u;
                }
            }
            return;
        }
        if ((key == 0x20u || key == 0x40u) && ael_phys_held()) {
            uint32_t hold_id = ael_get_hold();
            if (hold_id) {
                ael_st.held = 1u;
                ael_st.dialed = 1u;
                ael_step_menu(MENU_AEL_HOLD, hold_id, key == 0x40u ? 1 : -1);
                return;
            }
        }
    }
    if (key == 6u || key == 7u || key == 9u || key == 0xAu || key == 0xCu)
        ael_st.toast_on = 0u;
    stock_lv_key(key);
}
HOOK_CALL(M_LV_KEY_SITE, lv_key_hook, M_LV_KEY_OLD);

CQS_TEXT void ael_lv_commit_hook(void) {
    if (ael_st.magic == AEL_ST_MAGIC && ael_st.toast_on) ael_draw_toast();
    stock_osd_commit();
}
HOOK_CALL(M_LV_COMMIT1_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);
HOOK_CALL(M_LV_COMMIT2_SITE, ael_lv_commit_hook, M_LV_COMMIT_OLD);
