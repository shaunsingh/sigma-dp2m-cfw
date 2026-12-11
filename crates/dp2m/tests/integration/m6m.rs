use std::cell::Cell;
use std::rc::Rc;

use dp2m_emu::arm9::HookAction;
use dp2m_emu::image::CameraModel;
use dp2m_emu::sim::{Camera, Key};
use dp2m_emu::verify::run_suites;

use super::common;

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 100_000_000;

#[test]
fn native_m6m_verify_all_suites() {
    let m = common::built_dp2m();
    let results = run_suites(&m.build, &[], false);
    let expected = ["m6m", "custom", "labels"];
    assert_eq!(results.len(), expected.len());
    for (s, name) in results.iter().zip(expected) {
        assert_eq!(s.name, name);
        assert_eq!(s.fail, 0, "{name} failures: {:?}", s.details);
        assert!(s.pass > 0, "{name}: expected >0 checks");
    }
    let mut cam = Camera::from_package(&m.pkg).expect("boot DP2M package");
    assert_flasher_guards(&mut cam, CameraModel::Dp2m, &m.stock, &m.pkg);
}

#[test]
fn multi_merrill_dp1m_dp3m_verify_and_sim() {
    for model in [CameraModel::Dp1m, CameraModel::Dp3m] {
        let Some(m) = common::built_model(model) else {
            continue;
        };
        assert_eq!(m.build.img.model, model);
        assert_eq!(m.build.stock.model, model);
        let results = run_suites(&m.build, &[], false);
        for (s, name) in results.iter().zip(["m6m", "custom", "labels"]) {
            assert_eq!(s.name, name);
            assert_eq!(s.fail, 0, "{} {name} failures: {:?}", model.name(), s.details);
            assert!(s.pass > 0, "{} {name}: expected >0 checks", model.name());
        }

        let mut cam = Camera::from_package(&m.pkg).expect("boot patched multi-model package");
        assert_eq!(cam.model(), model);
        assert_eq!(cam.screen_id(), 0x15, "{} did not boot to LV", model.name());
        cam.press(Key::Menu);
        assert_eq!(cam.screen_id(), 0x1B);
        cam.press(Key::Menu);
        assert_eq!(cam.screen_id(), 0x15);
        cam.press(Key::Qs);
        assert_eq!(cam.screen_id(), 0x1A);
        cam.press(Key::Ok);
        assert_eq!(cam.screen_id(), 0x15);

        // Velvia 100 (cm 25) + 3D spectral + grain + halation + X3 fill -> full dual-CPU FR80 capture
        let s = cam.stock();
        cam.cpu_mut().w8(s.nv_engine, 1);
        cam.cpu_mut().w8(s.nv_grain, 1);
        cam.cpu_mut().w8(s.nv_halation, 1);
        cam.cpu_mut().w8(s.nv_fill, 1);
        cam.set_color_mode(25);
        cam.set_meter_mode(2);
        let _ = cam.render_lcd();
        let insns = cam.press(Key::Shutter);
        assert!(insns > 500_000, "{} expected FR80 capture insns, got {insns}", model.name());
        assert!(cam.in_playback());
        let cap = cam.last_capture().expect("capture recorded");
        assert_eq!(cap.p1d, (1 << 5) | (7 << 2) | 1);
        assert_eq!(cap.tag59, "Velvia 100");
        assert!(cap.m5_insns > 500_000);
        cam.press(Key::Play);
        assert!(!cam.in_playback());

        // cold-boot regression: Powder Blue + ISO 50 -> NOR flush -> cold reboot w/ poisoned .bss
        cam.set_color_mode(14);
        cam.cpu_mut().w8(s.nv_iso_step, 1);
        cam.cpu_mut().w8(s.nv_iso, 1);
        cam.press(Key::Shutter);
        assert!(cam.in_playback(), "{} Powder Blue + ISO 50 capture must succeed", model.name());
        cam.flush_nvram();
        let saved_nor = cam.nor_bytes();
        let mut rebooted = Camera::from_package_cold_boot_fill(&m.pkg, Some(&saved_nor), Some(0xA5), true)
            .expect("cold reboot after Powder Blue + ISO 50");
        assert_eq!(rebooted.screen_id(), 0x15, "{} cold reboot must reach LV", model.name());
        assert_eq!(rebooted.early_boot_mcas_calls(), 0, "{} early-boot MCAS gate tripped", model.name());
        assert_eq!(rebooted.color_mode(), 14, "{} Powder Blue must persist across cold reboot", model.name());
        assert_eq!(rebooted.cpu().r8(s.nv_iso), 1, "{} ISO 50 must persist across cold reboot", model.name());
        let _ = rebooted.render_lcd();
        assert!(rebooted.cpu().last_error.is_none(), "{} cold reboot error: {:?}", model.name(), rebooted.cpu().last_error);
        assert_flasher_guards(&mut rebooted, model, &m.stock, &m.pkg);
    }
}

fn assert_flasher_guards(cam: &mut Camera, model: CameraModel, stock: &[u8], pkg: &[u8]) {
    let s = cam.stock();
    let decode_bl = |c: &Camera, site: u32| -> u32 {
        let h0 = u32::from(c.cpu().r16(site));
        let h1 = u32::from(c.cpu().r16(site + 2));
        let off = ((((h0 & 0x7FF) << 12) | ((h1 & 0x7FF) << 1)) as i32) << 9 >> 9;
        (site + 4).wrapping_add(off as u32) | 1
    };
    let qs_va = decode_bl(cam, s.qs_validate_site);
    let upd_va = decode_bl(cam, s.upd_validate_site);
    let path_va = 0xA1F0_0000u32;
    let write_cstr = |c: &mut Camera, p: &str| {
        for (i, b) in p.bytes().enumerate() {
            c.cpu_mut().w8(path_va + i as u32, b);
        }
        c.cpu_mut().w8(path_va + p.len() as u32, 0);
    };
    let call_val = |c: &mut Camera, fn_va: u32, name: &str, data: Vec<u8>| -> u32 {
        c.clear_sd_files();
        c.mount_sd_file(name, data);
        write_cstr(c, name);
        let r = c.cpu_mut().call(fn_va, &[path_va], &[], 0xA1F8_0000, 120_000_000)
            .expect("flasher guard call must return").0;
        assert_eq!(c.open_sd_fds(), 0, "{} flasher guard leaked SD fd", model.name());
        r
    };

    let expected_bridge = if model == CameraModel::Dp1m { 0x900000u32 } else { 0x800000u32 };
    let c7x_name = format!("I:\\{}", model.m6m_filename());
    let pkg_name = format!("I:\\{}200.bin", model.pkg_prefix());
    let stock_raw = stock[model.s3_off()..model.s3_off() + dp2m_emu::image::C78_LEN].to_vec();
    let cfw_raw = pkg[model.s3_off()..model.s3_off() + dp2m_emu::image::C78_LEN].to_vec();
    let bridge_len = 0x20000usize + expected_bridge as usize;
    let stock_bridge = stock[0x80..0x80 + bridge_len].to_vec();

    // QS+MODE accepts valid stock raw, CFW raw, & full bridge slice
    assert_eq!(call_val(cam, qs_va, &c7x_name, stock_raw.clone()), 0x800000, "{} QS+MODE stock raw", model.name());
    assert_eq!(call_val(cam, qs_va, &c7x_name, cfw_raw), 0x800000, "{} QS+MODE CFW raw", model.name());
    assert_eq!(call_val(cam, qs_va, &c7x_name, stock_bridge), expected_bridge, "{} QS+MODE bridge slice", model.name());
    // QS+MODE MUST reject SIGMA.CO rename (IPL brick vector) & truncated raw slices
    assert_eq!(call_val(cam, qs_va, &c7x_name, stock.to_vec()), 0, "{} QS+MODE must reject SIGMA.CO rename", model.name());
    assert_eq!(call_val(cam, qs_va, &c7x_name, stock_raw[..stock_raw.len() - 1].to_vec()), 0, "{} QS+MODE must reject 1B-short raw slice", model.name());
    assert_eq!(call_val(cam, qs_va, &c7x_name, stock_raw[..0x30000].to_vec()), 0, "{} QS+MODE must reject truncated raw slice", model.name());
    if model == CameraModel::Dp1m {
        assert_eq!(call_val(cam, qs_va, &c7x_name, stock[0x80..0x80 + 0x820000].to_vec()), 0, "DP1M QS+MODE must reject truncated bridge slice");
    }

    // Setup > Firmware Update stage-1 accepts real stock & real CFW packages
    assert_eq!(call_val(cam, upd_va, &pkg_name, stock.to_vec()), expected_bridge, "{} updater must accept stock package", model.name());
    assert_eq!(call_val(cam, upd_va, &pkg_name, pkg.to_vec()), expected_bridge, "{} updater must accept CFW package", model.name());
    // Setup > Firmware Update stage-1 MUST reject wrong-model, truncated, bad-M5, & bad-S3 packages
    let mut wrong_model = pkg.to_vec();
    wrong_model[10] = if wrong_model[10] == b'2' { b'3' } else { b'2' };
    assert_eq!(call_val(cam, upd_va, &pkg_name, wrong_model), 0, "{} updater must reject cross-model package", model.name());
    assert_eq!(call_val(cam, upd_va, &pkg_name, pkg[..pkg.len() - 1].to_vec()), 0, "{} updater must reject 1B-short package", model.name());
    assert_eq!(call_val(cam, upd_va, &pkg_name, pkg[..0x900000].to_vec()), 0, "{} updater must reject mid-M5 truncated package", model.name());
    let mut bad_m5 = pkg.to_vec();
    bad_m5[model.s2_off() + 0x1000] ^= 0x01;
    assert_eq!(call_val(cam, upd_va, &pkg_name, bad_m5), 0, "{} updater must reject corrupted M5 checksum", model.name());
    let mut bad_s3 = pkg.to_vec();
    bad_s3[model.s3_off()] ^= 0xFF;
    assert_eq!(call_val(cam, upd_va, &pkg_name, bad_s3), 0, "{} updater must reject corrupted final M6M magic", model.name());

    // mdf_remove HLE sanity: deleting a staged file removes it cleanly
    cam.clear_sd_files();
    cam.mount_sd_file(&pkg_name, vec![0u8; 64]);
    assert!(cam.sd_file(&pkg_name).is_some());
    write_cstr(cam, &pkg_name);
    let rm_rc = cam.cpu_mut().call(s.mdf_remove | 1, &[path_va], &[], 0xA1F8_0000, 100_000)
        .expect("mdf_remove call").0;
    assert_eq!(rm_rc, 0, "{} mdf_remove must succeed", model.name());
    assert!(cam.sd_file(&pkg_name).is_none(), "{} mdf_remove must unlink file", model.name());
}

#[test]
fn fw_updater_screen_3b_confirm_event_contract() {
    const SCREEN_3B_HANDLER: u32 = 0xA005_FE7B; // screen 59 (0x3B) Thumb entry
    const UPD_STATE: u32 = 0xA07F_27EA;         // +0x0 u8 fw_kind, +0x6 u16 can_update, +0x8 u16 updating
    const PREFLIGHT_FN: u32 = 0xA005_FD1D;
    const CABLE_FLAGS_RAM: u32 = 0xA07F_AA28;
    const NV_ZEBRALVL_VA: u32 = 0xA093_9692;

    // verify dp2m cam flash --confirm contract against real DP2M stock screen 0x3B ROM handler
    let img = common::built_dp2m();
    let mut cam = Camera::from_package(&img.pkg).expect("boot DP2M");

    // 0. entering stock Menu (0x1B) from LV clears leftover ARGB_FB overlays before opening 0x3B
    let argb_probe = dp2m_emu::stock::ARGB_FB + 640 * 212 * 4 + 320 * 4;
    cam.cpu_mut().w32(argb_probe, 0xFFFF_FFFF);
    cam.run_autonomous_open(0x1B, 0, MAX_STEPS, |_, _| {}).expect("open Menu 0x1B");
    assert_eq!(cam.screen_id(), 0x1B, "screen_goto(0x1B) must land on stock Menu");
    assert_eq!(cam.cpu().r32(argb_probe), 0, "Menu 0x1B enter must clear ARGB_FB overlays");

    let back_calls = Rc::new(Cell::new(0u32));
    let start_arg = Rc::new(Cell::new(0xFFFFu32));
    let start_calls = Rc::new(Cell::new(0u32));
    let flg_args = Rc::new(Cell::new((0u32, 0u32)));
    let wait_hit = Rc::new(Cell::new(false));

    cam.cpu_mut().add_hook(0xA000_F354, |_| HookAction::Return(Some(0)));
    cam.cpu_mut().add_hook(0xA005_FF46, |_| HookAction::Return(None));
    cam.cpu_mut().add_hook(0xA016_66B0, |_| HookAction::Return(Some(0)));
    {
        let bc = Rc::clone(&back_calls);
        cam.cpu_mut().add_hook(0xA004_2B80, move |_| {
            bc.set(bc.get() + 1);
            HookAction::Return(None)
        });
    }
    {
        let sc = Rc::clone(&start_calls);
        let sa = Rc::clone(&start_arg);
        cam.cpu_mut().add_hook(0xA016_975E, move |cpu| {
            sc.set(sc.get() + 1);
            sa.set(cpu.r[0]);
            HookAction::Return(Some(0))
        });
    }
    {
        let fa = Rc::clone(&flg_args);
        cam.cpu_mut().add_hook(0xA007_2DCC, move |cpu| {
            fa.set((cpu.r[0], cpu.r[1]));
            HookAction::Return(Some(0))
        });
    }
    {
        let wh = Rc::clone(&wait_hit);
        cam.cpu_mut().add_hook(0xA005_FE60, move |_| {
            wh.set(true);
            HookAction::Jump(0xA005_FE78 | 1)
        });
    }

    // 1. can_update == 0: event (4, 0x12) MUST refuse flash & pop back via screen_back()
    cam.cpu_mut().w8(UPD_STATE, 1);
    cam.cpu_mut().w16(UPD_STATE + 6, 0);
    cam.cpu_mut().w16(UPD_STATE + 8, 0);
    cam.cpu_mut().call(SCREEN_3B_HANDLER, &[4, 0x12], &[], CALL_SP, MAX_STEPS).expect("0x3B refuse");
    assert_eq!(back_calls.get(), 1, "can_update=0 must exit screen 0x3B via screen_back()");
    assert_eq!(start_calls.get(), 0, "can_update=0 must never call start_fw_update()");
    assert_eq!(cam.cpu().r16(UPD_STATE + 8), 0, "can_update=0 must leave updating_flag == 0");

    // 2. can_update == 1, fw_kind == 1: event (4, 0x12) MUST start package updater mode 3
    cam.cpu_mut().w8(UPD_STATE, 1);
    cam.cpu_mut().w16(UPD_STATE + 6, 1);
    cam.cpu_mut().w16(UPD_STATE + 8, 0);
    cam.cpu_mut().call(SCREEN_3B_HANDLER, &[4, 0x12], &[], CALL_SP, MAX_STEPS).expect("0x3B confirm");
    assert_eq!(back_calls.get(), 1, "can_update=1 must stay on screen 0x3B");
    assert_eq!(cam.cpu().r16(UPD_STATE + 8), 1, "can_update=1 must set updating_flag == 1");
    assert_eq!(start_calls.get(), 1, "can_update=1 must call start_fw_update once");
    assert_eq!(start_arg.get(), 3, "DP2MVxxx.bin (fw_kind=1) must pass updater mode 3");
    assert_eq!(flg_args.get(), (2, 4), "can_update=1 must trigger updater task via set_flg(2, 4)");
    assert!(wait_hit.get(), "can_update=1 must enter updater wait loop");

    // 3. stock pre-flight routine w/ fw_upd_cable_flags_hook: MSC blocks USB, PTP/EOS allows USB while blocking AV & Remote
    cam.cpu_mut().add_hook(0xA016_809A, |_| HookAction::Return(Some(2)));
    cam.cpu_mut().add_hook(0xA005_FB04, |_| HookAction::Return(Some(1)));
    cam.cpu_mut().add_hook(0xA004_0CC0, |_| HookAction::Return(Some(1)));
    cam.cpu_mut().add_hook(0xA016_80B2, |_| HookAction::Return(Some(4)));
    cam.cpu_mut().add_hook(0xA004_03E0, |_| HookAction::Return(Some(0)));

    cam.cpu_mut().w8(NV_ZEBRALVL_VA, 0x80); // MSC (0)
    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0xC000_0000);
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight MSC+USB");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "MSC mode must block USB cable during update");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x08, "MSC + USB cable must report err 0x08");

    for (mode, nv_byte) in [(1u8, 0x40u8), (2u8, 0x00u8)] {
        cam.cpu_mut().w8(NV_ZEBRALVL_VA, nv_byte);
        cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0xC000_0000);
        cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight PTP/EOS+USB");
        assert_eq!(cam.cpu().r16(UPD_STATE + 6), 1, "usb_mode={mode} must allow USB cable during update");
        assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0, "usb_mode={mode} must clear error code");
    }

    cam.cpu_mut().w8(NV_ZEBRALVL_VA, 0x00);
    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0x8400_0000); // AV cable
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight EOS+AV");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "EOS mode must block AV cable");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x10, "AV cable must report err 0x10");

    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0x8800_0000); // Remote cable
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight EOS+Remote");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "EOS mode must block Remote cable");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x20, "Remote cable must report err 0x20");

    assert!(cam.cpu().last_error.is_none(), "CPU error: {:?}", cam.cpu().last_error);
}
