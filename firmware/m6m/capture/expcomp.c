/* extended exposure compensation: +-5.0 EV in 1/3 EV steps
 * index encoding (stored in stock NVRAM byte 0xA09396E8):
 *   0..18 -> -9..+9  (-3.0..+3.0 EV, stock-compatible, default 9 = 0.0 EV)
 *  19..24 -> +10..+15 (+3.3..+5.0 EV)
 *  25..30 -> -15..-10 (-5.0..-3.3 EV) */
#include "dp2m.h"

struct ev_ae_entry {
    float ev;
    float gain;
    float target;
};

struct ev_str_entry {
    uint32_t idx;
    const char *s;
};

static __attribute__((noinline)) int32_t ev_steps(uint32_t idx) {
    if (idx <= 24u) return (int32_t)idx - 9;
    if (idx <= 30u) return (int32_t)idx - 40;
    return 0;
}

static uint32_t ev_encode(int32_t steps) {
    if (steps >= -9 && steps <= 15) return (uint32_t)(steps + 9);
    if (steps >= -15 && steps <= -10) return (uint32_t)(steps + 40);
    return 9u;
}

/* Q16 EV magnitude for 0xA0002DBA: stock negates idx < 9 and reads idx >= 9 signed directly */
static const int32_t ev_q16_tbl[31] = {
    0x30000, 0x2AAAA, 0x25555, 0x20000, 0x1AAAA, 0x15555, 0x10000, 0x0AAAA, 0x05555,
    0x00000, 0x05555, 0x0AAAA, 0x10000, 0x15555, 0x1AAAA, 0x20000, 0x25555, 0x2AAAA, 0x30000,
    0x35555, 0x3AAAA, 0x40000, 0x45555, 0x4AAAA, 0x50000,
    -0x50000, -0x4AAAA, -0x45555, -0x40000, -0x3AAAA, -0x35555,
};

/* AE table for 0xA003EC88: { ev, 2^ev, metering target } */
static const struct ev_ae_entry ev_ae_tbl[31] = {
    { -3.000000f,  0.1250000f,  50.0f },
    { -2.666660f,  0.1574880f,  50.0f },
    { -2.333330f,  0.1984250f,  50.0f },
    { -2.000000f,  0.2500000f,  50.0f },
    { -1.666660f,  0.3149800f,  50.0f },
    { -1.333330f,  0.3968500f,  50.0f },
    { -1.000000f,  0.5000000f,  50.0f },
    { -0.666660f,  0.6299600f,  50.0f },
    { -0.333330f,  0.7937000f,  50.0f },
    {  0.000000f,  1.0000000f,  50.0f },
    {  0.333330f,  1.2599210f,  56.0f },
    {  0.666660f,  1.5874010f,  63.0f },
    {  1.000000f,  2.0000000f,  70.0f },
    {  1.333330f,  2.5198419f,  76.0f },
    {  1.666660f,  3.1748021f,  82.0f },
    {  2.000000f,  4.0000000f,  87.0f },
    {  2.333330f,  5.0396838f,  92.0f },
    {  2.666660f,  6.3496838f,  96.0f },
    {  3.000000f,  8.0000000f, 100.0f },
    {  3.333330f, 10.0793680f, 100.0f },
    {  3.666660f, 12.6992080f, 100.0f },
    {  4.000000f, 16.0000000f, 100.0f },
    {  4.333330f, 20.1587370f, 100.0f },
    {  4.666660f, 25.3984170f, 100.0f },
    {  5.000000f, 32.0000000f, 100.0f },
    { -5.000000f,  0.0312500f,  50.0f },
    { -4.666660f,  0.0393725f,  50.0f },
    { -4.333330f,  0.0496063f,  50.0f },
    { -4.000000f,  0.0625000f,  50.0f },
    { -3.666660f,  0.0787451f,  50.0f },
    { -3.333330f,  0.0992126f,  50.0f },
};

/* OSD strings: reuse stock ROM pointers for 0..18, custom literals for 19..30 */
static const struct ev_str_entry ev_str_tbl[31] = {
    {  0u, (const char *)(0xA0722308u + M_EV_STR_DELTA) }, /* -3.0 */
    {  1u, (const char *)(0xA0722557u + M_EV_STR_DELTA) }, /* -2.7 */
    {  2u, (const char *)(0xA07224AAu + M_EV_STR_DELTA) }, /* -2.3 */
    {  3u, (const char *)(0xA07222ECu + M_EV_STR_DELTA) }, /* -2.0 */
    {  4u, (const char *)(0xA072253Bu + M_EV_STR_DELTA) }, /* -1.7 */
    {  5u, (const char *)(0xA072248Eu + M_EV_STR_DELTA) }, /* -1.3 */
    {  6u, (const char *)(0xA07222D0u + M_EV_STR_DELTA) }, /* -1.0 */
    {  7u, (const char *)(0xA072251Fu + M_EV_STR_DELTA) }, /* -0.7 */
    {  8u, (const char *)(0xA0722472u + M_EV_STR_DELTA) }, /* -0.3 */
    {  9u, (const char *)(0xA0732A43u + M_EV_STR_DELTA) }, /* $0.0 */
    { 10u, (const char *)(0xA0722469u + M_EV_STR_DELTA) }, /* +0.3 */
    { 11u, (const char *)(0xA0722516u + M_EV_STR_DELTA) }, /* +0.7 */
    { 12u, (const char *)(0xA07222C7u + M_EV_STR_DELTA) }, /* +1.0 */
    { 13u, (const char *)(0xA0722485u + M_EV_STR_DELTA) }, /* +1.3 */
    { 14u, (const char *)(0xA0722532u + M_EV_STR_DELTA) }, /* +1.7 */
    { 15u, (const char *)(0xA07222E3u + M_EV_STR_DELTA) }, /* +2.0 */
    { 16u, (const char *)(0xA07224A1u + M_EV_STR_DELTA) }, /* +2.3 */
    { 17u, (const char *)(0xA072254Eu + M_EV_STR_DELTA) }, /* +2.7 */
    { 18u, (const char *)(0xA07222FFu + M_EV_STR_DELTA) }, /* +3.0 */
    { 19u, "+3.3" },
    { 20u, "+3.7" },
    { 21u, "+4.0" },
    { 22u, "+4.3" },
    { 23u, "+4.7" },
    { 24u, "+5.0" },
    { 25u, "-5.0" },
    { 26u, "-4.7" },
    { 27u, "-4.3" },
    { 28u, "-4.0" },
    { 29u, "-3.7" },
    { 30u, "-3.3" },
};

static void exp_comp_step(int32_t delta) {
    if (stock_mf_spot_active()) return;
    uint32_t cur = stock_get_exp_comp();
    REG32(M_EXP_COMP_UI_CUR) = cur;
    int32_t next = ev_steps(cur) + delta;
    if (next < -15 || next > 15) return;
    uint32_t idx = ev_encode(next);
    REG32(M_EXP_COMP_UI_CUR) = idx;
    stock_set_exp_comp(idx);
    uint32_t tmp = 0u;
    stock_timer_start(0x38u, 1u, 1u, &tmp, 0x4E20u);
    stock_lv_ev_notify();
    stock_ae_solve_ui();
}

static void exp_comp_inc(void) { exp_comp_step(1); }
static void exp_comp_dec(void) { exp_comp_step(-1); }

/* EXIF ExposureBiasValue (0xA003B70A): 0xA0001FCA handles -19..+19 third-stops */
static int32_t ev_exif_steps(uint32_t idx) {
    return ev_steps(idx);
}

/* clamp bkt + exp sum to [-19, +19] so +-5 EV + AEB does not fall through 0xA0001FCA switch8 to 0.0 */
static uint32_t ev_exif_combine(int32_t bkt, int32_t exp) {
    int32_t sum = bkt + exp;
    if (sum > 19) sum = 19;
    else if (sum < -19) sum = -19;
    return stock_ev_steps_f32(sum);
}

/* flash metering (0xA023E3A8) and USB getter stay clamped to stock 0..18 */
static uint32_t ev_get_clamped(void) {
    uint32_t idx = stock_get_exp_comp();
    if (idx <= 18u) return idx;
    return (idx <= 24u) ? 18u : 0u;
}

/* called from ev_osd_str_hook (hooks.S) at 0xA016BECC */
const char *ev_osd_str(int32_t idx, uint32_t *warn) {
    *warn = 0u;
    if (stock_get_expo_sub() == 1u) {
        if (idx < 0)  { *warn = 1u; return ev_str_tbl[0].s; }
        if (idx > 18) { *warn = 1u; return ev_str_tbl[18].s; }
        return ev_str_tbl[idx].s;
    }
    if ((uint32_t)idx <= 30u) return ev_str_tbl[idx].s;
    return ev_str_tbl[9].s;
}

HOOK_WORD(M_EV_Q16_SITE, ev_q16_tbl, M_EV_Q16_OLD);
HOOK_WORD(M_EV_AE_SITE,  ev_ae_tbl,  M_EV_AE_OLD);
HOOK_WORD(M_EV_STR_SITE, ev_str_tbl, M_EV_STR_OLD);

HOOK_CALL(M_EV_INC1_SITE, exp_comp_inc, M_EV_INC_OLD);
HOOK_CALL(M_EV_INC2_SITE, exp_comp_inc, M_EV_INC_OLD);
HOOK_CALL(M_EV_INC3_SITE, exp_comp_inc, M_EV_INC_OLD);
HOOK_CALL(M_EV_DEC1_SITE, exp_comp_dec, M_EV_DEC_OLD);
HOOK_CALL(M_EV_DEC2_SITE, exp_comp_dec, M_EV_DEC_OLD);
HOOK_CALL(M_EV_DEC3_SITE, exp_comp_dec, M_EV_DEC_OLD);

HOOK_CALL(M_EV_EXIF_STEPS_SITE, ev_exif_steps,   M_EV_EXIF_STEPS_OLD);
HOOK_CALL(M_EV_EXIF_COMB1_SITE, ev_exif_combine, M_EV_EXIF_COMB_OLD);
HOOK_CALL(M_EV_EXIF_COMB2_SITE, ev_exif_combine, M_EV_EXIF_COMB_OLD);
HOOK_CALL(M_EV_CLAMP1_SITE,     ev_get_clamped,  M_EV_GET_OLD);
HOOK_CALL(M_EV_CLAMP2_SITE,     ev_get_clamped,  M_EV_GET_OLD);
HOOK_CALL(M_EV_CLAMP3_SITE,     ev_get_clamped,  M_EV_GET_OLD);
