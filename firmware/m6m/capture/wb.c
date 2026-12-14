// Custom WB: measured or Kelvin white point + G/M & A/B shift, written into stock preset 6
#include "dp2m.h"

#define WB_SLOT   (M_WB_PRESETS + 0x30u) /* preset 6: Q16 x, y */
#define WB_CUSTOM 8u                     /* stock WB menu value */
#define WB_MQ0    (64 << 4)              /* Q4 mired of wb_loc[0] */
#define WB_N      46u

// Planckian locus (Kim et al. cubic fit) every 8 mired from 64: Q16 x, y & xy step of 0.002 Duv toward green
static const int16_t wb_loc[WB_N][4] = {
    {17202, 17410, -99, 120}, {17447, 17726, -96, 126}, {17704, 18052, -92, 134}, {17972, 18385, -87, 141},
    {18252, 18723, -83, 150}, {18542, 19066, -77, 158}, {18842, 19412, -71, 167}, {19151, 19759, -65, 177},
    {19468, 20106, -58, 187}, {19794, 20451, -50, 197}, {20126, 20794, -42, 208}, {20466, 21134, -34, 218},
    {20811, 21469, -25, 229}, {21163, 21798, -15, 240}, {21518, 22120, -5, 251}, {21879, 22436, 5, 262},
    {22242, 22743, 15, 272}, {22609, 23042, 26, 283}, {22979, 23331, 37, 293}, {23350, 23611, 47, 303},
    {23722, 23881, 58, 312}, {24095, 24141, 69, 321}, {24468, 24390, 80, 330}, {24841, 24628, 90, 338},
    {25217, 24862, 98, 344}, {25585, 25082, 109, 352}, {25949, 25288, 119, 359}, {26309, 25483, 130, 366},
    {26666, 25666, 140, 372}, {27019, 25837, 150, 377}, {27367, 25997, 159, 383}, {27712, 26145, 169, 388},
    {28053, 26283, 178, 392}, {28390, 26409, 187, 396}, {28722, 26526, 195, 399}, {29050, 26632, 203, 402},
    {29374, 26728, 211, 405}, {29694, 26815, 219, 408}, {30009, 26892, 226, 410}, {30320, 26960, 233, 411},
    {30626, 27020, 240, 413}, {30928, 27070, 246, 414}, {31225, 27113, 252, 415}, {31518, 27148, 258, 415},
    {31806, 27175, 263, 415}, {32089, 27196, 269, 415},
};

static uint32_t wb_meas[2];

static int32_t wb_clamp(int32_t v, int32_t lo, int32_t hi) {
    return v < lo ? lo : v > hi ? hi : v;
}

// locus x, y & G/M step at Q4 mired
static void wb_at(int32_t mq, int32_t *p) {
    uint32_t t = (uint32_t)wb_clamp(mq - WB_MQ0, 0, (int32_t)(WB_N - 1u) << 7);
    uint32_t i = t >> 7, f = t & 127u;
    if (i == WB_N - 1u) {
        i--;
        f = 128u;
    }
    for (uint32_t k = 0u; k < 4u; k++)
        p[k] = wb_loc[i][k] + (((wb_loc[i + 1u][k] - wb_loc[i][k]) * (int32_t)f) >> 7);
}

// A/B moves along the locus 5 mired a step, G/M across it; a measured point borrows its nearest row
static void wb_calc(void) {
    const int8_t *w = wb_cfg();
    int32_t gm = wb_clamp(w[WB_GM], -9, 9), ab = wb_clamp(w[WB_AB], -9, 9);
    int32_t x = (int32_t)wb_meas[0], y = (int32_t)wb_meas[1], mq, p[4], q[4];
    if (w[WB_SRC]) {
        uint32_t k = (uint32_t)(wb_clamp(w[WB_K], WB_K_MIN, WB_K_MAX) + WB_K0) * 100u;
        mq = (int32_t)(16000000u / k);
    } else {
        uint32_t best = ~0u, bi = 0u;
        for (uint32_t i = 0u; i < WB_N; i++) {
            int32_t dx = wb_loc[i][0] - x, dy = wb_loc[i][1] - y;
            uint32_t d = (uint32_t)(dx * dx) + (uint32_t)(dy * dy);
            if (d < best) {
                best = d;
                bi = i;
            }
        }
        mq = WB_MQ0 + (int32_t)(bi << 7);
    }
    wb_at(mq, p);
    wb_at(mq + ab * 80, q);
    if (w[WB_SRC]) {
        x = p[0];
        y = p[1];
    }
    x += q[0] - p[0] + gm * q[2];
    y += q[1] - p[1] + gm * q[3];
    REG32(WB_SLOT) = (uint32_t)wb_clamp(x, 0x4001, 0x8A3D);
    REG32(WB_SLOT + 4u) = (uint32_t)wb_clamp(y, 0x4001, 0x7D70);
}

// no-op until AWB init has read the measured point
void wb_sync(void) {
    if (!wb_meas[0]) return;
    wb_calc();
    if (stock_wb_get() == WB_CUSTOM) stock_awb_preset(6u);
}

static void wb_take(void) {
    wb_meas[0] = REG32(WB_SLOT);
    wb_meas[1] = REG32(WB_SLOT + 4u);
    wb_calc();
}

// AWB init: slot 6 holds NOR id 0x10 (or Sunlight if blank)
void wb_boot_hook(void) {
    wb_take();
    stock_awb_preset_gains();
}
HOOK_CALL(M_WB_BOOT_SITE, wb_boot_hook, M_WB_GAINS_OLD);

// new measurement becomes the source w/o shift; caller selects preset 6 next
void wb_meas_hook(const void *x, const void *y) {
    int8_t *w = wb_cfg();
    stock_awb_meas_store(x, y);
    w[WB_GM] = w[WB_AB] = w[WB_SRC] = 0;
    wb_take();
}
HOOK_CALL(M_WB_MEAS_SITE, wb_meas_hook, M_WB_MEAS_OLD);

// stills & CAMF WBXYValue use M5's own copy (SL-CWBData), which only the measure path sends;
// preset 6 alone moved LV but not the shots (DP1M)
static uint32_t wb_sent[2];

// Q16 -> big-endian IEEE double, v > 0
static void wb_dbl(uint32_t v, uint32_t *d) {
    uint32_t e = 16u;
    while (!(v >> e)) e--;
    d[0] = ((1007u + e) << 20) | ((v ^ (1u << e)) << (20u - e));
    d[1] = 0u;
}

// stock CWB write reads NOR id 0x10 here; hand it preset 6 instead
uint32_t wb_cwb_read(uint32_t id, uint32_t len, uint32_t *buf) {
    uint32_t r = stock_nor_read(id, len, buf);
    if (wb_meas[0]) {
        wb_sent[0] = REG32(WB_SLOT);
        wb_sent[1] = REG32(WB_SLOT + 4u);
        wb_dbl(wb_sent[0], buf);
        wb_dbl(wb_sent[1], buf + 2);
    }
    return r;
}
HOOK_CALL(M_WB_CWB_READ_SITE, wb_cwb_read, M_NOR_READ_OLD);

// stock CWB write again when preset 6 moved since the last send; ~0.5-1 s (500 ms stock delay + ack)
void wb_push(void) {
    if (!wb_meas[0] || (REG32(WB_SLOT) == wb_sent[0] && REG32(WB_SLOT + 4u) == wb_sent[1])) return;
    stock_m5_hold();
    if (stock_cwb_write() != 1u) wb_sent[0] = 0u;
    stock_m5_release();
}
