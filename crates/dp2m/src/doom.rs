//! standalone SD-loaded DOOM.BIN (D2AP v1 @ 0xA1CC0000) builder

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::elf::{self, Elf};
use crate::m6m::{run_cmd, run_parallel};

pub const APP_LOAD_VA: u32 = 0xA1CC_0000;
pub const APP_LIMIT_VA: u32 = 0xA1E0_0000;

const DOOMGENERIC_CORE: &[&str] = &[
    "dummy.c", "am_map.c", "doomdef.c", "doomstat.c", "dstrings.c", "d_event.c",
    "d_items.c", "d_iwad.c", "d_loop.c", "d_main.c", "d_mode.c", "d_net.c",
    "f_finale.c", "f_wipe.c", "g_game.c", "hu_lib.c", "hu_stuff.c", "info.c",
    "i_cdmus.c", "i_endoom.c", "i_joystick.c", "i_scale.c", "i_sound.c",
    "i_system.c", "i_timer.c", "memio.c", "m_argv.c", "m_bbox.c", "m_cheat.c",
    "m_config.c", "m_controls.c", "m_menu.c", "m_misc.c", "m_random.c", "p_ceilng.c",
    "p_doors.c", "p_enemy.c", "p_floor.c", "p_inter.c", "p_lights.c", "p_map.c",
    "p_maputl.c", "p_mobj.c", "p_plats.c", "p_pspr.c", "p_saveg.c", "p_setup.c",
    "p_sight.c", "p_spec.c", "p_switch.c", "p_telept.c", "p_tick.c", "p_user.c",
    "r_bsp.c", "r_data.c", "r_draw.c", "r_main.c", "r_plane.c", "r_segs.c",
    "r_sky.c", "r_things.c", "sha1.c", "sounds.c", "statdump.c", "st_lib.c",
    "st_stuff.c", "s_sound.c", "tables.c", "v_video.c", "wi_stuff.c", "w_checksum.c",
    "w_file.c", "w_main.c", "w_wad.c", "z_zone.c",
];

const DP2M_DOOM_SRCS: &[&str] = &["rt.c", "fixed.c", "libc.c", "wfile.c", "video.c", "main.c"];

const HOT_ARM_UNITS: &[&str] = &[
    "rt.c", "fixed.c", "video.c", "main.c", "r_bsp.c", "r_data.c", "r_draw.c", "r_main.c",
    "r_plane.c", "r_segs.c", "r_things.c", "p_map.c", "p_maputl.c", "p_mobj.c", "p_sight.c",
    "w_wad.c", "z_zone.c",
];

pub fn resolve_doomgeneric_dir(root: &Path, explicit: Option<&Path>) -> Result<PathBuf, String> {
    let mut cands = Vec::new();
    if let Some(p) = explicit {
        cands.push(p.to_path_buf());
    }
    if let Ok(env_p) = env::var("DOOMGENERIC_DIR") {
        cands.push(PathBuf::from(env_p));
    }
    cands.push(root.join("vendor/doomgeneric/doomgeneric"));
    cands.push(root.join("vendor/doomgeneric"));

    for c in cands {
        if c.join("d_main.c").is_file() {
            return Ok(c);
        }
        let sub = c.join("doomgeneric");
        if sub.join("d_main.c").is_file() {
            return Ok(sub);
        }
    }
    Err("could not locate doomgeneric sources (pass --doomgeneric <dir> or set DOOMGENERIC_DIR)".into())
}

pub fn build_doom(root: &Path, dg_dir: &Path, out_dir: &Path, warp_e1m1: bool) -> Result<PathBuf, String> {
    let doom_src = root.join("firmware/doom");
    let shared_include = root.join("include");
    let work = out_dir.join("doom");
    fs::create_dir_all(&work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;

    let mut jobs: Vec<(PathBuf, PathBuf, bool)> = Vec::with_capacity(DOOMGENERIC_CORE.len() + DP2M_DOOM_SRCS.len());
    for &name in DP2M_DOOM_SRCS {
        jobs.push((doom_src.join(name), work.join(format!("dp2m_{name}.o")), true));
    }
    for &name in DOOMGENERIC_CORE {
        jobs.push((dg_dir.join(name), work.join(format!("dg_{name}.o")), false));
    }

    let objs = run_parallel(jobs.len(), |i| {
        let (src, obj, strict) = &jobs[i];
        let fname = src.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let mut cmd = Command::new("clang");
        cmd.args([
            "--target=armeb-none-eabi", "-mcpu=arm946e-s", "-mfloat-abi=soft", "-mno-unaligned-access",
            "-std=gnu99", "-fsigned-char", "-ffreestanding", "-fno-builtin", "-fno-stack-protector",
            "-fno-common", "-nostdlibinc", "-ffunction-sections", "-fdata-sections",
            "-DCMAP256", "-DDOOMGENERIC_RESX=320", "-DDOOMGENERIC_RESY=200",
        ]);
        if HOT_ARM_UNITS.contains(&fname) {
            cmd.args(["-marm", "-O2"]);
        } else {
            cmd.args(["-mthumb", "-Os"]);
        }
        if *strict {
            cmd.args(["-Wall", "-Wextra", "-Werror"]);
        } else {
            cmd.arg("-w");
        }
        cmd.arg("-isystem")
            .arg(doom_src.join("include"))
            .arg("-I")
            .arg(&doom_src)
            .arg("-I")
            .arg(&shared_include)
            .arg("-I")
            .arg(dg_dir)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj);
        run_cmd(&mut cmd, &format!("clang {}", src.display()))?;
        Ok(obj.clone())
    })?;

    let (mut bin, bss_end) = link_app(&work, &doom_src.join("doom.ld"), "doom", "DOOM.BIN", &objs)?;
    if warp_e1m1 {
        let old_flags = u32::from_be_bytes(bin[24..28].try_into().expect("4-byte flags"));
        bin[24..28].copy_from_slice(&(old_flags | 1).to_be_bytes());
    }

    let entry_va = u32::from_be_bytes(bin[12..16].try_into().expect("4-byte entry"));
    let out_bin = write_app(out_dir, "DOOM.BIN", &bin, bss_end)?;
    println!("  Entry : {entry_va:#010x}{}", if warp_e1m1 { " (flags=warp E1M1)" } else { "" });
    Ok(out_bin)
}

fn link_app(work: &Path, ld: &Path, stem: &str, name: &str, objs: &[PathBuf]) -> Result<(Vec<u8>, u32), String> {
    let elf_path = work.join(format!("{stem}.elf"));
    let mut link = Command::new("ld.lld");
    link.arg("-T")
        .arg(ld)
        .args(["--gc-sections", "--no-undefined", "-Map"])
        .arg(work.join(format!("{stem}.map")))
        .arg("-o")
        .arg(&elf_path)
        .args(objs);
    run_cmd(&mut link, &format!("ld.lld {name}"))?;

    let elf_bytes = fs::read(&elf_path).map_err(|e| format!("read {}: {e}", elf_path.display()))?;
    let elf = Elf::parse(&elf_bytes)?;
    let image_end = elf.symbol("__image_end").ok_or_else(|| format!("{stem}.elf missing __image_end"))?.value;
    let bss_end = elf.symbol("__bss_end").ok_or_else(|| format!("{stem}.elf missing __bss_end"))?.value;
    if image_end <= APP_LOAD_VA || bss_end < image_end || bss_end > APP_LIMIT_VA {
        return Err(format!("{name} layout out of arena: load={APP_LOAD_VA:#x} image_end={image_end:#x} bss_end={bss_end:#x}"));
    }

    let img_len = (image_end - APP_LOAD_VA) as usize;
    if img_len < 32 {
        return Err(format!("{name} image too small for D2AP header: {img_len} B"));
    }
    let mut bin = vec![0u8; img_len];
    for sec in elf.sections.iter().filter(|s| s.flags & elf::SHF_ALLOC != 0 && s.kind != elf::SHT_NOBITS && s.size > 0) {
        if sec.addr < APP_LOAD_VA || sec.addr.saturating_add(sec.size) > image_end {
            return Err(format!("section {} @ {:#x} outside {name} image", sec.name, sec.addr));
        }
        let off = (sec.addr - APP_LOAD_VA) as usize;
        bin[off..off + sec.data.len()].copy_from_slice(sec.data);
    }
    Ok((bin, bss_end))
}

fn write_app(out_dir: &Path, name: &str, bin: &[u8], bss_end: u32) -> Result<PathBuf, String> {
    let image_end = APP_LOAD_VA + bin.len() as u32;
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;
    let out_bin = out_dir.join(name);
    fs::write(&out_bin, bin).map_err(|e| format!("write {}: {e}", out_bin.display()))?;

    println!("Built {} ({} B):", out_bin.display(), bin.len());
    println!(
        "  Arena : {APP_LOAD_VA:#010x}..{image_end:#010x} image ({:.1} KB), .bss..{bss_end:#010x} ({:.1} KB), headroom {:.1} KB",
        bin.len() as f64 / 1024.0,
        (bss_end - image_end) as f64 / 1024.0,
        (APP_LIMIT_VA - bss_end) as f64 / 1024.0,
    );
    Ok(out_bin)
}

/// calibration dump applet (`firmware/rescue`). the camera only looks for `DOOM.BIN`, so it takes that name
pub fn build_rescue(root: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let work = out_dir.join("rescue");
    fs::create_dir_all(&work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    let (src, obj) = (root.join("firmware/rescue/rescue.c"), work.join("rescue.o"));
    let mut cmd = Command::new("clang");
    cmd.args([
        "--target=armeb-none-eabi", "-mcpu=arm946e-s", "-mfloat-abi=soft", "-mno-unaligned-access", "-mthumb", "-Os",
        "-std=gnu11", "-ffreestanding", "-fno-builtin", "-fno-stack-protector", "-fno-common", "-nostdlibinc",
        "-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror", "-I",
    ])
    .arg(root.join("firmware/doom"))
    .arg("-I")
    .arg(root.join("include"))
    .arg("-c")
    .arg(&src)
    .arg("-o")
    .arg(&obj);
    run_cmd(&mut cmd, &format!("clang {}", src.display()))?;
    let (bin, bss_end) = link_app(&work, &root.join("firmware/rescue/rescue.ld"), "rescue", "rescue applet", &[obj])?;
    write_app(out_dir, "DOOM.BIN", &bin, bss_end)
}
