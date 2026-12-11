use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::image::CameraModel;
use crate::machine::{Machine, Nor, SCRATCH, STACK, outside};
use crate::stock;

use super::super::{Build, Report, menu_tables, read_rows_mach};
use super::{MENU_LENS_DIST, MENU_LENS_SHUTTER, MENU_SHUTTER_TYPE, menu_map, model_addrs, qs_slot_of};

pub(super) fn check_menus(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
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
    r.check(
        gmap.contains_key(&film_page),
        format!("Film page {film_page:#x} in the generated menu map"),
    );
    let names: HashMap<u32, &str> = b.syms.iter().map(|(n, s)| (s.va(), n.as_str())).collect();
    for (&mid, &rows) in &gmap {
        let label = names
            .get(&rows)
            .map_or_else(|| format!("{rows:#x}"), |s| (*s).to_owned());
        r.eq(
            m.menu_table(mid)?,
            rows,
            format!("Get_Menu_Table({mid:#x}) -> {label}"),
        );
    }
    for (name, rows) in &b.catalog.menus {
        // RAM tables from menus_unpack must match the readable rows in catalog.c
        let got: Vec<[u32; 8]> = read_rows_mach(&m, b.sym(name), 128)
            .into_iter()
            .map(|x| x.w)
            .collect();
        let exp: Vec<[u32; 8]> = rows
            .iter()
            .map(|row| ::core::array::from_fn(|k| b.value(&row[k])))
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
    r.check(
        subs_ok,
        format!("Film page submenus resolve [{}]", subs.join(", ")),
    );

    let mut exp_pages = vec![0x0Eu16, 0x0F, film_page as u16];
    exp_pages.extend(0x10u16..0x18);
    let rd_pages = |raw: &[u8]| -> Vec<u16> {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c))
            .collect()
    };
    r.eq(
        rd_pages(b.img.rd(s.page_template, 22)),
        exp_pages.clone(),
        "menu page template (state + 0x14) = 11 pages",
    );
    r.eq(
        rd_pages(b.img.rd(s.page_list, 22)),
        exp_pages.clone(),
        "menu live page list (state + 0x3C) = 11 pages",
    );
    m.wr(s.page_list, &[0u8; 22]);
    m.call(s.page_reset, &[])?;
    r.eq(
        rd_pages(&m.rd(s.page_list, 22)),
        exp_pages.clone(),
        "menu page list after the entry reset",
    );

    let pg = b.sym("page_group");
    let pg_sites = s.page_group_sites;
    r.check(
        pg_sites.iter().all(|&s| b.img.bl_target(s) == Some(pg)),
        "all 6 menu page_group call sites hooked",
    );
    let mut pg_got = Vec::new();
    for p in 0..11u32 {
        pg_got.push(m.call(pg, &[p])?);
    }
    r.eq(
        pg_got,
        vec![0, 0, 0, 0, 0, 1, 1, 2, 2, 2, 2],
        "page_group(0..10) -> shoot 0..4, playback 5..6, setup 7..10",
    );

    let tab_geom = [
        b.img.u16(s.menu_step_sites[0]),
        b.img.u16(s.menu_step_sites[1]),
        b.img.u16(s.menu_step_sites[2]),
        b.img.u16(s.menu_step_sites[3]),
        b.img.u16(s.menu_step_sites[4]),
        b.img.u16(s.menu_step_sites[5]),
        b.img.u16(s.tab_geom_base),
        b.img.u16(s.tab_geom_base + 4),
        b.img.u16(s.tab_geom_base + 0x10),
        b.img.u16(s.tab_geom_base + 0x14),
        b.img.u16(s.tab_geom_base + 0x18),
        b.img.u16(s.tab_geom_base + 0x1C),
        b.img.u16(s.tab_geom_base + 0x20),
        b.img.u16(s.tab_geom_base + 0x24),
    ];
    r.eq(
        tab_geom,
        [
            0x3034, 0x2D0B, 0x210A, 0x210A, 0x210A, 0x210A, 34, 48, 32, 260, 292, 104, 396, 208,
        ],
        "11-tab strip stride 52 px, wrap 10, and 5/2/4 group spans",
    );

    let mut pin_got = Vec::new();
    for (expo, pages) in [
        (8u8, &[0u16, 4, 5, 6, 7, 10][..]),
        (1, &[0, 2, 5, 6, 10][..]),
    ] {
        m.w8(s.nv_expo, expo);
        for &p in pages {
            m.w16(SCRATCH + 4, p);
            m.run_slice(
                s.pb_menu_slice.0,
                s.pb_menu_slice.1,
                1_000_000,
                STACK.1,
                &[(4, SCRATCH)],
            )?;
            pin_got.push(m.u16(SCRATCH + 4));
        }
    }
    r.eq(
        pin_got,
        vec![5, 5, 5, 6, 5, 5, 0, 2, 0, 0, 10],
        "playback pins menu to pages 5..6; shooting resets 5..6 -> 0",
    );
    m.load_nv_defaults();

    let qs_cnt = b.cat("DP2M_QS_COPY_COUNT");
    let qs_descs_va = b.sym("dp2m_qs_copies");
    let mut qs_mids = Vec::with_capacity(qs_cnt as usize);
    for k in 0..qs_cnt {
        qs_mids.push(b.img.u16(qs_descs_va + 4 * k) as u32);
    }
    for cls in 0..5u32 {
        let cm = b
            .catalog
            .films
            .iter()
            .find(|f| f.paper_cls == cls)
            .map_or(0, |f| f.cm);
        m.w8(s.nv_cm, cm as u8);
        r.eq(
            m.menu_table(paper)?,
            gmap[&(paper0 + cls)],
            format!("Get_Menu_Table({paper:#x}) for cm {cm} -> paper class {cls}"),
        );
        let q_got = m.menu_table(paper | qs)?;
        let q_exp = m.menu_table((paper0 + cls) | qs)?;
        r.check(
            q_got != 0 && q_got == q_exp,
            format!(
                "Get_Menu_Table({:#x}) for cm {cm} -> QS paper class {cls}",
                paper | qs
            ),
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
            } else if !((paper0 | qs)..=((paper0 + 4) | qs)).contains(&mid)
                && let Some(s) = l_txt
            {
                if let Some(&prev) = tile_seen.get(s)
                    && prev != mid
                {
                    tile_collisions.push((prev, mid, s.clone()));
                }
                tile_seen.insert(s.clone(), mid);
            }
        }
        r.eq(
            bad,
            vec![],
            format!("QS copy {mid:#x}: tile & strip label icons valid and unambiguous"),
        );
    }
    r.eq(
        tile_collisions,
        vec![],
        "QS tile labels are unique across non-paper QS menus",
    );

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
        Ok(read_rows_mach(m, t, 16)
            .into_iter()
            .map(crate::verify::MenuRow::id)
            .collect())
    };
    let shoot_p2_tbl = m.menu_table(0x0F)?;
    let shoot_p2_rows = read_rows_mach(&m, shoot_p2_tbl, 16);
    let shoot_p2_ids: Vec<u32> = shoot_p2_rows.iter().map(|r| r.id()).collect();
    r.check(
        shoot_p2_ids.first() == Some(&0x09)
            && shoot_p2_rows[0].extra() == (b.sym("cm_filter_screen_open") | 1)
            && shoot_p2_ids.len() == 6
            && !shoot_p2_ids.contains(&0x23),
        "Shoot P2 (0x0F) puts Color Mode (0x09 -> integrated Screen 0x29) at row 0 with 6 rows",
    );
    let shoot_p4_tbl = m.menu_table(0x10)?;
    let shoot_p4_rows = read_rows_mach(&m, shoot_p4_tbl, 16);
    let shoot_p4_ids: Vec<u32> = shoot_p4_rows.iter().map(|r| r.id()).collect();
    r.check(
        shoot_p4_ids.len() == 6
            && shoot_p4_ids[2] == 0x116
            && shoot_p4_rows[2].sid() == 399
            && shoot_p4_rows[2].extra() == (b.sym("overlay_screen_open") | 1)
            && shoot_p4_ids[3] == stock::MENU_SAVED_CROP,
        "Shoot P4 (0x10) has 5 stock rows + Match LV Mask directly under Grid Segment Display (0x23)",
    );
    let shoot_p5_tbl = m.menu_table(0x11)?;
    let shoot_p5_rows = read_rows_mach(&m, shoot_p5_tbl, 16);
    let shoot_p5_ids: Vec<u32> = shoot_p5_rows.iter().map(|r| r.id()).collect();
    let focus_tbl = m.menu_table(stock::MENU_FOCUSING)?;
    let focus_rows = read_rows_mach(&m, focus_tbl, 16);
    r.check(
        shoot_p5_ids.len() == 6
            && shoot_p5_ids.first() == Some(&0x23)
            && shoot_p5_rows.iter().any(|row| row.sid() == 355)
            && !shoot_p5_rows.iter().any(|row| row.sid() == 354)
            && shoot_p5_ids[5] == 0x115
            && shoot_p5_rows[5].extra() == (b.sym("focus_screen_open") | 1)
            && focus_rows.first().map(|row| row.sid()) == Some(354)
            && !shoot_p5_ids.contains(&stock::MENU_PEAKCOL),
        "Shoot P5 (0x11) keeps Speed Priority AF & puts AF Limit Mode at Focus Settings (0x22) row 0",
    );
    let play_p2_tbl = m.menu_table(0x13)?;
    let play_p2_rows = read_rows_mach(&m, play_p2_tbl, 16);
    r.check(
        play_p2_rows.len() == 4,
        "Play P2 (0x13) stays stock (4 rows)",
    );
    let setup_p1_tbl = m.menu_table(0x14)?;
    let setup_p1_rows = read_rows_mach(&m, setup_p1_tbl, 16);
    let setup_p1_ids: Vec<u32> = setup_p1_rows.iter().map(|r| r.id()).collect();
    let lv_ov_ids = page_ids(&mut m, stock::MENU_LV_OVERLAYS)?;
    let lv_set_ids = page_ids(&mut m, stock::MENU_LV_SETTINGS)?;
    r.check(
        setup_p1_ids.len() == 6
            && setup_p1_ids[3] == 0x11C
            && setup_p1_rows[3].extra() == (b.sym("lv_settings_screen_open") | 1)
            && setup_p1_ids[4] == stock::MENU_LCD_WAKE
            && setup_p1_ids[5] == stock::MENU_USB_MODE
            && !setup_p1_rows.iter().any(|row| row.sid() == 428)
            && lv_ov_ids == vec![s.menu_grid, stock::MENU_ASPECT, stock::MENU_LEVEL, stock::MENU_PEAK_ON, stock::MENU_EXPOSURE_HUD, stock::MENU_CENTER_MARK]
            && lv_set_ids == vec![stock::MENU_OUTER_FRAME, stock::MENU_ZEBRALVL, stock::MENU_ZEBRA_COL, stock::MENU_PEAK_LVL, stock::MENU_PEAKCOL, stock::MENU_NIGHT_LV],
        "Setup P1 (0x14) puts Live View (0x24) + LCD Wake Delay + USB Mode; Grid Segment Display (6) & Live View (6) match",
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
    let ls_tbl = m.menu_table(MENU_LENS_SHUTTER)?;
    let ls_rows = read_rows_mach(&m, ls_tbl, 16);
    let ls_ids: Vec<u32> = ls_rows.iter().map(|r| r.id()).collect();
    let iq_tbl = m.menu_table(stock::MENU_IQ_PIPE)?;
    let iq_rows = read_rows_mach(&m, iq_tbl, 16);
    let iq_ids: Vec<u32> = iq_rows.iter().map(|r| r.id()).collect();
    let dp_tbl = m.menu_table(stock::MENU_DISP_POWER)?;
    let dp_rows = read_rows_mach(&m, dp_tbl, 16);
    let exp_iq_ids = vec![
        stock::MENU_CHROMA_NR,
        stock::MENU_LUMA_NR,
        stock::MENU_SHARP_MODE,
        stock::MENU_DR_MODE,
        stock::MENU_DR_KNEE,
        stock::MENU_DR_SHAPE,
        stock::MENU_DR_LIMIT,
        stock::MENU_HL_PROTECT,
        stock::MENU_X3F_COMPAT,
    ];
    r.check(
        setup_p2_ids.len() == 6
            && setup_p2_ids[2] == stock::MENU_EXIF_META
            && setup_p2_ids[3] == 0x119
            && setup_p2_rows[3].extra() == (b.sym("iq_screen_open") | 1)
            && setup_p2_ids[4] == 0x118
            && setup_p2_rows[4].extra() == (b.sym("lens_shutter_screen_open") | 1)
            && setup_p2_ids[5] == 0x117
            && setup_p2_rows[5].extra() == (b.sym("disp_power_screen_open") | 1)
            && dp_rows.len() == 6
            && dp_rows[3].id() == stock::MENU_POCKET_LOCK
            && dp_rows[4].id() == stock::MENU_QS_CAPTION
            && dp_rows[5].id() == stock::MENU_MUTE_DIAL
            && m.ui_string(dp_rows[5].sid(), 0)?.as_deref() == Some("Disable Dial/Encoder")
            && m.ui_string(dp_rows[5].sid(), 7)?.as_deref() == Some("禁用拨盘")
            && iq_ids == exp_iq_ids
            && ls_ids == vec![
                stock::MENU_VIGNETTE,
                MENU_LENS_DIST,
                MENU_SHUTTER_TYPE,
                stock::MENU_LONG_EXP_NR,
                stock::MENU_AUTO_HORIZON,
            ],
        "Setup P2 (0x15) puts Extended EXIF + Image Processing (0x26) + Lens & Shutter (0x25) + Display & Power (0x2B, Pocket Lock + QS Caption + Disable Dial/Encoder)",
    );
    let nr_rows = read_rows_mach(&m, gmap[&stock::MENU_LONG_EXP_NR], 128);
    r.eq(
        nr_rows.iter().map(|row| row.value()).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "Long Exposure NR rows are ordered Auto, Off, Cached",
    );
    let retired_lookups = [
        m.call(b.sym("menu_lookup") | 1, &[0x174])?,
        m.call(b.sym("menu_lookup") | 1, &[0x176])?,
        m.call(b.sym("menu_lookup") | 1, &[0x17F])?,
        m.call(b.sym("menu_lookup") | 1, &[0x180])?,
    ];
    r.eq(
        retired_lookups,
        [0, 0, 0, 0],
        "retired menus (0x174, 0x176, 0x17F Long Exp Timer, 0x180) return NULL",
    );
    let dr_tbl = m.menu_table(stock::MENU_DR_MODE)?;
    let dr_rows = read_rows_mach(&m, dr_tbl, 16);
    let dr_lbls: Vec<Option<String>> = dr_rows
        .iter()
        .map(|row| m.ui_string(row.sid(), 0))
        .collect::<Result<_, _>>()?;
    let dr_vals: Vec<u32> = dr_rows.iter().map(|row| row.value()).collect();
    r.eq(
        (
            dr_lbls.iter().map(|o| o.as_deref()).collect::<Vec<_>>(),
            dr_vals,
        ),
        (
            vec![Some("Off"), Some("DR200"), Some("DR400"), Some("DR100+"), Some("DR200+"), Some("DR400+")],
            vec![0, 1, 2, 3, 4, 5],
        ),
        "MENU_DR_MODE (0x173) has 6 rows [Off, DR200, DR400, DR100+, DR200+, DR400+]",
    );
    let mut drp_menus = Vec::new();
    for (id, acc) in [(stock::MENU_DR_KNEE, "knee"), (stock::MENU_DR_SHAPE, "shape"), (stock::MENU_DR_LIMIT, "limit")] {
        let tbl = m.menu_table(id)?;
        let rows = read_rows_mach(&m, tbl, 16);
        let (get, set) = (b.sym(&format!("iq_get_dr_{acc}")) & !1, b.sym(&format!("iq_set_dr_{acc}")) & !1);
        let bound = rows.iter().all(|row| row.get() & !1 == get && row.set() & !1 == set);
        let lbls: Vec<String> = rows.iter().map(|row| m.ui_string(row.sid(), 0).map(Option::unwrap_or_default)).collect::<Result<_, _>>()?;
        drp_menus.push((lbls, rows.iter().map(|row| row.value()).collect::<Vec<_>>(), bound));
    }
    let strs = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    r.eq(
        drp_menus,
        vec![
            (strs(&["Auto", "30%", "40%", "50%", "60%", "70%", "80%", "90%"]), vec![0, 1, 2, 3, 4, 5, 6, 7], true),
            (strs(&["Even", "Moderate", "Soft", "Follow Curve"]), vec![1, 0, 2, 3], true),
            (strs(&["0 EV", "-0.25 EV", "-0.5 EV", "-1.0 EV"]), vec![0, 1, 2, 3], true),
        ],
        "DR+ Knee (0x18D) [Auto, 30..90%], Shoulder (0x18E) [Even, Moderate, Soft, Follow Curve], Highlight Limit (0x18F) [0..-1 EV] bound to iq_get/set_dr_*",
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
    let eff_vals: Vec<u32> = read_rows_mach(&m, eff_tbl, 16)
        .into_iter()
        .map(crate::verify::MenuRow::value)
        .collect();
    r.eq(
        eff_vals,
        vec![10, 9, 8, 7, 6, 0, 1, 2, 3, 4, 5],
        "Color Effect (0x12B) rows map -5..0..+5 to NVRAM [10..6, 0, 1..5]",
    );
    let p4_ids = page_ids(&mut m, 0x17)?;
    let mut want_p4 = vec![s.menu_imager_temp, s.menu_shutter_count, s.menu_screenshot_ael];
    if b.syms.contains_key("doom_open") {
        want_p4.push(0x114);
    }
    r.check(
        !p4_ids.contains(&0x23) && p4_ids.ends_with(&want_p4),
        "Setup P4 (0x17) ends with [Imager Temp, Shutter Count, AEL Screenshot, DOOM]",
    );

    for mid in s.menu_qs_slot0..s.menu_qs_slot0 + 8 {
        let slot_tbl = m.menu_table(mid)?;
        let items: Vec<_> = read_rows_mach(&m, slot_tbl, 128)
            .into_iter()
            .filter(|row| row.value() & qs != 0)
            .collect();
        let Some(first) = items.first() else {
            r.check(
                false,
                format!("QS slot menu {mid:#x}: expected custom items, found 0"),
            );
            continue;
        };
        let (page, slot) = qs_slot_of(s, first.get() & !1).ok_or("unknown QS slot getter")?;
        let mut ok = items.len() == 16
            && items.iter().any(|row| row.value() == (stock::MENU_QUARTZ_DATE | qs))
            && items.iter().any(|row| row.value() == (stock::MENU_DR_MODE | qs))
            && items
                .iter()
                .any(|row| row.value() == (MENU_SHUTTER_TYPE | qs))
            && items.iter().any(|row| row.value() == (stock::MENU_ASPECT | qs))
            && items.iter().any(|row| row.value() == (stock::MENU_EXPOSURE_HUD | qs));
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
    r.eq(
        changed,
        vec![],
        format!("other menu ids resolve as stock ({} stock ids)", st.len()),
    );
    Ok(())
}

pub(super) fn check_strings(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    let mut ms = Machine::new(&b.stock, 0);
    m.load_nv_defaults();
    ms.load_nv_defaults();

    let strs = &b.catalog.strings;
    r.eq(
        b.img.u32(b.sym("dp2m_string_count")),
        strs.len() as u32,
        "dp2m_string_count = catalog.c",
    );
    let (sid0, title, auto_sid) = (
        stock::STOCK_SIDS,
        b.cat("SID_PAPER_TITLE"),
        b.cat("SID_PAPER_AUTO"),
    );
    let mut bad = Vec::new();
    for (i, s) in strs.iter().enumerate() {
        let sid = sid0 + i as u32;
        for lang in [0u32, 1, 16] {
            if m.ui_string(sid, lang)?.as_deref() != Some(s.as_str()) {
                bad.push((sid, lang));
            }
        }
    }
    r.eq(
        bad,
        vec![],
        format!(
            "UI string lookup of all {} dp2m strings (languages 0, 1, 16)",
            strs.len()
        ),
    );

    let exp_titles = [
        "Print Paper",
        "Print Paper",
        "Darkroom Paper",
        "LUT Slot",
        "DuoTone Palette",
    ];
    for (cls, exp) in exp_titles.iter().enumerate() {
        let cm = b
            .catalog
            .films
            .iter()
            .find(|f| f.paper_cls == cls as u32)
            .map_or(0, |f| f.cm);
        m.w8(s.nv_cm, cm as u8);
        r.eq(
            m.ui_string(title, 0)?,
            Some((*exp).to_owned()),
            format!("paper title for cm {cm} (class {cls}) -> {exp}"),
        );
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
    r.eq(
        bad_auto,
        vec![],
        format!(
            "SID_PAPER_AUTO resolves to active film auto paper for all {} films",
            b.catalog.films.len()
        ),
    );
    let v3_bad: Vec<_> = b
        .catalog
        .films
        .iter()
        .filter(|f| strs[(f.cm - 9) as usize].starts_with("Vision3 "))
        .filter_map(|f| {
            let name = &strs[(f.cm - 9) as usize];
            m.w8(s.nv_cm, f.cm as u8);
            let got = m.ui_string(auto_sid, 0).ok().flatten();
            (f.auto_paper != 6 || got.as_deref() != Some("Auto: Kodak 2393")).then_some((
                name.clone(),
                f.auto_paper,
                got,
            ))
        })
        .collect();
    r.eq(
        v3_bad,
        vec![],
        "all Vision3 stocks default to Kodak 2393 (auto_paper=6, Auto: Kodak 2393)",
    );
    m.load_nv_defaults();

    let s = b.img.stock();
    if let Some(af) = s.af_limit {
        r.eq(
            m.ui_string(658, 0)?.as_deref(),
            Some(af.mfd_str),
            format!(
                "sid 658 relabeled from DP3M 0.226m to {} MFD {}",
                b.img.model.name(),
                af.mfd_str
            ),
        );
    }
    // Simplified Chinese (lang 7) overrides for 5 untranslated/missing stock sids + custom zh pool;
    // languages 2..16 (except the 5 zh-Hans overrides) fall back to English for blank " " factory sids
    let zh_stock = [
        (319u32, "USB 模式"),
        (463, "传感器温度"),
        (465, "快门模式"),
        (507, "保存截屏 (AEL 键)"),
        (508, "快门次数"),
    ];
    for &(sid, exp) in &zh_stock {
        r.eq(
            m.ui_string(sid, 7)?.as_deref(),
            Some(exp),
            format!("Simplified Chinese stock override sid {sid} -> {exp:?}"),
        );
    }
    // non-Chinese languages still fall back to English for factory sids
    r.eq(
        m.ui_string(463, 2)?.as_deref(),
        Some("Imager Temperature Display"),
        "German sid 463 falls back to English",
    );
    // custom strings translate in Simplified Chinese (lang 7)
    r.eq(
        m.ui_string(b.cat("SID_CM_EFFECT"), 7)?.as_deref(),
        Some("滤镜强度"),
        "Simplified Chinese custom string SID_CM_EFFECT -> 滤镜强度",
    );
    let mut diff = Vec::new();
    let mut fallback = 0usize;
    for sid in 0..sid0 {
        if s.af_limit.is_some() && sid == 658 {
            continue;
        }
        let Ok(en) = ms.ui_string(sid, 0) else {
            continue;
        };
        for lang in [0u32, 1, 7] {
            if lang == 7 && zh_stock.iter().any(|&(zs, _)| zs == sid) {
                continue;
            }
            let Ok(mut exp) = ms.ui_string(sid, lang) else {
                continue;
            };
            if lang != 0 && exp.as_deref() == Some(" ") && en != exp {
                exp.clone_from(&en);
                fallback += 1;
            }
            if m.ui_string(sid, lang)? != exp {
                diff.push((sid, lang));
            }
        }
    }
    r.eq(
        (fallback, diff),
        (80, vec![]),
        "stock sids intact in en/ja/zh-Hans w/ English fallback for untranslated factory sids",
    );
    Ok(())
}

pub(super) fn check_settings(b: &Build, r: &mut Report) -> Result<BTreeMap<String, u32>, String> {
    let s = b.img.stock();
    let nv_reserved = (s.nv_block + 0x04, s.nv_block + 0x14);
    let mut m = b.mach(0);
    m.load_nv_defaults();
    let mut values: HashMap<u32, BTreeSet<u32>> = HashMap::new();
    for &rows in menu_map(b).values() {
        for row in read_rows_mach(&m, rows, 128) {
            values
                .entry(row.get() & !1)
                .or_default()
                .insert(row.value());
        }
    }
    let mut names: Vec<String> = b
        .syms
        .keys()
        .filter_map(|n| {
            n.strip_prefix("nv_get_")
                .filter(|&k| k != "none")
                .map(str::to_owned)
        })
        .collect();
    names.sort();

    let (mut addrs, mut vals) = (BTreeMap::new(), BTreeMap::new());
    for name in &names {
        let get = b.sym(&format!("nv_get_{name}"));
        let put = b.sym(&format!("nv_set_{name}"));
        let vs: Vec<u32> = if name == "peaksens" {
            vec![0, 1, 2, 3]
        } else {
            values
                .get(&get)
                .map_or_default(|s| s.iter().copied().collect())
        };
        if !r.check(vs.len() > 1, format!("nv {name}: menu values {vs:?}")) {
            continue;
        }
        let before = m.rd(s.nv_block, stock::NV_LEN);
        let is_nr = name == "long_exp_nr";
        let df_nr_addr = s.nv_block + 0x40B;
        let exif_addr = s.nv_block + 0x12;
        let extra_addr = s.nv_block + 0x13;
        m.cpu.start_write_log(&[STACK, s.lv_dirty]);
        let eos_usb_def = name == "usb_mode" && vs.contains(&2);
        let max_v = *vs.last().expect("non-empty menu values");
        let probe_v = if is_nr { 1 } else if eos_usb_def { 0 } else { max_v };
        m.call(put, &[probe_v])?;
        let log = m.cpu.stop_write_log();
        let after = m.rd(s.nv_block, stock::NV_LEN);
        let changed: Vec<u32> = (0..stock::NV_LEN)
            .filter(|&i| before[i] != after[i])
            .map(|i| s.nv_block + i as u32)
            .collect();
        let (addr, ok) = if is_nr {
            let magic = b.sym("cached_dfs");
            let allowed = [(exif_addr, exif_addr + 1), (extra_addr, extra_addr + 1), (df_nr_addr, df_nr_addr + 1), (magic, magic + 4)];
            (Some(exif_addr), changed.contains(&exif_addr) && m.u8(df_nr_addr) == 3
                && outside(&log, &allowed).is_empty())
        } else {
            let a = (changed.len() == 1).then(|| changed[0]);
            let ok = a.is_some_and(|a| {
                a >= nv_reserved.0 && a < nv_reserved.1 && outside(&log, &[(a, a + 1)]).is_empty()
            });
            (a, ok)
        };
        r.check(
            ok,
            format!(
                "nv_set_{name} writes only NVRAM {:?} (reserved +0x04..+0x13)",
                addr.map(|a| format!("{a:#x}"))
            ),
        );
        let Some(a) = addr else { continue };
        let mut rt = Vec::new();
        for &v in &vs {
            m.call(put, &[v])?;
            if m.call(get, &[])? != v
                || (is_nr && (m.u8(df_nr_addr), m.u8(exif_addr) & 2, m.u8(extra_addr) & 0x80)
                    != (if v == 1 { 3 } else { 0 }, if v == 1 { 2 } else { 0 }, if v == 2 { 0x80 } else { 0 }))
            {
                rt.push(v);
            }
        }
        r.check(
            rt.is_empty(),
            format!("nv {name}: {}..={max_v} round-trip", vs[0]),
        );
        m.w8(a, 0);
        if is_nr {
            m.w8(extra_addr, 0);
            m.w8(df_nr_addr, 0);
        }
        addrs.insert(name.clone(), a);
        vals.insert(name.clone(), max_v);
    }
    // per-field bitfield isolation across all packed NVRAM bytes
    let packed_groups: &[(&str, &[_])] = &[
        ("NV_EXTRA_FX", &[("diffusion", 3, 2), ("quartz_date", 4, 3), ("vignette", 3, 2), ("long_exp_nr", 2, 2)]),
        ("NV_EXIF_META", &[("exif_meta", 1, 1), ("long_exp_nr", 2, 1), ("lens_dist", 1, 1), ("shutter_type", 1, 1)]),
        ("NV_PEAKCOL", &[("peakcol", 3, 2), ("focus_ring", 3, 2), ("peak_mf_only", 1, 1), ("mf_dof", 1, 1), ("center_mark", 2, 2)]),
        ("NV_PEAKSENS", &[("peaksens", 3, 2), ("mf_enlarge", 4, 3), ("af_priority", 1, 1), ("lcd_wake", 1, 1)]),
        ("NV_ZEBRALVL", &[("zebralvl", 4, 3), ("zebra_col", 3, 2), ("outer_frame", 1, 1), ("usb_mode", 2, 1)]),
    ];
    let shut_stock_va = s.nv_block + 0x411;
    m.w8(shut_stock_va, 0x02);
    let mut iso_bad = Vec::new();
    for &(grp, fields) in packed_groups {
        if !fields.iter().all(|&(f, _, _)| addrs.contains_key(f)) {
            continue;
        }
        for &(f, _, seed) in fields {
            m.call(b.sym(&format!("nv_set_{f}")), &[seed])?;
        }
        for &(target, max_f, seed) in fields {
            for v in 0..=max_f {
                m.call(b.sym(&format!("nv_set_{target}")), &[v])?;
                for &(other, _, o_seed) in fields {
                    let exp = if other == target { v } else { o_seed };
                    let got = m.call(b.sym(&format!("nv_get_{other}")), &[])?;
                    if got != exp {
                        iso_bad.push((grp, target, v, other, got, exp));
                    }
                }
            }
            m.call(b.sym(&format!("nv_set_{target}")), &[seed])?;
        }
    }
    let nr_sync_ok = m.u8(shut_stock_va) == 0x02 && m.u8(s.nv_block + 0x40B) == 3;
    m.w8(shut_stock_va, 0);
    r.check(
        iso_bad.is_empty() && nr_sync_ok,
        format!("packed NVRAM bitfield isolation across 5 shared bytes & DF-NR sync (bad={iso_bad:?})"),
    );
    let uniq: BTreeSet<u32> = addrs.values().copied().collect();
    let shared = 2 * usize::from(
        addrs.contains_key("diffusion")
            && addrs.contains_key("quartz_date")
            && addrs.contains_key("vignette"),
    ) + 4 * usize::from(
        addrs.contains_key("exif_meta")
            && addrs.contains_key("long_exp_nr")
            && addrs.contains_key("lens_dist")
            && addrs.contains_key("shutter_type")
            && addrs.contains_key("snap_focus"),
    ) + 4 * usize::from(
        addrs.contains_key("peakcol")
            && addrs.contains_key("focus_ring")
            && addrs.contains_key("peak_mf_only")
            && addrs.contains_key("mf_dof")
            && addrs.contains_key("center_mark"),
    ) + 3 * usize::from(
        addrs.contains_key("peaksens")
            && addrs.contains_key("mf_enlarge")
            && addrs.contains_key("af_priority")
            && addrs.contains_key("lcd_wake"),
    ) + 3 * usize::from(
        addrs.contains_key("zebralvl")
            && addrs.contains_key("zebra_col")
            && addrs.contains_key("outer_frame")
            && addrs.contains_key("usb_mode"),
    );
    let expected_uniq = addrs.len() - shared;
    r.eq(uniq.len(), expected_uniq, "settings use distinct NVRAM bytes (packed NV_PEAKCOL, NV_PEAKSENS, NV_ZEBRALVL, NV_EXIF_META, NV_EXTRA_FX)");

    let nor = Nor::install(&mut m);
    for (name, &v) in &vals {
        m.call(b.sym(&format!("nv_set_{name}")), &[v])?;
    }
    m.call(s.nv_flush, &[])?;
    let (off, n, buf) = nor
        .writes
        .borrow()
        .last()
        .cloned()
        .unwrap_or((0, 0, Vec::new()));
    let mut rec = BTreeMap::new();
    if off == 8 {
        for (name, &a) in &addrs {
            let raw = buf[0x18 + (a - s.nv_block) as usize] as u32;
            let unpacked = match name.as_str() {
                "exif_meta" => raw & 1,
                "long_exp_nr" => {
                    let cached = buf[0x18 + 0x13] & 0x80 != 0;
                    if raw & 2 != 0 { 1 } else if cached { 2 } else { 0 }
                }
                "lens_dist" => (raw >> 2) & 1,
                "shutter_type" => (raw >> 3) & 1,
                "snap_focus" => raw >> 4,
                "diffusion" | "peakcol" | "peaksens" => raw & 3,
                "quartz_date" | "mf_enlarge" => (raw >> 2) & 7,
                "vignette" => (raw >> 5) & 3,
                "focus_ring" => (raw >> 2) & 3,
                "peak_mf_only" => (raw >> 4) & 1,
                "mf_dof" | "af_priority" | "outer_frame" => (raw >> 5) & 1,
                "center_mark" => (raw >> 6) & 3,
                "usb_mode" => {
                    let r = (raw >> 6) & 3;
                    if b.has_eos() { 2 - r } else { r }
                }
                "lcd_wake" => (raw >> 6) & 1,
                "zebralvl" => raw & 7,
                "zebra_col" => (raw >> 3) & 3,
                _ => raw,
            };
            rec.insert(name.clone(), unpacked);
        }
    }
    r.eq(
        rec,
        vals.clone(),
        "stock flush writes the settings into the NOR record (block at NOR 0x20)",
    );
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

pub(super) fn check_bracketing(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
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
            r.eq(
                (cnt, got_ev),
                (ev.len(), exp_ev),
                format!(
                    "bracketing order {order} step {:.3} EV",
                    step as f64 / 65536.0
                ),
            );
        }
    }
    Ok(())
}

pub(super) fn check_min_shutter(b: &Build, r: &mut Report, nv: u32) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    let tv = &b.catalog.tv_min;
    let a_stop = s.autoiso_a
        + if b.img.model == CameraModel::Dp1m {
            16
        } else {
            14
        };
    let (mut a_bad, mut p_bad) = (Vec::new(), Vec::new());
    for idx in 0..=6u8 {
        m.w8(nv, idx);
        m.run_slice(
            s.autoiso_a,
            a_stop,
            1_000_000,
            STACK.1,
            &[(0, 0), (1, 0x1234_5678)],
        )?;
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
    r.eq(
        a_bad,
        vec![],
        "ISO Auto min shutter, A mode: table value 0..=6, r1 kept",
    );
    r.eq(p_bad, vec![], "ISO Auto min shutter, P mode (both sites): table value + 3 EV, Auto -> model stock default");
    Ok(())
}

pub(super) fn check_lcd_and_dial(b: &Build, r: &mut Report) -> Result<(), String> {
    use std::cell::Cell;

    let s = b.img.stock();
    // 1. LCD Brightness -5..+5 patches on scr 0x40 & NV_DEFAULTS + 0xF4
    let bri_patches_ok = b.img.u16(s.lcd_bri_base) == 0x2024
        && b.img.u16(s.lcd_bri_base + 0x006) == 0x3089
        && b.img.u16(s.lcd_bri_base + 0x00C) == 0x2C05
        && b.img.u16(s.lcd_bri_base + 0x0A8) == 0x2C0B
        && b.img.u16(s.lcd_bri_base + 0x11A) == 0x290A
        && b.img.u16(s.nv_defaults + 0xF4) == 0x0503;
    r.check(
        bri_patches_ok,
        "scr 0x40 LCD Brightness patched to -5..+5 (11 bars, 36px pitch, center=5) & NV default=5",
    );
    let lb_hook = b.sym("lcd_bright_hook");
    r.check(
        b.img.bl_target(s.lcd_bri_sites[0]) == Some(lb_hook)
            && b.img.bl_target(s.lcd_bri_sites[1]) == Some(lb_hook)
            && b.img.bl_target(s.key_post_site) == Some(b.sym("key_post_hook")),
        "LCD brightness call sites -> lcd_bright_hook & key_post -> key_post_hook",
    );

    // 2. Execute lcd_bright_hook for levels 0..11: stock -3..+3 preserved, -5/-4 & +4/+5 extended
    let mut m = b.mach(0);
    m.load_nv_defaults();
    let pwms = Rc::new(RefCell::new(Vec::<u32>::new()));
    {
        let log = Rc::clone(&pwms);
        m.stub_on(b.sym("stock_lcd_pwm_set"), move |c| {
            log.borrow_mut().push(c.r[0]);
            Some(0)
        });
    }
    for lvl in 0..=11u32 {
        m.call(lb_hook, &[lvl])?;
    }
    r.eq(
        pwms.borrow().clone(),
        vec![0x10, 0x32, 0x59, 0x73, 0x8C, 0xA5, 0xBF, 0xD8, 0xF2, 0xF9, 0xFF, 0xA5],
        "lcd_bright_hook maps -5..+5 (0..10) keeping stock -3..+3 intact & clamping >10 to 0",
    );

    // 3. Universal dial emulation: DISP chord, deferred short tap, 400ms sticky 1-hand mode, & Disable Dial/Encoder
    let kp = b.sym("key_post_hook");
    let poll = b.sym("dial_emu_poll");
    let set_mute = b.sym("iq_set_mute_dial");
    let get_mute = b.sym("iq_get_mute_dial");
    let posted = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let now = Rc::new(Cell::new(1000u32));
    let scr_id = Rc::new(Cell::new(0x15u32));
    {
        let log = Rc::clone(&posted);
        m.stub_on(b.sym("stock_screen_post"), move |c| {
            log.borrow_mut().push((c.r[0], c.r[1]));
            Some(0)
        });
        let clk = Rc::clone(&now);
        m.stub_on(b.sym("app_get_ms"), move |_| Some(clk.get()));
        let scr = Rc::clone(&scr_id);
        m.stub_on(b.sym("stock_ui_screen_id"), move |_| Some(scr.get()));
    }
    let set_disp = |m: &mut Machine, held: bool| {
        m.w32(s.key0_word, if held { 1u32 << 18 } else { 0 });
    };
    let take = || std::mem::take(&mut *posted.borrow_mut());

    // Disable Dial/Encoder off: physical dial passes through
    m.call(set_mute, &[0])?;
    m.call(kp, &[5, 0x20])?;
    m.call(kp, &[5, 0x40])?;
    let unmuted = take();

    // Disable Dial/Encoder on: physical dial dropped; DISP+L/R chord still emits dial & suppresses DISP tap on release
    m.call(set_mute, &[1])?;
    let mute_val = m.call(get_mute, &[])?;
    m.call(kp, &[5, 0x20])?;
    m.call(kp, &[5, 0x40])?;
    let muted_drop = take();

    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?; // DISP pressed & held
    m.call(kp, &[5, 0x04])?; // Left while DISP held -> DialLeft
    m.call(kp, &[5, 0x05])?; // Right while DISP held -> DialRight
    set_disp(&mut m, false);
    m.call(poll, &[])?; // release after chord -> NO DISP tap
    let chord_out = take();

    // Short DISP tap (<400ms, no L/R): deferred 0x07 fires on release
    now.set(2000);
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    now.set(2150);
    m.call(poll, &[])?;
    let mid_tap = take();
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    let rel_tap = take();

    // Long DISP hold (>=400ms): enters sticky 1-hand mode, ignores repeat 0x07, bare L/R -> dial, DISP exits cleanly
    now.set(3000);
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    now.set(3420);
    m.call(poll, &[])?; // enters sticky & posts (4,2) wake on LV
    m.call(kp, &[5, 0x07])?; // key-repeat while still holding DISP -> ignored
    set_disp(&mut m, false);
    m.call(poll, &[])?; // release -> no DISP tap
    m.call(kp, &[5, 0x04])?; // bare Left -> DialLeft
    m.call(kp, &[5, 0x05])?; // bare Right -> DialRight
    m.call(kp, &[5, 0x02])?; // bare Up -> stays Up
    let sticky_ev = take();

    // Tapping DISP exits sticky without sending 0x07; subsequent bare Left is normal Left
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    m.call(kp, &[5, 0x04])?;
    let exit_ev = take();

    // Shutter press auto-exits sticky mode
    now.set(4000);
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    now.set(4450);
    m.call(poll, &[])?;
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    let _ = take();
    m.w8(s.rls_state, 1); // S1 pressed
    m.call(poll, &[])?;
    m.w8(s.rls_state, 0);
    m.call(kp, &[5, 0x04])?; // back to normal Left
    let sh_exit = take();

    // DISP == 3 (LCD Off) on LV: long-hold DISP does not enter sticky, release wakes LCD
    m.w8(s.nv_display_mode, 3);
    now.set(5000);
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    now.set(5500);
    m.call(poll, &[])?;
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    m.w8(s.nv_display_mode, 0);
    let disp3_ev = take();

    m.call(set_mute, &[0])?;
    r.check(
        unmuted == vec![(5, 0x20), (5, 0x40)]
            && mute_val == 1
            && muted_drop.is_empty()
            && chord_out == vec![(5, 0x20), (5, 0x40)]
            && mid_tap.is_empty()
            && rel_tap == vec![(5, 0x07)]
            && sticky_ev == vec![(4, 2), (5, 0x20), (5, 0x40), (5, 0x02)]
            && exit_ev == vec![(4, 2), (5, 0x04)]
            && sh_exit == vec![(4, 2), (5, 0x04)]
            && disp3_ev == vec![(5, 0x07)],
        format!(
            "dial emulation & Disable Dial/Encoder: unmuted={unmuted:?} drop={muted_drop:?} chord={chord_out:?} tap={rel_tap:?} sticky={sticky_ev:?} exit={exit_ev:?} sh={sh_exit:?} disp3={disp3_ev:?}"
        ),
    );

    // 3b. Sticky DIAL indicator: native outline text at {552,42,82,26}, zero-overdraw steady state, post-wipe redraw, & clean clear
    let lv_commit = b.sym("ael_lv_commit_hook");
    let rect_calls = Rc::new(RefCell::new(Vec::<([u16; 4], u32, u32, u32)>::new()));
    let text_calls = Rc::new(RefCell::new(Vec::<(String, u32, u32, u32, [u16; 4], u32, u32)>::new()));
    {
        let rc = Rc::clone(&rect_calls);
        m.stub_on(b.sym("stock_osd_rect"), move |c| {
            let p = c.r[0];
            let rect = [c.r16_be(p), c.r16_be(p + 2), c.r16_be(p + 4), c.r16_be(p + 6)];
            rc.borrow_mut().push((rect, c.r[1], c.r[2], c.r[3]));
            Some(0)
        });
        m.stub_on(b.sym("stock_osd_commit"), |_| Some(0));
    }
    let wipe_pill_osd = |m: &mut Machine| {
        let zeros = [0u8; 82];
        for y in 42u32..68 {
            m.wr(0xA213_0000 + y * 640 + 552, &zeros);
        }
    };
    wipe_pill_osd(&mut m);
    now.set(6000);
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    now.set(6450);
    m.call(poll, &[])?;
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    let _ = take();

    // Real stock_text render into OSD0_FB: single-pass amber (0x32) + black outline (0xB9), no solid box rect
    m.call(lv_commit, &[])?;
    let rects_draw = std::mem::take(&mut *rect_calls.borrow_mut());
    let (mut n_amber, mut n_outline, mut n_zero) = (0u32, 0u32, 0u32);
    for y in 42u32..68 {
        for px in m.rd(0xA213_0000 + y * 640 + 552, 82) {
            match px {
                0x32 => n_amber += 1,
                0xB9 => n_outline += 1,
                0x00 => n_zero += 1,
                _ => {}
            }
        }
    }

    // Stub stock_text & keep OSD0_FB intact: steady-state LV commits must skip redraw completely (0 flicker)
    {
        let tc = Rc::clone(&text_calls);
        m.stub_on(b.sym("stock_text"), move |c| {
            let sp = c.r[13];
            let rp = c.r32_be(sp + 12);
            let rect = [c.r16_be(rp), c.r16_be(rp + 2), c.r16_be(rp + 4), c.r16_be(rp + 6)];
            tc.borrow_mut().push((
                c.read_cstr(c.r[1], 16),
                c.r[3],
                c.r32_be(sp),
                c.r32_be(sp + 4),
                rect,
                c.r32_be(sp + 16),
                c.r32_be(sp + 20),
            ));
            Some(0)
        });
    }
    m.call(lv_commit, &[])?;
    m.call(lv_commit, &[])?;
    let steady_texts = std::mem::take(&mut *text_calls.borrow_mut());
    let steady_rects = std::mem::take(&mut *rect_calls.borrow_mut());

    // Stock OSD0 wipe under rect: next commit redraws once w/ exact native outline args
    wipe_pill_osd(&mut m);
    m.call(lv_commit, &[])?;
    let wipe_texts = std::mem::take(&mut *text_calls.borrow_mut());
    let wipe_rects = std::mem::take(&mut *rect_calls.borrow_mut());

    // Exit sticky: clears rect once, subsequent commits are no-ops
    set_disp(&mut m, true);
    m.call(kp, &[5, 0x07])?;
    set_disp(&mut m, false);
    m.call(poll, &[])?;
    m.call(lv_commit, &[])?;
    let exit_rects = std::mem::take(&mut *rect_calls.borrow_mut());
    let exit_texts = std::mem::take(&mut *text_calls.borrow_mut());
    m.call(lv_commit, &[])?;
    let post_exit_rects = std::mem::take(&mut *rect_calls.borrow_mut());
    let post_exit_texts = std::mem::take(&mut *text_calls.borrow_mut());

    r.check(
        rects_draw.is_empty()
            && n_amber > 50
            && n_outline > 50
            && n_zero > 1000
            && steady_texts.is_empty()
            && steady_rects.is_empty()
            && wipe_texts == vec![("DIAL".to_owned(), 24, 6, 1, [552, 42, 82, 26], 0x4024, 0)]
            && wipe_rects.is_empty()
            && exit_rects == vec![([552, 42, 82, 26], 0, 0, 0)]
            && exit_texts.is_empty()
            && post_exit_rects.is_empty()
            && post_exit_texts.is_empty(),
        format!(
            "DIAL native indicator: amber={n_amber} outline={n_outline} zero={n_zero} steady=({},{}) wipe={wipe_texts:?} exit={exit_rects:?} post=({},{})",
            steady_texts.len(),
            steady_rects.len(),
            post_exit_rects.len(),
            post_exit_texts.len(),
        ),
    );

    // 4. AEL Custom -> Tap Toggle: Focus Peaking (MENU_PEAK_ON) & Exposure Assist (MENU_EXPOSURE_HUD)
    //    grouped next to Electronic Level, cycling values w/ immediate HUD redraw post & clean toasts
    let mut am = b.mach(0);
    am.load_nv_defaults();
    let tap_tbl = am.call(b.sym("menu_lookup"), &[stock::MENU_AEL_TAP])?;
    let tap_ids: Vec<u32> = read_rows_mach(&am, tap_tbl, 32).into_iter().map(super::super::MenuRow::value).collect();
    let lvl_pos = tap_ids.iter().position(|&v| v == stock::MENU_LEVEL);
    let grouped_ok = lvl_pos.is_some_and(|i| {
        tap_ids.get(i + 1) == Some(&stock::MENU_PEAK_ON)
            && tap_ids.get(i + 2) == Some(&stock::MENU_EXPOSURE_HUD)
    });
    let ael_posts = Rc::new(RefCell::new(Vec::<(u32, u32)>::new()));
    let ael_toasts = Rc::new(RefCell::new(Vec::<String>::new()));
    let ael_commits = Rc::new(Cell::new(0u32));
    {
        let p = Rc::clone(&ael_posts);
        am.stub_on(b.sym("stock_screen_post"), move |c| {
            p.borrow_mut().push((c.r[0], c.r[1]));
            Some(0)
        });
        let t = Rc::clone(&ael_toasts);
        am.stub_on(b.sym("stock_text"), move |c| {
            t.borrow_mut().push(c.read_cstr(c.r[1], 64));
            Some(0)
        });
        let cm = Rc::clone(&ael_commits);
        am.stub_on(b.sym("stock_osd_commit"), move |_| {
            cm.set(cm.get() + 1);
            Some(0)
        });
        am.stub_on(b.sym("stock_osd_rect"), |_| Some(0));
        am.stub_on(b.sym("stock_menu_refresh_flags"), |_| Some(0));
        am.stub_on(b.sym("stock_ael_get"), |_| Some(3));
        am.stub_on(b.sym("app_get_ms"), |_| Some(1000));
    }
    am.w32(s.key0_word, 0); // quick tap (physical key already released)
    let lv_key = b.sym("lv_key_hook");

    // Focus Peaking: Off -> On -> Off
    am.call(b.sym("ael_set_tap"), &[stock::MENU_PEAK_ON])?;
    let mut peak_vals = Vec::new();
    for _ in 0..2 {
        am.call(lv_key, &[0x08])?;
        peak_vals.push(am.call(b.sym("iq_peaking_on"), &[])?);
    }
    let peak_posts = std::mem::take(&mut *ael_posts.borrow_mut());
    let peak_toasts = std::mem::take(&mut *ael_toasts.borrow_mut());

    // Exposure Assist: Off -> Zebra -> RGB Hist -> False Color -> Waveform -> Off
    am.call(b.sym("ael_set_tap"), &[stock::MENU_EXPOSURE_HUD])?;
    let mut meter_vals = Vec::new();
    for _ in 0..5 {
        am.call(lv_key, &[0x08])?;
        meter_vals.push(am.call(b.sym("iq_get_meter"), &[])?);
    }
    let meter_posts = std::mem::take(&mut *ael_posts.borrow_mut());
    let meter_toasts = std::mem::take(&mut *ael_toasts.borrow_mut());

    // Non-HUD item (Shutter Mode) must not post redundant HUD redraws
    am.call(b.sym("ael_set_tap"), &[MENU_SHUTTER_TYPE])?;
    am.call(lv_key, &[0x08])?;
    let non_hud_posts = std::mem::take(&mut *ael_posts.borrow_mut());

    r.check(
        grouped_ok
            && peak_vals == vec![1, 0]
            && peak_posts == vec![(4, 2); 2]
            && peak_toasts == vec!["Focus Peaking: On", "Focus Peaking: Off"]
            && meter_vals == vec![1, 2, 3, 4, 0]
            && meter_posts == vec![(4, 2); 5]
            && meter_toasts
                == vec![
                    "Exposure Assist: Zebra Pattern",
                    "Exposure Assist: RGB Histogram",
                    "Exposure Assist: False Color (IRE)",
                    "Exposure Assist: Luma Waveform",
                    "Exposure Assist: Off",
                ]
            && non_hud_posts.is_empty()
            && ael_commits.get() == 8,
        format!(
            "AEL Tap Toggle Focus Peaking & Exposure Assist: grouped={grouped_ok} peak={peak_vals:?} {peak_toasts:?} meter={meter_vals:?} {meter_toasts:?} posts=({},{},{})",
            peak_posts.len(),
            meter_posts.len(),
            non_hud_posts.len(),
        ),
    );
    Ok(())
}

pub(super) fn check_auto_iso50(b: &Build, r: &mut Report) -> Result<(), String> {
    use std::cell::Cell;
    let s = b.img.stock();

    if !b.syms.contains_key("m_iso_min_1ev") {
        return Ok(());
    }

    let mut m = b.mach(0);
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
    {
        let bv = Rc::clone(&bv_m);
        m.stub_on(s.ae_sensor_ev100, move |_| Some(bv.get() as u32));
    }
    {
        let bv = Rc::clone(&bv_s);
        ms.stub_on(s.ae_sensor_ev100, move |_| Some(bv.get() as u32));
    }
    m.load_nv_defaults();
    ms.load_nv_defaults();
    m.w8(s.flash_state, 1);
    ms.w8(s.flash_state, 1);
    m.call(s.ae_enable_lv_meter, &[1, 1])?;
    ms.call(s.ae_enable_lv_meter, &[1, 1])?;

    let solve = |mach: &mut Machine,
                 bv_cell: &Cell<i32>,
                 ae_mode: u32,
                 step: u8,
                 min_ui: u8,
                 max_ui: u8,
                 bv_q16: i32|
     -> Result<(i32, u8, u16, u16), String> {
        bv_cell.set(bv_q16);
        mach.load_nv_defaults();
        mach.w8(s.flash_state, 1);
        mach.w8(s.nv_iso_step, step);
        mach.w8(s.nv_auto_iso_min, min_ui);
        mach.w8(s.nv_auto_iso_max, max_ui);
        mach.w8(s.nv_iso, 0); // Auto ISO
        mach.w8(s.nv_minshutter, 0); // stock min shutter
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
        (2, a_bv1), // A @ f/2.8: Tv(50) = thresh - 1/3 < thresh, Tv(100) = thresh + 2/3 >= thresh
        (4, p_bv0), // P: EV(50) < p_thresh, EV(100) >= p_thresh
        (4, p_bv1), // P: EV(50) < p_thresh, EV(100) >= p_thresh
    ] {
        let got = solve(&mut m, &bv_m, ae_mode, 1, 1, 14, bv_q16)?;
        let exp = solve(&mut ms, &bv_s, ae_mode, 1, 2, 14, bv_q16)?;
        if got != exp || got.0 != 0x50000 || got.1 != 2 {
            border_bad.push((ae_mode, bv_q16, got, exp));
        }
    }
    r.eq(
        border_bad,
        vec![],
        "1/3-EV borderline EV (< 1 EV spare): jumps 4.0 -> 5.0 (no ISO 64/80), matches stock",
    );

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
    r.eq(
        dim_bad,
        vec![],
        "dim BV 6.0 (A & P, 1-EV & 1/3-EV): min=50 matches stock Auto-ISO exactly",
    );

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
    r.eq(
        stock_bad,
        vec![],
        "lower limit >= ISO 100: byte-identical to stock across A/P, 1-EV/1/3-EV, BV 6..15",
    );

    // 4. Committed ISO 1 -> capture speed 50 -> IPC cmd 0x20 byte 0x18 (M5 LinLUTs50) & sensor gain 0x01FF
    let (_, idx50, _, _) = solve(&mut m, &bv_m, 2, 1, 1, 14, 12 << 16)?;
    let speed = m.call(s.iso_idx_to_speed, &[idx50 as u32])?;
    let ipc_code = m.call(s.iso_speed_to_m5, &[speed])?;
    let gain = m.call(s.iso_speed_to_gain, &[speed])?;
    // Run the actual M6M capture IPC ISO conversion slice (ldrh r0,[r0,#0x1c]; bl iso_speed_to_m5)
    m.w16(SCRATCH + 0x1C, speed as u16);
    m.run_slice(
        s.ipc_iso_load,
        s.ipc_iso_load + 6,
        100_000,
        STACK.1,
        &[(0, SCRATCH)],
    )?;
    let slice_ipc = m.cpu.r[0];
    r.eq(
        (idx50, speed, ipc_code, slice_ipc, gain),
        (1, 50, 0x18, 0x18, 0x01FF),
        "committed ISO 1 -> speed 50 (EXIF/meta) -> IPC 0x18 (M5 LinLUTs50) & sensor gain 0x01FF",
    );
    Ok(())
}

pub(super) fn check_iso_auto_menu(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    m.load_nv_defaults();

    let auto_tbl = m.menu_table(s.menu_iso_auto)?;
    let auto_ids: Vec<u32> = read_rows_mach(&m, auto_tbl, 8)
        .into_iter()
        .map(crate::verify::MenuRow::id)
        .collect();
    r.eq(
        auto_ids,
        vec![s.menu_iso_min, s.menu_iso_max, stock::MENU_MINSHUTTER],
        "Auto ISO Settings contains [Lower limit, Upper limit, Min Shutter]",
    );
    r.eq(
        b.img.u8(s.nv_defaults + 0x12),
        0,
        "stock NV_DEFAULTS + 0x12 (NV_EXIF_META) defaults to 0 (On)",
    );
    Ok(())
}

pub(super) fn check_qs_autohide(b: &Build, r: &mut Report) -> Result<(), String> {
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

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let st = Rc::new(RefCell::new((0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32))); // (osd_clr, full_draw, bottom_draw, blit, rect, close_sub, bar_bg)
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_osd_clear"), move |_| {
            st.borrow_mut().0 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_qs_draw"), move |_| {
            st.borrow_mut().1 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_qs_draw_bottom"), move |_| {
            st.borrow_mut().2 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_osd_blit"), move |_| {
            st.borrow_mut().3 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_osd_rect"), move |_| {
            st.borrow_mut().4 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_qs_close_sub"), move |_| {
            st.borrow_mut().5 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_qs_draw_bar_bg"), move |_| {
            st.borrow_mut().6 += 1;
            None
        });
    }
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
    r.eq(
        st.borrow().1,
        1,
        "qs_draw_open shows full overview even when remembered slot is Color Mode",
    );

    // 2. D-pad / dial clears overview: every preview item auto-hides, non-preview restores full draw
    let mut preview_ok = true;
    for id in [0x06u32, 0x09, 0x0A, 0x0B, 0x0C, grid_qs, 0x320, 0x32B] {
        m.w32(qs1_up, id);
        m.call(qopen, &[])?; // start from overview so hkey transition triggers initial clear + dpad bar
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qkey, &[0x40])?; // DialRight -> clears overview
        m.call(qdraw, &[])?;
        let c = *st.borrow();
        let bar_ok = if id == 0x32B {
            c.2 == 0 && c.6 == 1
        } else {
            c.2 == 1 && c.6 == 0
        };
        let rect_ok = if id == 0x32B { c.4 == 20 } else { c.4 == 9 }; // borderless right-edge guide: 1 accent bar + 8 mini-cross (+ 11 slider ticks)
        preview_ok &= c.0 == 1 && c.1 == 0 && bar_ok && c.3 >= 4 && rect_ok;
    }
    r.check(
        preview_ok,
        "qs_draw_hook auto-hides all 8 live-preview items with borderless right-edge guide",
    );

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
        let bar_ok = if id == 0x32B {
            c.2 == 0 && c.6 == 1
        } else {
            c.2 == 1 && c.6 == 0
        };
        let rect_ok = if id == 0x32B { c.4 == 19 } else { c.4 == 8 }; // no right-edge accent bar redraw
        dial_skip_ok &= c.0 == 0 && c.1 == 0 && bar_ok && rect_ok;
    }
    r.check(
        dial_skip_ok,
        "qs_draw_hook subsequent dial turns skip full OSD clear & dpad bar (bottom strip only)",
    );

    let mut non_preview_ok = true;
    for id in [0x01u32, 0x03, 0x04, 0x07, 0x08, 0x321, 0x325, 0x32A] {
        m.w32(qs1_up, id);
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qdraw, &[])?;
        let c = *st.borrow();
        non_preview_ok &= c.1 == 1 && c.2 == 0;
    }
    r.check(
        non_preview_ok,
        "qs_draw_hook keeps full QS menu for non-preview items",
    );

    // 3. QS page toggle (key 9) cycles all 4 banks (QS1 -> QS2 -> QS3 -> QS4 -> QS1) and restores overview
    m.w32(qs1_up, 0x09);
    let mut flip_ok = true;
    for _ in 0..4 {
        *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
        m.call(qkey, &[9])?;
        m.call(qdraw, &[])?;
        flip_ok &= st.borrow().1 == 1 && st.borrow().2 == 0;
    }
    r.check(
        flip_ok,
        "QS key (9) cycles QS1 -> QS2 -> QS3 -> QS4 -> QS1 and restores full overview",
    );

    // 3b. Verify 4-bank slot lookup (QS3 & QS4 defaults) on an unstubbed machine with real stock_get_menu_table
    {
        let mut m4 = b.mach(0);
        m4.load_nv_defaults();
        let qs_rows_fn = b.sym("qs_slot_rows_hook");
        let qs_ext_set0 = m4.u32(b.sym("qs_ext_set_fn"));
        let qs_ext_get = b.sym("qs_ext_get");
        let qs3_up = m4.call(qs_rows_fn, &[2, 0])?;
        let qs3_right = m4.call(qs_rows_fn, &[2, 2])?;
        let qs4_up = m4.call(qs_rows_fn, &[3, 0])?;
        let qs4_down = m4.call(qs_rows_fn, &[3, 3])?;
        r.check(
            qs3_up != 0
                && qs3_right != 0
                && qs4_up != 0
                && qs4_down != 0
                && m4.call(qs_ext_get, &[3])? == 0x32B
                && m4.call(qs_ext_get, &[2])? == grid_qs
                && m4.call(qs_ext_get, &[7])? == 0x326
                && m4.call(qs_ext_get, &[4])? == 0x32A,
            "QS3 & QS4 defaults resolve valid menu tables via qs_slot_rows_hook",
        );
        m4.call(qs_ext_set0, &[0x0009])?;
        r.eq(
            m4.call(qs_ext_get, &[0])?,
            0x0009,
            "qs_ext_set_fn[0]/qs_ext_get updates QS3/QS4 slot assignments",
        );
    }

    // 4. hud_qs_preview renders stock grids (1..6) and custom masks (8) in ARGB_FB; qs_close_hook clears ARGB_FB
    let px = |m: &Machine, x: usize, y: usize| m.u16(stock::ARGB_FB + ((y * 640 + x) * 2) as u32);
    m.w8(s.nv_grid, 1); // W4: x=318, y=212, 4px white (0xFFF8)
    m.call(hud_prev, &[])?;
    r.check(
        px(&m, 10, 212) == 0xFFF8 && px(&m, 318, 10) == 0xFFF8 && px(&m, 10, 10) == 0,
        "hud_qs_preview renders stock W4 grid into ARGB_FB",
    );

    m.w8(s.nv_grid, 2); // B4: 2px white + 2px dark shadow
    m.call(hud_prev, &[])?;
    r.check(
        px(&m, 10, 212) == 0xFFF8 && px(&m, 10, 214) == 0x0008,
        "hud_qs_preview renders stock B4 shadow grid into ARGB_FB",
    );

    m.w8(s.nv_grid, 0);
    m.call(b.sym("iq_set_aspect"), &[1])?; // 21:9 aspect mask
    let aspect_qs = stock::MENU_ASPECT | stock::MENU_QS_COPY;
    m.w32(qs1_up, aspect_qs);
    *st.borrow_mut() = (0, 0, 0, 0, 0, 0, 0);
    m.call(qkey, &[2])?;
    m.call(qdraw, &[])?;
    r.eq(
        (st.borrow().1, st.borrow().2),
        (1, 0),
        "D-pad (key 2) keeps full QS overview",
    );
    m.call(qkey, &[0x40])?;
    m.call(qdraw, &[])?;
    r.check(
        px(&m, 10, 10) == 10 && px(&m, 10, 74) == 0xFFFC,
        format!("qs_draw_hook on Aspect Mask ({aspect_qs:#X}) renders 21:9 mask in ARGB_FB"),
    );
    m.call(b.sym("iq_set_aspect"), &[0])?;

    m.call(qclose, &[0])?;
    r.check(
        st.borrow().5 == 1
            && m.rd(stock::ARGB_FB, 640 * 424 * 2)
                .iter()
                .all(|&byte| byte == 0),
        "qs_close_hook clears ARGB_FB and delegates to stock_qs_close_sub",
    );

    m.w16(stock::ARGB_FB, 0xFFFF);
    m.call(hud_clr, &[])?;
    r.check(m.u16(stock::ARGB_FB) == 0, "hud_qs_clear wipes ARGB_FB");
    Ok(())
}

pub(super) fn check_pic_settings_color_effect(b: &Build, r: &mut Report) -> Result<(), String> {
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
        format!(
            "Picture Settings (0x43) Color Effect slider hooks wired at {:#X}",
            s.pic_base
        ),
    );

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let st = Rc::new(RefCell::new((0u32, 0u32, 0u32, 0u32, 0u32))); // (pic_draw, pic_key, lv_refresh, focus_box, osd_commit)
    m.stub_on(b.sym("stock_pic_open"), |_| None);
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_pic_draw"), move |_| {
            st.borrow_mut().0 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_pic_key"), move |_| {
            st.borrow_mut().1 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_lv_refresh"), move |_| {
            st.borrow_mut().2 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_osd_focus_box"), move |_| {
            st.borrow_mut().3 += 1;
            None
        });
    }
    {
        let st = Rc::clone(&st);
        m.stub_on(b.sym("stock_osd_commit"), move |_| {
            st.borrow_mut().4 += 1;
            None
        });
    }
    m.stub_on(b.sym("stock_osd_rect"), |_| None);
    m.stub_on(b.sym("stock_osd_blit"), |_| None);
    m.stub_on(b.sym("stock_text"), |_| Some(0));

    // Open at NV_CM_EFFECT = 0 (pos 5), wrap Up 0 -> 3, step Right x3 -> +3 (raw 3), Cancel (Menu=6) reverts to 0
    m.w32(s.pic_state + 4, 0);
    m.w8(nv_ce, 0);
    m.call(p_open, &[])?;
    m.call(p_key, &[2])?; // Up from 0 -> wraps to row 3
    r.eq(
        m.u32(s.pic_state + 4),
        3,
        "Picture Settings Up from row 0 wraps to row 3 (Color Effect)",
    );
    for _ in 0..3 {
        m.call(p_key, &[5])?; // Right
    }
    r.eq(
        m.u8(nv_ce),
        3,
        "Picture Settings row 3 Right x3 sets NV_CM_EFFECT=+3 live",
    );
    r.check(
        st.borrow().2 >= 3,
        "Picture Settings row 3 adjustment calls stock_lv_refresh live",
    );
    m.call(p_draw, &[])?;
    r.check(
        st.borrow().3 == 1 && st.borrow().4 == 1,
        "pic_draw_hook draws Row 3 focus box and calls stock_osd_commit",
    );
    m.call(p_key, &[6])?; // Menu cancel -> reverts to 0 and delegates to stock_pic_key
    r.eq(
        (m.u8(nv_ce), st.borrow().1),
        (0, 1),
        "Picture Settings Menu cancel reverts NV_CM_EFFECT to orig and delegates",
    );

    // Re-open, step to row 3, Left x5 -> -5 (raw 10), OK (1) commits and delegates
    m.w32(s.pic_state + 4, 0);
    m.call(p_open, &[])?;
    m.call(p_key, &[2])?;
    for _ in 0..6 {
        m.call(p_key, &[4])?; // 6 Left presses clamp cleanly at -5 (raw 10)
    }
    r.eq(
        m.u8(nv_ce),
        10,
        "Picture Settings row 3 Left clamps at -5 (raw 10)",
    );
    m.call(p_key, &[1])?; // OK
    r.eq(
        m.u8(nv_ce),
        10,
        "Picture Settings OK persists NV_CM_EFFECT=-5 (raw 10)",
    );
    Ok(())
}

pub(super) fn check_pocket_lock_and_cm_filter(b: &Build, r: &mut Report) -> Result<(), String> {
    let boot_site = model_addrs(b.img.model).pocket_lock_site;
    r.eq(
        b.img.bl_target(boot_site),
        Some(b.sym("boot_pocket_lock_hook")),
        "BootMain pocket lock BL hook -> boot_pocket_lock_hook",
    );
    let sm = crate::stock::for_model(b.img.model);
    r.eq(
        (
            b.img.bl_target(sm.qs_validate_site),
            b.img.bl_target(sm.upd_validate_site),
        ),
        (
            Some(b.sym("qs_mode_validate_hook")),
            Some(b.sym("fw_upd_validate_hook")),
        ),
        "QS+MODE & Setup > Firmware Update validate BL hooks patched",
    );

    // Pocket Lock boot hook: Off, AEL held, PLAY recovery, retry-pass, and locked power-off
    let mut pm = b.mach(0);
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

    let run_boot = |mach: &mut Machine,
                    lock: u32,
                    mode: u32,
                    seq: &[u32]|
     -> Result<(u32, u32, u32, bool), String> {
        mach.call(b.sym("iq_set_pocket_lock"), &[lock])?;
        boot_mode.set(mode);
        *keys_seq.borrow_mut() = seq.to_vec();
        early_cnt.set(0);
        pwroff_cnt.set(0);
        dly_cnt.set(0);
        let returned = mach
            .call_ext(b.sym("boot_pocket_lock_hook"), &[], &[], 2_000)
            .is_ok();
        Ok((
            early_cnt.get(),
            pwroff_cnt.get(),
            dly_cnt.get().min(2),
            returned,
        ))
    };
    let c_off = run_boot(&mut pm, 0, 0, &[0])?;
    let c_ael = run_boot(&mut pm, 1, 0, &[1u32 << 28])?;
    let c_emerg = run_boot(&mut pm, 1, 0, &[(1u32 << 27) | (1u32 << 19)])?;
    let c_play = run_boot(&mut pm, 1, 1, &[0])?;
    let c_retry = run_boot(&mut pm, 1, 0, &[0, 1u32 << 28])?;
    let c_lock = run_boot(&mut pm, 1, 0, &[0, 0])?;
    r.eq(
        (c_off, c_ael, c_emerg, c_play, c_retry, c_lock),
        (
            (1, 0, 0, true),
            (1, 0, 0, true),
            (1, 0, 0, true),
            (1, 0, 0, true),
            (1, 0, 1, true),
            (0, 1, 2, false),
        ),
        "Pocket Lock: Off/AEL/QS+MODE/PLAY/retry boot cleanly; locked POWER without unlock powers off",
    );

    // safe mode (MENU + DISP across 20 ms debounce) skips custom NOR, zeroes +0x04..+0x13, resets shooting fields, & blinks LED 3x
    let s = b.img.stock();
    let nor_buf = 0xA092_0000u32;
    let nv_dst = s.nv_block;
    let safe_mask = (1u32 << 26) | (1u32 << 31);
    let seed_dirty_nor = |mach: &mut Machine| {
        mach.wr(nor_buf, &[0u8; 0x600]);
        mach.wr(nor_buf + 0x20, b.img.rd(s.nv_defaults, 0x200));
        // dirty custom NVRAM (+0x04..+0x13 incl. MSC USB raw=2 in +0x0E) & extended stock fields
        mach.w8(nor_buf + 0x20 + 0x04, 7);
        mach.w8(nor_buf + 0x20 + 0x0E, 0x80); // MSC
        mach.w8(nor_buf + 0x20 + 0x12, 0x0B); // Electronic shutter + NR off + EXIF off
        mach.w8(nor_buf + 0x20 + 0x28, 9);    // F1 custom mode
        mach.w8(nor_buf + 0x20 + 0x3F, 40);   // custom film
        mach.w8(nor_buf + 0x20 + 0x5B, 7);    // 5-shot bracket
        mach.w8(nor_buf + 0x20 + 0x64, 24);   // +5.0 EV
        mach.w8(nor_buf + 0x20 + 0x77, 7);    // diagonal grid
        mach.w32(nor_buf + 0x20 + 0x108, 0xDEAD_BEEF); // corrupt QS1 slot 0
        // dirty custom NOR records w/ Pocket Lock = 1, DR400, long_exp = 9 & valid CRC-32
        mach.w32(nor_buf + 0x400, stock::CS_MAGIC);
        mach.w32(nor_buf + 0x400 + stock::CS_IQ_CUR_OFF as u32, 0x8024_0200);
        let crc = stock::cs_crc32(&mach.rd(nor_buf + 0x400, stock::CS_CRC_OFF));
        mach.w32(nor_buf + 0x400 + stock::CS_CRC_OFF as u32, crc);
    };

    // transient single-read glitch must NOT trigger Safe Mode (Pocket Lock & DR400 stay loaded); 20 ms ADC margin + 1 debounce
    seed_dirty_nor(&mut pm);
    *keys_seq.borrow_mut() = vec![safe_mask, 0];
    dly_cnt.set(0);
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    let glitch_res = (
        pm.call(b.sym("iq_get_pocket_lock"), &[])?,
        pm.call(b.sym("iq_get_dr_mode"), &[])?,
        pm.u8(nv_dst + 0x3F),
        dly_cnt.get(),
    );

    // debounced MENU + DISP resets defaults, forces EOS USB, clears Pocket Lock, & blinks LED 3x (20 ms ADC margin + 1 debounce + 6 half-blinks)
    seed_dirty_nor(&mut pm);
    *keys_seq.borrow_mut() = vec![safe_mask, safe_mask];
    dly_cnt.set(0);
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    let expected_usb = if b.has_eos() { 2u32 } else { 0u32 };
    let safe_iq = [
        pm.call(b.sym("iq_get_pocket_lock"), &[])?,
        pm.call(b.sym("iq_get_x3f_compat"), &[])?,
        pm.call(b.sym("iq_get_dr_mode"), &[])?,
        pm.call(b.sym("iq_get_long_exp"), &[])?,
        pm.call(b.sym("nv_get_usb_mode"), &[])?,
    ];
    let safe_nv = [
        pm.u8(nv_dst + 0x04),
        pm.u8(nv_dst + 0x12),
        pm.u8(nv_dst + 0x28),
        pm.u8(nv_dst + 0x3F),
        pm.u8(nv_dst + 0x5B),
        pm.u8(nv_dst + 0x64),
        pm.u8(nv_dst + 0x77),
    ];
    let safe_qs_ok = pm.u32(nv_dst + 0x108) == b.img.u32(s.nv_defaults + 0x108);
    let safe_dly = dly_cnt.get();
    // Pocket Lock hook also passes straight through after Safe Mode
    boot_mode.set(0);
    *keys_seq.borrow_mut() = vec![0, 0];
    early_cnt.set(0);
    pwroff_cnt.set(0);
    pm.call(b.sym("boot_pocket_lock_hook"), &[])?;
    r.eq(
        (glitch_res, safe_iq, safe_nv, safe_qs_ok, safe_dly, early_cnt.get(), pwroff_cnt.get()),
        (
            (1, 2, 40, 2),
            [0, 1, 0, 0, expected_usb],
            [0, 0, 3, 3, 0, 9, 0],
            true,
            8,
            1,
            0,
        ),
        "Safe Mode (MENU+DISP): debounced reset clears NOR/custom NVRAM, forces EOS USB & P/Standard, & blinks LED 3x",
    );

    // cold ADC: on hardware the cache reads 0 (= keys 0x24800000) until the first scan lands,
    // so boot keys wait in 4 ms polls for ch0/2/4, capped at 25 polls, then 20 ms margin once data shows up
    let adc_cold = Rc::new(std::cell::Cell::new(0u32));
    {
        let ac = Rc::clone(&adc_cold);
        pm.stub_on(b.sym("stock_adc_read"), move |cpu| {
            let v = if ac.get() > 0 {
                ac.set(ac.get() - 1);
                0
            } else {
                stock::ADC_IDLE[(cpu.r[0] as usize).min(6)] as u32
            };
            cpu.w32(cpu.r[1], v);
            Some(0)
        });
    }
    seed_dirty_nor(&mut pm);
    adc_cold.set(2 * 3); // 2 empty polls of 3 reads
    *keys_seq.borrow_mut() = vec![safe_mask, safe_mask];
    dly_cnt.set(0);
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    let cold_res = (pm.call(b.sym("iq_get_pocket_lock"), &[])?, dly_cnt.get(), adc_cold.get());
    seed_dirty_nor(&mut pm);
    adc_cold.set(u32::MAX);
    keys_seq.borrow_mut().clear();
    dly_cnt.set(0);
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    let dead_res = (pm.call(b.sym("iq_get_pocket_lock"), &[])?, dly_cnt.get());
    adc_cold.set(0);
    r.eq(
        (cold_res, dead_res),
        ((0, 2 + 1 + 1 + 6, 0), (1, 25)),
        "Boot keys wait for the first ADC scan + 20 ms (Safe Mode still fires), & give up after 25 x 4 ms",
    );

    // PLAY-wake snapshot: BootMain sets boot_mode=1 before nv_init_load overwrites M_NV_BLOCK+0x3E4 -> 0;
    // boot_pocket_lock_hook must still bypass on PLAY-wake even when stock_boot_mode_get() returns 0 afterward
    seed_dirty_nor(&mut pm);
    boot_mode.set(1);
    *keys_seq.borrow_mut() = vec![0];
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    boot_mode.set(0); // emulate nv_init_load memcpy from M_NV_DEFAULTS+0x3C4
    *keys_seq.borrow_mut() = vec![0, 0];
    early_cnt.set(0);
    pwroff_cnt.set(0);
    pm.call(b.sym("boot_pocket_lock_hook"), &[])?;
    let play_after_clobber = (early_cnt.get(), pwroff_cnt.get());
    // subsequent POWER-wake (boot_mode=0 at nv_load_copy) must clear boot_play_wake & enforce Pocket Lock
    seed_dirty_nor(&mut pm);
    boot_mode.set(0);
    *keys_seq.borrow_mut() = vec![0];
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    *keys_seq.borrow_mut() = vec![0, 0];
    early_cnt.set(0);
    pwroff_cnt.set(0);
    let pwr_ret = pm.call_ext(b.sym("boot_pocket_lock_hook"), &[], &[], 2_000).is_ok();
    r.eq(
        (play_after_clobber, (early_cnt.get(), pwroff_cnt.get(), pwr_ret)),
        ((1, 0), (0, 1, false)),
        "Pocket Lock PLAY-wake snapshot survives nv_init_load boot_mode overwrite & resets on POWER-wake",
    );
    // Pocket Lock also passes MENU+DISP (Safe Mode) & MENU+RIGHT (stock USB recovery);
    // nv_load_copy skips custom NOR state when QS+MODE is held without LED delay
    let safe_keys = (1u32 << 26) | (1u32 << 31);
    let usb_keys = (1u32 << 26) | (1u32 << 23);
    let emerg_keys = (1u32 << 27) | (1u32 << 19);
    let mut extra_ok = true;
    for k in [safe_keys, usb_keys] {
        seed_dirty_nor(&mut pm);
        boot_mode.set(0);
        *keys_seq.borrow_mut() = vec![0];
        pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
        *keys_seq.borrow_mut() = vec![k];
        early_cnt.set(0);
        pwroff_cnt.set(0);
        pm.call(b.sym("boot_pocket_lock_hook"), &[])?;
        extra_ok &= early_cnt.get() == 1 && pwroff_cnt.get() == 0;
    }
    seed_dirty_nor(&mut pm);
    boot_mode.set(0);
    *keys_seq.borrow_mut() = vec![emerg_keys];
    dly_cnt.set(0);
    pm.call(b.sym("nv_load_copy"), &[nv_dst, nor_buf + 0x20, 0x200])?;
    let emerg_pl = pm.call(b.sym("iq_get_pocket_lock"), &[])?;
    let emerg_dly = dly_cnt.get();
    r.eq(
        (extra_ok, emerg_pl, emerg_dly),
        (true, 0, 1),
        "Pocket Lock passes MENU+DISP & MENU+RIGHT; nv_load_copy skips custom NOR on QS+MODE after the 20 ms ADC margin",
    );

    // Color Mode enable/disable filtering + active-mode & Standard guards
    let mut cm_m = b.mach(0);
    cm_m.load_nv_defaults();
    cm_m.call(b.sym("qs_sanitize_nv"), &[s.nv_block])?;
    let active_cm = Rc::new(std::cell::Cell::new(3u32));
    {
        let ac = Rc::clone(&active_cm);
        cm_m.stub_on(b.sym("stock_get_cm"), move |_| Some(ac.get()));
    }
    let full_tbl = cm_m.call(b.sym("menu_lookup"), &[0x09])?;
    let full_rows = read_rows_mach(&cm_m, full_tbl, 64);
    let n_all = full_rows.len();
    let has_btop = full_rows.iter().any(|row| row.value() == 9 + 11);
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
