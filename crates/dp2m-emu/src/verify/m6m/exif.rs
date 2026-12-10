use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::machine::{Machine, SCRATCH, STACK};

use super::super::{Build, FilmEntry, Report};
use super::{FILM_MODE0, packed_of, paper_nv};

pub(super) fn check_ipc(
    b: &Build,
    r: &mut Report,
    addrs: &BTreeMap<String, u32>,
) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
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
        m.run_slice(
            s.ipc_cmd20,
            s.ipc_cmd20 + 6,
            1_000_000,
            STACK.1,
            &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
        )?;
        if (m.cpu.r[0], m.cpu.r[1]) != (0, 0x3F80_0000) {
            regs_bad.push((cm, cs));
        }
        Ok((m.u8(cmd + 5), m.u8(cmd + 6), m.u32(STACK.1 + 0x04)))
    };

    let mut zero = BTreeMap::new();
    for k in [
        "engine",
        "grain",
        "halation",
        "fill",
        "color_paper",
        "bw_paper",
        "lut_slot",
    ] {
        zero.insert(k, 0u32);
    }

    let mut bad_stock = Vec::new();
    for cm in 0..FILM_MODE0 {
        if pack(cm, 0, &zero)?.0 as u32 != cm {
            bad_stock.push(cm);
        }
    }
    r.eq(
        bad_stock,
        vec![],
        "cmd[5] = stock color modes 0..8 unchanged",
    );

    for cls in 0..5u32 {
        let fs: Vec<&FilmEntry> = b
            .catalog
            .films
            .iter()
            .filter(|f| f.paper_cls == cls)
            .collect();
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
            format!(
                "cmd[5] packed mode, paper class {cls}: {} films x papers {}..{}",
                fs.len(),
                papers[0],
                papers.last().expect("non-empty papers")
            ),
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
                        let exp = cs
                            | ((e | (u32::from(g != 0) << 1) | (u32::from(h != 0) << 2)) << 2)
                            | (fill << 5);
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
    r.eq(
        bad_p1d,
        vec![],
        "cmd[6] + cmd[0x0C] pack 5-state grain/halation levels + engine/fill/cs (200 combos)",
    );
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
                            let exp_p1d = (1u32
                                | ((b0 | (u32::from(g != 0) << 1) | (u32::from(h != 0) << 2)) << 2)
                                | (fill << 5)
                                | 0x80) as u8;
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
    r.eq(
        regs_bad,
        vec![],
        "IPC hook keeps live r1 (1.0f) and returns r0 = 0",
    );

    // ipc_fx23_hook packs NV_CM_EFFECT[7:4] | NV_EXTRA_FX.hdf[2:1] | bool[0]
    if let Some(&ce_addr) = addrs.get("cm_effect") {
        let fx23 = s.ipc_fx23_site;
        let diff_addr = addrs.get("diffusion").copied();
        r.eq(
            b.img.bl_target(fx23),
            Some(b.sym("ipc_fx23_hook")),
            format!("BL @ {fx23:#X} -> ipc_fx23_hook"),
        );
        let mut bad_fx23 = Vec::new();
        for eff in [0u8, 1, 2, 5, 6, 10, 11, 255] {
            m.w8(ce_addr, eff);
            let exp_s = if eff <= 10 { eff } else { 0 };
            for extra in [0x00u8, 0x01, 0x02, 0x03, 0x13, 0x23, 0x73, 0x74, 0x80, 0xD3, 0xF3, 0xF4, 0xFF] {
                if let Some(da) = diff_addr {
                    m.w8(da, extra);
                }
                let exp_d = if diff_addr.is_some() && (extra & 0x7F) <= 0x73 && ((extra >> 2) & 7) <= 4 {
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
        r.eq(
            bad_fx23,
            vec![],
            "ipc_fx23_hook packs (NV_CM_EFFECT << 4) | (hdf << 1) | bool into cmd[0x23]",
        );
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
            m.run_slice(
                s.ipc_cmd20,
                s.ipc_cmd20 + 6,
                1_000_000,
                STACK.1,
                &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
            )?;
            let got = (m.u8(cmd + 0x2E) as u32)
                | ((m.u8(cmd + 0x2F) as u32) << 8)
                | ((m.u8(cmd + 0x30) as u32) << 16);
            let exp = if fmt == 0 {
                0
            } else {
                fmt | (26 << 3) | (4 << 10) | (20 << 14)
            };
            if got != exp {
                bad_qd.push((1u8, fmt, got, exp));
            }
            // Case 2: zeroed meta timestamp -> falls back to stock_rtc_get (2027-11-09)
            m.w16(meta - 0x22, 0);
            m.w8(meta - 0x20, 0);
            m.w8(meta - 0x1F, 0);
            m.wr(cmd, &[0u8; 0x32]);
            m.run_slice(
                s.ipc_cmd20,
                s.ipc_cmd20 + 6,
                1_000_000,
                STACK.1,
                &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
            )?;
            let got_fb = (m.u8(cmd + 0x2E) as u32)
                | ((m.u8(cmd + 0x2F) as u32) << 8)
                | ((m.u8(cmd + 0x30) as u32) << 16);
            let exp_fb = if fmt == 0 {
                0
            } else {
                fmt | (27 << 3) | (11 << 10) | (9 << 14)
            };
            if got_fb != exp_fb {
                bad_qd.push((2u8, fmt, got_fb, exp_fb));
            }
        }
        m.w8(qd_addr, 0);
        r.eq(bad_qd, vec![], "ipc_pack encodes 19-bit quartz date into cmd[0x2E..=0x30] from shutter meta and RTC fallback");
    }

    // lens distortion IPC bit: cmd[0x30] bit 6 (0x40) set iff NV_EXIF_META bit 2 == 1 (Off by default)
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
                    for vig in 0..=3u8 {
                        for qd in [0u8, 2u8, 4u8] {
                            m.w8(nv_efx, (vig << 5) | (qd << 2) | 2u8);
                            for pre in [0x00u8, 0xFFu8] {
                                m.w32(STACK.1 + 0x04, 1);
                                m.w32(STACK.1 + 0x14, meta);
                                m.wr(cmd, &[pre; 0x32]);
                                m.run_slice(
                                    s.ipc_cmd20,
                                    s.ipc_cmd20 + 6,
                                    1_000_000,
                                    STACK.1,
                                    &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
                                )?;
                                let c30 = m.u8(cmd + 0x30);
                                let ipc_w = (m.u8(cmd + 0x2E) as u32)
                                    | ((m.u8(cmd + 0x2F) as u32) << 8)
                                    | ((c30 as u32) << 16);
                                let exp_qd = if qd == 0 {
                                    0
                                } else {
                                    (qd as u32) | (26 << 3) | (4 << 10) | (20 << 14)
                                };
                                let exp_dist_on = u32::from(dist);
                                let exp_w = exp_qd | ((vig as u32) << 19) | (exp_dist_on << 22);
                                let exp_c30_bit6 = if dist == 1 { 0x40 } else { 0x00 };
                                let got_cs = m.u32(STACK.1 + 0x04);
                                let exp_cs = 1u32 | (2u32 << 4) | (1u32 << 6); // adobe=1, gl=3-1=2, hl=2-1=1
                                if ipc_w != exp_w
                                    || (c30 & 0x40) != exp_c30_bit6
                                    || (c30 & 0xA0) != 0
                                    || got_cs != exp_cs
                                {
                                    bad_dist.push((dist, vig, qd, pre, ipc_w, exp_w, got_cs));
                                }
                            }
                        }
                    }
                }
            }
        }
        // corrupt NV_EXIF_META (> 0x8F) and invalid NV_EXTRA_FX sanitize to 0 while valid Cached bit7 preserves vignette
        for (bad_em, raw_efx, exp_vig) in [
            (0x94u8, 0x60u8, 3u8),
            (0xFFu8, 0xA0u8, 1u8),
            (0x00u8, 0xC0u8, 2u8),
            (0x00u8, 0x74u8, 0u8),
            (0x00u8, 0xF4u8, 0u8),
            (0xFFu8, 0xFFu8, 0u8),
        ] {
            m.w8(nv_em, bad_em);
            m.w8(nv_efx, raw_efx);
            m.w32(STACK.1 + 0x04, 0);
            m.w32(STACK.1 + 0x14, meta);
            m.wr(cmd, &[0xFFu8; 0x32]);
            m.run_slice(
                s.ipc_cmd20,
                s.ipc_cmd20 + 6,
                1_000_000,
                STACK.1,
                &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
            )?;
            let c30 = m.u8(cmd + 0x30);
            if (c30 & 0xE0) != 0 || ((c30 >> 3) & 3) != exp_vig {
                bad_dist.push((
                    bad_em,
                    raw_efx,
                    0,
                    0xFF,
                    c30 as u32,
                    u32::from(exp_vig) << 3,
                    0,
                ));
            }
        }
        m.w8(nv_em, 0);
        m.w8(nv_efx, 0);
        m.w8(addrs["grain"], 0);
        m.w8(addrs["halation"], 0);
        m.w8(addrs["fill"], 0);
        r.eq(bad_dist, vec![], "ipc_pack sets/clears cmd[0x30] bit 6 for Lens Distortion without disturbing vignette, quartz date, or other IPC fields");
    }

    // HW IQ settings round-trip & IPC cmd[0x31..=0x34] packing
    if b.has_all(&[
        "iq_get_chroma_nr",
        "iq_set_chroma_nr",
        "iq_set_luma_nr",
        "iq_set_sharp_mode",
        "iq_set_dr_mode",
        "iq_pipe_word",
        "iq_set_dr_knee",
        "iq_set_dr_shape",
        "iq_set_dr_limit",
    ]) {
        let mut bad_iq = Vec::new();
        m.w16(meta - 0x64, 400); // ISO 400 so DR200 (1) and DR400 (2) both pass ISO gating
        // drp = DR+ knee [2:0] | shape [4:3] | limit [6:5], sent as cmd[0x34] whatever the DR mode
        for (c, l, sh, dr, drp) in [
            (0u32, 0, 0, 0, 0u32),
            (1, 2, 3, 1, 0x75),
            (3, 1, 2, 2, 0x4B),
            (2, 3, 1, 0, 0x18),
            (1, 1, 1, 3, 0x7F),
            (3, 2, 0, 4, 0x01),
            (2, 0, 3, 5, 0x60),
        ] {
            m.call(b.sym("iq_set_chroma_nr"), &[c])?;
            m.call(b.sym("iq_set_luma_nr"), &[l])?;
            m.call(b.sym("iq_set_sharp_mode"), &[sh])?;
            m.call(b.sym("iq_set_dr_mode"), &[dr])?;
            m.call(b.sym("iq_set_dr_knee"), &[drp & 7])?;
            m.call(b.sym("iq_set_dr_shape"), &[(drp >> 3) & 3])?;
            m.call(b.sym("iq_set_dr_limit"), &[drp >> 5])?;
            let exp_w = c | (l << 2) | (sh << 4);
            // DR100+/DR200+/DR400+ (3/4/5) pack as dr_shift 0/1/2 plus cmd[0x32] bit 0
            let exp_c31 = exp_w | ([0, 1, 2, 0, 1, 2][dr as usize] << 6);
            let exp_c32 = u32::from(dr >= 3);
            let got_w = m.call(b.sym("iq_pipe_word"), &[])?;
            let got_g = (
                m.call(b.sym("iq_get_chroma_nr"), &[])?,
                m.call(b.sym("iq_get_luma_nr"), &[])?,
                m.call(b.sym("iq_get_sharp_mode"), &[])?,
                m.call(b.sym("iq_get_dr_mode"), &[])?,
            );
            m.wr(meta + 0x1D, &[1u8, 3u8]);
            m.w32(STACK.1 + 0x04, 0);
            m.w32(STACK.1 + 0x14, meta);
            m.wr(cmd, &[0xAAu8; 0x36]);
            m.run_slice(
                s.ipc_cmd20,
                s.ipc_cmd20 + 6,
                1_000_000,
                STACK.1,
                &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
            )?;
            let c31 = m.u8(cmd + 0x31) as u32;
            let c32 = m.u8(cmd + 0x32) as u32;
            let c33 = m.u8(cmd + 0x33) as u32;
            let c34 = m.u8(cmd + 0x34) as u32;
            if got_w != exp_w
                || got_g != (c, l, sh, dr)
                || c31 != exp_c31
                || c32 != exp_c32
                || c33 != 0
                || c34 != drp
            {
                bad_iq.push((exp_c31, got_w, c31, c32, c33, c34));
            }
        }
        for sym in [
            "iq_set_chroma_nr",
            "iq_set_luma_nr",
            "iq_set_sharp_mode",
            "iq_set_dr_mode",
            "iq_set_dr_knee",
            "iq_set_dr_shape",
            "iq_set_dr_limit",
        ] {
            m.call(b.sym(sym), &[0])?;
        }
        r.eq(bad_iq, vec![], "HW IQ getters/setters round-trip and pack into cmd[0x31], DR+ fit into cmd[0x32] bit 0, cmd[0x33]=0, DR+ params into cmd[0x34]");
    }

    if let Some(&sc_addr) = addrs.get("saved_crop") {
        // reset grain/halation to 0 before checking crop_mode bits cleanly
        m.w8(addrs["grain"], 0);
        m.w8(addrs["halation"], 0);
        let mut bad_crop = Vec::new();
        for sc in [0u8, 1u8] {
            m.w8(sc_addr, sc);
            for aspect in 0u32..=6 {
                m.call(b.sym("iq_set_aspect"), &[aspect])?;
                for cs in [1u32, 2u32] {
                    let adobe = u32::from(cs == 2);
                    m.wr(meta + 0x1D, &[cs as u8, f0.cm as u8]);
                    m.w32(STACK.1 + 0x04, adobe);
                    m.w32(STACK.1 + 0x14, meta);
                    m.wr(cmd, &[0u8; 8]);
                    m.run_slice(
                        s.ipc_cmd20,
                        s.ipc_cmd20 + 6,
                        1_000_000,
                        STACK.1,
                        &[(0, 0x55), (1, 0x3F80_0000), (4, cmd)],
                    )?;
                    let got = m.u32(STACK.1 + 0x04);
                    let exp = adobe | (if sc == 1 { aspect << 1 } else { 0 });
                    if got != exp {
                        bad_crop.push((sc, aspect, cs, got, exp));
                    }
                }
            }
        }
        m.w8(sc_addr, 0);
        m.call(b.sym("iq_set_aspect"), &[0])?;
        r.eq(bad_crop, vec![], "cmd[0x0C] staging slot encodes (crop_mode << 1) | adobe_bit only when Saved Photo = Match LV Mask");
    }
    Ok(())
}

pub(super) fn check_makernote(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    let (sp, rec, txt) = (STACK.1 - 0x200, SCRATCH, SCRATCH + 0x100);
    let mut cms: Vec<u32> = vec![0, 1, 2, 3, 4];
    cms.extend(b.catalog.films.iter().map(|f| f.cm));
    let mut bad = Vec::new();
    for cm in cms {
        m.w8(rec + 0x8E, cm as u8);
        m.run_slice(
            s.mn_switch_setup,
            s.mn_switch_setup + 0x4A,
            1_000_000,
            sp,
            &[(7, rec + 0x80)],
        )?;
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

    // X3F Compatibility Mode: On (1) writes "Standard" inside x3f_save for custom films while keeping stock modes & standalone JPG film tags intact
    let film_cm = b.catalog.films[0].cm;
    let film_exp3d = format!("Film {:02}", film_cm - FILM_MODE0);
    let film_exp59: String = b.catalog.strings[(film_cm - FILM_MODE0) as usize].chars().take(15).collect();
    let x3f_active = b.sym("x3f_compat_active");
    let seen_flag: Rc<Cell<u8>> = Rc::new(Cell::new(0xFF));
    {
        let sf = Rc::clone(&seen_flag);
        m.stub_on(s.x3f_save_fn, move |cpu| {
            sf.set(cpu.r8(x3f_active));
            Some(0)
        });
    }
    let run_mn = |m: &mut Machine, cm: u32| -> Result<(Vec<u8>, Vec<u8>), String> {
        m.w8(rec + 0x8E, cm as u8);
        m.run_slice(s.mn_switch_setup, s.mn_switch_setup + 0x4A, 1_000_000, sp, &[(7, rec + 0x80)])?;
        Ok((m.rd(s.mn_tag_3d, 11), m.rd(s.mn_tag_59, 16)))
    };

    // Off (0): x3f_save_hook leaves x3f_compat_active == 0
    m.call(b.sym("iq_set_x3f_compat"), &[0])?;
    m.run_slice(s.x3f_save_site, s.x3f_save_site + 4, 100_000, sp, &[(0, SCRATCH)])?;
    let flag_when_off = seen_flag.get();
    let after_off = m.u8(x3f_active);

    // On (1): x3f_save_hook sets x3f_compat_active = 1 inside stock_x3f_save & clears to 0 on return
    m.call(b.sym("iq_set_x3f_compat"), &[1])?;
    m.run_slice(s.x3f_save_site, s.x3f_save_site + 4, 100_000, sp, &[(0, SCRATCH)])?;
    let flag_when_on = seen_flag.get();
    let after_on = m.u8(x3f_active);

    // mn_cm_hook while active: custom film -> "Standard", stock Vivid -> "Vivid"
    m.w8(x3f_active, 1);
    let (x3f_film_3d, x3f_film_59) = run_mn(&mut m, film_cm)?;
    let (x3f_vivid_3d, x3f_vivid_59) = run_mn(&mut m, 4)?;
    // cleared (standalone JPG save): custom film still gets "Film NN" + film name
    m.w8(x3f_active, 0);
    let (jpg_film_3d, jpg_film_59) = run_mn(&mut m, film_cm)?;
    m.call(b.sym("iq_set_x3f_compat"), &[0])?;

    r.check(
        flag_when_off == 0
            && after_off == 0
            && flag_when_on == 1
            && after_on == 0
            && x3f_film_3d.starts_with(b"Standard")
            && x3f_film_59.starts_with(b"Standard")
            && x3f_vivid_3d.starts_with(b"Vivid")
            && x3f_vivid_59.starts_with(b"Vivid")
            && jpg_film_3d.starts_with(film_exp3d.as_bytes())
            && jpg_film_59.starts_with(film_exp59.as_bytes()),
        "X3F Compatibility Mode: x3f_save_hook brackets active flag, maps custom films -> Standard, keeps stock modes & JPG film tags",
    );
    Ok(())
}

pub(super) fn check_exif_dims(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = b.mach(0);
    let sp = STACK.1 - 0x200;
    let job = SCRATCH;
    let buf = SCRATCH + 0x200;

    // stub both stock jpg savers so we run the patched BLs at jpg_save1_site & jpg_save2_site
    let calls: Rc<RefCell<Vec<(u32, u16, u16)>>> = Rc::new(RefCell::new(Vec::new()));
    for (tag, target) in [(1u32, s.jpg_save1_fn), (2u32, s.jpg_save2_fn)] {
        let c = Rc::clone(&calls);
        m.stub_on(target, move |cpu| {
            let j = cpu.r[0];
            c.borrow_mut()
                .push((tag, cpu.r16(j + 0x1C), cpu.r16(j + 0x1E)));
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
        v.extend_from_slice(&[
            0xFF, 0xDB, 0x00, 0x0B, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x11, 0x11, 0x22,
        ]);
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
        (
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            1u32,
            make_jpeg(true, 0xC0, 4704, 2640),
            (4704u16, 2640u16),
            "save1 SOI+decoy DQT+SOF0 4704x2640",
        ),
        (
            s.jpg_save2_site,
            s.jpg_save2_site + 4,
            2u32,
            make_jpeg(false, 0xC0, 3136, 3136),
            (3136u16, 3136u16),
            "save2 no-SOI+SOF0 3136x3136",
        ),
        (
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            1u32,
            make_jpeg(true, 0xC1, 3648, 3136),
            (3648u16, 3136u16),
            "save1 SOF1 extended 3648x3136",
        ),
        (
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            1u32,
            make_jpeg(true, 0xC2, 4192, 3136),
            (4192u16, 3136u16),
            "save1 SOF2 progressive 4192x3136",
        ),
        (
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            1u32,
            vec![
                0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x07, 0xE0, 0x12,
                0x60,
            ],
            (4704u16, 3136u16),
            "save1 malformed segment len<2 keeps stock",
        ),
        (
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            1u32,
            vec![0u8; 32],
            (4704u16, 3136u16),
            "save1 non-JPEG keeps stock 4704x3136",
        ),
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
        r.eq(
            calls.borrow().clone(),
            vec![(tag, exp_w, exp_h)],
            format!("exif dims: {label}"),
        );
    }

    // stock exif_dim_slice writes synced meta+4/+6 to exif PixelX/YDimension
    m.w32(sp + 0x14, s.exif_meta_base);
    m.w16(job + 0x1C, 3136);
    m.w16(job + 0x1E, 2640);
    m.w32(s.exif_dim_x, 0);
    m.w32(s.exif_dim_y, 0);
    m.run_slice(
        s.exif_dim_slice.0,
        s.exif_dim_slice.1,
        10_000,
        sp,
        &[(5, job + 0x18)],
    )?;
    r.eq(
        (m.u32(s.exif_dim_x), m.u32(s.exif_dim_y)),
        (3136, 2640),
        "stock EXIF slice writes synced PixelX/YDimension",
    );
    Ok(())
}

pub(super) fn check_exif_metadata(
    b: &Build,
    r: &mut Report,
    addrs: &BTreeMap<String, u32>,
) -> Result<(), String> {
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
    r.eq(
        b.img.bl_target(s.app1_srgb_site),
        Some(app1_fn),
        "BL @ app1_srgb_site -> app1_len_hook",
    );
    r.eq(
        b.img.bl_target(s.app1_argb_site),
        Some(app1_fn),
        "BL @ app1_argb_site -> app1_len_hook",
    );
    r.eq(
        b.img.bl_target(s.save1_pad32_site),
        Some(pad32_fn),
        "BL @ save1_pad32_site -> save1_pad32_hook",
    );

    let mut m = b.mach(0);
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
        *pe.borrow_mut() = if rem == 0 {
            cur_pos
        } else {
            cur_pos + align - rem
        };
        Some(0)
    });

    m.stub_on(s.jpg_save1_fn, |_| Some(0));
    let o2 = Rc::clone(&obs);
    m.stub_on(s.jpg_save2_fn, move |cpu| {
        *o2.borrow_mut() = read_obs(&|va| cpu.r32(va), &|va, n| {
            (0..n).map(|i| cpu.r8(va + i)).collect()
        });
        Some(0)
    });

    let make_sof0_jpg = |w: u16, h: u16| -> Vec<u8> {
        vec![
            0xFF,
            0xD8,
            0xFF,
            0xC0,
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
            0xFF,
            0xDA,
            0x00,
            0x08,
            1,
            0,
            0,
            0,
            0,
            0,
        ]
    };

    let job = SCRATCH;
    let jpg_buf = SCRATCH + 0x200;
    let exif_prep = b.sym("exif_prepare");
    let exif_rest = b.sym("exif_restore");

    // run full save1 sequence: hook wrapper restore check, then direct prepare/hooks/restore to inspect APP1
    let run_save1 = |m: &mut Machine,
                     cm: u32,
                     w: u16,
                     h: u16,
                     thumb: u32,
                     prev_ptr: u32,
                     prev_len: u32,
                     ts: &[u8; 8]|
     -> Result<(u32, SaveObs), String> {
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

        m.run_slice(
            s.jpg_save1_site,
            s.jpg_save1_site + 4,
            200_000,
            sp,
            &[(0, job)],
        )?;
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
        snap.app1_len = m.call(
            app1_fn,
            &[0x1378, thumb, if prev_ptr != 0 { prev_len } else { 0 }],
        )? as u16;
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
            return Err(format!(
                "APP1_len mismatch: padded_end={} vs 2+app1_len={}",
                snap.padded_end,
                2 + snap.app1_len as u32
            ));
        }
        if !snap.padded_end.is_multiple_of(32) {
            return Err(format!("APP1 end {} not 32B aligned", snap.padded_end));
        }
        if snap.srgb_cnt != snap.argb_cnt || snap.srgb_off != snap.argb_off {
            return Err("sRGB and aRGB ImageDescription entries diverged".into());
        }
        if snap.srgb_off & 1 != 0 || snap.uc_off & 1 != 0 {
            return Err(format!(
                "odd TIFF offset: desc={:#x} uc={:#x}",
                snap.srgb_off, snap.uc_off
            ));
        }
        let mut app1 = vec![0u8; raw_end as usize];
        app1.extend_from_slice(&snap.tail_bytes);
        app1.resize(snap.padded_end as usize, 0);
        let d0 = (0x0C + snap.srgb_off) as usize;
        let d1 = d0 + snap.srgb_cnt as usize;
        let u0 = (0x0C + snap.uc_off) as usize;
        let u1 = u0 + snap.uc_cnt as usize;
        if d0 < raw_end as usize || d1 > app1.len() || u0 < d1 || u1 > app1.len() {
            return Err(format!(
                "out-of-bounds or overlapping TIFF values: raw_end={raw_end:#x} d=[{d0:#x},{d1:#x}) u=[{u0:#x},{u1:#x}) len={:#x}",
                app1.len()
            ));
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
        mode == 0
            && st.tail_bytes.is_empty()
            && st.fill_num == 0
            && st.fill_den == 10
            && st.srgb_cnt == 32
            && st.uc_cnt == 44,
        "EXIF: pure stock shot bypasses patching (stock template, X3FillLight=0, zero tail bytes)",
    );

    // stock color mode (Vivid=4) + custom FX (odd thumb_len, prev_len == 0 -> pad0 = 1)
    m.w8(addrs["grain"], 2);
    m.w8(addrs["fill"], 1);
    m.w8(s.nv_block + 0x13, 2);
    let raw2 = 0x1378 + 0x2401;
    let (mode2, st2) = run_save1(
        &mut m,
        4,
        4704,
        2016,
        0x2401,
        0,
        0,
        &[1, 2, 3, 4, 5, 6, 7, 8],
    )?;
    let (d2, u2) = parse_tail(raw2, &st2)?;
    r.check(
        mode2 == 1
            && d2 == "Vivid | Grain Low | HDF 1/4 | Fill +0.5 | 21:9"
            && u2 == d2
            && st2.fill_num == 5
            && st2.fill_den == 10,
        format!("EXIF: stock cm + custom FX (odd thumb, prev=0): '{d2}', X3FillLight=5/10"),
    );

    // all 10 settings on color negative film (odd thumb + odd prev -> pad0 = 1)
    let neg_f = b
        .catalog
        .films
        .iter()
        .find(|f| f.paper_cls == 1)
        .ok_or("no color neg film")?;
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
    let (mode3, st3) = run_save1(
        &mut m,
        neg_f.cm,
        4704,
        2640,
        0x2401,
        0xA200_0000,
        0x3501,
        &[9; 8],
    )?;
    let (d3, u3) = parse_tail(raw3, &st3)?;
    let p8_name = &b.catalog.strings[(b.cat("EXIF_STR_COLOR_PAPER0") + 7) as usize];
    let qd2_name = &b.catalog.strings[(b.cat("EXIF_STR_QDATE0") + 1) as usize];
    let exp3 = format!(
        "{neg_name} | {p8_name} | 3D Spectral | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5 | Date {qd2_name} | 16:9"
    );
    r.check(
        mode3 == 1 && d3 == exp3 && u3 == exp3 && st3.fill_num == -5 && st3.fill_den == 10,
        format!("EXIF: all 10 settings tail-of-APP1 ({} chars, odd prev): exact match + X3FillLight=-5/10", d3.len()),
    );

    // raw negative suppresses engine + quartz date; flat scan omits engine only
    m.w8(addrs["color_paper"], 10);
    let raw4 = 0x1378 + 0x2400;
    let (_, st4) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[4; 8])?;
    let (d4, _) = parse_tail(raw4, &st4)?;
    let exp4 = format!(
        "{neg_name} | Raw Negative | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5"
    );
    r.eq(
        d4,
        exp4,
        "EXIF: Raw Negative shows 'Raw Negative' and suppresses Engine & Quartz Date",
    );

    m.w8(addrs["color_paper"], 9);
    let (_, st4b) = run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[5; 8])?;
    let (d4b, _) = parse_tail(raw4, &st4b)?;
    let exp4b = format!(
        "{neg_name} | Flat Scan | Eff -1.0 | Grain High | Halo High | HDF 1/2 | Fill -0.5 | Date {qd2_name}"
    );
    r.eq(
        d4b,
        exp4b.clone(),
        "EXIF: Flat Scan shows 'Flat Scan', suppresses Engine, keeps Quartz Date",
    );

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
    m.run_slice(
        s.jpg_save2_site,
        s.jpg_save2_site + 4,
        200_000,
        sp,
        &[(0, job)],
    )?;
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
        m.run_slice(
            s.ipc_cmd20,
            s.ipc_cmd20 + 6,
            100_000,
            sp,
            &[(0, 0x55), (1, 0x3F80_0000), (4, ipc_cmd)],
        )?;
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
    let fp709 = b
        .catalog
        .films
        .iter()
        .find(|f| f.packed == b.cat("PACKED_FP0") + 4)
        .ok_or("no 709 Look film")?;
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
    let (mode_off_all, st_off_all) =
        run_save1(&mut m, neg_f.cm, 4704, 3136, 0x2400, 0, 0, &[13; 8])?;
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

pub(super) fn check_qv_and_pb_crop(
    b: &Build,
    r: &mut Report,
    nv_saved_crop: u32,
) -> Result<(), String> {
    type QvCall = (u32, u32, u32, u32, u32);
    type ResizeCall = (u16, u16, u16, u32, u32, u32);
    let s = b.img.stock();
    let qv_fn = b.sym("qv_crop_fill");
    let qv_crop_site = s.qv_crop_sites[1];
    for site in s.qv_crop_sites {
        r.eq(
            b.img.bl_target(site),
            Some(qv_fn),
            format!("BL @ {site:#x} -> qv_crop_fill (post-capture QV)"),
        );
    }
    // live view frame renderers hook lv_duotone_hook (tear-free 2-color DuoTone before DISP flip)
    let lv_duo_fn = b.sym("lv_duotone_hook");
    for site in s.lv_duotone_sites {
        r.eq(
            b.img.bl_target(site),
            Some(lv_duo_fn),
            format!("BL @ {site:#x} -> lv_duotone_hook (LV DuoTone)"),
        );
    }
    for site in s.pb_hires_sites {
        r.eq(
            b.img.bl_target(site),
            Some(b.sym("pb_hires_resize")),
            format!("BL @ {site:#x} -> pb_hires_resize"),
        );
    }

    let mut m = b.mach(0);
    m.load_nv_defaults();
    let sp = STACK.1 - 0x400;

    // quick-preview crop matte: stub stock_qv_black and exercise all 5 masks + off
    let qv_calls: Rc<RefCell<Vec<QvCall>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let c = Rc::clone(&qv_calls);
        m.stub_on(s.qv_black_fn, move |cpu| {
            let p = cpu.r[0];
            c.borrow_mut().push((
                cpu.r32(p),
                cpu.r32(p + 4),
                cpu.r32(p + 8),
                cpu.r[1],
                cpu.r[2],
            ));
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
    m.call(b.sym("iq_set_aspect"), &[1])?;
    m.run_slice(
        qv_crop_site,
        qv_crop_site + 4,
        100_000,
        sp,
        &[(0, planes), (1, 640), (2, 54)],
    )?;
    r.eq(
        qv_calls.borrow().clone(),
        vec![(
            qv_y0 + 0x4_2900,
            qv_cb0 + 0x1_0A40,
            qv_cr0 + 0x1_0A40,
            640,
            54,
        )],
        "qv_crop_fill off calls stock_qv_black",
    );
    r.eq(
        (m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)),
        (0x55, 0x33, 0xCC),
        "qv_crop_fill off leaves active frame untouched",
    );

    // all 5 crop modes (21:9, 16:9, 1:1, 7:6, 4:3)
    m.w8(nv_saved_crop, 1);
    for (grid, vert, s, label) in [
        (1u32, false, 74u32, "21:9"),
        (2, false, 32, "16:9"),
        (3, true, 108, "1:1"),
        (4, true, 70, "7:6"),
        (5, true, 38, "4:3"),
    ] {
        reset_qv(&mut m);
        qv_calls.borrow_mut().clear();
        m.call(b.sym("iq_set_aspect"), &[grid])?;
        m.run_slice(
            qv_crop_site,
            qv_crop_site + 4,
            2_000_000,
            sp,
            &[(0, planes), (1, 640), (2, 54)],
        )?;
        let ok = if vert {
            let rx = 640 - s;
            let bar_y = m.u8(qv_y0) == 0
                && m.u8(qv_y0 + s - 1) == 0
                && m.u8(qv_y0 + 425 * 640 + rx) == 0
                && m.u8(qv_y0 + 425 * 640 + 639) == 0;
            let live_y = m.u8(qv_y0 + s) == 0x55
                && m.u8(qv_y0 + rx - 1) == 0x55
                && m.u8(qv_y0 + 425 * 640 + s) == 0x55
                && m.u8(qv_y0 + 425 * 640 + rx - 1) == 0x55;
            let bar_c = m.u8(qv_cb0) == 0x80
                && m.u8(qv_cr0 + (s / 2) - 1) == 0x80
                && m.u8(qv_cb0 + 212 * 320 + rx / 2) == 0x80
                && m.u8(qv_cr0 + 212 * 320 + 319) == 0x80;
            let live_c = m.u8(qv_cb0 + s / 2) == 0x33 && m.u8(qv_cr0 + rx / 2 - 1) == 0xCC;
            bar_y && live_y && bar_c && live_c
        } else {
            let by = 426 - s;
            let bar_y = m.u8(qv_y0) == 0
                && m.u8(qv_y0 + (s - 1) * 640 + 639) == 0
                && m.u8(qv_y0 + by * 640) == 0
                && m.u8(qv_y0 + 425 * 640 + 639) == 0;
            let live_y =
                m.u8(qv_y0 + s * 640) == 0x55 && m.u8(qv_y0 + (by - 1) * 640 + 639) == 0x55;
            let bar_c = m.u8(qv_cb0) == 0x80
                && m.u8(qv_cr0 + (s / 2 - 1) * 320 + 319) == 0x80
                && m.u8(qv_cb0 + (by / 2) * 320) == 0x80
                && m.u8(qv_cr0 + 212 * 320 + 319) == 0x80;
            let live_c = m.u8(qv_cb0 + (s / 2) * 320) == 0x33
                && m.u8(qv_cr0 + (by / 2 - 1) * 320 + 319) == 0xCC;
            bar_y && live_y && bar_c && live_c
        };
        r.check(
            ok && qv_calls.borrow().len() == 1,
            format!("qv_crop_fill {label} (grid={grid}, bar={s})"),
        );
    }

    // DuoTone 2-color Quick View chroma pass (uncropped, cropped, strength -5/+5, non-DuoTone no-op, insn budget)
    if let Some(df) = b.catalog.films.iter().find(|f| f.paper_cls == 4) {
        let nv_duo = s.nv_block + 0x11; // NV_DUOTONE_PAL
        let nv_ce = s.nv_block + 0x10; // NV_CM_EFFECT
        let lut_va = b.sym("dp2m_duotone_lut");
        let lut_bytes = b.img.rd(lut_va, 8 * 17 * 2);
        let knot = |pal: usize, k: usize| -> (i32, i32) {
            let off = (pal * 17 + k) * 2;
            (lut_bytes[off] as i8 as i32, lut_bytes[off + 1] as i8 as i32)
        };
        let exp_cbcr = |pal: usize, y: usize, alpha: i32, scale: bool| -> (u8, u8) {
            let k = (y >> 4).min(15);
            let s_idx = y & 15;
            let t = if k == 15 && s_idx == 15 {
                16
            } else {
                s_idx as i32
            };
            let (cb0, cr0) = knot(pal, k);
            let (cb1, cr1) = knot(pal, k + 1);
            let mut dcb = cb0 + (((cb1 - cb0) * t + 8) >> 4);
            let mut dcr = cr0 + (((cr1 - cr0) * t + 8) >> 4);
            if scale {
                dcb = (dcb * alpha + 128) >> 8;
                dcr = (dcr * alpha + 128) >> 8;
            }
            (
                (128 + dcb.clamp(-127, 127)) as u8,
                (128 + dcr.clamp(-127, 127)) as u8,
            )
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
                ybuf[r0] = 32;
                ybuf[r0 + 1] = 32;
                ybuf[r0 + 2] = 224;
                ybuf[r0 + 3] = 224;
            }
            for row in 2..4 {
                let r0 = row * 640;
                ybuf[r0] = 40;
                ybuf[r0 + 1] = 40;
                ybuf[r0 + 2] = 255;
                ybuf[r0 + 3] = 255;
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
        let (_, duo_insns) = m
            .cpu
            .call(qv_fn | 1, &[planes, 640, 54], &[], sp, 3_000_000)?;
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
        r.check(
            duo_insns < 1_500_000,
            format!("qv_crop_fill DuoTone 640x426 insn budget ({duo_insns} < 1.5M)"),
        );

        // 2. DuoTone #1 cropped (21:9): interior gets 2-color gradient, top/bottom bars stay Y=0, Cb=0x80, Cr=0x80
        m.w8(nv_saved_crop, 1);
        m.call(b.sym("iq_set_aspect"), &[1])?; // 21:9 (74px top/bottom bars)
        write_duo_y(&mut m);
        m.run_slice(
            qv_crop_site,
            qv_crop_site + 4,
            3_000_000,
            sp,
            &[(0, planes), (1, 640), (2, 54)],
        )?;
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
        m.call(b.sym("iq_set_aspect"), &[0])?;
        for (str_nv, alpha, lbl) in [(10u8, 64i32, "-5"), (5u8, 384i32, "+5")] {
            m.w8(nv_ce, str_nv);
            write_duo_y(&mut m);
            m.run_slice(
                qv_crop_site,
                qv_crop_site + 4,
                3_000_000,
                sp,
                &[(0, planes), (1, 640), (2, 54)],
            )?;
            let (ecb_dk, ecr_dk) = exp_cbcr(0, 32, alpha, true);
            let (ecb_br, ecr_br) = exp_cbcr(0, 224, alpha, true);
            r.eq(
                (
                    m.u8(qv_cb0 + 100 * 320 + 10),
                    m.u8(qv_cr0 + 100 * 320 + 10),
                    m.u8(qv_cb0 + 100 * 320 + 200),
                    m.u8(qv_cr0 + 100 * 320 + 200),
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
            m.run_slice(
                qv_crop_site,
                qv_crop_site + 4,
                200_000,
                sp,
                &[(0, planes), (1, 640), (2, 54)],
            )?;
            r.eq(
                (m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)),
                (0x55, 0x33, 0xCC),
                format!(
                    "qv_crop_fill non-DuoTone cm={} crop=0 leaves Y/Cb/Cr untouched",
                    cf.cm
                ),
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
        let (_, lv_duo_insns) =
            m.cpu
                .call(lv_duo_fn | 1, &[planes, 640, 54], &[], sp, 1_000_000)?;
        r.eq(
            (
                m.u8(qv_y0), m.u8(qv_cb0 + 100 * 320 + 10), m.u8(qv_cr0 + 100 * 320 + 10),
                m.u8(qv_cb0 + 100 * 320 + 200), m.u8(qv_cr0 + 100 * 320 + 200),
            ),
            (32, cb_dk, cr_dk, cb_br, cr_br),
            format!("lv_duotone_hook DuoTone #1: exact 2-color shadow/highlight chroma & no QV crop bars ({lv_duo_insns} insns)"),
        );
        r.check(
            lv_duo_insns < 450_000,
            format!("lv_duotone_hook cached-LUT LV budget ({lv_duo_insns} < 450k)"),
        );

        // DISP == 3 (LCD Off): lv_duotone_hook must skip chroma pass
        m.w8(nv_disp, 3);
        write_duo_y(&mut m);
        m.run_slice(
            lv_duo_site,
            lv_duo_site + 4,
            200_000,
            sp,
            &[(0, planes), (1, 640), (2, 54)],
        )?;
        r.eq(
            (
                m.u8(qv_cb0 + 100 * 320 + 10),
                m.u8(qv_cr0 + 100 * 320 + 200),
            ),
            (0x80, 0x80),
            "lv_duotone_hook skips chroma pass in DISP 3 (LCD Off)",
        );
        m.w8(nv_disp, 0);

        // non-DuoTone mode: lv_duotone_hook leaves LV planes untouched
        m.w8(s.nv_cm, 3);
        reset_qv(&mut m);
        m.run_slice(
            lv_duo_site,
            lv_duo_site + 4,
            200_000,
            sp,
            &[(0, planes), (1, 640), (2, 54)],
        )?;
        r.eq(
            (m.u8(qv_y0), m.u8(qv_cb0), m.u8(qv_cr0)),
            (0x55, 0x33, 0xCC),
            "lv_duotone_hook non-DuoTone mode leaves LV Y/Cb/Cr untouched",
        );

        // boot .bss zeroing rebuilds DuoTone LUT cleanly even if SDRAM held stale bytes
        let duo_lut_va = b.sym("duo_lut");
        m.w8(s.nv_cm, df.cm as u8);
        m.w8(nv_duo, 1);
        m.w8(nv_ce, 0);
        m.wr(duo_lut_va, &vec![0x77u8; 1024]);
        crate::stock::boot_itcm(&mut m.cpu, b.img.s3(), s, STACK.1);
        m.wr(qv_y0, &vec![16u8; 640 * 426]);
        m.wr(qv_cb0, &vec![0x80u8; 320 * 213]);
        m.wr(qv_cr0, &vec![0x80u8; 320 * 213]);
        m.run_slice(
            lv_duo_site,
            lv_duo_site + 4,
            2_000_000,
            sp,
            &[(0, planes), (1, 640), (2, 54)],
        )?;
        r.check(
            m.u8(qv_cb0 + 100 * 320 + 10) != 0x77 && m.u8(qv_cr0 + 100 * 320 + 10) != 0x77,
            "zeroed duo_lut_key rebuilds DuoTone LUT cleanly",
        );
        // out-of-range high plane pointers (>= SDRAM_LV_MIN + SDRAM_LV_SPAN = 0xB0000000) must be skipped safely
        let bad_planes = SCRATCH + 0x180;
        m.w32(bad_planes, 0xB000_0004);
        m.w32(bad_planes + 4, 0xB000_0004);
        m.w32(bad_planes + 8, 0xB000_0004);
        qv_calls.borrow_mut().clear();
        m.run_slice(
            lv_duo_site,
            lv_duo_site + 4,
            200_000,
            sp,
            &[(0, bad_planes), (1, 640), (2, 54)],
        )?;
        r.eq(
            qv_calls.borrow().len(),
            1,
            "lv_duotone_hook rejects high out-of-range SDRAM plane pointers",
        );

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
            let row_cb: Vec<u8> = (0..(w / 2) as usize)
                .map(|x| (0x20 + (x & 0x3F)) as u8)
                .collect();
            let row_cr: Vec<u8> = (0..(w / 2) as usize)
                .map(|x| (0xA0 + (x & 0x3F)) as u8)
                .collect();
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
    let write_desc =
        |m: &mut Machine, addr: u32, w: u16, h: u16, st: u16, aw: u16, y: u32, cb: u32, cr: u32| {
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
    write_desc(
        &mut m,
        src_d,
        4704,
        3136,
        4704,
        4704,
        0xA300_0000,
        0xA380_0000,
        0xA3C0_0000,
    );
    write_desc(&mut m, dst_d, 640, 424, 640, 640, pb_y, pb_cb, pb_cr);
    m.run_slice(
        s.pb_hires_sites[0],
        s.pb_hires_sites[0] + 4,
        500_000,
        sp,
        &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
    )?;
    let rc = m.cpu.r[0];
    r.eq(
        (rc, clears.borrow().len(), resizes.borrow().clone()),
        (0, 0, vec![(640, 424, 640, pb_y, pb_cb, pb_cr)]),
        "pb_hires_resize 3:2 full-frame passthrough",
    );

    // cropped aspects (landscape 640x424 + portrait 424x282)
    for (sw, sh, dw, dh, exp_fw, exp_fh, exp_ox, exp_oy, label) in [
        (
            4704u16, 2016u16, 640u16, 424u16, 640u16, 274u16, 0u32, 74u32, "21:9",
        ),
        (4704, 2640, 640, 424, 640, 360, 0, 32, "16:9"),
        (3136, 3136, 640, 424, 424, 424, 108, 0, "1:1"),
        (3648, 3136, 640, 424, 494, 424, 72, 0, "7:6"),
        (4160, 3136, 640, 424, 562, 424, 38, 0, "4:3"),
        (4448, 3136, 640, 424, 602, 424, 18, 0, "A Size"),
        (4448, 3136, 424, 282, 400, 282, 12, 0, "A Size portrait"),
        (3136, 3136, 424, 282, 282, 282, 70, 0, "1:1 portrait"),
    ] {
        clears.borrow_mut().clear();
        resizes.borrow_mut().clear();
        write_desc(
            &mut m,
            src_d,
            sw,
            sh,
            sw,
            sw,
            0xA300_0000,
            0xA380_0000,
            0xA3C0_0000,
        );
        write_desc(
            &mut m,
            dst_d,
            dw,
            dh,
            640,
            (dw + 15) & !15,
            pb_y,
            pb_cb,
            pb_cr,
        );
        m.run_slice(
            s.pb_hires_sites[0],
            s.pb_hires_sites[0] + 4,
            20_000_000,
            sp,
            &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
        )?;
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
        let exp_y: Vec<u8> = (0..exp_fw as usize)
            .map(|x| (0x10 + (x & 0x7F)) as u8)
            .collect();
        let exp_cb: Vec<u8> = (0..(exp_fw / 2) as usize)
            .map(|x| (0x20 + (x & 0x3F)) as u8)
            .collect();
        let exp_cr: Vec<u8> = (0..(exp_fw / 2) as usize)
            .map(|x| (0xA0 + (x & 0x3F)) as u8)
            .collect();
        let row_eq = |m: &Machine, addr: u32, exp: &[u8]| {
            exp.iter()
                .enumerate()
                .all(|(i, &b)| m.u8(addr + i as u32) == b)
        };
        let last_y = exp_oy + exp_fh as u32 - 1;
        let last_c = u32::midpoint(exp_oy, exp_fh as u32) - 1;
        let img_ok = row_eq(&m, pb_y + exp_oy * 640 + exp_ox, &exp_y)
            && row_eq(&m, pb_y + last_y * 640 + exp_ox, &exp_y)
            && row_eq(&m, pb_cb + (exp_oy / 2) * 320 + exp_ox / 2, &exp_cb)
            && row_eq(&m, pb_cr + (exp_oy / 2) * 320 + exp_ox / 2, &exp_cr)
            && row_eq(&m, pb_cb + last_c * 320 + exp_ox / 2, &exp_cb)
            && row_eq(&m, pb_cr + last_c * 320 + exp_ox / 2, &exp_cr);
        let bars_ok = if exp_oy > 0 {
            m.u8(pb_y) == 0
                && m.u8(pb_y + (exp_oy - 1) * 640 + 639) == 0
                && m.u8(pb_y + (exp_oy + exp_fh as u32) * 640) == 0
                && m.u8(pb_cb) == 0x80
                && m.u8(pb_cr + u32::midpoint(exp_oy, exp_fh as u32) * 320) == 0x80
        } else {
            let rx = exp_ox + exp_fw as u32;
            m.u8(pb_y) == 0
                && m.u8(pb_y + exp_ox - 1) == 0
                && m.u8(pb_y + rx) == 0
                && m.u8(pb_cb) == 0x80
                && m.u8(pb_cb + exp_ox / 2 - 1) == 0x80
                && m.u8(pb_cr + rx / 2) == 0x80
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
    write_desc(
        &mut m,
        src_d,
        4704,
        2640,
        4704,
        4704,
        0xA300_0000,
        0xA380_0000,
        0xA3C0_0000,
    );
    write_desc(&mut m, dst_d, 640, 424, 640, 640, alt_y, alt_cb, alt_cr);
    m.run_slice(
        s.pb_hires_sites[0],
        s.pb_hires_sites[0] + 4,
        20_000_000,
        sp,
        &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
    )?;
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
    write_desc(
        &mut m,
        src_d,
        4704,
        2016,
        4704,
        4704,
        0xA300_0000,
        0xA380_0000,
        0xA3C0_0000,
    );
    write_desc(&mut m, dst_d, 640, 424, 656, 640, alt_y, alt_cb, alt_cr);
    m.run_slice(
        s.pb_hires_sites[0],
        s.pb_hires_sites[0] + 4,
        20_000_000,
        sp,
        &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
    )?;
    let s656_ok = m.cpu.r[0] == 0
        && resizes.borrow().len() == 1
        && resizes.borrow()[0].3 == alt_y + 72 * 656
        && resizes.borrow()[0].4 == alt_cb + 36 * 328
        && resizes.borrow()[0].5 == alt_cr + 36 * 328
        && resizes.borrow()[0].4.is_multiple_of(16)
        && resizes.borrow()[0].5.is_multiple_of(16);
    r.check(
        s656_ok,
        "pb_hires_resize stride=656 aligns oy to 4 so chroma ptrs stay 16 B aligned",
    );

    // playback zoom resampler: 1280x832 zoom box w/ stride=1600
    let zm_y = 0xA260_0000u32;
    let zm_cb = 0xA280_0000u32;
    let zm_cr = 0xA290_0000u32;
    let zm_st = 1600u32;
    let zm_cst = zm_st / 2;

    // stock 3:2 in rounded-to-32 zoom box passes straight through (within 6.25% tolerance)
    clears.borrow_mut().clear();
    resizes.borrow_mut().clear();
    write_desc(
        &mut m,
        src_d,
        4704,
        3136,
        4704,
        4704,
        0xA300_0000,
        0xA380_0000,
        0xA3C0_0000,
    );
    write_desc(
        &mut m,
        dst_d,
        1280,
        832,
        zm_st as u16,
        1280,
        zm_y,
        zm_cb,
        zm_cr,
    );
    m.run_slice(
        s.pb_hires_sites[1],
        s.pb_hires_sites[1] + 4,
        500_000,
        sp,
        &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
    )?;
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
        (4448, 3136, 1180, 832, 64, 0, "zoom A Size"),
    ] {
        m.wr(zm_y, &zm_y_fill);
        m.wr(zm_cb, &zm_cb_fill);
        m.wr(zm_cr, &zm_cr_fill);
        clears.borrow_mut().clear();
        resizes.borrow_mut().clear();
        write_desc(
            &mut m,
            src_d,
            sw,
            sh,
            sw,
            sw,
            0xA300_0000,
            0xA380_0000,
            0xA3C0_0000,
        );
        write_desc(
            &mut m,
            dst_d,
            1280,
            832,
            zm_st as u16,
            1280,
            zm_y,
            zm_cb,
            zm_cr,
        );
        m.run_slice(
            s.pb_hires_sites[1],
            s.pb_hires_sites[1] + 4,
            80_000_000,
            sp,
            &[(0, src_d), (1, 0), (2, dst_d), (3, 1)],
        )?;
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
        let exp_y: Vec<u8> = (0..exp_fw as usize)
            .map(|x| (0x10 + (x & 0x7F)) as u8)
            .collect();
        let exp_cb: Vec<u8> = (0..(exp_fw / 2) as usize)
            .map(|x| (0x20 + (x & 0x3F)) as u8)
            .collect();
        let exp_cr: Vec<u8> = (0..(exp_fw / 2) as usize)
            .map(|x| (0xA0 + (x & 0x3F)) as u8)
            .collect();
        let row_eq = |m: &Machine, addr: u32, exp: &[u8]| {
            exp.iter()
                .enumerate()
                .all(|(i, &b)| m.u8(addr + i as u32) == b)
        };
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
            m.u8(zm_y) == 0
                && m.u8(zm_y + (exp_oy - 1) * zm_st + 1279) == 0
                && m.u8(zm_y + by * zm_st) == 0
                && m.u8(zm_y + 831 * zm_st + 1279) == 0
                && m.u8(zm_cb) == 0x80
                && m.u8(zm_cr + (by / 2) * zm_cst + 639) == 0x80
        } else {
            let rx = exp_ox + exp_fw as u32;
            m.u8(zm_y) == 0
                && m.u8(zm_y + exp_ox - 1) == 0
                && m.u8(zm_y + rx) == 0
                && m.u8(zm_y + 831 * zm_st + 1279) == 0
                && m.u8(zm_cb) == 0x80
                && m.u8(zm_cb + exp_ox / 2 - 1) == 0x80
                && m.u8(zm_cr + rx / 2) == 0x80
                && m.u8(zm_cr + 415 * zm_cst + 639) == 0x80
        };
        r.check(
            rc == 0 && restored && call_ok && img_ok && bars_ok,
            format!("pb_hires_resize {label} ({sw}x{sh} -> {exp_fw}x{exp_fh} @ {exp_ox},{exp_oy})"),
        );
    }
    Ok(())
}
