mod common;

use std::process::Command;

use std::path::PathBuf;

use dp2m_emu::image::CameraModel;
use dp2m_emu::sim::{Camera, Key};
use dp2m_emu::verify::{Build, run_suites_with_artifacts};

fn check_labels_png(png: &[u8]) {
    fn be32(bytes: &[u8]) -> u32 {
        u32::from_be_bytes(bytes[..4].try_into().unwrap())
    }

    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let mut chunks = &png[8..];
    let mut dimensions = None;
    let mut idat = Vec::new();
    while !chunks.is_empty() {
        let len = be32(chunks) as usize;
        let data = &chunks[8..8 + len];
        match &chunks[4..8] {
            b"IHDR" => {
                assert!(dimensions.is_none() && idat.is_empty());
                assert_eq!(data.len(), 13);
                let (width, height) = (be32(data) as usize, be32(&data[4..]) as usize);
                assert!(width > 0 && height > 0);
                assert_eq!(&data[8..], &[8, 2, 0, 0, 0]);
                dimensions = Some((width, height));
            }
            b"IDAT" => {
                assert!(dimensions.is_some());
                idat.extend_from_slice(data);
            }
            b"IEND" => {
                assert_eq!(len, 0);
                assert_eq!(&chunks[8..], &0xAE42_6082u32.to_be_bytes());
                break;
            }
            other => panic!("unexpected PNG chunk: {other:?}"),
        }
        chunks = &chunks[12 + len..];
    }
    assert_eq!(&chunks[4..8], b"IEND");
    assert_eq!(idat[0], 0x78);
    assert_eq!(u16::from_be_bytes([idat[0], idat[1]]) % 31, 0);
    assert!(idat.len() > 64 && png.len() < 512 * 1024, "expected compact compressed PNG, got {} B", png.len());
    let (width, height) = dimensions.unwrap();
    assert_eq!((width, height), (2760, 1044));
}

#[test]
fn native_m6m_verify_all_suites() {
    common::with_fresh_build(|out, root| {
        let fw = root.join("data/DP2MV105.bin");
        let build = Build::load(out, &fw).expect("load fresh build artifacts");
        let artifacts = out.join("artifacts");
        let results = run_suites_with_artifacts(&build, &[], false, Some(&artifacts));

        let expected = [("m6m", 241), ("custom", 130), ("labels", 135)];
        assert_eq!(results.len(), expected.len());
        for (s, (name, min_pass)) in results.iter().zip(expected) {
            assert_eq!(s.name, name);
            assert!(!s.skipped, "suite {} unexpectedly skipped", s.name);
            assert_eq!(s.failed, 0, "{name} failures: {:?}", s.fails);
            assert!(s.passed >= min_pass, "{name}: expected at least {min_pass} checks, got {}", s.passed);
        }
        check_labels_png(&std::fs::read(artifacts.join("labels.png")).expect("read label contact sheet"));

        // default CLI verification must fail when a suite is skipped
        let syms_path = out.join("m6m/m6m.syms");
        let syms = std::fs::read_to_string(&syms_path).expect("read symbols");
        let mut removed = false;
        let mut incomplete_syms = syms
            .lines()
            .filter(|line| {
                let remove = line.split_whitespace().nth(2) == Some("label_icon");
                removed |= remove;
                !remove
            })
            .collect::<Vec<_>>()
            .join("\n");
        incomplete_syms.push('\n');
        assert!(removed, "test setup must remove label_icon");
        std::fs::write(&syms_path, incomplete_syms).expect("write incomplete symbols");

        let output = Command::new(env!("CARGO_BIN_EXE_dp2m"))
            .current_dir(root)
            .arg("verify")
            .arg(out)
            .arg("--quiet")
            .output()
            .expect("run CLI verifier with incomplete symbols");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "SKIP must fail the CLI:\n{stdout}\n{stderr}");
        assert!(stdout.contains("labels") && stdout.contains("SKIP"), "missing SKIP summary:\n{stdout}");
        assert!(
            stderr.contains("verification incomplete: skipped suites: labels"),
            "missing skipped-suite error:\n{stderr}"
        );
    });
}

#[test]
fn multi_merrill_dp1m_dp3m_verify_and_sim() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cases = [
        (CameraModel::Dp1m, "DP1M_FW", "data/ref/DP1MV104.bin", "DP1MV200.bin", "C77FRM.bin"),
        (CameraModel::Dp3m, "DP3M_FW", "data/ref/DP3MV102.bin", "DP3MV200.bin", "C79FRM.bin"),
    ];
    for (model, env_var, rel_path, pkg_name, m6m_name) in cases {
        let fw = std::env::var_os(env_var).map_or_else(|| root.join(rel_path), PathBuf::from);
        if !fw.is_file() {
            continue;
        }
        common::with_fresh_build_for(Some(&fw), |out, _| {
            assert!(out.join(pkg_name).is_file(), "missing {pkg_name}");
            assert!(out.join(m6m_name).is_file(), "missing {m6m_name}");
            assert!(out.join("Firm.bin").is_file(), "missing Firm.bin");

            let build = Build::load(out, &fw).expect("load multi-model build artifacts");
            assert_eq!(build.img.model, model);
            assert_eq!(build.stock.model, model);
            let results = run_suites_with_artifacts(&build, &[], false, None);
            for (s, (name, min_pass)) in results.iter().zip([("m6m", 405), ("custom", 136), ("labels", 200)]) {
                assert_eq!(s.name, name);
                assert!(!s.skipped, "{} suite {} skipped", model.name(), s.name);
                assert_eq!(s.failed, 0, "{} {name} failures: {:?}", model.name(), s.fails);
                assert!(s.passed >= min_pass, "{} {name}: got {} < {min_pass}", model.name(), s.passed);
            }

            let pkg = std::fs::read(out.join(pkg_name)).expect("read patched package");
            let mut cam = Camera::from_package(&pkg).expect("boot patched multi-model package");
            assert_eq!(cam.model(), model);
            assert_eq!(cam.screen_id(), 0x15, "{} did not boot to LV", model.name());
            cam.press(Key::Menu);
            assert_eq!(cam.screen_id(), 0x1B);
            cam.press(Key::Right);
            cam.press(Key::Right);
            cam.press(Key::Menu);
            assert_eq!(cam.screen_id(), 0x15);
            cam.press(Key::Qs);
            assert_eq!(cam.screen_id(), 0x1A);
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x15);

            // Film mode (Velvia 100 = cm 25) + 3D spectral + grain + halation + X3 fill -> full dual-CPU FR80 capture
            let s = cam.stock();
            let (nv_engine, nv_grain, nv_halation, nv_fill) = (s.nv_engine, s.nv_grain, s.nv_halation, s.nv_fill);
            cam.cpu_mut().w8(nv_engine, 1);
            cam.cpu_mut().w8(nv_grain, 1);
            cam.cpu_mut().w8(nv_halation, 1);
            cam.cpu_mut().w8(nv_fill, 1);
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

            // QS dial-only auto-hide on multi-model: D-pad keeps full overview, DialRight hides to larger right-edge guide, 1.8s idle restores
            cam.press(Key::Qs);
            cam.press(Key::Qs);
            cam.press(Key::Down);
            let osd_dpad_nz: usize = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + 640 * 424]
                .iter()
                .filter(|&&b| b != 0)
                .count();
            assert!(osd_dpad_nz > 50_000, "{} QS D-pad Down must keep full overview", model.name());
            cam.press(Key::DialRight);
            let osd = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + 640 * 424];
            let main_nz: usize = (0..424usize)
                .map(|y| osd[y * 640..y * 640 + 550].iter().filter(|&&b| b != 0).count())
                .sum();
            let guide_nz: usize = (92..332usize)
                .map(|y| osd[y * 640 + 550..y * 640 + 640].iter().filter(|&&b| b != 0).count())
                .sum();
            let borderless = (92..332usize).all(|y| osd[y * 640 + 551] == 0);
            let right_accent = (92..332usize).any(|y| matches!(osd[y * 640 + 636], 0x27 | 0x33 | 0x34 | 0x2B));
            assert_eq!(main_nz, 0, "{} QS Color Mode DialRight must clear main LV area", model.name());
            assert!(borderless, "{} QS right-edge guide must be borderless (no card box at x=551)", model.name());
            assert!(right_accent, "{} QS right-edge guide must draw bank accent bar at x=636", model.name());
            assert!((1_200..=10_000).contains(&guide_nz), "{} QS borderless right-edge guide nz={guide_nz}", model.name());
            cam.advance_ms(1_900);
            let osd_restored_nz: usize = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + 640 * 424]
                .iter()
                .filter(|&&b| b != 0)
                .count();
            assert!(osd_restored_nz > 50_000, "{} QS idle 1.9s must auto-restore full overview", model.name());
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x15);

            // Shoot P5 row 5 = Focus Settings (Screen 0x22): row 0 AF Limit Mode -> Screen 0x1C, row 1 Focus Ring Control
            cam.press(Key::Menu);
            for _ in 0..2 {
                cam.press(Key::Right);
            }
            for _ in 0..6 {
                cam.press(Key::Down); // row 5 = Focus Settings (Screen 0x22)
            }
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x22, "{} Shoot P5 row 5 Focus Settings must open Screen 0x22", model.name());
            cam.press(Key::Ok); // row 0 = AF Limit Mode
            if model == CameraModel::Dp1m {
                // DP1M defaults AF Limit Mode to Off (0); DP3M defaults to On (1)
                cam.press(Key::Down);
            }
            cam.press(Key::Right);
            assert_eq!(cam.screen_id(), 0x1C, "{} Focus Settings row 0 AF Limit Mode -> On -> Right must launch Screen 0x1C", model.name());
            cam.press(Key::Right);
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x22, "{} OK on Screen 0x1C must return to Screen 0x22", model.name());
            let exp_step1 = if model == CameraModel::Dp1m { -357i16 } else { -1678i16 };
            assert_eq!(
                cam.cpu().r16_be(s.nv_block + 0x96) as i16,
                exp_step1,
                "{} Screen 0x1C 1 step right must save {exp_step1}",
                model.name()
            );
            // toggle Focus Ring Control (row 1, below AF Limit Mode) -> Linear Fast (1) and pop back through 0x1B -> 0x15
            cam.press(Key::Down);
            cam.press(Key::Ok);
            cam.press(Key::Down);
            cam.press(Key::Ok);
            assert_eq!((cam.cpu().r8(s.nv_peakcol) >> 2) & 3, 1, "{} Focus Ring Control must save Linear Fast (1)", model.name());
            cam.press(Key::Menu);
            assert_eq!(cam.screen_id(), 0x1B);
            cam.press(Key::Menu);
            assert_eq!(cam.screen_id(), 0x15);

            // Powder Blue (14) at strength 0 vs +5 + DuoTone #8 Cyanotype (19, pal 7) on DP1M & DP3M
            cam.cpu_mut().w8(nv_engine, 1);
            cam.cpu_mut().w8(nv_grain, 0);
            cam.cpu_mut().w8(nv_halation, 0);
            cam.cpu_mut().w8(nv_fill, 0);
            cam.cpu_mut().w8(s.nv_block + 0x10, 0); // NV_CM_EFFECT = 0
            cam.set_color_mode(14); // Powder Blue
            cam.press(Key::Shutter);
            let cap_pb0 = cam.last_capture().expect("Powder Blue 0 capture");
            assert_eq!(cap_pb0.packed_cm, 220);
            assert_eq!(cap_pb0.tag59, "Powder Blue");
            cam.press(Key::Play);

            cam.cpu_mut().w8(s.nv_block + 0x10, 5); // NV_CM_EFFECT = +5
            cam.set_color_mode(14);
            cam.press(Key::Shutter);
            let cap_pb5 = cam.last_capture().expect("Powder Blue +5 capture");
            assert_ne!(cap_pb0.rgba, cap_pb5.rgba, "{} Powder Blue +5 must differ from 0", model.name());
            cam.press(Key::Play);

            cam.cpu_mut().w8(s.nv_block + 0x10, 0);
            cam.cpu_mut().w8(s.nv_block + 0x11, 7); // NV_DUOTONE_PAL = 7 (#8 Cyanotype)
            cam.set_color_mode(19); // DuoTone
            cam.press(Key::Shutter);
            let cap_dt = cam.last_capture().expect("DuoTone #8 capture");
            assert_eq!(cap_dt.packed_cm, 231);
            assert_eq!(cap_dt.tag59, "DuoTone");
            cam.press(Key::Play);

            // reorganized menus on DP1M & DP3M: Shoot P2 row 0 (Color Mode), Film row 3 (Highlight Diffusion), Setup P2 row 2 (Extended EXIF)
            cam.set_color_mode(3);
            cam.cpu_mut().w8(s.nv_block + 0x12, 0);
            cam.cpu_mut().w8(s.nv_block + 0x13, 0);
            cam.press(Key::Menu);
            for _ in 0..3 {
                cam.press(Key::DialLeft); // page 1 = Shoot P2
            }
            cam.press(Key::Down); // row 0 = Color Mode
            cam.press(Key::Right);
            cam.press(Key::Down); // Vivid (cm 4)
            cam.press(Key::Ok);
            assert_eq!(cam.color_mode(), 4, "{} Shoot P2 row 0 must select Color Mode", model.name());

            cam.press(Key::DialRight); // page 2 = Film
            for _ in 0..4 {
                cam.press(Key::Down); // row 3 = Highlight Diffusion (above Halation)
            }
            cam.press(Key::Right);
            cam.press(Key::Down);
            cam.press(Key::Down); // 1/4 (2)
            cam.press(Key::Ok);
            assert_eq!(cam.cpu().r8(s.nv_block + 0x13) & 3, 2, "{} Film row 3 must set Highlight Diffusion", model.name());

            for _ in 0..6 {
                cam.press(Key::DialRight); // page 2 (Film) -> page 8 (Setup P2)
            }
            for _ in 0..3 {
                cam.press(Key::Down); // row 2 = Extended EXIF
            }
            cam.press(Key::Ok);
            cam.press(Key::Down); // Off (1)
            cam.press(Key::Ok);
            assert_eq!(cam.cpu().r8(s.nv_block + 0x12), 1, "{} Setup P2 row 2 must toggle Extended EXIF Off", model.name());
            cam.cpu_mut().w8(s.nv_block + 0x12, 0);
            cam.press(Key::Down); // row 3 = Image Processing (Screen 0x26)
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x26, "{} Setup P2 row 3 must open Image Processing (Screen 0x26)", model.name());
            for _ in 0..8 {
                cam.press(Key::Down); // row 8 = X3F Compatibility Mode (below the DR+ rows)
            }
            cam.press(Key::Ok);
            cam.press(Key::Down); // On (1)
            cam.press(Key::Ok);
            assert_eq!(cam.screen_id(), 0x26, "{} Image Processing row 8 must return to Screen 0x26", model.name());
            while cam.screen_id() != 0x15 {
                cam.press(Key::Menu);
            }

            assert!(cam.cpu().last_error.is_none(), "{} {:?}", model.name(), cam.cpu().last_error);

            // cold-boot regression: Powder Blue + ISO 50 capture -> NOR flush -> cold reboot w/ poisoned .bss
            cam.set_color_mode(14);
            cam.cpu_mut().w8(s.nv_iso_step, 1);
            cam.cpu_mut().w8(s.nv_iso, 1); // ISO 50
            cam.press(Key::Shutter);
            assert!(cam.in_playback(), "{} Powder Blue + ISO 50 capture must succeed", model.name());
            cam.flush_nvram();
            let saved_nor = cam.nor_bytes();
            let prefs_off = 0x400 + dp2m_emu::stock::CS_PREFS_OFF;
            assert_eq!(
                u16::from_be_bytes([saved_nor[prefs_off], saved_nor[prefs_off + 1]]) & (1 << 10),
                1 << 10,
                "{} Screen 0x26 X3F Compatibility Mode On must persist prefs bit 10",
                model.name()
            );
            let mut rebooted = Camera::from_package_cold_boot(&pkg, Some(&saved_nor), true, true)
                .expect("cold reboot after Powder Blue + ISO 50");
            assert_eq!(rebooted.screen_id(), 0x15, "{} cold reboot must reach LV", model.name());
            assert_eq!(rebooted.color_mode(), 14, "{} Powder Blue must persist across cold reboot", model.name());
            assert_eq!(rebooted.cpu().r8(s.nv_iso), 1, "{} ISO 50 must persist across cold reboot", model.name());
            let _ = rebooted.render_lcd();
            assert!(
                rebooted.cpu().last_error.is_none(),
                "{} cold reboot error: {:?}",
                model.name(),
                rebooted.cpu().last_error
            );
            let stock = std::fs::read(&fw).expect("read stock package");
            assert_flasher_guards(&mut rebooted, model, &stock, &pkg);
        });
    }
}

fn assert_flasher_guards(cam: &mut Camera, model: CameraModel, stock: &[u8], pkg: &[u8]) {
    let s = cam.stock();
    let decode_bl = |c: &Camera, site: u32| -> u32 {
        let h0 = c.cpu().r16(site) as u32;
        let h1 = c.cpu().r16(site + 2) as u32;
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
        assert_eq!(call_val(cam, qs_va, &c7x_name, stock[0x80..0x80 + 0x820000].to_vec()), 0, "DP1M QS+MODE must reject 8MiB truncated bridge slice");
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
fn dp2m_flasher_guards_end_to_end() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let stock = std::fs::read(root.join("data/DP2MV105.bin")).expect("read stock DP2MV105.bin");
    common::with_fresh_build(|out, _| {
        let pkg = std::fs::read(out.join("DP2MV200.bin")).expect("read patched DP2MV200.bin");
        let mut cam = Camera::from_package(&pkg).expect("boot DP2M package");
        assert_flasher_guards(&mut cam, CameraModel::Dp2m, &stock, &pkg);
    });
}
