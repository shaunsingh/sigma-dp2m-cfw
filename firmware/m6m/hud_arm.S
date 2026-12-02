// ARM946E-S (ARMv5TE BE) LV HUD kernels:
// 32-byte burst fill_argb, BT.601 DSP histogram accumulator, 2-row-pair SWAR peaking,
// single/dual SWAR zebras, and 16-pixel LUT false color
#include "catalog.h"

#if ZEBRA_THRESH < 142 || ZEBRA_THRESH > 255
#error "ZEBRA_THRESH must be in 142..255 for dual-zebra immediate"
#endif

    .syntax unified
    .arm

.equ ARGB_FB_ADDR, 0xA21D8C00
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

.macro arm_fn name, sec=.text.\name
    .section \sec, "ax", %progbits
    .balign 4
    .globl \name
    .type \name, %function
\name:
.endm

// void fill_argb(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint16_t px)
// 8-word (32 B) stmia bursts match the ARM946E-S L1 D-cache line & AHB INCR8 burst
arm_fn fill_argb
    cmp     r2, #0
    cmpne   r3, #0
    bxeq    lr
    ldrh    r12, [sp, #2]           // BE low halfword of uint16_t stack arg (zero-extended)
    add     r1, r1, r1, lsl #2      // y * 5
    add     r0, r0, r1, lsl #7      // y * 640 + x
    ldr     r1, =ARGB_FB_ADDR
    add     r0, r1, r0, lsl #1      // row = ARGB_FB + (y * 640 + x) * 2
    cmp     r2, #1
    bne     .Lfa_wide
.Lfa_col1:
    strh    r12, [r0]
    add     r0, r0, #1280
    subs    r3, r3, #1
    bne     .Lfa_col1
    bx      lr
.Lfa_wide:
    orr     r12, r12, r12, lsl #16  // px2 = (px << 16) | px
    cmp     r2, #17
    blo     .Lfa_chk16
    tst     r0, #2
    beq     .Lfa_burst
    // peel 1-px misaligned left column so main body hits word-aligned 32 B bursts
    mov     r1, r0
    stmfd   sp!, {r3}
.Lfa_peel:
    strh    r12, [r1]
    add     r1, r1, #1280
    subs    r3, r3, #1
    bne     .Lfa_peel
    ldmfd   sp!, {r3}
    add     r0, r0, #2
    sub     r2, r2, #1
    b       .Lfa_burst
.Lfa_chk16:
    cmp     r2, #16
    blo     .Lfa_narrow
    tst     r0, #2
    bne     .Lfa_narrow
.Lfa_burst:
    stmfd   sp!, {r0, r2, r3, r4-r10, lr}
    mov     r1, r2, lsr #4          // chunks = w >> 4 (16 px = 32 B each)
    rsb     lr, r1, #40             // (640/16 - chunks) * 32 B stride
    mov     lr, lr, lsl #5
    mov     r4, r12
    mov     r5, r12
    mov     r6, r12
    mov     r7, r12
    mov     r8, r12
    mov     r9, r12
    mov     r10, r12
.Lfa_brow:
    mov     r2, r1
.Lfa_b16:
    stmia   r0!, {r4-r10, r12}
    subs    r2, r2, #1
    bne     .Lfa_b16
    add     r0, r0, lr
    subs    r3, r3, #1
    bne     .Lfa_brow
    ldmfd   sp!, {r0, r2, r3, r4-r10, lr}
    ands    r1, r2, #15
    bxeq    lr
    bic     r2, r2, #15
    add     r0, r0, r2, lsl #1
    mov     r2, r1
.Lfa_narrow:
    stmfd   sp!, {r4-r7}
    mov     r4, r12
    mov     r5, r12
    mov     r6, r12
.Lfa_nrow:
    mov     r1, r0
    mov     r7, r2
    tst     r1, #2
    strhne  r12, [r1], #2
    subne   r7, r7, #1
    tst     r7, #8
    stmiane r1!, {r4, r5, r6, r12}
    tst     r7, #4
    stmiane r1!, {r4, r5}
    tst     r7, #2
    strne   r12, [r1], #4
    tst     r7, #1
    strhne  r12, [r1]
    add     r0, r0, #1280
    subs    r3, r3, #1
    bne     .Lfa_nrow
    ldmfd   sp!, {r4-r7}
    bx      lr
    .ltorg
    .size fill_argb, . - fill_argb

// void hud_hist_accum(uint32_t *hist_buf, const uint8_t *Yp, const uint8_t *Cb, const uint8_t *Cr)
// zeroes 528-word hist_buf with 32 B stmia bursts, then runs the full 52x79 BT.601 RGB
// accumulator using ARMv5TE 16-bit DSP multiplies (smulbb/smlabt/smulbt)
arm_fn hud_hist_accum
    stmfd   sp!, {r4-r11, lr}
    mov     r4, #0
    mov     r5, #0
    mov     r6, #0
    mov     r7, #0
    mov     r8, #0
    mov     r9, #0
    mov     r10, #0
    mov     r11, #0
    mov     r12, r0
    mov     lr, #(HIST_WORDS / 8)
.Lha_zero:
    stmia   r12!, {r4-r11}
    subs    lr, lr, #1
    bne     .Lha_zero
    cmp     r2, #0
    cmpne   r3, #0
    beq     .Lha_luma
    // r4=yr, r5=cb, r6=cr, r7=x, r8=hr, r9=hg, r10=hb, r11=G acc, r12=k_g, lr=k_rb
    add     r4, r1, #0xA00          // Yp + 4 * 640 + 4
    add     r4, r4, #4
    add     r5, r2, #0x500          // Cb + 4 * 320 + 2
    add     r5, r5, #2
    add     r6, r3, #0x500          // Cr + 4 * 320 + 2
    add     r6, r6, #2
    add     r8, r0, #HIST_OFF_R     // 0x1B4 = 0x6D << 2
    add     r9, r0, #HIST_OFF_G     // 0x3F0 = 0xFC << 2
    add     r10, r0, #0x600         // HIST_OFF_B = 0x65C
    add     r10, r10, #0x5C
    ldr     r12, =((183 << 16) | 88)
    ldr     lr,  =((454 << 16) | 359)
    mov     r1, #52
    stmfd   sp!, {r0, r1}           // [sp+0]=hy, [sp+4]=row_count
.Lha_row:
    mov     r7, #79
.Lha_px:
    ldrb    r2, [r6], #4            // Cr
    ldrb    r1, [r5], #4            // Cb (fills Cr load-use)
    ldrb    r0, [r4], #8            // Y  (fills Cb load-use)
    subs    r2, r2, #128
    beq     .Lha_cr0
    smulbb  r3, r2, lr              // R: cr * 359
    sub     r1, r1, #128            // cb (fills R mul slot 1)
    smulbb  r11, r1, r12            // G: cb * 88 (fills R mul slot 2)
    smlabt  r11, r2, r12, r11       // G: + cr * 183 (0-cycle acc chain)
    add     r3, r0, r3, asr #8      // R
    bic     r3, r3, #3
    ldr     r2, [r8, r3]
    sub     r11, r0, r11, asr #8    // G (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r8, r3]
    bic     r11, r11, #3
    ldr     r2, [r9, r11]
    smulbt  r3, r1, lr              // B: cb * 454 (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r9, r11]           // (fills B mul slot)
    add     r3, r0, r3, asr #8      // B
    bic     r3, r3, #3
    ldr     r2, [r10, r3]
    subs    r7, r7, #1              // (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r10, r3]
    bne     .Lha_px
    b       .Lha_next
.Lha_cr0:
    subs    r1, r1, #128
    bne     .Lha_cb_only
    ldr     r2, [sp, #0]            // hy
    bic     r3, r0, #3              // (fills ldr r2)
    ldr     r1, [r2, r3]
    subs    r7, r7, #1              // (fills ldr r1)
    add     r1, r1, #1
    str     r1, [r2, r3]
    bne     .Lha_px
    b       .Lha_next
.Lha_cb_only:
    bic     r3, r0, #3
    ldr     r2, [r8, r3]
    smulbb  r11, r1, r12            // G: cb * 88 (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r8, r3]            // (fills mul slot)
    sub     r11, r0, r11, asr #8
    bic     r11, r11, #3
    ldr     r2, [r9, r11]
    smulbt  r3, r1, lr              // B: cb * 454 (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r9, r11]           // (fills mul slot)
    add     r3, r0, r3, asr #8
    bic     r3, r3, #3
    ldr     r2, [r10, r3]
    subs    r7, r7, #1              // (fills ldr r2)
    add     r2, r2, #1
    str     r2, [r10, r3]
    bne     .Lha_px
.Lha_next:
    ldr     r0, [sp, #4]
    add     r4, r4, #0x1100         // 8 * 640 - 79 * 8 = 4488 (0x1188)
    add     r4, r4, #0x88
    add     r5, r5, #0x8C0          // 8 * 320 - 79 * 4 = 2244 (0x8C4)
    add     r5, r5, #4
    add     r6, r6, #0x8C0
    add     r6, r6, #4
    subs    r0, r0, #1
    strne   r0, [sp, #4]
    bne     .Lha_row
    add     sp, sp, #8
    ldmfd   sp!, {r4-r11, pc}
.Lha_luma:
    add     r4, r1, #0xA00          // Yp + 4 * 640 + 4
    add     r4, r4, #4
    mov     r5, #52
.Lha_lrow:
    mov     r6, #79
.Lha_lpx:
    ldrb    r1, [r4], #8
    bic     r1, r1, #3
    ldr     r2, [r0, r1]
    subs    r6, r6, #1              // (fills ldr r2)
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

// uint32_t peaking_scan_row_arm(const uint32_t *p, uint32_t c1, uint32_t d1, const uint32_t *state)
// state[7] = { dv0a, dv0b, bias, smask, on, thresh, o0_end }
// 2-row-pair SWAR Sobel flat-block filter: skips flat 8-px blocks, calls peaking_pair_slow on active edges
arm_fn peaking_scan_row_arm
    mov     r12, #0                 // active flag stored at [sp, #32]
    stmfd   sp!, {r4-r11, r12, lr}  // 10 regs = 40 B keeps SP 8-byte aligned for bl peaking_pair_slow
    mov     r9, r3
    ldmia   r9!, {r4, r5, r7, r8}   // r4=dv0a, r5=dv0b, r7=bias, r8=smask; r9 -> {on, thresh, o0_end}
    mov     r3, r2                  // r3 = d1
    mov     r2, r1                  // r2 = c1
    mov     r1, #79                 // 79 blocks -> x = 6, 8, ..., 636
    mov     r6, #0xFF
    orr     r6, r6, r6, lsl #16     // mask = 0x00FF00FF
.Lpk_blk:
    ldr     r10, [r0, #0x500]
    ldr     r11, [r0, #0x504]
    and     r10, r6, r10, lsr #8
    add     r12, r2, r7
    and     r2, r6, r11, lsr #8
    sub     lr, r12, r10
    add     r12, r10, r7
    sub     r11, r12, r2
    orr     lr, lr, r11
    ldr     r11, [r0, #0xF00]
    orr     lr, lr, r5, lsl #16     // fills LDR-to-shift stall
    and     r11, r6, r11, lsr #8
    sub     r12, r12, r11
    orr     lr, lr, r12
    ldr     r11, [r0, #0xF04]
    add     r12, r2, r7             // fills LDR-to-shift stall
    and     r11, r6, r11, lsr #8
    sub     r5, r12, r11
    orr     lr, lr, r5
    ldr     r10, [r0, #0xA00]
    ldr     r11, [r0, #0xA04]
    and     r10, r6, r10, lsr #8
    add     r12, r3, r7
    and     r3, r6, r11, lsr #8
    sub     r12, r12, r10
    orr     lr, lr, r12
    add     r12, r10, r7
    sub     r12, r12, r3
    orr     lr, lr, r12
    ldmia   r0!, {r11, r12}
    orr     lr, lr, r4, lsl #16     // fills LDR-to-shift stall
    and     r11, r6, r11, lsr #8
    and     r12, r6, r12, lsr #8
    add     r11, r11, r7
    sub     r11, r11, r10
    orr     lr, lr, r11
    add     r12, r12, r7
    sub     r4, r12, r3
    orr     lr, lr, r4
    tst     lr, r8
    beq     .Lpk_skip
    stmfd   sp!, {r0, r1, r2, r3}
    sub     r0, r0, #8
    ldmia   r9, {r2, r3, r12}       // on, thresh, o0_end
    sub     r1, r12, r1, lsl #4     // o0a = o0_end - n * 16
    bl      peaking_pair_slow
    ldmfd   sp!, {r0, r1, r2, r3}
    str     r1, [sp, #32]           // mark row-pair active (r1 in 1..79)
.Lpk_skip:
    subs    r1, r1, #1
    bne     .Lpk_blk
    ldr     r0, [sp, #32]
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

// emit one 16-px half of the 2x-unrolled single-threshold zebra loop
.macro zebra_emit_mixed
    stmfd   sp!, {r2, r3}
    add     r6, r11, #0x500
    mov     r2, r1, lsl #7
    and     r2, r9, r2, asr #31
    mov     r3, r1, lsl #23
    and     r3, r10, r3, asr #31
    mov     r1, r0, lsl #23
    and     r1, r8, r1, asr #31
    mov     r0, r0, lsl #7
    and     r0, r7, r0, asr #31
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r6!,  {r0, r1, r2, r3}
    ldmfd   sp!, {r0, r1}
    mov     r2, r1, lsl #7
    and     r2, r9, r2, asr #31
    mov     r3, r1, lsl #23
    and     r3, r10, r3, asr #31
    mov     r1, r0, lsl #23
    and     r1, r8, r1, asr #31
    mov     r0, r0, lsl #7
    and     r0, r7, r0, asr #31
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r6,   {r0, r1, r2, r3}
.endm

.macro zebra_scan hit_lbl
    ldmia   r12!, {r0, r1, r2, r3}
    and     r0, r4, r0, lsr #8
    and     r1, r4, r1, lsr #8
    and     r2, r4, r2, lsr #8
    and     r3, r4, r3, lsr #8
    add     r0, r0, r5
    add     r1, r1, r5
    add     r2, r2, r5
    add     r3, r3, r5
    orr     r6, r0, r1
    orr     r6, r6, r2
    orr     r6, r6, r3
    bics    r6, r6, r4
    bne     \hit_lbl
    add     r11, r11, #32
.endm

// uint32_t draw_zebras_arm(const uint8_t *Y, uint32_t phase, uint32_t thresh)
// 2x4-word (32 LCD px) SWAR zebra pass on DMA-zeroed ARGB_FB: register-rotated stripes + stmia bursts
// returns packed (cur_y0 << 16) | cur_y1 active row band (0 when empty)
arm_fn draw_zebras_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0                 // r12 = Y
    ldr     r11, =ARGB_FB_ADDR      // r11 = o0
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16     // r4 = 0x00FF00FF
    rsb     r5, r2, #256            // add = 256 - thresh
    orr     r5, r5, r5, lsl #16     // r5 = (add << 16) | add
    and     r1, r1, #3
    ldr     r6, =zebra_stripes_hi
    add     r6, r6, r1, lsl #2
    ldmia   r6, {r7, r8, r9, r10}   // stripe phase words
    mov     r0, #(LV_H / 2)
    mov     r1, #0                  // row_hit
    mov     r2, #0                  // y0
    mov     r3, #0                  // y1
    stmfd   sp!, {r0, r1, r2, r3}   // +0 rem, +4 row_hit, +8 y0, +12 y1
.Lzb_row:
    mov     lr, #20
.Lzb_blk:
    zebra_scan .Lzb_hit_a
.Lzb_blk_b:
    zebra_scan .Lzb_hit_b
    subs    lr, lr, #1
    bne     .Lzb_blk
    b       .Lzb_next
.Lzb_hit_a:
    str     lr, [sp, #4]
    and     r6, r0, r1
    and     r6, r6, r2
    and     r6, r6, r3
    tst     r6, #0x01000000
    tstne   r6, #0x00000100
    beq     .Lzb_mix_a
    add     r6, r11, #0x500
    stmia   r11!, {r7, r8, r9, r10}
    stmia   r11!, {r7, r8, r9, r10}
    stmia   r6!,  {r7, r8, r9, r10}
    stmia   r6,   {r7, r8, r9, r10}
    b       .Lzb_blk_b
.Lzb_mix_a:
    zebra_emit_mixed
    b       .Lzb_blk_b
.Lzb_hit_b:
    str     lr, [sp, #4]
    and     r6, r0, r1
    and     r6, r6, r2
    and     r6, r6, r3
    tst     r6, #0x01000000
    tstne   r6, #0x00000100
    beq     .Lzb_mix_b
    add     r6, r11, #0x500
    stmia   r11!, {r7, r8, r9, r10}
    stmia   r11!, {r7, r8, r9, r10}
    stmia   r6!,  {r7, r8, r9, r10}
    stmia   r6,   {r7, r8, r9, r10}
    subs    lr, lr, #1
    bne     .Lzb_blk
    b       .Lzb_next
.Lzb_mix_b:
    zebra_emit_mixed
    subs    lr, lr, #1
    bne     .Lzb_blk
.Lzb_next:
    ldmia   sp, {r0, r1}            // r0 = rem, r1 = row_hit
    cmp     r1, #0
    beq     .Lzb_nohit
    mov     r2, #0
    str     r2, [sp, #4]
    rsb     r1, r0, #(LV_H / 2)
    mov     r1, r1, lsl #1          // y = (212 - rem) * 2
    ldr     r2, [sp, #12]
    cmp     r2, #0
    streq   r1, [sp, #8]            // first active row -> y0
    add     r1, r1, #2
    str     r1, [sp, #12]           // y1 = y + 2
.Lzb_nohit:
    add     r12, r12, #640
    add     r11, r11, #1280
    mov     r6, r7
    mov     r7, r8
    mov     r8, r9
    mov     r9, r10
    mov     r10, r6
    subs    r0, r0, #1
    strne   r0, [sp]
    bne     .Lzb_row
    ldr     r1, [sp, #8]
    ldr     r0, [sp, #12]
    orr     r0, r0, r1, lsl #16     // (y0 << 16) | y1
    add     sp, sp, #16
    ldmfd   sp!, {r4-r11, pc}
    .ltorg
    .size draw_zebras_arm, . - draw_zebras_arm

// classify one lane: cmp K, src<<sh sets vs iff HI, hi iff LO
.macro dual_lane dst, src, sh, off
    cmp     r9, \src, lsl #\sh
    mov     \dst, #0
    ldrvs   \dst, [r7, #\off]
    ldrhi   \dst, [r8, #\off]
.endm

// uint32_t draw_zebras_dual_arm(const uint8_t *Y, uint32_t phase)
// dual highlight (>= ZEBRA_THRESH, orange) + shadow (<= 12, reverse-diagonal cyan) 4-word SWAR pass
// returns packed (cur_y0 << 16) | cur_y1 active row band (0 when empty)
arm_fn draw_zebras_dual_arm
    stmfd   sp!, {r4-r11, lr}
    mov     r12, r0                 // r12 = Y
    ldr     r11, =ARGB_FB_ADDR      // r11 = o0
    mov     r4, #0xFF
    orr     r4, r4, r4, lsl #16     // r4 = 0x00FF00FF
    ldr     r5, =(((256 - ZEBRA_THRESH) << 16) | (256 - ZEBRA_THRESH))
    ldr     r6, =(((256 - ZEBRA_THRESH) << 16) | (256 - ZEBRA_THRESH) + 0x010C010C)
    and     r0, r1, #3
    ldr     r7, =zebra_stripes_hi
    add     r1, r7, #16             // zebra_stripes_hi + 4
    add     r7, r7, r0, lsl #2
    ldr     r2, =zebra_stripes_lo   // zebra_stripes_lo
    add     r8, r2, r0, lsl #2      // (LV_H + phase) & 3 == phase & 3 (LV_H = 424 % 4 == 0)
    mov     r0, #(LV_H / 2)
    mov     r3, #0                  // row_hit
    mov     r9, #0                  // y0
    mov     r10, #0                 // y1
    stmfd   sp!, {r0, r1, r2, r3, r9, r10}  // +0 rem, +4 hi_end, +8 lo_base, +12 hit, +16 y0, +20 y1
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
    beq     .Lzd_chk_lo
    ldmia   r7, {r0, r1, r2, r3}
    add     r9, r11, #0x500
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r9!,  {r0, r1, r2, r3}
    stmia   r9,   {r0, r1, r2, r3}
    subs    lr, lr, #1
    bne     .Lzd_blk
    b       .Lzd_next
.Lzd_chk_lo:
    bics    r10, r10, r4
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
    ldmia   r8, {r0, r1, r2, r3}
    add     r9, r11, #0x500
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r9!,  {r0, r1, r2, r3}
    stmia   r9,   {r0, r1, r2, r3}
    subs    lr, lr, #1
    bne     .Lzd_blk
    b       .Lzd_next
.Lzd_mix:
    stmfd   sp!, {r2, r3}
    mov     r9, #((269 - ZEBRA_THRESH) << 23)
    add     r10, r11, #0x500
    dual_lane r2, r1, 7, 8
    dual_lane r3, r1, 23, 12
    dual_lane r1, r0, 23, 4
    dual_lane r0, r0, 7, 0
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r10!, {r0, r1, r2, r3}
    ldmfd   sp!, {r0, r1}
    dual_lane r2, r1, 7, 8
    dual_lane r3, r1, 23, 12
    dual_lane r1, r0, 23, 4
    dual_lane r0, r0, 7, 0
    stmia   r11!, {r0, r1, r2, r3}
    stmia   r10,  {r0, r1, r2, r3}
    subs    lr, lr, #1
    bne     .Lzd_blk
.Lzd_next:
    ldmia   sp, {r1, r2, r3, r9}    // r1=rem, r2=hi_end, r3=lo_base, r9=row_hit
    cmp     r9, #0
    beq     .Lzd_nohit
    mov     r9, #0
    str     r9, [sp, #12]
    rsb     r9, r1, #(LV_H / 2)
    mov     r9, r9, lsl #1          // y = (212 - rem) * 2
    ldr     r10, [sp, #20]
    cmp     r10, #0
    streq   r9, [sp, #16]           // first active row -> y0
    add     r9, r9, #2
    str     r9, [sp, #20]           // y1 = y + 2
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
    orr     r0, r0, r1, lsl #16     // (y0 << 16) | y1
    add     sp, sp, #24
    ldmfd   sp!, {r4-r11, pc}
    .ltorg
    .size draw_zebras_dual_arm, . - draw_zebras_dual_arm

// uint32_t draw_false_color_arm(const uint8_t *Y)
// 4-word (16 LCD px) false-color LUT pass over all 212 row-pairs in .lv_text.fc (LVCODE)
// returns packed (cur_y0 << 16) | cur_y1 active row band (0 when empty)
arm_fn draw_false_color_arm, .lv_text.fc
    stmfd   sp!, {r4-r11, lr}
    mov     r11, r0                 // r11 = Y
    ldr     r8, =ARGB_FB_ADDR       // r8 = o0
    ldr     r9, =fc_lut32           // r9 = LUT base
    mov     r10, #0xFC              // index mask: (byte >> 2) * 4
    mov     r0, #(LV_H / 2)
    mov     r1, #0                  // row_hit
    mov     r2, #0                  // y0
    mov     r3, #0                  // y1
    stmfd   sp!, {r0, r1, r2, r3}   // +0 rem, +4 row_hit, +8 y0, +12 y1
.Lfc_row:
    mov     lr, #(FB_W / 16)
.Lfc_blk:
    ldmia   r11!, {r0, r1, r2, r3}
    and     r12, r10, r2, lsr #24
    ldr     r4, [r9, r12]           // Y[8]
    and     r12, r10, r2, lsr #8
    ldr     r5, [r9, r12]           // Y[10]
    and     r12, r10, r3, lsr #24
    ldr     r6, [r9, r12]           // Y[12]
    and     r12, r10, r3, lsr #8
    ldr     r7, [r9, r12]           // Y[14]
    and     r12, r10, r1, lsr #24
    ldr     r2, [r9, r12]           // Y[4]
    and     r12, r10, r1, lsr #8
    ldr     r3, [r9, r12]           // Y[6]
    and     r12, r10, r0, lsr #8
    ldr     r1, [r9, r12]           // Y[2]
    and     r12, r10, r0, lsr #24
    ldr     r0, [r9, r12]           // Y[0]
    orr     r12, r0, r1
    orr     r12, r12, r2
    orr     r12, r12, r3
    orr     r12, r12, r4
    orr     r12, r12, r5
    orr     r12, r12, r6
    orrs    r12, r12, r7
    bne     .Lfc_store
    add     r8, r8, #32
    subs    lr, lr, #1
    bne     .Lfc_blk
    b       .Lfc_next
.Lfc_store:
    str     lr, [sp, #4]
    add     r12, r8, #0x500
    stmia   r8!, {r0-r7}            // 32 B AHB INCR8 cache-line burst
    stmia   r12, {r0-r7}
    subs    lr, lr, #1
    bne     .Lfc_blk
.Lfc_next:
    ldmia   sp, {r0, r1}            // r0 = rem, r1 = row_hit
    cmp     r1, #0
    beq     .Lfc_nohit
    mov     r2, #0
    str     r2, [sp, #4]
    rsb     r1, r0, #(LV_H / 2)
    mov     r1, r1, lsl #1          // y = (212 - rem) * 2
    ldr     r2, [sp, #12]
    cmp     r2, #0
    streq   r1, [sp, #8]            // first active row -> y0
    add     r1, r1, #2
    str     r1, [sp, #12]           // y1 = y + 2
.Lfc_nohit:
    add     r11, r11, #640
    add     r8, r8, #1280
    subs    r0, r0, #1
    strne   r0, [sp]
    bne     .Lfc_row
    ldr     r1, [sp, #8]
    ldr     r0, [sp, #12]
    orr     r0, r0, r1, lsl #16     // (y0 << 16) | y1
    add     sp, sp, #16
    ldmfd   sp!, {r4-r11, pc}
    .ltorg
    .size draw_false_color_arm, . - draw_false_color_arm
