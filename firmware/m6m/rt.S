// ARM946E-S (ARMv5TE BE) freestanding runtime primitives:
// 32-byte cache-line burst memset/memcpy, 4-bit clz uidivmod, and word-spliced shift_plane_right
    .syntax unified
    .arm

.macro arm_fn name, sec=.text.\name
    .section \sec, "ax", %progbits
    .balign 4
    .globl \name
    .type \name, %function
\name:
.endm

// AEABI entry shims: (dst, len, byte) / (dst, len) -> memset(dst, byte, len)
arm_fn __aeabi_memclr, .text.memset
    .globl __aeabi_memclr4
    .type __aeabi_memclr4, %function
__aeabi_memclr4:
    mov     r2, r1
    mov     r1, #0
    b       memset

    .globl __aeabi_memset
    .globl __aeabi_memset4
    .type __aeabi_memset, %function
    .type __aeabi_memset4, %function
__aeabi_memset:
__aeabi_memset4:
    mov     r3, r1
    mov     r1, r2
    mov     r2, r3
    // fall through to memset

// void *memset(void *d, int c, size_t n)
    .globl memset
    .type memset, %function
memset:
    mov     r3, r0
    cmp     r2, #4
    blo     .Lms_bytes
    and     r1, r1, #0xFF
    orr     r1, r1, r1, lsl #8
    orr     r1, r1, r1, lsl #16
    tst     r3, #1
    strbne  r1, [r3], #1
    subne   r2, r2, #1
    tst     r3, #2
    strhne  r1, [r3], #2
    subne   r2, r2, #2
    cmp     r2, #32
    blo     .Lms_words
    // 8-word (32 B) stmia matches ARM946E-S L1 D-cache line & AHB INCR8 burst
    stmfd   sp!, {r4-r9}
    mov     r4, r1
    mov     r5, r1
    mov     r6, r1
    mov     r7, r1
    mov     r8, r1
    mov     r9, r1
    mov     r12, r1
    sub     r2, r2, #32
.Lms_32:
    stmia   r3!, {r1, r4-r9, r12}
    subs    r2, r2, #32
    bhs     .Lms_32
    tst     r2, #16
    stmiane r3!, {r1, r4-r6}
    tst     r2, #8
    stmiane r3!, {r1, r4}
    tst     r2, #4
    strne   r1, [r3], #4
    ldmfd   sp!, {r4-r9}
    b       .Lms_tail21
.Lms_words:
    mov     r12, r1
    tst     r2, #16
    stmiane r3!, {r1, r12}
    stmiane r3!, {r1, r12}
    tst     r2, #8
    stmiane r3!, {r1, r12}
    tst     r2, #4
    strne   r1, [r3], #4
.Lms_tail21:
    tst     r2, #2
    strhne  r1, [r3], #2
    tst     r2, #1
    strbne  r1, [r3], #1
    bx      lr
.Lms_bytes:
    subs    r2, r2, #1
    strbhs  r1, [r3], #1
    bhi     .Lms_bytes
    bx      lr
    .size memset, . - memset

// void *memcpy(void *d, const void *s, size_t n)
arm_fn memcpy, .text.memcpy
    .globl __aeabi_memcpy
    .globl __aeabi_memcpy4
    .type __aeabi_memcpy, %function
    .type __aeabi_memcpy4, %function
__aeabi_memcpy:
__aeabi_memcpy4:
    mov     r3, r0
    cmp     r2, #8
    blo     .Lmc_bytes
    // align destination to 4 bytes
    tst     r3, #1
    ldrbne  r12, [r1], #1
    strbne  r12, [r3], #1
    subne   r2, r2, #1
    tst     r3, #2
    ldrbne  r12, [r1], #1
    strbne  r12, [r3], #1
    ldrbne  r12, [r1], #1
    strbne  r12, [r3], #1
    subne   r2, r2, #2
    ands    r12, r1, #3
    bne     .Lmc_unaligned
    // aligned: 32-byte ARM946E-S cache-line bursts
    cmp     r2, #32
    blo     .Lmc_words
    stmfd   sp!, {r4-r10}
    sub     r2, r2, #32
.Lmc_32:
    ldmia   r1!, {r4-r10, r12}
    stmia   r3!, {r4-r10, r12}
    subs    r2, r2, #32
    bhs     .Lmc_32
    tst     r2, #16
    ldmiane r1!, {r4-r7}
    stmiane r3!, {r4-r7}
    tst     r2, #8
    ldmiane r1!, {r4-r5}
    stmiane r3!, {r4-r5}
    tst     r2, #4
    ldrne   r4, [r1], #4
    strne   r4, [r3], #4
    ldmfd   sp!, {r4-r10}
    b       .Lmc_tail21
.Lmc_words:
    sub     r2, r2, #4
.Lmc_w4:
    ldr     r12, [r1], #4
    str     r12, [r3], #4
    subs    r2, r2, #4
    bhs     .Lmc_w4
.Lmc_tail21:
    tst     r2, #2
    ldrhne  r12, [r1], #2
    strhne  r12, [r3], #2
    tst     r2, #1
    ldrbne  r12, [r1], #1
    strbne  r12, [r3], #1
    bx      lr
    // misaligned source: aligned BE word reads spliced with barrel shifter, 4-word bursts
.Lmc_unaligned:
    stmfd   sp!, {r4-r9}
    bic     r1, r1, #3
    mov     r8, r12, lsl #3         // lsh = (src & 3) * 8
    rsb     r9, r8, #32             // rsh = 32 - lsh
    ldr     r4, [r1], #4
    cmp     r2, #16
    blo     .Lmc_u4
    sub     r2, r2, #16
.Lmc_u16:
    ldmia   r1!, {r5, r6, r7, r12}
    mov     r4, r4, lsl r8
    orr     r4, r4, r5, lsr r9
    mov     r5, r5, lsl r8
    orr     r5, r5, r6, lsr r9
    mov     r6, r6, lsl r8
    orr     r6, r6, r7, lsr r9
    mov     r7, r7, lsl r8
    orr     r7, r7, r12, lsr r9
    stmia   r3!, {r4, r5, r6, r7}
    mov     r4, r12
    subs    r2, r2, #16
    bhs     .Lmc_u16
    add     r2, r2, #16
.Lmc_u4:
    subs    r2, r2, #4
    blo     .Lmc_udone
.Lmc_u4_loop:
    ldr     r5, [r1], #4
    mov     r4, r4, lsl r8
    orr     r4, r4, r5, lsr r9
    str     r4, [r3], #4
    mov     r4, r5
    subs    r2, r2, #4
    bhs     .Lmc_u4_loop
.Lmc_udone:
    add     r2, r2, #4
    sub     r1, r1, r9, lsr #3      // rewind r1 to exact next unread source byte
    ldmfd   sp!, {r4-r9}
.Lmc_bytes:
    subs    r2, r2, #1
    ldrbhs  r12, [r1], #1
    strbhs  r12, [r3], #1
    bhi     .Lmc_bytes
    bx      lr
    .size memcpy, . - memcpy

// unsigned 32-bit divide/mod (ARMv5TE): r0 = n, r1 = d -> r0 = quot, r1 = rem
// clz + 4-bit unrolled restoring loop using single-cycle barrel shifts (3.75 insns/bit, zero stack)
arm_fn __aeabi_uidivmod, .text.__aeabi_uidivmod
    .globl __aeabi_uidiv
    .type __aeabi_uidiv, %function
__aeabi_uidiv:
    cmp     r1, #0
    beq     .Ldiv0
    cmp     r0, r1
    blo     .Lsmall
    clz     r2, r1
    clz     r3, r0
    sub     r3, r2, r3              // sh = clz(d) - clz(n) in 0..31
    mov     r1, r1, lsl r3          // aligned divisor, guaranteed no overflow
    mov     r2, #0
    subs    r3, r3, #3
    blt     .Ldiv_tail
.Ldiv_4:
    cmp     r0, r1
    subhs   r0, r0, r1
    adc     r2, r2, r2
    cmp     r0, r1, lsr #1
    subhs   r0, r0, r1, lsr #1
    adc     r2, r2, r2
    cmp     r0, r1, lsr #2
    subhs   r0, r0, r1, lsr #2
    adc     r2, r2, r2
    cmp     r0, r1, lsr #3
    subhs   r0, r0, r1, lsr #3
    adc     r2, r2, r2
    mov     r1, r1, lsr #4
    subs    r3, r3, #4
    bge     .Ldiv_4
.Ldiv_tail:
    adds    r3, r3, #4              // remaining bits in 0..3
    beq     .Ldiv_done
.Ldiv_1:
    cmp     r0, r1
    subhs   r0, r0, r1
    adc     r2, r2, r2
    mov     r1, r1, lsr #1
    subs    r3, r3, #1
    bne     .Ldiv_1
.Ldiv_done:
    mov     r1, r0
    mov     r0, r2
    bx      lr
.Ldiv0:
    mov     r0, #0
    bx      lr
.Lsmall:
    mov     r1, r0
    mov     r0, #0
    bx      lr
    .size __aeabi_uidivmod, . - __aeabi_uidivmod

// void shift_plane_right(uint8_t *base, uint32_t stride, uint32_t w, uint32_t h, uint32_t dx, uint8_t fill)
// shifts h rows of w bytes right by dx (aligned ldmdb/stmdb bursts or BE word splice) and fills left bar
arm_fn shift_plane_right, .lv_text.shift_plane_right
    stmfd   sp!, {r4-r11, lr}
    ldr     r10, [sp, #36]          // dx
    ldr     r11, [sp, #40]          // fill
    cmp     r3, #0
    cmpne   r10, #0
    ldmfdeq sp!, {r4-r11, pc}
    and     r11, r11, #0xFF
    orr     r11, r11, r11, lsl #8
    orr     r11, r11, r11, lsl #16
.Lspr_row:
    add     r4, r0, r2              // s = row + w
    add     r5, r4, r10             // d = row + w + dx
    mov     r6, r2                  // n = w
    cmp     r6, #8
    blo     .Lspr_bytes
    // align d down to 4 bytes
    tst     r5, #1
    ldrbne  r7, [r4, #-1]!
    strbne  r7, [r5, #-1]!
    subne   r6, r6, #1
    tst     r5, #2
    ldrbne  r7, [r4, #-1]!
    strbne  r7, [r5, #-1]!
    ldrbne  r7, [r4, #-1]!
    strbne  r7, [r5, #-1]!
    subne   r6, r6, #2
    ands    r12, r4, #3
    bne     .Lspr_unaligned
    // aligned backwards: 32-byte L1 cache-line bursts then 4-byte words
    cmp     r6, #32
    blo     .Lspr_a4
    stmfd   sp!, {r0-r3}
    sub     r6, r6, #32
.Lspr_a32:
    ldmdb   r4!, {r0-r3, r7-r9, lr}
    stmdb   r5!, {r0-r3, r7-r9, lr}
    subs    r6, r6, #32
    bhs     .Lspr_a32
    add     r6, r6, #32
    ldmfd   sp!, {r0-r3}
.Lspr_a4:
    subs    r6, r6, #4
    blo     .Lspr_a4_done
.Lspr_a4_loop:
    ldr     r7, [r4, #-4]!
    str     r7, [r5, #-4]!
    subs    r6, r6, #4
    bhs     .Lspr_a4_loop
.Lspr_a4_done:
    add     r6, r6, #4
    b       .Lspr_bytes
    // misaligned backwards BE word splice: works for dx = 6, 3, etc. (4:3, 1:1 chroma)
.Lspr_unaligned:
    bic     r4, r4, #3
    mov     r8, r12, lsl #3         // lsh = (s & 3) * 8
    rsb     r9, r8, #32             // rsh = 32 - lsh
    ldr     r7, [r4]
    subs    r6, r6, #4
    blo     .Lspr_udone
.Lspr_u4:
    ldr     lr, [r4, #-4]!
    mov     r7, r7, lsr r9
    orr     r7, r7, lr, lsl r8
    str     r7, [r5, #-4]!
    mov     r7, lr
    subs    r6, r6, #4
    bhs     .Lspr_u4
.Lspr_udone:
    add     r6, r6, #4
    add     r4, r4, r8, lsr #3      // restore exact next byte ptr
.Lspr_bytes:
    subs    r6, r6, #1
    ldrbhs  r7, [r4, #-1]!
    strbhs  r7, [r5, #-1]!
    bhi     .Lspr_bytes
    // fill left bar [row .. row + dx)
    mov     r4, r0
    mov     r6, r10
    tst     r4, #3
    bne     .Lspr_f1
    subs    r6, r6, #4
    blo     .Lspr_f4_done
.Lspr_f4:
    str     r11, [r4], #4
    subs    r6, r6, #4
    bhs     .Lspr_f4
.Lspr_f4_done:
    add     r6, r6, #4
.Lspr_f1:
    subs    r6, r6, #1
    strbhs  r11, [r4], #1
    bhi     .Lspr_f1
    add     r0, r0, r1
    subs    r3, r3, #1
    bne     .Lspr_row
    ldmfd   sp!, {r4-r11, pc}
    .size shift_plane_right, . - shift_plane_right
