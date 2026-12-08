//! m6m suite (308 checks): invariants, hooks, menus, strings, NVRAM settings, bracketing,
//! auto-ISO min shutter, IPC packing, makernotes, Live View B2Y, Y-cap, HUD overlays, updater & package.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::rc::Rc;
use std::cell::RefCell;

use crate::image::{CameraModel, END, IPL_LEN, elf_section};
use crate::machine::{Machine, Nor, SCRATCH, STACK, outside};
use crate::stock;

use super::{Build, FilmEntry, Report, menu_tables, read_rows_img, read_rows_mach};

const FILM_MODE0: u32 = 9;
const MENU_LENS_DIST: u32 = 0x13E;
const MENU_SHUTTER_TYPE: u32 = 0x13F;
const MENU_LENS_SHUTTER: u32 = 0x140;
const LV_CMCM: u32 = 1;
const LV_MONO_Q7: u32 = 2;
const LV_KNOTS: u32 = 4;
const LV_MCAS: u32 = 8;
const LV_TINT: u32 = 16;

fn paper_nv(cls: u32) -> &'static str {
    match cls {
        1 => "color_paper",
        2 => "bw_paper",
        3 => "lut_slot",
        4 => "duotone_pal",
        _ => "",
    }
}

fn qs_slot_of(s: &stock::StockMap, getter_va: u32) -> Option<(u32, u32)> {
    for k in 0..8u32 {
        if getter_va == s.qs_slot_gs_base + 6 * k {
            return Some((k / 4, k % 4));
        }
    }
    None
}

fn menu_map(b: &Build) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for name in b.catalog.menus.keys() {
        if let Some(hex) = name.strip_prefix("m_")
            && !hex.is_empty()
            && hex.bytes().all(|c| c.is_ascii_hexdigit())
            && let Ok(id) = u32::from_str_radix(hex, 16)
        {
            out.insert(id, b.sym(name));
        }
    }
    out
}

fn packed_of(f: &FilmEntry, nv: &BTreeMap<&str, u32>) -> u32 {
    if f.paper_cls == 0 {
        return f.packed;
    }
    let p = nv.get(paper_nv(f.paper_cls)).copied().unwrap_or(0);
    if (p == 9 || p == 10) && f.paper_cls == 1 {
        return 199 + ((f.packed - 23) >> 3);
    }
    if (p == 9 || p == 10) && f.paper_cls == 2 {
        return 215 + ((f.packed - 151) >> 3);
    }
    f.packed + if (1..=8).contains(&p) { p - 1 } else { f.auto_paper }
}

fn expand_knots(k: &[u8; 18]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1024);
    let mut i = 0;
    for (sh, cnt) in [(4u32, 8usize), (6, 4), (7, 5)] {
        for _ in 0..cnt {
            let y0 = k[i] as i32;
            let dy = k[i + 1] as i32 - y0;
            for s in 0..(1i32 << sh) {
                let v = y0 + ((dy * s + (1 << (sh - 1))) >> sh);
                out.push((v & 0xFF) as u8);
            }
            i += 1;
        }
    }
    out
}

fn lv_matrix(cmcm: &[i32; 9], flags: u32, cc: &[i32; 9]) -> [u16; 14] {
    let mut m = [0u16; 14];
    m[9] = 0x004D;
    m[10] = 0x0096;
    m[11] = 0x001D;
    m[12] = 0x0200;
    for i in 0..3 {
        for j in 0..3 {
            let v = if flags & LV_MONO_Q7 != 0 {
                cmcm[i * 3 + j]
            } else {
                let s = (cmcm[i * 3] * cc[j] + cmcm[i * 3 + 1] * cc[3 + j] + cmcm[i * 3 + 2] * cc[6 + j] + 512) >> 10;
                s.clamp(-2047, 2047)
            };
            m[i * 3 + j] = (v as u16) & 0x0FFF;
        }
    }
    m
}

fn lv_rmatrix(cc: &[i32; 9], cmcm: &[i32; 9]) -> [u16; 14] {
    let mut m = [0u16; 14];
    m[9] = 0x004D;
    m[10] = 0x0096;
    m[11] = 0x001D;
    m[12] = 0x0200;
    for i in 0..3 {
        for j in 0..3 {
            let s = (cc[i * 3] * cmcm[j] + cc[i * 3 + 1] * cmcm[3 + j] + cc[i * 3 + 2] * cmcm[6 + j] + 512) >> 10;
            m[i * 3 + j] = (s.clamp(-2047, 2047) as u16) & 0x0FFF;
        }
    }
    m
}

fn check_invariants(b: &Build, r: &mut Report) {
    let s = b.img.stock();
    let fpga = b.img.fpga();
    let bss = b.img.bss();
    r.check(b.img.c78[..IPL_LEN] == b.stock.c78[..IPL_LEN], "IPL is stock");
    r.check(
        b.img.rd(fpga.0, (fpga.1 - fpga.0) as usize) == b.stock.rd(fpga.0, (fpga.1 - fpga.0) as usize),
        "FPGA bitstream is stock",
    );
    r.check(
        b.img.rd(bss, (END - bss) as usize) == b.stock.rd(bss, (END - bss) as usize),
        ".bss tail is stock",
    );
    r.eq(b.img.u32(s.shared_literal.0), s.shared_literal.1, format!("shared literal {:#x} intact", s.shared_literal.0));
    r.check(
        b.img.rd(s.live_screens.0, (s.live_screens.1 - s.live_screens.0) as usize)
            == b.stock.rd(s.live_screens.0, (s.live_screens.1 - s.live_screens.0) as usize),
        "live screens 52..55 intact",
    );
    let bss_end = b.sym("__bss_end");
    r.check(
        (0xA1C0_0000..=0xA1CC_0000).contains(&bss_end),
        format!("payload __bss_end ({bss_end:#x}) stays below D2AP applet arena 0xA1CC0000"),
    );
    r.eq(
        (b.img.u32(s.mpu_icache_word), b.img.u32(s.mpu_exec_word)),
        (0xE3A0_000C, 0xE380_0C06),
        "boot MPU Region 2 enables I-cache (c2=0xC) and Priv/User execute AP (c5.i R2=6)",
    );
    let m_boot = Machine::new(&b.img, 0);
    let itcm_vma = b.sym("__itcm_vma") as usize;
    let itcm_end = b.sym("__itcm_end") as usize;
    let itcm_lma = (b.sym("__itcm_lma") - crate::arm9::SDRAM_BASE) as usize;
    let vec_off = (s.vector_source - crate::arm9::SDRAM_BASE) as usize;
    let itcm_len = itcm_end - itcm_vma;
    r.check(
        m_boot.cpu.mpu_r1_iap == Some(6)
            && m_boot.cpu.mpu_r1_dap == Some(6)
            && itcm_vma == 0x400
            && itcm_len > 0
            && m_boot.cpu.itcm()[..0x338] == b.stock.s3()[vec_off..vec_off + 0x338]
            && m_boot.cpu.itcm()[itcm_vma..itcm_end] == b.img.s3()[itcm_lma..itcm_lma + itcm_len],
        format!(
            "dp2m_itcm_boot: MPU R1 IAP={:?} DAP={:?} (Priv+User RO/Exec), stock vectors 0..0x338 intact, copied {itcm_len} B -> {itcm_vma:#x}",
            m_boot.cpu.mpu_r1_iap, m_boot.cpu.mpu_r1_dap,
        ),
    );
}

fn check_hooks(b: &Build, r: &mut Report) -> Result<(), String> {
    type PtpQueryResult = (Vec<u32>, Vec<u32>, Vec<u32>, Vec<(u32, u32, u32)>);
    let s = b.img.stock();
    let elf_raw = fs::read(b.dir.join("m6m/m6m.elf")).map_err(|e| format!("read m6m.elf: {e}"))?;
    let sec = elf_section(&elf_raw, b".dp2m.hooks")?;
    let n = sec.len() / 16;
    r.check(n > 0 && sec.len() == n * 16, format!(".dp2m.hooks has {n} records"));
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
            1 | 2 => b.img.bl_target(site) == Some(target & !1) && (b.img.u16(site + 2) & 0xF800) == 0xF800,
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
    r.eq(bad_stock, vec![], format!(".dp2m.hooks expect values match stock across all {n} sites"));
    r.eq(bad_img, vec![], format!(".dp2m.hooks patches applied in {} across all {n} sites", b.pkg.model.m6m_filename()));

    // svc #5 privileged idle WFI hook: ARM BL target, 4B alignment, WB drain + WFI execution, callee-saved regs
    let wfi_fn = b.sym("m6m_idle_wfi");
    r.check(
        wfi_fn.is_multiple_of(4)
            && b.stock.arm_bl_target(s.idle_wfi_site) == Some(s.idle_wfi_old)
            && b.img.arm_bl_target(s.idle_wfi_site) == Some(wfi_fn),
        format!("svc #5 ARM BL @ {:#x} -> m6m_idle_wfi ({wfi_fn:#x})", s.idle_wfi_site),
    );
    let mut wm = Machine::new(&b.img, 0);
    let saved = [0x1111_2222u32, 0x3333_4444, 0x5555_6666, 0x7777_8888, 0x9999_AAAA, 0xBBBB_CCCC, 0xDDDD_EEEE, 0x1234_5678];
    for (i, &v) in saved.iter().enumerate() {
        wm.cpu.r[4 + i] = v;
    }
    wm.cpu.r[13] = STACK.1 - 0x100;
    wm.cpu.r[14] = 0xDEAD_BEE0;
    wm.cpu.r[0] = 0xCAFE_BABE;
    wm.cpu.branch_exchange(wfi_fn);
    wm.cpu.run(0xDEAD_BEE0, 64)?;
    r.eq(
        (wm.cpu.wb_drain_count, wm.cpu.wfi_count, wm.cpu.r[4..12].to_vec(), wm.cpu.r[13]),
        (1, 1, saved.to_vec(), STACK.1 - 0x100),
        "m6m_idle_wfi drains write buffer, executes CP15 WFI, and preserves r4..r11 & sp",
    );

    // usb msc-bot phase 1: descriptor fixes (ep3 hidden without nulling ptrs, bulk-in bInterval=0, hs-out kept 0x0A)
    let ep3_ptrs_kept = s.usb_msc_ep3_ptrs.iter().all(|&va| b.img.u32(va) == b.stock.u32(va) && b.img.u32(va) != 0);
    r.eq(
        (
            b.img.u16(s.usb_msc_cfg_len),
            b.img.u16(s.usb_msc_oth_len),
            b.img.u16(s.usb_msc_nep),
            b.img.u16(s.usb_msc_fsin_int),
            b.img.u16(s.usb_msc_hsin_int),
            b.img.u8(s.usb_msc_hsout_int),
            ep3_ptrs_kept,
        ),
        (0x2000, 0x2000, 0x0208, 0x0000, 0x0000, 0x0A, true),
        "USB MSC-BOT descriptors hide EP3 (wTotalLength=32, bNumEndpoints=2), zero Bulk-IN bInterval, keep HS-OUT=0x0A & EP3 ptrs intact",
    );

    // usb msc-bot phase 1: default unsupported-opcode hook (BOT 6.7.1 Case 1 Hn/Hi/Ho) & 0x1E PREVENT/ALLOW
    let usb_def_fn = b.sym("usb_scsi_default_hook");
    let usb_prev_fn = b.sym("usb_scsi_prevent_hook");
    let prev_vt_ok = (0..4u32).all(|i| {
        let slot = s.usb_scsi_prev_vt + i * 0x30;
        b.stock.u32(slot) == s.usb_scsi_prev_fn && b.img.u32(slot) == (usb_prev_fn | 1)
    });
    r.check(
        b.stock.bl_target(s.usb_scsi_def_bl) == Some(s.usb_scsi_def_fn)
            && b.img.bl_target(s.usb_scsi_def_bl) == Some(usb_def_fn)
            && prev_vt_ok,
        format!("USB SCSI hooks wired: def BL @ {:#x} -> {usb_def_fn:#x}, 4x 0x1E vtable -> {usb_prev_fn:#x}", s.usb_scsi_def_bl),
    );
    {
        let mut um = Machine::new(&b.img, 0);
        let stalls: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
        let senses: Rc<RefCell<Vec<[u32; 4]>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let st = Rc::clone(&stalls);
            um.stub_on(b.sym("stock_usb_stall_ep"), move |c| {
                st.borrow_mut().push(c.r[0]);
                Some(0)
            });
        }
        {
            let sn = Rc::clone(&senses);
            um.stub_on(b.sym("stock_usb_set_sense"), move |c| {
                sn.borrow_mut().push([c.r[0], c.r[1], c.r[2], c.r[3]]);
                Some(0)
            });
        }
        let cdb_va = 0xA1BF_0000u32;
        let cbw_va = 0xA1BF_0020u32;
        let res_va = 0xA1BF_0040u32;
        let lun_va = 0xA1BF_0060u32;
        let run_def = |um: &mut Machine, len: u32, flags: u8| -> Result<u32, String> {
            um.cpu.w32(res_va, len);
            um.cpu.w8(cbw_va + 0x0C, flags);
            let sp = STACK.1 - 0x200;
            um.cpu.w32(sp, cdb_va);
            um.cpu.w32(sp + 4, cbw_va);
            um.cpu.r[0] = cdb_va;
            um.cpu.r[1] = lun_va;
            um.cpu.r[2] = res_va;
            um.cpu.r[13] = sp;
            um.cpu.r[14] = 0xDEAD_BEE1;
            um.cpu.branch_exchange(usb_def_fn | 1);
            um.cpu.run(0xDEAD_BEE0, 256)?;
            if um.cpu.r[13] != sp {
                return Err(format!("usb_scsi_default_hook SP drift: {:#x} != {sp:#x}", um.cpu.r[13]));
            }
            Ok(um.cpu.r[0])
        };

        // Hn (0x35 SYNCHRONIZE CACHE(10), len=0, IN & OUT): must NOT stall Bulk IN
        let r_hn_out = run_def(&mut um, 0, 0x00)?;
        let r_hn_in = run_def(&mut um, 0, 0x80)?;
        // Ho (len=512, OUT): must NOT stall Bulk IN (caller stalls Bulk OUT)
        let r_ho = run_def(&mut um, 512, 0x00)?;
        // Hi (len=36, IN): MUST stall EP 5 (Bulk IN)
        let r_hi = run_def(&mut um, 36, 0x80)?;
        r.eq(
            (r_hn_out, r_hn_in, r_ho, r_hi, stalls.borrow().clone(), senses.borrow().clone()),
            (
                1,
                1,
                1,
                1,
                vec![5],
                vec![[lun_va, 5, 0x20, 0]; 4],
            ),
            "usb_scsi_default_hook: Hn & Ho never stall EP5, Hi stalls EP5, all set sense 05/20/00 & fail",
        );

        // 0x1E PREVENT ALLOW MEDIUM REMOVAL: no-data ALLOW -> GOOD + sense cleared (0/0/0); PREVENT or nonzero residue -> stock 05/24/00
        stalls.borrow_mut().clear();
        senses.borrow_mut().clear();
        um.cpu.w32(res_va, 0);
        um.cpu.w8(cdb_va + 4, 0x00); // ALLOW
        let r_allow = um.call(usb_prev_fn, &[cdb_va, lun_va, res_va])?;
        um.cpu.w8(cdb_va + 4, 0x01); // PREVENT
        let r_prevent = um.call(usb_prev_fn, &[cdb_va, lun_va, res_va])?;
        um.cpu.w32(res_va, 4);
        um.cpu.w8(cdb_va + 4, 0x00); // ALLOW with unexpected data phase
        let r_bad_len = um.call(usb_prev_fn, &[cdb_va, lun_va, res_va])?;
        r.eq(
            (r_allow, r_prevent, r_bad_len, stalls.borrow().clone(), senses.borrow().clone()),
            (0, 1, 1, vec![], vec![[lun_va, 0, 0, 0], [lun_va, 5, 0x24, 0], [lun_va, 5, 0x24, 0]]),
            "usb_scsi_prevent_hook: valid no-data ALLOW -> GOOD + NO SENSE; PREVENT & nonzero residue -> stock 05/24/00",
        );

        // end-to-end through the real stock CBW dispatcher (real stack frame, real stock_usb_set_sense, real EP1 OUT stall)
        let mut dm = Machine::new(&b.img, 0);
        let dstalls: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let st = Rc::clone(&dstalls);
            dm.stub_on(b.sym("stock_usb_stall_ep"), move |c| {
                st.borrow_mut().push(c.r[0]);
                Some(0)
            });
        }
        let dispatch_va = s.usb_scsi_def_bl - 0x214;
        let vtbl_hdr = s.usb_scsi_prev_vt - 0x24; // active LUN byte at +0, filter count word at +0xC
        let lun0 = s.usb_lun_base;
        dm.cpu.w8(vtbl_hdr, 0);
        dm.cpu.w32(vtbl_hdr + 0x0C, 0);
        let run_cbw = |dm: &mut Machine, op: u8, cdb4: u8, len: u32, flags: u8| -> Result<(u32, u32, [u8; 4]), String> {
            dm.cpu.write_bytes(cbw_va, &[0u8; 32]);
            dm.cpu.w32(cbw_va + 0x08, len); // dCBWDataTransferLength (already host-endian in dispatcher struct)
            dm.cpu.w8(cbw_va + 0x0C, flags); // bmCBWFlags
            dm.cpu.w8(cbw_va + 0x0D, 0); // LUN 0
            dm.cpu.w8(cbw_va + 0x0F, op); // CBWCB[0]
            dm.cpu.w8(cbw_va + 0x13, cdb4); // CBWCB[4]
            dm.cpu.w32(res_va, 0xDEAD_BEEF);
            let rc = dm.call(dispatch_va, &[cbw_va, res_va])?;
            let sense = [dm.cpu.r8(lun0 + 0x0A), dm.cpu.r8(lun0 + 0x0F), dm.cpu.r8(lun0 + 0x14), dm.cpu.r8(lun0 + 0x15)];
            Ok((rc, dm.cpu.r32(res_va), sense))
        };
        // 0x35 SYNCHRONIZE CACHE(10) Hn: fail 05/20/00, zero stalls
        let (rc_35, res_35, sn_35) = run_cbw(&mut dm, 0x35, 0, 0, 0x00)?;
        let st_35 = dstalls.borrow().clone();
        dstalls.borrow_mut().clear();
        // unknown 0x99 Hi (len=36, IN): fail 05/20/00, EP5 IN stall only
        let (rc_hi, res_hi, sn_hi) = run_cbw(&mut dm, 0x99, 0, 36, 0x80)?;
        let st_hi = dstalls.borrow().clone();
        dstalls.borrow_mut().clear();
        // unknown 0x99 Ho (len=512, OUT): fail 05/20/00, stock post-call stalls EP1 OUT only (never EP5)
        let (rc_ho, res_ho, sn_ho) = run_cbw(&mut dm, 0x99, 0, 512, 0x00)?;
        let st_ho = dstalls.borrow().clone();
        dstalls.borrow_mut().clear();
        // 0x1E ALLOW Hn right after failure: GOOD (0), zero stalls, sense cleared to 00/00/00
        let (rc_allow, res_allow, sn_allow) = run_cbw(&mut dm, 0x1E, 0x00, 0, 0x00)?;
        let st_allow = dstalls.borrow().clone();
        dstalls.borrow_mut().clear();
        // 0x1E PREVENT Hn: fail 05/24/00
        let (rc_prev, res_prev, sn_prev) = run_cbw(&mut dm, 0x1E, 0x01, 0, 0x00)?;
        r.eq(
            (
                (rc_35, res_35, sn_35, st_35),
                (rc_hi, res_hi, sn_hi, st_hi),
                (rc_ho, res_ho, sn_ho, st_ho),
                (rc_allow, res_allow, sn_allow, st_allow),
                (rc_prev, res_prev, sn_prev),
            ),
            (
                (1, 0, [5, 0x0A, 0x20, 0], vec![]),
                (1, 36, [5, 0x0A, 0x20, 0], vec![5]),
                (1, 512, [5, 0x0A, 0x20, 0], vec![1]),
                (0, 0, [0, 0x0A, 0, 0], vec![]),
                (1, 0, [5, 0x0A, 0x24, 0]),
            ),
            "stock CBW dispatcher end-to-end: 0x35 Hn (no stall), 0x99 Hi (EP5), 0x99 Ho (EP1 only), 0x1E ALLOW (GOOD + clear sense), 0x1E PREVENT (05/24/00)",
        );
    }

    // usb ptp (ios native transfer): descriptors, mode selector, EP0 Still Image requests, reset/disconnect class 3,
    // native DCF folder hierarchy (DCIM -> DCF folders -> files), 64 KiB GetPartialObject chunks, DeviceInfo & 64-bit StorageInfo
    r.check(
        b.stock.u16(s.usb_ptp_fsin_int) == 0x1E00
            && b.img.u16(s.usb_ptp_fsin_int) == 0x0000
            && b.stock.u16(s.usb_ptp_fsout_int) == 0x1E00
            && b.img.u16(s.usb_ptp_fsout_int) == 0x0000
            && b.stock.u16(s.usb_ptp_hsin_int) == 0x0A00
            && b.img.u16(s.usb_ptp_hsin_int) == 0x0000
            && b.stock.u16(s.usb_mode1_arg) == 0x2001
            && b.img.u16(s.usb_mode1_arg) == 0x2000
            && b.stock.u16(s.usb_ptp_gpo_chunk_sh) == 0x02BF
            && b.img.u16(s.usb_ptp_gpo_chunk_sh) == 0x043F,
        "USB PTP descriptors zero bulk bInterval, mode 1 uses pure PTP (class 3), GetPartialObject chunks raised to 64 KiB",
    );
    let usb_mode_fn = b.sym("usb_mode_hook");
    let usb_ep0_fn = b.sym("usb_ep0_class_req_hook");
    let usb_rst_fn = b.sym("usb_ptp_reset_hook");
    let ptp_gno_fn = b.sym("ptp_get_num_objects_hook");
    let ptp_goh_fn = b.sym("ptp_get_object_handles_hook");
    let ptp_goi_fn = b.sym("ptp_get_object_info_hook");
    let ptp_goi_send_fn = b.sym("ptp_send_object_info_hook");
    let ptp_gpo_first_fn = b.sym("ptp_gpo_first_chunk_hook");
    let ptp_gdi_fn = b.sym("ptp_get_devinfo_hook");
    let ptp_gsi_fn = b.sym("ptp_get_storage_info_hook");
    let ptp_def_fn = b.sym("ptp_default_hook");
    r.check(
        b.stock.bl_target(s.usb_mode_bl) == Some(s.usb_get_mode_fn)
            && b.img.bl_target(s.usb_mode_bl) == Some(usb_mode_fn)
            && s.usb_ep0_cls_bls.iter().all(|&a| b.stock.bl_target(a) == Some(s.usb_ep0_cls_fn) && b.img.bl_target(a) == Some(usb_ep0_fn))
            && b.img.bl_target(s.usb_rst_ptp_chk) == Some(usb_rst_fn)
            && b.img.bl_target(s.usb_disc_ptp_chk) == Some(usb_rst_fn)
            && b.stock.bl_target(s.usb_ptp_gno_bl) == Some(s.usb_ptp_gno_fn)
            && b.img.bl_target(s.usb_ptp_gno_bl) == Some(ptp_gno_fn)
            && b.stock.bl_target(s.usb_ptp_goh_bl) == Some(s.usb_ptp_goh_fn)
            && b.img.bl_target(s.usb_ptp_goh_bl) == Some(ptp_goh_fn)
            && b.stock.bl_target(s.usb_ptp_goi_bl) == Some(s.usb_ptp_goi_fn)
            && b.img.bl_target(s.usb_ptp_goi_bl) == Some(ptp_goi_fn)
            && b.stock.bl_target(s.usb_ptp_goi_send_bl) == Some(s.usb_ptp_send_data)
            && b.img.bl_target(s.usb_ptp_goi_send_bl) == Some(ptp_goi_send_fn)
            && b.stock.bl_target(s.usb_ptp_gpo_first_bl) == Some(s.usb_ptp_chunk_fn)
            && b.img.bl_target(s.usb_ptp_gpo_first_bl) == Some(ptp_gpo_first_fn)
            && b.stock.bl_target(s.usb_ptp_gdi_bl) == Some(s.usb_ptp_gdi_fn)
            && b.img.bl_target(s.usb_ptp_gdi_bl) == Some(ptp_gdi_fn)
            && b.stock.bl_target(s.usb_ptp_gsi_bl) == Some(s.usb_ptp_gsi_fn)
            && b.img.bl_target(s.usb_ptp_gsi_bl) == Some(ptp_gsi_fn)
            && b.stock.bl_target(s.usb_ptp_def_bl) == Some(s.usb_ptp_def_fn)
            && b.img.bl_target(s.usb_ptp_def_bl) == Some(ptp_def_fn),
        "USB PTP hooks wired across all 14 call sites (mode, 3x EP0, reset/disc, GNO, GOH, GOI, GOI send, GPO chunk, GDI, GSI, default bridge)",
    );
    {
        let mut pm = Machine::new(&b.img, 0);
        // 1. usb_mode_hook: NVRAM 0=MSC, 1=PTP, factory stock mode 2 preserved
        let nv_set_usb = b.sym("nv_set_usb_mode");
        let stock_mode = Rc::new(RefCell::new(0u32));
        {
            let sm = Rc::clone(&stock_mode);
            pm.stub_on(s.usb_get_mode_fn, move |_| Some(*sm.borrow()));
        }
        pm.call(nv_set_usb, &[0])?;
        let m0 = pm.call(usb_mode_fn, &[])?;
        pm.call(nv_set_usb, &[1])?;
        let m1 = pm.call(usb_mode_fn, &[])?;
        *stock_mode.borrow_mut() = 2;
        let m2 = pm.call(usb_mode_fn, &[])?;
        r.eq((m0, m1, m2), (0, 1, 2), "usb_mode_hook: returns NVRAM 0 (MSC) / 1 (PTP) and preserves stock factory mode 2");

        // 2. usb_ep0_class_req_hook: MSC pass-through; PTP (class 2 & 3) handles 0x67, 0x66, 0x64 and stalls unknown
        let msc_pass = Rc::new(RefCell::new(0u32));
        let ptp_resets = Rc::new(RefCell::new(0u32));
        {
            let mp = Rc::clone(&msc_pass);
            pm.stub_on(s.usb_ep0_cls_fn, move |_| {
                *mp.borrow_mut() += 1;
                Some(0)
            });
            let pr = Rc::clone(&ptp_resets);
            pm.stub_on(s.usb_ptp_reset_fn, move |_| {
                *pr.borrow_mut() += 1;
                Some(0)
            });
        }
        let setup_va = 0xA038_0200u32;
        let buf_va = 0xA038_0220u32;
        let rlen_va = 0xA038_0240u32;
        // class 1 (MSC) -> pass-through
        pm.cpu.w32(s.usb_class_state + 4, 1);
        pm.cpu.write_bytes(setup_va, &[0xA1, 0xFE, 0, 0, 0, 0, 0, 1]);
        let r_msc = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 3 (pure PTP): 0x67 GetDeviceStatus wLength=4
        pm.cpu.w32(s.usb_class_state + 4, 3);
        pm.cpu.write_bytes(setup_va, &[0xA1, 0x67, 0, 0, 0, 0, 0, 4]);
        pm.cpu.write_bytes(buf_va, &[0xAA; 4]);
        pm.cpu.w16(rlen_va, 0);
        let r_67 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        let d_67 = [pm.u8(buf_va), pm.u8(buf_va + 1), pm.u8(buf_va + 2), pm.u8(buf_va + 3)];
        let l_67 = pm.u16(rlen_va);
        // class 3: 0x66 DeviceReset -> calls stock_ptp_reset
        pm.cpu.write_bytes(setup_va, &[0x21, 0x66, 0, 0, 0, 0, 0, 0]);
        let r_66 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 2: 0x64 Cancel wLength=6 -> 0
        pm.cpu.w32(s.usb_class_state + 4, 2);
        pm.cpu.write_bytes(setup_va, &[0x21, 0x64, 0, 0, 0, 0, 0, 6]);
        let r_64 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 3: unknown 0x65 -> -1 (STALL)
        pm.cpu.w32(s.usb_class_state + 4, 3);
        pm.cpu.write_bytes(setup_va, &[0xA1, 0x65, 0, 0, 0, 0, 0, 4]);
        let r_unk = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        r.eq(
            (r_msc, *msc_pass.borrow(), r_67, d_67, l_67, r_66, *ptp_resets.borrow(), r_64, r_unk),
            (0, 1, 0, [0x04, 0x00, 0x01, 0x20], 4, 0, 1, 0, 0xFFFF_FFFF),
            "usb_ep0_class_req_hook: MSC pass-through, PTP 0x67->OK(4B), 0x66->ptp_reset, 0x64->OK, unknown->STALL(-1)",
        );

        // 3. usb_ptp_reset_hook: resets for class 2 & 3, ignores class 1
        *ptp_resets.borrow_mut() = 0;
        pm.cpu.w8(s.usb_class_state + 2, 0x55);
        pm.call(usb_rst_fn, &[1, s.usb_class_state])?;
        let c1_st = (pm.u8(s.usb_class_state + 2), *ptp_resets.borrow());
        pm.call(usb_rst_fn, &[3, s.usb_class_state])?;
        let c3_st = (pm.u8(s.usb_class_state + 2), *ptp_resets.borrow());
        pm.cpu.w8(s.usb_class_state + 2, 0x77);
        pm.call(usb_rst_fn, &[2, s.usb_class_state])?;
        let c2_st = (pm.u8(s.usb_class_state + 2), *ptp_resets.borrow());
        r.eq((c1_st, c3_st, c2_st), ((0x55, 0), (0, 1), (0, 2)), "usb_ptp_reset_hook: clears class_state[2] and resets PTP for class 2 & 3 only");

        // 4. PTP 1.0 folder hierarchy: GetNumObjects (0x1006), GetObjectHandles (0x1007), GetObjectInfo (0x1008),
        //    ParentObject patching, and 64 KiB GetPartialObject first-chunk clamp
        let dcf_base = 0xA030_0000u32;
        let handles_va = 0xA036_0000u32;
        let tx_va = 0xA038_1000u32;
        let rx_va = 0xA038_2000u32;
        pm.cpu.w32(s.usb_ptp_state + 0x14, dcf_base);
        pm.cpu.w32(s.usb_ptp_state + 0x18, tx_va);
        pm.cpu.w32(s.usb_ptp_state + 0x1C, rx_va);
        pm.cpu.w32(s.usb_ptp_state + 0x6C, handles_va);
        pm.cpu.w32(s.usb_ptp_state + 0x30, 3); // 3 folders
        pm.cpu.w32(s.usb_ptp_state + 0x34, 1 << 16);
        // folder 1: start=0, count=2; folder 2: empty (start=-1, count=0); folder 3: start=2, count=3 (middle handle 0 skipped)
        pm.cpu.w16(dcf_base + 0x37D40 + 4 + 0x14, 0);
        pm.cpu.w16(dcf_base + 0x37D40 + 4 + 0x16, 2);
        pm.cpu.w16(dcf_base + 0x37D40 + 8 + 0x14, 0xFFFF);
        pm.cpu.w16(dcf_base + 0x37D40 + 8 + 0x16, 0);
        pm.cpu.w16(dcf_base + 0x37D40 + 12 + 0x14, 2);
        pm.cpu.w16(dcf_base + 0x37D40 + 12 + 0x16, 3);
        let test_handles = [0x0001_0001u32, 0x0001_0002, 0x0003_0001, 0, 0x0003_0002];
        for (i, &h) in test_handles.iter().enumerate() {
            pm.cpu.w32(handles_va + (i as u32) * 16, h);
        }

        let sent_lens: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
        let sent_resps: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
        let gno_resps: Rc<RefCell<Vec<(u32, u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        let stock_goi_calls = Rc::new(RefCell::new(0u32));
        {
            let sl = Rc::clone(&sent_lens);
            pm.stub_on(s.usb_ptp_send_data, move |c| {
                sl.borrow_mut().push(c.r[0]);
                Some(0)
            });
            let sr = Rc::clone(&sent_resps);
            pm.stub_on(s.usb_ptp_send_resp, move |c| {
                sr.borrow_mut().push(c.r[0]);
                Some(0)
            });
            let gr = Rc::clone(&gno_resps);
            pm.stub_on(s.usb_ptp_send_resp_ex, move |c| {
                gr.borrow_mut().push((c.r[0], c.r[1], c.r[2]));
                Some(0)
            });
            let sgc = Rc::clone(&stock_goi_calls);
            pm.stub_on(s.usb_ptp_goi_fn, move |_| {
                *sgc.borrow_mut() += 1;
                Some(0)
            });
            pm.cpu.stub(s.usb_dcf_select, Some(0));
            pm.stub_on(s.usb_dcf_get_path, |c| {
                // return real FAT path for folder 1; fail for folder 3 to test DCF fallback ("102SIGMA")
                if c.r[0] == 0x0001_0001 {
                    c.write_bytes(c.r[2], b"A:/DCIM/100SIGMA/SDIM0001.JPG\0");
                    Some(0)
                } else {
                    Some(0xFFFF_FFFF)
                }
            });
            pm.cpu.stub(s.usb_ptp_disk_init, Some(0));
            pm.stub_on(s.usb_ptp_disk_stat, |c| {
                // 64 GB SDXC: 32 KiB clusters, 2_000_000 total (65_536_000_000 B > 4 GiB), 1_500_000 free (49_152_000_000 B)
                c.w32(c.r[1], 32768);
                c.w32(c.r[2], 2_000_000);
                c.w32(c.r[3], 1_500_000);
                Some(0)
            });
        }

        let query_goh = |pm: &mut Machine, sid: u32, fmt: u32, parent: u32| -> Result<PtpQueryResult, String> {
            sent_lens.borrow_mut().clear();
            sent_resps.borrow_mut().clear();
            gno_resps.borrow_mut().clear();
            pm.cpu.w16(s.usb_ptp_state + 0x0C, 3);
            pm.cpu.write_bytes(rx_va + 0x0C, &sid.to_le_bytes());
            pm.cpu.write_bytes(rx_va + 0x10, &fmt.to_le_bytes());
            pm.cpu.write_bytes(rx_va + 0x14, &parent.to_le_bytes());
            pm.call(ptp_goh_fn, &[])?;
            let sl = sent_lens.borrow().clone();
            let sr = sent_resps.borrow().clone();
            let handles = if sl.is_empty() {
                vec![]
            } else {
                let cnt = u32::from_le_bytes([pm.u8(tx_va + 0x0C), pm.u8(tx_va + 0x0D), pm.u8(tx_va + 0x0E), pm.u8(tx_va + 0x0F)]);
                (0..cnt)
                    .map(|i| u32::from_le_bytes([pm.u8(tx_va + 0x10 + i * 4), pm.u8(tx_va + 0x11 + i * 4), pm.u8(tx_va + 0x12 + i * 4), pm.u8(tx_va + 0x13 + i * 4)]))
                    .collect()
            };
            pm.call(ptp_gno_fn, &[])?;
            Ok((handles, sl, sr, gno_resps.borrow().clone()))
        };

        // all objects (parent=0): DCIM -> DCF folders -> files (parent-before-child)
        let q_all = query_goh(&mut pm, 0x0001_0001, 0, 0)?;
        // root only (parent=0xFFFFFFFF): DCIM only
        let q_root = query_goh(&mut pm, 0x0001_0001, 0, 0xFFFF_FFFF)?;
        // DCIM children: non-empty DCF folders (1 & 3; empty folder 2 skipped)
        let q_dcim = query_goh(&mut pm, 0x0001_0001, 0, 0x1000_0000)?;
        // folder 1 children: files in folder 1 only
        let q_f1 = query_goh(&mut pm, 0x0001_0001, 0, 0x0001_0000)?;
        // format=0x3001 (Association): folders only; format=0x300A (AVI): files only
        let q_assoc = query_goh(&mut pm, 0x0001_0001, 0x3001, 0)?;
        let q_avi = query_goh(&mut pm, 0x0001_0001, 0x300A, 0)?;
        // invalid parent (empty folder 2) -> 0x201A; invalid storage -> 0x2008
        let q_badp = query_goh(&mut pm, 0x0001_0001, 0, 0x0002_0000)?;
        let q_bads = query_goh(&mut pm, 0x0002_0001, 0, 0)?;
        r.eq(
            (q_all, q_root, q_dcim, q_f1, q_assoc, q_avi, q_badp.2, q_bads.2),
            (
                (vec![0x1000_0000, 0x0001_0000, 0x0003_0000, 0x0001_0001, 0x0001_0002, 0x0003_0001, 0x0003_0002], vec![32], vec![0x2001], vec![(1, 0x2001, 7)]),
                (vec![0x1000_0000], vec![8], vec![0x2001], vec![(1, 0x2001, 1)]),
                (vec![0x0001_0000, 0x0003_0000], vec![12], vec![0x2001], vec![(1, 0x2001, 2)]),
                (vec![0x0001_0001, 0x0001_0002], vec![12], vec![0x2001], vec![(1, 0x2001, 2)]),
                (vec![0x1000_0000, 0x0001_0000, 0x0003_0000], vec![16], vec![0x2001], vec![(1, 0x2001, 3)]),
                (vec![0x0001_0001, 0x0001_0002, 0x0003_0001, 0x0003_0002], vec![20], vec![0x2001], vec![(1, 0x2001, 4)]),
                vec![0x201A],
                vec![0x2008],
            ),
            "ptp_get_object_handles/num_objects: full ISO 15740 hierarchy (DCIM->DCF->files), 3-param filtering & error codes",
        );

        // GetObjectInfo: synthetic 0x3001 Association for DCIM & DCF folders (FAT path + fallback), delegation & ParentObject patch for files
        let parse_assoc = |pm: &Machine, len: usize| -> (u16, u32, u16, String) {
            let buf: Vec<u8> = (0..len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let fmt = u16::from_le_bytes(buf[4..6].try_into().unwrap());
            let par = u32::from_le_bytes(buf[0x26..0x2A].try_into().unwrap());
            let atype = u16::from_le_bytes(buf[0x2A..0x2C].try_into().unwrap());
            let name: String = buf[0x34..].iter().copied().filter(|&b| (0x20..0x7F).contains(&b)).map(char::from).collect();
            (fmt, par, atype, name)
        };
        sent_lens.borrow_mut().clear();
        sent_resps.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x1000_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_dcim = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_lens.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x0001_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_f1 = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_lens.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x0003_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_f3 = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_resps.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x0002_0000u32.to_le_bytes()); // empty folder -> InvalidObjectHandle
        pm.call(ptp_goi_fn, &[])?;
        let bad_dir_resp = sent_resps.borrow().clone();

        sent_resps.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x2000_0001u32.to_le_bytes()); // unpopulated EOS handle -> InvalidObjectHandle (never falls through to DCF 0)
        pm.call(ptp_goi_fn, &[])?;
        let bad_eos_resp = sent_resps.borrow().clone();
        r.eq(
            (bad_eos_resp, *stock_goi_calls.borrow()),
            (vec![0x2009], 0),
            "ptp_get_object_info_hook: unpopulated 0x2000000x EOS handle returns 0x2009 InvalidObjectHandle without stock fallthrough",
        );

        pm.cpu.write_bytes(rx_va + 0x0C, &0x0003_0002u32.to_le_bytes()); // real file -> delegates to stock_ptp_get_object_info
        pm.call(ptp_goi_fn, &[])?;
        // ptp_send_object_info_hook patches ParentObject (+0x26) on stock file ObjectInfo to folder handle (0x0003_0000)
        pm.cpu.write_bytes(tx_va + 0x0C + 0x26, &0u32.to_le_bytes());
        pm.call(ptp_goi_send_fn, &[0x50])?;
        let patched_parent = u32::from_le_bytes([
            pm.u8(tx_va + 0x0C + 0x26),
            pm.u8(tx_va + 0x0C + 0x27),
            pm.u8(tx_va + 0x0C + 0x28),
            pm.u8(tx_va + 0x0C + 0x29),
        ]);
        r.eq(
            (info_dcim, info_f1, info_f3, bad_dir_resp, *stock_goi_calls.borrow(), patched_parent),
            (
                (0x3001, 0, 1, "DCIM".to_owned()),
                (0x3001, 0x1000_0000, 1, "100SIGMA".to_owned()),
                (0x3001, 0x1000_0000, 1, "102SIGMA".to_owned()),
                vec![0x2009],
                1,
                0x0003_0000,
            ),
            "ptp_get_object_info/send_object_info: Association info (DCIM, 100SIGMA, fallback 102SIGMA) & file ParentObject patch",
        );

        // GetPartialObject first-chunk clamp through real stock stock_ptp_chunk_clamp
        let rem_va = 0xA038_0280u32;
        pm.cpu.w32(rem_va, 1_000_000);
        let c_big = pm.call(ptp_gpo_first_fn, &[0x3F4, rem_va])?;
        let rem_after_big = pm.u32(rem_va);
        pm.cpu.w32(rem_va, 500);
        let c_small = pm.call(ptp_gpo_first_fn, &[0x3F4, rem_va])?;
        let rem_after_small = pm.u32(rem_va);
        r.eq(
            (c_big, rem_after_big, c_small, rem_after_small),
            (0xFFF4, 1_000_000 - 0xFFF4, 500, 0),
            "ptp_gpo_first_chunk_hook: raises GetPartialObject first chunk from 1 KiB (0x3F4) to 64 KiB - 12B (0xFFF4)",
        );

        // 5. ptp_get_devinfo_hook & ptp_get_storage_info_hook
        sent_lens.borrow_mut().clear();
        sent_resps.borrow_mut().clear();
        pm.call(ptp_gdi_fn, &[])?;
        let gdi_len = sent_lens.borrow()[0] as usize;
        let gdi: Vec<u8> = (0..gdi_len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
        let ops_cnt = u32::from_le_bytes(gdi[11..15].try_into().unwrap());
        let last_op = u16::from_le_bytes(gdi[35..37].try_into().unwrap());
        let fmts_cnt = u32::from_le_bytes(gdi[49..53].try_into().unwrap());
        let first_fmt = u16::from_le_bytes(gdi[53..55].try_into().unwrap());
        let gdi_ascii: String = gdi.iter().copied().filter(|&b| (0x20..0x7F).contains(&b)).map(char::from).collect();
        let exp_model = match b.img.model {
            CameraModel::Dp1m => "SIGMA DP1 Merrill",
            CameraModel::Dp2m => "SIGMA DP2 Merrill",
            CameraModel::Dp3m => "SIGMA DP3 Merrill",
        };
        r.check(
            gdi_len == 163
                && ops_cnt == 11
                && last_op == 0x101B
                && fmts_cnt == 3
                && first_fmt == 0x3001
                && sent_resps.borrow().as_slice() == [0x2001]
                && gdi_ascii.contains("SIGMA Corporation")
                && gdi_ascii.contains(exp_model)
                && gdi_ascii.contains("00000001")
                && !gdi_ascii.contains("       "),
            format!("ptp_get_devinfo_hook: 163B clean PTP 1.0 DeviceInfo (11 ops, 3 fmts incl. 0x3001, trimmed {exp_model}, OK)"),
        );

        // GetStorageInfo: bad StorageID -> 0x2008; valid 0x00010001 -> ReadOnly(1), 64-bit capacity/free + "SD Card" + 0x2001
        sent_lens.borrow_mut().clear();
        sent_resps.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x0002_0001u32.to_le_bytes());
        pm.call(ptp_gsi_fn, &[])?;
        let bad_sid = (sent_lens.borrow().clone(), sent_resps.borrow().clone());
        sent_resps.borrow_mut().clear();
        pm.cpu.write_bytes(rx_va + 0x0C, &0x0001_0001u32.to_le_bytes());
        pm.call(ptp_gsi_fn, &[])?;
        let gsi_len = sent_lens.borrow()[0] as usize;
        let gsi: Vec<u8> = (0..gsi_len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
        let access_cap = u16::from_le_bytes(gsi[4..6].try_into().unwrap());
        let cap64 = u64::from_le_bytes(gsi[6..14].try_into().unwrap());
        let free64 = u64::from_le_bytes(gsi[14..22].try_into().unwrap());
        let gsi_ascii: String = gsi[26..].iter().copied().filter(|&b| (0x20..0x7F).contains(&b)).map(char::from).collect();
        r.eq(
            (bad_sid, access_cap, cap64, free64, gsi_ascii.as_str(), sent_resps.borrow().clone()),
            ((vec![], vec![0x2008]), 1, 65_536_000_000u64, 49_152_000_000u64, "SD Card", vec![0x2001]),
            "ptp_get_storage_info_hook: rejects bad StorageID (0x2008), reports Read-Only (1), 64-bit SDXC sizes & \"SD Card\"",
        );

        // 6. ptp_default_hook: on-camera USB/PTP debug & control bridge (0x9501..0x9504 + 0x2005 fallback)
        let act_log: Rc<RefCell<Vec<(u32, u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        {
            pm.cpu.stub(b.sym("app_get_ms"), Some(123_456));
            pm.cpu.stub(s.ui_screen_id, Some(0x15));
            pm.cpu.stub(s.get_cm, Some(14));
            pm.cpu.stub(s.get_grid, Some(7));
            pm.cpu.stub(s.get_expo_mode, Some(2));
            pm.cpu.stub(b.sym("stock_get_exp_comp"), Some(18));
            pm.cpu.stub(b.sym("stock_get_focus_mode"), Some(1));
            pm.cpu.stub(b.sym("stock_focus_get_pos"), Some(4321));
            pm.stub_on(b.sym("stock_bat_mv"), |c| {
                c.w16(c.r[0], 3920);
                Some(0)
            });
            pm.stub_on(b.sym("stock_imager_temp"), |c| {
                c.w8(c.r[0], 31);
                Some(0)
            });
            pm.cpu.stub(b.sym("stock_shutter_cnt"), Some(4201));
            let lv_va = b.sym("lv_planes");
            pm.cpu.w32(lv_va, 0xA240_0000);
            pm.cpu.w32(lv_va + 4, 0xA245_0000);
            pm.cpu.w32(lv_va + 8, 0xA247_0000);
            pm.cpu.w32(lv_va + 12, 99);
            let al = Rc::clone(&act_log);
            pm.stub_on(b.sym("stock_screen_goto"), move |c| {
                al.borrow_mut().push((1, c.r[0], 0));
                Some(0)
            });
            let al = Rc::clone(&act_log);
            pm.stub_on(s.screen_post, move |c| {
                al.borrow_mut().push((2, c.r[0], c.r[1]));
                Some(0)
            });
            let al = Rc::clone(&act_log);
            pm.stub_on(b.sym("stock_afif_move_relative"), move |c| {
                al.borrow_mut().push((3, c.r[0], c.r[1]));
                Some(0)
            });
            let al = Rc::clone(&act_log);
            pm.stub_on(b.sym("stock_lv_refresh"), move |_| {
                al.borrow_mut().push((4, 0, 0));
                Some(0)
            });
        }
        let call_dbg = |pm: &mut Machine, op: u16, params: &[u32]| -> Result<(Vec<u32>, Vec<u32>), String> {
            sent_lens.borrow_mut().clear();
            sent_resps.borrow_mut().clear();
            pm.cpu.w16(rx_va + 0x06, op); // stock dispatcher byte-swaps rx+6 to native BE before dispatch
            pm.cpu.w16(s.usb_ptp_state + 0x0C, params.len() as u16);
            for (i, &p) in params.iter().enumerate() {
                pm.cpu.write_bytes(rx_va + 0x0C + 4 * i as u32, &p.to_le_bytes());
            }
            pm.call(ptp_def_fn, &[])?;
            Ok((sent_lens.borrow().clone(), sent_resps.borrow().clone()))
        };
        // 0x9501 Dp2mInfo (84B: 18 base fields + bat_mv, imager_temp, shutter_cnt)
        let (info_lens, info_resps) = call_dbg(&mut pm, 0x9501, &[])?;
        let mut info_w = [0u32; 21];
        for (i, slot) in info_w.iter_mut().enumerate() {
            let off = tx_va + 0x0C + 4 * i as u32;
            *slot = u32::from_le_bytes([pm.u8(off), pm.u8(off + 1), pm.u8(off + 2), pm.u8(off + 3)]);
        }
        let exp_ver = match b.img.model {
            CameraModel::Dp1m => 0x3134,
            CameraModel::Dp2m => 0x3235,
            CameraModel::Dp3m => 0x3332,
        };
        r.eq(
            (info_lens, info_resps, info_w),
            (
                vec![84],
                vec![0x2001],
                [
                    0x314D_3244, exp_ver, 123_456, 0x15, 14, 7, 2, 18, 1, 4321,
                    s.nv_block, s.clut, 0xA213_0000, 0xA21D_8C00, 0xA240_0000, 0xA245_0000, 0xA247_0000, 99,
                    3920, 31, 4201,
                ],
            ),
            "ptp_default_hook (0x9501 Dp2mInfo): 84B live telemetry (incl. battery mV, temp, shutter count) & buffer snapshot",
        );
        // 0x9502 Dp2mReadMem: SDRAM read + bounds/alignment rejections
        let sample_va = 0xA1E0_0100u32;
        pm.cpu.write_bytes(sample_va, b"SIGMA-MERRILL-OK");
        let (rd_ok_l, rd_ok_r) = call_dbg(&mut pm, 0x9502, &[sample_va, 16, 0])?;
        let rd_bytes: Vec<u8> = (0..16).map(|i| pm.u8(tx_va + 0x0C + i)).collect();
        let (_, rd_bad_zero) = call_dbg(&mut pm, 0x9502, &[sample_va, 0, 0])?;
        let (_, rd_bad_big) = call_dbg(&mut pm, 0x9502, &[sample_va, 0xFFF5, 0])?;
        let (_, rd_bad_mmio) = call_dbg(&mut pm, 0x9502, &[0xC000_0000, 4, 0])?;
        let (_, rd_bad_unmap) = call_dbg(&mut pm, 0x9502, &[0x5000_0000, 4, 0])?;
        r.eq(
            (rd_ok_l, rd_ok_r, rd_bytes.as_slice(), rd_bad_zero, rd_bad_big, rd_bad_mmio, rd_bad_unmap),
            (vec![16], vec![0x2001], b"SIGMA-MERRILL-OK".as_slice(), vec![0x201D], vec![0x201D], vec![0x201D], vec![0x201D]),
            "ptp_default_hook (0x9502 Dp2mReadMem): reads SDRAM verbatim and rejects invalid/unflagged ranges (0x201D)",
        );
        // 0x9503 Dp2mWriteMem: writable SDRAM u8/u16/u32 + rejects ROM .text (<0xA0700000), unaligned, bad width
        let wr_va = 0xA1E0_0200u32;
        pm.cpu.w32(wr_va, 0);
        pm.cpu.w32(wr_va + 4, 0);
        let (_, wr_w4) = call_dbg(&mut pm, 0x9503, &[wr_va, 0xDEAD_BEEF, 4])?;
        let (_, wr_w2) = call_dbg(&mut pm, 0x9503, &[wr_va + 4, 0x1234, 2])?;
        let (_, wr_w1) = call_dbg(&mut pm, 0x9503, &[wr_va + 6, 0xAB, 1])?;
        let (_, wr_rom) = call_dbg(&mut pm, 0x9503, &[0xA005_0000, 0, 4])?;
        let (_, wr_unalign) = call_dbg(&mut pm, 0x9503, &[wr_va + 1, 0, 4])?;
        let (_, wr_badw) = call_dbg(&mut pm, 0x9503, &[wr_va, 0, 3])?;
        r.eq(
            (wr_w4, wr_w2, wr_w1, pm.u32(wr_va), pm.u16(wr_va + 4), pm.u8(wr_va + 6), wr_rom, wr_unalign, wr_badw),
            (vec![0x2001], vec![0x2001], vec![0x2001], 0xDEAD_BEEF, 0x1234, 0xAB, vec![0x201D], vec![0x201D], vec![0x201D]),
            "ptp_default_hook (0x9503 Dp2mWriteMem): writes u8/u16/u32 in writable SDRAM and guards ROM/alignment",
        );
        // 0x9504 Dp2mAction + unknown opcode fallback -> 0x2005
        let (_, a1) = call_dbg(&mut pm, 0x9504, &[1, 0x1A, 0])?;
        let (_, a2) = call_dbg(&mut pm, 0x9504, &[2, 0x01, 0x05])?;
        let (_, a3) = call_dbg(&mut pm, 0x9504, &[3, 1, 12])?;
        let (_, a4) = call_dbg(&mut pm, 0x9504, &[4, 0, 0])?;
        let (_, a5) = call_dbg(&mut pm, 0x9504, &[5, 0, 0])?;
        let (_, ab) = call_dbg(&mut pm, 0x9504, &[99, 0, 0])?;
        let (unk_l, unk_r) = call_dbg(&mut pm, 0x95FF, &[])?;
        r.eq(
            (a1, a2, a3, a4, a5, ab, act_log.borrow().clone(), unk_l, unk_r),
            (
                vec![0x2001], vec![0x2001], vec![0x2001], vec![0x2001], vec![0x2001], vec![0x201D],
                vec![(1, 0x1A, 0), (2, 1, 5), (3, 1, 12), (4, 0, 0)],
                vec![], vec![0x2005],
            ),
            "ptp_default_hook (0x9504 Dp2mAction & fallback): dispatches actions 1..5 and returns 0x2005 for unknown ops",
        );

        // 6a. 0x9505 Dp2mFwStage (in X3F cave): BEGIN, multi-packet WRITE, SD read-back CRC-32 FINISH_VERIFY, safety guards
        {
            let sd_path = Rc::new(RefCell::new(String::new()));
            let sd_data: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
            let sd_rpos = Rc::new(RefCell::new(0usize));
            let rx_queue: Rc<RefCell<std::collections::VecDeque<Vec<u8>>>> =
                Rc::new(RefCell::new(std::collections::VecDeque::new()));
            let rx_done_cnt = Rc::new(RefCell::new(0u32));

            let sp = Rc::clone(&sd_path);
            let sd_w = Rc::clone(&sd_data);
            pm.stub_on(b.sym("stock_mdf_create"), move |c| {
                let mut p = String::new();
                let mut a = c.r[0];
                loop {
                    let ch = c.r8(a);
                    if ch == 0 || p.len() >= 64 { break; }
                    p.push(ch as char);
                    a += 1;
                }
                *sp.borrow_mut() = p;
                sd_w.borrow_mut().clear();
                Some(7)
            });
            let sd_w2 = Rc::clone(&sd_data);
            pm.stub_on(b.sym("stock_mdf_write"), move |c| {
                let (buf, len, got_va) = (c.r[1], c.r[2] as usize, c.r[3]);
                let mut v = sd_w2.borrow_mut();
                for i in 0..len {
                    v.push(c.r8(buf + i as u32));
                }
                c.w32(got_va, len as u32);
                Some(0)
            });
            let sd_rp = Rc::clone(&sd_rpos);
            pm.stub_on(b.sym("stock_mdf_open"), move |_| {
                *sd_rp.borrow_mut() = 0;
                Some(9)
            });
            let sd_r = Rc::clone(&sd_data);
            let sd_rp2 = Rc::clone(&sd_rpos);
            pm.stub_on(b.sym("stock_mdf_read"), move |c| {
                let (buf, len, got_va) = (c.r[1], c.r[2] as usize, c.r[3]);
                let v = sd_r.borrow();
                let mut pos = sd_rp2.borrow_mut();
                // Real silicon FAT read (DP2M 0xA00B8674..0xA00B869C): returns -501 (MDF_ERR_EOF) when cur_pos >= file_size.
                if *pos >= v.len() {
                    c.w32(got_va, 0);
                    return Some(-501i32 as u32);
                }
                let n = len.min(v.len() - *pos);
                for i in 0..n {
                    c.w8(buf + i as u32, v[*pos + i]);
                }
                *pos += n;
                c.w32(got_va, n as u32);
                Some(0)
            });
            pm.cpu.stub(b.sym("stock_mdf_close"), Some(0));
            pm.cpu.stub(b.sym("stock_usb_ep_maxpkt"), Some(512));
            let rq = Rc::clone(&rx_queue);
            pm.stub_on(b.sym("stock_usb_rx_packet"), move |c| {
                let dst = c.r[0];
                if let Some(pkt) = rq.borrow_mut().pop_front() {
                    for (i, &byte) in pkt.iter().enumerate() {
                        c.w8(dst + i as u32, byte);
                    }
                    Some(pkt.len() as u32)
                } else {
                    Some(0xFFFF_FFFF)
                }
            });
            let rdc = Rc::clone(&rx_done_cnt);
            pm.stub_on(b.sym("stock_usb_rx_done"), move |_| {
                *rdc.borrow_mut() += 1;
                Some(0)
            });

            let push_ptp_data = |q: &Rc<RefCell<std::collections::VecDeque<Vec<u8>>>>, payload: &[u8]| {
                let tot = (12 + payload.len()) as u32;
                let mut container = Vec::with_capacity(tot as usize);
                container.extend_from_slice(&tot.to_le_bytes());
                container.extend_from_slice(&2u16.to_le_bytes());
                container.extend_from_slice(&0x9505u16.to_le_bytes());
                container.extend_from_slice(&1u32.to_le_bytes());
                container.extend_from_slice(payload);
                for chunk in container.chunks(512) {
                    q.borrow_mut().push_back(chunk.to_vec());
                }
            };

            let model_digit = match b.img.model {
                CameraModel::Dp1m => b'1',
                CameraModel::Dp2m => b'2',
                CameraModel::Dp3m => b'3',
            };
            let mut pkg = vec![0u8; 1200];
            pkg[0..8].copy_from_slice(b"SIGMA.CO");
            pkg[8..12].copy_from_slice(&[b'D', b'P', model_digit, b'M']);
            pkg[0x70] = 0x31;
            pkg[0x80..0x88].copy_from_slice(b"FUJITSU!");
            for (i, slot) in pkg[0x88..].iter_mut().enumerate() {
                *slot = (i.wrapping_mul(37).wrapping_add(13) & 0xFF) as u8;
            }
            let mut exp_crc = 0xFFFF_FFFFu32;
            for &byte in &pkg {
                exp_crc ^= u32::from(byte);
                for _ in 0..8 {
                    let m = (exp_crc & 1).wrapping_neg();
                    exp_crc = (exp_crc >> 1) ^ (0xEDB8_8320 & m);
                }
            }
            exp_crc = !exp_crc;

            // Reject version below stock floor
            let (_, r_lowver) = call_dbg(&mut pm, 0x9505, &[1, 101, 1200])?;

            // Reject cross-model package on chunk 0
            let (_, r_beg0) = call_dbg(&mut pm, 0x9505, &[1, 200, 1200])?;
            let mut bad_pkg = pkg[..256].to_vec();
            bad_pkg[10] = if model_digit == b'2' { b'1' } else { b'2' };
            push_ptp_data(&rx_queue, &bad_pkg);
            let (_, r_badmod) = call_dbg(&mut pm, 0x9505, &[2, 0, 256])?;

            // Happy path: BEGIN -> multi-packet chunk 0 (700B = 512+200) -> wrong offset reject -> single-pkt chunk 1 (500B = 512B) -> FINISH_VERIFY
            gno_resps.borrow_mut().clear();
            let (_, r_beg) = call_dbg(&mut pm, 0x9505, &[1, 200, 1200])?;
            push_ptp_data(&rx_queue, &pkg[..700]);
            let (_, _) = call_dbg(&mut pm, 0x9505, &[2, 0, 700])?;
            let w0_resp = gno_resps.borrow().last().copied();
            push_ptp_data(&rx_queue, &pkg[700..]);
            let (_, r_badoff) = call_dbg(&mut pm, 0x9505, &[2, 704, 500])?;
            push_ptp_data(&rx_queue, &pkg[700..]);
            let (_, _) = call_dbg(&mut pm, 0x9505, &[2, 700, 500])?;
            let w1_resp = gno_resps.borrow().last().copied();

            let (fv_lens, fv_resps) = call_dbg(&mut pm, 0x9505, &[3])?;
            let fv_bytes = u32::from_le_bytes([pm.u8(tx_va + 12), pm.u8(tx_va + 13), pm.u8(tx_va + 14), pm.u8(tx_va + 15)]);
            let fv_crc = u32::from_le_bytes([pm.u8(tx_va + 16), pm.u8(tx_va + 17), pm.u8(tx_va + 18), pm.u8(tx_va + 19)]);
            let exp_path = format!("I:\\DP{}MV200.bin", char::from(model_digit));
            r.eq(
                (r_lowver, r_beg0, r_badmod, r_beg, w0_resp, r_badoff, w1_resp),
                (vec![0x201D], vec![0x2001], vec![0x201D], vec![0x2001], Some((1, 0x2001, 700)), vec![0x201D], Some((1, 0x2001, 1200))),
                "ptp_default_hook (0x9505 Dp2mFwStage guards): rejects low version, cross-model pkg, and out-of-order offset",
            );
            r.eq(
                (fv_lens, fv_resps, fv_bytes, fv_crc, sd_path.borrow().as_str(), *rx_done_cnt.borrow(), sd_data.borrow().as_slice() == pkg.as_slice()),
                (vec![8], vec![0x2001], 1200, exp_crc, exp_path.as_str(), 3, true),
                "ptp_default_hook (0x9505 Dp2mFwStage verify): model-jailed SD path, multi/single-pkt RX, bit-exact SD read-back CRC-32",
            );
        }

        // 6a2. MPU-safe MMIO whitelist (0x9502/0x9503) + 0x9506 Dp2mRegIO (live FPGA & F20 Imager RPC)
        {
            pm.cpu.w32(0x0000_0FFC, 0xCAFE_BABE);
            pm.cpu.w32(0x6000_0000, 0x1122_3344);
            pm.cpu.w32(0x7400_0000, 0x5566_7788);
            let (itcm_ok_l, itcm_ok_r) = call_dbg(&mut pm, 0x9502, &[0x0000_0FFC, 4, 0])?;
            let (_, itcm_hi_r) = call_dbg(&mut pm, 0x9502, &[0x0000_1000, 4, 0])?;
            let (isp_ok_l, isp_ok_r) = call_dbg(&mut pm, 0x9502, &[0x6000_0000, 4, 0x4D4D_494F])?;
            let (fpga_ok_l, fpga_ok_r) = call_dbg(&mut pm, 0x9502, &[0x7400_0000, 4, 0x4D4D_494F])?;
            let (_, mpu_ap0_r) = call_dbg(&mut pm, 0x9502, &[0xD000_0000, 4, 0x4D4D_494F])?;
            let (_, wr_mmio4) = call_dbg(&mut pm, 0x9503, &[0x6000_0008, 0xA5A5_5A5A, 0x4D4D_4904])?;
            let (_, wr_mmio2) = call_dbg(&mut pm, 0x9503, &[0x7400_0004, 0xBEEF, 0x4D4D_4902])?;
            let (_, wr_mmio_ap0) = call_dbg(&mut pm, 0x9503, &[0xD000_0000, 0, 0x4D4D_4904])?;
            let (_, wr_mmio_unal) = call_dbg(&mut pm, 0x9503, &[0x6000_0001, 0, 0x4D4D_4904])?;
            r.eq(
                (itcm_ok_l, itcm_ok_r, itcm_hi_r, isp_ok_l, isp_ok_r, fpga_ok_l, fpga_ok_r, mpu_ap0_r),
                (vec![4], vec![0x2001], vec![0x201D], vec![4], vec![0x2001], vec![4], vec![0x2001], vec![0x201D]),
                "ptp_default_hook (0x9502 MPU MMIO): 4 KiB ITCM clamp, ISP/FPGA MMIO read, rejects AP=0 0xD0000000",
            );
            r.eq(
                (wr_mmio4, pm.u32(0x6000_0008), wr_mmio2, pm.u16(0x7400_0004), wr_mmio_ap0, wr_mmio_unal),
                (vec![0x2001], 0xA5A5_5A5A, vec![0x2001], 0xBEEF, vec![0x201D], vec![0x201D]),
                "ptp_default_hook (0x9503 MPU MMIO): 32/16-bit MMIO write, rejects AP=0 0xD0000000 & unaligned",
            );

            // 0x9506 Dp2mRegIO: stub stock FPGA & F20 Imager read/write helpers (int fn(u32 reg, u8 *out))
            let fpga_regs = Rc::new(RefCell::new([0u8; 244]));
            let img_regs = Rc::new(RefCell::new([0u8; 251]));
            for i in 0..244 {
                fpga_regs.borrow_mut()[i] = (i as u8).wrapping_mul(3).wrapping_add(1);
            }
            for i in 0..251 {
                img_regs.borrow_mut()[i] = (i as u8).wrapping_mul(5).wrapping_add(2);
            }
            let fr_r = Rc::clone(&fpga_regs);
            pm.stub_on(b.sym("stock_fpga_read_reg"), move |c| {
                let v = fr_r.borrow()[(c.r[0] as usize) % 244];
                c.w8(c.r[1], v);
                Some(0)
            });
            let fr_w = Rc::clone(&fpga_regs);
            pm.stub_on(b.sym("stock_fpga_write_reg"), move |c| {
                fr_w.borrow_mut()[(c.r[0] as usize) % 244] = c.r[1] as u8;
                Some(0)
            });
            let ir_r = Rc::clone(&img_regs);
            pm.stub_on(b.sym("stock_imager_read_reg"), move |c| {
                let v = ir_r.borrow()[(c.r[0] as usize) % 251];
                c.w8(c.r[1], v);
                Some(0)
            });
            let ir_w = Rc::clone(&img_regs);
            pm.stub_on(b.sym("stock_imager_write_reg"), move |c| {
                ir_w.borrow_mut()[(c.r[0] as usize) % 251] = c.r[1] as u8;
                Some(0)
            });

            gno_resps.borrow_mut().clear();
            let (_, _) = call_dbg(&mut pm, 0x9506, &[1, 0x20, 0])?;
            let fr_resp = gno_resps.borrow().last().copied();
            let (_, fw_resp) = call_dbg(&mut pm, 0x9506, &[2, 0x20, 0x77])?;
            let (fd_l, fd_resp) = call_dbg(&mut pm, 0x9506, &[3, 0, 0])?;
            let fd_20 = pm.u8(tx_va + 12 + 0x20);
            gno_resps.borrow_mut().clear();
            let (_, _) = call_dbg(&mut pm, 0x9506, &[4, 0x34, 0])?;
            let ir_resp = gno_resps.borrow().last().copied();
            let (_, iw_resp) = call_dbg(&mut pm, 0x9506, &[5, 0x34, 0x99])?;
            let (id_l, id_resp) = call_dbg(&mut pm, 0x9506, &[6, 0, 0])?;
            let id_34 = pm.u8(tx_va + 12 + 0x34);
            let (_, bad_fr) = call_dbg(&mut pm, 0x9506, &[1, 244, 0])?;
            let (_, bad_ir) = call_dbg(&mut pm, 0x9506, &[4, 251, 0])?;
            let (_, bad_sub) = call_dbg(&mut pm, 0x9506, &[99, 0, 0])?;
            r.eq(
                (fr_resp, fw_resp, fd_l, fd_resp, fd_20, bad_fr),
                (Some((1, 0x2001, 0x61)), vec![0x2001], vec![244], vec![0x2001], 0x77, vec![0x201D]),
                "ptp_default_hook (0x9506 Dp2mRegIO FPGA): read/write/244B dump + out-of-range guard",
            );
            r.eq(
                (ir_resp, iw_resp, id_l, id_resp, id_34, bad_ir, bad_sub),
                (Some((1, 0x2001, 0x06)), vec![0x2001], vec![251], vec![0x2001], 0x99, vec![0x201D], vec![0x201D]),
                "ptp_default_hook (0x9506 Dp2mRegIO F20 Imager): read/write/251B dump + out-of-range guard",
            );
        }

        // 6b. Canon EOS 0x91xx tethering: dynamic 5D MkII VID/PID + strings + DeviceInfo, attach keepalive, GetEvent, SetProp, capture push
        {
            *stock_mode.borrow_mut() = 0;
            pm.call(nv_set_usb, &[2])?; // EOS mode
            let eos_m = pm.call(usb_mode_fn, &[])?;
            let dev_va = s.usb_desc_base + 0x028;
            let vid_eos = u16::from_le_bytes([pm.u8(dev_va + 8), pm.u8(dev_va + 9)]);
            let pid_eos = u16::from_le_bytes([pm.u8(dev_va + 10), pm.u8(dev_va + 11)]);
            let str2_va = s.usb_desc_base + 0x250;
            let str2_len = pm.u8(str2_va) as usize;
            let str2_eos: String = (2..str2_len).step_by(2).map(|i| pm.u8(str2_va + i as u32) as char).collect();
            // switching back to PTP restores Sigma VID/PID + product string
            pm.call(nv_set_usb, &[1])?;
            let _ = pm.call(usb_mode_fn, &[])?;
            let vid_ptp = u16::from_le_bytes([pm.u8(dev_va + 8), pm.u8(dev_va + 9)]);
            let pid_ptp = u16::from_le_bytes([pm.u8(dev_va + 10), pm.u8(dev_va + 11)]);
            let exp_pid = match b.img.model {
                CameraModel::Dp1m => 0xC772,
                CameraModel::Dp2m => 0xC782,
                CameraModel::Dp3m => 0xC792,
            };
            r.eq(
                (eos_m, vid_eos, pid_eos, str2_eos.as_str(), vid_ptp, pid_ptp),
                (2, 0x04A9, 0x3199, "Canon EOS 5D Mark II", 0x1003, exp_pid),
                "EOS usb_mode_hook: routes EOS to native Mode 2 live tether & switches SDRAM VID/PID/strings",
            );

            // Live-tether hooks: usb_mode_get_hook returns 0/1/2; banner skipped & LV conn=0 in EOS mode
            let alert_cnt = Rc::new(RefCell::new(0u32));
            {
                let a = Rc::clone(&alert_cnt);
                pm.stub_on(b.sym("stock_set_alert_flag"), move |_| { *a.borrow_mut() += 1; Some(0) });
                pm.cpu.stub(b.sym("stock_is_usb_connected"), Some(1));
            }
            pm.call(nv_set_usb, &[1])?;
            let ptp_m = pm.call(b.sym("usb_mode_get_hook"), &[])?;
            pm.call(b.sym("usb_attach_banner_hook"), &[4])?;
            let ptp_conn = pm.call(b.sym("usb_lv_conn_hook"), &[])?;
            let ptp_alerts = *alert_cnt.borrow();
            pm.call(nv_set_usb, &[2])?;
            let eos_m2 = pm.call(b.sym("usb_mode_get_hook"), &[])?;
            pm.call(b.sym("usb_attach_banner_hook"), &[4])?;
            let eos_conn = pm.call(b.sym("usb_lv_conn_hook"), &[])?;
            let eos_alerts = *alert_cnt.borrow();
            r.eq(
                (ptp_m, ptp_alerts, ptp_conn, eos_m2, eos_alerts, eos_conn),
                (1, 1, 1, 2, 1, 0),
                "EOS live-tether hooks: Mode 2 UI/RLS/S1 unlock, skips 'Now connecting' banner, keeps LV HUD/resume live",
            );

            // GetDeviceInfo in EOS mode reports Canon VendorExtID 0x0B, 44 ops (0x91xx + EVF 0x915x), Canon EOS 5D Mark II
            sent_lens.borrow_mut().clear();
            sent_resps.borrow_mut().clear();
            pm.call(ptp_gdi_fn, &[])?;
            let egdi_len = sent_lens.borrow()[0] as usize;
            let egdi: Vec<u8> = (0..egdi_len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let vext = u32::from_le_bytes(egdi[2..6].try_into().unwrap());
            let eops = u32::from_le_bytes(egdi[11..15].try_into().unwrap());
            let egdi_ascii: String = egdi.iter().copied().filter(|&b| (0x20..0x7F).contains(&b)).map(char::from).collect();
            r.check(
                vext == 0x0000_000B
                    && eops == 44
                    && sent_resps.borrow().as_slice() == [0x2001]
                    && egdi_ascii.contains("Canon Inc.")
                    && egdi_ascii.contains("Canon EOS 5D Mark II")
                    && egdi_ascii.contains("3-2.1.2"),
                "ptp_get_devinfo_hook (EOS mode): VendorExtID 0x0B, 44 ops (0x91xx + 0x915x EVF), Canon EOS 5D Mark II",
            );

            // Live exposure getters/setters + 0x9114/0x9115/0x9116 GetEvent + 0x9110 SetDevicePropValueEx + 0x910F capture
            // Uses Sigma ROM encodings: ISO table (0x01=Auto, 0x06=50, 0x02=100, 0x03=200, 0x04=400), Mode (0=M,1=S,2=A,3=P,10=F2 -> nv+0x3C)
            let set_log: Rc<RefCell<Vec<(&'static str, u32)>>> = Rc::new(RefCell::new(Vec::new()));
            pm.cpu.stub(b.sym("stock_av_get"), Some(1));   // f/2.8 -> 0x20
            pm.cpu.stub(b.sym("stock_tv_get"), Some(25));  // 1/8s  -> 0x50
            pm.cpu.stub(b.sym("stock_iso_get"), Some(0x03)); // Sigma table 0x03 = ISO 200 -> EOS 0x50
            pm.cpu.stub(b.sym("stock_wb_get"), Some(2));   // Daylight (2) -> EOS 1
            pm.cpu.stub(s.get_expo_mode, Some(0));         // Sigma 0 = Manual -> EOS 3
            {
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_av_set"), move |c| { sl.borrow_mut().push(("av", c.r[0])); Some(0) });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_tv_set"), move |c| { sl.borrow_mut().push(("tv", c.r[0])); Some(0) });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_iso_set"), move |c| { sl.borrow_mut().push(("iso", c.r[0])); Some(0) });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_wb_set"), move |c| { sl.borrow_mut().push(("wb", c.r[0])); Some(0) });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_usb_snap_set"), move |c| { sl.borrow_mut().push(("snap", c.r[0])); Some(0) });
            }
            let parse_eos_props = |buf: &[u8]| -> (BTreeMap<u32, u32>, u32) {
                let mut props = BTreeMap::<u32, u32>::new();
                let mut avail_cnt = 0u32;
                let mut off = 0usize;
                while off + 8 <= buf.len() {
                    let sz = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
                    let ty = u32::from_le_bytes(buf[off + 4..off + 8].try_into().unwrap());
                    if ty == 0 { break; }
                    if ty == 0xC189 && off + 16 <= buf.len() {
                        let pid = u32::from_le_bytes(buf[off + 8..off + 12].try_into().unwrap());
                        let val = u32::from_le_bytes(buf[off + 12..off + 16].try_into().unwrap());
                        props.insert(pid, val);
                    } else if ty == 0xC18A {
                        avail_cnt += 1;
                    }
                    if sz < 8 { break; }
                    off += sz;
                }
                (props, avail_cnt)
            };
            let (_, r14) = call_dbg(&mut pm, 0x9114, &[1])?;
            let (_, r15) = call_dbg(&mut pm, 0x9115, &[1])?;
            let (ev_lens, ev_resps) = call_dbg(&mut pm, 0x9116, &[])?;
            let ev_len = ev_lens[0] as usize;
            let ev_buf: Vec<u8> = (0..ev_len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let (props, avail_cnt) = parse_eos_props(&ev_buf);
            r.eq(
                (
                    r14, r15, ev_resps, avail_cnt,
                    props.get(&0xD116).copied(),
                    props.get(&0xD101).copied(),
                    props.get(&0xD102).copied(),
                    props.get(&0xD103).copied(),
                    props.get(&0xD105).copied(),
                    props.get(&0xD109).copied(),
                    props.get(&0xD111).copied(),
                ),
                (
                    vec![0x2001], vec![0x2001], vec![0x2001], 8,
                    Some(0x8000_0218), Some(0x20), Some(0x50), Some(0x50), Some(3), Some(1), Some(2),
                ),
                "EOS 0x9114/0x9115/0x9116: initial dump emits live ModelID, Av/Tv/ISO/Mode(M=3)/WB, BatteryPower & 8 0xC18A lists",
            );

            // Verify Custom F2 (expo_mode=10) reads active mode from nv+0x3C (2=P -> EOS 0, 3=A -> EOS 2) and ISO 100 (0x02 -> 0x48)
            pm.cpu.stub(s.get_expo_mode, Some(10));
            pm.cpu.w8(s.nv_block + 0x3C, 2); // P
            pm.cpu.stub(b.sym("stock_iso_get"), Some(0x02)); // ISO 100 -> 0x48
            let (ev2_lens, _) = call_dbg(&mut pm, 0x9116, &[])?;
            let ev2_buf: Vec<u8> = (0..ev2_lens[0] as usize).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let (props2, _) = parse_eos_props(&ev2_buf);
            r.eq(
                (props2.get(&0xD103).copied(), props2.get(&0xD105).copied()),
                (Some(0x48), Some(0)),
                "EOS 0x9116 delta: ISO 100 (Sigma 0x02 -> EOS 0x48) and Custom F2 active mode (nv+0x3C=2 -> EOS P=0)",
            );
            pm.cpu.stub(s.get_expo_mode, Some(2));

            // 0x9110 SetDevicePropValueEx: Av=0x30 (f/5.6 -> 7), ISO=0x58 (ISO 400 -> Sigma 0x04), ISO=0x00 (Auto -> 0x01), WB=3 (Tungsten -> 5), + 0x910F snap
            let eos_rx_va = 0xA1E1_0000u32;
            pm.stub_on(b.sym("stock_ptp_recv_data"), move |c| {
                c.w32(c.r[0], eos_rx_va);
                Some(12)
            });
            for (prop, val) in [(0xD101u32, 0x30u32), (0xD103, 0x58), (0xD103, 0x00), (0xD109, 3)] {
                pm.cpu.write_bytes(eos_rx_va + 0x0C, &12u32.to_le_bytes());
                pm.cpu.write_bytes(eos_rx_va + 0x10, &prop.to_le_bytes());
                pm.cpu.write_bytes(eos_rx_va + 0x14, &val.to_le_bytes());
                let (_, rp) = call_dbg(&mut pm, 0x9110, &[])?;
                r.eq(rp, vec![0x2001], format!("EOS 0x9110 SetDevicePropValueEx {prop:#x}={val:#x} returns OK"));
            }
            let (_, rsnap) = call_dbg(&mut pm, 0x910F, &[])?;
            r.eq(
                (rsnap, set_log.borrow().clone()),
                (vec![0x2001], vec![("av", 7), ("iso", 0x04), ("iso", 0x01), ("wb", 5), ("snap", 1)]),
                "EOS 0x9110 SetDevicePropValueEx & 0x910F RemoteRelease: writes real Sigma ISO/Av/WB setters & kicks capture",
            );

            // SD-backed capture push: eos_jpg_create_hook -> eos_notify_captured -> 0x9116 emits 0xC186 -> 0x9103 GOI -> 0x9117 clears
            let path_va = 0xA1E1_0100u32;
            pm.cpu.write_bytes(path_va, b"D:/DCIM/100SIGMA/SDI00001.JPG ");
            pm.cpu.stub(b.sym("stock_mdf_create"), Some(3));
            pm.cpu.stub(b.sym("stock_mdf_open"), Some(4));
            pm.stub_on(b.sym("stock_mdf_lseek"), |c| {
                c.w32(c.r[3], 4096);
                Some(0)
            });
            pm.cpu.stub(b.sym("stock_mdf_close"), Some(0));
            pm.call(b.sym("eos_jpg_create_hook"), &[path_va, 0])?;
            pm.call(b.sym("eos_notify_captured"), &[])?;
            let (c186_lens, _) = call_dbg(&mut pm, 0x9116, &[])?;
            let c186_buf: Vec<u8> = (0..c186_lens[0] as usize).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let mut got_c186 = None;
            let mut off = 0usize;
            while off + 8 <= c186_buf.len() {
                let sz = u32::from_le_bytes(c186_buf[off..off + 4].try_into().unwrap()) as usize;
                let ty = u32::from_le_bytes(c186_buf[off + 4..off + 8].try_into().unwrap());
                if ty == 0 { break; }
                if ty == 0xC186 && sz >= 0x20 && off + sz <= c186_buf.len() {
                    let h = u32::from_le_bytes(c186_buf[off + 8..off + 12].try_into().unwrap());
                    let fmt = u16::from_le_bytes(c186_buf[off + 12..off + 14].try_into().unwrap()) as u32;
                    let fsz = u32::from_le_bytes(c186_buf[off + 0x14..off + 0x18].try_into().unwrap());
                    let name_end = c186_buf[off + 0x1C..off + sz].iter().position(|&b| b == 0).unwrap_or(0);
                    let fname = String::from_utf8_lossy(&c186_buf[off + 0x1C..off + 0x1C + name_end]).into_owned();
                    got_c186 = Some((h, fmt, fsz, fname));
                }
                if sz < 8 { break; }
                off += sz;
            }
            let (goi_l, goi_r) = call_dbg(&mut pm, 0x9103, &[0x2000_0001])?;
            let goi_buf: Vec<u8> = (0..goi_l[0] as usize).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let goi_ascii: String = goi_buf[0x34..].iter().copied().filter(|&b| (0x20..0x7F).contains(&b)).map(char::from).collect();
            let (_, r17) = call_dbg(&mut pm, 0x9117, &[0x2000_0001])?;
            r.eq(
                (got_c186, goi_r, goi_ascii.as_str(), r17),
                (Some((0x2000_0001, 0x3801, 4096, "SDI00001.JPG".into())), vec![0x2001], "SDI00001.JPG", vec![0x2001]),
                "EOS capture pipeline: eos_jpg_create/notify -> 0xC186 (+0x14 size, +0x1C name) -> 0x9103 -> 0x9117 ack",
            );

            // USB Live View (0x9151/0x9152/0x9153 GetViewFinderData via M6M hardware Im_JPEG encoder)
            let lv_va = b.sym("lv_planes");
            for i in 0..4u32 { pm.cpu.w32(lv_va + i * 4, 0); }
            let (_, r_uninit) = call_dbg(&mut pm, 0x9153, &[0x0020_0000])?;
            pm.cpu.w32(lv_va, 0xA200_0000);
            pm.cpu.w32(lv_va + 4, 0xA208_0000);
            pm.cpu.w32(lv_va + 8, 0xA20C_0000);
            pm.cpu.w32(lv_va + 12, 7);
            let jpg_open_rc = Rc::new(RefCell::new(-1i32));
            let jpg_qual = Rc::new(RefCell::new(0u32));
            let jpg_closed = Rc::new(RefCell::new(0u32));
            let jpg_geom = Rc::new(RefCell::new((0u16, 0u16, 0u16, 0u16, 0u8, false)));
            {
                let orc = Rc::clone(&jpg_open_rc);
                pm.stub_on(b.sym("stock_im_jpeg_open"), move |_| Some(*orc.borrow() as u32));
                pm.cpu.stub(b.sym("stock_im_jpeg_init"), Some(0));
                let q = Rc::clone(&jpg_qual);
                pm.stub_on(b.sym("stock_im_jpeg_set_qual"), move |c| { *q.borrow_mut() = c.r[0]; Some(0) });
                pm.cpu.stub(b.sym("stock_im_jpeg_set_enc"), Some(0));
                let g = Rc::clone(&jpg_geom);
                pm.stub_on(b.sym("stock_im_jpeg_start_enc"), move |c| {
                    let mng = c.r[0];
                    let ys = c.r16(mng);
                    let cs = c.r16(mng + 2);
                    let w  = c.r16(mng + 4);
                    let h  = c.r16(mng + 6);
                    let smpl = c.r8(mng + 0x29);
                    let dst = c.r32(mng + 0x24);
                    *g.borrow_mut() = (ys, cs, w, h, smpl, dst.is_multiple_of(64));
                    let mut jpg = vec![0xAAu8; 512];
                    jpg[0] = 0xFF; jpg[1] = 0xD8; jpg[510] = 0xFF; jpg[511] = 0xD9;
                    c.write_bytes(dst, &jpg);
                    c.w32(mng + 8, 512);
                    Some(0)
                });
                let cl = Rc::clone(&jpg_closed);
                pm.stub_on(b.sym("stock_im_jpeg_close"), move |_| { *cl.borrow_mut() += 1; Some(0) });
            }
            let (_, r_busy) = call_dbg(&mut pm, 0x9153, &[0x0020_0000])?;
            *jpg_open_rc.borrow_mut() = 0;
            let (evf_lens, r_evf) = call_dbg(&mut pm, 0x9153, &[0x0020_0000])?;
            let evf_len = evf_lens[0] as usize;
            let evf_buf: Vec<u8> = (0..evf_len).map(|i| pm.u8(tx_va + 0x0C + i as u32)).collect();
            let b1_len = u32::from_le_bytes(evf_buf[0..4].try_into().unwrap());
            let b1_ty  = u32::from_le_bytes(evf_buf[4..8].try_into().unwrap());
            let soi = (evf_buf[8], evf_buf[9], evf_buf[8 + 510], evf_buf[8 + 511]);
            // parse trailing TLV types after Block 1
            let mut evf_types = Vec::new();
            let mut off = 0usize;
            while off + 8 <= evf_buf.len() {
                let sz = u32::from_le_bytes(evf_buf[off..off + 4].try_into().unwrap()) as usize;
                let ty = u32::from_le_bytes(evf_buf[off + 4..off + 8].try_into().unwrap());
                evf_types.push(ty);
                if sz < 8 { break; }
                off += sz;
            }
            let (_, r51) = call_dbg(&mut pm, 0x9151, &[])?;
            let (_, r52) = call_dbg(&mut pm, 0x9152, &[])?;
            r.eq(
                (r_uninit, r_busy, r_evf, *jpg_qual.borrow(), *jpg_closed.borrow(), *jpg_geom.borrow(), b1_len, b1_ty, soi, evf_types, r51, r52),
                (
                    vec![0xA102], vec![0xA102], vec![0x2001], 0x0700, 1,
                    (640, 320, 640, 426, 2, true), 520, 1, (0xFF, 0xD8, 0xFF, 0xD9),
                    vec![1, 4, 5, 6, 7, 8, 0x0E], vec![0x2001], vec![0x2001],
                ),
                "EOS 0x9153 GetViewFinderData: hardware 640x426 Im_JPEG -> EOS TLV (JPEG + Zoom/Rect/CoordSys) & 0xA102 guards",
            );
            pm.call(nv_set_usb, &[1])?;
        }

        // 7. end-to-end through REAL patched bus-reset & disconnect sites (exact branch/pop + stack balance)
        *ptp_resets.borrow_mut() = 0;
        let run_rst_site = |pm: &mut Machine, cls: u32| -> Result<(u8, u32), String> {
            let sp = STACK.1 - 0x200;
            pm.cpu.r[13] = sp;
            pm.cpu.w32(sp + 0x24, 0xDEAD_BEE1);
            pm.cpu.w8(s.usb_class_state + 2, 0x42);
            pm.cpu.r[0] = cls;
            pm.cpu.r[1] = s.usb_class_state;
            pm.cpu.branch_exchange(s.usb_rst_ptp_chk | 1);
            pm.cpu.run(0xDEAD_BEE0, 256)?;
            if pm.cpu.r[13] != sp + 0x28 {
                return Err(format!("usb_rst_ptp_chk SP drift: {:#x} != {:#x}", pm.cpu.r[13], sp + 0x28));
            }
            Ok((pm.u8(s.usb_class_state + 2), *ptp_resets.borrow()))
        };
        let run_disc_site = |pm: &mut Machine, cls: u32| -> Result<(u8, u32, u32), String> {
            let sp = STACK.1 - 0x200;
            pm.cpu.r[13] = sp;
            pm.cpu.w32(sp, 0xCAFE_BABE);
            pm.cpu.w32(sp + 4, 0xDEAD_BEE1);
            pm.cpu.w8(s.usb_class_state + 2, 0x42);
            pm.cpu.r[0] = cls;
            pm.cpu.r[1] = s.usb_class_state;
            pm.cpu.branch_exchange(s.usb_disc_ptp_chk | 1);
            pm.cpu.run(0xDEAD_BEE0, 256)?;
            if pm.cpu.r[13] != sp + 8 {
                return Err(format!("usb_disc_ptp_chk SP drift: {:#x} != {:#x}", pm.cpu.r[13], sp + 8));
            }
            Ok((pm.u8(s.usb_class_state + 2), *ptp_resets.borrow(), pm.cpu.r[4]))
        };
        let rst_res = (run_rst_site(&mut pm, 1)?, run_rst_site(&mut pm, 3)?, run_rst_site(&mut pm, 2)?);
        let disc_res = (run_disc_site(&mut pm, 1)?, run_disc_site(&mut pm, 3)?, run_disc_site(&mut pm, 2)?);
        r.eq(
            (rst_res, disc_res),
            (((0x42, 0), (0, 1), (0, 2)), ((0x42, 2, 0xCAFE_BABE), (0, 3, 0xCAFE_BABE), (0, 4, 0xCAFE_BABE))),
            "stock bus-reset & disconnect patched sites end-to-end: class 2 & 3 call ptp_reset and return with balanced SP/r4",
        );

        // 7b. fast F_USB20 FIFO TX/RX: bit-exact parity with stock PIO across lengths & alignments + instruction speedup
        {
            let stock_tx = match b.img.model {
                CameraModel::Dp1m => 0xA006_A098u32,
                CameraModel::Dp2m => 0xA006_9E84u32,
                CameraModel::Dp3m => 0xA006_A3A0u32,
            };
            let stock_rx = stock_tx - 0x50;
            let fast_tx = b.sym("usb_fifo_tx_fast");
            let fast_rx = b.sym("usb_fifo_rx_fast");
            let mut fm = Machine::new(&b.img, 0);
            let src_base = 0xA1C8_0000u32;
            let dst_stock = 0xA1C8_1000u32;
            let dst_fast = 0xA1C8_2000u32;
            let fifo_off = 0x0100u32;
            let fifo_va = 0x8400_8000u32 + fifo_off;
            let mut pat = vec![0u8; 600];
            for (i, byte) in pat.iter_mut().enumerate() {
                *byte = ((i * 37 + 13) & 0xFF) as u8;
            }
            fm.wr(src_base, &pat);
            let mut tx_ok = true;
            let mut rx_ok = true;
            let mut tx_stock_512 = 0u64;
            let mut tx_fast_512 = 0u64;
            let mut rx_stock_512 = 0u64;
            let mut rx_fast_512 = 0u64;
            for &align in &[0u32, 1, 2, 3] {
                for &len in &[0u32, 1, 2, 3, 4, 5, 7, 15, 16, 17, 63, 64, 511, 512, 513] {
                    for off in 0..(len + 8) {
                        fm.cpu.w8(fifo_va + off, 0xA5);
                    }
                    let c0 = fm.cpu.total_steps;
                    fm.call(stock_tx | 1, &[fifo_off, src_base + align, len])?;
                    let dt_s = fm.cpu.total_steps - c0;
                    let ref_fifo: Vec<u8> = (0..(len + 8)).map(|o| fm.cpu.r8(fifo_va + o)).collect();

                    for off in 0..(len + 8) {
                        fm.cpu.w8(fifo_va + off, 0xA5);
                    }
                    let c1 = fm.cpu.total_steps;
                    fm.call(fast_tx, &[fifo_off, src_base + align, len])?;
                    let dt_f = fm.cpu.total_steps - c1;
                    let got_fifo: Vec<u8> = (0..(len + 8)).map(|o| fm.cpu.r8(fifo_va + o)).collect();
                    if got_fifo != ref_fifo {
                        tx_ok = false;
                    }
                    if align == 0 && len == 512 {
                        tx_stock_512 = dt_s;
                        tx_fast_512 = dt_f;
                    }

                    for off in 0..len {
                        fm.cpu.w8(fifo_va + off, pat[(align + off) as usize]);
                    }
                    fm.wr(dst_fast, &vec![0x5Au8; (len + 16) as usize]);
                    let r1 = fm.cpu.total_steps;
                    fm.call(fast_rx, &[fifo_off, dst_fast + align, len])?;
                    let dr_f = fm.cpu.total_steps - r1;
                    let got_rx = fm.rd(dst_fast + align, len as usize);
                    if got_rx != pat[align as usize..(align + len) as usize]
                        || fm.u8(dst_fast + align + len) != 0x5A
                    {
                        rx_ok = false;
                    }
                    if align == 0 {
                        fm.wr(dst_stock, &vec![0x5Au8; (len + 16) as usize]);
                        let r0 = fm.cpu.total_steps;
                        fm.call(stock_rx | 1, &[fifo_off, dst_stock, len])?;
                        let dr_s = fm.cpu.total_steps - r0;
                        if fm.rd(dst_stock, len as usize) != got_rx {
                            rx_ok = false;
                        }
                        if len == 512 {
                            rx_stock_512 = dr_s;
                            rx_fast_512 = dr_f;
                        }
                    }
                }
            }
            r.check(
                tx_ok && rx_ok && tx_fast_512 * 6 < tx_stock_512 && rx_fast_512 * 4 < rx_stock_512,
                format!(
                    "USB FIFO fast TX/RX bit-exact (0..513B x align 0..3): TX 512B {tx_stock_512}->{tx_fast_512} insns ({:.1}x), RX 512B {rx_stock_512}->{rx_fast_512} insns ({:.1}x)",
                    tx_stock_512 as f64 / tx_fast_512.max(1) as f64,
                    rx_stock_512 as f64 / rx_fast_512.max(1) as f64,
                ),
            );
        }

        // 8. end-to-end through REAL stock EP0 IN class-request path (usb_ep0_cls_bls[1] - 8)
        let ep0_tx_cnt = Rc::new(RefCell::new(0u32));
        let ep0_st_cnt = Rc::new(RefCell::new(0u32));
        let ep0_tx_fn = b.stock.bl_target(s.usb_ep0_cls_bls[1] + 0x52).expect("EP0 TX BL");
        let ep0_st_fn = b.stock.bl_target(s.usb_ep0_cls_bls[1] + 0x0A).expect("EP0 STALL BL");
        {
            let tx = Rc::clone(&ep0_tx_cnt);
            pm.stub_on(ep0_tx_fn, move |_| { *tx.borrow_mut() += 1; Some(0) });
            let st = Rc::clone(&ep0_st_cnt);
            pm.stub_on(ep0_st_fn, move |_| { *st.borrow_mut() += 1; Some(0) });
        }
        let run_ep0_in = |pm: &mut Machine, setup: &[u8; 8]| -> Result<(u32, u32, u8, u32, [u8; 4]), String> {
            *ep0_tx_cnt.borrow_mut() = 0;
            *ep0_st_cnt.borrow_mut() = 0;
            let sp = STACK.1 - 0x200;
            let r4_va = 0xA038_0400u32;
            let r6_va = 0xA038_0440u32;
            pm.cpu.w32(s.usb_class_state + 4, 3); // pure PTP
            pm.cpu.write_bytes(sp, setup);
            pm.cpu.w16(sp + 0x0C, 0);
            pm.cpu.w32(sp + 0x1C, 0xDEAD_BEE1);    // return pc for pop {r0..r6, pc}
            pm.cpu.w8(r4_va + 0x11, 0xFF);
            pm.cpu.w32(r6_va + 0x08, 0);
            pm.cpu.w32(r6_va + 0x10, 0);
            pm.cpu.r[13] = sp;
            pm.cpu.r[1] = 0x16;
            pm.cpu.r[4] = r4_va;
            pm.cpu.r[5] = 0;
            pm.cpu.r[6] = r6_va;
            pm.cpu.branch_exchange((s.usb_ep0_cls_bls[1] - 8) | 1);
            pm.cpu.run(0xDEAD_BEE0, 512)?;
            if pm.cpu.r[13] != sp + 0x20 {
                return Err(format!("stock EP0 IN SP drift: {:#x} != {:#x}", pm.cpu.r[13], sp + 0x20));
            }
            let buf_ptr = pm.u32(r6_va + 0x08);
            let bytes = if buf_ptr != 0 {
                [pm.u8(buf_ptr), pm.u8(buf_ptr + 1), pm.u8(buf_ptr + 2), pm.u8(buf_ptr + 3)]
            } else {
                [0; 4]
            };
            Ok((*ep0_tx_cnt.borrow(), *ep0_st_cnt.borrow(), pm.u8(r4_va + 0x11), pm.u32(r6_va + 0x10), bytes))
        };
        let ep0_ok = run_ep0_in(&mut pm, &[0xA1, 0x67, 0, 0, 0, 0, 0, 4])?;
        let ep0_bad = run_ep0_in(&mut pm, &[0xA1, 0x65, 0, 0, 0, 0, 0, 4])?;
        r.eq(
            (ep0_ok, ep0_bad),
            ((1, 0, 2, 4, [0x04, 0x00, 0x01, 0x20]), (0, 1, 0, 0, [0; 4])),
            "stock EP0 IN class-request path end-to-end: 0x67 -> DATA IN 4B [04 00 01 20] + TX, unknown 0x65 -> STALL",
        );
    }

    // Unified 2-pin USB/AV cable debouncer & VBUS latch
    let usb_cable_fn = b.sym("usb_cable_hook");
    let av_cable_fn = b.sym("av_cable_hook");
    let usb_vbus_fn = b.sym("usb_vbus_hook");
    r.check(
        b.stock.bl_target(s.usb_cable_bl) == Some(s.usb_cable_fn)
            && b.img.bl_target(s.usb_cable_bl) == Some(usb_cable_fn)
            && b.stock.bl_target(s.av_cable_bl) == Some(s.av_cable_fn)
            && b.img.bl_target(s.av_cable_bl) == Some(av_cable_fn)
            && s.usb_vbus_bls.iter().all(|&a| b.stock.bl_target(a) == Some(s.usb_vbus_fn) && b.img.bl_target(a) == Some(usb_vbus_fn)),
        "USB/AV cable debouncer & VBUS latch hooks wired across all 5 call sites (usb_cable, av_cable, 3x mwusb_vbus)",
    );
    {
        let mut cm = Machine::new(&b.img, 0);
        let raw_usb = Rc::new(RefCell::new(0u32));
        let raw_av = Rc::new(RefCell::new(0u32));
        let raw_vbus = Rc::new(RefCell::new(0u32));
        {
            let u = Rc::clone(&raw_usb);
            cm.stub_on(s.usb_cable_fn, move |_| Some(*u.borrow()));
            let a = Rc::clone(&raw_av);
            cm.stub_on(s.av_cable_fn, move |_| Some(*a.borrow()));
            let v = Rc::clone(&raw_vbus);
            cm.stub_on(s.usb_vbus_fn, move |_| Some(*v.borrow()));
        }
        let tick = |cm: &mut Machine, u: u32, a: u32, v: u32| -> Result<(u32, u32, u32), String> {
            *raw_usb.borrow_mut() = u;
            *raw_av.borrow_mut() = a;
            *raw_vbus.borrow_mut() = v;
            let ur = cm.call(usb_cable_fn, &[])?;
            let ar = cm.call(av_cable_fn, &[])?;
            let vr = cm.call(usb_vbus_fn, &[])?;
            Ok((ur, ar, vr))
        };

        // Dirty-SDRAM warm-boot guard: poison entire payload .bss with 0xFF before first call
        let bss_end = b.sym("__bss_end");
        for va in (0xA1C0_0000u32..bss_end).step_by(4) {
            cm.cpu.w32(va, 0xFFFF_FFFF);
        }
        // Read-only usb_vbus_hook must NOT trust garbage usb_latched=0xFF when magic != USB1
        *raw_vbus.borrow_mut() = 0;
        let dirty_vbus = cm.call(usb_vbus_fn, &[])?;
        // First cable tick self-initializes via USB_CABLE_MAGIC (no false AV or USB)
        let dirty_tick = tick(&mut cm, 0, 0, 0)?;
        r.eq((dirty_vbus, dirty_tick), (0, (0, 0, 0)), "USB/AV debouncer: dirty-SDRAM warm boot (0xFF .bss) never fires false USB/AV or VBUS");

        // Early-boot unlatched VBUS pass-through
        let pre0 = tick(&mut cm, 0, 0, 0)?;
        let pre1 = tick(&mut cm, 0, 0, 1)?;
        r.eq((pre0, pre1), ((0, 0, 0), (0, 0, 1)), "usb_vbus_hook: passes through raw VBUS while unlatched");

        // Flow (a): USB plugged into camera first for 100 ticks (>=2.5 s) before phone connected -> AV stays 0
        let mut av_fired = false;
        for _ in 0..100 {
            let (u, a, _) = tick(&mut cm, 0, 1, 0)?;
            if u != 0 || a != 0 { av_fired = true; }
        }
        // 1st USB tick resets AV counter & stays unlatched; 2nd USB tick latches USB
        let u1 = tick(&mut cm, 1, 0, 1)?;
        let u2 = tick(&mut cm, 1, 0, 1)?;
        r.eq((av_fired, u1, u2), (false, (0, 0, 1), (1, 0, 1)), "usb_cable_hook: latches after 2 ticks (>=50 ms) without false AV-out during 2.5 s camera-first plug-in");

        // 15-tick (>=375 ms) VBUS dip while sense stays grounded (raw_av=1, raw_vbus=0):
        // USB latch & MWUSB VBUS stay 1, AV-out stays 0
        let mut dip_ok = true;
        for _ in 0..15 {
            if tick(&mut cm, 0, 1, 0)? != (1, 0, 1) { dip_ok = false; }
        }
        // 1 recovery tick resets off-counter so another 15-tick dip still holds
        let rec = tick(&mut cm, 1, 0, 1)?;
        for _ in 0..15 {
            if tick(&mut cm, 0, 1, 0)? != (1, 0, 1) { dip_ok = false; }
        }
        // Flow (b): unplug at phone end while jack stays in camera (raw_av=1, raw_usb=0):
        // 16th low tick (>=400 ms) releases USB latch & MWUSB VBUS drops to 0, AND sticky usb_seen keeps AV=0 indefinitely
        let drop16 = tick(&mut cm, 0, 1, 0)?;
        let mut post_unplug_av = false;
        for _ in 0..200 {
            if tick(&mut cm, 0, 1, 0)? != (0, 0, 0) { post_unplug_av = true; }
        }
        r.eq(
            (dip_ok, rec, drop16, post_unplug_av),
            (true, (1, 0, 1), (0, 0, 0), false),
            "USB latch holds through 375 ms VBUS dips, releases at 400 ms, and sticky usb_seen blocks AV-out while plug stays in camera",
        );

        // Sustained AV-pin low (unpowered USB cable plugged in indefinitely) never fires TV-out; usb_boot_reset clears USB latch
        let mut av_ever = false;
        for _ in 0..300 {
            if tick(&mut cm, 0, 1, 0)? != (0, 0, 0) { av_ever = true; }
        }
        let _ = tick(&mut cm, 1, 0, 1)?;
        let latched = tick(&mut cm, 1, 0, 1)?;
        cm.call(b.sym("usb_boot_reset"), &[])?;
        let after_reset = tick(&mut cm, 0, 0, 0)?;
        r.eq(
            (av_ever, latched, after_reset),
            (false, (1, 0, 1), (0, 0, 0)),
            "av_cable_hook: permanently suppresses composite TV-out on unpowered USB cables; usb_boot_reset clears USB latch",
        );
    }

    let ret0 = b.sym("dp2m_ret0") | 1;
    let doom_scr = b.syms.get("doom_screen").map(|s| s.va() | 1);
    let focus_scr = b.syms.get("focus_screen").map(|s| s.va() | 1);
    let overlay_scr = b.syms.get("overlay_screen").map(|s| s.va() | 1);
    let display_scr = b.syms.get("display_screen").map(|s| s.va() | 1);
    let lens_shutter_scr = b.syms.get("lens_shutter_screen").map(|s| s.va() | 1);
    let iq_scr = b.syms.get("iq_screen").map(|s| s.va() | 1);
    let fbrk_scr = b.syms.get("fbrk_screen").map(|s| s.va() | 1);
    let ael_custom_scr = b.syms.get("ael_custom_screen").map(|s| s.va() | 1);
    let cm_filter_scr = b.syms.get("cm_filter_screen").map(|s| s.va() | 1);
    let dead_ok = (s.dead_screen_slots.0..s.dead_screen_slots.1).step_by(4).all(|slot| {
        let st = b.stock.u32(slot) & !1;
        let exp = if slot == s.dead_screen_slots.0 {
            doom_scr.unwrap_or(ret0)
        } else if slot == s.dead_screen_slots.0 + 4 {
            focus_scr.unwrap_or(ret0)
        } else if slot == s.dead_screen_slots.0 + 8 {
            overlay_scr.unwrap_or(ret0)
        } else if slot == s.dead_screen_slots.0 + 12 {
            display_scr.unwrap_or(ret0)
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
        } else {
            ret0
        };
        (s.code_cave.0..s.code_cave.1).contains(&st) && b.img.u32(slot) == exp
    });
    r.check(dead_ok, "retired factory screen vtable slots 33..49 -> doom / focus / overlay / display / lens_shutter / iq / fbrk / ael_custom / cm_filter / dp2m_ret0");
    r.check(
        b.img.rd(s.screen_vt, 0x84) == b.stock.rd(s.screen_vt, 0x84)
            && b.img.u32(s.dead_screen_slots.1) == b.stock.u32(s.dead_screen_slots.1)
            && b.img.u32(s.dead_screen_slots.1 + 4) == ret0
            && b.img.rd(s.live_vtable.0, (s.live_vtable.1 - s.live_vtable.0) as usize)
                == b.stock.rd(s.live_vtable.0, (s.live_vtable.1 - s.live_vtable.0) as usize),
        "live screen vtable slots 0..32, 50 & 52..55 intact (S51 EOS cave -> dp2m_ret0)",
    );
    let mut m = Machine::new(&b.img, 0);
    r.eq(m.call(b.sym("dp2m_ret0"), &[])?, 0, "dp2m_ret0 returns 0");

    // sw28_guard_hook reports busy on SCREEN_DOOM (0x21) and delegates on LV (0x15)
    let sg = b.sym("sw28_guard_hook");
    r.eq(b.img.bl_target(s.sw28_guard_site), Some(sg), "sw28_guard_site BL -> sw28_guard_hook");
    let cur_scr = Rc::new(std::cell::Cell::new(0x21u32));
    {
        let cs = Rc::clone(&cur_scr);
        m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(cs.get()));
    }
    m.stub_on(b.sym("stock_busy_check"), |_| Some(0));
    let sg_doom = m.call(sg, &[])?;
    cur_scr.set(0x15);
    let sg_lv = m.call(sg, &[])?;
    r.eq((sg_doom, sg_lv), (1, 0), "sw28_guard_hook returns busy (1) on SCREEN_DOOM and delegates (0) on SCREEN_LV");
    Ok(())
}

fn check_menus(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    let gmap = menu_map(b);
    let (film_page, paper, paper0, qs) = (
        b.cat("MENU_FILM_PAGE"),
        b.cat("MENU_PAPER"),
        b.cat("MENU_PAPER_CLS0"),
        b.cat("MENU_QS_COPY"),
    );
    r.check(gmap.contains_key(&film_page), format!("Film page {film_page:#x} in the generated menu map"));
    let names: HashMap<u32, &str> = b.syms.iter().map(|(n, s)| (s.va(), n.as_str())).collect();
    for (&mid, &rows) in &gmap {
        let label = names.get(&rows).map_or_else(|| format!("{rows:#x}"), |s| (*s).to_owned());
        r.eq(m.menu_table(mid)?, rows, format!("Get_Menu_Table({mid:#x}) -> {label}"));
    }
    for (name, rows) in &b.catalog.menus {
        let got: Vec<[u32; 8]> = read_rows_img(&b.img, b.sym(name), 128).into_iter().map(|x| x.w).collect();
        let exp: Vec<[u32; 8]> = rows
            .iter()
            .map(|row| core::array::from_fn(|k| b.value(&row[k])))
            .collect();
        let bad = (0..got.len().max(exp.len())).find(|&k| got.get(k) != exp.get(k));
        let msg = match bad {
            None => format!("{name}: {} rows = catalog.c", exp.len()),
            Some(k) => format!("{name}: {} rows = catalog.c (row {k} differs)", exp.len()),
        };
        r.check(bad.is_none(), msg);
    }
    let fp_rows = read_rows_mach(&m, gmap[&film_page], 128);
    let mut subs = Vec::new();
    let mut subs_ok = true;
    for row in &fp_rows {
        let t = m.menu_table(row.id())?;
        subs.push(format!("{:#x}", row.id()));
        if t == 0 {
            subs_ok = false;
        }
    }
    r.check(subs_ok, format!("Film page submenus resolve [{}]", subs.join(", ")));

    let mut exp_pages = vec![0x0Eu16, 0x0F, film_page as u16];
    exp_pages.extend(0x10u16..0x18);
    let rd_pages = |raw: &[u8]| -> Vec<u16> { raw.as_chunks::<2>().0.iter().map(|&c| u16::from_be_bytes(c)).collect() };
    r.eq(rd_pages(b.img.rd(s.page_template, 22)), exp_pages.clone(), "menu page template (state + 0x14) = 11 pages");
    r.eq(rd_pages(b.img.rd(s.page_list, 22)), exp_pages.clone(), "menu live page list (state + 0x3C) = 11 pages");
    m.wr(s.page_list, &[0u8; 22]);
    m.call(s.page_reset, &[])?;
    r.eq(rd_pages(&m.rd(s.page_list, 22)), exp_pages.clone(), "menu page list after the entry reset");

    let pg = b.sym("page_group");
    let pg_sites = s.page_group_sites;
    r.check(pg_sites.iter().all(|&s| b.img.bl_target(s) == Some(pg)), "all 6 menu page_group call sites hooked");
    let mut pg_got = Vec::new();
    for p in 0..11u32 {
        pg_got.push(m.call(pg, &[p])?);
    }
    r.eq(pg_got, vec![0, 0, 0, 0, 0, 1, 1, 2, 2, 2, 2], "page_group(0..10) -> shoot 0..4, playback 5..6, setup 7..10");

    let tab_geom = [
        b.img.u16(s.menu_step_sites[0]), b.img.u16(s.menu_step_sites[1]),
        b.img.u16(s.menu_step_sites[2]), b.img.u16(s.menu_step_sites[3]),
        b.img.u16(s.menu_step_sites[4]), b.img.u16(s.menu_step_sites[5]),
        b.img.u16(s.tab_geom_base), b.img.u16(s.tab_geom_base + 4),
        b.img.u16(s.tab_geom_base + 0x10), b.img.u16(s.tab_geom_base + 0x14),
        b.img.u16(s.tab_geom_base + 0x18), b.img.u16(s.tab_geom_base + 0x1C),
        b.img.u16(s.tab_geom_base + 0x20), b.img.u16(s.tab_geom_base + 0x24),
    ];
    r.eq(
        tab_geom,
        [0x3034, 0x2D0B, 0x210A, 0x210A, 0x210A, 0x210A, 34, 48, 32, 260, 292, 104, 396, 208],
        "11-tab strip stride 52 px, wrap 10, and 5/2/4 group spans",
    );

    let mut pin_got = Vec::new();
    for (expo, pages) in [(8u8, &[0u16, 4, 5, 6, 7, 10][..]), (1, &[0, 2, 5, 6, 10][..])] {
        m.w8(s.nv_expo, expo);
        for &p in pages {
            m.w16(SCRATCH + 4, p);
            m.run_slice(s.pb_menu_slice.0, s.pb_menu_slice.1, 1_000_000, STACK.1, &[(4, SCRATCH)])?;
            pin_got.push(m.u16(SCRATCH + 4));
        }
    }
    r.eq(pin_got, vec![5, 5, 5, 6, 5, 5, 0, 2, 0, 0, 10], "playback pins menu to pages 5..6; shooting resets 5..6 -> 0");
    m.load_nv_defaults();

    let qs_cnt = b.cat("DP2M_QS_COPY_COUNT");
    let qs_descs_va = b.sym("dp2m_qs_copies");
    let mut qs_mids = Vec::with_capacity(qs_cnt as usize);
    for k in 0..qs_cnt {
        qs_mids.push(b.img.u16(qs_descs_va + 4 * k) as u32);
    }
    for cls in 0..5u32 {
        let cm = b.catalog.films.iter().find(|f| f.paper_cls == cls).map_or(0, |f| f.cm);
        m.w8(s.nv_cm, cm as u8);
        r.eq(m.menu_table(paper)?, gmap[&(paper0 + cls)], format!("Get_Menu_Table({paper:#x}) for cm {cm} -> paper class {cls}"));
        let q_got = m.menu_table(paper | qs)?;
        let q_exp = m.menu_table((paper0 + cls) | qs)?;
        r.check(
            q_got != 0 && q_got == q_exp,
            format!("Get_Menu_Table({:#x}) for cm {cm} -> QS paper class {cls}", paper | qs),
        );
    }
    m.load_nv_defaults();

    let (lbl_l, lbl_s) = (b.cat("ICON_LABEL_L"), b.cat("ICON_LABEL_S"));
    let mut tile_seen = BTreeMap::<String, u32>::new();
    let mut tile_collisions = Vec::new();
    for &mid in &qs_mids {
        let t = m.menu_table(mid)?;
        let base_rows = read_rows_mach(&m, gmap[&(mid & !qs)], 128);
        let got_rows = read_rows_mach(&m, t, 128);
        let mut bad = Vec::new();
        if got_rows.len() != base_rows.len() {
            bad.push(0xFFFF_FFFF);
        }
        for (row, brow) in got_rows.iter().zip(&base_rows) {
            let kl = (row.qs_icon() & 0x3FF) as usize;
            let ks = (row.strip_icon() & 0x3FF) as usize;
            let l_txt = b.catalog.strings.get(kl);
            let s_txt = b.catalog.strings.get(ks);
            let ok_icon = row.w[0] == brow.w[0]
                && row.w[3] == brow.w[3]
                && row.w[4] == brow.w[4]
                && row.w[5] == brow.w[5]
                && row.w[6] == brow.w[6]
                && row.qs_icon() == lbl_l + kl as u32
                && row.strip_icon() == lbl_s + ks as u32
                && l_txt.is_some_and(|s| !s.is_empty())
                && s_txt.is_some_and(|s| !s.is_empty());
            let ambiguous = l_txt.is_some_and(|s| matches!(s.as_str(), "Off" | "On" | "Auto"));
            if !ok_icon || ambiguous {
                bad.push(row.sid());
            } else if !((paper0 | qs)..=((paper0 + 4) | qs)).contains(&mid) {
                let s = l_txt.unwrap().clone();
                if let Some(&prev) = tile_seen.get(&s)
                    && prev != mid
                {
                    tile_collisions.push((prev, mid, s));
                }
                tile_seen.insert(l_txt.unwrap().clone(), mid);
            }
        }
        r.eq(bad, vec![], format!("QS copy {mid:#x}: tile & strip label icons valid and unambiguous"));
    }
    r.eq(tile_collisions, vec![], "QS tile labels are unique across non-paper QS menus");

    // top-level menu pages fit within the stock 6-row viewport and hold the expected reorganized items
    let mut over6 = Vec::new();
    for &p in &exp_pages {
        let tbl = m.menu_table(u32::from(p))?;
        let rows = read_rows_mach(&m, tbl, 32);
        if rows.len() > 6 {
            over6.push((p, rows.len()));
        }
    }
    r.eq(over6, vec![], "all 11 top-level menu pages have <= 6 rows");
    let page_ids = |m: &mut Machine, mid: u32| -> Result<Vec<u32>, String> {
        let t = m.menu_table(mid)?;
        Ok(read_rows_mach(m, t, 16).into_iter().map(super::MenuRow::id).collect())
    };
    let shoot_p2_ids = page_ids(&mut m, 0x0F)?;
    r.check(
        shoot_p2_ids.first() == Some(&0x09) && shoot_p2_ids.len() == 6 && !shoot_p2_ids.contains(&0x23),
        "Shoot P2 (0x0F) puts Color Mode (0x09) at row 0 with 6 stock rows and no AEL Button Settings",
    );
    let shoot_p3_ids = page_ids(&mut m, 0x10)?;
    r.check(
        shoot_p3_ids.windows(2).any(|w| w == [s.menu_grid, stock::MENU_SAVED_CROP]),
        "Shoot P3 (0x10) puts Match LV Mask (0x12A) directly below Grid Segment Display",
    );
    let shoot_p4_ids = page_ids(&mut m, 0x11)?;
    r.check(
        shoot_p4_ids.len() == 6
            && shoot_p4_ids.first() == Some(&0x23)
            && shoot_p4_ids.last() == Some(&0x115)
            && !shoot_p4_ids.contains(&stock::MENU_PEAKCOL),
        "Shoot P5 (0x11) keeps AEL Button Settings (0x23) at row 0 and puts Focusing (0x115) at row 5",
    );
    let setup_p1_tbl = m.menu_table(0x14)?;
    let setup_p1_rows = read_rows_mach(&m, setup_p1_tbl, 16);
    let setup_p1_ids: Vec<u32> = setup_p1_rows.iter().map(|r| r.id()).collect();
    r.check(
        setup_p1_ids.len() == 6
            && setup_p1_ids[3] == 0x116
            && setup_p1_rows[3].extra() == (b.sym("overlay_screen_open") | 1)
            && setup_p1_ids[4] == stock::MENU_LCD_WAKE
            && setup_p1_ids[5] == stock::MENU_USB_MODE
            && !setup_p1_rows.iter().any(|row| row.sid() == 428),
        "Setup P1 (0x14) drops Sound Settings and ends with LV Overlays (0x116) + LCD Wake (0x139) + USB Mode (0x13A)",
    );
    let film_ids = page_ids(&mut m, b.cat("MENU_FILM_PAGE"))?;
    r.eq(
        film_ids,
        vec![
            stock::MENU_PAPER,
            stock::MENU_ENGINE,
            stock::MENU_GRAIN,
            stock::MENU_DIFFUSION,
            stock::MENU_HALATION,
            stock::MENU_FILL,
        ],
        "Film menu has [Paper, Engine, Grain, Highlight Diffusion, Halation, Fill]",
    );
    let setup_p2_tbl = m.menu_table(0x15)?;
    let setup_p2_rows = read_rows_mach(&m, setup_p2_tbl, 16);
    let setup_p2_ids: Vec<u32> = setup_p2_rows.iter().map(|r| r.id()).collect();
    let dp_tbl = m.menu_table(stock::MENU_DISPLAY_POWER)?;
    let dp_rows = read_rows_mach(&m, dp_tbl, 16);
    let ls_tbl = m.menu_table(MENU_LENS_SHUTTER)?;
    let ls_rows = read_rows_mach(&m, ls_tbl, 16);
    let ls_ids: Vec<u32> = ls_rows.iter().map(|r| r.id()).collect();
    let has_bw_filter = b.syms.contains_key("iq_set_bw_filter");
    let iq_tbl = m.menu_table(stock::MENU_IQ_PIPE)?;
    let iq_rows = read_rows_mach(&m, iq_tbl, 16);
    let iq_ids: Vec<u32> = iq_rows.iter().map(|r| r.id()).collect();
    let mut exp_iq_ids = vec![
        stock::MENU_CHROMA_NR,
        stock::MENU_LUMA_NR,
        stock::MENU_SHARP_MODE,
        stock::MENU_TONE_CURVE,
        stock::MENU_RGB_LUT,
        stock::MENU_AE_ETTR,
    ];
    if has_bw_filter {
        exp_iq_ids.push(stock::MENU_BW_FILTER);
    }
    exp_iq_ids.push(0x11C);
    r.check(
        setup_p2_ids.len() == 6
            && setup_p2_rows[1].sid() == 392
            && setup_p2_ids[2] == stock::MENU_EXIF_META
            && setup_p2_ids[3] == 0x119
            && setup_p2_rows[3].extra() == (b.sym("iq_screen_open") | 1)
            && setup_p2_ids[4] == 0x118
            && setup_p2_rows[4].extra() == (b.sym("lens_shutter_screen_open") | 1)
            && setup_p2_ids[5] == 0x117
            && setup_p2_rows[5].extra() == (b.sym("display_screen_open") | 1)
            && iq_ids == exp_iq_ids
            && ls_ids == vec![
                stock::MENU_VIGNETTE,
                MENU_LENS_DIST,
                MENU_SHUTTER_TYPE,
                stock::MENU_LONG_EXP_NR,
                stock::MENU_TCA,
                stock::MENU_AUTO_HORIZON,
                stock::MENU_LONG_EXP,
            ]
            && dp_rows.len() == 5
            && dp_rows[4].id() == stock::MENU_POCKET_LOCK
            && !setup_p2_ids.contains(&stock::MENU_DIFFUSION)
            && !setup_p2_ids.contains(&stock::MENU_ENGINE),
        "Setup P2 (0x15) has Image Processing (incl. Color Modes & opt-in B&W Filter), Lens & Shutter (7 rows), Display & Power (5 rows incl. Pocket Lock)",
    );
    if has_bw_filter {
        let bw_tbl = m.menu_table(stock::MENU_BW_FILTER)?;
        let bw_rows = read_rows_mach(&m, bw_tbl, 16);
        let bw_lbls: Vec<Option<String>> = bw_rows.iter().map(|row| m.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
        let bw_vals: Vec<u32> = bw_rows.iter().map(|row| row.value()).collect();
        r.eq(
            (bw_lbls.iter().map(|o| o.as_deref()).collect::<Vec<_>>(), bw_vals),
            (
                vec![
                    Some("Off"), Some("Yellow #8"), Some("Orange #21"), Some("Red #25"),
                    Some("Green #11"), Some("Deep Red #29"), Some("Blue (Top)"),
                ],
                (0..=6).collect::<Vec<_>>(),
            ),
            "MENU_BW_FILTER (0x180) has 7 rows [Off, Yellow #8, Orange #21, Red #25, Green #11, Deep Red #29, Blue (Top)]",
        );
    } else {
        r.eq(
            m.call(b.sym("menu_lookup") | 1, &[stock::MENU_BW_FILTER])?,
            0,
            "default build omits MENU_BW_FILTER (0x180)",
        );
    }
    let tc_tbl = m.menu_table(stock::MENU_TONE_CURVE)?;
    let tc_rows = read_rows_mach(&m, tc_tbl, 16);
    let tc_lbls: Vec<Option<String>> = tc_rows.iter().map(|row| m.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let tc_vals: Vec<u32> = tc_rows.iter().map(|row| row.value()).collect();
    r.eq(
        (tc_lbls.iter().map(|o| o.as_deref()).collect::<Vec<_>>(), tc_vals),
        (vec![Some("Standard"), Some("Soft"), Some("Filmic"), Some("DR200"), Some("DR400")], vec![0, 1, 2, 3, 4]),
        "MENU_TONE_CURVE (0x173) has 5 rows [Standard, Soft, Filmic, DR200, DR400]",
    );
    let le_tbl = m.menu_table(stock::MENU_LONG_EXP)?;
    let le_rows = read_rows_mach(&m, le_tbl, 16);
    let le_lbls: Vec<Option<String>> = le_rows.iter().map(|row| m.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let le_vals: Vec<u32> = le_rows.iter().map(|row| row.value()).collect();
    r.eq(
        (le_lbls.iter().map(|o| o.as_deref()).collect::<Vec<_>>(), le_vals),
        (
            vec![
                Some("Off"), Some("45s"), Some("60s"), Some("90s"), Some("120s"),
                Some("180s"), Some("240s"), Some("300s"), Some("480s"), Some("600s"),
            ],
            (0..=9).collect::<Vec<_>>(),
        ),
        "MENU_LONG_EXP (0x17F) has 10 rows [Off, 45s..600s]",
    );
    let setup_p3_tbl = m.menu_table(0x16)?;
    let setup_p3_rows = read_rows_mach(&m, setup_p3_tbl, 16);
    let setup_p3_ids: Vec<u32> = setup_p3_rows.iter().map(|r| r.id()).collect();
    r.check(
        setup_p3_ids.len() == 6
            && setup_p3_rows[0].sid() == 428
            && setup_p3_rows[3].sid() == 361
            && setup_p3_ids[4] == stock::MENU_QUARTZ_DATE
            && !setup_p3_rows.iter().any(|row| row.sid() == 443),
        "Setup P3 (0x16) puts Sound Settings at row 0 (no Video Mode) and Quartz Date directly below Date / Time",
    );
    let eff_tbl = m.menu_table(stock::MENU_CM_EFFECT)?;
    let eff_vals: Vec<u32> = read_rows_mach(&m, eff_tbl, 16).into_iter().map(super::MenuRow::value).collect();
    r.eq(
        eff_vals,
        vec![10, 9, 8, 7, 6, 0, 1, 2, 3, 4, 5],
        "Color Effect (0x12B) rows map -5..0..+5 to NVRAM [10..6, 0, 1..5]",
    );
    let p4_ids = page_ids(&mut m, 0x17)?;
    let has_doom_ok = !b.syms.contains_key("doom_open") || p4_ids.contains(&0x114);
    r.check(
        !p4_ids.contains(&0x23)
            && p4_ids.windows(3).any(|w| w == [s.menu_imager_temp, s.menu_shutter_count, s.menu_screenshot_ael])
            && has_doom_ok,
        "Setup P4 (0x17) has [Imager Temp, Shutter Count, AEL Screenshot] and DOOM",
    );

    for mid in s.menu_qs_slot0..s.menu_qs_slot0 + 8 {
        let slot_tbl = m.menu_table(mid)?;
        let items: Vec<_> = read_rows_mach(&m, slot_tbl, 128).into_iter().filter(|row| row.value() & qs != 0).collect();
        let Some(first) = items.first() else {
            r.check(false, format!("QS slot menu {mid:#x}: expected custom items, found 0"));
            continue;
        };
        let (page, slot) = qs_slot_of(s, first.get() & !1).ok_or("unknown QS slot getter")?;
        let mut ok = items.len() == 13
            && items.iter().any(|row| row.value() == (MENU_LENS_DIST | qs))
            && items.iter().any(|row| row.value() == (MENU_SHUTTER_TYPE | qs));
        for row in &items {
            m.call(row.set() & !1, &[row.value()])?;
            let got_slot = m.call(s.qs_slot_rows, &[page, slot])?;
            let got_tbl = m.menu_table(row.value())?;
            let tbl_ok = if row.value() == (paper | qs) {
                got_tbl == m.menu_table(paper0 | qs)?
            } else if let Some(&va) = gmap.get(&row.value()) {
                got_tbl == va
            } else {
                qs_mids.contains(&row.value())
            };
            if got_tbl == 0 || got_slot != got_tbl || !tbl_ok {
                ok = false;
            }
        }
        r.check(ok, format!("QS slot menu {mid:#x} (page {page} slot {slot}): {} custom items open their QS copies", items.len()));
    }
    m.load_nv_defaults();

    let mut iso_vas = BTreeSet::new();
    for (mid, n1, n3) in [
        (stock::MENU_ISO, "m_iso_1ev", "m_iso_3ev"),
        (s.menu_iso_min, "m_iso_min_1ev", "m_iso_min_3ev"),
    ] {
        for (step, name) in [(0u8, n1), (1u8, n3)] {
            if let Some(sym) = b.syms.get(name) {
                iso_vas.insert(sym.va());
                m.w8(s.nv_iso_step, step);
                r.eq(
                    m.menu_table(mid)?,
                    sym.va(),
                    format!("Get_Menu_Table({mid:#x}) with ISO step {step} -> {name}"),
                );
            }
        }
    }
    m.load_nv_defaults();

    let reclaimed_menu = s.reclaimed_menu.0..s.reclaimed_menu.1;
    let st = menu_tables(&mut ms, 0..0x200);
    let bt = menu_tables(&mut m, 0..0x200);
    let all_ids: BTreeSet<u32> = st.keys().chain(bt.keys()).copied().collect();
    let changed: Vec<u32> = all_ids
        .into_iter()
        .filter(|i| {
            !gmap.contains_key(i)
                && *i != paper
                && !(s.menu_qs_slot0..s.menu_qs_slot0 + 8).contains(i)
                && !st.get(i).is_some_and(|v| reclaimed_menu.contains(v))
                && !bt.get(i).is_some_and(|v| iso_vas.contains(v))
                && st.get(i) != bt.get(i)
        })
        .collect();
    r.eq(changed, vec![], format!("other menu ids resolve as stock ({} stock ids)", st.len()));
    Ok(())
}

fn check_strings(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    let strs = &b.catalog.strings;
    r.eq(b.img.u32(b.sym("dp2m_string_count")), strs.len() as u32, "dp2m_string_count = catalog.c");
    let (sid0, title, auto_sid) = (stock::STOCK_SIDS, b.cat("SID_PAPER_TITLE"), b.cat("SID_PAPER_AUTO"));
    let mut bad = Vec::new();
    for (i, s) in strs.iter().enumerate() {
        let sid = sid0 + i as u32;
        for lang in [0u32, 1, 16] {
            if m.ui_string(sid, lang)?.as_deref() != Some(s.as_str()) {
                bad.push((sid, lang));
            }
        }
    }
    r.eq(bad, vec![], format!("UI string lookup of all {} dp2m strings (languages 0, 1, 16)", strs.len()));

    let exp_titles = ["Print Paper", "Print Paper", "Darkroom Paper", "LUT Slot", "DuoTone Palette"];
    for (cls, exp) in exp_titles.iter().enumerate() {
        let cm = b.catalog.films.iter().find(|f| f.paper_cls == cls as u32).map_or(0, |f| f.cm);
        m.w8(s.nv_cm, cm as u8);
        r.eq(m.ui_string(title, 0)?, Some((*exp).to_owned()), format!("paper title for cm {cm} (class {cls}) -> {exp}"));
    }

    let auto_base = (auto_sid - sid0) as usize;
    let mut bad_auto = Vec::new();
    for f in &b.catalog.films {
        m.w8(s.nv_cm, f.cm as u8);
        let exp_idx = if (1..=4).contains(&f.paper_cls) {
            auto_base + 1 + ((f.paper_cls - 1) * 8 + f.auto_paper) as usize
        } else {
            auto_base
        };
        let exp = strs[exp_idx].as_str();
        if m.ui_string(auto_sid, 0)?.as_deref() != Some(exp) {
            bad_auto.push((f.cm, exp.to_owned()));
        }
    }
    r.eq(bad_auto, vec![], format!("SID_PAPER_AUTO resolves to active film auto paper for all {} films", b.catalog.films.len()));
    let v3_bad: Vec<_> = b
        .catalog
        .films
        .iter()
        .filter(|f| strs[(f.cm - 9) as usize].starts_with("Vision3 "))
        .filter_map(|f| {
            let name = &strs[(f.cm - 9) as usize];
            m.w8(s.nv_cm, f.cm as u8);
            let got = m.ui_string(auto_sid, 0).ok().flatten();
            (f.auto_paper != 6 || got.as_deref() != Some("Auto: Kodak 2393")).then_some((name.clone(), f.auto_paper, got))
        })
        .collect();
    r.eq(v3_bad, vec![], "all Vision3 stocks default to Kodak 2393 (auto_paper=6, Auto: Kodak 2393)");
    m.load_nv_defaults();

    let s = b.img.stock();
    if let Some(af) = s.af_limit {
        r.eq(
            m.ui_string(658, 0)?.as_deref(),
            Some(af.mfd_str),
            format!("sid 658 relabeled from DP3M 0.226m to {} MFD {}", b.img.model.name(), af.mfd_str),
        );
    }
    let mut diff = Vec::new();
    for sid in 0..sid0 {
        if s.af_limit.is_some() && sid == 658 {
            continue;
        }
        for lang in [0u32, 1] {
            let Ok(exp) = ms.ui_string(sid, lang) else { continue };
            if m.ui_string(sid, lang)? != exp {
                diff.push((sid, lang));
            }
        }
    }
    r.eq(
        diff,
        vec![],
        if s.af_limit.is_some() {
            format!("stock sids 0..{} (except 658) unchanged (languages 0, 1)", sid0 - 1)
        } else {
            format!("stock sids 0..{} unchanged (languages 0, 1)", sid0 - 1)
        },
    );
    Ok(())
}

fn check_settings(b: &Build, r: &mut Report) -> Result<BTreeMap<String, u32>, String> {
    let s = b.img.stock();
    let nv_reserved = (s.nv_block + 0x04, s.nv_block + 0x14);
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let mut values: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    for &rows in menu_map(b).values() {
        for row in read_rows_img(&b.img, rows, 128) {
            values.entry(row.get() & !1).or_default().insert(row.value());
        }
    }
    let mut names: Vec<String> = b
        .syms
        .keys()
        .filter_map(|n| n.strip_prefix("nv_get_").filter(|&k| k != "none").map(str::to_owned))
        .collect();
    names.sort();

    let (mut addrs, mut vals) = (BTreeMap::new(), BTreeMap::new());
    for name in &names {
        let get = b.sym(&format!("nv_get_{name}"));
        let put = b.sym(&format!("nv_set_{name}"));
        let vs: Vec<u32> = values.get(&get).map_or_default(|s| s.iter().copied().collect());
        if !r.check(vs.len() > 1, format!("nv {name}: menu values {vs:?}")) {
            continue;
        }
        let before = m.rd(s.nv_block, stock::NV_LEN);
        m.cpu.start_write_log(&[STACK, s.lv_dirty]);
        m.call(put, &[*vs.last().unwrap()])?;
        let log = m.cpu.stop_write_log();
        let after = m.rd(s.nv_block, stock::NV_LEN);
        let changed: Vec<u32> = (0..stock::NV_LEN)
            .filter(|&i| before[i] != after[i])
            .map(|i| s.nv_block + i as u32)
            .collect();
        let df_nr_addr = s.nv_block + 0x40B;
        let (addr, ok) = if name == "long_exp_nr" {
            let res_chg: Vec<u32> = changed.iter().copied().filter(|&a| a != df_nr_addr).collect();
            let a = (res_chg.len() == 1).then(|| res_chg[0]);
            let ok = a.is_some_and(|a| {
                a >= nv_reserved.0
                    && a < nv_reserved.1
                    && m.u8(df_nr_addr) == 3
                    && outside(&log, &[(a, a + 1), (df_nr_addr, df_nr_addr + 1)]).is_empty()
            });
            (a, ok)
        } else {
            let a = (changed.len() == 1).then(|| changed[0]);
            let ok = a.is_some_and(|a| a >= nv_reserved.0 && a < nv_reserved.1 && outside(&log, &[(a, a + 1)]).is_empty());
            (a, ok)
        };
        r.check(
            ok,
            format!("nv_set_{name} writes only NVRAM {:?} (reserved +0x04..+0x13)", addr.map(|a| format!("{a:#x}"))),
        );
        let Some(a) = addr else { continue };
        let mut rt = Vec::new();
        for &v in &vs {
            m.call(put, &[v])?;
            if m.call(get, &[])? != v || (name == "long_exp_nr" && m.u8(df_nr_addr) != if v != 0 { 3 } else { 0 }) {
                rt.push(v);
            }
        }
        let oob = *vs.last().unwrap() + 1;
        // packed bytes: NV_PEAKCOL (+0x08), NV_PEAKSENS (+0x0D), NV_ZEBRALVL (+0x0E), NV_EXIF_META (+0x12), NV_EXTRA_FX (+0x13)
        let oob_raw = if name == "quartz_date" || name == "mf_enlarge" {
            (oob << 2) as u8
        } else if matches!(name.as_str(), "diffusion" | "vignette") {
            0xE0u8 // vig==7 (> 0xD3) -> entire NV_EXTRA_FX reads as 0
        } else if matches!(name.as_str(), "exif_meta" | "long_exp_nr" | "lens_dist" | "shutter_type") {
            0x10u8 // > 0x0F -> entire NV_EXIF_META reads as 0
        } else if matches!(
            name.as_str(),
            "peakcol" | "focus_ring" | "peak_mf_only" | "mf_dof" | "center_mark"
                | "zebralvl" | "zebra_col" | "outer_frame" | "usb_mode"
        ) {
            0xC0u8 // center_mark==3 / usb_mode==3 (> 0xBF) -> entire NV_PEAKCOL / NV_ZEBRALVL reads as 0
        } else if matches!(
            name.as_str(),
            "peaksens" | "af_priority" | "lcd_wake"
        ) {
            0x80u8 // reserved bit 7 (> 0x7F) -> entire NV_PEAKSENS reads as 0
        } else {
            oob as u8
        };
        m.w8(a, oob_raw);
        r.check(
            rt.is_empty() && m.call(get, &[])? == 0,
            format!("nv {name}: {}..{} round-trip, corrupt {oob_raw:#x} reads as 0", vs[0], vs.last().unwrap()),
        );
        m.w8(a, 0);
        if name == "long_exp_nr" {
            m.w8(df_nr_addr, 0);
        }
        addrs.insert(name.clone(), a);
        vals.insert(name.clone(), *vs.last().unwrap());
    }
    if addrs.contains_key("diffusion") && addrs.contains_key("quartz_date") && addrs.contains_key("vignette") {
        let mut cross_bad = Vec::new();
        for d in 0..=3u32 {
            for q in 0..=4u32 {
                for v in 0..=6u32 {
                    m.call(b.sym("nv_set_diffusion"), &[d])?;
                    m.call(b.sym("nv_set_quartz_date"), &[q])?;
                    m.call(b.sym("nv_set_vignette"), &[v])?;
                    let gd = m.call(b.sym("nv_get_diffusion"), &[])?;
                    let gq = m.call(b.sym("nv_get_quartz_date"), &[])?;
                    let gv = m.call(b.sym("nv_get_vignette"), &[])?;
                    if (gd, gq, gv) != (d, q, v) {
                        cross_bad.push((d, q, v, gd, gq, gv));
                    }
                }
            }
        }
        r.eq(cross_bad, vec![], "NV_EXTRA_FX packed diffusion[1:0] + quartz_date[4:2] + vignette[7:5] 4x5x7 cross-product");
    }
    if addrs.contains_key("exif_meta")
        && addrs.contains_key("long_exp_nr")
        && addrs.contains_key("lens_dist")
        && addrs.contains_key("shutter_type")
    {
        let mut cross_bad = Vec::new();
        let shut_stock_va = s.nv_block + 0x411;
        m.w8(shut_stock_va, 0x02);
        for em in 0..=1u32 {
            for nr in 0..=1u32 {
                for ld in 0..=1u32 {
                    for st in 0..=1u32 {
                        m.call(b.sym("nv_set_exif_meta"), &[em])?;
                        m.call(b.sym("nv_set_long_exp_nr"), &[nr])?;
                        m.call(b.sym("nv_set_lens_dist"), &[ld])?;
                        m.call(b.sym("nv_set_shutter_type"), &[st])?;
                        let gem = m.call(b.sym("nv_get_exif_meta"), &[])?;
                        let gnr = m.call(b.sym("nv_get_long_exp_nr"), &[])?;
                        let gld = m.call(b.sym("nv_get_lens_dist"), &[])?;
                        let gst = m.call(b.sym("nv_get_shutter_type"), &[])?;
                        let df = m.u8(s.nv_block + 0x40B);
                        let raw411 = m.u8(shut_stock_va);
                        if (gem, gnr, gld, gst, df, raw411) != (em, nr, ld, st, if nr != 0 { 3 } else { 0 }, 0x02) {
                            cross_bad.push((em, nr, ld, st, gem, gnr, gld, gst, df, raw411));
                        }
                    }
                }
            }
        }
        m.w8(shut_stock_va, 0);
        r.eq(
            cross_bad,
            vec![],
            "NV_EXIF_META packed exif_meta[0] + long_exp_nr[1] + lens_dist[2] + shutter_type[3] 2x2x2x2 cross-product (NV+0x40B sync, NV+0x411 untouched)",
        );
    }
    if addrs.contains_key("peakcol") && addrs.contains_key("focus_ring") && addrs.contains_key("peak_mf_only") && addrs.contains_key("mf_dof") && addrs.contains_key("center_mark") {
        let mut cross_bad = Vec::new();
        for c in 0..=3u32 {
            for fr in 0..=3u32 {
                for pm in 0..=1u32 {
                    for md in 0..=1u32 {
                        for cm in 0..=2u32 {
                            m.call(b.sym("nv_set_peakcol"), &[c])?;
                            m.call(b.sym("nv_set_focus_ring"), &[fr])?;
                            m.call(b.sym("nv_set_peak_mf_only"), &[pm])?;
                            m.call(b.sym("nv_set_mf_dof"), &[md])?;
                            m.call(b.sym("nv_set_center_mark"), &[cm])?;
                            let gc = m.call(b.sym("nv_get_peakcol"), &[])?;
                            let gf = m.call(b.sym("nv_get_focus_ring"), &[])?;
                            let gp = m.call(b.sym("nv_get_peak_mf_only"), &[])?;
                            let gd = m.call(b.sym("nv_get_mf_dof"), &[])?;
                            let gm = m.call(b.sym("nv_get_center_mark"), &[])?;
                            if (gc, gf, gp, gd, gm) != (c, fr, pm, md, cm) {
                                cross_bad.push((c, fr, pm, md, cm, gc, gf, gp, gd, gm));
                            }
                        }
                    }
                }
            }
        }
        r.eq(cross_bad, vec![], "NV_PEAKCOL packed peakcol[1:0] + focus_ring[3:2] + peak_mf_only[4] + mf_dof[5] + center_mark[7:6] 4x4x2x2x3 cross-product");
    }
    if addrs.contains_key("peaksens") && addrs.contains_key("mf_enlarge") && addrs.contains_key("af_priority") && addrs.contains_key("lcd_wake") {
        let mut cross_bad = Vec::new();
        for ps in 0..=3u32 {
            for me in 0..=4u32 {
                for ap in 0..=1u32 {
                    for lw in 0..=1u32 {
                        m.call(b.sym("nv_set_peaksens"), &[ps])?;
                        m.call(b.sym("nv_set_mf_enlarge"), &[me])?;
                        m.call(b.sym("nv_set_af_priority"), &[ap])?;
                        m.call(b.sym("nv_set_lcd_wake"), &[lw])?;
                        let gp = m.call(b.sym("nv_get_peaksens"), &[])?;
                        let gm = m.call(b.sym("nv_get_mf_enlarge"), &[])?;
                        let ga = m.call(b.sym("nv_get_af_priority"), &[])?;
                        let gw = m.call(b.sym("nv_get_lcd_wake"), &[])?;
                        if (gp, gm, ga, gw) != (ps, me, ap, lw) {
                            cross_bad.push((ps, me, ap, lw, gp, gm, ga, gw));
                        }
                    }
                }
            }
        }
        r.eq(cross_bad, vec![], "NV_PEAKSENS packed peaksens[1:0] + mf_enlarge[4:2] + af_priority[5] + lcd_wake[6] 4x5x2x2 cross-product");
    }
    if addrs.contains_key("zebralvl") && addrs.contains_key("zebra_col") && addrs.contains_key("outer_frame") && addrs.contains_key("usb_mode") {
        let mut cross_bad = Vec::new();
        for zl in 0..=4u32 {
            for zc in 0..=3u32 {
                for of in 0..=1u32 {
                    for um in 0..=2u32 {
                        m.call(b.sym("nv_set_zebralvl"), &[zl])?;
                        m.call(b.sym("nv_set_zebra_col"), &[zc])?;
                        m.call(b.sym("nv_set_outer_frame"), &[of])?;
                        m.call(b.sym("nv_set_usb_mode"), &[um])?;
                        let gl = m.call(b.sym("nv_get_zebralvl"), &[])?;
                        let gc = m.call(b.sym("nv_get_zebra_col"), &[])?;
                        let go = m.call(b.sym("nv_get_outer_frame"), &[])?;
                        let gu = m.call(b.sym("nv_get_usb_mode"), &[])?;
                        if (gl, gc, go, gu) != (zl, zc, of, um) {
                            cross_bad.push((zl, zc, of, um, gl, gc, go, gu));
                        }
                    }
                }
            }
        }
        r.eq(cross_bad, vec![], "NV_ZEBRALVL packed zebralvl[2:0] + zebra_col[4:3] + outer_frame[5] + usb_mode[7:6] 5x4x2x3 cross-product");
    }
    let uniq: BTreeSet<u32> = addrs.values().copied().collect();
    let shared = 2 * usize::from(addrs.contains_key("diffusion") && addrs.contains_key("quartz_date") && addrs.contains_key("vignette"))
        + 4 * usize::from(addrs.contains_key("exif_meta") && addrs.contains_key("long_exp_nr") && addrs.contains_key("lens_dist") && addrs.contains_key("shutter_type") && addrs.contains_key("snap_focus"))
        + 4 * usize::from(addrs.contains_key("peakcol") && addrs.contains_key("focus_ring") && addrs.contains_key("peak_mf_only") && addrs.contains_key("mf_dof") && addrs.contains_key("center_mark"))
        + 3 * usize::from(addrs.contains_key("peaksens") && addrs.contains_key("mf_enlarge") && addrs.contains_key("af_priority") && addrs.contains_key("lcd_wake"))
        + 3 * usize::from(addrs.contains_key("zebralvl") && addrs.contains_key("zebra_col") && addrs.contains_key("outer_frame") && addrs.contains_key("usb_mode"));
    let expected_uniq = addrs.len() - shared;
    r.eq(uniq.len(), expected_uniq, "settings use distinct NVRAM bytes (packed NV_PEAKCOL, NV_PEAKSENS, NV_ZEBRALVL, NV_EXIF_META, NV_EXTRA_FX)");

    let nor = Nor::install(&mut m);
    for (name, &v) in &vals {
        m.call(b.sym(&format!("nv_set_{name}")), &[v])?;
    }
    m.call(s.nv_flush, &[])?;
    let (off, n, buf) = nor.writes.borrow().last().cloned().unwrap_or((0, 0, Vec::new()));
    let mut rec = BTreeMap::new();
    if off == 8 {
        for (name, &a) in &addrs {
            let raw = buf[0x18 + (a - s.nv_block) as usize] as u32;
            let unpacked = match name.as_str() {
                "exif_meta" => raw & 1,
                "long_exp_nr" => (raw >> 1) & 1,
                "lens_dist" => (raw >> 2) & 1,
                "shutter_type" => (raw >> 3) & 1,
                "snap_focus" => raw >> 4,
                "diffusion" | "peakcol" | "peaksens" => raw & 3,
                "quartz_date" | "mf_enlarge" => (raw >> 2) & 7,
                "vignette" => (raw >> 5) & 7,
                "focus_ring" => (raw >> 2) & 3,
                "peak_mf_only" => (raw >> 4) & 1,
                "mf_dof" | "af_priority" | "outer_frame" => (raw >> 5) & 1,
                "center_mark" | "usb_mode" => (raw >> 6) & 3,
                "lcd_wake" => (raw >> 6) & 1,
                "zebralvl" => raw & 7,
                "zebra_col" => (raw >> 3) & 3,
                _ => raw,
            };
            rec.insert(name.clone(), unpacked);
        }
    }
    r.eq(rec, vals.clone(), "stock flush writes the settings into the NOR record (block at NOR 0x20)");
    {
        let mut d = nor.data.borrow_mut();
        d[0..4].copy_from_slice(&0x2012_0918u32.to_be_bytes());
        d[off as usize..(off + n) as usize].copy_from_slice(&buf);
    }
    m.wr(s.nv_block, &vec![0u8; stock::NV_PERSIST]);
    m.call(s.nv_load, &[s.nv_block])?;
    let mut got = BTreeMap::new();
    for name in vals.keys() {
        got.insert(name.clone(), m.call(b.sym(&format!("nv_get_{name}")), &[])?);
    }
    r.eq(got, vals, "settings survive NOR flush + boot load");
    Ok(addrs)
}

fn check_bracketing(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    for idx in [1u16, 3] {
        m.w16(s.bkt_step_idx, idx);
        let step = b.img.u32(s.bkt_step_tbl + 4 * idx as u32) as i32;
        for (order, ev) in [
            (0u8, &[0i32, 1, -1][..]),
            (4, &[0, 2, 1, -1, -2][..]),
            (6, &[2, 1, 0, -1, -2][..]),
            (7, &[-2, -1, 0, 1, 2][..]),
        ] {
            m.w8(s.nv_bkt_ord, order);
            let cnt = m.call(s.bkt_count, &[])? as usize;
            let mut got_ev = Vec::new();
            for i in 0..ev.len() {
                got_ev.push(m.call(s.bkt_ev_q16, &[i as u32])? as i32);
            }
            let exp_ev: Vec<i32> = ev.iter().map(|&e| e * step).collect();
            r.eq((cnt, got_ev), (ev.len(), exp_ev), format!("bracketing order {order} step {:.3} EV", step as f64 / 65536.0));
        }
    }
    Ok(())
}

fn check_min_shutter(b: &Build, r: &mut Report, nv: u32) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let tv = &b.catalog.tv_min;
    let a_stop = s.autoiso_a + if b.img.model == CameraModel::Dp1m { 16 } else { 14 };
    let (mut a_bad, mut p_bad) = (Vec::new(), Vec::new());
    for idx in [0u8, 1, 2, 3, 4, 5, 6, 7, 0xFF] {
        m.w8(nv, idx);
        m.run_slice(s.autoiso_a, a_stop, 1_000_000, STACK.1, &[(0, 0), (1, 0x1234_5678)])?;
        let exp_a = tv[if idx <= 6 { idx as usize } else { 0 }] as u32;
        if (m.cpu.r[0], m.cpu.r[1]) != (exp_a, 0x1234_5678) {
            a_bad.push(idx);
        }
        for site in s.autoiso_p {
            m.run_slice(site, site + 4, 1_000_000, STACK.1, &[(0, 0), (6, 0)])?;
            let exp_p = if (1..=6).contains(&idx) {
                (tv[idx as usize] + 0x30000) as u32
            } else {
                s.autoiso_p_default_q16
            };
            if m.cpu.r[0] != exp_p {
                p_bad.push((site, idx));
            }
        }
    }
    r.eq(a_bad, vec![], "ISO Auto min shutter, A mode: table value, idx > 6 -> Auto, r1 kept");
    r.eq(p_bad, vec![], "ISO Auto min shutter, P mode (both sites): table value + 3 EV, Auto -> model stock default");
    Ok(())
}

fn check_auto_iso50(b: &Build, r: &mut Report) -> Result<(), String> {
    use std::cell::Cell;
    let s = b.img.stock();

    if !b.syms.contains_key("m_iso_min_1ev") {
        return Ok(());
    }

    let mut m = Machine::new(&b.img, 0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    // 1. Lower-limit menu row 0 is ISO 50 (value 1, sid 53, stock ISO 50 icons, id 0x157 untouched by update_d2_rows)
    for (step, name) in [(0u8, "m_iso_min_1ev"), (1u8, "m_iso_min_3ev")] {
        m.w8(s.nv_iso_step, step);
        let d2_va = m.menu_table(s.menu_iso_min)?;
        let rows = read_rows_mach(&m, d2_va, 16);
        let r0 = &rows[0];
        r.check(
            rows.len() == 8
                && r0.id() == 0x0157
                && r0.w[1] == 0x0100_012B
                && r0.w[2] == 0x0070_0175
                && r0.sid() == 53
                && r0.value() == 1,
            format!("{name}: 8 rows, row 0 = ISO 50 (id 0x157, stock icons 0x12b/0x70/0x175, sid 53, v=1)"),
        );
    }

    // 2. Setter/getter round-trip for min = 1 in 1-EV and 1/3-EV modes + dynamic row enable updaters
    for step in [0u8, 1] {
        m.w8(s.nv_iso_step, step);
        m.w8(s.nv_auto_iso_max, 5); // ISO 200 (lowest valid auto-ISO max row)
        m.call(s.set_auto_iso_min, &[1])?;
        let got_ui = m.call(s.get_auto_iso_min_ui, &[])?;
        let nv_min = m.u8(s.nv_auto_iso_min);
        let ae_min = m.u8(s.ae_state + 0x20);
        m.call(s.update_d2_rows, &[])?;
        m.call(s.update_d3_rows, &[])?;
        let d2_va = m.menu_table(s.menu_iso_min)?;
        let d3_va = m.menu_table(s.menu_iso_max)?;
        let d2 = read_rows_mach(&m, d2_va, 16);
        let d3 = read_rows_mach(&m, d3_va, 32);
        let iso50_en = d2[0].w[1] >> 24 == 1;
        let d3_200_en = d3[0].w[1] >> 24 == 1;
        r.check(
            got_ui == 1 && nv_min == 1 && ae_min == 1 && iso50_en && d3_200_en,
            format!("Auto-ISO min=1 (step {step}): getter=1, NV=1, AE=1, min/max row 0 enabled"),
        );
    }
    r.eq(
        m.call(s.iso_next_1ev_up, &[1])?,
        5,
        "iso_next_1ev_up(1) -> 5 (ISO 200, lowest valid auto-ISO max row)",
    );

    // 3. Native AE solver (ae_solve_core via AE_SOLVE_UI) in A, P and S modes across bright, borderline & dim EVs
    let bv_m = Rc::new(Cell::new(0i32));
    let bv_s = Rc::new(Cell::new(0i32));
    { let bv = Rc::clone(&bv_m); m.stub_on(s.ae_sensor_ev100, move |_| Some(bv.get() as u32)); }
    { let bv = Rc::clone(&bv_s); ms.stub_on(s.ae_sensor_ev100, move |_| Some(bv.get() as u32)); }
    m.load_nv_defaults();
    ms.load_nv_defaults();
    m.w8(s.flash_state, 1);
    ms.w8(s.flash_state, 1);
    m.call(s.ae_enable_lv_meter, &[1, 1])?;
    ms.call(s.ae_enable_lv_meter, &[1, 1])?;

    let solve = |mach: &mut Machine, bv_cell: &Cell<i32>, ae_mode: u32, step: u8, min_ui: u8, max_ui: u8, bv_q16: i32| -> Result<(i32, u8, u16, u16), String> {
        bv_cell.set(bv_q16);
        mach.load_nv_defaults();
        mach.w8(s.flash_state, 1);
        mach.w8(s.nv_iso_step, step);
        mach.w8(s.nv_auto_iso_min, min_ui);
        mach.w8(s.nv_auto_iso_max, max_ui);
        mach.w8(s.nv_iso, 0); // Auto ISO
        mach.w8(s.nv_minshutter, 0);   // stock min shutter
        let min_ae = mach.call(s.ae_map_iso_idx, &[min_ui as u32])?;
        let max_ae = mach.call(s.ae_map_iso_idx, &[max_ui as u32])?;
        mach.call(s.ae_set_mode, &[ae_mode])?;
        mach.call(s.ae_set_iso_step, &[step as u32])?;
        mach.call(s.ae_set_auto_iso_min, &[min_ae])?;
        mach.call(s.ae_set_auto_iso_max, &[max_ae])?;
        mach.call(s.ae_sync_iso, &[0])?;
        mach.call(s.ae_sync_av, &[])?;
        mach.call(s.ae_sync_tv, &[])?;
        mach.call(s.ae_sync_ev, &[9])?; // 0.0 EV comp
        mach.call(s.ae_solve_ui, &[])?;
        let sv = mach.u32(s.ae_state + 0x10) as i32;
        let committed = mach.call(s.get_committed_iso, &[])? as u8;
        let av = mach.u16(s.ae_out_av_idx);
        let tv = mach.u16(s.ae_out_tv_idx);
        Ok((sv, committed, av, tv))
    };

    // Bright EV (BV 12.0): A (2), P (4), S (3) in both 1/3-EV and 1-EV settle on exact ISO 50; negative control min=2 -> ISO 100
    for (ae_mode, label) in [(2u32, "A"), (4, "P"), (3, "S")] {
        for step in [0u8, 1] {
            let (sv50, idx50, _, _) = solve(&mut m, &bv_m, ae_mode, step, 1, 14, 12 << 16)?;
            let (sv100, idx100, _, _) = solve(&mut m, &bv_m, ae_mode, step, 2, 14, 12 << 16)?;
            r.eq(
                (sv50, idx50, sv100, idx100),
                (0x40000, 1, 0x50000, 2),
                format!("AE {label} mode (step {step}) bright BV 12: min=50 -> Sv 4.0/idx 1; neg control min=100 -> Sv 5.0/idx 2"),
            );
        }
    }

    // Borderline EV in 1/3-EV mode (< 1 EV spare below ISO 100): must jump directly 4.0 -> 5.0 (no ISO 64/80) and match stock
    let a_bv0 = (s.autoiso_default_q16 + 0x0003_5556) as i32;
    let a_bv1 = (s.autoiso_default_q16 + 0x0003_AAAB) as i32;
    let p_bv0 = s.autoiso_p_default_q16 as i32;
    let p_bv1 = (s.autoiso_p_default_q16 + 0x0000_5555) as i32;
    let mut border_bad = Vec::new();
    for (ae_mode, bv_q16) in [
        (2u32, a_bv0), // A @ f/2.8: Tv(50) = thresh - 2/3 < thresh, Tv(100) = thresh + 1/3 >= thresh
        (2, a_bv1),    // A @ f/2.8: Tv(50) = thresh - 1/3 < thresh, Tv(100) = thresh + 2/3 >= thresh
        (4, p_bv0),    // P: EV(50) < p_thresh, EV(100) >= p_thresh
        (4, p_bv1),    // P: EV(50) < p_thresh, EV(100) >= p_thresh
    ] {
        let got = solve(&mut m, &bv_m, ae_mode, 1, 1, 14, bv_q16)?;
        let exp = solve(&mut ms, &bv_s, ae_mode, 1, 2, 14, bv_q16)?;
        if got != exp || got.0 != 0x50000 || got.1 != 2 {
            border_bad.push((ae_mode, bv_q16, got, exp));
        }
    }
    r.eq(border_bad, vec![], "1/3-EV borderline EV (< 1 EV spare): jumps 4.0 -> 5.0 (no ISO 64/80), matches stock");

    // Dim EV (BV 6.0): min=50 produces exact stock Sv/idx/Av/Tv in A and P modes (both 1-EV and 1/3-EV)
    let mut dim_bad = Vec::new();
    for ae_mode in [2u32, 4] {
        for step in [0u8, 1] {
            let got = solve(&mut m, &bv_m, ae_mode, step, 1, 14, 6 << 16)?;
            let exp = solve(&mut ms, &bv_s, ae_mode, step, 2, 14, 6 << 16)?;
            if got != exp || got.0 <= 0x50000 {
                dim_bad.push((ae_mode, step, got, exp));
            }
        }
    }
    r.eq(dim_bad, vec![], "dim BV 6.0 (A & P, 1-EV & 1/3-EV): min=50 matches stock Auto-ISO exactly");

    // Stock-identical check when lower limit >= ISO 100 (min = 2 and 5 across dim/mid/bright EVs)
    let mut stock_bad = Vec::new();
    for ae_mode in [2u32, 4] {
        for step in [0u8, 1] {
            for min_ui in [2u8, 5] {
                for bv_ev in [6i32, 9, 12, 15] {
                    let got = solve(&mut m, &bv_m, ae_mode, step, min_ui, 14, bv_ev << 16)?;
                    let exp = solve(&mut ms, &bv_s, ae_mode, step, min_ui, 14, bv_ev << 16)?;
                    if got != exp {
                        stock_bad.push((ae_mode, step, min_ui, bv_ev, got, exp));
                    }
                }
            }
        }
    }
    r.eq(stock_bad, vec![], "lower limit >= ISO 100: byte-identical to stock across A/P, 1-EV/1/3-EV, BV 6..15");

    // 4. Committed ISO 1 -> capture speed 50 -> IPC cmd 0x20 byte 0x18 (M5 LinLUTs50) & sensor gain 0x01FF
    let (_, idx50, _, _) = solve(&mut m, &bv_m, 2, 1, 1, 14, 12 << 16)?;
    let speed = m.call(s.iso_idx_to_speed, &[idx50 as u32])?;
    let ipc_code = m.call(s.iso_speed_to_m5, &[speed])?;
    let gain = m.call(s.iso_speed_to_gain, &[speed])?;
    // Run the actual M6M capture IPC ISO conversion slice (ldrh r0,[r0,#0x1c]; bl iso_speed_to_m5)
    m.w16(SCRATCH + 0x1C, speed as u16);
    m.run_slice(s.ipc_iso_load, s.ipc_iso_load + 6, 100_000, STACK.1, &[(0, SCRATCH)])?;
    let slice_ipc = m.cpu.r[0];
    r.eq(
        (idx50, speed, ipc_code, slice_ipc, gain),
        (1, 50, 0x18, 0x18, 0x01FF),
        "committed ISO 1 -> speed 50 (EXIF/meta) -> IPC 0x18 (M5 LinLUTs50) & sensor gain 0x01FF",
    );
    Ok(())
}

fn check_ipc(b: &Build, r: &mut Report, addrs: &BTreeMap<String, u32>) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let (cmd, meta) = (SCRATCH + 0x100, SCRATCH + 0x200);
    let mut regs_bad = Vec::new();

    let mut pack = |cm: u32, cs: u32, nv: &BTreeMap<&str, u32>| -> Result<(u8, u8, u32), String> {
        for (&k, &v) in nv {
            if let Some(&a) = addrs.get(k) {
                m.w8(a, v as u8);
            }
        }
        m.wr(meta + 0x1D, &[cs as u8, cm as u8]);
        m.w32(STACK.1 + 0x04, u32::from(cs == 2));
        m.w32(STACK.1 + 0x14, meta);
        m.wr(cmd, &[0u8; 8]);
        m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
        if (m.cpu.r[0], m.cpu.r[1]) != (0, 0x3F80_0000) {
            regs_bad.push((cm, cs));
        }
        Ok((m.u8(cmd + 5), m.u8(cmd + 6), m.u32(STACK.1 + 0x04)))
    };

    let mut zero = BTreeMap::new();
    for k in ["engine", "grain", "halation", "fill", "color_paper", "bw_paper", "lut_slot"] {
        zero.insert(k, 0u32);
    }

    let mut bad_stock = Vec::new();
    for cm in 0..FILM_MODE0 {
        if pack(cm, 0, &zero)?.0 as u32 != cm {
            bad_stock.push(cm);
        }
    }
    r.eq(bad_stock, vec![], "cmd[5] = stock color modes 0..8 unchanged");

    for cls in 0..5u32 {
        let fs: Vec<&FilmEntry> = b.catalog.films.iter().filter(|f| f.paper_cls == cls).collect();
        let papers: Vec<u32> = match cls {
            1 | 2 => (0..=10).collect(),
            3 | 4 => (0..=8).collect(),
            _ => vec![0, 3],
        };
        let mut bad = Vec::new();
        for f in &fs {
            for &p in &papers {
                let mut nv = zero.clone();
                if cls != 0 {
                    nv.insert(paper_nv(cls), p);
                }
                if pack(f.cm, 0, &nv)?.0 as u32 != packed_of(f, &nv) {
                    bad.push((f.cm, p));
                }
            }
        }
        r.eq(
            bad,
            vec![],
            format!("cmd[5] packed mode, paper class {cls}: {} films x papers {}..{}", fs.len(), papers[0], papers.last().unwrap()),
        );
    }

    let f0 = &b.catalog.films[0];
    let mut bad_p1d = Vec::new();
    for e in 0..2u32 {
        for g in 0..5u32 {
            for h in 0..5u32 {
                for fill in [0u32, 3] {
                    for cs in [1u32, 2] {
                        let mut nv = zero.clone();
                        nv.insert("engine", e);
                        nv.insert("grain", g);
                        nv.insert("halation", h);
                        nv.insert("fill", fill);
                        let (_, got_b, got_slot) = pack(f0.cm, cs, &nv)?;
                        let got = got_b as u32;
                        let exp = cs | ((e | (u32::from(g != 0) << 1) | (u32::from(h != 0) << 2)) << 2) | (fill << 5);
                        let gl = if g != 0 { (g - 1) & 3 } else { 0 };
                        let hl = if h != 0 { (h - 1) & 3 } else { 0 };
                        let exp_slot = u32::from(cs == 2) | (gl << 4) | (hl << 6);
                        if got != exp || got_slot != exp_slot {
                            bad_p1d.push((e, g, h, fill, cs, got, got_slot));
                        }
                    }
                }
            }
        }
    }
    r.eq(bad_p1d, vec![], "cmd[6] + cmd[0x0C] pack 5-state grain/halation levels + engine/fill/cs (200 combos)");
    if let Some(nf) = b.catalog.films.iter().find(|f| f.paper_cls == 1) {
        let mut bad_np = Vec::new();
        for p in [9u32, 10u32] {
            for e in 0..2u32 {
                for g in [0u32, 4] {
                    for h in [0u32, 3] {
                        for fill in [0u32, 2] {
                            let mut nv = zero.clone();
                            nv.insert("color_paper", p);
                            nv.insert("engine", e);
                            nv.insert("grain", g);
                            nv.insert("halation", h);
                            nv.insert("fill", fill);
                            let (got_cm, got_p1d, _) = pack(nf.cm, 1, &nv)?;
                            let exp_cm = (199 + ((nf.packed - 23) >> 3)) as u8;
                            let b0 = u32::from(p == 10);
                            let exp_p1d = (1u32 | ((b0 | (u32::from(g != 0) << 1) | (u32::from(h != 0) << 2)) << 2) | (fill << 5) | 0x80) as u8;
                            if got_cm != exp_cm || got_p1d != exp_p1d {
                                bad_np.push((p, e, g, h, fill, got_cm, got_p1d));
                            }
                        }
                    }
                }
            }
        }
        // non-negative film must not set bit 7 even when NV_COLOR_PAPER == 10
        let mut nv = zero.clone();
        nv.insert("color_paper", 10);
        nv.insert("engine", 1);
        let non_neg_p1d = pack(f0.cm, 1, &nv)?.1;
        r.check(
            bad_np.is_empty() && non_neg_p1d == (1 | (1 << 2)),
            "color negative Flat Scan (9) & Raw Negative (10): cmd[5]=199+k, cmd[6] bit 7=1 & bit 2=raw_neg (non-negative unaffected)",
        );
    }
    if let Some(bf) = b.catalog.films.iter().find(|f| f.paper_cls == 2) {
        let mut bad_bw = Vec::new();
        for p in [9u32, 10u32] {
            let mut nv = zero.clone();
            nv.insert("bw_paper", p);
            nv.insert("engine", 1);
            let (got_cm, got_p1d, _) = pack(bf.cm, 1, &nv)?;
            let exp_cm = (215 + ((bf.packed - 151) >> 3)) as u8;
            let exp_p1d = (1u32 | (u32::from(p == 10) << 2) | 0x80) as u8;
            if got_cm != exp_cm || got_p1d != exp_p1d {
                bad_bw.push((p, got_cm, got_p1d));
            }
        }
        r.eq(bad_bw, vec![], "B&W silver Flat Scan (9) & Raw Negative (10): cmd[5]=215+k, cmd[6] bit 7=1 & bit 2=raw_neg");
    }
    r.eq(regs_bad, vec![], "IPC hook keeps live r1 (1.0f) and returns r0 = 0");

    // ipc_fx23_hook packs NV_CM_EFFECT[7:4] | NV_EXTRA_FX.hdf[2:1] | bool[0]
    if let Some(&ce_addr) = addrs.get("cm_effect") {
        let fx23 = s.ipc_fx23_site;
        let diff_addr = addrs.get("diffusion").copied();
        r.eq(b.img.bl_target(fx23), Some(b.sym("ipc_fx23_hook")), format!("BL @ {fx23:#X} -> ipc_fx23_hook"));
        let mut bad_fx23 = Vec::new();
        for eff in [0u8, 1, 2, 5, 6, 10, 11, 255] {
            m.w8(ce_addr, eff);
            let exp_s = if eff <= 10 { eff } else { 0 };
            for extra in [0x00u8, 0x01, 0x02, 0x03, 0x13, 0x23, 0xD3, 0xD4, 0xE3, 0xFF] {
                if let Some(da) = diff_addr {
                    m.w8(da, extra);
                }
                let exp_d = if diff_addr.is_some() && extra <= 0xD3 && ((extra >> 2) & 7) <= 4 {
                    extra & 3
                } else {
                    0
                };
                for raw_b in [0u32, 1, 7, 0xFF] {
                    let b_bit = u8::from(raw_b != 0);
                    m.w8(cmd + 3, 0xAA);
                    m.run_slice(fx23, fx23 + 8, 1_000_000, STACK.1, &[(0, raw_b), (6, cmd)])?;
                    let got = m.u8(cmd + 3);
                    let exp = (exp_s << 4) | (exp_d << 1) | b_bit;
                    if got != exp {
                        bad_fx23.push((eff, extra, raw_b, got, exp));
                    }
                }
            }
        }
        m.w8(ce_addr, 0);
        if let Some(da) = diff_addr {
            m.w8(da, 0);
        }
        r.eq(bad_fx23, vec![], "ipc_fx23_hook packs (NV_CM_EFFECT << 4) | (hdf << 1) | bool into cmd[0x23]");
    }

    // Quartz Date 3-byte LE packing into cmd[0x2E..=0x30] from shutter meta & RTC fallback
    if let Some(&qd_addr) = addrs.get("quartz_date") {
        // Verify all 6 cmd 0x20 TX/RX sites are patched from 0x2E -> 0x35 (+3 B quartz/vig/afn + 4 B HW IQ)
        let [len_va, csum_va, st_va, tx_va] = s.ipc_cmd20_len_sites;
        r.eq(
            (
                b.img.u16(len_va),
                b.img.u16(csum_va),
                b.img.u16(st_va),
                b.img.u16(tx_va),
                b.img.u16(tx_va + 2),
                b.img.u16(tx_va + 0x10),
            ),
            (0x2035, 0x2137, 0x75D8, 0x2138, 0xAA0E, 0x7E18),
            "cmd 0x20 IPC length/checksum/store/TX/RX sites patched from 0x2E -> 0x35",
        );
        // Stub stock_rtc_get to return 2027-11-09 when meta date is zero/corrupt
        m.stub_on(s.rtc_get, |cpu| {
            let out = cpu.r[0];
            cpu.w16(out, 2027);
            cpu.w8(out + 2, 11);
            cpu.w8(out + 3, 9);
            Some(0)
        });
        let mut bad_qd = Vec::new();
        for fmt in 0..=4u32 {
            m.w8(qd_addr, (fmt << 2) as u8);
            // Case 1: valid shutter timestamp in meta - 0x22 (2026-04-20)
            m.w16(meta - 0x22, 2026);
            m.w8(meta - 0x20, 4);
            m.w8(meta - 0x1F, 20);
            m.wr(meta + 0x1D, &[1u8, 0u8]);
            m.w32(STACK.1 + 0x04, 0);
            m.w32(STACK.1 + 0x14, meta);
            m.wr(cmd, &[0u8; 0x32]);
            m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
            let got = (m.u8(cmd + 0x2E) as u32) | ((m.u8(cmd + 0x2F) as u32) << 8) | ((m.u8(cmd + 0x30) as u32) << 16);
            let exp = (1u32 << 22) | if fmt == 0 { 0 } else { fmt | (26 << 3) | (4 << 10) | (20 << 14) };
            if got != exp {
                bad_qd.push((1u8, fmt, got, exp));
            }
            // Case 2: zeroed meta timestamp -> falls back to stock_rtc_get (2027-11-09)
            m.w16(meta - 0x22, 0);
            m.w8(meta - 0x20, 0);
            m.w8(meta - 0x1F, 0);
            m.wr(cmd, &[0u8; 0x32]);
            m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
            let got_fb = (m.u8(cmd + 0x2E) as u32) | ((m.u8(cmd + 0x2F) as u32) << 8) | ((m.u8(cmd + 0x30) as u32) << 16);
            let exp_fb = (1u32 << 22) | if fmt == 0 { 0 } else { fmt | (27 << 3) | (11 << 10) | (9 << 14) };
            if got_fb != exp_fb {
                bad_qd.push((2u8, fmt, got_fb, exp_fb));
            }
        }
        m.w8(qd_addr, 0);
        r.eq(bad_qd, vec![], "ipc_pack encodes 19-bit quartz date into cmd[0x2E..=0x30] from shutter meta and RTC fallback");
    }

    // Lens Distortion IPC bit: cmd[0x30] bit 6 (0x40) set iff NV_EXIF_META bit 2 == 0 (On by default), cleared when 1 (Off)
    if let (Some(&nv_em), Some(&nv_efx)) = (addrs.get("lens_dist"), addrs.get("vignette")) {
        let mut bad_dist = Vec::new();
        m.w16(meta - 0x22, 2026);
        m.w8(meta - 0x20, 4);
        m.w8(meta - 0x1F, 20);
        m.wr(meta + 0x1D, &[2u8, f0.cm as u8]);
        m.w8(addrs["grain"], 3);
        m.w8(addrs["halation"], 2);
        m.w8(addrs["fill"], 1);
        for dist in [0u8, 1u8] {
            for nr in [0u8, 1u8] {
                for shut in [0u8, 1u8] {
                    m.w8(nv_em, (nr << 1) | (dist << 2) | (shut << 3));
                    for vig in 0..=6u8 {
                        for qd in [0u8, 2u8, 4u8] {
                            m.w8(nv_efx, (vig << 5) | (qd << 2) | 2u8);
                            for pre in [0x00u8, 0xFFu8] {
                                m.w32(STACK.1 + 0x04, 1);
                                m.w32(STACK.1 + 0x14, meta);
                                m.wr(cmd, &[pre; 0x32]);
                                m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
                                let c30 = m.u8(cmd + 0x30);
                                let ipc_w = (m.u8(cmd + 0x2E) as u32) | ((m.u8(cmd + 0x2F) as u32) << 8) | ((c30 as u32) << 16);
                                let exp_qd = if qd == 0 { 0 } else { (qd as u32) | (26 << 3) | (4 << 10) | (20 << 14) };
                                let exp_dist_on = u32::from(dist ^ 1);
                                let exp_w = exp_qd | ((vig as u32) << 19) | (exp_dist_on << 22);
                                let exp_c30_bit6 = if dist == 0 { 0x40 } else { 0x00 };
                                let got_cs = m.u32(STACK.1 + 0x04);
                                let exp_cs = 1u32 | (2u32 << 4) | (1u32 << 6); // adobe=1, gl=3-1=2, hl=2-1=1
                                if ipc_w != exp_w || (c30 & 0x40) != exp_c30_bit6 || (c30 & 0x80) != 0 || got_cs != exp_cs {
                                    bad_dist.push((dist, vig, qd, pre, ipc_w, exp_w, got_cs));
                                }
                            }
                        }
                    }
                }
            }
        }
        // Corrupt NV_EXIF_META (> 0x8F) sanitizes to default 0 (Distortion Correction On -> bit 6 == 0x40, bit 7 == 0)
        for bad_em in [0x94u8, 0xFFu8] {
            m.w8(nv_em, bad_em);
            m.w8(nv_efx, 5u8 << 5);
            m.w32(STACK.1 + 0x04, 0);
            m.w32(STACK.1 + 0x14, meta);
            m.wr(cmd, &[0xFFu8; 0x32]);
            m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
            if (m.u8(cmd + 0x30) & 0xC0) != 0x40 || ((m.u8(cmd + 0x30) >> 3) & 7) != 5 {
                bad_dist.push((bad_em, 5, 0, 0xFF, m.u8(cmd + 0x30) as u32, 0x40 | (5 << 3), 0));
            }
        }
        m.w8(nv_em, 0);
        m.w8(nv_efx, 0);
        m.w8(addrs["grain"], 0);
        m.w8(addrs["halation"], 0);
        m.w8(addrs["fill"], 0);
        r.eq(bad_dist, vec![], "ipc_pack sets/clears cmd[0x30] bit 6 for Lens Distortion without disturbing vignette, quartz date, or other IPC fields");
    }

    // Pillar B HW IQ settings round-trip & IPC cmd[0x31..=0x34] packing
    if b.has_all(&["iq_get_chroma_nr", "iq_set_chroma_nr", "iq_set_luma_nr", "iq_set_sharp_mode", "iq_set_tone_curve", "iq_set_rgb_lut", "iq_pipe_word"]) {
        let mut bad_iq = Vec::new();
        for (c, l, sh, tn, rgb) in [
            (0u32, 0, 0, 0, 0),
            (1, 2, 3, 1, 2),
            (3, 1, 2, 3, 3),
            (2, 3, 1, 2, 1),
        ] {
            m.call(b.sym("iq_set_chroma_nr"), &[c])?;
            m.call(b.sym("iq_set_luma_nr"), &[l])?;
            m.call(b.sym("iq_set_sharp_mode"), &[sh])?;
            m.call(b.sym("iq_set_tone_curve"), &[tn])?;
            m.call(b.sym("iq_set_rgb_lut"), &[rgb])?;
            let exp_w = c | (l << 2) | (sh << 4) | (tn << 6) | (rgb << 8);
            let got_w = m.call(b.sym("iq_pipe_word"), &[])?;
            let got_g = (
                m.call(b.sym("iq_get_chroma_nr"), &[])?,
                m.call(b.sym("iq_get_luma_nr"), &[])?,
                m.call(b.sym("iq_get_sharp_mode"), &[])?,
                m.call(b.sym("iq_get_tone_curve"), &[])?,
                m.call(b.sym("iq_get_rgb_lut"), &[])?,
            );
            m.wr(meta + 0x1D, &[1u8, 3u8]);
            m.w32(STACK.1 + 0x04, 0);
            m.w32(STACK.1 + 0x14, meta);
            m.wr(cmd, &[0xAAu8; 0x36]);
            m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
            let c31 = m.u8(cmd + 0x31) as u32;
            let c32 = m.u8(cmd + 0x32) as u32;
            let c33 = m.u8(cmd + 0x33) as u32;
            let c34 = m.u8(cmd + 0x34) as u32;
            if got_w != exp_w || got_g != (c, l, sh, tn, rgb) || (c31 | (c32 << 8)) != exp_w || c33 != 1 || c34 != 0 {
                bad_iq.push((exp_w, got_w, c31 | (c32 << 8), c33, c34));
            }
        }
        // Reset back to 0 (Standard)
        for sym in ["iq_set_chroma_nr", "iq_set_luma_nr", "iq_set_sharp_mode", "iq_set_tone_curve", "iq_set_rgb_lut"] {
            m.call(b.sym(sym), &[0])?;
        }
        r.eq(bad_iq, vec![], "Pillar B HW IQ getters/setters round-trip and pack into cmd[0x31..=0x32] with default TCA on (cmd[0x33]=1, cmd[0x34]=0)");
    }

    if let Some(&sc_addr) = addrs.get("saved_crop") {
        // reset grain/halation to 0 before checking crop_mode bits cleanly
        m.w8(addrs["grain"], 0);
        m.w8(addrs["halation"], 0);
        let mut bad_crop = Vec::new();
        for sc in [0u8, 1u8] {
            m.w8(sc_addr, sc);
            for (grid, exp_crop) in [(0u32, 0u32), (7, 0), (8, 1), (9, 2), (10, 3), (11, 0), (15, 4), (16, 5), (18, 6)] {
                m.call(s.set_grid | 1, &[grid])?;
                for cs in [1u32, 2u32] {
                    let adobe = u32::from(cs == 2);
                    m.wr(meta + 0x1D, &[cs as u8, f0.cm as u8]);
                    m.w32(STACK.1 + 0x04, adobe);
                    m.w32(STACK.1 + 0x14, meta);
                    m.wr(cmd, &[0u8; 8]);
                    m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)])?;
                    let got = m.u32(STACK.1 + 0x04);
                    let exp = adobe | (if sc == 1 { exp_crop << 1 } else { 0 });
                    if got != exp {
                        bad_crop.push((sc, grid, cs, got, exp));
                    }
                }
            }
        }
        m.w8(sc_addr, 0);
        m.call(s.set_grid | 1, &[0])?;
        r.eq(bad_crop, vec![], "cmd[0x0C] staging slot encodes (crop_mode << 1) | adobe_bit only when Saved Photo = Match LV Mask");
    }
    Ok(())
}

fn check_makernote(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let (sp, rec, txt) = (STACK.1 - 0x200, SCRATCH, SCRATCH + 0x100);
    let mut cms: Vec<u32> = vec![0, 1, 2, 3, 4];
    cms.extend(b.catalog.films.iter().map(|f| f.cm));
    let mut bad = Vec::new();
    for cm in cms {
        m.w8(rec + 0x8E, cm as u8);
        m.run_slice(s.mn_switch_setup, s.mn_switch_setup + 0x4A, 1_000_000, sp, &[(7, rec + 0x80)])?;
        let tag3d = m.rd(s.mn_tag_3d, 11);
        let tag59 = m.rd(s.mn_tag_59, 16);
        let ok = if cm < FILM_MODE0 {
            let exp: &[u8] = match cm {
                1 => b"Sepia",
                2 => b"Monochrome",
                4 => b"Vivid",
                _ => b"Standard",
            };
            tag3d.starts_with(exp) && tag59.starts_with(exp)
        } else {
            let mut exp3d = format!("Film {:02}", cm - FILM_MODE0).into_bytes();
            exp3d.resize(11, 0);
            let s = b.catalog.strings[(cm - FILM_MODE0) as usize].as_bytes();
            let mut exp59 = s[..s.len().min(15)].to_vec();
            exp59.resize(16, 0);
            tag3d == exp3d && tag59 == exp59
        };
        if !ok {
            bad.push(cm);
            continue;
        }
        for (site, until, rs, rr) in [
            (s.pb_cm_jpg_site, s.pb_cm_jpg_site + 4, 7usize, 4usize),
            (s.pb_cm_x3f_site, s.pb_cm_x3f_site + 4, 6, 5),
        ] {
            let mut z = tag3d.clone();
            z.push(0);
            m.wr(txt, &z);
            m.w8(rec + 0x17, 0xEE);
            m.run_slice(site, until, 1_000_000, sp, &[(0, 0), (rs, txt), (rr, rec)])?;
            let exp = if cm >= FILM_MODE0 { cm as u8 } else { 0 };
            if m.u8(rec + 0x17) != exp {
                bad.push(cm);
            }
        }
    }
    r.eq(
        bad,
        vec![],
        format!("maker note: stock modes keep their names, {} films write 'Film NN' + name and parse back in JPG & X3F playback", b.catalog.films.len()),
    );
    Ok(())
}

fn check_exif_dims(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let sp = STACK.1 - 0x200;
    let job = SCRATCH;
    let buf = SCRATCH + 0x200;

    // stub both stock jpg savers so we run the patched BLs at jpg_save1_site & jpg_save2_site
    let calls: Rc<RefCell<Vec<(u32, u16, u16)>>> = Rc::new(RefCell::new(Vec::new()));
    for (tag, target) in [(1u32, s.jpg_save1_fn), (2u32, s.jpg_save2_fn)] {
        let c = Rc::clone(&calls);
        m.stub_on(target, move |cpu| {
            let j = cpu.r[0];
            c.borrow_mut().push((tag, cpu.r16(j + 0x1C), cpu.r16(j + 0x1E)));
            Some(0)
        });
    }

    // jpeg header with decoy ff c0 inside dqt before the real sof marker
    let make_jpeg = |with_soi: bool, sof: u8, w: u16, h: u16| -> Vec<u8> {
        let mut v = Vec::new();
        if with_soi {
            v.extend_from_slice(&[0xFF, 0xD8]);
        }
        // dqt segment (len 11, decoy ff c0 inside payload)
        v.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x0B, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x11, 0x11, 0x22]);
        // real sof segment (len 17)
        v.extend_from_slice(&[
            0xFF,
            sof,
            0x00,
            0x11,
            0x08,
            (h >> 8) as u8,
            h as u8,
            (w >> 8) as u8,
            w as u8,
            0x03,
            1,
            0x21,
            0,
            2,
            0x11,
            1,
            3,
            0x11,
            1,
        ]);
        v.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
        v
    };

    let cases = [
        (s.jpg_save1_site, s.jpg_save1_site + 4, 1u32, make_jpeg(true, 0xC0, 4704, 2640), (4704u16, 2640u16), "save1 SOI+decoy DQT+SOF0 4704x2640"),
        (s.jpg_save2_site, s.jpg_save2_site + 4, 2u32, make_jpeg(false, 0xC0, 3136, 3136), (3136u16, 3136u16), "save2 no-SOI+SOF0 3136x3136"),
        (s.jpg_save1_site, s.jpg_save1_site + 4, 1u32, make_jpeg(true, 0xC1, 3648, 3136), (3648u16, 3136u16), "save1 SOF1 extended 3648x3136"),
        (s.jpg_save1_site, s.jpg_save1_site + 4, 1u32, make_jpeg(true, 0xC2, 4192, 3136), (4192u16, 3136u16), "save1 SOF2 progressive 4192x3136"),
        (s.jpg_save1_site, s.jpg_save1_site + 4, 1u32, vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x07, 0xE0, 0x12, 0x60], (4704u16, 3136u16), "save1 malformed segment len<2 keeps stock"),
        (s.jpg_save1_site, s.jpg_save1_site + 4, 1u32, vec![0u8; 32], (4704u16, 3136u16), "save1 non-JPEG keeps stock 4704x3136"),
    ];
    for (site, until, tag, data, (exp_w, exp_h), label) in cases {
        calls.borrow_mut().clear();
        m.wr(job, &[0u8; 0xE0]);
        m.wr(buf, &data);
        m.w32(job, buf);
        m.w32(job + 4, data.len() as u32);
        m.w16(job + 0x1C, 4704);
        m.w16(job + 0x1E, 3136);
        m.run_slice(site, until, 100_000, sp, &[(0, job)])?;
        r.eq(calls.borrow().clone(), vec![(tag, exp_w, exp_h)], format!("exif dims: {label}"));
    }

    // stock exif_dim_slice writes synced meta+4/+6 to exif PixelX/YDimension
    m.w32(sp + 0x14, s.exif_meta_base);
    m.w16(job + 0x1C, 3136);
    m.w16(job + 0x1E, 2640);
    m.w32(s.exif_dim_x, 0);
    m.w32(s.exif_dim_y, 0);
    m.run_slice(s.exif_dim_slice.0, s.exif_dim_slice.1, 10_000, sp, &[(5, job + 0x18)])?;
    r.eq((m.u32(s.exif_dim_x), m.u32(s.exif_dim_y)), (3136, 2640), "stock EXIF slice writes synced PixelX/YDimension");
    Ok(())
}

fn check_exif_metadata(b: &Build, r: &mut Report, addrs: &BTreeMap<String, u32>) -> Result<(), String> {
    const OFF_SRGB_DESC_E: u32 = 0x0018;
    const OFF_SRGB_DESC_B: u32 = 0x00B8;
    const OFF_ARGB_DESC_E: u32 = 0x0178;
    const OFF_ARGB_DESC_B: u32 = 0x023C;
    const OFF_UC_E: u32 = 0x0430;
    const OFF_UC_B: u32 = 0x138C;
    const OFF_MN_FILL: u32 = 0x1A18;

    #[derive(Default, Clone)]
    struct SaveObs {
        srgb_cnt: u32,
        srgb_off: u32,
        argb_cnt: u32,
        argb_off: u32,
        uc_cnt: u32,
        uc_off: u32,
        srgb_buf: Vec<u8>,
        argb_buf: Vec<u8>,
        uc_buf: Vec<u8>,
        fill_num: i32,
        fill_den: i32,
        app1_len: u16,
        tail_bytes: Vec<u8>,
        padded_end: u32,
    }
    let s = b.img.stock();
    let app1_fn = b.sym("app1_len_hook");
    let pad32_fn = b.sym("save1_pad32_hook");
    r.eq(b.img.bl_target(s.app1_srgb_site), Some(app1_fn), "BL @ app1_srgb_site -> app1_len_hook");
    r.eq(b.img.bl_target(s.app1_argb_site), Some(app1_fn), "BL @ app1_argb_site -> app1_len_hook");
    r.eq(b.img.bl_target(s.save1_pad32_site), Some(pad32_fn), "BL @ save1_pad32_site -> save1_pad32_hook");

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let sp = STACK.1 - 0x200;
    let eb = s.exif_base;

    // snapshot stock EXIF template fields to verify full restore after every save
    let stock_srgb_e = m.rd(eb + OFF_SRGB_DESC_E, 12);
    let stock_argb_e = m.rd(eb + OFF_ARGB_DESC_E, 12);
    let stock_uc_e = m.rd(eb + OFF_UC_E, 12);
    let stock_srgb_b = m.rd(eb + OFF_SRGB_DESC_B, 32);
    let stock_argb_b = m.rd(eb + OFF_ARGB_DESC_B, 32);
    let stock_uc_b = m.rd(eb + OFF_UC_B, 44);
    let stock_fill = m.rd(eb + OFF_MN_FILL, 8);

    let template_restored = |m: &Machine| {
        m.rd(eb + OFF_SRGB_DESC_E, 12) == stock_srgb_e
            && m.rd(eb + OFF_ARGB_DESC_E, 12) == stock_argb_e
            && m.rd(eb + OFF_UC_E, 12) == stock_uc_e
            && m.rd(eb + OFF_SRGB_DESC_B, 32) == stock_srgb_b
            && m.rd(eb + OFF_ARGB_DESC_B, 32) == stock_argb_b
            && m.rd(eb + OFF_UC_B, 44) == stock_uc_b
            && m.rd(eb + OFF_MN_FILL, 8) == stock_fill
    };
    let cstr = |buf: &[u8]| {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    };

    let read_obs = move |rd32: &dyn Fn(u32) -> u32, rd: &dyn Fn(u32, u32) -> Vec<u8>| SaveObs {
        srgb_cnt: rd32(eb + OFF_SRGB_DESC_E + 4),
        srgb_off: rd32(eb + OFF_SRGB_DESC_E + 8),
        argb_cnt: rd32(eb + OFF_ARGB_DESC_E + 4),
        argb_off: rd32(eb + OFF_ARGB_DESC_E + 8),
        uc_cnt: rd32(eb + OFF_UC_E + 4),
        uc_off: rd32(eb + OFF_UC_E + 8),
        srgb_buf: rd(eb + OFF_SRGB_DESC_B, 32),
        argb_buf: rd(eb + OFF_ARGB_DESC_B, 32),
        uc_buf: rd(eb + OFF_UC_B, 44),
        fill_num: rd32(eb + OFF_MN_FILL) as i32,
        fill_den: rd32(eb + OFF_MN_FILL + 4) as i32,
        ..SaveObs::default()
    };

    let obs: Rc<RefCell<SaveObs>> = Rc::new(RefCell::new(SaveObs::default()));
    let tail_rc: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let end_rc: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));

    // stub file_write & pad_align so save1_pad32_hook runs real ARM946E-S code
    let tw = Rc::clone(&tail_rc);
    m.stub_on(s.file_write_fn, move |cpu| {
        let (buf, len, wptr) = (cpu.r[1], cpu.r[2], cpu.r[3]);
        tw.borrow_mut().extend((0..len).map(|i| cpu.r8(buf + i)));
        if wptr != 0 {
            cpu.w32(wptr, len);
        }
        Some(0)
    });
    let pe = Rc::clone(&end_rc);
    m.stub_on(s.pad_align_fn, move |cpu| {
        let (cur_pos, align) = (cpu.r[1], cpu.r[2]);
        let rem = cur_pos % align;
        *pe.borrow_mut() = if rem == 0 { cur_pos } else { cur_pos + align - rem };
        Some(0)
    });

    m.stub_on(s.jpg_save1_fn, |_| Some(0));
    let o2 = Rc::clone(&obs);
    m.stub_on(s.jpg_save2_fn, move |cpu| {
        *o2.borrow_mut() = read_obs(
            &|va| cpu.r32(va),
            &|va, n| (0..n).map(|i| cpu.r8(va + i)).collect(),
        );
        Some(0)
    });

    let make_sof0_jpg = |w: u16, h: u16| -> Vec<u8> {
        vec![
            0xFF, 0xD8,
            0xFF, 0xC0, 0x00, 0x11, 0x08,
            (h >> 8) as u8, h as u8,
            (w >> 8) as u8, w as u8,
            0x03, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1,
            0xFF, 0xDA, 0x00, 0x08, 1, 0, 0, 0, 0, 0,
        ]
    };

    let job = SCRATCH;
    let jpg_buf = SCRATCH + 0x200;
    let exif_prep = b.sym("exif_prepare");
    let exif_rest = b.sym("exif_restore");

    // run full save1 sequence: hook wrapper restore check, then direct prepare/hooks/restore to inspect APP1
    let run_save1 = |m: &mut Machine, cm: u32, w: u16, h: u16, thumb: u32, prev_ptr: u32, prev_len: u32, ts: &[u8; 8]| -> Result<(u32, SaveObs), String> {
        let jdata = make_sof0_jpg(w, h);
        m.wr(job, &[0u8; 0xE0]);
        m.wr(jpg_buf, &jdata);
        m.w32(job, jpg_buf);
        m.w32(job + 4, jdata.len() as u32);
        m.w32(job + 0x0C, thumb);
        m.w32(job + 0x10, prev_ptr);
        m.w32(job + 0x14, prev_len);
        m.w16(job + 0x1C, 4704);
        m.w16(job + 0x1E, 3136);
        m.wr(job + 0x66, ts);
        m.w8(job + 0xA6, cm as u8);

        m.run_slice(s.jpg_save1_site, s.jpg_save1_site + 4, 200_000, sp, &[(0, job)])?;
        if !template_restored(m) {
            return Err("exif_restore failed to restore template bytes".into());
        }

        m.w16(job + 0x1C, w);
        m.w16(job + 0x1E, h);
        let mode = m.call(exif_prep, &[job, 1])?;
        let mut snap = read_obs(&|va| m.u32(va), &|va, n| m.rd(va, n as usize));
        let raw_end = if prev_ptr != 0 && prev_len != 0 {
            0x1378 + ((thumb + 3) & !3) + prev_len
        } else {
            0x1378 + thumb
        };
        snap.app1_len = m.call(app1_fn, &[0x1378, thumb, if prev_ptr != 0 { prev_len } else { 0 }])? as u16;
        tail_rc.borrow_mut().clear();
        *end_rc.borrow_mut() = 0;
        let rc = m.call(pad32_fn, &[7, raw_end, 0x20])?;
        if rc != 0 {
            return Err(format!("save1_pad32_hook returned {rc}"));
        }
        snap.tail_bytes.clone_from(&tail_rc.borrow());
        snap.padded_end = *end_rc.borrow();
        m.call(exif_rest, &[mode])?;
        Ok((mode, snap))
    };

    // parse tail-of-APP1 layout as an independent TIFF reader
    let parse_tail = |raw_end: u32, snap: &SaveObs| -> Result<(String, String), String> {
        if snap.padded_end != 2 + snap.app1_len as u32 {
            return Err(format!("APP1_len mismatch: padded_end={} vs 2+app1_len={}", snap.padded_end, 2 + snap.app1_len as u32));
        }
        if !snap.padded_end.is_multiple_of(32) {
            return Err(format!("APP1 end {} not 32B aligned", snap.padded_end));
        }
        if snap.srgb_cnt != snap.argb_cnt || snap.srgb_off != snap.argb_off {
            return Err("sRGB and aRGB ImageDescription entries diverged".into());
        }
        if snap.srgb_off & 1 != 0 || snap.uc_off & 1 != 0 {
            return Err(format!("odd TIFF offset: desc={:#x} uc={:#x}", snap.srgb_off, snap.uc_off));
        }
        let mut app1 = vec![0u8; raw_end as usize];
        app1.extend_from_slice(&snap.tail_bytes);
        app1.resize(snap.padded_end as usize, 0);
        let d0 = (0x0C + snap.srgb_off) as usize;
        let d1 = d0 + snap.srgb_cnt as usize;
        let u0 = (0x0C + snap.uc_off) as usize;
        let u1 = u0 + snap.uc_cnt as usize;
        if d0 < raw_end as usize || d1 > app1.len() || u0 < d1 || u1 > app1.len() {
            return Err(format!("out-of-bounds or overlapping TIFF values: raw_end={raw_end:#x} d=[{d0:#x},{d1:#x}) u=[{u0:#x},{u1:#x}) len={:#x}", app1.len()));
        }
        if app1[d1 - 1] != 0 {
            return Err("ImageDescription missing NUL terminator".into());
        }
        let desc = String::from_utf8(app1[d0..d1 - 1].to_vec()).map_err(|e| e.to_string())?;
        if &app1[u0..u0 + 8] != b"ASCII\0\0\0" {
            return Err(format!("UserComment bad prefix: {:?}", &app1[u0..u0 + 8]));
        }
        let uc = String::from_utf8(app1[u0 + 8..u1].to_vec()).map_err(|e| e.to_string())?;
        Ok((desc, uc))
    };

    // pure stock bypass: cm=0 Standard, all custom FX = 0, full-frame 3:2
    let (mode, st) = run_save1(&mut m, 0, 4704, 3136, 0x2400, 0xA200_0000, 0x4000, &[0; 8])?;
    r.check(
        mode == 0 && st.tail_bytes.is_empty() && st.fill_num == 0 && st.fill_den == 10 && st.srgb_cnt == 32 && st.uc_cnt == 44,
        "EXIF: pure stock shot bypasses patching (stock template, X3FillLight=0, zero tail bytes)",
    );

    // stock color mode (Vivid=4) + custom FX (odd thumb_len, prev_len == 0 -> pad0 = 1)
    m.w8(addrs["grain"], 2);
    m.w8(addrs["fill"], 1);
    m.w8(s.nv_block + 0x13, 2);
    let raw2 = 0x1378 + 0x2401;
    let (mode2, st2) = run_save1(&mut m, 4, 4704, 2016, 0x2401, 0, 0, &[1, 2, 3, 4, 5, 6, 7, 8])?;
    let (d2, u2) = parse_tail(raw2, &st2)?;
    r.check(
        mode2 == 1 && d2 == "Vivid | Grain Low | HDF 1/4 | Fill +0.5 | 21:9" && u2 == d2 && st2.fill_num == 5 && st2.fill_den == 10,
        format!("EXIF: stock cm + custom FX (odd thumb, prev=0): '{d2}', X3FillLight=5/10"),
    );

    // all 10 settings on color negative film (odd thumb + odd prev -> pad0 = 1)
    let neg_f = b.catalog.films.iter().find(|f| f.paper_cls == 1).ok_or("no color neg film")?;
    let neg_name = &b.catalog.strings[(neg_f.cm - FILM_MODE0) as usize];
    m.load_nv_defaults();
    m.w8(addrs["color_paper"], 8);
    m.w8(addrs["engine"], 1);
    m.w8(addrs["cm_effect"], 10);
    m.w8(addrs["grain"], 4);
    m.w8(addrs["halation"], 4);
    m.w8(addrs["fill"], 3);
    m.w8(s.nv_block + 0x13, 3 | (2 << 2));
    let raw3 = 0x1378 + ((0x2401 + 3) & !3) + 0x3501;
    let (mode3, st3) = run_save1(&mut m, neg_f.cm, 4704, 2640, 0x2401, 0xA200_0000, 0x3501, &[9; 8])?;
    let (d3, u3) = parse_tail(raw3, &st3)?;
    let p8_name = &b.catalog.strings[(b.cat("EXIF_STR_COLOR_PAPER0") + 7) as usize];
    let qd2_name = &b.catalog.strings[(b.cat("EXIF_STR_QDATE0") + 1) as usize];
    let exp3 = format!("{neg_name} | {p8_name} | 3D Spectral | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5 | Date {qd2_name} | 16:9");
    r.check(
        mode3 == 1 && d3 == exp3 && u3 == exp3 && st3.fill_num == -5 && st3.fill_den == 10,
        format!("EXIF: all 10 settings tail-of-APP1 ({} chars, odd prev): exact match + X3FillLight=-5/10", d3.len()),
    );

    // raw negative suppresses engine + quartz date; flat scan omits engine only
    m.w8(addrs["color_paper"], 10);
    let raw4 = 0x1378 + 0x2400;
    let (_, st4) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[4; 8])?;
    let (d4, _) = parse_tail(raw4, &st4)?;
    let exp4 = format!("{neg_name} | Raw Negative | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5");
    r.eq(d4, exp4, "EXIF: Raw Negative shows 'Raw Negative' and suppresses Engine & Quartz Date");

    m.w8(addrs["color_paper"], 9);
    let (_, st4b) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[5; 8])?;
    let (d4b, _) = parse_tail(raw4, &st4b)?;
    let exp4b = format!("{neg_name} | Flat Scan | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5 | Date {qd2_name}");
    r.eq(d4b, exp4b.clone(), "EXIF: Flat Scan shows 'Flat Scan', suppresses Engine, keeps Quartz Date");

    // near-0xFFFF APP1 guard falls back to inline 31B/36B buffers with zero tail bytes
    let (mode5, st5) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0xEC00, 0, 0, &[6; 8])?;
    r.check(
        mode5 == 2
            && st5.tail_bytes.is_empty()
            && st5.srgb_cnt == 32
            && st5.uc_cnt == 44
            && st5.argb_buf == st5.srgb_buf
            && cstr(&st5.srgb_buf) == exp4b[..exp4b.len().min(31)]
            && &st5.uc_buf[..8] == b"ASCII\0\0\0"
            && cstr(&st5.uc_buf[8..]) == exp4b[..exp4b.len().min(36)],
        "EXIF: near-0xFFFF APP1 falls back cleanly to inline 31B/36B buffers and restores",
    );

    // jpg_save2_hook (inline-only path) writes inline buffers + X3FillLight and restores
    m.wr(job, &[0u8; 0xE0]);
    m.w32(job, jpg_buf);
    m.w32(job + 4, 32);
    m.w16(job + 0x1C, 4704);
    m.w16(job + 0x1E, 3136);
    m.w8(job + 0xA6, neg_f.cm as u8);
    m.run_slice(s.jpg_save2_site, s.jpg_save2_site + 4, 200_000, sp, &[(0, job)])?;
    let o2v = obs.borrow().clone();
    r.check(
        o2v.argb_buf == o2v.srgb_buf
            && cstr(&o2v.srgb_buf) == exp4b[..exp4b.len().min(31)]
            && o2v.fill_num == -5
            && template_restored(&m),
        "EXIF: jpg_save2_hook writes inline description + X3FillLight and restores template",
    );

    // burst dev_ring lookup: capture shot 1, mutate NVRAM for shot 2, then save shot 1
    let f1 = &b.catalog.films[0];
    let f2 = &b.catalog.films[1];
    let ts1: [u8; 8] = [0x20, 0x26, 0x04, 0x19, 0x12, 0x34, 0x56, 0x01];
    let ts2: [u8; 8] = [0x20, 0x26, 0x04, 0x19, 0x12, 0x34, 0x57, 0x02];
    let ipc_cmd = SCRATCH + 0x400;
    let ipc_meta = SCRATCH + 0x500;
    let run_ipc = |m: &mut Machine, cm: u32, ts: &[u8; 8]| -> Result<(), String> {
        m.wr(ipc_cmd, &[0u8; 0x60]);
        m.wr(ipc_meta - 0x22, ts);
        m.wr(ipc_meta + 0x1D, &[1, cm as u8]);
        m.w32(sp + 0x04, 0);
        m.w32(sp + 0x14, ipc_meta);
        m.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 100_000, sp, &[(0, 0x55), (1, 0x3F80_0000), (4, ipc_cmd)])?;
        Ok(())
    };
    m.load_nv_defaults();
    m.w8(addrs["grain"], 4);
    m.w8(addrs["fill"], 2);
    run_ipc(&mut m, f1.cm, &ts1)?;

    m.load_nv_defaults();
    m.w8(addrs["halation"], 2);
    run_ipc(&mut m, f2.cm, &ts2)?;

    let (_, st7) = run_save1(&mut m, f1.cm, 4704, 3136, 0x2400, 0, 0, &ts1)?;
    let (d7, _) = parse_tail(raw4, &st7)?;
    let f1_name = &b.catalog.strings[(f1.cm - FILM_MODE0) as usize];
    r.check(
        d7.starts_with(f1_name) && d7.contains("Grain High") && d7.contains("Fill +1.0") && !d7.contains("Halo") && st7.fill_num == 10,
        format!("EXIF: burst dev_ring preserves shot 1 settings ('{d7}', X3FillLight=10/10) after NVRAM changed"),
    );

    // 709 Look (PACKED_FP0 + 4) has no 3D LUT in M5 -> omits HW / 3D Spectral suffix
    let fp709 = b.catalog.films.iter().find(|f| f.packed == b.cat("PACKED_FP0") + 4).ok_or("no 709 Look film")?;
    m.load_nv_defaults();
    m.w8(addrs["engine"], 1);
    let (_, st8) = run_save1(&mut m, fp709.cm, 4704, 3136, 0x2400, 0, 0, &[8; 8])?;
    let (d8, _) = parse_tail(raw4, &st8)?;
    let fp709_name = &b.catalog.strings[(fp709.cm - FILM_MODE0) as usize];
    r.check(
        d8 == *fp709_name && !d8.contains("3D Spectral") && !d8.contains("HW"),
        format!("EXIF: 709 Look omits engine label even with engine=1 ('{d8}')"),
    );

    // stock Standard (cm=0) + nonzero cm_effect keeps pure stock bypass
    m.load_nv_defaults();
    m.w8(addrs["cm_effect"], 5);
    let (mode9, st9) = run_save1(&mut m, 0, 4704, 3136, 0x2400, 0, 0, &[10; 8])?;
    r.check(
        mode9 == 0 && st9.tail_bytes.is_empty() && st9.srgb_cnt == 32 && st9.uc_cnt == 44,
        "EXIF: stock Standard with nonzero cm_effect keeps pure stock bypass",
    );

    // save1_pad32_hook fails closed (-1) on mismatched cur_pos
    m.load_nv_defaults();
    m.w8(addrs["fill"], 1);
    m.wr(job, &[0u8; 0xE0]);
    m.w32(job + 0x0C, 0x2400);
    m.w16(job + 0x1C, 4704);
    m.w16(job + 0x1E, 3136);
    m.w8(job + 0xA6, 4);
    let mode10 = m.call(exif_prep, &[job, 1])?;
    tail_rc.borrow_mut().clear();
    let bad_rc = m.call(pad32_fn, &[7, 0x1378 + 0x2400 + 4, 0x20])? as i32;
    m.call(exif_rest, &[mode10])?;
    r.check(
        mode10 == 1 && bad_rc == -1 && tail_rc.borrow().is_empty(),
        "EXIF: save1_pad32_hook fails closed (-1) on cur_pos != g_exif_raw_end",
    );

    // Extended EXIF toggle (NV_EXIF_META @ +0x12): defaults On (0), Off (1) bypasses all extended EXIF
    let get_em = b.sym("nv_get_exif_meta");
    let set_em = b.sym("nv_set_exif_meta");
    m.load_nv_defaults();
    let em_def = m.call(get_em, &[])?;
    m.w8(addrs["grain"], 4);
    m.w8(addrs["fill"], 2);
    m.call(set_em, &[1])?;
    let (mode_off, st_off) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[11; 8])?;
    // Extended EXIF Off must still bypass when bits 1..3 (Long Exp NR, Lens Distortion, Shutter Type) are also set
    m.w8(addrs["exif_meta"], 0x0F);
    let (mode_off_all, st_off_all) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[13; 8])?;
    m.w8(addrs["exif_meta"], 0x0E); // EXIF On (bit 0 = 0), bits 1..3 all set
    let (mode_on, st_on) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[12; 8])?;
    m.w8(addrs["exif_meta"], 0);
    let (d_on, _) = parse_tail(raw4, &st_on)?;
    r.check(
        em_def == 0
            && mode_off == 0
            && st_off.tail_bytes.is_empty()
            && mode_off_all == 0
            && st_off_all.tail_bytes.is_empty()
            && st_off.fill_num == 0
            && st_off.srgb_cnt == 32
            && st_off.uc_cnt == 44
            && mode_on == 1
            && d_on.starts_with(neg_name)
            && st_on.fill_num == 10,
        "EXIF: Extended EXIF defaults On (0), Off (1) bypasses patching even with NV_EXIF_META bits 1..3 set, On (0) re-enables",
    );

    Ok(())
}

fn check_qv_and_pb_crop(b: &Build, r: &mut Report, nv_saved_crop: u32) -> Result<(), String> {
    type QvCall = (u32, u32, u32, u32, u32);
    type ResizeCall = (u16, u16, u16, u32, u32, u32);
    let s = b.img.stock();
    let qv_fn = b.sym("qv_crop_fill");
    let qv_crop_site = s.qv_crop_sites[1];
    for site in s.qv_crop_sites {
        r.eq(b.img.bl_target(site), Some(qv_fn), format!("BL @ {site:#x} -> qv_crop_fill (post-capture QV)"));
    }
    // live view frame renderers hook lv_duotone_hook (tear-free 2-color DuoTone before DISP flip)
    let lv_duo_fn = b.sym("lv_duotone_hook");
    for site in s.lv_duotone_sites {
        r.eq(b.img.bl_target(site), Some(lv_duo_fn), format!("BL @ {site:#x} -> lv_duotone_hook (LV DuoTone)"));
    }
    for site in s.pb_hires_sites {
        r.eq(
            b.img.bl_target(site),
            Some(b.sym("pb_hires_resize")),
            format!("BL @ {site:#x} -> pb_hires_resize"),
        );
    }

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let sp = STACK.1 - 0x400;

    // quick-preview crop matte: stub stock_qv_black and exercise all 5 masks + off
    let qv_calls: Rc<RefCell<Vec<QvCall>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let c = Rc::clone(&qv_calls);
        m.stub_on(s.qv_black_fn, move |cpu| {
            let p = cpu.r[0];
            c.borrow_mut().push((cpu.r32(p), cpu.r32(p + 4), cpu.r32(p + 8), cpu.r[1], cpu.r[2]));
            Some(0)
        });
    }
    let qv_y0 = 0xA250_0000u32;
    let qv_cb0 = qv_y0 + 0x4_B000;
    let qv_cr0 = qv_cb0 + 0x1_2C00;
    let planes = SCRATCH;
    m.w32(planes, qv_y0 + 0x4_2900);
    m.w32(planes + 4, qv_cb0 + 0x1_0A40);
    m.w32(planes + 8, qv_cr0 + 0x1_0A40);

    let grid_val: Rc<RefCell<u32>> = Rc::new(RefCell::new(0));
    {
        let gv = Rc::clone(&grid_val);
        m.stub_on(b.sym("stock_get_grid"), move |_| Some(*gv.borrow()));
    }

    let reset_qv = |m: &mut Machine| {
        m.wr(qv_y0, &vec![0x55u8; 640 * 480]);
        m.wr(qv_cb0, &vec![0x33u8; 320 * 240]);
        m.wr(qv_cr0, &vec![0xCCu8; 320 * 240]);
    };

    // off: stock_qv_black runs, frame stays untouched
    reset_qv(&mut m);
    qv_calls.borrow_mut().clear();
    m.w8(nv_saved_crop, 0);
    *grid_val.borrow_mut() = 8;
    m.run_slice(qv_crop_site, qv_crop_site + 4, 100_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
    r.eq(
        qv_calls.borrow().clone(),
        vec![(qv_y0 + 0x4_2900, qv_cb0 + 0x1_0A40, qv_cr0 + 0x1_0A40, 640, 54)],
        "qv_crop_fill off calls stock_qv_black",
    );
    r.eq((m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)), (0x55, 0x33, 0xCC), "qv_crop_fill off leaves active frame untouched");

    // all 5 crop modes (21:9, 16:9, 1:1, 7:6, 4:3)
    m.w8(nv_saved_crop, 1);
    for (grid, vert, s, label) in [
        (8u32, false, 74u32, "21:9"),
        (9, false, 32, "16:9"),
        (10, true, 108, "1:1"),
        (15, true, 70, "7:6"),
        (16, true, 38, "4:3"),
    ] {
        reset_qv(&mut m);
        qv_calls.borrow_mut().clear();
        *grid_val.borrow_mut() = grid;
        m.run_slice(qv_crop_site, qv_crop_site + 4, 2_000_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
        let ok = if vert {
            let rx = 640 - s;
            let bar_y = m.u8(qv_y0) == 0 && m.u8(qv_y0 + s - 1) == 0
                && m.u8(qv_y0 + 425 * 640 + rx) == 0 && m.u8(qv_y0 + 425 * 640 + 639) == 0;
            let live_y = m.u8(qv_y0 + s) == 0x55 && m.u8(qv_y0 + rx - 1) == 0x55
                && m.u8(qv_y0 + 425 * 640 + s) == 0x55 && m.u8(qv_y0 + 425 * 640 + rx - 1) == 0x55;
            let bar_c = m.u8(qv_cb0) == 0x80 && m.u8(qv_cr0 + (s / 2) - 1) == 0x80
                && m.u8(qv_cb0 + 212 * 320 + rx / 2) == 0x80 && m.u8(qv_cr0 + 212 * 320 + 319) == 0x80;
            let live_c = m.u8(qv_cb0 + s / 2) == 0x33 && m.u8(qv_cr0 + rx / 2 - 1) == 0xCC;
            bar_y && live_y && bar_c && live_c
        } else {
            let by = 426 - s;
            let bar_y = m.u8(qv_y0) == 0 && m.u8(qv_y0 + (s - 1) * 640 + 639) == 0
                && m.u8(qv_y0 + by * 640) == 0 && m.u8(qv_y0 + 425 * 640 + 639) == 0;
            let live_y = m.u8(qv_y0 + s * 640) == 0x55 && m.u8(qv_y0 + (by - 1) * 640 + 639) == 0x55;
            let bar_c = m.u8(qv_cb0) == 0x80 && m.u8(qv_cr0 + (s / 2 - 1) * 320 + 319) == 0x80
                && m.u8(qv_cb0 + (by / 2) * 320) == 0x80 && m.u8(qv_cr0 + 212 * 320 + 319) == 0x80;
            let live_c = m.u8(qv_cb0 + (s / 2) * 320) == 0x33 && m.u8(qv_cr0 + (by / 2 - 1) * 320 + 319) == 0xCC;
            bar_y && live_y && bar_c && live_c
        };
        r.check(ok && qv_calls.borrow().len() == 1, format!("qv_crop_fill {label} (grid={grid}, bar={s})"));
    }

    // DuoTone 2-color Quick View chroma pass (uncropped, cropped, strength -5/+5, non-DuoTone no-op, insn budget)
    if let Some(df) = b.catalog.films.iter().find(|f| f.paper_cls == 4) {
        let nv_duo = s.nv_block + 0x11; // NV_DUOTONE_PAL
        let nv_ce = s.nv_block + 0x10;  // NV_CM_EFFECT
        let lut_va = b.sym("dp2m_duotone_lut");
        let lut_bytes = b.img.rd(lut_va, 8 * 17 * 2);
        let knot = |pal: usize, k: usize| -> (i32, i32) {
            let off = (pal * 17 + k) * 2;
            (lut_bytes[off] as i8 as i32, lut_bytes[off + 1] as i8 as i32)
        };
        let exp_cbcr = |pal: usize, y: usize, alpha: i32, scale: bool| -> (u8, u8) {
            let k = (y >> 4).min(15);
            let s_idx = y & 15;
            let t = if k == 15 && s_idx == 15 { 16 } else { s_idx as i32 };
            let (cb0, cr0) = knot(pal, k);
            let (cb1, cr1) = knot(pal, k + 1);
            let mut dcb = cb0 + (((cb1 - cb0) * t + 8) >> 4);
            let mut dcr = cr0 + (((cr1 - cr0) * t + 8) >> 4);
            if scale {
                dcb = (dcb * alpha + 128) >> 8;
                dcr = (dcr * alpha + 128) >> 8;
            }
            ((128 + dcb.clamp(-127, 127)) as u8, (128 + dcr.clamp(-127, 127)) as u8)
        };

        // build 640x426 test Y frame: left half dark Y=32 (navy), right half bright Y=224 (orange),
        // plus row 0..1 col 0..3 alternating (32,32,224,224) to verify big-endian SWAR pair ordering,
        // and row 2..3 col 0..3 with interpolated Y=40 and endpoint Y=255
        let write_duo_y = |m: &mut Machine| {
            let mut ybuf = vec![0u8; 640 * 480];
            for row in 0..426 {
                let r0 = row * 640;
                ybuf[r0..r0 + 320].fill(32);
                ybuf[r0 + 320..r0 + 640].fill(224);
            }
            for row in 0..2 {
                let r0 = row * 640;
                ybuf[r0] = 32; ybuf[r0 + 1] = 32;
                ybuf[r0 + 2] = 224; ybuf[r0 + 3] = 224;
            }
            for row in 2..4 {
                let r0 = row * 640;
                ybuf[r0] = 40; ybuf[r0 + 1] = 40;
                ybuf[r0 + 2] = 255; ybuf[r0 + 3] = 255;
            }
            m.wr(qv_y0, &ybuf);
            m.wr(qv_cb0, &vec![0x80u8; 320 * 240]);
            m.wr(qv_cr0, &vec![0x80u8; 320 * 240]);
        };

        // 1. DuoTone #1 (Navy/Orange) uncropped: measure exact emulated insn count + verify 2-color gradient
        m.w8(nv_saved_crop, 0);
        *grid_val.borrow_mut() = 0;
        m.w8(s.nv_cm, df.cm as u8);
        m.w8(nv_duo, 1); // palette 0 = DuoTone #1 Navy/Orange
        m.w8(nv_ce, 0);
        write_duo_y(&mut m);
        qv_calls.borrow_mut().clear();
        let (_, duo_insns) = m.cpu.call(qv_fn | 1, &[planes, 640, 54], &[], sp, 3_000_000)?;
        let (cb_dk, cr_dk) = exp_cbcr(0, 32, 256, false);
        let (cb_br, cr_br) = exp_cbcr(0, 224, 256, false);
        let (cb_mid, cr_mid) = exp_cbcr(0, 40, 256, false);
        let (cb_hi, cr_hi) = exp_cbcr(0, 255, 256, false);
        r.check(
            cb_dk > 128 && cr_dk < 128 && cb_br < 128 && cr_br > 128,
            format!("DuoTone #1 LUT: dark Y=32 navy ({cb_dk},{cr_dk}), bright Y=224 orange ({cb_br},{cr_br})"),
        );
        r.eq(
            (
                m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 10),
                m.u8(qv_cb0 + 100 * 320 + 200), m.u8(qv_cr0 + 100 * 320 + 200),
                m.u8(qv_cb0), m.u8(qv_cr0),
                m.u8(qv_cb0 + 1), m.u8(qv_cr0 + 1),
                m.u8(qv_cb0 + 320), m.u8(qv_cr0 + 320),
                m.u8(qv_cb0 + 320 + 1), m.u8(qv_cr0 + 320 + 1),
            ),
            (cb_dk, cr_dk, cb_br, cr_br, cb_dk, cr_dk, cb_br, cr_br, cb_mid, cr_mid, cb_hi, cr_hi),
            format!("qv_crop_fill DuoTone #1 uncropped 2-color chroma + SWAR pair order ({duo_insns} insns)"),
        );
        r.check(duo_insns < 1_500_000, format!("qv_crop_fill DuoTone 640x426 insn budget ({duo_insns} < 1.5M)"));

        // 2. DuoTone #1 cropped (21:9): interior gets 2-color gradient, top/bottom bars stay Y=0, Cb=0x80, Cr=0x80
        m.w8(nv_saved_crop, 1);
        *grid_val.borrow_mut() = 8; // 21:9 (74px top/bottom bars)
        write_duo_y(&mut m);
        m.run_slice(qv_crop_site, qv_crop_site + 4, 3_000_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
        r.eq(
            (
                m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0),
                m.u8(qv_y0 + 425 * 640 + 639), m.u8(qv_cb0 + 212 * 320 + 319), m.u8(qv_cr0 + 212 * 320 + 319),
                m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 10),
                m.u8(qv_cb0 + 100 * 320 + 200), m.u8(qv_cr0 + 100 * 320 + 200),
            ),
            (0, 0x80, 0x80, 0, 0x80, 0x80, cb_dk, cr_dk, cb_br, cr_br),
            "qv_crop_fill DuoTone #1 + 21:9 crop: interior 2-color, crop bars exact Y=0/Cb=0x80/Cr=0x80",
        );

        // 3. DuoTone #1 Effect Strength -5 (0.25x) and +5 (1.5x) scale chroma deltas around 128
        m.w8(nv_saved_crop, 0);
        *grid_val.borrow_mut() = 0;
        for (str_nv, alpha, lbl) in [(10u8, 64i32, "-5"), (5u8, 384i32, "+5")] {
            m.w8(nv_ce, str_nv);
            write_duo_y(&mut m);
            m.run_slice(qv_crop_site, qv_crop_site + 4, 3_000_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
            let (ecb_dk, ecr_dk) = exp_cbcr(0, 32, alpha, true);
            let (ecb_br, ecr_br) = exp_cbcr(0, 224, alpha, true);
            r.eq(
                (
                    m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 10),
                    m.u8(qv_cb0 + 100 * 320 + 200), m.u8(qv_cr0 + 100 * 320 + 200),
                ),
                (ecb_dk, ecr_dk, ecb_br, ecr_br),
                format!("qv_crop_fill DuoTone #1 strength {lbl} scales chroma deltas around 128"),
            );
        }

        // 4. Non-DuoTone custom film with crop=0 leaves Cb/Cr untouched
        if let Some(cf) = b.catalog.films.iter().find(|f| f.paper_cls != 4) {
            m.w8(s.nv_cm, cf.cm as u8);
            m.w8(nv_ce, 0);
            reset_qv(&mut m);
            m.run_slice(qv_crop_site, qv_crop_site + 4, 200_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
            r.eq(
                (m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)),
                (0x55, 0x33, 0xCC),
                format!("qv_crop_fill non-DuoTone cm={} crop=0 leaves Y/Cb/Cr untouched", cf.cm),
            );
        }

        // 5. Tear-free LV DuoTone hook (all 3 LV sites): 2-color chroma, cached LUT speed, no QV crop bars, DISP==3 skip, non-DuoTone no-op
        let lv_duo_fn = b.sym("lv_duotone_hook");
        let lv_duo_site = s.lv_duotone_sites[0];
        let nv_disp = s.nv_display_mode;
        m.w8(s.nv_cm, df.cm as u8);
        m.w8(nv_duo, 1); // palette 0 (#1 Navy/Orange)
        m.w8(nv_ce, 0);
        m.w8(nv_saved_crop, 1);
        *grid_val.borrow_mut() = 8; // 21:9 crop active: LV must NOT draw opaque QV crop bars
        m.w8(nv_disp, 0);
        write_duo_y(&mut m);
        let (_, lv_duo_insns) = m.cpu.call(lv_duo_fn | 1, &[planes, 640, 54], &[], sp, 1_000_000)?;
        r.eq(
            (
                m.u8(qv_y0), m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 10),
                m.u8(qv_cb0 + 100 * 320 + 200), m.u8(qv_cr0 + 100 * 320 + 200),
            ),
            (32, cb_dk, cr_dk, cb_br, cr_br),
            format!("lv_duotone_hook DuoTone #1: exact 2-color shadow/highlight chroma & no QV crop bars ({lv_duo_insns} insns)"),
        );
        r.check(lv_duo_insns < 450_000, format!("lv_duotone_hook cached-LUT LV budget ({lv_duo_insns} < 450k)"));

        // DISP == 3 (LCD Off): lv_duotone_hook must skip chroma pass
        m.w8(nv_disp, 3);
        write_duo_y(&mut m);
        m.run_slice(lv_duo_site, lv_duo_site + 4, 200_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
        r.eq(
            (m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 200)),
            (0x80, 0x80),
            "lv_duotone_hook skips chroma pass in DISP 3 (LCD Off)",
        );
        m.w8(nv_disp, 0);

        // non-DuoTone mode: lv_duotone_hook leaves LV planes untouched
        m.w8(s.nv_cm, 3);
        reset_qv(&mut m);
        m.run_slice(lv_duo_site, lv_duo_site + 4, 200_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
        r.eq(
            (m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)),
            (0x55, 0x33, 0xCC),
            "lv_duotone_hook non-DuoTone mode leaves LV Y/Cb/Cr untouched",
        );

        // warm-boot poisoned duo_lut_magic/duo_lut must be rebuilt after duo_boot_reset(), and high planes[] rejected
        let duo_lut_va = b.sym("duo_lut");
        let duo_reset_fn = b.sym("duo_boot_reset");
        m.w8(s.nv_cm, df.cm as u8);
        m.w8(nv_duo, 1);
        m.w8(nv_ce, 0);
        m.wr(duo_lut_va, &vec![0x77u8; 1024]); // corrupt cached LUT while retaining magic/key
        m.call(duo_reset_fn, &[])?;
        m.wr(qv_y0, &vec![16u8; 640 * 426]);
        m.wr(qv_cb0, &vec![0x80u8; 320 * 213]);
        m.wr(qv_cr0, &vec![0x80u8; 320 * 213]);
        m.run_slice(lv_duo_site, lv_duo_site + 4, 2_000_000, sp, &[(0, planes), (1, 640), (2, 54)])?;
        r.check(
            m.u8(qv_cb0 + 100 * 320 + 10) != 0x77 && m.u8(qv_cr0 + 100 * 320 + 10) != 0x77,
            "duo_boot_reset invalidates retained DuoTone LUT cache across warm boot",
        );
        // out-of-range high plane pointers (>= SDRAM_LV_MIN + SDRAM_LV_SPAN = 0xB0000000) must be skipped safely
        let bad_planes = SCRATCH + 0x180;
        m.w32(bad_planes, 0xB000_0004);
        m.w32(bad_planes + 4, 0xB000_0004);
        m.w32(bad_planes + 8, 0xB000_0004);
        qv_calls.borrow_mut().clear();
        m.run_slice(lv_duo_site, lv_duo_site + 4, 200_000, sp, &[(0, bad_planes), (1, 640), (2, 54)])?;
        r.eq(qv_calls.borrow().len(), 1, "lv_duotone_hook rejects high out-of-range SDRAM plane pointers");

        // restore defaults before playback resize checks
        m.w8(s.nv_cm, 3);
        m.w8(nv_duo, 0);
        m.w8(nv_ce, 0);
        m.w8(nv_saved_crop, 1);
    }

    // stage-2 sharp playback resize: stub clear_buf and HW resizer w/ 16B alignment check
    let clears: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let resizes: Rc<RefCell<Vec<ResizeCall>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let cl = Rc::clone(&clears);
        m.stub_on(s.pb_clear_buf_fn, move |cpu| {
            let y = cpu.r[0];
            cl.borrow_mut().push(y);
            cpu.write_bytes(y, &vec![0x00u8; 640 * 480]);
            cpu.write_bytes(y + 0x4_B000, &vec![0x80u8; 320 * 240]);
            cpu.write_bytes(y + 0x5_DC00, &vec![0x80u8; 320 * 240]);
            Some(0)
        });
    }
    {
        let rs = Rc::clone(&resizes);
        m.stub_on(s.pb_resize_fn, move |cpu| {
            let d = cpu.r[2];
            let w = cpu.r16(d);
            let h = cpu.r16(d + 2);
            let stride = cpu.r16(d + 4) as u32;
            let align_w = cpu.r16(d + 6);
            let y = cpu.r32(d + 8);
            let cb = cpu.r32(d + 12);
            let cr = cpu.r32(d + 16);
            rs.borrow_mut().push((w, h, align_w, y, cb, cr));
            // mirror real HW resizer 16-byte alignment assertion
            if (y & 0xF) != 0 || (cb & 0xF) != 0 || (cr & 0xF) != 0 || (stride & 0xF) != 0 {
                return Some(0x0C00_0099);
            }
            let row_y: Vec<u8> = (0..w as usize).map(|x| (0x10 + (x & 0x7F)) as u8).collect();
            for r_idx in 0..(h as u32) {
                cpu.write_bytes(y + r_idx * stride, &row_y);
            }
            let row_cb: Vec<u8> = (0..(w / 2) as usize).map(|x| (0x20 + (x & 0x3F)) as u8).collect();
            let row_cr: Vec<u8> = (0..(w / 2) as usize).map(|x| (0xA0 + (x & 0x3F)) as u8).collect();
            for r_idx in 0..((h / 2) as u32) {
                cpu.write_bytes(cb + r_idx * (stride / 2), &row_cb);
                cpu.write_bytes(cr + r_idx * (stride / 2), &row_cr);
            }
            Some(0)
        });
    }

    let pb_y = 0xA23C_EE00u32;
    let pb_cb = pb_y + 0x4_B000;
    let pb_cr = pb_cb + 0x1_2C00;
    let src_d = SCRATCH + 0x40;
    let dst_d = SCRATCH + 0x80;
    let write_desc = |m: &mut Machine, addr: u32, w: u16, h: u16, st: u16, aw: u16, y: u32, cb: u32, cr: u32| {
        m.w16(addr, w);
        m.w16(addr + 2, h);
        m.w16(addr + 4, st);
        m.w16(addr + 6, aw);
        m.w32(addr + 8, y);
        m.w32(addr + 12, cb);
        m.w32(addr + 16, cr);
    };

    // 3:2 full-frame passthrough: no clear, original descriptor unchanged
    clears.borrow_mut().clear();
    resizes.borrow_mut().clear();
    write_desc(&mut m, src_d, 4704, 3136, 4704, 4704, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
    write_desc(&mut m, dst_d, 640, 424, 640, 640, pb_y, pb_cb, pb_cr);
    m.run_slice(s.pb_hires_sites[0], s.pb_hires_sites[0] + 4, 500_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
    let rc = m.cpu.r[0];
    r.eq(
        (rc, clears.borrow().len(), resizes.borrow().clone()),
        (0, 0, vec![(640, 424, 640, pb_y, pb_cb, pb_cr)]),
        "pb_hires_resize 3:2 full-frame passthrough",
    );

    // cropped aspects (landscape 640x424 + portrait 424x282)
    for (sw, sh, dw, dh, exp_fw, exp_fh, exp_ox, exp_oy, label) in [
        (4704u16, 2016u16, 640u16, 424u16, 640u16, 274u16, 0u32, 74u32, "21:9"),
        (4704, 2640, 640, 424, 640, 360, 0, 32, "16:9"),
        (3136, 3136, 640, 424, 424, 424, 108, 0, "1:1"),
        (3648, 3136, 640, 424, 494, 424, 72, 0, "7:6"),
        (4160, 3136, 640, 424, 562, 424, 38, 0, "4:3"),
        (3136, 3136, 424, 282, 282, 282, 70, 0, "1:1 portrait"),
    ] {
        clears.borrow_mut().clear();
        resizes.borrow_mut().clear();
        write_desc(&mut m, src_d, sw, sh, sw, sw, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
        write_desc(&mut m, dst_d, dw, dh, 640, (dw + 15) & !15, pb_y, pb_cb, pb_cr);
        m.run_slice(s.pb_hires_sites[0], s.pb_hires_sites[0] + 4, 20_000_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
        let rc = m.cpu.r[0];
        let restored = (
            m.u16(dst_d),
            m.u16(dst_d + 2),
            m.u32(dst_d + 8),
            m.u32(dst_d + 12),
            m.u32(dst_d + 16),
        ) == (dw, dh, pb_y, pb_cb, pb_cr);
        let call_ok = clears.borrow().as_slice() == [pb_y]
            && resizes.borrow().len() == 1
            && resizes.borrow()[0].0 == exp_fw
            && resizes.borrow()[0].1 == exp_fh;
        // verify exact byte-for-byte ramp on first & last rows (catches word/tail shift bugs) and black bars
        let exp_y: Vec<u8> = (0..exp_fw as usize).map(|x| (0x10 + (x & 0x7F)) as u8).collect();
        let exp_cb: Vec<u8> = (0..(exp_fw / 2) as usize).map(|x| (0x20 + (x & 0x3F)) as u8).collect();
        let exp_cr: Vec<u8> = (0..(exp_fw / 2) as usize).map(|x| (0xA0 + (x & 0x3F)) as u8).collect();
        let row_eq = |m: &Machine, addr: u32, exp: &[u8]| exp.iter().enumerate().all(|(i, &b)| m.u8(addr + i as u32) == b);
        let last_y = exp_oy + exp_fh as u32 - 1;
        let last_c = u32::midpoint(exp_oy, exp_fh as u32) - 1;
        let img_ok = row_eq(&m, pb_y + exp_oy * 640 + exp_ox, &exp_y)
            && row_eq(&m, pb_y + last_y * 640 + exp_ox, &exp_y)
            && row_eq(&m, pb_cb + (exp_oy / 2) * 320 + exp_ox / 2, &exp_cb)
            && row_eq(&m, pb_cr + (exp_oy / 2) * 320 + exp_ox / 2, &exp_cr)
            && row_eq(&m, pb_cb + last_c * 320 + exp_ox / 2, &exp_cb)
            && row_eq(&m, pb_cr + last_c * 320 + exp_ox / 2, &exp_cr);
        let bars_ok = if exp_oy > 0 {
            m.u8(pb_y) == 0 && m.u8(pb_y + (exp_oy - 1) * 640 + 639) == 0
                && m.u8(pb_y + (exp_oy + exp_fh as u32) * 640) == 0
                && m.u8(pb_cb) == 0x80 && m.u8(pb_cr + u32::midpoint(exp_oy, exp_fh as u32) * 320) == 0x80
        } else {
            let rx = exp_ox + exp_fw as u32;
            m.u8(pb_y) == 0 && m.u8(pb_y + exp_ox - 1) == 0 && m.u8(pb_y + rx) == 0
                && m.u8(pb_cb) == 0x80 && m.u8(pb_cb + exp_ox / 2 - 1) == 0x80 && m.u8(pb_cr + rx / 2) == 0x80
        };
        r.check(
            rc == 0 && restored && call_ok && img_ok && bars_ok,
            format!("pb_hires_resize {label} ({sw}x{sh} -> {exp_fw}x{exp_fh} @ {exp_ox},{exp_oy})"),
        );
    }

    // non-standard plane layout fallback: clears via fill_plane without calling stock_pb_clear_buf
    let alt_y = 0xA260_0000u32;
    let alt_cb = alt_y + 0x5_0000;
    let alt_cr = alt_cb + 0x2_0000;
    m.wr(alt_y, &vec![0x77u8; 640 * 424]);
    m.wr(alt_cb, &vec![0x33u8; 320 * 212]);
    m.wr(alt_cr, &vec![0xCCu8; 320 * 212]);
    clears.borrow_mut().clear();
    resizes.borrow_mut().clear();
    write_desc(&mut m, src_d, 4704, 2640, 4704, 4704, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
    write_desc(&mut m, dst_d, 640, 424, 640, 640, alt_y, alt_cb, alt_cr);
    m.run_slice(s.pb_hires_sites[0], s.pb_hires_sites[0] + 4, 20_000_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
    let alt_ok = m.cpu.r[0] == 0
        && clears.borrow().is_empty()
        && m.u8(alt_y) == 0
        && m.u8(alt_y + 32 * 640) == 0x10
        && m.u8(alt_y + 392 * 640) == 0
        && m.u8(alt_cb) == 0x80
        && m.u8(alt_cr + 196 * 320) == 0x80;
    r.check(alt_ok, "pb_hires_resize non-standard buffer fallback clear");

    // stride=656 (cst=328, non-16-aligned chroma): oy rounds down to multiple of 4 (72) so cb/cr stays 16 B aligned
    clears.borrow_mut().clear();
    resizes.borrow_mut().clear();
    write_desc(&mut m, src_d, 4704, 2016, 4704, 4704, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
    write_desc(&mut m, dst_d, 640, 424, 656, 640, alt_y, alt_cb, alt_cr);
    m.run_slice(s.pb_hires_sites[0], s.pb_hires_sites[0] + 4, 20_000_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
    let s656_ok = m.cpu.r[0] == 0
        && resizes.borrow().len() == 1
        && resizes.borrow()[0].3 == alt_y + 72 * 656
        && resizes.borrow()[0].4 == alt_cb + 36 * 328
        && resizes.borrow()[0].5 == alt_cr + 36 * 328
        && resizes.borrow()[0].4.is_multiple_of(16)
        && resizes.borrow()[0].5.is_multiple_of(16);
    r.check(s656_ok, "pb_hires_resize stride=656 aligns oy to 4 so chroma ptrs stay 16 B aligned");

    // playback zoom resampler: 1280x832 zoom box w/ stride=1600
    let zm_y = 0xA260_0000u32;
    let zm_cb = 0xA280_0000u32;
    let zm_cr = 0xA290_0000u32;
    let zm_st = 1600u32;
    let zm_cst = zm_st / 2;

    // stock 3:2 in rounded-to-32 zoom box passes straight through (within 6.25% tolerance)
    clears.borrow_mut().clear();
    resizes.borrow_mut().clear();
    write_desc(&mut m, src_d, 4704, 3136, 4704, 4704, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
    write_desc(&mut m, dst_d, 1280, 832, zm_st as u16, 1280, zm_y, zm_cb, zm_cr);
    m.run_slice(s.pb_hires_sites[1], s.pb_hires_sites[1] + 4, 500_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
    r.eq(
        (m.cpu.r[0], clears.borrow().len(), resizes.borrow().clone()),
        (0, 0, vec![(1280, 832, 1280, zm_y, zm_cb, zm_cr)]),
        "pb_hires_resize zoom 3:2 passthrough (1280x832)",
    );

    // 21:9 letterbox and 7:6 pillarbox (32B-aligned ox, margin-only clear) via zoom hook
    let zm_y_fill = vec![0x77u8; (zm_st * 832) as usize];
    let zm_cb_fill = vec![0x33u8; (zm_cst * 416) as usize];
    let zm_cr_fill = vec![0xCCu8; (zm_cst * 416) as usize];
    for (sw, sh, exp_fw, exp_fh, exp_ox, exp_oy, label) in [
        (4704u16, 2016u16, 1280u16, 548u16, 0u32, 142u32, "zoom 21:9"),
        (3648, 3136, 968, 832, 160, 0, "zoom 7:6"),
    ] {
        m.wr(zm_y, &zm_y_fill);
        m.wr(zm_cb, &zm_cb_fill);
        m.wr(zm_cr, &zm_cr_fill);
        clears.borrow_mut().clear();
        resizes.borrow_mut().clear();
        write_desc(&mut m, src_d, sw, sh, sw, sw, 0xA300_0000, 0xA380_0000, 0xA3C0_0000);
        write_desc(&mut m, dst_d, 1280, 832, zm_st as u16, 1280, zm_y, zm_cb, zm_cr);
        m.run_slice(s.pb_hires_sites[1], s.pb_hires_sites[1] + 4, 80_000_000, sp, &[(0, src_d), (1, 0), (2, dst_d), (3, 1)])?;
        let rc = m.cpu.r[0];
        let restored = (
            m.u16(dst_d),
            m.u16(dst_d + 2),
            m.u32(dst_d + 8),
            m.u32(dst_d + 12),
            m.u32(dst_d + 16),
        ) == (1280, 832, zm_y, zm_cb, zm_cr);
        let call_ok = clears.borrow().is_empty()
            && resizes.borrow().len() == 1
            && resizes.borrow()[0].0 == exp_fw
            && resizes.borrow()[0].1 == exp_fh
            && resizes.borrow()[0].3 == zm_y + exp_oy * zm_st + exp_ox
            && resizes.borrow()[0].4 == zm_cb + (exp_oy / 2) * zm_cst + exp_ox / 2
            && resizes.borrow()[0].5 == zm_cr + (exp_oy / 2) * zm_cst + exp_ox / 2;
        let exp_y: Vec<u8> = (0..exp_fw as usize).map(|x| (0x10 + (x & 0x7F)) as u8).collect();
        let exp_cb: Vec<u8> = (0..(exp_fw / 2) as usize).map(|x| (0x20 + (x & 0x3F)) as u8).collect();
        let exp_cr: Vec<u8> = (0..(exp_fw / 2) as usize).map(|x| (0xA0 + (x & 0x3F)) as u8).collect();
        let row_eq = |m: &Machine, addr: u32, exp: &[u8]| exp.iter().enumerate().all(|(i, &b)| m.u8(addr + i as u32) == b);
        let last_y = exp_oy + exp_fh as u32 - 1;
        let last_c = u32::midpoint(exp_oy, exp_fh as u32) - 1;
        let img_ok = row_eq(&m, zm_y + exp_oy * zm_st + exp_ox, &exp_y)
            && row_eq(&m, zm_y + last_y * zm_st + exp_ox, &exp_y)
            && row_eq(&m, zm_cb + (exp_oy / 2) * zm_cst + exp_ox / 2, &exp_cb)
            && row_eq(&m, zm_cr + (exp_oy / 2) * zm_cst + exp_ox / 2, &exp_cr)
            && row_eq(&m, zm_cb + last_c * zm_cst + exp_ox / 2, &exp_cb)
            && row_eq(&m, zm_cr + last_c * zm_cst + exp_ox / 2, &exp_cr);
        let bars_ok = if exp_oy > 0 {
            let by = exp_oy + exp_fh as u32;
            m.u8(zm_y) == 0 && m.u8(zm_y + (exp_oy - 1) * zm_st + 1279) == 0
                && m.u8(zm_y + by * zm_st) == 0 && m.u8(zm_y + 831 * zm_st + 1279) == 0
                && m.u8(zm_cb) == 0x80 && m.u8(zm_cr + (by / 2) * zm_cst + 639) == 0x80
        } else {
            let rx = exp_ox + exp_fw as u32;
            m.u8(zm_y) == 0 && m.u8(zm_y + exp_ox - 1) == 0
                && m.u8(zm_y + rx) == 0 && m.u8(zm_y + 831 * zm_st + 1279) == 0
                && m.u8(zm_cb) == 0x80 && m.u8(zm_cb + exp_ox / 2 - 1) == 0x80
                && m.u8(zm_cr + rx / 2) == 0x80 && m.u8(zm_cr + 415 * zm_cst + 639) == 0x80
        };
        r.check(
            rc == 0 && restored && call_ok && img_ok && bars_ok,
            format!("pb_hires_resize {label} ({sw}x{sh} -> {exp_fw}x{exp_fh} @ {exp_ox},{exp_oy})"),
        );
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LvCall {
    Gamma(u32, Vec<u8>),
    Mono(u32, u32),
    MonoTint(u8, i8, i8),
    Mcas(u32, Vec<u8>),
    Cmcm(u32, u32),
    Mat([u16; 14]),
}

fn expected_mcas_buf(q7: Option<&[i8; 72]>) -> Vec<u8> {
    const MCID: [u8; 20] = [0, 1, 2, 3, 3, 3, 4, 5, 6, 6, 6, 7, 8, 9, 9, 9, 10, 11, 0, 0];
    const MCYC: [u16; 6] = [0x01D5, 0x01AB, 0x0080, 0x0080, 0x0195, 0x01EB];
    const MCB4: [u16; 4] = [0x0800, 0x0512, 0x02ED, 0x02ED];
    let mut buf = vec![0u8; 0x1A8];
    buf[0..20].copy_from_slice(&MCID);
    for (i, &w) in MCYC.iter().enumerate() {
        buf[0x14 + i * 2..0x16 + i * 2].copy_from_slice(&w.to_be_bytes());
    }
    for i in 0..16 {
        buf[0x20 + i * 2..0x22 + i * 2].copy_from_slice(&MCB4[i & 3].to_be_bytes());
    }
    for s in 0..12 {
        let base = 0x40 + s * 30;
        let m: [i16; 9] = if let Some(q) = q7 {
            let p = &q[s * 6..s * 6 + 6];
            let (o0, o1) = (p[0] as i16 * 8, p[1] as i16 * 8);
            let (o2, o3) = (p[2] as i16 * 8, p[3] as i16 * 8);
            let (o4, o5) = (p[4] as i16 * 8, p[5] as i16 * 8);
            [1024 - o0 - o1, o0, o1, o2, 1024 - o2 - o3, o3, o4, o5, 1024 - o4 - o5]
        } else {
            [1024, 0, 0, 0, 1024, 0, 0, 0, 1024]
        };
        for (k, &v) in m.iter().enumerate() {
            buf[base + k * 2..base + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
    buf
}

fn check_lv(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    for (site, name) in [
        (s.lv_gamma_site, "lv_gamma_hook"),
        (s.lv_mono_site, "lv_mono_hook"),
        (s.lv_cmcm_site, "lv_cmcm_hook"),
    ] {
        r.eq(b.img.bl_target(site), Some(b.sym(name)), format!("BL @ {site:#x} -> {name}"));
    }

    // verify generated ROM tables match catalog.c byte-for-byte
    let mcas_va = b.sym("dp2m_lv_mcas");
    let mcas_rom = b.img.rd(mcas_va, b.catalog.lv_mcas.len() * 72);
    let mcas_exp: Vec<u8> = b.catalog.lv_mcas.iter().flat_map(|q| q.iter().map(|&v| v as u8)).collect();
    r.eq(mcas_rom, mcas_exp.as_slice(), format!("dp2m_lv_mcas ({} x 72 B) matches catalog.c", b.catalog.lv_mcas.len()));
    let tint_va = b.sym("dp2m_bw_tint");
    let tint_rom = b.img.rd(tint_va, b.catalog.bw_tints.len() * 2);
    let tint_exp: Vec<u8> = b.catalog.bw_tints.iter().flat_map(|t| [t[0] as u8, t[1] as u8]).collect();
    r.eq(tint_rom, tint_exp.as_slice(), "dp2m_bw_tint (8 x 2 B) matches catalog.c");

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let calls: Rc<RefCell<Vec<LvCall>>> = Rc::new(RefCell::new(Vec::new()));

    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_b2y_set_gamma"), move |cpu| {
            let (p, n) = (cpu.r[1], cpu.r[2] as usize);
            let mut buf = vec![0u8; n];
            cpu.read_bytes(p, &mut buf);
            c.borrow_mut().push(LvCall::Gamma(p, buf));
            None
        });
    }
    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_b2y_set_mcas"), move |cpu| {
            let (en, p) = (cpu.r[0], cpu.r[1]);
            let mut buf = vec![0u8; 0x1A8];
            cpu.read_bytes(p, &mut buf);
            c.borrow_mut().push(LvCall::Mcas(en, buf));
            Some(0)
        });
    }
    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_b2y_set_mono"), move |cpu| {
            let p = cpu.r[0];
            c.borrow_mut().push(LvCall::MonoTint(cpu.r8(p + 1), cpu.r8(p + 6) as i8, cpu.r8(p + 7) as i8));
            Some(0)
        });
    }
    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_lv_mono"), move |cpu| {
            c.borrow_mut().push(LvCall::Mono(cpu.r[0], cpu.r[1]));
            None
        });
    }
    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_lv_cmcm"), move |cpu| {
            c.borrow_mut().push(LvCall::Cmcm(cpu.r[0], cpu.r[1]));
            None
        });
    }
    {
        let c = Rc::clone(&calls);
        m.stub_on(b.sym("stock_b2y_set_mat"), move |cpu| {
            let p = cpu.r[0];
            let mat = core::array::from_fn(|k| cpu.r16_be(p + (k * 2) as u32));
            c.borrow_mut().push(LvCall::Mat(mat));
            None
        });
    }
    let cc7 = [96i32, -20, 5, -30, 120, 8, 2, -15, 110];
    let ccn = [130i32, -40, 10, -25, 140, -12, 0, -30, 150];
    for (cc, getter) in [(cc7, "stock_get_lv_cc7"), (ccn, "stock_get_lv_ccn")] {
        let mut raw = vec![0u8; 36];
        for (k, &v) in cc.iter().enumerate() {
            let w = ((v as u16) & 0x0FFF) | 0xA000;
            raw[10 + k * 2..12 + k * 2].copy_from_slice(&w.to_be_bytes());
        }
        m.stub_on(b.sym(getter), move |cpu| {
            cpu.write_bytes(cpu.r[0], &raw);
            None
        });
    }

    let empty = BTreeMap::new();
    let look_packed = |p: u32| &b.catalog.looks[(p - FILM_MODE0) as usize];
    let look = |f: &FilmEntry| look_packed(packed_of(f, &empty));
    let call_lv = |m: &mut Machine, fn_name: &str, args: &[u32]| -> Result<Vec<LvCall>, String> {
        calls.borrow_mut().clear();
        m.call(b.sym(fn_name), args)?;
        Ok(calls.borrow().clone())
    };

    let lut = SCRATCH + 0x1000;
    let stock_lut: Vec<u8> = (0..1024).map(|i| (i & 0xFF) as u8).collect();
    m.wr(lut, &stock_lut);
    let gbuf = b.sym("gamma_buf");
    let kf = b.catalog.films.iter().find(|f| look(f).flags & LV_KNOTS != 0).unwrap();
    let curve = expand_knots(&look(kf).knots);
    let kf_mcas = expected_mcas_buf(Some(&b.catalog.lv_mcas[look(kf).aux as usize]));
    let ident_mcas = expected_mcas_buf(None);

    // Dirty-.bss boot regression: before lv_gamma_hook runs, nonzero garbage in payload .bss
    // (including lut = 0xDEADBEEF) must NOT fool lv_mono_hook into dereferencing gamma.lut or
    // resetting MCAS, and labels_boot must clear stale magic retained across warm power cycles.
    {
        let gamma_sym = b.sym_info("gamma");
        m.wr(gamma_sym.va(), &vec![0xFFu8; gamma_sym.size as usize]);
        m.w32(gamma_sym.va() + 4, 0xDEAD_BEEF);
        m.w8(s.nv_cm, 0);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, 0])?,
            vec![LvCall::Mono(1, 0)],
            "dirty .bss (0xFF) before lv_gamma_hook: lv_mono_hook skips garbage lut & inactive MCAS",
        );
        // Case 1: Fresh boot WITHOUT early lv_gamma_hook (warm power cycle with stale magic in .bss):
        // labels_boot() must clear both gamma.magic and mcas_magic to (0, 0)
        {
            let mut m_warm = Machine::new(&b.img, 0);
            m_warm.w32(gamma_sym.va(), 0x474D_4131);
            m_warm.w32(gamma_sym.va() + 4, lut);
            m_warm.w32(gamma_sym.va() + 8, 0x400);
            m_warm.w32(gamma_sym.va() + 16, 0x4D43_4153);
            m_warm.stub_on(b.sym("stock_disp_init"), |_| None);
            m_warm.call(b.sym("labels_boot"), &[])?;
            r.eq(
                (m_warm.u32(gamma_sym.va()), m_warm.u32(gamma_sym.va() + 16)),
                (0, 0),
                "labels_boot resets stale gamma.magic and mcas_magic across warm reboots",
            );
        }
        // Case 2: Shooting-mode cold boot WITH early lv_gamma_hook + lv_mono_hook BEFORE labels_boot:
        // must pass stock LUT & stock mono mode through without MCAS/custom gamma, and labels_boot
        // preserves the freshly captured stock gamma.lut while clearing mcas_magic
        let kf_stock_cm = if kf.mono != 0 { 2u32 } else { 3u32 };
        m.w8(s.nv_cm, kf.cm as u8);
        r.eq(
            call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
            vec![LvCall::Gamma(lut, stock_lut.clone())],
            "cold-boot early lv_gamma_hook before labels_boot passes stock LUT through without MCAS",
        );
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, kf.cm])?,
            vec![LvCall::Mono(1, kf_stock_cm)],
            "cold-boot early lv_mono_hook before labels_boot defers custom film look to stock mode",
        );
        m.w32(gamma_sym.va() + 16, 0x4D43_4153);
        m.stub_on(b.sym("stock_disp_init"), |_| None);
        m.call(b.sym("labels_boot"), &[])?;
        r.eq(
            (m.u32(gamma_sym.va()), m.u32(gamma_sym.va() + 16)),
            (0x474D_4131, 0),
            "labels_boot preserves freshly captured early stock gamma.lut while clearing mcas_magic",
        );
        m.w8(s.nv_cm, 0);
    }

    m.w8(s.nv_cm, 0);
    r.eq(call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?, vec![LvCall::Gamma(lut, stock_lut.clone())], "gamma hook, stock color mode: stock LUT, no MCAS");
    m.w8(s.nv_cm, kf.cm as u8);
    r.eq(
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
        vec![LvCall::Gamma(gbuf, curve.clone()), LvCall::Mcas(1, kf_mcas.clone())],
        format!("gamma hook, film cm {}: expanded knots + 12-sector MCAS", kf.cm),
    );
    m.w8(s.nv_cm, 0);
    r.eq(
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
        vec![LvCall::Gamma(lut, stock_lut.clone()), LvCall::Mcas(1, ident_mcas.clone()), LvCall::Mcas(0, ident_mcas.clone())],
        "gamma hook back to stock: stock LUT + identity MCAS reset + MCID clear",
    );
    let mono_cm = if kf.mono != 0 { 2 } else { 3 };
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, kf.cm])?,
        vec![LvCall::Mono(1, mono_cm), LvCall::Gamma(gbuf, curve), LvCall::Mcas(1, kf_mcas)],
        format!("color mode 0 -> {}: mono routing + gamma + MCAS applied", kf.cm),
    );
    r.eq(call_lv(&mut m, "lv_mono_hook", &[1, kf.cm])?, vec![LvCall::Mono(1, mono_cm)], "same color mode: gamma & MCAS not re-applied");
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?,
        vec![LvCall::Mono(1, 0), LvCall::Gamma(lut, stock_lut.clone()), LvCall::Mcas(1, ident_mcas.clone()), LvCall::Mcas(0, ident_mcas.clone())],
        format!("color mode {} -> 0: stock gamma & identity MCAS restored", kf.cm),
    );
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?,
        vec![LvCall::Mono(1, 0)],
        "stock mode steady state: MCAS stays idle",
    );

    // color negative paper switch updates both 18-knot gamma and 12-sector MCAS live
    if let Some(nf) = b.catalog.films.iter().find(|f| f.paper_cls == 1) {
        let nv_cp = s.nv_block + 0x04;
        m.w8(nv_cp, 1); // paper 0
        let p0 = nf.packed;
        let l0 = look_packed(p0);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l0.knots)),
                LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[l0.aux as usize]))),
            ],
            format!("negative cm {} paper 0: gamma + paper-0 MCAS", nf.cm),
        );
        m.w8(nv_cp, 2); // paper 1
        let p1 = nf.packed + 1;
        let l1 = look_packed(p1);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l1.knots)),
                LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[l1.aux as usize]))),
            ],
            format!("negative cm {} paper 0 -> 1: live gamma + MCAS paper switch", nf.cm),
        );
        // same packed mode (off_paper) toggling MCAS on -> Off (9) -> on again must invalidate gamma.applied
        m.w8(nv_cp, nf.off_paper as u8 + 1);
        let l_off = look_packed(nf.packed + nf.off_paper);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l_off.knots)),
                LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[l_off.aux as usize]))),
            ],
            format!("negative cm {} explicit base paper {}: gamma + MCAS on", nf.cm, nf.off_paper),
        );
        let l_flat = look_packed(199 + ((nf.packed - 23) >> 3));
        m.w8(nv_cp, 9); // Flat Scan (9): dedicated flat negative look (199+k), disables MCAS
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l_flat.knots)),
                LvCall::Mcas(1, ident_mcas.clone()),
                LvCall::Mcas(0, ident_mcas),
            ],
            format!("negative cm {} Flat Scan (9): loads flat negative gamma, disables MCAS", nf.cm),
        );
        // Raw Negative (10) shares exact same positive flat viewfinder look (no redundant gamma/MCAS calls)
        m.w8(nv_cp, 10);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![LvCall::Mono(1, 3)],
            format!("negative cm {} Raw Negative (10): shares positive flat viewfinder look, MCAS idle", nf.cm),
        );
        // lv_gamma_hook under Raw Negative keeps flat positive gamma, no MCAS
        m.w8(s.nv_cm, nf.cm as u8);
        r.eq(
            call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
            vec![LvCall::Gamma(gbuf, expand_knots(&l_flat.knots))],
            format!("negative cm {} lv_gamma_hook under Raw Negative (10): flat gamma only, no MCAS", nf.cm),
        );
        m.w8(s.nv_cm, 0);
        // switching back from Raw Negative -> explicit paper re-enables paper gamma + MCAS
        m.w8(nv_cp, nf.off_paper as u8 + 1);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l_off.knots)),
                LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[l_off.aux as usize]))),
            ],
            format!("negative cm {} Raw Negative -> base paper {}: paper gamma + MCAS re-enabled", nf.cm, nf.off_paper),
        );
        m.w8(nv_cp, 0);
        // return to stock so subsequent checks start clean
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?;
    }

    // B&W silver paper toning: neutral papers keep stock mono (0,0), toned papers write (cb,cr) via B2Y_SET_MONO
    if let Some(bf) = b.catalog.films.iter().find(|f| f.paper_cls == 2) {
        let nv_bp = s.nv_block + 0x0B;
        m.w8(nv_bp, 1); // paper 0: Neutral Glossy (0, 0)
        let l0 = look_packed(bf.packed);
        r.eq(l0.flags & LV_TINT, 0, "B&W paper 0 (Neutral Glossy) leaves LV_TINT clear");
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2), LvCall::Gamma(gbuf, expand_knots(&l0.knots))],
            format!("B&W cm {} paper 0 (neutral): no extra tint call", bf.cm),
        );
        m.w8(nv_bp, 8); // paper 7: Gold Sepia (non-zero tint)
        let l7 = look_packed(bf.packed + 7);
        let t7 = b.catalog.bw_tints[7];
        r.check(l7.flags & LV_TINT != 0 && l7.aux == 7 && (t7[0] != 0 || t7[1] != 0), "B&W paper 7 (Gold Sepia) sets LV_TINT with non-zero (cb, cr)");
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2), LvCall::MonoTint(1, t7[0], t7[1]), LvCall::Gamma(gbuf, expand_knots(&l7.knots))],
            format!("B&W cm {} paper 7 (Gold Sepia): B2Y mono tint ({}, {}) + gamma", bf.cm, t7[0], t7[1]),
        );
        // same toned paper refreshes tint after stock_lv_mono clears it, without rewriting gamma
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2), LvCall::MonoTint(1, t7[0], t7[1])],
            "B&W toned paper steady state: re-applies tint without rewriting gamma",
        );
        // Flat Scan (9) & Raw Negative (10) load dedicated neutral flat look (215+k, untoned)
        let l_bw_flat = look_packed(215 + ((bf.packed - 151) >> 3));
        m.w8(nv_bp, 9);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2), LvCall::Gamma(gbuf, expand_knots(&l_bw_flat.knots))],
            format!("B&W cm {} Flat Scan (9): loads neutral flat negative gamma with no tint", bf.cm),
        );
        m.w8(nv_bp, 10);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2)],
            format!("B&W cm {} Raw Negative (10): shares positive flat B&W viewfinder look", bf.cm),
        );
        m.w8(nv_bp, 0);
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?;
    }

    r.eq(call_lv(&mut m, "lv_cmcm_hook", &[1, 0])?, vec![LvCall::Cmcm(1, 0)], "CMCM hook, stock color mode: stock path");
    let cf = b.catalog.films.iter().find(|f| f.cm == 13).unwrap();
    let official_teal = [1092, 59, -127, 257, 392, 375, -17, -43, 1084];
    r.eq(look(cf).cmcm, official_teal, "Teal & Orange LV uses official DP2Q CMCM entry 10 in Q10");
    r.eq(look(cf).flags, LV_CMCM | LV_MCAS, "Teal & Orange LV enables CMCM + MCAS without mono weights or gamma knots");
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, cf.cm])?,
        vec![LvCall::Mono(1, 3), LvCall::Gamma(lut, stock_lut), LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[0])))],
        "Teal & Orange LV programs dp2q_to_mcas without gamma knots",
    );
    for (mode, cc) in [(7u32, &cc7), (1, &ccn)] {
        let exp = lv_matrix(&look(cf).cmcm, look(cf).flags, cc);
        r.eq(call_lv(&mut m, "lv_cmcm_hook", &[mode, cf.cm])?, vec![LvCall::Mat(exp)], format!("CMCM hook, film cm {}, LV mode {mode}: q10 film x live q7", cf.cm));
    }
    if let Some(mf) = b.catalog.films.iter().find(|f| look(f).flags & LV_MONO_Q7 != 0) {
        let exp = lv_matrix(&look(mf).cmcm, look(mf).flags, &ccn);
        r.eq(call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?, vec![LvCall::Mat(exp)], format!("CMCM hook, mono film cm {}: direct q7 weights", mf.cm));
    }

    // execute unmodified stock ARM B2Y drivers (Im_B2Y_Ctrl_Multi_Axis + Im_B2Y_Ctrl_Tone) against virtual MMIO
    {
        let mut hw = Machine::new(&b.img, 0);
        hw.stub_on(b.sym("stock_disp_init"), |_| None);
        hw.stub_on(b.sym("stock_lv_mono"), |_| None);
        hw.stub_on(b.sym("stock_b2y_set_gamma"), |_| None);
        hw.call(b.sym("labels_boot"), &[])?;
        let hw_lut = lut;
        hw.w8(s.nv_cm, 0);
        hw.call(b.sym("lv_gamma_hook"), &[0, hw_lut, 0x400])?;

        // Teal & Orange -> programs MCYC, MCB, MCID, and all 12 Q12 MCK sectors in B2Y MMIO
        hw.call(b.sym("lv_mono_hook"), &[1, cf.cm])?;
        let mcyc: Vec<u16> = (0..6).map(|i| hw.cpu.r16(0x6002_0506 + i * 2)).collect();
        r.eq(mcyc, vec![0x01D5, 0x01AB, 0x0080, 0x0080, 0x0195, 0x01EB], "stock ARM Im_B2Y_Ctrl_Multi_Axis writes BT.601 MCYC MMIO");
        let mcb0: Vec<u16> = (0..4).map(|i| hw.cpu.r16(0x6002_0520 + i * 2)).collect();
        r.eq(mcb0, vec![0x0800, 0x0512, 0x02ED, 0x02ED], "stock ARM Im_B2Y_Ctrl_Multi_Axis writes MCB0 MMIO");
        let mcid_on: Vec<u32> = (0..4).map(|i| hw.cpu.r32(0x6002_0540 + i * 4)).collect();
        r.eq(mcid_on, vec![0x0123_3000, 0x3456_6000, 0x6789_9000, 0x9AB0_0000], "stock ARM Im_B2Y_Ctrl_Multi_Axis packs 12-sector MCID MMIO");
        let q7 = &b.catalog.lv_mcas[0];
        let mut s0_exp = Vec::with_capacity(9);
        for row in 0..3 {
            let o0 = (q7[row * 2] as i32) * 8;
            let o1 = (q7[row * 2 + 1] as i32) * 8;
            let d = 1024 - o0 - o1;
            let vals = match row { 0 => [d, o0, o1], 1 => [o0, d, o1], _ => [o0, o1, d] };
            for v in vals { s0_exp.push(((v << 2) & 0xFFFC) as u16); }
        }
        let s0_mmio: Vec<u16> = (0..9).map(|i| hw.cpu.r16(0x6002_0560 + i * 2)).collect();
        r.eq(s0_mmio, s0_exp, "stock ARM Im_B2Y_Ctrl_Multi_Axis shifts Q10->Q12 in MCK0 MMIO");

        // return to stock -> resets sector 0..11 MCK to Q12 identity (0x1000 diag, 0 off-diag) and zeroes MCID
        hw.call(b.sym("lv_mono_hook"), &[1, 0])?;
        let mcid_off: Vec<u32> = (0..4).map(|i| hw.cpu.r32(0x6002_0540 + i * 4)).collect();
        r.eq(mcid_off, vec![0, 0, 0, 0], "stock ARM Im_B2Y_Ctrl_Multi_Axis zeroes MCID MMIO on disable");
        let s0_ident: Vec<u16> = (0..9).map(|i| hw.cpu.r16(0x6002_0560 + i * 2)).collect();
        r.eq(s0_ident, vec![0x1000, 0, 0, 0, 0x1000, 0, 0, 0, 0x1000], "MCAS disable resets MCK0 MMIO to Q12 identity before clearing MCID");

        // B&W Gold Sepia -> stock ARM Im_B2Y_Ctrl_Tone sets MONO bit (0x4000) and signed (cb, cr) in 0x60020C00..0x60020C02
        if let Some(bf) = b.catalog.films.iter().find(|f| f.paper_cls == 2) {
            hw.w8(s.nv_block + 0x0B, 8);
            hw.call(b.sym("lv_mono_hook"), &[1, bf.cm])?;
            let t7 = b.catalog.bw_tints[7];
            let exp_cbcr = ((t7[0] as u8 as u16) << 8) | (t7[1] as u8 as u16);
            r.eq(hw.cpu.r16(0x6002_0C00), 0x4000, "stock ARM Im_B2Y_Ctrl_Tone sets mono enable bit in 0x60020C00");
            r.eq(hw.cpu.r16(0x6002_0C02), exp_cbcr, "stock ARM Im_B2Y_Ctrl_Tone writes signed (cb, cr) to 0x60020C02");
        }
    }

    // Live View B2Y -5..+5 color mode effect strength interpolation
    {
        const ALPHA_Q8: [i32; 11] = [256, 282, 307, 333, 358, 384, 218, 179, 141, 102, 64];
        const STOCK_CMCM: [[i32; 9]; 5] = [
            [1331, -246, -61, -41, 1147, -82, -20, -82, 1126],
            [911, 112, 20, 26, 974, 24, 31, 11, 983],
            [971, 86, -33, 6, 1015, 3, 7, 62, 983],
            [1267, -124, -119, -2, 1156, -130, 4, 4, 1016],
            [1591, 366, -933, 376, 1529, -881, 126, 181, 717],
        ];
        let nv_ce = s.nv_block + 0x10; // NV_CM_EFFECT
        let std_knots_va = b.sym("dp2m_lv_std_knots");
        let std_knots: [u8; 18] = b.img.rd(std_knots_va, 18).try_into().unwrap();

        let blend_cmcm = |src: &[i32; 9], s: usize, mono: bool| -> [i32; 9] {
            let a = ALPHA_Q8[s];
            if mono {
                let w0 = (306 + ((a * (src[0] - 306) + 128) >> 8)).clamp(0, 1024);
                let w2 = (117 + ((a * (src[2] - 117) + 128) >> 8)).clamp(0, 1024 - w0);
                let w1 = 1024 - w0 - w2;
                [w0, w1, w2, w0, w1, w2, w0, w1, w2]
            } else {
                let mut d = [0i32; 9];
                for i in 0..3 {
                    let sum = src[i * 3] + src[i * 3 + 1] + src[i * 3 + 2];
                    for j in 0..3 {
                        let id = if i == j { 1024 } else { 0 };
                        d[i * 3 + j] = (id + ((a * (src[i * 3 + j] - id) + 128) >> 8)).clamp(-4095, 4095);
                    }
                    if sum == 1024 {
                        let mut diag = 1024;
                        for j in 0..3 {
                            if j != i {
                                diag -= d[i * 3 + j];
                            }
                        }
                        d[i * 3 + i] = diag.clamp(-4095, 4095);
                    }
                }
                d
            }
        };

        // 1. Stock cm=4..8: strength 0 uses stock path, strength +5/-5 right-multiplies live CCMatrix @ blended STOCK_CMCM_Q10
        let mut bad_stock_ce = Vec::new();
        for cm in 4u32..=8 {
            m.w8(nv_ce, 0);
            if call_lv(&mut m, "lv_cmcm_hook", &[1, cm])? != vec![LvCall::Cmcm(1, cm)] {
                bad_stock_ce.push((cm, 0));
            }
            for s in [5usize, 10] {
                m.w8(nv_ce, s as u8);
                let bcm = blend_cmcm(&STOCK_CMCM[(cm - 4) as usize], s, false);
                let exp = lv_rmatrix(&ccn, &bcm);
                let left = lv_matrix(&bcm, LV_CMCM, &ccn);
                if exp == left || call_lv(&mut m, "lv_cmcm_hook", &[1, cm])? != vec![LvCall::Mat(exp)] {
                    bad_stock_ce.push((cm, s));
                }
            }
        }
        r.eq(bad_stock_ce, vec![], "LV stock cm=4..8: strength 0 -> stock, +5/-5 -> live CCMatrix @ blended stock CMCM");

        // 2. Stock cm=2 (B&W) & cm=3 (Standard): clean no-op at +5/-5
        m.w8(nv_ce, 5);
        r.eq(
            (call_lv(&mut m, "lv_cmcm_hook", &[1, 2])?, call_lv(&mut m, "lv_cmcm_hook", &[1, 3])?),
            (vec![LvCall::Cmcm(1, 2)], vec![LvCall::Cmcm(1, 3)]),
            "LV stock B&W (2) & Standard (3) stay stock no-op at strength +5",
        );

        // 3. Stock cm=1 (Sepia): scales hardware tint (-20, +20) at +5 -> (-30, +30), -5 -> (-5, +5) with zero gamma DMA
        let nv_cp = s.nv_color_paper;
        let nv_bp = s.nv_bw_paper;
        m.w8(nv_ce, 0);
        call_lv(&mut m, "lv_mono_hook", &[1, 1])?;
        m.w8(nv_ce, 5);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, 1])?,
            vec![LvCall::Mono(1, 1), LvCall::MonoTint(1, -30, 30)],
            "LV stock Sepia (1) at +5 scales hardware tint (-20,+20) -> (-30,+30)",
        );
        m.w8(nv_ce, 10);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, 1])?,
            vec![LvCall::Mono(1, 1), LvCall::MonoTint(1, -5, 5)],
            "LV stock Sepia (1) at -5 scales hardware tint (-20,+20) -> (-5,+5)",
        );

        // 4. Optical mono (14..18): Q7 weights blend toward BT.601 [38, 75, 15] with exact row sum 128
        if let Some(mf) = b.catalog.films.iter().find(|f| look(f).flags & LV_MONO_Q7 != 0) {
            m.w8(nv_ce, 10);
            let a = ALPHA_Q8[10];
            let w0 = (38 + ((a * (look(mf).cmcm[0] - 38) + 128) >> 8)).clamp(0, 128);
            let w2 = (15 + ((a * (look(mf).cmcm[2] - 15) + 128) >> 8)).clamp(0, 128 - w0);
            let w1 = 128 - w0 - w2;
            let bq7 = [w0, w1, w2, w0, w1, w2, w0, w1, w2];
            r.eq(
                call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?,
                vec![LvCall::Mat(lv_matrix(&bq7, LV_MONO_Q7, &ccn))],
                "LV optical mono blends Q7 weights toward BT.601 [38,75,15] at -5",
            );
        }

        // 5. Color negative film: live gamma blend + MCAS scaling + CMCM blend on strength change, Flat Scan keeps gamma
        if let Some(nf) = b.catalog.films.iter().find(|f| f.paper_cls == 1) {
            m.w8(nv_cp, 0);
            m.w8(nv_ce, 0);
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?;
            let lk = look(nf);
            m.w8(nv_ce, 10); // -5 (alpha=64/256 = 0.25x)
            let calls_m5 = call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?;
            let mut bk = [0u8; 18];
            let mut prev = 0i32;
            for j in 0..18 {
                let bv = std_knots[j] as i32;
                let v = (bv + ((ALPHA_Q8[10] * (lk.knots[j] as i32 - bv) + 128) >> 8)).clamp(prev, 255);
                bk[j] = v as u8;
                prev = v;
            }
            let q = &b.catalog.lv_mcas[lk.aux as usize];
            let mut exp_mcas = expected_mcas_buf(None);
            for s_idx in 0..12 {
                let base = 0x40 + s_idx * 30;
                let sc = |v: i8| ((v as i32 * 8 * ALPHA_Q8[10] + 128) >> 8).clamp(-1024, 1024) as i16;
                let (o0, o1, o2, o3, o4, o5) = (sc(q[s_idx*6]), sc(q[s_idx*6+1]), sc(q[s_idx*6+2]), sc(q[s_idx*6+3]), sc(q[s_idx*6+4]), sc(q[s_idx*6+5]));
                let mat = [1024 - o0 - o1, o0, o1, o2, 1024 - o2 - o3, o3, o4, o5, 1024 - o4 - o5];
                for (k, &v) in mat.iter().enumerate() {
                    exp_mcas[base + k * 2..base + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
                }
            }
            r.eq(
                calls_m5,
                vec![LvCall::Mono(1, 3), LvCall::Gamma(gbuf, expand_knots(&bk)), LvCall::Mcas(1, exp_mcas)],
                "LV color neg cm strength 0 -> -5 live-reprograms blended gamma knots & scaled 12-sector MCAS",
            );
            // Flat Scan (paper 9): gamma stays unblended flat scan, while CMCM still blends
            m.w8(nv_cp, 9);
            let l_flat = &b.catalog.looks[(199 + ((nf.packed - 23) >> 3) - FILM_MODE0) as usize];
            let calls_flat = call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?;
            r.eq(
                &calls_flat[1],
                &LvCall::Gamma(gbuf, expand_knots(&l_flat.knots)),
                "LV Flat Scan (paper=9) keeps unblended flat scan gamma at strength -5",
            );
            let bcm_flat = blend_cmcm(&l_flat.cmcm, 10, false);
            r.eq(
                call_lv(&mut m, "lv_cmcm_hook", &[1, nf.cm])?,
                vec![LvCall::Mat(lv_matrix(&bcm_flat, LV_CMCM, &ccn))],
                "LV Flat Scan (paper=9) blends emulsion CMCM toward I at strength -5",
            );
            m.w8(nv_cp, 0);
        }

        // 6. B&W silver film: monochrome-pure CMCM blend toward BT.601 [306,601,117] + scaled LV_TINT
        if let Some(bf) = b.catalog.films.iter().find(|f| f.paper_cls == 2) {
            m.w8(nv_bp, 8); // Gold Sepia tint
            m.w8(nv_ce, 5); // +5 (1.5x)
            let t7 = b.catalog.bw_tints[7];
            let exp_cb = (((t7[0] as i32) * ALPHA_Q8[5] + 128) >> 8).clamp(-127, 127) as i8;
            let exp_cr = (((t7[1] as i32) * ALPHA_Q8[5] + 128) >> 8).clamp(-127, 127) as i8;
            let calls_bw = call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?;
            r.check(
                calls_bw.contains(&LvCall::MonoTint(1, exp_cb, exp_cr)),
                "LV B&W silver Gold Sepia scales toner tint by 1.5x at +5",
            );
            let l_bw = &b.catalog.looks[(bf.packed + 7 - FILM_MODE0) as usize];
            let bcm_bw = blend_cmcm(&l_bw.cmcm, 5, true);
            r.eq(
                call_lv(&mut m, "lv_cmcm_hook", &[1, bf.cm])?,
                vec![LvCall::Mat(lv_matrix(&bcm_bw, LV_CMCM, &ccn))],
                "LV B&W silver CMCM blends toward BT.601 [306,601,117] preserving monochrome purity",
            );
            m.w8(nv_bp, 0);
        }

        m.w8(nv_ce, 0);
    }

    // LV CMCM cache steady-state hits & invalidation across dirty .bss, WB, strength, mode, and hooks
    {
        let ccn_live = Rc::new(RefCell::new(ccn));
        {
            let live = Rc::clone(&ccn_live);
            m.stub_on(b.sym("stock_get_lv_ccn"), move |cpu| {
                let cc = *live.borrow();
                let mut raw = vec![0u8; 36];
                for (k, &v) in cc.iter().enumerate() {
                    let w = ((v as u16) & 0x0FFF) | 0xA000;
                    raw[10 + k * 2..12 + k * 2].copy_from_slice(&w.to_be_bytes());
                }
                cpu.write_bytes(cpu.r[0], &raw);
                None
            });
        }
        let gamma_sym = b.sym_info("gamma");
        let cache_sym = b.sym_info("cmcm_cache");
        let nv_ce = s.nv_block + 0x10;
        let exp_cf0 = lv_matrix(&look(cf).cmcm, look(cf).flags, &ccn);

        // 1. Dirty .bss cold boot (boot_magic != LV_BOOT_MAGIC): fake matching cache keys must NOT suppress write
        m.wr(gamma_sym.va(), &vec![0xFFu8; gamma_sym.size as usize]);
        m.wr(cache_sym.va(), &vec![0xFFu8; cache_sym.size as usize]);
        m.w8(nv_ce, 0);
        r.eq(
            call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?,
            vec![LvCall::Mat(exp_cf0)],
            "LV CMCM cache: dirty .bss cold boot ignores fake cache and writes B2Y matrix",
        );

        // 2. After lv_boot_reset(), first call populates cache, second identical call skips stock_b2y_set_mat
        m.call(b.sym("lv_boot_reset"), &[])?;
        let c1 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        let c2 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        r.eq(
            (c1, c2),
            (vec![LvCall::Mat(exp_cf0)], vec![]),
            "LV CMCM cache: steady-state identical frame skips redundant stock_b2y_set_mat",
        );

        // 3. Live WB (raw[10..27]) shift invalidates cache and reprograms exact new matrix
        let ccn_warm = [150i32, -30, 12, -20, 138, -10, 4, -22, 118];
        *ccn_live.borrow_mut() = ccn_warm;
        let exp_warm = lv_matrix(&look(cf).cmcm, look(cf).flags, &ccn_warm);
        let c_wb1 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        let c_wb2 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        r.eq(
            (c_wb1, c_wb2),
            (vec![LvCall::Mat(exp_warm)], vec![]),
            "LV CMCM cache: WB raw[10..27] change invalidates cache then re-caches",
        );

        // 4. Effect strength change invalidates both bcm and mat caches
        m.w8(nv_ce, 5);
        let c_str1 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        let c_str2 = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        r.check(
            c_str1.len() == 1 && c_str1[0] != LvCall::Mat(exp_warm) && c_str2.is_empty(),
            "LV CMCM cache: NV_CM_EFFECT change invalidates bcm+mat then hits steady state",
        );
        m.w8(nv_ce, 0);

        // 5. Stock mode delegation (cm=4..8 at str=0) invalidates mat_key so returning to film reprograms B2Y
        let c_stock = call_lv(&mut m, "lv_cmcm_hook", &[1, 4])?;
        let c_back = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        r.eq(
            (c_stock, c_back),
            (vec![LvCall::Cmcm(1, 4)], vec![LvCall::Mat(exp_warm)]),
            "LV CMCM cache: stock delegation invalidates mat_key for clean return to film",
        );

        // 6. lv_mono_hook and lv_gamma_hook invalidate cache cleanly
        call_lv(&mut m, "lv_mono_hook", &[1, cf.cm])?;
        let after_mono = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        m.w8(s.nv_cm, cf.cm as u8);
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?;
        let after_gamma = call_lv(&mut m, "lv_cmcm_hook", &[1, cf.cm])?;
        r.eq(
            (after_mono, after_gamma),
            (vec![LvCall::Mat(exp_warm)], vec![LvCall::Mat(exp_warm)]),
            "LV CMCM cache: lv_mono_hook & lv_gamma_hook invalidate cached matrix",
        );

        // 7. LV_MONO_Q7 skips redundant rewrites once applied, and invalidates on strength change
        if let Some(mf) = b.catalog.films.iter().find(|f| look(f).flags & LV_MONO_Q7 != 0) {
            let exp_m0 = lv_matrix(&look(mf).cmcm, look(mf).flags, &ccn_warm);
            let m1 = call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?;
            let m2 = call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?;
            m.w8(nv_ce, 10);
            let m3 = call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?;
            let m4 = call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?;
            m.w8(nv_ce, 0);
            r.check(
                m1 == vec![LvCall::Mat(exp_m0)] && m2.is_empty() && m3.len() == 1 && m4.is_empty(),
                "LV CMCM cache: LV_MONO_Q7 skips steady-state rewrites and invalidates on strength change",
            );
        }
    }
    Ok(())
}

fn check_ycap(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let lp = b.sym_info("lv_planes");
    r.check(
        !(s.nv_block..s.nv_block + stock::NV_LEN as u32).contains(&lp.va()),
        format!("lv_planes @ {:#x} outside the NVRAM block", lp.va()),
    );
    let site = s.lv_ycap + 2;
    let lit = b.stock.u32(((site + 4) & !3) + ((b.stock.u16(site) & 0xFF) as u32) * 4);
    let planes = [0xA230_0000u32, 0xA236_0000, 0xA239_0000];
    let mut pbuf = Vec::with_capacity(12);
    for p in planes {
        pbuf.extend_from_slice(&p.to_be_bytes());
    }
    m.wr(SCRATCH, &pbuf);
    let f0 = m.u32(lp.va() + 12);
    m.cpu.start_write_log(&[STACK]);
    for _ in 0..3 {
        m.run_slice(s.lv_ycap, s.lv_ycap + 6, 1_000_000, STACK.1, &[(0, SCRATCH)])?;
    }
    let log = m.cpu.stop_write_log();
    r.eq(
        (m.cpu.r[5], m.cpu.r[7], m.rd(lp.va(), 12), m.u32(lp.va() + 12)),
        (lit, SCRATCH, pbuf, f0 + 3),
        "LV Y-capture hook: planes + frame count, stock r5/r7",
    );
    r.eq(outside(&log, &[(lp.va(), lp.va() + lp.size)]), vec![], "LV Y-capture hook writes only lv_planes (never NVRAM)");
    Ok(())
}

fn check_hud(b: &Build, r: &mut Report, peakcol_addr: u32, peaksens_addr: u32, zebralvl_addr: u32) -> Result<(), String> {
    let s = b.img.stock();
    let (wget, gdraw) = (b.sym("grid_widget_get"), b.sym("grid_draw_hook"));
    r.eq(b.img.u32(s.grid_widget_slot), wget | 1, "LV widget 0x14 getter -> grid_widget_get");
    r.check(
        b.img.bl_target(s.grid_draw_sites[0]) == Some(gdraw) && b.img.bl_target(s.grid_draw_sites[1]) == Some(gdraw),
        "both stock_grid_draw call sites -> grid_draw_hook",
    );
    r.eq(
        b.img.bl_target(s.af_box_save_site),
        Some(b.sym("af_box_save_hook")),
        "AF box save call site BL -> af_box_save_hook",
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let st = Rc::new(RefCell::new((0x15u32, 1u32, 0i8, 64i8, Vec::<u32>::new(), 0u32)));
    { let s = Rc::clone(&st); m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(s.borrow().0)); }
    { let s = Rc::clone(&st); m.stub_on(b.sym("stock_lv_active"), move |_| Some(s.borrow().1)); }
    { let s = Rc::clone(&st); m.stub_on(b.sym("stock_accel_x"), move |_| { let mut b = s.borrow_mut(); b.5 += 1; Some(b.2 as u8 as u32) }); }
    { let s = Rc::clone(&st); m.stub_on(b.sym("stock_accel_y"), move |_| Some(s.borrow().3 as u8 as u32)); }
    { let s = Rc::clone(&st); m.stub_on(b.sym("stock_grid_draw"), move |c| { s.borrow_mut().4.push(c.r[0]); None }); }

    m.w8(s.nv_grid, 3);
    r.eq(m.call(wget, &[])?, 3, "grid_widget_get passes stock grid 3 through");
    m.call(gdraw, &[0x1234])?;
    r.eq(st.borrow().4.clone(), vec![0x1234], "grid_draw_hook delegates stock grids 0..6 to stock_grid_draw");
    m.call(gdraw, &[0x5678])?;
    r.eq(st.borrow().4.clone(), vec![0x1234, 0x5678], "grid_draw_hook steady-state stock grid fast path still delegates to stock_grid_draw");

    m.w8(s.nv_grid, 7);
    for (scr, lv) in [(0x1Bu32, 1u32), (0x15, 0)] {
        { let mut s = st.borrow_mut(); s.0 = scr; s.1 = lv; }
        m.cpu.start_write_log(&[STACK]);
        let k = m.call(wget, &[])?;
        m.call(gdraw, &[SCRATCH])?;
        let log = m.cpu.stop_write_log();
        r.check(k == 7 && log.is_empty(), format!("HUD inactive when screen={scr:#x} lv_active={lv}: key=m, zero ARGB writes"));
    }
    { let mut s = st.borrow_mut(); s.0 = 0x15; s.1 = 1; }

    let lp = b.sym("lv_planes");
    let mut tick_ms = 100u32;
    let bump_tick = |m: &mut Machine, t: &mut u32, delta: u32| {
        *t = t.wrapping_add(delta);
        m.w32(s.tick_fallback, *t);
    };
    bump_tick(&mut m, &mut tick_ms, 60);
    let k0 = m.call(wget, &[])?;
    st.borrow_mut().2 = 2;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_dead = m.call(wget, &[])?;
    st.borrow_mut().2 = 3;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_edge = m.call(wget, &[])?;
    st.borrow_mut().2 = 20;
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_tilt = m.call(wget, &[])?;
    { let mut s = st.borrow_mut(); s.2 = 64; s.3 = 0; }
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_port = m.call(wget, &[])?;
    r.check(
        k0 == k_dead && k_edge != k0 && k_tilt != k0 && ((k_port >> 8) & 1) == 1,
        "grid_widget_get tilt: deadband |slope|<=2 matches green level, landscape vs portrait",
    );
    { let mut s = st.borrow_mut(); s.2 = 0; s.3 = 64; }
    bump_tick(&mut m, &mut tick_ms, 60);

    let mut fkeys = Vec::new();
    let mut fexp = Vec::new();
    for mode in [11u32, 12, 13, 14, 17, 20] {
        let sh = if mode == 13 || mode == 14 || mode == 20 { 2u32 } else { 1u32 };
        m.w8(s.nv_grid, mode as u8);
        for fc in [4u32, 5, 6, 8] {
            m.w32(lp + 12, fc);
            fkeys.push(m.call(wget, &[])?);
            fexp.push((mode << 16) | (fc >> sh));
        }
    }
    r.eq(fkeys, fexp, "grid_widget_get: 11/12/17 key on fcnt >> 1 (15 Hz), 13/14/20 key on fcnt >> 2 (7.5 Hz)");

    // DISP == 3 (LCD Off): widget returns raw mode m and grid_draw_hook writes zero ARGB
    let nv_disp = s.nv_display_mode;
    m.w8(nv_disp, 3);
    m.w8(s.nv_grid, 13);
    m.cpu.start_write_log(&[STACK]);
    let k_disp3 = m.call(wget, &[])?;
    m.call(gdraw, &[SCRATCH])?;
    let disp3_log = m.cpu.stop_write_log();
    r.check(k_disp3 == 13 && disp3_log.is_empty(), "HUD gated off in DISP 3 (LCD Off): key=m, zero ARGB writes");
    m.w8(nv_disp, 0);

    // MF-Only peaking in AF mode: GRID_PEAK returns static key (0 Hz) and executes 0 SWI 10 wipes
    m.w8(peakcol_addr, 0x10); // peak_mf_only = 1
    m.w8(s.nv_block + 0x3CF, 0); // MF_SPOT_ACTIVE = 0
    m.w8(s.nv_grid, 11);
    m.w32(lp + 12, 4);
    let k_mf0 = m.call(wget, &[])?;
    m.w32(lp + 12, 8);
    let k_mf1 = m.call(wget, &[])?;
    m.call(gdraw, &[SCRATCH])?; // initial clear on mode change
    m.cpu.start_cache_log();
    m.call(gdraw, &[SCRATCH])?; // steady-state AF call
    let af_swi10 = m.cpu.stop_cache_log().into_iter().filter(|&(n, _, _)| n == 10).count();
    r.check(
        k_mf0 == ((11 << 16) | 0x8000) && k_mf1 == k_mf0 && af_swi10 == 0,
        format!("MF-Only peaking in AF: static 0 Hz key ({k_mf0:#x}) & zero SWI 10 wipes ({af_swi10})"),
    );
    m.w8(peakcol_addr, 0);

    m.wr(lp, &[0u8; 16]);
    m.w8(s.nv_grid, 11);
    m.cpu.start_write_log(&[STACK]);
    m.call(gdraw, &[SCRATCH])?;
    let log = m.cpu.stop_write_log();
    r.check(
        outside(&log, &[(gdraw, END)]).len() <= 1 && log.iter().all(|&(a, _)| a != stock::ARGB_FB),
        "grid_draw_hook skips peaking/zebras when lv_planes.y is unset",
    );

    let (yv, cbv, crv) = (0xA240_0000u32, 0xA245_0000u32, 0xA248_0000u32);
    let mut y_plane = vec![80u8; 640 * 424];
    for y in 0..424usize {
        let row = y * 640;
        y_plane[row + 160..row + 200].fill(200);
        if (40..80).contains(&y) {
            y_plane[row + 40..row + 80].fill(252);
        }
    }
    m.wr(yv, &y_plane);
    m.wr(cbv, &vec![110u8; 320 * 240]);
    m.wr(crv, &vec![160u8; 320 * 240]);
    let mut lp_init = Vec::with_capacity(16);
    for v in [yv, cbv, crv, 4] {
        lp_init.extend_from_slice(&v.to_be_bytes());
    }
    m.wr(lp, &lp_init);

    let px = |m: &Machine, x: usize, y: usize| m.u16(stock::ARGB_FB + ((y * 640 + x) * 2) as u32);
    let draw = |m: &mut Machine, mode: u8| -> Result<(), String> {
        m.w8(s.nv_grid, mode);
        m.call(gdraw, &[SCRATCH])?;
        Ok(())
    };

    { let mut s = st.borrow_mut(); s.2 = 0; s.3 = 64; }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(px(&m, 212, 211) == 0x1F3E && px(&m, 319, 211) == 0x1F3E && px(&m, 10, 10) == 0, "grid 7 level: green horizon & center tick");
    { let mut s = st.borrow_mut(); s.2 = 20; s.5 = 0; }
    bump_tick(&mut m, &mut tick_ms, 60);
    let _ = m.call(wget, &[])?;
    draw(&mut m, 7)?;
    // immediate post-draw widget poll within < 60ms must NOT perform another I2C accel read
    bump_tick(&mut m, &mut tick_ms, 10);
    let _ = m.call(wget, &[])?;
    r.check(
        px(&m, 212, 211) == 0xFFFE && st.borrow().5 == 1,
        "grid 7 tilted: white horizon & grid_widget_get -> grid_draw_hook shares single I2C accel read",
    );
    // ±1 Q6 hysteresis holds slope steady on 1-LSB jitter; exact 0 snaps immediately to green
    { let mut s = st.borrow_mut(); s.2 = 21; } // slope 20 -> 21 (+1 Q6)
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_hyst = m.call(wget, &[])?;
    { let mut s = st.borrow_mut(); s.2 = 20; }
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_base = m.call(wget, &[])?;
    { let mut s = st.borrow_mut(); s.2 = 0; } // exact 0 snaps immediately
    bump_tick(&mut m, &mut tick_ms, 60);
    let k_zero = m.call(wget, &[])?;
    r.check(
        k_hyst == k_base && k_zero != k_base,
        "grid 7 tilt hysteresis: ±1 Q6 jitter holds slope while exact 0 snaps immediately",
    );
    { let mut s = st.borrow_mut(); s.2 = 64; s.3 = 0; }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(
        px(&m, 319, 112) == 0x1F3E && px(&m, 212, 211) == 0,
        "grid 7 portrait: vertical end-cap & landscape wings cleared",
    );
    { let mut s = st.borrow_mut(); s.2 = 0; s.3 = 64; }
    bump_tick(&mut m, &mut tick_ms, 60);
    draw(&mut m, 7)?;
    r.check(
        px(&m, 212, 211) == 0x1F3E && px(&m, 319, 112) == 0 && px(&m, 319, 300) == 0,
        "grid 7 portrait -> landscape: horizontal wings restored & portrait wings cleared",
    );

    for (mode, vert, alpha, s) in [(8u8, false, 10u16, 74usize), (9, false, 10, 31), (10, true, 10, 107), (15, true, 9, 70), (16, true, 9, 37), (18, true, 9, 20)] {
        draw(&mut m, mode)?;
        let ok = if vert {
            px(&m, s - 1, 10) == alpha && px(&m, s, 10) == 0xFFFC && px(&m, 640 - s - 1, 10) == 0xFFFC && px(&m, s + 4, 10) == 0
        } else {
            px(&m, 10, s - 1) == alpha && px(&m, 10, s) == 0xFFFC && px(&m, 10, 424 - s - 1) == 0xFFFC && px(&m, 10, s + 4) == 0
        };
        r.check(ok, format!("grid {mode} aspect mask ({} {s}px): matte, 1px white guide, clean interior", if vert { "vert" } else { "horiz" }));
    }
    // Outer Frame = Black (1 -> 0x000F) vs Semi-transparent (0 -> k->alpha)
    m.w8(zebralvl_addr, 1 << 5);
    draw(&mut m, 18)?;
    let black_ok = px(&m, 19, 10) == 0x000F && px(&m, 20, 10) == 0xFFFC && px(&m, 619, 10) == 0xFFFC && px(&m, 24, 10) == 0;
    m.w8(zebralvl_addr, 0);
    draw(&mut m, 18)?;
    let semi_ok = px(&m, 19, 10) == 9;
    r.check(black_ok && semi_ok, "Outer Frame: Black (0x000F) and Semi-transparent (0x0009) switch cleanly on aspect masks");
    // steady-state tilt tick skips static mask refill, but an ARGB_FB wipe triggers full redraw
    m.w16(stock::ARGB_FB + 2, 0x1234);
    draw(&mut m, 18)?;
    let skipped = px(&m, 1, 0) == 0x1234;
    m.w16(stock::ARGB_FB, 0);
    draw(&mut m, 18)?;
    let redrawn = px(&m, 0, 0) == 9 && px(&m, 1, 0) == 9;
    r.check(skipped && redrawn, "aspect mask skips refill on steady-state tilt ticks and redraws after ARGB_FB wipe");

    m.w16(stock::ARGB_FB, 0xDEAD);
    m.w16(stock::ARGB_FB + ((423 * 640 + 10) * 2) as u32, 0xDEAD);
    let mut got_cols = Vec::new();
    for c in 0..4u8 {
        m.w8(peakcol_addr, c);
        draw(&mut m, 11)?;
        got_cols.push(px(&m, 160, 120));
    }
    r.eq(got_cols, vec![0xF11E, 0xFE1E, 0xFFFE, 0x111E], "grid 11 focus peaking: edge detected across all 4 peaking colors");
    r.check(px(&m, 0, 0) == 0 && px(&m, 10, 423) == 0 && px(&m, 300, 120) == 0, "grid 11 focus peaking: 2px border clear & flat background = 0");
    m.w8(peakcol_addr, 0);
    // Runtime peaking sensitivity: High (24) detects soft 30-step edge, Med (44) skips it, Low (72) skips 56-step edge, Auto boosts on MF_SPOT
    let mut soft_y = vec![80u8; 640 * 424];
    for y in 0..424usize {
        let row = y * 640;
        soft_y[row + 160..row + 200].fill(110); // step = 30
        soft_y[row + 320..row + 360].fill(136); // step = 56
    }
    m.wr(yv, &soft_y);
    m.w8(s.mf_spot_active, 0); // MF_SPOT_ACTIVE = 0
    m.w8(peaksens_addr, 0); // Med (44)
    draw(&mut m, 11)?;
    let med_ok = px(&m, 160, 120) == 0 && px(&m, 320, 120) == 0xF11E;
    m.w8(peaksens_addr, 1); // High (24)
    draw(&mut m, 11)?;
    let high_ok = px(&m, 160, 120) == 0xF11E && px(&m, 320, 120) == 0xF11E;
    m.w8(peaksens_addr, 2); // Low (72)
    draw(&mut m, 11)?;
    let low_ok = px(&m, 160, 120) == 0 && px(&m, 320, 120) == 0;
    m.w8(peaksens_addr, 3); // Auto (MF High)
    m.w8(s.mf_spot_active, 0);
    draw(&mut m, 11)?;
    let auto_1x = px(&m, 160, 120) == 0 && px(&m, 320, 120) == 0xF11E;
    m.w8(s.mf_spot_active, 1); // MF magnification engaged
    draw(&mut m, 11)?;
    let auto_mf = px(&m, 160, 120) == 0xF11E && px(&m, 320, 120) == 0xF11E;
    m.w8(s.mf_spot_active, 0);
    m.w8(peaksens_addr, 0);
    r.check(
        med_ok && high_ok && low_ok && auto_1x && auto_mf,
        "grid 11 peaking sensitivity: Med(44)/High(24)/Low(72) & Auto MF-magnify boost",
    );
    // Legacy scalar full-frame peaking oracle (note: `borders` below indexes +1/+5, whereas
    // big-endian `draw_peaking_arm` samples even offsets 0, 2, 4, 6; the three frames below
    // agree either way, and `peak_even_scalar` below verifies the exact even-offset borders).
    let peak_expected = |y: &[u8], on: u16, thresh: u32| {
        let mut out = vec![0u8; 640 * 424 * 2];
        let mut paint = |row: usize, word: usize| {
            for rr in [row, row + 1] {
                for x in [2 * word, 2 * word + 1] {
                    let o = (rr * 640 + x) * 2;
                    out[o..o + 2].copy_from_slice(&on.to_be_bytes());
                }
            }
        };
        let hit = |gx: i32, gy: i32| (gx.abs() + gy.abs()) as u32 >= thresh;
        for s in 0..105usize {
            let (row0, row2, row4, row6) = (4 * s * 640, (4 * s + 2) * 640, (4 * s + 4) * 640, (4 * s + 6) * 640);
            let borders = [
                (2 + 4 * s, 1, i32::from(y[row2 + 1]) - i32::from(y[row2 + 5]), i32::from(y[row0 + 2]) - i32::from(y[row4 + 2])),
                (2 + 4 * s, 2, i32::from(y[row2 + 2]) - i32::from(y[row2 + 6]), i32::from(y[row0 + 5]) - i32::from(y[row4 + 5])),
                (4 + 4 * s, 1, i32::from(y[row4 + 1]) - i32::from(y[row4 + 5]), i32::from(y[row2 + 2]) - i32::from(y[row6 + 2])),
                (4 + 4 * s, 2, i32::from(y[row4 + 2]) - i32::from(y[row4 + 6]), i32::from(y[row2 + 5]) - i32::from(y[row6 + 5])),
            ];
            for (row, word, gx, gy) in borders {
                if hit(gx, gy) {
                    paint(row, word);
                }
            }
            for i in 0..79usize {
                let base = 4 * s * 640 + 8 + 8 * i;
                for k in 0..4usize {
                    let word = 3 + 4 * i + k;
                    let gx_a = i32::from(y[base - 4 + 2 * k + 1280]) - i32::from(y[base + 2 * k + 1280]);
                    let gy_a = i32::from(y[base - 2 + 2 * k]) - i32::from(y[base - 2 + 2 * k + 2560]);
                    if hit(gx_a, gy_a) {
                        paint(2 + 4 * s, word);
                    }
                    let gx_b = i32::from(y[base - 4 + 2 * k + 2560]) - i32::from(y[base + 2 * k + 2560]);
                    let gy_b = i32::from(y[base - 2 + 2 * k + 1280]) - i32::from(y[base - 2 + 2 * k + 3840]);
                    if hit(gx_b, gy_b) {
                        paint(4 + 4 * s, word);
                    }
                }
            }
        }
        out
    };
    let dense_y: Vec<u8> = (0..424)
        .flat_map(|y| (0..640).map(move |x| {
            let mut n = (x as u32).wrapping_mul(0x045D_9F3B) ^ (y as u32).wrapping_mul(0x27D4_EB2D);
            n ^= n >> 16;
            n as u8
        }))
        .collect();
    let boundary_y = |th: u8| {
        let mut y = vec![80u8; 640 * 424];
        for row in y.as_chunks_mut::<640>().0 {
            row[160..200].fill(80 + th - 1);
            row[320..360].fill(80 + th);
        }
        y
    };
    let boundary24_y = boundary_y(24);
    let boundary72_y = boundary_y(72);
    let peak_cases: [(&str, &Vec<u8>, u32); 3] = [
        ("dense PRNG", &dense_y, 44),
        ("threshold 24 boundaries", &boundary24_y, 24),
        ("threshold 72 boundaries", &boundary72_y, 72),
    ];
    for (name, frame_y, thresh) in peak_cases {
        m.wr(yv, frame_y);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.cpu.call(b.sym("draw_peaking_arm"), &[yv, 0xF11E_F11E, thresh], &[], STACK.1, 100_000_000)?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let expected = peak_expected(frame_y, 0xF11E, thresh);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(
            got == expected,
            format!("Peaking {name} full-frame scalar reference; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])),
        );
    }

    // Permanent peaking prefilter superset check over adversarial inputs (dense PRNG,
    // impulses at even/odd/border/block-boundary coords, border-only edges, and SWAR bias/borrow
    // threshold boundaries across runtime thresholds 24, 44, 72).
    {
        use crate::arm9::HookAction;
        let peak_even_scalar = |y: &[u8], on: u16, thresh: u32| -> (Vec<u8>, BTreeSet<(usize, usize)>) {
            let mut out = vec![0u8; 640 * 424 * 2];
            let mut hit_blocks = BTreeSet::new();
            let mut paint = |row: usize, word: usize| {
                for rr in [row, row + 1] {
                    for x in [2 * word, 2 * word + 1] {
                        let o = (rr * 640 + x) * 2;
                        out[o..o + 2].copy_from_slice(&on.to_be_bytes());
                    }
                }
            };
            let hit = |gx: i32, gy: i32| (gx.abs() + gy.abs()) as u32 >= thresh;
            for s in 0..105usize {
                let (row0, row2, row4, row6) = (4 * s * 640, (4 * s + 2) * 640, (4 * s + 4) * 640, (4 * s + 6) * 640);
                // Big-endian (rX[0..1] >> 8) & 0x00FF00FF samples even offsets 0, 2, 4, 6.
                let borders = [
                    (2 + 4 * s, 1, i32::from(y[row2]) - i32::from(y[row2 + 4]), i32::from(y[row0 + 2]) - i32::from(y[row4 + 2])),
                    (2 + 4 * s, 2, i32::from(y[row2 + 2]) - i32::from(y[row2 + 6]), i32::from(y[row0 + 4]) - i32::from(y[row4 + 4])),
                    (4 + 4 * s, 1, i32::from(y[row4]) - i32::from(y[row4 + 4]), i32::from(y[row2 + 2]) - i32::from(y[row6 + 2])),
                    (4 + 4 * s, 2, i32::from(y[row4 + 2]) - i32::from(y[row4 + 6]), i32::from(y[row2 + 4]) - i32::from(y[row6 + 4])),
                ];
                for (row, word, gx, gy) in borders {
                    if hit(gx, gy) {
                        paint(row, word);
                    }
                }
                for i in 0..79usize {
                    let base = 4 * s * 640 + 8 + 8 * i;
                    let mut blk_hit = false;
                    for k in 0..4usize {
                        let word = 3 + 4 * i + k;
                        let gx_a = i32::from(y[base - 4 + 2 * k + 1280]) - i32::from(y[base + 2 * k + 1280]);
                        let gy_a = i32::from(y[base - 2 + 2 * k]) - i32::from(y[base - 2 + 2 * k + 2560]);
                        if hit(gx_a, gy_a) {
                            paint(2 + 4 * s, word);
                            blk_hit = true;
                        }
                        let gx_b = i32::from(y[base - 4 + 2 * k + 2560]) - i32::from(y[base + 2 * k + 2560]);
                        let gy_b = i32::from(y[base - 2 + 2 * k + 1280]) - i32::from(y[base - 2 + 2 * k + 3840]);
                        if hit(gx_b, gy_b) {
                            paint(4 + 4 * s, word);
                            blk_hit = true;
                        }
                    }
                    if blk_hit {
                        hit_blocks.insert((s, i));
                    }
                }
            }
            (out, hit_blocks)
        };

        let mut impulse_y = vec![100u8; 640 * 424];
        for &(x, y) in &[
            (0usize, 2usize), (1, 2), (2, 2), (3, 2), (4, 2), (5, 2), (6, 2),
            (8, 6), (9, 6), (14, 10), (15, 10), (16, 14), (634, 18), (636, 22), (638, 26),
            (320, 0), (320, 420), (320, 422), (100, 100), (101, 100),
        ] {
            impulse_y[y * 640 + x] = 250;
        }
        let mut border_y = vec![80u8; 640 * 424];
        for y in 0..424usize {
            border_y[y * 640] = 200;
            border_y[y * 640 + 4] = 20;
            border_y[y * 640 + 638] = 250;
        }
        let mut adv_frames: Vec<(&str, Vec<u8>, u32)> = vec![
            ("dense PRNG t=24", dense_y.clone(), 24),
            ("dense PRNG t=44", dense_y.clone(), 44),
            ("dense PRNG t=72", dense_y.clone(), 72),
            ("impulses t=24", impulse_y.clone(), 24),
            ("impulses t=72", impulse_y, 72),
            ("borders t=24", border_y.clone(), 24),
            ("borders t=72", border_y, 72),
        ];
        for (thresh, bias) in [(24u32, 8i32), (44, 16), (72, 32)] {
            let mut bnd = vec![128u8; 640 * 424];
            let th = thresh as i32;
            let half = th / 2;
            let rem = th - half;
            // Row-pair s=2 (rows 8,10,12,14): exact threshold & SWAR borrow-across-lane boundaries
            let r0 = 8 * 640;
            let r1 = 10 * 640;
            let r2 = 12 * 640;
            let r3 = 14 * 640;
            // Block i=1 (base = 16): horizontal -(th-1), -th, +th
            bnd[r1 + 16] = (128 - (th - 1)) as u8;
            bnd[r1 + 24] = (128 - th) as u8;
            bnd[r1 + 32] = (128 + th) as u8;
            // Block i=5 (base = 48): split |gx|=half, |gy|=rem (and rem-1)
            bnd[r1 + 48] = (128 - half) as u8;
            bnd[r0 + 46] = (128 + rem) as u8;
            bnd[r1 + 56] = (128 - half) as u8;
            bnd[r0 + 54] = (128 + rem - 1) as u8;
            // Block i=9 (base = 80): negative low-lane borrow -(bias+1) with canceling high lane
            bnd[r1 + 78] = (128 - (bias + 1)) as u8;
            bnd[r0 + 78] = (128 + (th - (bias + 1))) as u8;
            // Cross-block dv0a/dv0b negative borrow at base-2 (x = 94 for block i=11, base=96)
            bnd[r0 + 94] = (128 - th) as u8;
            bnd[r3 + 102] = (128 + th) as u8;
            // Extremes 0 vs 255 in adjacent lanes
            bnd[r2 + 120] = 0;
            bnd[r2 + 124] = 255;
            adv_frames.push((
                if thresh == 24 { "swar-bounds t=24" } else if thresh == 44 { "swar-bounds t=44" } else { "swar-bounds t=72" },
                bnd,
                thresh,
            ));
        }
        let mut mp = Machine::new(&b.img, 0);
        let called: Rc<RefCell<BTreeSet<(usize, usize)>>> = Rc::new(RefCell::new(BTreeSet::new()));
        {
            let called_c = Rc::clone(&called);
            mp.cpu.add_hook(b.sym("peaking_pair_slow"), move |cpu| {
                let off = cpu.r[0].wrapping_sub(yv) as usize;
                let row = off / 640;
                let col = off % 640;
                if row.is_multiple_of(4) && col >= 8 && (col - 8).is_multiple_of(8) {
                    called_c.borrow_mut().insert((row / 4, (col - 8) / 8));
                }
                HookAction::Continue
            });
        }
        let mut superset_bad: Vec<String> = Vec::new();
        for (name, frame_y, thresh) in &adv_frames {
            called.borrow_mut().clear();
            mp.wr(yv, frame_y);
            mp.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            mp.cpu.call(b.sym("draw_peaking_arm"), &[yv, 0xF11E_F11E, *thresh], &[], STACK.1, 100_000_000)?;
            let got = mp.rd(stock::ARGB_FB, 640 * 424 * 2);
            let (expected, hit_blocks) = peak_even_scalar(frame_y, 0xF11E, *thresh);
            let missed: Vec<_> = hit_blocks.difference(&called.borrow()).copied().collect();
            if !missed.is_empty() {
                superset_bad.push(format!("{name}: prefilter suppressed {} blocks (first {:?})", missed.len(), missed[0]));
            }
            if got != expected {
                let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
                superset_bad.push(format!("{name}: output mismatch at {diff:?}"));
            }
        }
        r.eq(
            superset_bad,
            Vec::<String>::new(),
            format!("Peaking prefilter superset of writer hits & even-parity oracle across {} adversarial frames (t=24/44/72)", adv_frames.len()),
        );

        // Stage-2 rejection regression: clean mid-band gradient (|gx|=18 in [+11,+21] at thresh=44, b=21, m=64) must NOT invoke peaking_pair_slow
        let mut midband = vec![100u8; 640 * 424];
        for y in 0..424usize {
            let row = y * 640;
            for x in 0..640usize {
                midband[row + x] = if (x & 4) != 0 { 118 } else { 100 };
            }
        }
        called.borrow_mut().clear();
        mp.wr(yv, &midband);
        mp.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        mp.cpu.call(b.sym("draw_peaking_arm"), &[yv, 0xF11E_F11E, 44], &[], STACK.1, 100_000_000)?;
        let got_mid = mp.rd(stock::ARGB_FB, 640 * 424 * 2);
        r.check(
            called.borrow().is_empty() && got_mid.iter().all(|&b| b == 0),
            format!("Peaking stage-2 cleanly rejects mid-band gradients (|g|=18, t=44): {} slow calls", called.borrow().len()),
        );
    }
    m.wr(yv, &y_plane);

    draw(&mut m, 12)?;
    r.check(px(&m, 160, 120) == 0xF11E && px(&m, 319, 211) == 0x1F3E, "grid 12 peaking + level: combines edge overlay and level");

    m.w32(lp + 12, 0);
    draw(&mut m, 13)?;
    let z0 = px(&m, 48, 48);
    m.w32(lp + 12, 8);
    draw(&mut m, 13)?;
    let z2 = px(&m, 48, 48);
    r.check(
        (z0 == 0xF40E || z0 == 0x111A) && (z2 == 0xF40E || z2 == 0x111A) && z0 != z2 && px(&m, 300, 200) == 0,
        "grid 13 zebras: highlights >= ZEBRA_THRESH striped, phase shifts on fcnt, midtones = 0",
    );

    // Runtime zebra thresholds (90% Safe = 230, 100% Clip = 252) & Dual Highlight+Shadow (<= 12 cyan)
    let mut z_y = vec![80u8; 640 * 424];
    for y in 40..80usize {
        let row = y * 640;
        z_y[row + 40..row + 80].fill(235);  // 90% Safe only
        z_y[row + 120..row + 160].fill(246); // 95% & 90%, below 100%
        z_y[row + 200..row + 240].fill(253); // >= 100% Clip
        z_y[row + 280..row + 320].fill(6);   // Crushed shadow <= 12
    }
    m.wr(yv, &z_y);
    m.w32(lp + 12, 0);
    m.w8(zebralvl_addr, 1); // 90% Safe (230)
    draw(&mut m, 13)?;
    let z90_ok = px(&m, 48, 48) != 0 && px(&m, 288, 48) == 0;
    m.w8(zebralvl_addr, 2); // 100% Clip (252)
    draw(&mut m, 13)?;
    let z100_ok = px(&m, 128, 48) == 0 && px(&m, 208, 48) != 0;
    m.w8(zebralvl_addr, 3); // Dual Hi + Lo
    draw(&mut m, 13)?;
    let zh = px(&m, 208, 48);
    let zl0 = px(&m, 288, 48);
    let zl1 = px(&m, 292, 48);
    let zdual_ok = (zh == 0xF40E || zh == 0x111A)
        && ((zl0 == 0x1DFE && zl1 == 0x111A) || (zl0 == 0x111A && zl1 == 0x1DFE))
        && px(&m, 400, 200) == 0;
    m.w8(zebralvl_addr, 0);
    r.check(z90_ok && z100_ok && zdual_ok, "grid 13 zebra levels: 90% Safe, 100% Clip & Dual Hi(orange)+Lo(cyan)");

    // Full-frame scalar oracle for single Hi zebra (draw_zebras_arm) covering 2x-unrolled A/B
    // block pairs, register-rotated row stripes, all 3 thresholds (230/242/252), phases 0..7,
    // threshold boundaries (thresh-1/thresh), odd-column non-interference, and poisoned FB contract.
    let hi_zebra_expected = |y: &[u8], phase: u32, thresh: u8, poison: Option<u8>| {
        let hi = [0xF40Eu16, 0xF40E, 0x111A, 0x111A];
        let phase = phase as usize;
        let mut out = vec![poison.unwrap_or(0); 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            let row = sy / 2;
            for bx in 0..40usize {
                let any_hit = (0..8).any(|k| y[sy * 640 + bx * 16 + 2 * k] >= thresh);
                if !any_hit {
                    continue;
                }
                for k in 0..8 {
                    let sx = bx * 16 + 2 * k;
                    let v = y[sy * 640 + sx];
                    let px = if v >= thresh {
                        hi[(((row + phase) & 3) + ((sx / 2) & 3)) & 3]
                    } else {
                        0
                    };
                    for dy in [sy, sy + 1] {
                        for dx in [sx, sx + 1] {
                            let o = (dy * 640 + dx) * 2;
                            out[o..o + 2].copy_from_slice(&px.to_be_bytes());
                        }
                    }
                }
            }
        }
        out
    };
    let mut hi_bad = Vec::new();
    for (idx, &thresh) in [230u8, 242, 252].iter().enumerate() {
        let mut frame = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for x in 0..640usize {
                // Mix threshold-1, threshold, all-256 luma ramp, and odd-column poison 255
                frame[sy * 640 + x] = if x & 1 == 1 {
                    255
                } else if (x / 16).is_multiple_of(5) {
                    thresh - 1
                } else if (x / 16) % 5 == 1 {
                    thresh
                } else {
                    ((x * 13 + sy * 29 + idx * 7) & 255) as u8
                };
            }
        }
        m.wr(yv, &frame);
        for phase in 0..8u32 {
            m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_zebras_arm"), &[yv, phase, u32::from(thresh), 0], &[], STACK.1, 100_000_000)?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let expected = hi_zebra_expected(&frame, phase, thresh, Some(0xA5));
            if got != expected {
                hi_bad.push((thresh, phase, got.iter().zip(&expected).position(|(g, e)| g != e)));
            }
        }
    }
    r.eq(hi_bad, vec![], "Single Hi zebra direct full-frame poisoned oracle across thresholds 230/242/252 & phases 0..7");

    // Exhaustive A/B 32-px unroll pair combinations: {clear, all-above, mixed-first, mixed-last} x {same}
    let mut ab_y = vec![241u8; 640 * 424];
    for sy in (0..424).step_by(2) {
        let row = sy / 2;
        for pair in 0..20usize {
            let pat_a = (row + pair) % 4;
            let pat_b = ((row + pair) / 4) % 4;
            for (half, pat) in [(0usize, pat_a), (16usize, pat_b)] {
                let bx = pair * 32 + half;
                match pat {
                    0 => {} // all-below (241)
                    1 => for k in 0..8 { ab_y[sy * 640 + bx + 2 * k] = 242; }, // all-above
                    2 => ab_y[sy * 640 + bx] = 242,                            // single hit lane 0
                    _ => ab_y[sy * 640 + bx + 14] = 255,                       // single hit lane 7
                }
                // Odd columns carry opposite values to prove odd-byte non-interference
                for k in 0..8 {
                    ab_y[sy * 640 + bx + 2 * k + 1] = if pat == 0 { 255 } else { 0 };
                }
            }
        }
    }
    m.wr(yv, &ab_y);
    m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
    m.cpu.call(b.sym("draw_zebras_arm"), &[yv, 5, 242, 0], &[], STACK.1, 100_000_000)?;
    let ab_got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
    let ab_exp = hi_zebra_expected(&ab_y, 5, 242, Some(0xA5));
    r.check(
        ab_got == ab_exp,
        format!("Single Hi zebra 2x-unrolled A/B block-pair combinations & odd-column isolation; first diff {:?}", ab_got.iter().zip(&ab_exp).position(|(g, e)| g != e)),
    );

    m.call(b.sym("hud_qs_clear"), &[])?;
    let mut hi_grid_bad = Vec::new();
    for (lvl, thresh) in [(0u8, 242u8), (1, 230), (2, 252)] {
        m.w8(zebralvl_addr, lvl);
        m.w32(lp + 12, (u32::from(lvl) + 1) << 2);
        draw(&mut m, 13)?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let exp = hi_zebra_expected(&ab_y, u32::from(lvl) + 1, thresh, None);
        if got != exp {
            hi_grid_bad.push(lvl);
        }
    }
    m.w8(zebralvl_addr, 0);
    r.eq(hi_grid_bad, vec![], "Grid 13 single Hi zebra zeroed-caller full-frame oracle (95%/90%/100% IRE)");

    let dual_expected = |y: &[u8], phase: u32, hi_thresh: u8| {
        let hi = [0xF40Eu16, 0xF40E, 0x111A, 0x111A];
        let lo = [0x1DFEu16, 0x1DFE, 0x111A, 0x111A];
        let phase = phase as usize;
        let mut out = vec![0u8; 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            let row = sy / 2;
            for sx in (0..640).step_by(2) {
                let stripe = (sx / 2) & 3;
                let v = y[sy * 640 + sx];
                let px = if v >= hi_thresh {
                    hi[(((row + phase) & 3) + stripe) & 3]
                } else if v <= 12 {
                    lo[(((424 - row + phase) & 3) + stripe) & 3]
                } else {
                    0
                };
                for dy in [sy, sy + 1] {
                    for dx in [sx, sx + 1] {
                        let o = (dy * 640 + dx) * 2;
                        out[o..o + 2].copy_from_slice(&px.to_be_bytes());
                    }
                }
            }
        }
        out
    };
    let noisy_y: Vec<u8> = (0..640 * 424).map(|i| ((i * 37 + (i / 640) * 101) & 255) as u8).collect();
    m.wr(yv, &noisy_y);
    m.w8(zebralvl_addr, 3);
    for phase in 0..8u32 {
        m.w32(lp + 12, phase << 2);
        draw(&mut m, 13)?;
        let mut got = vec![0u8; 640 * 424 * 2];
        m.cpu.read_bytes(stock::ARGB_FB, &mut got);
        let expected = dual_expected(&noisy_y, phase, 242);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(got == expected, format!("Dual Hi+Lo full-frame reference, phase {phase}, all 256 luma values; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])));
    }
    let low_y: Vec<u8> = (0..640 * 424).map(|i| ((i * 5 + i / 640) % 13) as u8).collect();
    let low_mid_y: Vec<u8> = (0..640 * 424).map(|i| if i % 16 < 8 { (i % 13) as u8 } else { 80 }).collect();
    for (name, frame_y) in [("all-low", &low_y), ("low/midtone", &low_mid_y)] {
        m.wr(yv, frame_y);
        for phase in 0..8u32 {
            m.w32(lp + 12, phase << 2);
            draw(&mut m, 13)?;
            let mut got = vec![0u8; 640 * 424 * 2];
            m.cpu.read_bytes(stock::ARGB_FB, &mut got);
            let expected = dual_expected(frame_y, phase, 242);
            let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
            r.check(got == expected, format!("Dual Hi+Lo {name} full-frame reference, phase {phase}; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])));
        }
    }
    // Verify all 4 Zebra Colors (0=Orange, 1=Red, 2=Yellow, 3=White) across single, dual, and 70% Skin band
    {
        let zebra_cols: [u16; 4] = [0xF40E, 0xF11E, 0xFE1E, 0xFFFE];
        let mut col_ok = true;
        let hi_frame = vec![250u8; 640 * 424];
        m.wr(yv, &hi_frame);
        for (c, &exp_px) in zebra_cols.iter().enumerate() {
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_zebras_arm"), &[yv, 0, 242, c as u32], &[], STACK.1, 100_000_000)?;
            col_ok &= px(&m, 0, 0) == exp_px && px(&m, 4, 0) == 0x111A;
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_zebras_dual_arm"), &[yv, 0, c as u32], &[], STACK.1, 100_000_000)?;
            col_ok &= px(&m, 0, 0) == exp_px && px(&m, 4, 0) == 0x111A;
        }
        r.check(col_ok, "Zebra Color (Orange/Red/Yellow/White) switches highlight stripe across single & dual kernels");

        // 70% IRE (Skin) band zebra (lvl=4, Y in [164..195]) poisoned full-frame oracle across all 4 colors & phases
        let band_expected = |y: &[u8], phase: u32, col: usize, poison: Option<u8>| {
            let hi = [zebra_cols[col], zebra_cols[col], 0x111A, 0x111A];
            let phase = phase as usize;
            let mut out = vec![poison.unwrap_or(0); 640 * 424 * 2];
            for sy in (0..424).step_by(2) {
                let row = sy / 2;
                for bx in 0..40usize {
                    let any_hit = (0..8).any(|k| {
                        let v = y[sy * 640 + bx * 16 + 2 * k];
                        (164..=195).contains(&v)
                    });
                    if !any_hit {
                        continue;
                    }
                    for k in 0..8 {
                        let sx = bx * 16 + 2 * k;
                        let v = y[sy * 640 + sx];
                        let p = if (164..=195).contains(&v) {
                            hi[(((row + phase) & 3) + ((sx / 2) & 3)) & 3]
                        } else {
                            0
                        };
                        for dy in [sy, sy + 1] {
                            for dx in [sx, sx + 1] {
                                let o = (dy * 640 + dx) * 2;
                                out[o..o + 2].copy_from_slice(&p.to_be_bytes());
                            }
                        }
                    }
                }
            }
            out
        };
        let mut skin_y = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for x in 0..640usize {
                skin_y[sy * 640 + x] = if x & 1 == 1 {
                    180 // unsampled odd column inside band to prove non-interference
                } else {
                    match (x / 16) % 6 {
                        0 => 163, // just below band
                        1 => 164, // exact lower edge
                        2 => 180, // center of 70% IRE skin band
                        3 => 195, // exact upper edge
                        4 => 196, // just above band
                        _ => ((x * 11 + sy * 17) & 255) as u8,
                    }
                };
            }
        }
        m.wr(yv, &skin_y);
        let mut band_bad = Vec::new();
        for c in 0..4usize {
            let phase = (c * 2 + 1) as u32;
            m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_zebras_band_arm"), &[yv, phase, c as u32], &[], STACK.1, 100_000_000)?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = band_expected(&skin_y, phase, c, Some(0xA5));
            if got != exp {
                band_bad.push((c, got.iter().zip(&exp).position(|(g, e)| g != e)));
            }
        }
        r.eq(band_bad, vec![], "70% IRE (Skin) band zebra (Y in [164..195]) direct poisoned oracle across all 4 colors");

        // Through Grid 13 with NV_ZEBRALVL = (col << 3) | 4
        m.call(b.sym("hud_qs_clear"), &[])?;
        m.w8(zebralvl_addr, (2 << 3) | 4); // Yellow + 70% Skin
        m.w32(lp + 12, 3 << 2);
        draw(&mut m, 13)?;
        let got_g13 = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let exp_g13 = band_expected(&skin_y, 3, 2, None);
        r.check(got_g13 == exp_g13, "Grid 13 dispatches 70% IRE (Skin) with packed Zebra Color (Yellow)");
        m.w8(zebralvl_addr, 0);
    }

    // Two frames contain every ordered pair in adjacent SWAR lanes (bytes 0 and 2 of each
    // sampled word): 33,920 pairs per frame, 65,536 total. This covers all carry/borrow and
    // shadow/highlight boundary combinations without testing a nonexistent runtime argument.
    for page in 0..2usize {
        let mut pair_y = vec![80u8; 640 * 424];
        for sy in (0..424).step_by(2) {
            for w in 0..160usize {
                let pair = page * 33_920 + (sy / 2) * 160 + w;
                if pair < 65_536 {
                    pair_y[sy * 640 + 4 * w] = (pair >> 8) as u8;
                    pair_y[sy * 640 + 4 * w + 2] = pair as u8;
                }
            }
        }
        m.wr(yv, &pair_y);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.cpu.call(b.sym("draw_zebras_dual_arm"), &[yv, 3, 0], &[], STACK.1, 100_000_000)?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let expected = dual_expected(&pair_y, 3, 242);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(
            got == expected,
            format!("Dual Hi+Lo adjacent-luma pairs page {page}/2 (65,536 total); first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])),
        );
    }
    // Dual mixed-block checker + boundary + poisoned-buffer contract (clear blocks keep poison,
    // hit blocks burst-store all 8 words including 0 for midtones).
    {
        let mut mix_y = vec![128u8; 640 * 424];
        let vals = [0u8, 12, 13, 128, 241, 242, 255, 13];
        for sy in (0..424).step_by(2) {
            for bx in 0..40usize {
                let kind = (bx + sy / 2) % 5;
                for k in 0..8 {
                    let v = match kind {
                        0 => 80,                                  // all-clear (must keep poison)
                        1 => if k & 1 == 0 { 255 } else { 0 },    // checker hi/lo
                        2 => vals[(k + bx) & 7],                  // hi/lo/mid threshold boundaries
                        3 => if k == 7 { 12 } else { 13 },        // single shadow boundary
                        _ => if k == 0 { 242 } else { 241 },      // single highlight boundary
                    };
                    mix_y[sy * 640 + bx * 16 + 2 * k] = v;
                    mix_y[sy * 640 + bx * 16 + 2 * k + 1] = 255;  // unsampled odd column
                }
            }
        }
        m.wr(yv, &mix_y);
        m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
        m.cpu.call(b.sym("draw_zebras_dual_arm"), &[yv, 6, 0], &[], STACK.1, 100_000_000)?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let mut expected = dual_expected(&mix_y, 6, 242);
        for sy in (0..424).step_by(2) {
            for bx in 0..40usize {
                let all_clear = (0..8).all(|k| {
                    let v = mix_y[sy * 640 + bx * 16 + 2 * k];
                    v > 12 && v < 242
                });
                if all_clear {
                    for dy in [sy, sy + 1] {
                        for dx in bx * 16..(bx + 1) * 16 {
                            let o = (dy * 640 + dx) * 2;
                            expected[o..o + 2].fill(0xA5);
                        }
                    }
                }
            }
        }
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(
            got == expected,
            format!("Dual Hi+Lo checker/boundary mixed-block full-frame poisoned oracle; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])),
        );
    }
    m.w8(zebralvl_addr, 0);

    // Mode 17: Sigma fp calibrated False Color (IRE) 6 zones + vertical IRE scale bar
    let mut fc_y = vec![80u8; 640 * 424];
    for y in 40..80usize {
        let row = y * 640;
        fc_y[row + 20..row + 60].fill(4);    // Violet (0..3.1% IRE, bins 0..1)
        fc_y[row + 80..row + 120].fill(16);  // Blue (3.1..10.9% IRE, bins 2..6)
        fc_y[row + 140..row + 180].fill(108); // Green (39.2..45.1% IRE, bins 25..28)
        fc_y[row + 200..row + 240].fill(152); // Pink (54.9..63.9% IRE, bins 35..40)
        fc_y[row + 260..row + 300].fill(236); // Yellow (89.4..96.9% IRE, bins 57..61)
        fc_y[row + 320..row + 360].fill(252); // Red (97.3..100% IRE, bins 62..63)
    }
    m.wr(yv, &fc_y);
    draw(&mut m, 17)?;
    let fc_zones = [
        px(&m, 30, 50), px(&m, 90, 50), px(&m, 150, 50),
        px(&m, 210, 50), px(&m, 270, 50), px(&m, 330, 50),
        px(&m, 400, 200), px(&m, 626, 124), px(&m, 626, 284),
    ];
    r.eq(
        fc_zones,
        [0x61FD, 0x17FB, 0x1E3C, 0xF7BC, 0xFE1C, 0xF11E, 0x0000, 0xF11F, 0x61FF],
        "grid 17 false color: 6 Sigma fp IRE zones, transparent midtones & right-edge legend bar",
    );
    let fc_color = |bin: u8| -> u16 {
        match bin {
            0..=1 => 0x61FD,
            2..=6 => 0x17FB,
            25..=28 => 0x1E3C,
            35..=40 => 0xF7BC,
            57..=61 => 0xFE1C,
            62..=63 => 0xF11E,
            _ => 0,
        }
    };
    let expected_lut: Vec<u32> = (0..64u8)
        .map(|bin| {
            let px = u32::from(fc_color(bin));
            (px << 16) | px
        })
        .collect();
    let actual_lut: Vec<u32> = (0..64u32).map(|i| b.img.u32(b.sym("fc_lut32") + 4 * i)).collect();
    r.eq(actual_lut, expected_lut, "false-color LUT matches the six independent IRE zone definitions");

    // Direct oracle with poison: all-zero LUT blocks retain poison; every nonzero block writes
    // all eight words, including zero-valued pixels. This pins the zeroed-FB call contract.
    let fc_expected = |y: &[u8], poison: u8| {
        let mut out = vec![poison; 640 * 424 * 2];
        for sy in (0..424).step_by(2) {
            for bx in 0..40usize {
                let sample = |k: usize| fc_color(y[sy * 640 + bx * 16 + 2 * k] >> 2);
                if (0..8).all(|k| sample(k) == 0) {
                    continue;
                }
                for k in 0..8 {
                    let sx = bx * 16 + 2 * k;
                    let bytes = sample(k).to_be_bytes();
                    for dy in [sy, sy + 1] {
                        for dx in [sx, sx + 1] {
                            let o = (dy * 640 + dx) * 2;
                            out[o..o + 2].copy_from_slice(&bytes);
                        }
                    }
                }
            }
        }
        out
    };
    let ramp_y: Vec<u8> = (0..640 * 424).map(|i| i as u8).collect();
    let patterns = [
        [20, 20, 3, 3, 20, 20, 3, 3],
        [0, 0, 0, 0, 3, 3, 3, 3],
        [8, 8, 10, 10, 8, 8, 10, 10],
        [14, 14, 15, 15, 14, 14, 15, 15],
        [20, 20, 3, 3, 10, 10, 14, 14],
        [3, 4, 5, 6, 3, 4, 5, 6],
    ];
    let mut patterned_y = vec![80u8; 640 * 424];
    for sy in (0..424).step_by(2) {
        for bx in 0..40usize {
            let pattern = &patterns[(bx + sy / 2) % patterns.len()];
            for k in 0..8 {
                patterned_y[sy * 640 + bx * 16 + 2 * k] = (pattern[k] << 2) | ((bx + k + sy / 2) & 3) as u8;
            }
        }
    }
    let mut one_off_y = vec![80u8; 640 * 424];
    for sy in (0..424).step_by(2) {
        for bx in 0..40usize {
            let k = (bx + sy / 2) & 7;
            one_off_y[sy * 640 + bx * 16 + 2 * k] = 12;
        }
    }
    let fc_frames = [
        ("all 256 luma values", ramp_y),
        ("noisy", noisy_y.clone()),
        ("same-zone and adversarial XOR patterns", patterned_y.clone()),
        ("one nonzero sample per block", one_off_y),
        ("all-midtone poison preservation", vec![80; 640 * 424]),
    ];
    for (name, frame_y) in &fc_frames {
        m.wr(yv, frame_y);
        m.cpu.fill_bytes(stock::ARGB_FB, 0xA5, 640 * 424 * 2);
        m.cpu.call(b.sym("draw_false_color_arm"), &[yv], &[], STACK.1, 100_000_000)?;
        let mut got = vec![0u8; 640 * 424 * 2];
        m.cpu.read_bytes(stock::ARGB_FB, &mut got);
        let expected = fc_expected(frame_y, 0xA5);
        let diff = got.iter().zip(&expected).position(|(g, e)| g != e);
        r.check(
            got == expected,
            format!("False Color direct {name} full-frame poisoned reference; first diff {diff:?}, got {:?}, expected {:?}", diff.map(|i| got[i]), diff.map(|i| expected[i])),
        );
    }

    m.call(b.sym("hud_qs_clear"), &[])?;
    m.wr(yv, &patterned_y);
    draw(&mut m, 17)?;
    let mut got = vec![0u8; 640 * 424 * 2];
    m.cpu.read_bytes(stock::ARGB_FB, &mut got);
    let expected = fc_expected(&patterned_y, 0);
    let diff = (0..got.len()).find(|&i| {
        let p = i / 2;
        let (x, y) = (p % 640, p / 640);
        let legend = (622..634).contains(&x) && (114..310).contains(&y);
        !legend && got[i] != expected[i]
    });
    r.check(diff.is_none(), format!("False Color grid 17 zeroed-caller full-frame reference outside legend; first diff {diff:?}"));
    m.wr(yv, &y_plane);

    draw(&mut m, 14)?;
    let mut has_bar = false;
    for y in 360..408 {
        for x in 496..624 {
            let p = px(&m, x, y);
            if (p & 0xF) == 14 && (p >> 4) != 0 {
                has_bar = true;
            }
        }
    }
    r.check(px(&m, 492, 354) == 0xBBBC && has_bar, "grid 14 RGB histogram: frame & bars drawn");
    m.wr(yv, &vec![255u8; 640 * 424]);
    draw(&mut m, 14)?;
    r.eq(px(&m, 625, 360), 0xF11F, "grid 14 RGB histogram: highlight clip bar");

    // Independent full-frame scalar oracle for draw_histogram_arm covering extreme BT.601 chroma
    // clamp bounds (R[-45..108], G[-34..97], B[-57..120]), Cr-neutral/gray fast paths, luma-only
    // fallback, and highlight clip-bar threshold 180 vs 181.
    let hist_expected = |y: &[u8], cb: Option<&[u8]>, cr: Option<&[u8]>| -> Vec<u8> {
        const HX: usize = 492;
        const HY: usize = 354;
        const HW: usize = 136;
        const HH: usize = 58;
        let mut hr = [0u32; 64];
        let mut hg = [0u32; 64];
        let mut hb = [0u32; 64];
        match (cb, cr) {
            (Some(cb), Some(cr)) => {
                for row in 0..52usize {
                    for col in 0..79usize {
                        let yv = i32::from(y[(4 + row * 8) * 640 + 4 + col * 8]);
                        let cbv = i32::from(cb[(2 + row * 4) * 320 + 2 + col * 4]) - 128;
                        let crv = i32::from(cr[(2 + row * 4) * 320 + 2 + col * 4]) - 128;
                        let r = (yv + ((crv * 359) >> 8)).clamp(0, 255) as usize >> 2;
                        let g = (yv - ((cbv * 88 + crv * 183) >> 8)).clamp(0, 255) as usize >> 2;
                        let b = (yv + ((cbv * 454) >> 8)).clamp(0, 255) as usize >> 2;
                        hr[r] += 1;
                        hg[g] += 1;
                        hb[b] += 1;
                    }
                }
            }
            _ => {
                for row in 0..52usize {
                    for col in 0..79usize {
                        let bin = (y[(4 + row * 8) * 640 + 4 + col * 8] >> 2) as usize;
                        hr[bin] += 1;
                        hg[bin] += 1;
                        hb[bin] += 1;
                    }
                }
            }
        }
        let mut peak = 24u32;
        for i in 2..62 {
            peak = peak.max(hr[i]).max(hg[i]).max(hb[i]);
        }
        let mut out = vec![0u8; 640 * 424 * 2];
        let mut put = |x: usize, y: usize, px: u16| {
            let o = (y * 640 + x) * 2;
            out[o..o + 2].copy_from_slice(&px.to_be_bytes());
        };
        for dy in 1..HH - 1 {
            for dx in 1..HW - 1 {
                put(HX + dx, HY + dy, 0x000B);
            }
        }
        for dx in 0..HW {
            put(HX + dx, HY, 0xBBBC);
            put(HX + dx, HY + HH - 1, 0xBBBC);
        }
        for dy in 1..HH - 1 {
            put(HX, HY + dy, 0xBBBC);
            put(HX + HW - 1, HY + dy, 0xBBBC);
        }
        for dy in (2..HH - 2).step_by(2) {
            for gx in [34usize, 66, 98] {
                put(HX + gx, HY + dy, 0x5559);
            }
        }
        for i in 0..64usize {
            let mut bars = [
                (if hr[i] >= peak { 48 } else { ((hr[i] * 48) / peak) as usize }, 14u16 << 12),
                (if hg[i] >= peak { 48 } else { ((hg[i] * 48) / peak) as usize }, 14u16 << 8),
                (if hb[i] >= peak { 48 } else { ((hb[i] * 48) / peak) as usize }, 15u16 << 4),
            ];
            bars.sort_by_key(|b| b.0);
            let mut cy = HY + HH - 5;
            let segs = [
                (bars[0].0, bars[0].1 | bars[1].1 | bars[2].1 | 0x0E),
                (bars[1].0 - bars[0].0, bars[1].1 | bars[2].1 | 0x0E),
                (bars[2].0 - bars[1].0, bars[2].1 | 0x0E),
            ];
            for (n, c) in segs {
                for _ in 0..n {
                    put(HX + 4 + 2 * i, cy, c);
                    put(HX + 4 + 2 * i + 1, cy, c);
                    cy -= 1;
                }
            }
        }
        if hr[63] + hg[63] + hb[63] > 180 {
            for dy in 2..HH - 2 {
                put(HX + HW - 3, HY + dy, 0xF11F);
                put(HX + HW - 2, HY + dy, 0xF11F);
            }
        }
        out
    };
    {
        // Extreme chroma corners: exercises every negative & positive out-of-range padded bin
        let mut ext_y = vec![0u8; 640 * 424];
        let mut ext_cb = vec![128u8; 320 * 240];
        let mut ext_cr = vec![128u8; 320 * 240];
        let y_vals = [0u8, 1, 64, 128, 192, 254, 255];
        let c_vals = [0u8, 1, 64, 128, 192, 254, 255];
        for row in 0..52usize {
            for col in 0..79usize {
                let idx = row * 79 + col;
                ext_y[(4 + row * 8) * 640 + 4 + col * 8] = y_vals[idx % y_vals.len()];
                ext_cb[(2 + row * 4) * 320 + 2 + col * 4] = c_vals[(idx / 7) % c_vals.len()];
                ext_cr[(2 + row * 4) * 320 + 2 + col * 4] = c_vals[(idx / 49) % c_vals.len()];
            }
        }
        m.wr(yv, &ext_y);
        m.wr(cbv, &ext_cb);
        m.wr(crv, &ext_cr);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.cpu.call(b.sym("draw_histogram_arm"), &[yv, cbv, crv], &[], STACK.1, 100_000_000)?;
        let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
        let exp = hist_expected(&ext_y, Some(&ext_cb), Some(&ext_cr));
        r.check(
            got == exp,
            format!("Histogram full-frame scalar oracle: extreme chroma clamp bounds; first diff {:?}", got.iter().zip(&exp).position(|(g, e)| g != e)),
        );

        // Mixed paths (color + Cr-neutral + gray), pure gray, luma-only (Cb=Cr=0), clip bar 180 vs 181
        let mut hist_bad = Vec::new();
        // 1. Mixed color/Cr-neutral/gray with varied bins
        let mut mix_hy = vec![0u8; 640 * 424];
        let mut mix_cb = vec![128u8; 320 * 240];
        let mut mix_cr = vec![128u8; 320 * 240];
        for row in 0..52usize {
            for col in 0..79usize {
                let idx = row * 79 + col;
                mix_hy[(4 + row * 8) * 640 + 4 + col * 8] = ((idx * 17) & 255) as u8;
                match idx % 3 {
                    0 => {} // gray (Cb=128, Cr=128)
                    1 => mix_cb[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 31) & 255) as u8, // Cr=128, Cb!=128
                    _ => {
                        mix_cb[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 23) & 255) as u8;
                        mix_cr[(2 + row * 4) * 320 + 2 + col * 4] = ((idx * 41) & 255) as u8;
                    }
                }
            }
        }
        // 2. Pure neutral gray
        let gray_cb = vec![128u8; 320 * 240];
        let gray_cr = vec![128u8; 320 * 240];
        // 3 & 4. Clip-bar exact threshold: 60 white gray samples -> hr[63]+hg[63]+hb[63]=180 (off) vs 61 -> 183 (on)
        let make_clip = |n_white: usize| {
            let mut fy = vec![128u8; 640 * 424];
            for k in 0..n_white {
                let (row, col) = (k / 79, k % 79);
                fy[(4 + row * 8) * 640 + 4 + col * 8] = 252;
            }
            fy
        };
        let clip_180 = make_clip(60);
        let clip_183 = make_clip(61);
        let cases = [
            ("mixed", (&*mix_hy), Some(&*mix_cb), Some(&*mix_cr)),
            ("pure-gray", (&*mix_hy), Some(&*gray_cb), Some(&*gray_cr)),
            ("luma-only", (&*mix_hy), None, None),
            ("clip-180", (&*clip_180), Some(&*gray_cb), Some(&*gray_cr)),
            ("clip-183", (&*clip_183), Some(&*gray_cb), Some(&*gray_cr)),
        ];
        for (name, fy, fcb, fcr) in cases {
            m.wr(yv, fy);
            let (cb_arg, cr_arg) = match (fcb, fcr) {
                (Some(c), Some(r)) => { m.wr(cbv, c); m.wr(crv, r); (cbv, crv) }
                _ => (0, 0),
            };
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_histogram_arm"), &[yv, cb_arg, cr_arg], &[], STACK.1, 100_000_000)?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = hist_expected(fy, fcb, fcr);
            if got != exp {
                hist_bad.push((name, got.iter().zip(&exp).position(|(g, e)| g != e)));
            }
        }
        r.eq(hist_bad, vec![], "Histogram full-frame scalar oracle: mixed/Cr-neutral/gray, pure gray, luma-only & clip-bar 180/183");

        // YUV420 bottom-half chroma regression: real hardware packs Cr immediately after 320x240 Cb (+0x12C00)
        // put bright red (Cb=40, Cr=240) in y=260..400 (chroma rows 130..200) and opposite blue in Cr+0x12C00;
        // a YUV422 stride bug would overrun Cb into Cr and corrupt bottom-half RGB bins
        {
            let (y_va, cb_va, cr_va) = (0xA260_0000u32, 0xA264_B000u32, 0xA265_DC00u32);
            let ry = vec![128u8; 640 * 480];
            let mut rcb = vec![128u8; 320 * 240];
            let mut rcr = vec![128u8; 320 * 240];
            for row in 130..200usize {
                rcb[row * 320..(row + 1) * 320].fill(40);
                rcr[row * 320..(row + 1) * 320].fill(240);
            }
            m.wr(y_va, &ry);
            m.wr(cb_va, &rcb);
            m.wr(cr_va, &rcr);
            m.wr(cr_va + 0x1_2C00, &vec![20u8; 320 * 240]);
            m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
            m.cpu.call(b.sym("draw_histogram_arm"), &[y_va, cb_va, cr_va], &[], STACK.1, 100_000_000)?;
            let got = m.rd(stock::ARGB_FB, 640 * 424 * 2);
            let exp = hist_expected(&ry, Some(&rcb), Some(&rcr));
            r.check(
                got == exp,
                "Histogram YUV420 bottom-half chroma (y=260..400) matches exact 320x240 layout without Cb->Cr overrun",
            );
        }

        // Torn-read regression: simulate lv_ycap_hook rotating all 4 lv_planes fields to a new
        // buffer triple right before the cb load or right before the cr load inside draw_histogram.
        {
            use std::cell::Cell;
            let (ya, cba, cra) = (0xA240_0000u32, 0xA245_0000u32, 0xA248_0000u32);
            let (yb, cbb, crb) = (0xA250_0000u32, 0xA255_0000u32, 0xA258_0000u32);
            let y_a = vec![64u8; 640 * 424];
            let cb_a = vec![128u8; 320 * 240];
            let cr_a = vec![128u8; 320 * 240];
            let y_b = vec![180u8; 640 * 424];
            let cb_b = vec![40u8; 320 * 240];
            let cr_b = vec![220u8; 320 * 240];
            let exp_b = hist_expected(&y_b, Some(&cb_b), Some(&cr_b));
            let hist_box = |fb: &[u8]| -> Vec<u8> {
                let mut box_px = Vec::with_capacity(136 * 58 * 2);
                for y in 354..412usize {
                    let o = (y * 640 + 492) * 2;
                    box_px.extend_from_slice(&fb[o..o + 136 * 2]);
                }
                box_px
            };
            let exp_box_b = hist_box(&exp_b);
            let gd = b.sym_info("grid_draw_hook");
            let mut scan_ranges = vec![(gd.va(), gd.size)];
            for name in ["grid_draw", "draw_histogram"] {
                if let Some(s) = b.syms.get(name) {
                    scan_ranges.push((s.va(), s.size));
                }
            }
            let mut torn_bad = Vec::new();
            for (tag, imm_op) in [("before-cb", 0x6840u16), ("before-cr", 0x6880u16)] {
                let mut mt = Machine::new(&b.img, 0);
                mt.load_nv_defaults();
                mt.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
                mt.stub_on(b.sym("stock_lv_active"), |_| Some(1));
                mt.stub_on(b.sym("stock_accel_x"), |_| Some(0));
                mt.stub_on(b.sym("stock_accel_y"), |_| Some(64));
                mt.w8(s.nv_grid, 14);
                mt.wr(ya, &y_a);
                mt.wr(cba, &cb_a);
                mt.wr(cra, &cr_a);
                mt.wr(yb, &y_b);
                mt.wr(cbb, &cb_b);
                mt.wr(crb, &cr_b);
                mt.w32(lp, ya);
                mt.w32(lp + 4, cba);
                mt.w32(lp + 8, cra);
                mt.w32(lp + 12, 10);
                let fired = Rc::new(Cell::new(false));
                for &(start, size) in &scan_ranges {
                    for off in (0..size).step_by(2) {
                        let pc = start + off;
                        let h = b.img.u16(pc);
                        if (h & 0xFFC0) == imm_op {
                            let rn = ((h >> 3) & 7) as usize;
                            let f = Rc::clone(&fired);
                            mt.watch(pc, move |cpu| {
                                if cpu.r[rn] == lp && !f.get() {
                                    f.set(true);
                                    cpu.w32(lp, yb);
                                    cpu.w32(lp + 4, cbb);
                                    cpu.w32(lp + 8, crb);
                                    cpu.w32(lp + 12, 11);
                                }
                            });
                        }
                    }
                }
                mt.call(gdraw, &[SCRATCH])?;
                let got_box = hist_box(&mt.rd(stock::ARGB_FB, 640 * 424 * 2));
                if !fired.get() || got_box != exp_box_b {
                    torn_bad.push((tag, fired.get(), got_box == exp_box_b));
                }
            }
            r.eq(torn_bad, vec![], "Histogram lv_planes re-read loop rejects torn (y, cb, cr) triples across concurrent rotation");
        }

        m.wr(yv, &y_plane);
        m.wr(cbv, &vec![110u8; 320 * 424]);
        m.wr(crv, &vec![160u8; 320 * 424]);
    }

    // Grid 19 (Diagonal): static widget key (no accel poll), crisp corner-to-corner white + 1px shadow, clean off-diagonal
    {
        st.borrow_mut().5 = 0;
        m.w8(s.nv_grid, 19);
        let k_diag = m.call(wget, &[])?;
        draw(&mut m, 19)?;
        let diag_ok = k_diag == (19 << 16)
            && st.borrow().5 == 0
            && px(&m, 0, 0) == 0xFFFC
            && px(&m, 639, 0) == 0xFFFC
            && px(&m, 320, 212) == 0xFFFC
            && px(&m, 0, 423) == 0xFFFC
            && px(&m, 639, 423) == 0xFFFC
            && px(&m, 100, 66) == 0xFFFC
            && px(&m, 100, 67) == 0x0008
            && px(&m, 320, 40) == 0;
        r.check(diag_ok, "grid 19 Diagonal: static widget key, white + 1px shadow corner-to-corner lines, clean interior");
    }

    // Center Mark (NV_PEAKCOL[7:6]: 0=Off, 1=Dot, 2=Cross) across m==0, level+tilt, zebra, diagonal & af_box_save_hook
    {
        // m==0 + Dot (1)
        m.w8(peakcol_addr, 1 << 6);
        draw(&mut m, 0)?;
        let dot_ok = px(&m, 318, 210) == 0xFFFE
            && px(&m, 321, 213) == 0xFFFE
            && px(&m, 317, 209) == 0x000A
            && px(&m, 313, 212) == 0;
        // m==0 + Cross (2)
        m.w8(peakcol_addr, 2 << 6);
        draw(&mut m, 0)?;
        let cross_ok = px(&m, 320, 212) == 0xFFFE
            && px(&m, 313, 212) == 0xFFFE
            && px(&m, 327, 212) == 0xFFFE
            && px(&m, 320, 205) == 0xFFFE
            && px(&m, 320, 219) == 0xFFFE
            && px(&m, 314, 213) == 0x000A;
        // m==0 + Off (0) cleanly erases center mark
        m.w8(peakcol_addr, 0);
        draw(&mut m, 0)?;
        let erase_ok = px(&m, 320, 212) == 0 && px(&m, 313, 212) == 0 && px(&m, 320, 205) == 0;
        // m==7 (Level) + tilt jitter + Cross: crosshair persists after tilt redraw
        m.w8(peakcol_addr, 2 << 6);
        { let mut s = st.borrow_mut(); s.2 = 0; s.3 = 64; }
        bump_tick(&mut m, &mut tick_ms, 60);
        draw(&mut m, 7)?;
        { let mut s = st.borrow_mut(); s.2 = 20; s.3 = 64; }
        bump_tick(&mut m, &mut tick_ms, 60);
        draw(&mut m, 7)?;
        let lvl_ok = px(&m, 320, 205) == 0xFFFE && px(&m, 320, 219) == 0xFFFE && px(&m, 313, 212) == 0xFFFE;
        { let mut s = st.borrow_mut(); s.2 = 0; s.3 = 64; }
        bump_tick(&mut m, &mut tick_ms, 60);
        // m==13 (Zebra full-frame) + Dot: dot overlays zebra frame
        m.w8(peakcol_addr, 1 << 6);
        m.w8(zebralvl_addr, 0);
        m.w32(lp + 12, 2);
        draw(&mut m, 13)?;
        let zeb_ok = px(&m, 320, 212) == 0xFFFE && px(&m, 317, 209) == 0x000A;
        // m==19 (Diagonal) + Cross: both diagonals and crosshair present
        m.w8(peakcol_addr, 2 << 6);
        draw(&mut m, 19)?;
        let dcross_ok = px(&m, 0, 0) == 0xFFFC && px(&m, 313, 212) == 0xFFFE && px(&m, 320, 205) == 0xFFFE;
        // af_box_save_hook re-stamps center mark after AF bracket clears center ARGB_FB
        let af_hook = b.sym("af_box_save_hook");
        let af_saves = Rc::new(std::cell::Cell::new(0u32));
        { let c = Rc::clone(&af_saves); m.stub_on(b.sym("stock_af_box_save"), move |_| { c.set(c.get() + 1); Some(0) }); }
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.call(af_hook, &[SCRATCH])?;
        let af_on_ok = af_saves.get() == 1 && px(&m, 320, 212) == 0xFFFE && px(&m, 313, 212) == 0xFFFE;
        m.w8(peakcol_addr, 0);
        m.cpu.fill_bytes(stock::ARGB_FB, 0, 640 * 424 * 2);
        m.call(af_hook, &[SCRATCH])?;
        let af_off_ok = af_saves.get() == 2 && px(&m, 320, 212) == 0;
        r.check(
            dot_ok && cross_ok && erase_ok && lvl_ok && zeb_ok && dcross_ok && af_on_ok && af_off_ok,
            "Center Mark (Dot/Cross/Off) renders & erases across m==0, level+tilt, zebra, diagonal & af_box_save_hook",
        );
    }

    // Grid 20 (Luma Waveform + Level): independent pixel-exact scalar oracle for hud_wave_draw_arm,
    // density tiers (1 / 2..4 / >=5), shoulder (88..96% IRE) & clip (97..100% IRE) coloring,
    // graticule ticks (0/25/50/75/100% IRE), clip count, and dynamic border tint (gray / amber ETTR / red clip).
    {
        let wave_expected = |y: &[u8]| -> (Vec<u16>, u32) {
            let mut bins = vec![0u8; 64 * 128];
            for row in 0..52usize {
                let sy = 4 + row * 8;
                for col in 0..128usize {
                    let sx = 2 + col * 5;
                    let ire = ((255 - y[sy * 640 + sx]) >> 2) as usize;
                    let slot = &mut bins[ire * 128 + col];
                    if *slot < 15 {
                        *slot += 1;
                    }
                }
            }
            let mut out = vec![0u16; 64 * 256];
            let mut clip_hits = 0u32;
            for r in 0..64usize {
                let hi = if r < 2 { 0xF22Fu16 } else if r < 7 { 0xFD2Fu16 } else { 0 };
                let grat = r.is_multiple_of(16) || r == 63;
                for c in 0..128usize {
                    let cnt = bins[r * 128 + c];
                    let px_col = if cnt == 0 {
                        if grat && c.is_multiple_of(4) { 0x5559 } else { 0x000B }
                    } else if hi != 0 {
                        if r < 2 {
                            clip_hits += u32::from(cnt);
                        }
                        hi
                    } else if cnt >= 5 {
                        0x9FFF
                    } else if cnt >= 2 {
                        0x3E8E
                    } else {
                        0x185C
                    };
                    out[r * 256 + c * 2] = px_col;
                    out[r * 256 + c * 2 + 1] = px_col;
                }
            }
            (out, clip_hits)
        };
        let mut w_y = vec![0u8; 640 * 424];
        for sy in 0..424usize {
            for sx in 0..640usize {
                // left quarter: horizontal ramp (density 52 -> >=5, plus shoulder & red clip at right)
                // middle: vertical bands for density 1 and density 3; right: 240 shoulder + 252 clip
                w_y[sy * 640 + sx] = if sx < 160 {
                    ((sx * 255) / 159) as u8
                } else if sx < 320 {
                    if sy < 12 { 128 } else if sy < 36 { 96 } else { 64 }
                } else if sx < 480 {
                    236 // shoulder ire_row = 4 (amber 0xFD2F)
                } else if sy < 20 {
                    252 // clip ire_row = 0 (red 0xF22F), 2 rows x 32 cols = 64 hits (> 24)
                } else {
                    160
                };
            }
        }
        m.wr(yv, &w_y);
        m.call(b.sym("pillar_d_boot_reset"), &[])?;
        m.call(b.sym("iq_set_ae_ettr"), &[0])?;
        draw(&mut m, 20)?;
        let (exp_scope, exp_clip) = wave_expected(&w_y);
        let mut got_scope = vec![0u16; 64 * 256];
        for row in 0..64usize {
            for col in 0..256usize {
                got_scope[row * 256 + col] = px(&m, 370 + col, 345 + row);
            }
        }
        let scope_diff = got_scope.iter().zip(&exp_scope).position(|(g, e)| g != e);
        let red_bdr = px(&m, 368, 342) == 0xF22F && px(&m, 627, 411) == 0xF22F;
        let lvl_with_wave = px(&m, 319, 211) == 0x1F3E;

        // Non-clipping scene: gray border (0xBBBC) when ETTR idle, amber border (0xFD2E) when ETTR trim active
        let mid_y = vec![128u8; 640 * 424];
        m.wr(yv, &mid_y);
        draw(&mut m, 20)?;
        let gray_bdr = px(&m, 368, 342) == 0xBBBC && px(&m, 627, 411) == 0xBBBC;
        // Activate ETTR trim via ettr_step_hist and confirm amber border on both waveform (20) & histogram (14)
        let h_va = SCRATCH + 0x3000;
        m.cpu.fill_bytes(h_va, 0, 256 * 4);
        m.w32(h_va + 254 * 4, 10_000);
        m.w8(s.nv_expo, 2); // A
        m.w8(s.nv_cur, 3);  // A
        m.call(b.sym("iq_set_ae_ettr"), &[1])?;
        m.call(b.sym("ettr_step_hist"), &[h_va])?;
        draw(&mut m, 20)?;
        let amber_wave = px(&m, 368, 342) == 0xFD2E && px(&m, 627, 411) == 0xFD2E;
        draw(&mut m, 14)?;
        let amber_hist = px(&m, 492, 354) == 0xFD2E;
        m.call(b.sym("iq_set_ae_ettr"), &[0])?;
        draw(&mut m, 20)?;
        // Direct kernel clip return value check
        let wbuf = SCRATCH + 0x1000;
        let got_clip = m.cpu.call(b.sym("hud_wave_draw_arm"), &[wbuf, yv], &[], STACK.1, 10_000_000)?.0;
        m.wr(yv, &w_y);
        let got_clip_hi = m.cpu.call(b.sym("hud_wave_draw_arm"), &[wbuf, yv], &[], STACK.1, 10_000_000)?.0;
        m.wr(yv, &y_plane);
        r.check(
            scope_diff.is_none()
                && exp_clip > 24
                && got_clip == 0
                && got_clip_hi == exp_clip
                && red_bdr
                && gray_bdr
                && amber_wave
                && amber_hist
                && lvl_with_wave,
            format!("grid 20 Luma Waveform + Level: 256x64 scope exact vs scalar oracle (diff={scope_diff:?}), clip={got_clip_hi}/{exp_clip}, borders (gray/amber/red) & level"),
        );
    }

    draw(&mut m, 7)?;
    r.check(
        px(&m, 48, 48) == 0 && px(&m, 160, 120) == 0 && px(&m, 500, 360) == 0 && px(&m, 319, 211) == 0x1F3E,
        "HUD transition 20 -> 7 clears outer overlay plane before drawing level",
    );
    draw(&mut m, 0)?;
    r.check(m.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&b| b == 0), "HUD transition 7 -> 0 clears entire 640x424 RGBA4444 plane");

    // warm boot: labels_boot() resets prev_grid so stale grid state does not skip cleanup on next draw
    let prev_grid_addr = b.sym_info("prev_grid").addr;
    m.w8(prev_grid_addr, 7);
    m.stub_on(b.sym("stock_disp_init"), |_| None);
    m.call(b.sym("labels_boot"), &[])?;
    r.eq(m.cpu.r8(prev_grid_addr), 0xFF, "labels_boot resets HUD prev_grid to 0xFF");

    // sparse row-band clearing leaves zero stale ghost pixels when highlights/edges move or vanish,
    // skips DMA on empty zebra frames, handles dirty .bss cleanly, and uses tight landscape level clear bands
    {
        let mut ms = Machine::new(&b.img, 0);
        ms.load_nv_defaults();
        let fills: Rc<RefCell<Vec<[u16; 4]>>> = Rc::new(RefCell::new(Vec::new()));
        let flushes: Rc<RefCell<Vec<[i32; 4]>>> = Rc::new(RefCell::new(Vec::new()));
        ms.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
        ms.stub_on(b.sym("stock_lv_active"), |_| Some(1));
        let ax = Rc::new(std::cell::Cell::new(0i8));
        { let ax = Rc::clone(&ax); ms.stub_on(b.sym("stock_accel_x"), move |_| Some(ax.get() as u8 as u32)); }
        ms.stub_on(b.sym("stock_accel_y"), |_| Some(64));
        {
            let fills_c = Rc::clone(&fills);
            ms.watch(b.sym("stock_fill_rect"), move |cpu| {
                let p = cpu.r[0];
                fills_c.borrow_mut().push([cpu.r16_be(p), cpu.r16_be(p + 2), cpu.r16_be(p + 4), cpu.r16_be(p + 6)]);
            });
        }
        {
            let flushes_c = Rc::clone(&flushes);
            ms.watch(b.sym("stock_flush_rect"), move |cpu| {
                flushes_c.borrow_mut().push([cpu.r[0] as i32, cpu.r[1] as i32, cpu.r[2] as i32, cpu.r[3] as i32]);
            });
        }
        ms.wr(lp, &lp_init);

        // Poison hud .bss to simulate dirty cold boot before first draw
        let hud_sym = b.sym_info("hud");
        ms.wr(hud_sym.va(), &vec![0xFFu8; hud_sym.size as usize]);

        // 1. Zebras (mode 13): top band -> bottom band -> vanish -> stay empty (0 DMA)
        let mut z_top = vec![80u8; 640 * 424];
        for y in 40..80usize { z_top[y * 640 + 100..y * 640 + 200].fill(252); }
        let mut z_bot = vec![80u8; 640 * 424];
        for y in 300..340usize { z_bot[y * 640 + 200..y * 640 + 300].fill(252); }
        let z_empty = vec![80u8; 640 * 424];

        ms.w8(s.nv_grid, 13);
        ms.wr(yv, &z_top);
        ms.call(gdraw, &[SCRATCH])?;
        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.wr(yv, &z_bot);
        ms.call(gdraw, &[SCRATCH])?;
        let top_clean = ms.rd(stock::ARGB_FB + (40 * 640 * 2) as u32, 40 * 640 * 2).iter().all(|&v| v == 0);
        let bot_active = ms.rd(stock::ARGB_FB + (300 * 640 * 2) as u32, 40 * 640 * 2).iter().any(|&v| v != 0);
        let z_move_band_ok = fills.borrow().as_slice() == [[0, 40, 640, 40]]
            && flushes.borrow().last() == Some(&[0, 40, 640, 340])
            && flushes.borrow().iter().all(|f| f[1] >= 40 && f[3] <= 340);

        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let vanish_clean = ms.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&v| v == 0);
        let z_vanish_band_ok = fills.borrow().as_slice() == [[0, 300, 640, 40]]
            && flushes.borrow().last() == Some(&[0, 300, 640, 340])
            && flushes.borrow().iter().all(|f| f[1] >= 300 && f[3] <= 340);

        fills.borrow_mut().clear();
        flushes.borrow_mut().clear();
        ms.call(gdraw, &[SCRATCH])?;
        let z_idle_zero_dma = fills.borrow().is_empty() && flushes.borrow().is_empty();
        r.check(
            top_clean && bot_active && z_move_band_ok && vanish_clean && z_vanish_band_ok && z_idle_zero_dma,
            "Zebras sparse row-band: moving/vanishing highlights leave zero ghosts & empty frames issue 0 ARGB DMA",
        );

        // 2. Peaking (mode 11): upper edge band -> lower edge band -> flat scene (0 ghosts)
        let mut p_hi = vec![80u8; 640 * 424];
        for y in 60..96usize { p_hi[y * 640 + 160..y * 640 + 200].fill(220); }
        let mut p_lo = vec![80u8; 640 * 424];
        for y in 280..316usize { p_lo[y * 640 + 320..y * 640 + 360].fill(220); }
        ms.w8(s.nv_grid, 11);
        ms.wr(yv, &p_hi);
        ms.call(gdraw, &[SCRATCH])?;
        fills.borrow_mut().clear();
        ms.wr(yv, &p_lo);
        ms.call(gdraw, &[SCRATCH])?;
        let p_hi_clean = ms.rd(stock::ARGB_FB + (56 * 640 * 2) as u32, 44 * 640 * 2).iter().all(|&v| v == 0);
        let p_lo_active = ms.rd(stock::ARGB_FB + (280 * 640 * 2) as u32, 36 * 640 * 2).iter().any(|&v| v != 0);
        let p_sparse_clr = fills.borrow().len() == 1 && fills.borrow()[0][3] < 100;
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let p_vanish_clean = ms.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&v| v == 0);
        r.check(
            p_hi_clean && p_lo_active && p_sparse_clr && p_vanish_clean,
            "Peaking sparse row-band: moving/vanishing edges leave zero ghosts with clipped DMA clear",
        );

        // 3. False Color (mode 17): top zone -> bottom zone -> vanish (only legend 114..310 remains)
        let mut fc_top = vec![80u8; 640 * 424];
        for y in 20..44usize { fc_top[y * 640 + 40..y * 640 + 120].fill(252); }
        let mut fc_bot = vec![80u8; 640 * 424];
        for y in 360..384usize { fc_bot[y * 640 + 40..y * 640 + 120].fill(252); }
        ms.w8(s.nv_grid, 17);
        ms.wr(yv, &fc_top);
        ms.call(gdraw, &[SCRATCH])?;
        ms.wr(yv, &fc_bot);
        ms.call(gdraw, &[SCRATCH])?;
        let fc_top_clean = ms.rd(stock::ARGB_FB + (20 * 640 * 2) as u32, 24 * 640 * 2).iter().all(|&v| v == 0);
        let fc_bot_active = ms.rd(stock::ARGB_FB + (360 * 640 * 2) as u32, 24 * 640 * 2).iter().any(|&v| v != 0);
        ms.wr(yv, &z_empty);
        ms.call(gdraw, &[SCRATCH])?;
        let fc_bot_clean = ms.rd(stock::ARGB_FB + (360 * 640 * 2) as u32, 24 * 640 * 2).iter().all(|&v| v == 0);
        let fc_legend_ok = ms.u16(stock::ARGB_FB + ((124 * 640 + 626) * 2) as u32) == 0xF11F;
        r.check(
            fc_top_clean && fc_bot_active && fc_bot_clean && fc_legend_ok,
            "False Color sparse row-band: moving/vanishing zones leave zero ghosts & preserve IRE legend",
        );

        // 4. Landscape level (mode 7): tight [lvl_y0, lvl_y1) flush band near level (11 rows vs 114)
        ms.w8(s.nv_grid, 7);
        ms.w32(s.tick_fallback, 500);
        ax.set(0);
        ms.call(gdraw, &[SCRATCH])?;
        flushes.borrow_mut().clear();
        ms.w32(s.tick_fallback, 600);
        ax.set(3); // small tilt: reach = (70*3 + 63) >> 6 = 4 -> [206, 219)
        ms.call(gdraw, &[SCRATCH])?;
        r.check(
            flushes.borrow().len() == 1 && flushes.borrow()[0] == [208, 206, 432, 219],
            format!("Landscape level tight clear/flush band near level: got {:?}", flushes.borrow()),
        );
    }
    Ok(())
}

fn check_exp_comp(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let read_cstr = |bytes: &[u8]| -> String {
        let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    };

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    m.stub_on(s.hw_ae_target, |_| Some(0)); // HW AE target register
    m.stub_on(s.timer_start, |_| Some(0)); // stock_timer_start
    m.stub_on(s.lv_ev_notify, |_| Some(0)); // stock_lv_ev_notify
    m.stub_on(s.ae_solve_ui, |_| Some(0));

    let inc = b.sym("exp_comp_inc");
    let dec = b.sym("exp_comp_dec");
    let clamped = b.sym("ev_get_clamped");
    let exif_steps = b.sym("ev_exif_steps");

    // 1. Step up 0.0 -> +5.0 EV (15 clicks) + 2 extra clicks stay clamped at idx 24 (+5.0)
    m.w8(s.nv_exp_comp, 9);
    m.call(s.ae_sync_ev, &[9])?;
    for _ in 0..17 {
        m.call(inc, &[])?;
    }
    let idx_hi = m.u8(s.nv_exp_comp);
    let live_hi = m.u16(s.ae_live_exp_idx);
    let gain_hi = f32::from_bits(m.u32(s.ae_gain_f32));
    let q16_hi = m.call(s.get_ev_q16 | 1, &[])? as i32;
    let exif_hi = m.call(exif_steps, &[idx_hi as u32])? as i32;
    let clamp_hi = m.call(clamped, &[])?;
    m.call(s.get_ev_f64 | 1, &[])?;
    let ev_hi = f64::from_bits((u64::from(m.cpu.r[0]) << 32) | u64::from(m.cpu.r[1]));
    r.check(
        idx_hi == 24
            && live_hi == 24
            && (ev_hi - 5.0).abs() < 1e-6
            && (gain_hi - 32.0).abs() < 1e-4
            && q16_hi == 0x5_0000
            && exif_hi == 15
            && clamp_hi == 18,
        format!(
            "+5.0 EV step-up & clamp: idx={idx_hi} live={live_hi} ev={ev_hi:.3} gain={gain_hi:.2} q16={q16_hi:#x} exif={exif_hi} flash_clamp={clamp_hi}"
        ),
    );

    // 2. Step down +5.0 -> -5.0 EV (30 clicks) + 2 extra clicks stay clamped at idx 25 (-5.0)
    for _ in 0..32 {
        m.call(dec, &[])?;
    }
    let idx_lo = m.u8(s.nv_exp_comp);
    let live_lo = m.u16(s.ae_live_exp_idx);
    let gain_lo = f32::from_bits(m.u32(s.ae_gain_f32));
    let q16_lo = m.call(s.get_ev_q16 | 1, &[])? as i32;
    let exif_lo = m.call(exif_steps, &[idx_lo as u32])? as i32;
    let clamp_lo = m.call(clamped, &[])?;
    m.call(s.get_ev_f64 | 1, &[])?;
    let ev_lo = f64::from_bits((u64::from(m.cpu.r[0]) << 32) | u64::from(m.cpu.r[1]));
    r.check(
        idx_lo == 25
            && live_lo == 25
            && (ev_lo + 5.0).abs() < 1e-6
            && (gain_lo - 0.03125).abs() < 1e-5
            && q16_lo == -0x5_0000
            && exif_lo == -15
            && clamp_lo == 0,
        format!(
            "-5.0 EV step-down & clamp: idx={idx_lo} live={live_lo} ev={ev_lo:.3} gain={gain_lo:.5} q16={q16_lo:#x} exif={exif_lo} flash_clamp={clamp_lo}"
        ),
    );

    // 3. Round-trip every step -15..+15 in exact monotonic order: idx 25..30, 0..18, 19..24
    let mut seq = Vec::with_capacity(31);
    for step in 0..31 {
        seq.push(m.u8(s.nv_exp_comp));
        if step < 30 {
            m.call(inc, &[])?;
        }
    }
    let expected: Vec<u8> = (25u8..=30).chain(0u8..=24).collect();
    r.eq(seq, expected, "31-step monotonic sweep -5.0..+5.0 EV (idx 25..30, 0..18, 19..24)");

    // 4. Stock EXIF ExposureBias encoder + AEB combine clamp (ev_exif_steps -> ev_exif_combine)
    let exif_combine = b.sym("ev_exif_combine");
    let mut exif_vals = Vec::new();
    for (bkt, idx) in [(0i32, 24u32), (0, 25), (0, 9), (6, 24), (-6, 25)] {
        let steps = m.call(exif_steps, &[idx])?;
        let ev_f32 = f32::from_bits(m.call(exif_combine, &[bkt as u32, steps])?);
        exif_vals.push((ev_f32 * 10.0).round() as i32);
    }
    r.eq(
        exif_vals,
        vec![50, -50, 0, 63, -63],
        "EXIF ExposureBias (ev_exif_combine): +5.0, -5.0, 0.0, and +-5.0+2.0 AEB clamped to +-6.3 EV",
    );

    // 5. Real LV OSD renderer (via ev_osd_str_hook) renders "+5.0" / "-5.0" in P mode
    let drawn: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let log = Rc::clone(&drawn);
        m.stub_on(s.text_draw, move |cpu| {
            let mut buf = [0u8; 16];
            for (i, b) in buf.iter_mut().enumerate() {
                *b = cpu.r8(cpu.r[1].wrapping_add(i as u32));
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            log.borrow_mut().push(String::from_utf8_lossy(&buf[..end]).into_owned());
            Some(0)
        });
    }
    m.stub_on(s.ev_osd_icon_stub, |_| Some(0));
    m.w8(s.nv_cur, 2); // P mode (expo_sub: 1=M, 2=P, 3=A, 4=S)
    for (idx, want) in [(24u8, "+5.0"), (25u8, "-5.0"), (9u8, "$0.0")] {
        drawn.borrow_mut().clear();
        m.w8(s.nv_exp_comp, idx);
        m.call(s.lv_osd_draw | 1, &[])?;
        let got = drawn.borrow().first().cloned().unwrap_or_default();
        r.eq(got.as_str(), want, format!("LV OSD idx {idx} -> {want:?}"));
    }

    // 6. Manual mode (expo_sub = 1): stock underflow/overflow warning preserved
    m.w8(s.nv_cur, 1);
    let warn_ptr = SCRATCH + 0x100;
    let ev_osd = b.sym("ev_osd_str");
    let mut m_ok = true;
    for (idx, want_s, want_w) in [(-1i32, "-3.0", 1u32), (19i32, "+3.0", 1u32), (9i32, "$0.0", 0u32)] {
        let p = m.call(ev_osd, &[idx as u32, warn_ptr])?;
        let s = read_cstr(&m.rd(p, 16));
        let w = m.u32(warn_ptr);
        if s != want_s || w != want_w {
            m_ok = false;
        }
    }
    r.check(m_ok, "ev_osd_str in Manual mode preserves stock +-3.0 overflow warning");

    // 7. End-to-end native AE solver (A mode, fixed ISO 100, BV 7.0): +-5.0 EV shifts Tv index by exact +-15 third-stops
    let mut ae = Machine::new(&b.img, 0);
    ae.stub_on(s.ae_sensor_ev100, |_| Some((7 << 16) as u32));
    ae.stub_on(s.hw_ae_target, |_| Some(0));
    ae.load_nv_defaults();
    ae.w8(s.flash_state, 1);
    ae.call(s.ae_enable_lv_meter, &[1, 1])?;
    let solve_tv_idx = |mach: &mut Machine, ev_idx: u32| -> Result<i32, String> {
        mach.w8(s.nv_cur, 3); // A mode
        mach.w8(s.nv_iso_step, 1); // 1/3 EV
        mach.w8(s.nv_iso, 2);      // fixed ISO 100
        mach.w8(s.nv_minshutter, 0);
        mach.call(s.ae_set_mode, &[2])?; // A mode
        mach.call(s.ae_set_iso_step, &[1])?;
        mach.call(s.ae_sync_iso, &[2])?;
        mach.call(s.ae_sync_av, &[])?;
        mach.call(s.ae_sync_tv, &[])?;
        mach.call(s.ae_sync_ev, &[ev_idx])?;
        mach.call(s.ae_solve_ui, &[])?;
        Ok(i32::from(mach.u16(s.ae_out_tv_idx)))
    };
    let tv0 = solve_tv_idx(&mut ae, 9)?;
    let tv_hi = solve_tv_idx(&mut ae, 24)?; // +5.0 EV -> 15 third-stops slower
    let tv_lo = solve_tv_idx(&mut ae, 25)?; // -5.0 EV -> 15 third-stops faster
    r.eq(
        (tv_hi - tv0, tv_lo - tv0),
        (-15, 15),
        format!("native AE solver (A mode, ISO 100, BV 7): Tv0={tv0}, +5EV={tv_hi}, -5EV={tv_lo}"),
    );

    Ok(())
}

fn check_updater_and_package(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let ver = b.pkg.version();
    let mut parts = ver.split('.');
    let maj: u8 = parts.next().unwrap_or("0").parse().map_err(|_| "bad major ver")?;
    let mi: u8 = parts.next().unwrap_or("0").parse().map_err(|_| "bad minor ver")?;
    r.eq(
        b.img.rd(s.version_imm, 4),
        &[0x22, maj, 0x23, mi][..],
        format!("'Current version' immediates = {maj}.{mi:02}"),
    );
    for va in s.updater_banners {
        let old = b.stock.cstr(va, 64);
        let new = b.img.cstr(va, 64);
        let slot = (old.len() + 4) & !3;
        let mut padded = new.as_bytes().to_vec();
        padded.resize(slot, 0);
        let ok = old.contains("Debug Write")
            && !new.is_empty()
            && new != old
            && b.img.rd(va, slot) == padded.as_slice()
            && b.img.rd(va + slot as u32, 4) == b.stock.rd(va + slot as u32, 4);
        r.check(ok, format!("updater banner {va:#x}: {old:?} -> {new:?}"));
    }

    let spkg = b.stock.pkg.as_ref().ok_or_else(|| format!("stock firmware must be a {} package", b.pkg.model.pkg_prefix()))?;
    r.eq(b.pkg_name.as_str(), &format!("{}{maj}{mi:02}.bin", b.pkg.model.pkg_prefix()), "package file name matches the version");
    let vs = b.pkg.versions();
    let ver_ok = vs[0] == vs[1] && vs[1] == vs[2] && ver.len() == 4 && ver.as_bytes()[1] == b'.';
    r.check(ver_ok, format!("header versions {vs:?}"));
    let date = b.pkg.date();
    r.check(date.len() == 8 && date.starts_with("20") && date.bytes().all(|c| c.is_ascii_digit()), format!("header date {date}"));
    r.eq(
        (b.pkg.raw.len(), b.pkg.flags(), b.pkg.c78_off()),
        (spkg.raw.len(), spkg.flags(), spkg.c78_off()),
        "size, stage flags, M6M segment offset = stock",
    );
    let diff_hdr: Vec<usize> = (0..0x80)
        .filter(|&i| !(0x10..0x20).contains(&i) && !(0x30..0x58).contains(&i) && b.pkg.raw[i] != spkg.raw[i])
        .collect();
    r.eq(diff_hdr, vec![], "header bytes outside version/date = stock");
    r.check(b.pkg.segment("bridge") == spkg.segment("bridge"), "bridge M6M segment is stock");
    let firm = fs::read(b.dir.join("Firm.bin")).map_err(|e| format!("read Firm.bin: {e}"))?;
    r.check(b.pkg.segment("m5") == firm.as_slice(), "M5 segment = Firm.bin");
    r.check(b.pkg.segment("m6m") == b.img.c78.as_slice(), format!("M6M segment = {}", b.pkg.model.m6m_filename()));
    Ok(())
}

fn check_rt(b: &Build, r: &mut Report) -> Result<(), String> {
    let mut m = Machine::new(&b.img, 0);
    let memset_fn = b.sym("memset");
    let aeabi_memset = b.sym("__aeabi_memset");
    let aeabi_memclr = b.sym("__aeabi_memclr");
    let memcpy_fn = b.sym("memcpy");
    let uidivmod = b.sym("__aeabi_uidivmod");

    // memset / __aeabi_memset / __aeabi_memclr across all 4 alignments & lengths 0..=131 with guard bytes
    let dst_base = SCRATCH + 0x100;
    let src_base = SCRATCH + 0x400;
    let mut ms_bad = Vec::new();
    for align in 0..4u32 {
        for n in 0..=131u32 {
            let d = dst_base + 16 + align;
            m.wr(dst_base, &[0xAAu8; 256]);
            let fill = ((n.wrapping_mul(37) ^ align.wrapping_mul(13)) & 0xFF) as u8;
            let (ret, _) = m.cpu.call(memset_fn, &[d, u32::from(fill), n], &[], STACK.1, 200_000)?;
            let got = m.rd(dst_base, 256);
            let mut exp = [0xAAu8; 256];
            exp[(16 + align) as usize..(16 + align + n) as usize].fill(fill);
            if ret != d || got != exp {
                ms_bad.push((align, n, ret != d));
                break;
            }
        }
    }
    m.wr(dst_base, &[0xCCu8; 128]);
    m.cpu.call(aeabi_memset, &[dst_base + 5, 73, 0x5A], &[], STACK.1, 200_000)?;
    let mut ae_exp = [0xCCu8; 128];
    ae_exp[5..78].fill(0x5A);
    let ae_set_ok = m.rd(dst_base, 128) == ae_exp;
    m.cpu.call(aeabi_memclr, &[dst_base + 7, 67], &[], STACK.1, 200_000)?;
    ae_exp[7..74].fill(0);
    let ae_clr_ok = m.rd(dst_base, 128) == ae_exp;
    r.check(ms_bad.is_empty() && ae_set_ok && ae_clr_ok, format!("rt.S memset/aeabi_memset/memclr all alignments x 0..=131 B (bad={ms_bad:?})"));

    // memcpy across all 16 (d%4, s%4) alignment pairs x lengths 0..=131 (aligned 32 B bursts + BE misaligned splice)
    let mut src_pat = [0u8; 256];
    for (i, b) in src_pat.iter_mut().enumerate() {
        *b = ((i as u32).wrapping_mul(73).wrapping_add(19) ^ (i as u32 >> 1)) as u8;
    }
    m.wr(src_base, &src_pat);
    let mut mc_bad = Vec::new();
    'outer: for da in 0..4u32 {
        for sa in 0..4u32 {
            for n in 0..=131u32 {
                let d = dst_base + 16 + da;
                let s = src_base + 16 + sa;
                m.wr(dst_base, &[0x55u8; 256]);
                let (ret, _) = m.cpu.call(memcpy_fn, &[d, s, n], &[], STACK.1, 200_000)?;
                let got = m.rd(dst_base, 256);
                let mut exp = [0x55u8; 256];
                exp[(16 + da) as usize..(16 + da + n) as usize]
                    .copy_from_slice(&src_pat[(16 + sa) as usize..(16 + sa + n) as usize]);
                if ret != d || got != exp {
                    mc_bad.push((da, sa, n, ret != d));
                    break 'outer;
                }
            }
        }
    }
    r.eq(mc_bad, vec![], "rt.S memcpy all 16 alignment pairs x 0..=131 B (aligned bursts & BE misaligned splice)");

    // __aeabi_uidivmod: zero, small, equal, powers of 2, full 32-bit extremes, and 500 PRNG pairs
    let mut cases: Vec<(u32, u32)> = vec![
        (0, 1), (0, 0xFFFF_FFFF), (1, 1), (1, 2), (7, 3), (3, 7),
        (0xFFFF_FFFF, 1), (0xFFFF_FFFF, 2), (0xFFFF_FFFF, 3), (0xFFFF_FFFF, 0x7FFF_FFFF),
        (0xFFFF_FFFF, 0x8000_0000), (0xFFFF_FFFF, 0xFFFF_FFFF), (0x8000_0000, 3), (0x8000_0000, 0x8000_0000),
    ];
    for sh in 0..32u32 {
        cases.push((0xFFFF_FFFF, 1u32 << sh));
        cases.push((1u32 << sh, 1));
        cases.push(((1u32 << sh).wrapping_sub(1), (1u32 << sh).max(1)));
    }
    let mut rng = 0x1234_5678u32;
    for _ in 0..500 {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let n = rng;
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let shift = (rng >> 27) & 31;
        let d = (rng >> shift).max(1);
        cases.push((n, d));
    }
    let mut div_bad = Vec::new();
    for (n, d) in cases {
        let (q, _) = m.cpu.call(uidivmod, &[n, d], &[], STACK.1, 20_000)?;
        let rem = m.cpu.r[1];
        if q != n / d || rem != n % d {
            div_bad.push((n, d, q, rem));
            break;
        }
    }
    let (q0, _) = m.cpu.call(uidivmod, &[12345, 0], &[], STACK.1, 20_000)?;
    r.check(div_bad.is_empty() && q0 == 0, format!("rt.S __aeabi_uidivmod: extremes, all shifts, 500 PRNG pairs & div-by-0 (bad={div_bad:?})"));

    // shift_plane_right across alignments, aligned/misaligned dx, and w=0 with guarded rows
    let spr_fn = b.sym("shift_plane_right");
    let mut spr_bad = Vec::new();
    'spr: for align in 0..4u32 {
        for w in [0u32, 1, 7, 8, 15, 16, 23, 33] {
            for dx in [0u32, 1, 3, 4, 6, 17] {
                let stride = 80u32;
                let h = 3u32;
                let mut buf = vec![0xEEu8; (stride * (h + 2)) as usize];
                for y in 0..h {
                    let row = ((y + 1) * stride + align) as usize;
                    for x in 0..w as usize {
                        buf[row + x] = ((y * 53 + x as u32 * 7 + align + 1) & 0xFF) as u8;
                    }
                }
                let mut exp = buf.clone();
                if dx > 0 {
                    for y in 0..h {
                        let row = ((y + 1) * stride + align) as usize;
                        exp.copy_within(row..row + w as usize, row + dx as usize);
                        exp[row..row + dx as usize].fill(0x80);
                    }
                }
                m.wr(dst_base, &buf);
                m.cpu.call(spr_fn, &[dst_base + stride + align, stride, w, h], &[dx, 0xDEAD_0080], STACK.1, 200_000)?;
                if m.rd(dst_base, buf.len()) != exp {
                    spr_bad.push((align, w, dx));
                    break 'spr;
                }
            }
        }
    }
    r.eq(spr_bad, vec![], "rt.S shift_plane_right: all alignments x widths x dx with guarded rows");

    // fill_argb across odd/even x, edge widths 0..=107, and dirty high halfword on stack arg
    let fill_fn = b.sym("fill_argb");
    let mut fa_bad = Vec::new();
    'fa: for (x, w, h) in [
        (0u32, 0u32, 2u32), (1, 1, 3), (0, 2, 2), (1, 2, 2),
        (0, 15, 2), (1, 15, 2), (0, 16, 2), (1, 16, 2),
        (0, 17, 2), (1, 17, 2), (0, 32, 2), (533, 107, 3), (10, 18, 0),
    ] {
        let rows = 5usize;
        let sentinel = [0xAAu8, 0x55];
        let mut init = Vec::with_capacity(rows * 640 * 2);
        for _ in 0..rows * 640 {
            init.extend_from_slice(&sentinel);
        }
        m.wr(stock::ARGB_FB, &init);
        let px = 0xF123u16;
        m.cpu.call(fill_fn, &[x, 1, w, h], &[0xDEAD_0000 | u32::from(px)], STACK.1, 200_000)?;
        let mut exp = init;
        for dy in 0..h as usize {
            for dx in 0..w as usize {
                let off = ((1 + dy) * 640 + x as usize + dx) * 2;
                exp[off..off + 2].copy_from_slice(&px.to_be_bytes());
            }
        }
        if m.rd(stock::ARGB_FB, exp.len()) != exp {
            fa_bad.push((x, w, h));
            break 'fa;
        }
    }
    r.eq(fa_bad, vec![], "hud_arm.S fill_argb: odd/even x x widths 0..=107 with dirty stack high halfword");
    Ok(())
}


fn check_wave3_long_exp_and_bw_filter(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let m_key0 = s.key0_word;

    let has_bw_filter = b.syms.contains_key("iq_set_bw_filter");
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let lv_ref_cnt = Rc::new(std::cell::Cell::new(0u32));
    {
        let c = Rc::clone(&lv_ref_cnt);
        m.stub_on(b.sym("stock_lv_refresh"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    let nor_buf = 0xA092_0000u32;
    let nv_dst = 0xA092_1000u32;
    let flushed_iq = Rc::new(std::cell::Cell::new(0u32));
    {
        let fi = Rc::clone(&flushed_iq);
        m.stub_on(b.sym("stock_nor_write"), move |cpu| {
            let (off, n, buf) = (cpu.r[0], cpu.r[1], cpu.r[2]);
            if off <= 0x58C && off + n >= 0x590 {
                fi.set(cpu.r32(buf + (0x58C - off)));
            }
            Some(0)
        });
    }
    let cc_lv: [i16; 9] = [210, -45, -18, -32, 195, -24, -14, -52, 224];
    let got_mat = Rc::new(RefCell::new(None::<[i16; 9]>));
    let hit_stock_lv = Rc::new(std::cell::Cell::new(0u32));
    {
        let gm = Rc::clone(&got_mat);
        m.stub_on(b.sym("stock_b2y_set_mat"), move |cpu| {
            let p = cpu.r[0];
            let mut row = [0i16; 9];
            for (k, slot) in row.iter_mut().enumerate() {
                let raw = cpu.r16(p + (k as u32) * 2);
                *slot = ((raw << 4) as i16) >> 4;
            }
            *gm.borrow_mut() = Some(row);
            Some(0)
        });
    }
    {
        let hs = Rc::clone(&hit_stock_lv);
        m.stub_on(b.sym("stock_lv_cmcm"), move |_| { hs.set(hs.get() + 1); Some(0) });
    }
    m.stub_on(b.sym("stock_lv_mono"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_mono"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_mcas"), |_| Some(0));
    m.stub_on(b.sym("stock_b2y_set_gamma"), |_| Some(0));
    m.stub_on(b.sym("stock_get_lv_ccn"), move |cpu| {
        let p = cpu.r[0];
        for (k, &v) in cc_lv.iter().enumerate() {
            cpu.w16(p + 10 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        Some(0)
    });

    m.wr(nor_buf, &[0u8; 0x600]);
    m.w32(nor_buf + 0x400, 0x4334_4335);
    m.w32(nor_buf + 0x400 + 0x11C, 0x4658_3036);
    m.w32(nor_buf + 0x400 + 0x174, 0x5153_3034);
    m.w32(nor_buf + 0x400 + 0x188, 0x4951_3031);
    m.w32(nor_buf + 0x400 + 0x18C, 0xD980_00C0);
    m.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    m.call(b.sym("nv_flush_write"), &[0x08, 0x100, nv_dst])?;
    let exp_bw = if has_bw_filter { 5 } else { 0 };
    r.eq(
        (
            m.call(b.sym("iq_get_bw_filter"), &[])?,
            m.call(b.sym("iq_get_pocket_lock"), &[])?,
            flushed_iq.get(),
        ),
        (exp_bw, 1, 0xD980_00C0),
        "iq_sanitize preserves bit 31 (Pocket Lock); iq_get_bw_filter respects :bw-filters build flag",
    );

    let meta_base = 0xA093_2000u32;
    let cmd_va = 0xA093_4000u32;
    let cs_slot_va = 0xA093_4100u32;
    m.wr(meta_base, &[0u8; 0x1000]);
    m.w16(meta_base + 0xF60 - 0x64, 100);
    m.call(b.sym("lv_mark_ready"), &[])?;
    let exp_top: [i16; 9] = [0, 0, 128, 0, 0, 128, 0, 0, 128];

    if has_bw_filter {
        let mut flt_bad = Vec::new();
        for v in 0u32..=6 {
            m.call(b.sym("iq_set_bw_filter"), &[v])?;
            let got = m.call(b.sym("iq_get_bw_filter"), &[])?;
            let w = m.call(b.sym("iq_pipe_word"), &[])?;
            if got != v || (w & !0x3FF) != 0 {
                flt_bad.push((v, got, w));
            }
        }
        m.call(b.sym("iq_set_bw_filter"), &[7])?;
        let flt_c7 = m.call(b.sym("iq_get_bw_filter"), &[])?;
        m.call(b.sym("iq_set_bw_filter"), &[8])?;
        let flt_c8 = m.call(b.sym("iq_get_bw_filter"), &[])?;
        r.eq(
            (flt_bad, flt_c7, flt_c8, lv_ref_cnt.get()),
            (vec![], 0, 0, 9),
            "iq_bw_filter (0..=6 + clamp >6) round-trips and refreshes LV",
        );

        m.call(b.sym("iq_set_bw_filter"), &[3])?;
        let mut ipc_bad = Vec::new();
        let mut mode_cases: Vec<(u32, u32)> = (1u32..=8).map(|cm| (cm, if cm <= 2 { 3 } else { 0 })).collect();
        for f in &b.catalog.films {
            mode_cases.push((f.cm, if f.mono != 0 { 3 } else { 0 }));
        }
        for (cm, exp_flt) in mode_cases {
            m.wr(cmd_va, &[0u8; 0x40]);
            m.w32(cs_slot_va, 0);
            m.w8(meta_base + 0xF60 + 0x1E, cm as u8);
            m.call(b.sym("ipc_pack"), &[cmd_va, meta_base + 0xF60, cs_slot_va])?;
            let iq = u32::from(m.u8(cmd_va + 0x31)) | (u32::from(m.u8(cmd_va + 0x32)) << 8);
            let got_flt = (iq >> 12) & 7;
            if got_flt != exp_flt {
                ipc_bad.push((cm, got_flt, exp_flt));
            }
        }
        r.eq(ipc_bad, vec![], "ipc_pack emits bw_flt in cmd[0x31..0x32][14:12] strictly for all mono modes");

        let flt_r25 = [901i32, 143, -20];
        let mut exp_lv = [0i16; 9];
        for i in 0..3 {
            for j in 0..3 {
                let s = flt_r25[0] * i32::from(cc_lv[j])
                    + flt_r25[1] * i32::from(cc_lv[3 + j])
                    + flt_r25[2] * i32::from(cc_lv[6 + j]);
                exp_lv[i * 3 + j] = ((s + 512) >> 10).clamp(-2047, 2047) as i16;
            }
        }
        let mono_film_cm = b.catalog.films.iter().find(|f| f.mono != 0).expect("mono film").cm;
        let mut lv_bad = Vec::new();
        for cm in [1u32, 2, mono_film_cm] {
            *got_mat.borrow_mut() = None;
            hit_stock_lv.set(0);
            m.call(b.sym("lv_cmcm_hook"), &[1, cm])?;
            if *got_mat.borrow() != Some(exp_lv) || hit_stock_lv.get() != 0 {
                lv_bad.push((cm, *got_mat.borrow(), hit_stock_lv.get()));
            }
        }
        *got_mat.borrow_mut() = None;
        hit_stock_lv.set(0);
        m.call(b.sym("lv_cmcm_hook"), &[1, 3])?;
        r.eq(
            (lv_bad, hit_stock_lv.get(), got_mat.borrow().is_none()),
            (vec![], 1, true),
            "live view lv_cmcm_hook applies bit-exact bw_flt @ cc on mono modes and leaves color modes stock",
        );

        m.call(b.sym("iq_set_bw_filter"), &[6])?;
        let mut lv_top_bad = Vec::new();
        for cm in [1u32, 2, mono_film_cm] {
            *got_mat.borrow_mut() = None;
            hit_stock_lv.set(0);
            m.call(b.sym("lv_cmcm_hook"), &[1, cm])?;
            if *got_mat.borrow() != Some(exp_top) || hit_stock_lv.get() != 0 {
                lv_top_bad.push((cm, *got_mat.borrow(), hit_stock_lv.get()));
            }
        }
        *got_mat.borrow_mut() = None;
        hit_stock_lv.set(0);
        m.call(b.sym("lv_cmcm_hook"), &[1, 3])?;
        r.eq(
            (lv_top_bad, hit_stock_lv.get(), got_mat.borrow().is_none()),
            (vec![], 1, true),
            "live view lv_cmcm_hook emits direct Q7 [0, 0, 128] for Blue (Top) on mono modes and leaves color modes stock",
        );
        m.call(b.sym("iq_set_bw_filter"), &[0])?;
    } else {
        let mut ipc_bad = Vec::new();
        for cm in [1u32, 2, 3] {
            m.wr(cmd_va, &[0u8; 0x40]);
            m.w32(cs_slot_va, 0);
            m.w8(meta_base + 0xF60 + 0x1E, cm as u8);
            m.call(b.sym("ipc_pack"), &[cmd_va, meta_base + 0xF60, cs_slot_va])?;
            let iq = u32::from(m.u8(cmd_va + 0x31)) | (u32::from(m.u8(cmd_va + 0x32)) << 8);
            if ((iq >> 12) & 7) != 0 {
                ipc_bad.push((cm, (iq >> 12) & 7));
            }
        }
        r.eq(ipc_bad, vec![], "ipc_pack emits bw_flt=0 when :bw-filters is disabled");
    }

    // BTOP standalone Color Mode (packed 233) emits direct Q7 [0, 0, 128] even when bw_flt == 0
    if let Some(btop) = b.catalog.films.iter().find(|f| f.packed == 233) {
        *got_mat.borrow_mut() = None;
        hit_stock_lv.set(0);
        m.call(b.sym("lv_cmcm_hook"), &[1, btop.cm])?;
        r.eq(
            (*got_mat.borrow(), hit_stock_lv.get()),
            (Some(exp_top), 0),
            "BTOP color mode (packed 233) emits direct Q7 [0, 0, 128] in LV with bw_flt=0",
        );
    }

    // 2. wave 3a: long-exposure >60s timeout fix, lock-free countdown hud, [OK] early-close & race guard
    let mut lm = Machine::new(&b.img, 0);
    lm.load_nv_defaults();
    let now_ms = Rc::new(std::cell::Cell::new(1000u64));
    let psave_in = Rc::new(std::cell::Cell::new(0u32));
    let psave_rel = Rc::new(std::cell::Cell::new(0u32));
    let stock_wait_cnt = Rc::new(std::cell::Cell::new(0u32));
    let wake_cnt = Rc::new(std::cell::Cell::new(0u32));
    let alarm_stop_id = Rc::new(std::cell::Cell::new(0xFFFFu32));
    let dly_ms = Rc::new(std::cell::Cell::new(0u32));
    let tmr_stop_ch = Rc::new(std::cell::Cell::new(0xFFFFu32));
    let close_cnt = Rc::new(std::cell::Cell::new(0u32));
    let pol_rc = Rc::new(std::cell::Cell::new(-50i32));
    let hud_saw_amber = Rc::new(std::cell::Cell::new(false));
    let hud_saw_cyan = Rc::new(std::cell::Cell::new(false));
    let alarm_fire_ms = Rc::new(std::cell::Cell::new(u64::MAX));
    let ok_press_ms = Rc::new(std::cell::Cell::new(u64::MAX));

    {
        let t = Rc::clone(&now_ms);
        lm.stub_on(b.sym("stock_get_tim"), move |cpu| {
            let v = t.get();
            cpu.w32(cpu.r[0], (v >> 32) as u32);
            cpu.w32(cpu.r[0] + 4, v as u32);
            Some(0)
        });
    }
    {
        let p = Rc::clone(&psave_in);
        lm.stub_on(b.sym("stock_psave_inhibit"), move |cpu| { p.set(cpu.r[0]); Some(0) });
    }
    {
        let p = Rc::clone(&psave_rel);
        lm.stub_on(b.sym("stock_psave_release"), move |cpu| { p.set(cpu.r[0]); Some(0) });
    }
    lm.stub_on(b.sym("stock_imager_pwr_start"), |_| Some(1));
    {
        let c = Rc::clone(&stock_wait_cnt);
        lm.stub_on(b.sym("stock_imager_pwr_wait"), move |_| { c.set(c.get() + 1); Some(0) });
    }
    {
        let c = Rc::clone(&wake_cnt);
        lm.stub_on(b.sym("stock_imager_pwr_wake"), move |_| { c.set(c.get() + 1); Some(0) });
    }
    {
        let a = Rc::clone(&alarm_stop_id);
        lm.stub_on(b.sym("stock_alarm_stop"), move |cpu| { a.set(cpu.r[0]); Some(0) });
    }
    {
        let d = Rc::clone(&dly_ms);
        lm.stub_on(b.sym("stock_dly_tsk"), move |cpu| { d.set(cpu.r[0]); Some(0) });
    }
    {
        let tc = Rc::clone(&tmr_stop_ch);
        lm.stub_on(b.sym("stock_tmr32_stop"), move |cpu| { tc.set(cpu.r[0]); Some(0) });
    }
    {
        let cc = Rc::clone(&close_cnt);
        lm.stub_on(b.sym("stock_shutter_close_isr"), move |_| { cc.set(cc.get() + 1); Some(0) });
    }
    {
        let pr = Rc::clone(&pol_rc);
        lm.stub_on(b.sym("stock_pol_flg"), move |cpu| {
            let rc = pr.get();
            if rc == 0 { cpu.w32(cpu.r[3], 0x1000); }
            Some(rc as u32)
        });
    }
    let flush_oob = Rc::new(std::cell::Cell::new(false));
    {
        let fo = Rc::clone(&flush_oob);
        lm.stub_on(b.sym("stock_flush_rect"), move |cpu| {
            if cpu.r[3] > 424 { fo.set(true); }
            Some(0)
        });
    }
    {
        let sa = Rc::clone(&hud_saw_amber);
        let sc = Rc::clone(&hud_saw_cyan);
        lm.stub_on(b.sym("stock_argb_commit"), move |cpu| {
            for y in 368u32..408 {
                for x in (120u32..520).step_by(4) {
                    let px = cpu.r16(stock::ARGB_FB + (y * 640 + x) * 2);
                    if px == 0xFA3F { sa.set(true); }
                    if px == 0x5BFF { sc.set(true); }
                }
            }
            Some(0)
        });
    }
    {
        let t = Rc::clone(&now_ms);
        let af = Rc::clone(&alarm_fire_ms);
        let op = Rc::clone(&ok_press_ms);
        lm.stub_on(b.sym("stock_timer_start"), move |cpu| {
            let next = t.get() + 500;
            t.set(next);
            if next >= op.get() {
                cpu.w32(m_key0, 1u32 << 30);
            }
            if next >= af.get() {
                cpu.w32(cpu.r[3], 0x02);
                return Some(0);
            }
            Some((-50i32) as u32)
        });
    }

    // 2a. Short exposure (500 ms = 0x48F42400): delegates to stock_imager_pwr_wait
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x48F4_2400])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(
        (stock_wait_cnt.get(), psave_in.get(), hud_saw_amber.get()),
        (1, 0, false),
        "wave 3a: short exposure (<2s) takes zero-overhead stock_imager_pwr_wait path",
    );

    // 2b. 90s long exposure (0x4CABB980) completing past stock's 60s timeout
    now_ms.set(10_000);
    alarm_fire_ms.set(10_000 + 89_500);
    ok_press_ms.set(u64::MAX);
    psave_in.set(0);
    psave_rel.set(0);
    wake_cnt.set(0);
    alarm_stop_id.set(0xFFFF);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4CAB_B980])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    let pill_clean = (368u32..408).all(|y| (120u32..520).step_by(2).all(|x| lm.u16(stock::ARGB_FB + (y * 640 + x) * 2) == 0));
    r.eq(
        (now_ms.get() >= 10_000 + 89_500, psave_in.get(), psave_rel.get(), hud_saw_amber.get(), pill_clean, !flush_oob.get(), wake_cnt.get(), alarm_stop_id.get()),
        (true, 0x2000_0000, 0x2000_0000, true, true, true, 1, 6),
        "wave 3a: 90s light exposure survives past 60s stock timeout, draws & clears amber HUD, wakes F20",
    );

    // 2c. [OK] early-close at 12.5s during 300s (0x4D8F0D18) exposure
    let meta = 0xA093_6000u32;
    lm.wr(meta, &[0u8; 0x1000]);
    lm.w8(meta + 0xF77, 0xAB);
    lm.call(b.sym("iq_set_long_exp"), &[7])?;
    lm.stub_on(b.sym("stock_get_expo_mode"), |_| Some(2));
    lm.stub_on(b.sym("stock_get_expo_sub"), |_| Some(1));
    lm.call(b.sym("exif_tv_rat_hook"), &[0x00, meta + 0xF70])?;
    now_ms.set(200_000);
    alarm_fire_ms.set(u64::MAX);
    ok_press_ms.set(200_000 + 12_500);
    wake_cnt.set(0);
    alarm_stop_id.set(0xFFFF);
    dly_ms.set(0);
    tmr_stop_ch.set(0xFFFF);
    close_cnt.set(0);
    pol_rc.set(-50);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4D8F_0D18])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    let f70_num = lm.u16(meta + 0xF70);
    let f70_den = lm.u32(meta + 0xF74) >> 8;
    let f70_lo = lm.u8(meta + 0xF77);
    let f48_w0 = lm.u32(meta + 0xF48);
    let f48_w4 = lm.u32(meta + 0xF4C);
    let m48_us = lm.u32(meta + 0x48);
    r.eq(
        (alarm_stop_id.get(), wake_cnt.get(), dly_ms.get(), tmr_stop_ch.get(), close_cnt.get()),
        (6, 1, 50, 1, 1),
        "wave 3a: [OK] early-close stops alarm 6, wakes F20 (50ms), stops tmr32 ch 1, triggers shutter close",
    );
    r.eq(
        (f70_num, f70_den, f70_lo, f48_w0 == lm.u32(meta + 0xF70), f48_w4 == lm.u32(meta + 0xF74), m48_us),
        (125, 10, 0xAB, true, true, 12_500_000),
        "wave 3a: [OK] early-close patches meta +0xF70, +0xF48, and +0x48 to exact actual exposure",
    );

    // 2d. Race guard: FLG 0x40 bit 0x1000 already set -> skip double shutter_close_isr
    now_ms.set(400_000);
    ok_press_ms.set(400_000 + 2_000);
    close_cnt.set(0);
    pol_rc.set(0);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_light"), &[0x4D8F_0D18])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(close_cnt.get(), 0, "wave 3a: [OK] early-close skips shutter_close_isr if FLG 0x40 bit 0x1000 already set");

    // 2e. Dark-frame NR draws cool cyan HUD and ignores [OK] early-close
    now_ms.set(600_000);
    alarm_fire_ms.set(600_000 + 5_000);
    ok_press_ms.set(600_000 + 1_000);
    close_cnt.set(0);
    pol_rc.set(-50);
    hud_saw_cyan.set(false);
    lm.w32(m_key0, 0);
    lm.call(b.sym("long_exp_pwr_start_dark"), &[0x4A98_9680])?;
    lm.call(b.sym("long_exp_pwr_wait"), &[])?;
    r.eq(
        (hud_saw_cyan.get(), close_cnt.get(), now_ms.get() >= 605_000),
        (true, 0, true),
        "wave 3a: dark-frame NR draws cyan countdown HUD and ignores [OK]",
    );
    Ok(())
}
fn check_ael_screenshot(b: &Build, r: &mut Report) -> Result<(), String> {
    use crate::arm9::HookAction;
    #[derive(Default)]
    struct IoLog {
        create_rc: i32,
        write_fail_at: Option<usize>,
        created: Vec<(String, u32)>,
        writes: Vec<(i32, u32, u32)>,
        closed: Vec<i32>,
    }
    let s = b.img.stock();

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let io = Rc::new(RefCell::new(IoLog { create_rc: 7, ..IoLog::default() }));

    m.cpu.add_hook(s.rtc_get, |cpu| {
        let p = cpu.r[0];
        cpu.w16(p, 2026);
        cpu.w8(p + 2, 11);
        cpu.w8(p + 3, 29);
        cpu.w8(p + 4, 14);
        cpu.w8(p + 5, 5);
        cpu.w8(p + 6, 9);
        cpu.w8(p + 7, 0);
        HookAction::Return(Some(0))
    });
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_create, move |cpu| {
            let mut s = Vec::new();
            let mut a = cpu.r[0];
            while s.len() < 64 {
                let c = cpu.r8(a);
                if c == 0 {
                    break;
                }
                s.push(c);
                a += 1;
            }
            let path = String::from_utf8_lossy(&s).into_owned();
            let mut st = io.borrow_mut();
            st.created.push((path, cpu.r[1]));
            HookAction::Return(Some(st.create_rc as u32))
        });
    }
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_write, move |cpu| {
            let mut st = io.borrow_mut();
            let idx = st.writes.len();
            st.writes.push((cpu.r[0] as i32, cpu.r[1], cpu.r[2]));
            if st.write_fail_at == Some(idx) {
                HookAction::Return(Some(-1i32 as u32))
            } else {
                cpu.w32(cpu.r[3], cpu.r[2]);
                HookAction::Return(Some(0))
            }
        });
    }
    {
        let io = Rc::clone(&io);
        m.cpu.add_hook(s.mdf_close, move |cpu| {
            io.borrow_mut().closed.push(cpu.r[0] as i32);
            HookAction::Return(Some(0))
        });
    }

    // Active screen = 0x10 (non-LV menu); stub its handler so Off test returns cleanly
    m.w8(s.screen_stack, 0x10);
    let h10 = m.u32(s.screen_stack + 8 + 0x10 * 4);
    m.cpu.add_hook(h10, |_| HookAction::Return(Some(0)));

    // 1. Setting Off (0): pressing AEL (event=5, key=8) must not touch SD
    m.w8(s.ael_en, 0);
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    r.check(
        io.borrow().created.is_empty() && io.borrow().writes.is_empty(),
        "AEL screenshot Off: pressing AEL key performs no SD I/O",
    );

    // 2. Setting On (1): pressing AEL saves I:\2026-11-29_14_05_09.bmp (BMP hdr + active OSD FB) and closes fd
    let exp_fb = m.call(s.osd_fb | 1, &[])?;
    m.w8(s.ael_en, 1);
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.eq(
            st.created.as_slice(),
            &[("I:\\2026-11-29_14_05_09.bmp".to_owned(), 0u32)],
            "AEL screenshot On: creates SD-rooted BMP path with RTC timestamp",
        );
        r.eq(
            st.writes.as_slice(),
            &[(7, s.bmp_hdr, 0x436), (7, exp_fb, 0x4B000)],
            "AEL screenshot On: writes 1078 B BMP header + 307200 B active OSD buffer",
        );
        r.eq(st.closed.as_slice(), &[7], "AEL screenshot On: closes fd after write");
    }

    // 3. Header write failure: skips FB write AND still closes fd (no leak)
    {
        let mut st = io.borrow_mut();
        st.created.clear();
        st.writes.clear();
        st.closed.clear();
        st.write_fail_at = Some(0);
    }
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.check(
            st.writes.len() == 1 && st.closed == [7],
            "AEL screenshot header write failure: skips FB write and closes fd",
        );
    }

    // 4. Create failure (e.g. no card / write-protect): skips write and close
    {
        let mut st = io.borrow_mut();
        st.created.clear();
        st.writes.clear();
        st.closed.clear();
        st.create_rc = -30;
        st.write_fail_at = None;
    }
    m.call(s.disp_dispatcher | 1, &[5, 8])?;
    {
        let st = io.borrow();
        r.check(
            st.created.len() == 1 && st.writes.is_empty() && st.closed.is_empty(),
            "AEL screenshot create failure (-30): bails cleanly with no write/close",
        );
    }
    Ok(())
}

fn check_qs_autohide(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let qkey = b.sym("qs_key_hook");
    let qclose = b.sym("qs_close_hook");
    let qopen = b.sym("qs_draw_open");
    let qdraw = b.sym("qs_draw_hook");
    let hud_prev = b.sym("hud_qs_preview");
    let hud_clr = b.sym("hud_qs_clear");
    let qs1_up = s.nv_block + 0x108;
    let grid_qs = 0x200 | s.menu_grid;

    r.check(
        b.img.bl_target(s.qs_key_hook) == Some(qkey)
            && b.img.bl_target(s.qs_close_hook) == Some(qclose)
            && b.img.bl_target(s.qs_draw_open) == Some(qopen)
            && b.img.bl_target(s.qs_draw_hook) == Some(qdraw),
        format!(
            "QS auto-hide hooks wired at {:#X}/{:#X}/{:#X}/{:#X}",
            s.qs_key_hook, s.qs_close_hook, s.qs_draw_open, s.qs_draw_hook
        ),
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let st = Rc::new(RefCell::new((0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32))); // (osd_clr, full_draw, bottom_draw, blit, rect, close_sub, bar_bg)
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_osd_clear"), move |_| { st.borrow_mut().0 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_qs_draw"), move |_| { st.borrow_mut().1 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_qs_draw_bottom"), move |_| { st.borrow_mut().2 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_osd_blit"), move |_| { st.borrow_mut().3 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_osd_rect"), move |_| { st.borrow_mut().4 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_qs_close_sub"), move |_| { st.borrow_mut().5 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_qs_draw_bar_bg"), move |_| { st.borrow_mut().6 += 1; None }); }
    m.stub_on(b.sym("stock_text"), |_| Some(0));
    m.stub_on(b.sym("stock_menu_refresh_flags"), |_| None);
    m.stub_on(b.sym("stock_qs_key_handler"), |_| None);
    m.stub_on(b.sym("stock_get_menu_table"), |_| Some(0));
    m.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x1A));
    m.stub_on(b.sym("stock_lv_active"), |_| Some(1));
    m.stub_on(b.sym("stock_accel_x"), |_| Some(0));
    m.stub_on(b.sym("stock_accel_y"), |_| Some(64));

    // QS1 UP slot menu id lives at NV_BLOCK + 0x108 (QS_STATE page=0, slot=0)
    m.w16(s.qs_state + 4, 0);
    m.w16(s.qs_state + 8, 0);

    // 1. Open on a preview item (Color Mode 0x09) keeps full overview until D-pad/dial input
    m.w32(qs1_up, 0x09);
    m.call(qopen, &[])?;
    r.eq(st.borrow().1, 1, "qs_draw_open shows full overview even when remembered slot is Color Mode");

    // 2. D-pad / dial clears overview: every preview item auto-hides, non-preview restores full draw
    let mut preview_ok = true;
    for id in [0x06u32, 0x09, 0x0A, 0x0B, 0x0C, grid_qs, 0x320, 0x32B] {
        m.w32(qs1_up, id);
        m.call(qopen, &[])?; // start from overview so hkey transition triggers initial clear + dpad bar
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qkey, &[0x40])?; // DialRight -> clears overview
        m.call(qdraw, &[])?;
        let c = *st.borrow();
        let bar_ok = if id == 0x32B { c.2 == 0 && c.6 == 1 } else { c.2 == 1 && c.6 == 0 };
        let rect_ok = if id == 0x32B { c.4 == 20 } else { c.4 == 9 }; // borderless right-edge guide: 1 accent bar + 8 mini-cross (+ 11 slider ticks)
        preview_ok &= c.0 == 1 && c.1 == 0 && bar_ok && c.3 >= 4 && rect_ok;
    }
    r.check(preview_ok, "qs_draw_hook auto-hides all 8 live-preview items with borderless right-edge guide");

    // 2b. repeated dial turns on the same (bank, slot) skip stock_osd_clear & qs_draw_dpad_bar
    let mut dial_skip_ok = true;
    for id in [0x09u32, 0x32B] {
        m.w32(qs1_up, id);
        m.call(qopen, &[])?;
        m.call(qkey, &[0x40])?;
        m.call(qdraw, &[])?; // initial hide: clears OSD + draws dpad bar
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qkey, &[0x40])?; // second dial click on same (bank, slot)
        m.call(qdraw, &[])?;
        let c = *st.borrow();
        let bar_ok = if id == 0x32B { c.2 == 0 && c.6 == 1 } else { c.2 == 1 && c.6 == 0 };
        let rect_ok = if id == 0x32B { c.4 == 19 } else { c.4 == 8 }; // no right-edge accent bar redraw
        dial_skip_ok &= c.0 == 0 && c.1 == 0 && bar_ok && rect_ok;
    }
    r.check(dial_skip_ok, "qs_draw_hook subsequent dial turns skip full OSD clear & dpad bar (bottom strip only)");

    let mut non_preview_ok = true;
    for id in [0x01u32, 0x03, 0x04, 0x07, 0x08, 0x321, 0x325, 0x32A] {
        m.w32(qs1_up, id);
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qdraw, &[])?;
        let c = *st.borrow();
        non_preview_ok &= c.1 == 1 && c.2 == 0;
    }
    r.check(non_preview_ok, "qs_draw_hook keeps full QS menu for non-preview items");

    // 3. QS page toggle (key 9) cycles all 4 banks (QS1 -> QS2 -> QS3 -> QS4 -> QS1) and restores overview
    m.w32(qs1_up, 0x09);
    let mut flip_ok = true;
    for _ in 0..4 {
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qkey, &[9])?;
        m.call(qdraw, &[])?;
        flip_ok &= st.borrow().1 == 1 && st.borrow().2 == 0;
    }
    r.check(flip_ok, "QS key (9) cycles QS1 -> QS2 -> QS3 -> QS4 -> QS1 and restores full overview");

    // 3b. Verify 4-bank slot lookup (QS3 & QS4 defaults) on an unstubbed machine with real stock_get_menu_table
    {
        let mut m4 = Machine::new(&b.img, 0);
        m4.load_nv_defaults();
        let qs_rows_fn = b.sym("qs_slot_rows_hook");
        let qs_ext_set = b.sym("qs_ext_set");
        let qs_ext_get = b.sym("qs_ext_get");
        let qs3_up = m4.call(qs_rows_fn, &[2, 0])?;
        let qs3_right = m4.call(qs_rows_fn, &[2, 2])?;
        let qs4_up = m4.call(qs_rows_fn, &[3, 0])?;
        let qs4_down = m4.call(qs_rows_fn, &[3, 3])?;
        r.check(
            qs3_up != 0 && qs3_right != 0 && qs4_up != 0 && qs4_down != 0
                && m4.call(qs_ext_get, &[3])? == 0x32B
                && m4.call(qs_ext_get, &[2])? == grid_qs
                && m4.call(qs_ext_get, &[7])? == 0x326
                && m4.call(qs_ext_get, &[4])? == 0x32A,
            "QS3 & QS4 defaults resolve valid menu tables via qs_slot_rows_hook",
        );
        m4.call(qs_ext_set, &[0, 0x0009])?;
        r.eq(m4.call(qs_ext_get, &[0])?, 0x0009, "qs_ext_set/qs_ext_get updates QS3/QS4 slot assignments");
    }

    // 4. hud_qs_preview renders stock grids (1..6) and custom masks (8) in ARGB_FB; qs_close_hook clears ARGB_FB
    let px = |m: &Machine, x: usize, y: usize| m.u16(stock::ARGB_FB + ((y * 640 + x) * 2) as u32);
    m.w8(s.nv_grid, 1); // W4: x=318, y=212, 4px white (0xFFF8)
    m.call(hud_prev, &[])?;
    r.check(px(&m, 10, 212) == 0xFFF8 && px(&m, 318, 10) == 0xFFF8 && px(&m, 10, 10) == 0, "hud_qs_preview renders stock W4 grid into ARGB_FB");

    m.w8(s.nv_grid, 2); // B4: 2px white + 2px dark shadow
    m.call(hud_prev, &[])?;
    r.check(px(&m, 10, 212) == 0xFFF8 && px(&m, 10, 214) == 0x0008, "hud_qs_preview renders stock B4 shadow grid into ARGB_FB");

    m.w8(s.nv_grid, 8); // 21:9 aspect mask
    m.w32(qs1_up, grid_qs);
    *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
    m.call(qkey, &[2])?;
    m.call(qdraw, &[])?;
    r.eq((st.borrow().1, st.borrow().2), (1, 0), "D-pad (key 2) keeps full QS overview");
    m.call(qkey, &[0x40])?;
    m.call(qdraw, &[])?;
    r.check(px(&m, 10, 10) == 10 && px(&m, 10, 74) == 0xFFFC, format!("qs_draw_hook on Grid ({grid_qs:#X}) renders 21:9 mask in ARGB_FB"));

    m.call(qclose, &[0])?;
    r.check(
        st.borrow().5 == 1 && m.rd(stock::ARGB_FB, 640 * 424 * 2).iter().all(|&byte| byte == 0),
        "qs_close_hook clears ARGB_FB and delegates to stock_qs_close_sub",
    );

    m.w16(stock::ARGB_FB, 0xFFFF);
    m.call(hud_clr, &[])?;
    r.check(m.u16(stock::ARGB_FB) == 0, "hud_qs_clear wipes ARGB_FB");
    Ok(())
}

fn check_af_limit(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let Some(af) = s.af_limit else {
        // DP3M ships with adjustable AF Limit Mode (Screen 0x1C) already unlocked in stock ROM
        r.eq(b.img.u32(0xA07E_FC98), 0xA004_3109, "DP3M stock AF Limit Mode -> On poster untouched");
        let mut m = Machine::new(&b.img, 0);
        m.load_nv_defaults();
        r.eq(
            m.ui_string(658, 0)?.as_deref(),
            Some("0.226m/0.741ft"),
            "DP3M stock MFD sid 658 (0.226m/0.741ft) untouched",
        );
        return Ok(());
    };

    let nv_focus_mode = s.nv_block + 0x73;
    let nv_af_limit_en = s.nv_block + 0x85;
    let nv_custom_near = s.nv_block + 0x96;
    let nv_custom_far = s.nv_block + 0x98;

    r.eq(b.img.u32(af.menu_on_extra), af.screen_1c_poster, "AF Limit Mode -> On extra ptr targets stock Screen 0x1C poster");
    r.eq(b.img.bl_target(af.near_hook), Some(b.sym("af_near_limit_hook")), "get_af_near_limit BL -> af_near_limit_hook");
    r.eq(b.img.bl_target(af.far_hook), Some(b.sym("af_far_limit_hook")), "get_af_far_limit BL -> af_far_limit_hook");

    // all 4 AF Limit NVRAM fields sit inside NV_CUR (NV_BLOCK+0x3C..+0xC8), so C1..C3/F1..F2 persist them
    let slot_range = (s.nv_block + 0x3C)..(s.nv_block + 0x3C + 0x8C);
    r.check(
        [nv_focus_mode, nv_af_limit_en, nv_custom_near, nv_custom_far + 1]
            .into_iter()
            .all(|a| slot_range.contains(&a)),
        "AF Limit NVRAM fields lie inside custom slot NV_CUR (+0x3C..+0xC8)",
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let mfd = af.mfd_pulse;

    // focus mode != 1 (3=AF, 4=MF): returns stock (mfd, 0) regardless of NV custom bounds
    m.w16(nv_custom_near, (-349i16) as u16);
    m.w16(nv_custom_far, (-80i16) as u16);
    for (mode, label) in [(3u8, "AF"), (4, "MF")] {
        m.w8(nv_focus_mode, mode);
        let near = m.call(af.get_af_near, &[])? as i32;
        let far = m.call(af.get_af_far, &[])? as i32;
        r.eq((near, far), (mfd, 0), format!("AF Limit inactive ({label}): stock bounds ({mfd}, 0)"));
    }

    // focus mode == 1 (AF Limit active): valid, swapped, degenerate, and out-of-range mechanical MFD clamp cases
    m.w8(nv_focus_mode, 1);
    let cases = [
        (mfd as i16, 0i16, mfd, 0i32, "stock defaults (mfd..0)"),
        (-349, -80, -349, -80, "custom (-349..-80)"),
        (mfd as i16, (mfd + 1) as i16, mfd, mfd + 1, "closest stop pair (mfd..mfd+1)"),
        (-80, 0, -80, 0, "furthest stop pair (-80..0)"),
        (-80, -357, -357, -80, "swapped near/far sorted to (-357..-80)"),
        (-5000, -2000, mfd, mfd + 1, "corrupt below MFD clamped to (mfd..mfd+1)"),
        (500, 1000, -40, 0, "corrupt above infinity clamped to (-40..0)"),
        (-164, -164, -164, -163, "equal stops keep near < far (-164..-163)"),
        (-10, -10, -40, -10, "above near cap clamped to (-40..-10)"),
    ];
    for (raw_n, raw_f, exp_n, exp_f, label) in cases {
        m.w16(nv_custom_near, raw_n as u16);
        m.w16(nv_custom_far, raw_f as u16);
        let near = m.call(af.get_af_near, &[])? as i32;
        let far = m.call(af.get_af_far, &[])? as i32;
        r.check(
            near == exp_n && far == exp_f && (mfd..=-40).contains(&near) && near < far && far <= 0,
            format!("AF Limit active {label}: got ({near}, {far}), expected ({exp_n}, {exp_f})"),
        );
    }
    Ok(())
}

fn check_qs_v20_migration(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let sanitize = b.sym("qs_sanitize_nv");
    let lookup = b.sym("menu_lookup");
    let qs_slots = s.nv_block + 0x108;
    let grid_qs = 0x200 | s.menu_grid;

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let rom_defs: Vec<u32> = (0..8u32).map(|k| m.u32(s.nv_defaults + 0x108 + k * 4)).collect();

    // 1. v2.0 custom QS IDs (0x2F0..0x2FA) migrate in-place to v2.1 (0x320..0x32A)
    let v20 = [0x0001u32, 0x02F0, 0x02F1, 0x02F5, grid_qs, 0x02F6, 0x02F2, 0x02FA];
    let exp = [0x0001u32, 0x0320, 0x0321, 0x0325, grid_qs, 0x0326, 0x0322, 0x032A];
    for (k, &v) in v20.iter().enumerate() {
        m.w32(qs_slots + k as u32 * 4, v);
    }
    m.call(sanitize, &[s.nv_block])?;
    let got: Vec<u32> = (0..8u32).map(|k| m.u32(qs_slots + k * 4)).collect();
    r.eq(got, exp.to_vec(), "qs_sanitize_nv migrates v2.0 custom QS IDs (0x2F0..0x2FA) -> v2.1 (0x320..0x32A)");

    // 2. Corrupt / removed / unknown QS IDs reset cleanly to stock ROM defaults
    let corrupt = [0xFFFF_FFFFu32, 0xDEAD, 0x02F3, 0x02F7, 0x0000, 0x9999, s.menu_grid, 0x02FF];
    for (k, &v) in corrupt.iter().enumerate() {
        m.w32(qs_slots + k as u32 * 4, v);
    }
    m.call(sanitize, &[s.nv_block])?;
    let sanitized: Vec<u32> = (0..8u32).map(|k| m.u32(qs_slots + k * 4)).collect();
    r.eq(sanitized, rom_defs, "qs_sanitize_nv resets corrupt/unknown QS slots to stock ROM defaults");

    // 3. menu_lookup belt-and-suspenders aliases legacy v2.0 IDs (0x2F0..0x2FA) to v2.1 tables
    let mut alias_ok = true;
    for legacy in [0x2F0u32, 0x2F1, 0x2F2, 0x2F5, 0x2F6, 0x2FA] {
        let a = m.call(lookup, &[legacy])?;
        let b_ptr = m.call(lookup, &[legacy + 0x30])?;
        alias_ok &= a != 0 && a == b_ptr;
    }
    r.check(alias_ok, "menu_lookup aliases legacy v2.0 QS IDs (0x2F0..0x2FA) to valid v2.1 tables");
    Ok(())
}

fn check_pic_settings_color_effect(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let p_open = b.sym("pic_open_hook");
    let p_draw = b.sym("pic_draw_hook");
    let p_key = b.sym("pic_key_hook");
    let nv_ce = s.nv_block + 0x10;

    r.check(
        b.img.u16(s.pic_bg_rect + 6) == 248
            && b.img.bl_target(s.pic_base + 0x18E) == Some(p_open)
            && b.img.bl_target(s.pic_base + 0x54) == Some(p_draw)
            && b.img.bl_target(s.pic_base + 0x176) == Some(p_key),
        format!("Picture Settings (0x43) Color Effect slider hooks wired at {:#X}", s.pic_base),
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let st = Rc::new(RefCell::new((0u32, 0u32, 0u32, 0u32, 0u32))); // (pic_draw, pic_key, lv_refresh, focus_box, osd_commit)
    m.stub_on(b.sym("stock_pic_open"), |_| None);
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_pic_draw"), move |_| { st.borrow_mut().0 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_pic_key"), move |_| { st.borrow_mut().1 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_lv_refresh"), move |_| { st.borrow_mut().2 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_osd_focus_box"), move |_| { st.borrow_mut().3 += 1; None }); }
    { let st = Rc::clone(&st); m.stub_on(b.sym("stock_osd_commit"), move |_| { st.borrow_mut().4 += 1; None }); }
    m.stub_on(b.sym("stock_osd_rect"), |_| None);
    m.stub_on(b.sym("stock_osd_blit"), |_| None);
    m.stub_on(b.sym("stock_text"), |_| Some(0));

    // Open at NV_CM_EFFECT = 0 (pos 5), wrap Up 0 -> 3, step Right x3 -> +3 (raw 3), Cancel (Menu=6) reverts to 0
    m.w32(s.pic_state + 4, 0);
    m.w8(nv_ce, 0);
    m.call(p_open, &[])?;
    m.call(p_key, &[2])?; // Up from 0 -> wraps to row 3
    r.eq(m.u32(s.pic_state + 4), 3, "Picture Settings Up from row 0 wraps to row 3 (Color Effect)");
    for _ in 0..3 {
        m.call(p_key, &[5])?; // Right
    }
    r.eq(m.u8(nv_ce), 3, "Picture Settings row 3 Right x3 sets NV_CM_EFFECT=+3 live");
    r.check(st.borrow().2 >= 3, "Picture Settings row 3 adjustment calls stock_lv_refresh live");
    m.call(p_draw, &[])?;
    r.check(st.borrow().3 == 1 && st.borrow().4 == 1, "pic_draw_hook draws Row 3 focus box and calls stock_osd_commit");
    m.call(p_key, &[6])?; // Menu cancel -> reverts to 0 and delegates to stock_pic_key
    r.eq((m.u8(nv_ce), st.borrow().1), (0, 1), "Picture Settings Menu cancel reverts NV_CM_EFFECT to orig and delegates");

    // Re-open, step to row 3, Left x5 -> -5 (raw 10), OK (1) commits and delegates
    m.w32(s.pic_state + 4, 0);
    m.call(p_open, &[])?;
    m.call(p_key, &[2])?;
    for _ in 0..6 {
        m.call(p_key, &[4])?; // 6 Left presses clamp cleanly at -5 (raw 10)
    }
    r.eq(m.u8(nv_ce), 10, "Picture Settings row 3 Left clamps at -5 (raw 10)");
    m.call(p_key, &[1])?; // OK
    r.eq(m.u8(nv_ce), 10, "Picture Settings OK persists NV_CM_EFFECT=-5 (raw 10)");
    Ok(())
}

fn check_focusing(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let f = s.focus;
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();

    // 1. Shoot P5 (0x11) and MENU_FOCUSING (0x12F) layout
    let p4_ptr = m.menu_table(0x11)?;
    let p4 = read_rows_mach(&m, p4_ptr, 16);
    r.eq(p4.len(), 6, "Shoot P5 (0x11) retains exact 6 rows");
    let unmapped_sentinel = m.menu_table(0x114)?;
    r.check(
        p4.iter().all(|row| row.sid() != 354)
            && p4[5].extra() == (b.sym("focus_screen_open") | 1)
            && m.ui_string(p4[5].sid(), 0)?.as_deref() == Some("Focus Settings")
            && m.menu_table(p4[5].id())? == unmapped_sentinel,
        "Shoot P5 moves AF Limit Mode out and places Focus Settings launcher at row 5 with unmapped sentinel table",
    );
    let fm_ptr = m.menu_table(stock::MENU_FOCUSING)?;
    let fm = read_rows_mach(&m, fm_ptr, 16);
    let fm_sids: Vec<Option<String>> = fm.iter().map(|row| m.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let fm_lens: Vec<usize> = fm
        .iter()
        .map(|row| {
            let ptr = m.menu_table(row.id())?;
            Ok(read_rows_mach(&m, ptr, 16).len())
        })
        .collect::<Result<_, String>>()?;
    r.eq(
        (
            fm.len(),
            fm[0].sid(),
            fm_sids[1].as_deref(),
            fm_sids[2].as_deref(),
            fm_sids[3].as_deref(),
            fm_sids[4].as_deref(),
            fm_sids[5].as_deref(),
            fm_sids[6].as_deref(),
            fm_sids[7].as_deref(),
            fm_lens,
        ),
        (
            8,
            354,
            Some("Focus Ring Control"),
            Some("Auto Magnification"),
            Some("Focus Peaking Mode"),
            Some("MF Distance / DoF"),
            Some("AF-S Priority"),
            Some("Snap Focus"),
            Some("Focus Bracketing"),
            vec![2, 4, 5, 2, 2, 2, 9, 1],
        ),
        "MENU_FOCUSING (0x12F) has 8 rows with option counts [2, 4, 5, 2, 2, 2, 9, 1]",
    );

    // 1b. LV Overlays submenu (MENU_LV_OVERLAYS = 0x135, Screen 0x23)
    let ov_ptr = m.menu_table(stock::MENU_LV_OVERLAYS)?;
    let ov = read_rows_mach(&m, ov_ptr, 16);
    let ov_sids: Vec<Option<String>> = ov.iter().map(|row| m.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let ov_lens: Vec<usize> = ov
        .iter()
        .map(|row| {
            let ptr = m.menu_table(row.id())?;
            Ok(read_rows_mach(&m, ptr, 16).len())
        })
        .collect::<Result<_, String>>()?;
    r.eq(
        (
            ov.len(),
            ov_sids[0].as_deref(),
            ov_sids[1].as_deref(),
            ov_sids[2].as_deref(),
            ov_sids[3].as_deref(),
            ov_sids[4].as_deref(),
            ov_sids.get(5).and_then(|s| s.as_deref()),
            ov_lens,
        ),
        (
            6,
            Some("Outer Frame"),
            Some("Zebra Pattern Level"),
            Some("Zebra Pattern Color"),
            Some("Focus Peaking Level"),
            Some("Focus Peaking Color"),
            Some("Center Mark"),
            vec![2, 5, 4, 4, 4, 3],
        ),
        "MENU_LV_OVERLAYS (0x135) has 6 rows with option counts [2, 5, 4, 4, 4, 3]",
    );

    // 1c. OK Shortcut factory default -> Magnify (0x0006)
    r.eq(
        (b.stock.u16(s.nv_defaults + 0x100), b.img.u16(s.nv_defaults + 0x100)),
        (0x0000, 0x0006),
        "NV_DEFAULTS + 0x100 (OK Shortcut) patched from None (0) to Magnify (6)",
    );

    // 2. qs_sanitize_nv handles erased NOR 0xFF and out-of-range mf_enlarge / zebralvl
    let san = b.sym("qs_sanitize_nv");
    let nv_zebralvl = s.nv_peaksens + 1;
    m.w8(s.nv_peakcol, 0xFF);
    m.w8(s.nv_peaksens, 0xFF);
    m.w8(nv_zebralvl, 0xFF);
    m.call(san, &[s.nv_block])?;
    r.eq((m.u8(s.nv_peakcol), m.u8(s.nv_peaksens), m.u8(nv_zebralvl)), (0, 0, 0), "qs_sanitize_nv clears 0xFF in NV_PEAKCOL, NV_PEAKSENS, and NV_ZEBRALVL");
    m.w8(s.nv_peakcol, (2 << 6) | (1 << 4) | 3);
    m.w8(s.nv_peaksens, (1 << 6) | (1 << 5) | (6 << 2) | 2);
    m.w8(nv_zebralvl, (1 << 5) | (2 << 3) | 6);
    m.call(san, &[s.nv_block])?;
    r.eq(
        (m.u8(s.nv_peakcol), m.u8(s.nv_peaksens), m.u8(nv_zebralvl)),
        ((2 << 6) | (1 << 4) | 3, (1 << 6) | (1 << 5) | 2, (1 << 5) | (2 << 3)),
        "qs_sanitize_nv clears OOB mf_enlarge=6 and zebralvl=6 while preserving packed upper fields (center_mark, lcd_wake)",
    );
    m.w8(s.nv_peakcol, 0);
    m.w8(s.nv_peaksens, 0);
    m.w8(nv_zebralvl, 0);

    // 3. Auto Magnification hooks (#1): gate, ev3 decoupling, 3s/5s countdown, Hold, S1 exit
    let reset = b.sym("focus_boot_reset");
    let gate = b.sym("focus_auto_enlarge_gate");
    let ev3 = b.sym("focus_mf_idle_ev3_hook");
    let tick = b.sym("focus_mf_tick_hook");
    let set_enlarge = b.sym("nv_set_mf_enlarge");

    let s1_held = Rc::new(std::cell::Cell::new(0u32));
    let fmode = Rc::new(std::cell::Cell::new(4u32)); // 4 = pure MF, 3 = AF
    let posts = Rc::new(RefCell::new(Vec::<(u32, u32, u32, u32)>::new()));
    { let c = Rc::clone(&s1_held); m.stub_on(b.sym("stock_s1_half_pressed"), move |_| Some(c.get())); }
    { let c = Rc::clone(&fmode); m.stub_on(b.sym("stock_get_focus_mode"), move |_| Some(c.get())); }
    { let p = Rc::clone(&posts); m.stub_on(b.sym("stock_mf_spot_post"), move |cpu| { p.borrow_mut().push((cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3])); Some(0) }); }
    m.stub_on(b.sym("stock_mf_tick_mode"), |_| Some(1));

    m.call(reset, &[])?;
    m.call(set_enlarge, &[0])?;
    r.eq(m.call(gate, &[])?, 0, "Auto Magnification Off: ring turn does not auto-enlarge in MF");
    s1_held.set(1);
    r.eq(m.call(gate, &[])?, 1, "Auto Magnification Off: S1 half-press still passes stock gate");
    s1_held.set(0);

    m.call(set_enlarge, &[1])?; // 1s
    fmode.set(3); // AF
    r.eq(m.call(gate, &[])?, 0, "Auto Magnification 1s: does not trigger in AF");
    fmode.set(4); // MF

    // exact Sigma fp v5.0 durations: 1s (33 ticks), 2s (67 ticks), 5s (167 ticks) @ 30ms; stock 1.35s ev3 suppressed
    for (mode, exp_ticks, lbl) in [(1u32, 33u32, "1s"), (2u32, 67u32, "2s"), (3u32, 167u32, "5s")] {
        m.call(reset, &[])?;
        m.call(set_enlarge, &[mode])?;
        r.eq(m.call(gate, &[])?, 1, format!("Auto Magnification {lbl}: arms auto-enlarge in pure MF"));
        m.w8(f.mf_spot_state, 2);
        posts.borrow_mut().clear();
        for t in 1..exp_ticks {
            if t == 45 {
                // stock 1.35s motor sleep fires ev3 at tick 45 -> suppressed while tick hook owns duration
                m.call(ev3, &[3, 2, 0, 0])?;
            }
            m.call(tick, &[0])?;
        }
        r.eq(posts.borrow().len(), 0, format!("Auto Magnification {lbl}: still magnified at tick {}", exp_ticks - 1));
        m.call(tick, &[0])?;
        r.eq(posts.borrow().clone(), vec![(3, 2, 0, 0)], format!("Auto Magnification {lbl}: posts ev3 on exact tick {exp_ticks}"));
    }

    // ring re-turn resets idle counter; S1 half-press exit (state != 2) clears state cleanly; Hold never auto-exits
    m.call(reset, &[])?;
    m.call(set_enlarge, &[2])?; // 2s = 67 ticks
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    for _ in 0..50 { m.call(tick, &[0])?; }
    m.call(tick, &[2])?; // ring moved -> reset idle tick counter to 0
    for _ in 0..66 { m.call(tick, &[0])?; }
    r.eq(posts.borrow().len(), 0, "Auto Magnification: ring movement resets 2s idle counter");
    m.w8(f.mf_spot_state, 4); // exited via S1 half-press
    for _ in 0..80 { m.call(tick, &[0])?; }
    r.eq(posts.borrow().len(), 0, "Auto Magnification: exiting State 2 (S1 half-press) clears countdown without spurious ev3");

    m.call(reset, &[])?;
    m.call(set_enlarge, &[4])?; // Hold
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(ev3, &[3, 2, 0, 0])?;
    for _ in 0..200 { m.call(tick, &[0])?; }
    r.eq(posts.borrow().len(), 0, "Auto Magnification Hold: stays magnified across 200 idle ticks");

    // State 2 OK (ev2) and S1 half-press down (ev4) exit pure-MF auto-magnification immediately, no-op in stock AF+MF
    let exit_hook = b.sym("focus_mf_spot_exit_hook");
    let st2_ev2_slot = b.img.u32(f.mf_spot_st2_ev2);
    let st2_ev4_slot = b.img.u32(f.mf_spot_st2_ev4);
    r.eq(
        (st2_ev2_slot, st2_ev4_slot),
        (exit_hook | 1, exit_hook | 1),
        "MF_Spot_Task State 2 ev2 (OK) and ev4 (S1 down) slots point to focus_mf_spot_exit_hook",
    );
    let st2_ev3_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let c = Rc::clone(&st2_ev3_calls);
        m.stub_on(f.mf_spot_st2_ev3, move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }
    // OK press (ev2) during active Hold auto-magnification exits via stock st2_ev3 and clears g_auto_enlarged
    m.call(st2_ev2_slot & !1, &[])?;
    r.eq(st2_ev3_calls.get(), 1, "Auto Magnification: OK (ev2) exits immediately via stock st2_ev3");
    m.call(st2_ev2_slot & !1, &[])?;
    r.eq(st2_ev3_calls.get(), 1, "Auto Magnification: OK (ev2) after exit is a no-op (g_auto_enlarged cleared)");

    // S1 half-press down (ev4) during active auto-magnification exits via stock st2_ev3 and clears g_auto_enlarged
    m.call(gate, &[])?;
    m.w8(f.mf_spot_state, 2);
    m.call(st2_ev4_slot & !1, &[])?;
    r.eq(st2_ev3_calls.get(), 2, "Auto Magnification: S1 half-press down (ev4) exits immediately via stock st2_ev3");
    m.call(st2_ev4_slot & !1, &[])?;
    r.eq(st2_ev3_calls.get(), 2, "Auto Magnification: S1 down (ev4) after exit is a no-op (g_auto_enlarged cleared)");

    // AF modes (3=AF, 1=AF Limit, and any non-MF value): Auto Magnification must NEVER trigger, even with S1 held (AF+MF)
    let mut af_bad = Vec::new();
    for fm in [0u32, 1, 2, 3] {
        fmode.set(fm);
        for s1 in [0u32, 1] {
            s1_held.set(s1);
            for mode in 0u32..=4 {
                m.call(reset, &[])?;
                m.call(set_enlarge, &[mode])?;
                let got = m.call(gate, &[])?;
                if got != 0 {
                    af_bad.push((fm, s1, mode, got));
                }
            }
        }
    }
    r.eq(af_bad, vec![], "Auto Magnification: never triggers in AF/AF-Limit for any mode (0..=4) or S1 state (0/1)");
    // confirm g_auto_enlarged was not armed in AF (ev2/ev4 remain no-ops and ev3 passes through to stock)
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(st2_ev2_slot & !1, &[])?;
    m.call(st2_ev4_slot & !1, &[])?;
    m.call(ev3, &[3, 2, 0, 0])?;
    r.eq(
        (st2_ev3_calls.get(), posts.borrow().clone()),
        (2, vec![(3, 2, 0, 0)]),
        "Auto Magnification in AF: g_auto_enlarged stays clear (ev2/ev4 no-ops, ev3 passes through)",
    );

    // MF (focus_mode == 4) with Auto-Mag Off + S1 held: passes stock gate without arming g_auto_enlarged
    fmode.set(4);
    s1_held.set(1);
    m.call(reset, &[])?;
    m.call(set_enlarge, &[0])?;
    r.eq(m.call(gate, &[])?, 1, "MF with Auto-Mag Off + S1 held: passes stock gate without arming g_auto_enlarged");
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    m.call(st2_ev2_slot & !1, &[])?;
    m.call(st2_ev4_slot & !1, &[])?;
    m.call(ev3, &[3, 2, 0, 0])?;
    r.eq(
        (st2_ev3_calls.get(), posts.borrow().clone()),
        (2, vec![(3, 2, 0, 0)]),
        "MF with Auto-Mag Off + S1 held: ev2/ev4 are no-ops and stock 1.35s ev3 passes through",
    );

    // MF (focus_mode == 4) with Auto-Mag 2s + S1 held: still arms g_auto_enlarged and honors exact duration
    m.call(reset, &[])?;
    m.call(set_enlarge, &[2])?; // 2s = 67 ticks
    r.eq(m.call(gate, &[])?, 1, "MF with Auto-Mag 2s + S1 held: arms g_auto_enlarged");
    m.w8(f.mf_spot_state, 2);
    posts.borrow_mut().clear();
    for t in 1..67u32 {
        if t == 45 {
            m.call(ev3, &[3, 2, 0, 0])?;
        }
        m.call(tick, &[0])?;
    }
    r.eq(posts.borrow().len(), 0, "MF with Auto-Mag 2s + S1 held: suppresses stock 1.35s ev3 and holds to tick 66");
    m.call(tick, &[0])?;
    r.eq(posts.borrow().clone(), vec![(3, 2, 0, 0)], "MF with Auto-Mag 2s + S1 held: exits on exact tick 67");
    s1_held.set(0);
    fmode.set(4);
    m.call(set_enlarge, &[0])?;

    // 4. Linear Focus Ring hooks (#2): Standard delegation, atomic SVC #7/#6 drain, pure-MF deadband bypass, clamping
    let ring_open = b.sym("focus_ring_open_hook");
    let ring_clr = b.sym("focus_ring_clear_hook");
    let ring_get = b.sym("focus_ring_drain_count");
    let deadband = b.sym("focus_deadband_gate");
    let move_mf = b.sym("focus_move_mf_hook");
    let set_ring = b.sym("nv_set_focus_ring");

    let stock_calls = Rc::new(RefCell::new((0u32, 0u32, 0u32, 0u32, Vec::<i32>::new(), Vec::<(u32, u32, u32)>::new())));
    let cur_pos = Rc::new(std::cell::Cell::new(0i32));
    { let c = Rc::clone(&stock_calls); m.stub_on(b.sym("stock_mf_ring_open"), move |_| { c.borrow_mut().0 += 1; Some(0) }); }
    { let c = Rc::clone(&stock_calls); m.stub_on(b.sym("stock_mf_ring_clear"), move |_| { c.borrow_mut().1 += 1; Some(0) }); }
    { let c = Rc::clone(&stock_calls); m.stub_on(b.sym("stock_mf_ring_get"), move |_| { c.borrow_mut().2 += 1; Some(7) }); }
    { let c = Rc::clone(&stock_calls); m.stub_on(b.sym("stock_mf_afmf_guard"), move |_| { c.borrow_mut().3 += 1; Some(1) }); }
    { let c = Rc::clone(&stock_calls); m.stub_on(b.sym("stock_afif_move_mf"), move |cpu| { c.borrow_mut().4.push(cpu.r[0] as i32); Some(0) }); }
    {
        let c = Rc::clone(&stock_calls);
        let p = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_afif_move_relative"), move |cpu| {
            let (dir, mag, wait) = (cpu.r[0], cpu.r[1], cpu.r[2]);
            c.borrow_mut().5.push((dir, mag, wait));
            let signed = if dir == 1 { mag as i32 } else { -(mag as i32) };
            p.set(p.get() + signed);
            Some(0)
        });
    }
    { let p = Rc::clone(&cur_pos); m.stub_on(b.sym("stock_focus_get_pos"), move |_| Some(p.get() as u32)); }

    // Standard (0): delegates 100% to stock
    m.call(set_ring, &[0])?;
    m.call(ring_clr, &[])?;
    let g_stock = m.call(ring_get, &[])?;
    let db_stock = m.call(deadband, &[])?;
    m.call(move_mf, &[5])?;
    r.eq(
        (stock_calls.borrow().1, stock_calls.borrow().2, g_stock, db_stock, stock_calls.borrow().4.clone()),
        (1, 1, 7, 1, vec![5]),
        "Focus Ring Standard (0): delegates clear/get/deadband/move to stock",
    );

    // Linear Fast/Med/Fine (1..3): open zeroes stale count, clear is no-op, drain atomically swaps to 0, pure-MF bypasses deadband
    m.call(set_ring, &[2])?; // Linear Med
    m.w32(f.mf_ring_count, 42);
    m.call(ring_open, &[])?;
    r.eq((m.u32(f.mf_ring_count), stock_calls.borrow().0), (0, 1), "focus_ring_open_hook zeroes stale count before stock open");
    m.w32(f.mf_ring_count, (-13i32) as u32);
    let clr_before = stock_calls.borrow().1;
    m.call(ring_clr, &[])?;
    r.eq((stock_calls.borrow().1, m.u32(f.mf_ring_count) as i32), (clr_before, -13), "Linear focus_ring_clear_hook preserves queued ticks");
    let drained = m.call(ring_get, &[])? as i32;
    r.eq((drained, m.u32(f.mf_ring_count)), (-13, 0), "Linear focus_ring_drain_count atomically drains count via SVC #7/#6");

    fmode.set(4); // pure MF -> deadband bypassed
    let db_mf = m.call(deadband, &[])?;
    fmode.set(3); // AF+MF -> stock 4-tick deadband preserved
    let db_af = m.call(deadband, &[])?;
    r.eq((db_mf, db_af), (0, 1), "Linear focus_deadband_gate bypasses deadband in pure MF and preserves it in AF+MF");

    // Velocity independence & exact hard-stop clamping across Fast/Med/Fine
    for (mode, k, lbl) in [(1u32, f.k_fast, "Fast"), (2u32, f.k_med, "Med"), (3u32, f.k_fine, "Fine")] {
        m.call(set_ring, &[mode])?;
        cur_pos.set(-200);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[6])?; // burst of +6 ticks
        let pos_burst = cur_pos.get();
        cur_pos.set(-200);
        for _ in 0..6 { m.call(move_mf, &[1])?; } // 6 single ticks
        let pos_split = cur_pos.get();
        r.eq((pos_burst, pos_split), (-200 + 6 * k, -200 + 6 * k), format!("Linear {lbl}: burst +6 == 6x(+1) = {:+} pulses", 6 * k));

        // negative direction + hard near clamp
        cur_pos.set(f.hard_near + 3);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[(-10i32) as u32])?;
        r.eq(
            (cur_pos.get(), stock_calls.borrow().5.clone()),
            (f.hard_near, vec![(2, 3, 1)]),
            format!("Linear {lbl}: clamps cleanly at hard_near ({})", f.hard_near),
        );
        // already at hard near -> zero-pulse move skipped
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[(-10i32) as u32])?;
        r.eq(stock_calls.borrow().5.len(), 0, format!("Linear {lbl}: skips redundant move at hard_near"));

        // positive direction + hard far clamp (avoids stock ROM Focus_ClampMove bug)
        cur_pos.set(f.hard_far - 2);
        stock_calls.borrow_mut().5.clear();
        m.call(move_mf, &[10])?;
        r.eq(
            (cur_pos.get(), stock_calls.borrow().5.clone()),
            (f.hard_far, vec![(1, 2, 1)]),
            format!("Linear {lbl}: clamps cleanly at hard_far ({})", f.hard_far),
        );
    }
    m.call(set_ring, &[0])?;

    // 5. Peaking Display MF-Only (#7): AF suppressed when MF Only, active in MF and AF+MF magnify
    let grid_hook = b.sym("grid_draw_hook");
    let lv_planes = b.sym("lv_planes");
    let set_pm = b.sym("nv_set_peak_mf_only");
    let y_plane = 0xA260_0000u32;
    let mut y_data = vec![20u8; 640 * 424];
    for row in 100..140usize {
        for col in 160..320usize {
            y_data[row * 640 + col] = if (col & 4) == 0 { 230 } else { 20 };
        }
    }
    m.wr(y_plane, &y_data);
    m.w32(lv_planes, y_plane);
    m.w32(lv_planes + 4, y_plane);
    m.w32(lv_planes + 8, y_plane);
    m.w32(lv_planes + 12, 1);
    m.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
    m.stub_on(b.sym("stock_lv_active"), |_| Some(1));
    m.stub_on(b.sym("stock_flush_rect"), |_| Some(0));
    m.stub_on(b.sym("stock_grid_draw"), |_| Some(0));
    m.call(b.sym("hud_boot_reset"), &[])?;
    m.call(s.set_grid | 1, &[11])?; // Focus Peaking

    let count_argb_nz = |m: &Machine| -> usize {
        m.rd(stock::ARGB_FB, 640 * 424 * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|&&px| px != [0, 0])
            .count()
    };

    // Always (0) in AF -> draws peaking
    m.call(set_pm, &[0])?;
    fmode.set(3);
    m.w8(s.mf_spot_active, 0);
    m.call(grid_hook, &[0])?;
    let nz_always_af = count_argb_nz(&m);
    r.check(nz_always_af > 100, format!("Peaking Display Always in AF renders peaking ({nz_always_af} px)"));

    // MF Only (1) in AF -> cleanly clears previous peaking to 0 px
    m.call(set_pm, &[1])?;
    m.call(grid_hook, &[0])?;
    let nz_mfonly_af = count_argb_nz(&m);
    r.eq(nz_mfonly_af, 0, "Peaking Display MF Only in AF clears and hides peaking (0 px)");

    // MF Only (1) in pure MF -> renders peaking
    fmode.set(4);
    m.call(grid_hook, &[0])?;
    let nz_mfonly_mf = count_argb_nz(&m);
    r.check(nz_mfonly_mf > 100, format!("Peaking Display MF Only in pure MF renders peaking ({nz_mfonly_mf} px)"));

    // MF Only (1) in AF+MF magnification (MF_SPOT_ACTIVE=1) -> renders peaking
    fmode.set(3);
    m.w8(s.mf_spot_active, 1);
    m.call(grid_hook, &[0])?;
    let nz_mfonly_afmf = count_argb_nz(&m);
    r.check(nz_mfonly_afmf > 100, format!("Peaking Display MF Only during AF+MF magnify renders peaking ({nz_mfonly_afmf} px)"));

    // 6. Live Numeric MF Distance & DoF HUD (widget 0x07)
    let key_hook = b.sym("focus_wid07_key_hook");
    let clr_hook = b.sym("focus_wid07_clear_hook");
    let draw_hook = b.sym("focus_wid07_draw_hook");
    let set_dof = b.sym("nv_set_mf_dof");
    r.eq(
        (b.img.u32(f.wid07_key_site), b.img.u32(f.wid07_clr_site), b.img.bl_target(f.wid07_draw_hook)),
        (key_hook | 1, clr_hook | 1, Some(draw_hook)),
        "widget 0x07 key/clear/draw hooks wired to focus_wid07_*_hook",
    );

    // Unstubbed real-ROM stock_get_lv_av check: must read *(u32*)lv_av_ram >> 16 across 0..15
    let lv_av_sym = b.sym("stock_get_lv_av");
    let saved_av = m.u32(f.lv_av_ram);
    let mut bad_av = Vec::new();
    for av in 0..16u32 {
        m.w32(f.lv_av_ram, av << 16);
        let got = m.call(lv_av_sym, &[])?;
        if got != av {
            bad_av.push((av, got));
        }
    }
    m.w32(f.lv_av_ram, saved_av);
    r.eq(bad_av, vec![], "unstubbed real-ROM stock_get_lv_av reads *(u32*)lv_av_ram >> 16 across 0..15");

    let lv_av = Rc::new(std::cell::Cell::new(0u32)); // 0 = f/2.8, 15 = f/16
    let mf_unit = Rc::new(std::cell::Cell::new(0u32)); // 0 = m, 1 = ft
    let dist_f64 = Rc::new(std::cell::Cell::new(1200.0f64));
    let bar_draws = Rc::new(std::cell::Cell::new(0u32));
    let clr_calls = Rc::new(std::cell::Cell::new(0u32));
    let rect_clears = Rc::new(RefCell::new(Vec::<(u16, u16, u16, u16)>::new()));
    let drawn_texts = Rc::new(RefCell::new(Vec::<String>::new()));

    m.stub_on(b.sym("stock_wid07_key"), |_| Some(0x0012_3456));
    { let c = Rc::clone(&clr_calls); m.stub_on(b.sym("stock_wid07_clear"), move |_| { c.set(c.get() + 1); Some(0) }); }
    { let c = Rc::clone(&bar_draws); m.stub_on(b.sym("stock_wid07_mf_bar_draw"), move |_| { c.set(c.get() + 1); Some(0) }); }
    { let c = Rc::clone(&lv_av); m.stub_on(b.sym("stock_get_lv_av"), move |_| Some(c.get())); }
    { let c = Rc::clone(&mf_unit); m.stub_on(b.sym("stock_mf_unit_get"), move |_| Some(c.get())); }
    {
        let d = Rc::clone(&dist_f64);
        // Big-endian ARM AAPCS double return: r0 = high word, r1 = low word; exercises real stock_d2i via focus_dist_mm
        m.stub_on(b.sym("stock_lens_dist_mm_f64"), move |cpu| {
            let bits = d.get().to_bits();
            cpu.r[0] = (bits >> 32) as u32;
            cpu.r[1] = bits as u32;
            Some(cpu.r[0])
        });
    }
    {
        let rc = Rc::clone(&rect_clears);
        m.stub_on(b.sym("stock_osd_rect"), move |cpu| {
            let p = cpu.r[0];
            let x = cpu.r16_be(p);
            let y = cpu.r16_be(p + 2);
            let w = cpu.r16_be(p + 4);
            let h = cpu.r16_be(p + 6);
            rc.borrow_mut().push((x, y, w, h));
            Some(0)
        });
    }
    {
        let dt = Rc::clone(&drawn_texts);
        m.stub_on(b.sym("stock_text"), move |cpu| {
            let mut s = String::new();
            for ptr in (cpu.r[1]..).take(48) {
                let ch = cpu.r8(ptr);
                if ch == 0 { break; }
                s.push(ch as char);
            }
            dt.borrow_mut().push(s);
            Some(0)
        });
    }

    // key_hook invalidates on aperture change and mf_dof toggle
    m.call(set_dof, &[0])?;
    lv_av.set(0);
    let k0 = m.call(key_hook, &[])?;
    lv_av.set(9); // f/8
    let k_av = m.call(key_hook, &[])?;
    m.call(set_dof, &[1])?;
    let k_off = m.call(key_hook, &[])?;
    r.check(k0 != k_av && k_av != k_off, "focus_wid07_key_hook invalidates cache on aperture and MF DoF toggle");

    // clear_hook clears dof_rect and delegates to stock_wid07_clear
    rect_clears.borrow_mut().clear();
    m.call(clr_hook, &[])?;
    r.eq(
        (clr_calls.get(), rect_clears.borrow().clone()),
        (1, vec![(100, 352, 440, 28)]),
        "focus_wid07_clear_hook wipes dof_rect transparently and calls stock_wid07_clear",
    );

    // draw_hook with MF DoF Off (1): draws stock bar, wipes dof_rect, emits no text
    drawn_texts.borrow_mut().clear();
    m.call(draw_hook, &[])?;
    r.eq((bar_draws.get(), drawn_texts.borrow().len()), (1, 0), "MF DoF Off: draws stock bar and emits no DoF text");

    // draw_hook with MF DoF On (0): metric mid, metric INF, feet mid, aperture f/16 DoF widening
    m.call(set_dof, &[0])?;
    lv_av.set(0); // f/2.8
    mf_unit.set(0); // m
    dist_f64.set(1200.0);
    drawn_texts.borrow_mut().clear();
    m.call(draw_hook, &[])?;
    let txt_m_f28 = drawn_texts.borrow().last().cloned().unwrap_or_default();

    lv_av.set(15); // f/16
    m.call(draw_hook, &[])?;
    let txt_m_f16 = drawn_texts.borrow().last().cloned().unwrap_or_default();

    lv_av.set(0);
    dist_f64.set(150_000.0); // INF
    m.call(draw_hook, &[])?;
    let txt_m_inf = drawn_texts.borrow().last().cloned().unwrap_or_default();

    mf_unit.set(1); // ft
    dist_f64.set(1200.0);
    m.call(draw_hook, &[])?;
    let txt_ft = drawn_texts.borrow().last().cloned().unwrap_or_default();

    r.check(
        txt_m_f28.starts_with("1.20m [")
            && txt_m_f28.ends_with(']')
            && txt_m_f16.starts_with("1.20m [")
            && txt_m_f16 != txt_m_f28
            && txt_m_inf.starts_with("INF [")
            && txt_m_inf.ends_with("-INF]")
            && txt_ft.starts_with("3.9ft [")
            && txt_ft.ends_with("ft]"),
        format!("MF Distance/DoF HUD formats m/f2.8={txt_m_f28:?} m/f16={txt_m_f16:?} inf={txt_m_inf:?} ft={txt_ft:?}"),
    );

    // 7. AF-S Priority (Release vs Focus)
    let rls_hook = b.sym("focus_rls_ready_hook");
    let set_afp = b.sym("nv_set_af_priority");
    r.eq(
        b.img.bl_target(f.s2_rls_hook),
        Some(rls_hook),
        "S2 release-ready call site BL -> focus_rls_ready_hook",
    );
    let stock_rls = Rc::new(std::cell::Cell::new(1u32));
    let af_res = Rc::new(std::cell::Cell::new(0u32));
    { let c = Rc::clone(&stock_rls); m.stub_on(b.sym("stock_rls_ready"), move |_| Some(c.get())); }
    { let c = Rc::clone(&af_res); m.stub_on(b.sym("stock_af_get_result"), move |_| Some(c.get())); }

    fmode.set(3); // AF-S
    m.call(set_afp, &[0])?; // Release priority (default)
    af_res.set(0);
    let r_rel_nolock = m.call(rls_hook, &[0])?;
    m.call(set_afp, &[1])?; // Focus priority
    let r_foc_nolock = m.call(rls_hook, &[0])?;
    af_res.set(1); // AF locked
    let r_foc_locked = m.call(rls_hook, &[0])?;
    af_res.set(0);
    let r_foc_flags20 = m.call(rls_hook, &[0x20])?; // bypass on flags & 0x20
    fmode.set(4); // MF bypass
    let r_foc_mf = m.call(rls_hook, &[0])?;
    fmode.set(3);
    stock_rls.set(0); // stock not ready -> always 0
    af_res.set(1);
    let r_not_ready = m.call(rls_hook, &[0])?;
    m.call(set_afp, &[0])?;
    r.eq(
        (r_rel_nolock, r_foc_nolock, r_foc_locked, r_foc_flags20, r_foc_mf, r_not_ready),
        (1, 0, 1, 1, 1, 0),
        "AF-S Priority: Release allows shutter without lock; Focus gates on AF_GetResult()==1 with flags&0x20/MF bypasses",
    );

    // 8. LCD Wake (t) (3s / 0s): all 5 non-escape TEMP_MODE_WAKE_3S sites -> lcd_wake_hook
    let wake_hook = b.sym("lcd_wake_hook");
    let set_wake = b.sym("nv_set_lcd_wake");
    let all_wired = f.temp_wake_sites.iter().all(|&site| b.img.bl_target(site) == Some(wake_hook));
    r.check(all_wired, "all 5 non-escape TEMP_MODE_WAKE_3S call sites BL -> lcd_wake_hook");
    // Unstubbed real-ROM stock_lv_disp_get check across disp modes 0..3 on a fresh Machine (m has stock_mf_tick_mode stubbed at the same ROM address)
    let disp_get_sym = b.sym("stock_lv_disp_get");
    {
        let mut mu = Machine::new(&b.img, 0);
        mu.load_nv_defaults();
        let mut bad_disp = Vec::new();
        for d in 0..4u8 {
            mu.w8(s.nv_display_mode, d);
            let got = mu.call(disp_get_sym, &[])?;
            if got != u32::from(d) {
                bad_disp.push((d, got));
            }
        }
        r.eq(bad_disp, vec![], "unstubbed real-ROM stock_lv_disp_get reads NV_DISPLAY_MODE across 0..3");
    }

    let wake_calls = Rc::new(std::cell::Cell::new(0u32));
    let ui_scr = Rc::new(std::cell::Cell::new(0x15u32));
    let lv_disp = Rc::new(std::cell::Cell::new(3u32));
    { let c = Rc::clone(&wake_calls); m.stub_on(b.sym("stock_temp_mode_wake_3s"), move |_| { c.set(c.get() + 1); Some(0) }); }
    { let c = Rc::clone(&ui_scr); m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(c.get())); }
    { let c = Rc::clone(&lv_disp); m.stub_on(disp_get_sym, move |_| Some(c.get())); }

    m.call(set_wake, &[0])?;
    m.call(wake_hook, &[])?; // t = 3s -> calls stock
    let c_3s = wake_calls.get();
    m.call(set_wake, &[1])?;
    m.call(wake_hook, &[])?; // t = 0s + SCREEN_LV + disp==3 -> suppressed
    let c_0s = wake_calls.get();
    lv_disp.set(0);
    m.call(wake_hook, &[])?; // t = 0s + SCREEN_LV + disp==0 -> calls stock
    let c_disp0 = wake_calls.get();
    lv_disp.set(3);
    ui_scr.set(0x1B);
    m.call(wake_hook, &[])?; // t = 0s + Menu + disp==3 -> calls stock
    let c_menu = wake_calls.get();
    m.call(set_wake, &[0])?;
    r.eq(
        (c_3s, c_0s, c_disp0, c_menu),
        (1, 1, 2, 3),
        "LCD Wake (t) = 0s suppresses TEMP_MODE_WAKE_3S only when SCREEN_LV && disp==3",
    );

    // Factory-calibrated Full-Press Snap Focus & Dynamic Hyperfocal Snap (real-ROM binary search + S2 hook flow)
    let mm_to_pulse = b.sym("focus_mm_to_pulse");
    let snap_afproc = b.sym("snap_afproc_hook");
    let snap_af_start = b.sym("snap_af_start_hook");
    let set_snap = b.sym("nv_set_snap_focus");
    let get_snap = b.sym("nv_get_snap_focus");
    {
        let mut mu = Machine::new(&b.img, 0);
        mu.load_nv_defaults();
        // Exercise real unstubbed stock_i2d + stock_lens_dist_to_pulse binary search across 1.0m..5.0m
        let dists = [1000u32, 1500, 2000, 2500, 3000, 5000];
        let mut pulses = Vec::new();
        for &d in &dists {
            let p = mu.call(mm_to_pulse, &[d])? as i32;
            pulses.push(p);
        }
        let strictly_increasing = pulses.windows(2).all(|w| w[0] < w[1]) && pulses[0] < 0 && *pulses.last().unwrap() < 0;
        r.check(
            strictly_increasing,
            format!("unstubbed real-ROM focus_mm_to_pulse(1.0m..5.0m) strictly monotonic negative pulses: {pulses:?}"),
        );

        let moved: Rc<RefCell<Vec<(i32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        let stock_af_calls = Rc::new(std::cell::Cell::new(0u32));
        let cb_calls = Rc::new(std::cell::Cell::new(0u32));
        let snap_fmode = Rc::new(std::cell::Cell::new(3u32)); // AF-S
        let snap_av = Rc::new(std::cell::Cell::new(6u32)); // f/5.6
        let snap_af_res = Rc::new(std::cell::Cell::new(0u32));
        // Synthetic callback at scratch Thumb address (bx lr = 0x4770)
        let cb_va = 0xA300_1000u32;
        mu.w16(cb_va, 0x4770);
        {
            let c = Rc::clone(&cb_calls);
            mu.stub_on(cb_va | 1, move |_| {
                c.set(c.get() + 1);
                Some(0)
            });
        }
        {
            let mv = Rc::clone(&moved);
            mu.stub_on(b.sym("stock_afif_move_abs"), move |cpu| {
                mv.borrow_mut().push((cpu.r[0] as i32, cpu.r[1]));
                Some(0)
            });
        }
        {
            let c = Rc::clone(&stock_af_calls);
            mu.stub_on(b.sym("stock_af_start"), move |_| {
                c.set(c.get() + 1);
                Some(0)
            });
        }
        {
            let fm = Rc::clone(&snap_fmode);
            mu.stub_on(b.sym("stock_get_focus_mode"), move |_| Some(fm.get()));
        }
        {
            let av = Rc::clone(&snap_av);
            mu.stub_on(b.sym("stock_get_lv_av"), move |_| Some(av.get()));
        }
        mu.stub_on(b.sym("stock_rls_ready"), |_| Some(1));
        {
            let r_af = Rc::clone(&snap_af_res);
            mu.stub_on(b.sym("stock_af_get_result"), move |_| Some(r_af.get()));
        }
        // Wire stock_afproc stub to invoke snap_af_start_hook(cb_va | 1), mirroring S2 straight-through
        let af_start_va = snap_af_start;
        mu.stub_on(b.sym("stock_afproc"), move |cpu| {
            let saved_lr = cpu.r[14];
            let saved_sp = cpu.r[13];
            let _ = cpu.call(af_start_va | 1, &[cb_va | 1], &[], saved_sp - 0x40, 200_000);
            cpu.r[13] = saved_sp;
            cpu.r[14] = saved_lr;
            Some(0)
        });

        mu.call(b.sym("focus_boot_reset"), &[])?;
        mu.call(set_snap, &[4])?; // 2.5m
        r.eq(mu.call(get_snap, &[])?, 4, "nv_set_snap_focus(4) round-trips through NV_EXIF_META[7:4]");

        // Half-press S1 (direct snap_af_start_hook outside snap_afproc_hook) must run stock AF
        mu.call(snap_af_start, &[cb_va | 1])?;
        r.eq(
            (stock_af_calls.get(), moved.borrow().len(), cb_calls.get()),
            (1, 0, 0),
            "Snap Focus half-press (g_snap_ctx==0) runs stock AF",
        );

        // Full-press S2 through snap_afproc_hook with Snap=2.5m moves lens directly and invokes cb
        mu.call(snap_afproc, &[])?;
        r.eq(
            (stock_af_calls.get(), moved.borrow().clone(), cb_calls.get()),
            (1, vec![(pulses[3], 1)], 1),
            "Snap Focus full-press 2.5m moves directly to calibrated pulse without stock AF and invokes callback",
        );

        // AF-S Priority = Focus bypasses stale AF_GetResult()==0 once after Snap Focus, then re-arms
        mu.call(set_afp, &[1])?;
        let r_after_snap = mu.call(rls_hook, &[0])?;
        let r_next_af = mu.call(rls_hook, &[0])?;
        r.eq(
            (r_after_snap, r_next_af),
            (1, 0),
            "Snap Focus bypasses AF-S Focus Priority once (g_snap_fired) and re-arms for next AF shot",
        );

        // Dynamic Hyperfocal Snap (mode=7): stopping down from f/2.8 to f/11 moves focus closer (more negative pulse)
        moved.borrow_mut().clear();
        mu.call(set_snap, &[7])?;
        snap_av.set(0); // f/2.8
        mu.call(snap_afproc, &[])?;
        snap_av.set(12); // f/11
        mu.call(snap_afproc, &[])?;
        let hyp_f28 = moved.borrow()[0].0;
        let hyp_f11 = moved.borrow()[1].0;
        r.check(
            hyp_f11 < hyp_f28 && hyp_f28 <= 0,
            format!("Dynamic Hyperfocal Snap tracks live aperture: f/2.8={hyp_f28}, f/11={hyp_f11}"),
        );

        // INF (mode=8) drives pulse 0; MF mode (focus_mode==4) never overrides MF
        moved.borrow_mut().clear();
        mu.call(set_snap, &[8])?;
        mu.call(snap_afproc, &[])?;
        snap_fmode.set(4);
        mu.call(snap_afproc, &[])?;
        r.eq(
            (moved.borrow().clone(), stock_af_calls.get()),
            (vec![(0, 1)], 2),
            "Snap Focus INF drives pulse 0; MF mode (4) bypasses Snap Focus",
        );
        mu.call(set_snap, &[0])?;
    }
    Ok(())
}

fn check_iso_auto_menu(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();

    let auto_tbl = m.menu_table(s.menu_iso_auto)?;
    let auto_ids: Vec<u32> = read_rows_mach(&m, auto_tbl, 8).into_iter().map(super::MenuRow::id).collect();
    r.eq(
        auto_ids,
        vec![s.menu_iso_min, s.menu_iso_max, stock::MENU_MINSHUTTER],
        "Auto ISO Settings contains [Lower limit, Upper limit, Min Shutter]",
    );
    r.eq(
        b.img.u8(s.nv_defaults + 0x12),
        0,
        "stock NV_DEFAULTS + 0x12 (NV_EXIF_META, FX05 slot 11) defaults to 0 (On)",
    );
    Ok(())
}

fn check_shutter_mode_and_screen25(b: &Build, r: &mut Report, addrs: &BTreeMap<String, u32>) -> Result<(), String> {
    let s = b.img.stock();
    let (site, old_getter, flash_fn, rolling_fn, mech_fn, cap_state) = match b.img.model {
        CameraModel::Dp1m => (0xA003_BE52u32, 0xA016_85E4u32, 0xA001_CA44u32, 0xA003_B43Eu32, 0xA003_ABE8u32, 0xA07B_1B30u32),
        CameraModel::Dp2m => (0xA003_BC3Au32, 0xA016_83CCu32, 0xA001_C87Cu32, 0xA003_B20Au32, 0xA003_A9B4u32, 0xA07B_13E0u32),
        CameraModel::Dp3m => (0xA003_C14Cu32, 0xA016_88C0u32, 0xA001_CD28u32, 0xA003_B728u32, 0xA003_AED6u32, 0xA07B_1F10u32),
    };

    // 1. Single-site CaptureExec NV+0x411 hook binding
    let hook_va = b.sym("shutter_mode_hook");
    r.eq(
        (b.stock.bl_target(site), b.img.bl_target(site)),
        (Some(old_getter), Some(hook_va)),
        format!("CaptureExec shutter BL @ {site:#x}: stock {old_getter:#x} -> shutter_mode_hook"),
    );

    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();

    // 2. Verify stock_flash_active() ROM helper semantics (0 iff flash_state == 1 detached; 1 for 0/2/3)
    let mut flash_res = Vec::new();
    for raw in [0u8, 1, 2, 3] {
        m.w8(s.flash_state, raw);
        flash_res.push(m.call(flash_fn | 1, &[])?);
    }
    r.eq(
        flash_res,
        vec![1, 0, 1, 1],
        "stock_flash_active() returns 0 iff flash_state == 1 (detached/off), 1 for uninit/charging/ready",
    );

    // 3. Exhaustive shutter_mode_hook behavior across shutter_type x flash_state x stock NV+0x411
    let nv_em = addrs["shutter_type"];
    let nv_411 = s.nv_block + 0x411;
    let mut bad_shut = Vec::new();
    for st in [0u32, 1] {
        m.call(b.sym("nv_set_shutter_type"), &[st])?;
        for fl in [0u8, 1, 2, 3] {
            m.w8(s.flash_state, fl);
            for stock_m in [0u8, 1, 2, 3] {
                m.w8(nv_411, stock_m);
                let got = m.call(hook_va, &[])?;
                let exp = if st == 1 && fl == 1 { 3u32 } else { u32::from(stock_m) };
                let after_411 = m.u8(nv_411);
                if got != exp || after_411 != stock_m {
                    bad_shut.push((st, fl, stock_m, got, exp, after_411));
                }
            }
        }
    }
    // Corrupt NV_EXIF_META (> 0x8F) fails closed to untouched stock NV+0x411
    m.w8(s.flash_state, 1);
    m.w8(nv_411, 0);
    for bad_em in [0x98u8, 0xFFu8] {
        m.w8(nv_em, bad_em);
        let got = m.call(hook_va, &[])?;
        if got != 0 || m.u8(nv_411) != 0 {
            bad_shut.push((u32::from(bad_em), 1, 0, got, 0, m.u8(nv_411)));
        }
    }
    r.eq(
        bad_shut,
        vec![],
        "shutter_mode_hook returns 3 iff Electronic && flash inactive, preserves stock NV+0x411 otherwise, fails closed on corrupt NVRAM",
    );

    // 4. Execute real stock CaptureExec branch slice (site -> RollingShutter vs MechShutter)
    let path_hit = Rc::new(RefCell::new(Vec::<u8>::new()));
    let hit_r = Rc::clone(&path_hit);
    m.stub_on(rolling_fn | 1, move |_| {
        hit_r.borrow_mut().push(b'R');
        Some(0)
    });
    let hit_m = Rc::clone(&path_hit);
    m.stub_on(mech_fn | 1, move |_| {
        hit_m.borrow_mut().push(b'M');
        Some(0)
    });
    let mut cap_cases = Vec::new();
    for (st, fl, stock_m, exp_hit, exp_cs2) in [
        (0u32, 1u8, 0u8, b'M', 2u8), // Mechanical + flash off -> MechShutter (CS[+2]=2)
        (1u32, 1u8, 0u8, b'R', 1u8), // electronic + flash off -> RollingShutter (CS[+2]=1)
        (1u32, 3u8, 0u8, b'M', 2u8), // Electronic + flash ready -> fallback MechShutter (CS[+2]=2)
        (1u32, 2u8, 0u8, b'M', 2u8), // Electronic + flash charging -> fallback MechShutter (CS[+2]=2)
        (1u32, 0u8, 0u8, b'M', 2u8), // Electronic + flash uninit -> fail-safe MechShutter (CS[+2]=2)
    ] {
        path_hit.borrow_mut().clear();
        m.w8(nv_em, 0);
        m.call(b.sym("nv_set_shutter_type"), &[st])?;
        m.w8(s.flash_state, fl);
        m.w8(nv_411, stock_m);
        m.w8(cap_state + 2, 2); // stock pre-sets CS[+2]=2 (fast) or 5 (slow) before BL
        // Stop right after either BL RollingShutter (site + 0x2A) or BL MechShutter (site + 0x58)
        let stop_va = if exp_hit == b'R' { site + 0x2A } else { site + 0x58 };
        m.run_slice(site, stop_va, 1_000_000, STACK.1, &[(4, SCRATCH), (5, cap_state), (6, 5), (7, 2)])?;
        let got_hit = path_hit.borrow().first().copied().unwrap_or(0);
        let got_cs2 = m.u8(cap_state + 2);
        if got_hit != exp_hit || got_cs2 != exp_cs2 {
            cap_cases.push((st, fl, got_hit, exp_hit, got_cs2, exp_cs2));
        }
    }
    r.eq(
        cap_cases,
        vec![],
        "CaptureExec stock branch routes Electronic+flash-off -> RollingShutter (CS[+2]=1) and Mechanical/flash-active -> MechShutter",
    );

    // 5. Screen 0x25 (Lens & Shutter): verify menu labels, all 4 toggles, wrap, cancel, and persistence
    let mut sm = Machine::new(&b.img, 0);
    sm.load_nv_defaults();
    let ls_ptr = sm.menu_table(MENU_LENS_SHUTTER)?;
    let ls_rows = read_rows_mach(&sm, ls_ptr, 8);
    let ls_titles: Vec<Option<String>> = ls_rows.iter().map(|row| sm.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let st_ptr = sm.menu_table(MENU_SHUTTER_TYPE)?;
    let st_rows = read_rows_mach(&sm, st_ptr, 8);
    let st_labels: Vec<Option<String>> = st_rows.iter().map(|row| sm.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    let ld_ptr = sm.menu_table(MENU_LENS_DIST)?;
    let ld_rows = read_rows_mach(&sm, ld_ptr, 8);
    let ld_labels: Vec<Option<String>> = ld_rows.iter().map(|row| sm.ui_string(row.sid(), 0)).collect::<Result<_, _>>()?;
    r.eq(
        (
            ls_titles.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
            st_labels.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
            ld_labels.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
        ),
        (
            vec![
                Some("Vignetting"),
                Some("Distortion Correction"),
                Some("Shutter Mode"),
                Some("Long Exposure NR"),
                Some("Lateral CA"),
                Some("Auto Horizon"),
                Some("Long Exp Timer"),
            ],
            vec![Some("Mechanical"), Some("Electronic")],
            vec![Some("On"), Some("Off")],
        ),
        "Screen 0x25 MENU_LENS_SHUTTER rows & Shutter Mode / Distortion Correction labels match native Sigma contract",
    );

    // Stub OSD draw / screen post routines and drive lens_shutter_screen directly
    let posts = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let drawn_rows = Rc::new(RefCell::new(Vec::<(u32, u32, String, String, u32)>::new()));
    let title_seen = Rc::new(RefCell::new(String::new()));
    let commits = Rc::new(std::cell::Cell::new(0u32));
    {
        let p = Rc::clone(&posts);
        sm.stub_on(b.sym("stock_screen_post"), move |cpu| {
            p.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_osd_clear_bg"), |_| Some(0));
    {
        let t = Rc::clone(&title_seen);
        sm.stub_on(b.sym("stock_draw_title_bar"), move |cpu| {
            let mut va = cpu.r[0];
            let mut s = String::new();
            while s.len() < 64 {
                let ch = cpu.r8(va);
                if ch == 0 { break; }
                s.push(ch as char);
                va += 1;
            }
            *t.borrow_mut() = s;
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_qs_draw_bar_bg"), |_| Some(0));
    {
        let dr = Rc::clone(&drawn_rows);
        sm.stub_on(b.sym("stock_draw_menu_row"), move |cpu| {
            let read_cstr = |mut va: u32| -> String {
                if va == 0 { return String::new(); }
                let mut out = String::new();
                while out.len() < 64 {
                    let ch = cpu.r8(va);
                    if ch == 0 { break; }
                    out.push(ch as char);
                    va += 1;
                }
                out
            };
            let idx = cpu.r[0];
            let sel = cpu.r[1];
            let sp = cpu.r[13];
            let lbl = read_cstr(cpu.r32(sp));
            let val = read_cstr(cpu.r32(sp + 4));
            let open = cpu.r32(sp + 16);
            dr.borrow_mut().push((idx, sel, lbl, val, open));
            Some(0)
        });
    }
    sm.stub_on(b.sym("stock_draw_picker"), |_| Some(0));
    {
        let c = Rc::clone(&commits);
        sm.stub_on(b.sym("stock_osd_commit"), move |_| {
            c.set(c.get() + 1);
            Some(0)
        });
    }

    let ls_open = b.sym("lens_shutter_screen_open");
    let ls_scr = b.sym("lens_shutter_screen");
    sm.call(ls_open, &[])?;
    r.eq(posts.borrow().clone(), vec![(1, 0x25)], "lens_shutter_screen_open posts SCREEN_LENS_SHUTTER (0x25)");
    posts.borrow_mut().clear();

    // Open Screen 0x25 (msg=4, arg=0) -> renders title "Lens & Shutter" and all 6 rows
    sm.call(ls_scr, &[4, 0])?;
    let init_rows: Vec<(u32, u32, String, String)> = drawn_rows
        .borrow()
        .iter()
        .map(|(i, sel, l, v, _)| (*i, *sel, l.clone(), v.clone()))
        .collect();
    r.eq(
        (title_seen.borrow().clone(), init_rows),
        (
            "Lens & Shutter".to_owned(),
            vec![
                (0, 1, "Vignetting".to_owned(), "Off".to_owned()),
                (1, 0, "Distortion Correction".to_owned(), "On".to_owned()),
                (2, 0, "Shutter Mode".to_owned(), "Mechanical".to_owned()),
                (3, 0, "Long Exposure NR".to_owned(), "Auto".to_owned()),
                (4, 0, "Lateral CA".to_owned(), "On".to_owned()),
                (5, 0, "Auto Horizon".to_owned(), "Off".to_owned()),
            ],
        ),
        "Screen 0x25 open draws title 'Lens & Shutter' and all 6 default rows",
    );

    // Refresh (msg=4, arg=2) redraws cleanly
    let c_before = commits.get();
    sm.call(ls_scr, &[4, 2])?;
    r.check(commits.get() > c_before, "Screen 0x25 refresh (4, 2) commits OSD");

    // wrap test: up from row 0 wraps to row 6 (scrolled slot 5 = Long Exp Timer); down wraps back to row 0
    drawn_rows.borrow_mut().clear();
    sm.call(ls_scr, &[5, 2])?;
    let sel_after_up = drawn_rows.borrow().iter().find(|r| r.1 == 1).map(|r| (r.0, r.2.clone()));
    drawn_rows.borrow_mut().clear();
    sm.call(ls_scr, &[5, 3])?;
    let sel_after_down = drawn_rows.borrow().iter().find(|r| r.1 == 1).map(|r| (r.0, r.2.clone()));
    r.eq(
        (sel_after_up, sel_after_down),
        (Some((5, "Long Exp Timer".to_owned())), Some((0, "Vignetting".to_owned()))),
        "Screen 0x25 Up/Down scrolls and wraps cleanly between row 0 (Vignetting) and row 6 (Long Exp Timer)",
    );

    // Toggle all 4 rows via picker keys (plus cancel check on Row 2)
    // Row 0 (Lens Vignette): OK -> Up x2 (-2 = val 5) -> OK
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 2])?;
    sm.call(ls_scr, &[5, 2])?;
    sm.call(ls_scr, &[5, 1])?;
    // Row 1 (Lens Distortion): Down -> OK -> Down (On = 1) -> OK
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    // Row 2 (Shutter Type): Down -> OK -> Down (Electronic = 1) -> OK; then re-open, Down, Left (cancel -> stays 1)
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 4])?; // Left cancels picker
    // Row 3 (Long Exp NR): Down -> OK -> Down (Off = 1) -> OK
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    sm.call(ls_scr, &[5, 3])?;
    sm.call(ls_scr, &[5, 1])?;
    // Menu pops screen (3, 0)
    sm.call(ls_scr, &[5, 6])?;

    let nv_efx = addrs["vignette"];
    let got_efx_vig = (sm.u8(nv_efx) >> 5) & 7;
    let got_em = sm.u8(nv_em);
    let got_df = sm.u8(s.nv_block + 0x40B);
    let got_411 = sm.u8(nv_411);
    r.eq(
        (got_efx_vig, got_em, got_df, got_411, posts.borrow().clone()),
        (5, 0x0E, 3, 0, vec![(3, 0)]),
        "Screen 0x25 toggles all 4 settings (vig=-2, dist=On, shutter=Electronic, NR=Off -> NV+0x40B=3, NV+0x411=0) and MENU pops",
    );

    // Persistence check: qs_sanitize_nv preserves valid NV_EXIF_META (0x00..=0x8F) & clears >0x8F (0x9E -> 0)
    sm.call(b.sym("qs_sanitize_nv"), &[s.nv_block])?;
    let after_valid_san = sm.u8(nv_em);
    sm.w8(nv_em, 0x9E);
    sm.call(b.sym("qs_sanitize_nv"), &[s.nv_block])?;
    let after_bad_san = sm.u8(nv_em);
    r.eq(
        (after_valid_san, after_bad_san),
        (0x0E, 0x00),
        "qs_sanitize_nv preserves valid NV_EXIF_META (0x00..=0x8F) and clears corrupt >0x8F",
    );

    Ok(())
}

fn check_fast_electronic_shutter(b: &Build, r: &mut Report, addrs: &BTreeMap<String, u32>) -> Result<(), String> {
    let s = b.img.stock();
    let (
        tv_tbl_stock, tv_tbl_lit1, tv_flt_stock, tv_flt_lit,
        tv_scan1, tv_scan5, tv_dial_cmp30,
        ae_state, clk_state, img_state,
        nv_get_tv, nv_set_tv, nv_get_av, cap_av_idx,
        mech_fn, roll_fn, us_rows_fn, row_pclk_fn, iso_dgain_fn,
    ) = match b.img.model {
        CameraModel::Dp1m => (
            0xA017_7604u32, 0xA000_D7D0u32, 0xA027_B9D8u32, 0xA003_F36Cu32,
            0xA000_D68Eu32, 0xA000_DE36u32, 0xA003_F00Eu32,
            0xA080_0F60u32, 0xA080_7938u32, 0xA080_75B8u32,
            0xA016_7BADu32, 0xA016_7DA5u32, 0xA016_7DC1u32, 0xA07B_1B30u32,
            0xA003_ABE8u32, 0xA003_B43Eu32, 0xA001_6134u32, 0xA001_6078u32, 0xA001_49A2u32,
        ),
        CameraModel::Dp2m => (
            0xA017_7420u32, 0xA000_D7DCu32, 0xA027_B378u32, 0xA003_F158u32,
            0xA000_D6A2u32, 0xA000_DE4Au32, 0xA003_EDFAu32,
            0xA080_08F8u32, 0xA080_72D0u32, 0xA080_6F50u32,
            0xA016_7995u32, 0xA016_7B8Du32, 0xA016_7BA9u32, 0xA07B_13E0u32,
            0xA003_A9B4u32, 0xA003_B20Au32, 0xA001_60F4u32, 0xA001_6038u32, 0xA001_4962u32,
        ),
        CameraModel::Dp3m => (
            0xA017_79E0u32, 0xA000_D7C4u32, 0xA027_BDB8u32, 0xA003_F668u32,
            0xA000_D68Au32, 0xA000_DE32u32, 0xA003_F30Au32,
            0xA080_3580u32, 0xA080_9F58u32, 0xA080_9BD8u32,
            0xA016_7ED7u32, 0xA016_80CFu32, 0xA016_80E9u32, 0xA07B_1F10u32,
            0xA003_AED6u32, 0xA003_B728u32, 0xA001_612Cu32, 0xA001_6070u32, 0xA001_499Au32,
        ),
    };

    // 1. Static table identity: tv_tbl_ext[0..49] == stock tv_tbl_49, tv_float_tbl_ext[0..52] == stock tv_float_tbl
    let ext_tbl = b.img.u32(tv_tbl_lit1);
    let ext_flt = b.img.u32(tv_flt_lit);
    let tbl_prefix_eq = b.img.rd(ext_tbl, 49 * 20) == b.stock.rd(tv_tbl_stock, 49 * 20);
    let flt_prefix_eq = b.img.rd(ext_flt, 52 * 4) == b.stock.rd(tv_flt_stock, 52 * 4);
    let ext_last_id = b.img.u16(ext_tbl + 54 * 20 + 8);
    let ext_last_den = b.img.u32(ext_tbl + 54 * 20 + 16);
    let ext_flt_tail = [b.img.u32(ext_flt + 52 * 4), b.img.u32(ext_flt + 53 * 4), b.img.u32(ext_flt + 54 * 4)];
    r.eq(
        (tbl_prefix_eq, flt_prefix_eq, ext_last_id, ext_last_den, ext_flt_tail),
        (true, true, 0x36, 8000, [0x394B_2FF5, 0x3921_4518, 0x3900_0000]),
        "Pillar A tables: tv_tbl_ext[0..49] & tv_float_tbl_ext[0..52] bit-identical to stock; extended through 0x36 (1/8000s)",
    );

    // 2. Emulated tv_idx_to_code (0xA00016BA), tv_idx_to_q16 (0xA00017D2), q16_to_tv_idx, ae_tv_to_q16, exif_tv_rat_hook
    let mut m = Machine::new(&b.img, 0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    let mut sw_bad = Vec::new();
    for idx in 0x00u32..=0x37 {
        let gc = m.call(0xA000_16BB, &[idx])?;
        let sc = ms.call(0xA000_16BB, &[idx])?;
        let gq = m.call(0xA000_17D3, &[idx])?;
        let sq = ms.call(0xA000_17D3, &[idx])?;
        let exp_c = if idx == 0x36 { 0xA0 } else { sc };
        let exp_q = if idx == 0x36 { 0x000D_0000 } else { sq };
        if gc != exp_c || gq != exp_q {
            sw_bad.push((idx, gc, exp_c, gq, exp_q));
        }
    }
    let q16_to_idx_fn = (tv_scan1 - 0x2A) | 1;
    let tv_to_q16_fn = (tv_scan5 - 0x24) | 1;
    let mut scan_rt = Vec::new();
    for idx in [0x00u32, 0x0F, 0x2E, 0x30, 0x31, 0x33, 0x35, 0x36] {
        let q = m.call(tv_to_q16_fn, &[idx])?;
        let back = m.call(q16_to_idx_fn, &[q])?;
        if back != idx {
            scan_rt.push((idx, q, back));
        }
    }
    let overflow_idx = m.call(q16_to_idx_fn, &[0x0010_0000])?;
    r.eq(
        (sw_bad, scan_rt, overflow_idx),
        (vec![], vec![], 0x36),
        "Pillar A codecs: tv_idx_to_code/q16 (0x36 -> 0xA0 / 0xD0000), q16<->idx round-trip 0..0x36, fixed fallback 0x36",
    );

    let exif_buf = SCRATCH + 0x100;
    let exif_fn = b.sym("exif_tv_rat_hook");
    let mut exif_got = Vec::new();
    for (code, exp_den) in [(0x90u32, 2000u32), (0x98, 4000), (0x9B, 5000), (0x9D, 6000), (0xA0, 8000)] {
        m.cpu.w32(exif_buf, 0xFFFF_FFFF);
        m.cpu.w32(exif_buf + 4, 0x0000_00A5);
        m.call(exif_fn, &[code, exif_buf])?;
        let num = m.u16(exif_buf) as u32;
        let w4 = m.u32(exif_buf + 4);
        exif_got.push((code, num, w4 >> 8, w4 & 0xFF, exp_den));
    }
    r.check(
        exif_got.iter().all(|&(_, num, den, lo, exp_den)| num == 1 && den == exp_den && lo == 0xA5),
        format!("exif_tv_rat_hook writes exact 1/2000..1/8000 packed rationals while preserving low byte: {exif_got:?}"),
    );

    // 3. Mechanical & Electronic+Flash strict safety vs Electronic unlocked (clamp_tv, clamp_av, ae_max_tv, p_prog, dial_inc)
    let nv_em = addrs["shutter_type"];
    let clamp_tv_hk = b.sym("es_clamp_tv_by_av");
    let clamp_av_hk = b.sym("es_clamp_av_by_tv");
    let ae_max_hk = b.sym("es_ae_get_max_tv");
    let ae_p_hk = b.sym("es_ae_p_prog_tv");
    let dial_inc_fn = (tv_dial_cmp30 - 0x14) | 1;
    let tmp_va = SCRATCH + 0x200;

    // Mechanical (st=0, fl=1) and Electronic+Flash (st=1, fl=3) must preserve ALL stock mechanical blade caps!
    let mut mech_bad = Vec::new();
    for (st, fl) in [(0u32, 1u8), (1u32, 3u8)] {
        m.w8(nv_em, (st as u8) << 3);
        m.w8(s.flash_state, fl);
        m.w8(ae_state, 2); // A mode (stock clamp_tv_by_av returns 2 on upper clamp)
        for (av_id, exp_tv) in [(0u32, 0x000A_5555u32), (3, 0x000A_AAAA), (6, 0x000B_0000)] {
            m.cpu.w32(tmp_va, 0x000D_0000); // request 1/8000s
            let clamped = m.call(clamp_tv_hk, &[av_id, tmp_va])?;
            let got_tv = m.u32(tmp_va);
            if clamped != 2 || got_tv != exp_tv {
                mech_bad.push((st, fl, av_id, clamped, got_tv, exp_tv));
            }
        }
        m.w8(ae_state, 3); // S mode (stock clamp_av_by_tv enforces aperture floor in M=1 / S=3)
        m.cpu.w32(tmp_va, 0x0003_0000); // f/2.8
        let av_clamped = m.call(clamp_av_hk, &[0x30, tmp_va])?;
        if av_clamped != 1 || m.u32(tmp_va) != 0x0005_0000 {
            mech_bad.push((st, fl, 0x30, av_clamped, m.u32(tmp_va), 0x0005_0000));
        }
        let max1 = m.call(ae_max_hk, &[1])?;
        let max0 = m.call(ae_max_hk, &[0])?;
        if max1 != 0x000B_2AAA || max0 != 0x0013_2AAA {
            mech_bad.push((st, fl, 99, max1, max0, 0x000B_2AAA));
        }
        let ptv = m.call(ae_p_hk, &[7, 0, 0x0015_0000])?;
        if ptv > 0x000B_0000 {
            mech_bad.push((st, fl, 98, ptv, 0, 0x000B_0000));
        }
    }
    r.eq(
        mech_bad,
        vec![],
        "Pillar A safety: Mechanical & Electronic+Flash preserve exact stock leaf-blade limits (1/1250@f/2.8, 1/1600@f/4, 1/2000@f/5.6)",
    );

    // Electronic + flash off (st=1, fl=1): unlocks f/2.8..f/16 up to 1/8000s (0x36)
    m.w8(nv_em, 0x08);
    m.w8(s.flash_state, 1);
    m.w8(ae_state, 2); // A mode
    m.cpu.w32(tmp_va, 0x000D_0000);
    let es_ok_c = m.call(clamp_tv_hk, &[0, tmp_va])?;
    let es_ok_v = m.u32(tmp_va);
    m.cpu.w32(tmp_va, 0x000D_2AAA);
    let es_hi_c = m.call(clamp_tv_hk, &[0, tmp_va])?;
    let es_hi_v = m.u32(tmp_va);
    m.w8(ae_state, 3); // S mode
    m.cpu.w32(tmp_va, 0x0003_0000);
    let es_av_c = m.call(clamp_av_hk, &[0x36, tmp_va])?;
    let es_av_v = m.u32(tmp_va);
    let es_max1 = m.call(ae_max_hk, &[1])?;
    let es_max0 = m.call(ae_max_hk, &[0])?;
    let es_ptv20 = m.call(ae_p_hk, &[7, 0, 0x0014_0000])?;
    let es_ptv21 = m.call(ae_p_hk, &[7, 0, 0x0015_0000])?;
    r.eq(
        (es_ok_c, es_ok_v, es_hi_c, es_hi_v, es_av_c, es_av_v, es_max1, es_max0, es_ptv20, es_ptv21),
        (0, 0x000D_0000, 2, 0x000D_0000, 0, 0x0003_0000, 0x000D_2AAA, 0x0015_2AAA, 0x000C_0000, 0x000D_0000),
        "Pillar A Electronic mode: f/2.8 unlocked to 1/8000s (0xD0000), AE max=0xD2AAA/0x152AAA, P-mode EV20->1/4000, EV21->1/8000",
    );

    // Real ROM tv_dial_inc stepping through tv_dial_inc_hook + tv_float_tbl_ext
    let mut dm = Machine::new(&b.img, 0);
    dm.load_nv_defaults();
    dm.stub_on(b.sym("stock_ae_solve_ui"), |_| Some(0));
    dm.w8(s.flash_state, 1);
    // Mechanical: dial from 0x30 stays stuck at 0x30
    dm.w8(nv_em, 0x00);
    dm.call(nv_set_tv, &[0x30])?;
    dm.call(dial_inc_fn, &[])?;
    let dial_mech_30 = dm.call(nv_get_tv, &[])?;
    // Electronic: dial from 0x30 steps cleanly 0x31..0x36 and stops at 0x36
    dm.w8(nv_em, 0x08);
    let mut dial_es_seq = Vec::new();
    for _ in 0..8 {
        dm.call(dial_inc_fn, &[])?;
        dial_es_seq.push(dm.call(nv_get_tv, &[])?);
    }
    r.eq(
        (dial_mech_30, dial_es_seq),
        (0x30, vec![0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x36, 0x36]),
        "Real ROM tv_dial_inc: stops at 0x30 (1/2000s) in Mechanical, steps 0x31..0x36 (1/8000s) and stops at 0x36 in Electronic",
    );

    // 4. Two-Layer Mechanical Leaf-Shutter Safety Clamp
    // Layer 1a: toggling nv_set_shutter_type(0) immediately clamps 0x36 to 0x2E/0x2F/0x30 by Av (and leaves Bulb 0x37 untouched!)
    let mut l1_got = Vec::new();
    let cur_av = Rc::new(std::cell::Cell::new(0u32));
    {
        let ca = Rc::clone(&cur_av);
        dm.stub_on(nv_get_av, move |_| Some(ca.get()));
    }
    for (av, start_tv, exp_tv) in [(0u32, 0x36u32, 0x2Eu32), (3, 0x36, 0x2F), (6, 0x36, 0x30), (0, 0x37, 0x37)] {
        cur_av.set(av);
        dm.w8(nv_em, 0x08);
        dm.w8(s.flash_state, 1);
        dm.call(nv_set_tv, &[start_tv])?;
        dm.call(b.sym("nv_set_shutter_type"), &[0])?;
        l1_got.push((av, start_tv, dm.call(nv_get_tv, &[])?, exp_tv));
    }
    // Layer 1b: hot-plugging flash while in Electronic 1/8000s @ f/2.8 -> ae_ui_enter_hook clamps to 0x2E immediately
    cur_av.set(0);
    dm.w8(nv_em, 0x08);
    dm.w8(s.flash_state, 1);
    dm.call(nv_set_tv, &[0x36])?;
    dm.w8(s.flash_state, 3); // flash attached!
    dm.call(b.sym("ae_ui_enter_hook"), &[])?;
    let flash_clamped = dm.call(nv_get_tv, &[])?;
    r.check(
        l1_got.iter().all(|&(_, _, got, exp)| got == exp) && flash_clamped == 0x2E,
        format!("Layer 1 mech safety clamp: nv_set_shutter_type(0)={l1_got:?}, flash hot-plug={flash_clamped:#x}"),
    );

    // Layer 2: mech_shutter_gate hard-clamps forged meta[0xF36] = 0xA0 before MechShutterExec
    let mut gm = Machine::new(&b.img, 0);
    gm.load_nv_defaults();
    let job_va = SCRATCH + 0x1000;
    let meta_a = SCRATCH + 0x2000;
    let meta_b = SCRATCH + 0x4000;
    gm.cpu.w32(job_va + 100, meta_a);
    let seen_mech_code = Rc::new(RefCell::new(Vec::<u8>::new()));
    {
        let sc = Rc::clone(&seen_mech_code);
        gm.stub_on(mech_fn | 1, move |cpu| {
            let meta = cpu.r32(cpu.r[0] + 100);
            sc.borrow_mut().push(cpu.r8(meta + 0xF36));
            Some(0)
        });
    }
    let mut l2_got = Vec::new();
    for (av, exp_code, exp_den, exp_us) in [(0u8, 0x8Bu8, 1250u32, 750u32), (3, 0x8D, 1600, 630), (6, 0x90, 2000, 490)] {
        seen_mech_code.borrow_mut().clear();
        gm.w8(cap_av_idx, av);
        gm.w8(meta_a + 0xF36, 0xA0); // forged 1/8000s!
        gm.cpu.w32(meta_a + 0xF74, 0x0000_005A);
        gm.cpu.w32(meta_a + 0x48, 120);
        gm.call(b.sym("mech_shutter_gate"), &[job_va])?;
        let passed = seen_mech_code.borrow().first().copied().unwrap_or(0);
        let rat_den = gm.u32(meta_a + 0xF74) >> 8;
        let mirror_den = gm.u32(meta_a + 0xF4C) >> 8;
        let us = gm.u32(meta_a + 0x48);
        l2_got.push((av, passed == exp_code && rat_den == exp_den && mirror_den == exp_den && us == exp_us));
    }
    r.eq(
        l2_got,
        vec![(0, true), (3, true), (6, true)],
        "Layer 2 mech_shutter_gate: hard-clamps forged 1/8000s (0xA0) to 0x8B/0x8D/0x90 + refreshes EXIF & exp_us before MechShutterExec",
    );

    // 5. Sub-row ceil + per-shot burst-safe roll_ring + m5_dgain_hook / qv_dgain_hook photometric accuracy (< 0.005 EV)
    let us_rows_hk = b.sym("us_to_exp_rows_hook");
    let roll_wrap = b.sym("roll_shutter_wrap");
    let m5_dg_hk = b.sym("m5_dgain_hook");
    let qv_dg_hk = b.sym("qv_dgain_hook");
    let rows_out_va = SCRATCH + 0x500;
    let rgb_va = SCRATCH + 0x520;
    let stock_rgb_va = SCRATCH + 0x540;
    let stock_us_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let su = Rc::clone(&stock_us_calls);
        gm.stub_on(us_rows_fn | 1, move |cpu| {
            su.set(su.get() + 1);
            cpu.w32(cpu.r[0], 999);
            Some(0)
        });
    }
    // Cold-boot dirty-.bss guard: before fast_shutter_boot_reset() (during WaitLVStabilization),
    // unzeroed payload .bss (0xFF) MUST NOT cause us_to_exp_rows_hook to dereference roll_active_meta!
    if let (Some(am), Some(mag)) = (b.syms.get("roll_active_meta"), b.syms.get("roll_active_magic")) {
        gm.cpu.w32(am.va(), 0xFFFF_FFFF);
        gm.cpu.w32(mag.va(), 0xFFFF_FFFF);
        gm.call(us_rows_hk, &[rows_out_va, 8000, 1])?;
        r.eq(
            (stock_us_calls.get(), gm.u32(rows_out_va)),
            (1, 999),
            "Cold-boot dirty-.bss safety: us_to_exp_rows_hook ignores 0xFFFFFFFF roll_active_meta before labels_boot()",
        );
        stock_us_calls.set(0);
    }
    gm.call(b.sym("fast_shutter_boot_reset"), &[])?;
    // Initialize F20 64 MHz full-res still readout state so real ROM stock_row_pclk(1) returns 4521
    gm.w8(clk_state + 8, 1);
    gm.w8(img_state + 3, 0);
    gm.w8(img_state + 9, 1);
    let pclk1 = gm.call(row_pclk_fn | 1, &[1])?;
    // Live View call (roll_active_meta == NULL) delegates to stock_us_to_exp_rows
    gm.call(us_rows_hk, &[rows_out_va, 120, 1])?;
    let lv_delegated = (stock_us_calls.get(), gm.u32(rows_out_va));
    r.eq(
        (pclk1, lv_delegated),
        (4521, (1, 999)),
        "stock_row_pclk(1)==4521; us_to_exp_rows_hook delegates Live View (outside RollingShutter) to stock",
    );

    // Wire stock_rolling_shutter stub to invoke us_to_exp_rows_hook inside roll_shutter_wrap
    let stub_exp_us = Rc::new(std::cell::Cell::new(0u32));
    {
        let se = Rc::clone(&stub_exp_us);
        gm.stub_on(roll_fn | 1, move |cpu| {
            // Invoke us_to_exp_rows_hook(rows_out_va, exp_us, 1) directly from inside RollingShutter!
            let saved_r = cpu.r;
            let saved_flags = (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb);
            cpu.r[0] = rows_out_va;
            cpu.r[1] = se.get();
            cpu.r[2] = 1;
            cpu.r[14] = END | 1;
            cpu.branch_exchange(us_rows_hk | 1);
            let _ = cpu.run(END, 100_000);
            cpu.r = saved_r;
            (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb) = saved_flags;
            Some(0)
        });
    }
    let call_dgain_tramp = |mach: &mut Machine, hk: u32, meta_reg: usize, meta_va: u32, iso: u32| -> Result<[u16; 3], String> {
        let sp = STACK.1 - 0x400;
        mach.cpu.r[0] = rgb_va;
        mach.cpu.r[1] = iso;
        mach.cpu.r[meta_reg] = meta_va;
        mach.cpu.r[13] = sp;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(hk | 1);
        mach.cpu.run(END, 100_000)?;
        Ok([mach.u16(rgb_va), mach.u16(rgb_va + 2), mach.u16(rgb_va + 4)])
    };

    let speeds: &[(u8, u32, f64, u32)] = &[
        (0x88, 980, 976.5625, 14),
        (0x8B, 780, 775.09375, 11),
        (0x8D, 620, 615.203125, 9),
        (0x90, 490, 488.28125, 7),
        (0x93, 380, 387.546875, 6),
        (0x95, 320, 307.59375, 5),
        (0x98, 240, 244.140625, 4),
        (0x9B, 190, 193.78125, 3),
        (0x9D, 160, 153.796875, 3),
        (0xA0, 120, 122.078125, 2),
    ];
    let mut max_ev_err = 0.0f64;
    let mut dg_bad = Vec::new();
    for &(code, exp_us, target_us, exp_rows) in speeds {
        gm.w8(meta_a + 0xF36, code);
        gm.cpu.w32(job_va + 100, meta_a);
        stub_exp_us.set(exp_us);
        gm.call(roll_wrap, &[job_va])?;
        let got_rows = gm.u32(rows_out_va);
        if got_rows != exp_rows {
            dg_bad.push((code, 0u32, got_rows, exp_rows));
        }
        for &iso in &[50u32, 100, 400, 1600, 6400] {
            gm.call(iso_dgain_fn | 1, &[stock_rgb_va, iso])?;
            let stock_r = gm.u16(stock_rgb_va) as u32;
            let m5_rgb = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, iso)?;
            let qv_rgb = call_dgain_tramp(&mut gm, qv_dg_hk, 6, meta_a, iso)?;
            let exp_b = (((m5_rgb[0] as u32) + 1) >> 1) - 1;
            if m5_rgb != qv_rgb || m5_rgb[0] != m5_rgb[1] || m5_rgb[2] as u32 != exp_b {
                dg_bad.push((code, iso, m5_rgb[0] as u32, exp_b));
            }
            let act_us = (got_rows as f64) * (4521.0 / 64.0);
            let ratio = (act_us * (m5_rgb[0] as f64 + 1.0)) / (target_us * (stock_r as f64 + 1.0));
            let ev_err = ratio.log2().abs();
            if ev_err > max_ev_err {
                max_ev_err = ev_err;
            }
        }
    }
    r.check(
        dg_bad.is_empty() && max_ev_err < 0.005,
        format!("Sub-row ceil + FPGA DGAIN across 1/1000..1/8000s x ISO 50..6400: max error {max_ev_err:.5} EV (< 0.005 EV), bad={dg_bad:?}"),
    );

    // Burst-safe per-shot isolation: interleave meta_a (1/8000s) and meta_b (1/2000s), then clear meta_a via mech_shutter_gate
    gm.w8(meta_a + 0xF36, 0xA0);
    gm.cpu.w32(job_va + 100, meta_a);
    stub_exp_us.set(120);
    gm.call(roll_wrap, &[job_va])?;
    gm.w8(meta_b + 0xF36, 0x90);
    gm.cpu.w32(job_va + 100, meta_b);
    stub_exp_us.set(490);
    gm.call(roll_wrap, &[job_va])?;
    let burst_a = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    let burst_b = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_b, 400)?;
    // Now reuse meta_a in Mechanical mode -> mech_shutter_gate resets meta_a to 1.0x unscaled!
    gm.w8(cap_av_idx, 6);
    gm.w8(meta_a + 0xF36, 0x90);
    gm.cpu.w32(job_va + 100, meta_a);
    gm.call(b.sym("mech_shutter_gate"), &[job_va])?;
    let after_mech_a = call_dgain_tramp(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    gm.call(iso_dgain_fn | 1, &[stock_rgb_va, 400])?;
    let stock_400 = [gm.u16(stock_rgb_va), gm.u16(stock_rgb_va + 2), gm.u16(stock_rgb_va + 4)];
    r.check(
        burst_a[0] < burst_b[0] && burst_b[0] < stock_400[0] && after_mech_a == stock_400,
        format!("Burst-safe roll_ring: meta_a(1/8000)={burst_a:?} < meta_b(1/2000)={burst_b:?} < stock={stock_400:?}; Mech reuse restores stock {after_mech_a:?}"),
    );

    Ok(())
}
fn check_pillar_d(b: &Build, r: &mut Report) -> Result<(), String> {
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    m.call(b.sym("pillar_d_boot_reset"), &[])?;

    // 1. NVRAM bitfield persistence in cs.iq_pipe upper bits without affecting Pillar B iq_pipe_word()
    m.call(b.sym("iq_set_chroma_nr"), &[2])?;
    m.call(b.sym("iq_set_tca"), &[1])?;
    m.call(b.sym("iq_set_auto_horizon"), &[1])?;
    m.call(b.sym("iq_set_night_lv"), &[3])?;
    m.call(b.sym("iq_set_fbrk_step"), &[2])?;
    m.call(b.sym("iq_set_fbrk_count"), &[4])?;
    m.call(b.sym("iq_set_fbrk_dir"), &[2])?;
    m.call(b.sym("iq_set_ae_ettr"), &[2])?;
    let pd_rt = (
        m.call(b.sym("iq_pipe_word"), &[])?,
        m.call(b.sym("iq_get_tca"), &[])?,
        m.call(b.sym("iq_get_auto_horizon"), &[])?,
        m.call(b.sym("iq_get_night_lv"), &[])?,
        m.call(b.sym("iq_get_fbrk_step"), &[])?,
        m.call(b.sym("iq_get_fbrk_count"), &[])?,
        m.call(b.sym("iq_get_fbrk_dir"), &[])?,
        m.call(b.sym("iq_get_ae_ettr"), &[])?,
    );
    r.eq(
        pd_rt,
        (2, 1, 1, 3, 2, 4, 2, 2),
        "Pillar D NVRAM fields round-trip in cs.iq_pipe upper bits without perturbing iq_pipe_word() (0x3FF)",
    );

    // 2. Interval Timer Pro: fast floor, trampoline, busy deferral, and INF OSD formatter
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[0])?;
    let fl_mech = m.call(b.sym("intv_fast_floor"), &[4])?;
    m.call(b.sym("nv_set_shutter_type"), &[1])?; // Electronic shutter
    let fl_es_1 = m.call(b.sym("intv_fast_floor"), &[1])?;
    let fl_es_4 = m.call(b.sym("intv_fast_floor"), &[4])?;
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[1])?; // Mechanical + DF-NR Off
    let fl_nr = m.call(b.sym("intv_fast_floor"), &[1])?;
    // Exercise intv_min_sec_hook trampoline directly
    m.stub_on(b.sym("stock_intv_extra"), |_| Some(2));
    let call_min_tramp = |mach: &mut Machine, ceil_tv: u32| -> Result<(u32, u32), String> {
        mach.cpu.r[0] = ceil_tv;
        mach.cpu.r[1] = ceil_tv * 2;
        mach.cpu.r[13] = STACK.1 - 0x400;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(b.sym("intv_min_sec_hook") | 1);
        mach.cpu.run(END, 100_000)?;
        let res = mach.cpu.r[0].wrapping_add(mach.cpu.r[1]).wrapping_add(5);
        Ok((res, mach.cpu.r[1]))
    };
    m.call(b.sym("nv_set_shutter_type"), &[0])?;
    m.call(b.sym("nv_set_long_exp_nr"), &[0])?;
    let (tr_mech, tr_mech_r1) = call_min_tramp(&mut m, 4)?; // 2 + 8 + 5 = 15s stock
    m.call(b.sym("nv_set_shutter_type"), &[1])?;
    let (tr_es1, _) = call_min_tramp(&mut m, 1)?; // 1s
    let (tr_es4, _) = call_min_tramp(&mut m, 4)?; // 5s
    // Busy deferral in intv_next_shot_hook
    let next_cnt = Rc::new(std::cell::Cell::new(0u32));
    let busy_flag = Rc::new(std::cell::Cell::new(1u32));
    {
        let nc = Rc::clone(&next_cnt);
        m.stub_on(b.sym("stock_intv_next"), move |_| {
            nc.set(nc.get() + 1);
            Some(0)
        });
        let bf = Rc::clone(&busy_flag);
        m.stub_on(b.sym("stock_busy_check"), move |_| Some(bf.get()));
        m.stub_on(b.sym("stock_cap_pending_any"), |_| Some(0));
    }
    m.call(b.sym("intv_next_shot_hook"), &[])?;
    let calls_when_busy = next_cnt.get();
    busy_flag.set(0);
    m.call(b.sym("intv_next_shot_hook"), &[])?;
    let calls_when_idle = next_cnt.get();
    // Unlimited OSD counter + sprintf ("00/INF", "07/INF", "123/INF")
    let cnt_val = Rc::new(std::cell::Cell::new(0u32));
    {
        let cv = Rc::clone(&cnt_val);
        m.stub_on(b.sym("stock_intv_cnt_get"), move |_| Some(cv.get()));
    }
    let osd_inf = m.call(b.sym("intv_osd_cnt_hook"), &[])?;
    cnt_val.set(9);
    let osd_fin = m.call(b.sym("intv_osd_cnt_hook"), &[])?;
    let sbuf = SCRATCH + 0x600;
    let fmt_inf = |mach: &mut Machine, rem: u32| -> Result<String, String> {
        mach.call(b.sym("intv_osd_sprintf_hook"), &[sbuf, 0, rem, 0])?;
        let mut out = String::new();
        for i in 0..16u32 {
            let ch = mach.u8(sbuf + i);
            if ch == 0 { break; }
            out.push(ch as char);
        }
        Ok(out)
    };
    let s0 = fmt_inf(&mut m, 0xFFFF)?;
    let s7 = fmt_inf(&mut m, 0xFFFF - 7)?;
    let s123 = fmt_inf(&mut m, 0xFFFF - 123)?;
    r.eq(
        ([fl_mech, fl_es_1, fl_es_4, fl_nr, tr_mech, tr_mech_r1, tr_es1, tr_es4, calls_when_busy, calls_when_idle, osd_inf, osd_fin], [s0, s7, s123]),
        ([0, 1, 5, 1, 15, 8, 1, 5, 0, 1, 0xFFFF, 9], ["00/INF".into(), "07/INF".into(), "123/INF".into()]),
        "Pillar D Interval Timer Pro: 1s floor, ES/NR-Off trampoline, busy deferral, and INF OSD counter/formatter",
    );

    // 3. Night-Vision / Astro Focus LV: LV-only FPGA dgain, PRO LV gain, 333ms exposure clamp, free-run FramePer
    let dg_in = SCRATCH + 0x700;
    let dg_seen = Rc::new(RefCell::new(Vec::<([u16; 3], u32)>::new()));
    {
        let ds = Rc::clone(&dg_seen);
        m.stub_on(b.sym("stock_fpga_set_dgain"), move |cpu| {
            let p = cpu.r[0];
            ds.borrow_mut().push(([cpu.r16(p), cpu.r16(p + 2), cpu.r16(p + 4)], cpu.r[1]));
            Some(0)
        });
    }
    // Use real DP2M Foveon LV DGAIN ratios (R=0x07FF, G=0x07FF, B=0x03FF) to prove ratio-preserving scaling (no magenta cast)
    for (i, v) in [0x07FFu16, 0x07FF, 0x03FF].into_iter().enumerate() {
        m.cpu.w16(dg_in + (i as u32) * 2, v);
    }
    m.call(b.sym("iq_set_night_lv"), &[0])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("iq_set_night_lv"), &[1])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("iq_set_night_lv"), &[3])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 1])?;
    m.call(b.sym("nv_lv_dgain_hook"), &[dg_in, 0])?; // still capture target=0 MUST pass unmodified!
    r.eq(
        dg_seen.borrow().clone(),
        vec![
            ([0x07FF, 0x07FF, 0x03FF], 1),
            ([0x0FFE, 0x0FFE, 0x07FE], 1),
            ([0x0FFE, 0x0FFE, 0x07FE], 1),
            ([0x07FF, 0x07FF, 0x03FF], 0),
        ],
        "Pillar D Night LV FPGA dgain: ratio-preserving 2x ceiling (no magenta cast) for target=1; still target=0 untouched",
    );

    // PRO LV gain hook (ratio-preserving) + 333ms exposure clamp + FPGA_SetFramePer free-run trampolines
    let pro_va = SCRATCH + 0x720;
    for (i, v) in [0x01C8u16, 0x010A, 0x010A, 0x0000].into_iter().enumerate() {
        m.cpu.w16(pro_va + (i as u32) * 2, v);
    }
    m.call(b.sym("iq_set_night_lv"), &[2])?; // 4x (0x01C8*4 = 0x0720 <= 0x07FF -> exact 4x on all 4 channels!)
    m.cpu.r[0] = 0x016B;
    m.cpu.r[1] = 0x12345678;
    m.cpu.r[5] = pro_va;
    m.cpu.r[13] = STACK.1 - 0x400;
    m.cpu.r[14] = END | 1;
    m.cpu.branch_exchange(b.sym("nv_pro_lv_gain_hook") | 1);
    m.cpu.run(END, 100_000)?;
    let pro_got = (
        m.cpu.r[0],
        m.cpu.r[1],
        [m.u16(pro_va), m.u16(pro_va + 2), m.u16(pro_va + 4), m.u16(pro_va + 6)],
    );
    let call_exp_tramp = |mach: &mut Machine, mode: u32, r4_val: u32| -> Result<(u32, bool), String> {
        mach.call(b.sym("iq_set_night_lv"), &[mode])?;
        mach.cpu.r[4] = r4_val;
        mach.cpu.r[13] = STACK.1 - 0x400;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(b.sym("nv_lv_exp_clamp_hook") | 1);
        mach.cpu.run(END, 100_000)?;
        Ok((mach.cpu.r[0], mach.cpu.c))
    };
    let (exp_norm, c_norm) = call_exp_tramp(&mut m, 2, 200_000)?; // 200ms > 100ms -> C=1
    let (exp_astro, c_astro) = call_exp_tramp(&mut m, 3, 200_000)?; // 200ms < 333ms -> C=0
    let call_fper_tramp = |mach: &mut Machine, mode: u32| -> Result<(u32, u32), String> {
        mach.call(b.sym("iq_set_night_lv"), &[mode])?;
        mach.cpu.r[5] = 0x04;
        mach.cpu.r[13] = STACK.1 - 0x400;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(b.sym("nv_fpga_fper_hook") | 1);
        mach.cpu.run(END, 100_000)?;
        Ok((mach.cpu.r[5], mach.cpu.r[1]))
    };
    let fper_norm = call_fper_tramp(&mut m, 2)?;
    let fper_astro = call_fper_tramp(&mut m, 3)?;
    r.eq(
        (pro_got, exp_norm, c_norm, exp_astro, c_astro, fper_norm, fper_astro),
        (
            (1, 0x12345678, [0x0720, 0x0428, 0x0428, 0x05AC]),
            100_000,
            true,
            333_000,
            false,
            (0x24, 205),
            (0x84, 0),
        ),
        "Pillar D Astro LV: PRO 4x gain (0x07FF clamp + r1 preserved), 333ms exposure limit, free-run FramePer",
    );

    // 4. Im_AFN Lateral CA & Auto-Horizon cmd[0x33] packing (deadband, sign, pitch guard, ±31 clamp, bit 7=0)
    let ax_val = Rc::new(std::cell::Cell::new(0u32));
    let ay_val = Rc::new(std::cell::Cell::new(64u32));
    {
        let ax = Rc::clone(&ax_val);
        let ay = Rc::clone(&ay_val);
        m.stub_on(b.sym("stock_accel_x"), move |_| Some(ax.get()));
        m.stub_on(b.sym("stock_accel_y"), move |_| Some(ay.get()));
    }
    m.call(b.sym("iq_set_tca"), &[1])?; // Off
    m.call(b.sym("iq_set_auto_horizon"), &[0])?;
    let p_tca_off = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    m.call(b.sym("iq_set_tca"), &[0])?; // On (default)
    let p_tca_only = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    m.call(b.sym("iq_set_auto_horizon"), &[1])?;
    ax_val.set(3); // ~2.68 deg landscape -> roll_q = round(355*3/64) = 17
    let p_pos = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    ax_val.set((-3i8) as u8 as u32); // -17 -> 6-bit 0x2F
    let p_neg = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    ax_val.set(20); // >5 deg -> clamped +31
    let p_clamp = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    ax_val.set(10);
    ay_val.set(10); // pitch guard den=10 < 24 -> roll_q=0
    let p_pitch = m.call(b.sym("afn_ext_pack_byte"), &[])?;
    r.eq(
        (p_tca_off, p_tca_only, p_pos, p_neg, p_clamp, p_pitch),
        (0x00, 0x01, 0x01 | (0x11 << 1), 0x01 | (((-0x11i32 as u32) & 0x3F) << 1), 0x01 | (0x1F << 1), 0x01),
        "Pillar D afn_ext_pack_byte: default-On tca bit 0, signed 6-bit roll_q (+/-17, +/-31 clamp, pitch guard), bit 7=0",
    );

    // 5. Focus Bracketing end-to-end: Screen 0x27, fbrk_start_now, fbrk_s2_intercept, fbrk_worker (Far & Both + restore)
    let flg_events = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let moves = Rc::new(RefCell::new(Vec::<(i32, u32)>::new()));
    let caps = Rc::new(RefCell::new(Vec::<u8>::new()));
    let cur_pos = Rc::new(std::cell::Cell::new(-200i32));
    {
        let fe = Rc::clone(&flg_events);
        m.stub_on(b.sym("stock_set_flg"), move |cpu| {
            fe.borrow_mut().push((cpu.r[0], cpu.r[1]));
            Some(0)
        });
        let mv = Rc::clone(&moves);
        let cp = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_afif_move_abs"), move |cpu| {
            let target = cpu.r[0] as i32;
            mv.borrow_mut().push((target, cpu.r[1]));
            cp.set(target);
            Some(0)
        });
        let cp2 = Rc::clone(&cur_pos);
        m.stub_on(b.sym("stock_focus_get_pos"), move |_| Some(cp2.get() as u32));
        let cap_log = Rc::clone(&caps);
        let fbrk_va = b.syms.get("fbrk").map_or(0, |s| s.va());
        m.stub_on(b.sym("stock_cap_trigger"), move |cpu| {
            // fbrk.triggering (offset 8) MUST be 1 inside stock_cap_trigger() so focus_rls_ready_hook(0) passes through
            let trig = if fbrk_va != 0 { cpu.r8(fbrk_va + 8) } else { 1 };
            cap_log.borrow_mut().push(trig);
            Some(0)
        });
        m.stub_on(b.sym("stock_get_lv_av"), |_| Some(0)); // f/2.8
        m.stub_on(b.sym("stock_s1_half_pressed"), |_| Some(0));
        m.stub_on(b.sym("stock_m5_jobs_cnt"), |_| Some(0));
        m.stub_on(b.sym("stock_dly_tsk"), |_| Some(0));
        m.stub_on(b.sym("stock_psave_inhibit"), |_| Some(0));
        m.stub_on(b.sym("stock_psave_release"), |_| Some(0));
        m.stub_on(b.sym("stock_screen_post"), |_| Some(0));
        m.stub_on(b.sym("stock_ui_screen_id"), |_| Some(0x15));
    }
    m.call(b.sym("pillar_d_boot_reset"), &[])?;
    m.call(b.sym("iq_set_fbrk_step"), &[3])?; // Fixed 10 pulses
    m.call(b.sym("iq_set_fbrk_count"), &[0])?; // 3 shots
    m.call(b.sym("iq_set_fbrk_dir"), &[0])?; // Far (+)
    m.call(b.sym("fbrk_set_armed"), &[1])?;
    let s2_hit = m.call(b.sym("fbrk_s2_intercept"), &[])?;
    let armed_after = m.call(b.sym("fbrk_get_armed"), &[])?;
    // Run Task 4 worker via intv_start_or_fbrk_hook
    m.call(b.sym("intv_start_or_fbrk_hook"), &[])?;
    let far_moves = moves.borrow().clone();
    let far_caps = caps.borrow().len();
    let pos_after_far = cur_pos.get();
    // Both (+/-) mode with backlash pre-takeup and restore
    moves.borrow_mut().clear();
    caps.borrow_mut().clear();
    m.call(b.sym("iq_set_fbrk_dir"), &[2])?;
    m.call(b.sym("fbrk_start_now"), &[])?;
    m.call(b.sym("intv_start_or_fbrk_hook"), &[])?;
    let both_moves = moves.borrow().clone();
    let both_caps = caps.borrow().len();
    let pos_after_both = cur_pos.get();
    let all_trig_ok = caps.borrow().iter().all(|&t| t == 1);
    r.eq(
        (s2_hit, armed_after, flg_events.borrow().clone(), far_caps, far_moves, pos_after_far, both_caps, both_moves, pos_after_both, all_trig_ok),
        (
            1,
            0,
            vec![(0x43, 0x08), (0x43, 0x08)],
            3,
            vec![(-190, 1), (-180, 1), (-200, 1)],
            -200,
            3,
            vec![(-218, 1), (-210, 1), (-200, 1), (-190, 1), (-200, 1)],
            -200,
            true,
        ),
        "Pillar D Focus Bracketing: S2/Menu launch -> flg 0x43 bit 3, Far (+10p) & Both (-10/0/+10 with backlash) stacks, auto-restore start_pos, triggering gate",
    );
    // Regression check: focus_rls_ready_hook(0) allows internal stock_cap_trigger() when fbrk.running=1 && fbrk.triggering=1
    // (even with AF Focus Priority enabled & AF unlocked), while external S2 (triggering=0) aborts & blocks!
    if let Some(fbrk_s) = b.syms.get("fbrk") {
        let fva = fbrk_s.va();
        m.stub_on(b.sym("stock_rls_ready"), |_| Some(1));
        m.cpu.w8(fva + 6, 1); // running = 1
        m.cpu.w8(fva + 7, 0); // abort = 0
        m.cpu.w8(fva + 8, 1); // triggering = 1 (internal fbrk_worker shot)
        let allow_internal = m.call(b.sym("focus_rls_ready_hook"), &[0])?;
        let abort_after_internal = m.cpu.r8(fva + 7);
        m.cpu.w8(fva + 8, 0); // triggering = 0 (external user S2 press)
        let block_external = m.call(b.sym("focus_rls_ready_hook"), &[0x20])?;
        let abort_after_external = m.cpu.r8(fva + 7);
        m.call(b.sym("pillar_d_boot_reset"), &[])?;
        r.eq(
            (allow_internal, abort_after_internal, block_external, abort_after_external),
            (1, 0, 0, 1),
            "Pillar D Focus Bracketing: internal shot passes focus_rls_ready_hook without self-abort; external S2 aborts",
        );
    }

    // 6. Auto-ETTR / Highlight-Weighted AE (256-bin hardware Y histogram + ae_meter_ev_hook)
    let (hw_hist_256, hw_hist_lv1, hw_hist_lv2, ae_lock_addr, ae_meter_site) = match b.img.model {
        CameraModel::Dp1m => (0xA08A_91F0u32, 0xA016_5DF8u32, 0xA016_5E82u32, 0xA07A_DFF8u32, 0xA000_D70Cu32),
        CameraModel::Dp2m => (0xA08A_8B88u32, 0xA016_5BE0u32, 0xA016_5C6Au32, 0xA07A_D8B0u32, 0xA000_D720u32),
        CameraModel::Dp3m => (0xA08A_B810u32, 0xA016_6100u32, 0xA016_618Au32, 0xA07A_E3D8u32, 0xA000_D708u32),
    };
    r.eq(
        (
            b.img.bl_target(hw_hist_lv1),
            b.img.bl_target(hw_hist_lv2),
            b.img.bl_target(ae_meter_site),
        ),
        (
            Some(b.sym("ettr_hw_hist_hook")),
            Some(b.sym("ettr_hw_hist_hook")),
            Some(b.sym("ae_meter_ev_hook")),
        ),
        "Auto-ETTR BL hooks: LV1/LV2 -> ettr_hw_hist_hook, AE meter -> ae_meter_ev_hook",
    );

    let mut me = Machine::new(&b.img, 0);
    me.load_nv_defaults();
    let s1_flag = Rc::new(std::cell::Cell::new(0u32));
    let expo_sub = Rc::new(std::cell::Cell::new(3u32)); // Aperture Priority (A)
    let expo_mode = Rc::new(std::cell::Cell::new(2u32)); // A
    let base_ev = Rc::new(std::cell::Cell::new(0x000A_0000u32)); // EV 10.0 Q16
    {
        let s1 = Rc::clone(&s1_flag);
        me.stub_on(b.sym("stock_s1_half_pressed"), move |_| Some(s1.get()));
        let es = Rc::clone(&expo_sub);
        me.stub_on(b.sym("stock_get_expo_sub"), move |_| Some(es.get()));
        let em = Rc::clone(&expo_mode);
        me.stub_on(b.sym("stock_get_expo_mode"), move |_| Some(em.get()));
        let ev = Rc::clone(&base_ev);
        me.stub_on(b.sym("stock_ae_meter_ev"), move |_| Some(ev.get()));
        me.stub_on(b.sym("stock_hw_hist_sync"), |_| Some(0));
    }
    let write_hist = |mach: &mut Machine, bin: usize, count: u32| {
        mach.cpu.fill_bytes(hw_hist_256, 0, 256 * 4);
        mach.w32(hw_hist_256 + (bin as u32) * 4, count);
    };

    me.call(b.sym("pillar_d_boot_reset"), &[])?;
    me.call(b.sym("iq_set_night_lv"), &[0])?;
    me.w8(ae_lock_addr + 1, 0);
    me.w32(ae_lock_addr + 8, 0);

    // Off (mode 0): trim stays 0 and ae_meter_ev_hook passes base EV untouched
    me.call(b.sym("iq_set_ae_ettr"), &[0])?;
    write_hist(&mut me, 254, 10_000);
    me.call(b.sym("ettr_hw_hist_hook"), &[0, 640, 426])?;
    let t_off = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;
    let ev_off = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;

    // HL Protect (mode 1): clipped highlight (bin 254) steps +0x2800/frame, clamps at +3.0 EV (+0x30000);
    // dark frame (bin 100) pulls back down to 0 and never goes negative
    me.call(b.sym("iq_set_ae_ettr"), &[1])?;
    write_hist(&mut me, 254, 10_000);
    let t_hl_1 = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_hl_1 = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    for _ in 0..30 {
        me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    }
    let t_hl_max = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;
    // Deadband (bin 240): holds steady
    write_hist(&mut me, 240, 10_000);
    let t_hl_db = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    // Dark scene in HL Protect returns to 0 (no negative lift)
    write_hist(&mut me, 100, 10_000);
    for _ in 0..30 {
        me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    }
    let t_hl_dark = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;

    // Auto-ETTR (mode 2): dark scene (bin 100) lifts negatively down to -1.5 EV (-0x18000),
    // while lens-cap black (bin 8 < 16) clamps lo_lim=0
    me.call(b.sym("iq_set_ae_ettr"), &[2])?;
    write_hist(&mut me, 100, 10_000);
    for _ in 0..20 {
        me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    }
    let t_ettr_lift = me.call(b.sym("ettr_get_trim_q16"), &[])? as i32;
    let ev_ettr_lift = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;

    // s1 half-press and ae-lock (ae_lock_addr + 1): freeze trim while keeping frozen trim active in ae_meter_ev_hook
    write_hist(&mut me, 255, 10_000);
    s1_flag.set(1);
    let t_s1_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    s1_flag.set(0);
    me.w8(ae_lock_addr + 1, 1);
    let t_ael_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_ael_kept = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    me.w8(ae_lock_addr + 1, 0);

    // Factory EV override (ae_lock_addr + 8 != 0): freezes step AND bypasses ae_meter_ev_hook
    me.w32(ae_lock_addr + 8, 0x000B_0000);
    let t_ovr_hold = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    let ev_ovr_bypass = me.call(b.sym("ae_meter_ev_hook"), &[])? as i32;
    me.w32(ae_lock_addr + 8, 0);

    // Lens cap dark (bin 8 < 16) recovers lo_lim=0 -> trim returns to 0
    write_hist(&mut me, 8, 10_000);
    let t_cap = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;

    // Bypass & reset in Manual (expo_sub==1), Movie (expo_mode==4), Playback (expo_mode==8), Night-LV (!=0)
    write_hist(&mut me, 254, 10_000);
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    expo_sub.set(1); // Manual
    let t_manual = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    expo_sub.set(3); // Aperture Priority again
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    expo_mode.set(4); // Movie
    let t_movie = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    expo_mode.set(2);
    me.call(b.sym("ettr_step_hist"), &[hw_hist_256])?;
    me.call(b.sym("iq_set_night_lv"), &[1])?;
    let t_night = me.call(b.sym("ettr_step_hist"), &[hw_hist_256])? as i32;
    me.call(b.sym("iq_set_night_lv"), &[0])?;
    me.call(b.sym("iq_set_ae_ettr"), &[0])?;

    r.eq(
        [
            t_off, ev_off, t_hl_1, ev_hl_1, t_hl_max, t_hl_db, t_hl_dark,
            t_ettr_lift, ev_ettr_lift, t_s1_hold, t_ael_hold, ev_ael_kept,
            t_ovr_hold, ev_ovr_bypass, t_cap, t_manual, t_movie, t_night,
        ],
        [
            0, 0x000A_0000, 0x2800, 0x000A_2800, 0x0003_0000, 0x0003_0000, 0,
            -0x0001_8000, 0x0008_8000, -0x0001_8000, -0x0001_8000, 0x0008_8000,
            -0x0001_8000, 0x000A_0000, 0, 0, 0, 0,
        ],
        "Auto-ETTR / HL Protect: pullback (+3 EV), Auto-ETTR lift (-1.5 EV), deadband, S1/AEL freeze+preserve, override/M/Movie/Night bypass",
    );

    Ok(())
}


fn check_wave2c_dr_and_long_exp(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let (
        cap_av_idx, mech_fn, roll_fn, us_rows_fn, iso_dgain_fn, tv_to_sec_fn,
    ) = match b.img.model {
        CameraModel::Dp1m => (0xA07B_1B30u32, 0xA003_ABE8u32, 0xA003_B43Eu32, 0xA001_6134u32, 0xA001_49A2u32, 0xA000_1164u32),
        CameraModel::Dp2m => (0xA07B_13E0u32, 0xA003_A9B4u32, 0xA003_B20Au32, 0xA001_60F4u32, 0xA001_4962u32, 0xA000_1164u32),
        CameraModel::Dp3m => (0xA07B_1F10u32, 0xA003_AED6u32, 0xA003_B728u32, 0xA001_612Cu32, 0xA001_499Au32, 0xA000_1164u32),
    };

    // 1. tone_curve 0..=4 (bit 23 for dr400), long_exp 0..=9 (clamped >9), and iq_sanitize via nv_load_copy
    let mut m = Machine::new(&b.img, 0);
    m.load_nv_defaults();
    let mut tc_bad = Vec::new();
    for v in 0u32..=4 {
        m.call(b.sym("iq_set_tone_curve"), &[v])?;
        let got = m.call(b.sym("iq_get_tone_curve"), &[])?;
        let w = m.call(b.sym("iq_pipe_word"), &[])?;
        let exp_lo = if v == 4 { 3 } else { v };
        if got != v || ((w >> 6) & 3) != exp_lo || (w & !0x3FF) != 0 {
            tc_bad.push((v, got, w));
        }
    }
    m.call(b.sym("iq_set_tone_curve"), &[5])?;
    let tc_clamp5 = m.call(b.sym("iq_get_tone_curve"), &[])?;
    m.call(b.sym("iq_set_tone_curve"), &[99])?;
    let tc_clamp99 = m.call(b.sym("iq_get_tone_curve"), &[])?;

    let mut le_bad = Vec::new();
    for v in 0u32..=9 {
        m.call(b.sym("iq_set_long_exp"), &[v])?;
        let got = m.call(b.sym("iq_get_long_exp"), &[])?;
        let w = m.call(b.sym("iq_pipe_word"), &[])?;
        if got != v || (w & !0x3FF) != 0 {
            le_bad.push((v, got, w));
        }
    }
    m.call(b.sym("iq_set_long_exp"), &[10])?;
    let le_clamp10 = m.call(b.sym("iq_get_long_exp"), &[])?;
    m.call(b.sym("iq_set_long_exp"), &[15])?;
    let le_clamp15 = m.call(b.sym("iq_get_long_exp"), &[])?;
    r.eq(
        (tc_bad, tc_clamp5, tc_clamp99, le_bad, le_clamp10, le_clamp15),
        (vec![], 0, 0, vec![], 0, 0),
        "iq_tone_curve (0..=4 + bit 23) and iq_long_exp (0..=9 + clamp >9) round-trip cleanly",
    );

    // iq_sanitize via nv_load_copy + nv_flush_write capture
    let nor_buf = 0xA092_0000u32;
    let nv_dst = 0xA092_1000u32;
    let flushed_iq = Rc::new(std::cell::Cell::new(0u32));
    {
        let fi = Rc::clone(&flushed_iq);
        m.stub_on(b.sym("stock_nor_write"), move |cpu| {
            let off = cpu.r[0];
            let n = cpu.r[1];
            let buf = cpu.r[2];
            if off <= 0x58C && off + n >= 0x590 {
                fi.set(cpu.r32(buf + (0x58C - off)));
            }
            Some(0)
        });
    }
    let test_sanitize = |mach: &mut Machine, raw_iq: u32| -> Result<(u32, u32, u32), String> {
        mach.wr(nor_buf, &[0u8; 0x600]);
        mach.w32(nor_buf + 0x400, 0x4334_4335); // cs_magic
        mach.w32(nor_buf + 0x400 + 0x11C, 0x4658_3036); // fx_magic
        mach.w32(nor_buf + 0x400 + 0x174, 0x5153_3034); // qs_magic
        mach.w32(nor_buf + 0x400 + 0x188, 0x4951_3031); // iq_magic
        mach.w32(nor_buf + 0x400 + 0x18C, raw_iq);
        mach.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
        flushed_iq.set(0xDEAD_BEEF);
        mach.call(b.sym("nv_flush_write"), &[0x08, 0x100, nv_dst])?;
        Ok((
            mach.call(b.sym("iq_get_tone_curve"), &[])?,
            mach.call(b.sym("iq_get_long_exp"), &[])?,
            flushed_iq.get(),
        ))
    };
    let san_valid = test_sanitize(&mut m, 0xF980_00C0)?; // [31]=1 (pocket lock), [30:28]=7 (>6 -> stripped), [27:24]=9, [23]=1, [7:6]=3
    let san_bad = test_sanitize(&mut m, 0x0A80_0080)?; // [27:24]=10 (>9), [23]=1 with [7:6]=2 (!=3)
    r.eq(
        (san_valid, san_bad),
        ((4, 9, 0x8980_00C0), (2, 0, 0x0000_0080)),
        "iq_sanitize preserves pocket_lock[31] + dr400 + long_exp=9, strips invalid bw_filter=7, clears orphan bit 23 and long_exp > 9",
    );

    // 2. m5_dgain_hook vs qv_dgain_hook across iso 100/200/400/1600, std/dr200/dr400, fast shutter + ipc_pack latching
    let mut gm = Machine::new(&b.img, 0);
    gm.load_nv_defaults();
    gm.call(b.sym("fast_shutter_boot_reset"), &[])?;
    let job_va = 0xA093_0000u32;
    let meta_a = 0xA093_1000u32;
    let meta_b = 0xA093_3000u32;
    let meta_unlatched = 0xA093_5000u32;
    let rgb_va = 0xA093_7000u32;
    let stock_rgb_va = 0xA093_7010u32;
    let rows_out_va = 0xA093_7020u32;
    let cmd_va = 0xA093_7100u32;
    gm.wr(meta_a, &[0u8; 0x1000]);
    gm.wr(meta_b, &[0u8; 0x1000]);
    gm.wr(meta_unlatched, &[0u8; 0x1000]);
    gm.w8(cap_av_idx, 6);
    gm.stub_on(mech_fn | 1, |_| Some(0));
    gm.stub_on(us_rows_fn | 1, |_| Some(0));
    gm.stub_on(b.sym("stock_row_pclk"), |_| Some(4521));

    let us_rows_hk = b.sym("us_to_exp_rows_hook");
    let roll_wrap = b.sym("roll_shutter_wrap");
    let mech_gate = b.sym("mech_shutter_gate");
    let m5_dg_hk = b.sym("m5_dgain_hook");
    let qv_dg_hk = b.sym("qv_dgain_hook");
    let stub_exp_us = Rc::new(std::cell::Cell::new(0u32));
    {
        let se = Rc::clone(&stub_exp_us);
        gm.stub_on(roll_fn | 1, move |cpu| {
            let saved_r = cpu.r;
            let saved_flags = (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb);
            cpu.r[0] = rows_out_va;
            cpu.r[1] = se.get();
            cpu.r[2] = 1;
            cpu.r[14] = END | 1;
            cpu.branch_exchange(us_rows_hk | 1);
            let _ = cpu.run(END, 100_000);
            cpu.r = saved_r;
            (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.thumb) = saved_flags;
            Some(0)
        });
    }
    let call_dgain = |mach: &mut Machine, hk: u32, meta_reg: usize, mva: u32, iso: u32| -> Result<[u16; 3], String> {
        let sp = STACK.1 - 0x400;
        mach.cpu.r[0] = rgb_va;
        mach.cpu.r[1] = iso;
        mach.cpu.r[meta_reg] = mva;
        mach.cpu.r[13] = sp;
        mach.cpu.r[14] = END | 1;
        mach.cpu.branch_exchange(hk | 1);
        mach.cpu.run(END, 100_000)?;
        Ok([mach.u16(rgb_va), mach.u16(rgb_va + 2), mach.u16(rgb_va + 4)])
    };
    let scale_ref = |reg: u16, k_q16: u32| -> [u16; 3] {
        let v = (((reg as u32 + 1) * k_q16 + 0x8000) >> 16).clamp(2, 0x10000);
        let rg = (v - 1) as u16;
        let b_gain = ((rg as u32) + 1) >> 1;
        let bv = if b_gain >= 2 { (b_gain - 1) as u16 } else { 1 };
        [rg, rg, bv]
    };

    let mut dr_dgain_bad = Vec::new();
    for &tc in &[0u32, 3, 4] {
        gm.call(b.sym("iq_set_tone_curve"), &[tc])?;
        for &iso in &[100u32, 200, 400, 1600] {
            gm.w16(meta_a + 0xEFC, iso as u16);
            gm.w8(meta_a + 0xF36, 0x58); // 1/60s
            gm.cpu.w32(job_va + 100, meta_a);
            gm.call(mech_gate, &[job_va])?;
            gm.call(iso_dgain_fn | 1, &[stock_rgb_va, iso])?;
            let stock_rgb = [gm.u16(stock_rgb_va), gm.u16(stock_rgb_va + 2), gm.u16(stock_rgb_va + 4)];
            let m5_rgb = call_dgain(&mut gm, m5_dg_hk, 5, meta_a, iso)?;
            let qv_rgb = call_dgain(&mut gm, qv_dg_hk, 6, meta_a, iso)?;
            let exp_dr = match (tc, iso) {
                (3, i) if i >= 200 => 1u32,
                (4, i) if i >= 400 => 2u32,
                (4, i) if i >= 200 => 1u32,
                _ => 0u32,
            };
            let exp_m5 = match exp_dr {
                1 => scale_ref(stock_rgb[0], 0x8000),
                2 => scale_ref(stock_rgb[0], 0x4000),
                _ => stock_rgb,
            };
            if qv_rgb != stock_rgb || m5_rgb != exp_m5 {
                dr_dgain_bad.push((tc, iso, m5_rgb, exp_m5, qv_rgb, stock_rgb));
            }
        }
    }
    r.eq(
        dr_dgain_bad,
        vec![],
        "m5_dgain_hook applies DR200 (0.5x) / DR400 (0.25x) with exact B=(R+1)/2-1 while qv_dgain_hook stays unshifted",
    );

    // combined fast electronic shutter (1/8000s, k_roll < 1.0) + dr200/dr400 + post-release tone_curve mutation latch
    gm.w16(meta_b + 0xEFC, 400);
    gm.w8(meta_b + 0xF36, 0xA0); // 1/8000s -> rows=2, actual_pclk=9042, target=7813 -> k_q16=56627
    gm.cpu.w32(job_va + 100, meta_b);
    stub_exp_us.set(120);
    gm.call(b.sym("iq_set_tone_curve"), &[0])?;
    gm.call(roll_wrap, &[job_va])?;
    let qv_fast_std = call_dgain(&mut gm, qv_dg_hk, 6, meta_b, 400)?;
    let m5_fast_std = call_dgain(&mut gm, m5_dg_hk, 5, meta_b, 400)?;

    let mut combo_bad = Vec::new();
    let k_roll_8000 = ((7813u32 << 16) + (9042u32 >> 1)) / 9042u32;
    gm.call(iso_dgain_fn | 1, &[stock_rgb_va, 400])?;
    let stock_r400 = gm.u16(stock_rgb_va);
    for (tc, shift, k_comb) in [(3u32, 1u32, (k_roll_8000 + 1) >> 1), (4u32, 2u32, (k_roll_8000 + 2) >> 2)] {
        gm.call(b.sym("iq_set_tone_curve"), &[tc])?;
        gm.call(roll_wrap, &[job_va])?;
        // mutate tone_curve after release; latched roll_ring dr_shift still governs m5_dgain and ipc_pack
        gm.call(b.sym("iq_set_tone_curve"), &[0])?;
        let qv_c = call_dgain(&mut gm, qv_dg_hk, 6, meta_b, 400)?;
        let m5_c = call_dgain(&mut gm, m5_dg_hk, 5, meta_b, 400)?;
        let exp_m5 = scale_ref(stock_r400, k_comb);
        // invoke ipc_pack via ipc_cmd20 with meta = meta_b + 0xf60
        let ipc_meta = meta_b + 0xF60;
        gm.wr(ipc_meta + 0x1D, &[1u8, 3u8]);
        gm.w32(STACK.1 + 0x04, 0);
        gm.w32(STACK.1 + 0x14, ipc_meta);
        gm.wr(cmd_va, &[0u8; 0x36]);
        gm.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)])?;
        let iq_ipc = (gm.u8(cmd_va + 0x31) as u32) | ((gm.u8(cmd_va + 0x32) as u32) << 8);
        let ipc_dr = (iq_ipc >> 10) & 3;
        if qv_fast_std[0] >= stock_r400 || qv_c != qv_fast_std || m5_fast_std != qv_fast_std || m5_c != exp_m5 || ipc_dr != shift {
            combo_bad.push((tc, shift, ipc_dr, m5_c, exp_m5, qv_c));
        }
    }
    // mech_shutter_gate also latches dr_shift across post-release tone_curve change
    gm.call(b.sym("iq_set_tone_curve"), &[4])?;
    gm.w16(meta_a + 0xEFC, 400);
    gm.w8(meta_a + 0xF36, 0x58);
    gm.cpu.w32(job_va + 100, meta_a);
    gm.call(mech_gate, &[job_va])?;
    gm.call(b.sym("iq_set_tone_curve"), &[0])?;
    let m5_mech_latched = call_dgain(&mut gm, m5_dg_hk, 5, meta_a, 400)?;
    let ipc_meta_a = meta_a + 0xF60;
    gm.wr(ipc_meta_a + 0x1D, &[1u8, 3u8]);
    gm.w32(STACK.1 + 0x04, 0);
    gm.w32(STACK.1 + 0x14, ipc_meta_a);
    gm.wr(cmd_va, &[0u8; 0x36]);
    gm.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)])?;
    let iq_mech = (gm.u8(cmd_va + 0x31) as u32) | ((gm.u8(cmd_va + 0x32) as u32) << 8);
    if m5_mech_latched != scale_ref(stock_r400, 0x4000) || ((iq_mech >> 10) & 3) != 2 {
        combo_bad.push((4, 2, (iq_mech >> 10) & 3, m5_mech_latched, scale_ref(stock_r400, 0x4000), [0; 3]));
    }
    // unlatched fallback in ipc_pack reads iso from meta - 0x64
    gm.call(b.sym("iq_set_tone_curve"), &[4])?;
    gm.w16(meta_unlatched + 0xEFC, 400);
    let ipc_unlatched = meta_unlatched + 0xF60;
    gm.wr(ipc_unlatched + 0x1D, &[1u8, 3u8]);
    gm.w32(STACK.1 + 0x04, 0);
    gm.w32(STACK.1 + 0x14, ipc_unlatched);
    gm.wr(cmd_va, &[0u8; 0x36]);
    gm.run_slice(s.ipc_cmd20, s.ipc_cmd20 + 6, 1_000_000, STACK.1, &[(0, 0x55), (1, 0x3F80_0000), (4, cmd_va)])?;
    let iq_fb = (gm.u8(cmd_va + 0x31) as u32) | ((gm.u8(cmd_va + 0x32) as u32) << 8);
    r.eq(
        (combo_bad, (iq_fb >> 10) & 3, (iq_fb >> 6) & 3),
        (vec![], 2, 3),
        "Fast shutter + DR200/DR400 composes cleanly, latches across post-release tone change in m5_dgain & ipc_pack, and unlatched ipc_pack falls back to ISO",
    );

    // 3. extended timed long exposure (45s..600s) gating, shutter mode force, tv_to_sec f32 bits, exif_tv_rat_hook
    let mut lm = Machine::new(&b.img, 0);
    lm.load_nv_defaults();
    let cur_emode = Rc::new(std::cell::Cell::new(0u32));
    let cur_esub = Rc::new(std::cell::Cell::new(1u32));
    let close_calls = Rc::new(std::cell::Cell::new(0u32));
    {
        let em = Rc::clone(&cur_emode);
        lm.stub_on(b.sym("stock_get_expo_mode"), move |_| Some(em.get()));
    }
    {
        let es = Rc::clone(&cur_esub);
        lm.stub_on(b.sym("stock_get_expo_sub"), move |_| Some(es.get()));
    }
    lm.stub_on(b.sym("stock_flash_active"), |_| Some(0));
    lm.stub_on(b.sym("stock_get_shutter_mode"), |_| Some(0));
    {
        let cc = Rc::clone(&close_calls);
        lm.stub_on(b.sym("stock_shutter_close"), move |_| {
            cc.set(cc.get() + 1);
            Some(0)
        });
    }

    lm.call(b.sym("iq_set_long_exp"), &[5])?; // 180s
    let mut gate_got = Vec::new();
    for &(em, sub) in &[(0u32, 1u32), (5, 1), (9, 1), (1, 0), (2, 2), (3, 3), (4, 1), (8, 1)] {
        cur_emode.set(em);
        cur_esub.set(sub);
        gate_got.push(lm.call(b.sym("long_exp_active_idx"), &[])?);
    }
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    cur_emode.set(0);
    cur_esub.set(1);
    gate_got.push(lm.call(b.sym("long_exp_active_idx"), &[])?);
    r.eq(
        gate_got,
        vec![5, 5, 5, 0, 0, 0, 0, 0, 0],
        "long_exp_active_idx gates strictly to Manual still mode (M, C1/F1 in M) and blocks P/A/S/Movie/Playback/Off",
    );

    // shutter_mode_impl forces mechanical shutter over Electronic when long_exp is active; roll_close_impl does not skip leaf close
    lm.call(b.sym("nv_set_shutter_type"), &[1])?; // Electronic
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    let sm_es = lm.call(b.sym("shutter_mode_impl"), &[])?;
    close_calls.set(0);
    lm.call(b.sym("roll_close_impl"), &[1])?;
    let cc_es = close_calls.get();

    lm.call(b.sym("iq_set_long_exp"), &[3])?; // 90s in m
    let sm_le = lm.call(b.sym("shutter_mode_impl"), &[])?;
    close_calls.set(0);
    lm.call(b.sym("roll_close_impl"), &[1])?;
    let cc_le = close_calls.get();
    r.eq(
        (sm_es, cc_es, sm_le, cc_le),
        (3, 0, 0, 1),
        "Long Exp Timer forces mechanical shutter in shutter_mode_impl and closes leaf shutter in roll_close_impl",
    );

    // long_exp_tv_to_sec_hook exact IEEE-754 f32 bits and exif_tv_rat_hook meta[0xF36]=0x08 + (secs*10)/10
    let presets: &[(u32, u32, u16)] = &[
        (1, 0x4234_0000, 45),
        (2, 0x4270_0000, 60),
        (3, 0x42B4_0000, 90),
        (4, 0x42F0_0000, 120),
        (5, 0x4334_0000, 180),
        (6, 0x4370_0000, 240),
        (7, 0x4396_0000, 300),
        (8, 0x43F0_0000, 480),
        (9, 0x4416_0000, 600),
    ];
    let le_meta = 0xA093_8000u32;
    let le_out = le_meta + 0xF70;
    let mut le_hook_bad = Vec::new();
    for &(idx, exp_f32, secs) in presets {
        lm.call(b.sym("iq_set_long_exp"), &[idx])?;
        let got_f32 = lm.call(b.sym("long_exp_tv_to_sec_hook"), &[0x58])?;
        lm.w8(le_meta + 0xF36, 0x90);
        lm.w16(le_out, 0);
        lm.w32(le_out + 4, 0x1234_56AB);
        lm.call(b.sym("exif_tv_rat_hook"), &[0x90, le_out])?;
        let got_code = lm.u8(le_meta + 0xF36);
        let got_num = lm.u16(le_out);
        let got_den_w = lm.u32(le_out + 4);
        if got_f32 != exp_f32 || got_code != 0x08 || got_num != secs * 10 || got_den_w != ((10 << 8) | 0xAB) {
            le_hook_bad.push((idx, got_f32, exp_f32, got_code, got_num, got_den_w));
        }
    }
    // off: long_exp_tv_to_sec_hook delegates to stock_tv_to_sec, exif_tv_rat_hook preserves 1/5000..1/8000s
    lm.call(b.sym("iq_set_long_exp"), &[0])?;
    let stock_1s = lm.call(tv_to_sec_fn | 1, &[0x38])?;
    let hook_1s = lm.call(b.sym("long_exp_tv_to_sec_hook"), &[0x38])?;
    let mut fast_rat_bad = Vec::new();
    for &(code, den) in &[(0x9Bu32, 5000u32), (0x9D, 6000), (0xA0, 8000)] {
        lm.w8(le_meta + 0xF36, code as u8);
        lm.w16(le_out, 0);
        lm.w32(le_out + 4, 0x0000_005A);
        lm.call(b.sym("exif_tv_rat_hook"), &[code, le_out])?;
        if lm.u8(le_meta + 0xF36) != code as u8
            || lm.u16(le_out) != 1
            || lm.u32(le_out + 4) != ((den << 8) | 0x5A)
        {
            fast_rat_bad.push(code);
        }
    }
    r.eq(
        (le_hook_bad, hook_1s == stock_1s, fast_rat_bad),
        (vec![], true, vec![]),
        "long_exp_tv_to_sec_hook emits exact f32 bits for 45s..600s and exif_tv_rat_hook sets meta[0xF36]=0x08 + (secs*10)/10 while preserving 1/5000..1/8000s when Off",
    );

    Ok(())
}

pub fn run(b: &Build, r: &mut Report) -> Result<bool, String> {
    check_invariants(b, r);
    check_rt(b, r)?;
    check_hooks(b, r)?;
    check_menus(b, r)?;
    check_strings(b, r)?;
    let addrs = check_settings(b, r)?;
    check_bracketing(b, r)?;
    check_min_shutter(b, r, addrs["minshutter"])?;
    check_auto_iso50(b, r)?;
    check_iso_auto_menu(b, r)?;
    check_ipc(b, r, &addrs)?;
    check_makernote(b, r)?;
    check_exif_dims(b, r)?;
    check_exif_metadata(b, r, &addrs)?;
    check_qv_and_pb_crop(b, r, addrs["saved_crop"])?;
    check_lv(b, r)?;
    check_ycap(b, r)?;
    check_hud(b, r, addrs["peakcol"], addrs["peaksens"], addrs["zebralvl"])?;
    check_exp_comp(b, r)?;
    check_af_limit(b, r)?;
    check_focusing(b, r)?;
    check_shutter_mode_and_screen25(b, r, &addrs)?;
    check_fast_electronic_shutter(b, r, &addrs)?;
    check_pillar_d(b, r)?;
    check_wave2c_dr_and_long_exp(b, r)?;
    check_wave3_long_exp_and_bw_filter(b, r)?;
    check_ael_screenshot(b, r)?;
    check_qs_autohide(b, r)?;
    check_qs_v20_migration(b, r)?;
    check_pic_settings_color_effect(b, r)?;
    check_pocket_lock_and_cm_filter(b, r)?;
    check_updater_and_package(b, r)?;
    Ok(true)
}

fn check_pocket_lock_and_cm_filter(b: &Build, r: &mut Report) -> Result<(), String> {
    if !b.has_all(&["boot_pocket_lock_hook", "cm_filter_screen", "cm_row_toggle"]) {
        return Ok(());
    }
    let boot_site = match b.img.model {
        crate::image::CameraModel::Dp1m => 0xA016_5B74,
        crate::image::CameraModel::Dp2m => 0xA016_595C,
        crate::image::CameraModel::Dp3m => 0xA016_5E7C,
    };
    r.eq(
        b.img.bl_target(boot_site),
        Some(b.sym("boot_pocket_lock_hook")),
        "BootMain pocket lock BL hook -> boot_pocket_lock_hook",
    );

    // Pocket Lock boot hook: Off, AEL held, PLAY recovery, retry-pass, and locked power-off
    let mut pm = Machine::new(&b.img, 0);
    pm.load_nv_defaults();
    let boot_mode = Rc::new(std::cell::Cell::new(0u32));
    let keys_seq = Rc::new(RefCell::new(Vec::<u32>::new()));
    let early_cnt = Rc::new(std::cell::Cell::new(0u32));
    let pwroff_cnt = Rc::new(std::cell::Cell::new(0u32));
    let dly_cnt = Rc::new(std::cell::Cell::new(0u32));
    {
        let bm = Rc::clone(&boot_mode);
        pm.stub_on(b.sym("stock_boot_mode_get"), move |_| Some(bm.get()));
    }
    {
        let ks = Rc::clone(&keys_seq);
        pm.stub_on(b.sym("stock_read_boot_keys"), move |cpu| {
            let v = {
                let mut q = ks.borrow_mut();
                if q.is_empty() { 0 } else { q.remove(0) }
            };
            cpu.w32(cpu.r[0], v);
            Some(0)
        });
    }
    {
        let ec = Rc::clone(&early_cnt);
        pm.stub_on(b.sym("stock_boot_early_init"), move |_| {
            ec.set(ec.get() + 1);
            Some(0x5A)
        });
    }
    {
        let pc = Rc::clone(&pwroff_cnt);
        pm.stub_on(b.sym("stock_pmic_power_off"), move |_| {
            pc.set(pc.get() + 1);
            Some(0)
        });
    }
    {
        let dc = Rc::clone(&dly_cnt);
        pm.stub_on(b.sym("stock_dly_tsk"), move |_| {
            dc.set(dc.get() + 1);
            Some(0)
        });
    }

    let run_boot = |mach: &mut Machine, lock: u32, mode: u32, seq: &[u32]| -> Result<(u32, u32, u32, bool), String> {
        mach.call(b.sym("iq_set_pocket_lock"), &[lock])?;
        boot_mode.set(mode);
        *keys_seq.borrow_mut() = seq.to_vec();
        early_cnt.set(0);
        pwroff_cnt.set(0);
        dly_cnt.set(0);
        let returned = mach.call_ext(b.sym("boot_pocket_lock_hook"), &[], &[], 2_000).is_ok();
        Ok((early_cnt.get(), pwroff_cnt.get(), dly_cnt.get().min(2), returned))
    };
    let c_off = run_boot(&mut pm, 0, 0, &[0])?;
    let c_ael = run_boot(&mut pm, 1, 0, &[1u32 << 28])?;
    let c_play = run_boot(&mut pm, 1, 1, &[0])?;
    let c_retry = run_boot(&mut pm, 1, 0, &[0, 1u32 << 28])?;
    let c_lock = run_boot(&mut pm, 1, 0, &[0, 0])?;
    r.eq(
        (c_off, c_ael, c_play, c_retry, c_lock),
        (
            (1, 0, 0, true),
            (1, 0, 0, true),
            (1, 0, 0, true),
            (1, 0, 1, true),
            (0, 1, 2, false),
        ),
        "Pocket Lock: Off/AEL/PLAY/retry boot cleanly; locked POWER without AEL powers off and never returns",
    );

    // Color Mode enable/disable filtering + active-mode & Standard guards
    let mut cm_m = Machine::new(&b.img, 0);
    cm_m.load_nv_defaults();
    cm_m.call(b.sym("qs_slots_reset"), &[])?;
    let active_cm = Rc::new(std::cell::Cell::new(3u32));
    {
        let ac = Rc::clone(&active_cm);
        cm_m.stub_on(b.sym("stock_get_cm"), move |_| Some(ac.get()));
    }
    let full_tbl = cm_m.call(b.sym("menu_lookup"), &[0x09])?;
    let full_rows = read_rows_mach(&cm_m, full_tbl, 64);
    let n_all = full_rows.len();
    let has_btop = full_rows.iter().any(|row| row.value() == 9 + 42);
    // Standard (row 0, value 3) cannot be disabled
    cm_m.call(b.sym("cm_row_toggle"), &[0])?;
    let std_still_on = cm_m.call(b.sym("cm_row_enabled"), &[0])?;
    // Disable Vivid (row 1, value 4) and last row (BTOP)
    let last_idx = (n_all - 1) as u32;
    cm_m.call(b.sym("cm_row_toggle"), &[1])?;
    cm_m.call(b.sym("cm_row_toggle"), &[last_idx])?;
    let filt_tbl = cm_m.call(b.sym("menu_lookup"), &[0x09])?;
    let filt_rows = read_rows_mach(&cm_m, filt_tbl, 64);
    let vivid_val = full_rows[1].value();
    let last_val = full_rows[last_idx as usize].value();
    // If active CM is disabled (e.g. Custom bank), menu_lookup(0x09) still keeps active CM visible
    active_cm.set(vivid_val);
    let keep_active_tbl = cm_m.call(b.sym("menu_lookup"), &[0x09])?;
    let keep_active_rows = read_rows_mach(&cm_m, keep_active_tbl, 64);
    // Re-enable both -> returns exact ROM table m_9 again
    active_cm.set(3);
    cm_m.call(b.sym("cm_row_toggle"), &[1])?;
    cm_m.call(b.sym("cm_row_toggle"), &[last_idx])?;
    let restored_tbl = cm_m.call(b.sym("menu_lookup"), &[0x09])?;
    r.eq(
        (
            has_btop,
            std_still_on,
            filt_rows.len(),
            filt_rows.iter().any(|row| row.value() == vivid_val),
            filt_rows.iter().any(|row| row.value() == last_val),
            keep_active_rows.len(),
            keep_active_rows.iter().any(|row| row.value() == vivid_val),
            restored_tbl == full_tbl,
        ),
        (true, 1, n_all - 2, false, false, n_all - 1, true, true),
        "Color Mode filter: BTOP present, Standard locked On, hide/show filters menu 0x09, active mode stays visible",
    );
    Ok(())
}
