// USB op 0x9507 <-> the M5's NOR service (firmware/m5/service.fr80, link cmd 0x6E) for `dp2m cam m5`:
// 1 state, 2 CRC of sectors, 3 data for the M5's buffer, 4 buffer -> one Bank A sector, 5 end,
// 6 switch over to the M5's rescue program (rescue.fr80), does 1-5 as well & the core sectors if it's what boots,
// 7 end of a core write, 8 reset vector 1 bit on, to the start-up check (0) or a sector. the M5 decides if it does these
// 4, 7 & 8 only start it, the host asks for the state until it's done
#include "dp2m.h"

#pragma clang section text=".data_text"  /* CODE & X3F are full */

#include "m5svc.h"

#define SV_DATA_MAX 0xB400u   /* 192 chunks. the rest of the 64 KB tx buffer holds struct sv */
#define SV_CRC_MAX  8u

// held: the M6M switches the M5 off as soon as nobody wants it, & its SDRAM has the buffer.
// wrote: Bank A may be half done, no shots until the host is through
// rescue: the M5 can't do shots, until the camera is off. or it isn't ours yet
static struct {
    uint8_t held, wrote, rescue;
} m5svc;

uint32_t m5svc_no_shots(void) {
    return m5svc.wrote | m5svc.rescue;
}

// link task, once when the camera starts. an M5 that booted into its rescue program: a shot would never be done, &
// the service waits for those. one that says it has never heard of 0x6E is stock's (rescue/install.c comes next)
uint32_t m5svc_version(void *ver) {
    uint8_t f[4] = {SV_CMD, 1u, 0u, 0u}, rx[64];
    uint32_t r = stock_m5_version(ver);
    f[3] = (uint8_t)stock_m5_csum(f, 3u);
    if (stock_m5_xfer(f, 4u, rx) == 0u)
        m5svc.rescue = (rx[0] == 0xF1u && rx[2] == SV_RESCUE) || (rx[0] == 0xF8u && rx[2] == SV_CMD);
    return r;
}
HOOK_CALL(M_M5_VERSION_SITE, m5svc_version, M_M5_VERSION_OLD);

static uint32_t sv_crcs(struct sv *v, uint8_t *out, uint32_t sector, uint32_t n) {
    for (uint32_t i = 0u, crc; i < n; i++) {
        if (!sv_crc(v, sector + i, &crc)) return 0u;
        out = usb_put_le32(out, crc);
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
    if (sub == 1u && v->rx[0] == 0xF8u && v->rx[2] == SV_CMD) { /* never heard of it: version 0 */
        stock_ptp_send_resp_ex(3u, 0x2001u, 0u, 0u, 0u, 0u, 0u);
        return;
    }
    if (sub == 2u && sv_crcs(v, tx + 0x0Cu, p2, p3)) {
        ptp_tx_send_ok(tx, p3 << 2);
        return;
    }
    if (sub == 3u && sv_data(v, tx + 0x0Cu, p2 / SV_CHUNK, (uint32_t)got)) {
        stock_ptp_send_resp(0x2001u);
        return;
    }
    if (sub == 4u || sub >= 7u) {
        if (sub == 4u) m5svc.wrote = 1u;
        uint32_t seq = sv_start(v, sub == 4u ? SV_WRITE : sub - 2u, sub == 7u ? 0u : p2, p3);
        if (seq) {
            stock_ptp_send_resp_ex(1u, 0x2001u, seq, 0u, 0u, 0u, 0u);
            return;
        }
    }
    if (sub == 6u) {
        m5svc.rescue = 1u;
        uint32_t seq = sv_start(v, SV_SWITCH, 0u, SV_MAGIC);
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
