// crc32 (zlib) of the 64 KB @ r4 -> r4
.macro crc_bit
    lsr     #1, r0 ; bhs cb\@ ; eor r1, r0
cb\@:
.endm
crc_64k:
    ldi:32  #0xFFFFFFFF, r0
    ldi:32  #0xEDB88320, r1
    ldi:20  #0x10000, r2
cr_byte:
    ldub    @r4, r3 ; add #1, r4
    eor     r3, r0
    crc_bit
    crc_bit
    crc_bit
    crc_bit
    crc_bit
    crc_bit
    crc_bit
    crc_bit
    add2    #-1, r2
    bne     cr_byte
    ldi:32  #0xFFFFFFFF, r4 ; eor r0, r4
    ret
