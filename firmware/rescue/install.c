/* SPDX-License-Identifier: GPL-2.0-or-later */
/* the M5's part of a package, w/o stock's updater: that one erases the whole NOR first, & a cut before the core is back
 * is the end of the M5. here it's sector by sector & the way back in goes first:
 *  1. stock's own NOR write command puts the start-up check & the rescue program (0x08), a log that says "in the works"
 *     (0x09) & a way in (SEC_KEY0) where stock has nothing. read back
 *  2. the vectors (0x0F) again, w/ the reset vector on SEC_KEY0. 1-2 s, the only time a cut is the end
 *  3. M5 off & on: that's the rescue program now, it writes Bank A & the core. a cut: starts w/ it again
 *  4. reset vector to SEC_KEY before the core, to stock's after it: 1 bit each (firmware/m5/addrs.inc), so a cut leaves
 *     one or the other & both work. then the ways in go
 * where it got to is worked out from the NOR, so going on after a cut is the same thing again. an M5 that has the
 * service already skips 1 & 2: reset vector straight to the check, if the core changes, & there it stays: the way back
 * would be an erase of the vectors. same for stock's firmware on top of an M5 w/ the check on (dp2m's flasher leaves
 * it): the log is all that one needs
 *
 * then the M6M's part, if there's a C7xFRM.bin next to this: stock's updater, the same as Setup > Firmware Update & yes.
 * not before all of the M5 reads back right, & that file is from the same package. there's room for 3 in the NAND & the
 * updater may pick the one the camera starts from, so it's told to take another: up to its last block, which has the
 * list, a cut leaves the old one
 *
 * for 1 model. `dp2m installer` links it against that one's stock functions & puts the sectors behind it in DOOM.BIN */
#include "dp2m.h"

static void nap(uint32_t ms);
#define SV_SLEEP nap
#include "m5svc.h"

#include "applet.h"

/* nobody else wants these */
uint32_t stock_m5_nor_write(const void *p, uint32_t va, uint32_t n); /* cmd 0x61, erases & writes. p[n] = checksum! 1 ok */
uint32_t stock_m5_nor_dump(void);                                    /* cmd 0x8D -> DUMP. 0 ok */
void stock_m5_off(void);                                             /* power, wants SEM_POWER */
int32_t stock_wup_tsk(int32_t tskid);                                /* ARM */
int32_t stock_twai_sem(int32_t semid, uint32_t ms);                  /* ARM */
uint32_t stock_upd_scan(char *path);                                 /* what's there to flash, 1 = nothing but C7xFRM.bin */
void stock_upd_look(void);                                           /* its screen's checks -> UPD */
void stock_upd_event(uint32_t ev);                                   /* & its keys, 0x12 = yes. that one never returns */
uint32_t stock_nand_raw(uint32_t sec, uint32_t n, void *dst);        /* ARM, by physical block. has its own lock. 0 ok */

/* generated: how every stock function that's called here starts */
struct sig { uint32_t va; uint16_t h[4]; };
extern const struct sig stock_sig[];
extern const uint32_t stock_sigs;

#define SECTOR    0x10000u
#define DUMP      ((const uint8_t *)M_FW_VALIDATE_BUF) /* stock's place for the M5's NOR as well, from 0x40000 on */
#define POWER     (REG32(0x90001028u) & 4u)
#define USERS     REG16(M_M5_USERS)
#define BAT_MIN   3650u       /* same as dp2m cam */
#define SEM_POWER 0x16u
#define SEM_FS    0x0Eu       /* stock holds it around every NAND & SD access */
#define TSK_LINK  8u
#define FLG_LINK  0x3Eu       /* bit 0: the M5 has written */
#define MBX_UI    0x11
#define MPF_UI    0x10
#define SEC_KEY0  0x78u       /* nothing in there. stock's NOR driver runs from the bank SEC_KEY is in */
#define SEC_KEY   0x68u
#define SEC_STOCK 0x48u
#define SEC_BOOT  8u
#define SEC_LOG   9u
#define SEC_VEC   0x0Fu
#define CORE      4u, 0x5Du   /* for pass */
#define BANK_A    0x5Du, 0x82u
#define UPD       ((const volatile uint16_t *)M_UPD_STATE) /* [3] = 1: may flash, [10]: why not */
#define UPD_YES   0x12u
#define M6M_LEN   0x820000u
#define COPIES    3u
#define COPY_LEN  148u        /* NAND blocks from 1 on, the first 64 good ones are used */
/* stock's NAND writer, from `movs r3, #3 ; movs r2, #0 ; blx <time mod 3>` on. [6] stores r3, TRIES: cmp r0, #3 */
#define PICK      ((volatile uint16_t *)M_UPD_PICK)
#define TRIES     0x3Du

/* right behind the applet. then the sectors: 0x04-0x0F, 0x48-0x7F, no calibration in there */
#define N_SEC     68u
struct part {
    uint32_t magic, ver;
    char name[24];            /* DP1MV200 */
    uint32_t crc[N_SEC];
    uint32_t m6m;             /* crc of C7xFRM.bin */
    uint32_t self;            /* crc of all this */
};
#define PART_MAGIC 0x4D355345u /* "M5SE" */
#define PART_VER   2u

enum { R_OK, R_FILE, R_BUSY, R_BATTERY, R_LINK, R_WRITE, R_OTHER, R_M6M, R_CARD, R_CABLE, R_STOCK };
enum { S_LOOK, S_START, S_END, S_NO, S_M6M };

static struct {
    struct sv v;
    uint8_t buf[SECTOR];
    uint8_t sum[32];          /* stock's sender puts its checksum right behind buf */
    uint32_t crc;             /* of buf */
    uint32_t vec;             /* sector the reset vector goes to */
    struct part part;
} m __attribute__((aligned(32)));

static uint32_t crc_tab[256];
static struct {
    const struct dp2m_app_api *api;
    const char *what, *no;
    void *off;                /* somebody wants to switch the camera off: once this is through */
    int32_t fd;
    uint32_t state, prev, result, wrote, n, all, tries, half, m6m, copy;
} g __attribute__((used)); /* the tests want to have a look */

#include "app.h"

__attribute__((used)) void *memcpy(void *d, const void *s, size_t n) {
    uint8_t *p = d;
    const uint8_t *q = s;
    while (n--) *p++ = *q++;
    return d;
}

__attribute__((noinline)) static uint32_t crc32(const uint8_t *p, uint32_t n, uint32_t crc) {
    crc = ~crc;
    while (n--) crc = crc_tab[(crc ^ *p++) & 0xFFu] ^ (crc >> 8);
    return ~crc;
}

/* the loader does this between steps, but here one takes minutes. nobody else empties the UI's mailbox meanwhile, &
 * whoever finds the pool empty waits */
static void nap(uint32_t ms) {
    void *msg = 0;
    while (stock_prcv_mbx(MBX_UI, &msg) == 0 && msg) {
        if (((const int8_t *)msg)[8] == 6 && !g.off) g.off = msg;
        else stock_rel_mpf(MPF_UI, msg);
        msg = 0;
    }
    stock_dly_tsk(ms);
}

static uint32_t battery(void) {
    uint16_t mv = 0u;
    return stock_bat_mv(&mv) == 0 ? mv : 0u;
}

static void draw(void) {
    static const char *const why[] = {
        [R_FILE] = "CAN'T READ DOOM.BIN", [R_BUSY] = "THE M5 STILL HAS SOMETHING TO DO", [R_BATTERY] = "BATTERY LOW, FULL ONE IN",
        [R_LINK] = "THE M5 DOESN'T ANSWER", [R_WRITE] = "A WRITE FAILED", [R_OTHER] = "UNKNOWN RESET VECTOR",
        [R_M6M] = "CAN'T READ " M6M_FILE, [R_CARD] = "ANOTHER UPDATE FILE ON THE CARD, DELETE IT",
        [R_CABLE] = "TAKE THE CABLE OUT", [R_STOCK] = "STOCK'S UPDATER DOESN'T WANT TO",
    };
    rect(0u, 0u, 640u, 480u, C_BG);
    text(text(16u, 14u, "M5 INSTALLER  ", C_TXT), 14u, m.part.name, C_DIM);
    if (g.what) {
        text(16u, 60u, g.what, C_TXT);
        if (g.all) {
            text(dec(text(dec(16u, 90u, g.n, C_TXT), 90u, " / ", C_DIM), 90u, g.all, C_TXT), 90u, " SECTORS", C_DIM);
            rect(16u, 116u, 16u * g.all, 16u, 0x333Fu);
            rect(16u, 116u, 16u * g.n, 16u, C_OK);
        }
        if (g.tries) {
            text(dec(text(16u, 160u, "DIDN'T TAKE, TRY ", C_ERR), 160u, g.tries + 1u, C_ERR), 160u, ". DON'T SWITCH IT OFF!", C_ERR);
        }
        text(16u, 408u, "DON'T SWITCH IT OFF, KEEP THE BATTERY IN", C_WARN);
        text(16u, 430u, "IF IT GOES OFF ANYWAY: ON AGAIN & SETUP > DOOM", C_DIM);
    } else if (g.state == S_LOOK) {
        text(16u, 60u, "CHECKING DOOM.BIN ...", C_TXT);
    } else if (g.state == S_START) {
        text(16u, 60u, g.m6m ? "1. THE M5'S PART OF THE FIRMWARE, FROM HERE" : "PUTS THE M5'S PART OF THE FIRMWARE IN.", C_TXT);
        text(16u, 82u, g.m6m ? "2. THE REST (" M6M_FILE "), W/ STOCK'S UPDATER" : "TAKES SOME MINUTES, NO PHOTOS MEANWHILE.", C_TXT);
        text(16u, 126u, g.m6m ? "FULL BATTERY, USB OUT. IF 1 GETS CUT:" : "FULL BATTERY, USB OUT. IF IT GETS CUT:", C_TXT);
        text(16u, 148u, "SWITCH IT ON & OPEN THIS AGAIN.", C_TXT);
        text(16u, 430u, "OK: START     MENU: EXIT", C_WARN);
    } else if (g.state == S_M6M) {
        text(16u, 60u, g.wrote ? "THE M5 IS DONE, ALL OF IT READS BACK RIGHT" : "THE M5 HAS THIS VERSION ALREADY", C_OK);
        text(16u, 104u, "NOW THE REST, " M6M_FILE ". STOCK'S UPDATER TAKES", C_TXT);
        text(16u, 126u, "OVER & THE CAMERA RESTARTS BY ITSELF. IT SAYS", C_TXT);
        text(16u, 148u, "1/2, BUT THERE'S NO 2.", C_TXT);
        if (g.copy) {
            uint32_t x = dec(text(16u, 192u, "THE CAMERA STARTS FROM COPY ", C_TXT), 192u, g.copy, C_TXT);
            dec(text(x, 192u, ", THIS GOES TO ", C_TXT), 192u, g.copy < COPIES ? g.copy + 1u : 1u, C_TXT);
            text(16u, 214u, "IF IT GETS CUT: ON AGAIN & OPEN THIS AGAIN.", C_TXT);
            text(16u, 236u, "BUT AT THE VERY END THAT'S THE END OF IT,", C_WARN);
        } else {
            text(16u, 192u, "CAN'T TELL WHICH COPY THE CAMERA STARTS FROM.", C_WARN);
            text(16u, 214u, "A CUT IN THIS ONE CAN BE THE END OF IT,", C_WARN);
        }
        text(16u, g.copy ? 258u : 236u, "SO KEEP THE BATTERY IN UNTIL IT HAS RESTARTED.", C_WARN);
        if (g.result != R_OK) text(16u, 302u, why[g.result], C_ERR);
        text(16u, 408u, "OK: GO ON", C_WARN);
        text(16u, 430u, "MENU: EXIT, IF THE REST IS THIS VERSION ALREADY", C_DIM);
    } else if (g.no) {
        text(16u, 60u, g.no, C_ERR);
        text(16u, 82u, "NOTHING WRITTEN", C_TXT);
        text(16u, 430u, "MENU: EXIT", C_WARN);
    } else if (g.result == R_OK) {
        text(16u, 60u, g.wrote ? "DONE, ALL OF IT READS BACK RIGHT" : "IT'S IN THERE ALREADY, NOTHING WRITTEN", C_OK);
        text(16u, 430u, "SWITCH THE CAMERA OFF & ON", C_WARN);
    } else {
        text(16u, 60u, why[g.result], C_ERR);
        text(16u, 82u, g.half ? "NOT THROUGH YET, BUT NOTHING IS LOST" : "THE CAMERA WORKS AS BEFORE", C_TXT);
        text(16u, 408u, "OK: TRY AGAIN", C_WARN);
        text(16u, 430u, g.half ? "OR OFF & ON & SETUP > DOOM. NO PHOTOS!" : "MENU: EXIT", C_WARN);
    }
    g.api->present_argb();
}

static void show(const char *what, uint32_t all) {
    g.what = what;
    g.n = 0u;
    g.all = all;
    draw();
}

static void one_more(void) {
    g.n++;
    draw();
}

/* what the log guards */
static uint32_t is_core(uint32_t s) {
    return (s >= 4u && s <= 0x0Eu && s != SEC_BOOT && s != SEC_LOG) || (s >= SEC_STOCK && s <= 0x5Cu);
}

static uint32_t rd(uint32_t at, void *p, uint32_t n) {
    uint32_t pos = 0u, got = 0u;
    return g.fd >= 0 && stock_mdf_lseek(g.fd, (int32_t)(g_hdr.image_size + at), 0u, &pos) == 0 && pos == g_hdr.image_size + at &&
           g.api->mdf_read(g.fd, p, n, &got) == 0 && got == n;
}

/* what belongs into sector s as long as the vector is where it is -> buf, crc */
static uint32_t load(uint32_t s) {
    static const uint8_t jump[6] = {0x9Bu, 0x8Cu, 0x2Bu, 0x88u, 0x97u, 0x0Cu}; /* ldi:20 #0x82B88, r12 ; jmp @r12 */
    uint32_t i = s < 0x10u ? s - 4u : s - 0x48u + 12u;
    if (!rd(sizeof(struct part) + i * SECTOR, m.buf, SECTOR) || (m.crc = crc32(m.buf, SECTOR, 0u)) != m.part.crc[i]) return 0u;
    if ((s == SEC_KEY && m.vec >= SEC_KEY) || (s == SEC_KEY0 && m.vec == SEC_KEY0)) memcpy(m.buf + 0x2B88u, jump, sizeof jump);
    else if (s == SEC_VEC) m.buf[0xFFFDu] = (uint8_t)m.vec;
    else if (s == SEC_LOG) {
        memset(m.buf, 0xFF, SECTOR);
        m.buf[0] = m.buf[1] = 0u;
    } else return 1u;
    m.crc = crc32(m.buf, SECTOR, 0u);
    return 1u;
}

/* the link task keeps it for as long as the M5's busy line is up, & stock_m5_hold would wait for that */
static uint32_t power_lock(void) {
    return stock_twai_sem(SEM_POWER, 15000u) == 0;
}

/* off for real. a poll of the link task may be on its way, & a transfer that failed never let go of the M5 */
static uint32_t m5_off(void) {
    uint32_t quiet = 0u;
    (void)sv_idle(1000u);
    stock_m5_release();
    for (uint32_t i = 0u; i < 300u && quiet < 25u; i++) {
        if (!power_lock()) return 0u;
        if (POWER && (USERS == 0u || i >= 100u)) {
            stock_m5_off();
            USERS = 0u;
        }
        quiet = POWER ? 0u : quiet + 1u;
        stock_sig_sem(SEM_POWER);
        nap(20u);
    }
    return quiet;
}

/* version of whoever answers, 0 = doesn't know the service, 0xFF = nobody */
static uint32_t m5_on(void) {
    if (!power_lock()) return 0xFFu;
    stock_sig_sem(SEM_POWER);
    stock_m5_hold();
    for (uint32_t i = 0u; i < 20u; i++) {
        if (sv_idle(3000u)) {
            if (sv_state(&m.v)) return m.v.rx[2];
            m.v.tx[2] = 0u;
            if (sv_send(&m.v, 1u) == 0xF8u && m.v.rx[2] == SV_CMD) return 0u;
        }
        nap(100u);
    }
    return 0xFFu;
}

/* nobody ever takes "written" back, so from the 2nd write on stock wouldn't wait. it gives up after ~4.5 s, an erase may
 * take 5. & the link task goes to sleep after 11 polls w/o an answer: whoever wants the link next waits for it for good */
static uint32_t stock_write(uint32_t s) {
    uint32_t f;
    g.wrote = 1u;
    hw_dcache_clean_range(m.buf, SECTOR + sizeof m.sum);
    stock_clr_flg(FLG_LINK, ~1u);
    if (stock_m5_nor_write(m.buf, s << 16, SECTOR)) return 1u;
    stock_wup_tsk(TSK_LINK);
    uint32_t r = stock_twai_flg(FLG_LINK, 1u, 1u, &f, 10000) == 0;
    if (!r) stock_wup_tsk(TSK_LINK);
    return r;
}

static uint32_t dump(void) {
    hw_dcache_sync();
    uint32_t r = stock_m5_nor_dump();
    hw_dcache_sync();
    if (r) stock_wup_tsk(TSK_LINK);
    return r == 0u;
}

/* 1 & 2 */
static uint32_t way_in(void) {
    static const uint8_t secs[3] = {SEC_LOG, SEC_BOOT, SEC_KEY0};
    uint32_t want[3], bad = 1u, n = 3u, is;
    if (!dump()) return R_LINK;
    is = sv_be32(DUMP + ((SEC_VEC - 4u) << 16) + 0xFFFCu);
    m.vec = SEC_KEY0;
    if (is == ((SEC_BOOT << 16) | 0x2B88u)) {
        /* it has just started w/ that, so hands off */
        m.vec = SEC_BOOT;
        n = 1u;
        g.half = 1u;
    } else if (is != ((SEC_STOCK << 16) | 0x2B88u)) return R_OTHER;
    for (uint32_t t = 0u; bad; t++) {
        if (t == 3u) return R_WRITE;
        show("1/4 WAY BACK IN AFTER A CUT", n);
        for (uint32_t i = 0u; i < n; i++) {
            if (!load(secs[i])) return R_FILE;
            if (!stock_write(secs[i])) return R_WRITE;
            want[i] = m.crc;
            one_more();
        }
        if (!dump()) return R_WRITE;
        bad = 0u;
        for (uint32_t i = 0u; i < n; i++) bad |= crc32(DUMP + ((secs[i] - 4u) << 16), SECTOR, 0u) ^ want[i];
    }
    if (n == 1u) return R_OK;
    if (!load(SEC_VEC)) return R_FILE;
    if (battery() < BAT_MIN) return R_BATTERY;
    show("2/4 START ADDRESS", 0u);
    /* as long as the M5 runs it can be done again, & w/o that it's gone. so there's no way out of here */
    for (g.tries = 0u;; g.tries++) {
        if (g.tries) draw();
        stock_write(SEC_VEC);
        if (dump() && crc32(DUMP + ((SEC_VEC - 4u) << 16), SECTOR, 0u) == m.crc) break;
        nap(100u);
    }
    g.tries = 0u;
    g.half = 1u;
    return R_OK;
}

/* result code, 0 = no answer */
static uint32_t job(uint32_t what, uint32_t s, uint32_t crc) {
    uint32_t seq = sv_start(&m.v, what, s, crc);
    return seq && sv_idle(60000u) && sv_state(&m.v) && m.v.rx[4] == seq ? m.v.rx[3] : 0u;
}

static uint32_t put(uint32_t s) {
    g.wrote = 1u;
    for (uint32_t t = 0u; t < 3u; t++) {
        if (!load(s)) return R_FILE;
        if (sv_data(&m.v, m.buf, 0u, SECTOR) && job(SV_WRITE, s, m.crc) == 1u) return R_OK;
    }
    return R_WRITE;
}

/* reset vector to sector v, 0 = the check itself. the M5 wants to hear what's in there */
static uint32_t vector(uint32_t v) {
    uint32_t crc;
    g.wrote = 1u;
    if (!sv_crc(&m.v, v ? v : SEC_BOOT, &crc) || job(SV_VECTOR, v, crc) != 1u) return 0u;
    m.vec = v ? v : SEC_BOOT;
    return 1u;
}

/* the ways in go last */
static uint32_t nth(uint32_t i) {
    uint32_t s = i < 0x80u ? i : i == 0x80u ? SEC_KEY : SEC_KEY0;
    return (i < 0x5Du ? !is_core(i) : i == SEC_KEY || i == SEC_KEY0 || s == m.vec) ? 0u : s;
}

/* sectors that aren't the package's. LOOK: is there one. a cut may have left cells undecided & the sector still looks
 * right: AGAIN reads each of them 8x & rewrites the one before the first as well, ALL all of them from there on (for
 * when there has been a cut for sure). the core's are rs_close's. w/ nothing but the ways in left it's one of these */
enum { LOOK, PUT, AGAIN, ALL };
static uint32_t pass(uint32_t i, uint32_t end, uint32_t mode) {
    uint32_t is, prev = 0u, wrote = 0u, s, n = 0u, r;
    for (s = i; s < end; s++) n += nth(s) != 0u;
    if (mode != LOOK) show(i < 0x5Du ? "4/4 CORE" : "3/4 BANK A", n);
    for (; i < end; i++) {
        uint32_t looks = mode >= AGAIN || i >= 0x80u ? 8u : 1u;
        if ((s = nth(i)) == 0u) continue;
        if (mode != LOOK) one_more();
        if (!load(s)) return R_FILE;
        if (mode != ALL || !wrote) {
            do {
                if (!sv_crc(&m.v, s, &is)) return R_LINK;
            } while (is == m.crc && --looks);
            if (is == m.crc) {
                prev = s;
                continue;
            }
        }
        if (mode == LOOK) return R_WRITE;
        if (mode >= AGAIN && !wrote && prev && (r = put(prev)) != R_OK) return r;
        if ((r = put(s)) != R_OK) return r;
        wrote = 1u;
    }
    return R_OK;
}

/* ends the log entry if the M5 finds the core complete */
static uint32_t close_core(void) {
    for (uint32_t t = 0u; t < 4u; t++) {
        uint32_t sum = 0u;
        for (uint32_t s = 4u; s < 0x5Du; s++)
            if (is_core(s)) sum = sum * 33u + m.part.crc[s < 0x10u ? s - 4u : s - 0x48u + 12u];
        uint32_t r = job(SV_CLOSE, 0u, sum), weak = m.v.rx[7];
        if (r == 1u) return R_OK;
        if (r == 6u && is_core(weak)) r = put(weak);
        else r = r == 3u ? pass(CORE, PUT) : R_WRITE;
        if (r != R_OK) return r;
    }
    return R_WRITE;
}

/* where the reset vector goes, as a bit that's there for good. if a step got cut the bit may read as either, & one of the
 * sectors is about to be erased: 16 looks, the furthest it has ever got counts, & that one is written once more */
static uint32_t find_vector(void) {
    static const uint8_t vecs[4] = {SEC_BOOT, SEC_STOCK, SEC_KEY, SEC_KEY0};
    uint32_t want[4], is, k = 4u, jump;
    for (uint32_t i = 0u; i < 4u; i++) {
        m.vec = vecs[i];
        if (!load(SEC_VEC)) return R_FILE;
        want[i] = m.crc;
    }
    for (uint32_t i = 0u; i < 16u; i++) {
        if (!sv_crc(&m.v, SEC_VEC, &is)) return R_LINK;
        for (uint32_t j = 0u; j < k; j++)
            if (is == want[j]) k = j;
    }
    if (k == 4u) return R_OTHER;
    m.vec = SEC_KEY;
    if (!load(SEC_KEY)) return R_FILE;
    if (!sv_crc(&m.v, SEC_KEY, &is)) return R_LINK;
    jump = is == m.crc;
    m.vec = vecs[k];
    if (m.vec == SEC_BOOT) (void)vector(0u); /* no: a core write is on, so it has been through */
    if (m.vec == SEC_STOCK && jump && !vector(SEC_STOCK)) return R_WRITE;
    if (m.vec == SEC_KEY && !vector(SEC_STOCK) && !vector(SEC_KEY)) return R_WRITE; /* the 1st only takes a whole core */
    if (m.vec == SEC_KEY0 && jump && !vector(SEC_KEY)) return R_WRITE;
    return R_OK;
}

/* 3 & 4, w/ the rescue program on the other end */
static uint32_t rest(uint32_t mode) {
    uint32_t r = find_vector();
    if (r != R_OK || (r = pass(BANK_A, mode)) != R_OK) return r;
    if (m.vec == SEC_KEY0 && !vector(SEC_KEY)) return R_WRITE;
    r = pass(CORE, LOOK);
    if (r != R_OK && r != R_WRITE) return r;
    if (r != R_OK && m.vec == SEC_STOCK && !vector(0u)) return R_WRITE;
    if (m.vec != SEC_STOCK) {
        if ((r = pass(CORE, PUT)) != R_OK || (r = close_core()) != R_OK) return r;
        if (m.vec == SEC_KEY && !vector(SEC_STOCK)) return R_WRITE;
    }
    return pass(BANK_A, PUT);
}

static uint32_t install(void) {
    uint32_t r, ver = m5_on(), mode = ver == 0u ? PUT : ver == 1u ? AGAIN : ALL;
    if (ver == 0u) {
        if ((r = way_in()) != R_OK) return r;
        show("3/4 M5 OFF & ON", 0u);
        m5_off();
        ver = m5_on();
    } else if (ver == 1u) {
        m.vec = SEC_STOCK;
        r = pass(BANK_A, LOOK);
        if (r == R_OK) r = pass(CORE, LOOK);
        if (r != R_WRITE) return r;
        g.half = 1u;
        if (job(SV_SWITCH, 0u, SV_MAGIC) != 1u) return R_LINK;
        ver = m.v.rx[2];
    }
    if (ver != SV_RESCUE) return R_LINK;
    g.half = 1u;
    if ((r = rest(mode)) != R_OK) return r;
    show("4/4 M5 OFF & ON", 0u);
    m5_off();
    return m5_on() == 1u ? R_OK : R_LINK;
}

static void file_close(void) {
    if (g.fd >= 0) stock_mdf_close(g.fd);
    g.fd = -1;
}

static uint32_t file_open(void) {
    file_close();
    g.fd = stock_mdf_open("I:\\DOOM.BIN", 0u, 0u);
    if (g.fd < 0) g.fd = stock_mdf_open("D:\\DOOM.BIN", 0u, 0u);
    return rd(0u, &m.part, sizeof m.part) && m.part.magic == PART_MAGIC && m.part.ver == PART_VER &&
           crc32((const uint8_t *)&m.part, sizeof m.part - 4u, 0u) == m.part.self;
}

/* C7xFRM.bin. there's none / it's this package's / it isn't, or damaged */
enum { M_NONE, M_OK, M_BAD };
static uint32_t m6m_file(void) {
    uint32_t n = 0u, crc = 0u, got;
    int32_t fd = stock_mdf_open("I:\\" M6M_FILE, 0u, 0u);
    if (fd < 0) return M_NONE;
    do {
        got = 0u;
        if (g.api->mdf_read(fd, m.buf, SECTOR, &got) != 0) break;
        crc = crc32(m.buf, got, crc);
        n += got;
        nap(1u);
    } while (got == SECTOR && n <= M6M_LEN);
    stock_mdf_close(fd);
    return n == M6M_LEN && crc == m.part.m6m ? M_OK : M_BAD;
}

/* would stock's updater take it. a 2nd file & it says "done" w/o doing anything */
static uint32_t m6m_look(void) {
    if (stock_upd_scan((char *)m.buf) != 1u) return R_CARD;
    stock_upd_look();
    if (UPD[3] == 1u) return R_OK;
    uint32_t no = UPD[10];
    return no & 4u ? R_BATTERY : no & 0x38u ? R_CABLE : no & 0x42u ? R_CARD : R_STOCK; /* 2, 0x40: can't read that one, too old */
}

static uint32_t nand(uint32_t sec, uint32_t n, void *dst) {
    if (stock_twai_sem(SEM_FS, 30000u) != 0) return 0u;
    uint32_t r = stock_nand_raw(sec, n, dst);
    stock_sig_sem(SEM_FS);
    return r == 0u;
}

/* the copy the camera starts from, 1-3: block 0 has the header & a list of 64 blocks. 0: that's not what it looks like, or
 * not what runs here */
static uint32_t copy_in_use(void) {
    static const uintptr_t same[3] = {(uintptr_t)stock_upd_scan, (uintptr_t)stock_upd_look, (uintptr_t)stock_nand_raw};
    const uint16_t *list = (const uint16_t *)(m.buf + 0x200);
    const uint32_t *is = (const uint32_t *)(m.buf + 0x400);
    if (!nand(0u, 2u, m.buf) || sv_be32(m.buf) != 0x46554A49u || sv_be32(m.buf + 4) != 0x54535521u) return 0u; /* FUJITSU! */
    uint32_t c = 1u;
    while (c < COPIES && list[0] > c * COPY_LEN) c++;
    for (uint32_t i = 0u, prev = (c - 1u) * COPY_LEN; i < 64u; prev = list[i++])
        if (list[i] <= prev || list[i] > c * COPY_LEN) return 0u;
    for (uint32_t i = 0u; i < 3u; i++) {
        uint32_t at = (same[i] & 0x7FFE00u) >> 9;
        if (!nand(list[at >> 8] * 256u + (at & 255u), 1u, m.buf + 0x400)) return 0u;
        for (uint32_t k = 0u; k < 128u; k++)
            if (is[k] != REG32((same[i] & ~511u) + 4u * k)) return 0u;
    }
    return c;
}

/* sends stock's writer to the next copy & only lets it have 2 goes, the 3rd one would be the copy in use. in RAM, until
 * the camera goes off. a 2nd time finds its own */
static uint32_t aim(void) {
    uint32_t c = copy_in_use();
    if (!c || (PICK[0] & ~3u) != 0x2300u || PICK[1] != 0x2200u || PICK[6] != 0x9302u || (PICK[TRIES] & ~1u) != 0x2802u) return 0u;
    PICK[0] = (uint16_t)(0x2300u | (c < COPIES ? c : 0u)); /* it counts from 0 */
    PICK[2] = PICK[3] = 0x46C0u; /* nop */
    PICK[TRIES] = 0x2802u;
    hw_dcache_clean_range((const void *)M_UPD_PICK, 2u * (TRIES + 1u));
    hw_icache_inv_all();
    return c;
}

/* only back if it can't. a yes wakes the task that does it, & that one restarts the camera */
static uint32_t m6m_go(void) {
    uint32_t r;
    show("LOOKING AT " M6M_FILE, 0u);
    if (m6m_file() != M_OK) return R_M6M;
    if ((r = m6m_look()) != R_OK || g.off) return r;
    stock_argb_clear(); /* stock draws on the other plane, ours would show through */
    stock_argb_commit();
    stock_upd_event(UPD_YES);
    return R_STOCK;
}

/* shots first. OK for all of the others: what's in there starts, so just do it again */
__attribute__((noinline)) static uint32_t run(void) {
    for (uint32_t i = 0u; stock_m5_jobs_cnt() != 0u || stock_cap_pending_any() != 0u; i++) {
        if (i == 0u) show("WAITING FOR THE LAST PHOTO", 0u);
        if (i == 600u) return R_BUSY;
        nap(100u);
    }
    if (battery() < BAT_MIN) return R_BATTERY;
    if (!file_open()) return R_FILE;
    uint32_t r;
    if (g.m6m && !g.half && (r = m6m_look()) != R_OK) return r; /* now rather than in between */
    show("LOOKING AT THE M5", 0u);
    r = install();
    if (r == R_OK) {
        g.half = 0u;
        stock_m5_release();
    } else {
        m5_off(); /* starts from scratch the next time */
    }
    file_close();
    return r;
}

/* stock's own code behind every function or it isn't the camera this one is for */
static uint32_t known_camera(void) {
    for (uint32_t i = 0u; i < stock_sigs * 4u; i++)
        if (REG16(stock_sig[i >> 2].va + 2u * (i & 3u)) != stock_sig[i >> 2].h[i & 3u]) return 0u;
    return 1u;
}

/* all of the file, before anything gets written */
static uint32_t whole_file(void) {
    if (!file_open()) return 0u;
    for (uint32_t s = 4u; s < 0x80u; s++) {
        if (s == 0x10u) s = 0x48u;
        if (!load(s)) return 0u;
        nap(1u);
    }
    file_close();
    return 1u;
}

static void enter(uint32_t state) {
    g.state = state;
    g.what = 0;
    g.prev = ~0u;
    draw();
}

static int32_t step(void) {
    if (g.off) {
        stock_snd_mbx(MBX_UI, g.off); /* the loader's from here on */
        g.off = 0;
        return 0;
    }
    if (g.state == S_LOOK) {
        if (!whole_file()) g.no = "DOOM.BIN IS DAMAGED, COPY IT AGAIN";
        else if ((g.m6m = m6m_file()) == M_BAD) g.no = M6M_FILE " ISN'T THE ONE FOR THIS DOOM.BIN";
        enter(g.no ? S_NO : S_START);
        return 0;
    }
    uint32_t k = keys();
    /* half done: no way back to live view, a photo would wait for an M5 that can't do it */
    if ((k & DP2M_BTN_MENU) && !g.half) return 1;
    if ((k & DP2M_BTN_OK) && (g.state == S_START || (g.state == S_END && g.result != R_OK))) {
        g.result = run();
        if (g.result == R_OK && g.m6m) g.copy = aim();
        enter(g.result == R_OK && g.m6m ? S_M6M : S_END);
        return 0;
    }
    if ((k & DP2M_BTN_OK) && g.state == S_M6M) {
        g.result = m6m_go();
        enter(S_M6M);
        return 0;
    }
    g.api->sleep_ms(33u);
    return 0;
}

int32_t dp2m_rescue_entry(const struct dp2m_app_api *api, uint32_t cmd, uint32_t arg) {
    (void)arg;
    if (cmd == DP2M_APP_INIT) {
        g.api = api;
        g.prev = ~0u;
        g.fd = -1;
        for (uint32_t i = 0u; i < 256u; i++) {
            uint32_t c = i;
            for (uint32_t k = 0u; k < 8u; k++) c = (c >> 1) ^ (0xEDB88320u & (0u - (c & 1u)));
            crc_tab[i] = c;
        }
        if (!known_camera()) {
            g.no = "THIS ONE IS FOR ANOTHER CAMERA";
            g.state = S_NO;
        }
        draw();
        return 0;
    }
    if (cmd == DP2M_APP_STEP) return step();
    if (cmd == DP2M_APP_SHUTDOWN) {
        file_close();
        return 0;
    }
    return -1;
}
