//! M6M ARM946E-S BE image builder & hook patcher

pub mod audit;
mod codegen;
pub(crate) mod model;

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use dp2m_emu::image::CameraModel;

use crate::config::Config;
use crate::elf::{self, Elf};
use crate::pack::FilmPack;
use model::{ITCM, ModelSpec, RAM};

pub use dp2m_emu::image::C78_LEN;
const S3_IN_C78: usize = 0x0002_0000;
const VA_BASE: u32 = 0xA000_0000;
const DP2M_APP_LOAD_VA: u32 = 0xA1CC_0000;

/// S3 image (`C7xFRM.bin[0x20000..]`) addressed by VA
pub type S3 = [u8];

const UPDATER_BANNER_ORIG: &[(&[u8], &[u8])] = &[
    (b"M6M5 Both Debug Write.\0\0", b"dp2m-fw (M6M + M5)"),
    (b"M6M Only Debug Write.\0\0\0", b"dp2m-fw (M6M)"),
    (b"M5 Only Debug Write.\0\0\0\0", b"dp2m-fw (M5)"),
];

const SCREEN_SYMS: &[&str] = &[
    "doom_screen",
    "focus_screen",
    "overlay_screen",
    "lv_settings_screen",
    "lens_shutter_screen",
    "iq_screen",
    "fbrk_screen",
    "ael_custom_screen",
    "cm_filter_screen",
    "lutimp_screen",
    "disp_power_screen",
    "wb_screen",
];

const HOOK_CALL: u32 = 1;
const HOOK_BL: u32 = 2;
const HOOK_WORD: u32 = 3;
const HOOK_HALF: u32 = 4;
const HOOK_ARM_CALL: u32 = 5;

fn s3_off(va: u32) -> usize {
    (va - VA_BASE) as usize
}

pub fn read(s3: &S3, va: u32, n: usize) -> &[u8] {
    &s3[s3_off(va)..s3_off(va) + n]
}

pub fn read_u32s<const N: usize>(s3: &S3, va: u32) -> [u32; N] {
    std::array::from_fn(|i| u32::from_be_bytes(read(s3, va + 4 * i as u32, 4).try_into().expect("4-byte BE")))
}

fn write(s3: &mut S3, va: u32, data: &[u8]) {
    s3[s3_off(va)..s3_off(va) + data.len()].copy_from_slice(data);
}

fn be32(s3: &S3, va: u32) -> u32 {
    read_u32s::<1>(s3, va)[0]
}

pub(crate) fn thumb_bl(src: u32, dst: u32) -> Result<[u8; 4], String> {
    let d = dst as i64 - (src as i64 + 4);
    if !(-(1 << 22)..(1 << 22)).contains(&d) || d & 1 != 0 {
        return Err(format!("BL {src:#x} -> {dst:#x} out of range or unaligned"));
    }
    Ok((0xF000_F800 | (((d >> 12) as u32 & 0x7FF) << 16) | ((d >> 1) as u32 & 0x7FF)).to_be_bytes())
}

/// callee of a Thumb BL/BLX pair (BLX targets are word-aligned ARM)
pub(crate) fn thumb_call_target(src: u32, w: u32) -> Option<u32> {
    let (hi, lo) = (w >> 16, w & 0xFFFF);
    if hi & 0xF800 != 0xF000 || !matches!(lo & 0xF800, 0xF800 | 0xE800) {
        return None;
    }
    let off = ((((hi & 0x7FF) << 12) | ((lo & 0x7FF) << 1)) as i32) << 9 >> 9;
    let t = (src + 4).wrapping_add(off as u32);
    Some(if lo & 0xF800 == 0xE800 { t & !3 } else { t })
}

fn arm_bl(src: u32, dst: u32) -> Result<[u8; 4], String> {
    let d = dst as i64 - (src as i64 + 8);
    if !(-(1 << 25)..(1 << 25)).contains(&d) || src & 3 != 0 || dst & 3 != 0 {
        return Err(format!("ARM BL {src:#x} -> {dst:#x} out of range or unaligned"));
    }
    Ok((0xEB00_0000 | (((d >> 2) as u32) & 0x00FF_FFFF)).to_be_bytes())
}

fn arm_bl_target(src: u32, w: u32) -> Option<u32> {
    if (w & 0xFF00_0000) != 0xEB00_0000 {
        return None;
    }
    let off = (((w & 0x00FF_FFFF) as i32) << 8) >> 6;
    Some(src.wrapping_add(8).wrapping_add(off as u32))
}

pub(crate) fn run_cmd(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{what}: {e} (needs clang & ld.lld on PATH)"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{what} failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

pub(crate) fn run_parallel<T: Send>(
    count: usize,
    job: impl Fn(usize) -> Result<T, String> + Sync,
) -> Result<Vec<T>, String> {
    let n = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(count.max(1));
    if n <= 1 {
        return (0..count).map(job).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<Result<T, String>>>> =
        std::iter::repeat_with(|| std::sync::Mutex::new(None)).take(count).collect();
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= count {
                    break;
                }
                *results[i].lock().expect("slot lock") = Some(job(i));
            });
        }
    });
    results
        .into_iter()
        .map(|slot| slot.into_inner().expect("slot lock").expect("slot filled"))
        .collect()
}

pub(crate) struct Toolchain<'a> {
    pub(crate) src: &'a Path,
    pub(crate) work: &'a Path,
}

impl Toolchain<'_> {
    pub(crate) fn compile(&self, file: &Path) -> Result<PathBuf, String> {
        let rel = file
            .strip_prefix(self.src)
            .unwrap_or_else(|_| Path::new(file.file_name().expect("source filename")));
        let obj = self.work.join(rel).with_extension("o");
        if let Some(parent) = obj.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut cmd = Command::new("clang");
        cmd.args(["--target=armeb-none-eabi", "-mcpu=arm946e-s", "-mthumb", "-Oz", "-std=c11"])
            .args(["-ffreestanding", "-fno-builtin", "-fno-stack-protector", "-fno-common", "-fomit-frame-pointer"])
            .args(["-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror"])
            .arg("-I")
            .arg(self.src)
            .arg("-I")
            .arg(self.src.join("../../include"))
            .arg("-I")
            .arg(self.work)
            .arg("-c")
            .arg(file)
            .arg("-o")
            .arg(&obj);
        run_cmd(&mut cmd, &format!("clang {}", file.display()))?;
        Ok(obj)
    }

    fn link(&self, spec: &ModelSpec, objs: &[PathBuf]) -> Result<Vec<u8>, String> {
        fs::write(self.work.join("regions.ld"), spec.emit_regions_ld()).map_err(|e| e.to_string())?;
        let elf = self.work.join("m6m.elf");
        run_cmd(
            Command::new("ld.lld")
                .arg("-L")
                .arg(self.work)
                .arg("-T")
                .arg(self.src.join("m6m.ld"))
                .args(["--gc-sections", "--no-undefined", "--orphan-handling=error", "-Map"])
                .arg(self.work.join("m6m.map"))
                .arg("-o")
                .arg(&elf)
                .args(objs),
            "ld.lld",
        )?;
        fs::read(&elf).map_err(|e| format!("read {}: {e}", elf.display()))
    }
}

pub fn build_m6m(fw_raw: &[u8], pack: &FilmPack, src: &Path, work: &Path, cfg: &Config) -> Result<Vec<u8>, String> {
    let model = CameraModel::from_pkg_bytes(fw_raw)
        .ok_or_else(|| "stock firmware is not a Merrill (DP1M/DP2M/DP3M) package".to_owned())?;
    let spec = ModelSpec::for_model(model);
    let st = spec.stock();
    let s3_off = model.s3_off();
    if fw_raw.len() < s3_off + C78_LEN || &fw_raw[s3_off..s3_off + 8] != b"FUJITSU!" {
        return Err(format!("{} package has no M6M {} image at {s3_off:#x}", model.name(), model.m6m_filename()));
    }
    let stock = &fw_raw[s3_off..s3_off + C78_LEN];
    let mut c78 = stock.to_vec();
    let stock_s3 = &stock[S3_IN_C78..];

    let g = codegen::generate(stock_s3, spec, pack, cfg)?;
    fs::create_dir_all(work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    fs::write(work.join("model.h"), spec.emit_model_h()).map_err(|e| e.to_string())?;
    fs::write(work.join("stock.S"), spec.emit_stock_s()).map_err(|e| e.to_string())?;
    fs::write(work.join("catalog.h"), &g.header).map_err(|e| e.to_string())?;
    fs::write(work.join("catalog.c"), &g.source).map_err(|e| e.to_string())?;

    let tc = Toolchain { src, work };
    let mut sources = Vec::new();
    let mut stack = vec![src.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let p = entry.map_err(|e| e.to_string())?.path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "S")) {
                sources.push(p);
            }
        }
    }
    sources.sort();
    sources.push(work.join("stock.S"));
    sources.push(work.join("catalog.c"));
    let objs = run_parallel(sources.len(), |i| tc.compile(&sources[i]))?;
    let image = tc.link(spec, &objs)?;
    let elf = Elf::parse(&image)?;

    let s3 = &mut c78[S3_IN_C78..];
    let mut used = Vec::new();
    let mut itcm_used = 0u32;
    for sec in elf.sections.iter().filter(|s| s.flags & elf::SHF_ALLOC != 0 && s.size > 0) {
        let vma_lo = sec.addr;
        let vma_hi = vma_lo.checked_add(sec.size).ok_or_else(|| format!("{} VMA range overflows", sec.name))?;
        if sec.kind == elf::SHT_NOBITS {
            if vma_lo < RAM.0 || vma_hi > RAM.1 || vma_hi > DP2M_APP_LOAD_VA {
                return Err(format!("{} {vma_lo:#x}..{vma_hi:#x} outside payload .bss budget (max {DP2M_APP_LOAD_VA:#x})", sec.name));
            }
            continue;
        }
        let lma_lo = sec.lma;
        let lma_hi = lma_lo.checked_add(sec.size).ok_or_else(|| format!("{} LMA range overflows", sec.name))?;
        let region = spec
            .regions
            .iter()
            .find(|r| lma_lo >= r.1 && lma_hi <= r.2)
            .ok_or_else(|| format!("{} LMA {lma_lo:#x}..{lma_hi:#x} outside payload regions", sec.name))?;
        if vma_lo != lma_lo {
            if vma_lo < ITCM.0 || vma_hi > ITCM.1 {
                return Err(format!("overlay section {} VMA {vma_lo:#x}..{vma_hi:#x} outside ITCM {:#x}..{:#x}", sec.name, ITCM.0, ITCM.1));
            }
            if sec.flags & elf::SHF_EXECINSTR == 0 {
                return Err(format!("non-executable section {} placed in ITCM", sec.name));
            }
            itcm_used += sec.size;
        }
        if sec.flags & elf::SHF_EXECINSTR != 0 && vma_lo < 0xA00B_8000 && vma_hi > 0xA007_0000 {
            return Err(format!("executable section {} VMA {vma_lo:#x}..{vma_hi:#x} overlaps simulator HLE stub range 0xA0070000..0xA00B8000", sec.name));
        }
        used.push((region.0, sec.size));
        write(s3, lma_lo, sec.data);
    }

    let ret0 = elf.symbol("dp2m_ret0").ok_or("payload lacks dp2m_ret0")?.value;
    let screen_targets: Vec<u32> = SCREEN_SYMS
        .iter()
        .enumerate()
        .map(|(i, &name)| match elf.symbol(name) {
            Some(sym) => Ok(sym.value),
            None if i == 0 => Ok(ret0),
            None => Err(format!("payload lacks {name}")),
        })
        .collect::<Result<_, _>>()?;
    for (idx, slot) in (st.dead_screen_slots.0..st.dead_screen_slots.1).step_by(4).enumerate() {
        let old = be32(stock_s3, slot);
        if !(spec.regions[0].1..spec.regions[0].2).contains(&(old & !1)) {
            return Err(format!("screen vtable {slot:#x} = {old:#x} is not a reclaimed factory screen"));
        }
        let target = screen_targets.get(idx).copied().unwrap_or(ret0);
        write(s3, slot, &(target | 1).to_be_bytes());
    }
    let eos_reg = spec.regions.iter().find(|r| r.0 == "EOS").ok_or("model spec lacks EOS region")?;
    let eos_old = be32(stock_s3, spec.eos_screen_slot);
    if !(eos_reg.1..eos_reg.2).contains(&(eos_old & !1)) {
        return Err(format!("EOS screen vtable {:#x} = {eos_old:#x} is not inside EOS region", spec.eos_screen_slot));
    }
    write(s3, spec.eos_screen_slot, &(ret0 | 1).to_be_bytes());

    let section = elf.section(".dp2m.hooks").ok_or("payload has no .dp2m.hooks")?;
    let (hooks, partial) = section.data.as_chunks::<16>();
    if hooks.is_empty() || !partial.is_empty() {
        return Err("expected nonempty .dp2m.hooks with 16-byte records".into());
    }
    for h in hooks {
        let [kind, site, target, expect] =
            std::array::from_fn(|i| u32::from_be_bytes(h[4 * i..4 * i + 4].try_into().expect("4-byte hook word")));
        let width = if kind == HOOK_HALF { 2 } else { 4 };
        if site & 1 != 0 || site < VA_BASE || (site - VA_BASE) as usize > s3.len() - width {
            return Err(format!("hook {kind} @ {site:#010x} is unaligned or outside S3"));
        }
        let cur = if kind == HOOK_HALF {
            u32::from(u16::from_be_bytes(read(s3, site, 2).try_into().expect("2-byte half")))
        } else {
            be32(s3, site)
        };
        let ok = match kind {
            HOOK_CALL => thumb_call_target(site, cur) == Some(expect & !1),
            HOOK_ARM_CALL => site.is_multiple_of(4) && arm_bl_target(site, cur) == Some(expect),
            HOOK_BL | HOOK_WORD | HOOK_HALF => cur == expect,
            _ => return Err(format!("unknown hook kind {kind} @ {site:#x}")),
        };
        if !ok {
            return Err(format!("hook {kind} @ {site:#010x}: stock {cur:#010x} != expected {expect:#010x}"));
        }
        match kind {
            HOOK_CALL | HOOK_BL => write(s3, site, &thumb_bl(site, target & !1)?),
            HOOK_ARM_CALL => {
                if target & 1 != 0 {
                    return Err(format!("ARM hook @ {site:#010x} target {target:#010x} is Thumb"));
                }
                write(s3, site, &arm_bl(site, target)?);
            }
            HOOK_WORD => write(s3, site, &target.to_be_bytes()),
            _ => write(s3, site, &(target as u16).to_be_bytes()),
        }
    }

    let (major, minor) = cfg.version_pair_for(model)?;
    let (smaj, smin) = model.stock_version();
    if read(s3, st.version_imm, 4) != [0x22, smaj, 0x23, smin] {
        return Err(format!("'Current version' immediates mismatch @ {:#010x}", st.version_imm));
    }
    write(s3, st.version_imm, &[0x22, major, 0x23, minor]);
    for (&va, &(orig, repl)) in st.updater_banners.iter().zip(UPDATER_BANNER_ORIG) {
        if read(s3, va, orig.len()) != orig {
            return Err(format!("updater banner mismatch @ {va:#010x}"));
        }
        let mut slot = vec![0; orig.len()];
        slot[..repl.len()].copy_from_slice(repl);
        write(s3, va, &slot);
    }

    let mut syms = String::new();
    for s in &elf.symbols {
        let alloc = elf.sections.get(s.shndx as usize).is_some_and(|sec| (sec.flags & elf::SHF_ALLOC) != 0);
        if !s.name.is_empty() && (s.value >= VA_BASE || (alloc && (ITCM.0..ITCM.1).contains(&(s.value & !1)))) {
            let kind = if (s.info & 0x0f) == elf::STT_OBJECT { 'D' } else { 'T' };
            let _ = writeln!(syms, "{:08x} {:6} {} {kind}", s.value, s.size, s.name);
        }
    }
    fs::write(work.join("m6m.syms"), syms).map_err(|e| e.to_string())?;

    for (region, lo, hi) in spec.regions {
        let n: u32 = used.iter().filter(|u| u.0 == *region).map(|u| u.1).sum();
        print!("  [M6M {region}] {n}/{} B", hi - lo);
    }
    if itcm_used > 0 {
        print!("  [M6M ITCM] {itcm_used}/{} B", ITCM.1 - ITCM.0);
    }
    println!("\n  [M6M {} payload] {} hooks, {}", model.name(), hooks.len(), g.stats);

    verify_m6m_invariants(&c78, stock, spec)?;
    Ok(c78)
}

fn verify_m6m_invariants(c78: &[u8], stock: &[u8], spec: &ModelSpec) -> Result<(), String> {
    let (s3, st_s3) = (&c78[S3_IN_C78..], &stock[S3_IN_C78..]);
    let st = spec.stock();
    let same = |lo: u32, hi: u32| read(s3, lo, (hi - lo) as usize) == read(st_s3, lo, (hi - lo) as usize);
    for (what, (lo, hi)) in [
        ("Spartan-6 FPGA bitstream", spec.model.fpga()),
        ("live screens 52..55", st.live_screens),
        ("live screen vtable", st.live_vtable),
        ("exception vector source", (st.vector_source, 0xA080_0000)),
    ] {
        if !same(lo, hi) {
            return Err(format!("CRITICAL: {what} modified"));
        }
    }
    if be32(s3, st.shared_literal.0) != st.shared_literal.1 {
        return Err(format!("CRITICAL: shared literal {:#010x} modified", st.shared_literal.0));
    }
    if c78[..S3_IN_C78] != stock[..S3_IN_C78] {
        return Err("CRITICAL: IPL modified".into());
    }
    println!("  [VERIFY M6M {}] FPGA, IPL, vector source, shared literal, live screens & vtable: PASS", spec.model.name());
    Ok(())
}
