/* m6m payload placement -> regions.ld generated from ModelSpec
 * data-only caves (0xA007_0000..0xA00B_8000) -> LOOKS, LOOKS2, HIF, MBCH1, MBCH2A, MBCH2B, REC1
 * executable caves -> CODE, APPLET, LVCODE, MCAS, FOCUS, EOS, X3F
 * menu & data caves -> MENU, QSMENU, DATA (+ITCM LMA copied by dp2m_itcm_boot, + boot-only .data_text run in place)
 */

INCLUDE regions.ld

ENTRY(dp2m_ret0)

SECTIONS {
  .applet : {
    */sys/applet.o(.text .text.*)
    */capture/longexp.o(.text .text.*)
    */rt.o(.text .text.*)
    *(.applet.text .applet.text.*)
  } > APPLET

  .lv_text : {
    KEEP(*/ui/cmfav.o(.text.cm_filter_screen))
    */ui/cmfav.o(.text .text.*)
    *(.lv_text .lv_text.*)
    */lut/lutpush.o(.text .text.*)
  } > LVCODE

  .lv_mcas : {
    */lv/lv.o(.text .text.*)
    */arm/hud.o(.text .text.* .lv_mcas .lv_mcas.*)
    */lv/hud.o(.text .text.*)
    */ui/qs.o(.text .text.*)
    KEEP(*/ui/wbmenu.o(.text.wb_screen))
    */ui/wbmenu.o(.text .text.*)
    */lut/lutfit.o(.text .text.*)
    KEEP(*/lut/lutimp.o(.text.lutimp_screen))
    */lut/lutimp.o(.text .text.*)
  } > MCAS

  .itcm : ALIGN(4) {
    PROVIDE(__itcm_vma = .);
    *(.itcm .itcm.*)
    . = ALIGN(4);
    PROVIDE(__itcm_end = .);
  } > ITCM AT> DATA
  PROVIDE(__itcm_lma = LOADADDR(.itcm));

  .focus : {
    */capture/tools.o(.text .text.*)
    */capture/exif.o(.text .text.* .exif_text .exif_text.*)
    */capture/wb.o(.text .text.*)
    *(.focus.text .focus.text.*)
  } > FOCUS

  .eos : {
    */sys/nvram.o(.text .text.*)
    */capture/expcomp.o(.text .text.*)
  } > EOS

  .x3f : {
    */usb/ptp.o(.text .text.*)
    */usb/eos.o(.text .text.*)
    */capture/focus.o(.text .text.*)
    *(.x3f_text .x3f_text.*)
  } > X3F

  .text : {
    KEEP(*(.text.dp2m_ret0))
    */hooks.o(.text .text.* .code_text .code_text.*)
    */ui/ui.o(.text .text.*)
    KEEP(*/ui/submenu.o(.text.*_screen))
    */ui/submenu.o(.text .text.*)
    */sys/custom.o(.text .text.*)
    */arm/labels.o(.text .text.*)
    */ui/labels.o(.text .text.*)
    */capture/shutter.o(.text .text.*)
    *(.code_text .code_text.*)
    *(.text .text.*)
  } > CODE

  .lv : { *(.lv .lv.*) } > LOOKS

  .lv2 : {
    *(.lv2 .lv2.*)
    */capture/shutter.o(.rodata .rodata.*)
    *(.rodata.dp2m_films .rodata.dp2m_qs_slot_gs .rodata.dp2m_tv_min_q16)
  } > LOOKS2

  .hif : {
    *(.hif_rodata .hif_rodata.*)
  } > HIF

  .mbch1 : {
    *(.mbch1_rodata .mbch1_rodata.*)
    */lut/lutfit.o(.rodata .rodata.*)
    */lut/lutimp.o(.rodata .rodata.*)
    */ui/cmfav.o(.rodata .rodata.*)
    */capture/wb.o(.rodata .rodata.*)
    */ui/wbmenu.o(.rodata .rodata.*)
  } > MBCH1

  .mbch2a : {
    *(.mbch2a_rodata .mbch2a_rodata.*)
    */capture/expcomp.o(.rodata .rodata.*)
    */capture/focus.o(.rodata .rodata.*)
    */sys/applet.o(.rodata .rodata.*)
    */sys/custom.o(.rodata .rodata.*)
    */capture/tools.o(.rodata .rodata.*)
  } > MBCH2A

  .mbch2b : {
    *(.mbch2b_rodata .mbch2b_rodata.*)
    */usb/ptp.o(.rodata .rodata.*)
    */usb/eos.o(.rodata .rodata.*)
    */capture/longexp.o(.rodata .rodata.*)
    */capture/exif.o(.rodata .rodata.*)
    */ui/labels.o(.rodata .rodata.*)
    */lv/lv.o(.rodata .rodata.*)
  } > MBCH2B

  .rec1 : {
    *(.rec1_rodata .rec1_rodata.*)
    */ui/qs.o(.rodata .rodata.*)
    */ui/ui.o(.rodata .rodata.*)
    */arm/hud.o(.rodata .rodata.*)
    */lv/hud.o(.rodata .rodata.*)
    */catalog.o(.rodata .rodata.*)
  } > REC1

  .menu : {
    *(.menu .menu.*)
  } > MENU

  .qsmenu : {
    *(.qsmenu .qsmenu.*)
  } > QSMENU

  .data : {
    *(.rodata .rodata.*)
    *(.data .data.*)
  } > DATA

  /* boot-only code (menus_unpack, nv_load_copy) & usb/m5svc.c run from DATA to save CODE space; DATA is within BL reach of CODE */
  .data_text : {
    *(.data_text .data_text.*)
  } > DATA

  .bss (NOLOAD) : ALIGN(16) {
    PROVIDE(__bss_start = .);
    *(.bss .bss.* COMMON)
    . = ALIGN(16);
    PROVIDE(__bss_end = .);
  } > RAM

  PROVIDE(__ram_start = ORIGIN(RAM));
  PROVIDE(__ram_end = ORIGIN(RAM) + LENGTH(RAM));

  .dp2m.hooks (INFO) : { KEEP(*(.dp2m.hooks)) }
  .symtab 0 : { *(.symtab) }
  .strtab 0 : { *(.strtab) }
  .shstrtab 0 : { *(.shstrtab) }

  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.comment) *(.note*) }
}
