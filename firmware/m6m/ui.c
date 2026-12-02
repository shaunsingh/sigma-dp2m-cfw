// settings, menus, strings, capture IPC packing & the Film menu page
#include "dp2m.h"
#include "catalog.h"

static uint32_t film_paper(const struct film_info *f) {
    static const uint32_t slot[] = { 0, NV_COLOR_PAPER, NV_BW_PAPER, NV_LUT_SLOT };
    if (f->paper_cls - 1u >= 3u) return 0;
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

// active aspect mask -> M5 crop enum (0 none, 1=21:9, 2=16:9, 3=1:1, 4=7:6, 5=4:3)
static uint32_t active_crop_mode(void) {
    if (!(REG8(NV_SAVED_CROP) & 1u)) return 0u;
    switch (stock_get_grid()) {
    case 8u:  return 1u;
    case 9u:  return 2u;
    case 10u: return 3u;
    case 15u: return 4u;
    case 16u: return 5u;
    default:  return 0u;
    }
}

// cmd[5] = packed mode, cmd[6] = (no_paper << 7) | (fill << 5) | (fx << 2) | cs (fx b0 = raw_neg when no_paper)
// cmd[0x0C] = (halo_lvl << 6) | (grain_lvl << 4) | (crop << 1) | adobe_bit
void ipc_pack(uint8_t *cmd, const uint8_t *meta, uint32_t *cs_slot) {
    uint32_t cm = meta[0x1E];
    uint32_t no_paper = neg_no_paper(cm);
    uint32_t raw_neg = neg_raw_mode(cm);
    uint32_t g = REG8(NV_GRAIN); if (g > 4u) g = 0u;
    uint32_t h = REG8(NV_HALATION); if (h > 4u) h = 0u;
    uint32_t b0 = no_paper ? raw_neg : (REG8(NV_ENGINE) & 1u);
    uint32_t fx = b0 | (uint32_t)(g != 0u) << 1 | (uint32_t)(h != 0u) << 2;
    uint32_t gl = g ? ((g - 1u) & 3u) : 0u;
    uint32_t hl = h ? ((h - 1u) & 3u) : 0u;
    cmd[5] = (uint8_t)packed_cm(cm);
    cmd[6] = (uint8_t)((meta[0x1D] & 3u) | fx << 2 | (REG8(NV_FILL) & 3u) << 5 | no_paper << 7);
    *cs_slot = (*cs_slot & 1u) | (active_crop_mode() << 1) | (gl << 4) | (hl << 6);
}

// sync exif PixelX/YDimension (job+0x1C/+0x1E) from m5's encoded jpeg sof0 (x3f bypasses these)
static void sync_exif_dims(uint8_t *job) {
    if (!job) return;
    const uint8_t *buf = *(const uint8_t *const *)job;
    uint32_t len = *(const uint32_t *)(job + 4);
    if (!buf || len < 16u) return;
    /* m5/dma wrote buf in cacheable SDRAM; invalidate D-cache before scanning the header */
    hw_dcache_sync();
    uint32_t p = (buf[0] == 0xFFu && buf[1] == 0xD8u) ? 2u : 0u;
    for (uint32_t steps = 0; p + 2u <= len && steps < 64u; steps++) {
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
    return stock_jpg_save1(job);
}

int32_t jpg_save2_hook(uint8_t *job) {
    sync_exif_dims(job);
    return stock_jpg_save2(job);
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

// matte post-capture quick-preview 640x426 YUV420 frame to match active LV crop mask
LV_TEXT void qv_crop_fill(const uint32_t *planes, uint32_t w, uint32_t h) {
    stock_qv_black(planes, w, h);
    uint32_t crop = active_crop_mode();
    if (!crop || !planes || w != 640u || h != 54u) return;
    if (planes[0] < 0xA0842900u || planes[1] < 0xA0810A40u || planes[2] < 0xA0810A40u) return;
    static const struct { uint8_t vert, size; } bars[5] = {
        { 0, 74 }, { 0, 32 }, { 1, 108 }, { 1, 70 }, { 1, 38 },
    };
    uint32_t vert = bars[crop - 1u].vert, s = bars[crop - 1u].size;
    uint32_t bw   = vert ? s : 640u;
    uint32_t bh   = vert ? 426u : s;
    uint32_t off2 = vert ? (640u - s) : (426u - s) * 640u;
    uint32_t coff = off2 >> (vert ? 1u : 2u);
    hw_dcache_sync();
    qv_bar_pair((uint8_t *)(planes[0] - 0x42900u), 640u, off2, bw,      bh,      0x00u);
    qv_bar_pair((uint8_t *)(planes[1] - 0x10A40u), 320u, coff, bw >> 1, bh >> 1, 0x80u);
    qv_bar_pair((uint8_t *)(planes[2] - 0x10A40u), 320u, coff, bw >> 1, bh >> 1, 0x80u);
    hw_dcache_clean();
}
HOOK_CALL(M_QV_CROP1_SITE, qv_crop_fill, M_QV_BLACK_OLD);
HOOK_CALL(M_QV_CROP2_SITE, qv_crop_fill, M_QV_BLACK_OLD);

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
// as both buffers are static templates. No stock name is a prefix of "Film", so stock firmware reads it as 0
static const char film_tag[] = "Film ";

void mn_film(uint32_t cm, char *tag3d, char *tag59) {
    uint32_t f = cm - FILM_MODE0, tens = (f * 205u) >> 11; /* f / 10 for f < 1029 */
    memset(tag3d, 0, 11);
    memset(tag59, 0, 15);
    memcpy(tag3d, film_tag, 5);
    tag3d[5] = (char)('0' + tens);
    tag3d[6] = (char)('0' + f - 10u * tens);
    const char *s = f < dp2m_film_count ? dp2m_strings[f] : ""; /* film labels are the first strings */
    for (uint32_t i = 0; i < 14u && s[i]; i++) tag59[i] = s[i];
}

uint32_t pb_film_cm(const char *s) {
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
NV_SETTING(engine, NV_ENGINE, 1u, (void)0)
NV_SETTING(grain, NV_GRAIN, 4u, (void)0)
NV_SETTING(halation, NV_HALATION, 4u, (void)0)
NV_SETTING(fill, NV_FILL, 3u, (void)0)
NV_SETTING(minshutter, NV_MINSHUTTER, 6u, (void)0)
NV_SETTING(peakcol, NV_PEAKCOL, 3u, (void)0)
NV_SETTING(peaksens, NV_PEAKSENS, 3u, (void)0)
NV_SETTING(zebralvl, NV_ZEBRALVL, 3u, (void)0)
NV_SETTING(saved_crop, NV_SAVED_CROP, 1u, (void)0)

uint32_t nv_get_none(void) { return 0; }
void nv_set_none(uint32_t v) { (void)v; }

static uint32_t paper_cls(void) {
    const struct film_info *f = film_of(stock_get_cm());
    return f ? f->paper_cls : 0;
}

uint32_t paper_auto_off(void) {
    const struct film_info *f = film_of(stock_get_cm());
    if (!f || f->paper_cls - 1u >= 3u) return 0u;
    return 1u + ((uint32_t)(f->paper_cls - 1u) << 3) + (f->auto_paper & 7u);
}

#define QS_SLOT_MAGIC 0x5153534Cu /* "QSSL" */
static volatile uint32_t qs_slots_magic;
static struct menu_row qs_slots_ram[8][DP2M_QS_SLOT_LEN];

void qs_slots_reset(void) {
    qs_slots_magic = 0;
}

static const struct menu_row *qs_slot_table(uint32_t k) {
    if (qs_slots_magic != QS_SLOT_MAGIC) {
        for (uint32_t s = 0; s < 8u; s++) {
            uint32_t (*g)(void) = (uint32_t (*)(void))dp2m_qs_slot_gs[s][0];
            void (*st)(uint32_t) = (void (*)(uint32_t))dp2m_qs_slot_gs[s][1];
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

const struct menu_row *menu_lookup(uint32_t id) {
    if (id - M_MENU_QS_SLOT0 < 8u) return qs_slot_table(id - M_MENU_QS_SLOT0);
    if ((id & ~MENU_QS_COPY) == MENU_PAPER) id += MENU_PAPER_CLS0 - MENU_PAPER + paper_cls();
    for (const struct menu_map *m = dp2m_menus; m->rows; m++)
        if (m->id == id) return m->rows;
    return 0;
}

const char *dp2m_str(uint32_t sid, uint32_t lang) {
    (void)lang;
    if (sid == SID_PAPER_TITLE) sid += paper_cls();
    else if (sid == SID_PAPER_AUTO) sid += paper_auto_off();
    uint32_t i = sid - DP2M_SID0;
    return i < dp2m_string_count ? dp2m_strings[i] : 0;
}

// ael screenshot (menu 0xca): stock 0xa004a7f6 omits "I:\" (hits read-only nand A:) and leaks fd on error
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
uint32_t osd_cm(void) {
    return osd_map(stock_get_cm());
}
HOOK_CALL(M_OSD_CM_SITE, osd_cm, M_GET_CM_OLD);

// Film page inserted as menu page 2: shoot 0..4, playback 5..6, setup 7..10
uint32_t page_group(uint32_t page) {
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
