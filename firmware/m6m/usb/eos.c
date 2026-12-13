// Canon EOS 0x91xx live tethering
#include "dp2m.h"

enum {
    PTP_STORAGE_SD    = 0x00010001u,
    EOS_CAP_PREFIX    = 0x20000000u,
    PTP_GPO_FIRST_MAX = 0xFFF4u,
    EOS_CAP_SLOTS     = 4u,
    EOS_DYN_PROPS     = 9u,
};

struct eos_cap {
    uint32_t handle;
    uint32_t size;
    volatile uint8_t pending; // 0 = idle, 1 = new (emit 0xC186), 2 = notified
    char path[64];
};

// cap_dest_x (^6), evf_out_x (^1), evf_mode_x (^1) XOR-encoded so zeroed .bss starts at defaults
static struct {
    uint8_t remote_mode;
    uint8_t event_mode;
    uint8_t init_dump;
    uint8_t cap_dest_x;
    uint8_t evf_out_x;
    uint8_t evf_mode_x;
    uint16_t dirty_mask;
    uint32_t last_val[EOS_DYN_PROPS];
    uint32_t cap_seq;
    char cur_path[64];
    struct eos_cap cap[EOS_CAP_SLOTS];
} eos;

__attribute__((noinline)) void eos_reset_session(uint32_t full) {
    if (full) {
        memset(&eos, 0, sizeof eos);
    } else {
        eos.remote_mode = 0u;
        eos.event_mode  = 0u;
        eos.init_dump   = 0u;
        eos.dirty_mask  = 0u;
    }
}

static __attribute__((noinline)) const char *eos_basename(const char *path) {
    const char *base = path;
    for (const char *p = path; *p; p++)
        if (*p == '/' || *p == '\\') base = p + 1;
    return *base ? base : "IMG_0001.JPG";
}

// PTP-task capture snapshot lives in .bss to bound nested stack depth; capture task writes only eos.cap
static struct eos_cap eos_cap_tmp;

// copy capture slot out under IRQ lock so concurrent eos_notify_captured cannot tear path/size
static __attribute__((noinline)) uint32_t eos_copy_cap(uint32_t handle, struct eos_cap *out) {
    if ((handle & 0xF0000000u) != EOS_CAP_PREFIX)
        return 0u;
    uint32_t found = 0u;
    uint32_t irq = hw_irq_save();
    for (uint32_t i = 0u; i < EOS_CAP_SLOTS; i++) {
        if (eos.cap[i].handle == handle && eos.cap[i].size != 0u) {
            *out = eos.cap[i];
            found = 1u;
            break;
        }
    }
    hw_irq_restore(irq);
    return found;
}

int32_t eos_jpg_create_hook(const char *path, uint32_t flags) {
    if (nv_get_usb_mode() == 2u) {
        uint32_t i = 0u;
        while (i < 63u && path[i]) { eos.cur_path[i] = path[i]; i++; }
        eos.cur_path[i] = '\0';
    }
    return stock_mdf_create(path, flags);
}

void eos_notify_captured(void) {
    if (nv_get_usb_mode() != 2u || !eos.cur_path[0])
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

// stream captured JPEG in 64 KiB chunks; treats real-silicon MDF_ERR_EOF (-501) as clean EOF
static __attribute__((noinline)) uint32_t eos_stream_cap_file(const struct eos_cap *c, uint32_t off, uint32_t max_len, uint32_t is_partial) {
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
    uint32_t pos = 0u;
    if (off != 0u && stock_mdf_lseek(fd, (int32_t)off, 0u, &pos) != 0) {
        stock_mdf_close(fd);
        stock_ptp_send_resp(0x2002u);
        return 1u;
    }
    uint8_t *tx = *(uint8_t *const *)(M_USB_PTP_STATE + 0x18u);
    uint32_t sent = 0u;
    int32_t rc = 0;
    while (sent < total && rc != -501) {
        uint32_t first = sent == 0u;
        uint8_t *buf = first ? (tx + 0x0Cu) : tx;
        uint32_t cap = first ? PTP_GPO_FIRST_MAX : 0x10000u;
        uint32_t chunk = total - sent;
        if (chunk > cap) chunk = cap;
        uint32_t got = 0u;
        hw_dcache_clean_inv_range(buf, chunk);
        rc = stock_mdf_read(fd, buf, chunk, &got);
        if ((rc != 0 && rc != -501) || got == 0u) {
            if (first) {
                stock_mdf_close(fd);
                stock_ptp_send_resp(0x2002u);
                return 1u;
            }
            break;
        }
        hw_dcache_clean_inv_range(buf, got);
        if (first) stock_ptp_send_first(total, got);
        else stock_usb_bulk_send(buf, got, 5u);
        sent += got;
    }
    stock_mdf_close(fd);
    uint32_t mp = stock_usb_ep_maxpkt(5u);
    if (mp != 0u && ((sent + 12u) % mp) == 0u)
        stock_usb_send_zlp(5u);
    uint32_t resp = (sent == total) ? 0x2001u : 0x2007u;
    if (is_partial) stock_ptp_send_resp_ex(1u, resp, sent, 0u, 0u, 0u, 0u);
    else stock_ptp_send_resp(resp);
    return 0u;
}

// 0 = not EOS handle, 1 = missing (0x2009 sent), 2 = copied to eos_cap_tmp
static __attribute__((noinline)) uint32_t eos_lookup_cap(uint32_t handle, uint32_t *rc_out) {
    if ((handle & 0xF0000000u) != EOS_CAP_PREFIX) return 0u;
    if (!eos_copy_cap(handle, &eos_cap_tmp)) {
        stock_ptp_send_resp(0x2009u);
        *rc_out = 1u;
        return 1u;
    }
    return 2u;
}

uint32_t eos_try_get_object_info(uint32_t handle, uint32_t *rc_out) {
    uint32_t r = eos_lookup_cap(handle, rc_out);
    if (r == 2u) *rc_out = ptp_send_obj_info(0x3801u, eos_cap_tmp.size, 0u, 0u, eos_basename(eos_cap_tmp.path));
    return r != 0u;
}

uint32_t eos_try_get_object(uint32_t handle, uint32_t *rc_out) {
    uint32_t r = eos_lookup_cap(handle, rc_out);
    if (r == 2u) *rc_out = eos_stream_cap_file(&eos_cap_tmp, 0u, eos_cap_tmp.size, 0u);
    return r != 0u;
}

uint32_t eos_try_get_partial_object(uint32_t handle, uint32_t off, uint32_t max_len, uint32_t *rc_out) {
    uint32_t r = eos_lookup_cap(handle, rc_out);
    if (r == 2u) *rc_out = eos_stream_cap_file(&eos_cap_tmp, off, max_len, 1u);
    return r != 0u;
}

static const uint8_t eos_third[3] = { 0u, 3u, 5u };
static const uint8_t eos_wb_s2e[8] = { 0u, 1u, 8u, 2u, 3u, 4u, 5u, 6u };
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

static __attribute__((noinline)) uint8_t eos_steps_to_apex(int32_t steps) {
    if (steps < -30) steps = -30;
    if (steps > 90)  steps = 90;
    uint32_t u = (uint32_t)(steps + 30);
    uint32_t q = (u * 0xAAABu) >> 17;
    u -= q * 3u;
    return (uint8_t)((((int32_t)q - 10) << 3) + (int32_t)eos_third[u]);
}

static __attribute__((noinline)) int32_t eos_apex_to_steps(int32_t s) {
    int32_t q = s >> 3;
    uint32_t rem = (uint32_t)(s & 7);
    return q * 3 + (rem >= 5u ? 2 : (rem >= 2u ? 1 : 0));
}

static __attribute__((noinline)) void eos_sample_live(uint32_t out[EOS_DYN_PROPS]) {
    static const uint8_t mode_map[4]   = { 3u, 1u, 2u, 0u };
    static const uint8_t active_map[5] = { 0u, 3u, 0u, 2u, 1u };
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
    out[6] = eos.cap_dest_x ^ 6u;
    out[7] = eos.evf_out_x ^ 1u;
    out[8] = eos.evf_mode_x ^ 1u;
}

static __attribute__((noinline)) uint8_t *eos_put_prop(uint8_t *p, uint32_t prop, uint32_t val) {
    p = usb_put_le32(p, 16u);
    p = usb_put_le32(p, 0xC189u);
    p = usb_put_le32(p, prop);
    return usb_put_le32(p, val);
}

static __attribute__((noinline)) uint8_t *eos_put_avail(uint8_t *p, uint32_t prop, int32_t s0, uint32_t cnt, uint32_t base, const uint8_t *lut) {
    p = usb_put_le32(p, 20u + (cnt << 2));
    p = usb_put_le32(p, 0xC18Au);
    p = usb_put_le32(p, prop);
    p = usb_put_le32(p, 3u);
    p = usb_put_le32(p, cnt);
    for (uint32_t i = 0u; i < cnt; i++)
        p = usb_put_le32(p, lut ? (uint32_t)lut[i] : (uint32_t)(uint8_t)(base + eos_steps_to_apex(s0 + (int32_t)i)));
    return p;
}

static __attribute__((noinline)) void eos_get_event(uint8_t *tx) {
    static const struct { uint16_t id; uint32_t val; } stat_props[6] = {
        { 0xD116u, 0x80000218u },
        { 0xD11Bu, 999u },
        { 0xD107u, 3u },
        { 0xD108u, 3u },
        { 0xD120u, 0x00130000u },
        { 0xD111u, 2u },
    };
    static const uint8_t dest_list[3] = { 2u, 4u, 6u };

    uint8_t *start = tx + 0x0Cu;
    uint8_t *p = start;
    // PTP-task live values are static to bound nested stack depth
    static uint32_t cur[EOS_DYN_PROPS];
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
        p = eos_put_avail(p, 0xD101u, 0, 16u, 0x20u, (const uint8_t *)0);
        p = eos_put_avail(p, 0xD102u, 0, 49u, 0x10u, (const uint8_t *)0);
        p = eos_put_avail(p, 0xD103u, 0, 21u, 0u, eos_iso_val);
        p = eos_put_avail(p, 0xD104u, -9, 19u, 0u, (const uint8_t *)0);
        p = eos_put_avail(p, 0xD109u, 0, 8u, 0u, eos_wb_s2e);
        p = eos_put_avail(p, 0xD11Cu, 0, 3u, 0u, dest_list);
        p = eos_put_avail(p, 0xD1B0u, 0, 4u, 0u, evf_out_list);
        p = eos_put_avail(p, 0xD1B1u, 0, 2u, 0u, evf_mode_list);
    }

    if ((eos.cap_dest_x ^ 6u) & 4u) {
        for (uint32_t i = 0u; i < EOS_CAP_SLOTS; i++) {
            uint32_t hit = 0u;
            uint32_t irq = hw_irq_save();
            if (eos.cap[i].pending == 1u) {
                eos.cap[i].pending = 2u;
                eos_cap_tmp = eos.cap[i];
                hit = 1u;
            }
            hw_irq_restore(irq);
            if (hit) {
                const char *fn = eos_basename(eos_cap_tmp.path);
                uint32_t fl = 0u;
                while (fn[fl] && fl < 31u) fl++;
                uint32_t rsz = (0x1Cu + fl + 1u + 3u) & ~3u;
                p = usb_put_le32(p, rsz);
                p = usb_put_le32(p, 0xC186u);
                p = usb_put_le32(p, eos_cap_tmp.handle);
                p = usb_put_le32(p, 0x3801u);
                p = usb_put_le32(p, 0u);
                p = usb_put_le32(p, eos_cap_tmp.size);
                p = usb_put_le32(p, 0u);
                for (uint32_t k = 0u; k < rsz - 0x1Cu; k++)
                    *p++ = k < fl ? (uint8_t)fn[k] : 0u;
            }
        }
    }

    p = usb_put_le32(p, 8u);
    p = usb_put_le32(p, 0u);
    ptp_tx_send_ok(tx, (uint32_t)(p - start));
}

static __attribute__((noinline)) void eos_set_prop(void) {
    uint8_t *rxbuf = (uint8_t *)0;
    uint16_t err = 0x2002u;
    if (stock_ptp_recv_data(&rxbuf, &err) < 12 || !rxbuf) {
        stock_ptp_send_resp(err);
        return;
    }
    uint32_t prop = usb_get_le32(rxbuf + 0x10u);
    uint32_t val  = usb_get_le32(rxbuf + 0x14u);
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
        eos.cap_dest_x = (uint8_t)val ^ 6u;
        eos.dirty_mask |= 0x40u;
    } else if (prop == 0xD1B0u) {
        eos.evf_out_x = (uint8_t)val ^ 1u;
        eos.dirty_mask |= 0x80u;
    } else if (prop == 0xD1B1u) {
        eos.evf_mode_x = (uint8_t)val ^ 1u;
        eos.dirty_mask |= 0x100u;
    }
    if (prop >= 0xD101u && prop <= 0xD109u) {
        stock_lv_ev_notify();
        stock_ae_solve_ui();
    }
    stock_ptp_send_resp(0x2001u);
}

enum { EVF_PREFIX = 12 + 8, EVF_MAX_JPG = 64800 };

static inline uint8_t *evf_jpeg(uint8_t *tx) {
    return (uint8_t *)(((uintptr_t)(tx + EVF_PREFIX) + 63u) & ~63u);
}

// The ROM builds the PTP header at tx. Move only those three words, backwards
// for overlapping headers, so EP5 transmits Im_JPEG's aligned output in place.
static void ptp_data_bulk_hook(uint8_t *tx, uint32_t len, uint32_t ep) {
    if (REG16(tx + 6) == 0x5391u) { // little-endian GetViewFinderData (0x9153)
        uint32_t *header = (uint32_t *)(evf_jpeg(tx) - EVF_PREFIX);
        const uint32_t *src = (const uint32_t *)tx;
        header[2] = src[2];
        header[1] = src[1];
        header[0] = src[0];
        tx = (uint8_t *)header;
        hw_dcache_clean_range(tx, EVF_PREFIX);
    }
    stock_usb_bulk_send(tx, len, ep);
}
HOOK_CALL(M_USB_PTP_SEND_DATA_FN + 0x60u, ptp_data_bulk_hook, M_USB_BULK_SEND_FN);

static __attribute__((noinline)) void eos_get_viewfinder(uint8_t *tx) {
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
        stock_ptp_send_resp(0xA102u);
        return;
    }
    if (stock_im_jpeg_open(50) != 0) {
        stock_ptp_send_resp(0xA102u);
        return;
    }

    uint8_t *dst = evf_jpeg(tx);

    uint32_t mng[0x4Cu / 4u];
    memset(mng, 0, sizeof mng);
    mng[0]  = (640u << 16) | 320u;
    mng[1]  = (640u << 16) | 426u;
    mng[3]  = 1u;
    mng[4]  = 0x01010101u;
    mng[5]  = 0x01010101u;
    mng[6]  = y;
    mng[7]  = cb;
    mng[8]  = cr;
    mng[9]  = (uint32_t)dst;
    mng[10] = 0x00020000u;
    mng[15] = EVF_MAX_JPG;

    uint32_t ok = 0u, jsz = 0u;
    for (uint32_t qual = 0x0700u; !ok; qual = 0x0300u) {
        hw_dcache_sync();
        stock_im_jpeg_init();
        stock_im_jpeg_set_qual(qual);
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

    static const uint32_t meta[24] = {
        12u, 4u, 1u,
        16u, 5u, 0u, 0u,
        16u, 6u, 0u, 0u,
        12u, 7u, 0u,
        24u, 8u, 0u, 0u, 640u, 426u,
        16u, 0x0Eu, 640u, 426u,
    };
    _Static_assert(63 + EVF_PREFIX + EVF_MAX_JPG + sizeof meta <= 65536, "EVF exceeds PTP TX buffer");
    // The alternate transport bypasses EP5 and consumes the original buffer.
    uint32_t alternate = REG8(M_USB_PTP_STATE + 5u);
    if (alternate && dst != tx + EVF_PREFIX)
        dst = memmove_forward(tx + EVF_PREFIX, dst, jsz);
    usb_put_le32(dst - 8, 8u + jsz);
    usb_put_le32(dst - 4, 1u);
    uint8_t *p = dst + jsz;
    for (uint32_t i = 0u; i < 24u; i++)
        p = usb_put_le32(p, meta[i]);

    uint32_t len = (uint32_t)(p - (dst - 8));
    if (alternate) {
        ptp_tx_send_ok(tx, len);
        return;
    }
    hw_dcache_clean_range(dst + jsz, sizeof meta);
    stock_ptp_send_data(len);
    stock_ptp_send_resp(0x2001u);
}

__attribute__((noinline)) uint32_t ptp_eos_dispatch(uint8_t *tx, uint16_t op, uint32_t p1) {
    if (op == 0x9101u) {
        usb_put_le32(tx + 0x0Cu, 1u);
        usb_put_le32(tx + 0x10u, PTP_STORAGE_SD);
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
        uint32_t irq = hw_irq_save();
        for (uint32_t i = 0u; i < EOS_CAP_SLOTS; i++) {
            if (eos.cap[i].handle == p1) { eos.cap[i].pending = 0u; break; }
        }
        hw_irq_restore(irq);
    } else if (op == 0x9127u) {
        eos.init_dump = 1u;
    } else if (op == 0x9151u) {
        eos.evf_out_x |= 2u;
        eos.evf_mode_x = 0u;
        eos.dirty_mask |= 0x180u;
    } else if (op == 0x9152u) {
        eos.evf_out_x &= (uint8_t)~2u;
        eos.dirty_mask |= 0x80u;
    } else if ((op < 0x9118u || op > 0x911Du) && op != 0x9121u && op != 0x9128u && op != 0x9129u
               && op != 0x9154u && op != 0x9155u && op != 0x9158u && op != 0x9159u) {
        return 0u;
    }
    stock_ptp_send_resp(0x2001u);
    return 1u;
}
