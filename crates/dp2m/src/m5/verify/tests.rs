use std::fmt::Write;
use super::*;
use dp2m_emu::fr80;

static FIRM: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("data/DP2MV105.bin");
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default()).unwrap()
});

#[test]
fn tetrahedral_vertices_follow_the_active_lut() {
    let img = Ycc::synth(64, 32);
    let capture = |mode, cs: u32, sd: Option<&[u8]>, prior: Option<&[u8]>| {
        run_driver_with_scratch(&FIRM, mode, 4 | cs, &img, sd, false, prior).unwrap().call.unwrap()
    };
    let check_vertices = |shot: &EngineCall, bytes: &[u8], bias: u8| {
        const N: usize = 17 * 9 * 9;
        let ycb = &shot.scratch[0xC800..0xC800 + N * 4];
        let cr = &shot.scratch[0xC800 + N * 4..0xC800 + N * 5];
        assert_eq!(shot.sak_verts_sram[..N * 5], shot.scratch[0xC800..0xC800 + N * 5]);
        assert!(shot.sak_cache_sram.iter().all(|&b| b == 0), "Work-SRAM Sakamoto cache must be zeroed");
        for (i, p) in bytes[..N * 3].as_chunks::<3>().0.iter().enumerate() {
            assert_eq!(&ycb[i * 4..i * 4 + 4], &[0, p[0] ^ bias, 0, p[1] ^ bias]);
            assert_eq!(cr[i], p[2] ^ bias);
        }
    };
    let mut cold = capture(COLOR_TEST_MODE, 1, None, None);
    check_vertices(&cold, &FIRM[va_off(cold.ctx[9])..], 0);
    // warm hit skips re-expansion of SDRAM vertices (sentinel stays intact)
    cold.scratch[0xC800..0xC804].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    let warm = capture(COLOR_TEST_MODE, 1, None, Some(&cold.scratch));
    assert_eq!(&warm.scratch[0xC800..0xC804], &[0xDE, 0xAD, 0xBE, 0xEF]);
    let switched = capture(COLOR_TEST_MODE, 2, None, Some(&warm.scratch));
    assert_ne!(cold.ctx[9], switched.ctx[9]);
    check_vertices(&switched, &FIRM[va_off(switched.ctx[9])..], 0);

    let mut sd = vec![0; D2ML_LEN];
    sd[..5].copy_from_slice(b"D2ML\x01");
    let first = capture(191, 1, Some(&sd), Some(&switched.scratch));
    for (i, b) in sd[16..].iter_mut().enumerate() { *b = i as u8; }
    let replaced = capture(191, 1, Some(&sd), Some(&first.scratch));
    assert_eq!(first.ctx[9], replaced.ctx[9]);
    check_vertices(&replaced, &sd[16..], 0x80);
}

#[test]
fn effect_alpha_and_sak_strength_cache_invariants() {
    // UI order -5..0..+5 must be strictly increasing from 0.25x (64) -> 1.00x (256) -> 1.50x (384)
    let ui_order = [10usize, 9, 8, 7, 6, 0, 1, 2, 3, 4, 5];
    let alphas: Vec<u16> = ui_order.iter().map(|&i| EFFECT_ALPHA_Q8[i]).collect();
    assert_eq!(alphas[0], 64);
    assert_eq!(alphas[5], 256);
    assert_eq!(alphas[10], 384);
    for w in alphas.windows(2) {
        assert!(w[0] < w[1], "alpha not strictly increasing: {alphas:?}");
    }

    // verify warm 3D LUT vertex cache invalidates when SCRATCH_STRENGTH changes on the same lut3d VA
    let img = Ycc::synth(64, 32);
    let mut sc0 = vec![0u8; SCRATCH_LEN];
    let str_off = (SCRATCH_STRENGTH - SCRATCH_BASE) as usize;
    sc0[str_off..str_off + 4].copy_from_slice(&0u32.to_be_bytes());
    let mut c0 = run_driver_with_scratch(&FIRM, COLOR_TEST_MODE, 4 | 1, &img, None, false, Some(&sc0)).unwrap().call.unwrap();
    c0.scratch[0xC800..0xC804].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    // same strength -> cache stays hot (vertex sentinel untouched)
    let warm = run_driver_with_scratch(&FIRM, COLOR_TEST_MODE, 4 | 1, &img, None, false, Some(&c0.scratch)).unwrap().call.unwrap();
    assert_eq!(&warm.scratch[0xC800..0xC804], &[0xDE, 0xAD, 0xBE, 0xEF]);
    // change strength 0 -> 5 (+5) on identical lut3d VA -> vertices re-scaled
    let mut sc5 = warm.scratch.clone();
    sc5[str_off..str_off + 4].copy_from_slice(&5u32.to_be_bytes());
    let scaled = run_driver_with_scratch(&FIRM, COLOR_TEST_MODE, 4 | 1, &img, None, false, Some(&sc5)).unwrap().call.unwrap();
    assert_ne!(&scaled.scratch[0xC800..0xC804], &[0xDE, 0xAD, 0xBE, 0xEF]);
    assert_ne!(&scaled.scratch[0xC800..0xC800 + 17 * 9 * 9 * 5], &warm.scratch[0xC800..0xC800 + 17 * 9 * 9 * 5]);
}

#[test]
fn pack_swar_signed_deltas() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (_, labels) = fr80::assemble_file_labels(&root.join("firmware/m5/ycc.fr80"), VA_YCC_SUB, &HashMap::new()).unwrap();
    let entry = labels.iter().find(|(_, name)| name == "pack_swar").unwrap().0;
    for delta in -127i32..=127 {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.r[4] = delta as u32;
        for reg in [3, 5, 7, 8, 9, 10] {
            e.r[reg] = 0x1234_0000 + reg as u32;
        }
        let steps = e.run(entry, 100).unwrap();
        let expected = (delta.unsigned_abs() * 0x0101_0101) | if delta < 0 { 0x8000_0000 } else { 0 };
        assert_eq!(e.r[4], expected, "delta={delta}");
        assert_eq!(steps, 10);
        for reg in [3, 5, 7, 8, 9, 10] {
            assert_eq!(e.r[reg], 0x1234_0000 + reg as u32);
        }
    }
}

#[test]
fn tile_3d_grain_saturates_odd_pixels_without_cross_lane_borrow_or_carry() {
    // 1. coherent 4x2 tiles (|odd_y - even_y| <= 7 -> hits ftg_row SWAR + ftg_clamp_4) across dY in {0, 31, 32, -32, -33}:
    //    near-0 and near-255 odd pixels must saturate bit-exact without cross-lane borrow or carry
    for dy_lsb in [0i8, 31, 32, -32, -33] {
        let mut sd = vec![0u8; D2ML_LEN];
        sd[..16].copy_from_slice(b"D2ML\x01\x30\x00\x00\x00oddtest"); // grain_amp=48, profile=0 (neg), halo=0
        let dy_q1 = (dy_lsb * 2) as u8;
        for v in 0..(17 * 9 * 9) {
            sd[0x10 + v * 3] = dy_q1;
        }
        for (even_y, odd_y) in [(16u8, 9u8), (128u8, 128u8), (240u8, 247u8)] {
            let mut img = Ycc { w: 64, h: 32, p: [vec![even_y; 64 * 32], vec![128; 32 * 32], vec![128; 32 * 32]] };
            for r in 0..32usize {
                for x in (1..64usize).step_by(2) {
                    img.p[0][r * 64 + x] = odd_y;
                }
            }
            let shot = run_driver(&FIRM, 191, (3 << 2) | 1, &img, Some(&sd), true).unwrap();
            let call = shot.call.as_ref().expect("ycc pass ran");
            let y00_post = (i32::from(even_y) + i32::from(dy_lsb)).clamp(0, 255) as u32;
            let env = FIRM[va_off(call.ctx[11] + y00_post)];
            let scale = ((u32::from(env) * call.ctx[12]) >> 8) as i32;

            // exact scalar replay of ftg_row's frame-hashed xorshift32 + 0-DC rounded (+16 >> 5) grain
            let sample = (u32::from(img.p[0][0]) << 24)
                | (u32::from(img.p[0][32]) << 16)
                | (u32::from(img.p[0][16 * 64]) << 8)
                | u32::from(img.p[0][16 * 64 + 32]);
            let mut prng = (sample ^ ((64u32 << 16) | 32u32) ^ 0x1357_9BDFu32) | 1;
            let mut expected_y = img.p[0].clone();
            for by in (0..32usize).step_by(2) {
                for bx in (0..64usize).step_by(4) {
                    if scale == 0 {
                        for dy in 0..2usize {
                            for lane in 0..4usize {
                                let idx = (by + dy) * 64 + bx + lane;
                                expected_y[idx] = (i32::from(img.p[0][idx]) + i32::from(dy_lsb)).clamp(0, 255) as u8;
                            }
                        }
                        continue;
                    }
                    for dy in 0..2usize {
                        prng ^= prng << 13;
                        prng ^= prng >> 17;
                        prng ^= prng << 5;
                        for lane in 0..4usize {
                            let byte = (prng >> (24 - lane * 8)) & 0xFF;
                            let tri = ((byte & 0xF) + (byte >> 4)) as i32 - 15;
                            let g = (scale * tri + 16).div_euclid(32);
                            let idx = (by + dy) * 64 + bx + lane;
                            expected_y[idx] = (i32::from(img.p[0][idx]) + i32::from(dy_lsb) + g).clamp(0, 255) as u8;
                        }
                    }
                    // C-41 chroma draws 1 extra xorshift32 per 4x2 tile when s_c >= 2
                    if ((scale + 2) >> 2) >= 2 {
                        prng ^= prng << 13;
                        prng ^= prng >> 17;
                        prng ^= prng << 5;
                    }
                }
            }
            assert_eq!(shot.out.as_ref().unwrap().p[0], expected_y, "dy={dy_lsb} even={even_y} odd={odd_y}: SWAR grain mismatch");
        }
        // 2. high-contrast 1px odd-pixel edges (even=128, odd in {0, 255}): must fail 4x2 coherence and saturate cleanly
        for odd_y in [0u8, 255u8] {
            let mut img = Ycc { w: 64, h: 32, p: [vec![128; 64 * 32], vec![128; 32 * 32], vec![128; 32 * 32]] };
            for r in 0..32usize {
                for x in (1..64usize).step_by(2) {
                    img.p[0][r * 64 + x] = odd_y;
                }
            }
            let out = run_driver(&FIRM, 191, (3 << 2) | 1, &img, Some(&sd), true).unwrap().out.unwrap();
            for r in 0..32usize {
                for x in 0..64usize {
                    let v = out.p[0][r * 64 + x];
                    if x % 2 == 1 {
                        if odd_y == 0 {
                            assert!(v < 80, "dy={dy_lsb} odd=0 wrapped high: {v}");
                        } else {
                            assert!(v > 175, "dy={dy_lsb} odd=255 wrapped low: {v}");
                        }
                    } else {
                        assert!((50..=210).contains(&v), "dy={dy_lsb} odd={odd_y} contaminated even pixel: {v}");
                    }
                }
            }
        }
    }
}

#[test]
fn sd_lut_clamps_grain_amp_and_rejects_bad_profile_atomically() {
    let img = Ycc { w: 64, h: 32, p: [vec![128; 64 * 32], vec![128; 32 * 32], vec![128; 32 * 32]] };

    // baseline at max grain_amp = 64
    let mut sd_max = vec![0u8; D2ML_LEN];
    sd_max[..16].copy_from_slice(b"D2ML\x01\x40\x00\x00\x00maxamp\0");
    let baseline = run_driver(&FIRM, 191, (3 << 2) | 1, &img, Some(&sd_max), true).unwrap();

    // out-of-range grain_amp (70 crosses 1024 - 15*scale < 0; 255) clamps to 64 on load
    for bad_amp in [70u8, 255u8] {
        let mut sd_bad = sd_max.clone();
        sd_bad[5] = bad_amp;
        let shot = run_driver(&FIRM, 191, (3 << 2) | 1, &img, Some(&sd_bad), true).unwrap();
        let ctx = shot.call.as_ref().expect("ycc pass ran").ctx;
        assert_eq!(ctx[12], 64, "grain_amp={bad_amp} was not clamped to 64");
        assert_eq!(shot.out.as_ref().unwrap().p, baseline.out.as_ref().unwrap().p, "grain_amp={bad_amp} output diverged from clamped 64");
    }

    // invalid grain_profile (> 2) rejects SD header without clobbering ctx+48 (grain_amp)
    let mut sd_bad_prof = sd_max.clone();
    sd_bad_prof[5] = 55;
    sd_bad_prof[6] = 9;
    let shot = run_driver(&FIRM, 191, (2 << 2) | 1, &img, Some(&sd_bad_prof), false).unwrap();
    let ctx = shot.call.as_ref().expect("ycc pass ran").ctx;
    let default_amp = u32::from(Config::default().m5.sd_lut_defaults.meta()[0]);
    assert_eq!(ctx[12], default_amp, "invalid grain_profile clobbered default grain_amp");
}

#[test]
fn ycc_engine_zero_or_subtile_dims_do_not_write_outside_buffer() {
    let sample = Ycc::synth(64, 32);
    // exercise all active ycc dispatch paths: Path A (3D), Path G (grain), Path S (scatter), Path F (fill), Path B (general)
    let cases: &[(&str, u32, u32)] = &[
        ("path_a_3d", COLOR_TEST_MODE, (1 << 2) | 1),
        ("path_g_grain", COLOR_TEST_MODE, (2 << 2) | 1),
        ("path_s_scatter", COLOR_TEST_MODE, (4 << 2) | 1),
        ("path_f_fill", COLOR_TEST_MODE, (1 << 5) | 1),
        ("path_b_gen", COLOR_TEST_MODE, (1 << 5) | (7 << 2) | 1),
    ];
    for &(name, cm, p1d) in cases {
        let call = run_driver(&FIRM, cm, p1d, &sample, None, false).unwrap().call.expect("captured ctx");
        for (w, h) in [(0u32, 0u32), (0, 8), (8, 0), (2, 8), (8, 1)] {
            let sentinel = Ycc { w: 16, h: 8, p: [vec![0x5A; 16 * 8], vec![0x6B; 8 * 8], vec![0x7C; 8 * 8]] };
            let (mut e, planes, si) = emu_job(&FIRM, &sentinel);
            e.sdram[si].data.copy_from_slice(&call.scratch);
            // set V=true on entry so entry guard cannot rely on stale V after and
            e.flags = (false, false, true, false);
            let hdr = [IMG_VA[0], IMG_VA[1], IMG_VA[2], w, h, 16, 8];
            for (i, v) in hdr.into_iter().chain(call.ctx[7..].iter().copied()).enumerate() {
                e.w32(EMU_CTX + 4 * i as u32, v);
            }
            e.r[4] = EMU_CTX;
            e.run(VA_YCC_SUB, 100_000).unwrap();
            assert_eq!(e.r[15], EMU_SP, "{name} ({w}x{h}): stack imbalance");
            let out = emu_out(&e, planes, &sentinel).unwrap();
            assert_eq!(out.p, sentinel.p, "{name} ({w}x{h}): wrote outside zero/sub-tile buffer");
        }
    }
}

/// ycc engine insns & SDRAM / ROM data accesses per pixel pair for every fx x fill combo; `s/L` = engine
/// seconds for a 4704x3136 capture at ~70M insns/s. `DP2M_REF_ASM=<dir>` (e.g. `git archive <rev> firmware/m5`)
/// also runs that engine & driver on the same ctx / input and diffs them; `DP2M_PROF=1` prints insns/pair per
/// engine block. `cargo test --release --offline ycc_bench -- --ignored --nocapture`
/// `DP2M_BENCH_STRESS=1` adds constant boundary frames and full-range noise;
/// `DP2M_REF_EXACT=1` makes any output difference against `DP2M_REF_ASM` fail.
#[test]
#[ignore = "benchmark; run explicitly with --ignored --nocapture"]
fn ycc_bench() {
    let refs = std::env::var_os("DP2M_REF_ASM").map(|d| {
        let mut r = FIRM.clone();
        for (f, va) in [("ycc.fr80", VA_YCC_SUB), ("spatial.fr80", VA_SPATIAL_DRV)] {
            let code = assemble_file(&Path::new(&d).join(f), va, &HashMap::new()).unwrap();
            r[va_off(va)..][..code.len()].copy_from_slice(&code);
        }
        r
    });
    let prof = std::env::var_os("DP2M_PROF").is_some();
    let exact = std::env::var_os("DP2M_REF_EXACT").is_some();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut labels = fr80::assemble_file_labels(&root.join("firmware/m5/ycc.fr80"), VA_YCC_SUB, &HashMap::new()).unwrap().1;
    labels.insert(0, (VA_YCC_SUB, "<entry>".into()));
    let groups = [("color", COLOR_TEST_MODE, 0), ("color fill=1", COLOR_TEST_MODE, 1), ("color fill=2", COLOR_TEST_MODE, 2), ("color fill=3", COLOR_TEST_MODE, 3), ("B&W toner", BW_TEST_MODE, 0), ("B&W fill=2", BW_TEST_MODE, 2)];
    let mut sizes = vec![("mixed".to_owned(), Ycc::synth(256, 128), Ycc::synth(256, 128)), ("strip".to_owned(), Ycc::synth(FULL_W, 8), Ycc::synth(FULL_W, FULL_H))];
    if std::env::var_os("DP2M_BENCH_STRESS").is_some() {
        for level in [0, 1, 127, 128, 254, 255] {
            let mut img = Ycc::synth(64, 32);
            for plane in &mut img.p { plane.fill(level); }
            sizes.push((format!("constant-{level}"), img.clone(), img));
        }
        let mut img = Ycc::synth(256, 32);
        let mut seed = 0x1234_5678u32;
        for plane in &mut img.p {
            for pixel in plane {
                seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
                *pixel = seed as u8;
            }
        }
        sizes.push(("noise".to_owned(), img.clone(), img));
    }
    if let Some(dir) = std::env::var_os("DP2M_BENCH_YCC") {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("ycc"))
            .collect();
        entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        for path in entries {
            let raw = std::fs::read(&path).unwrap();
            let w = u32::from_le_bytes(raw[0..4].try_into().unwrap());
            let h = u32::from_le_bytes(raw[4..8].try_into().unwrap());
            let y_len = (w * h) as usize;
            let c_len = (w / 2 * h) as usize;
            assert_eq!(raw.len(), 8 + y_len + 2 * c_len, "bad ycc size: {}", path.display());
            let ycc = Ycc {
                w,
                h,
                p: [
                    raw[8..8 + y_len].to_vec(),
                    raw[8 + y_len..8 + y_len + c_len].to_vec(),
                    raw[8 + y_len + c_len..].to_vec(),
                ],
            };
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            sizes.push((stem, ycc.clone(), ycc));
        }
    }
    let l_pairs = f64::from(FULL_W * FULL_H) / 2.0;
    for (fixture, img, cap) in &sizes {
        let pairs = (img.w / 2 * img.h) as f64;
        println!("\n{} {}x{} ({} pairs)  insns/pair  sdram/pair  rom/pair   s/L  [ref insns  ref sdram  max|d|  mean|d|  (diff px)]", fixture, img.w, img.h, pairs);
        for (label, cm, fill) in groups {
            for fx in 0..8u32 {
                let p1d = (fill << 5) | (fx << 2) | 1;
                let shot = run_driver(&FIRM, cm, p1d, cap, None, false).unwrap();
                let Some(c) = shot.call else {
                    if let Some(r) = &refs {
                        assert!(run_driver(r, cm, p1d, cap, None, false).unwrap().call.is_none(),
                                "{label} fx={fx}: reference ran YCC while candidate did not");
                    }
                    println!("  {label:<13} fx={fx}  stock HW JPEG");
                    continue;
                };
                let mut hits = vec![];
                let (out, steps, mem) = run_engine(&FIRM, &c, img, prof.then_some(&mut hits)).unwrap();
                let per = |v: u64| v as f64 / pairs;
                let mut line = format!(
                    "  {:<13} fx={}  {:>9.1}  {:>9.2}  {:>8.2}  {:>5.1}",
                    label, fx, per(steps), per(mem[0]), per(mem[1]), per(steps) * l_pairs / 70e6
                );
                if let Some(r) = &refs {
                    let rc = run_driver(r, cm, p1d, cap, None, false).unwrap().call.unwrap();
                    assert!(rc.ctx[..21] == c.ctx[..21], "{label} fx={fx}: driver ctx differ from ref");
                    if c.ctx[19] != 0 {
                        assert!(rc.scratch[..0x1100] == c.scratch[..0x1100], "{label} fx={fx}: halo grid differs");
                    }
                    if c.ctx[20] != 0 {
                        assert!(rc.ctx[21] == c.ctx[21] && rc.scratch[0x2200..0x3300] == c.scratch[0x2200..0x3300], "{label} fx={fx}: fill grid differs");
                    }
                    let (rout, rsteps, rmem) = run_engine(r, &rc, img, None).unwrap();
                    let diffs = out.p.iter().zip(&rout.p).flat_map(|(a, b)| a.iter().zip(b));
                    let (mut maxd, mut ndiff, mut sum) = (0, 0, 0u64);
                    for (&a, &b) in diffs {
                        let d = a.abs_diff(b);
                        maxd = maxd.max(d);
                        ndiff += usize::from(d != 0);
                        sum += u64::from(d);
                    }
                    let mean = sum as f64 / out.p.iter().map(Vec::len).sum::<usize>() as f64;
                    if exact {
                        assert_eq!(ndiff, 0, "{label} fx={fx}: output differs from reference");
                    }
                    let _ = write!(line, "  {:>9.1}  {:>9.2}  {:>6}  {:>7.4}  ({})", per(rsteps), per(rmem[0]), maxd, mean, ndiff);
                }
                println!("{line}");
                if prof {
                    for (k, (va, name)) in labels.iter().enumerate() {
                        let end = labels.get(k + 1).map_or(VA_YCC_END, |l| l.0);
                        let n: u64 = hits[((va - VA_YCC_SUB) / 2) as usize..((end - VA_YCC_SUB) / 2) as usize].iter().sum();
                        if per(n) >= 0.5 {
                            println!("      {:>7.2}  0x{:06x}  {}", per(n), va, name);
                        }
                    }
                }
            }
        }
    }
}
// deterministic splitmix64 PRNG for randomized invariant tests
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self { Self(seed) }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: u32, hi_excl: u32) -> u32 {
        lo + (self.next_u64() as u32 % (hi_excl - lo))
    }
}

#[test]
fn prop_color_effect_invariants() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let s2 = &*FIRM;
    let ui_order = [10usize, 9, 8, 7, 6, 0, 1, 2, 3, 4, 5];
    let mut rng = Rng::new(0xD200_2101_CAFE_BABEu64);

    // stock CCMatrix (Q7 signed 12-bit)
    let cc_real: [i32; 9] = [210, -70, -12, -32, 184, -24, -10, -56, 194];

    // run hook_matrix in FR80 for (cm, strength)
    let run_matrix = |cm: u32, strength: u32| -> Option<[i32; 9]> {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0100;
        e.w32(0x8008_0200 + 12, cm);
        e.w32(SCRATCH_STRENGTH, strength);
        for (k, &v) in cc_real.iter().enumerate() {
            e.w16(0x8000_CC44 + (k as u32) * 2, (v as u16) & 0x0FFF);
        }
        let got: Rc<RefCell<Option<[i32; 9]>>> = Rc::new(RefCell::new(None));
        let gc = Rc::clone(&got);
        e.set_handler(0x0053_BEF0, |em| em.rp);
        e.set_handler(0x0053_C178, |em| em.rp);
        e.set_handler(0x004B_1F20, move |em| {
            let mut row = [0i32; 9];
            for (k, dst) in row.iter_mut().enumerate() {
                let raw = em.r16(em.r[4] + 2 + (k as u32) * 2) as i32;
                *dst = if raw & 0x800 != 0 { raw - 4096 } else { raw };
            }
            *gc.borrow_mut() = Some(row);
            em.rp
        });
        e.run(VA_MATRIX_HOOK, 30_000).expect("hook_matrix run");
        assert_eq!(e.r[15], 0x8008_0100, "hook_matrix SP unbalanced cm={cm} s={strength}");
        *got.borrow()
    };

    // run hook_lutsel in FR80 for (cm, cs, strength) -> 4096-byte LUT
    let run_lut1d = |cm: u32, cs: u32, strength: u32| -> Vec<u8> {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[15] = 0x8008_0100;
        e.r[5] = cm;
        e.w32(0x8000_1B88, cs);
        e.w32(SCRATCH_STRENGTH, strength);
        e.set_handler(0x0049_50E0, |em| {
            em.r[4] = if em.r[5] == 2 { 0x0055_2C94 } else { 0x0054_CC94 };
            em.rp
        });
        e.run(VA_LUTSEL_HOOK, 500_000).expect("hook_lutsel run");
        assert_eq!(e.r[15], 0x8008_0100, "hook_lutsel SP unbalanced cm={cm} cs={cs} s={strength}");
        let ptr = e.r[4];
        (0..4096u32).map(|i| e.r8(ptr + i)).collect()
    };

    // run hook_mcas in FR80 for (cm, cs, strength) -> 12x9 Q10 i16 sector weights
    let run_mcas = |cm: u32, cs: u32, strength: u32| -> Option<[i16; 108]> {
        let mut e = Emulator::new(s2, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0200;
        e.r[15] = 0x8008_0180;
        e.w32(0x8008_0200 + 16, 1);
        e.w32(0x8000_1B88, cs);
        e.w32(SCRATCH_STRENGTH, strength);
        e.set_handler(SYM_GET_JOB_CM, move |em| { em.r[4] = cm; em.rp });
        e.set_handler(SYM_GET_JOB_1D, move |em| { em.r[4] = cs; em.rp });
        e.set_handler(0x004B_3546, |em| em.rp);
        e.set_handler(0x004A_201C, |em| {
            let (dst, src, n) = (em.r[4], em.r[5], em.r[6]);
            for i in 0..n {
                let b = em.r8(src + i);
                em.w8(dst + i, b);
            }
            em.rp
        });
        let got: Rc<RefCell<Option<[i16; 108]>>> = Rc::new(RefCell::new(None));
        let gc = Rc::clone(&got);
        e.set_handler(0x004B_2088, move |em| {
            // MCAS struct layout: 12 sectors starting at +0x46, stride 0x1E (9 Q10 i16s + 12B tail)
            let mut mck = [0i16; 108];
            for sec in 0..12usize {
                let base = 0x46 + (sec as u32) * 0x1E;
                for k in 0..9usize {
                    mck[sec * 9 + k] = em.r16(em.r[5] + base + (k as u32) * 2) as i16;
                }
            }
            *gc.borrow_mut() = Some(mck);
            em.rp
        });
        e.run(VA_MCAS_HOOK, 50_000).expect("hook_mcas run");
        assert_eq!(e.r[15], 0x8008_0180, "hook_mcas SP unbalanced cm={cm} cs={cs} s={strength}");
        *got.borrow()
    };

    // 1. Sample modes covering every packed family across 1..=232 (deterministic randomized + boundaries)
    let mut modes = vec![4u32, 8, 9, 13, 14, 18, 19, 22, 23, 150, 151, 190, 191, 198, 199, 214, 215, 219, 220, 221, 222, 223, 224, 225, 232];
    for _ in 0..16 {
        modes.push(rng.range(1, u32::from(PACKED_MAX) + 1));
    }

    for &cm in &modes {
        for s in 0u32..=10 {
            if let Some(mat) = run_matrix(cm, s) {
                for &v in &mat {
                    assert!((-2047..=2047).contains(&v), "cm={cm} s={s}: Q7 matrix out of 12-bit signed range: {mat:?}");
                }
                if (14..=18).contains(&cm) {
                    assert_eq!(mat[0] + mat[1] + mat[2], 128, "optical mono cm={cm} s={s}: row sum != 128: {mat:?}");
                    assert_eq!(&mat[0..3], &mat[3..6]);
                    assert_eq!(&mat[0..3], &mat[6..9]);
                }
            }
        }
    }

    // verify stock cm=4..8 right-multiply (CC @ CMCM) differs from left-multiply (CMCM @ CC) on non-commuting FOV Classic Blue (cm=8)
    let fcb_m1 = run_matrix(8, 6).expect("stock cm=8 str=-1 commit");
    let fcb_p1 = run_matrix(8, 1).expect("stock cm=8 str=+1 commit");
    assert_ne!(fcb_m1, fcb_p1, "stock cm=8 must vary across strength");
    assert!(run_matrix(8, 11).is_none(), "stock cm=8 with corrupted strength > 10 must fall back to stock CM");

    // 2. 1D LUT monotonicity + distance-from-baseline monotonicity across randomized film/FP/DuoTone modes x sRGB/AdobeRGB
    let lut_modes = [19u32, 22, 23, rng.range(23, 151), rng.range(23, 151), 151, rng.range(151, 191), 220, 221, 222, 223, 224, 225, 232];
    for &cm in &lut_modes {
        let is_bw = (151..=190).contains(&cm) || (225..=232).contains(&cm);
        let is_duotone = (225..=232).contains(&cm);
        let inv_g = u16::from_be_bytes([
            s2[va_off(VA_CMCM_INVG_Q10 + cm * 2)],
            s2[va_off(VA_CMCM_INVG_Q10 + cm * 2 + 1)],
        ]) as usize;
        for cs in [1u32, 2u32] {
            let base_va = if cs == 2 { VA_ARGB_STD_LUT } else if is_bw { 0x0055_2C94 } else { 0x0054_CC94 };
            let raw_base = &s2[va_off(base_va)..va_off(base_va) + 4096];
            let base_lut: Vec<u8> = (0..4096)
                .map(|i| raw_base[((i * inv_g + 512) >> 10).min(4095)])
                .collect();
            let lut_zero = run_lut1d(cm, cs, 0);
            let mut prev_dist = 0u64;
            for &s in &ui_order {
                let lut = run_lut1d(cm, cs, s as u32);
                // identity at strength 0
                if s == 0 {
                    assert_eq!(lut, lut_zero);
                }
                // monotone non-decreasing across all 4096 entries
                for i in 0..4095 {
                    assert!(
                        lut[i] <= lut[i + 1],
                        "cm={cm} cs={cs} s={s}: 1D LUT non-monotone at {i}: {} > {}",
                        lut[i],
                        lut[i + 1]
                    );
                }
                // duotone +1..+5 keeps luma curve identical to 0
                if is_duotone && (1..=5).contains(&s) {
                    assert_eq!(lut, lut_zero, "duotone cm={cm} cs={cs} s={s} must keep luma curve at 1.0x");
                }
                let dist: u64 = lut.iter().zip(&base_lut).map(|(&a, &b)| u64::from(a.abs_diff(b))).sum();
                if s != 10 {
                    // allow small integer rounding slack (<= 64 over 4096 entries = 0.015 LSB avg)
                    assert!(
                        dist + 64 >= prev_dist,
                        "cm={cm} cs={cs} s={s}: distance from baseline decreased ({dist} < {prev_dist})"
                    );
                }
                prev_dist = dist;
            }
        }
    }

    // 3. MCAS bounds & identity check across randomized color modes x sRGB/AdobeRGB x strengths
    for &cm in &[19u32, 23, rng.range(23, 151), 220, 221, 222, 223, 224] {
        for cs in [1u32, 2u32] {
            let m0 = run_mcas(cm, cs, 0).expect("mcas commit at s=0");
            let mut prev_dist = 0u64;
            for &s in &ui_order {
                let ms = run_mcas(cm, cs, s as u32).expect("mcas commit");
                if s == 0 {
                    assert_eq!(ms, m0);
                }
                let mut dist = 0u64;
                for (k, &v) in ms.iter().enumerate() {
                    assert!((-2047..=2047).contains(&v), "mcas cm={cm} cs={cs} s={s} k={k} out of range: {v}");
                    let diag = matches!(k % 9, 0 | 4 | 8);
                    let id = if diag { 1024i32 } else { 0i32 };
                    dist += (i32::from(v) - id).unsigned_abs() as u64;
                }
                if s != 10 {
                    assert!(dist + 16 >= prev_dist, "mcas cm={cm} cs={cs} s={s}: dist {dist} < {prev_dist}");
                }
                prev_dist = dist;
            }
        }
    }

    // 4. 3D LUT vertex scaling bounds & identity across randomized modes x sRGB/AdobeRGB x strengths
    for &(cm, is_fp) in &[(19u32, false), (rng.range(23, 151), false), (220u32, true), (221u32, true), (222u32, true), (223u32, true)] {
        for cs in [1u32, 2u32] {
            let src_va = if is_fp {
                (if cs == 2 { VA_FP_LUT3D_ARGB } else { VA_FP_LUT3D_SRGB }) + (cm - 220) * LUT3D_STRIDE as u32
            } else {
                (if cs == 2 { VA_LUT3D_ARGB } else { VA_LUT3D_SRGB }) + (cm - 19) * LUT3D_STRIDE as u32
            };
            let src_bytes = &s2[va_off(src_va)..va_off(src_va) + 17 * 9 * 9 * 3];
            for s in 0u32..=10 {
                let mut e = Emulator::new(s2, DELTA);
                e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
                e.r[15] = 0x8008_0100;
                e.r[4] = src_va;
                e.r[5] = 0; // bias=0 (ROM already stored biased ^ 0x80)
                e.w32(SCRATCH_STRENGTH, s);
                e.run(VA_STR_SAK_EXPAND, 200_000).expect("str_sak_expand");
                assert_eq!(e.r[15], 0x8008_0100, "str_sak_expand SP unbalanced");
                let alpha = i32::from(EFFECT_ALPHA_Q8[s as usize]);
                for v in 0..(17 * 9 * 9) {
                    let ycb_sdram = 0x8010_C800 + (v as u32) * 4;
                    let cr_sdram = 0x8010_DD84 + (v as u32);
                    let got = [e.r8(ycb_sdram + 1), e.r8(ycb_sdram + 3), e.r8(cr_sdram)];
                    let ycb_sram = 0x6A01_9D00 + (v as u32) * 4;
                    let cr_sram = 0x6A01_B284 + (v as u32);
                    assert_eq!([e.r8(ycb_sram + 1), e.r8(ycb_sram + 3), e.r8(cr_sram)], got, "sak sram mirror mismatch v={v}");
                    for c in 0..3 {
                        let raw_s8 = (src_bytes[v * 3 + c] ^ 0x80) as i8 as i32;
                        let exp_s8 = if s == 0 {
                            raw_s8
                        } else {
                            ((raw_s8 * alpha + 128) >> 8).clamp(-128, 127)
                        };
                        let exp_biased = (exp_s8 + 128) as u8;
                        assert_eq!(got[c], exp_biased, "sak vertex mismatch cm={cm} cs={cs} s={s} v={v} c={c}");
                    }
                }
            }
        }
    }
}

#[test]
fn prop_raw_negative_and_flat_scan_invariants() {
    let s2 = &*FIRM;

    // 1. All 21 paperless Bank A packed 1D LUTs (16 color neg + 5 B&W) x sRGB/AdobeRGB: strictly non-decreasing & full-range
    for idx in 0..NEG_FLAT_COUNT {
        for &(name, base) in &[("sRGB", VA_NEG_LUTS_SRGB), ("AdobeRGB", VA_NEG_LUTS_ARGB)] {
            let off = va_off(base + (idx * LUT1D_PACKED_STRIDE) as u32);
            let lut = unpack_lut1d_512(&s2[off..off + LUT1D_PACKED_STRIDE]);
            for i in 0..4095 {
                assert!(lut[i] <= lut[i + 1], "flat neg idx={idx} {name} non-monotone at {i}: {} > {}", lut[i], lut[i + 1]);
            }
            assert!(lut[4095] > lut[0].saturating_add(100), "flat neg idx={idx} {name} degenerate range [{}, {}]", lut[0], lut[4095]);
        }
    }

    // run VA_NEG_INV_SUB in FR80 on a YCbCr frame (r5 = packed_cm: 215 B&W, 199 C-41)
    let run_neg_inv = |img: &Ycc, is_bw: bool| -> Ycc {
        let (mut e, planes, _) = emu_job(s2, img);
        e.w32(EMU_CTX, IMG_VA[0]);
        e.w32(EMU_CTX + 4, IMG_VA[1]);
        e.w32(EMU_CTX + 8, IMG_VA[2]);
        e.w32(EMU_CTX + 12, img.w);
        e.w32(EMU_CTX + 16, img.h);
        e.w32(EMU_CTX + 20, img.w);
        e.w32(EMU_CTX + 24, img.w / 2);
        e.r[4] = EMU_CTX;
        e.r[5] = if is_bw { u32::from(PACKED_BW_FLAT0) } else { u32::from(PACKED_NEG_FLAT0) };
        e.run(VA_NEG_INV_SUB, 2_000_000).expect("neg_inv run");
        assert_eq!(e.r[15], EMU_SP, "neg_inv SP unbalanced");
        emu_out(&e, planes, img).unwrap()
    };

    // 2. Neutral gray ramp 0..=255 (256x2 frame)
    let mut ramp = Ycc { w: 256, h: 2, p: [vec![0; 512], vec![128; 256], vec![128; 256]] };
    for x in 0..256 {
        ramp.p[0][x] = x as u8;
        ramp.p[0][256 + x] = x as u8;
    }

    // 2a. B&W silver negative inversion: exact lut[y] = 240 - ((y * 225 + 128) >> 8), monotone non-increasing, neutral chroma
    let bw_out = run_neg_inv(&ramp, true);
    for x in 0..256 {
        let exp = (240 - ((x * 225 + 128) >> 8)) as u8;
        assert_eq!(bw_out.p[0][x], exp, "B&W neg ramp x={x}");
        if x > 0 {
            assert!(bw_out.p[0][x] <= bw_out.p[0][x - 1], "B&W neg ramp non-monotone at x={x}");
        }
    }
    assert!(bw_out.p[1].iter().all(|&c| c == 128));
    assert!(bw_out.p[2].iter().all(|&c| c == 128));

    // 2b. C-41 orange-mask inversion: monotonic non-increasing R,G,B + orange mask hue R > G > B at clear base
    let ycc_to_rgb = |y: u8, cb: u8, cr: u8| -> [f64; 3] {
        let (yf, cbf, crf) = (f64::from(y), f64::from(cb) - 128.0, f64::from(cr) - 128.0);
        [
            (yf + 1.402 * crf).clamp(0.0, 255.0),
            (yf - 0.344136 * cbf - 0.714136 * crf).clamp(0.0, 255.0),
            (yf + 1.772 * cbf).clamp(0.0, 255.0),
        ]
    };
    let c41_out = run_neg_inv(&ramp, false);
    let mut prev_rgb = [256.0f64; 3];
    for x in 0..256 {
        if x > 0 {
            assert!(c41_out.p[0][x] <= c41_out.p[0][x - 1], "C-41 ramp Y increased at x={x}");
        }
        let rgb = ycc_to_rgb(c41_out.p[0][x], c41_out.p[1][x / 2], c41_out.p[2][x / 2]);
        for c in 0..3 {
            // 1-LSB 8-bit Cb quantization equals 1.772 LSB in B (BT.601)
            assert!(rgb[c] <= prev_rgb[c] + 2.0, "C-41 ramp ch={c} increased at x={x}: {} > {}", rgb[c], prev_rgb[c]);
        }
        prev_rgb = rgb;
    }
    let clear_rgb = ycc_to_rgb(c41_out.p[0][0], c41_out.p[1][0], c41_out.p[2][0]);
    assert!(clear_rgb[0] > clear_rgb[1] && clear_rgb[1] > clear_rgb[2], "C-41 clear base must be orange (R>G>B): {clear_rgb:?}");
    let dmax_rgb = ycc_to_rgb(c41_out.p[0][255], c41_out.p[1][127], c41_out.p[2][127]);
    assert!(dmax_rgb[0] <= 20.0 && dmax_rgb[1] <= 16.0 && dmax_rgb[2] <= 12.0, "C-41 dmax too bright: {dmax_rgb:?}");

    // 3. Randomized 256-pixel RGB -> YCbCr -> FR80 C-41 neg_inv -> analytical inversion round-trip accuracy
    let mut rng = Rng::new(0xC410_5CA4_1234_5678u64);
    let mut pairs = Vec::with_capacity(256);
    let mut img = Ycc { w: 512, h: 1, p: [vec![0; 512], vec![128; 256], vec![128; 256]] };
    for i in 0..256 {
        let r = rng.range(16, 241) as u8;
        let g = rng.range(16, 241) as u8;
        let b = rng.range(16, 241) as u8;
        pairs.push([r, g, b]);
        let y = (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)).round().clamp(0.0, 255.0) as u8;
        let cb = (128.0 - 0.168736 * f64::from(r) - 0.331264 * f64::from(g) + 0.5 * f64::from(b)).round().clamp(0.0, 255.0) as u8;
        let cr = (128.0 + 0.5 * f64::from(r) - 0.418688 * f64::from(g) - 0.081312 * f64::from(b)).round().clamp(0.0, 255.0) as u8;
        img.p[0][2 * i] = y;
        img.p[0][2 * i + 1] = y;
        img.p[1][i] = cb;
        img.p[2][i] = cr;
    }
    let neg_out = run_neg_inv(&img, false);
    let mask = Config::default().m5.neg_mask;
    for (i, &[r, g, b]) in pairs.iter().enumerate() {
        let neg_rgb = ycc_to_rgb(neg_out.p[0][2 * i], neg_out.p[1][i], neg_out.p[2][i]);
        let orig = [f64::from(r), f64::from(g), f64::from(b)];
        for c in 0..3 {
            let base = f64::from(mask.base[c]);
            let dmax = f64::from(mask.dmax[c]);
            let recovered = ((base - neg_rgb[c]) / (base - dmax) * 255.0).clamp(0.0, 255.0);
            assert!(
                (recovered - orig[c]).abs() <= 6.0,
                "C-41 round-trip ch={c} idx={i}: orig={} recovered={recovered:.1} neg={:.1}",
                orig[c],
                neg_rgb[c]
            );
        }
    }

    // 4. Randomized valid NegMaskCfg affine table invariants
    for _ in 0..32 {
        let mut base = [0u8; 3];
        let mut dmax = [0u8; 3];
        for c in 0..3 {
            dmax[c] = rng.range(0, 64) as u8;
            base[c] = rng.range(u32::from(dmax[c]) + 16, 256) as u8;
        }
        let (a_q8, b_ycc) = build_neg_affine_q8(base, dmax);
        // Y-to-Y diagonal must be negative (brighter scene -> darker negative) and in [-256, -15]
        assert!(a_q8[0] < 0 && a_q8[0] >= -256, "Q8 Y->Y slope out of bounds: {a_q8:?}");
        assert!(b_ycc[0] >= 16, "clear-base Y too dark: {b_ycc:?}");
    }
}

#[test]
fn prop_duotone_invariants() {
    let s2 = &*FIRM;
    let fp = fp_profiles();
    let ui_order = [10usize, 9, 8, 7, 6, 0, 1, 2, 3, 4, 5];

    assert_eq!(fp.duotone.len(), 8);
    for (pal, prof) in fp.duotone.iter().enumerate() {
        // 1. Monochrome CMCM purity + unit gain
        assert_eq!(&prof.cmcm_q10[0..3], &prof.cmcm_q10[3..6], "duotone pal={pal} non-mono rows");
        assert_eq!(&prof.cmcm_q10[0..3], &prof.cmcm_q10[6..9], "duotone pal={pal} non-mono rows");
        let sum: i32 = prof.cmcm_q10[0..3].iter().map(|&v| i32::from(v)).sum();
        assert!((1022..=1026).contains(&sum), "duotone pal={pal} CMCM sum={sum}");

        // 2. Both sRGB and AdobeRGB 1D LUTs strictly monotone non-decreasing & full dynamic range
        for &(name, lut) in &[("sRGB", &prof.lut_srgb_raw), ("AdobeRGB", &prof.lut_argb_raw)] {
            for i in 0..4095 {
                assert!(lut[i] <= lut[i + 1], "duotone pal={pal} {name} LUT non-monotone at {i}");
            }
            assert!(lut[4095] > lut[0].saturating_add(80), "duotone pal={pal} {name} degenerate range [{}, {}]", lut[0], lut[4095]);
        }

        // 3. FR80 str_blend_toner across all 11 strengths: exact identity at 0, signed i8 offsets in [-127, 127], monotone chroma magnitude
        let rom_va = VA_FP_TONER + (pal as u32) * 512;
        let mut prev_mag = [0u8; 512];
        for &s in &ui_order {
            let mut e = Emulator::new(s2, DELTA);
            e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e.r[15] = 0x8008_0100;
            e.r[4] = rom_va;
            e.w32(SCRATCH_STRENGTH, s as u32);
            e.run(VA_STR_BLEND_TONER, 50_000).expect("str_blend_toner");
            assert_eq!(e.r[15], 0x8008_0100, "str_blend_toner SP unbalanced pal={pal} s={s}");
            let out_va = e.r[0];
            assert_eq!(out_va, SCRATCH_TONER_BUF, "strength {s} must stage toner LUT in Work SRAM SCRATCH_TONER_BUF");
            for (k, prev) in prev_mag.iter_mut().enumerate() {
                let d = e.r8(out_va + k as u32) as i8;
                assert!(d >= -127, "toner offset overflow pal={pal} s={s} k={k}: {d}");
                let src_d = prof.toner_cb_cr[k] as i8;
                if src_d == 0 {
                    assert_eq!(d, 0, "zero chroma offset broken pal={pal} s={s} k={k}");
                }
                let mag = d.unsigned_abs();
                if s != 10 {
                    assert!(mag >= *prev, "duotone pal={pal} s={s} k={k}: |delta| decreased ({mag} < {})", *prev);
                }
                *prev = mag;
            }
        }
    }
}

#[test]
fn prop_m5_nor_and_bank_b_invariants_all_models() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    check_nor_tables(&pack).expect("NOR table layout check");

    let mut fw_paths: Vec<(&str, std::path::PathBuf)> = vec![("DP2M", root.join("data/DP2MV105.bin"))];
    for (name, env_key, rel) in [
        ("DP1M", "DP1M_FW", "data/ref/DP1MV104.bin"),
        ("DP3M", "DP3M_FW", "data/ref/DP3MV102.bin"),
    ] {
        let p = std::env::var_os(env_key).map_or_else(|| root.join(rel), std::path::PathBuf::from);
        if p.is_file() {
            fw_paths.push((name, p));
        }
    }

    for (name, path) in fw_paths {
        let fw = std::fs::read(&path).unwrap_or_else(|e| panic!("read {name} {}: {e}", path.display()));
        let model = CameraModel::from_pkg_bytes(&fw).expect("Merrill package");
        let s2_off = model.s2_off();
        let stock_s2 = &fw[s2_off..s2_off + S2_LEN];

        // stock Bank A must be zero-filled
        assert!(
            stock_s2[va_off(VA_BANK_A_START)..va_off(VA_NOR_END)].iter().all(|&b| b == 0),
            "{name}: stock Bank A not zero"
        );

        let built = build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default())
            .unwrap_or_else(|e| panic!("{name}: build_m5 failed: {e}"));
        assert_eq!(built.len(), S2_LEN);
        assert_eq!(
            &built[va_off(0x0010_0000)..va_off(0x0048_0000)],
            &stock_s2[va_off(0x0010_0000)..va_off(0x0048_0000)],
            "{name}: preserved Bank B region (0x00100000..0x00480000) modified"
        );
        assert_eq!(&built[NOR_END_OFF..], &stock_s2[NOR_END_OFF..], "{name}: tail >= 0x800000 modified");
        assert_eq!(stored_checksum(&built), m5_checksum(&built), "{name}: M5 checksum mismatch");
    }
}

#[test]
fn m5_stock_updater_flash_pass_all_models() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    let mut fw_paths: Vec<(&str, std::path::PathBuf)> = vec![("DP2M", root.join("data/DP2MV105.bin"))];
    for (name, env_key, rel) in [
        ("DP1M", "DP1M_FW", "data/ref/DP1MV104.bin"),
        ("DP3M", "DP3M_FW", "data/ref/DP3MV102.bin"),
    ] {
        let p = std::env::var_os(env_key).map_or_else(|| root.join(rel), std::path::PathBuf::from);
        if p.is_file() {
            fw_paths.push((name, p));
        }
    }

    for (name, path) in fw_paths {
        let fw = std::fs::read(&path).unwrap_or_else(|e| panic!("read {name} {}: {e}", path.display()));
        let model = CameraModel::from_pkg_bytes(&fw).expect("Merrill package");
        let stock_s2 = &fw[model.s2_off()..model.s2_off() + S2_LEN];
        let built = build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default())
            .unwrap_or_else(|e| panic!("{name}: build_m5 failed: {e}"));
        let stats = bench::verify_m5_post_stock_updater(&built, stock_s2)
            .unwrap_or_else(|e| panic!("{name}: post-stock-updater M5 verify failed: {e}"));
        assert_eq!(stats.bank_b_diff_bytes, 0, "{name}: Bank B must have 0 modified bytes");
        assert_eq!(stats.updater_keep_diff_bytes, 0, "{name}: updater-preserved region must be untouched");
        assert!(stats.bank_a_free > 0, "{name}: Bank A free bytes must be positive");
    }
}

#[test]
fn lut1d_packing_error_and_halation_seams_invariants() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("data/DP2MV105.bin");
    let model = CameraModel::from_pkg_bytes(&fw).expect("DP2M");
    let stock_s2 = &fw[model.s2_off()..model.s2_off() + S2_LEN];
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();

    let lut_err = bench::measure_lut1d_packing_error(stock_s2, &pack);
    assert!(lut_err.lut_count >= 350, "expected full recipe coverage, got {}", lut_err.lut_count);
    assert_eq!(
        lut_err.max_lsb_err, 0,
        "512 B lossless run-length 1D LUT max LSB error regressed to {} at {}",
        lut_err.max_lsb_err,
        lut_err.worst_lut_name
    );
    assert_eq!(lut_err.rms_lsb_err, 0.0, "512 B lossless 1D LUT RMS error must be 0.0, got {:.4}", lut_err.rms_lsb_err);

    let seams = bench::measure_halation_mcu_discontinuity(&FIRM).expect("halation seam measure");
    assert_eq!(seams.len(), 2);
    for s in &seams {
        assert!(s.y_ratio_8x8.is_finite() && s.y_ratio_16x16.is_finite(), "{}: non-finite Y ratio", s.label);
        assert!(s.cr_ratio_8x8.is_finite() && s.cr_ratio_16x16.is_finite(), "{}: non-finite Cr ratio", s.label);
        // isotropic 2x[1,2,1]/4 gaussian + 8x1 Q6 lerp seam bounds
        assert!(s.y_ratio_8x8 < 1.06, "{}: Y 8x8 seam regressed to {:.3}x", s.label, s.y_ratio_8x8);
        assert!(s.cr_ratio_8x8 < 1.10, "{}: Cr 8x8 seam regressed to {:.3}x", s.label, s.cr_ratio_8x8);
        assert!(s.cr_ratio_16x16 < 1.10, "{}: Cr 16x16 seam regressed to {:.3}x", s.label, s.cr_ratio_16x16);
    }
}

#[test]
fn gr_hdf_neutral_white_colored_neon_and_prefused_halation() {
    let (w, h) = (128u32, 64u32);
    let make_spot = |y_hi: u8, cb_hi: u8, cr_hi: u8| {
        let mut p = [vec![24u8; (w * h) as usize], vec![128u8; (w * h / 2) as usize], vec![128u8; (w * h / 2) as usize]];
        for y in 24..40 {
            for x in 56..72 {
                p[0][(y * w + x) as usize] = y_hi;
                p[1][(y * (w / 2) + x / 2) as usize] = cb_hi;
                p[2][(y * (w / 2) + x / 2) as usize] = cr_hi;
            }
        }
        Ycc { w, h, p }
    };

    // 1. neutral white highlight with standalone GR HDF 1/4 & 1/2: brightens surrounding dark ring with zero warm drift
    let white = make_spot(252, 128, 128);
    let out_q = run_driver(&FIRM, 3, (1 << 19) | 1, &white, None, true).unwrap().out.unwrap();
    let out_h = run_driver(&FIRM, 3, (2 << 19) | 1, &white, None, true).unwrap().out.unwrap();
    let ring_y_q = out_q.p[0][(32 * w + 46) as usize];
    let ring_y_h = out_h.p[0][(32 * w + 46) as usize];
    assert!(ring_y_q > 28, "HDF 1/4 must bloom dark ring around neutral white highlight, got Y={ring_y_q}");
    assert!(ring_y_h > ring_y_q, "HDF 1/2 ({ring_y_h}) must bloom stronger than HDF 1/4 ({ring_y_q})");
    let ring_cb_q = out_q.p[1][(32 * (w / 2) + 23) as usize];
    let ring_cr_q = out_q.p[2][(32 * (w / 2) + 23) as usize];
    assert!(ring_cb_q.abs_diff(128) <= 2 && ring_cr_q.abs_diff(128) <= 2,
        "neutral white HDF must preserve neutral chroma, got Cb={ring_cb_q} Cr={ring_cr_q}");

    // 2. colored neon cyan/magenta highlight: peak_rgb chroma preservation carries highlight color into halo
    let neon = make_spot(244, 210, 52);
    let out_n = run_driver(&FIRM, 3, (2 << 19) | 1, &neon, None, true).unwrap().out.unwrap();
    let neon_cb = out_n.p[1][(32 * (w / 2) + 23) as usize];
    let neon_cr = out_n.p[2][(32 * (w / 2) + 23) as usize];
    assert!(neon_cb > 132 && neon_cr < 124,
        "colored neon HDF must preserve source chroma in halo ring, got Cb={neon_cb} Cr={neon_cr}");

    // 3. dark shadow frame stays completely untouched
    let dark = Ycc {
        w,
        h,
        p: [vec![40u8; (w * h) as usize], vec![128u8; (w * h / 2) as usize], vec![128u8; (w * h / 2) as usize]],
    };
    let out_dark = run_driver(&FIRM, 3, (2 << 19) | 1, &dark, None, true).unwrap().out.unwrap();
    assert_eq!(out_dark.p, dark.p, "dark shadow frame must be untouched by GR HDF");

    // 4. pre-fused Halation + GR HDF 1/4 runs in single scatter pass and produces warm + luminous bloom
    let out_both = run_driver(&FIRM, 3, (1 << 19) | (4 << 2) | 1, &white, None, true).unwrap().out.unwrap();
    let both_y = out_both.p[0][(32 * w + 46) as usize];
    let both_cr = out_both.p[2][(32 * (w / 2) + 23) as usize];
    assert!(both_y > ring_y_q, "pre-fused Halation+HDF Y ({both_y}) must exceed standalone HDF Y ({ring_y_q})");
    assert!(both_cr > 134, "pre-fused Halation+HDF must carry warm crimson Cr halo, got Cr={both_cr}");

    // 5. smooth highlight gradient seam invariants (8x1 Q7 luma + fused Q1 chroma)
    let hdf_seams = bench::measure_hdf_mcu_discontinuity(&FIRM).expect("hdf seam measure");
    assert_eq!(hdf_seams.len(), 3);
    for s in &hdf_seams {
        assert!(s.y_ratio_8x8 <= 1.04, "{}: Y 8x8 seam regressed to {:.3}x", s.label, s.y_ratio_8x8);
        assert!(s.cb_ratio_16x16 <= 1.05, "{}: Cb 16x16 seam regressed to {:.3}x", s.label, s.cb_ratio_16x16);
        assert!(s.cr_ratio_16x16 <= 1.05, "{}: Cr 16x16 seam regressed to {:.3}x", s.label, s.cr_ratio_16x16);
        if s.label.starts_with("GR HDF") {
            assert!(s.y_ratio_16x16 <= 1.04, "{}: Y 16x16 seam regressed to {:.3}x", s.label, s.y_ratio_16x16);
            assert_eq!(s.max_cb_dev, 0, "{}: neutral white Cb drifted by {}", s.label, s.max_cb_dev);
            assert_eq!(s.max_cr_dev, 0, "{}: neutral white Cr drifted by {}", s.label, s.max_cr_dev);
        } else {
            assert!(s.y_ratio_16x16 <= 1.07, "{}: Y 16x16 seam regressed to {:.3}x", s.label, s.y_ratio_16x16);
        }
    }

    // 6. edge cases: odd height (8x1 path), mixed-sign chroma crossing (sfac slow clamp), and Y=0/Cb=0/255 saturation
    let (ow, oh) = (128u32, 65u32);
    let mut edge = Ycc {
        w: ow,
        h: oh,
        p: [vec![0u8; (ow * oh) as usize], vec![252u8; (ow / 2 * oh) as usize], vec![3u8; (ow / 2 * oh) as usize]],
    };
    for y in 20..44 {
        for x in 16..56 {
            edge.p[0][(y * ow + x) as usize] = 255;
            edge.p[1][(y * (ow / 2) + x / 2) as usize] = 248; // strong +Cb on left
            edge.p[2][(y * (ow / 2) + x / 2) as usize] = 8;   // strong -Cr on left
        }
        for x in 72..112 {
            edge.p[0][(y * ow + x) as usize] = 255;
            edge.p[1][(y * (ow / 2) + x / 2) as usize] = 8;   // strong -Cb on right (crosses neutral)
            edge.p[2][(y * (ow / 2) + x / 2) as usize] = 248; // strong +Cr on right (crosses neutral)
        }
    }
    let out_edge = run_driver(&FIRM, 3, (3 << 19) | (3 << 13) | (4 << 2) | 1, &edge, None, true).unwrap().out.unwrap();
    // near left disc: +Cb must saturate at <= 255 (never wrap to < 128), -Cr must clamp at >= 0 (never wrap to > 128)
    let l_cb = out_edge.p[1][(32 * (ow / 2) + 4) as usize];
    let l_cr = out_edge.p[2][(32 * (ow / 2) + 4) as usize];
    assert!(l_cb >= 252, "saturated +Cb wrapped around on odd-H HDF+Halo: got {l_cb}");
    assert!(l_cr <= 3, "saturated -Cr wrapped around on odd-H HDF+Halo: got {l_cr}");
    // mid-gap between opposing discs: mixed-sign chroma crossing must stay bounded without wraparound
    for x in 28..36 {
        let cb = out_edge.p[1][(32 * (ow / 2) + x) as usize];
        let cr = out_edge.p[2][(32 * (ow / 2) + x) as usize];
        assert!(cb >= 180, "mixed-sign Cb crossing wrapped/underflowed at pair {x}: {cb}");
        assert!(cr <= 128, "mixed-sign Cr crossing wrapped/overflowed at pair {x}: {cr}");
    }
    // last row (odd index 64) must remain untouched/clean in dark corners
    assert!(out_edge.p[0][((oh - 1) * ow) as usize] <= 64);
}

#[test]
fn quartz_date_back_formats_crop_raw_neg_skip_and_ipc_validation() {
    // packed: [2:0]=fmt (1='YY MM DD, 2=YYYY MM DD, 3=MM DD 'YY, 4=DD MM 'YY), [9:3]=yy_off, [13:10]=mm, [18:14]=dd
    let pack_date = |fmt: u32, yr_off: u32, mon: u32, day: u32| -> u32 {
        (fmt & 7) | ((yr_off & 0x7F) << 3) | ((mon & 0xF) << 10) | ((day & 0x1F) << 14)
    };
    let (w, h) = (320u32, 240u32);
    let base = Ycc {
        w,
        h,
        p: [vec![24u8; (w * h) as usize], vec![128u8; (w * h / 2) as usize], vec![128u8; (w * h / 2) as usize]],
    };
    let qoff = (SCRATCH_QUARTZ_DATE - SCRATCH_BASE) as usize;

    // 1. date off -> 0 pixel diff (and driver skips quartz imprint)
    let off_shot = run_driver(&FIRM, 3, 1, &base, None, true).unwrap().out.unwrap();
    assert_eq!(off_shot.p, base.p, "quartz date off must not touch image");

    // 2. all 4 formats (1..=4) on 2026-04-17: distinct bitmaps, strictly in bottom-right, warm orange LED YCbCr
    let mut outs = Vec::new();
    for fmt in 1u32..=4 {
        let mut sc = vec![0u8; SCRATCH_LEN];
        sc[qoff..qoff + 4].copy_from_slice(&pack_date(fmt, 26, 4, 17).to_be_bytes());
        let out = run_driver_with_scratch(&FIRM, 3, 1, &base, None, true, Some(&sc)).unwrap().out.unwrap();
        let mut changed = 0usize;
        let (mut max_y, mut min_cb, mut max_cr) = (0u8, 255u8, 0u8);
        for y in 0..h {
            for x in 0..w {
                let py = out.p[0][(y * w + x) as usize];
                if py != 24 {
                    changed += 1;
                    assert!(y >= h / 2 && x >= w / 3, "fmt={fmt}: date pixel at ({x},{y}) outside bottom-right");
                    max_y = max_y.max(py);
                    min_cb = min_cb.min(out.p[1][(y * (w / 2) + x / 2) as usize]);
                    max_cr = max_cr.max(out.p[2][(y * (w / 2) + x / 2) as usize]);
                }
            }
        }
        assert!(changed > 50, "fmt={fmt}: expected visible quartz imprint, got {changed} changed px");
        assert!(max_y > 150 && max_cr > 140 && min_cb < 120,
            "fmt={fmt}: expected warm orange LED YCbCr, got max_y={max_y} min_cb={min_cb} max_cr={max_cr}");
        outs.push(out.p[0].clone());
    }
    for i in 0..4 {
        for j in (i + 1)..4 {
            assert_ne!(outs[i], outs[j], "quartz formats {} and {} must render distinct strings", i + 1, j + 1);
        }
    }

    // 3. crop-aware placement on real JPEG S (1632x1088) with 16:9 crop (crop_mode=2):
    //    must imprint strictly inside active crop rect and leave letterbox bars completely untouched
    {
        let (cw, ch) = (1632u32, 1088u32);
        let rect = crop_rect(cw as u16, ch as u16, 2).expect("16:9 crop rect for 1632x1088");
        let (rx, ry, rw, rh) = (u32::from(rect[0]), u32::from(rect[1]), u32::from(rect[2]), u32::from(rect[3]));
        let cimg = Ycc {
            w: cw,
            h: ch,
            p: [vec![24u8; (cw * ch) as usize], vec![128u8; (cw * ch / 2) as usize], vec![128u8; (cw * ch / 2) as usize]],
        };
        let mut sc = vec![0u8; SCRATCH_LEN];
        sc[qoff..qoff + 4].copy_from_slice(&pack_date(1, 26, 4, 17).to_be_bytes());
        let out = run_driver_with_scratch(&FIRM, 3, (2 << 8) | 1, &cimg, None, true, Some(&sc)).unwrap().out.unwrap();
        let mut in_crop_changed = 0usize;
        for y in 0..ch {
            for x in 0..cw {
                let py = out.p[0][(y * cw + x) as usize];
                let inside = x >= rx && x < rx + rw && y >= ry && y < ry + rh;
                if !inside {
                    assert_eq!(py, 24, "16:9 crop quartz date bled outside crop box at ({x},{y})");
                } else if py != 24 {
                    in_crop_changed += 1;
                }
            }
        }
        assert!(in_crop_changed > 500, "16:9 cropped quartz date must imprint inside crop window, got {in_crop_changed}");
    }

    // 4. Raw Negative (post_mode==1) must skip quartz date imprint completely
    {
        let mut sc = vec![0u8; SCRATCH_LEN];
        sc[qoff..qoff + 4].copy_from_slice(&pack_date(1, 26, 4, 17).to_be_bytes());
        let raw_p1d = 0x85; // (packed_1d & 0x84) == 0x84 -> Raw Negative (post_mode == 1)
        let no_date = run_driver(&FIRM, u32::from(PACKED_NEG_FLAT0), raw_p1d, &base, None, true).unwrap().out.unwrap();
        let with_date = run_driver_with_scratch(&FIRM, u32::from(PACKED_NEG_FLAT0), raw_p1d, &base, None, true, Some(&sc)).unwrap().out.unwrap();
        assert_eq!(with_date.p, no_date.p, "Raw Negative must skip quartz date imprint");
    }

    // 5. IPC unpack validation (cmd[0x23][2:1] -> hdf_lvl, cmd[0x2E..=0x30] LE -> SCRATCH_QUARTZ_DATE)
    let run_ipc = |b23: u8, b2e: u8, b2f: u8, b30: u8| -> (u32, u32) {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let (cmd_va, slot_va) = (0x8008_1000u32, 0x8008_1200u32);
        e.w8(cmd_va + 5, 3);
        e.w8(cmd_va + 6, 1);
        e.w8(cmd_va + 0x0C, 0);
        e.w8(cmd_va + 0x23, b23);
        e.w8(cmd_va + 0x2E, b2e);
        e.w8(cmd_va + 0x2F, b2f);
        e.w8(cmd_va + 0x30, b30);
        e.w32(slot_va + 0x150, 3);
        e.w32(slot_va + 0x14C, 1);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w32(0x8008_0800 + 8, cmd_va);
        e.r[4] = 5;
        e.r[5] = slot_va;
        e.set_handler(0x004D_CC48, |em| em.rp);
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        (e.r32(slot_va + 0x14C), e.r32(SCRATCH_QUARTZ_DATE))
    };
    let packed = pack_date(2, 26, 4, 17);
    let le = packed.to_le_bytes();
    let (slot_ok, q_ok) = run_ipc(2 << 1, le[0], le[1], le[2]);
    assert_eq!((slot_ok >> 19) & 3, 2, "IPC must unpack hdf_lvl=2 into slot[+0x14C][20:19]");
    assert_eq!(q_ok, packed, "IPC must unpack valid 19-bit quartz date");
    // stock M6M all-zero bytes -> hdf=0, quartz=0
    let (slot_z, q_z) = run_ipc(0, 0, 0, 0);
    assert_eq!((slot_z >> 19) & 3, 0);
    assert_eq!(q_z, 0);
    // invalid fmt=0/5, month=0/13, day=0, or nonzero upper bits -> rejected to 0; day=31 -> accepted
    let valid_31 = pack_date(1, 26, 4, 31);
    for (word, expect_ok) in [
        (pack_date(0, 26, 4, 17), false),
        (pack_date(5, 26, 4, 17), false),
        (pack_date(1, 26, 0, 17), false),
        (pack_date(1, 26, 13, 17), false),
        (pack_date(1, 26, 4, 0), false),
        (valid_31 | (7 << 19), false),
        (valid_31, true),
    ] {
        let b = word.to_le_bytes();
        let (slot_got, q_got) = run_ipc(0, b[0], b[1], b[2]);
        if expect_ok {
            assert_eq!(q_got, word, "valid quartz date {word:#x} must pass");
        } else {
            assert_eq!(q_got, 0, "invalid quartz date {word:#x} must be rejected to 0");
            assert_eq!((slot_got >> 21) & 7, 0, "invalid cmd[0x2E..=0x30] {word:#x} must also zero vig_mode");
        }
    }
    let afn_word = valid_31 | (1 << 22);
    let b = afn_word.to_le_bytes();
    let (slot_afn, q_afn) = run_ipc(0, b[0], b[1], b[2]);
    assert_eq!(q_afn, valid_31, "AFN bit must not invalidate an otherwise valid quartz date");
    assert_eq!((slot_afn >> 24) & 1, 1);
    // vig_mode 0..=3 in bits [20:19] unpacks cleanly; retired 4..=6 (bit 21 set) must be rejected to 0
    for vig in 0u32..=6 {
        let exp_v = if vig <= 3 { vig } else { 0 };
        let b_only = (vig << 19).to_le_bytes();
        let (slot_v, q_v) = run_ipc(0, b_only[0], b_only[1], b_only[2]);
        assert_eq!((slot_v >> 21) & 7, exp_v, "vig={vig} without quartz date mismatch");
        assert_eq!(q_v, 0, "vig={vig} without quartz date must keep quartz=0");

        let b_both = ((vig << 19) | valid_31).to_le_bytes();
        let (slot_b, q_b) = run_ipc(0, b_both[0], b_both[1], b_both[2]);
        assert_eq!((slot_b >> 21) & 7, exp_v, "vig={vig} with quartz date mismatch");
        assert_eq!(q_b, if vig <= 3 { valid_31 } else { 0 }, "vig={vig} quartz date mismatch");
    }
}

#[test]
fn spatial_gain_vignette_hooks_and_radial_geometry() {
    verify_spatial_gain_vignette(&FIRM).expect("SpatialGain vignette verification must pass");
    // monotonicity at corner (stock_q = 140 -> 1.047x): Off < +1 < +2 < +3; retired 4..=6 stay Off
    let vals: Vec<u8> = (0u32..=3).map(|v| ref_sgain_mod(140, 0, 0, 0, v)).collect();
    for w in vals.windows(2) {
        assert!(w[0] < w[1], "corner gain must be strictly increasing from Off to +3: {vals:?}");
    }
    for retired in 4u32..=6 {
        assert_eq!(ref_sgain_mod(140, 0, 0, 0, retired), 140, "retired vig={retired} must stay stock");
    }
}

#[test]
fn grain_fast_swar_saturation_and_scatter_grain_fx6() {
    let (w, h) = (64u32, 32u32);
    // pure grain (fx=2 -> VA_GRAIN_FAST 8x2 SWAR) on Y=0, 128, 255: no byte-lane wrap/carry
    for &(y_in, label) in &[(0u8, "black"), (128u8, "midgrey"), (255u8, "white")] {
        let img = Ycc {
            w,
            h,
            p: [vec![y_in; (w * h) as usize], vec![128u8; (w * h / 2) as usize], vec![128u8; (w * h / 2) as usize]],
        };
        let out = run_driver(&FIRM, 3, (3 << 11) | (2 << 2) | 1, &img, None, true).unwrap().out.unwrap();
        match y_in {
            0 => assert!(out.p[0].iter().all(|&v| v < 40), "{label}: dark pixel wrapped high!"),
            255 => assert!(out.p[0].iter().all(|&v| v > 215), "{label}: bright pixel wrapped low!"),
            128 => {
                let diff = out.p[0].iter().filter(|&&v| v != 128).count();
                assert!(diff > (w * h / 2) as usize, "{label}: expected visible grain texture, diff={diff}");
            }
            _ => {}
        }
        assert!(out.p[1].iter().all(|&v| (80..=176).contains(&v)), "{label}: Cb wrapped out of band");
        assert!(out.p[2].iter().all(|&v| (80..=176).contains(&v)), "{label}: Cr wrapped out of band");
    }

    // fx=6 (film + halo + grain -> VA_GRAIN_FAST): blooms Cr and adds grain
    let mut spot = Ycc {
        w: 128,
        h: 64,
        p: [vec![40u8; 128 * 64], vec![128u8; 64 * 64], vec![128u8; 64 * 64]],
    };
    for y in 24..40 {
        for x in 56..72 {
            spot.p[0][y * 128 + x] = 252;
        }
    }
    let out6 = run_driver(&FIRM, 3, (6 << 2) | 1, &spot, None, true).unwrap().out.unwrap();
    let ring_cr = out6.p[2][32 * 64 + 23];
    assert!(ring_cr > 134, "fx=6 Bank A path must bloom crimson Cr halo, got {ring_cr}");
    let bg_diff = out6.p[0][..128 * 8].iter().filter(|&&v| v != 40).count();
    assert!(bg_diff > 200, "fx=6 Bank A path must add silver grain across background, got {bg_diff}");
}

#[test]
fn pbt_m5_randomized_captures_and_effects() {
    #[derive(Clone, Debug)]
    struct CapCase {
        cm: u32,
        cs: u32,
        fx: u32,
        fill: u32,
        grain_lvl: u32,
        halo_lvl: u32,
        hdf_lvl: u32,
        quartz: u32,
        no_paper: u32,
        strength: u32,
        scene: usize,
    }

    let scenes = [
        Ycc::synth(64, 32),
        Ycc { w: 64, h: 32, p: [vec![0u8; 64 * 32], vec![128u8; 32 * 32], vec![128u8; 32 * 32]] },
        Ycc { w: 64, h: 32, p: [vec![255u8; 64 * 32], vec![128u8; 32 * 32], vec![128u8; 32 * 32]] },
    ];
    let cm_pool: &[u32] = &[
        3,
        COLOR_TEST_MODE,
        u32::from(PACKED_BW0),
        u32::from(PACKED_BW0) + 12,
        u32::from(PACKED_NEG_FLAT0),
        u32::from(PACKED_FP0),
        u32::from(PACKED_FP0) + 1,
        u32::from(PACKED_FP0) + 2,
        u32::from(PACKED_FP0) + 3,
        u32::from(PACKED_DUOTONE0),
        u32::from(PACKED_DUOTONE0) + 4,
    ];

    crate::pbt::check_prop(
        "m5_randomized_captures",
        0x55AA_1234_5678_9ABC,
        48,
        |rng| CapCase {
            cm: cm_pool[rng.usize(cm_pool.len())],
            cs: rng.range(1, 3),
            fx: rng.range(0, 8),
            fill: rng.range(0, 4),
            grain_lvl: rng.range(0, 4),
            halo_lvl: rng.range(0, 4),
            hdf_lvl: rng.range(0, 3),
            quartz: if rng.range(0, 2) == 1 {
                rng.range(1, 5) | (26 << 3) | (4 << 10) | (17 << 14)
            } else {
                0
            },
            no_paper: rng.range(0, 2),
            strength: rng.range(0, 11),
            scene: rng.usize(scenes.len()),
        },
        |_c| Vec::new(),
        |c| {
            let img = &scenes[c.scene];
            let mut sc = vec![0u8; SCRATCH_LEN];
            let off = (SCRATCH_STRENGTH - SCRATCH_BASE) as usize;
            sc[off..off + 4].copy_from_slice(&c.strength.to_be_bytes());
            let qoff = (SCRATCH_QUARTZ_DATE - SCRATCH_BASE) as usize;
            sc[qoff..qoff + 4].copy_from_slice(&c.quartz.to_be_bytes());
            let p1d = (c.hdf_lvl << 19)
                | (c.halo_lvl << 13)
                | (c.grain_lvl << 11)
                | (c.no_paper << 7)
                | (c.fill << 5)
                | (c.fx << 2)
                | c.cs;
            let shot = run_driver_with_scratch(&FIRM, c.cm, p1d, img, None, true, Some(&sc))?;
            if let Some(call) = &shot.call {
                let (_, _, mem) = run_engine(&FIRM, call, img, None)?;
                if mem[1] != 0 {
                    return Err(format!("ycc_engine performed {} NOR accesses (expected 0)", mem[1]));
                }
            }
            if let Some(out) = &shot.out
                && out.p[0].len() != (img.w * img.h) as usize
            {
                return Err("output plane length mismatch".into());
            }
            Ok(())
        },
    );
}

#[test]
fn sram_hot_luts_and_fast_4x2_hdf_metrics() {
    let img = Ycc::synth(256, 128);
    let pairs = f64::from(img.w / 2 * img.h);
    // 1. Halation Auto: 0 NOR reads, <= 2.5 SDRAM/pair, SRAM actively used
    let h_drv = run_driver(&FIRM, COLOR_TEST_MODE, (4 << 2) | 1, &img, None, false).unwrap();
    let (_, _, h_mem) = run_engine(&FIRM, h_drv.call.as_ref().unwrap(), &img, None).unwrap();
    assert_eq!(h_mem[1], 0, "Halation fast path must perform 0 NOR reads");
    assert!(h_mem[2] > 0, "Halation fast path must use 1-cycle on-chip SRAM");
    assert!(h_mem[0] as f64 / pairs <= 2.5, "Halation SDRAM/pair too high: {:.2}", h_mem[0] as f64 / pairs);

    // 2. Standalone GR HDF 1/4: 0 NOR reads, <= 2.2 SDRAM/pair, <= 80 insns/pair, SRAM actively used
    let hdf_drv = run_driver(&FIRM, 3, (1 << 19) | 1, &img, None, false).unwrap();
    let (_, hdf_steps, hdf_mem) = run_engine(&FIRM, hdf_drv.call.as_ref().unwrap(), &img, None).unwrap();
    assert_eq!(hdf_mem[1], 0, "GR HDF fast path must perform 0 NOR reads");
    assert!(hdf_mem[2] > 0, "GR HDF fast path must use 1-cycle on-chip SRAM");
    assert!(hdf_mem[0] as f64 / pairs <= 2.2, "GR HDF SDRAM/pair too high: {:.2}", hdf_mem[0] as f64 / pairs);
    assert!(hdf_steps as f64 / pairs <= 80.0, "GR HDF insns/pair too high: {:.1}", hdf_steps as f64 / pairs);

    // 2b. Combined Halation Auto + GR HDF 1/4: 0 NOR reads, <= 2.2 SDRAM/pair, <= 85 insns/pair
    let hh_drv = run_driver(&FIRM, COLOR_TEST_MODE, (2 << 19) | (4 << 2) | 1, &img, None, false).unwrap();
    let (_, hh_steps, hh_mem) = run_engine(&FIRM, hh_drv.call.as_ref().unwrap(), &img, None).unwrap();
    assert_eq!(hh_mem[1], 0, "Halation+HDF fast path must perform 0 NOR reads");
    assert!(hh_mem[2] > 0, "Halation+HDF fast path must use 1-cycle on-chip SRAM");
    assert!(hh_mem[0] as f64 / pairs <= 2.2, "Halation+HDF SDRAM/pair too high: {:.2}", hh_mem[0] as f64 / pairs);
    assert!(hh_steps as f64 / pairs <= 85.0, "Halation+HDF insns/pair too high: {:.1}", hh_steps as f64 / pairs);

    // 3. Pure Grain (fx=2): 0 NOR reads, <= 2.2 SDRAM/pair, SRAM actively used
    let g_drv = run_driver(&FIRM, COLOR_TEST_MODE, (2 << 2) | 1, &img, None, false).unwrap();
    let (_, _, g_mem) = run_engine(&FIRM, g_drv.call.as_ref().unwrap(), &img, None).unwrap();
    assert_eq!(g_mem[1], 0, "Grain fast path must perform 0 NOR reads");
    assert!(g_mem[2] > 0, "Grain fast path must use 1-cycle on-chip SRAM");
    assert!(g_mem[0] as f64 / pairs <= 2.2, "Grain SDRAM/pair too high: {:.2}", g_mem[0] as f64 / pairs);
}

#[test]
fn hw_iq_pipeline_hooks_end_to_end() {
    const SCRATCH_IQ_ACTIVE: u32 = 0x8010_4800;
    const SCRATCH_JOB_IQ: u32 = 0x8010_4840;

    // 1. iq_ipc_ext: unpacks cmd[0x31..=0x32] into SCRATCH_JOB_IQ[slot & 15], zeroes on guard or cmd[0x32] > 1
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let (cmd_va, slot_va) = (0x8008_1000u32, 0x8008_1200u32);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w32(0x8008_0800 + 8, cmd_va);
        e.set_handler(0x004D_CC48, |em| em.rp);
        let iq_val = 1u32 | (2 << 2) | (3 << 4) | (2 << 6); // 0xB9: chroma=1, luma=2, sharp=3, dr_shift=2
        e.w8(cmd_va + 5, 3);
        e.w8(cmd_va + 6, 1);
        e.w8(cmd_va + 0x30, 0x00);
        e.w8(cmd_va + 0x31, iq_val as u8);
        e.w8(cmd_va + 0x32, 0x00);
        e.r[4] = 7;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 7 * 4), 0x4951_0000 | iq_val);

        // cmd[0x32] bit 0 = DR200+/DR400+ fit -> word bit 8
        e.w8(cmd_va + 0x32, 0x01);
        e.r[4] = 10;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 10 * 4), 0x4951_0100 | iq_val);

        // DR100+: fit with dr_shift 0 keeps word bit 8
        e.w8(cmd_va + 0x31, (iq_val & 0x3F) as u8);
        e.r[4] = 11;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 11 * 4), 0x4951_0100 | (iq_val & 0x3F));
        e.w8(cmd_va + 0x31, iq_val as u8);

        // cmd[0x34] DR+ params (knee 2, Follow Curve, -0.5 EV) -> word bits [15:9]
        e.w8(cmd_va + 0x34, 0x5A);
        e.r[4] = 12;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 12 * 4), 0x4951_0100 | iq_val | (0x5A << 9));
        e.w8(cmd_va + 0x34, 0x00);

        // reserved cmd[0x32] > 1 forces IQ to 0
        e.w8(cmd_va + 0x32, 0x02);
        e.r[4] = 8;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 8 * 4), 0x4951_0000);

        // guard bit cmd[0x30][7] == 1 forces IQ to 0
        e.w8(cmd_va + 0x30, 0x80);
        e.w8(cmd_va + 0x32, 0x00);
        e.r[4] = 9;
        e.r[5] = slot_va;
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_JOB_IQ + 9 * 4), 0x4951_0000);
    }

    // 2. iq_hn_stage latches SCRATCH_IQ_ACTIVE from @(r14, #8) preserving r4..r6,
    //    and iq_ynr_hook drives real stock Im_B2Y_Ctrl_Ynr (0x4B28C4) -> shadow 0x80012FF0 & MMIO 0x40100700
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.map_sdram(0x8001_0000, 0x4000);
        e.map_sdram(0x4010_0000, 0x1000);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        let hn_calls = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let c1 = std::rc::Rc::clone(&hn_calls);
        e.set_handler(0x0054_19BC, move |em| { c1.set(c1.get() + 1); em.rp });

        // cold boot uninitialized SDRAM -> latches 0x4951_0000 and calls stock HN stage
        e.w32(SCRATCH_JOB_IQ + 3 * 4, 0xDEAD_BEEF);
        e.w32(0x8008_0800 + 8, 3);
        e.r[4] = 4; e.r[5] = 1; e.r[6] = 0;
        e.run(VA_IQ_HN_STAGE, 200).unwrap();
        assert_eq!(hn_calls.get(), 1);
        assert_eq!(e.r32(SCRATCH_IQ_ACTIVE), 0x4951_0000);
        assert_eq!((e.r[4], e.r[5], e.r[6]), (4, 1, 0));

        e.w32(SCRATCH_JOB_IQ + 4 * 4, 0x4951_0000 | (1 << 2) | (2 << 6));
        e.w32(0x8008_0800 + 8, 4);
        e.run(VA_IQ_HN_STAGE, 200).unwrap();
        assert_eq!(hn_calls.get(), 2);
        assert_eq!(e.r32(SCRATCH_IQ_ACTIVE), 0x4951_0000 | (1 << 2) | (2 << 6));

        // Real stock Im_B2Y_Ctrl_Ynr (0x4B28C4) execution via iq_ynr_hook
        e.w8(0x8001_2D30, 0x00); // B2Y HW idle (bit 1 clear -> shadow mirrors to MMIO 0x40100700..6)
        let cfg_va = 0x8008_1000u32;
        let run_ynr = |em: &mut Emulator, iq: u32, mode: u8, thr: u8| -> (u16, u16) {
            em.w32(SCRATCH_IQ_ACTIVE, iq);
            em.w8(cfg_va, mode);
            em.w8(cfg_va + 1, thr);
            em.w16(cfg_va + 2, 0x0060);
            em.w16(cfg_va + 4, 0x0010);
            em.w16(cfg_va + 6, 0x0008);
            em.r[4] = cfg_va;
            em.r[15] = 0x8008_0400;
            em.run(VA_IQ_YNR_HOOK, 500).unwrap();
            let shadow = u16::from_be_bytes([em.r8(0x8001_2FF0), em.r8(0x8001_2FF1)]);
            let mmio = u16::from_be_bytes([em.r8(0x4010_0700), em.r8(0x4010_0701)]);
            assert_eq!(shadow, mmio, "B2Y YNR shadow and MMIO must match");
            assert_eq!(u16::from_be_bytes([em.r8(0x4010_0702), em.r8(0x4010_0703)]), 0x0060);
            assert_eq!(u16::from_be_bytes([em.r8(0x4010_0704), em.r8(0x4010_0705)]), 0x0010);
            assert_eq!(u16::from_be_bytes([em.r8(0x4010_0706), em.r8(0x4010_0707)]), 0x0008);
            (shadow, mmio)
        };
        // Std (0) & uninitialized SDRAM fallback -> untouched (mode=4, thr=40)
        let pack_ynr = |lvl: u16, th: u16| (lvl << 12) | th;
        assert_eq!(run_ynr(&mut e, 0xDEAD_BEEF, 4, 40).0, pack_ynr(4, 40));
        assert_eq!(run_ynr(&mut e, 0x4951_0000, 4, 40).0, pack_ynr(4, 40));
        // Off (1) -> mode=0, thr=0 -> 0x0000
        assert_eq!(run_ynr(&mut e, 0x4951_0000 | (1 << 2), 4, 40).0, 0x0000);
        // Low (2) -> mode-1 (clamped >= 1), thr>>1
        assert_eq!(run_ynr(&mut e, 0x4951_0000 | (2 << 2), 4, 40).0, pack_ynr(3, 20));
        assert_eq!(run_ynr(&mut e, 0x4951_0000 | (2 << 2), 1, 9).0, (1 << 12) | 4);
        // High (3) -> min(mode+1, 8), min(thr*3/2, 127)
        assert_eq!(run_ynr(&mut e, 0x4951_0000 | (3 << 2), 4, 40).0, pack_ynr(5, 60));
        assert_eq!(run_ynr(&mut e, 0x4951_0000 | (3 << 2), 8, 100).0, (8 << 12) | 127);
    }

    // 4. Im_SPR Chroma NR: Std / Off / Low / High
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[15] = 0x8008_0400;
        let (src_va, dst_va) = (0x8008_1000u32, 0x8008_1040u32);
        let stock_prof: [u8; 14] = [60, 80, 100, 90, 4, 7, 9, 11, 12, 13, 14, 15, 16, 17];
        for (i, &b) in stock_prof.iter().enumerate() {
            e.w8(src_va + i as u32, b);
        }
        e.set_handler(0x0053_1CFC, |em| {
            let (d, s, n) = (em.r[4], em.r[5], em.r[6]);
            for i in 0..n {
                let v = em.r8(s + i);
                em.w8(d + i, v);
            }
            em.rp
        });
        let run_spr = |em: &mut Emulator, mode: u32| -> [u8; 14] {
            for i in 0..14u32 { em.w8(dst_va + i, 0xAA); }
            em.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | mode);
            em.r[4] = dst_va;
            em.r[5] = src_va;
            em.r[6] = 14;
            em.run(VA_IQ_SPR_HOOK, 500).unwrap();
            core::array::from_fn(|i| em.r8(dst_va + i as u32))
        };
        assert_eq!(run_spr(&mut e, 0), stock_prof);
        assert_eq!(run_spr(&mut e, 1), [0u8; 14]);
        assert_eq!(run_spr(&mut e, 2), [30, 40, 50, 45, 1, 7, 0, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(run_spr(&mut e, 3), [90, 120, 120, 120, 4, 7, 9, 11, 12, 13, 14, 15, 16, 17]);
    }

    // 5. Sharpness (True-Zero + Stock Gain Restore, Anti-Halo, Clarity)
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.map_sdram(0x4010_0000, 0x1_0000); // B2Y MMIO + LUTs
        e.map_sdram(0x8000_0000, 0x2_0000); // M5 globals & shadows (0x800014A0, 0x80012FF8..)
        e.r[15] = 0x8008_0400;
        e.w16(0x4010_0000, 0x0080); // B2Y LUT SRAM gate = 2 ((0x80 >> 6) & 3 == 2)
        e.w32(0x8000_14A0, 5); // stock Sharpness 0.0 -> pos=3, neg=8
        e.set_handler(0x0049_7F24, |em| em.rp);
        e.set_handler(0x0049_7CD4, |em| {
            // Simulate stock sharpness gain restore for idx=5 -> pos=3, neg=8 -> 0x0308
            em.w16(0x4010_080E, 0x0308);
            em.w16(0x8001_3006, 0x0308);
            em.rp
        });
        e.set_handler(0x004B_42DE, |em| {
            let v = (((em.r[4] & 0x1F) << 8) | (em.r[5] & 0x1F)) as u16;
            em.w16(0x4010_080E, v);
            em.w16(0x8001_3006, v);
            em.rp
        });

        // True-Zero clears bit 15 of 0x40100800 + shadow & zeroes 0x4010080E
        e.w16(0x4010_0800, 0x8005);
        e.w16(0x8001_2FF8, 0x8005);
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | (1 << 4));
        e.run(VA_IQ_SHARP_HOOK, 50_000).unwrap();
        assert_eq!(e.r16(0x4010_0800), 0x0005);
        assert_eq!(e.r16(0x8001_2FF8), 0x0005);
        assert_eq!(e.r16(0x4010_080E), 0x0000);

        // Next Standard shot MUST restore 0x4010080E to stock 0x0308 (no sticky-zero!)
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000);
        e.run(VA_IQ_SHARP_HOOK, 50_000).unwrap();
        assert_eq!(e.r16(0x4010_080E), 0x0308);

        // Anti-Halo: pos gain -> 1 preserving neg=8, overshoot LUT clamped <= 180 / <= 260
        for i in 0..2048u32 { e.w16(0x4010_5000 + i * 2, 400); }
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | (2 << 4));
        e.run(VA_IQ_SHARP_HOOK, 50_000).unwrap();
        assert_eq!(e.r16(0x4010_080E), 0x0108);
        assert_eq!(e.r16(0x4010_5000), 180);
        assert_eq!(e.r16(0x4010_57FE), 180);
        assert_eq!(e.r16(0x4010_5800), 260);
        assert_eq!(e.r16(0x4010_5FFE), 260);

        // Clarity: zero-sum outer-ring kernel, halved coring, overshoot <= 220
        for i in 0..2048u32 {
            e.w16(0x4010_3000 + i * 2, 100);
            e.w16(0x4010_5000 + i * 2, 350);
        }
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | (3 << 4));
        e.run(VA_IQ_SHARP_HOOK, 100_000).unwrap();
        let taps: [i16; 6] = core::array::from_fn(|k| e.r16(0x4010_0802 + (k as u32) * 2) as i16);
        assert_eq!(taps, [864, -16, -16, -56, -40, -48]);
        assert_eq!(taps[0] + 4 * taps[1] + 4 * taps[2] + 4 * taps[3] + 8 * taps[4] + 4 * taps[5], 0);
        assert_eq!(e.r16(0x4010_3000), 50);
        assert_eq!(e.r16(0x4010_5000), 220);
    }

    // 6. Stage 3 contrast hook latches SCRATCH_IQ_ACTIVE and preserves stock Contrast_Update
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w16(0x8008_0800 + 10, 2);
        e.w32(SCRATCH_JOB_IQ + 2 * 4, 0x4951_0000 | (2 << 6));
        e.set_handler(0x0049_79A0, |em| em.rp);
        e.run(VA_IQ_CONTRAST_HOOK, 500).unwrap();
        assert_eq!(e.r32(SCRATCH_IQ_ACTIVE), 0x4951_0000 | (2 << 6));
    }

    // 7. Pure Foveon Top-Layer Blue Monochrome (PACKED_BTOP = 233): direct Q7 [0, 0, 128] bypassing CCMatrix
    {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.r[14] = 0x8008_0800;
        e.r[15] = 0x8008_0400;
        e.w32(0x8008_0800 + 12, u32::from(PACKED_BTOP));
        let committed_va = std::rc::Rc::new(std::cell::Cell::new(0u32));
        let cv = std::rc::Rc::clone(&committed_va);
        e.set_handler(0x004B_1F20, move |em| {
            cv.set(em.r[4]);
            em.rp
        });
        e.run(VA_MATRIX_HOOK, 500).unwrap();
        assert_eq!(committed_va.get(), VA_BTOP_Q7, "BTOP must tail-call SYM_COMMIT_CCMAT with VA_BTOP_Q7");
        let words: [u16; 10] = core::array::from_fn(|i| e.r16(VA_BTOP_Q7 + (i as u32) * 2));
        assert_eq!(words, [0x0200, 0, 0, 128, 0, 0, 128, 0, 0, 128], "VA_BTOP_Q7 must encode pure top-layer [0,0,128] Q7");
    }
}

/// exact integer sakamoto tetrahedral reference matching ycc.fr80:sak_eval_slot
fn sakamoto_ref_deltas(verts: &[u8], y: u8, cb: u8, cr: u8) -> (i32, i32, i32) {
    let fx = (i32::from(y) << 1) & 31;
    let fy = i32::from(cb) & 31;
    let fz = i32::from(cr) & 31;
    let (iy, icb, icr) = ((y >> 4) as usize, (cb >> 5) as usize, (cr >> 5) as usize);
    let p0 = (iy * 9 + icb) * 9 + icr;
    let p3 = p0 + 91;
    let (p1, p2, w0, w1, w2, w3) = if fx >= fy {
        if fy >= fz {
            (p0 + 81, p0 + 90, 32 - fx, fx - fy, fy - fz, fz)
        } else if fx >= fz {
            (p0 + 81, p0 + 82, 32 - fx, fx - fz, fz - fy, fy)
        } else {
            (p0 + 1, p0 + 82, 32 - fz, fz - fx, fx - fy, fy)
        }
    } else if fz >= fy {
        (p0 + 1, p0 + 10, 32 - fz, fz - fy, fy - fx, fx)
    } else if fz >= fx {
        (p0 + 9, p0 + 10, 32 - fy, fy - fz, fz - fx, fx)
    } else {
        (p0 + 9, p0 + 90, 32 - fy, fy - fx, fx - fz, fz)
    };
    let n_verts = 17 * 9 * 9;
    let at_ycb = |idx: usize, off: usize| i32::from(verts[idx * 4 + off]);
    let at_cr = |idx: usize| i32::from(verts[n_verts * 4 + idx]);
    let dy = (w0 * at_ycb(p0, 1) + w1 * at_ycb(p1, 1) + w2 * at_ycb(p2, 1) + w3 * at_ycb(p3, 1) - 4096 + 32) >> 6;
    let dcb = (w0 * at_ycb(p0, 3) + w1 * at_ycb(p1, 3) + w2 * at_ycb(p2, 3) + w3 * at_ycb(p3, 3) - 4096 + 32) >> 6;
    let dcr = (w0 * at_cr(p0) + w1 * at_cr(p1) + w2 * at_cr(p2) + w3 * at_cr(p3) - 4096 + 32) >> 6;
    (dy, dcb, dcr)
}

#[test]
fn path_a_pure_3d_lut_matches_scalar_reference_bit_exact() {
    // exercises Path A (fx=1, fill=0) on coherent 4x2 tiles with non-zero dY/dCb/dCr across
    // cold misses (fa_sak_miss), 64-entry SRAM cache hits (sak_probe), and 1-entry hits (fa_apply_val)
    let (w, h) = (64u32, 32u32);
    let mut img = Ycc {
        w,
        h,
        p: [vec![0u8; (w * h) as usize], vec![0u8; (w / 2 * h) as usize], vec![0u8; (w / 2 * h) as usize]],
    };
    // build 4x2 constant coherent tiles with repeated pairs so 1-entry, 64-entry, and miss paths all fire
    for ty in 0..(h / 2) {
        for tx in 0..(w / 4) {
            let swatch = (ty * 8 + tx / 2) % 32;
            let yv = (20 + (swatch * 7) % 216) as u8;
            let cbv = (52 + (swatch * 11) % 152) as u8;
            let crv = (52 + (swatch * 13) % 152) as u8;
            for dy in 0..2 {
                let r = ty * 2 + dy;
                for dx in 0..4 {
                    img.p[0][(r * w + tx * 4 + dx) as usize] = yv;
                }
                for dx in 0..2 {
                    let c = (r * (w / 2) + tx * 2 + dx) as usize;
                    img.p[1][c] = cbv;
                    img.p[2][c] = crv;
                }
            }
        }
    }

    let drv = run_driver(&FIRM, COLOR_TEST_MODE, (1 << 2) | 1, &img, None, false).unwrap();
    let call = drv.call.as_ref().expect("Path A driver must invoke ycc_engine");
    let (out, _, mem) = run_engine(&FIRM, call, &img, None).unwrap();
    assert_eq!(mem[1], 0, "Path A pure 3D LUT must perform 0 NOR accesses");

    let mut nz_cr = 0usize;
    let mut nz_cb = 0usize;
    let mut nz_y = 0usize;
    for ty in 0..(h / 2) {
        for tx in 0..(w / 4) {
            let y0 = img.p[0][(ty * 2 * w + tx * 4) as usize];
            let cb0 = img.p[1][(ty * 2 * (w / 2) + tx * 2) as usize];
            let cr0 = img.p[2][(ty * 2 * (w / 2) + tx * 2) as usize];
            let (dy, dcb, dcr) = sakamoto_ref_deltas(&call.sak_verts_sram, y0, cb0, cr0);
            if dy != 0 { nz_y += 1; }
            if dcb != 0 { nz_cb += 1; }
            if dcr != 0 { nz_cr += 1; }
            let exp_y = (i32::from(y0) + dy).clamp(0, 255) as u8;
            let exp_cb = (i32::from(cb0) + dcb).clamp(0, 255) as u8;
            let exp_cr = (i32::from(cr0) + dcr).clamp(0, 255) as u8;
            for r_off in 0..2 {
                let r = ty * 2 + r_off;
                for dx in 0..4 {
                    let got = out.p[0][(r * w + tx * 4 + dx) as usize];
                    assert_eq!(got, exp_y, "Path A Y mismatch at ({},{})", tx * 4 + dx, r);
                }
                for dx in 0..2 {
                    let c = (r * (w / 2) + tx * 2 + dx) as usize;
                    assert_eq!(out.p[1][c], exp_cb, "Path A Cb mismatch at ({},{})", tx * 2 + dx, r);
                    assert_eq!(out.p[2][c], exp_cr, "Path A Cr mismatch at ({},{})", tx * 2 + dx, r);
                }
            }
        }
    }
    assert!(nz_cr > 64 && nz_cb > 64 && nz_y > 64, "test scene must exercise non-zero dY/dCb/dCr ({nz_y},{nz_cb},{nz_cr})");

    // verify 1px odd-column luma edge inside a 4x2 tile fails coherence and is not corrupted by Y00's delta
    let mut edge_img = Ycc {
        w: 32,
        h: 32,
        p: [vec![20u8; 32 * 32], vec![160u8; 16 * 32], vec![100u8; 16 * 32]],
    };
    // place a sharp 1px odd-column step on row 0 col 1 (even pixels Y00=Y02=20, odd pixel Y01=200)
    // and set row 1 to a different luma so if row 0 fell through 4x2 coherence, row 1 would be wrong
    for r in (1..32usize).step_by(2) {
        for x in 0..32usize {
            edge_img.p[0][r * 32 + x] = 24; // within [-7,+8] of 20
        }
    }
    for r in (0..32usize).step_by(2) {
        for x in (1..32usize).step_by(4) {
            edge_img.p[0][r * 32 + x] = 200; // odd Y01 differs by +180 -> must fail 4x2 & 4x1 coherence
        }
    }
    let ed_drv = run_driver(&FIRM, COLOR_TEST_MODE, (1 << 2) | 1, &edge_img, None, false).unwrap();
    let ed_call = ed_drv.call.as_ref().expect("edge driver must invoke ycc_engine");
    let (ed_out, _, ed_mem) = run_engine(&FIRM, ed_call, &edge_img, None).unwrap();
    assert_eq!(ed_mem[1], 0, "Path A edge tile must perform 0 NOR accesses");
    // row 1 (Y=24) must receive Sakamoto(24, 160, 100), not Sakamoto(20, 160, 100) from row 0
    let (dy1, dcb1, dcr1) = sakamoto_ref_deltas(&ed_call.sak_verts_sram, 24, 160, 100);
    assert_eq!(ed_out.p[0][32], (24 + dy1).clamp(0, 255) as u8);
    assert_eq!(ed_out.p[1][16], (160 + dcb1).clamp(0, 255) as u8);
    assert_eq!(ed_out.p[2][16], (100 + dcr1).clamp(0, 255) as u8);
}

#[test]
#[should_panic(expected = "non-monotonic")]
fn pack_lut1d_512_rejects_non_monotonic_curve() {
    let mut bad = [0u8; 4096];
    bad[100] = 50;
    bad[101] = 49;
    let _ = pack_lut1d_512(&bad);
}

#[test]
fn str_blend_lut1d_caps_corrupt_table_at_4096_bytes() {
    // an erased/corrupt 0xFF packed 512 B LUT (counts[0] = 0xFFFF) must never overrun SCRATCH_LUT1D_BUF + 4096
    let mut e = Emulator::new(&FIRM, DELTA);
    let si = e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
    let corrupt_va = SCRATCH_BASE + 0x2000;
    let corrupt_off = (corrupt_va - SCRATCH_BASE) as usize;
    e.sdram[si].data[corrupt_off..corrupt_off + 512].fill(0xFF);
    let lut_off = (SCRATCH_LUT1D_BUF - SCRATCH_BASE) as usize;
    e.sdram[si].data[lut_off + 4096..lut_off + 4096 + 256].fill(0xA5);
    e.r[4] = corrupt_va;
    e.r[5] = COLOR_TEST_MODE;
    e.r[15] = EMU_SP;
    e.run(VA_STR_BLEND_LUT1D, 100_000).unwrap();
    assert_eq!(e.r[4], SCRATCH_LUT1D_BUF);
    assert_eq!(e.r[15], EMU_SP);
    assert!(
        e.sdram[si].data[lut_off + 4096..lut_off + 4096 + 256].iter().all(|&b| b == 0xA5),
        "str_blend_lut1d overran SCRATCH_LUT1D_BUF + 4096!"
    );
}

#[test]
fn red_neon_halation_triggers_without_skin_false_positive_or_seams() {
    let (w, h) = (128u32, 64u32);
    // 1. pure saturated red neon disc (R=255, G=0, B=0 -> Y=76, Cb=85, Cr=255) on dark neutral background:
    //    must emit authentic crimson halation ring under both standalone halation (fx=4) and pre-fused HDF+halation
    let mut neon = Ycc {
        w,
        h,
        p: [vec![32u8; (w * h) as usize], vec![128u8; (w / 2 * h) as usize], vec![128u8; (w / 2 * h) as usize]],
    };
    for y in 20..44 {
        for x in 48..80 {
            neon.p[0][(y * w + x) as usize] = 76;
            neon.p[1][(y * (w / 2) + x / 2) as usize] = 85;
            neon.p[2][(y * (w / 2) + x / 2) as usize] = 255;
        }
    }
    for &(label, p1d) in &[
        ("standalone halation", (4 << 2) | 1),
        ("halation + fill", (1 << 5) | (4 << 2) | 1),
        ("prefused HDF + halation", (2 << 19) | (4 << 2) | 1),
    ] {
        let out = run_driver(&FIRM, COLOR_TEST_MODE, p1d, &neon, None, true).unwrap().out.unwrap();
        let ring_cr = out.p[2][(32 * (w / 2) + 20) as usize];
        let ring_y = out.p[0][(32 * w + 40) as usize];
        assert!(ring_cr > 136, "{label}: pure red neon failed to emit crimson Cr halation ring (ring_cr={ring_cr})");
        assert!(ring_y > 36, "{label}: pure red neon failed to emit Y halation glow (ring_y={ring_y})");
    }

    // fair sunlit skin tone (R=235, G=190, B=165 -> Y=200, Cb=108, Cr=152): must not trigger halation at High
    let skin = Ycc {
        w,
        h,
        p: [vec![200u8; (w * h) as usize], vec![108u8; (w / 2 * h) as usize], vec![152u8; (w / 2 * h) as usize]],
    };
    let skin_out = run_driver(&FIRM, COLOR_TEST_MODE, (3 << 13) | (4 << 2) | 1, &skin, None, true).unwrap().out.unwrap();
    assert_eq!(skin_out.p, skin.p, "sunlit skin tone (Y=200, Cr=152) must not trigger halation");

    // 3. smooth neutral gradient halation seam ratio must remain <= 1.04x on Y 8x8/16x16 & Cr 8x8 (< 1.10x Cr 16x16)
    let seams = bench::measure_halation_mcu_discontinuity(&FIRM).unwrap();
    for s in &seams {
        assert!(
            s.y_ratio_8x8 <= 1.04 && s.y_ratio_16x16 <= 1.04 && s.cr_ratio_8x8 <= 1.04 && s.cr_ratio_16x16 < 1.10,
            "{}: halation seam ratio regressed: {s:?}",
            s.label
        );
    }
}

#[test]
fn m5_strength_preserves_neutral_gain_and_lv_parity_all_132_color_recipes() {
    // Regression test for low-gain CMCM exposure collapse at nonzero Color Effect strength (-5 / 0 / +5).
    // Across all 132 color recipes (packed 19..=150), M5 blended CMCM must preserve mean row gain G
    // and M5 (blended CMCM -> blended 1D LUT) on a neutral ramp must match the LV gain-normalized curve.
    let s2 = &*FIRM;
    let base_lut = &s2[va_off(0x0054_CC94)..va_off(0x0054_CC94) + 4096];
    let mut worst_diff = 0i32;
    let mut worst_case = (0u32, 0u32, 0usize, 0i32, 0i32);

    for cm in 19u32..=150 {
        let cmcm_off = va_off(VA_CMCM_TABLE + (cm - 9) * 32);
        let src_cmcm: [i16; 9] = core::array::from_fn(|k| {
            i16::from_be_bytes([s2[cmcm_off + k * 2], s2[cmcm_off + k * 2 + 1]])
        });
        let g0 = cmcm_gain_q10(&src_cmcm);
        let src_lut_va = VA_LUTS_SRGB + (cm - 9) * LUT1D_PACKED_STRIDE as u32;
        let src_lut = unpack_lut1d_512(&s2[va_off(src_lut_va)..va_off(src_lut_va) + LUT1D_PACKED_STRIDE]);

        for strength in [0u32, 5, 10] {
            let alpha = EFFECT_ALPHA_Q8[strength as usize] as i32;

            // Run real FR80 str_blend_cmcm
            let mut e_mat = Emulator::new(s2, DELTA);
            e_mat.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e_mat.r[15] = EMU_SP;
            e_mat.w32(SCRATCH_STRENGTH, strength);
            e_mat.r[8] = VA_CMCM_TABLE + (cm - 9) * 32;
            e_mat.r[5] = cm;
            e_mat.run(VA_STR_BLEND_CMCM, 50_000).unwrap();
            let bcm_va = e_mat.r[8];
            let bcm: [i32; 9] = core::array::from_fn(|k| {
                i16::from_be_bytes([e_mat.r8(bcm_va + k as u32 * 2), e_mat.r8(bcm_va + k as u32 * 2 + 1)]) as i32
            });
            let row_sums = [
                bcm[0] + bcm[1] + bcm[2],
                bcm[3] + bcm[4] + bcm[5],
                bcm[6] + bcm[7] + bcm[8],
            ];
            let mean_sum = (row_sums[0] + row_sums[1] + row_sums[2] + 1) / 3;
            assert!(
                (mean_sum - g0).abs() <= 4,
                "cm={cm} str={strength}: mean CMCM row sum drifted from {g0} to {mean_sum} (rows={row_sums:?})"
            );

            // Run real FR80 str_blend_lut1d
            let mut e_lut = Emulator::new(s2, DELTA);
            e_lut.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
            e_lut.r[15] = EMU_SP;
            e_lut.w32(0x8000_1B88, 1); // sRGB
            e_lut.w32(SCRATCH_STRENGTH, strength);
            e_lut.r[4] = src_lut_va;
            e_lut.r[5] = cm;
            e_lut.run(VA_STR_BLEND_LUT1D, 250_000).unwrap();

            // Build LV gain-normalized monotone curve matching lv.c:211-218 (running prev clamp)
            let mut lv_curve = [0u8; 4096];
            let mut lv_prev = 0i32;
            for (x, slot) in lv_curve.iter_mut().enumerate() {
                let u0 = ((x as i64 * g0 as i64 + 512) >> 10).clamp(0, 4095) as usize;
                let film_y = src_lut[u0] as i32;
                let base_y = base_lut[x] as i32;
                let v = (base_y + ((alpha * (film_y - base_y) + 128) >> 8)).clamp(lv_prev, 255);
                lv_prev = v;
                *slot = v as u8;
            }

            // Compare M5 neutral luma response vs LV gain-normalized neutral response across midtone-to-highlight ramp
            for &x in &[512usize, 1024, 1536, 2048] {
                let u_mean = ((x as i64 * mean_sum as i64 + 512) >> 10).clamp(0, 4095) as usize;
                let m5_y = e_lut.r8(SCRATCH_LUT1D_BUF + u_mean as u32) as i32;
                let lv_y = lv_curve[x] as i32;

                let diff = (m5_y - lv_y).abs();
                if diff > worst_diff {
                    worst_diff = diff;
                    worst_case = (cm, strength, x, m5_y, lv_y);
                }
                assert!(
                    diff <= 3,
                    "cm={cm} str={strength} x={x}: M5 neutral {m5_y} diverged from LV {lv_y} (diff={diff}, g0={g0}, mean_sum={mean_sum})"
                );
            }
        }
    }
    assert!(worst_diff <= 3, "worst M5-vs-LV neutral diff {worst_diff} at {worst_case:?}");
}

#[test]
fn afn_enabled_low_smoke() {
    const B: u32 = 0x8200_0000;
    const SPAN: usize = 0x02D0_0000;
    const MODE: u32 = 5;
    let (w, h) = AFN_SIZES[3];
    let (ysize, csize) = ((w * h) as usize, ((w / 2) * h) as usize);
    let src = [B + 0x00EA_6000, B + 0x01E0_0000, B + 0x01E0_0000 + csize as u32];
    let mut e = Emulator::new(&FIRM, DELTA);
    let mem = e.map_sdram(B, SPAN);
    e.map_sdram(0x8008_0000, 0x1000);
    e.map_sdram(0x8012_0000, 0x60000);
    for (p, &src_va) in src.iter().enumerate() {
        let (pw, len) = if p == 0 { (w, ysize) } else { (w / 2, csize) };
        let off = (src_va - B) as usize;
        for y in 0..h {
            for x in 0..pw {
                e.sdram[mem].data[off + (y * pw + x) as usize] = (x + 2 * y) as u8;
            }
        }
        assert!(off + len <= SPAN);
    }
    let fp = 0x8008_0800;
    e.r[14] = fp;
    e.r[15] = 0x8008_0400;
    e.w32(fp + 8, 3);
    e.w32(fp - 52, MODE);
    for (i, &va) in src.iter().enumerate() {
        e.w32(fp - 168 + 4 * i as u32, va);
    }
    e.w16(0x5000_000A, 0xF35F);
    e.set_handler(SYM_GET_JOB_1D, |em| {
        em.r[4] = 1 << 24;
        em.rp
    });
    let steps = e.run(VA_AFN_HOOK, 200_000_000).unwrap();
    assert!(steps > 100_000);
    assert_eq!(e.r32(fp - 168), B);
    assert_eq!(e.r32(fp - 164), B + ysize as u32);
    assert_eq!(e.r32(fp - 160), B + (ysize + csize) as u32);
    assert_ne!(e.r16(0x5000_000A) & 0x8000, 0);
    assert_eq!(e.r32(0x8012_0000), 0x4146_4E33);
    assert_eq!(e.r32(0x8012_0018), 1);
    assert_eq!(e.r32(0x8012_001C), 1);
    assert!(e.sdram[mem].data[..ysize].iter().any(|&v| v != 0));
    assert!(e.afn_stats().1 > 0);
}


struct AfnShot<'a> {
    e: Emulator<'a>,
    mem: usize,
    base: u32,
    mode: u32,
    src: [u32; 3],
    dst: [u32; 3],
}

const AFN_STOCK_BANK0: u32 = 0x8104_B580;
const AFN_STOCK_BANK1: u32 = 0x8555_2D90;

fn afn_layout(mode: u32, base: u32) -> ([u32; 3], [u32; 3]) {
    let index = match mode { 1 => 0, 3 => 1, 4 => 2, 5 => 3, _ => unreachable!() };
    let rec = afn_size_record(index);
    let (ysize, csize) = (rec[5], rec[6]);
    match mode {
        // Exact stock Firm_stock.bin stage[4] bank layouts (0x4d70a2..0x4d71ca, 0x4d9c2c):
        1 => (
            [base, base + 0x02E0_5000, base + 0x02E0_5000 + 0x0075_3000],
            [base + 0x00EA_6000, base, base + csize],
        ),
        4 => (
            [base, base + 0x00B8_1400, base + 0x00B8_1400 + 0x0075_3000],
            [base + 0x00EA_6000, base, base + csize],
        ),
        3 | 5 => (
            [base + 0x00EA_6000, base + 0x015F_9000, base + 0x019A_2800],
            [base, base + ysize, base + ysize + csize],
        ),
        _ => unreachable!(),
    }
}

fn afn_fill_source(shot: &mut AfnShot, src: [u32; 3]) {
    let index = match shot.mode { 1 => 0, 3 => 1, 4 => 2, 5 => 3, _ => unreachable!() };
    let (w, h) = AFN_SIZES[index];
    for (p, &src_va) in src.iter().enumerate() {
        let pw = if p == 0 { w } else { w / 2 };
        let off = (src_va - shot.base) as usize;
        for y in 0..h {
            for x in 0..pw {
                let v = match p {
                    0 => 32 + x * 64 / (w - 1) + y * 64 / (h - 1),
                    1 => 48 + x * 48 / (pw - 1) + y * 32 / (h - 1),
                    _ => 160 - x * 40 / (pw - 1) + y * 24 / (h - 1),
                };
                shot.e.sdram[shot.mem].data[off + (y * pw + x) as usize] = v as u8;
            }
        }
    }
}

fn afn_invoke(shot: &mut AfnShot, src: [u32; 3], p1d: u32) -> u64 {
    let fp = 0x8008_0800;
    shot.e.r[14] = fp;
    shot.e.r[15] = 0x8008_0400;
    shot.e.w32(fp + 8, 3);
    shot.e.w32(fp - 52, shot.mode);
    for (i, &va) in src.iter().enumerate() {
        shot.e.w32(fp - 168 + 4 * i as u32, va);
    }
    shot.e.w16(0x5000_000A, 0xF35F);
    shot.e.set_handler(SYM_GET_JOB_1D, move |em| {
        em.r[4] = p1d;
        em.rp
    });
    shot.e.run(VA_AFN_HOOK, 1_000_000_000).unwrap()
}

fn afn_new_shot_at(s2: &[u8], mode: u32, base: u32) -> AfnShot<'_> {
    let (src, dst) = afn_layout(mode, base);
    let mut e = Emulator::new(s2, DELTA);
    let mem = e.map_sdram(base, 0x03E0_0000);
    e.map_sdram(0x8008_0000, 0x1000);
    e.map_sdram(0x8012_0000, 0x60000);
    let mut shot = AfnShot { e, mem, base, mode, src, dst };
    afn_fill_source(&mut shot, src);
    shot
}

fn afn_new_shot(s2: &[u8], mode: u32) -> AfnShot<'_> {
    afn_new_shot_at(s2, mode, AFN_STOCK_BANK0)
}

fn afn_map_float(model: CameraModel, w: u32, h: u32, x: f64, y: f64, chroma: bool) -> (f64, f64) {
    let k = afn_profile(model);
    let k = [k[0] as i32 as f64 / 1073741824.0, k[1] as i32 as f64 / 1073741824.0, k[2] as i32 as f64 / 1073741824.0];
    let z = afn_profile(model)[3] as f64 / 1073741824.0;
    let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
    let (dx, dy) = (x - cx, y - cy);
    let r2 = (dx * dx + dy * dy) / (cx * cx + cy * cy);
    let scale = z * (1.0 + k[0] * r2 + k[1] * r2 * r2 + k[2] * r2 * r2 * r2);
    let xs = (cx + dx * scale).clamp(0.0, f64::from(if chroma { w - 4 } else { w - 2 }));
    let ys = (cy + dy * scale).clamp(0.0, f64::from(h - 2));
    (if chroma { xs / 2.0 } else { xs }, ys)
}

fn afn_source_value(mode: u32, p: usize, x: f64, y: f64) -> f64 {
    let index = match mode { 1 => 0, 3 => 1, 4 => 2, 5 => 3, _ => unreachable!() };
    let (w, h) = AFN_SIZES[index];
    let pw = if p == 0 { w } else { w / 2 };
    let sample = |x: u32, y: u32| -> f64 {
        let v = match p {
            0 => 32 + x * 64 / (w - 1) + y * 64 / (h - 1),
            1 => 48 + x * 48 / (pw - 1) + y * 32 / (h - 1),
            _ => 160 - x * 40 / (pw - 1) + y * 24 / (h - 1),
        };
        f64::from(v)
    };
    let x = x.clamp(0.0, f64::from(pw - 1));
    let y = y.clamp(0.0, f64::from(h - 1));
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(pw - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - f64::from(x0), y - f64::from(y0));
    sample(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + sample(x1, y0) * fx * (1.0 - fy)
        + sample(x0, y1) * (1.0 - fx) * fy
        + sample(x1, y1) * fx * fy
}

fn afn_golden(shot: &AfnShot, model: CameraModel) -> (f64, i32, f64) {
    let index = match shot.mode { 1 => 0, 3 => 1, 4 => 2, 5 => 3, _ => unreachable!() };
    let rec = afn_size_record(index);
    let (w, h, tpp) = (rec[0], rec[1], rec[8]);
    let mut mesh_max = 0.0f64;
    for p in 0..3 {
        let stride = if p == 0 { w } else { w / 2 };
        for i in 0..tpp {
            let desc = 0x8012_0040 + (p as u32 * tpp + i) * 64;
            let src_off = shot.e.r32(desc + 0x28);
            let (x0, y0) = (src_off % stride, src_off / stride);
            let dst_off = shot.e.r32(desc + 0x20);
            let (dx, dy) = (dst_off % stride, dst_off / stride);
            let win_w = u32::from(shot.e.r16(desc + 0x2E));
            let win_h = u32::from(shot.e.r16(desc + 0x30));
            let tile_w_exp = if p == 0 { 64u32 } else { 32u32 };
            assert!(
                (2..=tile_w_exp + 16).contains(&win_w) && (2..=128 + 16).contains(&win_h),
                "{} mode={} p={} i={}: bogus tile window {win_w}x{win_h} (origin=({x0},{y0}))",
                model.name(), shot.mode, p, i
            );
            for corner in 0..4 {
                let rx = shot.e.r32(desc + corner * 8);
                let ry = shot.e.r32(desc + corner * 8 + 4);
                let actual_x = f64::from(x0 * 256 + rx) / 256.0;
                let actual_y = f64::from(y0 * 256 + ry) / 256.0;
                let tile_w = if p == 0 { 64 } else { 32 };
                let dest_luma_x = f64::from((dx + if corner & 1 != 0 { tile_w } else { 0 }) * if p == 0 { 1 } else { 2 });
                let dest_y = f64::from(dy + if corner >= 2 { 128 } else { 0 });
                let (expected_x, expected_y) = afn_map_float(model, w, h, dest_luma_x, dest_y, p != 0);
                let error = (actual_x - expected_x).abs().max((actual_y - expected_y).abs());
                if error >= 0.25 && mesh_max < 0.25 {
                    println!("MESH_MISMATCH {} mode={} p={} i={} c={} dst=({},{}) actual=({},{}) expected=({},{}) origin=({},{}) rel=({},{}) off={:#x} raw={:#x?}", model.name(), shot.mode, p, i, corner, dest_luma_x, dest_y, actual_x, actual_y, expected_x, expected_y, x0, y0, rx, ry, src_off, (0..16).map(|j| shot.e.r32(0x8012_0040 + j * 4)).collect::<Vec<_>>());
                }
                mesh_max = mesh_max.max(error);
            }
        }
    }
    assert!(mesh_max < 0.02, "{} mode={}: mesh error {mesh_max} px", model.name(), shot.mode);

    let mut pixel_max = 0i32;
    let mut worst_pixel = (0, 0, 0, 0, 0, 0.0, 0.0);
    let mut error_sum = 0u64;
    let mut samples = 0u64;
    for p in 0..3 {
        let pw = if p == 0 { w } else { w / 2 };
        let dst_off = (shot.dst[p] - shot.base) as usize;
        for y in 0..h {
            for x in 0..pw {
                let luma_x = if p == 0 { x } else { x * 2 };
                let (sx, sy) = afn_map_float(model, w, h, f64::from(luma_x), f64::from(y), p != 0);
                let expected = afn_source_value(shot.mode, p, sx, sy).round() as i32;
                let actual = i32::from(shot.e.sdram[shot.mem].data[dst_off + (y * pw + x) as usize]);
                let error = (actual - expected).abs();
                if error > pixel_max {
                    worst_pixel = (p, x, y, actual, expected, sx, sy);
                }
                pixel_max = pixel_max.max(error);
                error_sum += error as u64;
                samples += 1;
            }
        }
    }
    if pixel_max > 1 {
        println!("AFN_PIXEL_WORST {} mode={} mesh={:.6} p/x/y/actual/expected/sx/sy={:?}", model.name(), shot.mode, mesh_max, worst_pixel);
    }
    (mesh_max, pixel_max, error_sum as f64 / samples as f64)
}

#[test]
fn afn_golden_all_models_sizes_and_two_pass_rotation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    // DP2M is vendored; DP1M/DP3M are optional (env override or data/ref), as in the other multi-model tests
    for (model, env_key, rel) in [
        (CameraModel::Dp1m, Some("DP1M_FW"), "data/ref/DP1MV104.bin"),
        (CameraModel::Dp2m, None, "data/DP2MV105.bin"),
        (CameraModel::Dp3m, Some("DP3M_FW"), "data/ref/DP3MV102.bin"),
    ] {
        let path = env_key.and_then(std::env::var_os).map_or_else(|| root.join(rel), std::path::PathBuf::from);
        if env_key.is_some() && !path.is_file() {
            println!("AFN_GOLDEN {} skipped: {} not found", model.name(), path.display());
            continue;
        }
        let fw = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let s2 = build_m5(&fw, &pack, &root.join("firmware/m5"), &Config::default()).unwrap();
        for mode in [1, 3, 4, 5] {
            let mut shot = afn_new_shot(&s2, mode);
            let src = shot.src;
            afn_invoke(&mut shot, src, 1 << 24);
            let (mesh, pixels, mean) = afn_golden(&shot, model);
            assert!(pixels <= 2, "{} mode={}: max pixel error {pixels}", model.name(), mode);
            assert_eq!(shot.e.r32(0x8008_0800 - 168), shot.dst[0]);
            assert_eq!(shot.e.r32(0x8008_0800 - 164), shot.dst[1]);
            assert_eq!(shot.e.r32(0x8008_0800 - 160), shot.dst[2]);
            assert_eq!(shot.e.afn_stats().1, if matches!(mode, 1 | 4) { 2 } else { 1 });
            assert_ne!(shot.e.r16(0x5000_000A) & 0x8000, 0);
            println!("AFN_GOLDEN {} mode={} mesh_max={:.6}px pixel_max={} mean={:.6}", model.name(), mode, mesh, pixels, mean);
        }
    }
}


#[test]
fn afn_cache_hit_rebases_changed_plane_pointers() {
    let mut shot = afn_new_shot(&FIRM, 5);
    let first_src = shot.src;
    let first_dst = shot.dst;
    afn_invoke(&mut shot, first_src, 1 << 24);
    assert_eq!(shot.e.r32(0x8012_0018), 1);
    assert_eq!(shot.e.r32(0x8012_001C), 1);
    let rec = afn_size_record(3);
    let lengths = [rec[5] as usize, rec[6] as usize, rec[7] as usize];
    let first: Vec<Vec<u8>> = (0..3)
        .map(|p| {
            let off = (first_dst[p] - shot.base) as usize;
            shot.e.sdram[shot.mem].data[off..off + lengths[p]].to_vec()
        })
        .collect();

    let second_base = shot.base + 0x0010_0000;
    let (second_src, second_dst) = afn_layout(shot.mode, second_base);
    afn_fill_source(&mut shot, second_src);
    afn_invoke(&mut shot, second_src, 1 << 24);
    assert_eq!(shot.e.r32(0x8012_0018), 1, "cache hit must not rebuild the mesh");
    assert_eq!(shot.e.r32(0x8012_001C), 2, "second shot must rebase cached offsets");
    assert_eq!(shot.e.r32(0x8008_0800 - 168), second_dst[0]);
    assert_eq!(shot.e.r32(0x8008_0800 - 164), second_dst[1]);
    assert_eq!(shot.e.r32(0x8008_0800 - 160), second_dst[2]);
    for p in 0..3 {
        let off = (second_dst[p] - shot.base) as usize;
        assert_eq!(&shot.e.sdram[shot.mem].data[off..off + lengths[p]], first[p], "rebased plane {p} differs");
    }
    assert_eq!(shot.e.r32(0x8012_0040 + 0x20), 0);
    assert!(shot.e.r32(0x8012_0040 + 0x28) < rec[5], "cache source address was not restored to an offset");
}

#[test]
fn afn_disabled_and_guard_fallback_have_no_mmio_side_effects() {
    let mut disabled = afn_new_shot(&FIRM, 5);
    let src = disabled.src;
    afn_invoke(&mut disabled, src, 0);
    assert_eq!(disabled.e.afn_stats(), (0, 0));
    assert_eq!(disabled.e.r32(0x8008_0800 - 168), src[0]);
    assert_eq!(disabled.e.r32(0x8012_0000), 0);
    assert_eq!(disabled.e.r16(0x5000_000A), 0xF35F);

    let mut guarded = afn_new_shot(&FIRM, 5);
    let mut bad_src = guarded.src;
    bad_src[1] = guarded.dst[0] + 0x100;
    afn_invoke(&mut guarded, bad_src, 1 << 24);
    assert_eq!(guarded.e.afn_stats(), (0, 0), "overlap must fall back before clock/reset");
    assert_eq!(guarded.e.r32(0x8008_0800 - 168), bad_src[0]);
    assert_eq!(guarded.e.r32(0x8008_0800 - 164), bad_src[1]);
    assert_eq!(guarded.e.r32(0x8008_0800 - 160), bad_src[2]);
    assert_eq!(guarded.e.r16(0x5000_000A), 0xF35F);
}

#[test]
fn afn_timeout_restores_clock_offsets_and_stock_triple() {
    let mut shot = afn_new_shot(&FIRM, 5);
    shot.e.afn_set_auto_complete(false);
    let src = shot.src;
    let steps = afn_invoke(&mut shot, src, 1 << 24);
    assert!(steps > 100_000_000, "timeout did not exercise the bounded poll");
    assert_eq!(shot.e.afn_stats().1, 0);
    assert_eq!(shot.e.r32(0x8008_0800 - 168), src[0]);
    assert_eq!(shot.e.r32(0x8008_0800 - 164), src[1]);
    assert_eq!(shot.e.r32(0x8008_0800 - 160), src[2]);
    assert_ne!(shot.e.r16(0x5000_000A) & 0x8000, 0);
    assert_eq!(shot.e.r32(0x8012_0018), 1);
    assert_eq!(shot.e.r32(0x8012_001C), 1);
    assert_eq!(shot.e.r32(0x8012_0040 + 0x20), 0, "timeout must restore plane-relative cache addresses");
}

#[test]
fn afn_real_banks_unsigned_guards_and_pass2_overlap_regression() {
    // 1. Real stock bank[0]=0x8104B580 and bank[1]=0x85552D90 both execute cleanly on HI and LOW
    for &bank in &[AFN_STOCK_BANK0, AFN_STOCK_BANK1] {
        for &mode in &[1u32, 5] {
            let mut shot = afn_new_shot_at(&FIRM, mode, bank);
            let src = shot.src;
            afn_invoke(&mut shot, src, 1 << 24);
            assert_eq!(shot.e.afn_stats().1, if mode == 1 { 2 } else { 1 }, "bank={bank:#X} mode={mode}");
            assert_eq!(shot.e.r32(0x8008_0800 - 168), shot.dst[0]);
            assert_eq!(shot.e.r32(0x8008_0800 - 164), shot.dst[1]);
            assert_eq!(shot.e.r32(0x8008_0800 - 160), shot.dst[2]);
        }
    }

    // 2. Low (< 0x80200000, bit31=0) and JPEG-output-buffer (< 0x8104B580) pointers must be rejected (unsigned compare!)
    for bad_y in [0x0000_1000u32, 0x4000_0000, 0x8060_0000, AFN_STOCK_BANK0 - 0x10] {
        let mut shot = afn_new_shot(&FIRM, 1);
        let mut src = shot.src;
        src[0] = bad_y;
        afn_invoke(&mut shot, src, 1 << 24);
        assert_eq!(shot.e.afn_stats(), (0, 0), "bad_y={bad_y:#X} must be rejected before MMIO");
        assert_eq!(shot.e.r32(0x8008_0800 - 168), bad_y);
    }

    // 3. Pass-2 chroma source overlap with dst_Cb/dst_Cr (B..B+2*Csize) must be caught using true Csize (r7)
    {
        let mut shot = afn_new_shot(&FIRM, 4);
        let rec = afn_size_record(2);
        let csize = rec[6];
        let mut bad_src = shot.src;
        // Put src_Cb right before B so its tail overlaps dst_Cb=[B, B+csize), disjoint from Pass-1 F=B+0xEA6000
        bad_src[1] = AFN_STOCK_BANK0 + csize - 0x1000;
        afn_invoke(&mut shot, bad_src, 1 << 24);
        assert_eq!(shot.e.afn_stats(), (0, 0), "Pass-2 src_Cb overlap with dst_Cb must abort before MMIO");
        assert_eq!(shot.e.r32(0x8008_0800 - 168), bad_src[0]);
    }
}

#[test]
fn afn_ipc_cmd30_bit6_populates_slot_bit24_without_breaking_vignette() {
    for (cmd30, expected_afn, expected_vig) in [
        (0x40u32 | (3 << 3), 1u32, 3u32),
        (3 << 3, 0, 3),
        (0x40 | (4 << 3), 0, 0), // retired negative vig=4 (bit 5 set) must reject BOTH vig and AFN
        (0x40 | (7 << 3), 0, 0), // invalid vig=7 must reject BOTH vig and AFN
    ] {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let cmd = SCRATCH_BASE + 0x1000;
        let slot = SCRATCH_BASE + 0x1200;
        let fp = SCRATCH_BASE + 0x800;
        e.r[14] = fp;
        e.r[15] = SCRATCH_BASE + 0x400;
        e.r[4] = 5;
        e.r[5] = slot;
        e.w32(fp + 8, cmd);
        e.w32(fp - 16, 0);
        e.w8(cmd + 5, 23);
        e.w8(cmd + 6, 1);
        e.w8(cmd + 0x30, cmd30 as u8);
        e.set_handler(0x004D_CC48, |em| em.rp);
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        let packed = e.r32(slot + 0x14C);
        assert_eq!((packed >> 24) & 1, expected_afn, "cmd30={cmd30:#X}");
        assert_eq!((packed >> 21) & 7, expected_vig, "cmd30={cmd30:#X}");
    }
}

#[test]
fn afn_auto_horizon_and_combined_golden() {
    // 1. Retired bit 25 (TCA) must be ignored cleanly (no-op when dist=0, roll_q=0)
    {
        let mut noop = afn_new_shot(&FIRM, 5);
        let nsrc = noop.src;
        afn_invoke(&mut noop, nsrc, 1 << 25);
        assert_eq!(noop.e.afn_stats(), (0, 0), "retired TCA bit 25 must be a clean no-op");
    }

    // 2. Auto-Horizon +-5 deg (roll_q = +31 and -31) + combined (dist + roll_q) + chroma x <= W/2 - 2 clamp
    let rot_lut = build_afn_rot_lut();
    let prof = afn_profile(CameraModel::Dp2m);
    for (dist, roll_q) in [(0u32, 31i32), (0, -31), (1, 18), (1, -24)] {
        let mut shot = afn_new_shot(&FIRM, 5);
        let src = shot.src;
        let p1d = (dist << 24) | (((roll_q as u32) & 0x3F) << 26);
        afn_invoke(&mut shot, src, p1d);
        assert_eq!(shot.e.afn_stats().1, 1);
        let rec = afn_size_record(3);
        let (w, h, tpp) = (rec[0], rec[1], rec[8]);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let (cq, sq0) = rot_lut[roll_q.unsigned_abs() as usize];
        let sq = if roll_q < 0 { -sq0 } else { sq0 };
        let (c, s) = (f64::from(cq) / 1_073_741_824.0, f64::from(sq) / 1_073_741_824.0);
        let k = [prof[0] as i32 as f64 / 1_073_741_824.0, prof[1] as i32 as f64 / 1_073_741_824.0, prof[2] as i32 as f64 / 1_073_741_824.0];
        let z = f64::from(prof[3]) / 1_073_741_824.0;
        let mut max_err = 0.0f64;
        for plane in 0..3usize {
            let stride = if plane == 0 { w } else { w / 2 };
            let tile_w = if plane == 0 { 64 } else { 32 };
            for i in 0..tpp {
                let desc = 0x8012_0040 + (plane as u32 * tpp + i) * 64;
                let src_off = shot.e.r32(desc + 0x28);
                let (x0, y0) = (src_off % stride, src_off / stride);
                let dst_off = shot.e.r32(desc + 0x20);
                let (dx0, dy0) = (dst_off % stride, dst_off / stride);
                let win_w = u32::from(shot.e.r16(desc + 0x2E));
                let win_h = u32::from(shot.e.r16(desc + 0x30));
                assert!(x0 + win_w <= stride && y0 + win_h <= h, "window out of bounds");
                for corner in 0..4u32 {
                    let rx = shot.e.r32(desc + corner * 8);
                    let ry = shot.e.r32(desc + corner * 8 + 4);
                    assert!((rx >> 8) + 1 < win_w || rx == (win_w - 1) * 256, "rx={rx} >= win_w={win_w}");
                    assert!((ry >> 8) + 1 < win_h || ry == (win_h - 1) * 256, "ry={ry} >= win_h={win_h}");
                    let ax = f64::from(x0 * 256 + rx) / 256.0;
                    let ay = f64::from(y0 * 256 + ry) / 256.0;
                    // chroma x must stay <= W/2 - 2 so both horizontal bilinear taps stay inside [0..W/2 - 1]
                    assert!(ax <= f64::from(stride - 2) + 1e-6, "plane={plane} ax={ax} > stride-2={}", stride - 2);
                    let dlx = f64::from((dx0 + if corner & 1 != 0 { tile_w } else { 0 }) * if plane == 0 { 1 } else { 2 });
                    let dy = f64::from(dy0 + if corner >= 2 { 128 } else { 0 });
                    let (dxr, dyr) = ((dlx - cx) * c - (dy - cy) * s, (dlx - cx) * s + (dy - cy) * c);
                    let sc = if dist != 0 {
                        let r2 = (dxr * dxr + dyr * dyr) / (cx * cx + cy * cy);
                        z * (1.0 + k[0] * r2 + k[1] * r2 * r2 + k[2] * r2 * r2 * r2)
                    } else {
                        1.0
                    };
                    let mut ex = (cx + dxr * sc).clamp(0.0, f64::from(if plane != 0 { w - 4 } else { w - 2 }));
                    let ey = (cy + dyr * sc).clamp(0.0, f64::from(h - 2));
                    if plane != 0 { ex /= 2.0; }
                    max_err = max_err.max((ax - ex).abs().max((ay - ey).abs()));
                }
            }
        }
        assert!(max_err < 0.05, "dist={dist} roll_q={roll_q}: max_err={max_err}");
    }

    // 3. Cache miss when afn_key changes, cache hit when identical
    let mut shot = afn_new_shot(&FIRM, 5);
    let src = shot.src;
    afn_invoke(&mut shot, src, 1 << 24);
    assert_eq!(shot.e.r32(0x8012_0018), 1);
    afn_invoke(&mut shot, src, (1 << 24) | (5u32 << 26));
    assert_eq!(shot.e.r32(0x8012_0018), 2);
    afn_invoke(&mut shot, src, (1 << 24) | (5u32 << 26));
    assert_eq!(shot.e.r32(0x8012_0018), 2);
    // reserved roll_q == -32 (0x20 << 26) must be stripped cleanly -> no-op when dist=0
    let mut noop = afn_new_shot(&FIRM, 5);
    let nsrc = noop.src;
    afn_invoke(&mut noop, nsrc, 0x20u32 << 26);
    assert_eq!(noop.e.afn_stats(), (0, 0));
}

#[test]
fn afn_ipc_cmd33_unpacks_roll_q_with_guard() {
    for (cmd30, cmd33, exp_roll) in [
        (0x40u8, 0x00u8, 0i32),
        (0x00, 15u8 & 0x3F, 15),
        (0x40, (-0x13_i8 as u8) & 0x3F, -19),
        (0x40, 0x20, 0),    // reserved roll_q == -32 cleared
        (0x40, 0x45, 0),    // guard bit 6 set -> reject entire cmd[0x33]
        (0x40, 0x85, 0),    // guard bit 7 set -> reject entire cmd[0x33]
        (0x80, 0x0F, 0),    // cmd30 guard bit 7 set -> reject entire extension
    ] {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        let cmd = SCRATCH_BASE + 0x1000;
        let slot = SCRATCH_BASE + 0x1200;
        let fp = SCRATCH_BASE + 0x800;
        e.r[14] = fp;
        e.r[15] = SCRATCH_BASE + 0x400;
        e.r[4] = 3;
        e.r[5] = slot;
        e.w32(fp + 8, cmd);
        e.w32(fp - 16, 0);
        e.w8(cmd + 5, 23);
        e.w8(cmd + 6, 1);
        e.w8(cmd + 0x30, cmd30);
        e.w8(cmd + 0x33, cmd33);
        e.set_handler(0x004D_CC48, |em| em.rp);
        e.run(VA_IPC_UNPK_HOOK, 500).unwrap();
        let packed = e.r32(slot + 0x14C);
        assert_eq!((packed >> 25) & 1, 0, "retired bit 25 must stay 0");
        let got_roll = (packed as i32) >> 26;
        assert_eq!(got_roll, exp_roll, "cmd30={cmd30:#X} cmd33={cmd33:#X} packed={packed:#010X}");
    }
}

#[test]
fn iso50_hn_alpha_matches_iso100_at_half_scale_and_nr_tables_calibrated() {
    use std::cell::RefCell;
    use std::rc::Rc;

    // run stock 0x00540E28(iso_idx, mode) on patched Firm.bin and capture the 4096-entry Alpha LUT (ch 2)
    let f64_load = |hi: u32, lo: u32| f64::from_bits((u64::from(hi) << 32) | u64::from(lo));
    let f64_store = |em: &mut Emulator, v: f64| {
        let b = v.to_bits();
        em.r[4] = (b >> 32) as u32;
        em.r[5] = b as u32;
    };
    let run_hn = |iso_idx: u32, mode: u32, dr_shift: u32| -> Vec<u8> {
        let alpha = Rc::new(RefCell::new(Vec::<u8>::new()));
        let alpha_cb = Rc::clone(&alpha);
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        e.w32(SCRATCH_IQ_ACTIVE, 0x4951_0000 | (dr_shift << 6));
        e.r[15] = SCRATCH_BASE + 0x1_0000;
        e.r[14] = e.r[15];
        e.r[4] = iso_idx;
        e.r[5] = mode;
        e.set_handler(0x0053_080E, move |em| { f64_store(em, f64::from(em.r[4] as i32)); em.rp });
        e.set_handler(0x0053_0418, move |em| { f64_store(em, f64_load(em.r[4], em.r[5]) / f64_load(em.r[6], em.r[7])); em.rp });
        e.set_handler(0x0053_08DE, move |em| { f64_store(em, f64_load(em.r[4], em.r[5]) * f64_load(em.r[6], em.r[7])); em.rp });
        e.set_handler(0x0053_0094, move |em| { f64_store(em, f64_load(em.r[4], em.r[5]) - f64_load(em.r[6], em.r[7])); em.rp });
        e.set_handler(0x0053_009A, move |em| { f64_store(em, f64_load(em.r[4], em.r[5]) + f64_load(em.r[6], em.r[7])); em.rp });
        e.set_handler(0x0053_0770, move |em| { em.r[4] = (f64_load(em.r[4], em.r[5]) as i32) as u32; em.rp });
        e.set_handler(0x004B_3546, move |em| {
            let ch = em.r[4];
            let ptr = em.r[5];
            let n_hw = em.r[6];
            assert_eq!(n_hw, 0x800);
            if ch == 2 {
                let mut lut = Vec::with_capacity(4096);
                for i in 0..0x800u32 {
                    let hw = em.r16(ptr + i * 2);
                    lut.push((hw >> 8) as u8);
                    lut.push((hw & 0xFF) as u8);
                }
                *alpha_cb.borrow_mut() = lut;
            }
            em.r[4] = 0;
            em.rp
        });
        e.run(0x0054_0E28, 2_000_000).unwrap();
        let out = alpha.borrow().clone();
        assert_eq!(out.len(), 4096);
        out
    };

    let a50 = run_hn(0, 0, 0);
    let a100 = run_hn(1, 0, 0);
    let a100_dr200 = run_hn(1, 0, 1);
    let a200_dr200 = run_hn(4, 0, 1);
    let a400_dr400 = run_hn(4, 0, 2);
    // verify exact ramp knees: iso 50 ramps 600..1075, iso 100 ramps 1200..2150
    assert_eq!(a50[600], 0);
    assert_eq!(a50[1075], 255);
    assert_eq!(a50[2047], 255);
    assert_eq!(a100[1200], 0);
    assert_eq!(a100[2150], 255);
    assert_eq!(a100_dr200, a50, "ISO 100 + DR200 HN alpha must match ISO 50 (600..1075) bit-exact");
    // ISO 200 (1750, 1050) + DR200 -> (875, 525) ramps 875..1400; ISO 400 + DR400 -> (437, 262) ramps 437..699
    assert_eq!(a200_dr200[875], 0);
    assert_eq!(a200_dr200[1400], 255);
    assert_eq!(a400_dr400[437], 0);
    assert_eq!(a400_dr400[699], 255);
    for x in 1..=2047usize {
        let diff = (i32::from(a50[x]) - i32::from(a100[x * 2])).abs();
        assert!(diff <= 1, "x={x}: a50={} vs a100[2x]={}", a50[x], a100[x * 2]);
    }

    // verify all 3 modes of 0x5728B0 and 0x5C5788 slot 0 in ROM
    let va_off = |va: u32| (va - DELTA) as usize;
    for va in [0x0057_28B0u32, 0x0057_2950, 0x0057_29F0] {
        let o = va_off(va);
        assert_eq!(&FIRM[o..o + 8], &[0x02, 0x58, 0x01, 0xDB, 0x00, 0x00, 0x00, 0x01]);
    }
    let mo = va_off(0x005C_5788);
    assert_eq!(&FIRM[mo..mo + 8], &[0, 1, 0, 1, 0, 1, 0, 1]);

    // verify 0x4E5C12(iso_idx=0, is_long=0/1) copies calibrated SPR NR tables from .data (0x80005DC0)
    for (is_long, exp) in [
        (0u32, [6u8, 6, 14, 14, 1, 3]),
        (1u32, [18u8, 9, 18, 9, 1, 3]),
    ] {
        let mut e = Emulator::new(&FIRM, DELTA);
        e.map_sdram(0x8000_0000, 0x2_0000);
        e.map_sdram(SCRATCH_BASE, SCRATCH_LEN);
        // mirror boot .data copy (0x000C0000 -> 0x80000000, len 0xA620)
        let src0 = va_off(0x000C_0000);
        for i in 0..0xA620u32 {
            e.w8(0x8000_0000 + i, FIRM[src0 + i as usize]);
        }
        let dst = 0x8001_0000u32;
        e.r[15] = 0x8001_8000;
        e.r[14] = e.r[15];
        e.r[4] = 0;
        e.r[5] = is_long;
        e.r[6] = dst;
        e.run(0x004E_5C12, 2_000).unwrap();
        let got: [u8; 6] = core::array::from_fn(|i| e.r8(dst + i as u32));
        assert_eq!(got, exp, "is_long={is_long}");
    }
}

#[test]
fn neg_swar_sdram_per_pair_and_pareto_regression_guard() {
    let img = Ycc::synth(256, 16);
    let pairs = f64::from(img.w * img.h / 2);

    // 1. Raw Neg C-41 (default neg_mask): must take 0-mul 32-bit SWAR fast path (<= 2.2 SDRAM/pair, 0.00 NOR/pair)
    {
        let (mut e, planes, _) = emu_job(&FIRM, &img);
        e.w32(EMU_CTX, IMG_VA[0]);
        e.w32(EMU_CTX + 4, IMG_VA[1]);
        e.w32(EMU_CTX + 8, IMG_VA[2]);
        e.w32(EMU_CTX + 12, img.w);
        e.w32(EMU_CTX + 16, img.h);
        e.w32(EMU_CTX + 20, img.w);
        e.w32(EMU_CTX + 24, img.w / 2);
        e.r[4] = EMU_CTX;
        e.r[5] = u32::from(PACKED_NEG_FLAT0);
        e.run(VA_NEG_INV_SUB, 2_000_000).expect("C-41 neg_inv");
        let sdram_pp = e.mem[0] as f64 / pairs;
        let rom_pp = e.mem[1] as f64 / pairs;
        assert!(sdram_pp <= 2.2, "Raw Neg C-41 regressed off SWAR fast path: {sdram_pp:.2} SDRAM/pair > 2.2");
        assert!(rom_pp < 0.2, "Raw Neg C-41 NOR reads/pair too high: {rom_pp:.2}");
        let swar_out = emu_out(&e, planes, &img).unwrap();

        // force unaligned scalar fallback (w - 2) and confirm bit-exact parity on all shared columns
        let sub = Ycc {
            w: img.w - 2,
            h: img.h,
            p: [
                (0..img.h as usize).flat_map(|y| img.p[0][y * img.w as usize..y * img.w as usize + (img.w - 2) as usize].iter().copied()).collect(),
                (0..img.h as usize).flat_map(|y| img.p[1][y * (img.w / 2) as usize..y * (img.w / 2) as usize + ((img.w - 2) / 2) as usize].iter().copied()).collect(),
                (0..img.h as usize).flat_map(|y| img.p[2][y * (img.w / 2) as usize..y * (img.w / 2) as usize + ((img.w - 2) / 2) as usize].iter().copied()).collect(),
            ],
        };
        let (mut es, planes_s, _) = emu_job(&FIRM, &sub);
        es.w32(EMU_CTX, IMG_VA[0]);
        es.w32(EMU_CTX + 4, IMG_VA[1]);
        es.w32(EMU_CTX + 8, IMG_VA[2]);
        es.w32(EMU_CTX + 12, sub.w);
        es.w32(EMU_CTX + 16, sub.h);
        es.w32(EMU_CTX + 20, sub.w);
        es.w32(EMU_CTX + 24, sub.w / 2);
        es.r[4] = EMU_CTX;
        es.r[5] = u32::from(PACKED_NEG_FLAT0);
        es.run(VA_NEG_INV_SUB, 2_000_000).expect("C-41 scalar fallback");
        let scal_out = emu_out(&es, planes_s, &sub).unwrap();
        for y in 0..sub.h as usize {
            assert_eq!(
                &swar_out.p[0][y * img.w as usize..y * img.w as usize + sub.w as usize],
                &scal_out.p[0][y * sub.w as usize..(y + 1) * sub.w as usize],
                "C-41 SWAR vs scalar Y mismatch row {y}"
            );
            assert_eq!(
                &swar_out.p[1][y * (img.w / 2) as usize..y * (img.w / 2) as usize + (sub.w / 2) as usize],
                &scal_out.p[1][y * (sub.w / 2) as usize..(y + 1) * (sub.w / 2) as usize],
                "C-41 SWAR vs scalar Cb mismatch row {y}"
            );
            assert_eq!(
                &swar_out.p[2][y * (img.w / 2) as usize..y * (img.w / 2) as usize + (sub.w / 2) as usize],
                &scal_out.p[2][y * (sub.w / 2) as usize..(y + 1) * (sub.w / 2) as usize],
                "C-41 SWAR vs scalar Cr mismatch row {y}"
            );
        }
    }

    // 2. Raw Neg B&W: <= 1.6 SDRAM/pair
    {
        let (mut e, _, _) = emu_job(&FIRM, &img);
        e.w32(EMU_CTX, IMG_VA[0]);
        e.w32(EMU_CTX + 4, IMG_VA[1]);
        e.w32(EMU_CTX + 8, IMG_VA[2]);
        e.w32(EMU_CTX + 12, img.w);
        e.w32(EMU_CTX + 16, img.h);
        e.w32(EMU_CTX + 20, img.w);
        e.w32(EMU_CTX + 24, img.w / 2);
        e.r[4] = EMU_CTX;
        e.r[5] = u32::from(PACKED_BW_FLAT0);
        e.run(VA_NEG_INV_SUB, 2_000_000).expect("B&W neg_inv");
        let sdram_pp = e.mem[0] as f64 / pairs;
        assert!(sdram_pp <= 1.6, "Raw Neg B&W SDRAM/pair regressed: {sdram_pp:.2} > 1.6");
    }

    // 3. DuoTone and B&W Silver Toner must stay 0.00 s SW pass (spatial fast_stock bypass)
    for cm in [BW_TEST_MODE, u32::from(PACKED_DUOTONE0), u32::from(PACKED_BTOP)] {
        let res = run_driver(&FIRM, cm, 1, &img, None, true).unwrap();
        assert!(res.call.is_none() && res.out.as_ref() == Some(&img), "cm={cm} must stay 0.00 s HW bypass");
    }
}

#[test]
fn bw_black_point_display_and_print_floors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw = std::fs::read(root.join("data/DP2MV105.bin")).expect("data/DP2MV105.bin");
    let pack = FilmPack::load(&root.join("data/film_pack.bin")).unwrap();
    let mut cfg = Config::default();
    cfg.m5.bw_black_point = crate::config::BwBlackPoint::Print;
    let print = build_m5(&fw, &pack, &root.join("firmware/m5"), &cfg).unwrap();
    let lut = |s2: &[u8], bank: u32, cm: u8| {
        let va = bank + u32::from(cm - FILM_MODE0) * LUT1D_PACKED_STRIDE as u32;
        unpack_lut1d_512(&s2[va_off(va)..va_off(va) + LUT1D_PACKED_STRIDE])
    };
    for k in 0..40u8 {
        let cm = PACKED_BW0 + k;
        for bank in [VA_LUTS_SRGB, VA_LUTS_ARGB] {
            let (d, p) = (lut(&FIRM, bank, cm), lut(&print, bank, cm));
            assert_eq!(d[0], 0, "cm={cm} bank={bank:#x} display black");
            assert!(p[0] > 0, "cm={cm} bank={bank:#x} print floor lost");
            assert_eq!(d[4095], p[4095], "cm={cm} bank={bank:#x} white moved");
        }
    }
    // PACKED_BW0 = Tri-X 400 Neutral Fiber
    assert_eq!((lut(&FIRM, VA_LUTS_SRGB, PACKED_BW0)[0], lut(&FIRM, VA_LUTS_ARGB, PACKED_BW0)[0]), (0, 0));
    assert_eq!((lut(&print, VA_LUTS_SRGB, PACKED_BW0)[0], lut(&print, VA_LUTS_ARGB, PACKED_BW0)[0]), (29, 34));
    // only the 40 B&W silver modes depend on the black point
    for bank in [VA_LUTS_SRGB, VA_LUTS_ARGB] {
        for cm in (FILM_MODE0..PACKED_NEG_FLAT0).filter(|cm| !(PACKED_BW0..PACKED_BW0 + 40).contains(cm)) {
            assert_eq!(lut(&FIRM, bank, cm), lut(&print, bank, cm), "cm={cm} changed with bw-black-point");
        }
    }
}
