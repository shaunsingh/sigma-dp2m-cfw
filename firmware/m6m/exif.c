// saved JPEG EXIF metadata: burst-safe capture snapshot, develop recipe, tail-of-APP1 & X3FillLight
#include "dp2m.h"
#include "catalog.h"

#define OFF_SRGB_DESC_E 0x0018u
#define OFF_SRGB_DESC_B 0x00B8u
#define OFF_ARGB_DESC_E 0x0178u
#define OFF_ARGB_DESC_B 0x023Cu
#define OFF_UC_E        0x0430u
#define OFF_UC_B        0x138Cu
#define OFF_MN_FILL     0x1A18u

#define DEV_RING_MAGIC   0x44534E50u /* "DSNP" */
#define EXIF_TAIL_MAGIC  0x4558544Cu /* "EXTL" */
#define EXIF_DESC_CAP    135u

struct dev_snap {
    uint8_t ts[8];
    uint8_t cm;
    uint8_t paper;
    uint8_t engine;
    uint8_t cm_effect;
    uint8_t grain;
    uint8_t halation;
    uint8_t fill;
    uint8_t extra_fx;
};

static volatile uint32_t dev_ring_magic;
static volatile uint32_t dev_ring_head;
static struct dev_snap dev_ring[8];

static uint8_t g_exif_buf[288] __attribute__((aligned(32)));
static volatile uint32_t g_exif_tail_active;
static uint32_t g_exif_raw_end;
static uint32_t g_exif_extra_len;
static uint32_t g_exif_tail_end;

static EXIF_NOINL uint8_t nv_paper_raw(uint32_t cm) {
    static const uint8_t off[4] = {
        NV_COLOR_PAPER - M_NV_BLOCK, NV_BW_PAPER - M_NV_BLOCK,
        NV_LUT_SLOT - M_NV_BLOCK, NV_DUOTONE_PAL - M_NV_BLOCK,
    };
    const struct film_info *f = film_of(cm);
    if (!f || f->paper_cls - 1u >= 4u) return 0u;
    uint32_t maxv = f->paper_cls <= 2u ? 10u : 8u;
    uint32_t v = REG8(M_NV_BLOCK + off[f->paper_cls - 1u]);
    return (uint8_t)(v <= maxv ? v : 0u);
}

// snapshot active develop settings keyed by capture RTC timestamp (meta-0x22) and cm
EXIF_NOINL void exif_snap_record(const uint8_t *meta, uint32_t cm, uint32_t packed_fx) {
    if (dev_ring_magic != DEV_RING_MAGIC) {
        dev_ring_head = 0u;
        memset(dev_ring, 0, sizeof dev_ring);
        dev_ring_magic = DEV_RING_MAGIC;
    }
    uint32_t h = dev_ring_head;
    struct dev_snap *s = &dev_ring[h & 7u];
    memcpy(s->ts, meta - 0x22, 8u);
    uint32_t eff = REG8(NV_CM_EFFECT);
    s->cm        = (uint8_t)cm;
    s->paper     = nv_paper_raw(cm);
    s->engine    = (uint8_t)(packed_fx & 0xFu);
    s->cm_effect = (uint8_t)(eff <= 10u ? eff : 0u);
    s->grain     = (uint8_t)((packed_fx >> 4) & 0xFu);
    s->halation  = (uint8_t)((packed_fx >> 8) & 0xFu);
    s->fill      = (uint8_t)((packed_fx >> 12) & 0xFu);
    s->extra_fx  = (uint8_t)((packed_fx >> 16) & 0xFFu);
    __asm__ volatile("" ::: "memory");
    dev_ring_head = h + 1u;
}

static EXIF_NOINL uint8_t clamp_nv(uint32_t off, uint32_t maxv) {
    uint32_t v = REG8(M_NV_BLOCK + off);
    return (uint8_t)(v <= maxv ? v : 0u);
}

static EXIF_NOINL void snap_lookup(const uint8_t *job, struct dev_snap *out) {
    uint32_t cm = job[0xA6u];
    if (dev_ring_magic == DEV_RING_MAGIC) {
        uint32_t head = dev_ring_head;
        uint32_t n = head < 8u ? head : 8u;
        for (uint32_t k = 1u; k <= n; k++) {
            const struct dev_snap *s = &dev_ring[(head - k) & 7u];
            if (s->cm != cm) continue;
            uint32_t i = 0u;
            while (i < 8u && s->ts[i] == job[0x66u + i]) i++;
            if (i == 8u) {
                *out = *s;
                return;
            }
        }
    }
    out->cm        = (uint8_t)cm;
    out->paper     = nv_paper_raw(cm);
    out->engine    = clamp_nv(NV_ENGINE - M_NV_BLOCK, 1u);
    out->cm_effect = clamp_nv(NV_CM_EFFECT - M_NV_BLOCK, 10u);
    out->grain     = clamp_nv(NV_GRAIN - M_NV_BLOCK, 4u);
    out->halation  = clamp_nv(NV_HALATION - M_NV_BLOCK, 4u);
    out->fill      = clamp_nv(NV_FILL - M_NV_BLOCK, 3u);
    out->extra_fx  = clamp_nv(NV_EXTRA_FX - M_NV_BLOCK, NV_EXTRA_FX_MAX);
}

// derive aspect crop enum (0 none, 1=21:9, 2=16:9, 3=1:1, 4=7:6, 5=4:3, 6=A Size) from synced SOF0 dimensions
static EXIF_NOINL uint32_t crop_from_dims(uint32_t w, uint32_t h) {
    if (!w || !h) return 0u;
    if (w < h) { uint32_t t = w; w = h; h = t; }
    uint32_t w100 = w * 100u;
    if (w100 >= h * 210u) return 1u;
    if (w100 >= h * 165u) return 2u;
    if (w100 >= h * 146u) return 0u;
    if (w100 >= h * 136u) return 6u;
    if (w100 >= h * 126u) return 5u;
    if (w100 >= h * 109u) return 4u;
    return 3u;
}

struct sbuf {
    char *p;
    uint32_t n;
};

static EXIF_NOINL void sb_str(struct sbuf *b, const char *s) {
    while (*s && b->n < EXIF_DESC_CAP) b->p[b->n++] = *s++;
}

static EXIF_NOINL void sb_ch(struct sbuf *b, char c) {
    if (b->n < EXIF_DESC_CAP) b->p[b->n++] = c;
}

static EXIF_NOINL void sb_sep(struct sbuf *b, const char *s) {
    sb_str(b, " | ");
    sb_str(b, s);
}

static EXIF_NOINL const char *nth_str(const char *packed, uint32_t idx) {
    while (idx--) {
        while (*packed) packed++;
        packed++;
    }
    return packed;
}

static EXIF_NOINL void sb_kv_nth(struct sbuf *b, const char *k, const char *packed, uint32_t idx) {
    sb_sep(b, k);
    sb_str(b, nth_str(packed, idx));
}

static EXIF_NOINL void patch_entry(uint32_t off_in_base, uint32_t cnt, uint32_t off) {
    volatile uint32_t *e = (volatile uint32_t *)(M_EXIF_BASE + off_in_base);
    e[1] = cnt;
    e[2] = off;
}

static EXIF_NOINL void write_fill_tag(uint32_t fill) {
    static const int8_t num[4] = { 0, 5, 10, -5 };
    volatile int32_t *p = (volatile int32_t *)(M_EXIF_BASE + OFF_MN_FILL);
    p[0] = (int32_t)num[fill & 3u];
    p[1] = 10;
}

static EXIF_NOINL void copy_desc_inline(uint8_t *dst, const uint8_t *src, uint32_t n) {
    memset(dst, 0, 32u);
    memcpy(dst, src, n < 31u ? n : 31u);
}

// returns 0 = stock bypass, 1 = tail-of-APP1 active, 2 = inline fallback dirty
EXIF_NOINL uint32_t exif_prepare(uint8_t *job, uint32_t allow_tail) {
    g_exif_tail_active = 0u;
    if (!job) return 0u;
    {
        uint32_t em = REG8(NV_EXIF_META);
        if (em <= NV_EXIF_META_MAX && (em & 1u)) return 0u;
    }

    struct dev_snap snap;
    snap_lookup(job, &snap);

    const struct film_info *f = film_of(snap.cm);
    uint32_t is_neg   = (f && f->paper_cls - 1u < 2u);
    uint32_t no_paper = is_neg && (snap.paper == 9u || snap.paper == 10u);
    uint32_t raw_neg  = is_neg && (snap.paper == 10u);
    uint32_t efx_raw  = snap.extra_fx;
    if (efx_raw > NV_EXTRA_FX_MAX || ((efx_raw >> 2) & 7u) > 4u || ((efx_raw >> 5) & 7u) > 6u)
        efx_raw = 0u;
    uint32_t hdf      = efx_raw & 3u;
    uint32_t qdate    = (efx_raw >> 2) & 7u;
    if (raw_neg) qdate = 0u;
    uint32_t vig      = (efx_raw >> 5) & 7u;
    uint32_t crop = crop_from_dims(*(const uint16_t *)(job + 0x1Cu), *(const uint16_t *)(job + 0x1Eu));
    uint32_t eff  = (f || snap.cm == 1u || snap.cm >= 4u) ? snap.cm_effect : 0u;

    if (!f && !snap.fill && !eff && !snap.grain && !snap.halation && !hdf && !qdate && !vig && !crop)
        return 0u;

    write_fill_tag(snap.fill);

    uint32_t thumb_len = *(const uint32_t *)(job + 0x0Cu);
    uint32_t prev_ptr  = *(const uint32_t *)(job + 0x10u);
    uint32_t prev_len  = *(const uint32_t *)(job + 0x14u);
    uint32_t raw_end   = (prev_ptr && prev_len)
        ? (0x1378u + ((thumb_len + 3u) & ~3u) + prev_len)
        : (0x1378u + thumb_len);
    uint32_t pad0 = raw_end & 1u;
    if (pad0) g_exif_buf[0] = 0u;

    struct sbuf b = { (char *)(g_exif_buf + pad0), 0u };

    if (f) {
        sb_str(&b, dp2m_str_at(snap.cm - FILM_MODE0));
    } else {
        static const char stock_cm[] =
            "Standard\0Sepia\0Monochrome\0Vivid\0Neutral\0Portrait\0Landscape\0FOV Classic Blue";
        uint32_t si = snap.cm == 3u || snap.cm > 8u ? 0u : (snap.cm > 3u ? snap.cm - 1u : snap.cm);
        sb_str(&b, nth_str(stock_cm, si));
    }

    if (f && f->paper_cls - 1u < 4u) {
        if (no_paper) {
            sb_sep(&b, dp2m_str_at(raw_neg ? EXIF_STR_RAW_NEG : EXIF_STR_FLAT_SCAN));
        } else {
            static const uint16_t pbase[4] = {
                EXIF_STR_COLOR_PAPER0, EXIF_STR_BW_PAPER0, EXIF_STR_LUT0, EXIF_STR_DUOTONE0
            };
            uint32_t pidx = (snap.paper - 1u < 8u) ? (snap.paper - 1u) : (f->auto_paper & 7u);
            sb_sep(&b, dp2m_str_at(pbase[f->paper_cls - 1u] + pidx));
        }
    }

    if (f && f->packed >= 19u && f->packed != (PACKED_FP0 + 4u) && !f->mono && !no_paper)
        sb_sep(&b, snap.engine ? "3D Spectral" : "HW");

    if (eff - 1u < 10u) {
        uint32_t neg = eff >= 6u;
        uint32_t step = neg ? (eff - 5u) : eff;
        sb_sep(&b, "Eff ");
        sb_ch(&b, neg ? '-' : '+');
        if (step == 5u) {
            sb_str(&b, "1.0");
        } else {
            sb_str(&b, "0.");
            sb_ch(&b, (char)('0' + step * 2u));
        }
    }

    static const char fx_lvl[] = "Auto\0Low\0Med\0High";
    if (snap.grain - 1u < 4u)    sb_kv_nth(&b, "Grain ", fx_lvl, snap.grain - 1u);
    if (snap.halation - 1u < 4u) sb_kv_nth(&b, "Halo ",  fx_lvl, snap.halation - 1u);

    if (hdf - 1u < 3u) {
        static const char hdf_den[3] = { '8', '4', '2' };
        sb_sep(&b, "HDF 1/");
        sb_ch(&b, hdf_den[hdf - 1u]);
    }

    if (snap.fill - 1u < 3u) {
        static const char fill_s[] = "+0.5\0+1.0\0-0.5";
        sb_kv_nth(&b, "Fill ", fill_s, snap.fill - 1u);
    }

    if (vig - 1u < 6u) {
        sb_sep(&b, "Vig ");
        sb_ch(&b, vig >= 4u ? '-' : '+');
        sb_ch(&b, (char)('0' + (vig >= 4u ? (vig - 3u) : vig)));
    }

    if (qdate - 1u < 4u) {
        sb_sep(&b, "Date ");
        sb_str(&b, dp2m_str_at(EXIF_STR_QDATE0 + qdate - 1u));
    }

    if (crop - 1u < 6u) {
        static const char crop_s[] = "21:9\0" "16:9\0" "1:1\0" "7:6\0" "4:3\0" "A Size";
        sb_kv_nth(&b, "", crop_s, crop - 1u);
    }

    uint32_t desc_len   = b.n;
    uint32_t desc_bytes = desc_len + 1u;
    uint32_t pad1       = desc_bytes & 1u;
    uint32_t uc_bytes   = 8u + desc_len;
    uint32_t extra_len  = pad0 + desc_bytes + pad1 + uc_bytes;
    uint32_t total_end  = (raw_end + extra_len + 31u) & ~31u;

    if (allow_tail && total_end <= 0x10000u) {
        uint8_t *dst = g_exif_buf + pad0;
        dst[desc_len] = 0u;
        if (pad1) dst[desc_bytes] = 0u;
        uint8_t *uc = dst + desc_bytes + pad1;
        static const uint8_t uc_hdr[8] = { 'A', 'S', 'C', 'I', 'I', 0, 0, 0 };
        memcpy(uc, uc_hdr, 8u);
        memcpy(uc + 8u, dst, desc_len);

        uint32_t desc_off = (raw_end + pad0) - 0x0Cu;
        uint32_t uc_off   = (raw_end + pad0 + desc_bytes + pad1) - 0x0Cu;
        patch_entry(OFF_SRGB_DESC_E, desc_bytes, desc_off);
        patch_entry(OFF_ARGB_DESC_E, desc_bytes, desc_off);
        patch_entry(OFF_UC_E,        uc_bytes,   uc_off);

        g_exif_raw_end     = raw_end;
        g_exif_extra_len   = extra_len;
        g_exif_tail_end    = total_end;
        g_exif_tail_active = EXIF_TAIL_MAGIC;
        return 1u;
    }

    uint8_t *eb = (uint8_t *)M_EXIF_BASE;
    uint32_t ulim = desc_len < 36u ? desc_len : 36u;
    copy_desc_inline(eb + OFF_SRGB_DESC_B, g_exif_buf + pad0, desc_len);
    copy_desc_inline(eb + OFF_ARGB_DESC_B, g_exif_buf + pad0, desc_len);
    memset(eb + OFF_UC_B, 0, 44u);
    memcpy(eb + OFF_UC_B, "ASCII", 5u);
    memcpy(eb + OFF_UC_B + 8u, g_exif_buf + pad0, ulim);
    return 2u;
}

EXIF_NOINL void exif_restore(uint32_t mode) {
    g_exif_tail_active = 0u;
    if (!mode) return;
    write_fill_tag(0u);
    if (mode == 1u) {
        patch_entry(OFF_SRGB_DESC_E, 32u, 0x00AAu);
        patch_entry(OFF_ARGB_DESC_E, 32u, 0x00CEu);
        patch_entry(OFF_UC_E,        44u, 0x121Cu);
    } else {
        uint8_t *eb = (uint8_t *)M_EXIF_BASE;
        memset(eb + OFF_SRGB_DESC_B, ' ', 31u);
        eb[OFF_SRGB_DESC_B + 31u] = 0u;
        memset(eb + OFF_ARGB_DESC_B, ' ', 31u);
        eb[OFF_ARGB_DESC_B + 31u] = 0u;
        memset(eb + OFF_UC_B, 0, 44u);
    }
}

EXIF_TEXT uint16_t app1_len_hook(uint32_t hdr, uint32_t thumb, uint32_t prev) {
    if (g_exif_tail_active == EXIF_TAIL_MAGIC)
        return (uint16_t)(g_exif_tail_end - 2u);
    return stock_app1_len(hdr, thumb, prev);
}
HOOK_CALL(M_APP1_SRGB_SITE, app1_len_hook, M_APP1_LEN_OLD);
HOOK_CALL(M_APP1_ARGB_SITE, app1_len_hook, M_APP1_LEN_OLD);

EXIF_NOINL void exif_reset(void) {
    g_exif_tail_active = 0u;
    dev_ring_magic = 0u;
}

EXIF_TEXT int32_t save1_pad32_hook(int32_t fd, uint32_t cur_pos, uint32_t align) {
    if (g_exif_tail_active == EXIF_TAIL_MAGIC) {
        if (cur_pos != g_exif_raw_end) return -1;
        uint32_t written = 0u;
        hw_dcache_clean_range(g_exif_buf, g_exif_extra_len);
        int32_t rc = stock_file_write(fd, g_exif_buf, g_exif_extra_len, &written);
        if (rc != 0) return rc;
        cur_pos += g_exif_extra_len;
    }
    return stock_pad_align(fd, cur_pos, align);
}
HOOK_CALL(M_SAVE1_PAD32_SITE, save1_pad32_hook, M_PAD_ALIGN_OLD);
