use std::rc::Rc;

use crate::machine::STACK;

use super::super::{Build, Report};

pub(super) fn check_hooks(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();

    // svc #5 privileged idle WFI hook: ARM BL target, alignment, WB drain + WFI, callee-saved regs
    let wfi_fn = b.sym("m6m_idle_wfi");
    r.check(
        wfi_fn.is_multiple_of(4)
            && b.stock.arm_bl_target(s.idle_wfi_site) == Some(s.idle_wfi_old)
            && b.img.arm_bl_target(s.idle_wfi_site) == Some(wfi_fn),
        format!(
            "svc #5 ARM BL @ {:#x} -> m6m_idle_wfi ({wfi_fn:#x})",
            s.idle_wfi_site
        ),
    );
    let mut wm = b.mach(0);
    let saved = [
        0x1111_2222u32,
        0x3333_4444,
        0x5555_6666,
        0x7777_8888,
        0x9999_AAAA,
        0xBBBB_CCCC,
        0xDDDD_EEEE,
        0x1234_5678,
    ];
    for (i, &v) in saved.iter().enumerate() {
        wm.cpu.r[4 + i] = v;
    }
    wm.cpu.r[13] = STACK.1 - 0x100;
    wm.cpu.r[14] = 0xDEAD_BEE0;
    wm.cpu.r[0] = 0xCAFE_BABE;
    wm.cpu.branch_exchange(wfi_fn);
    wm.cpu.run(0xDEAD_BEE0, 64)?;
    r.eq(
        (
            wm.cpu.wb_drain_count,
            wm.cpu.wfi_count,
            wm.cpu.r[4..12].to_vec(),
            wm.cpu.r[13],
        ),
        (1, 1, saved.to_vec(), STACK.1 - 0x100),
        "m6m_idle_wfi drains write buffer, executes CP15 WFI, & preserves r4..r11 & sp",
    );

    super::usb::check_usb(b, r)?;

    // sw28_guard_hook reports busy on SCREEN_DOOM (0x21) & delegates on LV (0x15)
    let mut m = b.mach(0);
    let sg = b.sym("sw28_guard_hook");
    r.eq(
        b.img.bl_target(s.sw28_guard_site),
        Some(sg),
        "sw28_guard_site BL -> sw28_guard_hook",
    );
    let cur_scr = Rc::new(std::cell::Cell::new(0x21u32));
    {
        let cs = Rc::clone(&cur_scr);
        m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(cs.get()));
    }
    m.stub_on(b.sym("stock_busy_check"), |_| Some(0));
    let sg_doom = m.call(sg, &[])?;
    cur_scr.set(0x15);
    let sg_lv = m.call(sg, &[])?;
    r.eq(
        (sg_doom, sg_lv),
        (1, 0),
        "sw28_guard_hook returns busy (1) on SCREEN_DOOM & delegates (0) on SCREEN_LV",
    );
    Ok(())
}
