#include "dp2m.h"

#define USB_TEXT  __attribute__((section(".lv_mcas"), minsize))
#define USB_TEXT2 __attribute__((section(".exif_text"), minsize))
#define USB_CODE  __attribute__((section(".code_text"), minsize))

// synthetic PTP Association handles: low16 == 0 never collides with stock file handles ((f<<16)|k, k>=1)
enum {
    PTP_STORAGE_SD    = 0x00010001u,
    PTP_DCIM_HANDLE   = 0x10000000u,
    PTP_MAX_HANDLES   = 9999u,
    PTP_GPO_FIRST_MAX = 0xFFF4u,     // 64 KiB TX buffer minus 12-byte PTP Data header (matches GetObject)
};

static inline uint32_t bswap32(uint32_t x) {
    return ((x & 0xFFu) << 24) | ((x & 0xFF00u) << 8) | ((x >> 8) & 0xFF00u) | (x >> 24);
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

// return stock factory mode (2) when set, else persistent NVRAM USB mode (0=MSC, 1=PTP)
USB_CODE uint32_t usb_mode_hook(void) {
    uint32_t m = stock_get_usb_mode();
    return m == 2u ? 2u : nv_get_usb_mode();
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
        *reply_len = n;
        return 0;
    }
    if (req == 0x66u && bm == 0x21u && wval == 0u && widx == 0u && wlen == 0u) {
        stock_ptp_reset();
        return 0;
    }
    if (req == 0x64u && bm == 0x21u && wval == 0u && widx == 0u && wlen == 6u && buf) {
        return 0;
    }
    return -1;
}

// bus reset & disconnect callback: reset PTP state for both class 2 (PTP+DPS) and class 3 (pure PTP)
USB_TEXT void usb_ptp_reset_hook(uint32_t cls, uint8_t *class_state) {
    if (cls == 2u || cls == 3u) {
        class_state[2] = 0u;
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

// return first non-zero file handle in DCF folder f, or 0 if folder is empty
static USB_TEXT2 uint32_t ptp_folder_first_handle(uint32_t dcf_base, uint32_t handles, uint32_t f) {
    uint32_t entry = dcf_base + 0x37D40u + (f << 2);
    int16_t start = *(const int16_t *)(entry + 0x14u);
    int16_t count = *(const int16_t *)(entry + 0x16u);
    if (start < 0 || count <= 0)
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
    if (start < 0 || count <= 0)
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
        // all objects in storage: emit parents before children (DCIM -> DCF folders -> files)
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
        // root-level objects only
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
    stock_ptp_send_data(4u + (cnt << 2));
    stock_ptp_send_resp(0x2001u);
    return 0u;
}

// extract real DCF folder name from first file's FAT path (e.g. "A:/DCIM/100SIGMA/SDIM0001.JPG" -> "100SIGMA")
static USB_TEXT void ptp_folder_name(uint32_t f, uint32_t first_h, char out[32]) {
    char path[128];
    path[0] = '\0';
    stock_dcf_select(0u, 1u, 0u);
    if (stock_dcf_get_path(first_h, (const char *)0, path) == 0) {
        int32_t last_sep = -1, prev_sep = -1;
        for (int32_t i = 0; i < 127 && path[i]; i++) {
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

static USB_TEXT uint32_t ptp_send_assoc_info(uint32_t parent, const char *name) {
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    p = put_le32(p, PTP_STORAGE_SD); // +0x00 StorageID
    p = put_le16(p, 0x3001u);        // +0x04 ObjectFormat (Association)
    p = put_le16(p, 0x0000u);        // +0x06 ProtectionStatus
    p = put_le32(p, 0u);             // +0x08 ObjectCompressedSize
    p = put_le16(p, 0u);             // +0x0C ThumbFormat
    p = put_le32(p, 0u);             // +0x0E ThumbCompressedSize
    p = put_le32(p, 0u);             // +0x12 ThumbPixWidth
    p = put_le32(p, 0u);             // +0x16 ThumbPixHeight
    p = put_le32(p, 0u);             // +0x1A ImagePixWidth
    p = put_le32(p, 0u);             // +0x1E ImagePixHeight
    p = put_le32(p, 0u);             // +0x22 ImageBitDepth
    p = put_le32(p, parent);         // +0x26 ParentObject
    p = put_le16(p, 0x0001u);        // +0x2A AssociationType (GenericFolder)
    p = put_le32(p, 0u);             // +0x2C AssociationDesc
    p = put_le32(p, 0u);             // +0x30 SequenceNumber
    p = put_ptp_str(p, name);        // +0x34 Filename
    *p++ = 0u;                       // CaptureDate ("")
    *p++ = 0u;                       // ModificationDate ("")
    *p++ = 0u;                       // Keywords ("")

    stock_ptp_send_data((uint32_t)(p - start));
    stock_ptp_send_resp(0x2001u);
    return 0u;
}

// GetObjectInfo (0x1008): serve synthetic 0x3001 Association info for DCIM & DCF folders, delegate files to stock
USB_TEXT uint32_t ptp_get_object_info_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));

    if (handle == PTP_DCIM_HANDLE) {
        uint32_t dcf_base = 0u, handles = 0u, f_lo = 0u, f_hi = 0u;
        if (ptp_dcf_range(&dcf_base, &handles, &f_lo, &f_hi)) {
            for (uint32_t f = f_lo; f <= f_hi; f++) {
                if (ptp_folder_first_handle(dcf_base, handles, f) != 0u)
                    return ptp_send_assoc_info(0u, "DCIM");
            }
        }
        stock_ptp_send_resp(0x2009u); // InvalidObjectHandle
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
                return ptp_send_assoc_info(PTP_DCIM_HANDLE, name);
            }
        }
        stock_ptp_send_resp(0x2009u); // InvalidObjectHandle
        return 1u;
    }

    return stock_ptp_get_object_info();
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
    }
    stock_ptp_send_data(len);
}

// GetPartialObject first-chunk clamp: raise stock 0x3F4 (1 KiB) to 0xFFF4 (64 KiB - 12B, matching GetObject)
USB_CODE uint32_t ptp_gpo_first_chunk_hook(uint32_t stock_max, uint32_t *rem) {
    (void)stock_max;
    return stock_ptp_chunk_clamp(PTP_GPO_FIRST_MAX, rem);
}

// clean PTP 1.0 DeviceInfo: 11 valid ops, 3 formats (Association, EXIF/JPEG, AVI), trimmed model, version & serial
USB_TEXT uint32_t ptp_get_devinfo_hook(void) {
    static const uint16_t ops[11] = {
        0x1001u, 0x1002u, 0x1003u, 0x1004u, 0x1005u, 0x1006u,
        0x1007u, 0x1008u, 0x1009u, 0x100Au, 0x101Bu,
    };
    static const uint16_t fmts[3] = { 0x3001u, 0x3801u, 0x300Au };

    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    p = put_le16(p, 100u);        // StandardVersion 1.00
    p = put_le32(p, 0u);          // VendorExtensionID
    p = put_le16(p, 0u);          // VendorExtensionVersion
    *p++ = 0u;                    // VendorExtensionDesc ("")
    p = put_le16(p, 0u);          // FunctionalMode (standard)

    p = put_le32(p, 11u);         // OperationsSupported
    for (uint32_t i = 0u; i < 11u; i++) p = put_le16(p, ops[i]);

    p = put_le32(p, 0u);          // EventsSupported (synchronous read-only responder)
    p = put_le32(p, 0u);          // DevicePropertiesSupported
    p = put_le32(p, 0u);          // CaptureFormats

    p = put_le32(p, 3u);          // ImageFormats (Association, EXIF/JPEG, AVI)
    for (uint32_t i = 0u; i < 3u; i++) p = put_le16(p, fmts[i]);

    char model[18] = "SIGMA DP2 Merrill";
    model[8] = (char)M_USB_MODEL_DIGIT;
    char ver[5] = "1.05";
    ver[3] = (char)M_USB_VER_MINOR;

    p = put_ptp_str(p, "SIGMA Corporation");
    p = put_ptp_str(p, model);
    p = put_ptp_str(p, ver);
    p = put_ptp_str(p, "00000001");

    stock_ptp_send_data((uint32_t)(p - start));
    stock_ptp_send_resp(0x2001u);
    return 0u;
}

// 64-bit GetStorageInfo (fixes 4 GB 32-bit overflow, replaces "Memory Stick" with "SD Card", validates StorageID)
USB_TEXT uint32_t ptp_get_storage_info_hook(void) {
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

    stock_ptp_send_data((uint32_t)(p - start));
    stock_ptp_send_resp(0x2001u);
    return 0u;
}

// on-camera USB/PTP debug & control bridge (vendor opcodes 0x9501..0x9504; whitelisted by stock validator 0x9500..0x95FF)
// stock PTP dispatcher byte-swaps *(uint16_t *)(rx + 0x06) to native BE before dispatch; params at rx + 0x0C.. remain LE
static __attribute__((noinline)) USB_TEXT2 void ptp_dbg_info(uint8_t *tx) {
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;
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
    stock_ptp_send_data((uint32_t)(p - start));
    stock_ptp_send_resp(0x2001u);
}

static __attribute__((noinline)) USB_TEXT2 void ptp_dbg_read_mem(uint8_t *tx, uint32_t va, uint32_t len, uint32_t flags) {
    uint32_t end = va + len;
    if (len == 0u || len > PTP_GPO_FIRST_MAX || end < va) {
        stock_ptp_send_resp(0x201Du); // InvalidParameter
        return;
    }
    uint8_t *dst = tx + 0x0Cu;
    uint32_t ok_mem = (end <= 0x00008000u)
        || (va >= 0x04000000u && end <= 0x04800000u)
        || (va >= 0xA0000000u && end <= 0xA8000000u);
    if (ok_mem) {
        memcpy(dst, (const void *)va, len);
    } else if (flags == 0x4D4D494Fu && ((va | len) & 3u) == 0u && va >= 0xC0000000u && end <= 0xE0000000u) {
        for (uint32_t i = 0u; i < len; i += 4u)
            *(uint32_t *)(dst + i) = REG32(va + i);
    } else {
        stock_ptp_send_resp(0x201Du);
        return;
    }
    stock_ptp_send_data(len);
    stock_ptp_send_resp(0x2001u);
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

    if (op == 0x9501u) {
        ptp_dbg_info(tx);
        return;
    }
    if (op == 0x9502u) {
        ptp_dbg_read_mem(tx, p1, p2, p3);
        return;
    }
    if (op == 0x9503u) {
        // guarded live SDRAM write (0xA0700000..0xA8000000; excludes ROM .text, ITCM, NOR, MMIO)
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
    stock_ptp_send_resp(0x2005u); // OperationNotSupported (matches stock default handler)
}

// USB cable debouncer & VBUS latch (>=25 ms tick from cable poll), plus AV-out suppression:
//   - shared 8-pin USB/AV jack grounds sense (GPIO 0x43) for any inserted plug; unpowered USB cable looks
//     identical to composite AV cable (VBUS=0, sense=0) and triggers TV-out which corrupts LCD OSD0
//   - tight MWUSB loop polls is_mwusb_vbus (GPIO 0x44) unthrottled -> latch VBUS across transient dips
enum {
    USB_CABLE_MAGIC = 0x55534231u, // "USB1": guards unzeroed .bss on cold/warm boot
    USB_ON_TICKS    = 2u,          // >=50 ms sustained VBUS+sense to assert USB connected
    USB_OFF_TICKS   = 16u,         // >=400 ms sustained loss before releasing USB latch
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

// disable composite TV-out auto-detect so unpowered USB cables never reconfigure OSD0 for NTSC/PAL
USB_CODE uint32_t av_cable_hook(void) {
    return 0u;
}

USB_CODE uint32_t usb_vbus_hook(void) {
    if (cable.magic == USB_CABLE_MAGIC && cable.usb_latched)
        return 1u;
    return stock_is_mwusb_vbus();
}
