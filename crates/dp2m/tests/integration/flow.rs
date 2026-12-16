use std::fmt::Write as _;

use dp2m_emu::sim::{Camera, Key, LCD_H, LCD_W};

use super::common;

fn pkg_bytes() -> &'static [u8] {
    &common::built_dp2m().pkg
}

fn mean_lv_rgb(fb: &[u8]) -> [f64; 3] {
    let (mut r, mut g, mut b, mut n) = (0.0, 0.0, 0.0, 0.0);
    for y in 60..360usize {
        for x in 80..560usize {
            let o = (y * LCD_W + x) * 4;
            r += f64::from(fb[o]);
            g += f64::from(fb[o + 1]);
            b += f64::from(fb[o + 2]);
            n += 1.0;
        }
    }
    [r / n, g / n, b / n]
}

fn qs_cm_steps(cam: &mut Camera, open: &[Key], dial: Key, n: usize) -> Vec<u32> {
    for &key in open {
        cam.press(key);
    }
    assert_eq!(cam.screen_id(), 0x1A, "QS must be open on Color Mode slot");
    let seen = std::iter::repeat_with(|| {
        cam.press(dial);
        cam.color_mode()
    })
    .take(n)
    .collect();
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);
    seen
}

/// scenario 1: shooting + film + FX + HUD overlays + True Mono + SD D2ML LUT + playback
#[test]
fn scenario_shooting_film_fx_hud_and_playback() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    assert_eq!(cam.screen_id(), 0x15);
    assert_eq!(cam.color_mode(), 3);
    let fb0 = cam.render_lcd().to_vec();
    let nonblack = fb0.as_chunks::<4>().0.iter().filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0).count();
    assert!(nonblack > 200_000, "expected live view + OSD pixels, got {nonblack}");

    // empty-card Playback enters native SCREEN_PB (0x19) & exits cleanly
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x19);
    assert!(cam.in_playback());
    let _ = cam.render_lcd();
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x15);

    // MODE strip reaches F1 (expo_mode == 9)
    cam.press(Key::Mode);
    assert_eq!(cam.screen_id(), 0x17);
    let mut seen_f1 = false;
    for _ in 0..12 {
        cam.press(Key::DialRight);
        if cam.expo_mode() == 9 {
            seen_f1 = true;
            break;
        }
    }
    assert!(seen_f1, "MODE strip must reach F1 (expo_mode == 9)");
    cam.press(Key::Mode);
    assert_eq!(cam.screen_id(), 0x15);

    // QS & Main Menu Film tab render distinct OSDs
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    assert_ne!(cam.render_lcd(), fb0.as_slice());
    cam.press(Key::Qs);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // Velvia 100 (cm 25) + 3D spectral + grain + halation + X3 fill & orthogonal HUD overlays
    let s = cam.stock();
    cam.cpu_mut().w8(s.nv_engine, 1);
    cam.cpu_mut().w8(s.nv_grain, 1);
    cam.cpu_mut().w8(s.nv_halation, 1);
    cam.cpu_mut().w8(s.nv_fill, 1);
    cam.set_color_mode(25);
    for (name, grid, aspect, level, peak, meter) in [
        ("Level", 0u32, 0u32, 1u32, 0u32, 0u32),
        ("XPan+Level", 0, 1, 1, 0, 0),
        ("Peaking", 0, 0, 0, 2, 0),
        ("Zebras", 0, 0, 0, 0, 1),
        ("RGB Hist", 0, 0, 0, 0, 2),
        ("False Color", 0, 0, 0, 0, 3),
        ("Diagonal", 7, 0, 0, 0, 0),
    ] {
        cam.cpu_mut().sdram_mut()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2].fill(0);
        cam.set_grid_mode(grid);
        cam.set_aspect_mode(aspect);
        cam.set_level_mode(level);
        cam.set_peaking_mode(peak);
        cam.set_meter_mode(meter);
        cam.set_tilt(16, 64);
        let argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2];
        let nonzero = argb.iter().filter(|&&b| b != 0).count();
        assert!(nonzero > 0, "HUD plane empty for {name}");
        if meter == 3 {
            let off = (152 * LCD_W + 624) * 2;
            assert_eq!(u16::from_be_bytes([argb[off], argb[off + 1]]), 0xFE1F);
        }
        let _ = cam.render_lcd();
    }
    cam.set_grid_mode(0);
    cam.set_aspect_mode(0);
    cam.set_level_mode(0);
    cam.set_peaking_mode(0);
    cam.set_color_mode(3);
    cam.set_meter_mode(1);
    let z0 = cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2].to_vec();
    assert!(cam.tick(), "tick() must animate zebras");
    assert_ne!(z0.as_slice(), &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2]);
    cam.set_meter_mode(0);
    cam.set_level_mode(1);
    cam.set_level_mode(0);
    let off_argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 424 * 2];
    let px = |x: usize, y: usize| u16::from_be_bytes([off_argb[(y * LCD_W + x) * 2], off_argb[(y * LCD_W + x) * 2 + 1]]);
    assert_eq!((px(212, 211), px(410, 211)), (0, 0), "Level -> Off must wipe horizon bars");
    assert_ne!(px(292, 193), 0, "stock center AF bracket must stay intact");

    // dual-CPU Velvia 100 capture -> Playback -> LV
    cam.set_color_mode(25);
    let insns = cam.press(Key::Shutter);
    assert!(insns > 500_000 && cam.in_playback());
    let cap = cam.last_capture().expect("Velvia capture");
    assert_eq!((cap.p1d, cap.tag3d.as_str(), cap.tag59.as_str()), ((1 << 5) | (7 << 2) | 1, "Film 16", "Velvia 100"));
    cam.press(Key::Play);
    assert!(!cam.in_playback());

    // True Mono (cm 20, packed 233) capture produces strictly neutral grayscale playback
    cam.set_color_mode(20);
    cam.press(Key::Shutter);
    assert!(cam.in_playback());
    assert_eq!(cam.last_capture().expect("True Mono capture").packed_cm, 233);
    let mono = mean_lv_rgb(cam.render_lcd());
    assert!((mono[0] - mono[1]).abs() <= 2.0 && (mono[1] - mono[2]).abs() <= 2.0, "True Mono not neutral: {mono:?}");
    cam.press(Key::Play);

    // SD Custom LUT has to read LUT1.BIN off the card: +4 LSB luma residual vs an empty slot
    let mut d2ml = vec![0u8; 0x1040];
    d2ml[0..4].copy_from_slice(b"D2ML");
    d2ml[4..9].copy_from_slice(&[1, 24, 1, 80, 0]);
    d2ml[0x10..0x10 + 4131].as_chunks_mut::<3>().0.iter_mut().for_each(|v| v[0] = 8);
    assert!(cam.set_sd_lut(1, d2ml));
    cam.press(Key::Shutter);
    let sd_cap = cam.last_capture().expect("SD LUT capture");
    assert_eq!((sd_cap.packed_cm, sd_cap.tag59.as_str()), (191, "SD Custom LUT"));
    cam.press(Key::Play);
    let nv_slot = cam.stock().nv_lut_slot;
    cam.write_u8(nv_slot, 8);
    cam.press(Key::Shutter);
    let no_file = cam.last_capture().expect("empty slot capture");
    assert_eq!(no_file.packed_cm, 198);
    let (lit, bare) = (mean_lv_rgb(&sd_cap.rgba), mean_lv_rgb(&no_file.rgba));
    let gain: Vec<f64> = (0..3).map(|c| lit[c] - bare[c]).collect();
    assert!(gain.iter().all(|&d| (2.0..6.0).contains(&d)), "SD LUT not applied: {lit:?} vs {bare:?}");
    // slot 1 again: the M5 still holds it (F1, no data frames) and it still applies
    cam.press(Key::Play);
    cam.write_u8(nv_slot, 1);
    cam.press(Key::Shutter);
    let again = mean_lv_rgb(&cam.last_capture().expect("cached SD LUT capture").rgba);
    assert!((0..3).all(|c| (again[c] - lit[c]).abs() < 1.0), "cached SD LUT: {again:?} vs {lit:?}");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

/// scenario 2: main menus, Print Paper, AE EV comp, Color Mode Favorites/filter (0x29), & Pocket Lock (0x2B)
#[test]
fn scenario_menus_subscreens_pocket_lock_and_favorites() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // Main Menu Tab 0 scroll + Portra 400 + Film Print Paper (Flat Scan / Raw Neg / Paper 5)
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    for _ in 0..7 {
        cam.press(Key::Down);
    }
    let osd_tab0 = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    assert!(osd_tab0[444 * LCD_W..476 * LCD_W].iter().filter(|&&b| b != 0).count() > 1_500);
    cam.press(Key::DialRight); // Shoot P2
    cam.press(Key::Down);
    cam.press(Key::Right);
    for _ in 0..29 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 30, "expected Portra 400");

    cam.press(Key::DialRight); // Film tab
    cam.press(Key::Down);      // Print Paper
    cam.press(Key::Right);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 9, "Flat Scan");
    cam.press(Key::Right);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 10, "Raw Negative");
    cam.press(Key::Right);
    for _ in 0..5 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 5);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // Print Paper & native AE EV comp visibly alter Live View
    let lv_p5 = cam.render_lcd().to_vec();
    cam.write_u8(0xA093_9688, 1);
    assert_ne!(mean_lv_rgb(cam.render_lcd()), mean_lv_rgb(&lv_p5));
    let base_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..4 {
        cam.press(Key::Right);
    }
    let plus_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..8 {
        cam.press(Key::Left);
    }
    let minus_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..4 {
        cam.press(Key::Right);
    }
    assert!(plus_rgb[1] > base_rgb[1] + 8.0 && minus_rgb[1] + 8.0 < base_rgb[1]);

    // Integrated Color Mode (Screen 0x29): Favorites + hide + reorder + QS cycle
    cam.set_color_mode(3);
    cam.press(Key::Menu);
    cam.press(Key::Up);
    cam.press(Key::Left); // Film (2) -> Shoot P2 (1)
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    cam.press(Key::DialRight); // Standard (3) -> Favorite
    cam.press(Key::Down);
    cam.press(Key::DialRight); // Vivid (4) -> Favorite
    for _ in 0..3 {
        cam.press(Key::Down);
    }
    cam.press(Key::DialRight); // Landscape (7) -> Favorite
    cam.press(Key::Up);
    cam.press(Key::DialLeft);  // Portrait (6) -> Off
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Qs, Key::Right, Key::Down], Key::DialRight, 4), [4, 7, 3, 4]);
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Right, Key::Down], Key::DialLeft, 2), [3, 7]);
    cam.set_color_mode(5);
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [3, 4, 7]);

    // reorder Favorites [Standard, Vivid, Landscape] -> [Vivid, Standard]
    cam.press(Key::Menu);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    cam.press(Key::Up);
    cam.press(Key::Up);
    cam.press(Key::Right);
    cam.press(Key::Right);
    cam.press(Key::Up);
    cam.press(Key::DialLeft); // Landscape -> On
    cam.press(Key::Menu);

    // Setup P2 -> Display & Power (Screen 0x2B): LCD Brightness round-trip & Pocket Lock On
    cam.press(Key::Up);
    for _ in 0..7 {
        cam.press(Key::Right); // Shoot P2 (1) -> Setup P2 (8)
    }
    for _ in 0..6 {
        cam.press(Key::Down); // row 5 = Display & Power
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2B);
    cam.press(Key::Ok); // LCD Brightness
    assert_ne!(cam.screen_id(), 0x2B);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x2B);
    for _ in 0..3 {
        cam.press(Key::Down); // row 3 = Pocket Lock
    }
    cam.press(Key::Ok);
    cam.press(Key::Down); // On
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2B);
    cam.press(Key::Menu);
    cam.press(Key::Menu);

    // NOR flush & cold boot preserve Favorites [4, 3, 0] & Pocket Lock On
    cam.set_color_mode(4);
    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let fv = 0x400 + dp2m_emu::stock::CS_FAV_OFF;
    assert_eq!(nor[fv..fv + 3], [4, 3, 0]);
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.color_mode(), 4);
    assert_eq!(qs_cm_steps(&mut cold, &[Key::Qs, Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [3, 4, 3]);
    // toggle Pocket Lock back Off on Screen 0x2B to confirm On persisted
    cold.press(Key::Menu);
    for _ in 0..8 {
        cold.press(Key::Right);
    }
    for _ in 0..6 {
        cold.press(Key::Down);
    }
    cold.press(Key::Ok);
    for _ in 0..3 {
        cold.press(Key::Down);
    }
    cold.press(Key::Ok);
    cold.press(Key::Up);
    cold.press(Key::Ok);
    assert_eq!(cold.screen_id(), 0x2B);
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

fn import_test_cube() -> String {
    let mut s = String::from("# dp2m import test\r\nTITLE \"Test LUT\"\r\n\r\nLUT_3D_SIZE 9\r\n");
    for b in 0..9 {
        for g in 0..9 {
            for r in 0..9 {
                let (r, g, b) = (f64::from(r) / 8.0, f64::from(g) / 8.0, f64::from(b) / 8.0);
                let l = 0.3 * r + 0.59 * g + 0.11 * b;
                let o = [
                    (0.92 * r + 0.08 * l + 0.06 * r * (1.0 - r)).clamp(0.0, 1.0),
                    (0.95 * g + 0.05 * l).powf(0.95),
                    (0.85 * b + 0.1 * l + 0.03).clamp(0.0, 1.0),
                ];
                let _ = write!(s, "{:.6} {:.6} {:.6}\r\n", o[0], o[1], o[2]);
            }
        }
    }
    s
}

fn pc_d2ml(cube: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("dp2m-lutimp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let (src, dst) = (dir.join("FILM.cube"), dir.join("LUT.BIN"));
    std::fs::write(&src, cube).expect("write temp cube");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dp2m"))
        .arg("lut")
        .arg(&src)
        .arg(&dst)
        .args(["--grain", "24", "--grain-profile", "0", "--halo", "64", "--halo-tint", "0"])
        .output()
        .expect("run dp2m lut");
    assert!(out.status.success(), "dp2m lut failed: {}", String::from_utf8_lossy(&out.stderr));
    let blob = std::fs::read(&dst).expect("read dp2m lut output");
    let _ = std::fs::remove_dir_all(&dir);
    blob
}

/// scenario 3: on-camera SD .cube LUT import compiles matching `dp2m lut` w/ zero leaks
#[test]
fn scenario_sd_cube_import() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");
    let cube = import_test_cube();
    let want = pc_d2ml(&cube);
    cam.mount_sd_file("DCIM\\100SIGMA\\SDIM0001.X3F", vec![0; 16]);
    cam.mount_sd_file("README.TXT", b"not a lut".to_vec());
    cam.mount_sd_file("BAD.cube", b"TITLE \"x\"\nLUT_1D_SIZE 2\n0 0 0\n1 1 1\n".to_vec());
    cam.mount_sd_file("\u{80f6}\u{7247}.cube", cube.clone().into_bytes());
    cam.mount_sd_file("FILM.cube", cube.into_bytes());
    let nv_slot = cam.stock().nv_lut_slot;
    cam.write_u8(nv_slot, 3);
    let heap_base = cam.live_heap_allocations();

    cam.press(Key::Menu);
    cam.press(Key::Right);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    cam.press(Key::Up);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2A);

    cam.press(Key::Ok);
    cam.press(Key::Ok); // BAD.CUBE rejected
    assert!(cam.sd_file("LUT3.BIN").is_none());
    cam.press(Key::Ok);

    let check = |cam: &Camera, name: &str| {
        let got = cam.sd_file(name).unwrap_or_else(|| panic!("{name} not written"));
        assert_eq!((got.len(), &got[..0x10]), (want.len(), &want[..0x10]));
        let res = 0x10..0x10 + 4131;
        let diffs: Vec<i32> = got[res.clone()]
            .iter()
            .zip(&want[res])
            .map(|(&a, &b)| i32::from(a as i8) - i32::from(b as i8))
            .filter(|&d| d != 0)
            .collect();
        assert!(diffs.iter().all(|d| d.abs() <= 1) && diffs.len() * 100 <= 4131, "{name}: diffs={}", diffs.len());
        assert!(got[0x10 + 4131..].iter().all(|&b| b == 0));
    };
    cam.press(Key::Down);
    cam.press(Key::Down); // FILM.CUBE
    cam.press(Key::Ok);
    cam.press(Key::Ok);
    check(&cam, "LUT3.BIN");
    cam.press(Key::Ok);
    cam.press(Key::Up); // non-ASCII 8.3 alias
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    check(&cam, "LUT4.BIN");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    assert_eq!((cam.open_sd_fds(), cam.live_heap_allocations()), (0, heap_base));

    cam.press(Key::Ok);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x29);
    cam.clear_sd_files();
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2A);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
}

/// scenario 4: AEL Custom remap (0x28), Image Processing (0x26), Lens & Shutter (0x25), Custom QS (0x44), & IPC
#[test]
fn scenario_ael_remap_long_exp_nr_and_vignette() {
    const M_KEY0_AEL_BYTE: u32 = 0xA07F_AA1C + 1;
    const OSD0_FB: u32 = 0xA213_0000;
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M");
    let nv = cam.stock().nv_block;
    let (nv_grain, nv_crop, nv_exif, nv_extra) = (nv + 0x09, nv + 0x0F, nv + 0x12, nv + 0x13);
    let (nv_qs_slots, nv_df_nr, nv_shutter_stock) = (nv + 0x108, nv + 0x40B, nv + 0x411);

    // seed HDF=2 & Quartz Date=3 so Vignette Comp. proves sibling preservation
    cam.write_u8(nv_extra, (3u8 << 2) | 2u8);

    // Setup P2 -> Image Processing (0x26) & Lens & Shutter (0x25)
    cam.press(Key::Menu);
    for _ in 0..8 {
        cam.press(Key::Right);
    }
    for _ in 0..4 {
        cam.press(Key::Down); // row 3 = Image Processing
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok); // Chroma NR Off
    // DR+ Knee (row 4): Auto -> 50% (3); Shoulder (row 5, opens on Moderate): -> Soft (2); Highlight Limit (row 6): -> -0.5 EV (2)
    for _ in 0..4 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    for _ in 0..3 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26);
    cam.flush_nvram();
    let drp = 0x400 + dp2m_emu::stock::CS_DRP_OFF;
    assert_eq!(cam.nor_bytes()[drp..drp + 2], [3 | (2 << 3) | (2 << 5), 0]);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);

    cam.press(Key::Down); // row 4 = Lens & Shutter
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok); // Vignette Comp. +2
    assert_eq!((cam.cpu().r8(nv_extra) >> 5) & 3, 2);
    assert_eq!(cam.cpu().r8(nv_extra) & 0x1F, (3u8 << 2) | 2u8);

    cam.press(Key::Down); // Distortion Correction -> On
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(nv_exif), 0x04);

    cam.press(Key::Down); // Shutter Mode -> Electronic; Left cancels change
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Left);
    assert_eq!((cam.cpu().r8(nv_exif), cam.cpu().r8(nv_shutter_stock)), (0x0C, 0));

    cam.press(Key::Down); // Long Exposure NR: Off -> Cached
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(nv_exif), cam.cpu().r8(nv_df_nr)), (0x0E, 3));
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    let fx = (2u8 << 5) | (3u8 << 2) | 2;
    assert_eq!((cam.cpu().r8(nv_exif), cam.cpu().r8(nv_extra), cam.cpu().r8(nv_df_nr)), (0x0C, fx | 0x80, 0));
    cam.press(Key::Menu);

    // Setup P1 -> Custom QS (0x44): bind Shutter Mode (0x33F) to QS1 Up & Quartz Date (0x32E) to QS1 Left
    for _ in 0..5 {
        cam.press(Key::Up);
    }
    cam.press(Key::Left); // Setup P1
    cam.press(Key::Down);
    cam.press(Key::Down); // row 1 = Custom QS
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x44);
    // Dynamic Range (0x373) is last item, so Shutter Mode is Up x2 & Quartz Date is Up x7
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Up);
    cam.press(Key::Up);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    for _ in 0..7 {
        cam.press(Key::Up);
    }
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r32(nv_qs_slots), cam.cpu().r32(nv_qs_slots + 4)), (0x33F, 0x32E));
    cam.press(Key::Menu);

    // Shoot P5 -> AEL Button Settings -> Custom -> Screen 0x28
    cam.press(Key::Up);
    cam.press(Key::Up);
    for _ in 0..3 {
        cam.press(Key::Left); // Setup P1 (7) -> Shoot P5 (4)
    }
    cam.press(Key::Down);
    cam.press(Key::Ok);
    for _ in 0..3 {
        cam.press(Key::Down);
    }
    cam.press(Key::Right);
    assert_eq!(cam.screen_id(), 0x28);
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // AEL quick tap toggles Shutter Mode (1 -> 0) + toast pill auto-clears; hold+release toggles back (0 -> 1)
    let toast_nz = |c: &Camera| -> usize {
        (44..76u32)
            .flat_map(|y| (128..512u32).map(move |x| (x, y)))
            .filter(|&(x, y)| c.cpu().r8(OSD0_FB + y * 640 + x) != 0)
            .count()
    };
    cam.press(Key::Ael);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 0);
    assert!(toast_nz(&cam) > 8_000);
    cam.advance_ms(1_500);
    assert_eq!(toast_nz(&cam), 0);
    cam.write_u8(M_KEY0_AEL_BYTE, 1);
    cam.press(Key::Ael);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 0);
    cam.write_u8(M_KEY0_AEL_BYTE, 0);
    cam.advance_ms(30);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 1);

    // remap AEL Custom: Tap = Match LV Mask, Hold+Dial = Film Grain
    cam.press(Key::Menu);
    cam.press(Key::Ok);
    cam.press(Key::Right);
    assert_eq!(cam.screen_id(), 0x28);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    for _ in 0..12 {
        cam.press(Key::Up);
    }
    cam.press(Key::Ok);
    cam.press(Key::Menu);
    cam.press(Key::Menu);

    cam.write_u8(M_KEY0_AEL_BYTE, 1);
    cam.press(Key::Ael);
    cam.press(Key::DialRight);
    assert_eq!(cam.cpu().r8(nv_grain), 1);
    cam.write_u8(M_KEY0_AEL_BYTE, 0);
    cam.advance_ms(30);
    assert_eq!(cam.cpu().r8(nv_crop), 0, "Hold+Dial release must not fire Tap Toggle");
    cam.press(Key::Ael);
    assert_eq!(cam.cpu().r8(nv_crop), 1, "Tap Toggle now flips Match LV Mask");

    // NOR flush + cold boot preserve Vignette, Distortion, Electronic, Cached NR, QS1, & AEL Custom -> IPC capture
    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(
        (cold.cpu().r8(nv_extra), cold.cpu().r8(nv_exif), cold.cpu().r8(nv_df_nr), cold.cpu().r32(nv_qs_slots)),
        (fx | 0x80, 0x0C, 0, 0x33F)
    );
    cold.press(Key::Ael);
    assert_eq!(cold.cpu().r8(nv_crop), 0, "cold boot preserved AEL Custom Tap Toggle");
    cold.write_u8(M_KEY0_AEL_BYTE, 1);
    cold.press(Key::Ael);
    cold.press(Key::DialRight);
    assert_eq!(cold.cpu().r8(nv_grain), 2, "cold boot preserved AEL Custom Hold+Dial");
    cold.write_u8(M_KEY0_AEL_BYTE, 0);
    cold.advance_ms(30);

    cold.press(Key::Shutter);
    assert!(cold.in_playback());
    let cmd_va = 0xA2B0_0100u32;
    let ipc_word = u32::from(cold.cpu().r8(cmd_va + 0x2E))
        | (u32::from(cold.cpu().r8(cmd_va + 0x2F)) << 8)
        | (u32::from(cold.cpu().r8(cmd_va + 0x30)) << 16);
    assert_eq!(((ipc_word >> 19) & 3, ipc_word & 7, cold.cpu().r8(cmd_va + 0x30) & 0xC0, cold.cpu().r8(cmd_va + 0x23) & 6), (2, 3, 0x40, 4));
    cold.press(Key::Play);
    cold.write_u8(nv_exif, 0x08); // Distortion Off, keep Electronic
    cold.press(Key::Shutter);
    assert_eq!((cold.cpu().r8(cmd_va + 0x30) & 0xC0, (cold.cpu().r8(cmd_va + 0x30) >> 3) & 3), (0, 2));
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

/// scenario 5: bind Dynamic Range to QS1 Up, dial Off..DR400+, & persist across cold boot
#[test]
fn qs_dynamic_range_flow() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M");
    let nv_qs_slots = cam.stock().nv_block + 0x108;
    let dr_mode = |c: &mut Camera| -> u8 {
        c.flush_nvram();
        let nor = c.nor_bytes();
        let gl = 0x400 + dp2m_emu::stock::CS_IQ_CUR_OFF;
        let (lvl, fit) = (nor[gl] >> 6, (nor[gl + 1] >> 6) & 1);
        if fit == 1 && (1..=2).contains(&lvl) { lvl + 3 } else { lvl }
    };
    assert_eq!(dr_mode(&mut cam), 0);

    // Custom QS (0x44): QS1 Up -> Up x1 wraps to last item (Dynamic Range, 0x373)
    cam.press(Key::Menu);
    for _ in 0..4 {
        cam.press(Key::Left);
    }
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x44);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Up);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r32(nv_qs_slots), 0x373);
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    for want in [1u8, 2, 3, 4, 5, 0] {
        cam.press(Key::DialRight);
        assert_eq!(dr_mode(&mut cam), want);
        let _ = cam.render_lcd();
    }
    cam.press(Key::DialLeft);
    assert_eq!(dr_mode(&mut cam), 5);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg_bytes(), Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.cpu().r32(nv_qs_slots), 0x373);
    assert_eq!(dr_mode(&mut cold), 5);
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}
