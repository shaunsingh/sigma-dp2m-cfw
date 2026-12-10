// on-camera .cube -> D2ML compiler: streaming .cube parser + fixed-point port of crates/dp2m/src/lut.rs
#ifndef DP2M_LUTFIT_H
#define DP2M_LUTFIT_H

#include <stddef.h>
#include <stdint.h>

#define LF_NV       1377u                       /* 17 Y x 9 Cb x 9 Cr residual lattice */
#define LF_NS       4978u                       /* 17^3 RGB lattice + 65 neutral-gray anchors */
#define LF_NROW     (LF_NS + 3744u)             /* + anisotropic membrane edges */
#define LF_MAXN     65u                         /* largest LUT_3D_SIZE held in RAM (i16 Q14) */
#define LF_D2ML_LEN 0x1040u

enum { LF_OK = 0, LF_E_FORMAT = 1, LF_E_SIZE = 2 };
enum { LF_VX, LF_VR, LF_VZ, LF_VP, LF_VAP, LF_VRCP };

struct lf_row {
    uint16_t idx[4];
    int16_t w[4];   /* Q13 tetra / edge weights */
    int32_t sw;     /* sample weight x 200 */
};

/* header of one 8-byte aligned LF_WS_BYTES block; lf_init points the arrays into the rest of it */
struct lf_ws {
    int64_t *acc;
    int32_t *v[6];                              /* x, r, z, p, ap, rcp (LF_V*) */
    int32_t *d;                                 /* LF_NS x 3 YCbCr residual targets, Q8 */
    struct lf_row *row;
    int16_t *cube;                              /* N^3 x 3 RGB, Q14, R fastest */
    int32_t (*tick)(uint32_t ms);               /* optional, once per solver step (camera: dly_tsk) */
    uint32_t n, rows, err, llen, tag_set;
    int32_t dom[2][3];                          /* DOMAIN_MIN / DOMAIN_MAX, Q16 */
    char tag[8];
    uint32_t ax[3][65];                         /* per axis: (cell << 17) | Q16 fraction at rgb = k / 64 */
    char line[252];                             /* keeps sizeof % 8 == 0 */
};

#define LF_WS_BYTES (sizeof(struct lf_ws) + LF_NV * 8u + 6u * LF_NV * 4u + LF_NS * 12u + \
                     LF_NROW * sizeof(struct lf_row) + LF_MAXN * LF_MAXN * LF_MAXN * 6u)

void lf_init(struct lf_ws *w);
void lf_feed(struct lf_ws *w, const char *buf, uint32_t len);
uint32_t lf_finish(struct lf_ws *w);
/* fit & assemble the 4,160 B D2ML blob; meta = grain_amp, grain_profile, halo_gain, halo_tint */
void lf_fit(struct lf_ws *w, uint8_t *blob, const uint8_t *meta);

#endif
