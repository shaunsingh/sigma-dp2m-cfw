// ARM946E-S (ARMv5TE BE) LV HUD kernels:
// 32-byte burst fill_argb, zero-stack run-length BT.601 DSP histogram accumulator,
// const-span + carry-over SWAR peaking, Im_REC0 peaking mask blit, 8-word OR-reject zebras, and 8-word fast-skip false color
#include "dp2m.h"
#include "catalog.h"

#if ZEBRA_THRESH < 142 || ZEBRA_THRESH > 255
#error "ZEBRA_THRESH must be in 142..255 for dual-zebra immediate"
#endif

    .syntax unified
    .arm

.equ FB_W,         640
.equ LV_H,         424

.equ HIST_BINS,    64
.equ HIST_PAD_R,   45
.equ HIST_PAD_G,   34
.equ HIST_PAD_B,   57
.equ HIST_STR_R,   (HIST_BINS + 2 * HIST_PAD_R)
.equ HIST_STR_G,   (HIST_BINS + 2 * HIST_PAD_G)
.equ HIST_STR_B,   (HIST_BINS + 2 * HIST_PAD_B)
.equ HIST_WORDS,   (HIST_BINS + HIST_STR_R + HIST_STR_G + HIST_STR_B)
.equ HIST_OFF_R,   ((HIST_BINS + HIST_PAD_R) * 4)
.equ HIST_OFF_G,   ((HIST_BINS + HIST_STR_R + HIST_PAD_G) * 4)
.equ HIST_OFF_B,   ((HIST_BINS + HIST_STR_R + HIST_STR_G + HIST_PAD_B) * 4)

// materialize 32-bit compile-time constant with zero literal pool ($d) words
.macro mov32 reg, val
    .if ((\val) & 0xFFFFFFFF) == 0
        mov     \reg, #0
    .else
        .set _m32_init, 0
        .if ((\val) & 0xFF000000) != 0
            mov     \reg, #((\val) & 0xFF000000)
            .set _m32_init, 1
        .endif
        .if ((\val) & 0x00FF0000) != 0
            .if _m32_init
                orr     \reg, \reg, #((\val) & 0x00FF0000)
            .else
                mov     \reg, #((\val) & 0x00FF0000)
                .set _m32_init, 1
            .endif
        .endif
        .if ((\val) & 0x0000FF00) != 0
            .if _m32_init
                orr     \reg, \reg, #((\val) & 0x0000FF00)
            .else
                mov     \reg, #((\val) & 0x0000FF00)
                .set _m32_init, 1
            .endif
        .endif
        .if ((\val) & 0x000000FF) != 0
            .if _m32_init
                orr     \reg, \reg, #((\val) & 0x000000FF)
            .else
                mov     \reg, #((\val) & 0x000000FF)
            .endif
        .endif
    .endif
.endm

// materialize repeated 16-bit halfword ((hw << 16) | hw) in 2-3 insns with optional condition code
.macro mov16x2 reg, hw, cc=
    .if ((\hw) & 0xFF00) == 0
        mov\cc  \reg, #((\hw) & 0xFF)
    .else
        mov\cc  \reg, #((\hw) & 0xFF00)
        .if ((\hw) & 0xFF) != 0
            orr\cc  \reg, \reg, #((\hw) & 0xFF)
        .endif
    .endif
    orr\cc  \reg, \reg, \reg, lsl #16
.endm

.macro arm_fn name, sec=
    .ifb \sec
        .section .text.\name, "ax", %progbits
    .else
        .section \sec, "ax", %progbits
    .endif
    .balign 4
    .globl \name
    .type \name, %function
\name:
.endm

// Exported zero-wait-state ITCM kernel: 8-byte ARM tail-trampoline in SDRAM (zero linker veneer,
// zero stack/register clobber) jumping to the body placed in .itcm.<name> (0x00000400..0x00003FFF)
.macro itcm_fn name, tramp_sec=
    .ifb \tramp_sec
        .section .text.\name, "ax", %progbits
    .else
        .section \tramp_sec, "ax", %progbits
    .endif
    .balign 4
    .globl \name
    .type \name, %function
\name:
    ldr     pc, [pc, #-4]
    .word   \name\()_itcm
    .size   \name, . - \name

    .section .itcm.\name, "ax", %progbits
    .balign 4
    .globl \name\()_itcm
    .type \name\()_itcm, %function
\name\()_itcm:
.endm

// void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px)
// unified 32 B stmia burst + odd-align edge handler (handles all x, w, h in one compact loop)
itcm_fn fill_argb
    cmp     r2, #0
    cmpne   r3, #0
    bxeq    lr
    ldrh    r12, [sp, #2]           // BE low halfword of uint16_t stack arg
    stmfd   sp!, {r4-r10, lr}
    add     r1, r1, r1, lsl #2      // y * 5
    add     r0, r0, r1, lsl #7      // y * 640 + x
    mov32   r1, ARGB_FB_ADDR
    add     r0, r1, r0, lsl #1      // row = ARGB_FB + (y * 640 + x) * 2
    orr     r12, r12, r12, lsl #16
    mov     r4, r12
    mov     r5, r12
    mov     r6, r12
    mov     r7, r12
    mov     r8, r12
    mov     r9, r12
    mov     r10, r12
.Lfa_row:
    mov     r1, r0
    mov     lr, r2
    tst     r1, #2
    strhne  r12, [r1], #2
    subne   lr, lr, #1
.Lfa_b16:
    cmp     lr, #16
    stmiage r1!, {r4-r10, r12}
    subge   lr, lr, #16
    bge     .Lfa_b16
    tst     lr, #8
    stmiane r1!, {r4-r7}
    tst     lr, #4
    stmiane r1!, {r4, r5}
    tst     lr, #2
    strne   r12, [r1], #4
    tst     lr, #1
    strhne  r12, [r1]
    add     r0, r0, #1280
    subs    r3, r3, #1
    bne     .Lfa_row
    ldmfd   sp!, {r4-r10, pc}
    .size fill_argb_itcm, . - fill_argb_itcm

// uint32_t *hist_fill_col_arm(uint32_t *col, uint32_t n, uint32_t px)
// 3 insns/row post-indexed ARM vertical bar fill (replaces Thumb loop in draw_histogram)
itcm_fn hist_fill_col_arm, .lv_text.hist_fill_col_arm
    cmp     r1, #0
    bxeq    lr
    orr     r2, r2, r2, lsl #16
1:  str     r2, [r0], #-1280
    subs    r1, r1, #1
    bne     1b
    bx      lr
    .size hist_fill_col_arm_itcm, . - hist_fill_col_arm_itcm

// void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr)
// zeroes 528-word hist_buf with 16 B stmia bursts, then runs compact zero-flush BT.601 RGB accumulation:
// - r8=hr, r9=hg, r10=hb, r7=k_rb, r11=prev_key, r12=(run<<8)|x_rem
// - hits cost 9 insns; consecutive misses skip flush (20 B stack frame for offR/offG/offB/row_rem/k_g)
itcm_fn hud_hist_accum
    stmfd   sp!, {r4-r11, lr}
    mov     r4, #0
    mov     r5, #0
    mov     r6, #0
    mov     r7, #0
    mov     r12, r0
    mov     lr, #(HIST_WORDS / 4)
.Lha_zero:
    stmia   r12!, {r4-r7}
    subs    lr, lr, #1
    bne     .Lha_zero
    cmp     r2, #0
    cmpne   r3, #0
    beq     .Lha_luma
    add     r4, r1, #0xA00          // Yp + 4 * 640 + 4
    add     r4, r4, #4
    add     r5, r2, #0x280          // Cb + 2 * 320 + 2 (YUV420: y=4 -> chroma row 2)
    add     r5, r5, #2
    add     r6, r3, #0x280          // Cr + 2 * 320 + 2
    add     r6, r6, #2
    add     r8, r0, #HIST_OFF_R
    add     r9, r0, #HIST_OFF_G
    add     r10, r0, #0x600
    add     r10, r10, #0x5C         // HIST_OFF_B = 0x65C
    // stack (20 B): +0 offR, +4 offG, +8 offB, +12 row_rem, +16 k_g
    sub     sp, sp, #20
    mov     r0, #52
    mov32   r1, ((183 << 16) | 88)
    str     r0, [sp, #12]
    str     r1, [sp, #16]
    mov32   r7, ((454 << 16) | 359)
    mvn     r11, #0                 // impossible key sentinel
    mov     r12, #0
.Lha_row:
    orr     r12, r12, #79           // x_rem = 79 (preserves pending run in upper bits)
.Lha_px:
    ldrb    r0, [r4], #8            // Y
    ldrb    r1, [r5], #4            // Cb
    ldrb    r2, [r6], #4            // Cr
    orr     r3, r2, r1, lsl #8
    orr     r3, r3, r0, lsl #16
    cmp     r3, r11
    bne     .Lha_diff
    add     r12, r12, #0xFF         // run += 1, x_rem -= 1
    tst     r12, #0xFF
    bne     .Lha_px
    b       .Lha_next
.Lha_flush:
    // flush pending run (lr = run << 8) while preserving r0=Y, r1=Cb, r2=Cr, r3=key, x_rem=r12&0xFF
    stmfd   sp!, {r0, r1, r2, r3}
    and     r12, r12, #0xFF
    add     r1, sp, #16
    mov     r0, lr, lsr #8
    bl      .Lha_flush_sub
    ldmfd   sp!, {r0, r1, r2, r3}
    b       .Lha_post_flush
.Lha_diff:
    bics    lr, r12, #0xFF
    bne     .Lha_flush
.Lha_post_flush:
    mov     r11, r3
    // exact BT.601 R/G/B offsets directly in r0, r1, r2 (zero chroma stack spills)
    sub     r1, r1, #128            // cb
    sub     r2, r2, #128            // cr
    ldr     lr, [sp, #16]           // k_g = (183<<16)|88
    smulbb  r3, r1, lr              // cb * 88
    smlabt  r3, r2, lr, r3          // cb * 88 + cr * 183
    sub     lr, r0, r3, asr #8      // G
    smulbb  r3, r2, r7              // cr * 359
    smulbt  r2, r1, r7              // cb * 454
    add     r3, r0, r3, asr #8      // R
    add     r2, r0, r2, asr #8      // B
    bic     r0, r3, #3              // offR
    bic     r1, lr, #3              // offG
    bic     r2, r2, #3              // offB
    ldr     r3, [r8, r0]
    ldr     lr, [r9, r1]
    add     r3, r3, #1
    str     r3, [r8, r0]
    ldr     r3, [r10, r2]
    add     lr, lr, #1
    str     lr, [r9, r1]
    add     r3, r3, #1
    str     r3, [r10, r2]
    stmia   sp, {r0, r1, r2}
    subs    r12, r12, #1            // run == 0 here -> r12 == x_rem
    bne     .Lha_px
.Lha_next:
    ldr     r0, [sp, #12]
    add     r4, r4, #0x1100         // 8 * 640 - 79 * 8 = 4488 (0x1188)
    add     r4, r4, #0x88
    add     r5, r5, #0x3C0          // 4 * 320 - 79 * 4 = 964 (0x3C4, YUV420)
    add     r5, r5, #4
    add     r6, r6, #0x3C0
    add     r6, r6, #4
    subs    r0, r0, #1
    strne   r0, [sp, #12]
    bne     .Lha_row
    // final run flush if run > 0
    movs    r0, r12, lsr #8
    movne   r1, sp
    blne    .Lha_flush_sub
    add     sp, sp, #20
    ldmfd   sp!, {r4-r11, pc}
.Lha_flush_sub:
    ldr     r2, [r1, #0]
    ldr     r3, [r8, r2]
    add     r3, r3, r0
    str     r3, [r8, r2]
    ldr     r2, [r1, #4]
    ldr     r3, [r9, r2]
    add     r3, r3, r0
    str     r3, [r9, r2]
    ldr     r2, [r1, #8]
    ldr     r3, [r10, r2]
    add     r3, r3, r0
    str     r3, [r10, r2]
    bx      lr
.Lha_luma:
    add     r4, r1, #0xA00
    add     r4, r4, #4
    mov     r5, #52
.Lha_lrow:
    mov     r6, #79
.Lha_lpx:
    ldrb    r1, [r4], #8
    subs    r6, r6, #1
    bic     r1, r1, #3
    ldr     r2, [r0, r1]
    add     r2, r2, #1
    str     r2, [r0, r1]
    bne     .Lha_lpx
    add     r4, r4, #0x1100
    add     r4, r4, #0x88
    subs    r5, r5, #1
    bne     .Lha_lrow
    ldmfd   sp!, {r4-r11, pc}
    .size hud_hist_accum_itcm, . - hud_hist_accum_itcm

// void peaking_pair_slow(const uint8_t *r0, uint32_t *o0a, uint32_t on, uint32_t thresh)
// fast paths: vertical edge (u==c==d==e), horizontal edge (const row), 2-pass general
.macro pk_eval_hl gxa, gxb, yreg, boff, off
    ldrb    r5, [r0, #\boff]
    and     r12, \yreg, #0xFF00
    subs    r5, r5, r12, lsr #8
    rsbmi   r5, r5, #0
    mov     r12, \gxa, lsr #24
    subs    r12, r12, \gxb, lsr #24
    rsbmi   r12, r12, #0
    add     r12, r12, r5
    cmp     r12, r3
    strhs   r2, [r1, #\off]
    strhs   r2, [r4, #\off]
.endm

.macro pk_eval_lh gxa, gxb, yreg, boff, off
    and     r12, \gxa, #0xFF00
    and     r5,  \gxb, #0xFF00
    subs    r12, r12, r5
    rsbmi   r12, r12, #0
    ldrb    r5, [r0, #\boff]
    subs    r5, r5, \yreg, lsr #24
    rsbmi   r5, r5, #0
    add     r12, r5, r12, lsr #8
    cmp     r12, r3
    strhs   r2, [r1, #\off]
    strhs   r2, [r4, #\off]
.endm

.macro pk_vpix_hi ga, gb, off
    mov     r12, \ga, lsr #24
    subs    r12, r12, \gb, lsr #24
    rsbmi   r12, r12, #0
    cmp     r12, r3
    blo     1f
    str     r2, [r1, #\off]
    str     r2, [r4, #\off]
    str     r2, [r5, #\off]
    str     r2, [r9, #\off]
1:
.endm

.macro pk_vpix_lo ga, gb, off
    and     r12, \ga, #0xFF00
    and     r10, \gb, #0xFF00
    subs    r12, r12, r10
    rsbmi   r12, r12, #0
    cmp     r12, r3, lsl #8
    blo     1f
    str     r2, [r1, #\off]
    str     r2, [r4, #\off]
    str     r2, [r5, #\off]
    str     r2, [r9, #\off]
1:
.endm

arm_fn peaking_pair_slow, .itcm.peaking_pair_slow
    stmfd   sp!, {r4-r11, lr}
    sub     r4, r0, #4
    add     r5, r4, #0x500
    ldmia   r5, {r6, r7, r8}        // row 1: c[-4..+6]
    add     r5, r5, #0x500
    ldmia   r5, {r9, r10, r11}      // row 2: d[-4..+6]
    // vertical-edge fast path: if u == c == d == e, |gy| == 0 and Row A == Row B
    cmp     r6, r9
    cmpeq   r7, r10
    cmpeq   r8, r11
    bne     .Lpps_gen
    ldmia   r4, {r9, r10, r11}      // row 0: u[-4..+6]
    cmp     r6, r9
    cmpeq   r7, r10
    cmpeq   r8, r11
    bne     .Lpps_fix_gen
    add     r5, r5, #0x500
    ldmia   r5, {r9, r10, r11}      // row 3: e[-4..+6]
    cmp     r6, r9
    cmpeq   r7, r10
    cmpeq   r8, r11
    bne     .Lpps_fix_gen
    // unrolled 4-pixel vertical-edge writer (writes all 4 output rows, skips stores on miss)
    add     r4, r1, #0x500
    add     r5, r1, #0xA00
    add     r9, r1, #0xF00
    pk_vpix_hi r6, r7, 0
    pk_vpix_lo r6, r7, 4
    pk_vpix_hi r7, r8, 8
    pk_vpix_lo r7, r8, 12
    ldmfd   sp!, {r4-r11, pc}
.Lpps_fix_gen:
    mov     r9, r6                  // restore d == c
    mov     r10, r7
    mov     r11, r8
.Lpps_gen:
    bl      .Lpps_4px               // row a: gx=r6..r8 (c), gy_other=r9..r11 (d)
    sub     r4, r0, #4
    add     r5, r4, #0x500
    ldmia   r5, {r9, r10, r11}      // row 1: c
    add     r5, r5, #0x500
    ldmia   r5, {r6, r7, r8}        // row 2: d
    add     r0, r0, #0xF00          // row 3: e
    add     r1, r1, #0xA00          // o0b
    bl      .Lpps_4px               // row b
    ldmfd   sp!, {r4-r11, pc}
.Lpps_4px:
    add     r4, r1, #0x500          // o0 + FB_W/2
    pk_eval_hl r6, r7, r9, -2, 0    // px 0
    pk_eval_lh r6, r7, r10, 0, 4    // px 1
    pk_eval_hl r7, r8, r10, 2, 8    // px 2
    pk_eval_lh r7, r8, r11, 4, 12   // px 3
    bx      lr
    .size peaking_pair_slow, . - peaking_pair_slow

// uint32_t peaking_scan_row_arm(const uint32_t *r0, uint32_t *f0a, const uint32_t *state)
// state[6] = { bias, smask_fast, smask_exact, on, thresh, delta }
// handles left border (x=2,4) + 79x 8-px blocks (x=6..636) for Row A (y) and Row B (y+2)
itcm_fn peaking_scan_row_arm
    stmfd   sp!, {r4-r11, lr}       // 36 B
    sub     sp, sp, #12             // +0 state, +4 o0_end, +8 active (total 48 B, 8B SP aligned)
    mov     r12, #0
    str     r2,  [sp, #0]           // state
    str     r12, [sp, #8]           // active = 0
    add     r12, r1, #0x500
    sub     r12, r12, #4            // o0_end = f0a + 12 + 79 * 16 = f0a + 0x4FC
    str     r12, [sp, #4]
    ldmia   r2,  {r7, r8}           // r7 = bias, r8 = smask_fast
    add     r5,  r0, #0x500         // &c[0]
    add     r9,  r0, #0xA00         // &d[0]
    mov     r6,  #0xFF
    orr     r6,  r6, r6, lsl #16    // 0x00FF00FF
    // left border x=2,4 for Row A and Row B + prime c1_b (r2), d1_b (r3), dv0 (r4)
    ldmia   r0!, {r10, r11}         // u0_raw, u1_raw (r0 -> &u[2])
    and     r10, r6, r10, lsr #8    // u0
    and     r11, r6, r11, lsr #8    // u1
    ldmia   r9!, {r3, r4}           // d0_raw, d1_raw (r9 -> &d[2])
    and     r3,  r6, r3,  lsr #8    // d0
    and     r4,  r6, r4,  lsr #8    // d1
    add     r10, r10, r7            // u0 + b
    sub     lr,  r10, r3            // row a gy_l0 = u0 - d0 + b
    add     r11, r11, r7            // u1 + b
    sub     r11, r11, r4            // dv0a = u1 - d1 + b
    orr     lr,  lr,  r11
    add     r3,  r3,  r7            // d0 + b
    sub     r10, r3,  r4            // row b gx_l = d0 - d1 + b
    orr     lr,  lr,  r10
    add     r3,  r4,  r7            // r3 = d1_b = d1 + b
    mov     r4,  r11                // r4 = dv0a
    ldmia   r5!, {r10, r11}         // c0_raw, c1_raw (r5 -> &c[2])
    and     r10, r6, r10, lsr #8    // c0
    and     r11, r6, r11, lsr #8    // c1
    add     r10, r10, r7            // c0 + b
    sub     r12, r10, r11           // row a gx_l = c0 - c1 + b
    orr     lr,  lr,  r12
    ldr     r12, [r9, #0x4F8]       // e0_raw (&e[0] = r9 + 0x500 - 8)
    and     r12, r6, r12, lsr #8    // e0
    sub     r10, r10, r12           // row b gy_l0 = c0 - e0 + b
    orr     lr,  lr,  r10
    ldr     r12, [r9, #0x4FC]       // e1_raw (&e[1])
    and     r12, r6, r12, lsr #8    // e1
    add     r2,  r11, r7            // r2 = c1_b = c1 + b
    sub     r12, r2,  r12           // dv0b = c1 - e1 + b
    orr     lr,  lr,  r12
    orr     r4,  r4,  r12           // r4 = dv0a | dv0b
    tst     lr,  r8                 // all left-border diffs in [0, m/2 - 1]?
    blne    .Lpk_left_slow
    mov     r1,  #79                // 79 blocks -> x = 6..636
.Lpk_try_const:
    ldr     r10, [r0, #-4]          // u_ref
    ldr     r12, [r0, #0]           // u[0]: fast-reject before saving regs
    cmp     r12, r10
    bne     .Lpk_blk
.Lpk_try_const_eq:
    cmp     r1, #2
    blo     .Lpk_blk
    ldr     r11, [r5, #-4]          // c_ref
    ldr     r12, [r5, #0]           // c[0]: fast-reject before saving regs
    cmp     r11, r12
    bne     .Lpk_blk
    eor     r12, r10, r10, lsl #16
    eor     lr,  r11, r11, lsl #16
    orr     r12, r12, lr
    tst     r12, #0xFF000000
    bne     .Lpk_blk
    stmfd   sp!, {r1, r2, r3, r4}   // +16 B -> state at [sp, #16]
    ldr     r2, [r9, #-4]           // d_ref
    ldr     r3, [r9, #0x4FC]        // e_ref (0x500 - 4)
    eor     r12, r2, r2, lsl #16
    eor     lr,  r3, r3, lsl #16
    orr     r12, r12, lr
    tst     r12, #0xFF000000
    bne     .Lpk_const_abort
    ldr     r8, [sp, #16]           // state
    ldr     r8, [r8, #16]           // thresh
    mov     r12, r10, lsr #24
    subs    r12, r12, r2, lsr #24
    rsbmi   r12, r12, #0
    cmp     r12, r8
    bhs     .Lpk_const_abort
    mov     r12, r11, lsr #24
    subs    r12, r12, r3, lsr #24
    rsbmi   r12, r12, #0
    cmp     r12, r8
    bhs     .Lpk_const_abort
    mov     r4, r0
    mov     r6, r9                  // &d (r5 already = &c)
    add     r7, r9, #0x500          // &e
    sub     r1, r1, #2
.Lpk_cloop:
    ldmia   r4!, {r8, r9, r12, lr}
    cmp     r8, r10
    cmpeq   r9, r10
    cmpeq   r12, r10
    cmpeq   lr, r10
    ldmiaeq r5!, {r8, r9, r12, lr}
    cmpeq   r8, r11
    cmpeq   r9, r11
    cmpeq   r12, r11
    cmpeq   lr, r11
    ldmiaeq r6!, {r8, r9, r12, lr}
    cmpeq   r8, r2
    cmpeq   r9, r2
    cmpeq   r12, r2
    cmpeq   lr, r2
    ldmiaeq r7!, {r8, r9, r12, lr}
    cmpeq   r8, r3
    cmpeq   r9, r3
    cmpeq   r12, r3
    cmpeq   lr, r3
    bne     .Lpk_const_mismatch
    subs    r1, r1, #2
    bhs     .Lpk_cloop
    add     r1, r1, #2
    mov     r0, r4
    b       .Lpk_const_recompute
.Lpk_const_mismatch:
    add     r1, r1, #2
    sub     r4, r4, #16
    // try 1-block (8-px = 2-word) const tail
    ldmia   r4, {r8, r9}
    cmp     r8, r10
    cmpeq   r9, r10
    bne     .Lpk_const_chk0
    add     r5, r4, #0x500
    ldmia   r5, {r8, r9}
    cmp     r8, r11
    cmpeq   r9, r11
    add     r6, r4, #0xA00
    ldmiaeq r6, {r8, r9}
    cmpeq   r8, r2
    cmpeq   r9, r2
    add     r7, r4, #0xF00
    ldmiaeq r7, {r8, r9}
    cmpeq   r8, r3
    cmpeq   r9, r3
    addeq   r4, r4, #8
    subeq   r1, r1, #1
.Lpk_const_chk0:
    cmp     r4, r0
    beq     .Lpk_const_abort_r6
    mov     r0, r4
.Lpk_const_recompute:
    cmp     r1, #0
    addeq   sp, sp, #16
    beq     .Lpk_done
    mov     r6, #0xFF
    orr     r6, r6, r6, lsl #16
    and     r10, r6, r10, lsr #8    // u1
    and     r11, r6, r11, lsr #8    // c1
    and     r2,  r6, r2,  lsr #8    // d1
    and     r3,  r6, r3,  lsr #8    // e1
    ldr     r12, [sp, #16]          // state
    ldmia   r12, {r7, r8}           // bias, smask_fast
    add     r10, r10, r7            // u1 + bias
    sub     r4,  r10, r2            // raw dv0a = u1 - d1 + bias
    add     r11, r11, r7            // c1 + bias
    sub     r3,  r11, r3            // raw dv0b = c1 - e1 + bias
    orr     r4,  r4,  r3            // merged dv0 = dv0a | dv0b
    add     r3,  r2,  r7            // d1_b = d1 + bias
    mov     r2,  r11                // c1_b = c1 + bias
    add     r5,  r0,  #0x500        // restore lockstep &c
    add     r9,  r0,  #0xA00        // restore lockstep &d
    add     sp,  sp,  #16
    b       .Lpk_blk
.Lpk_const_abort_r6:
    mov     r6, #0xFF
    orr     r6, r6, r6, lsl #16
.Lpk_const_abort:
    ldr     r12, [sp, #16]          // state
    ldmia   r12, {r7, r8}           // restore bias, smask_fast
    add     r5,  r0,  #0x500        // restore &c
    add     r9,  r0,  #0xA00        // restore &d
    ldmfd   sp!, {r1, r2, r3, r4}
    b       .Lpk_blk

.Lpk_skip:
    subs    r1, r1, #1
    beq     .Lpk_done
    ldr     r10, [r0, #0]           // u4_raw; r12 holds u3_raw == [r0, #-4]
    cmp     r10, r12
    beq     .Lpk_try_const_eq       // on match, r10 == u_ref
.Lpk_blk:
    // stage 1: 38-insn zero-delta SWAR pass with lockstep ldmia (r5=&c, r9=&d, r0=&u)
    ldmia   r5!, {r10, r11}         // c2_raw, c3_raw (r5 += 8)
    and     r10, r6, r10, lsr #8    // c2
    sub     lr,  r2, r10            // row a gx01 = c1 - c2 + bias
    and     r2,  r6, r11, lsr #8    // c3
    add     r12, r10, r7            // c2 + bias
    sub     r11, r12, r2            // row a gx23 = c2 - c3 + bias
    orr     lr,  lr, r11
    ldr     r11, [r9, #0x500]       // e2_raw
    and     r11, r6, r11, lsr #8    // e2
    sub     r12, r12, r11           // row b gy12 = c2 - e2 + bias
    orr     lr,  lr, r12
    orr     lr,  lr, r4, lsl #16    // | prev (dv0a | dv0b)
    ldr     r11, [r9, #0x504]       // e3_raw
    add     r2,  r2, r7             // new c1_b = c3 + bias
    and     r11, r6, r11, lsr #8    // e3
    sub     r4,  r2, r11            // new dv0b = c3 - e3 + bias
    orr     lr,  lr, r4
    ldmia   r9!, {r10, r11}         // d2_raw, d3_raw (r9 += 8)
    and     r10, r6, r10, lsr #8    // d2
    sub     r12, r3, r10            // row b gx01 = d1 - d2 + bias
    and     r3,  r6, r11, lsr #8    // d3
    orr     lr,  lr, r12
    add     r12, r10, r7            // d2 + bias
    sub     r11, r12, r3            // row b gx23 = d2 - d3 + bias
    orr     lr,  lr, r11
    ldmia   r0!, {r11, r12}         // u2_raw=r11, u3_raw=r12 (r0 += 8, keep u3_raw in r12)
    and     r11, r6, r11, lsr #8    // u2
    add     r11, r11, r7            // u2 + bias
    sub     r11, r11, r10           // row a gy12 = u2 - d2 + bias
    orr     lr,  lr, r11
    and     r11, r6, r12, lsr #8    // u3
    add     r11, r11, r7            // u3 + bias
    sub     r11, r11, r3            // new dv0a = u3 - d3 + bias
    add     r3,  r3, r7             // new d1_b = d3 + bias
    orr     lr,  lr, r11
    orr     r4,  r4, r11            // merged new dv0 = dv0a | dv0b
    tst     lr,  r8                 // all 16 diffs in [0, m/2 - 1] => safe skip
    beq     .Lpk_skip
    ldr     r11, [sp, #0]           // state
    ldr     r11, [r11, #8]          // smask_exact
    tst     lr,  r11                // any diff < 0 or >= m => definite hit
    bne     .Lpk_hit
    // stage 2 (middle band [m/2, m - 1]): compact exact +delta verify
    stmfd   sp!, {r1, r2, r3, r4, r5, r9} // +24 B -> state at [sp, #24]
    ldr     r12, [sp, #24]
    ldr     r8,  [r12, #20]         // delta
    sub     r1,  r0, #12            // &u[-4]
    add     r12, r1, #0x500         // row a: gx=c, gy=u-d
    mov     r9,  #0
    bl      .Lpk_s2_row             // accumulates Row A exact mask into r9
    add     r12, r1, #0xA00         // row b: gx=d, gy=c-e
    add     r1,  r1, #0x500         // gy_hi = c
    bl      .Lpk_s2_row             // accumulates Row B exact mask into r9
    mov     lr,  r9
    ldr     r12, [sp, #24]
    ldr     r8,  [r12, #4]          // restore smask_fast
    ldr     r11, [r12, #8]          // smask_exact
    ldmfd   sp!, {r1, r2, r3, r4, r5, r9}
    tst     lr,  r11                // exact <= 2*b check
    ldreq   r12, [r0, #-4]          // restore u3_raw for .Lpk_skip
    beq     .Lpk_skip
.Lpk_hit:
    stmfd   sp!, {r0, r1, r2, r3}   // +16 B (total 64 B, 8B SP aligned)
    ldr     r12, [sp, #16]          // state
    sub     r0, r0, #8
    ldr     r2, [r12, #12]          // on
    ldr     r3, [r12, #16]          // thresh
    ldr     r12, [sp, #20]          // o0_end
    sub     r1, r12, r1, lsl #4     // o0a = o0_end - n * 16
    bl      peaking_pair_slow
    ldmfd   sp!, {r0, r1, r2, r3}
    str     r1, [sp, #8]            // mark row-pair active
    subs    r1, r1, #1
    beq     .Lpk_done
    ldr     r10, [r0, #-4]          // re-enter const skip right after border hit
    ldr     r12, [r0, #0]
    cmp     r10, r12
    beq     .Lpk_try_const_eq
    b       .Lpk_blk
.Lpk_done:
    ldr     r0, [sp, #8]
    add     sp, sp, #12
    ldmfd   sp!, {r4-r11, pc}

// helper: r12=&gx[-4], r1=&gy_hi[-4] (gy_lo = r1 + 0xA00), r6=0x00FF00FF, r7=bias, r8=delta -> r9
.Lpk_s2_row:
    ldmia   r12, {r2, r3, r4}       // gx1, gx2, gx3
    and     r2, r6, r2, lsr #8
    and     r3, r6, r3, lsr #8
    and     r4, r6, r4, lsr #8
    add     r2, r2, r7
    sub     r5, r2, r3
    add     r5, r5, r8
    orr     r9, r9, r5
    add     r3, r3, r7
    sub     r5, r3, r4
    add     r5, r5, r8
    orr     r9, r9, r5
    ldmia   r1, {r2, r3, r4}        // gy_hi1, gy_hi2, gy_hi3
    and     r2, r6, r2, lsr #8
    and     r3, r6, r3, lsr #8
    and     r4, r6, r4, lsr #8
    add     r12, r1, #0xA00
    ldmia   r12, {r5, r10, r11}     // gy_lo1, gy_lo2, gy_lo3
    and     r5,  r6, r5,  lsr #8
    and     r10, r6, r10, lsr #8
    and     r11, r6, r11, lsr #8
    add     r2, r2, r7
    sub     r2, r2, r5
    add     r2, r2, r8
    orr     r9, r9, r2, lsl #16
    add     r3, r3, r7
    sub     r3, r3, r10
    add     r3, r3, r8
    orr     r9, r9, r3
    add     r4, r4, r7
    sub     r4, r4, r11
    add     r4, r4, r8
    orr     r9, r9, r4
    bx      lr

// rare left-border exact eval (x=2,4 for Row A and Row B): r0=&u[2], r1=f0a
.Lpk_left_slow:
    stmfd   sp!, {r0-r9, lr}        // +44 B -> state at [sp, #44], active at [sp, #52]
    ldr     r12, [sp, #44]          // state
    ldr     r6, [r12, #12]          // on
    ldr     r7, [r12, #16]          // thresh
    sub     r2, r0, #8              // &u[0] (Row A ru)
    mov     r8, #2                  // 2 rows: Row A, Row B
.Lpk_ls_row:
    add     r3, r2, #0x500          // rc
    add     r4, r2, #0xA00          // rd
    add     r9, r1, #0x500          // fo + FB_W/2
    mov     r0, #0                  // byte offset 0 (x=2), then 2 (x=4)
.Lpk_ls_px:
    ldrb    r5,  [r3, r0]
    add     r12, r0, #4
    ldrb    r10, [r3, r12]
    subs    r5,  r5, r10
    rsbmi   r5,  r5, #0
    add     r12, r0, #2
    ldrb    r10, [r2, r12]
    ldrb    r11, [r4, r12]
    subs    r10, r10, r11
    rsbmi   r10, r10, #0
    add     r5,  r5, r10
    cmp     r5,  r7
    addhs   r12, r12, r12           // fo byte off: 2->4, 4->8
    strhs   r6,  [r1, r12]
    strhs   r6,  [r9, r12]
    strhs   r8,  [sp, #52]          // active != 0
    adds    r0,  r0, #2
    cmp     r0,  #4
    blo     .Lpk_ls_px
    subs    r8,  r8, #1
    ldmfdeq sp!, {r0-r9, pc}
    mov     r2,  r3                 // row b: ru = rc (&c[0])
    add     r1,  r1, #0xA00         // f0b
    b       .Lpk_ls_row
    .size peaking_scan_row_arm_itcm, . - peaking_scan_row_arm_itcm

// uint32_t peaking_blit_mask_arm(const uint8_t *mask, uint32_t *argb_fb, uint32_t on_pair)
// Im_REC0 640x212 byte mask -> 2px-tall RGBA4444 highlight at rows 2r, 2r+1 for r = 1..210
// 8-word OR-reject fast path with 16B half-chunk skip and shared 4px blitter; x < 2 and x >= 638 stay clear
itcm_fn peaking_blit_mask_arm, .lv_mcas.peaking_blit_mask_arm
    stmfd   sp!, {r4-r11, lr}       // 36 B
    sub     sp, sp, #20             // +0 y0, +4 y1, +8 chunk_cnt, +12 row_argb (56 B total, 8B aligned)
    mov     r4, #0
    mov     r5, #0
    stmia   sp, {r4, r5}
    add     r0, r0, #FB_W           // mask row 1
    add     r1, r1, #0xA00          // ARGB row 2 (2 * 1280 B)
    mov     r3, #(LV_H / 2 - 2)     // 210 rows; bit 31 = row painted
.Lbm_row:
    mov     lr, #(FB_W / 32)
.Lbm_blk:
    ldmia   r0!, {r4-r11}
    orr     r12, r4, r5
    orr     r12, r12, r6
    orr     r12, r12, r7
    orr     r12, r12, r8
    orr     r12, r12, r9
    orr     r12, r12, r10
    orrs    r12, r12, r11
    bne     .Lbm_hit
.Lbm_next:
    subs    lr, lr, #1
    bne     .Lbm_blk
    tst     r3, #0x80000000
    beq     .Lbm_nohit
    bic     r3, r3, #0x80000000
    rsb     r4, r3, #(LV_H / 2 - 1) // r = 211 - remaining
    mov     r4, r4, lsl #1          // y = 2r
    ldr     r5, [sp, #4]
    cmp     r5, #0
    streq   r4, [sp, #0]
    add     r4, r4, #2
    str     r4, [sp, #4]
.Lbm_nohit:
    add     r1, r1, #0xA00
    subs    r3, r3, #1
    bne     .Lbm_row
    ldmia   sp, {r0, r1}
    orr     r0, r1, r0, lsl #16
    add     sp, sp, #20
    ldmfd   sp!, {r4-r11, pc}
.Lbm_hit:
    str     lr, [sp, #8]
    str     r1, [sp, #12]
    cmp     lr, #(FB_W / 32)        // chunk 0 drops x = 0, 1
    biceq   r4, r4, #0xFF000000
    biceq   r4, r4, #0x00FF0000
    cmp     lr, #1                  // chunk 19 drops x = 638, 639
    biceq   r11, r11, #0x0000FF00
    biceq   r11, r11, #0x000000FF
    rsb     r12, lr, #(FB_W / 32)
    add     r12, r1, r12, lsl #6    // &ARGB[2r][32 * chunk]
    add     r1, r12, #0x500         // &ARGB[2r + 1][32 * chunk]
    orr     lr, r4, r5
    orr     lr, lr, r6
    orrs    lr, lr, r7
    beq     .Lbm_hi
    cmp     r4, #0
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r5, #0
    movne   r4, r5
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r6, #0
    movne   r4, r6
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r7, #0
    movne   r4, r7
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    b       .Lbm_hi_go
.Lbm_hi:
    add     r12, r12, #32
    add     r1, r1, #32
.Lbm_hi_go:
    orr     lr, r8, r9
    orr     lr, lr, r10
    orrs    lr, lr, r11
    beq     .Lbm_done
    cmp     r8, #0
    movne   r4, r8
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r9, #0
    movne   r4, r9
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r10, #0
    movne   r4, r10
    blne    .Lbm_w4
    add     r12, r12, #8
    add     r1, r1, #8
    cmp     r11, #0
    movne   r4, r11
    blne    .Lbm_w4
.Lbm_done:
    ldr     r1, [sp, #12]
    ldr     lr, [sp, #8]
    b       .Lbm_next
.Lbm_w4:
    orr     r3, r3, #0x80000000
    tst     r4, #0xFF000000
    strhne  r2, [r12, #0]
    strhne  r2, [r1, #0]
    tst     r4, #0x00FF0000
    strhne  r2, [r12, #2]
    strhne  r2, [r1, #2]
    tst     r4, #0x0000FF00
    strhne  r2, [r12, #4]
    strhne  r2, [r1, #4]
    tst     r4, #0x000000FF
    strhne  r2, [r12, #6]
    strhne  r2, [r1, #6]
    bx      lr
    .size peaking_blit_mask_arm_itcm, . - peaking_blit_mask_arm_itcm

    .section .bss.zebra_stripe_buf, "aw", %nobits
    .balign 4
zebra_stripe_buf:
    .space  28

    .section .rodata.zebra_stripes_lo, "a", %progbits
    .balign 4
zebra_stripes_lo:
    .word   0x1DFE1DFE, 0x1DFE1DFE, 0x111A111A, 0x111A111A
    .word   0x1DFE1DFE, 0x1DFE1DFE, 0x111A111A

    .section .rodata.zebra_hi_col, "a", %progbits
    .balign 4
zebra_hi_col:
    .word   0xF40EF40E, 0xF11EF11E, 0xFE1EFE1E, 0xFFFEFFFE

// populate zebra_stripe_buf[0..6] from col (0..3) in creg, leaving &zebra_stripe_buf[0] in creg; clobbers r12 only
.macro zebra_fill_hi creg
    and     \creg, \creg, #3
    ldr     r12, =zebra_hi_col
    ldr     r12, [r12, \creg, lsl #2]
    ldr     \creg, =zebra_stripe_buf
    str     r12, [\creg, #0]
    str     r12, [\creg, #4]
    str     r12, [\creg, #16]
    str     r12, [\creg, #20]
    ldr     r12, =0x111A111A
    str     r12, [\creg, #8]
    str     r12, [\creg, #12]
    str     r12, [\creg, #24]
.endm

// big-endian ARM YUV420 2-color chroma remap over 640x426 (2x1 Y subsample, 8 chroma px / iter w/ stmia bursts)
// r0=y (640x426, 4B aligned), r1=cb (320x213, 4B aligned), r2=cr (320x213, 4B aligned), r3=lut[256] ((cb<<16)|cr)
itcm_fn duotone_yuv420_arm, .lv_mcas.duotone_yuv420_arm
    stmfd   sp!, {r4-r11, lr}
    sub     sp, sp, #4
    mov     r12, #0xFF
    mov     r4, #213
    str     r4, [sp]
.Ldt_row:
    mov     lr, #40
.Ldt_col:
    ldmia   r0!, {r4, r5}
    mov     r6, r4, lsr #24
    and     r7, r12, r4, lsr #8
    ldr     r4, [r3, r6, lsl #2]
    ldr     r6, [r3, r7, lsl #2]
    mov     r7, r5, lsr #24
    and     r8, r12, r5, lsr #8
    ldr     r5, [r3, r7, lsl #2]
    ldr     r7, [r3, r8, lsl #2]
    orr     r4, r6, r4, lsl #8      // p01 = cb0|cb1|cr0|cr1
    orr     r5, r7, r5, lsl #8      // p23 = cb2|cb3|cr2|cr3
    mov     r9, r4, lsl #16         // cr  = cr0|cr1|0|0
    eor     r4, r4, r9, lsr #16     // p01 = cb0|cb1|0|0
    orr     r8, r4, r5, lsr #16     // cb0..3
    eor     r5, r5, r8, lsl #16     // p23 = 0|0|cr2|cr3
    orr     r9, r9, r5              // cr0..3
    ldmia   r0!, {r4, r5}
    mov     r6, r4, lsr #24
    and     r7, r12, r4, lsr #8
    ldr     r4, [r3, r6, lsl #2]
    ldr     r6, [r3, r7, lsl #2]
    mov     r7, r5, lsr #24
    and     r10, r12, r5, lsr #8
    ldr     r5, [r3, r7, lsl #2]
    ldr     r7, [r3, r10, lsl #2]
    orr     r4, r6, r4, lsl #8      // p45 = cb4|cb5|cr4|cr5
    orr     r5, r7, r5, lsl #8      // p67 = cb6|cb7|cr6|cr7
    mov     r11, r4, lsl #16        // cr  = cr4|cr5|0|0
    eor     r4, r4, r11, lsr #16    // p45 = cb4|cb5|0|0
    orr     r10, r4, r5, lsr #16    // cb4..7
    eor     r5, r5, r10, lsl #16    // p67 = 0|0|cr6|cr7
    orr     r11, r11, r5            // cr4..7
    stmia   r1!, {r8, r10}
    stmia   r2!, {r9, r11}
    subs    lr, lr, #1
    bne     .Ldt_col
    add     r0, r0, #0x280          // skip odd luma row (+640 B)
    ldr     r4, [sp]
    subs    r4, r4, #1
    str     r4, [sp]
    bne     .Ldt_row
    add     sp, sp, #4
    ldmfd   sp!, {r4-r11, pc}
    .size duotone_yuv420_arm_itcm, . - duotone_yuv420_arm_itcm

// uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh, uint32_t col)
// 8-word (32 B cache-line) OR-reject scan + zero-spill 8-word stmia bursts
arm_fn draw_zebras_arm
    zebra_fill_hi r3
    ldr     pc, [pc, #-4]
    .word   draw_zebras_arm_itcm
    .ltorg
    .size   draw_zebras_arm, . - draw_zebras_arm

arm_fn draw_zebras_arm_itcm, .itcm.draw_zebras_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0                 // r12 = Y
    mov32   r11, ARGB_FB_ADDR       // r11 = o0
    mov     r5, r2, lsl #24         // r5 = thresh << 24 (exact unsigned OR-reject bound)
    mov     r7, r3                  // r7 = &zebra_stripe_buf[0]
    rsb     r3, r2, #256            // add = 256 - thresh
    orr     r3, r3, r3, lsl #16     // add_pair
    and     r1, r1, #3
    add     r2, r7, #16             // hi_end
    add     r7, r7, r1, lsl #2      // row stripe ptr
    mov     r0, #(LV_H / 2)         // rem = 212
    mov     r4, #0                  // y0
    mov     r6, #0                  // y1
    stmfd   sp!, {r0, r2, r3, r4, r6} // +0 rem, +4 hi_end, +8 add_pair, +12 y0, +16 y1
.Lzb_row:
    mov     lr, #20                 // 20 * 32 px = 640 px
    mov     r10, #0                 // nonzero once any block in row hits
.Lzb_blk:
    ldmia   r12!, {r0, r1, r2, r3, r4, r6, r8, r9}
    orr     r0, r0, r1
    orr     r2, r2, r3
    orr     r4, r4, r6
    orr     r8, r8, r9
    orr     r0, r0, r2
    orr     r4, r4, r8
    orr     r0, r0, r4
    orr     r0, r0, r0, lsl #16     // top byte = OR of all 16 even pixels
    cmp     r0, r5
    bhs     .Lzb_chk
    add     r11, r11, #64
    subs    lr, lr, #1
    bne     .Lzb_blk
    b       .Lzb_next
.Lzb_chk:
    sub     r12, r12, #32
    orr     lr, lr, #0x80000000     // bit 31 = first 16-px half
.Lzb_half:
    ldmia   r12!, {r0, r1, r2, r3}
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16     // 0x00FF00FF
    ldr     r6, [sp, #8]            // add_pair
    and     r0, r4, r0, lsr #8
    and     r1, r4, r1, lsr #8
    and     r2, r4, r2, lsr #8
    and     r3, r4, r3, lsr #8
    add     r0, r0, r6
    add     r1, r1, r6
    add     r2, r2, r6
    add     r3, r3, r6
    orr     r8, r0, r1
    orr     r8, r8, r2
    orr     r8, r8, r3
    bics    r8, r8, r4
    addeq   r11, r11, #32
    beq     .Lzb_hdone
    and     r8, r0, r1
    and     r8, r8, r2
    and     r8, r8, r3
    tst     r8, #0x01000000
    tstne   r8, #0x00000100
    beq     .Lzb_hmix
    ldmia   r7, {r0, r1, r2, r3}
    mov     r4, r0
    mov     r6, r1
    mov     r8, r2
    mov     r9, r3
    add     r10, r11, #0x500
    stmia   r11!, {r0, r1, r2, r3, r4, r6, r8, r9}
    stmia   r10,  {r0, r1, r2, r3, r4, r6, r8, r9}
    b       .Lzb_hdone
.Lzb_hmix:
    // compact 4-word partial-block writer (only runs on highlight boundary blocks)
    stmfd   sp!, {r0, r1, r2, r3}
    mov     r4, sp
    mov     r6, #0
    add     r10, r11, #0x500
.Lzb_mloop:
    ldr     r8, [r4], #4
    and     r9, r6, #8
    mov     r0, #0
    tst     r8, #0x01000000
    ldrne   r0, [r7, r9]
    add     r9, r9, #4
    mov     r1, #0
    tst     r8, #0x00000100
    ldrne   r1, [r7, r9]
    stmia   r11!, {r0, r1}
    stmia   r10!, {r0, r1}
    add     r6, r6, #8
    cmp     r6, #32
    blo     .Lzb_mloop
    add     sp, sp, #16
.Lzb_hdone:
    tst     lr, #0x80000000
    bicne   lr, lr, #0x80000000
    bne     .Lzb_half
    subs    lr, lr, #1
    bne     .Lzb_blk
.Lzb_next:
    ldmia   sp, {r0, r1}            // r0 = rem, r1 = hi_end
    cmp     r10, #0
    beq     .Lzb_nohit
    rsb     r2, r0, #(LV_H / 2)
    mov     r2, r2, lsl #1
    ldr     r3, [sp, #16]
    cmp     r3, #0
    streq   r2, [sp, #12]
    add     r2, r2, #2
    str     r2, [sp, #16]
.Lzb_nohit:
    add     r12, r12, #640
    add     r11, r11, #1280
    add     r7, r7, #4
    cmp     r7, r1
    subeq   r7, r7, #16
    subs    r0, r0, #1
    strne   r0, [sp]
    bne     .Lzb_row
    ldr     r1, [sp, #12]
    ldr     r0, [sp, #16]
    orr     r0, r0, r1, lsl #16
    add     sp, sp, #20
    ldmfd   sp!, {r4-r11, pc}
    .size draw_zebras_arm_itcm, . - draw_zebras_arm_itcm


// uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase, uint32_t col)
// 4-word SWAR dual-threshold zebra (hi >= ZEBRA_THRESH, lo <= 12) + 8-word stmia bursts
arm_fn draw_zebras_dual_arm
    zebra_fill_hi r2
    ldr     r3, =zebra_stripes_lo
    ldr     pc, [pc, #-4]
    .word   draw_zebras_dual_arm_itcm
    .ltorg
    .size   draw_zebras_dual_arm, . - draw_zebras_dual_arm

arm_fn draw_zebras_dual_arm_itcm, .itcm.draw_zebras_dual_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0
    mov     r7, r2                  // &zebra_stripe_buf[0]
    mov     r2, r3                  // &zebra_stripes_lo[0]
    mov32   r11, ARGB_FB_ADDR
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16
    mov16x2 r5, (256 - ZEBRA_THRESH)
    mov16x2 r6, (256 - ZEBRA_THRESH + 0x010C)
    and     r0, r1, #3
    add     r1, r7, #16
    add     r7, r7, r0, lsl #2
    add     r8, r2, r0, lsl #2
    mov     r0, #(LV_H / 2)
    mov     r3, #0
    mov     r9, #0
    mov     r10, #0
    stmfd   sp!, {r0, r1, r2, r3, r9, r10}
.Lzd_row:
    mov     lr, #40
.Lzd_blk:
    ldmia   r12!, {r0, r1, r2, r3}
    and     r0, r4, r0, lsr #8
    and     r1, r4, r1, lsr #8
    and     r2, r4, r2, lsr #8
    and     r3, r4, r3, lsr #8
    add     r0, r0, r5
    add     r1, r1, r5
    add     r2, r2, r5
    add     r3, r3, r5
    sub     r9, r6, r0
    sub     r10, r6, r1
    orr     r9, r9, r10
    sub     r10, r6, r2
    orr     r9, r9, r10
    sub     r10, r6, r3
    orr     r9, r9, r10
    orr     r10, r0, r1
    orr     r10, r10, r2
    orr     r10, r10, r3
    orr     r9, r9, r10
    bics    r9, r9, r4
    bne     .Lzd_hit
    add     r11, r11, #32
    subs    lr, lr, #1
    bne     .Lzd_blk
    b       .Lzd_next
.Lzd_hit:
    str     lr, [sp, #12]
    and     r9, r0, r1
    and     r9, r9, r2
    and     r9, r9, r3
    tst     r9, #0x01000000
    tstne   r9, #0x00000100
    bne     .Lzd_all_hi
    tst     r10, #0x01000000
    tsteq   r10, #0x00000100
    bne     .Lzd_mix
    sub     r9, r6, r0
    sub     r10, r6, r1
    and     r9, r9, r10
    sub     r10, r6, r2
    and     r9, r9, r10
    sub     r10, r6, r3
    and     r9, r9, r10
    tst     r9, #0x01000000
    tstne   r9, #0x00000100
    beq     .Lzd_mix
    mov     r9, r8
    b       .Lzd_burst
.Lzd_all_hi:
    mov     r9, r7
.Lzd_burst:
    ldmia   r9, {r0, r1, r2, r3}
    add     r10, r11, #0x500
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r10!, {r0, r1, r2, r3}
    stmia   r10,  {r0, r1, r2, r3}
    subs    lr, lr, #1
    bne     .Lzd_blk
    b       .Lzd_next
.Lzd_mix:
    stmfd   sp!, {r0, r1, r2, r3, r4, r5, r6}
    mov     r4, sp
    mov     r5, #0
    add     r6, r11, #0x500
    mov     r9, #((269 - ZEBRA_THRESH) << 23)
.Lzd_mloop:
    ldr     r10, [r4], #4
    and     r2, r5, #8
    cmp     r9, r10, lsl #7
    mov     r0, #0
    ldrvs   r0, [r7, r2]
    ldrhi   r0, [r8, r2]
    add     r2, r2, #4
    cmp     r9, r10, lsl #23
    mov     r1, #0
    ldrvs   r1, [r7, r2]
    ldrhi   r1, [r8, r2]
    stmia   r11!, {r0, r1}
    stmia   r6!,  {r0, r1}
    add     r5, r5, #8
    cmp     r5, #32
    blo     .Lzd_mloop
    add     sp, sp, #16
    ldmfd   sp!, {r4, r5, r6}
    subs    lr, lr, #1
    bne     .Lzd_blk
.Lzd_next:
    ldmia   sp, {r1, r2, r3, r9}
    cmp     r9, #0
    beq     .Lzd_nohit
    mov     r9, #0
    str     r9, [sp, #12]
    rsb     r9, r1, #(LV_H / 2)
    mov     r9, r9, lsl #1
    ldr     r10, [sp, #20]
    cmp     r10, #0
    streq   r9, [sp, #16]
    add     r9, r9, #2
    str     r9, [sp, #20]
.Lzd_nohit:
    add     r12, r12, #640
    add     r11, r11, #1280
    add     r7, r7, #4
    cmp     r7, r2
    subeq   r7, r7, #16
    cmp     r8, r3
    addeq   r8, r8, #12
    subne   r8, r8, #4
    subs    r1, r1, #1
    strne   r1, [sp]
    bne     .Lzd_row
    ldr     r1, [sp, #16]
    ldr     r0, [sp, #20]
    orr     r0, r0, r1, lsl #16
    add     sp, sp, #24
    ldmfd   sp!, {r4-r11, pc}
    .size draw_zebras_dual_arm_itcm, . - draw_zebras_dual_arm_itcm

// uint32_t draw_zebras_band_arm(const uint8_t *Y, uint32_t phase, uint32_t col)
// 70% IRE (Skin) band zebra: Y in [164..195] (width 32), 32-px OR-reject + borrow-free SWAR
arm_fn draw_zebras_band_arm, .focus.text.draw_zebras_band_arm
    zebra_fill_hi r2
    ldr     pc, [pc, #-4]
    .word   draw_zebras_band_arm_itcm
    .ltorg
    .size   draw_zebras_band_arm, . - draw_zebras_band_arm

arm_fn draw_zebras_band_arm_itcm, .itcm.draw_zebras_band_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0
    mov32   r11, ARGB_FB_ADDR
    mov     r5, #(164 << 24)
    mov     r7, r2                  // &zebra_stripe_buf[0]
    add     r2, r7, #16             // hi_end
    and     r1, r1, #3
    add     r7, r7, r1, lsl #2      // row stripe ptr
    mov     r0, #(LV_H / 2)         // rem = 212
    mov     r4, #0                  // y0
    mov     r6, #0                  // y1
    stmfd   sp!, {r0, r2, r4, r6}   // +0 rem, +4 hi_end, +8 y0, +12 y1
.Lzbd_row:
    mov     lr, #20                 // 20 * 32 px = 640 px
    mov     r10, #0
.Lzbd_blk:
    ldmia   r12!, {r0, r1, r2, r3, r4, r6, r8, r9}
    orr     r0, r0, r1
    orr     r2, r2, r3
    orr     r4, r4, r6
    orr     r8, r8, r9
    orr     r0, r0, r2
    orr     r4, r4, r8
    orr     r0, r0, r4
    orr     r0, r0, r0, lsl #16
    cmp     r0, r5
    bhs     .Lzbd_chk
    add     r11, r11, #64
    subs    lr, lr, #1
    bne     .Lzbd_blk
    b       .Lzbd_next
.Lzbd_chk:
    sub     r12, r12, #32
    orr     lr, lr, #0x80000000
.Lzbd_half:
    ldmia   r12!, {r0, r1, r2, r3}
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16     // 0x00FF00FF
    and     r0, r4, r0, lsr #8
    and     r1, r4, r1, lsr #8
    and     r2, r4, r2, lsr #8
    and     r3, r4, r3, lsr #8
    mov     r6, #0x5C
    orr     r6, r6, r6, lsl #16     // 0x005C005C (256 - 164)
    add     r0, r0, r6
    add     r1, r1, r6
    add     r2, r2, r6
    add     r3, r3, r6
    mov     r6, #0x100
    orr     r6, r6, r6, lsl #16     // 0x01000100
    eor     r0, r0, r6
    eor     r1, r1, r6
    eor     r2, r2, r6
    eor     r3, r3, r6
    mov     r6, #0x1E0
    orr     r6, r6, r6, lsl #16     // 0x01E001E0
    and     r0, r0, r6
    and     r1, r1, r6
    and     r2, r2, r6
    and     r3, r3, r6
    add     r0, r0, r6
    add     r1, r1, r6
    add     r2, r2, r6
    add     r3, r3, r6
    // bit 25 / bit 9 == 0 iff Y in [164..195]
    and     r8, r0, r1
    and     r8, r8, r2
    and     r8, r8, r3
    tst     r8, #0x02000000
    tstne   r8, #0x00000200
    addne   r11, r11, #32
    bne     .Lzbd_hdone
    stmfd   sp!, {r0, r1, r2, r3}
    mov     r4, sp
    mov     r6, #0
    add     r10, r11, #0x500
.Lzbd_mloop:
    ldr     r8, [r4], #4
    and     r9, r6, #8
    mov     r0, #0
    tst     r8, #0x02000000
    ldreq   r0, [r7, r9]
    add     r9, r9, #4
    mov     r1, #0
    tst     r8, #0x00000200
    ldreq   r1, [r7, r9]
    stmia   r11!, {r0, r1}
    stmia   r10!, {r0, r1}
    add     r6, r6, #8
    cmp     r6, #32
    blo     .Lzbd_mloop
    add     sp, sp, #16
.Lzbd_hdone:
    tst     lr, #0x80000000
    bicne   lr, lr, #0x80000000
    bne     .Lzbd_half
    subs    lr, lr, #1
    bne     .Lzbd_blk
.Lzbd_next:
    ldmia   sp, {r0, r1}            // r0 = rem, r1 = hi_end
    cmp     r10, #0
    beq     .Lzbd_nohit
    rsb     r2, r0, #(LV_H / 2)
    mov     r2, r2, lsl #1
    ldr     r3, [sp, #12]
    cmp     r3, #0
    streq   r2, [sp, #8]
    add     r2, r2, #2
    str     r2, [sp, #12]
.Lzbd_nohit:
    add     r12, r12, #640
    add     r11, r11, #1280
    add     r7, r7, #4
    cmp     r7, r1
    subeq   r7, r7, #16
    subs    r0, r0, #1
    strne   r0, [sp]
    bne     .Lzbd_row
    ldr     r1, [sp, #8]
    ldr     r0, [sp, #12]
    orr     r0, r0, r1, lsl #16
    add     sp, sp, #16
    ldmfd   sp!, {r4-r11, pc}
    .size draw_zebras_band_arm_itcm, . - draw_zebras_band_arm_itcm

// uint32_t draw_false_color_arm(const uint8_t *Y)
// 8-word (32 px) fast-path:
//   1. 11-insn uniform 32-px check (zero-skip or 4x 32B stmia burst)
//   2. exact [36..99] (64-wide zero-zone) SWAR skip with 4-insn early reject & zero reload on miss
//   3. zero-stall 16-px LUT fallback (first half uses already-loaded r0..r3)
arm_fn draw_false_color_arm
    ldr     r1, =fc_lut32
    ldr     pc, [pc, #-4]
    .word   draw_false_color_arm_itcm
    .ltorg
    .size   draw_false_color_arm, . - draw_false_color_arm

arm_fn draw_false_color_arm_itcm, .itcm.draw_false_color_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r11, r0                 // r11 = Y
    mov32   r8, ARGB_FB_ADDR        // r8 = o0
    mov     r9, r1                  // r9 = LUT base
    mov32   r10, 0x24002400         // [36..99] zero-zone bias: (w - 0x24002400) & 0xC000C000 == 0
    mov     r0, #(LV_H / 2)
    mov     r1, #0                  // row_hit
    mov     r2, #0                  // y0
    mov     r3, #0                  // y1
    stmfd   sp!, {r0, r1, r2, r3}   // +0 rem, +4 row_hit, +8 y0, +12 y1
.Lfc_row:
    mov     lr, #(FB_W / 32)        // 20 * 32 px = 640 px
.Lfc_blk:
    ldmia   r11!, {r0, r1, r2, r3, r4, r5, r6, r7}
    cmp     r0, r1
    bne     .Lfc_chk_zero
    cmp     r0, r2
    cmpeq   r0, r3
    bne     .Lfc_chk_zero
    eor     r12, r0, r0, lsl #16
    tst     r12, #0xFC000000
    bne     .Lfc_chk_zero
    // left 16 px uniform; test right 16 px
    cmp     r0, r4
    cmpeq   r0, r5
    cmpeq   r0, r6
    cmpeq   r0, r7
    beq     .Lfc_unif32
    // left 16 px uniform, right 16 px differs -> handle left directly, then right
    sub     r11, r11, #16
    orr     lr, lr, #0x80000000
    b       .Lfc_m16_unif
.Lfc_unif32:
    // all 16 even px share one Y>>2 bin
    mov     r12, r0, lsr #26
    ldr     r0, [r9, r12, lsl #2]
    cmp     r0, #0
    beq     .Lfc_skip32
    str     lr, [sp, #4]
    mov     r1, r0
    mov     r2, r0
    mov     r3, r0
    mov     r4, r0
    mov     r5, r0
    mov     r6, r0
    mov     r7, r0
    add     r12, r8, #0x500
    stmia   r8!,  {r0-r7}
    stmia   r8!,  {r0-r7}
    stmia   r12!, {r0-r7}
    stmia   r12,  {r0-r7}
    subs    lr, lr, #1
    bne     .Lfc_blk
    b       .Lfc_next
.Lfc_chk_zero:
    // test first 16-px half (r0..r3) in [36..99] (bins 9..24 are all 0u); preserves r0..r3 on fail
    sub     r12, r0, r10
    tst     r12, #0xC0000000
    tsteq   r12, #0x0000C000
    bne     .Lfc_h1_mixed
    sub     r0, r1, r10
    orr     r12, r12, r0
    sub     r0, r2, r10
    orr     r12, r12, r0
    sub     r0, r3, r10
    orr     r12, r12, r0
    tst     r12, #0xC0000000
    tsteq   r12, #0x0000C000
    bne     .Lfc_h1_reload
    // first 16 px all zero; test second half (r4..r7) in [36..99]
    sub     r12, r4, r10
    sub     r0, r5, r10
    orr     r12, r12, r0
    sub     r0, r6, r10
    orr     r12, r12, r0
    sub     r0, r7, r10
    orr     r12, r12, r0
    tst     r12, #0xC0000000
    tsteq   r12, #0x0000C000
    beq     .Lfc_skip32
    // skip first 16 px; process second half from r4..r7 without reload
    add     r8, r8, #32
    mov     r0, r4
    mov     r1, r5
    mov     r2, r6
    mov     r3, r7
    b       .Lfc_m16_check
.Lfc_skip32:
    add     r8, r8, #64
    subs    lr, lr, #1
    bne     .Lfc_blk
    b       .Lfc_next
.Lfc_h1_reload:
    sub     r11, r11, #32
    ldmia   r11!, {r0, r1, r2, r3}
    orr     lr, lr, #0x80000000
    b       .Lfc_m16_lut
.Lfc_h1_mixed:
    // r0..r3 hold first 16 px; rewind r11 by 16 so second half loads words 4..7
    sub     r11, r11, #16
    orr     lr, lr, #0x80000000
.Lfc_m16_check:
    // 16-px uniform fast path (catches patch borders & sky/sun boundaries)
    cmp     r0, r1
    bne     .Lfc_m16_lut
    cmp     r0, r2
    cmpeq   r0, r3
    eoreq   r12, r0, r0, lsl #16
    tsteq   r12, #0xFC000000
    bne     .Lfc_m16_lut
.Lfc_m16_unif:
    mov     r12, r0, lsr #26
    ldr     r0, [r9, r12, lsl #2]
    cmp     r0, #0
    addeq   r8, r8, #32
    beq     .Lfc_mdone
    str     lr, [sp, #4]
    mov     r1, r0
    mov     r2, r0
    mov     r3, r0
    mov     r4, r0
    mov     r5, r0
    mov     r6, r0
    mov     r7, r0
    add     r12, r8, #0x500
    stmia   r8!, {r0-r7}
    stmia   r12, {r0-r7}
    b       .Lfc_mdone
.Lfc_m16_lut:
    // 8-px LUT lookup using immediate masks #0xFC000000 / #0x0000FC00 (preserves r10)
    and     r12, r2, #0xFC000000
    ldr     r4, [r9, r12, lsr #24]  // Y[8]
    and     r12, r2, #0x0000FC00
    ldr     r5, [r9, r12, lsr #8]   // Y[10]
    and     r12, r3, #0xFC000000
    ldr     r6, [r9, r12, lsr #24]  // Y[12]
    and     r12, r3, #0x0000FC00
    ldr     r7, [r9, r12, lsr #8]   // Y[14]
    and     r12, r1, #0xFC000000
    ldr     r2, [r9, r12, lsr #24]  // Y[4]
    and     r12, r1, #0x0000FC00
    ldr     r3, [r9, r12, lsr #8]   // Y[6]
    and     r12, r0, #0x0000FC00
    ldr     r1, [r9, r12, lsr #8]   // Y[2]
    and     r12, r0, #0xFC000000
    ldr     r0, [r9, r12, lsr #24]  // Y[0]
    orr     r12, r4, r5
    orr     r12, r12, r6
    orr     r12, r12, r7
    orr     r12, r12, r2
    orr     r12, r12, r3
    orr     r12, r12, r1
    orrs    r12, r12, r0
    addeq   r8, r8, #32
    beq     .Lfc_mdone
    str     lr, [sp, #4]
    add     r12, r8, #0x500
    stmia   r8!, {r0-r7}
    stmia   r12, {r0-r7}
.Lfc_mdone:
    tst     lr, #0x80000000
    bicne   lr, lr, #0x80000000
    ldmiane r11!, {r0, r1, r2, r3}
    bne     .Lfc_m16_check
.Lfc_m_exit:
    subs    lr, lr, #1
    bne     .Lfc_blk
.Lfc_next:
    ldmia   sp, {r0, r1}            // r0 = rem, r1 = row_hit
    cmp     r1, #0
    beq     .Lfc_nohit
    mov     r2, #0
    str     r2, [sp, #4]
    rsb     r1, r0, #(LV_H / 2)
    mov     r1, r1, lsl #1
    ldr     r2, [sp, #12]
    cmp     r2, #0
    streq   r1, [sp, #8]
    add     r1, r1, #2
    str     r1, [sp, #12]
.Lfc_nohit:
    add     r11, r11, #640
    add     r8, r8, #1280
    subs    r0, r0, #1
    strne   r0, [sp]
    bne     .Lfc_row
    ldr     r1, [sp, #8]
    ldr     r0, [sp, #12]
    orr     r0, r0, r1, lsl #16
    add     sp, sp, #16
    ldmfd   sp!, {r4-r11, pc}
    .size draw_false_color_arm_itcm, . - draw_false_color_arm_itcm
// uint32_t hud_wave_draw_arm(uint8_t *wave_buf, const uint8_t *Yp)
// accumulates 52x128 luma waveform into 64x128 row-major wave_buf and renders 256x64 scope at (370, 345)
// returns clipped highlight hit count (rows 0..1, Y >= 248)
itcm_fn hud_wave_draw_arm
    stmfd   sp!, {r4-r11, lr}
    // zero 8192-byte wave_buf in 512 x 16 B bursts
    mov     r4, #0
    mov     r5, #0
    mov     r6, #0
    mov     r7, #0
    mov     r12, r0
    mov     lr, #512
.Lwv_zero:
    stmia   r12!, {r4-r7}
    subs    lr, lr, #1
    bne     .Lwv_zero
    // sample 52 rows (y = 4..412, step 8) x 128 cols (x = 2..637, step 5)
    add     r1, r1, #0xA00          // Yp + 4 * 640
    add     r1, r1, #2              // + 2
    mov     r4, #52
.Lwv_srow:
    mov     r3, #0
.Lwv_scol:
    ldrb    r2, [r1], #5
    rsb     r2, r2, #255
    mov     r2, r2, lsr #2          // ire_row in [0..63]
    add     r2, r3, r2, lsl #7      // ire_row * 128 + col
    ldrb    r12, [r0, r2]
    cmp     r12, #15
    addlt   r12, r12, #1
    strblt  r12, [r0, r2]
    add     r3, r3, #1
    cmp     r3, #128
    blo     .Lwv_scol
    add     r1, r1, #0x1100         // 7 * 640 = 4480 (col loop advanced 128 * 5 = 640)
    add     r1, r1, #0x80
    subs    r4, r4, #1
    bne     .Lwv_srow
    // render 64x128 row-major canvas at ARGB_FB + (345 * 640 + 370) * 2 (0x6BFE4)
    mov32   r1, (ARGB_FB_ADDR + 0x6BFE4)
    mov16x2 r5, 0x000B              // scope bg
    mov16x2 r6, 0x5559              // ire graticule tick
    mov16x2 r7, 0x185C              // density 1
    mov16x2 r8, 0x3E8E              // density 2..4
    mov16x2 r9, 0x9FFF              // density >= 5
    mov     r10, #0                 // clip_hits (rows 0..1)
    mov     r3, #0                  // row = 0..63
.Lwv_rrow:
    cmp     r3, #2
    mov16x2 r11, 0xF22F, lo         // 97..100% ire clip red
    blo     .Lwv_grat
    cmp     r3, #7
    mov16x2 r11, 0xFD2F, lo         // 88..96% ire shoulder amber
    movhs   r11, #0
.Lwv_grat:
    tst     r3, #15
    moveq   lr, #1
    movne   lr, #0
    cmp     r3, #63
    moveq   lr, #1
    mov     r4, #0                  // col = 0..127
.Lwv_rcol:
    ldrb    r2, [r0], #1
    cmp     r2, #0
    bne     .Lwv_hit
    mov     r12, r5
    cmp     lr, #0
    beq     .Lwv_put
    tst     r4, #3
    moveq   r12, r6
    b       .Lwv_put
.Lwv_hit:
    cmp     r11, #0
    movne   r12, r11
    bne     .Lwv_hi_cnt
    cmp     r2, #5
    movhs   r12, r9
    bhs     .Lwv_put
    cmp     r2, #2
    movhs   r12, r8
    movlo   r12, r7
    b       .Lwv_put
.Lwv_hi_cnt:
    cmp     r3, #2
    addlo   r10, r10, r2
.Lwv_put:
    str     r12, [r1], #4
    add     r4, r4, #1
    cmp     r4, #128
    blo     .Lwv_rcol
    add     r1, r1, #0x300          // 1280 - 512 bytes to next row
    add     r3, r3, #1
    cmp     r3, #64
    blo     .Lwv_rrow
    mov     r0, r10
    ldmfd   sp!, {r4-r11, pc}
    .size hud_wave_draw_arm_itcm, . - hud_wave_draw_arm_itcm
