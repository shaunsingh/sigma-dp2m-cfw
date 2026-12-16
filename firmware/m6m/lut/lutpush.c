// SD Custom LUT -> M5 over the link. The M5 never mounts the card (its MDF device table stays
// empty, open = -601), so right before an SD LUT capture's cmd 0x20 the link task reads
// I:\LUTn.BIN and sends it as cmd 0x6C frames: [slot, 0, crc32 LE, id], then [slot, k, 240 B] x 18.
// The M5 answers a header it already holds with F1 and the data is skipped. It handles cmd 0x20
// later in another task, so the shot's cmd 0x20 carries the push id (ipc_pack, cmd[0x32] [7:1])
#include "dp2m.h"
#include "catalog.h"
#include "lutfit.h"

#define LP_CMD   0x6Cu
#define LP_CHUNK 240u   /* 245 B frame: M5 RX DMA (64 + 128 + 64) stays inside its 256 B buffer */
#define LP_LINK  0x17u  /* link semaphore, same as the stock senders */
#define LP_STACK 6144u  /* link task has 4 KB; stock FAT open alone (DP1M 0xA00B81D8) pushes 8 regs + 0x338 B */
#define LP_SEND  0xF0u
#define LP_HAVE  0xF1u

struct lp {
    uint8_t tx[256];
    uint8_t rx[64];     /* stock RX takes the reply's first 64 B block; ours are <= 3 B */
    uint8_t lut[LF_D2ML_LEN];
    uint32_t slot, id;
};

static uint8_t lp_last;
uint8_t lp_job_id;      /* push id for the cmd 0x20 being packed, 0 = none */

int32_t lp_call_on(int32_t (*fn)(void *), void *arg, void *sp_top); /* hooks.S: fn(arg) on another stack */

// reply code: LP_SEND, LP_HAVE, else failed
static uint32_t lp_send(struct lp *p, uint32_t k, const uint8_t *data, uint32_t n) {
    uint8_t *f = p->tx;
    f[0] = LP_CMD;
    f[1] = (uint8_t)(n + 2u);
    f[2] = (uint8_t)p->slot;
    f[3] = (uint8_t)k;
    memcpy(f + 4, data, n);
    f[n + 4u] = (uint8_t)stock_m5_csum(f, n + 4u);
    hw_dcache_clean_inv_range(f, sizeof p->tx + sizeof p->rx); /* rx comes back by DMA */
    stock_wai_sem(LP_LINK);
    uint32_t r = stock_m5_xfer(f, n + 5u, p->rx) ? 0u : p->rx[0];
    stock_sig_sem(LP_LINK);
    return r;
}

static int32_t lp_run(void *arg) {
    struct lp *p = arg;
    char path[] = "I:\\LUT1.BIN";
    path[6] = (char)('0' + p->slot);
    uint32_t got = 0u, ok = 0u;
    int32_t fd = stock_mdf_open(path, 0u, 0u);
    if (fd >= 0) {
        hw_dcache_sync();
        ok = stock_mdf_read(fd, p->lut, LF_D2ML_LEN, &got) == 0 && got == LF_D2ML_LEN;
        hw_dcache_sync();
        stock_mdf_close(fd);
    }
    if (!ok) return 0;
    uint32_t crc = crc32_update(0xFFFFFFFFu, p->lut, LF_D2ML_LEN) ^ 0xFFFFFFFFu;
    uint8_t hdr[5] = { (uint8_t)crc, (uint8_t)(crc >> 8), (uint8_t)(crc >> 16), (uint8_t)(crc >> 24), (uint8_t)p->id };
    uint32_t r = lp_send(p, 0u, hdr, 5u);
    if (r != LP_SEND) return r == LP_HAVE;
    for (uint32_t k = 1u, off = 0u; off < LF_D2ML_LEN; k++, off += LP_CHUNK) {
        uint32_t n = LF_D2ML_LEN - off < LP_CHUNK ? LF_D2ML_LEN - off : LP_CHUNK;
        if (lp_send(p, k, p->lut + off, n) != LP_SEND) return 0;
    }
    return 1;
}

// link task, in place of the stock cmd 0x20 send (M5 hold already taken by the caller)
uint32_t lp_cmd20(uint32_t job) {
    const uint8_t *meta = stock_cap_job_base(job) + 0xF60u;
    uint32_t slot = packed_cm(meta[0x1E]) - PACKED_SD0 + 1u;
    if (slot - 1u < 8u) {
        uint8_t *mem = stock_malloc(sizeof(struct lp) + LP_STACK + 8u);
        if (mem) {
            struct lp *p = (struct lp *)mem;
            p->slot = slot;
            p->id = lp_last = (uint8_t)(lp_last % 120u + 1u); /* wraps on a multiple of 8: the M5 keeps id & 7 */
            if (lp_call_on(lp_run, p, (void *)(((uintptr_t)mem + sizeof(struct lp) + LP_STACK) & ~(uintptr_t)7u)))
                lp_job_id = (uint8_t)p->id;
            stock_free(mem);
        }
    }
    uint32_t r = stock_m5_cmd20(job);
    lp_job_id = 0u;
    return r;
}
HOOK_CALL(M_M5_CMD20_SITE, lp_cmd20, M_M5_CMD20_OLD);
