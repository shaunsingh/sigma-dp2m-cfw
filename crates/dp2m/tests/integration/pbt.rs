//! stateful camera FSM property-based test w/ shrinking & C1..F2 NOR round-trip

use dp2m_emu::sim::{Camera, Key};
use dp2m_emu::stock::{CS_CRC_OFF, CS_MAGIC, cs_crc32};
use rand::Rng;

use super::common::{self, BuiltModel, built_dp2m};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 100_000_000;

/// greedy delta-debugging minimizer for failing action sequences
fn minimize_actions<T: Clone>(actions: &[T], mut fails: impl FnMut(&[T]) -> bool) -> Vec<T> {
    let mut cur = actions.to_vec();
    let mut chunk = cur.len() / 2;
    while chunk > 0 {
        let mut i = 0;
        let mut removed = false;
        while i + chunk <= cur.len() && cur.len() > chunk {
            let mut cand = Vec::with_capacity(cur.len() - chunk);
            cand.extend_from_slice(&cur[..i]);
            cand.extend_from_slice(&cur[i + chunk..]);
            if !cand.is_empty() && fails(&cand) {
                cur = cand;
                removed = true;
            } else {
                i += chunk;
            }
        }
        if !removed {
            chunk /= 2;
        }
    }
    cur
}

#[derive(Clone, Debug)]
enum FsmAction {
    SetColorMode(u8),
    SetColorEffect(u8),
    SetColorPaper(u8),
    SetBwPaper(u8),
    SetGrain(u8),
    SetHalation(u8),
    SetLensDist(bool),
    SetShutterType(bool),
    SetAfLimit(bool),
    StepExpoMode(u8),
    QsAutoHideAndRestore(u8),
    CaptureAndPlayback,
    FlushAndColdReboot(u8),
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
            cm: 3,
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

fn run_fsm_sequence(img: &BuiltModel, actions: &[FsmAction]) -> Result<(), String> {
    let mut cam = Camera::from_package(&img.pkg)?;
    let nv = cam.model().stock().nv_block;
    let nv_color_paper = nv + 0x04;
    let nv_grain = nv + 0x09;
    let nv_halation = nv + 0x0A;
    let nv_bw_paper = nv + 0x0B;
    let nv_cm_effect = nv + 0x10;
    let nv_exif_meta = nv + 0x12;
    let nv_af_limit = nv + 0x85;

    let va = |name: &str| -> Result<u32, String> {
        img.build
            .syms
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
                    cam.press(Key::Qs);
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
                if cam.early_boot_mcas_calls() != 0 {
                    return Err(format!("step {step_idx}: early-boot MCAS called {} times", cam.early_boot_mcas_calls()));
                }
                if cam.screen_id() != 0x15 {
                    return Err(format!(
                        "step {step_idx}: cold reboot (fill={dirty_fill:#04x}) did not land on LV (screen {:#x})",
                        cam.screen_id()
                    ));
                }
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
    let mut rng = common::seeded_rng(0xF541_0001);

    let max_cm = {
        let cam = Camera::from_package(&img.pkg).expect("boot DP2M");
        let va = img.build.sym("dp2m_film_count");
        9 + cam.cpu().r32_be(va) as u8 - 1
    };

    // 1. deterministic full-coverage sweep of all catalog color modes + QS banks + cold reboot
    {
        let mut sweep: Vec<FsmAction> = (0u8..=max_cm).map(FsmAction::SetColorMode).collect();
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
            panic!("full color-mode sweep (0..={max_cm}) failed: {e}");
        }
    }

    // 2. C1..F2 Focusing + FX + CRC-32 NOR cold-boot round-trip
    {
        let sym = |name: &str| img.build.sym(name) | 1;
        let switch_expo = |cam: &mut Camera, target: u32| {
            for _ in 0..14 {
                if cam.expo_mode() == target {
                    return;
                }
                cam.press(Key::Mode);
                cam.press(Key::DialRight);
                cam.press(Key::Mode);
            }
            panic!("failed to reach expo_mode {target}");
        };
        let mut cam = Camera::from_package(&img.pkg).expect("boot DP2M for C1..F2");
        let nv = cam.stock().nv_block;
        switch_expo(&mut cam, 3);
        let presets: [(usize, u32, u8, [u32; 5]); 2] = [
            (0, 14, (1 << 2) | 1, [1, 1, 2, 0, 0]), // C1: Powder Blue + HDF/QDate + Focus5 (Zoom Only)
            (4, 45, 3, [3, 4, 1, 1, 1]),            // F2: Tri-X 400 + HDF 1/2 + Focus5 (MF Only + mf_dof)
        ];
        let set_f5 = ["nv_set_focus_ring", "nv_set_mf_enlarge", "nv_set_peak_mode", "iq_set_mf_dof", "nv_set_af_priority"];
        let get_f5 = ["nv_get_focus_ring", "nv_get_mf_enlarge", "nv_get_peak_mode", "iq_get_mf_dof", "nv_get_af_priority"];
        for (slot, cm, efx, foc) in presets {
            cam.set_color_mode(cm);
            cam.cpu_mut().w8(nv + 0x13, efx);
            for (k, &v) in foc.iter().enumerate() {
                cam.cpu_mut().call(sym(set_f5[k]), &[v], &[], CALL_SP, MAX_STEPS).expect("focus set");
            }
            cam.cpu_mut().call(sym("slot_save"), &[slot as u32], &[], CALL_SP, MAX_STEPS).expect("slot_save");
        }
        cam.set_color_mode(3);
        cam.cpu_mut().w8(nv + 0x13, 0);
        for &s in &set_f5 {
            cam.cpu_mut().call(sym(s), &[0], &[], CALL_SP, MAX_STEPS).expect("focus reset");
        }
        cam.flush_nvram();
        let nor = cam.nor_bytes();
        assert_eq!(&nor[0x400..0x404], &CS_MAGIC.to_be_bytes());
        let exp_crc = cs_crc32(&nor[0x400..0x400 + CS_CRC_OFF]);
        assert_eq!(&nor[0x400 + CS_CRC_OFF..0x400 + CS_CRC_OFF + 4], &exp_crc.to_be_bytes());

        let mut cold = Camera::from_package_cold_boot_fill(&img.pkg, Some(&nor), Some(0x77), true).expect("cold boot C1..F2");
        assert_eq!(cold.early_boot_mcas_calls(), 0);
        for (mode, (_, cm, efx, foc)) in [(5u32, presets[0]), (10u32, presets[1])] {
            switch_expo(&mut cold, mode);
            assert_eq!((cold.color_mode(), cold.cpu().r8(nv + 0x13)), (cm, efx));
            let got_f5: [u32; 5] = core::array::from_fn(|k| {
                cold.cpu_mut().call(sym(get_f5[k]), &[], &[], CALL_SP, MAX_STEPS).expect("focus get").0
            });
            assert_eq!(got_f5, foc, "mode {mode} Focusing mismatch after cold boot");
        }
        switch_expo(&mut cold, 3);
        assert_eq!((cold.color_mode(), cold.cpu().r8(nv + 0x13)), (3, 0));
    }

    // 3. randomized stateful sequences w/ greedy delta-debugging minimization on failure
    for case in 0..14usize {
        let len: usize = rng.random_range(7..=13);
        let mut seq = Vec::with_capacity(len);
        let mut had_reboot = false;
        let mut had_capture = false;
        for _ in 0..len {
            let act = match rng.random_range(0u8..=12) {
                0 => FsmAction::SetColorMode(rng.random_range(0..=max_cm)),
                1 => FsmAction::SetColorEffect(rng.random_range(0..=10)),
                2 => FsmAction::SetColorPaper(rng.random_range(0..=10)),
                3 => FsmAction::SetBwPaper(rng.random_range(0..=10)),
                4 => FsmAction::SetGrain(rng.random_range(0..=4)),
                5 => FsmAction::SetHalation(rng.random_range(0..=4)),
                6 => FsmAction::SetLensDist(rng.random()),
                7 => FsmAction::SetShutterType(rng.random()),
                8 => FsmAction::SetAfLimit(rng.random()),
                9 => FsmAction::StepExpoMode(rng.random_range(1..=5)),
                10 => FsmAction::QsAutoHideAndRestore(rng.random_range(0..=3)),
                11 => {
                    had_capture = true;
                    FsmAction::CaptureAndPlayback
                }
                _ => {
                    had_reboot = true;
                    FsmAction::FlushAndColdReboot(rng.random())
                }
            };
            seq.push(act);
        }
        if !had_reboot {
            seq.push(FsmAction::FlushAndColdReboot(rng.random()));
        }
        if !had_capture {
            seq.push(FsmAction::CaptureAndPlayback);
        }

        if let Err(err) = run_fsm_sequence(img, &seq) {
            let minimal = minimize_actions(&seq, |cand| run_fsm_sequence(img, cand).is_err());
            let min_err = run_fsm_sequence(img, &minimal).unwrap_err();
            panic!(
                "stateful Camera FSM PBT failed on case {case} (shrunk {} -> {} steps):\n  minimal trace: {minimal:?}\n  error: {min_err}\n  original error: {err}",
                seq.len(),
                minimal.len()
            );
        }
    }
}
