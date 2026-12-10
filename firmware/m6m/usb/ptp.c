// USB MSC/PTP core, DCF object tree, 0x95xx debug/flash bridge, & cable debouncer
#include "dp2m.h"

enum {
    PTP_STORAGE_SD    = 0x00010001u,
    PTP_DCIM_HANDLE   = 0x10000000u,
    PTP_MAX_HANDLES   = 9999u,
    PTP_GPO_FIRST_MAX = 0xFFF4u,
    FW_STAGE_MAGIC    = 0x46575331u, /* "FWS1" */
    USB_CABLE_MAGIC   = 0x55534231u, /* "USB1" */
    USB_ON_TICKS      = 2u,
    USB_OFF_TICKS     = 16u,
};

static __attribute__((noinline)) void ptp_dc_clean(const void *p, uint32_t n) {
    hw_dcache_clean_range(p, n);
}

static __attribute__((noinline)) uint32_t bswap32(uint32_t x) {
    return ((x & 0xFFu) << 24) | ((x & 0xFF00u) << 8) | ((x >> 8) & 0xFF00u) | (x >> 24);
}

__attribute__((noinline)) uint32_t usb_get_le32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

__attribute__((noinline)) uint8_t *usb_put_le16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    return p + 2;
}

__attribute__((noinline)) uint8_t *usb_put_le32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
    return p + 4;
}

__attribute__((noinline)) uint8_t *usb_put_ptp_str(uint8_t *p, const char *s) {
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

static void mul32_64(uint32_t a, uint32_t b, uint32_t *lo, uint32_t *hi) {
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

static __attribute__((noinline)) void usb_write_str_desc(uint8_t *dst, const char *s) {
    uint32_t n = 0u;
    while (s[n] && n < 60u) n++;
    dst[0] = (uint8_t)(2u + (n << 1));
    dst[1] = 0x03u;
    for (uint32_t i = 0u; i < n; i++) {
        dst[2u + (i << 1)] = (uint8_t)s[i];
        dst[3u + (i << 1)] = 0u;
    }
    ptp_dc_clean(dst, 2u + (n << 1));
}

static __attribute__((noinline)) void usb_apply_identity(uint32_t is_eos) {
    uint8_t *dev  = (uint8_t *)(M_USB_DESC_BASE + 0x028u);
    uint8_t *str1 = (uint8_t *)(M_USB_DESC_BASE + 0x14Cu);
    uint8_t *str2 = (uint8_t *)(M_USB_DESC_BASE + 0x250u);
#if DP2M_EOS_TETHER
    if (is_eos) {
        dev[8] = 0xA9u; dev[9] = 0x04u; dev[10] = 0x99u; dev[11] = 0x31u;
        usb_write_str_desc(str1, "Canon Inc.");
        usb_write_str_desc(str2, "Canon EOS 5D Mark II");
    } else
#else
    (void)is_eos;
#endif
    {
        dev[8] = 0x03u; dev[9] = 0x10u;
        dev[10] = (uint8_t)(0x62u + ((M_USB_MODEL_DIGIT - '0') << 4));
        dev[11] = 0xC7u;
        char prod[18] = "SIGMA DP2 Merrill";
        prod[8] = (char)M_USB_MODEL_DIGIT;
        usb_write_str_desc(str1, "SIGMA");
        usb_write_str_desc(str2, prod);
    }
    ptp_dc_clean(dev, 18u);
}

uint32_t usb_mode_get_hook(void) {
    uint32_t m = stock_get_usb_mode();
    if (m == 2u) return 2u;
    return nv_get_usb_mode();
}

uint32_t usb_mode_hook(void) {
    uint32_t m = stock_get_usb_mode();
    if (m == 2u) return 2u;
    uint32_t nm = nv_get_usb_mode();
    usb_apply_identity(nm == 2u);
    return nm;
}

void usb_attach_banner_hook(uint32_t mask) {
    if (nv_get_usb_mode() != 2u)
        stock_set_alert_flag(mask);
}

uint32_t usb_lv_conn_hook(void) {
    if (nv_get_usb_mode() == 2u)
        return 0u;
    return stock_is_usb_connected();
}

int32_t usb_ep0_class_req_hook(const uint8_t *setup, uint8_t *buf, uint16_t *reply_len) {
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
        ptp_dc_clean(buf, n);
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

void usb_ptp_reset_hook(uint32_t cls, uint8_t *class_state) {
    if (cls == 2u || cls == 3u) {
        class_state[2] = 0u;
        eos_reset_session(0u);
        stock_ptp_reset();
    }
}

static uint32_t ptp_dcf_range(uint32_t *dcf_out, uint32_t *handles_out, uint32_t *f_lo_out, uint32_t *f_hi_out) {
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

__attribute__((noinline)) void ptp_tx_send_ok(uint8_t *tx, uint32_t len) {
    ptp_dc_clean(tx + 0x0Cu, len);
    stock_ptp_send_data(len);
    stock_ptp_send_resp(0x2001u);
}

static uint32_t ptp_folder_first_handle(uint32_t dcf_base, uint32_t handles, uint32_t f) {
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

static uint32_t ptp_emit_handle(uint32_t h, uint32_t **out_le, uint32_t *total) {
    if (*total >= PTP_MAX_HANDLES)
        return 0u;
    if (*out_le) {
        **out_le = bswap32(h);
        (*out_le)++;
    }
    (*total)++;
    return 1u;
}

static void ptp_emit_folder_files(uint32_t dcf_base, uint32_t handles, uint32_t f, uint32_t **out_le, uint32_t *total) {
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

static uint32_t ptp_enum_objects(uint32_t *out_le, uint32_t *err_resp) {
    uint32_t st = M_USB_PTP_STATE;
    const uint8_t *rx = *(uint8_t *const *)(st + 0x1Cu);
    uint16_t nparams = *(const uint16_t *)(st + 0x0Cu);
    uint32_t sid    = nparams >= 1u ? bswap32(*(const uint32_t *)(rx + 0x0Cu)) : 0u;
    uint32_t fmt    = nparams >= 2u ? bswap32(*(const uint32_t *)(rx + 0x10u)) : 0u;
    uint32_t parent = nparams >= 3u ? bswap32(*(const uint32_t *)(rx + 0x14u)) : 0u;
    *err_resp = 0u;

    if (sid != PTP_STORAGE_SD && sid != 0xFFFFFFFFu) {
        *err_resp = 0x2008u;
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
            *err_resp = 0x201Au;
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
            *err_resp = 0x201Au;
            return 0u;
        }
        if (want_files)
            ptp_emit_folder_files(dcf_base, handles, f, &out_le, &total);
        return total;
    }

    *err_resp = 0x201Au;
    return 0u;
}

uint32_t ptp_get_num_objects_hook(void) {
    uint32_t err = 0u;
    uint32_t cnt = ptp_enum_objects((uint32_t *)0, &err);
    if (err != 0u) {
        stock_ptp_send_resp(err);
        return 0u;
    }
    stock_ptp_send_resp_ex(1u, 0x2001u, cnt, 0u, 0u, 0u, 0u);
    return 0u;
}

uint32_t ptp_get_object_handles_hook(void) {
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

static __attribute__((noinline)) void ptp_folder_name(uint32_t f, uint32_t first_h, char out[32]) {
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

__attribute__((noinline)) uint32_t ptp_send_obj_info(uint16_t fmt, uint32_t size, uint32_t parent, uint16_t assoc, const char *name) {
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

    memset(start, 0, 0x34u);
    usb_put_le32(start + 0x00u, PTP_STORAGE_SD);
    usb_put_le16(start + 0x04u, fmt);
    usb_put_le32(start + 0x08u, size);
    usb_put_le32(start + 0x26u, parent);
    usb_put_le16(start + 0x2Au, assoc);
    p = usb_put_ptp_str(start + 0x34u, name);
    *p++ = 0u; *p++ = 0u; *p++ = 0u;
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

uint32_t ptp_get_object_info_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));

    uint32_t rc = 0u;
    if (eos_try_get_object_info(handle, &rc))
        return rc;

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

uint32_t ptp_get_object_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    uint32_t rc = 0u;
    if (eos_try_get_object(handle, &rc))
        return rc;
    return stock_ptp_get_object();
}

uint32_t ptp_get_partial_object_hook(void) {
    const uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    uint32_t rc = 0u;
    if (eos_try_get_partial_object(handle, bswap32(*(const uint32_t *)(rx + 0x10u)),
                                   bswap32(*(const uint32_t *)(rx + 0x14u)), &rc))
        return rc;
    return stock_ptp_get_partial_object();
}

void ptp_send_object_info_hook(uint32_t len) {
    uint32_t st = M_USB_PTP_STATE;
    const uint8_t *rx = *(uint8_t *const *)(st + 0x1Cu);
    uint32_t handle = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if (handle != 0u && handle != 0xFFF20001u
        && (handle >> 16) != 0u && (handle & 0xFFFFu) != 0u && len >= 0x34u) {
        uint8_t *tx = *(uint8_t *const *)(st + 0x18u);
        usb_put_le32(tx + 0x0Cu + 0x26u, handle & 0xFFFF0000u);
        ptp_dc_clean(tx + 0x0Cu + 0x26u, 4u);
    }
    stock_ptp_send_data(len);
}

uint32_t ptp_gpo_first_chunk_hook(uint32_t stock_max, uint32_t *rem) {
    (void)stock_max;
    return stock_ptp_chunk_clamp(PTP_GPO_FIRST_MAX, rem);
}

static __attribute__((noinline)) uint8_t *put_u16_arr(uint8_t *p, const uint16_t *arr, uint32_t n) {
    p = usb_put_le32(p, n);
    for (uint32_t i = 0u; i < n; i++) p = usb_put_le16(p, arr[i]);
    return p;
}

uint32_t ptp_get_devinfo_hook(void) {
    static const uint16_t ops_ptp[11] = {
        0x1001u, 0x1002u, 0x1003u, 0x1004u, 0x1005u, 0x1006u,
        0x1007u, 0x1008u, 0x1009u, 0x100Au, 0x101Bu,
    };
#if DP2M_EOS_TETHER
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
#endif
    static const uint16_t fmts[3] = { 0x3001u, 0x3801u, 0x300Au };

    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;

#if DP2M_EOS_TETHER
    uint32_t is_eos = nv_get_usb_mode() == 2u;
#else
    uint32_t is_eos = 0u;
#endif

    p = usb_put_le16(p, 100u);
    p = usb_put_le32(p, is_eos ? 0x0000000Bu : 0u);
    p = usb_put_le16(p, is_eos ? 200u : 0u);
    *p++ = 0u;
    p = usb_put_le16(p, 0u);
#if DP2M_EOS_TETHER
    p = put_u16_arr(p, is_eos ? ops_eos : ops_ptp, is_eos ? 44u : 11u);
    p = put_u16_arr(p, ev_eos, is_eos ? 6u : 0u);
    p = put_u16_arr(p, dp_eos, is_eos ? 1u : 0u);
    p = put_u16_arr(p, cap_eos, is_eos ? 1u : 0u);
#else
    p = put_u16_arr(p, ops_ptp, 11u);
    p = put_u16_arr(p, (const uint16_t *)0, 0u);
    p = put_u16_arr(p, (const uint16_t *)0, 0u);
    p = put_u16_arr(p, (const uint16_t *)0, 0u);
#endif
    p = put_u16_arr(p, fmts, 3u);

#if DP2M_EOS_TETHER
    if (is_eos) {
        p = usb_put_ptp_str(p, "Canon Inc.");
        p = usb_put_ptp_str(p, "Canon EOS 5D Mark II");
        p = usb_put_ptp_str(p, "3-2.1.2");
        p = usb_put_ptp_str(p, "00000000000000000000000000000001");
    } else
#endif
    {
        char model[18] = "SIGMA DP2 Merrill";
        model[8] = (char)M_USB_MODEL_DIGIT;
        char ver[5] = "1.05";
        ver[3] = (char)M_USB_VER_MINOR;
        p = usb_put_ptp_str(p, "SIGMA Corporation");
        p = usb_put_ptp_str(p, model);
        p = usb_put_ptp_str(p, ver);
        p = usb_put_ptp_str(p, "00000001");
    }

    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

uint32_t ptp_get_storage_info_hook(void) {
    uint8_t *rx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x1Cu);
    uint32_t sid = bswap32(*(const uint32_t *)(rx + 0x0Cu));
    if (sid != PTP_STORAGE_SD) {
        stock_ptp_send_resp(0x2008u);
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

    p = usb_put_le16(p, 0x0004u);
    p = usb_put_le16(p, 0x0003u);
    p = usb_put_le16(p, 0x0001u);
    p = usb_put_le32(p, cap_lo);
    p = usb_put_le32(p, cap_hi);
    p = usb_put_le32(p, free_lo);
    p = usb_put_le32(p, free_hi);
    p = usb_put_le32(p, 0xFFFFFFFFu);
    p = usb_put_ptp_str(p, "SD Card");
    *p++ = 0u;

    ptp_tx_send_ok(tx, (uint32_t)(p - start));
    return 0u;
}

// on-camera USB/PTP debug & control bridge (0x9501..0x9506)
static __attribute__((noinline)) void ptp_dbg_info(uint8_t *tx) {
    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;
    uint16_t mv = 0u;
    int8_t tc = -128;
    stock_bat_mv(&mv);
    stock_imager_temp(&tc);
    p = usb_put_le32(p, 0x314D3244u);
    p = usb_put_le32(p, (M_USB_MODEL_DIGIT << 8) | M_USB_VER_MINOR);
    p = usb_put_le32(p, app_get_ms());
    p = usb_put_le32(p, stock_ui_screen_id());
    p = usb_put_le32(p, stock_get_cm());
    p = usb_put_le32(p, stock_get_grid());
    p = usb_put_le32(p, stock_get_expo_mode());
    p = usb_put_le32(p, stock_get_exp_comp());
    p = usb_put_le32(p, stock_get_focus_mode());
    p = usb_put_le32(p, (uint32_t)stock_focus_get_pos());
    p = usb_put_le32(p, M_NV_BLOCK);
    p = usb_put_le32(p, M_OSD_CLUT);
    p = usb_put_le32(p, (uint32_t)OSD0_FB);
    p = usb_put_le32(p, ARGB_FB_ADDR);
    p = usb_put_le32(p, lv_planes.y);
    p = usb_put_le32(p, lv_planes.cb);
    p = usb_put_le32(p, lv_planes.cr);
    p = usb_put_le32(p, lv_planes.fcnt);
    p = usb_put_le32(p, (uint32_t)mv);
    p = usb_put_le32(p, (uint32_t)(int32_t)tc);
    p = usb_put_le32(p, stock_shutter_cnt());
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
}

// MPU-verified uncached MMIO ranges (MPU R0 AP=RW; includes Im_REC 0x600B/600C and Im_DISP 0x600D/600E)
static __attribute__((noinline)) uint32_t dbg_mmio_ok(uint32_t va, uint32_t end) {
    return (va >= 0x60000000u && end <= 0x60100000u)
        || (va >= 0x74000000u && end <= 0x74100000u)
        || (va >= 0x90000000u && end <= 0x90010000u)
        || (va >= 0xC0000000u && end <= 0xD0000000u);
}

static __attribute__((noinline)) void ptp_dbg_read_mem(uint8_t *tx, uint32_t va, uint32_t len, uint32_t flags) {
    uint32_t end = va + len;
    if (len == 0u || len > PTP_GPO_FIRST_MAX || end < va) {
        stock_ptp_send_resp(0x201Du);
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

static struct {
    volatile uint32_t magic;
    int32_t  fd;
    uint32_t expected;
    uint32_t written;
    uint8_t  verified;
    char     path[24];
} fw_stage;

static const uint32_t crc32_nib[16] = {
    0x00000000u, 0x1DB71064u, 0x3B6E20C8u, 0x26D930ACu,
    0x76DC4190u, 0x6B6B51F4u, 0x4DB26158u, 0x5005713Cu,
    0xEDB88320u, 0xF00F9344u, 0xD6D6A3E8u, 0xCB61B38Cu,
    0x9B64C2B0u, 0x86D3D2D4u, 0xA00AE278u, 0xBDBDF21Cu,
};

static __attribute__((noinline)) uint32_t crc32_update(uint32_t crc, const uint8_t *p, uint32_t n) {
    for (uint32_t i = 0u; i < n; i++) {
        crc ^= (uint32_t)p[i];
        crc = (crc >> 4) ^ crc32_nib[crc & 0xFu];
        crc = (crc >> 4) ^ crc32_nib[crc & 0xFu];
    }
    return crc;
}

static __attribute__((noinline)) int32_t ptp_recv_into(uint8_t *buf, uint32_t max_len) {
    int32_t n;
    do {
        n = stock_usb_rx_packet(buf);
        if (n < 0) return -1;
    } while (n == 0);
    if (n < 12) return -1;
    uint32_t total = usb_get_le32(buf);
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

static __attribute__((noinline)) void ptp_fw_stage_reset(uint32_t unlink) {
    if (fw_stage.magic == FW_STAGE_MAGIC) {
        if (fw_stage.fd >= 0)
            stock_mdf_close(fw_stage.fd);
        if (unlink && fw_stage.path[0] != '\0')
            stock_mdf_remove(fw_stage.path);
    }
    fw_stage.magic    = FW_STAGE_MAGIC;
    fw_stage.fd       = -1;
    fw_stage.expected = 0u;
    fw_stage.written  = 0u;
    fw_stage.verified = 0u;
    fw_stage.path[0]  = '\0';
}

static __attribute__((noinline)) void ptp_fw_stage(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3) {
    enum { FW_CHUNK_MAX = 0xFC00u };
    if (fw_stage.magic != FW_STAGE_MAGIC)
        ptp_fw_stage_reset(0u);

    if (sub == 1u) {
        uint32_t min_ver = 100u + (uint32_t)(M_USB_VER_MINOR - '0');
        if (p2 < min_ver || p2 > 999u || p3 < 0x01000000u || p3 > 0x02000000u) {
            stock_ptp_send_resp(0x201Du);
            return;
        }
        ptp_fw_stage_reset(!fw_stage.verified);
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
            fw_stage.path[0] = '\0';
            stock_ptp_send_resp(0x2002u);
            return;
        }
        fw_stage.fd       = fd;
        fw_stage.expected = p3;
        fw_stage.written  = 0u;
        fw_stage.verified = 0u;
        stock_ptp_send_resp(0x2001u);
        return;
    }

    if (sub == 2u) {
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
            static const char sig[9] = "SIGMA.CO";
            static const char fuj[9] = "FUJITSU!";
            uint32_t s3_off = usb_get_le32(pay + 0x64u);
            uint32_t ok = (plen >= 0x88u && pay[8] == 'D' && pay[9] == 'P'
                           && pay[10] == (uint8_t)M_USB_MODEL_DIGIT && pay[11] == 'M'
                           && pay[0x10u] == (uint8_t)fw_stage.path[8] && pay[0x11u] == '.'
                           && pay[0x12u] == (uint8_t)fw_stage.path[9] && pay[0x13u] == (uint8_t)fw_stage.path[10]
                           && (pay[0x70u] & 0x31u) == 0x31u
                           && s3_off + 0x820000u == fw_stage.expected);
            for (uint32_t i = 0u; i < 8u && ok; i++)
                if (pay[i] != (uint8_t)sig[i] || pay[0x80u + i] != (uint8_t)fuj[i]) ok = 0u;
            if (!ok) {
                ptp_fw_stage_reset(1u);
                stock_ptp_send_resp(0x201Du);
                return;
            }
        }
        ptp_dc_clean(pay, plen);
        uint32_t got = 0u;
        if (stock_mdf_write(fw_stage.fd, pay, plen, &got) != 0 || got != plen) {
            ptp_fw_stage_reset(1u);
            stock_ptp_send_resp(0x2002u);
            return;
        }
        fw_stage.written += got;
        stock_ptp_send_resp_ex(1u, 0x2001u, fw_stage.written, 0u, 0u, 0u, 0u);
        return;
    }

    if (sub == 3u) {
        if (fw_stage.fd < 0 || fw_stage.written != fw_stage.expected) {
            ptp_fw_stage_reset(1u);
            stock_ptp_send_resp(0x2007u);
            return;
        }
        stock_mdf_close(fw_stage.fd);
        fw_stage.fd = -1;

        int32_t fd = stock_mdf_open(fw_stage.path, 0u, 0u);
        if (fd < 0) {
            ptp_fw_stage_reset(1u);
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
            if (rc != 0 && rc != -501) {
                stock_mdf_close(fd);
                ptp_fw_stage_reset(1u);
                stock_ptp_send_resp(0x2002u);
                return;
            }
            if (got == 0u) break;
            crc = crc32_update(crc, tx, got);
            total_read += got;
            if (rc == -501) break;
        }
        stock_mdf_close(fd);
        if (total_read != fw_stage.expected) {
            ptp_fw_stage_reset(1u);
            stock_ptp_send_resp(0x2002u);
            return;
        }
        fw_stage.verified = 1u;
        crc ^= 0xFFFFFFFFu;

        uint8_t *p = tx + 0x0Cu;
        p = usb_put_le32(p, total_read);
        p = usb_put_le32(p, crc);
        ptp_tx_send_ok(tx, 8u);
        return;
    }

    if (sub == 4u) {
        ptp_fw_stage_reset(1u);
        stock_ptp_send_resp(0x2001u);
        return;
    }

    stock_ptp_send_resp(0x201Du);
}

static __attribute__((noinline)) void ptp_dbg_reg_io(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3) {
    uint8_t val = 0u;
    uint8_t *dst = tx + 0x0Cu;
    if (sub == 1u) {
        if (p2 >= 0xF4u) { stock_ptp_send_resp(0x201Du); return; }
        if (stock_fpga_read_reg(p2, &val) != 0) { stock_ptp_send_resp(0x2002u); return; }
        stock_ptp_send_resp_ex(1u, 0x2001u, val, 0u, 0u, 0u, 0u);
        return;
    }
    if (sub == 2u) {
        if (p2 >= 0xF4u || p3 > 0xFFu) { stock_ptp_send_resp(0x201Du); return; }
        stock_ptp_send_resp(stock_fpga_write_reg(p2, p3) == 0 ? 0x2001u : 0x2002u);
        return;
    }
    if (sub == 3u) {
        for (uint32_t i = 0u; i < 0xF4u; i++) {
            uint8_t b = 0u;
            if (stock_fpga_read_reg(i, &b) != 0) { stock_ptp_send_resp(0x2002u); return; }
            dst[i] = b;
        }
        ptp_tx_send_ok(tx, 0xF4u);
        return;
    }
    if (sub == 4u) {
        if (p2 >= 0xFBu) { stock_ptp_send_resp(0x201Du); return; }
        if (stock_imager_read_reg(p2, &val) != 0) { stock_ptp_send_resp(0x2002u); return; }
        stock_ptp_send_resp_ex(1u, 0x2001u, val, 0u, 0u, 0u, 0u);
        return;
    }
    if (sub == 5u) {
        if (p2 >= 0xFBu || p3 > 0xFFu) { stock_ptp_send_resp(0x201Du); return; }
        stock_ptp_send_resp(stock_imager_write_reg(p2, p3) == 0 ? 0x2001u : 0x2002u);
        return;
    }
    if (sub == 6u) {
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

void ptp_default_hook(void) {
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
    if (op == 0x9501u) { ptp_dbg_info(tx); return; }
    if (op == 0x9502u) { ptp_dbg_read_mem(tx, p1, p2, p3); return; }
    if (op == 0x9503u) {
        if (p3 == 0x4D4D4902u || p3 == 0x4D4D4904u) {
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
        ptp_dc_clean((const void *)p1, p3);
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
    if (op == 0x9505u) { ptp_fw_stage(tx, p1, p2, p3); return; }
    if (op == 0x9506u) { ptp_dbg_reg_io(tx, p1, p2, p3); return; }
    stock_ptp_send_resp(0x2005u);
}

static struct {
    volatile uint32_t magic;
    volatile uint8_t usb_latched;
    uint8_t usb_on_cnt;
    uint8_t usb_off_cnt;
} cable;

void usb_boot_reset(void) {
    cable.magic = 0u;
    cable.usb_latched = 0u;
    cable.usb_on_cnt = 0u;
    cable.usb_off_cnt = 0u;
    cable.magic = USB_CABLE_MAGIC;
    fw_stage.magic = 0u;
    fw_stage.fd = -1;
    fw_stage.expected = 0u;
    fw_stage.written = 0u;
    fw_stage.verified = 0u;
    fw_stage.path[0] = '\0';
    eos_reset_session(1u);
}

static void cable_state_check(void) {
    if (cable.magic != USB_CABLE_MAGIC)
        usb_boot_reset();
}

uint32_t usb_cable_hook(void) {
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

uint32_t av_cable_hook(void) {
    return 0u;
}

uint32_t usb_vbus_hook(void) {
    if (cable.magic == USB_CABLE_MAGIC && cable.usb_latched)
        return 1u;
    return stock_is_mwusb_vbus();
}

void fw_upd_cable_flags_impl(uint32_t *out) {
    stock_get_cable_flags(out);
    if (nv_get_usb_mode() != 0u)
        *out &= ~0x80000000u;
}
