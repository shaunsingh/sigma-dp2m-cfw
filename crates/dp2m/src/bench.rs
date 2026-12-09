//! firmware benchmarks & hardware-constraint report (`dp2m bench`)

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dp2m_emu::image::{load_syms, CameraModel};
use dp2m_emu::sim::{Camera, Key};

use crate::m5::audit::audit_m5_addrs;
use crate::m6m::audit::{M6mAuditReport, audit_m6m_elf, enforce_m6m_audit};
use crate::m5::bench::{
    bench_m5_captures, measure_halation_mcu_discontinuity, measure_hdf_mcu_discontinuity,
    measure_lut1d_packing_error, verify_m5_post_stock_updater, M5FlashStats, FULL_RES_PAIRS,
};
use crate::m5::{self, S2_LEN};
use crate::m6m;
use crate::pack::FilmPack;
use crate::package;
use crate::{load_config, read, Args};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 200_000_000;

/// physical DP2M stopwatch anchors (14.8 MP JPEG L, shutter click -> green LED off):
/// stock Standard 8.53 s, sparse Halation Auto 11.00 s (+2.47 s), dense pre-SWAR Grain Med 18.88 s (+10.35 s)
const HW_STOCK_BASE_SECS: f64 = 8.53;
const HW_HALO_DELTA_SECS: f64 = 2.47;
const HW_PRE_SWAR_GRAIN_DELTA_SECS: f64 = 10.35;
/// ROM-verified M5Slave FR80 CPU clock (0x00482C58: 132.0 MHz CPU, 66.0 MHz bus, D-cache OFF)
const FR80_CPU_MHZ: f64 = 132.0;

/// uncached FR80 memory cycle weights (D-cache permanently OFF, I-cache ON)
const WEIGHT_SRAM: f64 = 1.0;
const WEIGHT_SDRAM: f64 = 12.0;
const WEIGHT_NOR: f64 = 24.0;

fn weighted_cyc_per_pair(insns: f64, sram: f64, sdram: f64, rom: f64) -> f64 {
    insns + WEIGHT_SRAM * sram + WEIGHT_SDRAM * sdram + WEIGHT_NOR * rom
}

struct ModelScore {
    model: CameraModel,
    audit: M6mAuditReport,
    m5: M5FlashStats,
}

struct ArmHookRow {
    label: &'static str,
    insns: u64,
    notes: &'static str,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn find_model_fw(root: &Path, explicit: Option<PathBuf>, env_key: &str, rel_candidates: &[&str]) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.is_file().then_some(p);
    }
    if let Ok(v) = std::env::var(env_key) {
        let p = PathBuf::from(v);
        if p.is_file() {
            return Some(p);
        }
    }
    for rel in rel_candidates {
        let p = root.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn bench_arm9_hooks(pkg: &[u8], syms_path: &Path) -> Result<Vec<ArmHookRow>, String> {
    let syms = load_syms(syms_path)?;
    let va = |name: &str| -> Result<u32, String> {
        syms.get(name)
            .map(|s| s.va())
            .ok_or_else(|| format!("missing m6m symbol {name}"))
    };
    let mut cam = Camera::from_package(pkg)?;
    let mut rows = Vec::new();

    // 1. app_get_ms (Thumb)
    let (_, insns) = cam.cpu_mut().call(va("app_get_ms")? | 1, &[], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "app_get_ms()", insns, notes: "monotonic tick read" });

    // 2. qs_idle_poll (Thumb, idle)
    let (_, insns) = cam.cpu_mut().call(va("qs_idle_poll")? | 1, &[], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "qs_idle_poll() [idle]", insns, notes: "per-tick QS restore poll" });

    // 3. lv_cmcm_hook (Thumb)
    let cmcm_hook = va("lv_cmcm_hook")? | 1;
    let lv_args = [1, cam.color_mode()];
    let (_, insns_cmcm) = cam.cpu_mut().call(cmcm_hook, &lv_args, &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "lv_cmcm_hook() [std]", insns: insns_cmcm, notes: "LV color matrix hook" });

    // 4. lv_gamma_hook (Thumb, warm LV)
    let gamma_hook = va("lv_gamma_hook")? | 1;
    let (_, insns_g) = cam.cpu_mut().call(gamma_hook, &[0, 0], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "lv_gamma_hook() [warm]", insns: insns_g, notes: "LV 1D gamma hook" });

    // 5. ARM9 overlay kernels on default LV frame
    let lv_planes = va("lv_planes")?;
    let y = cam.cpu().r32_be(lv_planes);
    let cb = cam.cpu().r32_be(lv_planes + 4);
    let cr = cam.cpu().r32_be(lv_planes + 8);
    if y != 0 {
        let (_, z) = cam.cpu_mut().call(va("draw_zebras_arm")?, &[y, 0, 242, 0], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label: "draw_zebras_arm()", insns: z, notes: "LV zebra overlay (ARM)" });
        let (_, h) = cam.cpu_mut().call(va("draw_histogram_arm")?, &[y, cb, cr], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label: "draw_histogram_arm()", insns: h, notes: "LV RGB histogram (ARM)" });
        let (_, fc) = cam.cpu_mut().call(va("draw_false_color_arm")?, &[y], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label: "draw_false_color_arm()", insns: fc, notes: "LV false-color (ARM)" });
        let (_, pk) = cam.cpu_mut().call(va("draw_peaking_arm")?, &[y, 0xF11E_F11E, 44], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label: "draw_peaking_arm()", insns: pk, notes: "LV focus peaking (ARM)" });
    }

    // 6. grid_draw_hook across stock thirds and custom HUD modes (hud.c: 7=level, 11=peaking, 13=zebras, 14=hist, 17=false-color)
    let draw = va("grid_draw_hook")? | 1;
    for &(mode, label, notes) in &[
        (1u32, "grid_draw_hook(1) [thirds]", "stock rule-of-thirds pass-through"),
        (7u32, "grid_draw_hook(7) [level]", "electronic level overlay"),
        (11u32, "grid_draw_hook(11) [peaking]", "focus peaking dispatch"),
        (13u32, "grid_draw_hook(13) [zebras]", "zebras dispatch"),
        (14u32, "grid_draw_hook(14) [rgb-hist]", "RGB histogram + level dispatch"),
        (17u32, "grid_draw_hook(17) [false-color]", "false-color IRE dispatch"),
    ] {
        cam.set_grid_mode(mode);
        let (_, insns) = cam.cpu_mut().call(draw, &[0], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label, insns, notes });
    }
    cam.set_grid_mode(0);

    // 7. QS open -> close
    let qs_open = cam.press(Key::Qs);
    rows.push(ArmHookRow { label: "QS open (Key::Qs)", insns: qs_open, notes: "full QS screen draw" });
    let qs_close = cam.press(Key::Ok);
    rows.push(ArmHookRow { label: "QS close (Key::Ok)", insns: qs_close, notes: "return to LV" });

    Ok(rows)
}

#[derive(Default)]
struct BenchSnap {
    caves: std::collections::BTreeMap<String, (u32, u32)>,
    m5: std::collections::BTreeMap<String, (u32, u32)>,
    arm: std::collections::BTreeMap<String, u64>,
    fr80: std::collections::BTreeMap<String, (f64, f64)>,
}

impl BenchSnap {
    fn to_text(&self) -> String {
        let mut s = String::from("# dp2m-bench-snap v1\n");
        for (k, (u, l)) in &self.caves {
            let _ = writeln!(s, "cave\t{k}\t{u}\t{l}");
        }
        for (k, (u, l)) in &self.m5 {
            let _ = writeln!(s, "m5\t{k}\t{u}\t{l}");
        }
        for (k, v) in &self.arm {
            let _ = writeln!(s, "arm\t{k}\t{v}");
        }
        for (k, (ins, wcyc)) in &self.fr80 {
            let _ = writeln!(s, "fr80\t{k}\t{ins:.3}\t{wcyc:.3}");
        }
        s
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut out = Self::default();
        for (idx, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let p: Vec<&str> = l.split('\t').collect();
            let err = || format!("snapshot line {}: malformed '{l}'", idx + 1);
            match p.as_slice() {
                ["cave", k, u, lim] => {
                    out.caves.insert((*k).to_owned(), (u.parse().map_err(|_| err())?, lim.parse().map_err(|_| err())?));
                }
                ["m5", k, u, lim] => {
                    out.m5.insert((*k).to_owned(), (u.parse().map_err(|_| err())?, lim.parse().map_err(|_| err())?));
                }
                ["arm", k, v] => {
                    out.arm.insert((*k).to_owned(), v.parse().map_err(|_| err())?);
                }
                ["fr80", k, ins, wcyc] => {
                    out.fr80.insert((*k).to_owned(), (ins.parse().map_err(|_| err())?, wcyc.parse().map_err(|_| err())?));
                }
                _ => return Err(err()),
            }
        }
        Ok(out)
    }

    fn diff_md(&self, base: &Self) -> String {
        let mut d = String::from("\n## Hillclimb Comparison vs Baseline Snapshot\n\n");
        let mut any = false;
        let mut cave_rows = Vec::new();
        for (k, &(u, lim)) in &self.caves {
            if let Some(&(bu, _)) = base.caves.get(k) && u != bu {
                let delta = u as i64 - bu as i64;
                cave_rows.push(format!("| `{k}` | {bu} B | {u} B | {:+} B | {} B free |", delta, lim.saturating_sub(u)));
            }
        }
        for (k, &(u, lim)) in &self.m5 {
            if let Some(&(bu, _)) = base.m5.get(k) && u != bu {
                let delta = u as i64 - bu as i64;
                cave_rows.push(format!("| `{k}` | {bu} B | {u} B | {:+} B | {} B free |", delta, lim.saturating_sub(u)));
            }
        }
        if !cave_rows.is_empty() {
            any = true;
            let _ = writeln!(d, "| Region | Base | Current | Delta | Headroom |\n|---|---:|---:|---:|---:|");
            for r in cave_rows {
                let _ = writeln!(d, "{r}");
            }
            d.push('\n');
        }
        let mut perf_rows = Vec::new();
        for (k, &v) in &self.arm {
            if let Some(&bv) = base.arm.get(k) && v != bv {
                let delta = v as i64 - bv as i64;
                let pct = if bv > 0 { 100.0 * delta as f64 / bv as f64 } else { 0.0 };
                perf_rows.push(format!("| ARM `{k}` | {bv} | {v} | {delta:+} ({pct:+.1}%) |"));
            }
        }
        for (k, &(ins, wcyc)) in &self.fr80 {
            if let Some(&(_, bwcyc)) = base.fr80.get(k) && (wcyc - bwcyc).abs() >= 0.05 {
                let delta = wcyc - bwcyc;
                let pct = if bwcyc > 0.0 { 100.0 * delta / bwcyc } else { 0.0 };
                perf_rows.push(format!("| FR80 `{k}` (wcyc/pair, ins={ins:.1}) | {bwcyc:.1} | {wcyc:.1} | {delta:+.1} ({pct:+.1}%) |"));
            }
        }
        if !perf_rows.is_empty() {
            any = true;
            let _ = writeln!(d, "| Metric | Base | Current | Delta |\n|---|---:|---:|---:|");
            for r in perf_rows {
                let _ = writeln!(d, "{r}");
            }
            d.push('\n');
        }
        if !any {
            let _ = writeln!(d, "_No cave, M5, ARM9, or FR80 deltas vs baseline._\n");
        }
        d
    }
}

pub fn run(root: &Path, args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["--config", "--pack", "--md", "--save", "--compare", "--dp1m", "--dp2m", "--dp3m"], &[])?;
    let cfg = load_config(a.path("--config").as_deref(), root)?;
    let pack_path = a
        .path("--pack")
        .or_else(|| cfg.pack.as_deref().map(|p| crate::rel(root, p)))
        .unwrap_or_else(|| root.join("data/filmpack.bin"));
    let pack = FilmPack::load(&pack_path)?;
    let m5_src = root.join("firmware/m5");
    let m6m_src = root.join("firmware/m6m");
    let m5_addrs_src = fs::read_to_string(m5_src.join("addrs.inc"))
        .map_err(|e| format!("read addrs.inc: {e}"))?;
    audit_m5_addrs(&m5_addrs_src)?;

    let fw_list: Vec<(CameraModel, PathBuf)> = [
        (
            CameraModel::Dp1m,
            find_model_fw(root, a.path("--dp1m"), "DP1M_FW", &["data/ref/DP1MV104.bin", "data/DP1MV104.bin"]),
        ),
        (
            CameraModel::Dp2m,
            find_model_fw(root, a.path("--dp2m"), "DP2M_FW", &["data/DP2MV105.bin", "data/ref/DP2MV105.bin"]),
        ),
        (
            CameraModel::Dp3m,
            find_model_fw(root, a.path("--dp3m"), "DP3M_FW", &["data/ref/DP3MV102.bin", "data/DP3MV102.bin"]),
        ),
    ]
    .into_iter()
    .filter_map(|(m, p)| p.map(|path| (m, path)))
    .collect();

    if fw_list.is_empty() {
        return Err("no stock Merrill firmware found (expected data/DP2MV105.bin)".into());
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let work = TempDir(std::env::temp_dir().join(format!("dp2m-bench-{}-{nonce}", std::process::id())));
    fs::create_dir_all(&work.0).map_err(|e| format!("create temp dir: {e}"))?;

    let mut scores = Vec::new();
    let mut dp2m_firm: Option<Vec<u8>> = None;
    let mut dp2m_stock_s2: Option<Vec<u8>> = None;
    let mut dp2m_pkg: Option<Vec<u8>> = None;
    let mut dp2m_syms: Option<PathBuf> = None;

    for (model, fw_path) in &fw_list {
        let fw = read(fw_path)?;
        let m_dir = work.0.join(model.name());
        let firm = m5::build_m5(&fw, &pack, &m5_src, &cfg)?;
        let stock_s2 = &fw[model.s2_off()..model.s2_off() + S2_LEN];
        let m5_stats = verify_m5_post_stock_updater(&firm, stock_s2)?;

        let c78 = m6m::build_m6m(&fw, &pack, &m6m_src, &m_dir, &cfg)?;
        let elf_bytes = read(&m_dir.join("m6m.elf"))?;
        let audit = audit_m6m_elf(&elf_bytes, m6m::model::ModelSpec::for_model(*model))?;
        enforce_m6m_audit(&audit)?;

        if *model == CameraModel::Dp2m || dp2m_firm.is_none() {
            let pkg = package::build(&fw, &firm, &c78, &cfg)?;
            dp2m_firm = Some(firm);
            dp2m_stock_s2 = Some(stock_s2.to_vec());
            dp2m_pkg = Some(pkg);
            dp2m_syms = Some(m_dir.join("m6m.syms"));
        }
        scores.push(ModelScore { model: *model, audit, m5: m5_stats });
    }

    let firm = dp2m_firm.as_deref().unwrap();
    let stock_s2 = dp2m_stock_s2.as_deref().unwrap();
    let pkg = dp2m_pkg.as_deref().unwrap();
    let syms_path = dp2m_syms.as_deref().unwrap();

    let arm_rows = bench_arm9_hooks(pkg, syms_path)?;
    let m5_suite = bench_m5_captures(firm, &m5_src)?;
    let (m5_rows, prof_fx6, prof_fx7) = (m5_suite.rows, m5_suite.prof_fx6, m5_suite.prof_fx7);
    let lut1d = measure_lut1d_packing_error(stock_s2, &pack);
    let seams = measure_halation_mcu_discontinuity(firm)?;
    let hdf_quality = measure_hdf_mcu_discontinuity(firm)?;

    // anchor dense full-frame FR80 wall time to physical 132.0 MHz CPU clock (bus 66.0 MHz, D-cache OFF)
    let halo_dense_s = m5_rows
        .iter()
        .find(|r| r.label == "Film + Halation (Auto)")
        .map_or(HW_HALO_DELTA_SECS, |r| {
            weighted_cyc_per_pair(r.insns_per_pair, r.sram_per_pair, r.sdram_per_pair, r.rom_per_pair)
                * FULL_RES_PAIRS
                / (FR80_CPU_MHZ * 1e6)
        });
    let halo_sparse_pct = 100.0 * HW_HALO_DELTA_SECS / halo_dense_s.max(0.01);

    let mut md = String::new();
    let _ = writeln!(md, "# Merrill Firmware Benchmarks\n");
    let _ = writeln!(
        md,
        "- Models audited: {}",
        scores.iter().map(|s| s.model.name()).collect::<Vec<_>>().join(", ")
    );
    let _ = writeln!(
        md,
        "- Physical DP2M stopwatch anchors (14.8 MP JPEG L, shutter click -> green LED off): Stock Standard **{HW_STOCK_BASE_SECS:.2} s**, Vision 500T HW **8.67 s** (+0.14 s), Standard + Halation Auto **11.00 s** (+{HW_HALO_DELTA_SECS:.2} s, sparse scene), Standard + Grain Med pre-SWAR **18.88 s** (+{HW_PRE_SWAR_GRAIN_DELTA_SECS:.2} s, dense).\n- SDRAM-weighted FR80 wall-time model (D-cache OFF: `insns + {WEIGHT_SRAM:.0}×SRAM + {WEIGHT_SDRAM:.0}×SDRAM + {WEIGHT_NOR:.0}×NOR` cyc/pair at physical **{FR80_CPU_MHZ:.1} MHz** + {HW_STOCK_BASE_SECS:.2} s stock base; dense worst-case on highlight-saturated `Ycc::synth`, whereas sparse highlight-only modes skip dark tiles on typical scenes: Halation Auto +{HW_HALO_DELTA_SECS:.2} s ≈ {halo_sparse_pct:.0}% active vs dense +{halo_dense_s:.2} s).\n"
    );

    // 1. M6M flash caves & static hardware-constraint audit
    let cave_n = scores.first().map_or(0, |s| s.audit.caves.len());
    let _ = writeln!(md, "## 1. M6M {cave_n}-Cave Headroom & Static ISA/Veneer Audit\n");
    let _ = writeln!(
        md,
        "| Model | Cave | Used (B) | Cap (B) | Free (B) | Util (%) |"
    );
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|");
    for s in &scores {
        let mut tot_used = 0u32;
        let mut tot_lim = 0u32;
        for c in &s.audit.caves {
            tot_used += c.used;
            tot_lim += c.limit;
            let pct = 100.0 * (c.used as f64) / (c.limit.max(1) as f64);
            let _ = writeln!(
                md,
                "| {} | `{}` | {} | {} | {} | {:.1}% |",
                s.model.name(),
                c.name,
                c.used,
                c.limit,
                c.free(),
                pct
            );
        }
        let tot_free = tot_lim.saturating_sub(tot_used);
        let _ = writeln!(
            md,
            "| **{} TOTAL** | **{} caves** | **{}** | **{}** | **{}** | **{:.1}%** |",
            s.model.name(),
            s.audit.caves.len(),
            tot_used,
            tot_lim,
            tot_free,
            100.0 * (tot_used as f64) / (tot_lim.max(1) as f64)
        );
    }

    let _ = writeln!(md, "\n| Model | Veneers | ARM Words | Thumb Halfwords | Forbidden ARMv6+ | Status |");
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---|");
    for s in &scores {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | PASS |",
            s.model.name(),
            s.audit.veneers.len(),
            s.audit.arm_insns_checked,
            s.audit.thumb_insns_checked,
            s.audit.bad_opcodes.len()
        );
    }

    // 2. Static stack depth & 8-byte alignment
    if let Some(s) = scores.iter().find(|s| s.model == CameraModel::Dp2m).or_else(|| scores.first()) {
        let _ = writeln!(md, "\n## 2. M6M Static Stack Depth & 8-Byte SP Alignment ({})\n", s.model.name());
        let _ = writeln!(md, "| Symbol | VA | ISA | Size (B) | Local Frame (B) | Max Depth (B) | Calls | 8B Aligned |");
        let _ = writeln!(md, "|---|---|---|---:|---:|---:|---:|---|");
        for st in &s.audit.hot_hooks {
            let _ = writeln!(
                md,
                "| `{}` | `{:#010x}` | {} | {} | {} | {} | {} | {} |",
                st.name,
                st.va,
                if st.is_thumb { "Thumb" } else { "ARM" },
                st.size,
                st.local_frame,
                st.max_depth,
                st.calls,
                if st.aligned_8_at_calls { "YES" } else { "NO" }
            );
        }
    }

    // 3. M5 Bank A/B & post-stock-updater verification
    let _ = writeln!(md, "\n## 3. M5 Bank A/B Budget & Stock-Updater Flash Simulation\n");
    let _ = writeln!(
        md,
        "| Model | Bank A Used (B) | Bank A Cap (B) | Bank A Free (B) | Bank B Diff (B) | Stock-Updater Keep Diff (B) | Post-Flash `verify_m5` |"
    );
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|---|");
    for s in &scores {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | PASS |",
            s.model.name(),
            s.m5.bank_a_used,
            s.m5.bank_a_limit,
            s.m5.bank_a_free,
            s.m5.bank_b_diff_bytes,
            s.m5.updater_keep_diff_bytes
        );
    }

    // 4. ARM946E-S hot-hook instruction counts
    let _ = writeln!(md, "\n## 4. ARM946E-S Executed Instruction Counts (Hot LV / HUD / QS Hooks)\n");
    let _ = writeln!(md, "| Hook / Path | Emulated Insns | Notes |");
    let _ = writeln!(md, "|---|---:|---|");
    for r in &arm_rows {
        let _ = writeln!(md, "| `{}` | {} | {} |", r.label, r.insns, r.notes);
    }

    // 5. FR80 capture pipelines & SDRAM-weighted real-hardware time calibration
    let _ = writeln!(
        md,
        "\n## 5. FR80 M5 Capture Instruction Counts & SDRAM-Weighted HW Time Calibration (14.8 MP)\n"
    );
    let _ = writeln!(
        md,
        "| Capture Profile | Driver Insns (256×128) | Engine Insns/Pair | SRAM/Pair | SDRAM/Pair | NOR/Pair | Weighted Cyc/Pair | 14.8 MP Total (M insns) | Est. FR80 Delta | Est. HW Wall Time |"
    );
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for r in &m5_rows {
        let w_cyc = weighted_cyc_per_pair(r.insns_per_pair, r.sram_per_pair, r.sdram_per_pair, r.rom_per_pair);
        let (est_delta, est_wall) = if r.insns_per_pair > 0.0 {
            let delta = (w_cyc * FULL_RES_PAIRS / 1e6) / FR80_CPU_MHZ;
            (format!("+{delta:.2} s"), format!("{:.2} s", HW_STOCK_BASE_SECS + delta))
        } else {
            ("+0.00 s (HW)".to_owned(), format!("{HW_STOCK_BASE_SECS:.2} s"))
        };
        let _ = writeln!(
            md,
            "| {} | {} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {:.1} | {} | {} |",
            r.label,
            r.driver_insns,
            r.insns_per_pair,
            r.sram_per_pair,
            r.sdram_per_pair,
            r.rom_per_pair,
            w_cyc,
            r.full_res_m_insns,
            est_delta,
            est_wall
        );
    }

    // 5b. Per-routine FR80 hotspot breakdown
    let _ = writeln!(md, "\n### FR80 Per-Routine Hotspots — `fx=6` (Film + Halation + Grain, HW Color)\n");
    let _ = writeln!(md, "| Routine / Label | VA | Insns/Pair | Share (%) |");
    let _ = writeln!(md, "|---|---|---:|---:|");
    for h in &prof_fx6 {
        let _ = writeln!(md, "| `{}` | `{:#010x}` | {:.1} | {:.1}% |", h.label, h.va, h.insns_per_pair, h.pct);
    }

    let _ = writeln!(md, "\n### FR80 Per-Routine Hotspots — `fx=7` (3D Spectral + Halation + Grain)\n");
    let _ = writeln!(md, "| Routine / Label | VA | Insns/Pair | Share (%) |");
    let _ = writeln!(md, "|---|---|---:|---:|");
    for h in &prof_fx7 {
        let _ = writeln!(md, "| `{}` | `{:#010x}` | {:.1} | {:.1}% |", h.label, h.va, h.insns_per_pair, h.pct);
    }

    // 6. Numerical quality metrics
    let _ = writeln!(md, "\n## 6. Numerical Quality Metrics\n");
    let _ = writeln!(md, "### 6a. Packed 512 B 1D LUT vs Exact 4096 B LUT\n");
    let _ = writeln!(
        md,
        "| LUTs Audited | Total Entries | Max LSB Error | RMS LSB Error | Non-Zero Error Bins | Worst Entry |"
    );
    let _ = writeln!(md, "|---:|---:|---:|---:|---:|---|");
    let _ = writeln!(
        md,
        "| {} | {} | {} | {:.4} | {:.2}% | `{}` |",
        lut1d.lut_count,
        lut1d.total_entries,
        lut1d.max_lsb_err,
        lut1d.rms_lsb_err,
        lut1d.nonzero_err_pct,
        lut1d.worst_lut_name
    );

    let _ = writeln!(
        md,
        "\n### 6b. Halation 8×8 / 16×16 MCU Block-Boundary Discontinuity (Synthetic Smooth Highlight Gradient)\n"
    );
    let _ = writeln!(
        md,
        "Ratio = `mean(|p[edge] - p[edge-1]|) / mean(|p[int] - p[int-1]|)` (ideal smooth field = `1.00×`; >`1.05×` signals visible block seams).\n"
    );
    let _ = writeln!(
        md,
        "| Mode | Y 8×8 Ratio | Y 16×16 Ratio | Y 16×16 Max Edge Step (LSB) | Cr 8×8 Ratio | Cr 16×16 Ratio | Cr 16×16 Max Edge Step (LSB) |"
    );
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|---:|");
    for s in &seams {
        let _ = writeln!(
            md,
            "| {} | {:.3}× | {:.3}× | {} | {:.3}× | {:.3}× | {} |",
            s.label,
            s.y_ratio_8x8,
            s.y_ratio_16x16,
            s.y_max_edge_step_16,
            s.cr_ratio_8x8,
            s.cr_ratio_16x16,
            s.cr_max_edge_step_16
        );
    }

    let _ = writeln!(
        md,
        "\n### 6c. Highlight Diffusion (GR HDF) Seam & Neutral-White Chroma Fidelity (Synthetic Smooth Highlight Gradient)\n"
    );
    let _ = writeln!(
        md,
        "Standalone GR HDF on a neutral-white highlight disc (`Cb=128, Cr=128`) preserves chroma neutrality (`Max |Cb-128|, |Cr-128| <= 1 LSB`) alongside smooth 8×8/16×16 luma/chroma transitions.\n"
    );
    let _ = writeln!(
        md,
        "| Mode | Y 8×8 Ratio | Y 16×16 Ratio | Y 16×16 Max Edge Step (LSB) | Cb 16×16 Ratio | Cr 16×16 Ratio | Max |Cb-128| | Max |Cr-128| |"
    );
    let _ = writeln!(md, "|---|---:|---:|---:|---:|---:|---:|---:|");
    for h in &hdf_quality {
        let _ = writeln!(
            md,
            "| {} | {:.3}× | {:.3}× | {} | {:.3}× | {:.3}× | {} | {} |",
            h.label,
            h.y_ratio_8x8,
            h.y_ratio_16x16,
            h.y_max_edge_step_16,
            h.cb_ratio_16x16,
            h.cr_ratio_16x16,
            h.max_cb_dev,
            h.max_cr_dev
        );
    }

    let mut snap = BenchSnap::default();
    for s in &scores {
        for c in &s.audit.caves {
            snap.caves.insert(format!("{}.{}", s.model.name(), c.name), (c.used, c.limit));
        }
        snap.m5.insert(format!("{}.M5_BANK_A", s.model.name()), (s.m5.bank_a_used, s.m5.bank_a_limit));
    }
    for r in &arm_rows {
        snap.arm.insert(r.label.to_owned(), r.insns);
    }
    for r in &m5_rows {
        let w_cyc = weighted_cyc_per_pair(r.insns_per_pair, r.sram_per_pair, r.sdram_per_pair, r.rom_per_pair);
        snap.fr80.insert(r.label.to_owned(), (r.insns_per_pair, w_cyc));
    }
    if let Some(cmp_path) = a.path("--compare") {
        let raw = fs::read_to_string(&cmp_path).map_err(|e| format!("read {}: {e}", cmp_path.display()))?;
        let base = BenchSnap::parse(&raw)?;
        md.push_str(&snap.diff_md(&base));
    }
    if let Some(save_path) = a.path("--save") {
        fs::write(&save_path, snap.to_text()).map_err(|e| format!("write {}: {e}", save_path.display()))?;
        eprintln!("Saved benchmark snapshot to {}", save_path.display());
    }

    if let Some(out_md) = a.path("--md") {
        fs::write(&out_md, &md).map_err(|e| format!("write {}: {e}", out_md.display()))?;
        eprintln!("Wrote benchmark report to {}", out_md.display());
    }
    print!("{md}");
    Ok(())
}
