/* M6M payload placement; MEMORY (regions.ld) is generated from ModelSpec in crates/dp2m/src/m6m/model.rs */

INCLUDE regions.ld

ENTRY(dp2m_ret0)

SECTIONS {
  .applet : {
    */applet.o(.text .text.*)
    */applet.o(.data .data.*)
    *(.applet.text .applet.text.*)
    *(.qs_text .qs_text.*)
    *(.applet.menu .applet.menu.*)
  } > APPLET

  .lv_text : {
    *(.lv_text .lv_text.*)
    *(.lv_text.menu .lv_text.menu.*)
  } > LVCODE

  .lv_mcas : {
    */lv.o(.text .text.*)
    */expcomp.o(.text .text.*)
    *(.lv_mcas .lv_mcas.*)
    *(.cqs_text .cqs_text.*)
  } > MCAS

  .itcm : ALIGN(4) {
    PROVIDE(__itcm_vma = .);
    *(.itcm .itcm.*)
    . = ALIGN(4);
    PROVIDE(__itcm_end = .);
  } > ITCM AT> MCAS
  PROVIDE(__itcm_lma = LOADADDR(.itcm));

  .hif : {
    *(.hif_rodata .hif_rodata.*)
  } > HIF

  .mbch1 : {
    *(.mbch1_rodata .mbch1_rodata.*)
  } > MBCH1

  .mbch2a : {
    *(.mbch2a_rodata .mbch2a_rodata.*)
  } > MBCH2A

  .mbch2b : {
    *(.mbch2b_rodata .mbch2b_rodata.*)
  } > MBCH2B

  .rec1 : {
    *(.rec1_rodata .rec1_rodata.*)
  } > REC1

  .focus : {
    */focus.o(.text .text.*)
    */focus.o(.rodata .rodata.* .data .data.*)
    */applet.o(.rodata .rodata.*)
    *(.focus.text .focus.text.*)
    *(.focus.rodata .focus.rodata.*)
    *(.focus.menu .focus.menu.*)
  } > FOCUS

  .text : {
    KEEP(*(.text.dp2m_ret0))
    *(.code_text .code_text.*)
    *(.text .text.*)
  } > CODE

  .eos : {
    *(.eos_text .eos_text.*)
  } > EOS

  .x3f : {
    *(.x3f_text .x3f_text.*)
    *(.x3f_rodata .x3f_rodata.*)
    *(.x3f.menu .x3f.menu.*)
  } > X3F

  .menu : {
    *(.menu .menu.*)
    *(.data.menu.121 .data.menu.122 .data.menu.125 .data.menu.126 .data.menu.1f1)
  } > MENU

  .qsmenu : {
    *(.qsmenu .qsmenu.*)
    *(.data.menu.1f0 .data.menu.1f2 .data.menu.123)
  } > QSMENU

  .lv : { *(.lv .lv.*) } > LOOKS

  .lv2 : {
    *(.lv2 .lv2.*)
    */expcomp.o(.rodata .rodata.*)
    */hud.o(.rodata .rodata.*)
    */exif.o(.rodata .rodata.*)
    */labels.o(.rodata .rodata.*)
    */usb.o(.rodata .rodata.*)
    */ui.o(.rodata .rodata.*)
    */custom.o(.rodata .rodata.*)
    */lv.o(.rodata .rodata.*)
    *(.rodata.dp2m_films .rodata.dp2m_qs_slot_gs .rodata.dp2m_tv_min_q16)
  } > LOOKS2

  .data : {
    *(.exif_text .exif_text.*)
    *(.rodata .rodata.*)
    *(.data .data.*)
  } > DATA

  .bss (NOLOAD) : {
    PROVIDE(__bss_start = .);
    *(.bss .bss.* COMMON)
    PROVIDE(__bss_end = .);
  } > RAM

  PROVIDE(__ram_start = ORIGIN(RAM));
  PROVIDE(__ram_end = ORIGIN(RAM) + LENGTH(RAM));

  .dp2m.hooks (INFO) : { KEEP(*(.dp2m.hooks)) }

  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.comment) *(.note*) }
}
