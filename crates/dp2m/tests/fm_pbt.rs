//! lightweight FM property-based tests: stateful Camera FSM with shrinking + exhaustive 0x00..0xFF NVRAM fuzzing

mod common;

use std::collections::HashMap;
use std::sync::OnceLock;

use dp2m_emu::image::{load_syms, Sym};
use dp2m_emu::sim::{Camera, Key};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 100_000_000;

struct BuiltImage {
    pkg: Vec<u8>,
    syms: HashMap<String, Sym>,
}

fn built_dp2m() -> &'static BuiltImage {
    static IMG: OnceLock<BuiltImage> = OnceLock::new();
    IMG.get_or_init(|| {
        common::with_fresh_build(|out, _| {
            let pkg = std::fs::read(out.join("DP2MV200.bin")).expect("read DP2MV200.bin");
            let syms = load_syms(&out.join("m6m/m6m.syms")).expect("read m6m.syms");
            BuiltImage { pkg, syms }
        })
    })
}

/// deterministic SplitMix64 PRNG (respects DP2M_PBT_SEED)
#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn from_env(tag: u64) -> Self {
        let base = std::env::var("DP2M_PBT_SEED")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0xD24D_FA11_2026_0416);
        Self(base ^ tag.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next_u64() % u64::from(hi - lo + 1)) as u32
    }

    fn u8(&mut self) -> u8 {
        self.next_u64() as u8
    }
}

/// shrink a failing action sequence to a minimal reproducing counterexample
fn shrink_actions<T: Clone>(orig: &[T], mut fails: impl FnMut(&[T]) -> bool) -> Vec<T> {
    let mut cur = orig.to_vec();
    let mut steps = 0usize;
    let mut chunk = (cur.len() / 2).max(1);
    while chunk >= 1 && cur.len() > 1 && steps < 48 {
        let mut improved = false;
        let mut i = 0;
        while i < cur.len() && steps < 48 {
            let end = (i + chunk).min(cur.len());
            if cur.len() - (end - i) == 0 {
                break;
            }
            let mut cand = Vec::with_capacity(cur.len() - (end - i));
            cand.extend_from_slice(&cur[..i]);
            cand.extend_from_slice(&cur[end..]);
            steps += 1;
            if fails(&cand) {
                cur = cand;
                improved = true;
                continue;
            }
            i += chunk;
        }
        if !improved {
            if chunk == 1 {
                break;
            }
            chunk /= 2;
        }
    }
    cur
}

#[derive(Clone, Debug)]
enum FsmAction {
    SetColorMode(u8),        // 0..=48 (all 49 color modes)
    SetColorEffect(u8),      // 0..=10 (0, +1..+5, -1..-5)
    SetColorPaper(u8),       // 0..=10
    SetBwPaper(u8),          // 0..=10
    SetGrain(u8),            // 0..=4
    SetHalation(u8),         // 0..=4
    SetBwAutoIsoMax(u8),     // 0..=6
    SetAfLimit(bool),        // toggle AF limit flag + bounds
    StepExpoMode(u8),        // step MODE strip through P/A/S/M/C1..C3/F1..F2
    QsAutoHideAndRestore(u8), // open QS -> step 0..3 banks (QS1..QS4) -> D-pad -> DialRight -> 1.9s idle restore -> Ok
    CaptureAndPlayback,      // Key::Shutter (full M6M->M5 IPC) -> verify capture -> Key::Play return to LV
    FlushAndColdReboot(u8),  // flush_nvram -> cold reboot w/ dirty .bss fill byte + early lv_gamma_hook
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RefState {
    cm: u8,
    cm_effect: u8,
    color_paper: u8,
    bw_paper: u8,
    grain: u8,
    halation: u8,
    bw_auto_iso_max: u8,
    af_limit: u8,
}

impl Default for RefState {
    fn default() -> Self {
        Self {
            cm: 3, // Standard
            cm_effect: 0,
            color_paper: 0,
            bw_paper: 0,
            grain: 0,
            halation: 0,
            bw_auto_iso_max: 0,
            af_limit: 0,
        }
    }
}

fn run_fsm_sequence(img: &BuiltImage, actions: &[FsmAction]) -> Result<(), String> {
    let mut cam = Camera::from_package(&img.pkg)?;
    let nv = cam.model().stock().nv_block;
    let nv_color_paper = nv + 0x04;
    let nv_grain = nv + 0x09;
    let nv_halation = nv + 0x0A;
    let nv_bw_paper = nv + 0x0B;
    let nv_cm_effect = nv + 0x10;
    let nv_bw_auto_iso_max = nv + 0x12;
    let nv_af_limit = nv + 0x85; // 0xA093_9709 on DP2M

    let va = |name: &str| -> Result<u32, String> {
        img.syms
            .get(name)
            .map(|s| s.va())
            .ok_or_else(|| format!("missing symbol {name}"))
    };
    let sym_lv_gamma = va("lv_gamma_hook")? | 1;
    let sym_lv_cmcm = va("lv_cmcm_hook")? | 1;
    let sym_bw_iso = va("autoiso_bw_max_hook")? | 1;
    let sym_qs_idle = va("qs_idle_poll")? | 1;

    let mut model = RefState::default();

    for (step_idx, act) in actions.iter().enumerate() {
        match *act {
            FsmAction::SetColorMode(cm) => {
                cam.set_color_mode(u32::from(cm));
                model.cm = cm;
                if cam.color_mode() != u32::from(cm) {
                    return Err(format!("step {step_idx}: color_mode mismatch: expected {cm}, got {}", cam.color_mode()));
                }
            }
            FsmAction::SetColorEffect(eff) => {
                cam.cpu_mut().w8(nv_cm_effect, eff);
                model.cm_effect = eff;
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &[], &[], CALL_SP, MAX_STEPS)?;
                let _ = cam.cpu_mut().call(sym_lv_gamma, &[0, 0], &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetColorPaper(p) => {
                cam.cpu_mut().w8(nv_color_paper, p);
                model.color_paper = p;
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &[], &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetBwPaper(p) => {
                cam.cpu_mut().w8(nv_bw_paper, p);
                model.bw_paper = p;
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &[], &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetGrain(g) => {
                cam.cpu_mut().w8(nv_grain, g);
                model.grain = g;
            }
            FsmAction::SetHalation(h) => {
                cam.cpu_mut().w8(nv_halation, h);
                model.halation = h;
            }
            FsmAction::SetBwAutoIsoMax(v) => {
                cam.cpu_mut().w8(nv_bw_auto_iso_max, v);
                model.bw_auto_iso_max = v;
                let (r0, _) = cam.cpu_mut().call(sym_bw_iso, &[1600], &[], CALL_SP, MAX_STEPS)?;
                if r0 > 6400 {
                    return Err(format!("step {step_idx}: autoiso_bw_max_hook returned bogus {r0}"));
                }
            }
            FsmAction::SetAfLimit(en) => {
                let b = u8::from(en);
                cam.cpu_mut().w8(nv_af_limit, b);
                model.af_limit = b;
            }
            FsmAction::StepExpoMode(steps) => {
                cam.press(Key::Mode);
                if cam.screen_id() != 0x17 {
                    return Err(format!("step {step_idx}: Key::Mode did not open strip (screen {:#x})", cam.screen_id()));
                }
                for _ in 0..steps.max(1) {
                    cam.press(Key::DialRight);
                }
                cam.press(Key::Mode);
                if cam.screen_id() != 0x15 {
                    return Err(format!("step {step_idx}: Key::Mode did not return to LV (screen {:#x})", cam.screen_id()));
                }
                // custom modes (C1..C3, F1..F2) may legitimately reload slot settings; resync model from live NVRAM
                model.cm = cam.color_mode() as u8;
                model.cm_effect = cam.cpu().r8(nv_cm_effect);
                model.color_paper = cam.cpu().r8(nv_color_paper);
                model.bw_paper = cam.cpu().r8(nv_bw_paper);
                model.grain = cam.cpu().r8(nv_grain);
                model.halation = cam.cpu().r8(nv_halation);
                model.bw_auto_iso_max = cam.cpu().r8(nv_bw_auto_iso_max);
                model.af_limit = cam.cpu().r8(nv_af_limit);
            }
            FsmAction::QsAutoHideAndRestore(bank_hops) => {
                cam.press(Key::Qs);
                if cam.screen_id() != 0x1A {
                    return Err(format!("step {step_idx}: Key::Qs did not open QS (screen {:#x})", cam.screen_id()));
                }
                for _ in 0..(bank_hops & 3) {
                    cam.press(Key::Qs); // cycle QS1 -> QS2 -> QS3 -> QS4 -> QS1
                }
                if (bank_hops & 1) == 0 {
                    cam.press(Key::Up);
                } else {
                    cam.press(Key::Down);
                }
                cam.press(Key::DialRight);
                cam.advance_ms(900);
                let _ = cam.cpu_mut().call(sym_qs_idle, &[], &[], CALL_SP, MAX_STEPS)?;
                cam.advance_ms(1_050);
                let _ = cam.cpu_mut().call(sym_qs_idle, &[], &[], CALL_SP, MAX_STEPS)?;
                cam.press(Key::Ok);
                if cam.screen_id() != 0x15 {
                    return Err(format!("step {step_idx}: Key::Ok did not close QS (screen {:#x})", cam.screen_id()));
                }
                // QS1..QS4 DialRight may step Color Mode, Color Effect, Paper, Grain, or Halation; resync model
                model.cm = cam.color_mode() as u8;
                model.cm_effect = cam.cpu().r8(nv_cm_effect);
                model.color_paper = cam.cpu().r8(nv_color_paper);
                model.bw_paper = cam.cpu().r8(nv_bw_paper);
                model.grain = cam.cpu().r8(nv_grain);
                model.halation = cam.cpu().r8(nv_halation);
                model.bw_auto_iso_max = cam.cpu().r8(nv_bw_auto_iso_max);
                model.af_limit = cam.cpu().r8(nv_af_limit);
            }
            FsmAction::CaptureAndPlayback => {
                let insns = cam.press(Key::Shutter);
                if insns == 0 || !cam.in_playback() {
                    return Err(format!("step {step_idx}: Shutter did not enter playback (insns={insns})"));
                }
                let cap = cam
                    .last_capture()
                    .ok_or_else(|| format!("step {step_idx}: missing capture record"))?;
                if cap.width == 0 || cap.height == 0 {
                    return Err(format!("step {step_idx}: zero capture dims"));
                }
                cam.press(Key::Play);
                if cam.in_playback() || cam.screen_id() != 0x15 {
                    return Err(format!("step {step_idx}: Key::Play did not return to LV"));
                }
            }
            FsmAction::FlushAndColdReboot(dirty_fill) => {
                cam.flush_nvram();
                let nor = cam.nor_bytes();
                cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&nor), Some(dirty_fill), true)?;
                if cam.screen_id() != 0x15 {
                    return Err(format!(
                        "step {step_idx}: cold reboot (fill={dirty_fill:#04x}) did not land on LV (screen {:#x})",
                        cam.screen_id()
                    ));
                }
                // verify exact NVRAM round-trip integrity across cold reboot + early lv_gamma_hook
                let actual = RefState {
                    cm: cam.color_mode() as u8,
                    cm_effect: cam.cpu().r8(nv_cm_effect),
                    color_paper: cam.cpu().r8(nv_color_paper),
                    bw_paper: cam.cpu().r8(nv_bw_paper),
                    grain: cam.cpu().r8(nv_grain),
                    halation: cam.cpu().r8(nv_halation),
                    bw_auto_iso_max: cam.cpu().r8(nv_bw_auto_iso_max),
                    af_limit: cam.cpu().r8(nv_af_limit),
                };
                if actual != model {
                    return Err(format!(
                        "step {step_idx}: NVRAM mismatch after cold reboot (fill={dirty_fill:#04x}): expected {model:?}, got {actual:?}"
                    ));
                }
            }
        }

        if let Some(err) = &cam.cpu().last_error {
            return Err(format!("step {step_idx} ({act:?}): CPU error {err:?}"));
        }
    }
    Ok(())
}

#[test]
fn pbt_stateful_camera_fsm_cold_boot_and_ipc() {
    let img = built_dp2m();
    let mut rng = Rng::from_env(0xF541_0001);

    // 1. Deterministic full-coverage sweep of all 49 color modes (0..=48) + all 4 QS banks + cold reboot
    {
        let mut sweep: Vec<FsmAction> = (0u8..=48).map(FsmAction::SetColorMode).collect();
        for hops in 0u8..4 {
            sweep.push(FsmAction::QsAutoHideAndRestore(hops));
        }
        sweep.push(FsmAction::FlushAndColdReboot(0xFF));
        sweep.push(FsmAction::CaptureAndPlayback);
        if let Err(e) = run_fsm_sequence(img, &sweep) {
            panic!("49-color-mode sweep failed: {e}");
        }
    }

    // 2. Randomized stateful PBT sequences with automatic counterexample shrinking
    let cases = 14usize;
    for case in 0..cases {
        let len = rng.range(7, 13) as usize;
        let mut seq = Vec::with_capacity(len);
        let mut had_reboot = false;
        let mut had_capture = false;
        for _ in 0..len {
            let pick = rng.range(0, 11);
            let act = match pick {
                0 => FsmAction::SetColorMode(rng.range(0, 48) as u8),
                1 => FsmAction::SetColorEffect(rng.range(0, 10) as u8),
                2 => FsmAction::SetColorPaper(rng.range(0, 10) as u8),
                3 => FsmAction::SetBwPaper(rng.range(0, 10) as u8),
                4 => FsmAction::SetGrain(rng.range(0, 4) as u8),
                5 => FsmAction::SetHalation(rng.range(0, 4) as u8),
                6 => FsmAction::SetBwAutoIsoMax(rng.range(0, 6) as u8),
                7 => FsmAction::SetAfLimit(rng.range(0, 1) == 1),
                8 => FsmAction::StepExpoMode(rng.range(1, 5) as u8),
                9 => FsmAction::QsAutoHideAndRestore(rng.range(0, 3) as u8),
                10 => {
                    had_capture = true;
                    FsmAction::CaptureAndPlayback
                }
                _ => {
                    had_reboot = true;
                    FsmAction::FlushAndColdReboot(rng.u8())
                }
            };
            seq.push(act);
        }
        if !had_reboot {
            seq.push(FsmAction::FlushAndColdReboot(rng.u8()));
        }
        if !had_capture {
            seq.push(FsmAction::CaptureAndPlayback);
        }

        if let Err(err) = run_fsm_sequence(img, &seq) {
            let minimal = shrink_actions(&seq, |cand| run_fsm_sequence(img, cand).is_err());
            let min_err = run_fsm_sequence(img, &minimal).unwrap_err();
            panic!(
                "stateful Camera FSM PBT failed on case {case} (shrunk {} -> {} steps):\n  minimal trace: {minimal:?}\n  error: {min_err}\n  original error: {err}",
                seq.len(),
                minimal.len()
            );
        }
    }
}

#[test]
fn pbt_nvram_exhaustive_00_to_ff_sanitizer() {
    let img = built_dp2m();
    let mut cam = Camera::from_package(&img.pkg).expect("boot DP2M");
    let nv = cam.model().stock().nv_block;

    let va = |name: &str| img.syms.get(name).unwrap_or_else(|| panic!("missing {name}")).va();
    let sym_lv_gamma = va("lv_gamma_hook") | 1;
    let sym_lv_cmcm = va("lv_cmcm_hook") | 1;
    let sym_bw_iso = va("autoiso_bw_max_hook") | 1;
    let sym_qs_idle = va("qs_idle_poll") | 1;
    let sym_grid_draw = va("grid_draw_hook") | 1;
    let sym_get_diff = va("nv_get_diffusion") | 1;
    let sym_get_qd = va("nv_get_quartz_date") | 1;

    // 1. Exhaustively fuzz all 256 byte values (0x00..=0xFF) across every custom NVRAM slot (+0x04..=+0x13)
    for b in 0x00u8..=0xFFu8 {
        for off in 0x04u32..=0x13u32 {
            cam.cpu_mut().w8(nv + off, b);
        }
        let (diff, _) = cam.cpu_mut().call(sym_get_diff, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_diffusion");
        let (qd, _) = cam.cpu_mut().call(sym_get_qd, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_quartz_date");
        assert!(diff <= 3, "byte {b:#04x}: nv_get_diffusion returned bogus {diff}");
        assert!(qd <= 4, "byte {b:#04x}: nv_get_quartz_date returned bogus {qd}");
        if (b & 0xE0) != 0 || ((b >> 2) & 7) > 4 {
            assert_eq!((diff, qd), (0, 0), "corrupt NV_EXTRA_FX {b:#04x} must sanitize both fields to 0");
        }
        cam.cpu_mut().call(sym_lv_cmcm, &[], &[], CALL_SP, MAX_STEPS).expect("lv_cmcm_hook");
        cam.cpu_mut().call(sym_lv_gamma, &[0, 0], &[], CALL_SP, MAX_STEPS).expect("lv_gamma_hook");
        let (iso, _) = cam
            .cpu_mut()
            .call(sym_bw_iso, &[1600], &[], CALL_SP, MAX_STEPS)
            .expect("autoiso_bw_max_hook");
        assert!(iso <= 6400, "byte {b:#04x}: autoiso_bw_max_hook returned bogus {iso}");
        cam.cpu_mut().call(sym_qs_idle, &[], &[], CALL_SP, MAX_STEPS).expect("qs_idle_poll");
        cam.cpu_mut().call(sym_grid_draw, &[0], &[], CALL_SP, MAX_STEPS).expect("grid_draw_hook");
        assert!(cam.cpu().last_error.is_none(), "byte {b:#04x}: CPU error {:?}", cam.cpu().last_error);
    }

    // 2. Cold-boot dirty-NOR + dirty-.bss stress on boundary & randomized corrupt flash patterns
    let mut rng = Rng::from_env(0x9A04_00FF);
    for pattern in [0x00u8, 0x01, 0x0B, 0x55, 0x7F, 0x80, 0xAA, 0xFE, 0xFF] {
        // corrupt custom slots in live RAM, flush to NOR, then cold-boot with dirty .bss & early LV gamma
        for off in 0x04u32..=0x13u32 {
            cam.cpu_mut().w8(nv + off, pattern);
        }
        cam.flush_nvram();
        let nor = cam.nor_bytes();

        let dirty_bss = pattern ^ (rng.u8() | 0x01);
        let mut cold = Camera::from_package_cold_boot_fill(&img.pkg, Some(&nor), Some(dirty_bss), true)
            .unwrap_or_else(|e| panic!("cold boot failed for NVRAM={pattern:#04x}, bss={dirty_bss:#04x}: {e}"));
        assert_eq!(cold.screen_id(), 0x15);
        cold.press(Key::Qs);
        assert_eq!(cold.screen_id(), 0x1A);
        cold.press(Key::Ok);
        assert_eq!(cold.screen_id(), 0x15);
        cold.press(Key::Menu);
        assert_eq!(cold.screen_id(), 0x1B);
        cold.press(Key::Menu);
        assert_eq!(cold.screen_id(), 0x15);
        assert!(
            cold.cpu().last_error.is_none(),
            "NVRAM={pattern:#04x} bss={dirty_bss:#04x}: CPU error {:?}",
            cold.cpu().last_error
        );
    }
}

#[test]
fn pbt_qs4_nor_corruption_and_cold_boot() {
    // NOR bank 0 offsets for struct cs at NOR_REC = 0x400:
    // magic("C4C5")@0x400, slot[2][0x8C]@0x404, fx_magic("FX04")@0x51C, fx[5][12]+fx_bak[12]@0x520,
    // qs_magic("QS04")@0x568, uint16_t qs[8]@0x56C..0x57C
    const NOR_CS_MAGIC: usize = 0x400;
    const NOR_FX_MAGIC: usize = 0x51C;
    const NOR_QS_MAGIC_V4: usize = 0x568;
    const NOR_QS_SLOTS_V4: usize = 0x56C;
    const NOR_QS_MAGIC_V5: usize = 0x570;
    const NOR_QS_SLOTS_V5: usize = 0x574;

    let img = built_dp2m();
    let va = |name: &str| img.syms.get(name).unwrap_or_else(|| panic!("missing {name}")).va();
    let sym_qs_ext_get = va("qs_ext_get") | 1;
    let sym_qs_slot_valid = va("qs_slot_valid") | 1;

    // Seed a valid NOR snapshot first
    let mut base = Camera::from_package(&img.pkg).expect("boot DP2M");
    base.press(Key::Qs);
    base.press(Key::Ok);
    base.flush_nvram();
    let base_nor = base.nor_bytes();

    // Capture valid defaults for all 8 extended QS slots (QS3 + QS4)
    let mut defs = [0u16; 8];
    for (i, slot) in defs.iter_mut().enumerate() {
        let (v, _) = base
            .cpu_mut()
            .call(sym_qs_ext_get, &[i as u32], &[], CALL_SP, MAX_STEPS)
            .expect("qs_ext_get");
        let (ok, _) = base
            .cpu_mut()
            .call(sym_qs_slot_valid, &[v], &[], CALL_SP, MAX_STEPS)
            .expect("qs_slot_valid");
        assert_ne!(ok, 0, "default QS3/QS4 slot {i} ({v:#x}) must be valid");
        *slot = v as u16;
    }

    let mut rng = Rng::from_env(0x0504_CAFE);
    for trial in 0..16usize {
        let mut nor = base_nor;
        // Test both FX05 (@0x570) on even trials and legacy FX04 (@0x568) migration on odd trials
        let legacy_v4 = (trial & 1) == 1;
        let (nor_qs_magic, nor_qs_slots) = if legacy_v4 {
            (NOR_QS_MAGIC_V4, NOR_QS_SLOTS_V4)
        } else {
            (NOR_QS_MAGIC_V5, NOR_QS_SLOTS_V5)
        };
        nor[NOR_CS_MAGIC..NOR_CS_MAGIC + 4].copy_from_slice(b"C4C5");
        nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4].copy_from_slice(if legacy_v4 { b"FX04" } else { b"FX05" });
        let bad_magic = trial < 2;
        if bad_magic {
            let fill = if trial == 0 { 0xFF } else { 0x00 };
            nor[nor_qs_magic..nor_qs_magic + 4].fill(fill);
        } else {
            nor[nor_qs_magic..nor_qs_magic + 4].copy_from_slice(b"QS04");
        }

        // mix valid custom overrides (swapped valid slot IDs) with random corrupt bytes in cs.qs[0..8]
        let mut preserved_valid = [None::<u16>; 8];
        for (i, slot) in preserved_valid.iter_mut().enumerate() {
            let off = nor_qs_slots + i * 2;
            if !bad_magic && rng.range(0, 2) == 0 {
                // keep a distinct valid slot ID from defs[(i + 1) % 8] to confirm per-slot preservation
                let valid_id = defs[(i + 1) % 8];
                nor[off..off + 2].copy_from_slice(&valid_id.to_be_bytes());
                *slot = Some(valid_id);
            } else {
                // inject random corrupt bytes (including 0x0000, 0xFFFF, random u16)
                let b0 = if trial == 2 { 0xFF } else if trial == 3 { 0x00 } else { rng.u8() };
                let b1 = if trial == 2 { 0xFF } else if trial == 3 { 0x00 } else { rng.u8() };
                nor[off] = b0;
                nor[off + 1] = b1;
            }
        }

        let dirty_bss = rng.u8();
        let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&nor), Some(dirty_bss), true)
            .unwrap_or_else(|e| panic!("QS04 corrupt trial {trial} (bss={dirty_bss:#04x}) cold boot failed: {e}"));
        assert_eq!(cam.screen_id(), 0x15);

        // every single QS3/QS4 slot must now sanitize to a valid menu ID, preserving valid custom edits
        for (i, expected) in preserved_valid.into_iter().enumerate() {
            let (v, _) = cam
                .cpu_mut()
                .call(sym_qs_ext_get, &[i as u32], &[], CALL_SP, MAX_STEPS)
                .expect("qs_ext_get after cold boot");
            let (ok, _) = cam
                .cpu_mut()
                .call(sym_qs_slot_valid, &[v], &[], CALL_SP, MAX_STEPS)
                .expect("qs_slot_valid after cold boot");
            assert_ne!(ok, 0, "trial {trial}: QS3/QS4 slot {i} sanitized to invalid id {v:#x}");
            if let Some(expected) = expected {
                assert_eq!(
                    v as u16, expected,
                    "trial {trial}: valid custom QS slot {i} was clobbered ({v:#x} != {expected:#x})"
                );
            }
        }

        // cycle all 4 QS banks (QS1 -> QS2 -> QS3 -> QS4) + D-pad + DialRight + idle restore + Ok
        cam.press(Key::Qs);
        assert_eq!(cam.screen_id(), 0x1A);
        for _ in 0..4 {
            cam.press(Key::Up);
            cam.press(Key::DialRight);
            cam.advance_ms(1_950);
            cam.press(Key::Qs);
            assert_eq!(cam.screen_id(), 0x1A);
        }
        cam.press(Key::Ok);
        assert_eq!(cam.screen_id(), 0x15);
        assert!(cam.cpu().last_error.is_none(), "trial {trial}: CPU error {:?}", cam.cpu().last_error);
    }
}
