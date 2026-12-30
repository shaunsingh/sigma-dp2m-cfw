//! patches sigma's stage-2 updater (bridge M6M): bounded M5 waits, battery check, no false "complete"

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

use dp2m_emu::image::CameraModel;

use crate::elf::{self, Elf};
use crate::m6m::{Toolchain, run_cmd, thumb_bl, thumb_call_target};

/// bridge file offset of the image mapped at `VA_BASE`
const S3_OFF: usize = 0x0002_0000;
const VA_BASE: u32 = 0xA000_0000;
/// Ram_Check code, only called from inside itself in all three bridges
const CAVE_LEN: u32 = 0x190;

/// M5 done poll: `lsls r7, r7, #3` (1000 ms) -> `#4`, `cmp r0, #0x78` -> `#0xF0`; ~2 min -> ~8 min
const POLL_MS: (u16, u16) = (0x00FF, 0x013F);
const POLL_COUNT: (u16, u16) = (0x2878, 0x28F0);

struct BridgeSpec {
    crc32: u32,
    cave: u32,
    /// Thumb unless listed in `ARM_SYMS`
    funcs: [(&'static str, u32); 17],
    /// spare word in the Ram_Check state
    m5_erasing: u32,
    /// halfword stored by the 3.2 V boot check
    boot_mv: u32,
    /// (BL site, stock callee, replacement)
    calls: [(u32, &'static str, &'static str); 6],
    poll_ms: u32,
    poll_count: u32,
}

const ARM_SYMS: [&str; 2] = ["stock_sio_busy", "stock_dly_tsk"];

const fn spec(model: CameraModel) -> BridgeSpec {
    match model {
        CameraModel::Dp1m => BridgeSpec {
            crc32: 0x451A_2743,
            cave: 0xA000_CC6C,
            funcs: [
                ("stock_sio_busy", 0xA007_4874),
                ("stock_dly_tsk", 0xA007_1CBC),
                ("stock_m5_busy", 0xA001_B6AC),
                ("stock_m5_wait_idle", 0xA001_BBBA),
                ("stock_m5_launch", 0xA001_C3CA),
                ("stock_bat_mv", 0xA000_EE44),
                ("stock_bat_soc", 0xA000_EE88),
                ("stock_pwr_hold", 0xA003_E584),
                ("stock_pwr_release", 0xA003_E5B2),
                ("stock_upd_scan", 0xA000_D100),
                ("stock_upd_pkg", 0xA000_D25E),
                ("stock_upd_run", 0xA000_D434),
                ("stock_err_screen", 0xA004_89DE),
                ("stock_ui_lang", 0xA016_63A2),
                ("stock_ui_string", 0xA004_2AE8),
                ("stock_draw_text", 0xA003_F6F0),
                ("stock_osd_show", 0xA003_F952),
            ],
            m5_erasing: 0xA07C_01F4,
            boot_mv: 0xA07E_F6B2,
            calls: calls([0xA001_BBE4, 0xA001_BE00, 0xA001_BE38, 0xA001_B7DC, 0xA016_7D28, 0xA016_7D56]),
            poll_ms: 0xA001_B7E8,
            poll_count: 0xA001_B822,
        },
        CameraModel::Dp2m => BridgeSpec {
            crc32: 0xBA70_16D6,
            cave: 0xA000_CC74,
            funcs: [
                ("stock_sio_busy", 0xA007_48AC),
                ("stock_dly_tsk", 0xA007_1CD4),
                ("stock_m5_busy", 0xA001_B680),
                ("stock_m5_wait_idle", 0xA001_BB8E),
                ("stock_m5_launch", 0xA001_C39E),
                ("stock_bat_mv", 0xA000_EE4C),
                ("stock_bat_soc", 0xA000_EE90),
                ("stock_pwr_hold", 0xA003_E59C),
                ("stock_pwr_release", 0xA003_E5CA),
                ("stock_upd_scan", 0xA000_D108),
                ("stock_upd_pkg", 0xA000_D266),
                ("stock_upd_run", 0xA000_D43C),
                ("stock_err_screen", 0xA004_89F6),
                ("stock_ui_lang", 0xA016_5BAA),
                ("stock_ui_string", 0xA004_2B00),
                ("stock_draw_text", 0xA003_F708),
                ("stock_osd_show", 0xA003_F96A),
            ],
            m5_erasing: 0xA07A_D714,
            boot_mv: 0xA07D_CBCA,
            calls: calls([0xA001_BBB8, 0xA001_BDD4, 0xA001_BE0C, 0xA001_B7B0, 0xA016_7530, 0xA016_755E]),
            poll_ms: 0xA001_B7BC,
            poll_count: 0xA001_B7F6,
        },
        CameraModel::Dp3m => BridgeSpec {
            crc32: 0x8846_BE86,
            cave: 0xA000_CE54,
            funcs: [
                ("stock_sio_busy", 0xA007_49BC),
                ("stock_dly_tsk", 0xA007_1DE4),
                ("stock_m5_busy", 0xA001_B89C),
                ("stock_m5_wait_idle", 0xA001_BDAA),
                ("stock_m5_launch", 0xA001_C5BA),
                ("stock_bat_mv", 0xA000_F028),
                ("stock_bat_soc", 0xA000_F06C),
                ("stock_pwr_hold", 0xA003_E75C),
                ("stock_pwr_release", 0xA003_E78A),
                ("stock_upd_scan", 0xA000_D2E8),
                ("stock_upd_pkg", 0xA000_D442),
                ("stock_upd_run", 0xA000_D618),
                ("stock_err_screen", 0xA004_8BA0),
                ("stock_ui_lang", 0xA016_5C7E),
                ("stock_ui_string", 0xA004_2CC0),
                ("stock_draw_text", 0xA003_F8C8),
                ("stock_osd_show", 0xA003_FB2A),
            ],
            m5_erasing: 0xA07A_D814,
            boot_mv: 0xA07D_CCCA,
            calls: calls([0xA001_BDD4, 0xA001_BFF0, 0xA001_C028, 0xA001_B9CC, 0xA016_7654, 0xA016_7682]),
            poll_ms: 0xA001_B9D8,
            poll_count: 0xA001_BA12,
        },
    }
}

const fn calls(s: [u32; 6]) -> [(u32, &'static str, &'static str); 6] {
    [
        (s[0], "stock_m5_wait_idle", "m5_wait_idle"),
        (s[1], "stock_m5_wait_idle", "m5_wait_idle"),
        (s[2], "stock_m5_wait_idle", "m5_wait_idle"),
        (s[3], "stock_m5_launch", "m5_launch"),
        (s[4], "stock_upd_run", "upd_stage2"),
        (s[5], "stock_err_screen", "upd_error"),
    ]
}

impl BridgeSpec {
    fn func(&self, name: &str) -> Result<u32, String> {
        self.funcs.iter().find(|f| f.0 == name).map(|f| f.1).ok_or_else(|| format!("bridge spec lacks {name}"))
    }

    fn emit_stock_s(&self) -> String {
        let mut s = String::from("// generated by dp2m; do not edit\n");
        for &(name, va) in &self.funcs {
            let va = if ARM_SYMS.contains(&name) { va } else { va | 1 };
            let _ = writeln!(s, ".globl {name}\n.type {name}, %function\n.set {name}, {va:#010X}");
        }
        for (name, va) in [("m5_erasing", self.m5_erasing), ("stock_boot_mv", self.boot_mv)] {
            let _ = writeln!(s, ".globl {name}\n.set {name}, {va:#010X}");
        }
        s
    }
}

/// stock bridge slice (`pkg[0x80..s2_off]`) -> patched bridge
pub fn build_bridge(fw_raw: &[u8], src: &Path, work: &Path) -> Result<Vec<u8>, String> {
    let model = CameraModel::from_pkg_bytes(fw_raw)
        .ok_or_else(|| "stock firmware is not a Merrill (DP1M/DP2M/DP3M) package".to_owned())?;
    let sp = spec(model);
    let stock = fw_raw.get(0x80..model.s2_off()).ok_or("package has no bridge M6M")?;
    let crc = crc32fast::hash(stock);
    if crc != sp.crc32 {
        return Err(format!("{} bridge M6M CRC-32 {crc:#010x} is not stock ({:#010x})", model.name(), sp.crc32));
    }

    fs::create_dir_all(work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    let put = |name: &str, text: String| fs::write(work.join(name), text).map_err(|e| format!("write {name}: {e}"));
    put("stock.S", sp.emit_stock_s())?;
    put(
        "bridge.ld",
        format!(
            "MEMORY {{ CAVE (rx) : ORIGIN = {:#010X}, LENGTH = {CAVE_LEN:#x} }}\n\
             SECTIONS {{\n  .text : {{ *(.text .text.* .rodata .rodata.*) }} > CAVE\n\
             \x20 .symtab : {{ *(.symtab) }}\n  .strtab : {{ *(.strtab) }}\n  .shstrtab : {{ *(.shstrtab) }}\n\
             \x20 /DISCARD/ : {{ *(.ARM.* .comment .note.*) }}\n}}\n",
            sp.cave
        ),
    )?;
    let tc = Toolchain { src, work };
    let objs = [tc.compile(&src.join("upd.c"))?, tc.compile(&work.join("stock.S"))?];
    let elf_path = work.join("bridge.elf");
    run_cmd(
        Command::new("ld.lld")
            .arg("-T")
            .arg(work.join("bridge.ld"))
            .args(["-e", "upd_stage2", "--no-undefined", "--orphan-handling=error", "-o"])
            .arg(&elf_path)
            .args(&objs),
        "ld.lld bridge",
    )?;
    let image = fs::read(&elf_path).map_err(|e| format!("read {}: {e}", elf_path.display()))?;
    let elf = Elf::parse(&image)?;

    let mut out = stock.to_vec();
    let off = |va: u32| S3_OFF + (va - VA_BASE) as usize;
    let mut used = 0;
    for sec in elf.sections.iter().filter(|s| s.flags & elf::SHF_ALLOC != 0 && s.size > 0) {
        if sec.name != ".text" || sec.addr != sp.cave || sec.size > CAVE_LEN {
            return Err(format!("bridge payload section {} ({:#x}, {} B) does not fit the cave", sec.name, sec.addr, sec.size));
        }
        out[off(sec.addr)..][..sec.data.len()].copy_from_slice(sec.data);
        used = sec.size;
    }
    if used == 0 {
        return Err("bridge payload is empty".into());
    }
    for (site, callee, repl) in sp.calls {
        let at = &mut out[off(site)..][..4];
        let old = u32::from_be_bytes([at[0], at[1], at[2], at[3]]);
        if thumb_call_target(site, old) != Some(sp.func(callee)?) {
            return Err(format!("bridge {site:#010x}: {old:#010x} is not a call to {callee}"));
        }
        let dst = elf.symbol(repl).ok_or_else(|| format!("bridge payload lacks {repl}"))?.value;
        at.copy_from_slice(&thumb_bl(site, dst & !1)?);
    }
    for (site, (old, new)) in [(sp.poll_ms, POLL_MS), (sp.poll_count, POLL_COUNT)] {
        let at = &mut out[off(site)..][..2];
        if at != old.to_be_bytes() {
            return Err(format!("bridge {site:#010x}: {:#06x} != {old:#06x}", u16::from_be_bytes([at[0], at[1]])));
        }
        at.copy_from_slice(&new.to_be_bytes());
    }
    println!("  bridge M6M ({}): {used}/{CAVE_LEN} B, {} calls & M5 poll patched", model.name(), sp.calls.len());
    Ok(out)
}
