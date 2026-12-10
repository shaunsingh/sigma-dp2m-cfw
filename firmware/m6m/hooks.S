// register-exact trampolines for stock call sites; everything else lives in C
#include "model.h"
#include "catalog.h"
    .syntax unified
    .thumb

.macro hook kind, site, target, expect
    .pushsection .dp2m.hooks, "a", %progbits
    .word \kind, \site, \target, \expect
    .popsection
.endm
.equ HOOK_CALL, 1
.equ HOOK_BL, 2
.equ HOOK_WORD, 3
.equ HOOK_HALF, 4
.equ HOOK_ARM_CALL, 5

.macro fn name
    .section .text.\name, "ax", %progbits
    .globl \name
    .type \name, %function
    .thumb_func
\name:
.endm

// svc #5 idle stub (SVC mode, CPSR.I=1): drain write buffer and gate ARM946E-S GCLK until IRQ
    .section .text.m6m_idle_wfi, "ax", %progbits
    .arm
    .balign 4
    .globl m6m_idle_wfi
    .type m6m_idle_wfi, %function
m6m_idle_wfi:
    mov  r0, #0
    mcr  p15, 0, r0, c7, c10, 4
    mcr  p15, 0, r0, c7, c0, 4
    bx   lr
    .thumb
    hook HOOK_ARM_CALL, M_IDLE_WFI_SITE, m6m_idle_wfi, M_IDLE_WFI_OLD

// cold-boot ITCM loader & payload .bss zeroer: runs once right after __scatterload
// before stock_mpu_init enables caches & MPU (Region 1 AP patched 5 -> 6: Priv+User RO/Exec)
    .section .code_text.dp2m_itcm_boot, "ax", %progbits
    .thumb
    .thumb_func
    .globl dp2m_itcm_boot
    .type dp2m_itcm_boot, %function
dp2m_itcm_boot:
    ldr  r0, =__itcm_vma
    ldr  r1, =__itcm_lma
    ldr  r2, =__itcm_end
1:  cmp  r0, r2
    bhs  2f
    ldmia r1!, {r3}
    stmia r0!, {r3}
    b    1b
2:  push {r4, r5}
    ldr  r0, =__bss_start
    ldr  r1, =__bss_end
    movs r2, #0
    movs r3, #0
    movs r4, #0
    movs r5, #0
3:  cmp  r0, r1
    bhs  4f
    stmia r0!, {r2, r3, r4, r5}
    b    3b
4:  pop  {r4, r5}
    ldr  r3, =stock_mpu_init
    bx   r3
    .ltorg
    .size dp2m_itcm_boot, . - dp2m_itcm_boot
    hook HOOK_CALL, M_MPU_INIT_CALL, dp2m_itcm_boot, M_MPU_INIT_OLD
    hook HOOK_WORD, M_MPU_R1_IAP_SITE, 0xE3800060, 0xE3800050
    hook HOOK_WORD, M_MPU_R1_DAP_SITE, 0xE3800060, 0xE3800050

// stub for retired factory screen vtable slots
fn dp2m_ret0
    movs r0, #0
    bx   lr

// iso 1-EV clamp: movs r1,r0; push {lr}; movs r0,#5 -> push {lr}; bl; ISO 50 (1) passes through
fn iso50_clamp_1
    cmp  r0, #1
    bne  1f
    pop  {pc}
1:  movs r1, r0
    movs r0, #5
    bx   lr
    hook HOOK_HALF, M_ISO50_CLAMP1_HALF, 0xB500, 0x0001
    hook HOOK_BL, M_ISO50_CLAMP1_BL, iso50_clamp_1, 0xB5002005

// next 1-EV step up when bumping upper limit: stock default returns r1 (1); map 1 -> 5 (ISO 200)
fn iso50_clamp_2
    cmp  r0, #1
    bne  1f
    movs r0, #5
    pop  {pc}
1:  movs r1, r0
    movs r0, #5
    bx   lr
    hook HOOK_HALF, M_ISO50_CLAMP2_HALF, 0xB500, 0x0001
    hook HOOK_BL, M_ISO50_CLAMP2_BL, iso50_clamp_2, 0xB5002005

// auto-ISO lower limit 50 (Sv 4.0 = 0x40000):
// - clamp initial Auto-ISO Sv to [min_sv, max_sv] around 4.0 (identical to stock for min >= ISO 100)
// - sv_to_iso_idx scans from index 1 (ISO 50) instead of 2 (ISO 100)
// - ae_commit_solved_iso map table[1] = 1 (stock has 2, clamping ISO 50 -> 100)
// - up-loops (A/S/P1/P2): adds r4,r4,r6; adds r5,r5,r6; jump 4.0 -> 5.0 by 1.0 EV so 1/3-EV never lands on 64/80
fn autoiso_sv_step
    movs r2, #4
    lsls r2, r2, #16
    movs r3, r6
    cmp  r5, r2
    bne  1f
    lsrs r3, r2, #2
1:  adds r4, r4, r3
    adds r5, r5, r3
    bx   lr
    hook HOOK_HALF, M_AE_CLAMP_INIT, 0x2104, 0x2105
    hook HOOK_HALF, M_AE_SV_SCAN, 0x2001, 0x2002
    hook HOOK_HALF, M_AE_COMMIT_ISO, 0x0501, 0x0502
    hook HOOK_BL, M_AUTOISO_SV_A, autoiso_sv_step, 0x19A419AD
    hook HOOK_BL, M_AUTOISO_SV_S, autoiso_sv_step, 0x19A419AD
    hook HOOK_BL, M_AUTOISO_SV_P1, autoiso_sv_step, 0x19A419AD
    hook HOOK_BL, M_AUTOISO_SV_P2, autoiso_sv_step, 0x19A419AD


// UI string lookup after push {r4-r6,lr} (SP 8B-aligned): r0 sid, r1 lang
fn str_hook
    push {r0, r1, r2, lr}
    bl   dp2m_str
    cmp  r0, #0
    bne  1f
    pop  {r0, r1, r2, r3}
    mov  lr, r3
    movs r5, r0
    movs r4, r5
    bx   lr
1:  add  sp, #16
    pop  {r4, r5, r6, pc}
    hook HOOK_BL, M_STR_HOOK_SITE, str_hook, 0x0005002C

// Get_Menu_Table after push {r4,lr}; miss path leaves cmp r0,#M_MENU_SPLIT_ID flags for stock bgt
fn menu_hook
    push {r0, r1, r2, lr}
    bl   menu_lookup
    cmp  r0, #0
    beq  1f
    add  sp, #16
    pop  {r4, pc}
1:  pop  {r0, r1, r2, r3}
    mov  lr, r3
    cmp  r0, #M_MENU_SPLIT_ID
    beq  2f
    bx   lr
2:  ldr  r3, =stock_get_menu_6b
    bx   r3
    .ltorg
    hook HOOK_BL, M_MENU_HOOK_SITE, menu_hook, M_MENU_HOOK_EXPECT

// capture IPC cmd 0x20: r4 cmd, meta at caller sp+0x14, cmd[0x0C] staging slot at caller sp+0x04, live r1 = 1.0f
fn ipc_hook
    push {r1, r2, r3, lr}
    ldr  r1, [sp, #0x24]
    add  r2, sp, #0x14
    movs r0, r4
    bl   ipc_pack
    movs r0, #0
    pop  {r1, r2, r3, pc}
    hook HOOK_BL, M_IPC_HOOK_SITE, ipc_hook, 0x20007160
    hook HOOK_HALF, M_IPC_HOOK_HALF, 0x46C0, 0x71A0

// capture IPC cmd[0x23]: pack NV_CM_EFFECT (0..10) into [7:4] & HDF (0..3 from NV_EXTRA_FX) into [2:1]
// stock: cmp r0,#0; beq +0; movs r0,#1; strb r0,[r6,#3]; r1 is dead after this site
fn ipc_fx23_hook
    cmp  r0, #0
    beq  1f
    movs r0, #1
1:  ldr  r1, =M_NV_BLOCK + 0x10
    ldrb r1, [r1]
    cmp  r1, #10
    bls  2f
    movs r1, #0
2:  lsls r1, r1, #4
    orrs r0, r1
    ldr  r1, =M_NV_BLOCK + 0x13
    ldrb r1, [r1]
    lsls r1, r1, #25
    lsrs r1, r1, #25
    cmp  r1, #0x73
    bhi  3f
    push {r2}
    lsls r2, r1, #27
    lsrs r2, r2, #29
    cmp  r2, #4
    pop  {r2}
    bhi  3f
    lsls r1, r1, #30
    lsrs r1, r1, #29
    orrs r0, r1
3:  bx   lr
    .ltorg
    hook HOOK_BL, M_IPC_FX23_SITE, ipc_fx23_hook, 0x2800D000
    hook HOOK_HALF, M_IPC_FX23_SITE + 4, 0x46C0, 0x2001

// extend IPC cmd 0x20 UART TX payload 0x2E -> 0x35 (+3 B quartz/vig/dist at 0x2E..0x30, +4 B M5 HW IQ at 0x31..0x34; checksum @ sp+0x37)
// shift RX reply buffer sp+0x34 -> sp+0x38 (0xAA0D -> 0xAA0E) and status byte [r3,#0x14] -> [r3,#0x18] (0x7D18 -> 0x7E18)
    hook HOOK_HALF, M_IPC_CMD20_LEN,       0x2035, 0x202E
    hook HOOK_HALF, M_IPC_CMD20_CSUM,      0x2137, 0x2130
    hook HOOK_HALF, M_IPC_CMD20_ST,        0x75D8, 0x7418
    hook HOOK_HALF, M_IPC_CMD20_TX,        0x2138, 0x2131
    hook HOOK_HALF, M_IPC_CMD20_TX + 2,    0xAA0E, 0xAA0D
    hook HOOK_HALF, M_IPC_CMD20_TX + 0x10, 0x7E18, 0x7D18

// maker note color mode switch (blx __ARM_common_switch8, r3 = cm, table at lr): films skip the
// stock switch, whose default writes "Standard", unless X3F Compatibility Mode is active in x3f_save
fn mn_cm_hook
    cmp  r3, #9
    bhs  1f
2:  ldr  r2, =M_MN_CM_SWITCH8
    bx   r2
1:  ldr  r2, =x3f_compat_active
    ldr  r2, [r2]
    ldr  r0, =X3F_COMPAT_MAGIC
    cmp  r2, r0
    beq  2b
    movs r0, r3
    ldr  r1, [sp, #0x44]
    ldr  r2, [sp, #0x40]
    bl   mn_film
    ldr  r0, =M_MN_CM_TAIL
    bx   r0
    .ltorg
    hook HOOK_BL, M_MN_CM_SITE, mn_cm_hook, M_MN_CM_EXPECT

// playback maker note parsers, at the store all color mode cases share; 0 = no stock name matched
.macro pb_cm name, site, str, rec, ld, expect
fn \name
    cmp  r0, #0
    bne  1f
    push {r1, lr}
    movs r0, \str
    bl   pb_film_cm
    pop  {r1, r2}
    mov  lr, r2
1:  strb r0, [\rec, #0x17]
    ldr  r0, [sp, #\ld]
    bx   lr
    hook HOOK_BL, \site, \name, \expect
.endm
    pb_cm pb_cm_jpg, M_PB_CM_JPG_SITE, r7, r4, 0x48, 0x75E09812
    pb_cm pb_cm_x3f, M_PB_CM_X3F_SITE, r6, r5, 0xE4, 0x75E89839

// LV YCC capture after push {r4-r7,lr}: replaces ldr r5,=lit; movs r7,r0
fn lv_ycap_hook
    movs r7, r0
    ldr  r3, =lv_planes
    ldr  r2, [r0, #0]
    str  r2, [r3, #0]
    ldr  r2, [r0, #4]
    str  r2, [r3, #4]
    ldr  r2, [r0, #8]
    str  r2, [r3, #8]
    ldr  r2, [r3, #12]
    adds r2, #1
    str  r2, [r3, #12]
    ldr  r5, =M_LV_YCAP_LIT
    bx   lr
    .ltorg
    hook HOOK_BL, M_LV_YCAP_SITE, lv_ycap_hook, 0x4D730007

// Get_Bkt_EV_Q16 after push {r4-r6,lr}; orders 4/6/7 are 5-shot:
//   4: [0,+2,+1,-1,-2]  6: [+2,+1,0,-1,-2]  7: [-2,-1,0,+1,+2]  (x step q16)
fn bkt5_hook
    movs r5, r0
    mov  r6, lr
    bl   stock_get_bkt_ord
    cmp  r0, #4
    bhs  1f
    movs r4, #0
    bx   r6
1:  ldr  r1, =M_BKT_STEP_IDX
    ldrh r1, [r1]
    lsls r1, r1, #2
    ldr  r2, =M_BKT_STEP_TBL
    ldr  r2, [r2, r1]
    movs r3, #0
    cmp  r5, #4
    bhi  5f
    cmp  r0, #6
    beq  3f
    cmp  r0, #7
    beq  4f
    cmp  r0, #4
    bne  5f
    cmp  r5, #0
    beq  5f
    movs r3, #3
    cmp  r5, #2
    ble  2f
    movs r3, #2
2:  subs r3, r3, r5
    b    6f
3:  movs r3, #2
    subs r3, r3, r5
    b    6f
4:  subs r3, r5, #2
6:  muls r3, r2
5:  movs r0, r3
    pop  {r4, r5, r6, pc}
    .ltorg
    hook HOOK_BL, M_BKT5_SITE, bkt5_hook, 0x00052400

// auto-ISO min shutter: A mode (1/32s DP1M, 1/50.8s DP2M, 1/80.6s DP3M) and P mode
fn autoiso_a_hook
    ldr  r2, =(M_NV_BLOCK + 7)
    ldrb r2, [r2]
    cmp  r2, #6
    bls  1f
    movs r2, #0
1:  lsls r2, r2, #2
    ldr  r3, =dp2m_tv_min_q16
    ldr  r0, [r3, r2]
    mov  r2, lr
    adds r2, #M_AUTOISO_A_SKIP
    bx   r2
    .ltorg
    hook HOOK_BL, M_AUTOISO_A_SITE, autoiso_a_hook, M_AUTOISO_A_EXPECT

fn autoiso_p_hook
    ldr  r2, =(M_NV_BLOCK + 7)
    ldrb r2, [r2]
    subs r2, #1
    cmp  r2, #5
    bhi  1f
    lsls r2, r2, #2
    ldr  r3, =dp2m_tv_min_q16 + 4
    ldr  r0, [r3, r2]
    movs r2, #3
    lsls r2, r2, #16
    adds r0, r0, r2
#if M_AUTOISO_P_SUBS
    subs r0, r0, r6
#endif
    bx   lr
1:
#if M_AUTOISO_P_SUBS
    ldr  r0, =M_AUTOISO_P_DEFAULT
    subs r0, r0, r6
#else
    movs r0, #9
    lsls r0, r0, #16
#endif
    bx   lr
    .ltorg
    hook HOOK_BL, M_AUTOISO_P1_SITE, autoiso_p_hook, M_AUTOISO_P1_EXPECT
    hook HOOK_BL, M_AUTOISO_P2_SITE, autoiso_p_hook, M_AUTOISO_P2_EXPECT

// icon lookup after push {r4-r6,lr}: ids >= 0x400 are dp2m label icons
fn icon_hook
    lsrs r1, r0, #10
    bne  1f
    movs r4, r0
    movs r2, #0xFF
    bx   lr
1:  bl   label_icon
    pop  {r4, r5, r6, pc}
    hook HOOK_BL, M_ICON_HOOK_SITE, icon_hook, 0x000422FF

// QS strip: route any >8-row icon menu (ISO, Colour Mode, Grid, Paper, Expo, LUT) to the 8-tile scroll strip
fn qs_strip_hook
    ldrh r1, [r0, #0x0A]
    ldr  r0, [r0, #0x14]
    cmp  r6, #8
    bls  1f
    cmp  r1, #0
    beq  1f
    movs r1, r0
    bx   lr
1:  mvns r1, r0
    bx   lr
    hook HOOK_BL, M_QS_STRIP_SITE, qs_strip_hook, 0x49F36940

// QS scroll call: ISO and Colour Mode share QS_STATE+6, clamp foreign scroll before 8-tile loop
fn qs_scroll_clamp
    cmp  r1, #8
    bhs  1f
    movs r2, #0
    b    2f
1:  movs r3, r1
    subs r3, #8
    cmp  r2, r3
    bls  2f
    movs r2, r3
2:  ldr  r3, =M_QS_SCROLL_TARGET
    bx   r3
    .ltorg
    hook HOOK_BL, M_QS_SCROLL_SITE, qs_scroll_clamp, 0xF7FFFF0C

// QS strip selection call: clamp no-match (n) to n-1 so the 8-tile loop stays in bounds
fn qs_sel_clamp
    push {r1, r2, r3, r4, r5, lr}
    movs r4, r0
    ldr  r3, =M_QS_ROW_COUNT_FN
    blx  r3
    movs r5, r0
    movs r0, r4
    ldr  r3, =M_QS_SEL_FN
    blx  r3
    cmp  r0, r5
    blt  1f
    subs r0, r5, #1
    bge  1f
    movs r0, #0
1:  pop  {r1, r2, r3, r4, r5, pc}
    .ltorg
    hook HOOK_BL, M_QS_SEL_SITE, qs_sel_clamp, M_QS_SEL_EXPECT

// boot MPU init: enable I-cache + Priv/User exec on Region 2 (SDRAM)
    hook HOOK_WORD, M_MPU_ICACHE_SITE, 0xE3A0000C, 0xE3A00008
    hook HOOK_WORD, M_MPU_EXEC_SITE, 0xE3800C06, 0xE3800000

// SW28 change scan: report busy while SCREEN_DOOM (0x21) is active; poll AEL custom on LV (0x15) and QS idle on QS (0x1A)
fn sw28_guard_hook
    push {r4, lr}
    bl   stock_ui_screen_id
    cmp  r0, #0x21
    bne  1f
    movs r0, #1
    pop  {r4, pc}
1:  cmp  r0, #0x15
    bne  2f
    bl   fbrk_on_lv
    bl   ael_idle_poll
    b    3f
2:  movs r4, r0
    bl   ael_leave_lv
    bl   fbrk_leave_lv
    cmp  r4, #0x19
    bne  4f
    bl   cached_dfs_invalidate
4:  cmp  r4, #0x1A
    bne  3f
    bl   qs_idle_poll
3:  bl   stock_busy_check
    pop  {r4, pc}
    hook HOOK_CALL, M_SW28_GUARD_SITE, sw28_guard_hook, M_SW28_GUARD_OLD

// LV exposure-comp OSD: map extended index 0..30 (-5.0..+5.0 EV), keeping stock M-mode warnings
fn ev_osd_str_hook
    movs r0, r5
    sub  sp, #8
    mov  r1, sp
    bl   ev_osd_str
    movs r5, r0
    ldr  r1, [sp, #0]
    add  sp, #8
    cmp  r1, #0
    bne  1f
    ldr  r0, =M_EV_OSD_WARN_RET
    bx   r0
1:  movs r0, #1
    lsls r0, r0, #16
    ldr  r1, =M_EV_OSD_OK_RET
    bx   r1
    .ltorg
    hook HOOK_BL, M_EV_OSD_SITE, ev_osd_str_hook, 0x499D3180

// exposure mode setter tail: r4 old, r5 new, r6 = &shadow; stock pushed {r4-r6,lr}
fn expo_switch_hook
    movs r0, r4
    movs r1, r5
    bl   expo_switch
    strb r5, [r6]
    pop  {r4, r5, r6, pc}
    hook HOOK_BL, M_EXPO_SWITCH_SITE, expo_switch_hook, 0x1F2BF003

// program resolver after push {lr}: r3 = mode; map F1/F2 (9/10) onto the C1..C3 case
fn program_hook
    movs r0, #3
    movs r2, r3
    subs r3, #9
    cmp  r3, #1
    bls  1f
    movs r3, r2
    bx   lr
1:  movs r3, #5
    bx   lr
    hook HOOK_BL, M_PROGRAM_HOOK_SITE, program_hook, 0x2003001A

// playback OK Shortcut default (NV_DEFAULTS + 0x101): 0x00 Off -> 0x06 Magnify (1-click 10x toggle)
    hook HOOK_HALF, M_NV_DEFAULTS + 0x100, 0x0006, 0x0000

// Thumb -> ARM wrapper: stock_lens_dist_mm_f64 (double r0:r1) -> stock_d2i (int32 r0), zero libgcc
    .section .focus.text.focus_dist_mm, "ax", %progbits
    .balign 4
    .globl focus_dist_mm
    .type focus_dist_mm, %function
    .thumb_func
focus_dist_mm:
    push {r4, lr}
    bl   stock_lens_dist_mm_f64
    ldr  r3, =stock_d2i
    blx  r3
    pop  {r4, pc}
    .ltorg

// Thumb -> ARM wrapper: stock_i2d (int32 r0 -> double r0:r1) -> stock_lens_dist_to_pulse (int16 r0), zero libgcc
    .section .focus.text.focus_mm_to_pulse, "ax", %progbits
    .balign 4
    .globl focus_mm_to_pulse
    .type focus_mm_to_pulse, %function
    .thumb_func
focus_mm_to_pulse:
    push {r4, lr}
    ldr  r3, =stock_i2d
    blx  r3
    bl   stock_lens_dist_to_pulse
    pop  {r4, pc}
    .ltorg

#ifdef M_AF_LIMIT_UNLOCK
// stock get_af_near_limit / get_af_far_limit enter with push {lr} (SP % 8 == 4): realign to 8 B before C
    .section .applet.text.af_near_limit_hook, "ax", %progbits
    .balign 2
    .globl af_near_limit_hook
    .type af_near_limit_hook, %function
    .thumb_func
af_near_limit_hook:
    push {lr}
    bl   af_near_limit_impl
    pop  {pc}
    hook HOOK_CALL, M_AF_NEAR_HOOK, af_near_limit_hook, M_AF_FOCUS_EXPECT
    hook HOOK_HALF, M_AF_NEAR_HOOK + 4, 0xBD00, 0x2801

    .section .applet.text.af_far_limit_hook, "ax", %progbits
    .balign 2
    .globl af_far_limit_hook
    .type af_far_limit_hook, %function
    .thumb_func
af_far_limit_hook:
    push {lr}
    bl   af_far_limit_impl
    pop  {pc}
    hook HOOK_CALL, M_AF_FAR_HOOK, af_far_limit_hook, M_AF_FOCUS_EXPECT
    hook HOOK_HALF, M_AF_FAR_HOOK + 4, 0xBD00, 0x0008
#endif

// usb msc-bot: hide ep3 interrupt descriptor, zero bulk-in bInterval,
// guard unsupported-opcode Bulk IN stall on Hn/Ho (BOT 6.7.1), & accept no-data ALLOW on 0x1E
fn usb_scsi_default_hook
    ldr  r3, [sp, #4]          // cbw pointer from caller stack frame
    push {r4, lr}
    movs r4, r1                // lun
    ldr  r0, [r2, #0]          // *residue (dCBWDataTransferLength)
    cmp  r0, #0
    beq  1f                    // Hn (zero data): do not stall Bulk IN
    ldrb r0, [r3, #0x0C]       // cbw->bmCBWFlags (bit 7 = Data-IN)
    lsls r0, r0, #24
    bpl  1f                    // Ho (Data-OUT): caller stalls Bulk OUT
    movs r0, #5                // Hi (Data-IN): stall EP 5 (Bulk IN)
    bl   stock_usb_stall_ep
1:  movs r0, r4                // lun
    movs r1, #5                // ILLEGAL REQUEST
    movs r2, #0x20             // INVALID COMMAND OPERATION CODE
    movs r3, #0
    bl   stock_usb_set_sense
    movs r0, #1                // Command Failed
    pop  {r4, pc}
    hook HOOK_HALF, M_USB_MSC_CFG_LEN, 0x2000, 0x2700
    hook HOOK_HALF, M_USB_MSC_OTH_LEN, 0x2000, 0x2700
    hook HOOK_HALF, M_USB_MSC_NEP, 0x0208, 0x0308
    hook HOOK_HALF, M_USB_MSC_FSIN_INT, 0x0000, 0x0A00
    hook HOOK_HALF, M_USB_MSC_HSIN_INT, 0x0000, 0x0A00
    hook HOOK_CALL, M_USB_SCSI_DEF_BL, usb_scsi_default_hook, M_USB_SCSI_DEF_FN

fn usb_scsi_prevent_hook
    ldr  r3, [r2, #0]          // *residue
    cmp  r3, #0
    bne  1f
    ldrb r3, [r0, #4]          // CDB[4] PREVENT bits [1:0]
    lsls r3, r3, #30
    bne  1f
    push {r4, lr}              // keep SP 8-byte aligned across call
    movs r0, r1                // lun
    movs r1, #0                // NO SENSE (matches stock 0x00 / 0x1B)
    movs r2, #0
    movs r3, #0
    bl   stock_usb_set_sense
    movs r0, #0                // valid no-data ALLOW -> GOOD
    pop  {r4, pc}
1:  ldr  r3, =stock_usb_scsi_prev
    bx   r3
    .ltorg
    hook HOOK_WORD, M_USB_SCSI_PREV_VT, usb_scsi_prevent_hook, M_USB_SCSI_PREV_FN
    hook HOOK_WORD, M_USB_SCSI_PREV_VT + 0x30, usb_scsi_prevent_hook, M_USB_SCSI_PREV_FN
    hook HOOK_WORD, M_USB_SCSI_PREV_VT + 0x60, usb_scsi_prevent_hook, M_USB_SCSI_PREV_FN
    hook HOOK_WORD, M_USB_SCSI_PREV_VT + 0x90, usb_scsi_prevent_hook, M_USB_SCSI_PREV_FN

// usb ptp (ios native transfer): zero illegal bulk bInterval, route NVRAM USB mode to pure PTP class 3,
// handle Still Image EP0 class requests (0x67/0x66/0x64), reset PTP on bus reset/disconnect for class 3,
// native DCF folder hierarchy (DCIM -> DCF folders -> files) in GetNumObjects/GetObjectHandles/GetObjectInfo,
// 64 KiB GetPartialObject chunks (matching GetObject), clean DeviceInfo & 64-bit StorageInfo
    hook HOOK_HALF, M_USB_PTP_FSIN_INT, 0x0000, 0x1E00
    hook HOOK_HALF, M_USB_PTP_FSOUT_INT, 0x0000, 0x1E00
    hook HOOK_HALF, M_USB_PTP_HSIN_INT, 0x0000, 0x0A00
    hook HOOK_CALL, M_USB_MODE_BL, usb_mode_hook, M_USB_MODE_FN
    hook HOOK_HALF, M_USB_MODE1_ARG, 0x2000, 0x2001
    hook HOOK_CALL, M_USB_EP0_CLS_BL0, usb_ep0_class_req_hook, M_USB_EP0_CLS_FN
    hook HOOK_CALL, M_USB_EP0_CLS_BL1, usb_ep0_class_req_hook, M_USB_EP0_CLS_FN
    hook HOOK_CALL, M_USB_EP0_CLS_BL2, usb_ep0_class_req_hook, M_USB_EP0_CLS_FN
    hook HOOK_BL, M_USB_RST_PTP_CHK, usb_ptp_reset_hook, 0x2802D1C8
    hook HOOK_HALF, M_USB_RST_PTP_CHK + 4, 0xE7C7, 0x2000
    hook HOOK_BL, M_USB_DISC_PTP_CHK, usb_ptp_reset_hook, 0x2802D1FC
    hook HOOK_HALF, M_USB_DISC_PTP_CHK + 4, 0xBD10, 0x2000
    hook HOOK_CALL, M_USB_PTP_GNO_BL, ptp_get_num_objects_hook, M_USB_PTP_GNO_FN
    hook HOOK_CALL, M_USB_PTP_GOH_BL, ptp_get_object_handles_hook, M_USB_PTP_GOH_FN
    hook HOOK_CALL, M_USB_PTP_GOI_BL, ptp_get_object_info_hook, M_USB_PTP_GOI_FN
    hook HOOK_CALL, M_USB_PTP_GOI_SEND_BL, ptp_send_object_info_hook, M_USB_PTP_SEND_DATA_FN
    hook HOOK_CALL, M_USB_PTP_GPO_FIRST_BL, ptp_gpo_first_chunk_hook, M_USB_PTP_CHUNK_FN
    hook HOOK_HALF, M_USB_PTP_GPO_CHUNK_SH, 0x043F, 0x02BF
    hook HOOK_CALL, M_USB_PTP_GDI_BL, ptp_get_devinfo_hook, M_USB_PTP_GDI_FN
    hook HOOK_CALL, M_USB_PTP_GSI_BL, ptp_get_storage_info_hook, M_USB_PTP_GSI_FN
    hook HOOK_CALL, M_USB_PTP_DEF_BL, ptp_default_hook, M_USB_PTP_DEF_FN
#if DP2M_EOS_TETHER
    // EOS mode: widen vendor opcode gate (0x9500..0x95FF -> 0x9000..0x9FFF), keep LV/sensor alive, track saved JPEGs
    hook HOOK_CALL, M_USB_PTP_GO_BL, ptp_get_object_hook, M_USB_PTP_GO_FN
    hook HOOK_CALL, M_USB_PTP_GPO_BL, ptp_get_partial_object_hook, M_USB_PTP_GPO_FN
    hook HOOK_HALF, M_USB_PTP_OP_GATE + 0, 0x0B08, 0x2095
    hook HOOK_HALF, M_USB_PTP_OP_GATE + 2, 0x46C0, 0x0200
    hook HOOK_HALF, M_USB_PTP_OP_GATE + 4, 0x46C0, 0x1A08
    hook HOOK_HALF, M_USB_PTP_OP_GATE + 6, 0x2809, 0x28FF
    hook HOOK_HALF, M_USB_PTP_OP_GATE + 8, 0xD003, 0xD903
    hook HOOK_CALL, M_USB_MODE_BL_UI, usb_mode_get_hook, M_USB_MODE_FN
    hook HOOK_CALL, M_USB_MODE_BL_RLS, usb_mode_get_hook, M_USB_MODE_FN
    hook HOOK_CALL, M_USB_MODE_BL_S1, usb_mode_get_hook, M_USB_MODE_FN
    hook HOOK_CALL, M_USB_ATTACH_BANNER_BL, usb_attach_banner_hook, M_USB_ALERT_SET_FN
    hook HOOK_CALL, M_USB_LV_HUD_CONN_BL, usb_lv_conn_hook, M_USB_CONN_FN
    hook HOOK_CALL, M_USB_LV_RESUME_CONN_BL, usb_lv_conn_hook, M_USB_CONN_FN
    hook HOOK_CALL, M_JPG_CREATE_BL, eos_jpg_create_hook, M_MDF_CREATE_FN
#endif

// unified 2-pin USB/AV cable debouncer & VBUS latch: prevents false TV-out (OSD0 corruption) on USB plug-in/dip
// and prevents unthrottled MWUSB VBUS polling loop from aborting transfers on transient VBUS glitches
    hook HOOK_CALL, M_USB_CABLE_BL, usb_cable_hook, M_USB_CABLE_FN
    hook HOOK_CALL, M_AV_CABLE_BL, av_cable_hook, M_AV_CABLE_FN
    hook HOOK_CALL, M_USB_VBUS_BL0, usb_vbus_hook, M_USB_VBUS_FN
    hook HOOK_CALL, M_USB_VBUS_BL1, usb_vbus_hook, M_USB_VBUS_FN
    hook HOOK_CALL, M_USB_VBUS_BL2, usb_vbus_hook, M_USB_VBUS_FN

// fast F_USB20 packet-RAM FIFO TX/RX: replaces 23-insn/word stock PIO byte-pack + helper BL loops
// keeps identical 32-bit word MMIO accesses for 0..(len&~3) and 8-bit tail for len&3
    .section .x3f_text.usb_fifo_tx_fast, "ax", %progbits
    .balign 4
    .globl usb_fifo_tx_fast
    .type usb_fifo_tx_fast, %function
    .thumb_func
usb_fifo_tx_fast:
    push {r4, r5, r6, lr}
    lsls r2, r2, #16
    lsrs r2, r2, #16
    ldr  r3, =0x84008000
    adds r0, r0, r3
    lsls r3, r1, #30
    bne  .Ltx_u4
.Ltx_a16:
    cmp  r2, #16
    blo  .Ltx_a4
    ldmia r1!, {r3, r4, r5, r6}
    str  r3, [r0, #0]
    str  r4, [r0, #4]
    str  r5, [r0, #8]
    str  r6, [r0, #12]
    adds r0, #16
    subs r2, #16
    b    .Ltx_a16
.Ltx_a4:
    cmp  r2, #4
    blo  .Ltx_b
    ldr  r3, [r1]
    str  r3, [r0]
    adds r1, #4
    adds r0, #4
    subs r2, #4
    b    .Ltx_a4
.Ltx_u4:
    cmp  r2, #4
    blo  .Ltx_b
    ldrb r3, [r1, #0]
    ldrb r4, [r1, #1]
    lsls r3, #8
    orrs r3, r4
    ldrb r4, [r1, #2]
    lsls r3, #8
    orrs r3, r4
    ldrb r4, [r1, #3]
    lsls r3, #8
    orrs r3, r4
    str  r3, [r0]
    adds r1, #4
    adds r0, #4
    subs r2, #4
    b    .Ltx_u4
.Ltx_b:
    cmp  r2, #0
    beq  .Ltx_done
    ldrb r3, [r1]
    strb r3, [r0]
    adds r1, #1
    adds r0, #1
    subs r2, #1
    b    .Ltx_b
.Ltx_done:
    pop  {r4, r5, r6, pc}
    .ltorg
    .size usb_fifo_tx_fast, . - usb_fifo_tx_fast
    hook HOOK_CALL, M_USB_FIFO_TX1, usb_fifo_tx_fast, M_USB_FIFO_TX
    hook HOOK_CALL, M_USB_FIFO_TX2, usb_fifo_tx_fast, M_USB_FIFO_TX
    hook HOOK_CALL, M_USB_FIFO_TX3, usb_fifo_tx_fast, M_USB_FIFO_TX

    .section .x3f_text.usb_fifo_rx_fast, "ax", %progbits
    .balign 4
    .globl usb_fifo_rx_fast
    .type usb_fifo_rx_fast, %function
    .thumb_func
usb_fifo_rx_fast:
    push {r4, r5, r6, lr}
    lsls r2, r2, #16
    lsrs r2, r2, #16
    ldr  r3, =0x84008000
    adds r0, r0, r3
    lsls r3, r1, #30
    bne  .Lrx_u4
.Lrx_a16:
    cmp  r2, #16
    blo  .Lrx_a4
    ldr  r3, [r0, #0]
    ldr  r4, [r0, #4]
    ldr  r5, [r0, #8]
    ldr  r6, [r0, #12]
    stmia r1!, {r3, r4, r5, r6}
    adds r0, #16
    subs r2, #16
    b    .Lrx_a16
.Lrx_a4:
    cmp  r2, #4
    blo  .Lrx_b
    ldr  r3, [r0]
    str  r3, [r1]
    adds r0, #4
    adds r1, #4
    subs r2, #4
    b    .Lrx_a4
.Lrx_u4:
    cmp  r2, #4
    blo  .Lrx_b
    ldr  r3, [r0]
    lsrs r4, r3, #24
    strb r4, [r1, #0]
    lsrs r4, r3, #16
    strb r4, [r1, #1]
    lsrs r4, r3, #8
    strb r4, [r1, #2]
    strb r3, [r1, #3]
    adds r0, #4
    adds r1, #4
    subs r2, #4
    b    .Lrx_u4
.Lrx_b:
    cmp  r2, #0
    beq  .Lrx_done
    ldrb r3, [r0]
    strb r3, [r1]
    adds r0, #1
    adds r1, #1
    subs r2, #1
    b    .Lrx_b
.Lrx_done:
    pop  {r4, r5, r6, pc}
    .ltorg
    .size usb_fifo_rx_fast, . - usb_fifo_rx_fast
    hook HOOK_CALL, M_USB_FIFO_RX1, usb_fifo_rx_fast, M_USB_FIFO_RX
    hook HOOK_CALL, M_USB_FIFO_RX2, usb_fifo_rx_fast, M_USB_FIFO_RX
    hook HOOK_CALL, M_USB_FIFO_RX3, usb_fifo_rx_fast, M_USB_FIFO_RX
    hook HOOK_CALL, M_USB_FIFO_RX4, usb_fifo_rx_fast, M_USB_FIFO_RX
    hook HOOK_CALL, M_USB_FIFO_RX5, usb_fifo_rx_fast, M_USB_FIFO_RX

// single-site CaptureExec NV+0x411 shutter-mode override (RollingShutter with stock_flash_active fallback)
    .section .x3f_text.shutter_mode_hook, "ax", %progbits
    .balign 2
    .globl shutter_mode_hook
    .type shutter_mode_hook, %function
    .thumb_func
shutter_mode_hook:
    push {r4, lr}
    bl   shutter_mode_impl
    pop  {r4, pc}
    .size shutter_mode_hook, . - shutter_mode_hook
    hook HOOK_CALL, M_SHUTTER_MODE_SITE, shutter_mode_hook, M_SHUTTER_MODE_OLD


// skip RollingShutter post-readout leaf-shutter close in Electronic mode (truly silent, +0 count)
    .section .x3f_text.roll_close_hook, "ax", %progbits
    .balign 2
    .globl roll_close_hook
    .type roll_close_hook, %function
    .thumb_func
roll_close_hook:
    push {r4, lr}
    bl   roll_close_impl
    pop  {r4, pc}
    .size roll_close_hook, . - roll_close_hook
    hook HOOK_CALL, M_ROLL_CLOSE_SITE, roll_close_hook, M_ROLL_CLOSE_OLD

// close leaf shutter before dark-frame exposure when RollingShutter left it open
    .section .x3f_text.dark_pre_close_hook, "ax", %progbits
    .balign 2
    .globl dark_pre_close_hook
    .type dark_pre_close_hook, %function
    .thumb_func
dark_pre_close_hook:
    push {r4, lr}
    bl   dark_pre_close_impl
    pop  {r4, pc}
    .size dark_pre_close_hook, . - dark_pre_close_hook
    hook HOOK_CALL, M_DARK_BUSY_SITE, dark_pre_close_hook, M_DARK_BUSY_OLD

// Screen 0x3B Firmware Update pre-flight: allow USB plugged in when USB Mode is PTP/EOS (not MSC)
    .section .x3f_text.fw_upd_cable_flags_hook, "ax", %progbits
    .balign 2
    .globl fw_upd_cable_flags_hook
    .type fw_upd_cable_flags_hook, %function
    .thumb_func
fw_upd_cable_flags_hook:
    push {r4, lr}
    bl   fw_upd_cable_flags_impl
    pop  {r4, pc}
    .size fw_upd_cable_flags_hook, . - fw_upd_cable_flags_hook
    hook HOOK_CALL, M_FW_UPD_CABLE_SITE, fw_upd_cable_flags_hook, M_FW_UPD_CABLE_OLD

// electronic-only fast shutter (>1/2000s & 1/2000s @ f/2.8..f/4) + sub-row fpga dgain compensation
    .section .code_text.ae_a_iso_dn_hook, "ax", %progbits
    .balign 2
    .globl ae_a_iso_dn_hook
    .type ae_a_iso_dn_hook, %function
    .thumb_func
ae_a_iso_dn_hook:
    push {r2, r3, r4, lr}
    bl   es_fast_active
    cmp  r0, #0
    beq  .La_iso_stock
    ldr  r0, .La_iso_es_max
    pop  {r2, r3, r4}
    pop  {r1}
    adds r1, #0x20
    bx   r1
.La_iso_stock:
    ldr  r1, .La_iso_f4
    ldr  r0, [sp, #40]
    pop  {r2, r3, r4, pc}
    .balign 4
.La_iso_es_max: .word 0x000D2AAA
.La_iso_f4:     .word 0x0003D555
    .size ae_a_iso_dn_hook, . - ae_a_iso_dn_hook
    hook HOOK_BL, M_AE_A_ISO_DN, ae_a_iso_dn_hook, M_AE_A_ISO_DN_EXPECT

    .section .code_text.ae_s_iso_up_hook, "ax", %progbits
    .balign 2
    .globl ae_s_iso_up_hook
    .type ae_s_iso_up_hook, %function
    .thumb_func
ae_s_iso_up_hook:
    push {r2, r3, r4, lr}
    bl   es_fast_active
    cmp  r0, #0
    beq  .Ls_iso_stock
    ldr  r0, .Ls_iso_state
    ldr  r0, [r0, #8]
    subs r2, r4, r0
    str  r2, [sp, #40]
    str  r0, [sp, #44]
    ldr  r0, .Ls_iso_f28
    pop  {r2, r3, r4}
    pop  {r1}
    adds r1, #0x1C
    bx   r1
.Ls_iso_stock:
    ldr  r0, .Ls_iso_state
    ldr  r1, .Ls_iso_tv1600
    pop  {r2, r3, r4, pc}
    .balign 4
.Ls_iso_state:  .word M_AE_STATE
.Ls_iso_tv1600: .word 0x000AD555
.Ls_iso_f28:    .word 0x0002D556
    .size ae_s_iso_up_hook, . - ae_s_iso_up_hook
    hook HOOK_BL, M_AE_S_ISO_UP, ae_s_iso_up_hook, M_AE_S_ISO_UP_EXPECT

    .section .code_text.ae_p_iso_dn_hook, "ax", %progbits
    .balign 2
    .globl ae_p_iso_dn_hook
    .type ae_p_iso_dn_hook, %function
    .thumb_func
ae_p_iso_dn_hook:
    push {r1, r2, r3, lr}
    bl   es_fast_active
    cmp  r0, #0
    beq  .Lp_iso_stock
    movs r0, #0x15
    b    .Lp_iso_done
.Lp_iso_stock:
    movs r0, #0x13
.Lp_iso_done:
    lsls r0, r0, #16
    pop  {r1, r2, r3, pc}
    .size ae_p_iso_dn_hook, . - ae_p_iso_dn_hook
    hook HOOK_BL, M_AE_P_ISO_DN1, ae_p_iso_dn_hook, 0x20130400
    hook HOOK_BL, M_AE_P_ISO_DN2, ae_p_iso_dn_hook, 0x20130400

    .section .code_text.tv_dial_inc_hook, "ax", %progbits
    .balign 2
    .globl tv_dial_inc_hook
    .type tv_dial_inc_hook, %function
    .thumb_func
tv_dial_inc_hook:
    push {r0, r1, r2, r3, r4, lr}
    cmp  r0, #0
    bne  .Ldial_chk_fast
    bl   long_exp_dial_inc
    cmp  r0, #0
    bne  .Ldial_stop
.Ldial_chk_fast:
    bl   es_fast_active
    cmp  r0, #0
    beq  .Ldial_mech
    movs r1, #0x36
    b    .Ldial_cmp
.Ldial_mech:
    movs r1, #0x30
.Ldial_cmp:
    ldr  r0, [sp, #0]
    cmp  r0, r1
    bhs  .Ldial_stop
    pop  {r0, r1, r2, r3, r4, pc}
.Ldial_stop:
    pop  {r0, r1, r2, r3, r4}
    pop  {r1}
    adds r1, #0x7A
    bx   r1
    .size tv_dial_inc_hook, . - tv_dial_inc_hook
    hook HOOK_BL, M_TV_DIAL_CMP30, tv_dial_inc_hook, 0x2830D03C

    .section .code_text.tv_dial_dec_hook, "ax", %progbits
    .balign 2
    .globl tv_dial_dec_hook
    .type tv_dial_dec_hook, %function
    .thumb_func
tv_dial_dec_hook:
    push {r0, r1, r2, r3, r4, lr}
    cmp  r0, #0
    beq  .Ldec_lexp
    bl   long_exp_clear
    pop  {r0, r1, r2, r3, r4, pc}
.Ldec_lexp:
    bl   long_exp_dial_dec
    pop  {r0, r1, r2, r3, r4}
    pop  {r1}
    adds r1, #0x1E
    bx   r1
    .size tv_dial_dec_hook, . - tv_dial_dec_hook
    hook HOOK_BL, M_TV_DIAL_DEC, tv_dial_dec_hook, 0x2800D00E

    .section .code_text.tv_osd_str_hook, "ax", %progbits
    .balign 2
    .globl tv_osd_str_hook
    .type tv_osd_str_hook, %function
    .thumb_func
tv_osd_str_hook:
    push {r1, r2, r3, lr}
    bl   tv_osd_entry
    pop  {r1, r2, r3, pc}
    .size tv_osd_str_hook, . - tv_osd_str_hook
    hook HOOK_BL, M_TV_OSD_SITE, tv_osd_str_hook, 0x00C01840

    .section .code_text.tv_idx_to_code_hook, "ax", %progbits
    .balign 2
    .globl tv_idx_to_code_hook
    .type tv_idx_to_code_hook, %function
    .thumb_func
tv_idx_to_code_hook:
    cmp  r3, #0x36
    bne  .Lsw8_code_chain
    movs r0, #0xA0
    pop  {pc}
.Lsw8_code_chain:
    ldr  r1, .Lsw8_code_addr
    bx   r1
    .balign 4
.Lsw8_code_addr: .word M_SWITCH8_OLD
    .size tv_idx_to_code_hook, . - tv_idx_to_code_hook
    hook HOOK_CALL, M_TV_IDX_TO_CODE_SW8, tv_idx_to_code_hook, M_SWITCH8_OLD

    .section .code_text.tv_idx_to_q16_hook, "ax", %progbits
    .balign 2
    .globl tv_idx_to_q16_hook
    .type tv_idx_to_q16_hook, %function
    .thumb_func
tv_idx_to_q16_hook:
    cmp  r3, #0x36
    bne  .Lsw8_q16_chain
    movs r0, #0x0D
    lsls r0, r0, #16
    pop  {pc}
.Lsw8_q16_chain:
    ldr  r1, .Lsw8_q16_addr
    bx   r1
    .balign 4
.Lsw8_q16_addr: .word M_SWITCH8_OLD
    .size tv_idx_to_q16_hook, . - tv_idx_to_q16_hook
    hook HOOK_CALL, M_TV_IDX_TO_Q16_SW8, tv_idx_to_q16_hook, M_SWITCH8_OLD

    .section .code_text.m5_dgain_hook, "ax", %progbits
    .balign 2
    .globl m5_dgain_hook
    .type m5_dgain_hook, %function
    .thumb_func
m5_dgain_hook:
    push {r4, lr}
    movs r2, r5
    movs r3, #1
    bl   dgain_comp_impl
    pop  {r4, pc}
    .size m5_dgain_hook, . - m5_dgain_hook
    hook HOOK_CALL, M_M5_DGAIN_CALL, m5_dgain_hook, M_FPGA_ISO_DGAIN_OLD

    .section .code_text.qv_dgain_hook, "ax", %progbits
    .balign 2
    .globl qv_dgain_hook
    .type qv_dgain_hook, %function
    .thumb_func
qv_dgain_hook:
    push {r4, lr}
    movs r2, r6
    movs r3, #0
    bl   dgain_comp_impl
    pop  {r4, pc}
    .size qv_dgain_hook, . - qv_dgain_hook
    hook HOOK_CALL, M_QV_DGAIN_CALL, qv_dgain_hook, M_FPGA_ISO_DGAIN_OLD

// interval timer pro runtime floor + night-vision / astro focus lv trampolines
    .section .code_text.intv_min_sec_hook, "ax", %progbits
    .balign 2
    .globl intv_min_sec_hook
    .type intv_min_sec_hook, %function
    .thumb_func
intv_min_sec_hook:
    push {r1, r2, r4, lr}
    bl   intv_fast_floor
    cmp  r0, #0
    beq  .Lintv_stock
    subs r0, #5
    movs r1, #0
    add  sp, #8
    pop  {r4, pc}
.Lintv_stock:
    bl   stock_intv_extra
    pop  {r1, r2, r4, pc}
    .size intv_min_sec_hook, . - intv_min_sec_hook
    hook HOOK_CALL, M_INTV_MIN_SITE, intv_min_sec_hook, M_INTV_EXTRA_OLD

    .section .code_text.nv_pro_lv_gain_hook, "ax", %progbits
    .balign 2
    .globl nv_pro_lv_gain_hook
    .type nv_pro_lv_gain_hook, %function
    .thumb_func
nv_pro_lv_gain_hook:
    strh r0, [r5, #6]
    push {r1, r2, r3, lr}
    movs r0, r5
    bl   nv_pro_lv_gain_impl
    movs r0, #1
    pop  {r1, r2, r3, pc}
    .size nv_pro_lv_gain_hook, . - nv_pro_lv_gain_hook
    hook HOOK_BL, M_PRO_LV_GAIN_SITE, nv_pro_lv_gain_hook, 0x80E82001

    .section .code_text.nv_lv_exp_clamp_hook, "ax", %progbits
    .balign 2
    .globl nv_lv_exp_clamp_hook
    .type nv_lv_exp_clamp_hook, %function
    .thumb_func
nv_lv_exp_clamp_hook:
    push {r1, r2, r3, lr}
    bl   nv_lv_exp_max_impl
    pop  {r1, r2, r3}
    cmp  r4, r0
    pop  {pc}
    .size nv_lv_exp_clamp_hook, . - nv_lv_exp_clamp_hook
    hook HOOK_BL, M_AE_LV_EXP_SITE, nv_lv_exp_clamp_hook, 0x48A14284

    .section .code_text.nv_fpga_fper_hook, "ax", %progbits
    .balign 2
    .globl nv_fpga_fper_hook
    .type nv_fpga_fper_hook, %function
    .thumb_func
nv_fpga_fper_hook:
    push {r0, r2, r3, lr}
    bl   iq_get_night_lv
    cmp  r0, #3
    bne  .Lfper_stock
    movs r1, #0x80
    orrs r5, r1
    movs r1, #0
    pop  {r0, r2, r3, pc}
.Lfper_stock:
    adds r5, #0x20
    movs r1, #205
    pop  {r0, r2, r3, pc}
    .size nv_fpga_fper_hook, . - nv_fpga_fper_hook
    hook HOOK_BL, M_FPGA_FPER_SITE, nv_fpga_fper_hook, 0x352021CD
