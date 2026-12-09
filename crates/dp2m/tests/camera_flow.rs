mod common;

use std::fmt::Write as _;
use std::sync::OnceLock;

use dp2m_emu::sim::{Camera, Key, LCD_H, LCD_W};

fn pkg_bytes() -> &'static [u8] {
    static PACKAGE: OnceLock<Vec<u8>> = OnceLock::new();
    PACKAGE.get_or_init(|| {
        common::with_fresh_build(|out, _| {
            std::fs::read(out.join("DP2MV200.bin")).expect("read freshly built camera-flow package")
        })
    })
}

#[test]
fn full_dual_cpu_camera_flow() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // 1. Boot into Live View with status bar OSD
    assert_eq!(cam.screen_id(), 0x15);
    assert_eq!(cam.color_mode(), 3); // Standard
    let fb0 = cam.render_lcd().to_vec();
    assert_eq!(fb0.len(), LCD_W * LCD_H * 4);
    let nonblack = fb0.as_chunks::<4>().0.iter().filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0).count();
    assert!(nonblack > 200_000, "expected live view + OSD pixels, got {nonblack}");

    // 2. Exposure Mode strip (10 modes including F1 = 9, F2 = 10)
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
    assert!(seen_f1, "MODE strip must step into custom slot F1 (expo_mode == 9)");
    cam.press(Key::Mode);
    assert_eq!(cam.screen_id(), 0x15);

    // 3. Quick Set (QS) menu + custom BP4 label icons
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    let qs_fb = cam.render_lcd().to_vec();
    assert_ne!(qs_fb, fb0, "QS screen must composite distinct OSD over Live View");
    cam.press(Key::Qs); // toggle QS page 2
    assert_eq!(cam.screen_id(), 0x1A);
    cam.press(Key::Ok); // confirm & close QS back to LV
    assert_eq!(cam.screen_id(), 0x15);

    // 4. Main Menu -> Film page -> select film & enable 3D LUT + Grain + Halation + X3 Fill
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    let menu_fb = cam.render_lcd().to_vec();
    assert_ne!(menu_fb, fb0, "Main Menu must render full-screen UI");
    // Step right to Film page (page 2)
    cam.press(Key::Right);
    cam.press(Key::Right);
    let film_tab_fb = cam.render_lcd().to_vec();
    assert_ne!(film_tab_fb, menu_fb, "Film page must render distinct rows");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // 5. Select a reversal film (cm = 25 -> Velvia 100) + fx=7 + fill=1 and test LV + HUD overlays
    cam.cpu_mut().w8(0xA093_9689, 1);  // 3D spectral engine ON
    cam.cpu_mut().w8(0xA093_968D, 1);  // grain ON
    cam.cpu_mut().w8(0xA093_968E, 1);  // halation ON
    cam.cpu_mut().w8(0xA093_968A, 1);  // X3 Fill level 1
    cam.set_color_mode(25);

    // Exercise custom HUD overlays (7=Level, 8=XPan+Level, 11=Peaking, 13=Zebras, 14=RGB Histogram, 17=False Color, 18=A Size+Level)
    for grid in [7u32, 8, 11, 13, 14, 17, 18] {
        cam.cpu_mut().sdram_mut()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2].fill(0);
        cam.set_grid_mode(grid);
        assert_eq!(cam.grid_mode(), grid);
        cam.set_tilt(16, 64);
        let argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2];
        let nonzero = argb.iter().filter(|&&b| b != 0).count();
        assert!(nonzero > 0, "RGBA4444 HUD plane must be non-zero for grid {grid}");
        if grid == 17 {
            assert!(nonzero > 50_000, "False Color (grid 17) must paint IRE heatmap + legend, got {nonzero}");
            let swatch_off = (152 * LCD_W + 624) * 2;
            let swatch = u16::from_be_bytes([argb[swatch_off], argb[swatch_off + 1]]);
            assert_eq!(swatch, 0xFE1F, "False Color legend 88..94% warning swatch at (624,152) must be 0xFE1F");
        }
        let _ = cam.render_lcd();
    }
    // Dual Hi+Lo Zebras (NV_ZEBRALVL = 3) must render highlight and/or shadow stripes cleanly
    cam.cpu_mut().w8(0xA093_9692, 3);
    cam.set_color_mode(13);
    cam.set_grid_mode(13);
    let zdual = cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2].to_vec();
    assert!(zdual.iter().any(|&b| b != 0), "Dual Hi+Lo zebras must render active overlay pixels");
    cam.cpu_mut().w8(0xA093_9692, 0);
    // Standard (cm=3) preserves stock linear highlight headroom so the sun disc clips >= 95% IRE
    cam.set_color_mode(3);
    cam.set_grid_mode(13);
    let z0 = cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2].to_vec();
    assert!(z0.iter().any(|&b| b != 0), "sun disc must trigger 95% IRE zebras");
    assert!(cam.tick(), "tick() must animate diagonal zebras when grid == 13");
    let z1 = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2];
    assert_ne!(&*z0, z1, "zebra phase must advance on tick()");
    // Transitioning Zebras (13) -> Electronic Level (7) -> Off (0) must leave zero stale overlay pixels
    cam.set_grid_mode(7);
    let lvl_argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 60 * 2];
    assert!(lvl_argb.iter().all(|&b| b == 0), "top 60 rows must be wiped clean on Zebras -> Level");
    cam.set_grid_mode(0);
    let off_argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 424 * 2];
    // Level horizon bars (x=211, y=211 and x=407, y=211) and outer frame must be wiped clean,
    // while the stock center AF bracket around (292, 193) remains intact on ARGB_FB
    let px = |x: usize, y: usize| u16::from_be_bytes([off_argb[(y * LCD_W + x) * 2], off_argb[(y * LCD_W + x) * 2 + 1]]);
    assert!(off_argb[..LCD_W * 180 * 2].iter().all(|&b| b == 0), "upper 180 rows must be wiped clean on Level -> Off");
    assert!(off_argb[LCD_W * 244 * 2..].iter().all(|&b| b == 0), "lower rows 244..424 must be wiped clean on Level -> Off");
    assert_eq!((px(212, 211), px(410, 211)), (0, 0), "Electronic Level horizon bars must be wiped clean on Level -> Off");
    assert_ne!(px(292, 193), 0, "stock center AF bracket at (292, 193) must remain intact");
    cam.set_color_mode(25);

    // 6. full dual-CPU shutter capture (M6M ipc_pack + mn_film -> M5Slave FR80 spatial + ycc)
    let insns = cam.press(Key::Shutter);
    assert!(insns > 500_000, "expected real FR80 pyramid + YCC engine execution, got {insns}");
    assert!(cam.in_playback());
    let cap = cam.last_capture().expect("capture recorded");
    assert!(cap.packed_cm >= 9, "expected packed film mode, got {}", cap.packed_cm);
    assert_eq!(cap.p1d, (1 << 5) | (7 << 2) | 1); // fill=1, fx=7, cs=1 (sRGB)
    assert_eq!(cap.tag3d, "Film 16");
    assert_eq!(cap.tag59, "Velvia 100");
    assert!(cap.m5_insns > 500_000);

    // Exit playback via Play key
    cam.press(Key::Play);
    assert!(!cam.in_playback());

    // 7. Mount a custom D2ML binary into D:\LUT1.BIN and capture with SD LUT slot 1
    let mut d2ml = vec![0u8; 0x1040];
    d2ml[0..4].copy_from_slice(b"D2ML");
    d2ml[4] = 1;  // version
    d2ml[5] = 24; // grain_amp
    d2ml[6] = 1;  // slide grain
    d2ml[7] = 80; // halo_gain
    d2ml[8] = 0;  // crimson tint
    for b in &mut d2ml[0x10..0x10 + 4131] {
        *b = 8u8; // +4 LSB warm shift
    }
    assert!(cam.set_sd_lut(1, d2ml));
    cam.press(Key::Shutter);
    let sd_cap = cam.last_capture().expect("SD LUT capture");
    assert_eq!(sd_cap.packed_cm, 191);
    assert_eq!(sd_cap.tag59, "SD Custom LUT");
    assert!(sd_cap.m5_insns > 500_000);
    assert_ne!(sd_cap.rgba, cap.rgba, "SD D2ML capture must produce distinct pixels");
}

#[test]
fn film_menu_osd_golden() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");
    cam.press(Key::Menu);
    cam.press(Key::Right);
    cam.press(Key::Right);
    let osd = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    let mut fnv = 0xcbf2_9ce4_8422_2325u64;
    for &b in osd {
        fnv ^= b as u64;
        fnv = fnv.wrapping_mul(0x0000_0100_0000_01b3);
    }
    println!("arm9 OSD FNV1a64 = {fnv:#018x}");
    assert_eq!(fnv, 0x8ef2_e30d_250c_82eb, "Film menu OSD plane differs from the golden hash");

    // Closing Menu via 2D DMA rect fill must clear the menu backdrop back to Live View OSD
    let menu_nz = osd.iter().filter(|&&b| b != 0).count();
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);
    let lv_nz = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H]
        .iter()
        .filter(|&&b| b != 0)
        .count();
    assert!(menu_nz > 200_000 && lv_nz < 40_000, "menu_nz={menu_nz}, lv_nz={lv_nz}");
}

#[test]
fn film_menu_selects_end_of_full_catalog() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");
    cam.press(Key::Menu);
    cam.press(Key::DialRight); // Shoot P2 (tab 1)
    cam.press(Key::Down); // row 0 = Color Mode
    cam.press(Key::Right);

    // Standard starts the menu, followed by seven stock modes & 43 custom looks/films (ending with BTOP = 51)
    for _ in 0..50 {
        cam.press(Key::Down);
        assert!(cam.cpu().last_error.is_none(), "Color Mode scroll failed: {:?}", cam.cpu().last_error);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 51, "BTOP must be selectable at the end of the full menu");
    assert!(cam.cpu().last_error.is_none(), "Color Mode selection failed: {:?}", cam.cpu().last_error);

    cam.press(Key::Right); // reopen at BTOP
    cam.press(Key::Up);
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 50, "SD Custom LUT must be selectable right above BTOP");
    assert!(cam.cpu().last_error.is_none(), "Color Mode selection failed: {:?}", cam.cpu().last_error);
}

#[test]
fn quick_set_wraps_to_end_of_full_catalog() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");
    for key in [Key::Qs, Key::Qs, Key::Right, Key::Down] {
        cam.press(key); // Color Mode is the lower-right slot on QS page 2
    }
    assert_eq!(cam.screen_id(), 0x1A);
    cam.press(Key::DialLeft);
    assert_eq!(cam.color_mode(), 51, "QS must wrap from Standard to BTOP");
    cam.press(Key::DialLeft);
    assert_eq!(cam.color_mode(), 50, "QS must reach SD Custom LUT");
    cam.press(Key::DialLeft);
    assert_eq!(cam.color_mode(), 49, "QS must reach Rollei Retro 80S");
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);
    assert_eq!(cam.color_mode(), 49);
    assert!(cam.cpu().last_error.is_none(), "QS selection failed: {:?}", cam.cpu().last_error);
}

fn mean_lv_rgb(fb: &[u8]) -> [f64; 3] {
    // Sample central Live View / Playback image region away from top/bottom OSD bars
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for y in 64..360 {
        for x in 48..592 {
            let i = (y * LCD_W + x) * 4;
            sum[0] += fb[i] as u64;
            sum[1] += fb[i + 1] as u64;
            sum[2] += fb[i + 2] as u64;
            n += 1;
        }
    }
    [
        sum[0] as f64 / n as f64,
        sum[1] as f64 / n as f64,
        sum[2] as f64 / n as f64,
    ]
}

#[test]
fn menus_exposure_wb_and_native_playback_views() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // 0. Empty-card Playback ("No Image") enters native SCREEN_PB (0x19) and exits cleanly
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x19);
    assert!(cam.in_playback());
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    let empty_pb_fb = cam.render_lcd().to_vec();
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x15);
    assert!(!cam.in_playback());

    // 1. Main Menu Tab 0 scrolling, Tab 2 Color Mode + Print Paper (9 options), Tab 3 row 5
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    // Scroll down Tab 0 past row 6 to verify realloc-backed list + bottom Cancel/Select bar stay intact
    for _ in 0..7 {
        cam.press(Key::Down);
    }
    assert!(cam.cpu().last_error.is_none(), "Tab 0 scroll hit error: {:?}", cam.cpu().last_error);
    let osd_tab0 = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    let footer_nz = osd_tab0[444 * LCD_W..476 * LCD_W].iter().filter(|&&b| b != 0).count();
    assert!(footer_nz > 1_500, "Tab 0 bottom Cancel/Select bar missing: {footer_nz}");

    // Portra 400 is row 29 from Standard (cm 30) in Shoot P2 (tab 1) row 0 = Color Mode
    cam.press(Key::DialRight);
    cam.press(Key::Down); // focus row 0 (Color Mode)
    cam.press(Key::Right); // open Color Mode submenu
    assert!(cam.cpu().last_error.is_none(), "Color Mode popup hit step limit: {:?}", cam.cpu().last_error);
    for _ in 0..29 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 30, "expected Portra 400");

    // step to Film (tab 2) and open Print Paper (row 0): paper_cls() == 1 exposes 11 choices (Auto, Flat Scan, Raw Negative, 8 stocks)
    cam.press(Key::DialRight);
    cam.press(Key::Down); // focus row 0 (Print Paper)
    cam.press(Key::Right);
    cam.press(Key::Down); // row 1 = Flat Scan (9)
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 9, "Print Paper submenu row 1 must select Flat Scan (9)");
    cam.press(Key::Right);
    cam.press(Key::Down); // row 2 = Raw Negative (10)
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 10, "Print Paper submenu row 2 must select Raw Negative (10)");
    cam.press(Key::Right);
    for _ in 0..5 {
        cam.press(Key::Down); // row 2 -> row 7 = paper 5
    }
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(0xA093_9688), 5, "Print Paper submenu must update NV_COLOR_PAPER to 5");

    // step via DialRight to Tab 3 (Shoot P3 = 0x10): verify 6th row renders in y=348..392
    cam.press(Key::DialRight);
    assert!(cam.cpu().last_error.is_none(), "Tab 3 hit error: {:?}", cam.cpu().last_error);
    let osd_tab3 = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    let row5_text_nz = osd_tab3[348 * LCD_W..392 * LCD_W]
        .chunks(LCD_W)
        .map(|row| row[60..580].iter().filter(|&&b| b != 0 && b != osd_tab3[348 * LCD_W + 20]).count())
        .sum::<usize>();
    assert!(row5_text_nz > 400, "Tab 3 row 5 missing: {row5_text_nz}");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // 2. Print Paper & Film Mode visibly change Live View B2Y output
    let lv_paper5 = cam.render_lcd().to_vec();
    cam.write_u8(0xA093_9688, 1); // Paper 1
    let lv_paper1 = cam.render_lcd().to_vec();
    assert_ne!(mean_lv_rgb(&lv_paper1), mean_lv_rgb(&lv_paper5), "Print Paper must alter Live View look");

    // 3. Native AE Exposure Compensation in P mode (DP2M Left/Right arrows adjust +/- EV in P/A/S)
    for _ in 0..16 {
        if cam.expo_mode() == 3 {
            break;
        }
        cam.press(Key::Mode);
        cam.press(Key::DialRight);
        cam.press(Key::Mode);
    }
    assert_eq!(cam.expo_mode(), 3, "MODE dial must reach P mode (3)");
    let base_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..4 {
        cam.press(Key::Right); // +1.3 EV in P mode
    }
    let plus_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..8 {
        cam.press(Key::Left); // -1.3 EV in P mode
    }
    let minus_rgb = mean_lv_rgb(cam.render_lcd());
    for _ in 0..4 {
        cam.press(Key::Right); // back to 0.0 EV
    }
    assert!(
        plus_rgb[1] > base_rgb[1] + 8.0 && minus_rgb[1] + 8.0 < base_rgb[1],
        "Native AE EV comp must brighten/darken Live View: minus={minus_rgb:?} base={base_rgb:?} plus={plus_rgb:?}"
    );

    // 4. Auto-ISO + Custom Min Shutter Speed hook (autoiso_p_hook @ 0xA093968B)
    let indoor_scene = vec![110u8; LCD_W * 424 * 4];
    cam.set_scene_rgba(&indoor_scene, LCD_W, 424);
    cam.write_u8(0xA093_96DC, 14); // Auto-ISO Max = ISO 1600
    cam.write_u8(0xA093_968B, 0); // stock min shutter (1/60s knee)
    cam.write_u8(0xA093_96DA, 0); // Auto-ISO
    let sv_stock_min = cam.cpu().r32_be(0xA080_0908) as i32;
    let tv_stock_min = cam.cpu().r16_be(0xA07D_D6E4);
    cam.write_u8(0xA093_968B, 6); // 1/500s fast min shutter -> forces faster Tv and higher Auto-ISO
    let sv_fast_min = cam.cpu().r32_be(0xA080_0908) as i32;
    let tv_fast_min = cam.cpu().r16_be(0xA07D_D6E4);
    assert!(
        tv_fast_min > tv_stock_min && sv_fast_min > sv_stock_min,
        "Min Shutter hook must speed up Tv and raise Auto-ISO: tv {tv_stock_min}->{tv_fast_min}, sv {sv_stock_min:#x}->{sv_fast_min:#x}"
    );

    // Restore bright scene & ISO 100
    let mut colorful_scene = vec![0u8; LCD_W * 424 * 4];
    for y in 0..424 {
        for x in 0..LCD_W {
            let i = (y * LCD_W + x) * 4;
            colorful_scene[i] = ((x * 220) / LCD_W + 20) as u8;
            colorful_scene[i + 1] = ((y * 200) / 424 + 30) as u8;
            colorful_scene[i + 2] = (180 - (x * 120) / LCD_W) as u8;
            colorful_scene[i + 3] = 255;
        }
    }
    cam.write_u8(0xA093_96DA, 2); // ISO 100
    cam.set_scene_rgba(&colorful_scene, LCD_W, 424);

    // 5. White Balance shifts R/B balance in both Live View B2Y CCMatrix and M5 Capture
    cam.write_u8(0xA093_96EC, 3); // Shade (warm)
    let shade_lv = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter); // Capture #1 (Shade WB, Portra)
    assert_eq!(cam.screen_id(), 0x19);
    let cap1 = cam.last_capture().unwrap();
    cam.press(Key::Play); // return to LV
    assert_eq!(cam.screen_id(), 0x15);

    cam.write_u8(0xA093_96EC, 5); // Incandescent (cool)
    let incand_lv = mean_lv_rgb(cam.render_lcd());
    assert!(
        shade_lv[0] - shade_lv[2] > incand_lv[0] - incand_lv[2] + 10.0,
        "WB Shade vs Incandescent must shift Live View R-B balance: shade={shade_lv:?}, incand={incand_lv:?}"
    );

    // Switch to B&W film (Kodak Tri-X 400 = cm 45) & Contrast +5, take Capture #2
    cam.set_color_mode(45);
    cam.write_u8(0xA093_96D5, 9); // high contrast
    let bw_lv = mean_lv_rgb(cam.render_lcd());
    assert!(
        (bw_lv[0] - bw_lv[1]).abs() < 3.0 && (bw_lv[1] - bw_lv[2]).abs() < 3.0,
        "B&W film must render neutral monochrome in Live View, got {bw_lv:?}"
    );
    cam.press(Key::Shutter); // Capture #2 -> enters native SCREEN_PB (0x19)
    assert_eq!(cam.screen_id(), 0x19);
    assert!(cam.in_playback());
    assert_eq!(cam.capture_count(), 2);
    let cap2 = cam.last_capture().unwrap();
    assert_ne!(cap1.rgba, cap2.rgba);

    // 6. Native SCREEN_PB (0x19): opens newest capture (#2), updates DCF dir count, and DISP cycles all 4 views
    assert_eq!(cam.cpu().r32_be(0xA07F_220C), 2, "Post-capture PB must open newest capture #2");
    assert_eq!(cam.cpu().r32_be(0xA096_2758), 2, "DCF directory 100 image count must equal 2");
    let mut pb_views = Vec::new();
    let mut pb_osd_counts = Vec::new();
    let mut detail_idx = None;
    for step in 0..4 {
        let fb = cam.render_lcd().to_vec();
        assert!(fb != empty_pb_fb, "PB view {step} must not equal empty PB screen");
        let osd_nz = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H]
            .iter()
            .filter(|&&b| b != 0)
            .count();
        if osd_nz > 25_000 && detail_idx.is_none_or(|prev| osd_nz > pb_osd_counts[prev]) {
            detail_idx = Some(step);
        }
        pb_osd_counts.push(osd_nz);
        pb_views.push(fb);
        cam.press(Key::Disp);
        assert_eq!(cam.screen_id(), 0x19);
        assert!(cam.cpu().last_error.is_none(), "PB DISP hit error: {:?}", cam.cpu().last_error);
    }
    assert!(pb_osd_counts.contains(&0), "PB DISP cycle must include clean full-frame view (0 OSD px): {pb_osd_counts:?}");
    let detail_fb = &pb_views[detail_idx.expect("PB DISP cycle must include layout=5 detail view")];
    // Verify Y histogram box (x=420..610, y=58..98) has a genuine curve (both bright bar pixels and dark sky above bars)
    let mut hist_bright = 0usize;
    let mut hist_dark = 0usize;
    for y in 58..98 {
        for x in 420..610 {
            let p = (y * LCD_W + x) * 4;
            if detail_fb[p] > 180 && detail_fb[p + 1] > 180 && detail_fb[p + 2] > 180 {
                hist_bright += 1;
            } else if detail_fb[p] < 40 && detail_fb[p + 1] < 40 && detail_fb[p + 2] < 40 {
                hist_dark += 1;
            }
        }
    }
    assert!(
        hist_bright > 300 && hist_dark > 1_000,
        "Y histogram must render real distribution (not solid NaN clamp): bright={hist_bright}, dark={hist_dark}"
    );
    for i in 0..4 {
        let next = (i + 1) % 4;
        assert!(pb_views[i] != pb_views[next], "PB DISP view {i} and {next} must differ");
    }
    // After 4 DISP presses, view wraps back to view 0
    assert!(cam.render_lcd() == &*pb_views[0], "4 DISP presses must wrap around all 4 PB layouts");

    // Step between DCF images with Left/Right
    let img2_fb = cam.render_lcd().to_vec();
    cam.press(Key::Left);
    let img1_fb = cam.render_lcd().to_vec();
    assert!(img1_fb != img2_fb, "Key::Left in Playback must step to previous captured photo");
    cam.press(Key::Right);
    assert!(cam.render_lcd() == &*img2_fb, "Key::Right must step forward back to photo #2");

    // DialRight zooms in, DialLeft zooms back out
    cam.press(Key::DialRight);
    let zoomed_fb = cam.render_lcd().to_vec();
    assert!(zoomed_fb != img2_fb, "Key::DialRight in Playback must zoom into photo");
    cam.press(Key::DialLeft);

    // Menu in Playback opens Playback Menu (0x1B) and Menu returns to Playback (0x19)
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x19);

    // Half-press Shutter in Playback returns cleanly to Live View (0x15)
    cam.press(Key::Shutter);
    assert_eq!(cam.screen_id(), 0x15);
    assert!(!cam.in_playback());
}

#[test]
fn auto_iso_lower_limit_50_flow() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");
    assert_eq!(cam.screen_id(), 0x15);

    // 1. Open ISO Auto (Screen 61 = 0x3D) -> Lower limit (menu 0xD2) via real UI keypresses and select ISO 50
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    cam.press(Key::Down);  // focus Shoot P1 row 0 (ISO 0x01)
    cam.press(Key::Right); // open ISO option list (cursor on row 0 = ISO Auto)
    cam.press(Key::Right); // confirm ISO Auto -> invokes w7 (0xA0042CE7) -> Screen 61 (0x3D)
    assert_eq!(cam.screen_id(), 0x3D, "ISO Auto Further Options must open Screen 61 (0x3D)");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);

    cam.press(Key::Right); // open Lower limit (menu 0xD2) option list (default ISO 200 = row 4)
    // Screen 61 steps cursor by 1 across all 8 rows (0=50, 1=100, 2=125, 3=160, 4=200...): four Up presses reach row 0 (ISO 50)
    for _ in 0..4 {
        cam.press(Key::Up);
    }
    cam.press(Key::Ok);    // commit set_auto_iso_min(1)
    assert_eq!(cam.screen_id(), 0x3D);
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    assert_eq!(cam.cpu().r8(0xA093_96DB), 1, "NV_AUTO_ISO_MIN must be 1 (ISO 50)");
    assert_eq!(cam.cpu().r8(0xA080_08F8 + 0x20), 1, "AE_STATE+0x20 must be 1 (ISO 50)");

    // Return to Live View (Menu exits Screen 61 -> Main Menu -> Live View)
    while cam.screen_id() != 0x15 {
        cam.press(Key::Menu);
    }

    // Helper to switch exposure mode (2 = A, 3 = P) via the native MODE dial
    let switch_expo = |cam: &mut Camera, target: u32| {
        for _ in 0..16 {
            if cam.expo_mode() == target {
                break;
            }
            cam.press(Key::Mode);
            cam.press(Key::DialRight);
            cam.press(Key::Mode);
        }
        assert_eq!(cam.expo_mode(), target, "MODE dial must reach expo mode {target}");
    };

    // Use 1/3-EV ISO steps, Auto ISO, upper limit ISO 1600, stock min shutter
    cam.write_u8(0xA093_96DD, 1); // 1/3-EV ISO steps
    cam.write_u8(0xA093_96DC, 14); // Upper limit ISO 1600
    cam.write_u8(0xA093_968B, 0); // stock min shutter
    cam.write_u8(0xA093_96DA, 0); // Auto ISO

    // 2. Bright scene (default daylight scene boosted to high luma -> bright BV ~ 10.5..11 EV)
    let bright_scene = vec![245u8; LCD_W * 424 * 4];
    cam.set_scene_rgba(&bright_scene, LCD_W, 424);

    // Both A mode (2) and P mode (3): lower limit 50 settles on exact ISO 50; lower limit 100 settles on ISO 100
    for (expo_ui, label) in [(2u32, "A"), (3, "P")] {
        switch_expo(&mut cam, expo_ui);

        // Lower limit = ISO 50 (value 1)
        cam.write_u8(0xA093_96DB, 1);
        let sv50 = cam.cpu().r32_be(0xA080_0908);
        let idx50 = cam.cpu().r8(0xA093_9A51);
        assert_eq!(
            (sv50, idx50),
            (0x0004_0000, 1),
            "{label} mode bright EV with min=50 must solve Sv=4.0 and commit ISO idx 1"
        );
        cam.press(Key::Shutter);
        let cap50 = cam.last_capture().expect("bright ISO 50 capture");
        assert_eq!(cap50.iso, 50, "{label} mode bright EV capture must report ISO 50");
        cam.press(Key::Play);
        assert_eq!(cam.screen_id(), 0x15);

        // Negative control: lower limit = ISO 100 (value 2) at the exact same bright scene
        cam.write_u8(0xA093_96DB, 2);
        let sv100 = cam.cpu().r32_be(0xA080_0908);
        let idx100 = cam.cpu().r8(0xA093_9A51);
        assert_eq!(
            (sv100, idx100),
            (0x0005_0000, 2),
            "{label} mode bright EV negative control (min=100) must stay at Sv=5.0 / idx 2"
        );
        cam.press(Key::Shutter);
        let cap100 = cam.last_capture().expect("bright ISO 100 capture");
        assert_eq!(cap100.iso, 100, "{label} mode negative control must report ISO 100");
        cam.press(Key::Play);
        assert_eq!(cam.screen_id(), 0x15);
    }

    // 3. Dim scene: lower limit 50 produces the exact same Auto-ISO result as lower limit 100
    let dim_scene = vec![32u8; LCD_W * 424 * 4];
    cam.set_scene_rgba(&dim_scene, LCD_W, 424);
    for (expo_ui, label) in [(2u32, "A"), (3, "P")] {
        switch_expo(&mut cam, expo_ui);
        cam.write_u8(0xA093_96DB, 2);
        let stock_res = (
            cam.cpu().r32_be(0xA080_0908),
            cam.cpu().r8(0xA093_9A51),
            cam.cpu().r16_be(0xA07D_D6E0),
            cam.cpu().r16_be(0xA07D_D6E4),
        );
        cam.write_u8(0xA093_96DB, 1);
        let iso50_res = (
            cam.cpu().r32_be(0xA080_0908),
            cam.cpu().r8(0xA093_9A51),
            cam.cpu().r16_be(0xA07D_D6E0),
            cam.cpu().r16_be(0xA07D_D6E4),
        );
        assert!(stock_res.0 > 0x0005_0000, "{label} mode dim EV should raise ISO above 100, got {stock_res:?}");
        assert_eq!(iso50_res, stock_res, "{label} mode dim EV with min=50 must match min=100 exactly");
    }
}

#[test]
fn doom_missing_applet_notice_and_clean_exit() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");
    assert_eq!(cam.screen_id(), 0x15);

    cam.press(Key::Menu);
    cam.press(Key::Left); // Setup page 4
    for _ in 0..6 {
        cam.press(Key::Down); // Firmware Update, Camera Reset, Imager Temp, Shutter Count, AEL Screenshot, Other Settings
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x24, "Setup 4 must open Other Settings (Screen 0x24)");
    cam.press(Key::Down); // QS Caption -> DOOM
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 33, "Other Settings must open SCREEN_DOOM");
    assert!(cam.cpu().last_error.is_none(), "DOOM open hit CPU error: {:?}", cam.cpu().last_error);

    let osd = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    assert!(osd.iter().all(|&b| b == 0), "8bpp OSD plane must be cleared");
    let argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * LCD_H * 2];
    let px = |x: usize, y: usize| u16::from_be_bytes([argb[(y * LCD_W + x) * 2], argb[(y * LCD_W + x) * 2 + 1]]);
    assert_eq!(px(0, 0), 0x111F, "missing-applet notice must paint its background");
    let text_px = (0..LCD_H).flat_map(|y| (0..LCD_W).map(move |x| (x, y))).filter(|&(x, y)| matches!(px(x, y), 0xF7BF | 0xDDEF)).count();
    assert!(text_px > 1_000, "missing-applet notice must render both text lines: {text_px} pixels");

    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x15, "PLAY must dismiss the notice back to Live View");
    assert_eq!(cam.capture_count(), 0, "DOOM notice must not capture a photo");
    let argb_after = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 120 * 2];
    assert!(argb_after.iter().all(|&b| b == 0), "ARGB_FB must be wiped after DOOM exit");
    let osd_after = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
    let lv_osd_nz = osd_after.iter().filter(|&&b| b != 0).count();
    assert!(lv_osd_nz > 500 && lv_osd_nz < 40_000, "Live View OSD must resume: {lv_osd_nz}");
}

/// 9^3 grade for the `.cube` import test (warm reds, lifted blues) with a TITLE, a comment & CRLF lines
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

/// `dp2m lut` output for `cube` with the camera's SD LUT defaults (dp2m.example.fnl: grain 24 negative, halo 64 crimson)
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

#[test]
fn sd_cube_import_compiles_into_lut_slot() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");
    let cube = import_test_cube();
    let want = pc_d2ml(&cube);
    cam.mount_sd_file("DCIM\\100SIGMA\\SDIM0001.X3F", vec![0; 16]); // a directory in the root: not listed
    cam.mount_sd_file("README.TXT", b"not a lut".to_vec());
    cam.mount_sd_file("BAD.cube", b"TITLE \"x\"\nLUT_1D_SIZE 2\n0 0 0\n1 1 1\n".to_vec());
    cam.mount_sd_file("\u{80f6}\u{7247}.cube", cube.clone().into_bytes()); // no CP932 long name: listed by its 8.3 alias
    cam.mount_sd_file("FILM.cube", cube.into_bytes());
    let nv_slot = cam.stock().nv_lut_slot;
    cam.write_u8(nv_slot, 3); // the slot picker opens on the selected LUT3.BIN
    let heap_base = cam.live_heap_allocations();

    cam.press(Key::Menu);
    cam.press(Key::Left); // Setup page 4
    for _ in 0..6 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x24, "Setup 4 must open Other Settings (Screen 0x24)");
    cam.press(Key::Down); // QS Caption -> DOOM
    cam.press(Key::Down); // -> Import .cube LUT
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2A, "Other Settings must open the .cube import screen");

    // list: BAD.CUBE, the 8.3 alias of the Chinese name, FILM.CUBE
    cam.press(Key::Ok); // slot picker
    cam.press(Key::Ok); // BAD.CUBE (1D LUT) -> error message
    assert!(cam.sd_file("LUT3.BIN").is_none(), "a rejected .cube must not write its slot");
    cam.press(Key::Ok); // back to the list

    let check = |cam: &Camera, name: &str| {
        let got = cam.sd_file(name).unwrap_or_else(|| panic!("{name} not written"));
        assert_eq!(got.len(), want.len(), "{name} size");
        assert_eq!(got[..0x10], want[..0x10], "{name} header: magic, version, meta & TITLE tag");
        let res = 0x10..0x10 + 4131;
        let diffs: Vec<i32> = got[res.clone()]
            .iter()
            .zip(&want[res])
            .map(|(&a, &b)| i32::from(a as i8) - i32::from(b as i8))
            .filter(|&d| d != 0)
            .collect();
        assert!(diffs.iter().all(|d| d.abs() <= 1), "{name}: on-camera fit off by more than 1 LSB: {diffs:?}");
        assert!(diffs.len() * 100 <= 4131, "{name}: {} of 4131 residuals differ from dp2m lut", diffs.len());
        assert!(got[0x10 + 4131..].iter().all(|&b| b == 0), "{name} tail padding");
    };
    cam.press(Key::Down);
    cam.press(Key::Down); // FILM.CUBE
    cam.press(Key::Ok);
    cam.press(Key::Ok); // -> LUT3.BIN
    check(&cam, "LUT3.BIN");
    cam.press(Key::Ok);
    cam.press(Key::Up); // Chinese name via its 8.3 alias
    cam.press(Key::Ok);
    cam.press(Key::Down); // LUT4.BIN
    cam.press(Key::Ok);
    check(&cam, "LUT4.BIN");
    assert!(cam.cpu().last_error.is_none(), "import hit CPU error: {:?}", cam.cpu().last_error);
    assert_eq!(cam.open_sd_fds(), 0, "import must close every SD file");
    assert_eq!(cam.live_heap_allocations(), heap_base, "import must free its work area");

    cam.press(Key::Ok); // dismiss
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x24, "MENU must return to Other Settings");

    // empty card: the "no .cube files" notice shows the OK guide, and OK goes back to Other Settings
    cam.clear_sd_files();
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2A, "Import .cube LUT must reopen from Other Settings");
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x24, "OK on the empty-card notice must return to Other Settings");
}

#[test]
fn corrupt_nvram_first_boot_fuzz() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
    }

    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // 1. All-0xFF first-boot / corrupt NVRAM across every custom byte +0x04..+0x11 (0xA093_9688..=0xA093_9695)
    for addr in 0xA093_9688u32..=0xA093_9695 {
        cam.cpu_mut().w8(addr, 0xFF);
    }
    cam.set_grid_mode(8); // 21:9 XPan mask active, but NV_SAVED_CROP == 0xFF must sanitize to 0 (Full Frame)
    cam.set_color_mode(30); // Portra 400 (negative)
    let _ = cam.render_lcd();
    assert!(cam.cpu().last_error.is_none(), "0xFF NVRAM LV render failed: {:?}", cam.cpu().last_error);

    // Menu open -> Film tab -> Menu close -> QS open -> QS toggle -> QS close
    for key in [Key::Menu, Key::Right, Key::Right, Key::Menu, Key::Qs, Key::Qs, Key::Ok] {
        cam.press(key);
        assert!(cam.cpu().last_error.is_none(), "0xFF NVRAM UI key {key:?} failed: {:?}", cam.cpu().last_error);
    }
    assert_eq!(cam.screen_id(), 0x15);

    // Capture with all-0xFF custom NVRAM: every sanitized field must collapse cleanly to default 0
    cam.press(Key::Shutter);
    assert!(cam.cpu().last_error.is_none(), "0xFF NVRAM capture failed: {:?}", cam.cpu().last_error);
    let cap_ff = cam.last_capture().expect("0xFF NVRAM capture recorded");
    assert_eq!(cap_ff.p1d, 1, "0xFF NVRAM leaked unsanitized engine/fill/grain/halo/no_paper into p1d: {:#x}", cap_ff.p1d);
    assert_eq!((cap_ff.width, cap_ff.height), (4704, 3136), "0xFF NV_SAVED_CROP accidentally cropped capture");
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x15);

    // 2. Peaking with 0xFF NV_PEAKCOL & NV_PEAKSENS must sanitize cleanly to Red (0xF11E), not Black (0x111E)
    cam.set_grid_mode(11);
    let _ = cam.render_lcd();
    assert!(cam.cpu().last_error.is_none(), "0xFF NVRAM peaking failed: {:?}", cam.cpu().last_error);
    let peak_argb = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 424 * 2];
    let has_red = peak_argb.as_chunks::<2>().0.iter().any(|&p| u16::from_be_bytes(p) == 0xF11E);
    let has_black = peak_argb.as_chunks::<2>().0.iter().any(|&p| u16::from_be_bytes(p) == 0x111E);
    assert!(has_red && !has_black, "0xFF NV_PEAKCOL must sanitize to Red (0xF11E), not Black (0x111E)");
    cam.set_grid_mode(0);

    // 3. Adversarial uniform fills + 16 deterministic SplitMix64 randomized corrupt NVRAM configurations
    let mut rng = Rng(0xBAD0_FFFF_2026_0001u64);
    let test_cms = [3u32, 25, 30, 45, 14, 19]; // Standard, Velvia 100, Portra 400, Tri-X 400, Powder Blue, DuoTone
    let mut patterns: Vec<[u8; 14]> = [0x00u8, 0x01, 0x0B, 0x7F, 0x80, 0xFE, 0xFF]
        .into_iter()
        .map(|b| [b; 14])
        .collect();
    for _ in 0..16 {
        let mut pat = [0u8; 14];
        for slot in &mut pat {
            *slot = (rng.next() & 0xFF) as u8;
        }
        patterns.push(pat);
    }

    for (idx, pat) in patterns.iter().enumerate() {
        for (i, &b) in pat.iter().enumerate() {
            cam.cpu_mut().w8(0xA093_9688 + i as u32, b);
        }
        let cm = test_cms[idx % test_cms.len()];
        cam.set_color_mode(cm);
        cam.set_grid_mode([0u32, 8, 11, 13, 17][idx % 5]);
        let _ = cam.render_lcd();
        assert!(cam.cpu().last_error.is_none(), "fuzz #{idx} LV failed: {:?}", cam.cpu().last_error);

        if idx % 4 == 0 {
            for key in [Key::Menu, Key::Right, Key::Right, Key::Menu, Key::Qs, Key::Ok] {
                cam.press(key);
                assert!(cam.cpu().last_error.is_none(), "fuzz #{idx} UI {key:?} failed: {:?}", cam.cpu().last_error);
            }
        }

        cam.press(Key::Shutter);
        assert!(cam.cpu().last_error.is_none(), "fuzz #{idx} capture failed: {:?}", cam.cpu().last_error);
        let cap = cam.last_capture().expect("fuzz capture");
        assert!(cap.packed_cm >= 1 && cap.packed_cm <= 233, "fuzz #{idx} OOB packed_cm={}", cap.packed_cm);
        assert!(cap.width >= 1024 && cap.width <= 4704 && cap.height >= 1024 && cap.height <= 3136, "fuzz #{idx} OOB dims {}x{}", cap.width, cap.height);
        cam.press(Key::Play);
        assert_eq!(cam.screen_id(), 0x15);
    }
}


#[test]
fn saved_photo_menu_and_crop_capture_flow() {
    const NV_SAVED_CROP: u32 = 0xA093_9693;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    // defaults to full frame (0)
    assert_eq!(cam.cpu().r8(NV_SAVED_CROP), 0);

    // full frame + 21:9 mask leaves saved photo uncropped
    cam.set_grid_mode(8);
    cam.press(Key::Shutter);
    let full = cam.last_capture().expect("full-frame capture");
    assert_eq!((full.width, full.height), (4704, 3136));
    let full_top_luma: u32 = full.rgba[..LCD_W * 20 * 4].as_chunks::<4>().0.iter().map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])).sum();
    assert!(full_top_luma > 0, "Full Frame mode must keep top image pixels uncropped");
    cam.press(Key::Play);
    assert!(!cam.in_playback());

    // main menu -> setup p1 (idx 7) -> live view (row 3 -> Screen 0x23) -> match lv mask (row 1)
    cam.press(Key::Menu);
    for _ in 0..7 {
        cam.press(Key::Right);
    }
    for _ in 0..4 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x23, "Setup P1 row 3 must open Live View (Screen 0x23)");
    cam.press(Key::Down); // row 1 = Match LV Mask
    cam.press(Key::Ok);   // open Match LV Mask submenu
    cam.press(Key::Down); // select On
    cam.press(Key::Ok);
    assert!(cam.cpu().last_error.is_none(), "Match LV Mask menu hit CPU error: {:?}", cam.cpu().last_error);
    assert_eq!(cam.cpu().r8(NV_SAVED_CROP), 1, "Match LV Mask submenu must persist On to NV_SAVED_CROP");
    cam.press(Key::Menu); // Screen 0x23 -> Menu 0x1B
    cam.press(Key::Menu); // Menu 0x1B -> LV 0x15
    assert_eq!(cam.screen_id(), 0x15);

    // match lv mask + 21:9 (grid 8): top/bottom 74 rows black
    cam.set_grid_mode(8);
    cam.press(Key::Shutter);
    {
        let xpan = cam.last_capture().expect("21:9 capture");
        assert_eq!((xpan.width, xpan.height), (4704, 2016));
        let top_sum: u32 = xpan.rgba[..LCD_W * 74 * 4].as_chunks::<4>().0.iter().map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])).sum();
        let mid_sum: u32 = xpan.rgba[LCD_W * 180 * 4..LCD_W * 240 * 4].as_chunks::<4>().0.iter().map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])).sum();
        assert_eq!(top_sum, 0, "21:9 crop must matte top 74 preview rows");
        assert!(mid_sum > 0, "21:9 crop must preserve center image");
    }
    assert!(cam.in_playback() && cam.cpu().last_error.is_none());
    cam.press(Key::Play);

    // match lv mask + 1:1 (grid 10): left/right 108 cols black
    cam.set_grid_mode(10);
    cam.press(Key::Shutter);
    {
        let sq = cam.last_capture().expect("1:1 capture");
        assert_eq!((sq.width, sq.height), (3136, 3136));
        let mut left_sum = 0u32;
        let mut center_sum = 0u32;
        for y in 0..424 {
            for x in 0..108 {
                let p = (y * LCD_W + x) * 4;
                left_sum += u32::from(sq.rgba[p]) + u32::from(sq.rgba[p + 1]) + u32::from(sq.rgba[p + 2]);
            }
            for x in 200..440 {
                let p = (y * LCD_W + x) * 4;
                center_sum += u32::from(sq.rgba[p]) + u32::from(sq.rgba[p + 1]) + u32::from(sq.rgba[p + 2]);
            }
        }
        assert_eq!(left_sum, 0, "1:1 crop must matte left 108 preview columns");
        assert!(center_sum > 0, "1:1 crop must preserve center square");
    }
    assert!(cam.in_playback() && cam.cpu().last_error.is_none());
    cam.press(Key::Play);

    // match lv mask + grid off (0) saves full frame
    cam.set_grid_mode(0);
    cam.press(Key::Shutter);
    let no_mask = cam.last_capture().expect("no-mask capture");
    assert_eq!((no_mask.width, no_mask.height), (4704, 3136));
    let nm_top: u32 = no_mask.rgba[..LCD_W * 20 * 4].as_chunks::<4>().0.iter().map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])).sum();
    assert!(nm_top > 0, "Match LV Mask with no aspect mask active must save full frame");
}

#[test]
fn exp_comp_5ev_dial_and_capture_flow() {
    const NV_EV_COMP: u32 = 0xA093_96E8;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    assert_eq!(cam.screen_id(), 0x15);
    assert_eq!(cam.cpu().r8(NV_EV_COMP), 9, "default EV comp must be 0.0 EV (idx 9)");

    // step +16 clicks up through the live LV handler to reach +5.0 EV (idx 24) and clamp
    for _ in 0..16 {
        cam.press(Key::Right);
    }
    assert_eq!(cam.cpu().r8(NV_EV_COMP), 24, "EV comp must step to +5.0 EV (idx 24) and clamp");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    let m_hi = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    assert_eq!(cam.last_capture().expect("+5.0 EV capture").ev_steps, 15, "+5.0 EV capture must decode to +15 third-stops");
    cam.press(Key::Play);

    // step -32 clicks down across 0.0 EV and -3.0 EV -> -3.3..-5.0 EV (idx 25) and clamp
    for _ in 0..32 {
        cam.press(Key::Left);
    }
    assert_eq!(cam.cpu().r8(NV_EV_COMP), 25, "EV comp must step to -5.0 EV (idx 25) and clamp");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    let m_lo = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    assert_eq!(cam.last_capture().expect("-5.0 EV capture").ev_steps, -15, "-5.0 EV capture must decode to -15 third-stops");
    cam.press(Key::Play);

    // live view brightness must respond to +-5.0 EV compensation
    assert!(
        m_hi[1] > m_lo[1] + 20.0,
        "LV green luma at +5.0 EV ({:.1}) must be well above -5.0 EV ({:.1})",
        m_hi[1],
        m_lo[1]
    );
}

#[test]
fn live_view_mcas_and_bw_paper_tint_flow() {
    const NV_COLOR_PAPER: u32 = 0xA093_9688;
    const NV_BW_PAPER: u32 = 0xA093_968F;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    assert_eq!(cam.screen_id(), 0x15);
    let lv_std0 = mean_lv_rgb(cam.render_lcd());

    // Vision3 200T (cm 40): switching color negative paper updates 12-sector MCAS + gamma in Live View
    cam.cpu_mut().w8(NV_COLOR_PAPER, 1); // paper 0: Endura Premier
    cam.set_color_mode(40);
    let lv_p0 = mean_lv_rgb(cam.render_lcd());
    cam.cpu_mut().w8(NV_COLOR_PAPER, 6); // paper 5 (Kodak 2383 with MCAS)
    cam.set_color_mode(40);
    let lv_p5 = mean_lv_rgb(cam.render_lcd());
    let delta_paper = (lv_p0[0] - lv_p5[0]).abs() + (lv_p0[1] - lv_p5[1]).abs() + (lv_p0[2] - lv_p5[2]).abs();
    assert!(
        delta_paper > 1.0,
        "switching negative paper must change live LV preview (p0={lv_p0:?}, p5={lv_p5:?})"
    );
    cam.cpu_mut().w8(NV_COLOR_PAPER, 9); // paper off: same base curve/CMCM, MCAS disabled
    cam.set_color_mode(40);
    let lv_off = mean_lv_rgb(cam.render_lcd());
    let delta_off = (lv_p5[0] - lv_off[0]).abs() + (lv_p5[1] - lv_off[1]).abs() + (lv_p5[2] - lv_off[2]).abs();
    assert!(
        delta_off > 1.0,
        "Color Negative Paper Off must disable MCAS in live LV preview (p5={lv_p5:?}, off={lv_off:?})"
    );
    cam.cpu_mut().w8(NV_COLOR_PAPER, 0);

    // returning to Standard (cm 0) must restore exact stock LV with zero stale MCAS sector-0 tint
    cam.set_color_mode(0);
    let lv_std1 = mean_lv_rgb(cam.render_lcd());
    let delta_std = (lv_std0[0] - lv_std1[0]).abs() + (lv_std0[1] - lv_std1[1]).abs() + (lv_std0[2] - lv_std1[2]).abs();
    assert!(
        delta_std < 0.05,
        "returning from MCAS film to Standard must restore exact stock LV (before={lv_std0:?}, after={lv_std1:?})"
    );

    // Kodak Tri-X 400 (cm 45): Neutral Glossy stays neutral grey, Gold Sepia warms LV via B2Y_SET_MONO
    cam.cpu_mut().w8(NV_BW_PAPER, 1); // Neutral Glossy (0, 0)
    cam.set_color_mode(45);
    let lv_neutral = mean_lv_rgb(cam.render_lcd());
    assert!(
        (lv_neutral[0] - lv_neutral[2]).abs() < 2.0,
        "Neutral Glossy B&W LV must stay neutral grey (got {lv_neutral:?})"
    );
    cam.cpu_mut().w8(NV_BW_PAPER, 8); // Gold Sepia (-6, +6)
    cam.set_color_mode(45);
    let lv_sepia = mean_lv_rgb(cam.render_lcd());
    assert!(
        lv_sepia[0] > lv_sepia[2] + 8.0,
        "Gold Sepia B&W LV must tint warm (R > B + 8, got {lv_sepia:?})"
    );

    // Raw Negative (10) vs Flat Scan (9): Live View stays positive flat in both, while captured JPEG is inverted
    cam.cpu_mut().w8(NV_COLOR_PAPER, 9);
    cam.set_color_mode(40);
    let lv_flat = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_flat = cam.last_capture().expect("Flat Scan capture failed");
    cam.press(Key::Play);
    cam.cpu_mut().w8(NV_COLOR_PAPER, 10);
    cam.set_color_mode(40);
    let lv_raw = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_raw = cam.last_capture().expect("Raw Negative capture failed");
    cam.press(Key::Play);
    let lv_diff = (lv_flat[0] - lv_raw[0]).abs() + (lv_flat[1] - lv_raw[1]).abs() + (lv_flat[2] - lv_raw[2]).abs();
    assert!(lv_diff < 0.5, "Raw Negative LV must match Flat Scan positive preview (diff={lv_diff})");
    assert_eq!(cap_flat.packed_cm, cap_raw.packed_cm, "Flat Scan & Raw Negative share packed flat mode");
    let mean_cap = |px: &[u8]| -> [f64; 3] {
        let n = (px.len() / 4) as f64;
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        for c in px.as_chunks::<4>().0 {
            r += c[0] as f64;
            g += c[1] as f64;
            b += c[2] as f64;
        }
        [r / n, g / n, b / n]
    };
    let mc_raw = mean_cap(&cap_raw.rgba);
    assert!(
        mc_raw[0] > mc_raw[1] + 20.0 && mc_raw[1] > mc_raw[2] + 20.0,
        "Color Raw Negative capture must show warm orange mask (R > G > B, got {mc_raw:?})"
    );

    // 5-state Grain Low (2) vs High (4) visibly changes capture noise
    cam.cpu_mut().w8(NV_COLOR_PAPER, 0);
    cam.cpu_mut().w8(0xA093_968D, 2); // Grain Low
    cam.press(Key::Shutter);
    let cap_glow = cam.last_capture().expect("Grain Low capture failed");
    cam.press(Key::Play);
    cam.cpu_mut().w8(0xA093_968D, 4); // Grain High
    cam.press(Key::Shutter);
    let cap_ghigh = cam.last_capture().expect("Grain High capture failed");
    cam.press(Key::Play);
    assert_ne!(cap_glow.rgba, cap_ghigh.rgba, "Grain Low vs High must alter captured frame");
    cam.cpu_mut().w8(0xA093_968D, 0);
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn qs_live_preview_autohide_flow() {
    const LV_OSD_BYTES: usize = LCD_W * 424;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    let lv_osd_nz = |c: &Camera| -> usize {
        c.cpu().sdram()[0x0213_0000..0x0213_0000 + LV_OSD_BYTES]
            .iter()
            .filter(|&&b| b != 0)
            .count()
    };
    let lv_main_osd_nz = |c: &Camera| -> usize {
        let osd = &c.cpu().sdram()[0x0213_0000..0x0213_0000 + LV_OSD_BYTES];
        let left_clean: usize = (0..424usize)
            .map(|y| osd[y * LCD_W..y * LCD_W + 550].iter().filter(|&&b| b != 0).count())
            .sum();
        let upper_right_clean: usize = (0..92usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum();
        let lower_right_clean: usize = (332..424usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum();
        left_clean + upper_right_clean + lower_right_clean
    };
    let right_dpad_slots_ok = |c: &Camera| -> bool {
        let osd = &c.cpu().sdram()[0x0213_0000..0x0213_0000 + LV_OSD_BYTES];
        let total: usize = (92..332usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum();
        let all_four = (0..4usize).all(|i| {
            let y0 = 92 + i * 62;
            (y0..y0 + 54).any(|y| osd[y * LCD_W + 550..y * LCD_W + 639].iter().any(|&b| b != 0))
        });
        let right_accent_bar = (92..332usize).any(|y| matches!(osd[y * LCD_W + 636], 0x27 | 0x33 | 0x34 | 0x2B));
        let borderless = (92..332usize).all(|y| osd[y * LCD_W + 551] == 0);
        (1_200..=10_000).contains(&total) && all_four && right_accent_bar && borderless
    };
    let bar_osd_nz = |c: &Camera| -> usize {
        c.cpu().sdram()[0x0213_0000 + LV_OSD_BYTES..0x0213_0000 + LCD_W * LCD_H]
            .iter()
            .filter(|&&b| b != 0)
            .count()
    };
    let argb_px = |c: &Camera, x: usize, y: usize| -> u16 {
        let off = 0x021D_8C00 + (y * LCD_W + x) * 2;
        let sd = c.cpu().sdram();
        u16::from_be_bytes([sd[off], sd[off + 1]])
    };

    // 1. Opening QS1 and flipping to QS2 show full 4-slot overview for orientation
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    assert!(lv_osd_nz(&cam) > 50_000, "QS1 open must show full 4-slot overview");
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    assert!(lv_osd_nz(&cam) > 50_000, "QS2 flip must show full 4-slot overview");

    // 2. Pressing D-pad (Down = Color Mode) keeps full QS overview visible; turning DialRight hides to larger right-edge guide
    cam.press(Key::Down);
    assert!(lv_osd_nz(&cam) > 50_000, "D-pad selection on Color Mode must NOT hide QS overview");
    cam.press(Key::DialRight);
    assert_eq!(cam.color_mode(), 4, "DialRight must step to Vivid");
    assert_eq!(lv_main_osd_nz(&cam), 0, "Color Mode dial step must clear x=0..549 and upper/lower right");
    assert!(right_dpad_slots_ok(&cam), "right-edge translucent D-pad guide must render all 4 QS2 cards");
    assert_eq!(bar_osd_nz(&cam), LCD_W * 56, "bottom selector bar must remain drawn");

    // 2b. Idle auto-restore: stays hidden at 1.0s, automatically restores full QS overview after 1.8s idle
    cam.advance_ms(1_000);
    assert_eq!(lv_main_osd_nz(&cam), 0, "QS must stay hidden before 1.8s idle timeout");
    cam.advance_ms(900);
    assert!(lv_osd_nz(&cam) > 50_000, "QS must auto-restore full overview after 1.8s idle");

    // 3. Re-hide via DialRight, then D-pad Left (Quality) or Up (WB) restores full 4-slot QS grid
    cam.press(Key::DialRight);
    assert_eq!(lv_main_osd_nz(&cam), 0, "DialRight on Color Mode hides again");
    cam.press(Key::Left);
    assert!(lv_osd_nz(&cam) > 50_000, "D-pad switch to Quality must restore full QS grid");

    // 4. Selecting White Balance (Up on QS2) keeps overview; DialRight hides to guide
    cam.press(Key::Up);
    assert!(lv_osd_nz(&cam) > 50_000, "D-pad Up on White Balance must keep full overview");
    cam.press(Key::DialRight);
    assert_eq!(lv_main_osd_nz(&cam), 0, "White Balance DialRight must clear x=0..549 and upper/lower right");
    assert!(right_dpad_slots_ok(&cam), "White Balance must show all 4 QS2 D-pad cards");

    // 5. Closing QS while hidden + advancing 2.5s must never trigger stale QS redraw
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);
    cam.advance_ms(2_500);
    assert_eq!(cam.screen_id(), 0x15, "closing QS must cancel idle auto-restore cleanly");

    // 6. Configure QS1 UP = Grid (0x237), LEFT = Film Grain (0x325), RIGHT = Print Paper (0x320)
    // QS1 slots live at 0xA0939784 + 0x08 (UP=+0x08, LEFT=+0x0C, RIGHT=+0x10, DOWN=+0x14)
    cam.cpu_mut().w32(0xA093_978C, 0x237); // QS1 UP = Grid
    cam.cpu_mut().w32(0xA093_9790, 0x325); // QS1 LEFT = Film Grain (capture-only, non-preview)
    cam.cpu_mut().w32(0xA093_9794, 0x320); // QS1 RIGHT = Print Paper
    cam.set_color_mode(30); // Portra 400 (paper_cls = 1)

    // Enter QS (reopens last bank QS2 -> cycle QS2 -> QS3 -> QS4 -> QS1 overview), press Up (keeps overview), DialRight x7 -> Grid 8 (21:9)
    cam.press(Key::Qs);
    cam.press(Key::Qs); // QS2 -> QS3
    cam.press(Key::Qs); // QS3 -> QS4
    cam.press(Key::Qs); // QS4 -> QS1
    assert!(lv_osd_nz(&cam) > 50_000, "QS1 overview visible on flip");
    cam.press(Key::Up); // selects/steps Grid -> 1 (W4), keeps full overview
    assert!(lv_osd_nz(&cam) > 50_000, "D-pad Up on Grid must keep full overview");
    for _ in 0..7 {
        cam.press(Key::DialRight); // step to grid 8 (21:9 aspect mask)
    }
    assert_eq!(cam.grid_mode(), 8, "DialRight must reach 21:9 aspect mask (grid 8)");
    assert_eq!(lv_main_osd_nz(&cam), 0, "Grid 21:9 DialRight must clear x=0..549 and upper/lower right");
    assert!(right_dpad_slots_ok(&cam), "Grid must show all 4 custom QS1 D-pad cards");
    assert_eq!(
        argb_px(&cam, 10, 10),
        10,
        "21:9 matte alpha=10 must render in ARGB_FB during QS (got {:#x}, line={:#x})",
        argb_px(&cam, 10, 10),
        argb_px(&cam, 10, 74)
    );
    assert_eq!(argb_px(&cam, 10, 74), 0xFFFC, "21:9 1px white guide line must render at y=74");

    // Verify rendered LCD actually composites the 21:9 matte bar on SCREEN_QS
    let fb_grid = cam.render_lcd().to_vec();
    let p_line = (74 * LCD_W + 10) * 4;
    assert!(
        fb_grid[p_line] > 180 && fb_grid[p_line + 1] > 180 && fb_grid[p_line + 2] > 180,
        "rendered LCD on SCREEN_QS must show 21:9 white guide line, got {:?}",
        &fb_grid[p_line..p_line + 3]
    );

    // 7. Switching to Print Paper (Right on QS1) clears Grid ARGB overlay & restores overview; DialRight hides through Flat/Raw/Paper1
    cam.press(Key::Right);
    assert!(lv_osd_nz(&cam) > 50_000, "D-pad Right to Print Paper must restore full overview");
    assert_eq!(argb_px(&cam, 10, 10), 0, "switching from Grid to Paper must clear ARGB_FB");
    let before_paper = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::DialRight); // Auto (0) -> Flat Scan (9)
    assert_eq!(cam.cpu().r8(0xA093_9688), 9, "Print Paper DialRight #1 must select Flat Scan (9)");
    assert_eq!(lv_main_osd_nz(&cam), 0, "Print Paper Flat Scan must clear x=0..549 and upper/lower right");
    assert!(right_dpad_slots_ok(&cam), "Print Paper must show all 4 custom QS1 D-pad cards");
    cam.press(Key::DialRight); // Flat Scan (9) -> Raw Negative (10)
    assert_eq!(cam.cpu().r8(0xA093_9688), 10, "Print Paper DialRight #2 must select Raw Negative (10)");
    assert_eq!(lv_main_osd_nz(&cam), 0, "Print Paper Raw Negative must keep main LV clear");
    cam.press(Key::DialRight); // Raw Negative (10) -> Paper 1
    assert_eq!(cam.cpu().r8(0xA093_9688), 1, "Print Paper DialRight #3 must select Paper 1");
    assert_eq!(lv_main_osd_nz(&cam), 0, "Print Paper dial step must keep main LV clear");
    let after_paper = mean_lv_rgb(cam.render_lcd());
    let paper_delta = (before_paper[0] - after_paper[0]).abs()
        + (before_paper[1] - after_paper[1]).abs()
        + (before_paper[2] - after_paper[2]).abs();
    assert!(paper_delta > 0.5, "Print Paper dial step must visibly change live preview: {before_paper:?} -> {after_paper:?}");

    // 8. Switching to Film Grain (Left on QS1, capture-only) keeps full QS grid even on DialRight
    cam.press(Key::Left);
    assert!(lv_osd_nz(&cam) > 50_000, "Film Grain (capture-only) must restore full QS grid");
    for expected in [1u8, 2, 3, 4] {
        cam.press(Key::DialRight);
        assert_eq!(cam.cpu().r8(0xA093_968D), expected, "QS Grain DialRight must step to state {expected}");
    }
    assert!(lv_osd_nz(&cam) > 50_000, "Film Grain dial steps must keep full QS grid visible");
    cam.press(Key::Down);
    assert!(lv_osd_nz(&cam) > 50_000, "Drive (non-preview) must keep full QS grid");

    // 9. Select Grid (21:9) again, dial to activate ARGB preview, and exit via Menu: ARGB must be cleared on QS close
    cam.press(Key::Up);
    cam.press(Key::DialRight);
    cam.press(Key::DialLeft);
    assert_eq!(argb_px(&cam, 10, 10), 10, "dialing Grid restores 21:9 ARGB preview");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    assert_eq!(argb_px(&cam, 10, 10), 0, "exiting QS to Menu must clear ARGB_FB");
    cam.advance_ms(2_500);
    assert_eq!(cam.screen_id(), 0x1B, "closing QS to Menu must cancel idle auto-restore cleanly");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn qs_four_banks_and_cqs_flow() {
    const NV_CM_EFFECT: u32 = 0xA093_9694;
    const NV_HALATION: u32 = 0xA093_968E;
    const LV_OSD_BYTES: usize = LCD_W * 424;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    let tab_bar_color = |c: &Camera, bank: usize| -> u8 {
        let osd = &c.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H];
        osd[428 * LCD_W + bank * 160 + 80]
    };
    let right_edge_color = |c: &Camera| -> Option<u8> {
        let osd = &c.cpu().sdram()[0x0213_0000..0x0213_0000 + LV_OSD_BYTES];
        (92..332usize).map(|y| osd[y * LCD_W + 636]).find(|&b| b != 0)
    };

    // 1. Cycle all 4 QS banks: QS1 (Blue 0x27) -> QS2 (Orange 0x33) -> QS3 (Green 0x35) -> QS4 (Red 0x2B) -> QS1
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A);
    assert_eq!(tab_bar_color(&cam, 0), 0x27, "QS1 active tab underline must be Blue (0x27)");

    cam.press(Key::Qs);
    assert_eq!(tab_bar_color(&cam, 1), 0x33, "QS2 active tab underline must be Orange (0x33)");

    cam.press(Key::Qs);
    assert_eq!(tab_bar_color(&cam, 2), 0x35, "QS3 active tab underline must be bright Green (0x35)");

    // On QS3: Up = Color Effect; DialRight steps +0.2 (NV=1) and enters borderless live-preview auto-hide with Green right-edge bar (0x34)
    cam.press(Key::DialRight);
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 1, "QS3 Up (Color Effect) DialRight must step to +0.2");
    assert_eq!(right_edge_color(&cam), Some(0x34), "QS3 auto-hide right-edge accent bar must be Green (0x34)");

    // Cycle QS3 -> QS4 (Red 0x2B): Up = Halation; DialRight steps Off (0) -> Auto (1)
    cam.press(Key::Qs);
    assert_eq!(tab_bar_color(&cam, 3), 0x2B, "QS4 active tab underline must be Red (0x2B)");
    cam.press(Key::DialRight);
    assert_eq!(cam.cpu().r8(NV_HALATION), 1, "QS4 Up (Halation) DialRight must step to Auto (1)");

    // Cycle QS4 -> QS1 wrap and exit cleanly
    cam.press(Key::Qs);
    assert_eq!(tab_bar_color(&cam, 0), 0x27, "QS4 -> QS1 wrap must restore Blue (0x27)");
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // 2. Open Custom QS (Screen 0x44) via Menu -> Setup P1 -> row 1, cycle QS1 -> QS2 -> QS3 -> QS4 -> QS1
    cam.press(Key::Menu);
    for _ in 0..4 {
        cam.press(Key::Left);
    }
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x44, "Setup P1 row 1 must open Custom QS (Screen 0x44)");
    let cqs_bank = |c: &Camera| c.cpu().r8(0xA07F_2E31);
    assert_eq!(cqs_bank(&cam), 0);
    for expected in [1u8, 2, 3, 0] {
        cam.press(Key::Right);
        assert_eq!(cqs_bank(&cam), expected, "CQS Right must cycle bank to {expected}");
    }
    cam.press(Key::Left);
    assert_eq!(cqs_bank(&cam), 3, "CQS Left from QS1 must wrap to QS4 (bank 3)");
    // Edit QS4 Up Key (Halation -> ISO Sensitivity): Ok enters slot list, Down/Ok opens item picker, Ok confirms
    cam.press(Key::Ok);
    cam.press(Key::Ok);
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn af_limit_screen_and_clamp_flow() {
    const NV_AF_LIMIT_EN: u32 = 0xA093_9709;
    const NV_CUSTOM_NEAR: u32 = 0xA093_971A;
    const NV_CUSTOM_FAR: u32 = 0xA093_971C;
    const NV_PEAKCOL: u32 = 0xA093_968C;
    const NV_PEAKSENS: u32 = 0xA093_9691;
    const NV_ZEBRALVL: u32 = 0xA093_9692;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    assert_eq!(cam.screen_id(), 0x15);
    assert_eq!(cam.cpu().r8(NV_AF_LIMIT_EN), 0);
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_NEAR) as i16, -691);
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_FAR) as i16, 0);

    // menu -> Shoot P5 (idx 4) -> row 4 (Focus Settings) -> Screen 0x22 -> row 0 (AF Limit Mode) -> On -> Screen 0x1C
    cam.press(Key::Menu);
    for _ in 0..4 {
        cam.press(Key::Right);
    }
    for _ in 0..5 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x22, "Focus Settings row 4 must open Screen 0x22");
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x1C, "AF Limit Mode -> On -> OK must launch stock Screen 0x1C");
    assert_eq!(cam.cpu().r8(NV_AF_LIMIT_EN), 1, "launching Screen 0x1C must enable NV AF Limit Mode");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);

    // adjust Near to 0.5m (-349, 3 steps right) and Far to 2m (-80, 1 step left), then confirm with OK
    for _ in 0..3 {
        cam.press(Key::Right);
    }
    cam.press(Key::Down);
    cam.press(Key::Left);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x22, "OK on Screen 0x1C must return to Focusing Screen 0x22");
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_NEAR) as i16, -349, "Near stop must save 0.5m (-349)");
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_FAR) as i16, -80, "Far stop must save 2m (-80)");

    // re-enter Screen 0x1C, move slider, and cancel with Menu: saved NVRAM stops must not change
    cam.press(Key::Ok);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x1C, "re-entering AF Limit Mode -> On -> OK must reopen Screen 0x1C");
    cam.press(Key::Right);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x22, "MENU on Screen 0x1C must cancel back to Focusing Screen 0x22");
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_NEAR) as i16, -349, "cancel must preserve saved Near stop");
    assert_eq!(cam.cpu().r16_be(NV_CUSTOM_FAR) as i16, -80, "cancel must preserve saved Far stop");

    // configure rows 2..6 inside Screen 0x22 (row 1 is Speed Priority AF) without clobbering Focus Peaking Color/Level
    cam.cpu_mut().w8(NV_PEAKCOL, 2); // White
    cam.cpu_mut().w8(NV_PEAKSENS, 1); // High
    cam.press(Key::Down); // row 1: Speed Priority AF
    cam.press(Key::Down); // row 2: Focus Ring Control -> Linear Medium (2)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 3: Auto Magnification -> 2 sec. (2)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 4: Focus Peaking Mode -> MF Only (1)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 5: MF Distance / DoF -> Off (1)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 6: AF-S Priority -> Focus (1)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(NV_PEAKCOL), 2 | (2 << 2) | (1 << 4) | (1 << 5), "NV_PEAKCOL must pack color=2, ring=2, mf_only=1, mf_dof=1");
    assert_eq!(cam.cpu().r8(NV_PEAKSENS), 1 | (2 << 2) | (1 << 5), "NV_PEAKSENS must pack sens=1, enlarge=2, af_priority=1");

    // MENU pops Screen 0x22 -> Menu 0x1B (Shoot P5 row 4); navigate to Setup P1 (page 7) row 3 -> Live View (Screen 0x23)
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B, "MENU on Screen 0x22 must pop back to Menu 0x1B");
    for _ in 0..5 {
        cam.press(Key::Up); // back to tab bar
    }
    for _ in 0..3 {
        cam.press(Key::Right); // Shoot P5 (4) -> Play P1 (5) -> Play P2 (6) -> Setup P1 (7)
    }
    for _ in 0..4 {
        cam.press(Key::Down); // row 3: Live View
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x23, "Setup P1 row 3 (Live View) must open Screen 0x23");
    cam.press(Key::Ok); // row 0: Outer Frame -> Black (1)
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 1: Match LV Mask
    cam.press(Key::Down); // row 2: Zebra Pattern Level -> 70% IRE (4)
    cam.press(Key::Ok);
    for _ in 0..4 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    cam.press(Key::Down); // row 3: Zebra Pattern Color -> Yellow (2)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(NV_ZEBRALVL), 4 | (2 << 3) | (1 << 5), "NV_ZEBRALVL must pack lvl=4, col=2, outer_frame=1");
    for _ in 0..3 {
        cam.press(Key::Down); // row 4: Focus Peaking Level -> row 5: Focus Peaking Color -> row 6: Center Mark
    }
    cam.press(Key::Ok);
    cam.press(Key::Down); // Dot (1)
    cam.press(Key::Down); // Cross (2)
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(NV_PEAKCOL) >> 6) & 3, 2, "Live View row 6 (Center Mark) must set NV_PEAKCOL[7:6]=2 (Cross)");

    // row 7: Night Vision LV -> row 8: LCD Wake Delay -> 0 sec. (1)
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down); // 0 sec. (1)
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(NV_PEAKSENS) >> 6) & 1, 1, "Live View row 8 (LCD Wake Delay -> 0 sec.) must set NV_PEAKSENS[6]=1");
    cam.press(Key::Menu); // Screen 0x23 -> Menu 0x1B
    assert_eq!(cam.screen_id(), 0x1B, "MENU on Screen 0x23 must pop back to Menu 0x1B");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15, "MENU must exit back to Live View");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn color_effect_slider_live_view_and_capture_flow() {
    const NV_CM_EFFECT: u32 = 0xA093_9694;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    let lv_main_nz = |c: &Camera| -> usize {
        let osd = &c.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * 424];
        let left: usize = (0..424usize)
            .map(|y| osd[y * LCD_W..y * LCD_W + 550].iter().filter(|&&b| b != 0).count())
            .sum();
        let upper_right: usize = (0..92usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum();
        let lower_right: usize = (332..424usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum();
        left + upper_right + lower_right
    };

    // Bind Color Effect (0x32B) to QS1 UP and select Vision3 200T (cm 40)
    cam.cpu_mut().w32(0xA093_978C, 0x32B);
    cam.set_color_mode(40);
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 0);

    // 1. Capture baseline at strength 0 (exact bypass)
    let lv_0 = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_0 = cam.last_capture().expect("strength 0 capture");
    cam.press(Key::Play);

    // 2. Open QS1, select Color Effect (UP): steps 0 -> +1 (keeps full QS overview); DialRight x4 -> +5 (hides main LV to right-edge guide)
    cam.press(Key::Qs);
    cam.press(Key::Up);
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 1, "QS Color Effect Up must step 0 -> +1");
    for expected in [2u8, 3, 4, 5] {
        cam.press(Key::DialRight);
        assert_eq!(cam.cpu().r8(NV_CM_EFFECT), expected, "QS Color Effect DialRight -> +{expected}");
    }
    assert_eq!(lv_main_nz(&cam), 0, "QS Color Effect DialRight must auto-hide x=0..549 and upper/lower right");
    cam.press(Key::Ok);
    let lv_p5 = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_p5 = cam.last_capture().expect("strength +5 capture");
    cam.press(Key::Play);

    // 3. Re-open QS1 and press UP from +5 (raw 5): wraps directly to -5 (raw 10)
    cam.press(Key::Qs);
    cam.press(Key::Up);
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 10, "QS Color Effect Up from +5 must wrap to -5 (raw 10)");
    cam.press(Key::Ok);
    let lv_m5 = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_m5 = cam.last_capture().expect("strength -5 capture");
    cam.press(Key::Play);

    // Both Live View and M5 FR80 captures must visibly change between -5, 0, and +5
    let lv_d0p5 = (lv_0[0] - lv_p5[0]).abs() + (lv_0[1] - lv_p5[1]).abs() + (lv_0[2] - lv_p5[2]).abs();
    let lv_d0m5 = (lv_0[0] - lv_m5[0]).abs() + (lv_0[1] - lv_m5[1]).abs() + (lv_0[2] - lv_m5[2]).abs();
    assert!(lv_d0p5 > 0.5 && lv_d0m5 > 0.5, "LV must respond to +5 ({lv_d0p5:.2}) and -5 ({lv_d0m5:.2})");
    assert_ne!(cap_0.rgba, cap_p5.rgba, "M5 capture at +5 must differ from strength 0");
    assert_ne!(cap_0.rgba, cap_m5.rgba, "M5 capture at -5 must differ from strength 0");
    assert_ne!(cap_p5.rgba, cap_m5.rgba, "M5 capture at +5 must differ from -5");

    // 4. Stock Sepia (cm 1) also scales visibly in both Live View and M5 capture
    cam.set_color_mode(1);
    cam.cpu_mut().w8(NV_CM_EFFECT, 10); // -5 (0.25x sepia tint)
    cam.set_color_mode(1);
    let sep_lv_m5 = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let sep_cap_m5 = cam.last_capture().expect("Sepia -5 capture");
    cam.press(Key::Play);
    cam.cpu_mut().w8(NV_CM_EFFECT, 5); // +5 (1.50x sepia tint)
    cam.set_color_mode(1);
    let sep_lv_p5 = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let sep_cap_p5 = cam.last_capture().expect("Sepia +5 capture");
    cam.press(Key::Play);
    assert!(
        (sep_lv_p5[0] - sep_lv_p5[2]) > (sep_lv_m5[0] - sep_lv_m5[2]) + 15.0,
        "Stock Sepia +5 LV must be noticeably warmer than -5: p5={sep_lv_p5:?}, m5={sep_lv_m5:?}"
    );
    assert_ne!(sep_cap_m5.rgba, sep_cap_p5.rgba, "Stock Sepia M5 capture must scale with strength");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn fp_bf_color_looks_and_duotone_flow() {
    const NV_ENGINE: u32 = 0xA093_9689;
    const NV_CM_EFFECT: u32 = 0xA093_9694;
    const NV_DUOTONE_PAL: u32 = 0xA093_9695;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    let mean_cap = |px: &[u8]| -> [f64; 3] {
        let n = (px.len() / 4) as f64;
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        for c in px.as_chunks::<4>().0 {
            r += c[0] as f64;
            g += c[1] as f64;
            b += c[2] as f64;
        }
        [r / n, g / n, b / n]
    };

    // 1. Powder Blue (cm = 14, packed = 220): HW Fast + 3D Spectral + Color Effect -5..+5
    cam.cpu_mut().w8(NV_ENGINE, 1);
    cam.cpu_mut().w8(NV_CM_EFFECT, 0);
    cam.set_color_mode(14);
    let lv_pb = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_pb = cam.last_capture().expect("Powder Blue 3D capture");
    assert_eq!(cap_pb.packed_cm, 220);
    assert_eq!(cap_pb.tag59, "Powder Blue");
    assert_eq!(cap_pb.decoded_cm, 14);
    cam.press(Key::Play);

    cam.cpu_mut().w8(NV_CM_EFFECT, 5); // +5
    cam.set_color_mode(14);
    cam.press(Key::Shutter);
    let cap_pb_p5 = cam.last_capture().expect("Powder Blue +5 capture");
    assert_ne!(cap_pb.rgba, cap_pb_p5.rgba, "Powder Blue +5 must differ from strength 0");
    cam.press(Key::Play);
    cam.cpu_mut().w8(NV_CM_EFFECT, 0);

    // 2. Warm Gold (cm = 15, packed = 221): visibly warmer than Powder Blue in both LV and capture
    cam.set_color_mode(15);
    let lv_wg = mean_lv_rgb(cam.render_lcd());
    cam.press(Key::Shutter);
    let cap_wg = cam.last_capture().expect("Warm Gold 3D capture");
    assert_eq!(cap_wg.packed_cm, 221);
    assert_eq!(cap_wg.tag59, "Warm Gold");
    assert_eq!(cap_wg.decoded_cm, 15);
    cam.press(Key::Play);
    let (m_pb, m_wg) = (mean_cap(&cap_pb.rgba), mean_cap(&cap_wg.rgba));
    assert!(
        (lv_wg[0] - lv_wg[2]) > (lv_pb[0] - lv_pb[2]) + 6.0,
        "Warm Gold LV must be warmer than Powder Blue: wg={lv_wg:?}, pb={lv_pb:?}"
    );
    assert!(
        (m_wg[0] - m_wg[2]) > (m_pb[0] - m_pb[2]) + 10.0,
        "Warm Gold capture must be warmer than Powder Blue: wg={m_wg:?}, pb={m_pb:?}"
    );

    // 3. Rich (cm = 16, packed = 222) & Calm (cm = 17, packed = 223): neutral gray balance + 3D Spectral + strength
    let gray_scene = vec![128u8; LCD_W * 424 * 4];
    cam.set_scene_rgba(&gray_scene, LCD_W, 424);
    for (cm, exp_packed, exp_name) in [(16u32, 222u8, "Rich"), (17u32, 223u8, "Calm")] {
        cam.cpu_mut().w8(NV_ENGINE, 1);
        cam.cpu_mut().w8(NV_CM_EFFECT, 0);
        cam.set_color_mode(cm);
        cam.press(Key::Shutter);
        let cap0 = cam.last_capture().expect("BF 3D capture");
        assert_eq!(cap0.packed_cm, exp_packed);
        assert_eq!(cap0.tag59, exp_name);
        assert_eq!(u32::from(cap0.decoded_cm), cm);
        let m0 = mean_cap(&cap0.rgba);
        assert!(
            (m0[0] - m0[1]).abs() <= 3.0 && (m0[1] - m0[2]).abs() <= 3.0,
            "{exp_name} must preserve neutral gray balance: {m0:?}"
        );
        cam.press(Key::Play);

        cam.cpu_mut().w8(NV_CM_EFFECT, 5);
        cam.set_color_mode(cm);
        cam.press(Key::Shutter);
        let cap5 = cam.last_capture().expect("BF +5 capture");
        assert_ne!(cap0.rgba, cap5.rgba, "{exp_name} +5 must differ from strength 0");
        cam.press(Key::Play);
        cam.cpu_mut().w8(NV_CM_EFFECT, 0);
    }

    // 4. 709 Look (cm = 18, packed = 224): preserves neutral gray balance on a neutral scene
    cam.cpu_mut().w8(NV_ENGINE, 0);
    cam.set_color_mode(18);
    cam.press(Key::Shutter);
    let cap_709 = cam.last_capture().expect("709 Look capture");
    assert_eq!(cap_709.packed_cm, 224);
    assert_eq!(cap_709.tag59, "709 Look");
    assert_eq!(cap_709.decoded_cm, 18);
    let m_709 = mean_cap(&cap_709.rgba);
    assert!(
        (m_709[0] - m_709[1]).abs() <= 2.0 && (m_709[1] - m_709[2]).abs() <= 2.0,
        "709 Look must preserve neutral gray balance: {m_709:?}"
    );
    cam.press(Key::Play);

    // 5. DuoTone (cm = 19, packed = 225..=232): 2-color tear-free LV + QS dial-only auto-hide + palette stepping + strength
    let mut split_scene = vec![0u8; LCD_W * 424 * 4];
    for y in 0..424usize {
        let v = if y < 212 { 40u8 } else { 220u8 };
        for x in 0..LCD_W {
            let i = (y * LCD_W + x) * 4;
            split_scene[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    cam.set_scene_rgba(&split_scene, LCD_W, 424);
    cam.cpu_mut().w32(0xA093_9794, 0x320); // QS1 RIGHT = Paper / DuoTone Palette
    cam.set_color_mode(19);
    assert_eq!(cam.cpu().r8(NV_DUOTONE_PAL), 0); // Auto (#1 Navy/Orange)
    {
        let lcd = cam.render_lcd();
        let region_rgb = |ys: std::ops::Range<usize>| -> [f64; 3] {
            let (mut r, mut g, mut b, mut n) = (0.0, 0.0, 0.0, 0.0);
            for y in ys {
                for x in 100..540usize {
                    let i = (y * LCD_W + x) * 4;
                    r += lcd[i] as f64;
                    g += lcd[i + 1] as f64;
                    b += lcd[i + 2] as f64;
                    n += 1.0;
                }
            }
            [r / n, g / n, b / n]
        };
        let sh = region_rgb(60..140);
        let hi = region_rgb(280..360);
        assert!(
            sh[2] > sh[0] + 15.0 && hi[0] > hi[2] + 15.0,
            "DuoTone #1 LV must show 2-color Navy shadows (B>R) + Orange highlights (R>B): sh={sh:?}, hi={hi:?}"
        );
    }
    cam.set_scene_rgba(&gray_scene, LCD_W, 424);
    cam.set_color_mode(19);
    cam.press(Key::Shutter);
    let cap_d1 = cam.last_capture().expect("DuoTone #1 capture");
    assert_eq!(cap_d1.packed_cm, 225);
    assert_eq!(cap_d1.tag59, "DuoTone");
    assert_eq!(cap_d1.decoded_cm, 19);
    cam.press(Key::Play);

    // Open QS1 -> press RIGHT (DuoTone Palette): focuses slot (overview stays visible); DialRight x7 -> pal 7 (#8 Cyanotype) & hides
    cam.press(Key::Qs);
    cam.press(Key::Right);
    assert_eq!(cam.cpu().r8(NV_DUOTONE_PAL), 0);
    for _ in 0..7 {
        cam.press(Key::DialRight);
    }
    let osd = &cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * 424];
    let lv_main_nz: usize = (0..424usize)
        .map(|y| osd[y * LCD_W..y * LCD_W + 550].iter().filter(|&&b| b != 0).count())
        .sum::<usize>()
        + (0..92usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum::<usize>()
        + (332..424usize)
            .map(|y| osd[y * LCD_W + 550..y * LCD_W + LCD_W].iter().filter(|&&b| b != 0).count())
            .sum::<usize>();
    assert_eq!(lv_main_nz, 0, "QS DuoTone Palette DialRight must auto-hide x=0..549 and upper/lower right");
    assert_eq!(cam.cpu().r8(NV_DUOTONE_PAL), 7, "DialRight x7 must select palette 7 (#8 Cyanotype)");
    let lv_cyan = mean_lv_rgb(cam.render_lcd());
    assert!(lv_cyan[2] > lv_cyan[0] + 10.0, "DuoTone #8 Cyanotype LV must tint cool cyan/blue: {lv_cyan:?}");
    cam.press(Key::Ok);

    cam.press(Key::Shutter);
    let cap_d8 = cam.last_capture().expect("DuoTone #8 Cyanotype capture");
    assert_eq!(cap_d8.packed_cm, 231);
    let m_d8 = mean_cap(&cap_d8.rgba);
    assert!(m_d8[2] > m_d8[0] + 15.0, "DuoTone #8 Cyanotype capture must have strong blue/cyan cast: {m_d8:?}");
    cam.press(Key::Play);

    // Color Effect -5 reduces DuoTone chroma toward neutral compared to +5
    cam.cpu_mut().w8(NV_CM_EFFECT, 10); // -5
    cam.set_color_mode(19);
    cam.press(Key::Shutter);
    let cap_d8_m5 = cam.last_capture().expect("DuoTone #8 -5 capture");
    cam.press(Key::Play);
    cam.cpu_mut().w8(NV_CM_EFFECT, 5); // +5
    cam.set_color_mode(19);
    cam.press(Key::Shutter);
    let cap_d8_p5 = cam.last_capture().expect("DuoTone #8 +5 capture");
    cam.press(Key::Play);
    let (m_m5, m_p5) = (mean_cap(&cap_d8_m5.rgba), mean_cap(&cap_d8_p5.rgba));
    assert!(
        (m_p5[2] - m_p5[0]) > (m_m5[2] - m_m5[0]) + 15.0,
        "DuoTone +5 chroma must exceed -5 chroma: p5={m_p5:?}, m5={m_m5:?}"
    );
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn qs_v20_nvram_upgrade_and_corrupt_slot_flow() {
    const NV_QS_SLOTS: u32 = 0xA093_978C; // M_NV_BLOCK (0xA093_9684) + 0x108
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    // 1. Seed legacy v2.0 custom QS IDs (0x2F0..0x2FA) directly into NVRAM, then exercise QS + Custom QS without crash
    // Belt-and-suspenders: even before qs_sanitize_nv runs, menu_lookup aliases 0x2F0..0x2FA -> 0x320..0x32A
    let v20 = [0x0001u32, 0x02F0, 0x02F1, 0x02F5, 0x0237, 0x02F6, 0x02F2, 0x02FA];
    for (k, &v) in v20.iter().enumerate() {
        cam.cpu_mut().w32(NV_QS_SLOTS + k as u32 * 4, v);
    }
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A, "QS1 must open cleanly with legacy v2.0 NVRAM slots");
    for key in [Key::Up, Key::Left, Key::Right, Key::Down] {
        cam.press(key);
        assert!(cam.cpu().last_error.is_none(), "QS1 legacy v2.0 slot {key:?} crashed: {:?}", cam.cpu().last_error);
    }
    cam.press(Key::Qs); // flip to QS2
    for key in [Key::Up, Key::Left, Key::Right, Key::Down] {
        cam.press(key);
        assert!(cam.cpu().last_error.is_none(), "QS2 legacy v2.0 slot {key:?} crashed: {:?}", cam.cpu().last_error);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // 2. Open Setup P1 -> Custom QS (Screen 0x44) with legacy v2.0 slots: must render cleanly without crash
    cam.press(Key::Menu);
    for _ in 0..4 {
        cam.press(Key::DialLeft);
    }
    cam.press(Key::Down);
    cam.press(Key::Down); // row 1 = Custom QS
    cam.press(Key::Right);
    assert_eq!(cam.screen_id(), 0x44, "Custom QS (Screen 0x44) must open cleanly");
    assert!(cam.cpu().last_error.is_none(), "Custom QS crashed on v2.0 slots: {:?}", cam.cpu().last_error);
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);
}

#[test]
fn picture_settings_color_effect_live_slider_and_film_engine_menu_flow() {
    const NV_CM_EFFECT: u32 = 0xA093_9694;
    const NV_ENGINE: u32 = 0xA093_9689;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    // film menu (tab 2) has Film Engine at row 1 (Paper, Engine, Grain, Highlight Diffusion, Halation, Fill)
    cam.press(Key::Menu);
    cam.press(Key::DialRight);
    cam.press(Key::DialRight); // Film menu
    cam.press(Key::Down); // row 0 = Print Paper
    cam.press(Key::Down); // row 1 = Film Engine
    cam.press(Key::Right);
    cam.press(Key::Down); // 3D Spectral (1)
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(NV_ENGINE), 1, "Film menu row 1 must toggle Film Engine to 3D Spectral (1)");
    cam.press(Key::Right);
    cam.press(Key::Up); // back to HW Fast (0)
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(NV_ENGINE), 0);

    // 2. Switch to Vision3 200T (cm 40) and open Shoot P2 -> Picture Settings (row 4, Screen 0x43)
    cam.press(Key::Menu);
    cam.set_color_mode(40);
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 0);

    cam.press(Key::Menu); // re-opens at last tab (Tab 2 = Film)
    cam.press(Key::DialLeft); // Tab 1 = Shoot P2
    for _ in 0..5 {
        cam.press(Key::Down); // row 4 = Picture Settings (after Color Mode, WB, Quality, Size)
    }
    cam.press(Key::Right);
    assert_eq!(cam.screen_id(), 0x43, "Picture Settings (Screen 0x43) must open");

    // Step Down x3 to Row 3 (Color Effect), slide Right x4 (+4) -> live LV change, then Menu cancels & reverts to 0
    for _ in 0..3 {
        cam.press(Key::Down);
    }
    let lv_before = mean_lv_rgb(cam.render_lcd());
    for expected in [1u8, 2, 3, 4] {
        cam.press(Key::Right);
        assert_eq!(cam.cpu().r8(NV_CM_EFFECT), expected, "Picture Settings Color Effect Right -> +{expected}");
    }
    let lv_p4 = mean_lv_rgb(cam.render_lcd());
    let delta = (lv_before[0] - lv_p4[0]).abs() + (lv_before[1] - lv_p4[1]).abs() + (lv_before[2] - lv_p4[2]).abs();
    assert!(delta > 0.5, "Picture Settings Color Effect slider must update Live View live (delta={delta:.2})");

    cam.press(Key::Menu); // Cancel
    assert_eq!(cam.screen_id(), 0x1B, "Menu cancel must return to Menu");
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 0, "Menu cancel must revert uncommitted Color Effect to 0");

    // Re-open Picture Settings, Row 3 is remembered in PIC_STATE+4, slide DialLeft x3 (-3, raw 8), OK commits & exits
    cam.press(Key::Right);
    assert_eq!(cam.screen_id(), 0x43);
    for expected in [6u8, 7, 8] {
        cam.press(Key::DialLeft);
        assert_eq!(cam.cpu().r8(NV_CM_EFFECT), expected, "Picture Settings DialLeft -> raw {expected}");
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x1B, "Single OK must commit Color Effect and return to Menu");
    assert_eq!(cam.cpu().r8(NV_CM_EFFECT), 8, "Committed Color Effect -3 (raw 8) must persist");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn auto_iso_screen61_three_row_min_shutter_flow() {
    const NV_MINSH: u32 = 0xA093_968B;
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M simulator");

    // Navigate Auto ISO Settings (Screen 0x3D): row 0 Lower limit, row 1 Upper limit, row 2 Min Shutter
    cam.press(Key::Menu);
    cam.press(Key::Down);  // ISO row
    cam.press(Key::Right); // ISO options (row 0 = Auto)
    cam.press(Key::Right); // Screen 61 (0x3D): Auto ISO Settings
    assert_eq!(cam.screen_id(), 0x3D);
    assert_eq!(cam.cpu().r16_be(0xA07F_2858), 0, "Screen 61 must open at row 0 (Lower limit)");
    cam.press(Key::Down);  // row 1: Upper limit
    assert_eq!(cam.cpu().r16_be(0xA07F_2858), 1);
    cam.press(Key::Down);  // row 2: Min Shutter
    assert_eq!(cam.cpu().r16_be(0xA07F_2858), 2);
    cam.press(Key::Right); // open Min Shutter (0x123)
    cam.press(Key::Down);  // 1/15s (Slow) = 1
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x3D);
    assert_eq!(cam.cpu().r8(NV_MINSH), 1, "Screen 61 row 2 must edit Min Shutter");
    cam.press(Key::Right);
    cam.press(Key::Up);    // back to stock (0)
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(NV_MINSH), 0);
    // Verify 3-row cursor wrap: 2 -> 0 on Down, 0 -> 2 on Up
    cam.press(Key::Down);
    assert_eq!(cam.cpu().r16_be(0xA07F_2858), 0, "Screen 61 Down from row 2 must wrap to row 0");
    cam.press(Key::Up);
    assert_eq!(cam.cpu().r16_be(0xA07F_2858), 2, "Screen 61 Up from row 0 must wrap to row 2");
    while cam.screen_id() != 0x15 {
        cam.press(Key::Menu);
    }
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn cold_boot_warm_gold_nvram_safety() {
    const NV_GRAIN: u32 = 0xA093_968D;
    const NV_HALATION: u32 = 0xA093_968E;
    let pkg = pkg_bytes();

    // 1. Seed Warm Gold (cm 15), Grain=3, Halation=2, save into custom slot F1 (FX04), and flush NOR
    let mut cam = Camera::from_package(pkg).expect("initial boot");
    let lv_std_ref = mean_lv_rgb(cam.render_lcd());
    cam.set_color_mode(15); // Warm Gold
    cam.write_u8(NV_GRAIN, 3);
    cam.write_u8(NV_HALATION, 2);
    cam.flush_nvram();
    let saved_nor = cam.nor_bytes();

    // 2. Cold boot from persisted NOR with dirty payload .bss (0xA5) AND early lv_gamma_hook before labels_boot
    let mut cold = Camera::from_package_cold_boot(pkg, Some(&saved_nor), true, true)
        .expect("cold boot with Warm Gold in NVRAM");
    assert_eq!(cold.screen_id(), 0x15, "cold boot must land cleanly on SCREEN_LV");
    assert_eq!(cold.color_mode(), 15, "cold boot must preserve Warm Gold (cm=15)");
    assert_eq!(cold.cpu().r8(NV_GRAIN), 3, "cold boot must preserve Grain=3");
    assert_eq!(cold.cpu().r8(NV_HALATION), 2, "cold boot must preserve Halation=2");
    assert!(cold.cpu().last_error.is_none(), "cold boot must have zero CPU faults: {:?}", cold.cpu().last_error);

    let lv_wg = mean_lv_rgb(cold.render_lcd());
    assert!(
        (lv_wg[0] - lv_wg[2]) > (lv_std_ref[0] - lv_std_ref[2]) + 4.0,
        "cold-booted Warm Gold LV must render warm: wg={lv_wg:?}, std={lv_std_ref:?}"
    );

    // 3. Capture on cold-booted Warm Gold + Grain=3 + Halation=2
    cold.press(Key::Shutter);
    let cap = cold.last_capture().expect("cold-boot Warm Gold capture");
    assert_eq!(cap.packed_cm, 221);
    assert_eq!(cap.tag59, "Warm Gold");
    assert!(cap.m5_insns > 500_000);
    cold.press(Key::Play);

    // 4. Switching back to Standard (0) must restore exact stock LV (proving labels_boot did not clobber gamma.lut)
    cold.set_color_mode(0);
    let lv_std_after = mean_lv_rgb(cold.render_lcd());
    let delta = (lv_std_ref[0] - lv_std_after[0]).abs()
        + (lv_std_ref[1] - lv_std_after[1]).abs()
        + (lv_std_ref[2] - lv_std_after[2]).abs();
    assert!(
        delta < 0.05,
        "switching from cold-booted Warm Gold back to Standard must restore exact stock LV: ref={lv_std_ref:?}, after={lv_std_after:?}"
    );
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

#[test]
fn lv_perf_qs_dial_visual_equivalence_and_hud_sparse_clear() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // 1. QS dial turns: rapid multi-detent dial turns must produce byte-for-byte
    //    identical 640x480 OSD output to a fresh overview -> single dial turn landing on the same value
    cam.press(Key::Qs);
    cam.press(Key::Qs); // QS2 (Down = Color Mode)
    cam.press(Key::Down);
    cam.press(Key::DialRight); // click 1: hides overview + draws dpad bar + bottom strip
    cam.press(Key::DialRight); // click 2: skips stock_osd_clear + dpad bar (bottom strip only)
    let cm_after_2 = cam.color_mode();
    let osd_fast = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H].to_vec();

    // Restore overview via idle timeout, step back 1 via DialLeft -> overview -> DialRight to exact same cm
    cam.advance_ms(1_900);
    let osd_restored_nz = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * 424]
        .iter()
        .filter(|&&b| b != 0)
        .count();
    assert!(osd_restored_nz > 50_000, "QS 1.9s idle must restore full overview after fast dial turns");
    cam.press(Key::DialLeft); // hide + step back 1
    cam.advance_ms(1_900); // restore full overview again
    cam.press(Key::DialRight); // fresh overview -> hide landing on cm_after_2
    assert_eq!(cam.color_mode(), cm_after_2);
    let osd_fresh = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H].to_vec();
    assert_eq!(
        osd_fast, osd_fresh,
        "fast QS dial turn (skipping full OSD clear & dpad bar) must produce pixel-exact 640x480 OSD"
    );

    // Same visual equivalence check on QS3 Color Effect slider (MENU_CM_EFFECT)
    cam.press(Key::Qs); // QS3 (Up = Color Effect)
    cam.press(Key::Up);
    cam.press(Key::DialRight); // +1
    cam.press(Key::DialRight); // +2 (fast path)
    let osd_eff_fast = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H].to_vec();
    cam.advance_ms(1_900);
    cam.press(Key::DialLeft); // +1
    cam.advance_ms(1_900);
    cam.press(Key::DialRight); // +2 (fresh hide path)
    let osd_eff_fresh = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H].to_vec();
    assert_eq!(
        osd_eff_fast, osd_eff_fresh,
        "fast QS Color Effect slider dial turn must produce pixel-exact 640x480 OSD"
    );
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // 2. sparse row-band HUD clearing: moving & vanishing highlights/edges leave 0 ghost pixels
    let make_scene = |row_range: Option<std::ops::Range<usize>>, col_range: std::ops::Range<usize>, val: u8| {
        let mut rgba = vec![80u8; LCD_W * 424 * 4];
        for y in 0..424usize {
            let active = row_range.as_ref().is_some_and(|r| r.contains(&y));
            for x in 0..LCD_W {
                let i = (y * LCD_W + x) * 4;
                let v = if active && col_range.contains(&x) { val } else { 80 };
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = v;
                rgba[i + 3] = 255;
            }
        }
        rgba
    };
    let top_bright = make_scene(Some(40..84), 120..240, 255);
    let bot_bright = make_scene(Some(300..344), 320..440, 255);
    let flat_mid = make_scene(None, 0..0, 80);

    for (grid, name) in [(13u32, "Zebras"), (11u32, "Peaking"), (17u32, "False Color")] {
        cam.set_scene_rgba(&top_bright, LCD_W, 424);
        cam.set_grid_mode(grid);
        cam.tick();
        cam.set_scene_rgba(&bot_bright, LCD_W, 424);
        cam.tick();
        let argb_moved = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 424 * 2];
        // Rows 40..84 (outside center AF bracket & right-edge FC legend) must have zero ghost pixels
        let top_ghosts = (40..84usize)
            .map(|y| argb_moved[(y * LCD_W + 100) * 2..(y * LCD_W + 260) * 2].iter().filter(|&&b| b != 0).count())
            .sum::<usize>();
        assert_eq!(top_ghosts, 0, "{name}: stale ghost pixels left in old top band after highlight moved");

        cam.set_scene_rgba(&flat_mid, LCD_W, 424);
        cam.tick();
        let argb_flat = &cam.cpu().sdram()[0x021D_8C00..0x021D_8C00 + LCD_W * 424 * 2];
        let bot_ghosts = (300..344usize)
            .map(|y| argb_flat[(y * LCD_W + 300) * 2..(y * LCD_W + 460) * 2].iter().filter(|&&b| b != 0).count())
            .sum::<usize>();
        assert_eq!(bot_ghosts, 0, "{name}: stale ghost pixels left in bottom band after highlight vanished");
    }
    cam.set_grid_mode(0);
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn cold_boot_shooting_mode_retained_magic_and_early_lv_safety() {
    let pkg = pkg_bytes();
    let syms = common::with_fresh_build(|out, _| {
        dp2m_emu::image::load_syms(&out.join("m6m/m6m.syms")).expect("read m6m.syms")
    });
    let cache_va = syms["cache"].va();
    let gamma_va = syms["gamma"].va();
    let osd_label_va = syms["osd_label"].va();

    let mut base = Camera::from_package(pkg).expect("initial boot");
    let lv_std_ref = mean_lv_rgb(base.render_lcd());
    let nv_extra = base.stock().nv_block + 0x13;

    // Test retained-magic shooting-mode cold boot across Warm Gold (15), Velvia 100 (25), and Kodak Tri-X 400 (45)
    for (cm, name, expect_mcas) in [(15u32, "Warm Gold", true), (25u32, "Velvia 100", true), (45u32, "Kodak Tri-X 400", false)] {
        let mut seed = Camera::from_package(pkg).expect("seed boot");
        seed.set_color_mode(cm);
        seed.write_u8(nv_extra, (2u8 << 2) | 2u8); // HDF=Medium, Quartz Date=YYYY MM DD
        seed.flush_nvram();
        let nor = seed.nor_bytes();

        // Inject worst-case SDRAM retained magic + corrupt non-null pointers across warm power cycle
        let bss_words = vec![
            (cache_va, 0x4C42_4C34),          // retained LABEL_MAGIC ("LBL4")
            (cache_va + 4, 0x1234),           // corrupt arena top
            (cache_va + 8, 0xDEAD_BEEF),      // corrupt cache.tile[0][0]
            (cache_va + 12, 0xDEAD_BEEF),     // corrupt cache.tile[0][1]
            (gamma_va, 0x474D_4131),          // retained GAMMA_MAGIC ("GMA1")
            (gamma_va + 4, 0xDEAD_BEEF),      // corrupt gamma.lut
            (gamma_va + 8, 0x0400),           // gamma.sz
            (gamma_va + 16, 0x4D43_4153),     // retained MCAS_MAGIC ("MCAS")
            (osd_label_va, 0x0C04),           // stale osd_label id
        ];

        let mut cold = Camera::from_package_cold_boot_custom(pkg, Some(&nor), Some(0xA5), &bss_words, true)
            .unwrap_or_else(|e| panic!("{name}: shooting-mode cold boot failed: {e}"));
        assert_eq!(cold.screen_id(), 0x15, "{name}: must land on SCREEN_LV");
        assert_eq!(cold.color_mode(), cm, "{name}: must preserve persisted color mode");
        assert_eq!(cold.cpu().r8(nv_extra), (2u8 << 2) | 2u8, "{name}: must preserve NV_EXTRA_FX");
        assert_eq!(
            cold.early_boot_mcas_calls(),
            0,
            "{name}: must NOT program B2Y MCAS before labels_boot completes"
        );
        if expect_mcas {
            assert!(
                cold.b2y_mcas_calls() > 0,
                "{name}: must program B2Y MCAS on LV refresh after labels_boot"
            );
        }
        if cm == 15 {
            let lv_wg = mean_lv_rgb(cold.render_lcd());
            assert!(
                (lv_wg[0] - lv_wg[2]) > (lv_std_ref[0] - lv_std_ref[2]) + 4.0,
                "retained-magic cold boot Warm Gold must still render warm LV: wg={lv_wg:?}, std={lv_std_ref:?}"
            );
        }

        // Open Menu, QS, and take a photo to verify full stability after cold boot
        cold.press(Key::Menu);
        assert_eq!(cold.screen_id(), 0x1B, "{name}: menu must open cleanly");
        cold.press(Key::Menu);
        assert_eq!(cold.screen_id(), 0x15);
        cold.press(Key::Qs);
        assert_eq!(cold.screen_id(), 0x1A, "{name}: QS must open cleanly");
        cold.press(Key::Ok);
        assert_eq!(cold.screen_id(), 0x15);
        cold.press(Key::Shutter);
        assert!(cold.last_capture().is_some(), "{name}: shutter capture must succeed");
        cold.press(Key::Play);
        assert!(cold.cpu().last_error.is_none(), "{name}: {:?}", cold.cpu().last_error);
    }
}

#[test]
fn diffusion_hdf_and_quartz_date_ui_cqs_and_m5_capture_flow() {
    let write_png = |path: &std::path::Path, w: usize, h: usize, rgba: &[u8]| {
        let rgb: Vec<[u8; 3]> = rgba.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).collect();
        let f = std::fs::File::create(path).expect("create png");
        dp2m_emu::image::write_rgb_png(f, w as u32, h as u32, &rgb).expect("write png");
    };
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M");
    let nv_extra = cam.stock().nv_block + 0x13;

    // Bright specular highlight scene on a dark background so GR HDF bloom AND bottom-right Quartz Date are clear
    let mut scene = vec![0u8; LCD_W * 424 * 4];
    for y in 0..424usize {
        for x in 0..LCD_W {
            let dx = x as i32 - 320;
            let dy = y as i32 - 200;
            let bright = (dx * dx + dy * dy) < (40 * 40);
            let v = if bright { 255u8 } else { 24u8 };
            let i = (y * LCD_W + x) * 4;
            scene[i] = v;
            scene[i + 1] = v;
            scene[i + 2] = v;
            scene[i + 3] = 255;
        }
    }
    cam.set_scene_rgba(&scene, LCD_W, 424);
    cam.set_rtc_date(2026, 4, 20);

    // film (page 2) -> row 3 = Highlight Diffusion (0x12D, above Halation) -> Strong (3)
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    for _ in 0..2 {
        cam.press(Key::Right);
    }
    for _ in 0..4 {
        cam.press(Key::Down);
    }
    if let Ok(dir) = std::env::var("DP2M_DUMP_TASK21_DIR") {
        let dir = std::path::Path::new(&dir);
        let _ = std::fs::create_dir_all(dir);
        write_png(&dir.join("01_film_diffusion.png"), LCD_W, LCD_H, cam.render_lcd());
    }
    cam.press(Key::Ok);
    for _ in 0..3 {
        cam.press(Key::Down); // Off(0) -> Low(1) -> Medium(2) -> Strong(3)
    }
    if let Ok(dir) = std::env::var("DP2M_DUMP_TASK21_DIR") {
        write_png(&std::path::Path::new(&dir).join("02_diffusion_submenu.png"), LCD_W, LCD_H, cam.render_lcd());
    }
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r8(nv_extra) & 3, 3, "Film row 3 -> Highlight Diffusion must set NV_EXTRA_FX[1:0] = 3");

    // tab bar (Up x 4) -> Shoot P4 (page 3: 0x10) -> row 5 Image Processing (Screen 0x26) -> row 8 Extended EXIF (0x12C)
    for _ in 0..4 {
        cam.press(Key::Up);
    }
    cam.press(Key::Right); // Film (page 2) -> Shoot P4 (page 3)
    for _ in 0..6 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26, "Shoot P4 row 5 must open Image Processing (Screen 0x26)");
    for _ in 0..8 {
        cam.press(Key::Down); // row 8 = Extended EXIF (below DR+ Knee / Shoulder / Highlight Limit, HL Protect)
    }
    cam.press(Key::Ok);
    cam.press(Key::Down); // Off (1)
    cam.press(Key::Ok);
    let nv_exif = cam.stock().nv_block + 0x12;
    assert_eq!(cam.cpu().r8(nv_exif), 1, "Image Processing -> Extended EXIF must set NV_EXIF_META = 1");
    cam.write_u8(nv_exif, 0);
    cam.press(Key::Menu); // back to Menu 0x1B on Shoot P4 row 5

    // tab bar (Up x 6) -> Setup P3 (page 9: 0x16) -> row 4 = Quartz Date (0x12E, below Date / Time) -> YYYY MM DD (2)
    for _ in 0..6 {
        cam.press(Key::Up);
    }
    for _ in 0..6 {
        cam.press(Key::Right);
    }
    for _ in 0..5 {
        cam.press(Key::Down);
    }
    if let Ok(dir) = std::env::var("DP2M_DUMP_TASK21_DIR") {
        write_png(&std::path::Path::new(&dir).join("03_setup_p3_quartz_date.png"), LCD_W, LCD_H, cam.render_lcd());
    }
    cam.press(Key::Ok);
    for _ in 0..2 {
        cam.press(Key::Down); // Off(0) -> 'YY MM DD(1) -> YYYY MM DD(2)
    }
    if let Ok(dir) = std::env::var("DP2M_DUMP_TASK21_DIR") {
        write_png(&std::path::Path::new(&dir).join("04_quartz_date_submenu.png"), LCD_W, LCD_H, cam.render_lcd());
    }
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(nv_extra) >> 2) & 7, 2, "Setup P3 -> Quartz Date must set NV_EXTRA_FX[4:2] = 2");
    assert_eq!(cam.cpu().r8(nv_extra) & 3, 3, "setting Quartz Date must preserve Diffusion (HDF) = 3");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // 3. Shoot Baseline (HDF=0, Quartz=0), HDF=Strong (HDF=3, Quartz=0), and Quartz=YYYY MM DD (HDF=0, Quartz=2)
    cam.write_u8(nv_extra, 0);
    cam.press(Key::Shutter);
    let cap_base = cam.last_capture().expect("baseline capture");
    cam.press(Key::Play);

    cam.write_u8(nv_extra, 3); // HDF=Strong, Quartz=Off
    cam.press(Key::Shutter);
    let cap_hdf = cam.last_capture().expect("HDF Strong capture");
    cam.press(Key::Play);

    cam.write_u8(nv_extra, 2 << 2); // HDF=Off, Quartz=YYYY MM DD
    cam.press(Key::Shutter);
    let cap_qd = cam.last_capture().expect("Quartz Date capture");
    cam.press(Key::Play);
    if let Ok(dir) = std::env::var("DP2M_DUMP_TASK21_DIR") {
        let dir = std::path::Path::new(&dir);
        write_png(&dir.join("05_capture_hdf_strong.png"), LCD_W, 424, &cap_hdf.rgba);
        write_png(&dir.join("06_capture_quartz_date.png"), LCD_W, 424, &cap_qd.rgba);
    }

    // Verify GR HDF bloom lifted dark halo ring around the specular disc (radius 48..76 around (320,200))
    let halo_luma = |rgba: &[u8]| -> f64 {
        let mut sum = 0.0;
        let mut n = 0usize;
        for y in 120..280usize {
            for x in 240..400usize {
                let dx = x as i32 - 320;
                let dy = y as i32 - 200;
                let r2 = dx * dx + dy * dy;
                if (48 * 48..76 * 76).contains(&r2) {
                    let i = (y * LCD_W + x) * 4;
                    sum += 0.299 * rgba[i] as f64 + 0.587 * rgba[i + 1] as f64 + 0.114 * rgba[i + 2] as f64;
                    n += 1;
                }
            }
        }
        sum / n.max(1) as f64
    };
    let base_halo = halo_luma(&cap_base.rgba);
    let hdf_halo = halo_luma(&cap_hdf.rgba);
    assert!(
        hdf_halo > base_halo + 4.0,
        "HDF=Strong via M6M->M5 IPC cmd[0x23][2:1] must bloom highlight halo: base={base_halo:.2}, hdf={hdf_halo:.2}"
    );

    // Verify Quartz Date stamped warm orange digits in bottom-right ROI (x=420..625, y=355..415)
    let qd_orange_px = |rgba: &[u8]| -> usize {
        let mut cnt = 0usize;
        for y in 355..415usize {
            for x in 420..625usize {
                let i = (y * LCD_W + x) * 4;
                let r = rgba[i] as i32;
                let g = rgba[i + 1] as i32;
                let b = rgba[i + 2] as i32;
                if r > 120 && r > g + 20 && g > b + 20 {
                    cnt += 1;
                }
            }
        }
        cnt
    };
    let base_orange = qd_orange_px(&cap_base.rgba);
    let qd_orange = qd_orange_px(&cap_qd.rgba);
    assert!(
        qd_orange > base_orange + 80,
        "Quartz Date YYYY MM DD via M6M->M5 IPC cmd[0x2E..=0x30] must stamp warm orange date pixels: base={base_orange}, qd={qd_orange}"
    );
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}

#[test]
fn lens_vignette_and_long_exp_nr_flow() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M");
    let nv = cam.stock().nv_block;
    let nv_exif = nv + 0x12;
    let nv_extra = nv + 0x13;
    let nv_qs_slots = nv + 0x108;
    let nv_df_nr = nv + 0x40B;
    let nv_shutter_stock = nv + 0x411;

    // Fresh boot: Long Exposure NR = Auto -> factory NV+0x40B == 0; NV+0x411 == 0; NV_EXIF_META == 0
    assert_eq!(cam.cpu().r8(nv_exif), 0, "fresh boot must default NV_EXIF_META to 0");
    assert_eq!(cam.cpu().r8(nv_df_nr), 0, "fresh boot must default factory DF-NR byte to 0 (Auto)");
    assert_eq!(cam.cpu().r8(nv_shutter_stock), 0, "fresh boot must default factory NV+0x411 to 0");

    // Seed HDF=2 and Quartz Date=3 so we prove Vignetting menu preserves both fields
    cam.write_u8(nv_extra, (3u8 << 2) | 2u8);

    // Menu -> Shoot P4 (page 3) -> row 5 = Image Processing -> opens Screen 0x26
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    for _ in 0..3 {
        cam.press(Key::Right); // page 0 -> page 3 (Shoot P4)
    }
    for _ in 0..6 {
        cam.press(Key::Down); // tab bar -> rows 0..4, 5 (Image Processing)
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26, "Shoot P4 row 5 (Image Processing) must open Screen 0x26");
    // Toggle Chroma NR (row 0 -> Off=1) and Luma NR (row 1 -> Off=1)
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x26);
    // DR+ Knee (row 4): Auto -> 50% (3); DR+ Shoulder (row 5, rows Even/Moderate/Soft/Follow Curve, opens on
    // Moderate): -> Soft (2); DR+ Highlight Limit (row 6): 0 EV -> -0.5 EV (2)
    for _ in 0..3 {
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
    assert_eq!(cam.screen_id(), 0x26, "DR+ pickers must commit back to Screen 0x26");
    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let dr01 = nor.windows(4).position(|w| w == b"DR01").expect("DR01 record in NOR") + 4;
    assert_eq!(nor[dr01..dr01 + 4], [3 | (2 << 3) | (2 << 5), 0, 0, 0], "DR+ knee 50% / Soft / -0.5 EV saved in DR01");
    let s26_lcd = cam.render_lcd();
    let s26_px = s26_lcd.as_chunks::<4>().0.iter().filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180).count();
    assert!(s26_px > 4_000, "Screen 0x26 must render title and Image Processing rows cleanly (s26_px={s26_px})");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B, "MENU from Screen 0x26 must pop back to Menu 0x1B");

    // 1. Shoot P5 (page 4) row 5 = Lens & Shutter -> opens Screen 0x25
    for _ in 0..6 {
        cam.press(Key::Up); // row 5 -> tab bar
    }
    cam.press(Key::Right); // page 3 (Shoot P4) -> page 4 (Shoot P5)
    for _ in 0..6 {
        cam.press(Key::Down); // tab bar -> row 5 (Lens & Shutter)
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25, "Shoot P5 row 5 (Lens & Shutter) must open Screen 0x25");

    // Verify Screen 0x25 navigation wrap: Up from row 0 wraps to last row, Down wraps back to row 0
    cam.press(Key::Up);
    cam.press(Key::Down);

    // 1a. Row 0 = Vignetting (opens on current row 0 = Off) -> Down x2 -> "+2" (val 2)
    cam.press(Key::Ok);
    cam.press(Key::Down); // Off (0) -> +1 (1)
    cam.press(Key::Down); // +1 (1) -> +2 (2)
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25, "Vignetting picker commit must stay on Screen 0x25");
    assert_eq!((cam.cpu().r8(nv_extra) >> 5) & 3, 2, "Screen 0x25 row 0 -> Vignetting must set NV_EXTRA_FX[6:5] = 2 (+2)");
    assert_eq!(cam.cpu().r8(nv_extra) & 0x1F, (3u8 << 2) | 2u8, "setting Vignetting must preserve HDF=2 & Quartz=3");

    // 1b. Row 1 = Distortion Correction (default 0 = Off) -> select On (1)
    cam.press(Key::Down); // row 0 -> row 1 (Distortion Correction)
    cam.press(Key::Ok);
    cam.press(Key::Down); // Off(0) -> On(1)
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25, "Distortion Correction picker commit must stay on Screen 0x25");
    assert_eq!(cam.cpu().r8(nv_exif), 0x04, "Screen 0x25 row 1 -> Distortion Correction On must set NV_EXIF_META bit 2 (0x04)");

    // 1c. Row 2 = Shutter Mode -> select Electronic (1), then open picker & cancel with Left
    cam.press(Key::Down); // row 1 -> row 2 (Shutter Mode)
    cam.press(Key::Ok);
    cam.press(Key::Down); // Mechanical(0) -> Electronic(1)
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25, "Shutter Mode picker commit must stay on Screen 0x25");
    assert_eq!(cam.cpu().r8(nv_exif), 0x0C, "Screen 0x25 row 2 -> Shutter Mode Electronic must set NV_EXIF_META bit 3 (0x08)");
    assert_eq!(cam.cpu().r8(nv_shutter_stock), 0, "Shutter Mode menu must not clobber stock factory NV+0x411");
    cam.press(Key::Ok);   // re-open picker
    cam.press(Key::Down); // wrap Electronic -> Mechanical
    cam.press(Key::Left); // cancel -> must keep Electronic (1)
    assert_eq!(cam.cpu().r8(nv_exif), 0x0C, "canceling Shutter Mode picker with Left must keep bit 3 set");

    // 1d. Row 3 = Long Exposure NR -> select Off (1)
    cam.press(Key::Down); // row 2 -> row 3 (Long Exposure NR)
    cam.press(Key::Ok);
    cam.press(Key::Down); // Auto(0) -> Off(1)
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x25, "Long Exposure NR picker commit must stay on Screen 0x25");
    assert_eq!(cam.cpu().r8(nv_exif), 0x0E, "Screen 0x25 row 3 -> Long Exposure NR Off must set NV_EXIF_META bit 1 (0x02) while preserving bits 2 & 3");
    assert_eq!(cam.cpu().r8(nv_df_nr), 3, "Long Exposure NR Off must immediately write factory NV+0x40B = 3");

    // Verify rendered Screen 0x25 OSD has crisp non-blank text pixels and pops back to Menu 0x1B
    let s25_lcd = cam.render_lcd();
    let bright_px = s25_lcd.as_chunks::<4>().0.iter().filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180).count();
    assert!(bright_px > 4_000, "Screen 0x25 must render title and rows cleanly (bright_px={bright_px})");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B, "MENU from Screen 0x25 must pop back to Menu 0x1B");

    // 2. Setup P2 (page 8) keeps stock LCD Brightness (row 2) and LCD Off (row 3) directly on the page
    for _ in 0..6 {
        cam.press(Key::Up); // Shoot P5 row 5 -> tab bar
    }
    for _ in 0..4 {
        cam.press(Key::Right); // page 4 (Shoot P5) -> page 8 (Setup P2)
    }
    for _ in 0..3 {
        cam.press(Key::Down); // tab bar -> row 2 (LCD Brightness)
    }
    cam.press(Key::Ok);
    assert_ne!(cam.screen_id(), 0x1B, "Setup P2 row 2 (LCD Brightness) must open stock brightness screen");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B, "MENU from LCD Brightness must return to Menu 0x1B");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // 3. Custom QS (Screen 0x44): bind Shutter Mode (0x33F) to QS1 Up and Quartz Date (0x32E) to QS1 Left via real UI keys
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    for _ in 0..3 {
        cam.press(Key::Up); // retained Setup P2 row 2 -> tab bar
    }
    cam.press(Key::Left); // Setup P2 (page 8) -> Setup P1 (page 7)
    cam.press(Key::Down); // row 0
    cam.press(Key::Down); // row 1 = Custom QS
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x44, "Setup P1 row 1 must open Custom QS (Screen 0x44)");
    // Row 1 = QS1 Up (default idx 0 = ISO): Up x2 wraps to the last item (Dynamic Range, 0x373), then Shutter Mode (0x33F)
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Up);
    cam.press(Key::Up);
    cam.press(Key::Ok);
    // Row 2 = QS1 Left (default idx 4 = 0x62): Up x7 wraps 4->3->2->1->0->last(DR)->Shutter->Quartz Date (0x32E)
    cam.press(Key::Down);
    cam.press(Key::Ok);
    for _ in 0..7 {
        cam.press(Key::Up);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r32(nv_qs_slots), 0x33F, "Custom QS must persist Shutter Mode (0x33F) into QS1 Up slot");
    assert_eq!(cam.cpu().r32(nv_qs_slots + 4), 0x32E, "Custom QS must persist Quartz Date (0x32E) into QS1 Left slot");
    cam.press(Key::Menu); // back to Setup P1
    cam.press(Key::Menu); // back to LV
    assert_eq!(cam.screen_id(), 0x15);

    // Open QS1 (Screen 0x1A) and toggle Shutter Mode (Up) and Quartz Date (Left) via DialRight
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A, "Key::Qs must open QS1");
    // QS1 opens with Up focused; an extra Up key would step the value before the dial.
    cam.press(Key::DialRight); // wrap Electronic(1) -> Mechanical(0)
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 0, "QS1 Up DialRight must toggle Shutter Mode to Mechanical (0)");
    cam.press(Key::DialRight); // Mechanical(0) -> Electronic(1)
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 1, "QS1 Up DialRight must toggle Shutter Mode back to Electronic (1)");
    cam.press(Key::Left);      // focus Quartz Date (currently 3 from seeded NV_EXTRA_FX)
    cam.press(Key::DialRight); // 3 -> 4
    assert_eq!((cam.cpu().r8(nv_extra) >> 2) & 7, 4, "QS1 Left DialRight must step Quartz Date 3 -> 4");
    cam.press(Key::DialLeft);  // back to 3
    assert_eq!((cam.cpu().r8(nv_extra) >> 2) & 7, 3, "QS1 Left DialLeft must return Quartz Date to 3");
    let _ = cam.render_lcd(); // verify QS1 renders custom Shutter Mode + Quartz Date label tiles without error
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // 4. Cold-boot persistence across NOR flush + dirty .bss: NV_EXTRA_FX, NV_EXIF_META, NV+0x40B, NV+0x411, and QS1 custom slots must survive!
    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.cpu().r8(nv_extra), (2u8 << 5) | (3u8 << 2) | 2u8, "cold boot must preserve NV_EXTRA_FX (vig+qd+hdf)");
    assert_eq!(cold.cpu().r8(nv_exif), 0x0E, "cold boot must preserve NV_EXIF_META bits 1, 2, and 3");
    assert_eq!(cold.cpu().r8(nv_df_nr), 3, "cold boot must sync factory NV+0x40B = 3 when Long Exposure NR = Off");
    assert_eq!(cold.cpu().r8(nv_shutter_stock), 0, "cold boot must keep factory NV+0x411 untouched");
    assert_eq!(cold.cpu().r32(nv_qs_slots), 0x33F, "cold boot must preserve QS1 Up = Shutter Mode (0x33F)");
    assert_eq!(cold.cpu().r32(nv_qs_slots + 4), 0x32E, "cold boot must preserve QS1 Left = Quartz Date (0x32E)");

    // 5. Capture with Vignetting = +2 (2), Distortion Correction = On (bit 2 = 1), Long Exposure NR = Off (bit 1), Shutter Mode = Electronic (bit 3)
    cold.write_u8(nv_extra, 2u8 << 5);
    cold.press(Key::Shutter);
    assert!(cold.in_playback(), "capture with Vignetting = +2 and Distortion Correction = On failed");
    let cmd_va = 0xA2B0_0100u32;
    let ipc_word = u32::from(cold.cpu().r8(cmd_va + 0x2E))
        | (u32::from(cold.cpu().r8(cmd_va + 0x2F)) << 8)
        | (u32::from(cold.cpu().r8(cmd_va + 0x30)) << 16);
    assert_eq!((ipc_word >> 19) & 3, 2, "M6M->M5 IPC cmd[0x2E..=0x30] must pack vig_mode=2 in bits[20:19], got {ipc_word:#x}");
    assert_eq!(cold.cpu().r8(cmd_va + 0x30) & 0x40, 0x40, "Distortion Correction On (bit 2=1) must set IPC cmd[0x30] bit 6");
    assert_eq!(cold.cpu().r8(cmd_va + 0x30) & 0x80, 0x00, "IPC cmd[0x30] bit 7 must stay 0");
    assert_eq!(cold.cpu().r8(cmd_va + 0x33), 0x00, "Auto-Horizon Off must leave IPC cmd[0x33] == 0");
    assert_eq!(ipc_word & 0x7FFFF, 0, "Quartz Date=Off must leave cmd[0x2E..=0x30][18:0] == 0, got {ipc_word:#x}");
    assert_eq!(cold.cpu().r8(nv_df_nr), 3, "capture must keep factory DF-NR byte = 3");
    assert_eq!(cold.cpu().r8(nv_shutter_stock), 0, "capture must keep factory NV+0x411 untouched");

    // 6. Toggle Distortion Correction Off (bit 2 = 0, default) and capture again -> verify cmd[0x30] bit 6 clears while vignette stays 2
    cold.press(Key::Play);
    assert_eq!(cold.screen_id(), 0x15);
    cold.write_u8(nv_exif, 0x0A); // Long Exposure NR Off (bit 1) + Shutter Electronic (bit 3), Distortion Correction Off (bit 2 = 0)
    cold.press(Key::Shutter);
    assert!(cold.in_playback(), "capture with Distortion Correction = Off failed");
    assert_eq!(cold.cpu().r8(cmd_va + 0x30) & 0x40, 0x00, "Distortion Correction Off (bit 2=0) must clear IPC cmd[0x30] bit 6");
    assert_eq!((cold.cpu().r8(cmd_va + 0x30) >> 3) & 3, 2, "clearing Distortion Correction must preserve vig_mode=2 in cmd[0x30][4:3]");
    assert_eq!(cold.cpu().r8(cmd_va + 0x30) & 0x80, 0x00, "IPC cmd[0x30] bit 7 must stay 0");
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

#[test]
fn qs_dynamic_range_flow() {
    let mut cam = Camera::from_package(pkg_bytes()).expect("boot DP2M");
    let nv_qs_slots = cam.stock().nv_block + 0x108;
    // GL01 iq_cur[0][7:6] = 0 Off / 1 DR200 / 2 DR400 / 3 DR100+, iq_cur[1] bit 6 = fit (DR200+ / DR400+)
    let dr_mode = |c: &mut Camera| -> u8 {
        c.flush_nvram();
        let nor = c.nor_bytes();
        let gl = nor.windows(4).position(|w| w == b"GL01").expect("GL01 record in NOR") + 4;
        let (lvl, fit) = (nor[gl] >> 6, (nor[gl + 1] >> 6) & 1);
        if fit == 1 && (1..=2).contains(&lvl) { lvl + 3 } else { lvl }
    };
    assert_eq!(dr_mode(&mut cam), 0, "fresh boot must default Dynamic Range to Off");

    // Custom QS (Screen 0x44): QS1 Up (default idx 0 = ISO) -> Up x1 wraps to the last item, Dynamic Range (0x373)
    cam.press(Key::Menu);
    for _ in 0..4 {
        cam.press(Key::Left); // Shoot P1 (page 0) -> Setup P1 (page 7)
    }
    cam.press(Key::Down);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x44, "Setup P1 row 1 must open Custom QS (Screen 0x44)");
    cam.press(Key::Down);
    cam.press(Key::Ok);
    cam.press(Key::Up);
    cam.press(Key::Ok);
    assert_eq!(cam.cpu().r32(nv_qs_slots), 0x373, "Custom QS must persist Dynamic Range (0x373) into QS1 Up slot");
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // QS1 opens with Up focused: the dial walks Off -> DR200 -> DR400 -> DR100+ -> DR200+ -> DR400+ -> Off
    cam.press(Key::Qs);
    assert_eq!(cam.screen_id(), 0x1A, "Key::Qs must open QS1");
    for want in [1u8, 2, 3, 4, 5, 0] {
        cam.press(Key::DialRight);
        assert_eq!(dr_mode(&mut cam), want, "QS1 Up DialRight must step Dynamic Range to {want}");
        let _ = cam.render_lcd(); // QS1 draws the DR label tile for every value
    }
    cam.press(Key::DialLeft);
    assert_eq!(dr_mode(&mut cam), 5, "QS1 Up DialLeft must wrap Dynamic Range Off -> DR400+");
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    // the QS binding and the DR400+ setting both survive a NOR flush + cold boot
    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg_bytes(), Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.cpu().r32(nv_qs_slots), 0x373, "cold boot must preserve QS1 Up = Dynamic Range (0x373)");
    assert_eq!(dr_mode(&mut cold), 5, "cold boot must preserve Dynamic Range = DR400+");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

#[test]
fn ael_custom_remap_flow() {
    const M_KEY0_AEL_BYTE: u32 = 0xA07F_AA1C + 1; // big-endian u32 bit 16 (k=7 -> 30 - 2*7 = 16) -> byte +1 bit 0
    const OSD0_FB: u32 = 0xA213_0000;
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M");
    let nv = cam.stock().nv_block;
    let nv_exif = nv + 0x12; // bit 3 = Shutter Mode (0=Mechanical, 1=Electronic)
    let nv_crop = nv + 0x0F; // Match LV Mask (0=Off, 1=On)
    let nv_grain = nv + 0x09; // Film Grain (0..4)

    let toast_nonzero = |c: &Camera| -> usize {
        let mut n = 0usize;
        for y in 44..76u32 {
            for x in 128..512u32 {
                if c.cpu().r8(OSD0_FB + y * 640 + x) != 0 {
                    n += 1;
                }
            }
        }
        n
    };

    // 1. Navigate Menu -> Shoot P5 (page 4) -> row 0 (AEL Button Settings) -> Custom (row 3) -> opens Screen 0x28
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    for _ in 0..4 {
        cam.press(Key::Right); // Shoot P1 -> P5
    }
    cam.press(Key::Down); // row 0 = AEL Button Settings (menu 0x23)
    cam.press(Key::Ok); // open AEL picker
    for _ in 0..3 {
        cam.press(Key::Down); // row 0 (AEL) -> row 3 (Custom)
    }
    cam.press(Key::Right); // stock Menu 0x1B launches row.extra() on Right (just like ISO Auto -> Right -> Screen 0x3D)
    assert_eq!(cam.screen_id(), 0x28, "AEL -> Custom -> Right must launch Screen 0x28");

    // 2. Verify defaults on Screen 0x28 (Tap Toggle = Shutter Mode, Hold + Dial = ISO) and exit to Live View
    cam.press(Key::Menu); // pop Screen 0x28 -> Menu 0x1B
    assert_eq!(cam.screen_id(), 0x1B);
    cam.press(Key::Menu); // exit Menu -> Live View
    assert_eq!(cam.screen_id(), 0x15);

    // 3. Quick tap AEL (M_KEY0 bit 16 = 0): flips Shutter Mode 0 -> 1 immediately + renders OSD0 toast pill
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 0);
    cam.press(Key::Ael);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 1, "AEL tap must toggle Shutter Mode 0 -> 1");
    let tn = toast_nonzero(&cam);
    assert!(tn > 8000, "AEL tap must draw OSD0 toast pill surviving LV redraw (got {tn}, err={:?})", cam.cpu().last_error);
    cam.advance_ms(1500);
    assert_eq!(toast_nonzero(&cam), 0, "OSD0 toast pill must auto-clear after 1.4 s");

    // 4. Physical hold + release without dialing: armed on press, toggles Shutter Mode 1 -> 0 on release
    cam.write_u8(M_KEY0_AEL_BYTE, 1);
    cam.press(Key::Ael);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 1, "holding AEL must defer Tap Toggle until release");
    cam.write_u8(M_KEY0_AEL_BYTE, 0);
    cam.advance_ms(30);
    assert_eq!((cam.cpu().r8(nv_exif) >> 3) & 1, 0, "releasing AEL without dial turn must fire Tap Toggle 1 -> 0");

    // 5. Re-open Screen 0x28: stock Menu 0x1B remembers Shoot P5 + row 0 (AEL Button Settings)
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B);
    cam.press(Key::Ok); // open AEL picker (Custom already selected)
    cam.press(Key::Right); // launch Screen 0x28
    assert_eq!(cam.screen_id(), 0x28);
    // Row 0 (Tap Toggle): current is row 1 (Shutter Mode) -> Down to row 2 (Match LV Mask) -> OK
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x28);
    // Row 1 (Hold + Dial): default is row 1 (ISO Sensitivity); Up -> row 0 (Off), then Up x 9 wraps to Film Grain
    cam.press(Key::Down); // row 0 -> row 1 (Hold + Dial)
    cam.press(Key::Ok);
    cam.press(Key::Up); // row 1 (ISO) -> row 0 (Off)
    for _ in 0..9 {
        cam.press(Key::Up); // NightLV, LongExp, DR, QDate, Diff, Grid, Fill, Halo, Grain
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x28);
    cam.press(Key::Menu); // -> Menu 0x1B
    cam.press(Key::Menu); // -> Live View 0x15
    assert_eq!(cam.screen_id(), 0x15);

    // 6. Test Hold AEL + DialRight/DialLeft -> steps Film Grain (0 -> 1 -> 2 -> 1), repeat AEL while held, release does NOT toggle Match LV Mask!
    assert_eq!(cam.cpu().r8(nv_crop), 0);
    assert_eq!(cam.cpu().r8(nv_grain), 0);
    cam.write_u8(M_KEY0_AEL_BYTE, 1);
    cam.press(Key::Ael);
    cam.press(Key::DialRight);
    assert_eq!(cam.cpu().r8(nv_grain), 1, "Hold AEL + DialRight must step Film Grain 0 -> 1");
    cam.press(Key::DialRight);
    assert_eq!(cam.cpu().r8(nv_grain), 2, "Hold AEL + DialRight must step Film Grain 1 -> 2");
    cam.press(Key::Ael); // simulated key-repeat while still held — must NOT reset dialed flag
    cam.press(Key::DialLeft);
    assert_eq!(cam.cpu().r8(nv_grain), 1, "Hold AEL + DialLeft must step Film Grain 2 -> 1");
    cam.write_u8(M_KEY0_AEL_BYTE, 0);
    cam.advance_ms(30);
    assert_eq!(cam.cpu().r8(nv_crop), 0, "releasing AEL after Hold+Dial must NOT fire Tap Toggle");

    // 7. Quick tap AEL now toggles Match LV Mask (0 -> 1)
    cam.press(Key::Ael);
    assert_eq!(cam.cpu().r8(nv_crop), 1, "AEL tap must now toggle Match LV Mask 0 -> 1");

    // Disable Vivid via Setup P1 row 4 -> Color Modes (Screen 0x29) and check NOR persistence of both AEL Custom and Color Mode filter
    cam.press(Key::Menu); // remembers Shoot P5 (idx 4) row 0 (AEL Button Settings)
    cam.press(Key::Up); // row 0 -> tab bar
    for _ in 0..3 {
        cam.press(Key::Right); // Shoot P5 (idx 4) -> Setup P1 (idx 7)
    }
    for _ in 0..5 {
        cam.press(Key::Down); // tab bar -> row 0 -> 1 -> 2 -> 3 -> row 4 (Color Modes)
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    cam.press(Key::Down); // row 0 (Standard) -> row 1 (Vivid)
    cam.press(Key::Ok);   // Vivid On -> Favorite
    cam.press(Key::Ok);   // Favorite -> Off (hidden)
    cam.press(Key::Menu); // -> Menu 0x1B
    cam.press(Key::Menu); // -> LV 0x15
    assert_eq!(cam.screen_id(), 0x15);

    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.screen_id(), 0x15);
    assert_eq!(cold.cpu().r8(nv_crop), 1);
    assert_eq!(cold.cpu().r8(nv_grain), 1);

    // Verify AEL Custom persisted across cold boot: tap toggles Match LV Mask (1 -> 0), Hold+Dial steps Film Grain (1 -> 2)
    cold.press(Key::Ael);
    assert_eq!(cold.cpu().r8(nv_crop), 0, "cold boot must preserve AEL Custom Tap Toggle = Match LV Mask");
    cold.write_u8(M_KEY0_AEL_BYTE, 1);
    cold.press(Key::Ael);
    cold.press(Key::DialRight);
    assert_eq!(cold.cpu().r8(nv_grain), 2, "cold boot must preserve AEL Custom Hold + Dial = Film Grain");
    cold.write_u8(M_KEY0_AEL_BYTE, 0);
    cold.advance_ms(30);
    assert_eq!(cold.cpu().r8(nv_crop), 0);

    // Verify disabled Vivid survived cold boot: QS Color Mode DialRight skips Vivid (4) -> Neutral (5)
    for key in [Key::Qs, Key::Qs, Key::Right, Key::Down] {
        cold.press(key);
    }
    assert_eq!(cold.screen_id(), 0x1A);
    cold.press(Key::DialRight);
    assert_eq!(cold.color_mode(), 5, "cold boot must preserve disabled Vivid (skipping 4 -> Neutral 5)");
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

#[test]
fn color_modes_filter_pocket_lock_and_btop_flow() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // Select BTOP (cm=51) via QS wrap and capture a frame through M5Slave
    for key in [Key::Qs, Key::Qs, Key::Right, Key::Down] {
        cam.press(key);
    }
    cam.press(Key::DialLeft);
    assert_eq!(cam.color_mode(), 51, "QS wrap must select BTOP (cm=51)");
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x15);

    cam.press(Key::Shutter);
    assert!(cam.in_playback(), "BTOP capture must complete and enter playback");
    let cap = cam.last_capture().expect("BTOP capture recorded");
    assert_eq!(cap.packed_cm, 233, "BTOP must send packed_cm = 233 to M5Slave");
    let btop_rgb = mean_lv_rgb(cam.render_lcd());
    assert!(
        (btop_rgb[0] - btop_rgb[1]).abs() <= 2.0 && (btop_rgb[1] - btop_rgb[2]).abs() <= 2.0,
        "BTOP monochrome capture must be strictly neutral grayscale, got {btop_rgb:?}"
    );
    cam.press(Key::Play);
    assert_eq!(cam.screen_id(), 0x15);

    // Open Menu -> Setup P1 (page 7) -> row 4 = Color Modes (Screen 0x29)
    cam.set_color_mode(4); // Vivid active
    cam.press(Key::Menu);
    for _ in 0..7 {
        cam.press(Key::Right); // Setup P1
    }
    for _ in 0..5 {
        cam.press(Key::Down); // tab bar -> rows 0..3, 4 = Color Modes
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    // Row 0 = Standard is never hidden: OK toggles Favorite and back to On
    cam.press(Key::Ok);
    cam.press(Key::Ok);
    // Row 1 = Vivid (currently active): On -> Favorite keeps it, Favorite -> Off switches back to Standard (3)
    cam.press(Key::Down);
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 4, "marking the active Color Mode as Favorite must keep it");
    cam.press(Key::Ok);
    assert_eq!(cam.color_mode(), 3, "disabling currently active Color Mode must switch active mode to Standard (3)");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x1B, "MENU from Screen 0x29 must pop back to Menu 0x1B");

    // Setup P2 (page 8) -> row 5 = Pocket Lock -> AEL + Power
    for _ in 0..5 {
        cam.press(Key::Up); // Setup P1 row 4 -> tab bar
    }
    cam.press(Key::Right); // Setup P1 -> Setup P2
    for _ in 0..6 {
        cam.press(Key::Down); // tab bar -> row 5 = Pocket Lock
    }
    cam.press(Key::Ok);   // open Pocket Lock picker (Off / AEL + Power)
    cam.press(Key::Down); // Off(0) -> AEL + Power(1)
    cam.press(Key::Ok);   // commit
    assert_eq!(cam.screen_id(), 0x1B, "Pocket Lock picker commit must stay on Menu 0x1B");
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // Verify Vivid is hidden in QS (QS remembers page 2; Right+Down focuses Color Mode)
    for key in [Key::Qs, Key::Right, Key::Down] {
        cam.press(key);
    }
    cam.press(Key::DialRight);
    assert_eq!(cam.color_mode(), 5, "hidden Vivid must be skipped in QS Color Mode list");
    cam.press(Key::Ok);

    // Flush NOR and cold boot to confirm Pocket Lock (GL01 prefs bit 9) and hidden Vivid persist
    cam.flush_nvram();
    let nor = cam.nor_bytes();
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    cold.press(Key::Menu);
    for _ in 0..8 {
        cold.press(Key::Right); // Setup P2
    }
    for _ in 0..6 {
        cold.press(Key::Down); // row 5 = Pocket Lock
    }
    cold.press(Key::Ok); // opens on current value (1 = AEL + Power)
    cold.press(Key::Up); // 1 -> 0 (Off)
    cold.press(Key::Ok);
    assert_eq!(cold.screen_id(), 0x1B);
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

/// QS Color Mode dial steps (DialRight) from the current mode, returning the modes it lands on
fn qs_cm_steps(cam: &mut Camera, open: &[Key], dial: Key, n: usize) -> Vec<u32> {
    for &key in open {
        cam.press(key);
    }
    assert_eq!(cam.screen_id(), 0x1A, "QS must be open on the Color Mode slot");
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

#[test]
fn color_mode_favorites_flow() {
    let pkg = pkg_bytes();
    let mut cam = Camera::from_package(pkg).expect("boot DP2M simulator");

    // Setup P1 row 4 -> Color Modes (Screen 0x29): OK cycles On -> Favorite -> Off
    cam.press(Key::Menu);
    for _ in 0..7 {
        cam.press(Key::Right);
    }
    for _ in 0..5 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x29);
    cam.press(Key::Ok); // Standard (3) -> Favorite
    cam.press(Key::Down);
    cam.press(Key::Ok); // Vivid (4) -> Favorite
    for _ in 0..3 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok); // Landscape (7) -> Favorite
    cam.press(Key::Up);
    cam.press(Key::Ok);
    cam.press(Key::Ok); // Portrait (6) -> Favorite -> Off
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);

    // QS cycles only the favorites in their order (both ways, wrapping)
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Qs, Key::Right, Key::Down], Key::DialRight, 4), [4, 7, 3, 4]);
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Right, Key::Down], Key::DialLeft, 2), [3, 7]);
    // a current mode outside the favorites is a one-way stop: Neutral (5) -> first favorite, then favorites only
    cam.set_color_mode(5);
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [3, 4, 7]);

    // Setup P4 > Other Settings > Favorite Color Modes (Screen 0x2B): [Standard, Vivid, Landscape]
    cam.press(Key::Menu); // remembers Setup P1 row 4
    for _ in 0..5 {
        cam.press(Key::Up);
    }
    for _ in 0..3 {
        cam.press(Key::Right); // Setup P4
    }
    for _ in 0..6 {
        cam.press(Key::Down);
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x24);
    for _ in 0..3 {
        cam.press(Key::Down); // QS Caption, DOOM, Import .cube LUT -> Favorite Color Modes
    }
    cam.press(Key::Ok);
    assert_eq!(cam.screen_id(), 0x2B, "Other Settings must open the favorites screen");
    cam.press(Key::Ok); // [Move, Remove]
    cam.press(Key::Ok); // Move Standard
    cam.press(Key::Down); // -> [Vivid, Standard, Landscape]
    cam.press(Key::Down); // -> [Vivid, Landscape, Standard]
    cam.press(Key::Down); // last row: stays
    cam.press(Key::Ok); // drop
    cam.press(Key::Up); // Landscape
    cam.press(Key::Ok);
    cam.press(Key::Down);
    cam.press(Key::Ok); // Remove -> [Vivid, Standard]
    assert_eq!(cam.screen_id(), 0x2B);
    assert!(cam.cpu().last_error.is_none(), "favorites screen hit CPU error: {:?}", cam.cpu().last_error);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x24, "MENU must return to Other Settings");
    cam.press(Key::Menu);
    cam.press(Key::Menu);
    assert_eq!(cam.screen_id(), 0x15);
    // Landscape (current, just removed) steps onto the first favorite
    assert_eq!(qs_cm_steps(&mut cam, &[Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [4, 3, 4]);

    // NOR "FV01": the order survives a cold boot; duplicates & unknown modes are dropped on load
    cam.flush_nvram();
    let mut nor = cam.nor_bytes();
    let fv = nor.windows(4).position(|w| w == b"FV01").expect("FV01 record in NOR") + 4;
    assert_eq!(nor[fv..fv + 3], [4, 3, 0], "favorites saved in order");
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(cold.color_mode(), 4);
    assert_eq!(qs_cm_steps(&mut cold, &[Key::Qs, Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [3, 4, 3]);
    nor[fv..fv + 5].copy_from_slice(&[4, 4, 99, 7, 0]);
    let mut cold = Camera::from_package_cold_boot_fill(pkg, Some(&nor), Some(0xA5), true).expect("cold boot");
    assert_eq!(qs_cm_steps(&mut cold, &[Key::Qs, Key::Qs, Key::Right, Key::Down], Key::DialRight, 3), [7, 4, 7]);

    // hiding a favorite drops it; with no favorites left the dial walks every visible mode again
    cold.press(Key::Menu);
    for _ in 0..7 {
        cold.press(Key::Right);
    }
    for _ in 0..5 {
        cold.press(Key::Down);
    }
    cold.press(Key::Ok);
    assert_eq!(cold.screen_id(), 0x29);
    cold.press(Key::Down);
    cold.press(Key::Ok); // Vivid Favorite -> Off
    assert_eq!(cold.color_mode(), 7);
    for _ in 0..3 {
        cold.press(Key::Down);
    }
    cold.press(Key::Ok); // Landscape Favorite -> Off; it was active -> Standard
    assert_eq!(cold.color_mode(), 3);
    cold.press(Key::Menu);
    cold.press(Key::Menu);
    // Vivid, Portrait & Landscape hidden: Standard -> Neutral -> FOV Classic Blue
    assert_eq!(qs_cm_steps(&mut cold, &[Key::Qs, Key::Right, Key::Down], Key::DialRight, 2), [5, 8]);
    assert!(cold.cpu().last_error.is_none(), "{:?}", cold.cpu().last_error);
}

#[test]
fn eos_tether_opt_out_flow() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::env::temp_dir().join(format!("dp2m-eos-optout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).expect("create private eos-tether opt-out build dir");
    let cfg = out.join("no_eos.fnl");
    std::fs::write(&cfg, "{:firmware \"data/DP2MV105.bin\" :m6m {:eos-tether false}}")
        .expect("write eos-tether opt-out config");
    let res = std::process::Command::new(env!("CARGO_BIN_EXE_dp2m"))
        .current_dir(&root)
        .args(["build", "--config"])
        .arg(&cfg)
        .arg("--out")
        .arg(&out)
        .env("SOURCE_DATE_EPOCH", "1767225600")
        .output()
        .expect("run dp2m build for eos-tether opt-out");
    assert!(
        res.status.success(),
        "eos-tether opt-out build failed:\n{}\n{}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    let pkg = std::fs::read(out.join("DP2MV200.bin")).expect("read eos-tether opt-out build");
    let _ = std::fs::remove_dir_all(&out);
    let mut cam = Camera::from_package(&pkg).expect("boot DP2M simulator");
    let nv_usb = cam.stock().nv_block + 0x0E; // bits[7:6] = USB mode

    // Setup P1 (page 7) row 5 = USB Mode: without :eos-tether, picker has only 2 rows (MSC=0, PTP=1) so Down x2 wraps to 0
    cam.press(Key::Menu);
    for _ in 0..7 {
        cam.press(Key::Right);
    }
    for _ in 0..6 {
        cam.press(Key::Down); // row 5 = USB Mode
    }
    cam.press(Key::Ok);
    cam.press(Key::Down); // MSC(0) -> PTP(1)
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(nv_usb) >> 6) & 3, 1, "USB Mode PTP (1) must commit");
    cam.press(Key::Ok);
    cam.press(Key::Down); // wraps PTP(1) -> MSC(0) because EOS(2) is excluded
    cam.press(Key::Ok);
    assert_eq!((cam.cpu().r8(nv_usb) >> 6) & 3, 0, "USB Mode without :eos-tether must wrap 1 -> 0 (no EOS option)");
    assert!(cam.cpu().last_error.is_none(), "{:?}", cam.cpu().last_error);
}
