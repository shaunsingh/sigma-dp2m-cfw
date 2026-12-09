use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::machine::{Machine, SCRATCH, STACK, outside};
use crate::stock;

use super::super::{Build, FilmEntry, Report};
use super::{FILM_MODE0, LV_CMCM, LV_KNOTS, LV_MCAS, LV_MONO_Q7, LV_TINT, expand_knots, lv_matrix, lv_rmatrix, packed_of};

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
            [
                1024 - o0 - o1,
                o0,
                o1,
                o2,
                1024 - o2 - o3,
                o3,
                o4,
                o5,
                1024 - o4 - o5,
            ]
        } else {
            [1024, 0, 0, 0, 1024, 0, 0, 0, 1024]
        };
        for (k, &v) in m.iter().enumerate() {
            buf[base + k * 2..base + k * 2 + 2].copy_from_slice(&v.to_be_bytes());
        }
    }
    buf
}

pub(super) fn check_lv(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    for (site, name) in [
        (s.lv_gamma_site, "lv_gamma_hook"),
        (s.lv_mono_site, "lv_mono_hook"),
        (s.lv_cmcm_site, "lv_cmcm_hook"),
    ] {
        r.eq(
            b.img.bl_target(site),
            Some(b.sym(name)),
            format!("BL @ {site:#x} -> {name}"),
        );
    }

    // verify generated ROM tables match catalog.c byte-for-byte
    let mcas_va = b.sym("dp2m_lv_mcas");
    let mcas_rom = b.img.rd(mcas_va, b.catalog.lv_mcas.len() * 72);
    let mcas_exp: Vec<u8> = b
        .catalog
        .lv_mcas
        .iter()
        .flat_map(|q| q.iter().map(|&v| v as u8))
        .collect();
    r.eq(
        mcas_rom,
        mcas_exp.as_slice(),
        format!(
            "dp2m_lv_mcas ({} x 72 B) matches catalog.c",
            b.catalog.lv_mcas.len()
        ),
    );
    let tint_va = b.sym("dp2m_bw_tint");
    let tint_rom = b.img.rd(tint_va, b.catalog.bw_tints.len() * 2);
    let tint_exp: Vec<u8> = b
        .catalog
        .bw_tints
        .iter()
        .flat_map(|t| [t[0] as u8, t[1] as u8])
        .collect();
    r.eq(
        tint_rom,
        tint_exp.as_slice(),
        "dp2m_bw_tint (8 x 2 B) matches catalog.c",
    );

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
            c.borrow_mut().push(LvCall::MonoTint(
                cpu.r8(p + 1),
                cpu.r8(p + 6) as i8,
                cpu.r8(p + 7) as i8,
            ));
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
            let mat = ::core::array::from_fn(|k| cpu.r16_be(p + (k * 2) as u32));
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
    let kf = b
        .catalog
        .films
        .iter()
        .find(|f| look(f).flags & LV_KNOTS != 0)
        .unwrap();
    let curve = expand_knots(&look(kf).knots);
    let kf_mcas = expected_mcas_buf(Some(&b.catalog.lv_mcas[look(kf).aux as usize]));
    let ident_mcas = expected_mcas_buf(None);

    // Dirty-.bss boot regression: before lv_gamma_hook runs, nonzero garbage in payload .bss
    // (including lut = 0xDEADBEEF) must NOT fool lv_mono_hook into dereferencing gamma.lut or
    // resetting MCAS, and labels_boot must clear stale magic retained across warm power cycles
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
    r.eq(
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
        vec![LvCall::Gamma(lut, stock_lut.clone())],
        "gamma hook, stock color mode: stock LUT, no MCAS",
    );
    m.w8(s.nv_cm, kf.cm as u8);
    r.eq(
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
        vec![
            LvCall::Gamma(gbuf, curve.clone()),
            LvCall::Mcas(1, kf_mcas.clone()),
        ],
        format!(
            "gamma hook, film cm {}: expanded knots + 12-sector MCAS",
            kf.cm
        ),
    );
    m.w8(s.nv_cm, 0);
    r.eq(
        call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
        vec![
            LvCall::Gamma(lut, stock_lut.clone()),
            LvCall::Mcas(1, ident_mcas.clone()),
            LvCall::Mcas(0, ident_mcas.clone()),
        ],
        "gamma hook back to stock: stock LUT + identity MCAS reset + MCID clear",
    );
    let mono_cm = if kf.mono != 0 { 2 } else { 3 };
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, kf.cm])?,
        vec![
            LvCall::Mono(1, mono_cm),
            LvCall::Gamma(gbuf, curve),
            LvCall::Mcas(1, kf_mcas),
        ],
        format!(
            "color mode 0 -> {}: mono routing + gamma + MCAS applied",
            kf.cm
        ),
    );
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, kf.cm])?,
        vec![LvCall::Mono(1, mono_cm)],
        "same color mode: gamma & MCAS not re-applied",
    );
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?,
        vec![
            LvCall::Mono(1, 0),
            LvCall::Gamma(lut, stock_lut.clone()),
            LvCall::Mcas(1, ident_mcas.clone()),
            LvCall::Mcas(0, ident_mcas.clone()),
        ],
        format!(
            "color mode {} -> 0: stock gamma & identity MCAS restored",
            kf.cm
        ),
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
                LvCall::Mcas(
                    1,
                    expected_mcas_buf(Some(&b.catalog.lv_mcas[l0.aux as usize])),
                ),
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
                LvCall::Mcas(
                    1,
                    expected_mcas_buf(Some(&b.catalog.lv_mcas[l1.aux as usize])),
                ),
            ],
            format!(
                "negative cm {} paper 0 -> 1: live gamma + MCAS paper switch",
                nf.cm
            ),
        );
        // same packed mode (off_paper) toggling MCAS on -> Off (9) -> on again must invalidate gamma.applied
        m.w8(nv_cp, nf.off_paper as u8 + 1);
        let l_off = look_packed(nf.packed + nf.off_paper);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l_off.knots)),
                LvCall::Mcas(
                    1,
                    expected_mcas_buf(Some(&b.catalog.lv_mcas[l_off.aux as usize])),
                ),
            ],
            format!(
                "negative cm {} explicit base paper {}: gamma + MCAS on",
                nf.cm, nf.off_paper
            ),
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
            format!(
                "negative cm {} Flat Scan (9): loads flat negative gamma, disables MCAS",
                nf.cm
            ),
        );
        // Raw Negative (10) shares exact same positive flat viewfinder look (no redundant gamma/MCAS calls)
        m.w8(nv_cp, 10);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![LvCall::Mono(1, 3)],
            format!(
                "negative cm {} Raw Negative (10): shares positive flat viewfinder look, MCAS idle",
                nf.cm
            ),
        );
        // lv_gamma_hook under Raw Negative keeps flat positive gamma, no MCAS
        m.w8(s.nv_cm, nf.cm as u8);
        r.eq(
            call_lv(&mut m, "lv_gamma_hook", &[0, lut, 0x400])?,
            vec![LvCall::Gamma(gbuf, expand_knots(&l_flat.knots))],
            format!(
                "negative cm {} lv_gamma_hook under Raw Negative (10): flat gamma only, no MCAS",
                nf.cm
            ),
        );
        m.w8(s.nv_cm, 0);
        // switching back from Raw Negative -> explicit paper re-enables paper gamma + MCAS
        m.w8(nv_cp, nf.off_paper as u8 + 1);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, nf.cm])?,
            vec![
                LvCall::Mono(1, 3),
                LvCall::Gamma(gbuf, expand_knots(&l_off.knots)),
                LvCall::Mcas(
                    1,
                    expected_mcas_buf(Some(&b.catalog.lv_mcas[l_off.aux as usize])),
                ),
            ],
            format!(
                "negative cm {} Raw Negative -> base paper {}: paper gamma + MCAS re-enabled",
                nf.cm, nf.off_paper
            ),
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
        r.eq(
            l0.flags & LV_TINT,
            0,
            "B&W paper 0 (Neutral Glossy) leaves LV_TINT clear",
        );
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![
                LvCall::Mono(1, 2),
                LvCall::Gamma(gbuf, expand_knots(&l0.knots)),
            ],
            format!("B&W cm {} paper 0 (neutral): no extra tint call", bf.cm),
        );
        m.w8(nv_bp, 8); // paper 7: Gold Sepia (non-zero tint)
        let l7 = look_packed(bf.packed + 7);
        let t7 = b.catalog.bw_tints[7];
        r.check(
            l7.flags & LV_TINT != 0 && l7.aux == 7 && (t7[0] != 0 || t7[1] != 0),
            "B&W paper 7 (Gold Sepia) sets LV_TINT with non-zero (cb, cr)",
        );
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![
                LvCall::Mono(1, 2),
                LvCall::MonoTint(1, t7[0], t7[1]),
                LvCall::Gamma(gbuf, expand_knots(&l7.knots)),
            ],
            format!(
                "B&W cm {} paper 7 (Gold Sepia): B2Y mono tint ({}, {}) + gamma",
                bf.cm, t7[0], t7[1]
            ),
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
            vec![
                LvCall::Mono(1, 2),
                LvCall::Gamma(gbuf, expand_knots(&l_bw_flat.knots)),
            ],
            format!(
                "B&W cm {} Flat Scan (9): loads neutral flat negative gamma with no tint",
                bf.cm
            ),
        );
        m.w8(nv_bp, 10);
        r.eq(
            call_lv(&mut m, "lv_mono_hook", &[1, bf.cm])?,
            vec![LvCall::Mono(1, 2)],
            format!(
                "B&W cm {} Raw Negative (10): shares positive flat B&W viewfinder look",
                bf.cm
            ),
        );
        m.w8(nv_bp, 0);
        call_lv(&mut m, "lv_mono_hook", &[1, 0])?;
    }

    r.eq(
        call_lv(&mut m, "lv_cmcm_hook", &[1, 0])?,
        vec![LvCall::Cmcm(1, 0)],
        "CMCM hook, stock color mode: stock path",
    );
    let cf = b.catalog.films.iter().find(|f| f.cm == 13).unwrap();
    let official_teal = [1092, 59, -127, 257, 392, 375, -17, -43, 1084];
    r.eq(
        look(cf).cmcm,
        official_teal,
        "Teal & Orange LV uses official DP2Q CMCM entry 10 in Q10",
    );
    r.eq(
        look(cf).flags,
        LV_CMCM | LV_MCAS,
        "Teal & Orange LV enables CMCM + MCAS without mono weights or gamma knots",
    );
    r.eq(
        call_lv(&mut m, "lv_mono_hook", &[1, cf.cm])?,
        vec![
            LvCall::Mono(1, 3),
            LvCall::Gamma(lut, stock_lut),
            LvCall::Mcas(1, expected_mcas_buf(Some(&b.catalog.lv_mcas[0]))),
        ],
        "Teal & Orange LV programs dp2q_to_mcas without gamma knots",
    );
    for (mode, cc) in [(7u32, &cc7), (1, &ccn)] {
        let exp = lv_matrix(&look(cf).cmcm, look(cf).flags, cc);
        r.eq(
            call_lv(&mut m, "lv_cmcm_hook", &[mode, cf.cm])?,
            vec![LvCall::Mat(exp)],
            format!(
                "CMCM hook, film cm {}, LV mode {mode}: q10 film x live q7",
                cf.cm
            ),
        );
    }
    if let Some(mf) = b
        .catalog
        .films
        .iter()
        .find(|f| look(f).flags & LV_MONO_Q7 != 0)
    {
        let exp = lv_matrix(&look(mf).cmcm, look(mf).flags, &ccn);
        r.eq(
            call_lv(&mut m, "lv_cmcm_hook", &[1, mf.cm])?,
            vec![LvCall::Mat(exp)],
            format!("CMCM hook, mono film cm {}: direct q7 weights", mf.cm),
        );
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
        r.eq(
            mcyc,
            vec![0x01D5, 0x01AB, 0x0080, 0x0080, 0x0195, 0x01EB],
            "stock ARM Im_B2Y_Ctrl_Multi_Axis writes BT.601 MCYC MMIO",
        );
        let mcb0: Vec<u16> = (0..4).map(|i| hw.cpu.r16(0x6002_0520 + i * 2)).collect();
        r.eq(
            mcb0,
            vec![0x0800, 0x0512, 0x02ED, 0x02ED],
            "stock ARM Im_B2Y_Ctrl_Multi_Axis writes MCB0 MMIO",
        );
        let mcid_on: Vec<u32> = (0..4).map(|i| hw.cpu.r32(0x6002_0540 + i * 4)).collect();
        r.eq(
            mcid_on,
            vec![0x0123_3000, 0x3456_6000, 0x6789_9000, 0x9AB0_0000],
            "stock ARM Im_B2Y_Ctrl_Multi_Axis packs 12-sector MCID MMIO",
        );
        let q7 = &b.catalog.lv_mcas[0];
        let mut s0_exp = Vec::with_capacity(9);
        for row in 0..3 {
            let o0 = (q7[row * 2] as i32) * 8;
            let o1 = (q7[row * 2 + 1] as i32) * 8;
            let d = 1024 - o0 - o1;
            let vals = match row {
                0 => [d, o0, o1],
                1 => [o0, d, o1],
                _ => [o0, o1, d],
            };
            for v in vals {
                s0_exp.push(((v << 2) & 0xFFFC) as u16);
            }
        }
        let s0_mmio: Vec<u16> = (0..9).map(|i| hw.cpu.r16(0x6002_0560 + i * 2)).collect();
        r.eq(
            s0_mmio,
            s0_exp,
            "stock ARM Im_B2Y_Ctrl_Multi_Axis shifts Q10->Q12 in MCK0 MMIO",
        );

        // return to stock -> resets sector 0..11 MCK to Q12 identity (0x1000 diag, 0 off-diag) and zeroes MCID
        hw.call(b.sym("lv_mono_hook"), &[1, 0])?;
        let mcid_off: Vec<u32> = (0..4).map(|i| hw.cpu.r32(0x6002_0540 + i * 4)).collect();
        r.eq(
            mcid_off,
            vec![0, 0, 0, 0],
            "stock ARM Im_B2Y_Ctrl_Multi_Axis zeroes MCID MMIO on disable",
        );
        let s0_ident: Vec<u16> = (0..9).map(|i| hw.cpu.r16(0x6002_0560 + i * 2)).collect();
        r.eq(
            s0_ident,
            vec![0x1000, 0, 0, 0, 0x1000, 0, 0, 0, 0x1000],
            "MCAS disable resets MCK0 MMIO to Q12 identity before clearing MCID",
        );

        // B&W Gold Sepia -> stock ARM Im_B2Y_Ctrl_Tone sets MONO bit (0x4000) and signed (cb, cr) in 0x60020C00..0x60020C02
        if let Some(bf) = b.catalog.films.iter().find(|f| f.paper_cls == 2) {
            hw.w8(s.nv_block + 0x0B, 8);
            hw.call(b.sym("lv_mono_hook"), &[1, bf.cm])?;
            let t7 = b.catalog.bw_tints[7];
            let exp_cbcr = ((t7[0] as u8 as u16) << 8) | (t7[1] as u8 as u16);
            r.eq(
                hw.cpu.r16(0x6002_0C00),
                0x4000,
                "stock ARM Im_B2Y_Ctrl_Tone sets mono enable bit in 0x60020C00",
            );
            r.eq(
                hw.cpu.r16(0x6002_0C02),
                exp_cbcr,
                "stock ARM Im_B2Y_Ctrl_Tone writes signed (cb, cr) to 0x60020C02",
            );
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
                        d[i * 3 + j] =
                            (id + ((a * (src[i * 3 + j] - id) + 128) >> 8)).clamp(-4095, 4095);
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
                if exp == left
                    || call_lv(&mut m, "lv_cmcm_hook", &[1, cm])? != vec![LvCall::Mat(exp)]
                {
                    bad_stock_ce.push((cm, s));
                }
            }
        }
        r.eq(
            bad_stock_ce,
            vec![],
            "LV stock cm=4..8: strength 0 -> stock, +5/-5 -> live CCMatrix @ blended stock CMCM",
        );

        // 2. Stock cm=2 (B&W) & cm=3 (Standard): clean no-op at +5/-5
        m.w8(nv_ce, 5);
        r.eq(
            (
                call_lv(&mut m, "lv_cmcm_hook", &[1, 2])?,
                call_lv(&mut m, "lv_cmcm_hook", &[1, 3])?,
            ),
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
        // (True Mono packed=233 intentionally keeps pure top-layer [0,0,128] unblended)
        if let Some(mf) = b
            .catalog
            .films
            .iter()
            .find(|f| look(f).flags & LV_MONO_Q7 != 0 && f.packed != 233)
        {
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
                let v =
                    (bv + ((ALPHA_Q8[10] * (lk.knots[j] as i32 - bv) + 128) >> 8)).clamp(prev, 255);
                bk[j] = v as u8;
                prev = v;
            }
            let q = &b.catalog.lv_mcas[lk.aux as usize];
            let mut exp_mcas = expected_mcas_buf(None);
            for s_idx in 0..12 {
                let base = 0x40 + s_idx * 30;
                let sc =
                    |v: i8| ((v as i32 * 8 * ALPHA_Q8[10] + 128) >> 8).clamp(-1024, 1024) as i16;
                let (o0, o1, o2, o3, o4, o5) = (
                    sc(q[s_idx * 6]),
                    sc(q[s_idx * 6 + 1]),
                    sc(q[s_idx * 6 + 2]),
                    sc(q[s_idx * 6 + 3]),
                    sc(q[s_idx * 6 + 4]),
                    sc(q[s_idx * 6 + 5]),
                );
                let mat = [
                    1024 - o0 - o1,
                    o0,
                    o1,
                    o2,
                    1024 - o2 - o3,
                    o3,
                    o4,
                    o5,
                    1024 - o4 - o5,
                ];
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
        if let Some(mf) = b
            .catalog
            .films
            .iter()
            .find(|f| look(f).flags & LV_MONO_Q7 != 0)
        {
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

pub(super) fn check_ycap(b: &Build, r: &mut Report) -> Result<(), String> {
    let s = b.img.stock();
    let mut m = Machine::new(&b.img, 0);
    let lp = b.sym_info("lv_planes");
    r.check(
        !(s.nv_block..s.nv_block + stock::NV_LEN as u32).contains(&lp.va()),
        format!("lv_planes @ {:#x} outside the NVRAM block", lp.va()),
    );
    let site = s.lv_ycap + 2;
    let lit = b
        .stock
        .u32(((site + 4) & !3) + ((b.stock.u16(site) & 0xFF) as u32) * 4);
    let planes = [0xA230_0000u32, 0xA236_0000, 0xA239_0000];
    let mut pbuf = Vec::with_capacity(12);
    for p in planes {
        pbuf.extend_from_slice(&p.to_be_bytes());
    }
    m.wr(SCRATCH, &pbuf);
    let f0 = m.u32(lp.va() + 12);
    m.cpu.start_write_log(&[STACK]);
    for _ in 0..3 {
        m.run_slice(
            s.lv_ycap,
            s.lv_ycap + 6,
            1_000_000,
            STACK.1,
            &[(0, SCRATCH)],
        )?;
    }
    let log = m.cpu.stop_write_log();
    r.eq(
        (
            m.cpu.r[5],
            m.cpu.r[7],
            m.rd(lp.va(), 12),
            m.u32(lp.va() + 12),
        ),
        (lit, SCRATCH, pbuf, f0 + 3),
        "LV Y-capture hook: planes + frame count, stock r5/r7",
    );
    r.eq(
        outside(&log, &[(lp.va(), lp.va() + lp.size)]),
        vec![],
        "LV Y-capture hook writes only lv_planes (never NVRAM)",
    );
    Ok(())
}
