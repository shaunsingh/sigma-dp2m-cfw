// ARM946E-S (ARMv5TE BE) label tile kernels:
// 32-byte burst line-buffer ink-box scan with clz column bounds, and r=2 5x5 outline merge
#include "model.h"

    .syntax unified
    .arm

.equ LINE_BUF_ADDR, M_LINE_BUF
.equ LB_W,          640

.macro arm_fn name, sec=.text.\name
    .section \sec, "ax", %progbits
    .balign 4
    .globl \name
    .type \name, %function
\name:
.endm

// void labels_scan_box_arm(uint32_t rows, uint32_t *cols, uint32_t out[4])
// zeroes cols (640 B) with 32 B bursts, OR-projects rows of LINE_BUF into cols, and writes {x0, y0, x1, y1}
arm_fn labels_scan_box_arm
    stmfd   sp!, {r4-r11, lr}
    cmp     r0, #0
    beq     .Lsb_empty
    stmfd   sp!, {r0, r1, r2}       // [sp+0]=rows, [sp+4]=cols, [sp+8]=out
    // zero cols (640 B = 20 * 32 B ARM946E-S cache-line bursts)
    mov     r4, #0
    mov     r5, #0
    mov     r6, #0
    mov     r7, #0
    mov     r8, #0
    mov     r9, #0
    mov     r10, #0
    mov     r11, #0
    mov     r12, r1
    mov     lr, #(LB_W / 32)
.Lsb_zero:
    stmia   r12!, {r4-r11}
    subs    lr, lr, #1
    bne     .Lsb_zero

    // row scan: r8 = rw, r9 = ow, r10 = y, r11 = y0, lr = y1
    ldr     r8, =LINE_BUF_ADDR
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
    // x0: first nonzero byte via ARMv5TE clz (big-endian word)
    mov     r4, #0
.Lsb_x0:
    ldr     r5, [r1, r4, lsl #2]
    cmp     r5, #0
    addeq   r4, r4, #1
    beq     .Lsb_x0
    clz     r5, r5
    mov     r4, r4, lsl #2
    add     r4, r4, r5, lsr #3      // x0
    // x1: last nonzero byte via isolate-lowest-bit + clz
    mov     r6, #(LB_W / 4 - 1)
.Lsb_x1:
    ldr     r5, [r1, r6, lsl #2]
    cmp     r5, #0
    subeq   r6, r6, #1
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
    .ltorg
    .size labels_scan_box_arm, . - labels_scan_box_arm

// void labels_outline_r2_row_arm(uint8_t *tr, uint32_t len, const uint8_t *m0, const uint8_t *m1,
//                                const uint8_t *m2, const uint8_t *m3, const uint8_t *m4)
// fills transparent pixels in tr[0..len) with OUTLINE (16) if any r=2 5x5-minus-corners mask bit is set
arm_fn labels_outline_r2_row_arm
    cmp     r1, #0
    bxeq    lr
    stmfd   sp!, {r4-r7, lr}
    add     r12, sp, #20
    ldmia   r12, {r4, r5, r6}       // m2, m3, m4
.Lor_loop:
    subs    r1, r1, #1
    ldrb    r7, [r0, r1]
    ldrb    r12, [r2, r1]           // m0 (fills tr load-use)
    cmp     r7, #0
    bne     .Lor_next
    ldrb    lr, [r6, r1]            // m4
    ldrb    r7, [r3, r1]            // m1 (fills m4 load-use)
    orr     r12, r12, lr            // m0 | m4
    ldrb    lr, [r4, r1]            // m2
    and     r12, r12, #1            // (m0 | m4) & 1
    orr     r12, r12, r7            // | m1
    ldrb    r7, [r5, r1]            // m3 (fills m2 load-use)
    orr     r12, r12, lr            // | m2
    orrs    r12, r12, r7            // | m3
    movne   r7, #16
    strbne  r7, [r0, r1]
.Lor_next:
    cmp     r1, #0
    bne     .Lor_loop
    ldmfd   sp!, {r4-r7, pc}
    .size labels_outline_r2_row_arm, . - labels_outline_r2_row_arm
