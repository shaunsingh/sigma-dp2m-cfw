use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::image::CameraModel;
use crate::machine::{Machine, STACK};

use super::super::{Build, Report};
use super::model_addrs;

type PtpQueryResult = (Vec<u32>, Vec<u32>, Vec<u32>, Vec<(u32, u32, u32)>);

pub(super) fn check_usb(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();

    // usb msc-bot: descriptor fixes (ep3 hidden without nulling ptrs, bulk-in bInterval=0, hs-out kept 0x0A)
    let ep3_ptrs_kept = s
        .usb_msc_ep3_ptrs
        .iter()
        .all(|&va| b.img.u32(va) == b.stock.u32(va) && b.img.u32(va) != 0);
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

    // usb msc-bot: default unsupported-opcode hook (BOT 6.7.1 Case 1 Hn/Hi/Ho) & 0x1E PREVENT/ALLOW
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
                return Err(format!(
                    "usb_scsi_default_hook SP drift: {:#x} != {sp:#x}",
                    um.cpu.r[13]
                ));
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

        // end-to-end through the emulated stock CBW dispatcher with HLE sense and stall stubs (real stack frame, real stock_usb_set_sense, real EP1 OUT stall)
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
        let run_cbw = |dm: &mut Machine,
                       op: u8,
                       cdb4: u8,
                       len: u32,
                       flags: u8|
         -> Result<(u32, u32, [u8; 4]), String> {
            dm.cpu.write_bytes(cbw_va, &[0u8; 32]);
            dm.cpu.w32(cbw_va + 0x08, len); // dCBWDataTransferLength (already host-endian in dispatcher struct)
            dm.cpu.w8(cbw_va + 0x0C, flags); // bmCBWFlags
            dm.cpu.w8(cbw_va + 0x0D, 0); // LUN 0
            dm.cpu.w8(cbw_va + 0x0F, op); // CBWCB[0]
            dm.cpu.w8(cbw_va + 0x13, cdb4); // CBWCB[4]
            dm.cpu.w32(res_va, 0xDEAD_BEEF);
            let rc = dm.call(dispatch_va, &[cbw_va, res_va])?;
            let sense = [
                dm.cpu.r8(lun0 + 0x0A),
                dm.cpu.r8(lun0 + 0x0F),
                dm.cpu.r8(lun0 + 0x14),
                dm.cpu.r8(lun0 + 0x15),
            ];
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
        pm.load_nv_defaults();
        let m_def = pm.call(usb_mode_fn, &[])?;
        let want_def = if b.has_eos() { 2u32 } else { 0u32 };
        pm.call(nv_set_usb, &[0])?;
        let m0 = pm.call(usb_mode_fn, &[])?;
        pm.call(nv_set_usb, &[1])?;
        let m1 = pm.call(usb_mode_fn, &[])?;
        *stock_mode.borrow_mut() = 2;
        let m2 = pm.call(usb_mode_fn, &[])?;
        r.eq(
            (m_def, m0, m1, m2),
            (want_def, 0, 1, 2),
            "usb_mode_hook: defaults to EOS (when enabled), returns MSC/PTP when set, & preserves stock mode 2",
        );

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
        pm.cpu
            .write_bytes(setup_va, &[0xA1, 0xFE, 0, 0, 0, 0, 0, 1]);
        let r_msc = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 3 (pure PTP): 0x67 GetDeviceStatus wLength=4
        pm.cpu.w32(s.usb_class_state + 4, 3);
        pm.cpu
            .write_bytes(setup_va, &[0xA1, 0x67, 0, 0, 0, 0, 0, 4]);
        pm.cpu.write_bytes(buf_va, &[0xAA; 4]);
        pm.cpu.w16(rlen_va, 0);
        let r_67 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        let d_67 = [
            pm.u8(buf_va),
            pm.u8(buf_va + 1),
            pm.u8(buf_va + 2),
            pm.u8(buf_va + 3),
        ];
        let l_67 = pm.u16(rlen_va);
        // class 3: 0x66 DeviceReset -> calls stock_ptp_reset
        pm.cpu
            .write_bytes(setup_va, &[0x21, 0x66, 0, 0, 0, 0, 0, 0]);
        let r_66 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 2: 0x64 Cancel wLength=6 -> 0
        pm.cpu.w32(s.usb_class_state + 4, 2);
        pm.cpu
            .write_bytes(setup_va, &[0x21, 0x64, 0, 0, 0, 0, 0, 6]);
        let r_64 = pm.call(usb_ep0_fn, &[setup_va, buf_va, rlen_va])?;
        // class 3: unknown 0x65 -> -1 (STALL)
        pm.cpu.w32(s.usb_class_state + 4, 3);
        pm.cpu
            .write_bytes(setup_va, &[0xA1, 0x65, 0, 0, 0, 0, 0, 4]);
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
        r.eq(
            (c1_st, c3_st, c2_st),
            ((0x55, 0), (0, 1), (0, 2)),
            "usb_ptp_reset_hook: clears class_state[2] and resets PTP for class 2 & 3 only",
        );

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

        let query_goh =
            |pm: &mut Machine, sid: u32, fmt: u32, parent: u32| -> Result<PtpQueryResult, String> {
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
                    let cnt = u32::from_le_bytes([
                        pm.u8(tx_va + 0x0C),
                        pm.u8(tx_va + 0x0D),
                        pm.u8(tx_va + 0x0E),
                        pm.u8(tx_va + 0x0F),
                    ]);
                    (0..cnt)
                        .map(|i| {
                            u32::from_le_bytes([
                                pm.u8(tx_va + 0x10 + i * 4),
                                pm.u8(tx_va + 0x11 + i * 4),
                                pm.u8(tx_va + 0x12 + i * 4),
                                pm.u8(tx_va + 0x13 + i * 4),
                            ])
                        })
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
            let name: String = buf[0x34..]
                .iter()
                .copied()
                .filter(|&b| (0x20..0x7F).contains(&b))
                .map(char::from)
                .collect();
            (fmt, par, atype, name)
        };
        sent_lens.borrow_mut().clear();
        sent_resps.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x1000_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_dcim = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_lens.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0001_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_f1 = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_lens.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0003_0000u32.to_le_bytes());
        pm.call(ptp_goi_fn, &[])?;
        let info_f3 = parse_assoc(&pm, sent_lens.borrow()[0] as usize);

        sent_resps.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0002_0000u32.to_le_bytes()); // empty folder -> InvalidObjectHandle
        pm.call(ptp_goi_fn, &[])?;
        let bad_dir_resp = sent_resps.borrow().clone();

        sent_resps.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x2000_0001u32.to_le_bytes()); // unpopulated EOS handle -> InvalidObjectHandle (never falls through to DCF 0)
        pm.call(ptp_goi_fn, &[])?;
        let bad_eos_resp = sent_resps.borrow().clone();
        r.eq(
            (bad_eos_resp, *stock_goi_calls.borrow()),
            (vec![0x2009], 0),
            "ptp_get_object_info_hook: unpopulated 0x2000000x EOS handle returns 0x2009 InvalidObjectHandle without stock fallthrough",
        );

        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0003_0002u32.to_le_bytes()); // real file -> delegates to stock_ptp_get_object_info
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
        let gdi: Vec<u8> = (0..gdi_len)
            .map(|i| pm.u8(tx_va + 0x0C + i as u32))
            .collect();
        let ops_cnt = u32::from_le_bytes(gdi[11..15].try_into().unwrap());
        let last_op = u16::from_le_bytes(gdi[35..37].try_into().unwrap());
        let fmts_cnt = u32::from_le_bytes(gdi[49..53].try_into().unwrap());
        let first_fmt = u16::from_le_bytes(gdi[53..55].try_into().unwrap());
        let gdi_ascii: String = gdi
            .iter()
            .copied()
            .filter(|&b| (0x20..0x7F).contains(&b))
            .map(char::from)
            .collect();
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
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0002_0001u32.to_le_bytes());
        pm.call(ptp_gsi_fn, &[])?;
        let bad_sid = (sent_lens.borrow().clone(), sent_resps.borrow().clone());
        sent_resps.borrow_mut().clear();
        pm.cpu
            .write_bytes(rx_va + 0x0C, &0x0001_0001u32.to_le_bytes());
        pm.call(ptp_gsi_fn, &[])?;
        let gsi_len = sent_lens.borrow()[0] as usize;
        let gsi: Vec<u8> = (0..gsi_len)
            .map(|i| pm.u8(tx_va + 0x0C + i as u32))
            .collect();
        let access_cap = u16::from_le_bytes(gsi[4..6].try_into().unwrap());
        let cap64 = u64::from_le_bytes(gsi[6..14].try_into().unwrap());
        let free64 = u64::from_le_bytes(gsi[14..22].try_into().unwrap());
        let gsi_ascii: String = gsi[26..]
            .iter()
            .copied()
            .filter(|&b| (0x20..0x7F).contains(&b))
            .map(char::from)
            .collect();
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
        let call_dbg =
            |pm: &mut Machine, op: u16, params: &[u32]| -> Result<(Vec<u32>, Vec<u32>), String> {
                sent_lens.borrow_mut().clear();
                sent_resps.borrow_mut().clear();
                pm.cpu.w16(rx_va + 0x06, op); // stock dispatcher byte-swaps rx+6 to native BE before dispatch
                pm.cpu.w16(s.usb_ptp_state + 0x0C, params.len() as u16);
                for (i, &p) in params.iter().enumerate() {
                    pm.cpu
                        .write_bytes(rx_va + 0x0C + 4 * i as u32, &p.to_le_bytes());
                }
                pm.call(ptp_def_fn, &[])?;
                Ok((sent_lens.borrow().clone(), sent_resps.borrow().clone()))
            };
        // 0x9501 Dp2mInfo (84B: 18 base fields + bat_mv, imager_temp, shutter_cnt)
        let (info_lens, info_resps) = call_dbg(&mut pm, 0x9501, &[])?;
        let mut info_w = [0u32; 21];
        for (i, slot) in info_w.iter_mut().enumerate() {
            let off = tx_va + 0x0C + 4 * i as u32;
            *slot =
                u32::from_le_bytes([pm.u8(off), pm.u8(off + 1), pm.u8(off + 2), pm.u8(off + 3)]);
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
                    if ch == 0 || p.len() >= 64 {
                        break;
                    }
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
                // Real silicon FAT read (DP2M 0xA00B8674..0xA00B869C): returns -501 (MDF_ERR_EOF) when cur_pos >= file_size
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
            let sd_removed: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
            let sr = Rc::clone(&sd_removed);
            pm.stub_on(b.sym("stock_mdf_remove"), move |c| {
                let mut p = String::new();
                let mut a = c.r[0];
                loop {
                    let ch = c.r8(a);
                    if ch == 0 || p.len() >= 64 {
                        break;
                    }
                    p.push(ch as char);
                    a += 1;
                }
                sr.borrow_mut().push(p);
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

            let push_ptp_data = |q: &Rc<RefCell<std::collections::VecDeque<Vec<u8>>>>,
                                 payload: &[u8]| {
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
            let pkg_len = b.img.model.pkg_len() as u32;
            let s3_off = b.img.model.s3_off() as u32;
            let mut pkg = vec![0u8; 1200];
            pkg[0..8].copy_from_slice(b"SIGMA.CO");
            pkg[8..12].copy_from_slice(&[b'D', b'P', model_digit, b'M']);
            pkg[0x10..0x14].copy_from_slice(b"2.00");
            pkg[0x64..0x68].copy_from_slice(&s3_off.to_le_bytes());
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

            // Reject version below stock floor & undersized package length
            let (_, r_lowver) = call_dbg(&mut pm, 0x9505, &[1, 101, pkg_len])?;
            let (_, r_small) = call_dbg(&mut pm, 0x9505, &[1, 200, 1200])?;

            // Reject cross-model package on chunk 0 & auto-unlink partial file
            sd_removed.borrow_mut().clear();
            let (_, r_beg0) = call_dbg(&mut pm, 0x9505, &[1, 200, pkg_len])?;
            let mut bad_pkg = pkg[..256].to_vec();
            bad_pkg[10] = if model_digit == b'2' { b'1' } else { b'2' };
            push_ptp_data(&rx_queue, &bad_pkg);
            let (_, r_badmod) = call_dbg(&mut pm, 0x9505, &[2, 0, 256])?;
            let rm_after_badmod = sd_removed.borrow().len();

            // Reject header version mismatch & auto-unlink
            let (_, r_begv) = call_dbg(&mut pm, 0x9505, &[1, 200, pkg_len])?;
            let mut bad_ver = pkg[..256].to_vec();
            bad_ver[0x10..0x14].copy_from_slice(b"1.05");
            push_ptp_data(&rx_queue, &bad_ver);
            let (_, r_badver) = call_dbg(&mut pm, 0x9505, &[2, 0, 256])?;
            let rm_after_badver = sd_removed.borrow().len();

            // Happy path: BEGIN -> multi-packet chunk 0 (700B = 512+200) -> wrong offset reject -> single-pkt chunk 1 (500B = 512B) -> FINISH_VERIFY -> ABORT cleanup
            gno_resps.borrow_mut().clear();
            let (_, r_beg) = call_dbg(&mut pm, 0x9505, &[1, 200, pkg_len])?;
            push_ptp_data(&rx_queue, &pkg[..700]);
            let (_, _) = call_dbg(&mut pm, 0x9505, &[2, 0, 700])?;
            let w0_resp = gno_resps.borrow().last().copied();
            push_ptp_data(&rx_queue, &pkg[700..]);
            let (_, r_badoff) = call_dbg(&mut pm, 0x9505, &[2, 704, 500])?;
            push_ptp_data(&rx_queue, &pkg[700..]);
            let (_, _) = call_dbg(&mut pm, 0x9505, &[2, 700, 500])?;
            let w1_resp = gno_resps.borrow().last().copied();

            // Finish CRC-32 verify on the 1200B written slice (override fw_stage.expected so verify stays fast)
            pm.cpu.w32(b.sym("fw_stage") + 8, 1200);
            let (fv_lens, fv_resps) = call_dbg(&mut pm, 0x9505, &[3])?;
            let fv_bytes = u32::from_le_bytes([
                pm.u8(tx_va + 12),
                pm.u8(tx_va + 13),
                pm.u8(tx_va + 14),
                pm.u8(tx_va + 15),
            ]);
            let fv_crc = u32::from_le_bytes([
                pm.u8(tx_va + 16),
                pm.u8(tx_va + 17),
                pm.u8(tx_va + 18),
                pm.u8(tx_va + 19),
            ]);
            let rm_after_ok = sd_removed.borrow().len();
            let (_, r_abort) = call_dbg(&mut pm, 0x9505, &[4])?;
            let rm_after_abort = sd_removed.borrow().len();
            let exp_path = format!("I:\\DP{}MV200.bin", char::from(model_digit));
            r.eq(
                (r_lowver, r_small, r_beg0, r_badmod, rm_after_badmod, r_begv, r_badver, rm_after_badver, r_beg, w0_resp, r_badoff, w1_resp),
                (vec![0x201D], vec![0x201D], vec![0x2001], vec![0x201D], 1, vec![0x2001], vec![0x201D], 2, vec![0x2001], Some((1, 0x2001, 700)), vec![0x201D], Some((1, 0x2001, 1200))),
                "ptp_default_hook (0x9505 Dp2mFwStage guards): rejects low version, short size, cross-model/version mismatch w/ unlink, & bad offset",
            );
            r.eq(
                (fv_lens, fv_resps, fv_bytes, fv_crc, sd_path.borrow().as_str(), *rx_done_cnt.borrow(), sd_data.borrow().as_slice() == pkg.as_slice(), rm_after_ok, r_abort, rm_after_abort),
                (vec![8], vec![0x2001], 1200, exp_crc, exp_path.as_str(), 4, true, 2, vec![0x2001], 3),
                "ptp_default_hook (0x9505 Dp2mFwStage verify): model-jailed SD path, multi/single-pkt RX, bit-exact SD read-back CRC-32, & abort unlink",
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
            let (_, wr_mmio4) =
                call_dbg(&mut pm, 0x9503, &[0x6000_0008, 0xA5A5_5A5A, 0x4D4D_4904])?;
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
            let str2_eos: String = (2..str2_len)
                .step_by(2)
                .map(|i| pm.u8(str2_va + i as u32) as char)
                .collect();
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
                pm.stub_on(b.sym("stock_set_alert_flag"), move |_| {
                    *a.borrow_mut() += 1;
                    Some(0)
                });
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
            let egdi: Vec<u8> = (0..egdi_len)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
            let vext = u32::from_le_bytes(egdi[2..6].try_into().unwrap());
            let eops = u32::from_le_bytes(egdi[11..15].try_into().unwrap());
            let egdi_ascii: String = egdi
                .iter()
                .copied()
                .filter(|&b| (0x20..0x7F).contains(&b))
                .map(char::from)
                .collect();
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
            pm.cpu.stub(b.sym("stock_av_get"), Some(1)); // f/2.8 -> 0x20
            pm.cpu.stub(b.sym("stock_tv_get"), Some(25)); // 1/8s  -> 0x50
            pm.cpu.stub(b.sym("stock_iso_get"), Some(0x03)); // Sigma table 0x03 = ISO 200 -> EOS 0x50
            pm.cpu.stub(b.sym("stock_wb_get"), Some(2)); // Daylight (2) -> EOS 1
            pm.cpu.stub(s.get_expo_mode, Some(0)); // Sigma 0 = Manual -> EOS 3
            {
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_av_set"), move |c| {
                    sl.borrow_mut().push(("av", c.r[0]));
                    Some(0)
                });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_tv_set"), move |c| {
                    sl.borrow_mut().push(("tv", c.r[0]));
                    Some(0)
                });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_iso_set"), move |c| {
                    sl.borrow_mut().push(("iso", c.r[0]));
                    Some(0)
                });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_wb_set"), move |c| {
                    sl.borrow_mut().push(("wb", c.r[0]));
                    Some(0)
                });
                let sl = Rc::clone(&set_log);
                pm.stub_on(b.sym("stock_usb_snap_set"), move |c| {
                    sl.borrow_mut().push(("snap", c.r[0]));
                    Some(0)
                });
            }
            let parse_eos_props = |buf: &[u8]| -> (BTreeMap<u32, u32>, u32) {
                let mut props = BTreeMap::<u32, u32>::new();
                let mut avail_cnt = 0u32;
                let mut off = 0usize;
                while off + 8 <= buf.len() {
                    let sz = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
                    let ty = u32::from_le_bytes(buf[off + 4..off + 8].try_into().unwrap());
                    if ty == 0 {
                        break;
                    }
                    if ty == 0xC189 && off + 16 <= buf.len() {
                        let pid = u32::from_le_bytes(buf[off + 8..off + 12].try_into().unwrap());
                        let val = u32::from_le_bytes(buf[off + 12..off + 16].try_into().unwrap());
                        props.insert(pid, val);
                    } else if ty == 0xC18A {
                        avail_cnt += 1;
                    }
                    if sz < 8 {
                        break;
                    }
                    off += sz;
                }
                (props, avail_cnt)
            };
            let (_, r14) = call_dbg(&mut pm, 0x9114, &[1])?;
            let (_, r15) = call_dbg(&mut pm, 0x9115, &[1])?;
            let (ev_lens, ev_resps) = call_dbg(&mut pm, 0x9116, &[])?;
            let ev_len = ev_lens[0] as usize;
            let ev_buf: Vec<u8> = (0..ev_len)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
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
            let ev2_buf: Vec<u8> = (0..ev2_lens[0] as usize)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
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
            for (prop, val) in [
                (0xD101u32, 0x30u32),
                (0xD103, 0x58),
                (0xD103, 0x00),
                (0xD109, 3),
            ] {
                pm.cpu.write_bytes(eos_rx_va + 0x0C, &12u32.to_le_bytes());
                pm.cpu.write_bytes(eos_rx_va + 0x10, &prop.to_le_bytes());
                pm.cpu.write_bytes(eos_rx_va + 0x14, &val.to_le_bytes());
                let (_, rp) = call_dbg(&mut pm, 0x9110, &[])?;
                r.eq(
                    rp,
                    vec![0x2001],
                    format!("EOS 0x9110 SetDevicePropValueEx {prop:#x}={val:#x} returns OK"),
                );
            }
            let (_, rsnap) = call_dbg(&mut pm, 0x910F, &[])?;
            r.eq(
                (rsnap, set_log.borrow().clone()),
                (vec![0x2001], vec![("av", 7), ("iso", 0x04), ("iso", 0x01), ("wb", 5), ("snap", 1)]),
                "EOS 0x9110 SetDevicePropValueEx & 0x910F RemoteRelease: writes real Sigma ISO/Av/WB setters & kicks capture",
            );

            // SD-backed capture push: eos_jpg_create_hook -> eos_notify_captured -> 0x9116 emits 0xC186 -> 0x9103 GOI -> 0x9117 clears
            let path_va = 0xA1E1_0100u32;
            pm.cpu
                .write_bytes(path_va, b"D:/DCIM/100SIGMA/SDI00001.JPG ");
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
            let c186_buf: Vec<u8> = (0..c186_lens[0] as usize)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
            let mut got_c186 = None;
            let mut off = 0usize;
            while off + 8 <= c186_buf.len() {
                let sz = u32::from_le_bytes(c186_buf[off..off + 4].try_into().unwrap()) as usize;
                let ty = u32::from_le_bytes(c186_buf[off + 4..off + 8].try_into().unwrap());
                if ty == 0 {
                    break;
                }
                if ty == 0xC186 && sz >= 0x20 && off + sz <= c186_buf.len() {
                    let h = u32::from_le_bytes(c186_buf[off + 8..off + 12].try_into().unwrap());
                    let fmt =
                        u16::from_le_bytes(c186_buf[off + 12..off + 14].try_into().unwrap()) as u32;
                    let fsz =
                        u32::from_le_bytes(c186_buf[off + 0x14..off + 0x18].try_into().unwrap());
                    let name_end = c186_buf[off + 0x1C..off + sz]
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(0);
                    let fname =
                        String::from_utf8_lossy(&c186_buf[off + 0x1C..off + 0x1C + name_end])
                            .into_owned();
                    got_c186 = Some((h, fmt, fsz, fname));
                }
                if sz < 8 {
                    break;
                }
                off += sz;
            }
            let (goi_l, goi_r) = call_dbg(&mut pm, 0x9103, &[0x2000_0001])?;
            let goi_buf: Vec<u8> = (0..goi_l[0] as usize)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
            let goi_ascii: String = goi_buf[0x34..]
                .iter()
                .copied()
                .filter(|&b| (0x20..0x7F).contains(&b))
                .map(char::from)
                .collect();
            let (_, r17) = call_dbg(&mut pm, 0x9117, &[0x2000_0001])?;
            r.eq(
                (got_c186, goi_r, goi_ascii.as_str(), r17),
                (Some((0x2000_0001, 0x3801, 4096, "SDI00001.JPG".into())), vec![0x2001], "SDI00001.JPG", vec![0x2001]),
                "EOS capture pipeline: eos_jpg_create/notify -> 0xC186 (+0x14 size, +0x1C name) -> 0x9103 -> 0x9117 ack",
            );

            // USB Live View (0x9151/0x9152/0x9153 GetViewFinderData via M6M hardware Im_JPEG encoder)
            let lv_va = b.sym("lv_planes");
            for i in 0..4u32 {
                pm.cpu.w32(lv_va + i * 4, 0);
            }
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
                pm.stub_on(b.sym("stock_im_jpeg_open"), move |_| {
                    Some(*orc.borrow() as u32)
                });
                pm.cpu.stub(b.sym("stock_im_jpeg_init"), Some(0));
                let q = Rc::clone(&jpg_qual);
                pm.stub_on(b.sym("stock_im_jpeg_set_qual"), move |c| {
                    *q.borrow_mut() = c.r[0];
                    Some(0)
                });
                pm.cpu.stub(b.sym("stock_im_jpeg_set_enc"), Some(0));
                let g = Rc::clone(&jpg_geom);
                pm.stub_on(b.sym("stock_im_jpeg_start_enc"), move |c| {
                    let mng = c.r[0];
                    let ys = c.r16(mng);
                    let cs = c.r16(mng + 2);
                    let w = c.r16(mng + 4);
                    let h = c.r16(mng + 6);
                    let smpl = c.r8(mng + 0x29);
                    let dst = c.r32(mng + 0x24);
                    *g.borrow_mut() = (ys, cs, w, h, smpl, dst.is_multiple_of(64));
                    let mut jpg = vec![0xAAu8; 512];
                    jpg[0] = 0xFF;
                    jpg[1] = 0xD8;
                    jpg[510] = 0xFF;
                    jpg[511] = 0xD9;
                    c.write_bytes(dst, &jpg);
                    c.w32(mng + 8, 512);
                    Some(0)
                });
                let cl = Rc::clone(&jpg_closed);
                pm.stub_on(b.sym("stock_im_jpeg_close"), move |_| {
                    *cl.borrow_mut() += 1;
                    Some(0)
                });
            }
            let (_, r_busy) = call_dbg(&mut pm, 0x9153, &[0x0020_0000])?;
            *jpg_open_rc.borrow_mut() = 0;
            let (evf_lens, r_evf) = call_dbg(&mut pm, 0x9153, &[0x0020_0000])?;
            let evf_len = evf_lens[0] as usize;
            let evf_buf: Vec<u8> = (0..evf_len)
                .map(|i| pm.u8(tx_va + 0x0C + i as u32))
                .collect();
            let b1_len = u32::from_le_bytes(evf_buf[0..4].try_into().unwrap());
            let b1_ty = u32::from_le_bytes(evf_buf[4..8].try_into().unwrap());
            let soi = (evf_buf[8], evf_buf[9], evf_buf[8 + 510], evf_buf[8 + 511]);
            // parse trailing TLV types after Block 1
            let mut evf_types = Vec::new();
            let mut off = 0usize;
            while off + 8 <= evf_buf.len() {
                let sz = u32::from_le_bytes(evf_buf[off..off + 4].try_into().unwrap()) as usize;
                let ty = u32::from_le_bytes(evf_buf[off + 4..off + 8].try_into().unwrap());
                evf_types.push(ty);
                if sz < 8 {
                    break;
                }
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
                return Err(format!(
                    "usb_rst_ptp_chk SP drift: {:#x} != {:#x}",
                    pm.cpu.r[13],
                    sp + 0x28
                ));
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
                return Err(format!(
                    "usb_disc_ptp_chk SP drift: {:#x} != {:#x}",
                    pm.cpu.r[13],
                    sp + 8
                ));
            }
            Ok((
                pm.u8(s.usb_class_state + 2),
                *ptp_resets.borrow(),
                pm.cpu.r[4],
            ))
        };
        let rst_res = (
            run_rst_site(&mut pm, 1)?,
            run_rst_site(&mut pm, 3)?,
            run_rst_site(&mut pm, 2)?,
        );
        let disc_res = (
            run_disc_site(&mut pm, 1)?,
            run_disc_site(&mut pm, 3)?,
            run_disc_site(&mut pm, 2)?,
        );
        r.eq(
            (rst_res, disc_res),
            (((0x42, 0), (0, 1), (0, 2)), ((0x42, 2, 0xCAFE_BABE), (0, 3, 0xCAFE_BABE), (0, 4, 0xCAFE_BABE))),
            "stock bus-reset & disconnect patched sites end-to-end: class 2 & 3 call ptp_reset and return with balanced SP/r4",
        );

        // 7b. fast F_USB20 FIFO TX/RX: bit-exact parity with stock PIO across lengths & alignments + instruction speedup
        {
            let stock_tx = model_addrs(b.img.model).usb_fifo_tx;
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
                    let ref_fifo: Vec<u8> =
                        (0..(len + 8)).map(|o| fm.cpu.r8(fifo_va + o)).collect();

                    for off in 0..(len + 8) {
                        fm.cpu.w8(fifo_va + off, 0xA5);
                    }
                    let c1 = fm.cpu.total_steps;
                    fm.call(fast_tx, &[fifo_off, src_base + align, len])?;
                    let dt_f = fm.cpu.total_steps - c1;
                    let got_fifo: Vec<u8> =
                        (0..(len + 8)).map(|o| fm.cpu.r8(fifo_va + o)).collect();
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
        let ep0_tx_fn = b
            .stock
            .bl_target(s.usb_ep0_cls_bls[1] + 0x52)
            .expect("EP0 TX BL");
        let ep0_st_fn = b
            .stock
            .bl_target(s.usb_ep0_cls_bls[1] + 0x0A)
            .expect("EP0 STALL BL");
        {
            let tx = Rc::clone(&ep0_tx_cnt);
            pm.stub_on(ep0_tx_fn, move |_| {
                *tx.borrow_mut() += 1;
                Some(0)
            });
            let st = Rc::clone(&ep0_st_cnt);
            pm.stub_on(ep0_st_fn, move |_| {
                *st.borrow_mut() += 1;
                Some(0)
            });
        }
        let run_ep0_in =
            |pm: &mut Machine, setup: &[u8; 8]| -> Result<(u32, u32, u8, u32, [u8; 4]), String> {
                *ep0_tx_cnt.borrow_mut() = 0;
                *ep0_st_cnt.borrow_mut() = 0;
                let sp = STACK.1 - 0x200;
                let r4_va = 0xA038_0400u32;
                let r6_va = 0xA038_0440u32;
                pm.cpu.w32(s.usb_class_state + 4, 3); // pure PTP
                pm.cpu.write_bytes(sp, setup);
                pm.cpu.w16(sp + 0x0C, 0);
                pm.cpu.w32(sp + 0x1C, 0xDEAD_BEE1); // return pc for pop {r0..r6, pc}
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
                    return Err(format!(
                        "stock EP0 IN SP drift: {:#x} != {:#x}",
                        pm.cpu.r[13],
                        sp + 0x20
                    ));
                }
                let buf_ptr = pm.u32(r6_va + 0x08);
                let bytes = if buf_ptr != 0 {
                    [
                        pm.u8(buf_ptr),
                        pm.u8(buf_ptr + 1),
                        pm.u8(buf_ptr + 2),
                        pm.u8(buf_ptr + 3),
                    ]
                } else {
                    [0; 4]
                };
                Ok((
                    *ep0_tx_cnt.borrow(),
                    *ep0_st_cnt.borrow(),
                    pm.u8(r4_va + 0x11),
                    pm.u32(r6_va + 0x10),
                    bytes,
                ))
            };
        let ep0_ok = run_ep0_in(&mut pm, &[0xA1, 0x67, 0, 0, 0, 0, 0, 4])?;
        let ep0_bad = run_ep0_in(&mut pm, &[0xA1, 0x65, 0, 0, 0, 0, 0, 4])?;
        r.eq(
            (ep0_ok, ep0_bad),
            ((1, 0, 2, 4, [0x04, 0x00, 0x01, 0x20]), (0, 1, 0, 0, [0; 4])),
            "emulated stock EP0 IN ROM path with HLE stubs: 0x67 -> DATA IN 4B [04 00 01 20] + TX, unknown 0x65 -> STALL",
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
        r.eq(
            (dirty_vbus, dirty_tick),
            (0, (0, 0, 0)),
            "USB/AV debouncer: dirty-SDRAM warm boot (0xFF .bss) never fires false USB/AV or VBUS",
        );

        // Early-boot unlatched VBUS pass-through
        let pre0 = tick(&mut cm, 0, 0, 0)?;
        let pre1 = tick(&mut cm, 0, 0, 1)?;
        r.eq(
            (pre0, pre1),
            ((0, 0, 0), (0, 0, 1)),
            "usb_vbus_hook: passes through raw VBUS while unlatched",
        );

        // Flow (a): USB plugged into camera first for 100 ticks (>=2.5 s) before phone connected -> AV stays 0
        let mut av_fired = false;
        for _ in 0..100 {
            let (u, a, _) = tick(&mut cm, 0, 1, 0)?;
            if u != 0 || a != 0 {
                av_fired = true;
            }
        }
        // 1st USB tick resets AV counter & stays unlatched; 2nd USB tick latches USB
        let u1 = tick(&mut cm, 1, 0, 1)?;
        let u2 = tick(&mut cm, 1, 0, 1)?;
        r.eq((av_fired, u1, u2), (false, (0, 0, 1), (1, 0, 1)), "usb_cable_hook: latches after 2 ticks (>=50 ms) without false AV-out during 2.5 s camera-first plug-in");

        // 15-tick (>=375 ms) VBUS dip while sense stays grounded (raw_av=1, raw_vbus=0):
        // USB latch & MWUSB VBUS stay 1, AV-out stays 0
        let mut dip_ok = true;
        for _ in 0..15 {
            if tick(&mut cm, 0, 1, 0)? != (1, 0, 1) {
                dip_ok = false;
            }
        }
        // 1 recovery tick resets off-counter so another 15-tick dip still holds
        let rec = tick(&mut cm, 1, 0, 1)?;
        for _ in 0..15 {
            if tick(&mut cm, 0, 1, 0)? != (1, 0, 1) {
                dip_ok = false;
            }
        }
        // Flow (b): unplug at phone end while jack stays in camera (raw_av=1, raw_usb=0):
        // 16th low tick (>=400 ms) releases USB latch & MWUSB VBUS drops to 0, AND sticky usb_seen keeps AV=0 indefinitely
        let drop16 = tick(&mut cm, 0, 1, 0)?;
        let mut post_unplug_av = false;
        for _ in 0..200 {
            if tick(&mut cm, 0, 1, 0)? != (0, 0, 0) {
                post_unplug_av = true;
            }
        }
        r.eq(
            (dip_ok, rec, drop16, post_unplug_av),
            (true, (1, 0, 1), (0, 0, 0), false),
            "USB latch holds through 375 ms VBUS dips, releases at 400 ms, and sticky usb_seen blocks AV-out while plug stays in camera",
        );

        // Sustained AV-pin low (unpowered USB cable plugged in indefinitely) never fires TV-out; usb_boot_reset clears USB latch
        let mut av_ever = false;
        for _ in 0..300 {
            if tick(&mut cm, 0, 1, 0)? != (0, 0, 0) {
                av_ever = true;
            }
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

    Ok(())
}
