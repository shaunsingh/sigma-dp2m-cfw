// shared ARM946E-S ITCM & literal-free constant macros

// materialize 32-bit compile-time constant w/ zero literal pool ($d) words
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

// exported zero-wait-state ITCM kernel w/ 8-byte SDRAM tail trampoline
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
