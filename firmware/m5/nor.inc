// 64 KB @ r4 -> NOR sector @ r5, r4 = SVC_*. from RAM & w/ interrupts off: the chip can't be read while it's busy
nor_sector:
    st      RP, @-r15
    st      r8, @-r15 ; st r9, @-r15 ; st r10, @-r15
    mov     r4, r8
    ldi:8   #2, r10                                 // tries
sn_try:
    // erase
    ldi:8   #SVC_ERASE, r9
    mov     r5, r2
sn_erase:
    ldi:8   #0x80, r3 ; call sn_cmd
    ldi:8   #0xAA, r1 ; sth r1, @r6
    ldi:8   #0x55, r1 ; sth r1, @r7
    ldi:8   #0x30, r1 ; sth r1, @r2
    ldi:20  #0xFFFF, r3
    call    sn_wait ; bne sn_again
    // the chip's last 64 KB (0x7F....) are 8 sectors
    ldi:20  #0x2000, r0 ; add r0, r2
    mov     r2, r0 ; lsr2 #16, r0
    ldi:8   #0x7F, r1 ; cmp r1, r0 ; beq sn_erase
    // program
    ldi:8   #SVC_PROGRAM, r9
    ldi:8   #0, r13
sn_prog:
    ldi:8   #0xA0, r3 ; call sn_cmd
    lduh    @(r13, r8), r3
    mov     r5, r2 ; add r13, r2
    sth     r3, @r2
    call    sn_wait ; bne sn_again
    add     #2, r13
    ldi:20  #0x10000, r0 ; cmp r0, r13 ; blo sn_prog
    // compare
    ldi:8   #SVC_VERIFY, r9
sn_same:
    add2    #-4, r13
    ld      @(r13, r8), r0 ; ld @(r13, r5), r1
    cmp     r0, r1 ; bne sn_again
    cmp     #0, r13 ; bne sn_same
    ldi:8   #SVC_OK, r9 ; bra sn_out
sn_again:
    add2    #-1, r10 ; bne sn_try
sn_out:
    mov     r9, r4
    ld      @r15+, r10 ; ld @r15+, r9 ; ld @r15+, r8
    ld      @r15+, RP
    ret

// SEC_KEY gets erased: a reset vector that still goes there -> stock's, any other stays. 64 looks, a cut may have left
// that bit undecided. NE: timeout
nor_leave_key:
    ldi:20  #RESET, r2
    ldi:8   #0x48, r12
    ldi:8   #SEC_KEY, r3
    ldi:8   #64, r1
nl_look:
    lduh    @r2, r0 ; cmp r3, r0 ; beq nor_vector
    add2    #-1, r1 ; bne nl_look
    ret

// r12.h -> reset vector. the other half first: a cut in the 1st install may have left bits in there that read as
// anything. NE: timeout
nor_vector:
    st      RP, @-r15
    st      r12, @-r15
    ldi:20  #RESET + 2, r2
    ldi:20  #0x2B88, r12 ; call nor_half
    ld      @r15+, r12
    bne     nv_out
    add2    #-2, r2
    call    nor_half
nv_out:
    ld      @r15+, RP
    ret

// r12.h -> @r2. NE: timeout
nor_half:
    st      RP, @-r15
    ldi:8   #0xA0, r3 ; call sn_cmd
    mov     r12, r3 ; sth r3, @r2
    call    sn_wait
    ld      @r15+, RP
    ret

// unlock & command r3. r6, r7 = unlock addresses
sn_cmd:
    ldi:20  #0x40AAA, r6 ; ldi:8 #0xAA, r1 ; sth r1, @r6
    ldi:20  #0x40554, r7 ; ldi:8 #0x55, r1 ; sth r1, @r7
    sth     r3, @r6
    ret

// until @r2 reads r3: a busy chip shows DQ7 inverted. NE: timeout (~10 s), back to reading the array
sn_wait:
    ldi:32  #0x04000000, r12
sw_loop:
    lduh    @r2, r0
    cmp     r3, r0 ; beq sw_ret
    add2    #-1, r12 ; bne sw_loop
    ldi:8   #0xF0, r0 ; sth r0, @r2
    cmp     #1, r12
sw_ret:
    ret
