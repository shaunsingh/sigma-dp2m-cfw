#include "dp2m.h"

#define USB_TEXT  __attribute__((section(".lv_mcas"), minsize))
#define USB_TEXT2 __attribute__((section(".exif_text"), minsize))
#define USB_CODE  __attribute__((section(".code_text"), minsize))
#define USB_EOS   __attribute__((section(".eos_text"), minsize))
#define USB_FOC   __attribute__((section(".focus.text"), minsize))
#define USB_LV    __attribute__((section(".lv_text"), minsize))
#define USB_APP   __attribute__((section(".applet.text"), minsize))
#define USB_X3F   __attribute__((section(".x3f_text"), minsize))

// synthetic PTP handles:
//   - low16 == 0 (0x10000000, f<<16): Association folders (never collides with DCF (f<<16)|k, k>=1)
//   - high4 == 2 (0x20000001..): EOS tethered capture files (never collides with DCF f<=900 or DCIM)
enum {
    PTP_STORAGE_SD    = 0x00010001u,
    PTP_DCIM_HANDLE   = 0x10000000u,
    EOS_CAP_PREFIX    = 0x20000000u,
    PTP_MAX_HANDLES   = 9999u,
    PTP_GPO_FIRST_MAX = 0xFFF4u,     // 64 KiB TX buffer minus 12-byte PTP Data header (matches GetObject)
    EOS_MAGIC         = 0x454F5331u, // "EOS1": guards unzeroed .bss on cold/warm boot
    EOS_CAP_SLOTS     = 4u,
    EOS_DYN_PROPS     = 9u,          // Av, Tv, ISO, EV, Mode, WB, CapDest, EVFOut, EVFMode
};

struct eos_cap {
    uint32_t handle;
    uint32_t size;
    volatile uint8_t pending; // 0 = idle, 1 = new (emit 0xC186), 2 = notified
    char path[64];
};

static struct {
    volatile uint32_t magic;
    uint8_t remote_mode;
    uint8_t event_mode;
    uint8_t init_dump;
    uint8_t cap_dest;    // 0xD11C: 2=Card, 4=Host, 6=Both (default 6)
    uint8_t evf_out;     // 0xD1B0
    uint8_t evf_mode;    // 0xD1B1
    uint16_t dirty_mask; // bit i forces 0xC189 echo for dyn prop i in next 0x9116
    uint32_t last_val[EOS_DYN_PROPS];
    uint32_t cap_seq;
    char cur_path[64];
    struct eos_cap cap[EOS_CAP_SLOTS];
} eos;

static inline uint32_t bswap32(uint32_t x) {
    return ((x & 0xFFu) << 24) | ((x & 0xFF00u) << 8) | ((x >> 8) & 0xFF00u) | (x >> 24);
}

static __attribute__((noinline)) USB_TEXT uint32_t get_le32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

static __attribute__((noinline)) USB_TEXT uint8_t *put_le16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    return p + 2;
}

static __attribute__((noinline)) USB_TEXT uint8_t *put_le32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
    return p + 4;
}

static __attribute__((noinline)) USB_TEXT uint8_t *put_ptp_str(uint8_t *p, const char *s) {
    uint32_t n = 0u;
    while (s[n]) n++;
    if (n == 0u) {
        *p++ = 0u;
        return p;
    }
    *p++ = (uint8_t)(n + 1u);
    for (uint32_t i = 0u; i <= n; i++) {
        *p++ = (uint8_t)s[i];
        *p++ = 0u;
    }
    return p;
}

static USB_TEXT void mul32_64(uint32_t a, uint32_t b, uint32_t *lo, uint32_t *hi) {
    uint32_t a0 = a & 0xFFFFu, a1 = a >> 16;
    uint32_t b0 = b & 0xFFFFu, b1 = b >> 16;
    uint32_t p00 = a0 * b0;
    uint32_t p01 = a0 * b1;
    uint32_t p10 = a1 * b0;
    uint32_t p11 = a1 * b1;
    uint32_t mid = (p00 >> 16) + (p01 & 0xFFFFu) + (p10 & 0xFFFFu);
    *lo = (p00 & 0xFFFFu) | (mid << 16);
    *hi = p11 + (p01 >> 16) + (p10 >> 16) + (mid >> 16);
}

static __attribute__((noinline)) USB_CODE void eos_reset_session(uint32_t full) {
    if (full || eos.magic != EOS_MAGIC) {
        memset(&eos, 0, sizeof eos);
        eos.cap_dest = 6u; // Card + Host
        eos.evf_out  = 1u; // TFT active
        eos.evf_mode = 1u; // EVF enabled
        eos.magic    = EOS_MAGIC;
    } else {
        eos.remote_mode = 0u;
        eos.event_mode  = 0u;
        eos.init_dump   = 0u;
        eos.dirty_mask  = 0u;
    }
}

// write a UTF-16LE USB String Descriptor into an SDRAM slot (<= 0x104 B) and clean D-cache for USB DMA
static __attribute__((noinline)) USB_EOS void usb_write_str_desc(uint8_t *dst, const char *s) {
    uint32_t n = 0u;
    while (s[n] && n < 60u) n++;
    dst[0] = (uint8_t)(2u + (n << 1));
    dst[1] = 0x03u;
    for (uint32_t i = 0u; i < n; i++) {
        dst[2u + (i << 1)] = (uint8_t)s[i];
        dst[3u + (i << 1)] = 0u;
    }
    hw_dcache_clean_range(dst, 2u + (n << 1));
}

// patch SDRAM PTP Device Descriptor (VID/PID) and USB String 1/2 right before 0xA0138674 -> 0xA0069202 registers them
static __attribute__((noinline)) USB_CODE void usb_apply_identity(uint32_t is_eos) {
    uint8_t *dev  = (uint8_t *)(M_USB_DESC_BASE + 0x028u);
    uint8_t *str1 = (uint8_t *)(M_USB_DESC_BASE + 0x14Cu);
    uint8_t *str2 = (uint8_t *)(M_USB_DESC_BASE + 0x250u);
    if (is_eos) {
        dev[8] = 0xA9u; dev[9] = 0x04u; dev[10] = 0x99u; dev[11] = 0x31u; // Canon EOS 5D Mark II
        usb_write_str_desc(str1, "Canon Inc.");
        usb_write_str_desc(str2, "Canon EOS 5D Mark II");
    } else {
        dev[8] = 0x03u; dev[9] = 0x10u;
        dev[10] = (uint8_t)(0x62u + ((M_USB_MODEL_DIGIT - '0') << 4)); // 0xC772 / 0xC782 / 0xC792
        dev[11] = 0xC7u;
        char prod[18] = "SIGMA DP2 Merrill";
        prod[8] = (char)M_USB_MODEL_DIGIT;
        usb_write_str_desc(str1, "SIGMA");
        usb_write_str_desc(str2, prod);
    }
    hw_dcache_clean_range(dev, 18u);
}

// return stock factory mode (2) when set, else persistent NVRAM USB mode (0=MSC, 1=PTP, 2=EOS -> native Mode 2 live tether)
USB_CODE uint32_t usb_mode_get_hook(void) {
    uint32_t m = stock_get_usb_mode();
    if (m == 2u) return 2u;
    uint32_t nm = nv_get_usb_mode();
    return nm <= 2u ? nm : 0u;
}

USB_CODE uint32_t usb_mode_hook(void) {
    uint32_t m = stock_get_usb_mode();
    if (m == 2u) return 2u;
    uint32_t nm = nv_get_usb_mode();
    usb_apply_identity(nm == 2u);
    return nm <= 2u ? nm : 0u;
}

// skip "Now connecting..." alert banner (flag 0x04) in EOS live-tether mode
USB_APP void usb_attach_banner_hook(uint32_t mask) {
    if (nv_get_usb_mode() != 2u)
        stock_set_alert_flag(mask);
}

// keep LV HUD visible and let Live View resume after captures in EOS live-tether mode
USB_CODE uint32_t usb_lv_conn_hook(void) {
    if (nv_get_usb_mode() == 2u)
        return 0u;
    return stock_is_usb_connected();
}

// USB Still Image Class EP0 requests (0x67 GetDeviceStatus, 0x66 DeviceReset, 0x64 Cancel); MSC passes through
USB_TEXT int32_t usb_ep0_class_req_hook(const uint8_t *setup, uint8_t *buf, uint16_t *reply_len) {
    uint32_t cls = REG32(M_USB_CLASS_STATE + 4u);
    if (cls != 2u && cls != 3u)
        return stock_usb_ep0_class_req(setup, buf, reply_len);

    uint8_t bm = setup[0];
    uint8_t req = setup[1];
    uint16_t wval = (uint16_t)(((uint16_t)setup[2] << 8) | setup[3]);
    uint16_t widx = (uint16_t)(((uint16_t)setup[4] << 8) | setup[5]);
    uint16_t wlen = (uint16_t)(((uint16_t)setup[6] << 8) | setup[7]);

    if (req == 0x67u && bm == 0xA1u && wval == 0u && widx == 0u && buf) {
        static const uint8_t status_ok[4] = { 0x04u, 0x00u, 0x01u, 0x20u };
        uint16_t n = wlen < 4u ? wlen : 4u;
        for (uint16_t i = 0u; i < n; i++) buf[i] = status_ok[i];
        hw_dcache_clean_range(buf, n);
        *reply_len = n;
        return 0;
    }
    if (req == 0x66u && bm == 0x21u && wval == 0u && widx == 0u && wlen == 0u) {
        eos_reset_session(0u);
        stock_ptp_reset();
        return 0;
    }
    if (req == 0x64u && bm == 0x21u && wval == 0u && widx == 0u && wlen == 6u && buf) {
        if (reply_len) *reply_len = 0u;
        return 0;
    }
    return -1;
}

// bus reset & disconnect callback: reset PTP & EOS session state for both class 2 (PTP+DPS) and class 3 (pure PTP)
USB_LV void usb_ptp_reset_hook(uint32_t cls, uint8_t *class_state) {
    if (cls == 2u || cls == 3u) {
        class_state[2] = 0u;
        eos_reset_session(0u);
        stock_ptp_reset();
    }
}

// resolve active DCF folder range [f_lo..f_hi] and base pointers from PTP state
static USB_TEXT2 uint32_t ptp_dcf_range(uint32_t *dcf_out, uint32_t *handles_out, uint32_t *f_lo_out, uint32_t *f_hi_out) {
    uint32_t st = M_USB_PTP_STATE;
    uint32_t dcf_base = REG32(st + 0x14u);
    uint32_t handles = REG32(st + 0x6Cu);
    uint32_t nfolders = REG32(st + 0x30u);
    if (!dcf_base || !handles)
        return 0u;
    if (nfolders > 900u)
        nfolders = 900u;

    uint32_t f_lo = 1u, f_hi = nfolders;
    if (f_hi == 0u) {
        int32_t cur = (int32_t)REG32(st + 0x34u) >> 16;
        if (cur <= 0 || cur > 900)
            return 0u;
        f_lo = f_hi = (uint32_t)cur;
    }
    *dcf_out = dcf_base;
    *handles_out = handles;
    *f_lo_out = f_lo;
    *f_hi_out = f_hi;
    return 1u;
}

static __attribute__((noinline)) USB_TEXT void ptp_tx_send_ok(uint8_t *tx, uint32_t len) {
    hw_dcache_clean_range(tx + 0x0Cu, len);
    stock_ptp_send_data(len);
    stock_ptp_send_resp(0x2001u);
}

// return first non-zero file handle in DCF folder f, or 0 if folder is empty
static USB_TEXT2 uint32_t ptp_folder_first_handle(uint32_t dcf_base, uint32_t handles, uint32_t f) {
    uint32_t entry = dcf_base + 0x37D40u + (f << 2);
    int16_t start = *(const int16_t *)(entry + 0x14u);
    int16_t count = *(const int16_t *)(entry + 0x16u);
    if (start < 0 || count <= 0 || (uint32_t)start + (uint32_t)count > PTP_MAX_HANDLES)
        return 0u;
    for (uint32_t i = 0u; i < (uint32_t)count; i++) {
        uint32_t h = *(const uint32_t *)(handles + (((uint32_t)start + i) << 4));
        if (h != 0u)
            return h;
    }
    return 0u;
}

static USB_TEXT2 uint32_t ptp_emit_handle(uint32_t h, uint32_t **out_le, uint32_t *total) {
    if (*total >= PTP_MAX_HANDLES)
        return 0u;
    if (*out_le) {
        **out_le = bswap32(h);
        (*out_le)++;
    }
    (*total)++;
    return 1u;
}

static USB_TEXT2 void ptp_emit_folder_files(uint32_t dcf_base, uint32_t handles, uint32_t f, uint32_t **out_le, uint32_t *total) {
    uint32_t entry = dcf_base + 0x37D40u + (f << 2);
    int16_t start = *(const int16_t *)(entry + 0x14u);
    int16_t count = *(const int16_t *)(entry + 0x16u);
    if (start < 0 || count <= 0 || (uint32_t)start + (uint32_t)count > PTP_MAX_HANDLES)
        return;
    for (uint32_t i = 0u; i < (uint32_t)count; i++) {
        uint32_t h = *(const uint32_t *)(handles + (((uint32_t)start + i) << 4));
        if (h != 0u && !ptp_emit_handle(h, out_le, total))
            return;
    }
}

// ISO 15740 (PTP 1.0) object enumeration with DCIM -> DCF folder associations and full 3-param filtering
static USB_TEXT2 uint32_t ptp_enum_objects(uint32_t *out_le, uint32_t *err_resp) {
    uint32_t st = M_USB_PTP_STATE;
    const uint8_t *rx = *(uint8_t *const *)(st + 0x1Cu);
    uint16_t nparams = *(const uint16_t *)(st + 0x0Cu);
    uint32_t sid    = nparams >= 1u ? bswap32(*(const uint32_t *)(rx + 0x0Cu)) : 0u;
    uint32_t fmt    = nparams >= 2u ? bswap32(*(const uint32_t *)(rx + 0x10u)) : 0u;
    uint32_t parent = nparams >= 3u ? bswap32(*(const uint32_t *)(rx + 0x14u)) : 0u;
    *err_resp = 0u;

    if (sid != PTP_STORAGE_SD && sid != 0xFFFFFFFFu) {
        *err_resp = 0x2008u; // InvalidStorageID
        return 0u;
    }

    uint32_t fmt16 = fmt & 0xFFFFu;
    uint32_t want_dirs  = (fmt == 0u || fmt16 == 0x3001u);
    uint32_t want_files = (fmt == 0u || fmt == 0xFFFFFFFFu || fmt16 == 0xFFFFu
                           || fmt16 == 0x3801u || fmt16 == 0x3808u || fmt16 == 0x300Au);
    if (!want_dirs && !want_files)
        return 0u;

    uint32_t dcf_base = 0u, handles = 0u, f_lo = 0u, f_hi = 0u;
    uint32_t has_any = 0u;
    if (ptp_dcf_range(&dcf_base, &handles, &f_lo, &f_hi)) {
        for (uint32_t f = f_lo; f <= f_hi; f++) {
            if (ptp_folder_first_handle(dcf_base, handles, f) != 0u) {
                has_any = 1u;
                break;
            }
        }
    }

    uint32_t total = 0u;
    if (parent == 0u) {
        if (!has_any)
            return 0u;
        if (want_dirs) {
            ptp_emit_handle(PTP_DCIM_HANDLE, &out_le, &total);
            for (uint32_t f = f_lo; f <= f_hi; f++) {
                if (ptp_folder_first_handle(dcf_base, handles, f) != 0u)
                    ptp_emit_handle(f << 16, &out_le, &total);
            }
        }
        if (want_files) {
            for (uint32_t f = f_lo; f <= f_hi; f++)
                ptp_emit_folder_files(dcf_base, handles, f, &out_le, &total);
        }
        return total;
    }

    if (parent == 0xFFFFFFFFu) {
        if (has_any && want_dirs)
            ptp_emit_handle(PTP_DCIM_HANDLE, &out_le, &total);
        return total;
    }

    if (parent == PTP_DCIM_HANDLE) {
        if (!has_any) {
            *err_resp = 0x201Au; // InvalidParentObject
            return 0u;
        }
        if (want_dirs) {
            for (uint32_t f = f_lo; f <= f_hi; f++) {
                if (ptp_folder_first_handle(dcf_base, handles, f) != 0u)
                    ptp_emit_handle(f << 16, &out_le, &total);
            }
        }
        return total;
    }

    if ((parent & 0xFFFFu) == 0u) {
        uint32_t f = parent >> 16;
        if (!has_any || f < f_lo || f > f_hi || ptp_folder_first_handle(dcf_base, handles, f) == 0u) {
            *err_resp = 0x201Au; // InvalidParentObject
            return 0u;
        }
        if (want_files)
            ptp_emit_folder_files(dcf_base, handles, f, &out_le, &total);
        return total;
    }

    *err_resp = 0x201Au; // InvalidParentObject
    return 0u;
}

// GetNumObjects (0x1006): returns matching count via 1-param PTP OK response
USB_TEXT uint32_t ptp_get_num_objects_hook(void) {
    uint32_t err = 0u;
    uint32_t cnt = ptp_enum_objects((uint32_t *)0, &err);
    if (err != 0u) {
        stock_ptp_send_resp(err);
        return 0u;
    }
    stock_ptp_send_resp_ex(1u, 0x2001u, cnt, 0u, 0u, 0u, 0u);
    return 0u;
}

// GetObjectHandles (0x1007): emits LE handle array (DCIM, DCF folders, files) into TX buffer
USB_TEXT uint32_t ptp_get_object_handles_hook(void) {
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint32_t err = 0u;
    uint32_t cnt = ptp_enum_objects((uint32_t *)(tx + 0x10u), &err);
    if (err != 0u) {
        stock_ptp_send_resp(err);
        return 0u;
    }
    *(uint32_t *)(tx + 0x0Cu) = bswap32(cnt);
    ptp_tx_send_ok(tx, 4u + (cnt << 2));
    return 0u;
}

// extract real DCF folder name from first file's FAT path (e.g. "A:/DCIM/100SIGMA/SDIM0001.JPG" -> "100SIGMA")
static __attribute__((noinline)) USB_X3F void ptp_folder_name(uint32_t f, uint32_t first_h, char out[32]) {
    static char path[192];
    path[0] = '\0';
    stock_dcf_select(0u, 1u, 0u);
    if (stock_dcf_get_path(first_h, (const char *)0, path) == 0) {
        int32_t last_sep = -1, prev_sep = -1;
        for (int32_t i = 0; i < 191 && path[i]; i++) {
            if (path[i] == '/' || path[i] == '\\') {
                prev_sep = last_sep;
                last_sep = i;
            }
        }
        if (prev_sep >= 0 && last_sep > prev_sep + 1) {
            uint32_t n = (uint32_t)(last_sep - prev_sep - 1);
            if (n > 31u)
                n = 31u;
            for (uint32_t i = 0u; i < n; i++)
                out[i] = path[prev_sep + 1 + (int32_t)i];
            out[n] = '\0';
            return;
        }
    }
    uint32_t rem = 99u + f;
    if (rem > 999u)
        rem = 999u;
    uint32_t d0 = 0u, d1 = 0u;
    while (rem >= 100u) { rem -= 100u; d0++; }
    while (rem >= 10u)  { rem -= 10u;  d1++; }
    out[0] = (char)('0' + d0);
    out[1] = (char)('0' + d1);
    out[2] = (char)('0' + rem);
    out[3] = 'S'; out[4] = 'I'; out[5] = 'G'; out[6] = 'M'; out[7] = 'A';
    out[8] = '\0';
}

static __attribute__((noinline)) USB_TEXT uint32_t ptp_send_obj_info(uint16_t fmt, uint32_t size, uint32_t parent, uint16_t assoc, const char *name) {
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    memset(start, 0, 0x34u);
    put_le32(start + 0x00u, PTP_STORAGE_SD);
    put_le16(start + 0x04u, fmt);
    put_le32(start + 0x08u, size);
    put_le32(start + 0x26u, parent);
    put_le16(start + 0x2Au, assoc);
    p = put_ptp_str(start + 0x34u, name);
    *p++ = 0u; *p++ = 0u; *p++ = 0u; // CaptureDate, ModificationDate, Keywords
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

static __attribute__((noinline)) USB_X3F const char *eos_basename(const char *path) {
    const char *base = path;
    for (const char *p = path; *p; p++)
        if (*p == '/' || *p == '\\') base = p + 1;
    return *base ? base : "IMG_0001.JPG";
}

static __attribute__((noinline)) USB_X3F struct eos_cap *eos_find_cap(uint32_t handle) {
    if (eos.magic != EOS_MAGIC || (handle & 0xF0000000u) != EOS_CAP_PREFIX)
        return (struct eos_cap *)0;
    for (uint32_t i = 0u; i < EOS_CAP_SLOTS; i++) {
        if (eos.cap[i].handle == handle && eos.cap[i].size != 0u)
            return &eos.cap[i];
    }
    return (struct eos_cap *)0;
}

// record path of JPEG being created by stock_jpg_save1/2 so EOS mode can push it after close
USB_TEXT int32_t eos_jpg_create_hook(const char *path, uint32_t flags) {
    if (path && nv_get_usb_mode() == 2u) {
        if (eos.magic != EOS_MAGIC)
            eos_reset_session(1u);
        uint32_t i = 0u;
        while (i < 63u && path[i]) { eos.cur_path[i] = path[i]; i++; }
        eos.cur_path[i] = '\0';
    }
    return stock_mdf_create(path, flags);
}

// called after stock_jpg_save1/2 succeeds: stat saved SD JPEG and enqueue 0xC186 RequestObjectTransfer for EOS host
USB_EOS void eos_notify_captured(void) {
    if (nv_get_usb_mode() != 2u || eos.magic != EOS_MAGIC || !eos.cur_path[0])
        return;
    int32_t fd = stock_mdf_open(eos.cur_path, 0u, 0u);
    if (fd < 0) return;
    uint32_t sz = 0u;
    int32_t rc = stock_mdf_lseek(fd, 0, 2u, &sz);
    stock_mdf_close(fd);
    if (rc != 0 || sz == 0u) return;
    uint32_t irq = hw_irq_save();
    uint32_t seq = ++eos.cap_seq;
    struct eos_cap *c = &eos.cap[seq & (EOS_CAP_SLOTS - 1u)];
    c->pending = 0u;
    c->handle  = EOS_CAP_PREFIX | (seq & 0x0FFFFFFFu);
    c->size    = sz;
    memcpy(c->path, eos.cur_path, 64u);
    c->pending = 1u;
    hw_irq_restore(irq);
}

// stream an EOS captured JPEG directly from SD card in 64 KiB chunks (handles both GetObject and GetPartialObjectEx)
static __attribute__((noinline)) USB_TEXT2 uint32_t eos_stream_cap_file(const struct eos_cap *c, uint32_t off, uint32_t max_len, uint32_t is_partial) {
    uint32_t total = off < c->size ? (c->size - off) : 0u;
    if (max_len < total) total = max_len;
    if (total == 0u) {
        if (is_partial) {
            stock_ptp_send_data(0u);
            stock_ptp_send_resp_ex(1u, 0x2001u, 0u, 0u, 0u, 0u, 0u);
        } else {
            stock_ptp_send_resp(0x2009u);
        }
        return 0u;
    }
    int32_t fd = stock_mdf_open(c->path, 0u, 0u);
    if (fd < 0) { stock_ptp_send_resp(0x2009u); return 1u; }
    uint32_t pos = 0u, got = 0u;
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint32_t first = total > PTP_GPO_FIRST_MAX ? PTP_GPO_FIRST_MAX : total;
    hw_dcache_clean_inv_range(tx + 0x0Cu, first);
    if ((off != 0u && stock_mdf_lseek(fd, (int32_t)off, 0u, &pos) != 0)
        || stock_mdf_read(fd, tx + 0x0Cu, first, &got) != 0 || got == 0u) {
        stock_mdf_close(fd);
        stock_ptp_send_resp(0x2002u);
        return 1u;
    }
    hw_dcache_clean_inv_range(tx + 0x0Cu, got);
    stock_ptp_send_first(total, got);
    uint32_t sent = got;
    while (sent < total) {
        uint32_t chunk = total - sent;
        if (chunk > 0x10000u) chunk = 0x10000u;
        got = 0u;
        hw_dcache_clean_inv_range(tx, chunk);
        if (stock_mdf_read(fd, tx, chunk, &got) != 0 || got == 0u) break;
        hw_dcache_clean_inv_range(tx, got);
        stock_usb_bulk_send(tx, got, 5u);
        sent += got;
    }
    stock_mdf_close(fd);
    uint32_t mp = stock_usb_ep_maxpkt(5u);
    if (mp != 0u && ((sent + 12u) % mp) == 0u)
        stock_usb_send_zlp(5u);
    uint32_t resp = (sent == total) ? 0x2001u : 0x2007u; // IncompleteTransfer if short read
    if (is_partial) stock_ptp_send_resp_ex(1u, resp, sent, 0u, 0u, 0u, 0u);
    else stock_ptp_send_resp(resp);
    return 0u;
}

// GetObjectInfo (0x1008 / 0x9103): serve EOS captures, synthetic 0x3001 DCIM/DCF folders, or delegate to stock
USB_TEXT uint32_t ptp_get_object_info_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));

    if ((handle & 0xF0000000u) == EOS_CAP_PREFIX) {
        const struct eos_cap *c = eos_find_cap(handle);
        if (!c) {
            stock_ptp_send_resp(0x2009u); // InvalidObjectHandle (never fall through to DCF slot 0)
            return 1u;
        }
        return ptp_send_obj_info(0x3801u, c->size, 0u, 0u, eos_basename(c->path));
    }

    if (handle == PTP_DCIM_HANDLE) {
        uint32_t dcf_base = 0u, handles = 0u, f_lo = 0u, f_hi = 0u;
        if (ptp_dcf_range(&dcf_base, &handles, &f_lo, &f_hi)) {
            for (uint32_t f = f_lo; f <= f_hi; f++) {
                if (ptp_folder_first_handle(dcf_base, handles, f) != 0u)
                    return ptp_send_obj_info(0x3001u, 0u, 0u, 1u, "DCIM");
            }
        }
        stock_ptp_send_resp(0x2009u);
        return 1u;
    }

    if (handle != 0u && (handle & 0xFFFFu) == 0u) {
        uint32_t dcf_base = 0u, handles = 0u, f_lo = 0u, f_hi = 0u;
        uint32_t f = handle >> 16;
        if (ptp_dcf_range(&dcf_base, &handles, &f_lo, &f_hi) && f >= f_lo && f <= f_hi) {
            uint32_t first_h = ptp_folder_first_handle(dcf_base, handles, f);
            if (first_h != 0u) {
                char name[32];
                ptp_folder_name(f, first_h, name);
                return ptp_send_obj_info(0x3001u, 0u, PTP_DCIM_HANDLE, 1u, name);
            }
        }
        stock_ptp_send_resp(0x2009u);
        return 1u;
    }

    return stock_ptp_get_object_info();
}

// GetObject (0x1009 / 0x9104): serve EOS capture handles from SD, delegate DCF handles to stock
USB_EOS uint32_t ptp_get_object_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if ((handle & 0xF0000000u) == EOS_CAP_PREFIX) {
        const struct eos_cap *c = eos_find_cap(handle);
        if (!c) {
            stock_ptp_send_resp(0x2009u);
            return 1u;
        }
        return eos_stream_cap_file(c, 0u, c->size, 0u);
    }
    return stock_ptp_get_object();
}

// GetPartialObject (0x101B / 0x9107): serve EOS capture handles from SD, delegate DCF handles to stock
USB_TEXT2 uint32_t ptp_get_partial_object_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if ((handle & 0xF0000000u) == EOS_CAP_PREFIX) {
        const struct eos_cap *c = eos_find_cap(handle);
        if (!c) {
            stock_ptp_send_resp(0x2009u);
            return 1u;
        }
        return eos_stream_cap_file(c, bswap32(*(const uint32_t *)(rx + 0x10u)),
                                   bswap32(*(const uint32_t *)(rx + 0x14u)), 1u);
    }
    return stock_ptp_get_partial_object();
}

// patch ParentObject (+0x26) on stock file ObjectInfo to folder handle (h & 0xFFFF0000) before sending
USB_TEXT void ptp_send_object_info_hook(uint32_t len) {
    uint32_t st = M_USB_PTP_STATE;
    const uint8_t *rx = *(uint8_t *const *)(st + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if (handle != 0u && handle != 0xFFF20001u
        && (handle >> 16) != 0u && (handle & 0xFFFFu) != 0u && len >= 0x34u) {
        uint8_t *tx = *(uint8_t *const *)(st + 0x18u);
        put_le32(tx + 0x0Cu + 0x26u, handle & 0xFFFF0000u);
        hw_dcache_clean_range(tx + 0x0Cu + 0x26u, 4u);
    }
    stock_ptp_send_data(len);
}

// GetPartialObject first-chunk clamp: raise stock 0x3F4 (1 KiB) to 0xFFF4 (64 KiB - 12B, matching GetObject)
USB_CODE uint32_t ptp_gpo_first_chunk_hook(uint32_t stock_max, uint32_t *rem) {
    (void)stock_max;
    return stock_ptp_chunk_clamp(PTP_GPO_FIRST_MAX, rem);
}

static __attribute__((noinline)) USB_EOS uint8_t *put_u16_arr(uint8_t *p, const uint16_t *arr, uint32_t n) {
    p = put_le32(p, n);
    for (uint32_t i = 0u; i < n; i++) p = put_le16(p, arr[i]);
    return p;
}

// GetDeviceInfo (0x1001): Canon EOS 5D Mark II identity in EOS mode, clean Sigma PTP 1.0 in PTP mode
USB_TEXT uint32_t ptp_get_devinfo_hook(void) {
    static const uint16_t ops_ptp[11] = {
        0x1001u, 0x1002u, 0x1003u, 0x1004u, 0x1005u, 0x1006u,
        0x1007u, 0x1008u, 0x1009u, 0x100Au, 0x101Bu,
    };
    static const uint16_t ops_eos[44] = {
        0x1001u, 0x1002u, 0x1003u, 0x1004u, 0x1005u, 0x1006u, 0x1007u, 0x1008u, 0x1009u, 0x100Au,
        0x1014u, 0x1015u, 0x1016u, 0x101Bu,
        0x9101u, 0x9102u, 0x9103u, 0x9104u, 0x9107u, 0x910Fu, 0x9110u, 0x9113u, 0x9114u, 0x9115u,
        0x9116u, 0x9117u, 0x9118u, 0x9119u, 0x911Au, 0x911Bu, 0x911Cu, 0x911Du, 0x9120u, 0x9121u,
        0x9127u, 0x9128u, 0x9129u,
        0x9151u, 0x9152u, 0x9153u, 0x9154u, 0x9155u, 0x9158u, 0x9159u,
    };
    static const uint16_t ev_eos[6] = { 0x4002u, 0x4003u, 0x4004u, 0x4005u, 0xC101u, 0xC186u };
    static const uint16_t dp_eos[1] = { 0xD402u };
    static const uint16_t cap_eos[1] = { 0x3801u };
    static const uint16_t fmts[3] = { 0x3001u, 0x3801u, 0x300Au };

    uint32_t is_eos = nv_get_usb_mode() == 2u;
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    p = put_le16(p, 100u);
    p = put_le32(p, is_eos ? 0x0000000Bu : 0u);
    p = put_le16(p, is_eos ? 200u : 0u);
    *p++ = 0u;
    p = put_le16(p, 0u);
    p = put_u16_arr(p, is_eos ? ops_eos : ops_ptp, is_eos ? 44u : 11u);
    p = put_u16_arr(p, ev_eos, is_eos ? 6u : 0u);
    p = put_u16_arr(p, dp_eos, is_eos ? 1u : 0u);
    p = put_u16_arr(p, cap_eos, is_eos ? 1u : 0u);
    p = put_u16_arr(p, fmts, 3u);

    if (is_eos) {
        p = put_ptp_str(p, "Canon Inc.");
        p = put_ptp_str(p, "Canon EOS 5D Mark II");
        p = put_ptp_str(p, "3-2.1.2");
        p = put_ptp_str(p, "00000000000000000000000000000001");
    } else {
        char model[18] = "SIGMA DP2 Merrill";
        model[8] = (char)M_USB_MODEL_DIGIT;
        char ver[5] = "1.05";
        ver[3] = (char)M_USB_VER_MINOR;
        p = put_ptp_str(p, "SIGMA Corporation");
        p = put_ptp_str(p, model);
        p = put_ptp_str(p, ver);
        p = put_ptp_str(p, "00000001");
    }

    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

// 64-bit GetStorageInfo (fixes 4 GB 32-bit overflow, replaces "Memory Stick" with "SD Card", validates StorageID)
USB_TEXT2 uint32_t ptp_get_storage_info_hook(void) {
    uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t sid = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if (sid != PTP_STORAGE_SD) {
        stock_ptp_send_resp(0x2008u); // InvalidStorageID
        return 0u;
    }

    uint32_t drv[3] = { 0u, 0u, 0u };
    uint32_t cluster_bytes = 0u, total_clusters = 0u, free_clusters = 0u;
    stock_ptp_disk_init(drv);
    stock_ptp_disk_stat(drv, &cluster_bytes, &total_clusters, &free_clusters);

    uint32_t cap_lo = 0u, cap_hi = 0u, free_lo = 0u, free_hi = 0u;
    mul32_64(total_clusters, cluster_bytes, &cap_lo, &cap_hi);
    mul32_64(free_clusters, cluster_bytes, &free_lo, &free_hi);

    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    p = put_le16(p, 0x0004u);     // RemovableRAM
    p = put_le16(p, 0x0003u);     // DCF
    p = put_le16(p, 0x0001u);     // Read-Only without Object Deletion
    p = put_le32(p, cap_lo);
    p = put_le32(p, cap_hi);
    p = put_le32(p, free_lo);
    p = put_le32(p, free_hi);
    p = put_le32(p, 0xFFFFFFFFu); // FreeSpaceInImages (unused)
    p = put_ptp_str(p, "SD Card");
    *p++ = 0u;                    // VolumeLabel ("")

    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

// --- Canon EOS 0x91xx tethering (live Av/Tv/ISO/EV/WB/Mode + 0x9116 GetEvent + 0x9110 SetDevicePropValueEx) ---

static const uint8_t eos_third[3] = { 0u, 3u, 5u };
static const uint8_t eos_wb_s2e[8] = { 0u, 1u, 8u, 2u, 3u, 4u, 5u, 6u }; // Sigma WB 1..8 -> Canon EOS WB
// Sigma 21-entry ISO code table (DP1M 0xA027BB9A, DP2M 0xA027B53A, DP3M 0xA027BF7A): Auto, 50, 100..6400 (1/3 EV)
static const uint8_t eos_iso_sig[21] = {
    0x01u, 0x06u, 0x02u, 0x0Au, 0x0Bu, 0x03u, 0x0Cu, 0x0Du, 0x04u, 0x0Eu, 0x0Fu,
    0x05u, 0x10u, 0x11u, 0x07u, 0x12u, 0x13u, 0x08u, 0x14u, 0x15u, 0x09u,
};
static const uint8_t eos_iso_val[21] = {
    0x00u, 0x40u, 0x48u, 0x4Bu, 0x4Du, 0x50u, 0x53u, 0x55u, 0x58u, 0x5Bu, 0x5Du,
    0x60u, 0x63u, 0x65u, 0x68u, 0x6Bu, 0x6Du, 0x70u, 0x73u, 0x75u, 0x78u,
};
static const uint16_t eos_dyn_ids[EOS_DYN_PROPS] = {
    0xD101u, 0xD102u, 0xD103u, 0xD104u, 0xD105u, 0xD109u, 0xD11Cu, 0xD1B0u, 0xD1B1u,
};

static __attribute__((noinline)) USB_EOS uint8_t eos_steps_to_apex(int32_t steps) {
    if (steps < -30) steps = -30;
    if (steps > 90)  steps = 90;
    uint32_t u = (uint32_t)(steps + 30);
    uint32_t q = 0u;
    while (u >= 3u) { u -= 3u; q++; }
    return (uint8_t)((((int32_t)q - 10) << 3) + (int32_t)eos_third[u]);
}

static __attribute__((noinline)) USB_TEXT int32_t eos_apex_to_steps(int32_t s) {
    int32_t q = s >> 3;
    uint32_t rem = (uint32_t)(s & 7);
    return q * 3 + (rem >= 5u ? 2 : (rem >= 2u ? 1 : 0));
}

static __attribute__((noinline)) USB_FOC void eos_sample_live(uint32_t out[EOS_DYN_PROPS]) {
    static const uint8_t mode_map[4]   = { 3u, 1u, 2u, 0u };     // menu 0x05: 0=M, 1=S, 2=A, 3=P -> EOS M(3)/Tv(1)/Av(2)/P(0)
    static const uint8_t active_map[5] = { 0u, 3u, 0u, 2u, 1u }; // nv+0x3C: 1=M, 2=P, 3=A, 4=S -> EOS M(3)/P(0)/Av(2)/Tv(1)
    uint32_t av_i = stock_av_get();
    uint32_t tv_i = stock_tv_get();
    uint32_t iso  = stock_iso_get();
    uint32_t ev_i = stock_get_exp_comp();
    uint32_t m    = stock_get_expo_mode();
    uint32_t wb   = stock_wb_get();

    out[0] = (uint32_t)(uint8_t)(0x20u + eos_steps_to_apex(av_i > 0u ? (int32_t)av_i - 1 : 0));
    out[1] = (uint32_t)(uint8_t)(0x10u + eos_steps_to_apex(tv_i > 0u ? (int32_t)tv_i - 1 : 24));
    uint32_t iso_eos = 0u;
    for (uint32_t i = 0u; i < 21u; i++) {
        if (eos_iso_sig[i] == (iso & 0xFFu)) { iso_eos = eos_iso_val[i]; break; }
    }
    out[2] = iso_eos;
    int32_t ev_s = ev_i <= 24u ? (int32_t)ev_i - 9 : (ev_i <= 30u ? (int32_t)ev_i - 40 : 0);
    out[3] = eos_steps_to_apex(ev_s);
    if (m < 4u) {
        out[4] = mode_map[m];
    } else {
        uint32_t am = REG8(M_NV_BLOCK + 0x3Cu);
        out[4] = am < 5u ? active_map[am] : 0u;
    }
    out[5] = (wb >= 1u && wb <= 8u) ? eos_wb_s2e[wb - 1u] : 0u;
    out[6] = eos.cap_dest;
    out[7] = eos.evf_out;
    out[8] = eos.evf_mode;
}

static __attribute__((noinline)) USB_FOC uint8_t *eos_put_prop(uint8_t *p, uint32_t prop, uint32_t val) {
    p = put_le32(p, 16u);
    p = put_le32(p, 0xC189u);
    p = put_le32(p, prop);
    return put_le32(p, val);
}

static __attribute__((noinline)) USB_EOS uint8_t *eos_put_avail(uint8_t *p, uint32_t prop, int32_t s0, uint32_t cnt, uint32_t base, const uint8_t *lut) {
    p = put_le32(p, 20u + (cnt << 2));
    p = put_le32(p, 0xC18Au);
    p = put_le32(p, prop);
    p = put_le32(p, 3u);
    p = put_le32(p, cnt);
    for (uint32_t i = 0u; i < cnt; i++)
        p = put_le32(p, lut ? (uint32_t)lut[i] : (uint32_t)(uint8_t)(base + eos_steps_to_apex(s0 + (int32_t)i)));
    return p;
}

static __attribute__((noinline)) USB_EOS void eos_get_event(uint8_t *tx) {
    static const struct { uint16_t id; uint32_t val; } stat_props[6] = {
        { 0xD116u, 0x80000218u }, // ModelID: EOS 5D Mark II
        { 0xD11Bu, 999u },        // AvailableShots
        { 0xD107u, 3u },          // Evaluative metering
        { 0xD108u, 3u },          // MF (avoids 500ms EDSDK AF wait)
        { 0xD120u, 0x00130000u }, // Large Fine JPEG
        { 0xD111u, 2u },          // BatteryPower (overridden live below)
    };
    static const uint8_t dest_list[3] = { 2u, 4u, 6u };

    if (eos.magic != EOS_MAGIC)
        eos_reset_session(1u);

    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;
    uint32_t cur[EOS_DYN_PROPS];
    eos_sample_live(cur);

    uint32_t dump = eos.init_dump;
    uint16_t dm = eos.dirty_mask;
    eos.init_dump = 0u;
    eos.dirty_mask = 0u;

    if (dump) {
        uint16_t mv = 0u;
        uint32_t bat = (stock_bat_mv(&mv) == 0 && mv != 0u) ? (mv >= 3700u ? 2u : (mv >= 3500u ? 1u : 0u)) : 2u;
        for (uint32_t i = 0u; i < 6u; i++)
            p = eos_put_prop(p, stat_props[i].id, i == 5u ? bat : stat_props[i].val);
    }

    for (uint32_t i = 0u; i < EOS_DYN_PROPS; i++) {
        if (dump || (dm & (1u << i)) || cur[i] != eos.last_val[i]) {
            eos.last_val[i] = cur[i];
            p = eos_put_prop(p, eos_dyn_ids[i], cur[i]);
        }
    }

    if (dump) {
        static const uint8_t evf_out_list[4]  = { 0u, 1u, 2u, 3u };
        static const uint8_t evf_mode_list[2] = { 0u, 1u };
        p = eos_put_avail(p, 0xD101u, 0, 16u, 0x20u, (const uint8_t *)0);  // Av f/2.8..f/16
        p = eos_put_avail(p, 0xD102u, 0, 49u, 0x10u, (const uint8_t *)0);  // Tv 30s..1/2000s
        p = eos_put_avail(p, 0xD103u, 0, 21u, 0u, eos_iso_val);            // ISO Auto, 50, 100..6400
        p = eos_put_avail(p, 0xD104u, -9, 19u, 0u, (const uint8_t *)0);    // EV -3..+3
        p = eos_put_avail(p, 0xD109u, 0, 8u, 0u, eos_wb_s2e);
        p = eos_put_avail(p, 0xD11Cu, 0, 3u, 0u, dest_list);
        p = eos_put_avail(p, 0xD1B0u, 0, 4u, 0u, evf_out_list);
        p = eos_put_avail(p, 0xD1B1u, 0, 2u, 0u, evf_mode_list);
    }

    if (eos.cap_dest & 4u) {
        for (uint32_t i = 0u; i < EOS_CAP_SLOTS; i++) {
            uint32_t irq = hw_irq_save();
            if (eos.cap[i].pending == 1u) {
                eos.cap[i].pending = 2u;
                const char *fn = eos_basename(eos.cap[i].path);
                uint32_t fl = 0u;
                while (fn[fl] && fl < 31u) fl++;
                uint32_t rsz = (0x1Cu + fl + 1u + 3u) & ~3u;
                p = put_le32(p, rsz);
                p = put_le32(p, 0xC186u);           // RequestObjectTransfer (libgphoto2 PTP_cee_OI_* layout)
                p = put_le32(p, eos.cap[i].handle); // +0x08: ObjectHandle
                p = put_le32(p, 0x3801u);           // +0x0C: ObjectFormat (EXIF/JPEG)
                p = put_le32(p, 0u);                // +0x10: reserved
                p = put_le32(p, eos.cap[i].size);   // +0x14: ObjectSize
                p = put_le32(p, 0u);                // +0x18: reserved
                for (uint32_t k = 0u; k < rsz - 0x1Cu; k++)
                    *p++ = k < fl ? (uint8_t)fn[k] : 0u;
            }
            hw_irq_restore(irq);
        }
    }

    p = put_le32(p, 8u);
    p = put_le32(p, 0u);
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
}

static __attribute__((noinline)) USB_EOS void eos_set_prop(void) {
    uint8_t *rxbuf = (uint8_t *)0;
    uint16_t err = 0x2002u;
    if (stock_ptp_recv_data(&rxbuf, &err) < 12 || !rxbuf) {
        stock_ptp_send_resp(err);
        return;
    }
    if (eos.magic != EOS_MAGIC)
        eos_reset_session(1u);

    uint32_t prop = get_le32(rxbuf + 0x10u);
    uint32_t val  = get_le32(rxbuf + 0x14u);
    if (prop == 0xD101u) {
        int32_t s = eos_apex_to_steps((int32_t)(val & 0xFFu) - 0x20);
        if (s >= 0 && s < 16) stock_av_set((uint32_t)s + 1u);
        eos.dirty_mask |= 0x01u;
    } else if (prop == 0xD102u) {
        int32_t s = eos_apex_to_steps((int32_t)(val & 0xFFu) - 0x10);
        if (s >= 0 && s < 49) stock_tv_set((uint32_t)s + 1u);
        eos.dirty_mask |= 0x02u;
    } else if (prop == 0xD103u) {
        uint32_t v = val & 0xFFu;
        for (uint32_t i = 0u; i < 21u; i++) {
            if (eos_iso_val[i] == v) { stock_iso_set(eos_iso_sig[i]); break; }
        }
        eos.dirty_mask |= 0x04u;
    } else if (prop == 0xD104u) {
        int32_t s = eos_apex_to_steps((int8_t)(val & 0xFFu));
        if (s < -15) s = -15;
        if (s > 15) s = 15;
        stock_set_exp_comp(s >= -9 ? (uint32_t)(s + 9) : (uint32_t)(s + 40));
        eos.dirty_mask |= 0x08u;
    } else if (prop == 0xD109u) {
        for (uint32_t i = 0u; i < 8u; i++)
            if (eos_wb_s2e[i] == (val & 0xFFu)) stock_wb_set(i + 1u);
        eos.dirty_mask |= 0x20u;
    } else if (prop == 0xD11Cu) {
        eos.cap_dest = (uint8_t)val;
        eos.dirty_mask |= 0x40u;
    } else if (prop == 0xD1B0u) {
        eos.evf_out = (uint8_t)val;
        eos.dirty_mask |= 0x80u;
    } else if (prop == 0xD1B1u) {
        eos.evf_mode = (uint8_t)val;
        eos.dirty_mask |= 0x100u;
    }
    if (prop >= 0xD101u && prop <= 0xD109u) {
        stock_lv_ev_notify();
        stock_ae_solve_ui();
    }
    stock_ptp_send_resp(0x2001u);
}

// 0x9153 GetViewFinderData: hardware-encode live 640x426 YCC420 LV planes via M6M Im_JPEG into EOS TLV stream
static __attribute__((noinline)) USB_TEXT2 void eos_get_viewfinder(uint8_t *tx) {
    uint32_t y, cb, cr, f;
    do {
        f  = lv_planes.fcnt;
        y  = lv_planes.y;
        cb = lv_planes.cb;
        cr = lv_planes.cr;
    } while (lv_planes.fcnt != f);
    if (y < 0xA0000000u || y >= 0xA8000000u
        || cb < 0xA0000000u || cb >= 0xA8000000u
        || cr < 0xA0000000u || cr >= 0xA8000000u) {
        stock_ptp_send_resp(0xA102u); // ObjectNotReady
        return;
    }
    if (stock_im_jpeg_open(50) != 0) {
        stock_ptp_send_resp(0xA102u);
        return;
    }

    enum { EVF_MAX_JPG = 64800u };
    uint8_t *dst = (uint8_t *)(((uint32_t)(tx + 0x14u) + 63u) & ~63u);

    uint32_t mng[0x4Cu / 4u];
    memset(mng, 0, sizeof mng);
    mng[0]  = (640u << 16) | 320u;           // y_stride=640, c_stride=320 (big-endian)
    mng[1]  = (640u << 16) | 426u;           // width=640, height=426 (3:2 LV)
    mng[3]  = 1u;                            // +0x0C..0x17: per-component Q/Huffman selectors (matches 0xA0033F72)
    mng[4]  = 0x01010101u;
    mng[5]  = 0x01010101u;
    mng[6]  = y;
    mng[7]  = cb;
    mng[8]  = cr;
    mng[9]  = (uint32_t)dst;
    mng[10] = 0x00020000u;                   // +0x29: YCC420 (matches 0xA0033F52 / 0xA00B42F0)
    mng[15] = EVF_MAX_JPG;                   // +0x3C: hardware size cap (bytes >> 9 sectors)

    uint32_t ok = 0u, jsz = 0u;
    for (uint32_t qual = 0x0700u; !ok; qual = 0x0300u) {
        hw_dcache_sync();
        stock_im_jpeg_init();
        stock_im_jpeg_set_qual(qual);        // q_hw = round(q_std50 * 1024 / qual): ~Q72, fallback ~Q35
        int32_t rc = stock_im_jpeg_set_enc(mng);
        if (rc == 0)
            rc = stock_im_jpeg_start_enc(mng);
        jsz = mng[2];
        ok = (rc == 0 && jsz >= 128u && jsz <= EVF_MAX_JPG);
        if (qual == 0x0300u)
            break;
    }
    stock_im_jpeg_close();

    hw_dcache_sync();
    if (!ok || *(const uint16_t *)dst != 0xFFD8u || dst[jsz - 2u] != 0xFFu || dst[jsz - 1u] != 0xD9u) {
        stock_ptp_send_resp(0xA102u);
        return;
    }

    uint8_t *jout = tx + 0x14u;
    // jout <= dst (64B-aligned), so forward copy is overlap-safe
    for (uint32_t i = 0u; i < jsz; i++)
        jout[i] = dst[i];

    put_le32(tx + 0x0Cu, 8u + jsz);
    put_le32(tx + 0x10u, 1u); // Block 1: JPEG image

    static const uint32_t meta[24] = {
        12u, 4u, 1u,                     // Zoom = 1x
        16u, 5u, 0u, 0u,                 // ZoomPosition
        16u, 6u, 0u, 0u,                 // ImagePosition
        12u, 7u, 0u,                     // HistogramStatus
        24u, 8u, 0u, 0u, 640u, 426u,     // VisibleRect
        16u, 0x0Eu, 640u, 426u,          // CoordinateSystem
    };
    uint8_t *p = jout + jsz;
    for (uint32_t i = 0u; i < 24u; i++)
        p = put_le32(p, meta[i]);

    ptp_tx_send_ok(tx, (uint32_t)(p - (tx + 0x0Cu)));
}

static __attribute__((noinline)) USB_EOS uint32_t ptp_eos_dispatch(uint8_t *tx, uint16_t op, uint32_t p1) {
    if (eos.magic != EOS_MAGIC)
        eos_reset_session(1u);

    if (op == 0x9101u) {
        put_le32(tx + 0x0Cu, 1u);
        put_le32(tx + 0x10u, PTP_STORAGE_SD);
        ptp_tx_send_ok(tx, 8u);
        return 1u;
    }
    if (op == 0x9102u) { ptp_get_storage_info_hook(); return 1u; }
    if (op == 0x9103u) { ptp_get_object_info_hook(); return 1u; }
    if (op == 0x9104u) { ptp_get_object_hook(); return 1u; }
    if (op == 0x9107u) { ptp_get_partial_object_hook(); return 1u; }
    if (op == 0x9110u) { eos_set_prop(); return 1u; }
    if (op == 0x9113u) { stock_ptp_send_resp_ex(1u, 0x2001u, eos.remote_mode, 0u, 0u, 0u, 0u); return 1u; }
    if (op == 0x9116u) { eos_get_event(tx); return 1u; }
    if (op == 0x9153u) { eos_get_viewfinder(tx); return 1u; }

    if (op == 0x910Fu || (op == 0x9128u && (p1 == 2u || p1 == 3u))) {
        stock_usb_snap_set(1u);
    } else if (op == 0x9114u) {
        eos.remote_mode = (uint8_t)p1;
        if (p1) eos.init_dump = 1u;
    } else if (op == 0x9115u) {
        eos.event_mode = (uint8_t)p1;
        if (p1) eos.init_dump = 1u;
    } else if (op == 0x9117u || op == 0x9120u) {
        struct eos_cap *c = eos_find_cap(p1);
        if (c) c->pending = 0u;
    } else if (op == 0x9127u) {
        eos.init_dump = 1u;
    } else if (op == 0x9151u) {
        eos.evf_out |= 2u;
        eos.evf_mode = 1u;
        eos.dirty_mask |= 0x180u;
    } else if (op == 0x9152u) {
        eos.evf_out &= (uint8_t)~2u;
        eos.dirty_mask |= 0x80u;
    } else if ((op < 0x9118u || op > 0x911Du) && op != 0x9121u && op != 0x9128u && op != 0x9129u
               && op != 0x9154u && op != 0x9155u && op != 0x9158u && op != 0x9159u) {
        return 0u;
    }
    stock_ptp_send_resp(0x2001u);
    return 1u;
}

// on-camera USB/PTP debug & control bridge (0x9501..0x9504; active in both PTP and EOS modes)
static __attribute__((noinline)) USB_TEXT2 void ptp_dbg_info(uint8_t *tx) {
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;
    uint16_t mv = 0u;
    int8_t tc = -128;
    stock_bat_mv(&mv);
    stock_imager_temp(&tc);
    p = put_le32(p, 0x314D3244u);                                    // "D2M1" bridge protocol v1
    p = put_le32(p, (M_USB_MODEL_DIGIT << 8) | M_USB_VER_MINOR);     // e.g. 0x3235 = DP2M 1.05
    p = put_le32(p, app_get_ms());
    p = put_le32(p, stock_ui_screen_id());
    p = put_le32(p, stock_get_cm());
    p = put_le32(p, stock_get_grid());
    p = put_le32(p, stock_get_expo_mode());
    p = put_le32(p, stock_get_exp_comp());
    p = put_le32(p, stock_get_focus_mode());
    p = put_le32(p, (uint32_t)stock_focus_get_pos());
    p = put_le32(p, M_NV_BLOCK);
    p = put_le32(p, M_OSD_CLUT);
    p = put_le32(p, (uint32_t)OSD0_FB);
    p = put_le32(p, ARGB_FB_ADDR);
    p = put_le32(p, lv_planes.y);
    p = put_le32(p, lv_planes.cb);
    p = put_le32(p, lv_planes.cr);
    p = put_le32(p, lv_planes.fcnt);
    p = put_le32(p, (uint32_t)mv);
    p = put_le32(p, (uint32_t)(int32_t)tc);
    p = put_le32(p, stock_shutter_cnt());
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
}

// MPU-verified uncached MMIO ranges (MPU R0 AP=RW; R4=0x40000000..0x5FFFFFFF & R5=0xD0000000..0xDFFFFFFF have AP=0)
static __attribute__((noinline)) USB_X3F uint32_t dbg_mmio_ok(uint32_t va, uint32_t end) {
    return (va >= 0x60000000u && end <= 0x60080000u)   // Milbeaut ISP (PRO/B2Y/DISP/JPEG/AFN)
        || (va >= 0x74000000u && end <= 0x74100000u)   // Companion FPGA parallel bus window
        || (va >= 0x90000000u && end <= 0x90010000u)   // Board GPIO / I/O control
        || (va >= 0xC0000000u && end <= 0xD0000000u);  // Peripherals / F_USB20 / SDIO
}

static __attribute__((noinline)) USB_EOS void ptp_dbg_read_mem(uint8_t *tx, uint32_t va, uint32_t len, uint32_t flags) {
    uint32_t end = va + len;
    if (len == 0u || len > PTP_GPO_FIRST_MAX || end < va) {
        stock_ptp_send_resp(0x201Du); // InvalidParameter
        return;
    }
    uint8_t *dst = tx + 0x0Cu;
    if (end <= 0x00001000u) {
        memcpy(dst, (const void *)va, len);
    } else if (va >= 0xA0000000u && end <= 0xB0000000u) {
        hw_dcache_clean_inv_range((const void *)va, len);
        memcpy(dst, (const void *)va, len);
    } else if (flags == 0x4D4D494Fu && ((va | len) & 3u) == 0u && dbg_mmio_ok(va, end)) {
        for (uint32_t i = 0u; i < len; i += 4u)
            *(uint32_t *)(dst + i) = REG32(va + i);
    } else {
        stock_ptp_send_resp(0x201Du);
        return;
    }
    ptp_tx_send_ok(tx, len);
}

// 0x9505 Dp2mFwStage: USB -> SD firmware staging with full D-cache-invalidated SD read-back CRC-32 verification.
// Lives in the 11,040 B X3F flash cave; pairs with stock_screen_goto(0x3B) (0x9504(1, 0x3B)) and optional
// stock_screen_post(4, 0x12) (0x9504(2, 4, 0x12)) so the stock updater enforces its own battery/card/version
// checks (can_update == 1), flashes M5 + M6M, and reboots cleanly.
static struct {
    uint32_t magic;
    int32_t  fd;
    uint32_t expected;
    uint32_t written;
    char     path[24];
} fw_stage;

static const uint32_t crc32_nib[16] __attribute__((section(".x3f_rodata"))) = {
    0x00000000u, 0x1DB71064u, 0x3B6E20C8u, 0x26D930ACu,
    0x76DC4190u, 0x6B6B51F4u, 0x4DB26158u, 0x5005713Cu,
    0xEDB88320u, 0xF00F9344u, 0xD6D6A3E8u, 0xCB61B38Cu,
    0x9B64C2B0u, 0x86D3D2D4u, 0xA00AE278u, 0xBDBDF21Cu,
};

static __attribute__((noinline)) USB_X3F uint32_t crc32_update(uint32_t crc, const uint8_t *p, uint32_t n) {
    for (uint32_t i = 0u; i < n; i++) {
        crc ^= (uint32_t)p[i];
        crc = (crc >> 4) ^ crc32_nib[crc & 0xFu];
        crc = (crc >> 4) ^ crc32_nib[crc & 0xFu];
    }
    return crc;
}

static __attribute__((noinline)) USB_X3F int32_t ptp_recv_into(uint8_t *buf, uint32_t max_len) {
    int32_t n;
    do {
        n = stock_usb_rx_packet(buf);
        if (n < 0) return -1;
    } while (n == 0);
    if (n < 12) return -1;
    uint32_t total = get_le32(buf);
    uint16_t ctype = (uint16_t)buf[4] | ((uint16_t)buf[5] << 8);
    if (ctype != 2u || total < 12u || total > max_len)
        return -1;
    uint32_t mp = stock_usb_ep_maxpkt(1u);
    if (mp == 0u) mp = 512u;
    uint32_t got = (uint32_t)n;
    if (got >= total) {
        stock_usb_rx_done();
        return (int32_t)total;
    }
    while (got < total) {
        if (got + mp > 0x10000u)
            return -1;
        int32_t r = stock_usb_rx_packet(buf + got);
        if (r < 0) return -1;
        if (r == 0) break;
        got += (uint32_t)r;
        if ((uint32_t)r < mp) break;
    }
    return got == total ? (int32_t)total : -1;
}

static __attribute__((noinline)) USB_X3F void ptp_fw_stage_reset(void) {
    if (fw_stage.magic == 0x46575331u && fw_stage.fd >= 0) {
        stock_mdf_close(fw_stage.fd);
    }
    fw_stage.magic    = 0x46575331u;
    fw_stage.fd       = -1;
    fw_stage.expected = 0u;
    fw_stage.written  = 0u;
    fw_stage.path[0]  = '\0';
}

static __attribute__((noinline)) USB_X3F void ptp_fw_stage(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3) {
    // stock tx buffer is exactly 64 KiB (live PTP table starts at tx + 0x10000); leave 1012 B USB packet guard
    enum { FW_CHUNK_MAX = 0xFC00u };
    if (fw_stage.magic != 0x46575331u) {
        fw_stage.magic    = 0x46575331u;
        fw_stage.fd       = -1;
        fw_stage.expected = 0u;
        fw_stage.written  = 0u;
        fw_stage.path[0]  = '\0';
    }

    if (sub == 1u) { // BEGIN: p2 = version (e.g. 200 -> 2.00), p3 = total_size
        uint32_t min_ver = 100u + (uint32_t)(M_USB_VER_MINOR - '0');
        if (p2 < min_ver || p2 > 999u || p3 < 0x100u || p3 > 0x02000000u) {
            stock_ptp_send_resp(0x201Du); // InvalidParameter
            return;
        }
        ptp_fw_stage_reset();
        uint32_t maj = 0u, rem = p2;
        while (rem >= 100u) { rem -= 100u; maj++; }
        uint32_t m1 = 0u;
        while (rem >= 10u) { rem -= 10u; m1++; }
        uint32_t m0 = rem;
        char *d = fw_stage.path;
        d[0] = 'I'; d[1] = ':'; d[2] = '\\';
        d[3] = 'D'; d[4] = 'P'; d[5] = (char)M_USB_MODEL_DIGIT; d[6] = 'M'; d[7] = 'V';
        d[8]  = (char)('0' + maj);
        d[9]  = (char)('0' + m1);
        d[10] = (char)('0' + m0);
        d[11] = '.'; d[12] = 'b'; d[13] = 'i'; d[14] = 'n'; d[15] = '\0';
        int32_t fd = stock_mdf_create(fw_stage.path, 0u);
        if (fd < 0) {
            stock_ptp_send_resp(0x2002u); // GeneralError
            return;
        }
        fw_stage.fd       = fd;
        fw_stage.expected = p3;
        fw_stage.written  = 0u;
        stock_ptp_send_resp(0x2001u);
        return;
    }

    if (sub == 2u) { // WRITE: p2 = byte offset, Data-OUT = payload (<= 64 KiB)
        int32_t tot = ptp_recv_into(tx, FW_CHUNK_MAX + 12u);
        if (tot < 12 || fw_stage.fd < 0 || p2 != fw_stage.written) {
            stock_ptp_send_resp(tot < 12 ? 0x2007u : 0x201Du);
            return;
        }
        uint32_t plen = (uint32_t)(tot - 12);
        if (plen == 0u || fw_stage.written + plen > fw_stage.expected) {
            stock_ptp_send_resp(0x201Du);
            return;
        }
        const uint8_t *pay = tx + 12;
        if (fw_stage.written == 0u) {
            // enforce SIGMA.CO + model match (DP1M/DP2M/DP3M) + stage flags 0x31 + FUJITSU! header
            static const char sig[9] __attribute__((section(".x3f_rodata"))) = "SIGMA.CO";
            static const char fuj[9] __attribute__((section(".x3f_rodata"))) = "FUJITSU!";
            uint32_t ok = (plen >= 0x88u && pay[8] == 'D' && pay[9] == 'P'
                           && pay[10] == (uint8_t)M_USB_MODEL_DIGIT && pay[11] == 'M'
                           && pay[0x70] == 0x31u);
            for (uint32_t i = 0u; i < 8u && ok; i++)
                if (pay[i] != (uint8_t)sig[i] || pay[0x80u + i] != (uint8_t)fuj[i]) ok = 0u;
            if (!ok) {
                ptp_fw_stage_reset();
                stock_ptp_send_resp(0x201Du);
                return;
            }
        }
        hw_dcache_clean_range(pay, plen);
        uint32_t got = 0u;
        if (stock_mdf_write(fw_stage.fd, pay, plen, &got) != 0 || got != plen) {
            ptp_fw_stage_reset();
            stock_ptp_send_resp(0x2002u);
            return;
        }
        fw_stage.written += got;
        stock_ptp_send_resp_ex(1u, 0x2001u, fw_stage.written, 0u, 0u, 0u, 0u);
        return;
    }

    if (sub == 3u) { // FINISH_VERIFY: close, re-open from SD, read back with D-cache invalidation & CRC-32
        if (fw_stage.fd < 0 || fw_stage.written != fw_stage.expected) {
            ptp_fw_stage_reset();
            stock_ptp_send_resp(0x2007u); // IncompleteTransfer
            return;
        }
        stock_mdf_close(fw_stage.fd);
        fw_stage.fd = -1;

        int32_t fd = stock_mdf_open(fw_stage.path, 0u, 0u);
        if (fd < 0) {
            stock_ptp_send_resp(0x2002u);
            return;
        }
        uint32_t crc = 0xFFFFFFFFu;
        uint32_t total_read = 0u;
        for (;;) {
            uint32_t got = 0u;
            hw_dcache_sync();
            int32_t rc = stock_mdf_read(fd, tx, FW_CHUNK_MAX, &got);
            hw_dcache_sync();
            if (rc == -501 && got == 0u) break; // real silicon MDF_ERR_EOF (DP2M 0xA00B8698: mvn r0, #500)
            if (rc != 0) {
                stock_mdf_close(fd);
                stock_ptp_send_resp(0x2002u);
                return;
            }
            if (got == 0u) break;
            crc = crc32_update(crc, tx, got);
            total_read += got;
        }
        stock_mdf_close(fd);
        crc ^= 0xFFFFFFFFu;

        uint8_t *p = tx + 0x0Cu;
        p = put_le32(p, total_read);
        p = put_le32(p, crc);
        ptp_tx_send_ok(tx, 8u);
        return;
    }

    if (sub == 4u) { // ABORT
        ptp_fw_stage_reset();
        stock_ptp_send_resp(0x2001u);
        return;
    }

    stock_ptp_send_resp(0x201Du);
}

// 0x9506 Dp2mRegIO: direct live Companion FPGA (0x00..0xF3) and Foveon F20 Imager (0x00..0xFA) register RPC
static __attribute__((noinline)) USB_X3F void ptp_dbg_reg_io(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3) {
    uint8_t val = 0u;
    uint8_t *dst = tx + 0x0Cu;
    if (sub == 1u) { // FPGA read single
        if (p2 >= 0xF4u) { stock_ptp_send_resp(0x201Du); return; }
        if (stock_fpga_read_reg(p2, &val) != 0) { stock_ptp_send_resp(0x2002u); return; }
        stock_ptp_send_resp_ex(1u, 0x2001u, val, 0u, 0u, 0u, 0u);
        return;
    }
    if (sub == 2u) { // FPGA write single
        if (p2 >= 0xF4u || p3 > 0xFFu) { stock_ptp_send_resp(0x201Du); return; }
        stock_ptp_send_resp(stock_fpga_write_reg(p2, p3) == 0 ? 0x2001u : 0x2002u);
        return;
    }
    if (sub == 3u) { // FPGA dump all (244 regs)
        for (uint32_t i = 0u; i < 0xF4u; i++) {
            uint8_t b = 0u;
            if (stock_fpga_read_reg(i, &b) != 0) { stock_ptp_send_resp(0x2002u); return; }
            dst[i] = b;
        }
        ptp_tx_send_ok(tx, 0xF4u);
        return;
    }
    if (sub == 4u) { // Imager read single
        if (p2 >= 0xFBu) { stock_ptp_send_resp(0x201Du); return; }
        if (stock_imager_read_reg(p2, &val) != 0) { stock_ptp_send_resp(0x2002u); return; }
        stock_ptp_send_resp_ex(1u, 0x2001u, val, 0u, 0u, 0u, 0u);
        return;
    }
    if (sub == 5u) { // Imager write single
        if (p2 >= 0xFBu || p3 > 0xFFu) { stock_ptp_send_resp(0x201Du); return; }
        stock_ptp_send_resp(stock_imager_write_reg(p2, p3) == 0 ? 0x2001u : 0x2002u);
        return;
    }
    if (sub == 6u) { // Imager dump all (251 regs)
        for (uint32_t i = 0u; i < 0xFBu; i++) {
            uint8_t b = 0u;
            if (stock_imager_read_reg(i, &b) != 0) { stock_ptp_send_resp(0x2002u); return; }
            dst[i] = b;
        }
        ptp_tx_send_ok(tx, 0xFBu);
        return;
    }
    stock_ptp_send_resp(0x201Du);
}

USB_TEXT2 void ptp_default_hook(void) {
    uint32_t st = M_USB_PTP_STATE;
    const uint8_t *rx = *(uint8_t *const *)(st + 0x1Cu);
    uint8_t *tx = *(uint8_t *const *)(st + 0x18u);
    uint16_t op = *(const uint16_t *)(rx + 0x06u);
    uint16_t nparams = *(const uint16_t *)(st + 0x0Cu);
    uint32_t p1 = nparams >= 1u ? bswap32(*(const uint32_t *)(rx + 0x0Cu)) : 0u;
    uint32_t p2 = nparams >= 2u ? bswap32(*(const uint32_t *)(rx + 0x10u)) : 0u;
    uint32_t p3 = nparams >= 3u ? bswap32(*(const uint32_t *)(rx + 0x14u)) : 0u;

    if ((op & 0xFF00u) == 0x9100u && nv_get_usb_mode() == 2u) {
        if (ptp_eos_dispatch(tx, op, p1))
            return;
    }
    if (op == 0x9501u) {
        ptp_dbg_info(tx);
        return;
    }
    if (op == 0x9502u) {
        ptp_dbg_read_mem(tx, p1, p2, p3);
        return;
    }
    if (op == 0x9503u) {
        if ((p3 == 0x4D4D4902u || p3 == 0x4D4D4904u)) {
            uint32_t w = p3 & 0xFFu;
            uint32_t end = p1 + w;
            if (end < p1 || (p1 & (w - 1u)) != 0u || !dbg_mmio_ok(p1, end)) {
                stock_ptp_send_resp(0x201Du);
                return;
            }
            if (w == 2u) REG16(p1) = (uint16_t)p2;
            else REG32(p1) = p2;
            stock_ptp_send_resp(0x2001u);
            return;
        }
        if (p1 < 0xA0700000u || p1 > 0xA8000000u - p3 || (p3 != 1u && p3 != 2u && p3 != 4u) || (p1 & (p3 - 1u)) != 0u) {
            stock_ptp_send_resp(0x201Du);
            return;
        }
        if (p3 == 1u) REG8(p1) = (uint8_t)p2;
        else if (p3 == 2u) REG16(p1) = (uint16_t)p2;
        else REG32(p1) = p2;
        hw_dcache_clean_range((const void *)p1, p3);
        stock_ptp_send_resp(0x2001u);
        return;
    }
    if (op == 0x9504u) {
        if (p1 == 1u) stock_screen_goto(p2);
        else if (p1 == 2u) stock_screen_post(p2, p3);
        else if (p1 == 3u) stock_afif_move_relative(p2, p3, 1u);
        else if (p1 == 4u) stock_lv_refresh();
        else if (p1 == 5u) hw_dcache_clean();
        else {
            stock_ptp_send_resp(0x201Du);
            return;
        }
        stock_ptp_send_resp(0x2001u);
        return;
    }
    if (op == 0x9505u) {
        ptp_fw_stage(tx, p1, p2, p3);
        return;
    }
    if (op == 0x9506u) {
        ptp_dbg_reg_io(tx, p1, p2, p3);
        return;
    }
    stock_ptp_send_resp(0x2005u);
}

// USB cable debouncer & VBUS latch (>=25 ms tick from cable poll), plus AV-out suppression
enum {
    USB_CABLE_MAGIC = 0x55534231u,
    USB_ON_TICKS    = 2u,
    USB_OFF_TICKS   = 16u,
};

static struct {
    volatile uint32_t magic;
    volatile uint8_t usb_latched;
    uint8_t usb_on_cnt;
    uint8_t usb_off_cnt;
} cable;

USB_TEXT void usb_boot_reset(void) {
    cable.magic = 0u;
    cable.usb_latched = 0u;
    cable.usb_on_cnt = 0u;
    cable.usb_off_cnt = 0u;
    cable.magic = USB_CABLE_MAGIC;
    eos_reset_session(1u);
}

static USB_TEXT void cable_state_check(void) {
    if (cable.magic != USB_CABLE_MAGIC)
        usb_boot_reset();
}

USB_TEXT uint32_t usb_cable_hook(void) {
    cable_state_check();
    if (stock_is_usb_cable() == 1u) {
        cable.usb_off_cnt = 0u;
        if (!cable.usb_latched) {
            if (++cable.usb_on_cnt >= USB_ON_TICKS) {
                cable.usb_on_cnt = USB_ON_TICKS;
                cable.usb_latched = 1u;
            }
        }
    } else {
        cable.usb_on_cnt = 0u;
        if (cable.usb_latched) {
            if (++cable.usb_off_cnt >= USB_OFF_TICKS) {
                cable.usb_off_cnt = 0u;
                cable.usb_latched = 0u;
            }
        }
    }
    return cable.usb_latched;
}

USB_CODE uint32_t av_cable_hook(void) {
    return 0u;
}

USB_CODE uint32_t usb_vbus_hook(void) {
    if (cable.magic == USB_CABLE_MAGIC && cable.usb_latched)
        return 1u;
    return stock_is_mwusb_vbus();
}

// Screen 0x3B firmware updater pre-flight cable check: stock refuses while USB is plugged in (err 0x08
// "Connecting cable.") because stock USB is MSC (host mounts the SD card). In PTP/EOS mode the host
// never mounts SD as a block device, so mask only bit 31 (USB cable) while keeping MSC, AV (bit 26),
// Remote (bit 27), battery, version, and external-flash checks intact.
USB_X3F void fw_upd_cable_flags_impl(uint32_t *out) {
    stock_get_cable_flags(out);
    if (nv_get_usb_mode() != 0u)
        *out &= ~0x80000000u;
}
