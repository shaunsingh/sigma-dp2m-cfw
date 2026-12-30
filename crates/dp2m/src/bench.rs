//! firmware benchmarks (`dp2m bench`)

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use dp2m_emu::image::{load_syms, CameraModel};
use dp2m_emu::sim::{Camera, Key};

use crate::m5::bench::{
    bench_m5_captures, measure_lut1d_packing_error, measure_scatter_seams, FULL_RES_PAIRS,
};
use crate::m5::{self, S2_LEN};
use crate::m6m;
use crate::pack::FilmPack;
use crate::package;
use crate::{load_config, read};

const CALL_SP: u32 = 0xA200_1000;
const MAX_STEPS: u64 = 200_000_000;

/// physical DP2M stopwatch anchor (14.8 MP JPEG L stock Standard) & M5Slave FR80 CPU clock
const HW_STOCK_BASE_SECS: f64 = 8.53;
const FR80_CPU_MHZ: f64 = 132.0;

/// uncached FR80 memory cycle weights (D-cache OFF, I-cache ON)
const WEIGHT_SRAM: f64 = 1.0;
const WEIGHT_SDRAM: f64 = 12.0;
const WEIGHT_NOR: f64 = 24.0;

fn weighted_cyc_per_pair(insns: f64, sram: f64, sdram: f64, rom: f64) -> f64 {
    insns + WEIGHT_SRAM * sram + WEIGHT_SDRAM * sdram + WEIGHT_NOR * rom
}

struct ArmHookRow {
    label: &'static str,
    insns: u64,
    notes: &'static str,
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

    let (_, insns) = cam.cpu_mut().call(va("app_get_ms")? | 1, &[], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "app_get_ms()", insns, notes: "monotonic tick read" });

    let (_, insns) = cam.cpu_mut().call(va("qs_idle_poll")? | 1, &[], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "qs_idle_poll() [idle]", insns, notes: "per-tick QS restore poll" });

    let cm = cam.color_mode();
    let (_, insns) = cam.cpu_mut().call(va("lv_cmcm_hook")? | 1, &[1, cm], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "lv_cmcm_hook() [std]", insns, notes: "LV color matrix hook" });

    let (_, insns) = cam.cpu_mut().call(va("lv_gamma_hook")? | 1, &[0, 0], &[], CALL_SP, MAX_STEPS)?;
    rows.push(ArmHookRow { label: "lv_gamma_hook() [warm]", insns, notes: "LV 1D gamma hook" });

    let lv_planes = va("lv_planes")?;
    let (y, cb, cr) = (cam.cpu().r32_be(lv_planes), cam.cpu().r32_be(lv_planes + 4), cam.cpu().r32_be(lv_planes + 8));
    if y != 0 {
        for (sym, args, label, notes) in [
            ("draw_zebras_arm", &[y, 0, 242, 0][..], "draw_zebras_arm()", "LV zebra overlay (ARM)"),
            ("draw_histogram_arm", &[y, cb, cr][..], "draw_histogram_arm()", "LV RGB histogram (ARM)"),
            ("draw_false_color_arm", &[y][..], "draw_false_color_arm()", "LV false-color (ARM)"),
            ("draw_peaking_arm", &[y, 0xF11E_F11E, 44][..], "draw_peaking_arm()", "LV focus peaking (ARM)"),
        ] {
            let (_, insns) = cam.cpu_mut().call(va(sym)?, args, &[], CALL_SP, MAX_STEPS)?;
            rows.push(ArmHookRow { label, insns, notes });
        }
    }

    let draw = va("grid_draw_hook")? | 1;
    for &(grid, level, peak, meter, label, notes) in &[
        (1u32, 0u32, 0u32, 0u32, "grid_draw_hook [thirds]", "stock thirds pass-through"),
        (0, 1, 0, 0, "grid_draw_hook [level]", "electronic level overlay"),
        (0, 0, 2, 0, "grid_draw_hook [peaking]", "focus peaking dispatch"),
        (0, 0, 0, 1, "grid_draw_hook [zebras]", "zebras dispatch"),
        (0, 1, 0, 2, "grid_draw_hook [rgb-hist+lvl]", "RGB histogram + level"),
        (0, 0, 0, 3, "grid_draw_hook [false-color]", "false-color IRE dispatch"),
    ] {
        cam.set_grid_mode(grid);
        cam.set_level_mode(level);
        cam.set_peaking_mode(peak);
        cam.set_meter_mode(meter);
        let (_, insns) = cam.cpu_mut().call(draw, &[0], &[], CALL_SP, MAX_STEPS)?;
        rows.push(ArmHookRow { label, insns, notes });
    }
    cam.set_grid_mode(0);
    cam.set_level_mode(0);
    cam.set_peaking_mode(0);
    cam.set_meter_mode(0);

    let qs_open = cam.press(Key::Qs);
    rows.push(ArmHookRow { label: "QS open (Key::Qs)", insns: qs_open, notes: "full QS screen draw" });
    let qs_close = cam.press(Key::Ok);
    rows.push(ArmHookRow { label: "QS close (Key::Ok)", insns: qs_close, notes: "return to LV" });

    Ok(rows)
}

#[derive(clap::Args)]
pub struct BenchArgs {
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    pack: Option<PathBuf>,
    #[arg(long)]
    md: Option<PathBuf>,
}

pub fn run(root: &Path, a: BenchArgs) -> Result<(), String> {
    let cfg = load_config(a.config.as_deref(), root)?;
    let pack_path = a
        .pack
        .or_else(|| cfg.pack.as_deref().map(|p| crate::rel(root, p)))
        .unwrap_or_else(|| root.join("data/filmpack.bin"));
    let pack = FilmPack::load(&pack_path)?;
    let fw = read(&root.join("data/DP2MV105.bin"))?;
    let stock_s2 = &fw[CameraModel::Dp2m.s2_off()..CameraModel::Dp2m.s2_off() + S2_LEN];

    let work = std::env::temp_dir().join(format!("dp2m-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;

    let firm = m5::build_m5(&fw, &pack, &root.join("firmware/m5"), &cfg)?;
    let c78 = m6m::build_m6m(&fw, &pack, &root.join("firmware/m6m"), &work, &cfg)?;
    let pkg = package::build(&fw, &fw[0x80..CameraModel::Dp2m.s2_off()], &firm, &c78, &cfg)?;
    let arm_rows = bench_arm9_hooks(&pkg, &work.join("m6m.syms"))?;
    let _ = fs::remove_dir_all(&work);

    let m5_rows = bench_m5_captures(&firm)?;
    let lut1d = measure_lut1d_packing_error(stock_s2, &pack);
    let seams = measure_scatter_seams(&firm)?;

    let mut md = String::from("# Merrill Firmware Benchmarks (DP2M)\n\n## ARM946E-S Hot Hooks\n\n");
    let _ = writeln!(md, "| Hook / Path | Insns | Notes |\n|---|---:|---|");
    for r in &arm_rows {
        let _ = writeln!(md, "| `{}` | {} | {} |", r.label, r.insns, r.notes);
    }

    let _ = writeln!(md, "\n## FR80 M5 Capture Pipelines (14.8 MP)\n");
    let _ = writeln!(
        md,
        "| Profile | Drv Insns | Insns/Pair | SRAM | SDRAM | NOR | WCyc/Pair | Total (M) | Est. Delta | Est. Wall |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    for r in &m5_rows {
        let wcyc = weighted_cyc_per_pair(r.insns_per_pair, r.sram_per_pair, r.sdram_per_pair, r.rom_per_pair);
        let (delta_s, wall_s) = if r.insns_per_pair > 0.0 {
            let d = (wcyc * FULL_RES_PAIRS / 1e6) / FR80_CPU_MHZ;
            (format!("+{d:.2} s"), format!("{:.2} s", HW_STOCK_BASE_SECS + d))
        } else {
            ("+0.00 s".to_owned(), format!("{HW_STOCK_BASE_SECS:.2} s"))
        };
        let _ = writeln!(
            md,
            "| {} | {} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {:.1} | {} | {} |",
            r.label, r.driver_insns, r.insns_per_pair, r.sram_per_pair, r.sdram_per_pair, r.rom_per_pair,
            wcyc, r.full_res_m_insns, delta_s, wall_s
        );
    }

    let _ = writeln!(md, "\n## 1D LUT Packing Error (512 B vs 4096 B)\n");
    let _ = writeln!(
        md,
        "| LUTs | Entries | Max LSB | RMS LSB | Non-Zero | Worst |\n|---:|---:|---:|---:|---:|---|\n\
         | {} | {} | {} | {:.4} | {:.2}% | `{}` |",
        lut1d.lut_count, lut1d.total_entries, lut1d.max_lsb_err, lut1d.rms_lsb_err, lut1d.nonzero_err_pct, lut1d.worst_lut_name
    );

    let _ = writeln!(md, "\n## Scatter MCU Seam Discontinuity (ideal 1.00x)\n");
    let _ = writeln!(
        md,
        "| Mode | Y 8x8 | Y 16x16 | Cb 16x16 | Cr 8x8 | Cr 16x16 | Y max16 | Cr max16 | maxCb | maxCr |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
    );
    for s in &seams {
        let _ = writeln!(
            md,
            "| {} | {:.3}x | {:.3}x | {:.3}x | {:.3}x | {:.3}x | {} | {} | {} | {} |",
            s.label, s.y_ratio_8x8, s.y_ratio_16x16, s.cb_ratio_16x16, s.cr_ratio_8x8, s.cr_ratio_16x16,
            s.y_max_edge_step_16, s.cr_max_edge_step_16, s.max_cb_dev, s.max_cr_dev
        );
    }

    print!("{md}");
    if let Some(p) = a.md {
        crate::write(&p, md.as_bytes())?;
        eprintln!("wrote benchmark report -> {}", p.display());
    }
    Ok(())
}
