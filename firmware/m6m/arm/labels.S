// ARM946E-S (ARMv5TE BE) label tile kernels:
// 32-byte burst line-buffer ink-box scan with clz column bounds, and r=2 5x5 outline merge
#include "model.h"

    .syntax unified
    .arm

.equ LINE_BUF_ADDR, M_LINE_BUF
.equ LB_W,          640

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

.macro itcm_fn name
    .section .text.\name, "ax", %progbits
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

// void labels_scan_box_arm(uint32_t rows, uint32_t *cols, uint32_t out[4])
// zeroes cols (640 B) with 32 B bursts, OR-projects rows of LINE_BUF into cols, and writes {x0, y0, x1, y1}
itcm_fn labels_scan_box_arm
    stmfd   sp!, {r4-r11, lr}
    cmp     r0, #0
    beq     .Lsb_empty
    stmfd   sp!, {r0, r1, r2}       // [sp+0]=rows, [sp+4]=cols, [sp+8]=out
    // zero cols (640 B = 40 * 16 B stmia bursts)
    mov     r4, #0
    mov     r5, #0
    mov     r6, #0
    mov     r7, #0
    mov     r12, r1
    mov     lr, #(LB_W / 16)
.Lsb_zero:
    stmia   r12!, {r4-r7}
    subs    lr, lr, #1
    bne     .Lsb_zero

    // row scan: r8 = rw, r9 = ow, r10 = y, r11 = y0, lr = y1
    mov32   r8, LINE_BUF_ADDR
    mov     r10, #0
    mov     r11, #0
    mov     lr, #0
.Lsb_row:
    ldr     r9, [sp, #4]            // ow = cols
    stmfd   sp!, {r10, r11, lr}     // free r10=n, r11=nz during 32 B inner loop
    mov     r10, #(LB_W / 32)
    mov     r11, #0
.Lsb_chunk:
    ldmia   r8!, {r0, r1, r2, r3, r4, r5, r6, r7}
    orr     r12, r0, r1
    orr     r12, r12, r2
    orr     r12, r12, r3
    orr     r12, r12, r4
    orr     r12, r12, r5
    orr     r12, r12, r6
    orrs    r12, r12, r7
    beq     .Lsb_blank
    ldr     r12, [r9, #0]
    ldr     lr,  [r9, #4]
    orr     r0, r0, r12
    ldr     r12, [r9, #8]
    orr     r1, r1, lr
    ldr     lr,  [r9, #12]
    orr     r2, r2, r12
    ldr     r12, [r9, #16]
    orr     r3, r3, lr
    ldr     lr,  [r9, #20]
    orr     r4, r4, r12
    ldr     r12, [r9, #24]
    orr     r5, r5, lr
    ldr     lr,  [r9, #28]
    orr     r6, r6, r12
    mov     r11, #1
    orr     r7, r7, lr
    stmia   r9!, {r0, r1, r2, r3, r4, r5, r6, r7}
    subs    r10, r10, #1
    bne     .Lsb_chunk
    b       .Lsb_row_done
.Lsb_blank:
    add     r9, r9, #32
    subs    r10, r10, #1
    bne     .Lsb_chunk
.Lsb_row_done:
    mov     r0, r11                 // nz
    ldmfd   sp!, {r10, r11, lr}
    cmp     r0, #0
    beq     .Lsb_next_row
    cmp     lr, #0
    moveq   r11, r10                // y0 = y
    add     lr, r10, #1             // y1 = y + 1
.Lsb_next_row:
    ldr     r0, [sp, #0]            // rows
    add     r10, r10, #1
    cmp     r10, r0
    blo     .Lsb_row

    ldmfd   sp!, {r0, r1, r2}       // r1 = cols, r2 = out
    cmp     lr, #0
    beq     .Lsb_empty
    // x0: first nonzero byte via ARMv5TE clz (big-endian word, 0 load-use stall)
    mov     r3, r1
    mov     r4, #0
.Lsb_x0:
    ldr     r5, [r3], #4
    add     r4, r4, #1
    cmp     r5, #0
    beq     .Lsb_x0
    sub     r4, r4, #1
    clz     r5, r5
    mov     r4, r4, lsl #2
    add     r4, r4, r5, lsr #3      // x0
    // x1: last nonzero byte via isolate-lowest-bit + clz (0 load-use stall)
    add     r3, r1, #(LB_W - 4)
    mov     r6, #(LB_W / 4)
.Lsb_x1:
    ldr     r5, [r3], #-4
    sub     r6, r6, #1
    cmp     r5, #0
    beq     .Lsb_x1
    rsb     r7, r5, #0
    and     r5, r5, r7
    clz     r5, r5
    mov     r6, r6, lsl #2
    add     r6, r6, r5, lsr #3
    add     r6, r6, #1              // x1
    // store {x0, y0, x1, y1}
    str     r4, [r2, #0]
    str     r11, [r2, #4]
    str     r6, [r2, #8]
    str     lr, [r2, #12]
    ldmfd   sp!, {r4-r11, pc}
.Lsb_empty:
    mov     r3, #0
    str     r3, [r2, #0]
    str     r3, [r2, #4]
    str     r3, [r2, #8]
    str     r3, [r2, #12]
    ldmfd   sp!, {r4-r11, pc}
    .size labels_scan_box_arm_itcm, . - labels_scan_box_arm_itcm

// void labels_outline_r2_row_arm(uint8_t *tr, uint32_t len, const uint8_t *m0, const uint8_t *m1,
//                                const uint8_t *m2, const uint8_t *m3, const uint8_t *m4)
// 32-bit word SWAR r=2 outline merge (m0..m4 are 4-byte aligned with values in {0, 2, 3})
itcm_fn labels_outline_r2_row_arm
    cmp     r1, #0
    bxeq    lr
    stmfd   sp!, {r4-r11, lr}
    add     r12, sp, #36
    ldmia   r12, {r4, r5, r6}       // m2, m3, m4
    cmp     r1, #4
    blo     .Lor_tail
    mov     r8, #1
    orr     r8, r8, r8, lsl #8
    orr     r8, r8, r8, lsl #16     // 0x01010101
    rsb     r9, r8, r8, lsl #7      // 0x7F7F7F7F
    sub     r1, r1, #4
.Lor_wloop:
    ldr     r7,  [r2], #4           // w0
    ldr     r12, [r6], #4           // w4
    ldr     r10, [r3], #4           // w1
    orr     r7, r7, r12             // w0 | w4
    ldr     r11, [r4], #4           // w2
    and     r7, r7, r8              // (w0 | w4) & 0x01010101
    ldr     lr,  [r5], #4           // w3
    orr     r7, r7, r10             // | w1
    orr     r7, r7, r11             // | w2
    orrs    r7, r7, lr              // | w3
    addeq   r0, r0, #4
    beq     .Lor_wnext
    orr     r7, r7, r7, lsr #1
    and     r7, r7, r8
    mov     r7, r7, lsl #4          // out_mask: 0x10 per hit byte
    tst     r0, #3
    bne     .Lor_unaligned_w
    ldr     r10, [r0]
    mov     lr, r8, lsl #7          // 0x80808080 (fills ldr r10)
    and     r11, r10, r9
    add     r11, r11, r9
    orr     r11, r11, r10           // bit 7 = 1 iff byte != 0
    bic     lr, lr, r11             // bit 7 = 1 iff byte == 0
    and     lr, r7, lr, lsr #3      // 0x10 iff (hit && byte == 0)
    orr     r10, r10, lr
    str     r10, [r0], #4
    b       .Lor_wnext
.Lor_unaligned_w:
    mov     lr, #16
    mov     r11, #4
.Lor_ub:
    tst     r7, #0x10000000
    beq     1f
    ldrb    r10, [r0]
    cmp     r10, #0
    strbeq  lr, [r0]
1:  add     r0, r0, #1
    mov     r7, r7, lsl #8
    subs    r11, r11, #1
    bne     .Lor_ub
.Lor_wnext:
    subs    r1, r1, #4
    bhs     .Lor_wloop
    adds    r1, r1, #4
    beq     .Lor_done
.Lor_tail:
    subs    r1, r1, #1
    ldrb    r7, [r0, r1]
    ldrb    r12, [r2, r1]
    cmp     r7, #0
    bne     .Lor_tnext
    ldrb    lr, [r6, r1]
    ldrb    r7, [r3, r1]
    orr     r12, r12, lr
    ldrb    lr, [r4, r1]
    and     r12, r12, #1
    orr     r12, r12, r7
    ldrb    r7, [r5, r1]
    orr     r12, r12, lr
    orrs    r12, r12, r7
    movne   r7, #16
    strbne  r7, [r0, r1]
.Lor_tnext:
    cmp     r1, #0
    bne     .Lor_tail
.Lor_done:
    ldmfd   sp!, {r4-r11, pc}
    .size labels_outline_r2_row_arm_itcm, . - labels_outline_r2_row_arm_itcm
