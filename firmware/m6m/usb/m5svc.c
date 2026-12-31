// USB op 0x9507 <-> the M5's NOR service (firmware/m5/service.fr80, link cmd 0x6E) for `dp2m cam m5`:
// 1 state, 2 CRC of sectors, 3 data for the M5's buffer, 4 buffer -> one Bank A sector, 5 end,
// 6 switch over to the M5's rescue program (rescue.fr80), does 1-5 as well & the core sectors if it's what boots,
// 7 end of a core write, 8 reset vector -> start-up check (boot.fr80). the M5 decides if it does these
// 4, 7 & 8 only start it, the host asks for the state until it's done
#include "dp2m.h"

#pragma clang section text=".data_text"  /* CODE & X3F are full */

#define SV_CMD      0x6Eu
#define SV_LINK     0x17u     /* link semaphore, same as the stock senders */
#define SV_CHUNK    240u      /* like lut/lutpush.c: 249 B frame, 256 B M5 RX buffer */
#define SV_DATA_MAX 0xB400u   /* 192 chunks. the rest of the 64 KB tx buffer holds struct sv */
#define SV_CRC_MAX  8u
#define SV_RESCUE   0x81u     /* version, service is 1 */
#define SV_MAGIC    0x52534355u

struct sv {
    uint8_t tx[256];
    uint8_t rx[64];           /* first 64 B block of the reply, ours has 11 B */
};

// held: the M6M switches the M5 off as soon as nobody wants it, & its SDRAM has the buffer.
// wrote: Bank A may be half done, no shots until the host is through
// rescue: the M5 can't do shots, until the camera is off
static struct {
    uint8_t held, wrote, rescue;
} m5svc;

uint32_t m5svc_no_shots(void) {
    return m5svc.wrote | m5svc.rescue;
}

// n B payload @ tx + 2 -> reply code, 0 = none
static uint32_t sv_send(struct sv *v, uint32_t n) {
    uint8_t *f = v->tx;
    f[0] = SV_CMD;
    f[1] = (uint8_t)n;
    f[n + 2u] = (uint8_t)stock_m5_csum(f, n + 2u);
    hw_dcache_clean_inv_range(f, sizeof *v); /* rx comes back by DMA */
    stock_wai_sem(SV_LINK);
    uint32_t r = stock_m5_xfer(f, n + 3u, v->rx) ? 0u : v->rx[0];
    stock_sig_sem(SV_LINK);
    return r;
}

// the stock sender waits for the busy line forever
static uint32_t sv_idle(uint32_t ms) {
    for (; stock_m5_busy(); ms -= 5u) {
        if (ms < 5u) return 0u;
        stock_dly_tsk(5u);
    }
    return 1u;
}

// rx + 2 = version, result, seq, sector, crc32 BE
static uint32_t sv_state(struct sv *v) {
    v->tx[2] = 0u;
    return sv_send(v, 1u) == 0xF1u && v->rx[1] == 8u && (v->rx[2] & 0x7Fu) == 1u && (stock_m5_csum(v->rx, 11u) & 0xFFu) == 0u;
}

// link task, once when the camera starts. an M5 that booted into its rescue program: a shot would never be done, &
// the service waits for those
uint32_t m5svc_version(void *ver) {
    uint8_t f[4] = {SV_CMD, 1u, 0u, 0u}, rx[64];
    uint32_t r = stock_m5_version(ver);
    if (r) {
        f[3] = (uint8_t)stock_m5_csum(f, 3u);
        m5svc.rescue = stock_m5_xfer(f, 4u, rx) == 0u && rx[0] == 0xF1u && rx[2] == SV_RESCUE;
    }
    return r;
}
HOOK_CALL(M_M5_VERSION_SITE, m5svc_version, M_M5_VERSION_OLD);

static uint32_t sv_be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

// next seq, 0 = failed. the M5 ignores a seq it just had, so a retried frame does nothing & old SDRAM isn't a result
static uint32_t sv_start(struct sv *v, uint32_t what, uint32_t sector, uint32_t crc) {
    if (!sv_state(v)) return 0u;
    uint32_t seq = v->rx[4] + 1u;
    if (seq > 0xFFu) seq = 1u;
    uint8_t *f = v->tx + 2;
    f[0] = (uint8_t)what;
    f[1] = (uint8_t)seq;
    f[2] = (uint8_t)sector;
    f[3] = 0u;
    for (uint32_t i = 0u; i < 4u; i++) f[4u + i] = (uint8_t)(crc >> (24u - 8u * i));
    if (sv_send(v, what == 2u ? 3u : 8u) != 0xF0u) return 0u;
    stock_dly_tsk(2u); /* busy line goes up after the reply */
    return seq;
}

static uint32_t sv_crcs(struct sv *v, uint8_t *out, uint32_t sector, uint32_t n) {
    for (uint32_t i = 0u; i < n; i++) {
        uint32_t seq = sv_start(v, 2u, sector + i, 0u);
        if (seq == 0u || !sv_idle(2000u) || !sv_state(v)) return 0u;
        if (v->rx[3] != 1u || v->rx[4] != seq || v->rx[5] != sector + i) return 0u;
        out = usb_put_le32(out, sv_be32(v->rx + 6));
    }
    return 1u;
}

static uint32_t sv_data(struct sv *v, const uint8_t *p, uint32_t off, uint32_t n) {
    for (uint32_t c; n != 0u; p += c, off += c, n -= c) {
        c = n < SV_CHUNK ? n : SV_CHUNK;
        uint32_t k = off / SV_CHUNK;
        uint8_t *f = v->tx + 2;
        f[0] = 1u;
        f[1] = 0u;
        f[2] = (uint8_t)(k >> 8);
        f[3] = (uint8_t)k;
        f[4] = 0u;
        f[5] = 0u;
        memcpy(f + 6, p, c);
        if (sv_send(v, c + 6u) != 0xF0u) return 0u;
    }
    return 1u;
}

void ptp_m5_service(uint8_t *tx, uint32_t sub, uint32_t p2, uint32_t p3) {
    struct sv *v = (struct sv *)(((uintptr_t)tx + SV_DATA_MAX + 0x200u) & ~(uintptr_t)31u);
    int32_t got = sub == 3u ? ptp_recv_into(tx, SV_DATA_MAX + 12u) - 12 : 1;
    uint32_t bad = got <= 0 ? 0x2007u : 0u;
    if (sub == 2u) bad = p3 - 1u >= SV_CRC_MAX || p2 > 0x80u - p3 ? 0x201Du : 0u;
    else if (sub == 3u && !bad) bad = p2 % SV_CHUNK != 0u || p2 + (uint32_t)got > 0x10000u || p2 > 0x10000u ? 0x201Du : 0u;
    else if (sub == 4u) bad = p2 < 4u || p2 > 0x7Fu ? 0x201Du : 0u;
    else if (sub - 1u > 7u) bad = 0x201Du;
    if (bad) {
        stock_ptp_send_resp(bad);
        return;
    }
    if (sub == 5u) {
        if (m5svc.held) stock_m5_release();
        m5svc.held = m5svc.wrote = 0u;
        stock_ptp_send_resp(0x2001u);
        return;
    }
    if (!m5svc.rescue && (stock_m5_jobs_cnt() != 0u || stock_cap_pending_any() != 0u)) {
        stock_ptp_send_resp(0x2019u);
        return;
    }
    if (!m5svc.held) {
        stock_m5_hold(); /* switches it on, up to 2 s */
        m5svc.held = 1u;
    }
    if (!sv_idle(sub == 1u ? 0u : 1000u)) {
        if (sub == 1u) stock_ptp_send_resp_ex(1u, 0x2001u, 1u, 0u, 0u, 0u, 0u);
        else stock_ptp_send_resp(0x2019u);
        return;
    }
    if (sub == 1u && sv_state(v)) {
        stock_ptp_send_resp_ex(3u, 0x2001u, 0u, sv_be32(v->rx + 2), sv_be32(v->rx + 6), 0u, 0u);
        return;
    }
    if (sub == 2u && sv_crcs(v, tx + 0x0Cu, p2, p3)) {
        ptp_tx_send_ok(tx, p3 << 2);
        return;
    }
    if (sub == 3u && sv_data(v, tx + 0x0Cu, p2, (uint32_t)got)) {
        stock_ptp_send_resp(0x2001u);
        return;
    }
    if (sub == 4u || sub >= 7u) {
        if (sub == 4u) m5svc.wrote = 1u;
        uint32_t seq = sv_start(v, sub == 4u ? 3u : sub - 2u, sub == 4u ? p2 : 0u, p3);
        if (seq) {
            stock_ptp_send_resp_ex(1u, 0x2001u, seq, 0u, 0u, 0u, 0u);
            return;
        }
    }
    if (sub == 6u) {
        m5svc.rescue = 1u;
        uint32_t seq = sv_start(v, 4u, 0u, SV_MAGIC);
        if (seq && sv_idle(1000u) && sv_state(v) && v->rx[4] == seq) {
            m5svc.rescue = v->rx[2] == SV_RESCUE;
            if (m5svc.rescue) {
                stock_ptp_send_resp(0x2001u);
                return;
            }
        }
    }
    stock_ptp_send_resp(0x2002u);
}
