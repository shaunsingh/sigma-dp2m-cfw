// on-camera .cube -> D2ML compiler (fixed-point port of crates/dp2m/src/lut.rs `compile_cube_to_d2ml`)
// same samples (17^3 RGB lattice x1.0 + 65 gray anchors x2.5), same Sakamoto tetra weights & same
// Jacobi-PCG system (A^T W A + 0.1 L_aniso + 0.005 I) scaled x200 so every weight is an integer:
// data 200/500, Y edges 20, Cb/Cr edges 5, Tikhonov 1. Q13 weights, Q16 x/p/z, Q8 r/ap. The matrix does
// not depend on the .cube (Jacobi-preconditioned condition number ~50): PCG reaches the fixed-point
// noise floor in ~50 steps and stops once r.z makes no new minimum (iterating on would drift x).
// Host-tested against `dp2m lut`: <= 0.7% of the 4,131 residuals differ, never by more than 1 LSB
#include "lutfit.h"

void *memcpy(void *d, const void *s, size_t n);
void *memset(void *d, int c, size_t n);

/* i64 kernels: ARM mode (smull/smlal), placed beyond Thumb BL reach by m6m.ld -> opaque pointer calls */
#if defined(__arm__)
#define LF_ARM __attribute__((target("arm"), noinline))
#else
#define LF_ARM __attribute__((noinline))
#endif
#define LF_FAR(fn) ({ __typeof__(&fn) f_ = fn; __asm__("" : "+r"(f_)); f_; })

#define LF_ITERS 120u
#define LF_STALL 5u

_Static_assert(sizeof(struct lf_ws) % 8u == 0u, "lf_ws arrays follow the header 8-byte aligned");

/* BT.601 full-range RGB -> YCbCr x 255 x 2^16 (Y row sums to 255 x 2^16, Cb/Cr rows to 0) */
static const int32_t lf_k[9] = {
    4996792, 9809756, 1905132, -2819858, -5535982, 8355840, 8355840, -6996982, -1358858,
};

/* ---- .cube parser ---- */

static const char *lf_ws_skip(const char *s) {
    while ((uint8_t)(*s - 1) < 0x20u) s++;
    return s;
}

static uint32_t lf_pfx(const char **s, const char *kw) {
    const char *p = *s;
    while (*kw)
        if (*p++ != *kw++) return 0u;
    *s = p;
    return 1u;
}

static uint32_t lf_div(uint64_t a, uint64_t b, uint32_t ib, uint32_t fb);

/* one decimal float token -> fixed point with fb fraction bits (|value| saturated at 2^14), rounded;
 * returns the end of the token or 0 if it is not a number */
static const char *lf_num(const char *s, int32_t *out, uint32_t fb) {
    s = lf_ws_skip(s);
    uint32_t neg = *s == '-', m = 0u, seen = 0u, dot = 0u;
    int32_t e = 0;
    if (neg || *s == '+') s++;
    for (;; s++) {
        uint32_t c = (uint32_t)(uint8_t)*s - '0';
        if (c == (uint32_t)('.' - '0') && !dot) {
            dot = 1u;
            continue;
        }
        if (c > 9u) break;
        seen = 1u;
        if (m < 100000000u) {
            m = m * 10u + c;
            e -= (int32_t)dot;
        } else {
            e += (int32_t)!dot;
        }
    }
    if (!seen) return 0;
    if ((*s | 0x20) == 'e') {
        uint32_t en = *++s == '-', x = 0u;
        if (en || *s == '+') s++;
        if ((uint32_t)(*s - '0') > 9u) return 0;
        for (; (uint32_t)(*s - '0') <= 9u; s++)
            if (x < 1000u) x = x * 10u + (uint32_t)(*s - '0');
        e += en ? -(int32_t)x : (int32_t)x;
    }
    if ((uint8_t)*s > ' ') return 0;
    uint32_t den = 1u;
    for (; e > 0 && m < 16384u; e--) m *= 10u;
    for (; e < 0; e++) {
        if (den < 1000000000u) den *= 10u;
        else m /= 10u;
    }
    int32_t v = (int32_t)((lf_div(m, den, 14u, fb + 1u) + 1u) >> 1);
    *out = neg ? -v : v;
    return s;
}

/* exactly n numbers and nothing else on the line */
static uint32_t lf_vec(const char *s, int32_t *out, uint32_t n, uint32_t fb) {
    for (uint32_t i = 0u; i < n; i++)
        if (!(s = lf_num(s, &out[i], fb))) return 0u;
    return !*lf_ws_skip(s);
}

/* lut.rs `CubeLut::parse` line rules: unknown lines are ignored, keyword lines must be well formed */
static void lf_line(struct lf_ws *w) {
    const char *s = lf_ws_skip(w->line);
    int32_t v[3];
    if (!*s || *s == '#') return;
    if (lf_pfx(&s, "TITLE")) {
        /* rest.trim().trim_matches('"').trim(), then the first 7 ASCII graphic/space bytes */
        const char *e = s;
        while (*e) e++;
        while (e > s && ((uint8_t)e[-1] <= ' ' || e[-1] == '"')) e--;
        while (s < e && ((uint8_t)*s <= ' ' || *s == '"')) s++;
        if (s < e) {
            uint32_t n = 0u;
            memset(w->tag, 0, sizeof w->tag);
            for (; s < e && n < 7u; s++)
                if ((uint8_t)(*s - 0x20) < 0x5Fu) w->tag[n++] = *s;
            w->tag_set = 1u;
        }
        return;
    }
    for (uint32_t k = 0u; k < 2u; k++)
        if (lf_pfx(&s, k ? "DOMAIN_MAX" : "DOMAIN_MIN")) {
            if (!lf_vec(s, w->dom[k], 3u, 16u)) w->err = LF_E_FORMAT;
            return;
        }
    if (lf_pfx(&s, "LUT_3D_INPUT_RANGE")) {
        if (!lf_vec(s, v, 2u, 16u)) w->err = LF_E_FORMAT;
        for (uint32_t c = 0u; c < 3u; c++) {
            w->dom[0][c] = v[0];
            w->dom[1][c] = v[1];
        }
        return;
    }
    if (lf_pfx(&s, "LUT_3D_SIZE")) {
        if (!lf_vec(s, v, 1u, 0u) || v[0] < 2) w->err = LF_E_FORMAT;
        else if (v[0] > (int32_t)LF_MAXN) w->err = LF_E_SIZE;
        w->n = (uint32_t)v[0];
        return;
    }
    if (lf_pfx(&s, "LUT_1D_")) {
        w->err = LF_E_FORMAT;
        return;
    }
    if (!lf_vec(s, v, 3u, 14u)) return;
    if (w->rows >= (w->n ? w->n * w->n * w->n : LF_MAXN * LF_MAXN * LF_MAXN)) {
        w->err = LF_E_FORMAT;
        return;
    }
    int16_t *dst = &w->cube[w->rows++ * 3u];
    for (uint32_t c = 0u; c < 3u; c++) dst[c] = (int16_t)(v[c] > 32767 ? 32767 : v[c] < -32768 ? -32768 : v[c]);
}

void lf_init(struct lf_ws *w) {
    memset(w, 0, sizeof *w);
    uint8_t *m = (uint8_t *)(w + 1);
    w->acc = (int64_t *)(void *)m;
    m += LF_NV * 8u;
    for (uint32_t k = 0u; k < 6u; k++, m += LF_NV * 4u) w->v[k] = (int32_t *)(void *)m;
    w->d = (int32_t *)(void *)m;
    w->row = (struct lf_row *)(void *)(m + LF_NS * 12u);
    w->cube = (int16_t *)(void *)(w->row + LF_NROW);
    for (uint32_t c = 0u; c < 3u; c++) w->dom[1][c] = 65536;
}

void lf_feed(struct lf_ws *w, const char *buf, uint32_t len) {
    for (; len; len--) {
        char c = *buf++;
        if (c == '\n' || c == '\r') {
            w->line[w->llen] = 0;
            if (!w->err) lf_line(w);
            w->llen = 0u;
        } else if (w->llen < sizeof w->line - 1u && (w->llen || w->rows || w->n || (uint8_t)c < 0x80u)) {
            w->line[w->llen++] = c; /* (a UTF-8 BOM ahead of the header is not part of any line) */
        }
    }
}

/* floor(a * 2^fb / b) for a < b * 2^ib, saturated (ib + fb <= 31) */
static uint32_t lf_div(uint64_t a, uint64_t b, uint32_t ib, uint32_t fb) {
    while ((a | b) >> 55) {
        a >>= 1;
        b >>= 1;
    }
    if (!b) return 0u;
    for (uint32_t i = 1u; i < ib; i++) b <<= 1;
    if (a >= b << 1) return 0x7FFFFFFFu;
    uint32_t q = 0u;
    for (uint32_t i = ib + fb; i; i--) {
        q <<= 1;
        if (a >= b) {
            a -= b;
            q |= 1u;
        }
        a <<= 1;
    }
    return q;
}

uint32_t lf_finish(struct lf_ws *w) {
    if (w->llen) lf_feed(w, "\n", 1u);
    uint32_t n = w->n, nm1 = n - 1u;
    if (w->err) return w->err;
    if (!n || w->rows != n * n * n) return LF_E_FORMAT;
    for (uint32_t c = 0u; c < 3u; c++) {
        int32_t lo = w->dom[0][c], span = w->dom[1][c] - lo;
        if (span <= 0) return LF_E_FORMAT;
        for (uint32_t k = 0u; k <= 64u; k++) {
            int32_t num = (int32_t)(k << 10) - lo;
            uint32_t pq = num <= 0 ? 0u : num >= span ? nm1 << 16 : (lf_div((uint32_t)num, (uint32_t)span, 1u, 22u) * nm1) >> 6;
            uint32_t i0 = pq >> 16;
            if (i0 >= nm1) i0 = nm1 - 1u;
            w->ax[c][k] = (i0 << 17) | (pq - (i0 << 16));
        }
    }
    return LF_OK;
}

/* ---- fit ---- */

/* Q17 RGB -> Q8 YCbCr clamped to [0, 255] like lut.rs `rgb_to_ycbcr` (coefficients split 12/12 bit) */
static void lf_ycc(const int32_t *rgb, int32_t *out) {
    const int32_t *k = lf_k;
    for (uint32_t c = 0u; c < 3u; c++) {
        int32_t h = 0, l = 0;
        for (uint32_t j = 0u; j < 3u; j++, k++) {
            h += (*k >> 12) * rgb[j];
            l += (*k & 0xFFF) * rgb[j];
        }
        int32_t v = ((h + ((l + 2048) >> 12) + 4096) >> 13) + (c ? 32768 : 0);
        out[c] = v < 0 ? 0 : v > 65280 ? 65280 : v;
    }
}

static int32_t lf_lerp(int32_t a, int32_t b, uint32_t f) {
    return a + (((b - a) * (int32_t)f + 2048) >> 12);
}

/* trilinear `CubeLut::eval` at rgb = k / 64 (Q17, clamped to [0, 1]) -> Q8 YCbCr */
static __attribute__((noinline)) void lf_eval(const struct lf_ws *w, const uint32_t *k, int32_t *ycc) {
    uint32_t st[3] = { 3u, w->n * 3u, w->n * w->n * 3u }, f[3], base = 0u;
    for (uint32_t c = 0u; c < 3u; c++) {
        uint32_t a = w->ax[c][k[c]];
        base += (a >> 17) * st[c];
        f[c] = (a & 0x1FFFFu) >> 4;
    }
    const int16_t *v = w->cube + base;
    int32_t rgb[3], e[4];
    for (uint32_t c = 0u; c < 3u; c++, v++) {
        for (uint32_t j = 0u; j < 4u; j++) {
            const int16_t *q = v + (j & 1u ? st[1] : 0u) + (j & 2u ? st[2] : 0u);
            e[j] = lf_lerp(q[0] * 8, q[3] * 8, f[0]);
        }
        int32_t o = lf_lerp(lf_lerp(e[0], e[1], f[1]), lf_lerp(e[2], e[3], f[1]), f[2]);
        rgb[c] = o < 0 ? 0 : o > (1 << 17) ? (1 << 17) : o;
    }
    lf_ycc(rgb, ycc);
}

/* Sakamoto 6-simplex tetra (lut.rs `tetra_weights`) on the Q8 YCbCr input, Q13 weights: walk the axes
 * in descending fraction order (a tie only swaps a vertex that gets weight 0) */
static __attribute__((noinline)) void lf_tetra(const int32_t *ycc, struct lf_row *rw) {
    uint32_t iy = (uint32_t)ycc[0] >> 12, ib = (uint32_t)ycc[1] >> 13, ic = (uint32_t)ycc[2] >> 13;
    if (iy > 15u) iy = 15u;
    if (ib > 7u) ib = 7u;
    if (ic > 7u) ic = 7u;
    int32_t f[3] = { (ycc[0] - (int32_t)(iy << 12)) * 2, ycc[1] - (int32_t)(ib << 13), ycc[2] - (int32_t)(ic << 13) };
    uint32_t s[3] = { 81u, 9u, 1u };
    for (uint32_t k = 0u; k < 3u; k++) {
        uint32_t j = k & 1u;
        if (f[j + 1u] > f[j]) {
            int32_t t = f[j];
            f[j] = f[j + 1u];
            f[j + 1u] = t;
            uint32_t u = s[j];
            s[j] = s[j + 1u];
            s[j + 1u] = u;
        }
    }
    uint32_t p0 = iy * 81u + ib * 9u + ic;
    rw->idx[0] = (uint16_t)p0;
    rw->idx[1] = (uint16_t)(p0 + s[0]);
    rw->idx[2] = (uint16_t)(p0 + s[0] + s[1]);
    rw->idx[3] = (uint16_t)(p0 + 91u);
    rw->w[0] = (int16_t)(8192 - f[0]);
    rw->w[1] = (int16_t)(f[0] - f[1]);
    rw->w[2] = (int16_t)(f[1] - f[2]);
    rw->w[3] = (int16_t)f[2];
}

/* ch < 3: r = A^T W d_ch (x 200, Q8). ch = 3: ap = (A^T W A + I) p (x 200, Q8), returns p . ap (Q24) */
LF_ARM static int64_t lf_apply(struct lf_ws *w, uint32_t ch) {
    const int32_t *p = w->v[LF_VP], *d = w->d + ch;
    int64_t *acc = w->acc;
    for (uint32_t u = 0u; u < LF_NV; u++) acc[u] = ch < 3u ? 0 : (int64_t)p[u] * 8192;
    const struct lf_row *rw = w->row;
    for (uint32_t n = ch < 3u ? LF_NS : LF_NROW; n; n--, rw++, d += 3) {
        int32_t t;
        if (ch < 3u) {
            t = *d;
        } else {
            int64_t s = (int64_t)rw->w[0] * p[rw->idx[0]] + (int64_t)rw->w[1] * p[rw->idx[1]] +
                        (int64_t)rw->w[2] * p[rw->idx[2]] + (int64_t)rw->w[3] * p[rw->idx[3]];
            t = (int32_t)((s + 4096) >> 13);
        }
        for (uint32_t k = 0u; k < 4u; k++) acc[rw->idx[k]] += (int64_t)(rw->sw * rw->w[k]) * t;
    }
    int64_t pap = 0;
    int32_t *out = w->v[ch < 3u ? LF_VR : LF_VAP];
    for (uint32_t u = 0u; u < LF_NV; u++) {
        int32_t a = ch < 3u ? (int32_t)((acc[u] + (1 << 12)) >> 13) : (int32_t)((acc[u] + (1 << 20)) >> 21);
        out[u] = a;
        pap += (int64_t)a * p[u];
    }
    return pap;
}

/* x += alpha p, r -= alpha ap, z = D^-1 r; returns r . z (alpha Q24) */
LF_ARM static int64_t lf_step(struct lf_ws *w, int32_t alpha) {
    int32_t *x = w->v[LF_VX], *r = w->v[LF_VR], *z = w->v[LF_VZ];
    const int32_t *p = w->v[LF_VP], *ap = w->v[LF_VAP], *rcp = w->v[LF_VRCP];
    int64_t rz = 0;
    for (uint32_t u = 0u; u < LF_NV; u++) {
        x[u] += (int32_t)(((int64_t)alpha * p[u] + (1 << 23)) >> 24);
        int32_t ru = r[u] - (int32_t)(((int64_t)alpha * ap[u] + (1 << 23)) >> 24);
        int32_t zu = (int32_t)(((int64_t)ru * rcp[u] + (1 << 13)) >> 14);
        r[u] = ru;
        z[u] = zu;
        rz += (int64_t)ru * zu;
    }
    return rz;
}

/* p = z + beta p (beta Q24) */
LF_ARM static void lf_dir(struct lf_ws *w, int32_t beta) {
    int32_t *p = w->v[LF_VP];
    const int32_t *z = w->v[LF_VZ];
    for (uint32_t u = 0u; u < LF_NV; u++) p[u] = z[u] + (int32_t)(((int64_t)beta * p[u] + (1 << 23)) >> 24);
}

void lf_fit(struct lf_ws *w, uint8_t *blob, const uint8_t *meta) {
    struct lf_row *rw = w->row;
    int32_t *d = w->d;
    uint32_t k[3] = { 0u, 0u, 0u };
    for (uint32_t s = 0u; s < LF_NS; s++, rw++, d += 3) {
        int32_t rgb[3] = { (int32_t)(k[0] << 11), (int32_t)(k[1] << 11), (int32_t)(k[2] << 11) }, in[3], out[3];
        LF_FAR(lf_ycc)(rgb, in);
        LF_FAR(lf_eval)(w, k, out);
        for (uint32_t c = 0u; c < 3u; c++) d[c] = out[c] - in[c];
        LF_FAR(lf_tetra)(in, rw);
        rw->sw = s < 4913u ? 200 : 500;
        /* next sample: rgb lattice i / 16 (b fastest, then g, then r), then the gray ramp k / 64 */
        if (s >= 4912u) {
            k[0] = k[1] = k[2] = s - 4912u;
        } else if ((k[2] += 4u) > 64u) {
            k[2] = 0u;
            if ((k[1] += 4u) > 64u) {
                k[1] = 0u;
                k[0] += 4u;
            }
        }
    }
    /* membrane edges to the +Y / +Cb / +Cr neighbour (in this order per vertex) */
    for (uint32_t u = 0u; u < LF_NV; u++) {
        uint32_t c[3] = { u / 81u, u / 9u, u };
        for (uint32_t j = 0u; j < 3u; j++) {
            if (c[j] % (j ? 9u : 17u) == (j ? 8u : 16u)) continue;
            rw->idx[0] = rw->idx[2] = rw->idx[3] = (uint16_t)u;
            rw->idx[1] = (uint16_t)(u + (j == 0u ? 81u : j == 1u ? 9u : 1u));
            rw->w[0] = 8192;
            rw->w[1] = -8192;
            rw->w[2] = rw->w[3] = 0;
            rw->sw = j ? 5 : 20;
            rw++;
        }
    }
    /* Jacobi preconditioner: rcp = 2^30 / diag (Q8) */
    int32_t *dg = w->v[LF_VAP], *rcp = w->v[LF_VRCP];
    for (uint32_t u = 0u; u < LF_NV; u++) dg[u] = 256;
    for (rw = w->row; rw < w->row + LF_NROW; rw++)
        for (uint32_t j = 0u; j < 4u; j++) dg[rw->idx[j]] += (rw->sw * rw->w[j] * (rw->w[j] >> 5)) >> 13;
    for (uint32_t u = 0u; u < LF_NV; u++) rcp[u] = (int32_t)((1u << 30) / (uint32_t)dg[u]);

    memset(blob, 0, LF_D2ML_LEN);
    memcpy(blob, "D2ML\x01", 5u);
    memcpy(blob + 5, meta, 4u);
    memcpy(blob + 9, w->tag, 7u);
    for (uint32_t ch = 0u; ch < 3u; ch++) {
        LF_FAR(lf_apply)(w, ch);
        memset(w->v[LF_VX], 0, LF_NV * 4u);
        int64_t rz = LF_FAR(lf_step)(w, 0), best = rz;
        LF_FAR(lf_dir)(w, 0);
        for (uint32_t it = 0u, stall = 0u; it < LF_ITERS && rz > 0 && stall < LF_STALL; it++) {
            if (w->tick) w->tick(1u);
            int64_t pap = LF_FAR(lf_apply)(w, 3u);
            if (pap <= 0) break;
            int64_t rzn = LF_FAR(lf_step)(w, (int32_t)lf_div((uint64_t)rz, (uint64_t)pap, 7u, 24u));
            LF_FAR(lf_dir)(w, (int32_t)lf_div((uint64_t)rzn, (uint64_t)rz, 7u, 24u));
            rz = rzn;
            stall = rz < best ? 0u : stall + 1u;
            if (rz < best) best = rz;
        }
        const int32_t *x = w->v[LF_VX];
        for (uint32_t u = 0u; u < LF_NV; u++) {
            int32_t q = (x[u] + (1 << 14)) >> 15;
            blob[0x10u + u * 3u + ch] = (uint8_t)(q > 126 ? 126 : q < -126 ? -126 : q);
        }
    }
}
