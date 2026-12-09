//! property-based tests: stateful camera FSM with shrinking + exhaustive 0x00..0xFF NVRAM fuzzing

mod common;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use dp2m::pbt::{shrink_actions, Rng};
use dp2m_emu::image::{load_syms, Sym};
use dp2m_emu::sim::{Camera, Key};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 100_000_000;

struct BuiltImage {
    pkg: Vec<u8>,
    syms: BTreeMap<String, Sym>,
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

#[derive(Clone, Debug)]
enum FsmAction {
    SetColorMode(u8),        // 0..=48 (all 49 color modes)
    SetColorEffect(u8),      // 0..=10 (0, +1..+5, -1..-5)
    SetColorPaper(u8),       // 0..=10
    SetBwPaper(u8),          // 0..=10
    SetGrain(u8),            // 0..=4
    SetHalation(u8),         // 0..=4
    SetLensDist(bool),       // NV_EXIF_META bit 2 (0=Off, 1=On)
    SetShutterType(bool),    // NV_EXIF_META bit 3 (0=Mechanical, 1=Electronic Rolling)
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
    exif_meta: u8,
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
            exif_meta: 0,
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
    let nv_exif_meta = nv + 0x12;
    let nv_af_limit = nv + 0x85; // 0xA093_9709 on DP2M

    let va = |name: &str| -> Result<u32, String> {
        img.syms
            .get(name)
            .map(|s| s.va())
            .ok_or_else(|| format!("missing symbol {name}"))
    };
    let sym_lv_gamma = va("lv_gamma_hook")? | 1;
    let sym_lv_cmcm = va("lv_cmcm_hook")? | 1;
    let sym_qs_idle = va("qs_idle_poll")? | 1;
    let sym_set_dist = va("nv_set_lens_dist")? | 1;
    let sym_set_shut = va("nv_set_shutter_type")? | 1;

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
                let lv_args = [1, cam.color_mode()];
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &lv_args, &[], CALL_SP, MAX_STEPS)?;
                let _ = cam.cpu_mut().call(sym_lv_gamma, &[0, 0], &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetColorPaper(p) => {
                cam.cpu_mut().w8(nv_color_paper, p);
                model.color_paper = p;
                let lv_args = [1, cam.color_mode()];
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &lv_args, &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetBwPaper(p) => {
                cam.cpu_mut().w8(nv_bw_paper, p);
                model.bw_paper = p;
                let lv_args = [1, cam.color_mode()];
                let _ = cam.cpu_mut().call(sym_lv_cmcm, &lv_args, &[], CALL_SP, MAX_STEPS)?;
            }
            FsmAction::SetGrain(g) => {
                cam.cpu_mut().w8(nv_grain, g);
                model.grain = g;
            }
            FsmAction::SetHalation(h) => {
                cam.cpu_mut().w8(nv_halation, h);
                model.halation = h;
            }
            FsmAction::SetLensDist(on) => {
                let b = u32::from(on);
                let _ = cam.cpu_mut().call(sym_set_dist, &[b], &[], CALL_SP, MAX_STEPS)?;
                model.exif_meta = (model.exif_meta & !0x04) | ((b as u8) << 2);
            }
            FsmAction::SetShutterType(elec) => {
                let b = u32::from(elec);
                let _ = cam.cpu_mut().call(sym_set_shut, &[b], &[], CALL_SP, MAX_STEPS)?;
                model.exif_meta = (model.exif_meta & !0x08) | ((b as u8) << 3);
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
                model.exif_meta = cam.cpu().r8(nv_exif_meta);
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
                model.exif_meta = cam.cpu().r8(nv_exif_meta);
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
                let exp_bit6 = if (model.exif_meta & 0x04) != 0 { 0x40 } else { 0x00 };
                let got_c30 = cam.cpu().r8(0xA2B0_0100 + 0x30);
                if (got_c30 & 0xC0) != exp_bit6 {
                    return Err(format!(
                        "step {step_idx}: IPC cmd[0x30] top bits mismatch: exif_meta={:#04x}, got cmd[0x30]={got_c30:#04x}",
                        model.exif_meta
                    ));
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
                    exif_meta: cam.cpu().r8(nv_exif_meta),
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

    // 1. Deterministic full-coverage sweep of all 51 color modes (0..=50) + all 4 QS banks + cold reboot
    {
        let mut sweep: Vec<FsmAction> = (0u8..=50).map(FsmAction::SetColorMode).collect();
        for hops in 0u8..4 {
            sweep.push(FsmAction::QsAutoHideAndRestore(hops));
        }
        sweep.push(FsmAction::SetLensDist(true));
        sweep.push(FsmAction::SetShutterType(true));
        sweep.push(FsmAction::FlushAndColdReboot(0xFF));
        sweep.push(FsmAction::CaptureAndPlayback);
        sweep.push(FsmAction::SetLensDist(false));
        sweep.push(FsmAction::SetShutterType(false));
        sweep.push(FsmAction::CaptureAndPlayback);
        if let Err(e) = run_fsm_sequence(img, &sweep) {
            panic!("51-color-mode sweep failed: {e}");
        }
    }

    // 2. Randomized stateful PBT sequences with automatic counterexample shrinking
    let cases = 14usize;
    for case in 0..cases {
        let len = rng.range_incl(7, 13) as usize;
        let mut seq = Vec::with_capacity(len);
        let mut had_reboot = false;
        let mut had_capture = false;
        for _ in 0..len {
            let pick = rng.range_incl(0, 12);
            let act = match pick {
                0 => FsmAction::SetColorMode(rng.range_incl(0, 50) as u8),
                1 => FsmAction::SetColorEffect(rng.range_incl(0, 10) as u8),
                2 => FsmAction::SetColorPaper(rng.range_incl(0, 10) as u8),
                3 => FsmAction::SetBwPaper(rng.range_incl(0, 10) as u8),
                4 => FsmAction::SetGrain(rng.range_incl(0, 4) as u8),
                5 => FsmAction::SetHalation(rng.range_incl(0, 4) as u8),
                6 => FsmAction::SetLensDist(rng.bool()),
                7 => FsmAction::SetShutterType(rng.bool()),
                8 => FsmAction::SetAfLimit(rng.bool()),
                9 => FsmAction::StepExpoMode(rng.range_incl(1, 5) as u8),
                10 => FsmAction::QsAutoHideAndRestore(rng.range_incl(0, 3) as u8),
                11 => {
                    had_capture = true;
                    FsmAction::CaptureAndPlayback
                }
                _ => {
                    had_reboot = true;
                    FsmAction::FlushAndColdReboot(rng.next_u8())
                }
            };
            seq.push(act);
        }
        if !had_reboot {
            seq.push(FsmAction::FlushAndColdReboot(rng.next_u8()));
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
    let sym_qs_idle = va("qs_idle_poll") | 1;
    let sym_grid_draw = va("grid_draw_hook") | 1;
    let sym_get_diff = va("nv_get_diffusion") | 1;
    let sym_get_qd = va("nv_get_quartz_date") | 1;
    let sym_get_vig = va("nv_get_vignette") | 1;
    let sym_get_exif = va("nv_get_exif_meta") | 1;
    let sym_get_nr = va("nv_get_long_exp_nr") | 1;
    let sym_get_dist = va("nv_get_lens_dist") | 1;
    let sym_get_shut = va("nv_get_shutter_type") | 1;
    let sym_get_snap = va("nv_get_snap_focus") | 1;
    let sym_shutter_hook = va("shutter_mode_hook") | 1;
    let flash_va = cam.model().stock().flash_state;

    // 1. Exhaustively fuzz all 256 byte values (0x00..=0xFF) across every custom NVRAM slot (+0x04..=+0x13)
    for b in 0x00u8..=0xFFu8 {
        for off in 0x04u32..=0x13u32 {
            cam.cpu_mut().w8(nv + off, b);
        }
        let (diff, _) = cam.cpu_mut().call(sym_get_diff, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_diffusion");
        let (qd, _) = cam.cpu_mut().call(sym_get_qd, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_quartz_date");
        let (vig, _) = cam.cpu_mut().call(sym_get_vig, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_vignette");
        let (exif, _) = cam.cpu_mut().call(sym_get_exif, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_exif_meta");
        let (nr, _) = cam.cpu_mut().call(sym_get_nr, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_long_exp_nr");
        let (dist, _) = cam.cpu_mut().call(sym_get_dist, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_lens_dist");
        let (shut, _) = cam.cpu_mut().call(sym_get_shut, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_shutter_type");
        let (snap, _) = cam.cpu_mut().call(sym_get_snap, &[], &[], CALL_SP, MAX_STEPS).expect("nv_get_snap_focus");
        assert!(diff <= 3, "byte {b:#04x}: nv_get_diffusion returned bogus {diff}");
        assert!(qd <= 4, "byte {b:#04x}: nv_get_quartz_date returned bogus {qd}");
        assert!(vig <= 3, "byte {b:#04x}: nv_get_vignette returned bogus {vig}");
        assert!(
            exif <= 1 && nr <= 1 && dist <= 1 && shut <= 1 && snap <= 8,
            "byte {b:#04x}: exif/nr/dist/shut/snap returned bogus ({exif},{nr},{dist},{shut},{snap})"
        );
        if b > 0x73 || ((b >> 2) & 7) > 4 || ((b >> 5) & 7) > 3 {
            assert_eq!((diff, qd, vig), (0, 0, 0), "corrupt NV_EXTRA_FX {b:#04x} must sanitize all 3 fields to 0");
        }
        if b > 0x8F {
            assert_eq!(
                (exif, nr, dist, shut, snap),
                (0, 0, 0, 0, 0),
                "corrupt NV_EXIF_META {b:#04x} must sanitize all 5 fields to 0"
            );
        } else {
            assert_eq!(
                (exif, nr, dist, shut, snap),
                (
                    u32::from(b & 1),
                    u32::from((b >> 1) & 1),
                    u32::from((b >> 2) & 1),
                    u32::from((b >> 3) & 1),
                    u32::from(b >> 4),
                ),
                "valid NV_EXIF_META {b:#04x} bit unpack mismatch"
            );
        }
        // Exhaustively verify shutter_mode_hook with flash off (1) and flash ready (3)
        cam.cpu_mut().w8(nv + 0x411, 0);
        cam.cpu_mut().w8(flash_va, 1);
        let (sm_off, _) = cam.cpu_mut().call(sym_shutter_hook, &[], &[], CALL_SP, MAX_STEPS).expect("shutter_mode_hook flash off");
        let exp_sm = if b <= 0x8F && (b & 0x08) != 0 { 3 } else { 0 };
        assert_eq!(sm_off, exp_sm, "byte {b:#04x}: shutter_mode_hook flash-off mismatch");
        cam.cpu_mut().w8(flash_va, 3);
        let (sm_on, _) = cam.cpu_mut().call(sym_shutter_hook, &[], &[], CALL_SP, MAX_STEPS).expect("shutter_mode_hook flash on");
        assert_eq!(sm_on, 0, "byte {b:#04x}: shutter_mode_hook flash-ready must fall back to stock 0");
        cam.cpu_mut().w8(flash_va, 1);
        cam.cpu_mut().call(sym_lv_cmcm, &[], &[], CALL_SP, MAX_STEPS).expect("lv_cmcm_hook");
        cam.cpu_mut().call(sym_lv_gamma, &[0, 0], &[], CALL_SP, MAX_STEPS).expect("lv_gamma_hook");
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

        let dirty_bss = pattern ^ (rng.next_u8() | 0x01);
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
    // magic("C4C5")@0x400, slot[2][0x8C]@0x404, fx_magic@0x51C,
    // FX04: qs@0x568, FX05: qs@0x570, FX06: qs@0x574, FX07: qs@0x580 (uint16_t qs[8]@+4)
    const NOR_CS_MAGIC: usize = 0x400;
    const NOR_FX_MAGIC: usize = 0x51C;
    const NOR_QS_MAGIC_V4: usize = 0x568;
    const NOR_QS_SLOTS_V4: usize = 0x56C;
    const NOR_QS_MAGIC_V5: usize = 0x570;
    const NOR_QS_SLOTS_V5: usize = 0x574;
    const NOR_QS_MAGIC_V6: usize = 0x574;
    const NOR_QS_SLOTS_V6: usize = 0x578;
    const NOR_QS_MAGIC_V7: usize = 0x580;
    const NOR_QS_SLOTS_V7: usize = 0x584;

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

    // verify Quartz Date (0x32E) and Shutter Mode (0x33F) QS copy IDs are valid Custom QS entries
    for id in [0x32Eu32, 0x33Fu32] {
        let (ok, _) = base
            .cpu_mut()
            .call(sym_qs_slot_valid, &[id], &[], CALL_SP, MAX_STEPS)
            .expect("qs_slot_valid new QS entry");
        assert_ne!(ok, 0, "Custom QS entry {id:#x} must be accepted by qs_slot_valid");
    }

    let mut rng = Rng::from_env(0x0504_CAFE);
    for trial in 0..16usize {
        let mut nor = base_nor;
        // Test FX07 (@0x580), legacy FX06 (@0x574), FX05 (@0x570), and FX04 (@0x568) migration across trials
        let (magic, nor_qs_magic, nor_qs_slots) = match trial % 4 {
            0 => (b"FX07", NOR_QS_MAGIC_V7, NOR_QS_SLOTS_V7),
            1 => (b"FX06", NOR_QS_MAGIC_V6, NOR_QS_SLOTS_V6),
            2 => (b"FX05", NOR_QS_MAGIC_V5, NOR_QS_SLOTS_V5),
            _ => (b"FX04", NOR_QS_MAGIC_V4, NOR_QS_SLOTS_V4),
        };
        nor[NOR_CS_MAGIC..NOR_CS_MAGIC + 4].copy_from_slice(b"C4C5");
        nor[NOR_FX_MAGIC..NOR_FX_MAGIC + 4].copy_from_slice(magic);
        let bad_magic = trial < 2;
        if bad_magic {
            let fill = if trial == 0 { 0xFF } else { 0x00 };
            nor[nor_qs_magic..nor_qs_magic + 4].fill(fill);
        } else {
            nor[nor_qs_magic..nor_qs_magic + 4].copy_from_slice(b"QS04");
        }

        // mix valid custom overrides (including Distortion Correction 0x33E & Shutter Mode 0x33F) with random corrupt bytes in cs.qs[0..8]
        let mut preserved_valid = [None::<u16>; 8];
        for (i, slot) in preserved_valid.iter_mut().enumerate() {
            let off = nor_qs_slots + i * 2;
            if !bad_magic && rng.range_incl(0, 2) == 0 {
                let valid_id = match i {
                    0 => 0x032Eu16, // Quartz Date QS copy
                    1 => 0x033Fu16, // Shutter Mode QS copy
                    _ => defs[(i + 1) % 8],
                };
                nor[off..off + 2].copy_from_slice(&valid_id.to_be_bytes());
                *slot = Some(valid_id);
            } else {
                // inject random corrupt bytes (including 0x0000, 0xFFFF, random u16)
                let b0 = if trial == 2 { 0xFF } else if trial == 3 { 0x00 } else { rng.next_u8() };
                let b1 = if trial == 2 { 0xFF } else if trial == 3 { 0x00 } else { rng.next_u8() };
                nor[off] = b0;
                nor[off + 1] = b1;
            }
        }

        let dirty_bss = rng.next_u8();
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

#[test]
fn silent_electronic_shutter_state_machine() {
    use std::cell::Cell;
    use std::rc::Rc;
    use dp2m_emu::arm9::HookAction;

    let img = built_dp2m();
    let mut cam = Camera::from_package(&img.pkg).expect("boot DP2M");
    let nv = cam.model().stock().nv_block;
    let flash_va = cam.model().stock().flash_state;
    let va = |name: &str| img.syms.get(name).unwrap_or_else(|| panic!("missing {name}")).va();
    let sym_mode = va("shutter_mode_hook") | 1;
    let sym_roll_close = va("roll_close_hook") | 1;
    let sym_dark_pre = va("dark_pre_close_hook") | 1;
    let sym_shut_rst = va("shutter_boot_reset") | 1;

    // Intercept stock_shutter_close (0xA001_AC3A) & stock_cap_busy_set (0xA003_8DB4)
    let close_calls = Rc::new(Cell::new(0u32));
    let close_arg = Rc::new(Cell::new(0xFFFFu32));
    let busy_calls = Rc::new(Cell::new(0u32));
    {
        let cc = Rc::clone(&close_calls);
        let ca = Rc::clone(&close_arg);
        cam.cpu_mut().add_hook(0xA001_AC3A, move |cpu| {
            cc.set(cc.get() + 1);
            ca.set(cpu.r[0]);
            HookAction::Return(Some(0))
        });
    }
    {
        let bc = Rc::clone(&busy_calls);
        cam.cpu_mut().add_hook(0xA003_8DB4, move |_| {
            bc.set(bc.get() + 1);
            HookAction::Return(None)
        });
    }

    // 1. Electronic + Flash Off, NO dark frame -> roll_close_hook MUST skip stock_shutter_close (+0 count, silent!)
    cam.cpu_mut().w8(nv + 0x12, 0x08); // NV_EXIF_META bit 3 = Electronic
    cam.cpu_mut().w8(nv + 0x411, 0);
    cam.cpu_mut().w8(flash_va, 1);     // flash off
    let (sm, _) = cam.cpu_mut().call(sym_mode, &[], &[], CALL_SP, MAX_STEPS).expect("shutter_mode_hook");
    assert_eq!(sm, 3, "Electronic + flash off must request RollingShutter (3)");
    let (rc, _) = cam.cpu_mut().call(sym_roll_close, &[1], &[], CALL_SP, MAX_STEPS).expect("roll_close_hook");
    assert_eq!(rc, 0);
    assert_eq!(close_calls.get(), 0, "Electronic mode must skip RollingShutter post-readout leaf close");

    // 2. If dark frame DOES follow that Electronic shot -> dark_pre_close_hook MUST close leaf shutter ONCE
    cam.cpu_mut().call(sym_dark_pre, &[1], &[], CALL_SP, MAX_STEPS).expect("dark_pre_close_hook #1");
    assert_eq!(close_calls.get(), 1, "dark_pre_close_hook must close leaf shutter before dark exposure");
    assert_eq!(close_arg.get(), 1, "dark_pre_close_hook must pass wait_flag=1");
    assert_eq!(busy_calls.get(), 1, "dark_pre_close_hook must forward to stock_cap_busy_set");
    // Second call without another skipped close MUST NOT double-close
    cam.cpu_mut().call(sym_dark_pre, &[1], &[], CALL_SP, MAX_STEPS).expect("dark_pre_close_hook #2");
    assert_eq!(close_calls.get(), 1, "dark_pre_close_hook must clear roll_open_magic and never double-close");
    assert_eq!(busy_calls.get(), 2);

    // 3. Electronic shot (no dark frame) followed by Mechanical shot (with dark frame) -> shutter_mode_hook clears flag
    cam.cpu_mut().call(sym_mode, &[], &[], CALL_SP, MAX_STEPS).expect("elec mode");
    cam.cpu_mut().call(sym_roll_close, &[1], &[], CALL_SP, MAX_STEPS).expect("elec skip close");
    assert_eq!(close_calls.get(), 1);
    cam.cpu_mut().w8(nv + 0x12, 0x00); // switch to Mechanical
    let (sm_m, _) = cam.cpu_mut().call(sym_mode, &[], &[], CALL_SP, MAX_STEPS).expect("mech mode");
    assert_eq!(sm_m, 0);
    cam.cpu_mut().call(sym_dark_pre, &[1], &[], CALL_SP, MAX_STEPS).expect("mech dark");
    assert_eq!(close_calls.get(), 1, "Mechanical dark frame must not double-close after prior Electronic shot");

    // 4. Mechanical mode calling roll_close_hook directly (e.g. stock rolling debug) MUST call stock_shutter_close
    cam.cpu_mut().call(sym_roll_close, &[1], &[], CALL_SP, MAX_STEPS).expect("mech roll_close");
    assert_eq!(close_calls.get(), 2, "Mechanical mode must forward roll_close_hook to stock_shutter_close");

    // 5. Electronic + Flash Ready -> falls back to mechanical AND forwards roll_close_hook cleanly
    cam.cpu_mut().w8(nv + 0x12, 0x08);
    cam.cpu_mut().w8(flash_va, 3);
    let (sm_f, _) = cam.cpu_mut().call(sym_mode, &[], &[], CALL_SP, MAX_STEPS).expect("flash fallback mode");
    assert_eq!(sm_f, 0, "Flash ready must fall back to mechanical");
    cam.cpu_mut().call(sym_roll_close, &[1], &[], CALL_SP, MAX_STEPS).expect("flash fallback roll_close");
    assert_eq!(close_calls.get(), 3, "Flash fallback must call stock_shutter_close");

    // 6. Boot reset (shutter_boot_reset) clears roll_open_magic even if dirty
    cam.cpu_mut().w8(flash_va, 1);
    cam.cpu_mut().call(sym_roll_close, &[1], &[], CALL_SP, MAX_STEPS).expect("set roll_open_magic");
    cam.cpu_mut().call(sym_shut_rst, &[], &[], CALL_SP, MAX_STEPS).expect("shutter_boot_reset clears flag");
    cam.cpu_mut().call(sym_dark_pre, &[1], &[], CALL_SP, MAX_STEPS).expect("dark after shutter_boot_reset");
    assert_eq!(close_calls.get(), 3, "shutter_boot_reset must clear roll_open_magic");
    assert!(cam.cpu().last_error.is_none(), "CPU error: {:?}", cam.cpu().last_error);
}

#[test]
fn fw_updater_screen_3b_confirm_event_contract() {
    use std::cell::Cell;
    use std::rc::Rc;
    use dp2m_emu::arm9::HookAction;
    const SCREEN_3B_HANDLER: u32 = 0xA005_FE7B; // screen 59 (0x3B) Thumb entry
    const UPD_STATE: u32 = 0xA07F_27EA;         // +0x0 u8 fw_kind, +0x6 u16 can_update, +0x8 u16 updating
    const PREFLIGHT_FN: u32 = 0xA005_FD1D;
    const CABLE_FLAGS_RAM: u32 = 0xA07F_AA28;
    const NV_ZEBRALVL_VA: u32 = 0xA093_9692;

    // verify dp2m cam flash --confirm contract against real DP2M stock screen 0x3B ROM handler
    // posting event (4, 0x12) must enforce stock can_update == 1 before launching start_fw_update(3).
    let img = built_dp2m();
    let mut cam = Camera::from_package(&img.pkg).expect("boot DP2M");

    let back_calls = Rc::new(Cell::new(0u32));
    let start_arg = Rc::new(Cell::new(0xFFFFu32));
    let start_calls = Rc::new(Cell::new(0u32));
    let flg_args = Rc::new(Cell::new((0u32, 0u32)));
    let wait_hit = Rc::new(Cell::new(false));

    // Stub peripheral/redraw/timer side effects and observe control-flow targets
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
            HookAction::Jump(0xA005_FE78 | 1) // exit infinite dly_tsk(100) wait loop via function epilogue
        });
    }

    // 1. can_update == 0: event (4, 0x12) MUST refuse flash and pop back via screen_back()
    cam.cpu_mut().w8(UPD_STATE, 1);     // fw_kind = 1 (DP2MVxxx.bin)
    cam.cpu_mut().w16(UPD_STATE + 6, 0); // can_update = 0
    cam.cpu_mut().w16(UPD_STATE + 8, 0); // updating = 0
    cam.cpu_mut().call(SCREEN_3B_HANDLER, &[4, 0x12], &[], CALL_SP, MAX_STEPS).expect("0x3B refuse");
    assert_eq!(back_calls.get(), 1, "can_update=0 must exit screen 0x3B via screen_back()");
    assert_eq!(start_calls.get(), 0, "can_update=0 must never call start_fw_update()");
    assert_eq!(cam.cpu().r16(UPD_STATE + 8), 0, "can_update=0 must leave updating_flag == 0");

    // 2. can_update == 1, fw_kind == 1 (package): event (4, 0x12) MUST start package updater mode 3
    cam.cpu_mut().w8(UPD_STATE, 1);     // fw_kind = 1 (DP2MVxxx.bin)
    cam.cpu_mut().w16(UPD_STATE + 6, 1); // can_update = 1
    cam.cpu_mut().w16(UPD_STATE + 8, 0); // updating = 0
    cam.cpu_mut().call(SCREEN_3B_HANDLER, &[4, 0x12], &[], CALL_SP, MAX_STEPS).expect("0x3B confirm");
    assert_eq!(back_calls.get(), 1, "can_update=1 must stay on screen 0x3B (no screen_back)");
    assert_eq!(cam.cpu().r16(UPD_STATE + 8), 1, "can_update=1 must set updating_flag == 1");
    assert_eq!(start_calls.get(), 1, "can_update=1 must call start_fw_update once");
    assert_eq!(start_arg.get(), 3, "DP2MVxxx.bin (fw_kind=1) must pass updater mode 3");
    assert_eq!(flg_args.get(), (2, 4), "can_update=1 must trigger updater task via set_flg(2, 4)");
    assert!(wait_hit.get(), "can_update=1 must enter updater wait loop");

    // 3. Real stock pre-flight routine (0xA005_FD1D) with fw_upd_cable_flags_hook:
    //    MSC mode (usb_mode=0) MUST refuse when USB cable bit 31 is set (err 0x08 "Connecting cable.");
    //    PTP/EOS mode (usb_mode=1/2) MUST clear only bit 31 (allowing can_update=1) while still
    //    rejecting AV (bit 26 -> err 0x10) and Remote (bit 27 -> err 0x20) cables.
    cam.cpu_mut().add_hook(0xA016_809A, |_| HookAction::Return(Some(2))); // SD card mounted
    cam.cpu_mut().add_hook(0xA005_FB04, |_| HookAction::Return(Some(1))); // fw_kind = 1 (DP2MVxxx.bin)
    cam.cpu_mut().add_hook(0xA004_0CC0, |_| HookAction::Return(Some(1))); // battery present
    cam.cpu_mut().add_hook(0xA016_80B2, |_| HookAction::Return(Some(4))); // battery level >= 4
    cam.cpu_mut().add_hook(0xA004_03E0, |_| HookAction::Return(Some(0))); // no external flash

    // MSC (usb_mode=0) + USB cable connected (0xC000_0000): must refuse with err 0x08
    cam.cpu_mut().w8(NV_ZEBRALVL_VA, 0x00); // usb_mode = 0 (MSC)
    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0xC000_0000);
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight MSC+USB");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "MSC mode must still block USB cable during update");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x08, "MSC + USB cable must report err 0x08");

    // PTP (usb_mode=1) & EOS (usb_mode=2) + USB cable connected: must allow can_update=1
    for (mode, nv_byte) in [(1u8, 0x40u8), (2u8, 0x80u8)] {
        cam.cpu_mut().w8(NV_ZEBRALVL_VA, nv_byte);
        cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0xC000_0000);
        cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight PTP/EOS+USB");
        assert_eq!(cam.cpu().r16(UPD_STATE + 6), 1, "usb_mode={mode} must allow USB cable during update");
        assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0, "usb_mode={mode} must clear error code");
    }

    // EOS (usb_mode=2) + AV cable (bit 26 = 0x0400_0000): MUST still refuse with err 0x10
    cam.cpu_mut().w8(NV_ZEBRALVL_VA, 0x80);
    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0x8400_0000);
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight EOS+AV");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "EOS mode must still block AV cable (bit 26)");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x10, "AV cable must report err 0x10");

    // EOS (usb_mode=2) + Remote cable (bit 27 = 0x0800_0000): MUST still refuse with err 0x20
    cam.cpu_mut().w32(CABLE_FLAGS_RAM, 0x8800_0000);
    cam.cpu_mut().call(PREFLIGHT_FN, &[], &[], CALL_SP, MAX_STEPS).expect("preflight EOS+Remote");
    assert_eq!(cam.cpu().r16(UPD_STATE + 6), 0, "EOS mode must still block Remote cable (bit 27)");
    assert_eq!(cam.cpu().r16(UPD_STATE + 0x14), 0x20, "Remote cable must report err 0x20");

    assert!(cam.cpu().last_error.is_none(), "CPU error: {:?}", cam.cpu().last_error);
}

#[test]
fn pbt_iq_fx07_gl01_migration_and_torn_nor() {
    let img = built_dp2m();
    let va = |name: &str| img.syms.get(name).unwrap_or_else(|| panic!("missing {name}")).va();
    let call = |cam: &mut Camera, addr: u32, args: &[u32]| -> u32 {
        cam.cpu_mut().call(addr, args, &[], CALL_SP, MAX_STEPS).expect("payload call").0
    };

    let mut base = Camera::from_package(&img.pkg).expect("boot DP2M");
    call(&mut base, va("iq_set_chroma_nr") | 1, &[1]);
    call(&mut base, va("iq_set_luma_nr") | 1, &[2]);
    call(&mut base, va("iq_set_sharp_mode") | 1, &[1]);
    assert_eq!(call(&mut base, va("iq_pipe_word") | 1, &[]), 0x19, "iq_pipe_word must expose only the six per-slot shooting bits");

    // legacy fx06/iq01 migration preserves global ael/cm records and remaps iq into fx07/gl01
    base.flush_nvram();
    let mut nor = base.nor_bytes();
    nor[0x51C..0x520].copy_from_slice(b"FX06");
    nor[0x574..0x578].copy_from_slice(b"QS04");
    let old_qs = nor[0x584..0x594].to_vec();
    nor[0x578..0x588].copy_from_slice(&old_qs);
    nor[0x588..0x58C].copy_from_slice(b"IQ01");
    let old_iq = (1u32 << 31) | (9 << 24) | (1 << 23) | (1 << 21) | (2 << 19) | (4 << 16) | (2 << 14) | (3 << 12) | (1 << 11) | (3 << 6) | 0x15;
    nor[0x58C..0x590].copy_from_slice(&old_iq.to_be_bytes());
    nor[0x590..0x594].copy_from_slice(b"AE01");
    nor[0x594..0x596].copy_from_slice(&0x013Fu16.to_be_bytes());
    nor[0x596..0x598].copy_from_slice(&0x0001u16.to_be_bytes());
    nor[0x598..0x59C].copy_from_slice(b"CM01");
    nor[0x59C..0x5A0].copy_from_slice(&0x1357_9BDFu32.to_be_bytes());
    nor[0x5A0..0x5A4].copy_from_slice(&0x2468_ACE0u32.to_be_bytes());
    nor[0x20 + 0x12] |= 0x04; // legacy fx06 live P/A/S/M inverted distortion bit must reset to default off
    for i in 0..6usize {
        nor[0x520 + i * 14 + 11] |= 0x04; // legacy fx06 custom-slot inverted distortion bit must reset to default off
    }

    let mut cam = Camera::from_package_cold_boot_fill(&img.pkg, Some(&nor), Some(0xA5), true).expect("fx06 -> fx07/gl01 migration");
    let nv_exif_meta = cam.cpu().r8(cam.model().stock().nv_block + 0x12);
    assert_eq!(nv_exif_meta & 0x04, 0, "live dst[0x12] distortion bit must reset to default off on fx06 -> fx07 migration");
    assert_eq!(call(&mut cam, va("iq_pipe_word") | 1, &[]), old_iq & 0x3F);
    assert_eq!(call(&mut cam, va("iq_get_dr_mode") | 1, &[]), 2);
    assert_eq!(call(&mut cam, va("iq_get_auto_horizon") | 1, &[]), 1);
    assert_eq!(call(&mut cam, va("iq_get_hl_protect") | 1, &[]), 1);
    assert_eq!(call(&mut cam, va("iq_get_long_exp") | 1, &[]), 9);
    assert_eq!(call(&mut cam, va("iq_get_night_lv") | 1, &[]), 3);
    assert_eq!(call(&mut cam, va("iq_get_fbrk_step") | 1, &[]), 2);
    assert_eq!(call(&mut cam, va("iq_get_fbrk_count") | 1, &[]), 4);
    assert_eq!(call(&mut cam, va("iq_get_fbrk_dir") | 1, &[]), 2);
    assert_eq!(call(&mut cam, va("iq_get_pocket_lock") | 1, &[]), 1);
    assert_eq!(call(&mut cam, va("nv_get_lens_dist") | 1, &[]), 0, "legacy inverted distortion bit must reset to default off");
    assert_eq!(call(&mut cam, va("ael_get_tap") | 1, &[]), 0x013F);
    assert_eq!(call(&mut cam, va("ael_get_hold") | 1, &[]), 0x0001);
    call(&mut cam, va("cm_mask_get") | 1, &[0xA2B0_0200, 0xA2B0_0204]);
    assert_eq!(cam.cpu().r32(0xA2B0_0200), 0x1357_9BDF);
    assert_eq!(cam.cpu().r32(0xA2B0_0204), 0x2468_ACE0);

    // out-of-range setters clamp independently instead of poisoning the per-slot iq word
    call(&mut cam, va("iq_set_dr_mode") | 1, &[6]); // 3/4/5 are DR100+/DR200+/DR400+
    call(&mut cam, va("iq_set_long_exp") | 1, &[15]);
    call(&mut cam, va("iq_set_fbrk_count") | 1, &[7]);
    call(&mut cam, va("iq_set_fbrk_dir") | 1, &[3]);
    assert_eq!(call(&mut cam, va("iq_get_dr_mode") | 1, &[]), 0);
    assert_eq!(call(&mut cam, va("iq_get_long_exp") | 1, &[]), 0);
    assert_eq!(call(&mut cam, va("iq_get_fbrk_count") | 1, &[]), 0);
    assert_eq!(call(&mut cam, va("iq_get_fbrk_dir") | 1, &[]), 0);

    // torn magics and arbitrary iq bytes always sanitize to bounded defaults without a boot fault
    for trial in 0..8usize {
        let mut torn = nor;
        match trial {
            0 => torn[0x400..0x404].fill(0xFF),
            1 => torn[0x51C..0x520].fill(0xFF),
            2 => torn[0x580..0x584].fill(0xFF),
            3 => torn[0x594..0x598].fill(0xFF),
            4 => torn[0x59C..0x5A0].fill(0xFF),
            5 => torn[0x5A2..0x5A6].fill(0xFF),
            6 => {
                torn[0x598..0x59C].fill(0xFF);
                torn[0x59A..0x59C].fill(0xFF);
            }
            _ => {}
        }
        let mut c = Camera::from_package_cold_boot_fill(&img.pkg, Some(&torn), Some(0xA5), true)
            .unwrap_or_else(|e| panic!("torn NOR trial {trial} failed to boot: {e}"));
        assert_eq!(c.screen_id(), 0x15, "torn NOR trial {trial} did not reach LV");
        assert!(call(&mut c, va("iq_pipe_word") | 1, &[]) & !0x3F == 0, "trial {trial}: iq_pipe_word leaked non-shooting bits");
        assert!(call(&mut c, va("iq_get_dr_mode") | 1, &[]) <= 5, "trial {trial}: invalid dr");
        assert!(call(&mut c, va("iq_get_long_exp") | 1, &[]) <= 9, "trial {trial}: invalid long_exp");
        assert!(call(&mut c, va("iq_get_fbrk_count") | 1, &[]) <= 4, "trial {trial}: invalid fbrk count");
        assert!(call(&mut c, va("iq_get_fbrk_dir") | 1, &[]) <= 2, "trial {trial}: invalid fbrk dir");
        assert!(call(&mut c, va("iq_get_pocket_lock") | 1, &[]) <= 1, "trial {trial}: invalid pocket lock");
        assert!(call(&mut c, va("cm_row_enabled") | 1, &[63]) == 0, "trial {trial}: out-of-range color-mode row accepted");
        assert!(c.cpu().last_error.is_none(), "trial {trial}: CPU error {:?}", c.cpu().last_error);
    }

    // DR01 at NOR 0x5D4: junk DR+ params sanitize to drp[0] [6:0], a torn magic resets them to Auto / Moderate / 0 EV
    base.flush_nvram();
    let mut cur = base.nor_bytes();
    assert_eq!(&cur[0x5D4..0x5D8], b"DR01", "DR01 record follows FV01");
    cur[0x5D8..0x5DC].copy_from_slice(&[0xFF, 0xAA, 0x55, 0xFF]);
    let mut c = Camera::from_package_cold_boot_fill(&img.pkg, Some(&cur), Some(0xA5), true).expect("DR01 junk boot");
    assert_eq!(call(&mut c, va("iq_dr_params") | 1, &[]), 0x7F);
    assert_eq!(call(&mut c, va("iq_get_dr_shape") | 1, &[]), 3);
    cur[0x5D4..0x5D8].fill(0xFF);
    let mut c = Camera::from_package_cold_boot_fill(&img.pkg, Some(&cur), Some(0xA5), true).expect("DR01 torn boot");
    assert_eq!(call(&mut c, va("iq_dr_params") | 1, &[]), 0);
    assert!(c.cpu().last_error.is_none(), "DR01 torn: CPU error {:?}", c.cpu().last_error);
}
