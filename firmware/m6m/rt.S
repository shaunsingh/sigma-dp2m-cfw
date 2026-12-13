// ARM946E-S (ARMv5TE BE) freestanding runtime primitives:
// 32-byte cache-line burst memset/memcpy & clz uidivmod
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
    add     r2, r2, #32
    ldmfd   sp!, {r4-r9}
.Lms_words:
    subs    r2, r2, #4
    strhs   r1, [r3], #4
    bhs     .Lms_words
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
// Loads precede stores in each forward burst. Use a separate C name for
// overlapping moves toward lower addresses, which memcpy cannot promise.
arm_fn memcpy, .text.memcpy
    .globl memmove_forward
    .type memmove_forward, %function
    .globl __aeabi_memcpy
    .globl __aeabi_memcpy4
    .type __aeabi_memcpy, %function
    .type __aeabi_memcpy4, %function
memmove_forward:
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
    add     r2, r2, #32
    ldmfd   sp!, {r4-r10}
.Lmc_words:
    subs    r2, r2, #4
    ldrhs   r12, [r1], #4
    strhs   r12, [r3], #4
    bhs     .Lmc_words
.Lmc_tail21:
    tst     r2, #2
    ldrhne  r12, [r1], #2
    strhne  r12, [r3], #2
    tst     r2, #1
    ldrbne  r12, [r1], #1
    strbne  r12, [r3], #1
    bx      lr
    // misaligned source: aligned BE word reads spliced with barrel shifter
.Lmc_unaligned:
    stmfd   sp!, {r4-r9}
    bic     r1, r1, #3
    mov     r8, r12, lsl #3         // lsh = (src & 3) * 8
    rsb     r9, r8, #32             // rsh = 32 - lsh
    ldr     r4, [r1], #4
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
// clz + 1-bit restoring loop using single-cycle barrel shifts (zero stack)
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
    add     r3, r3, #1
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

