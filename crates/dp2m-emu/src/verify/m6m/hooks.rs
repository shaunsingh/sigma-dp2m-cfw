use std::fs;
use std::rc::Rc;

use crate::image::elf_section;
use crate::machine::{Machine, STACK};

use super::super::{Build, Report};

pub(super) fn check_hooks(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let elf_raw = fs::read(b.dir.join("m6m/m6m.elf")).map_err(|e| format!("read m6m.elf: {e}"))?;
    let sec = elf_section(&elf_raw, b".dp2m.hooks")?;
    let n = sec.len() / 16;
    r.check(
        n > 0 && sec.len() == n * 16,
        format!(".dp2m.hooks has {n} records"),
    );
    let (mut bad_stock, mut bad_img) = (Vec::new(), Vec::new());
    for chunk in sec.as_chunks::<16>().0 {
        let kind = u32::from_be_bytes(chunk[0..4].try_into().unwrap());
        let site = u32::from_be_bytes(chunk[4..8].try_into().unwrap());
        let target = u32::from_be_bytes(chunk[8..12].try_into().unwrap());
        let expect = u32::from_be_bytes(chunk[12..16].try_into().unwrap());
        let st_ok = match kind {
            1 => b.stock.bl_target(site) == Some(expect & !1),
            2 | 3 => b.stock.u32(site) == expect,
            4 => b.stock.u16(site) as u32 == expect,
            5 => b.stock.arm_bl_target(site) == Some(expect),
            _ => false,
        };
        let im_ok = match kind {
            1 | 2 => {
                b.img.bl_target(site) == Some(target & !1)
                    && (b.img.u16(site + 2) & 0xF800) == 0xF800
            }
            3 => b.img.u32(site) == target,
            4 => b.img.u16(site) == (target as u16),
            5 => (target & 1) == 0 && b.img.arm_bl_target(site) == Some(target),
            _ => false,
        };
        if !st_ok {
            bad_stock.push((kind, site));
        }
        if !im_ok {
            bad_img.push((kind, site));
        }
    }
    r.eq(
        bad_stock,
        vec![],
        format!(".dp2m.hooks expect values match stock across all {n} sites"),
    );
    r.eq(
        bad_img,
        vec![],
        format!(
            ".dp2m.hooks patches applied in {} across all {n} sites",
            b.pkg.model.m6m_filename()
        ),
    );

    // svc #5 privileged idle WFI hook: ARM BL target, 4B alignment, WB drain + WFI execution, callee-saved regs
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
    let mut wm = Machine::new(&b.img, 0);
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
        "m6m_idle_wfi drains write buffer, executes CP15 WFI, and preserves r4..r11 & sp",
    );

    super::usb::check_usb(b, r)?;

    let ret0 = b.sym("dp2m_ret0") | 1;
    let doom_scr = b.syms.get("doom_screen").map(|s| s.va() | 1);
    let focus_scr = b.syms.get("focus_screen").map(|s| s.va() | 1);
    let overlay_scr = b.syms.get("overlay_screen").map(|s| s.va() | 1);
    let lv_settings_scr = b.syms.get("lv_settings_screen").map(|s| s.va() | 1);
    let lens_shutter_scr = b.syms.get("lens_shutter_screen").map(|s| s.va() | 1);
    let iq_scr = b.syms.get("iq_screen").map(|s| s.va() | 1);
    let fbrk_scr = b.syms.get("fbrk_screen").map(|s| s.va() | 1);
    let ael_custom_scr = b.syms.get("ael_custom_screen").map(|s| s.va() | 1);
    let cm_filter_scr = b.syms.get("cm_filter_screen").map(|s| s.va() | 1);
    let lutimp_scr = b.syms.get("lutimp_screen").map(|s| s.va() | 1);
    let disp_power_scr = b.syms.get("disp_power_screen").map(|s| s.va() | 1);
    let dead_ok = (s.dead_screen_slots.0..s.dead_screen_slots.1)
        .step_by(4)
        .all(|slot| {
            let st = b.stock.u32(slot) & !1;
            let exp = if slot == s.dead_screen_slots.0 {
                doom_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 4 {
                focus_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 8 {
                overlay_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 12 {
                lv_settings_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 16 {
                lens_shutter_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 20 {
                iq_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 24 {
                fbrk_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 28 {
                ael_custom_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 32 {
                cm_filter_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 36 {
                lutimp_scr.unwrap_or(ret0)
            } else if slot == s.dead_screen_slots.0 + 40 {
                disp_power_scr.unwrap_or(ret0)
            } else {
                ret0
            };
            (s.code_cave.0..s.code_cave.1).contains(&st) && b.img.u32(slot) == exp
        });
    r.check(dead_ok, "retired factory screen vtable slots 33..49 -> doom / focus / overlay / other / lens_shutter / iq / fbrk / ael_custom / cm_filter / lutimp / cm_fav / dp2m_ret0");
    r.check(
        b.img.rd(s.screen_vt, 0x84) == b.stock.rd(s.screen_vt, 0x84)
            && b.img.u32(s.dead_screen_slots.1) == b.stock.u32(s.dead_screen_slots.1)
            && b.img.u32(s.dead_screen_slots.1 + 4) == ret0
            && b.img.rd(
                s.live_vtable.0,
                (s.live_vtable.1 - s.live_vtable.0) as usize,
            ) == b.stock.rd(
                s.live_vtable.0,
                (s.live_vtable.1 - s.live_vtable.0) as usize,
            ),
        "live screen vtable slots 0..32, 50 & 52..55 intact (S51 EOS cave -> dp2m_ret0)",
    );
    let mut m = Machine::new(&b.img, 0);
    r.eq(m.call(b.sym("dp2m_ret0"), &[])?, 0, "dp2m_ret0 returns 0");

    // sw28_guard_hook reports busy on SCREEN_DOOM (0x21) and delegates on LV (0x15)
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
        "sw28_guard_hook returns busy (1) on SCREEN_DOOM and delegates (0) on SCREEN_LV",
    );
    Ok(())
}
