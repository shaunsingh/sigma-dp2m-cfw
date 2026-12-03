// ARM946E-S (ARMv5TE BE) LV HUD kernels:
// 32-byte burst fill_argb, zero-stack run-length BT.601 DSP histogram accumulator,
// const-span + carry-over SWAR peaking, 8-word OR-reject zebras, and 8-word fast-skip false color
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

// void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px)
// unified 32 B stmia burst + odd-align edge handler (handles all x, w, h in one compact loop)
arm_fn fill_argb
    cmp     r2, #0
    cmpne   r3, #0
    bxeq    lr
    ldrh    r12, [sp, #2]           // BE low halfword of uint16_t stack arg
    stmfd   sp!, {r4-r10, lr}
    add     r1, r1, r1, lsl #2      // y * 5
    add     r0, r0, r1, lsl #7      // y * 640 + x
    ldr     r1, =ARGB_FB_ADDR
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
    .ltorg
    .size fill_argb, . - fill_argb

// uint32_t *hist_fill_col_arm(uint32_t *col, uint32_t n, uint32_t px)
// 3 insns/row post-indexed ARM vertical bar fill (replaces Thumb loop in draw_histogram)
arm_fn hist_fill_col_arm, .lv_text.hist_fill_col_arm
    cmp     r1, #0
    bxeq    lr
    orr     r2, r2, r2, lsl #16
1:  str     r2, [r0], #-1280
    subs    r1, r1, #1
    bne     1b
    bx      lr
    .size hist_fill_col_arm, . - hist_fill_col_arm

// void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr)
// zeroes 528-word hist_buf with 32 B stmia bursts, then runs compact zero-flush BT.601 RGB accumulation:
// - r8=hr, r9=hg, r10=hb, r7=k_rb, r11=prev_key, r12=(run<<8)|x_rem
// - hits cost 9 insns; consecutive misses skip flush with zero chroma stack spills
arm_fn hud_hist_accum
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
    add     r5, r2, #0x500          // Cb + 4 * 320 + 2
    add     r5, r5, #2
    add     r6, r3, #0x500          // Cr + 4 * 320 + 2
    add     r6, r6, #2
    add     r8, r0, #HIST_OFF_R
    add     r9, r0, #HIST_OFF_G
    add     r10, r0, #0x600
    add     r10, r10, #0x5C         // HIST_OFF_B = 0x65C
    // stack (20 B): +0 offR, +4 offG, +8 offB, +12 row_rem, +16 k_g
    sub     sp, sp, #20
    mov     r0, #52
    ldr     r1, =((183 << 16) | 88)
    str     r0, [sp, #12]
    str     r1, [sp, #16]
    ldr     r7, =((454 << 16) | 359)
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
    subs    r12, r12, #1            // run == 0 here -> r12 == x_rem!
    bne     .Lha_px
.Lha_next:
    ldr     r0, [sp, #12]
    add     r4, r4, #0x1100         // 8 * 640 - 79 * 8 = 4488 (0x1188)
    add     r4, r4, #0x88
    add     r5, r5, #0x8C0          // 8 * 320 - 79 * 4 = 2244 (0x8C4)
    add     r5, r5, #4
    add     r6, r6, #0x8C0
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
    .ltorg
    .size hud_hist_accum, . - hud_hist_accum

// void peaking_pair_slow(const uint8_t *r0, uint32_t *o0a, uint32_t on, uint32_t thresh)
// compact 2-pass ARM evaluator placed in QSMENU (ARM-only caller -> +-32 MB bl range, zero veneers)
// operates directly on raw BE words (zero unpack overhead; 248 B total)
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

arm_fn peaking_pair_slow
    stmfd   sp!, {r4-r11, lr}
    sub     r4, r0, #4
    add     r4, r4, #0x500
    ldmia   r4, {r6, r7, r8}        // row 1: r1[-4..+6]
    add     r4, r4, #0x500
    ldmia   r4, {r9, r10, r11}      // row 2: r2[-4..+6]
    bl      .Lpps_4px               // Row A (y): gx=r6..r8, gy_other=r9..r11, r0=row0, r1=o0a
    add     r0, r0, #0xF00          // row 3: r3
    add     r1, r1, #0xA00          // o0b
    mov     r4, r6
    mov     r5, r7
    mov     r12, r8
    mov     r6, r9
    mov     r7, r10
    mov     r8, r11
    mov     r9, r4
    mov     r10, r5
    mov     r11, r12
    bl      .Lpps_4px               // Row B (y+2): gx=r2, gy_other=r1, r0=row3, r1=o0b
    ldmfd   sp!, {r4-r11, pc}
.Lpps_4px:
    add     r4, r1, #0x500          // o0 + FB_W/2
    pk_eval_hl r6, r7, r9, -2, 0    // px 0
    pk_eval_lh r6, r7, r10, 0, 4    // px 1
    pk_eval_hl r7, r8, r10, 2, 8    // px 2
    pk_eval_lh r7, r8, r11, 4, 12   // px 3
    bx      lr
    .size peaking_pair_slow, . - peaking_pair_slow

// uint32_t peaking_scan_row_arm(const uint32_t *p, uint32_t c1, uint32_t d1, const uint32_t *state)
// state[8] = { dv0a, dv0b, bias, smask, delta, on, thresh, o0_end }
// dual-mode exact scanner:
//   1. horizontally-constant 16-px fast-skip with writeback ldmia! (12.5 insns per 8-px block)
//   2. tight carry-over 8-px SWAR Sobel filter rejecting |diff| <= (thresh - 1) / 2
arm_fn peaking_scan_row_arm
    mov     r12, #0                 // active flag -> saved at [sp, #40] after sub sp, #8
    stmfd   sp!, {r4-r11, r12, lr}  // 40 B
    sub     sp, sp, #8              // +0 state_tail, +4 pad (total 48 B -> 8B SP aligned!)
    ldmia   r3!, {r4, r5, r7, r8, r9} // r4=dv0a, r5=dv0b, r7=bias, r8=smask, r9=delta
    str     r3, [sp, #0]            // state_tail -> { on, thresh, o0_end }
    mov     r3, r2                  // r3 = d1
    mov     r2, r1                  // r2 = c1
    mov     r1, #79                 // 79 blocks -> x = 6..636
    mov     r6, #0xFF
    orr     r6, r6, r6, lsl #16     // 0x00FF00FF
.Lpk_try_const:
    cmp     r1, #2
    blo     .Lpk_blk
    ldr     r10, [r0, #-4]          // u_ref
    ldr     r11, [r0, #0x4FC]       // c_ref (0x500 - 4)
    eor     r12, r10, r10, lsl #16
    eor     lr,  r11, r11, lsl #16
    orr     r12, r12, lr
    tst     r12, #0xFF000000
    bne     .Lpk_blk
    stmfd   sp!, {r1, r2, r3, r4, r5} // +20 B -> state_tail at [sp, #20]
    ldr     r2, [r0, #0x9FC]        // d_ref (0xA00 - 4)
    ldr     r3, [r0, #0xEFC]        // e_ref (0xF00 - 4)
    eor     r12, r2, r2, lsl #16
    eor     lr,  r3, r3, lsl #16
    orr     r12, r12, lr
    tst     r12, #0xFF000000
    bne     .Lpk_const_abort
    ldr     r8, [sp, #20]           // state_tail
    ldr     r8, [r8, #4]            // thresh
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
    add     r5, r0, #0x500
    add     r6, r0, #0xA00
    add     r7, r0, #0xF00
.Lpk_cloop:
    ldmia   r4!, {r8, r9, r12, lr}
    cmp     r8, r10
    cmpeq   r9, r10
    cmpeq   r12, r10
    cmpeq   lr, r10
    bne     .Lpk_const_mismatch
    ldmia   r5!, {r8, r9, r12, lr}
    cmp     r8, r11
    cmpeq   r9, r11
    cmpeq   r12, r11
    cmpeq   lr, r11
    bne     .Lpk_const_mismatch
    ldmia   r6!, {r8, r9, r12, lr}
    cmp     r8, r2
    cmpeq   r9, r2
    cmpeq   r12, r2
    cmpeq   lr, r2
    bne     .Lpk_const_mismatch
    ldmia   r7!, {r8, r9, r12, lr}
    cmp     r8, r3
    cmpeq   r9, r3
    cmpeq   r12, r3
    cmpeq   lr, r3
    bne     .Lpk_const_mismatch
    subs    r1, r1, #2
    cmp     r1, #2
    bhs     .Lpk_cloop
    mov     r0, r4
    b       .Lpk_const_recompute
.Lpk_const_mismatch:
    sub     r0, r4, #16             // r4 already auto-incremented by 16 on first ldmia!
.Lpk_const_recompute:
    str     r1, [sp, #0]            // update rem
    mov     r6, #0xFF
    orr     r6, r6, r6, lsl #16
    and     r10, r6, r10, lsr #8    // u1
    and     r11, r6, r11, lsr #8    // c1
    and     r2,  r6, r2,  lsr #8    // d1
    and     r3,  r6, r3,  lsr #8    // e1
    ldr     r12, [sp, #20]          // state_tail
    ldr     r7, [r12, #-12]         // bias
    ldr     r9, [r12, #-4]          // delta
    add     r4, r10, r7
    sub     r4, r4, r2              // dv0a
    add     r12, r4, r9
    orr     r4, r4, r12             // dv0a | (dv0a + delta)
    add     r5, r11, r7
    sub     r5, r5, r3              // dv0b
    add     r12, r5, r9
    orr     r5, r5, r12             // dv0b | (dv0b + delta)
    str     r11, [sp, #4]           // c1
    str     r2,  [sp, #8]           // d1
    str     r4,  [sp, #12]          // dv0a
    str     r5,  [sp, #16]          // dv0b
.Lpk_const_abort:
    ldr     r12, [sp, #20]          // state_tail
    ldmdb   r12, {r7, r8, r9}       // restore bias, smask, delta
    ldmfd   sp!, {r1, r2, r3, r4, r5}
    cmp     r1, #0
    beq     .Lpk_done
.Lpk_blk:
    ldr     r10, [r0, #0x500]
    ldr     r11, [r0, #0x504]
    and     r10, r6, r10, lsr #8    // c2
    add     r12, r2, r7
    and     r2, r6, r11, lsr #8     // c3 (new c1)
    sub     lr, r12, r10            // c1 - c2 + bias
    add     r12, lr, r9
    orr     lr, lr, r12
    add     r12, r10, r7
    sub     r11, r12, r2            // c2 - c3 + bias
    orr     lr, lr, r11
    add     r11, r11, r9
    orr     lr, lr, r11
    ldr     r11, [r0, #0xF00]
    orr     lr, lr, r5, lsl #16     // prev dv0b (already includes delta)
    and     r11, r6, r11, lsr #8    // e2
    sub     r12, r12, r11           // c2 - e2 + bias
    orr     lr, lr, r12
    add     r12, r12, r9
    orr     lr, lr, r12
    ldr     r11, [r0, #0xF04]
    add     r12, r2, r7
    and     r11, r6, r11, lsr #8    // e3
    sub     r5, r12, r11            // c3 - e3 + bias
    add     r12, r5, r9
    orr     r5, r5, r12             // carried dv0b | (dv0b + delta)
    orr     lr, lr, r5
    ldr     r10, [r0, #0xA00]
    ldr     r11, [r0, #0xA04]
    and     r10, r6, r10, lsr #8    // d2
    add     r12, r3, r7
    and     r3, r6, r11, lsr #8     // d3 (new d1)
    sub     r12, r12, r10           // d1 - d2 + bias
    orr     lr, lr, r12
    add     r12, r12, r9
    orr     lr, lr, r12
    add     r12, r10, r7
    sub     r12, r12, r3            // d2 - d3 + bias
    orr     lr, lr, r12
    add     r12, r12, r9
    orr     lr, lr, r12
    ldmia   r0!, {r11, r12}
    orr     lr, lr, r4, lsl #16     // prev dv0a (already includes delta)
    and     r11, r6, r11, lsr #8    // u2
    and     r12, r6, r12, lsr #8    // u3
    add     r11, r11, r7
    sub     r11, r11, r10           // u2 - d2 + bias
    orr     lr, lr, r11
    add     r11, r11, r9
    orr     lr, lr, r11
    add     r12, r12, r7
    sub     r4, r12, r3             // u3 - d3 + bias
    add     r12, r4, r9
    orr     r4, r4, r12             // carried dv0a | (dv0a + delta)
    orr     lr, lr, r4
    tst     lr, r8
    beq     .Lpk_skip
    stmfd   sp!, {r0, r1, r2, r3}   // +16 B (total 64 B -> 8B SP aligned!)
    ldr     r12, [sp, #16]          // state_tail
    sub     r0, r0, #8
    ldmia   r12, {r2, r3, r12}      // on, thresh, o0_end
    sub     r1, r12, r1, lsl #4     // o0a = o0_end - n * 16
    bl      peaking_pair_slow
    ldmfd   sp!, {r0, r1, r2, r3}
    str     r1, [sp, #40]           // mark row-pair active
    subs    r1, r1, #1
    bne     .Lpk_blk
    b       .Lpk_done
.Lpk_skip:
    subs    r1, r1, #1
    beq     .Lpk_done
    cmp     r3, r10                 // d3 == d2 -> try re-entering 16-px const-row fast-skip
    beq     .Lpk_try_const
    b       .Lpk_blk
.Lpk_done:
    ldr     r0, [sp, #40]
    add     sp, sp, #8
    ldmfd   sp!, {r4-r11, r12, pc}
    .size peaking_scan_row_arm, . - peaking_scan_row_arm

    .section .rodata.zebra_stripes, "a", %progbits
    .balign 4
zebra_stripes_hi:
    .word   0xF40EF40E, 0xF40EF40E, 0x111A111A, 0x111A111A
    .word   0xF40EF40E, 0xF40EF40E, 0x111A111A
zebra_stripes_lo:
    .word   0x1DFE1DFE, 0x1DFE1DFE, 0x111A111A, 0x111A111A
    .word   0x1DFE1DFE, 0x1DFE1DFE, 0x111A111A

// uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh)
// 8-word (32 B cache-line) OR-reject scan + zero-spill 8-word stmia bursts
arm_fn draw_zebras_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0                 // r12 = Y
    ldr     r11, =ARGB_FB_ADDR      // r11 = o0
    mov     r5, r2, lsl #24         // r5 = thresh << 24 (exact unsigned OR-reject bound)
    rsb     r3, r2, #256            // add = 256 - thresh
    orr     r3, r3, r3, lsl #16     // add_pair
    and     r1, r1, #3
    ldr     r7, =zebra_stripes_hi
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
    .ltorg
    .size draw_zebras_arm, . - draw_zebras_arm


// uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase)
// 4-word SWAR dual-threshold zebra (hi >= ZEBRA_THRESH, lo <= 12) + 8-word stmia bursts
arm_fn draw_zebras_dual_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0
    ldr     r11, =ARGB_FB_ADDR
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16
    ldr     r5, =(((256 - ZEBRA_THRESH) << 16) | (256 - ZEBRA_THRESH))
    ldr     r6, =(((256 - ZEBRA_THRESH) << 16) | (256 - ZEBRA_THRESH) + 0x010C010C)
    and     r0, r1, #3
    ldr     r7, =zebra_stripes_hi
    add     r1, r7, #16
    add     r7, r7, r0, lsl #2
    ldr     r2, =zebra_stripes_lo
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
    .ltorg
    .size draw_zebras_dual_arm, . - draw_zebras_dual_arm

// uint32_t draw_false_color_arm(const uint8_t *Y)
// 8-word (32 px) fast-path:
//   1. 11-insn uniform 32-px check (zero-skip or 4x 32B stmia burst)
//   2. exact [44..107] (64-wide zero-zone) SWAR skip with 4-insn early reject & zero reload on miss
//   3. zero-stall 16-px LUT fallback (first half uses already-loaded r0..r3)
arm_fn draw_false_color_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r11, r0                 // r11 = Y
    ldr     r8, =ARGB_FB_ADDR       // r8 = o0
    ldr     r9, =fc_lut32           // r9 = LUT base
    ldr     r10, =0x2C002C00        // [44..107] zero-zone bias: (w - 0x2C002C00) & 0xC000C000 == 0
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
    // left 16 px are uniform! test right 16 px too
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
    // all 16 even px share same Y>>2 bin!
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
    // test first 16-px half (r0..r3) in [44..107] (bins 11..26 are all 0u); preserves r0..r3 on fail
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
    // first 16 px are all zero! now test second 16-px half (r4..r7) in [44..107]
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
    // skip first 16 px, process second 16 px directly from r4..r7 (zero reload!)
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
    // r0..r3 ALREADY hold first 16 px; rewind r11 by 16 so second half loads words 4..7!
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
    // 8-px LUT lookup using immediate masks #0xFC000000 / #0x0000FC00 (preserves r10!)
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
    .ltorg
    .size draw_false_color_arm, . - draw_false_color_arm
