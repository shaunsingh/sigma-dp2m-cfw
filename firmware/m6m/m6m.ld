/* M6M payload placement; MEMORY (regions.ld) is generated from ModelSpec in crates/dp2m/src/m6m/model.rs
 * data-only caves (0xA007_0000..0xA00B_8000): LOOKS, LOOKS2, HIF, MBCH1, MBCH2A, MBCH2B, REC1
 * executable caves: CODE, APPLET, LVCODE, MCAS, FOCUS, EOS, X3F
 * general menu & data caves: MENU, QSMENU, DATA (+ITCM LMA: copied as data by dp2m_itcm_boot, never executed in place)
 */

INCLUDE regions.ld

ENTRY(dp2m_ret0)

SECTIONS {
  /* executable caves (per-module placement, zero code in data-only caves) */
  .applet : {
    */applet.o(.text .text.*)
    */long_exp.o(.text .text.*)
    *(.applet.text .applet.text.*)
  } > APPLET

  .lv_text : {
    */submenu.o(.text .text.*)
    *(.lv_text .lv_text.*)
  } > LVCODE

  .lv_mcas : {
    */lv.o(.text .text.*)
    */hud.o(.text .text.*)
    */hud_arm.o(.text .text.* .lv_mcas .lv_mcas.*)
    */qs.o(.text .text.*)
    */rt.o(.text .text.*)
    */lutfit.o(.text.lf_fit)
    */lutimp.o(.text .text.*)
    */cmfav.o(.text .text.*)
    *(.mcas_rodata .mcas_rodata.*)
  } > MCAS

  .itcm : ALIGN(4) {
    PROVIDE(__itcm_vma = .);
    *(.itcm .itcm.*)
    . = ALIGN(4);
    PROVIDE(__itcm_end = .);
  } > ITCM AT> DATA
  PROVIDE(__itcm_lma = LOADADDR(.itcm));

  .focus : {
    */shoot_tools.o(.text .text.*)
    */exif.o(.text .text.* .exif_text .exif_text.*)
    *(.focus.text .focus.text.*)
  } > FOCUS

  .eos : {
    */nvram.o(.text .text.*)
    */lutfit.o(.text.lf_div)
    *(.eos_text .eos_text.*)
  } > EOS

  .x3f : {
    */usb_ptp.o(.text .text.*)
    */usb_eos.o(.text .text.*)
    */focus.o(.text .text.*)
    *(.x3f_text .x3f_text.*)
  } > X3F

  .text : {
    KEEP(*(.text.dp2m_ret0))
    */hooks.o(.text .text.* .code_text .code_text.*)
    */ui.o(.text .text.*)
    */custom.o(.text .text.*)
    */labels.o(.text .text.*)
    */labels_arm.o(.text .text.*)
    */shutter.o(.text .text.*)
    */expcomp.o(.text .text.*)
    */lutfit.o(.text.lf_init .text.lf_finish)
    *(.code_text .code_text.*)
    *(EXCLUDE_FILE(*/lutfit.o) .text .text.*)
  } > CODE

  /* data-only caves in 0xA007_0000..0xA00B_8000 (rodata & menu tables only; never executable) */
  .lv : { *(.lv .lv.*) } > LOOKS

  .lv2 : {
    *(.lv2 .lv2.*)
    */shutter.o(.rodata .rodata.*)
    *(.rodata.dp2m_films .rodata.dp2m_qs_slot_gs .rodata.dp2m_tv_min_q16 .rodata.dp2m_zh_off)
  } > LOOKS2

  .hif : {
    *(.hif_rodata .hif_rodata.*)
    */lutfit.o(.rodata .rodata.*)
    */lutimp.o(.rodata .rodata.*)
  } > HIF

  .mbch1 : {
    *(.mbch1_rodata .mbch1_rodata.*)
    */cmfav.o(.rodata .rodata.*)
  } > MBCH1

  .mbch2a : {
    *(.mbch2a_rodata .mbch2a_rodata.*)
    */expcomp.o(.rodata .rodata.*)
    */focus.o(.rodata .rodata.*)
    */applet.o(.rodata .rodata.*)
    */custom.o(.rodata .rodata.*)
    */shoot_tools.o(.rodata .rodata.*)
  } > MBCH2A

  .mbch2b : {
    *(.mbch2b_rodata .mbch2b_rodata.*)
    */usb_ptp.o(.rodata .rodata.*)
    */usb_eos.o(.rodata .rodata.*)
    */long_exp.o(.rodata .rodata.*)
    */exif.o(.rodata .rodata.*)
    */labels.o(.rodata .rodata.*)
    */lv.o(.rodata .rodata.*)
  } > MBCH2B

  .rec1 : {
    *(.rec1_rodata .rec1_rodata.*)
    */qs.o(.rodata .rodata.*)
    */ui.o(.rodata .rodata.*)
    */hud.o(.rodata .rodata.*)
    */hud_arm.o(.rodata .rodata.*)
    */catalog.o(.rodata .rodata.*)
  } > REC1

  /* general menu & data caves */
  .menu : {
    *(.menu .menu.*)
  } > MENU

  /* SD .cube fit (lutfit.c), split by reach: ARM kernels in MENU & Thumb leaves in QSMENU are called
   * through registers from lf_fit (MCAS); the parser runs from DATA */
  .menu_text : {
    */lutfit.o(.text.lf_apply .text.lf_step .text.lf_dir)
  } > MENU

  .qsmenu : {
    *(.qsmenu .qsmenu.*)
  } > QSMENU

  .qsmenu_text : {
    */lutfit.o(.text.lf_eval .text.lf_ycc .text.lf_tetra)
  } > QSMENU

  .data : {
    *(.rodata .rodata.*)
    *(.data .data.*)
  } > DATA

  /* boot-only code (menus_unpack, nv_load_copy) and the .cube parser run from DATA, within BL reach of CODE */
  .data_text : {
    */lutfit.o(.text .text.*)
    *(.data_text .data_text.*)
  } > DATA

  .bss (NOLOAD) : {
    PROVIDE(__bss_start = .);
    *(.bss .bss.* COMMON)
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
