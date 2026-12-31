/* the M6M's end of the M5's NOR service & rescue program (firmware/m5/service.fr80, rescue.fr80), link cmd 0x6E.
 * m6m usb/m5svc.c & rescue/install.c, after dp2m.h */
#ifndef DP2M_M5SVC_H
#define DP2M_M5SVC_H

#define SV_CMD    0x6Eu
#define SV_LINK   0x17u       /* link semaphore, same as the stock senders */
#define SV_CHUNK  240u        /* like lut/lutpush.c: 249 B frame, 256 B M5 RX buffer */
#define SV_RESCUE 0x81u       /* version, service is 1 */
#define SV_MAGIC  0x52534355u

#ifndef SV_SLEEP
#define SV_SLEEP  stock_dly_tsk
#endif

/* jobs for sv_start, the M5's own numbers */
enum { SV_CRC = 2, SV_WRITE, SV_SWITCH, SV_CLOSE, SV_VECTOR };

struct sv {
    uint8_t tx[256];
    uint8_t rx[64];           /* first 64 B block of the reply, ours has 11 B */
};

static uint32_t sv_be32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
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
        SV_SLEEP(5u);
    }
    return 1u;
}

// rx + 2 = version, result, seq, sector, crc32 BE
static uint32_t sv_state(struct sv *v) {
    v->tx[2] = 0u;
    return sv_send(v, 1u) == 0xF1u && v->rx[1] == 8u && (v->rx[2] & 0x7Fu) == 1u && (stock_m5_csum(v->rx, 11u) & 0xFFu) == 0u;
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
    if (sv_send(v, what == SV_CRC ? 3u : 8u) != 0xF0u) return 0u;
    SV_SLEEP(2u); /* busy line goes up after the reply */
    return seq;
}

static uint32_t sv_crc(struct sv *v, uint32_t sector, uint32_t *crc) {
    uint32_t seq = sv_start(v, SV_CRC, sector, 0u);
    if (seq == 0u || !sv_idle(2000u) || !sv_state(v)) return 0u;
    *crc = sv_be32(v->rx + 6);
    return v->rx[3] == 1u && v->rx[4] == seq && v->rx[5] == sector;
}

// into the M5's buffer, from chunk k on
static uint32_t sv_data(struct sv *v, const uint8_t *p, uint32_t k, uint32_t n) {
    for (uint32_t c; n != 0u; p += c, k++, n -= c) {
        c = n < SV_CHUNK ? n : SV_CHUNK;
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

#endif
