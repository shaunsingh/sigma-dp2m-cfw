//! standalone SD-loaded DOOM.BIN (D2AP v1 @ 0xA1CC0000) builder

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use dp2m_emu::image::Image;

use crate::elf::{self, Elf};
use crate::m5;
use crate::m6m::model::ModelSpec;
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

    let mut syms = String::new();
    for s in elf.symbols.iter().filter(|s| !s.name.is_empty() && (APP_LOAD_VA..APP_LIMIT_VA).contains(&s.value)) {
        let kind = if s.info & 0x0F == elf::STT_OBJECT { 'D' } else { 'T' };
        let _ = writeln!(syms, "{:08x} {:6} {} {kind}", s.value, s.size, s.name);
    }
    fs::write(work.join(format!("{stem}.syms")), syms).map_err(|e| format!("write {stem}.syms: {e}"))?;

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

fn compile_rescue(root: &Path, src: &Path, work: &Path, extra: &[&str]) -> Result<PathBuf, String> {
    let obj = work.join(src.with_extension("o").file_name().expect("source filename"));
    let mut cmd = Command::new("clang");
    cmd.args([
        "--target=armeb-none-eabi", "-mcpu=arm946e-s", "-mfloat-abi=soft", "-mno-unaligned-access", "-mthumb", "-Os",
        "-std=gnu11", "-ffreestanding", "-fno-builtin", "-fno-stack-protector", "-fno-common", "-nostdlibinc",
        "-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror", "-I",
    ])
    .arg(root.join("firmware/doom"))
    .arg("-I")
    .arg(root.join("include"))
    .args(extra)
    .arg("-c")
    .arg(src)
    .arg("-o")
    .arg(&obj);
    run_cmd(&mut cmd, &format!("clang {}", src.display()))?;
    Ok(obj)
}

/// calibration dump applet (`firmware/rescue`). the camera only looks for `DOOM.BIN`, so it takes that name
pub fn build_rescue(root: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let work = out_dir.join("rescue");
    fs::create_dir_all(&work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    let obj = compile_rescue(root, &root.join("firmware/rescue/rescue.c"), &work, &[])?;
    let (bin, bss_end) = link_app(&work, &root.join("firmware/rescue/rescue.ld"), "rescue", "rescue applet", &[obj])?;
    write_app(out_dir, "DOOM.BIN", &bin, bss_end)
}

/// what `firmware/rescue/install.c` brings along, no calibration & no custom WB
const M5_PART: [std::ops::RangeInclusive<u32>; 2] = [0x04..=0x0F, 0x48..=0x7F];

/// `rs_step` in rescue.fr80, where it compares w/ `SEC_KEY`. the 1st builds w/ a rescue program don't have that: it starts
/// through sector `0x78`, but can't move the reset vector on from there & refuses the core for good
const RESCUE_STEPS: [u8; 6] = [0xC1, 0x0B, 0xC6, 0x81, 0xAA, 0x17];

/// package -> its M6M part on its own (stock's updater leaves the M5 alone w/ that one) & an applet that puts the M5's in
/// & hands the other one to stock's updater, if it's on the card as well
pub fn build_installer(root: &Path, package: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let raw = fs::read(package).map_err(|e| format!("read {}: {e}", package.display()))?;
    let img = Image::from_bytes(raw.clone())?;
    let model = img.model;
    if raw.len() != model.pkg_len() {
        return Err(format!("{}: not a {} package", package.display(), model.name()));
    }
    let firm = &raw[model.s2_off()..model.s3_off()];
    if m5::stored_checksum(firm) != m5::m5_checksum(firm) {
        return Err(format!("{}: M5 checksum doesn't match", package.display()));
    }
    let sector = |s: u32| &firm[((s << 16) - m5::DELTA) as usize..][..0x1_0000];
    if sector(8)[0x2B88..0x2B8C] == [0; 4] || sector(0xF)[0xFFFC..] != [0, 0x48, 0x2B, 0x88] {
        return Err(format!("{}: its M5 has no start-up check, build a newer one", package.display()));
    }
    if !sector(8).windows(6).any(|w| w == RESCUE_STEPS) {
        return Err(format!("{}: its rescue program can't finish a 1st install, take a newer build", package.display()));
    }

    let work = out_dir.join("installer");
    fs::create_dir_all(&work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    let put = |name: &str, s: String| fs::write(work.join(name), s).map_err(|e| format!("write {name}: {e}"));
    let spec = ModelSpec::for_model(model);
    put("model.h", spec.emit_model_h())?;
    put("stock.S", spec.emit_stock_s())?;
    let (m6m, inc) = (root.join("firmware/m6m"), work.to_string_lossy().into_owned());
    let m6m = m6m.to_string_lossy();
    // stock's functions are out of a BL's reach
    let file = format!("-DM6M_FILE=\"{}\"", model.m6m_filename());
    let extra = ["-I", &m6m, "-I", &inc, "-mlong-calls", &file];
    let app = compile_rescue(root, &root.join("firmware/rescue/install.c"), &work, &extra)?;
    let stock = compile_rescue(root, &work.join("stock.S"), &work, &[])?;

    // the applet looks if stock's functions are where it thinks they are
    let (app_elf, stock_elf) = (read(&app)?, read(&stock)?);
    let (used, stock_elf) = (Elf::parse(&app_elf)?, Elf::parse(&stock_elf)?);
    let mut sig = String::from("// generated by dp2m; do not edit\n#include <stdint.h>\nstruct sig { uint32_t va; uint16_t h[4]; };\nextern const struct sig stock_sig[];\nextern const uint32_t stock_sigs;\nconst struct sig stock_sig[] = {\n");
    let mut n = 0;
    for s in used.symbols.iter().filter(|s| s.shndx == 0 && s.name.starts_with("stock_") && !["stock_sig", "stock_sigs"].contains(&&*s.name)) {
        let va = stock_elf.symbol(&s.name).ok_or_else(|| format!("{}: unknown stock function", s.name))?.value & !1;
        let h: Vec<_> = (0..4).map(|i| format!("{:#06x}", img.u16(va + 2 * i))).collect();
        let _ = writeln!(sig, "    {{ {va:#010x}, {{ {} }} }}, // {}", h.join(", "), s.name);
        n += 1;
    }
    let _ = writeln!(sig, "}};\nconst uint32_t stock_sigs = {n};");
    put("sig.c", sig)?;
    let sig = compile_rescue(root, &work.join("sig.c"), &work, &[])?;
    let (mut bin, bss_end) = link_app(&work, &root.join("firmware/rescue/rescue.ld"), "installer", "installer", &[app, stock, sig])?;
    if n == 0 {
        return Err("installer calls no stock function".into());
    }

    let sectors = || M5_PART.into_iter().flatten().map(sector);
    let stem = package.file_stem().unwrap_or_default().to_string_lossy();
    let mut part = b"M5SE\0\0\0\x02".to_vec();
    part.extend(stem.to_ascii_uppercase().bytes().filter(|b| (0x20..0x7F).contains(b)).chain(std::iter::repeat(0)).take(23));
    part.push(0);
    part.extend(sectors().flat_map(|s| crc32fast::hash(s).to_be_bytes()));
    part.extend(crc32fast::hash(&raw[model.s3_off()..]).to_be_bytes());
    part.extend(crc32fast::hash(&part).to_be_bytes());
    let app_len = bin.len();
    bin.extend(part);
    sectors().for_each(|s| bin.extend(s));

    let app = out_dir.join("DOOM.BIN");
    fs::write(&app, &bin).map_err(|e| format!("write {}: {e}", app.display()))?;
    let m6m = out_dir.join(model.m6m_filename());
    fs::write(&m6m, &raw[model.s3_off()..]).map_err(|e| format!("write {}: {e}", m6m.display()))?;
    println!("Built {} ({app_len} B applet, .bss..{bss_end:#010x}, {} sectors) & {}", app.display(), sectors().count(), m6m.display());
    Ok(app)
}

fn read(p: &Path) -> Result<Vec<u8>, String> {
    fs::read(p).map_err(|e| format!("read {}: {e}", p.display()))
}
