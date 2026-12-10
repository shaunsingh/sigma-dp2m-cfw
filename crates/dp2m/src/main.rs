//! dp2m dual-chip fw toolkit (m6m arm946e-s BE + m5slave fr80 BE)

mod bench;
mod cam;
mod catalog;
mod config;
mod doom;
mod elf;
mod fp;
mod hil;
mod lut;
mod m5;
mod m6m;
mod pack;
mod package;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Duration;

use clap::{Parser, Subcommand};
use dp2m_emu::image::CameraModel;

use config::Config;
use pack::FilmPack;

#[derive(Parser)]
#[command(name = "dp2m", about = "Sigma DP1/DP2/DP3 Merrill dual-chip firmware toolkit")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// build M5Slave + M6M firmware images & updater package
    Build {
        firmware: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        pack: Option<PathBuf>,
        #[arg(long)]
        skip_verify: bool,
        #[arg(long)]
        boot_trace: bool,
    },
    /// build standalone DOOM.BIN SD applet
    BuildDoom {
        #[arg(long)]
        doomgeneric: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        warp: bool,
    },
    /// run emulated firmware verification suites
    Verify {
        target: Option<PathBuf>,
        #[arg(long)]
        fw: Option<PathBuf>,
        #[arg(long)]
        suite: Vec<String>,
        #[arg(long)]
        artifacts: Option<PathBuf>,
        #[arg(long)]
        quiet: bool,
    },
    /// reverse-engineering inspection & disassembly tools
    Re(ReArgs),
    /// extract & inspect X3F CAMF metadata
    X3f {
        file: PathBuf,
        #[arg(long)]
        dump: Option<PathBuf>,
        #[arg(long)]
        all: bool,
    },
    /// compile .cube -> D2ML LUT or inspect a D2ML binary (`dp2m lut inspect <LUTn.BIN>`)
    Lut {
        input: String,
        output: PathBuf,
        #[arg(long, default_value_t = 28)]
        grain: u8,
        #[arg(long, default_value_t = 0)]
        grain_profile: u8,
        #[arg(long, default_value_t = 64)]
        halo: u8,
        #[arg(long, default_value_t = 0)]
        halo_tint: u8,
        #[arg(long)]
        tag: Option<String>,
    },
    /// copy built images to mounted SD card w/ read-back verification
    Stage {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        to: Option<PathBuf>,
        #[arg(long)]
        wad: Option<PathBuf>,
    },
    /// build wasm simulator & serve locally
    Sim {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        wad: Option<PathBuf>,
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
    /// headless emulator key-sequence trace & PPM dump
    SimTrace {
        pkg: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        sd: Vec<String>,
        #[arg(long)]
        keys: Option<String>,
        #[arg(long)]
        ppm: Option<PathBuf>,
        #[arg(long)]
        watch_text: bool,
    },
    /// static ISA, stack-depth, veneer, & cave-headroom audit
    Audit(m6m::audit::AuditArgs),
    /// firmware benchmarks & hardware-constraint report
    Bench(bench::BenchArgs),
    /// live USB/PTP camera debug, transfer, & HIL CLI
    Cam(cam::CamArgs),
    /// disassemble an FR80 VA range from Firm.bin
    DisasmFr80 {
        firm: PathBuf,
        va_start: String,
        va_end: String,
    },
    /// identify & summarize a firmware, M6M, M5, or applet binary
    Inspect {
        file: PathBuf,
    },
}

#[derive(clap::Args)]
struct ReArgs {
    #[arg(long, global = true)]
    fw: Option<PathBuf>,
    #[arg(long, global = true)]
    image: Option<PathBuf>,
    #[arg(long, global = true)]
    syms: Option<PathBuf>,
    #[command(subcommand)]
    cmd: ReCmd,
}

#[derive(Subcommand)]
enum ReCmd {
    Package { file: Option<PathBuf> },
    Dis {
        va: String,
        end: Option<String>,
        #[arg(short = 'n', default_value_t = 40)]
        count: usize,
        #[arg(long)]
        arm: bool,
    },
    Xrefs {
        va: String,
        #[arg(long)]
        kinds: Option<String>,
    },
    Callers { va: String },
    Sid {
        sids: Vec<String>,
        #[arg(long)]
        find: Option<String>,
        #[arg(long, default_value = "0")]
        lang: String,
    },
    Strings {
        pattern: Option<String>,
        #[arg(long, default_value_t = 4)]
        min: usize,
        #[arg(long)]
        refs: bool,
    },
    Menus { ids: Vec<String> },
    Screens,
    Icons { ids: Vec<String> },
    Nvram {
        #[arg(long)]
        window: Option<String>,
        #[arg(long)]
        block: Option<String>,
        #[arg(long)]
        len: Option<String>,
        #[arg(long)]
        offset: Vec<String>,
    },
    Liveness {
        #[arg(long, default_value = "512")]
        min_size: String,
        #[arg(long)]
        stock: Option<PathBuf>,
        #[arg(long)]
        elf: Option<PathBuf>,
        #[arg(long)]
        tsv: bool,
    },
    Text {
        string: String,
        #[arg(long, default_value = "18")]
        px: String,
        #[arg(long, default_value = "0x22")]
        style: String,
        #[arg(long, default_value = "0")]
        lang: String,
    },
}

fn parse_hex(s: &str) -> Result<u32, String> {
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u32::from_str_radix(hex, 16).map_err(|_| format!("invalid hex '{s}'"))
}

pub(crate) fn parse_u32_auto(s: &str) -> Result<u32, String> {
    if s.starts_with("0x") || s.starts_with("0X") {
        parse_hex(s)
    } else {
        s.parse::<u32>().map_err(|_| format!("invalid int '{s}'"))
    }
}

fn repo_root() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("firmware/m6m").is_dir() {
        return cwd;
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).map_or(cwd, Path::to_path_buf)
}

fn load_config(explicit: Option<&Path>, root: &Path) -> Result<Config, String> {
    let path = explicit.map(Path::to_path_buf).or_else(|| {
        ["dp2m.fnl", "dp2m.example.fnl"].iter().map(|n| root.join(n)).find(|p| p.is_file())
    });
    path.map_or_else(|| Ok(Config::default()), |p| Config::load(&p))
}

fn output_dir(root: &Path, explicit: Option<PathBuf>, cfg: &Config) -> PathBuf {
    explicit.or_else(|| cfg.out_dir.as_deref().map(|p| rel(root, p))).unwrap_or_else(|| root.join("out"))
}

fn rel(root: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

fn read(p: &Path) -> Result<Vec<u8>, String> {
    fs::read(p).map_err(|e| format!("read {}: {e}", p.display()))
}

fn write(p: &Path, data: &[u8]) -> Result<(), String> {
    fs::write(p, data).map_err(|e| format!("write {}: {e}", p.display()))
}

fn build(
    root: &Path,
    firmware: Option<PathBuf>,
    config: Option<&Path>,
    out_opt: Option<PathBuf>,
    pack_opt: Option<PathBuf>,
    skip_verify: bool,
    boot_trace: bool,
) -> Result<(), String> {
    let mut cfg = load_config(config, root)?;
    if boot_trace {
        cfg.m6m.boot_trace = true;
        println!("  [boot-trace ENABLED: opt-in M6M top-left 11-milestone LCD strip (-DDP2M_BOOT_TRACE=1)]");
    }
    let raw = firmware
        .or_else(|| cfg.firmware.as_deref().map(|p| rel(root, p)))
        .ok_or("provide <DP2MV105.bin> or set :firmware")?;
    let out = output_dir(root, out_opt, &cfg);
    let pack_path = pack_opt
        .or_else(|| cfg.pack.as_deref().map(|p| rel(root, p)))
        .unwrap_or_else(|| root.join("data/filmpack.bin"));

    let fw = read(&raw)?;
    let model = CameraModel::from_pkg_bytes(&fw)
        .ok_or_else(|| format!("{}: not a Merrill (DP1M/DP2M/DP3M) firmware package", raw.display()))?;
    let pack = FilmPack::load(&pack_path)?;
    let do_verify = cfg.verify && !skip_verify;
    let m5_src = root.join("firmware/m5");
    let m6m_src = root.join("firmware/m6m");
    let m6m_work = out.join("m6m");
    let (firm, c78) = std::thread::scope(|s| -> Result<(Vec<u8>, Vec<u8>), String> {
        let m5_job = s.spawn(|| -> Result<Vec<u8>, String> {
            let (firm, manifest) = m5::build_m5_with_manifest(&fw, &pack, &m5_src, &cfg)?;
            let (_, stock_s2) = m5::extract_stock_s2(&fw)?;
            let report = m5::audit::audit_m5_image(model.name(), &firm, stock_s2, &manifest)?;
            m5::audit::print_m5_summary(&report);
            m5::audit::enforce_m5_audit(&report)?;
            if do_verify {
                m5::bench::verify_m5_post_stock_updater(&firm, stock_s2)?;
            }
            Ok(firm)
        });
        let c78 = m6m::build_m6m(&fw, &pack, &m6m_src, &m6m_work, &cfg)?;
        let elf_bytes = read(&m6m_work.join("m6m.elf"))?;
        let rep = m6m::audit::audit_m6m_elf(&elf_bytes, m6m::model::ModelSpec::for_model(model))?;
        m6m::audit::enforce_m6m_audit(&rep)?;
        let firm = m5_job.join().expect("m5 builder thread panicked")?;
        Ok((firm, c78))
    })?;
    let pkg = package::build(&fw, &firm, &c78, &cfg)?;

    let pkg_name = package::file_name(model, &cfg)?;
    let m6m_name = model.m6m_filename();
    write(&out.join(&pkg_name), &pkg)?;
    write(&out.join("Firm.bin"), &firm)?;
    write(&out.join(m6m_name), &c78)?;
    println!("Built {} ({}, version {}):", out.display(), model.name(), cfg.version);
    println!("  {pkg_name:<12} : {:>9} B  stock updater (Setup > Firmware Update)", pkg.len());
    println!("  Firm.bin     : {:>9} B  M5 debug image, checksum {:#010x}", firm.len(), m5::m5_checksum(&firm));
    println!("  {m6m_name:<12} : {:>9} B  M6M debug image", c78.len());
    Ok(())
}

fn stage_checked(src: &Path, dst: &Path, label: &str) -> Result<(), String> {
    let data = read(src)?;
    write(dst, &data)?;
    if read(dst)? != data {
        return Err(format!("read-back mismatch on {}", dst.display()));
    }
    println!("Staged {label} -> {} ({} B, read-back OK)", dst.display(), data.len());
    Ok(())
}

fn stage(
    root: &Path,
    config: Option<&Path>,
    from_opt: Option<PathBuf>,
    to_opt: Option<PathBuf>,
    wad_opt: Option<PathBuf>,
) -> Result<(), String> {
    let cfg = load_config(config, root)?;
    let from = output_dir(root, from_opt, &cfg);
    let mount = to_opt.or_else(|| cfg.sd.mount.clone()).ok_or("provide --to <sd_mount> or set :sd {:mount ...}")?;
    if !mount.is_dir() {
        return Err(format!("SD mount path does not exist: {}", mount.display()));
    }
    let model = detect_out_model(&from)?;
    let pkg = package::file_name(model, &cfg)?;
    let m6m_name = model.m6m_filename();
    let names = [(cfg.sd.package, pkg.as_str()), (cfg.sd.firm, "Firm.bin"), (cfg.sd.c78, m6m_name)];
    for (_, name) in names.iter().filter(|(on, _)| *on) {
        stage_checked(&from.join(name), &mount.join(name), name)?;
    }
    let doom_bin = from.join("DOOM.BIN");
    if cfg.m6m.doom && doom_bin.is_file() {
        stage_checked(&doom_bin, &mount.join("DOOM.BIN"), "DOOM.BIN")?;
    }
    let wad_src = wad_opt.or_else(|| {
        let p = from.join("DOOM1.WAD");
        p.is_file().then_some(p)
    });
    if let Some(wad) = wad_src {
        let fname = wad.file_name().and_then(|s| s.to_str()).unwrap_or("DOOM1.WAD").to_ascii_uppercase();
        stage_checked(&wad, &mount.join(&fname), &fname)?;
    }
    Ok(())
}

pub(crate) fn detect_out_model(dir: &Path) -> Result<CameraModel, String> {
    let found: Vec<CameraModel> = [CameraModel::Dp1m, CameraModel::Dp2m, CameraModel::Dp3m]
        .into_iter()
        .filter(|m| dir.join(m.m6m_filename()).is_file())
        .collect();
    match found.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!(
            "no C77FRM.bin, C78FRM.bin, or C79FRM.bin found in {} (run `dp2m build` first)",
            dir.display()
        )),
        many => {
            let names: Vec<&str> = many.iter().map(|m| m.name()).collect();
            Err(format!(
                "multiple models ({}) found in {}; pass --model dp1m|dp2m|dp3m or use separate --out directories",
                names.join(", "),
                dir.display()
            ))
        }
    }
}

fn inspect(path: &Path) -> Result<(), String> {
    let b = read(path)?;
    println!("File : {} ({} B)", path.display(), b.len());
    if b.len() == m5::S2_LEN && b.starts_with(b"SIGMA.CODSLRSD15") {
        let hdr = m5::stored_checksum(&b);
        println!("Type : M5Slave (Firm.bin)\nSum  : header {hdr:#010x}, computed {:#010x}", m5::m5_checksum(&b));
    } else if let Some(model) = CameraModel::from_c78_bytes(&b) {
        println!("Type : {} M6M ({})", model.name(), model.m6m_filename());
    } else if let Some(model) = CameraModel::from_pkg_bytes(&b).filter(|m| b.len() == m.pkg_len()) {
        let field = |o: usize| String::from_utf8_lossy(&b[o..o + 16]).trim_end_matches('\0').to_owned();
        println!("Type : {} updater package\nVer  : {} ({})", model.name(), field(0x10), field(0x50));
    } else if b.len() >= 32 && b.starts_with(b"D2AP") {
        let u32be = |o: usize| u32::from_be_bytes(b[o..o + 4].try_into().expect("4-byte field"));
        println!(
            "Type : DP2M standalone applet (D2AP v{})\nLoad : {:#010x}..{:#010x} (entry {:#010x}, bss_end {:#010x}, flags {:#x})",
            u32be(4), u32be(8), u32be(8).wrapping_add(u32be(16)), u32be(12), u32be(20), u32be(24)
        );
    } else if b.len() >= 16 && b.starts_with(b"D2ML") {
        return lut::inspect_d2ml(path);
    } else {
        println!("Type : unknown");
    }
    Ok(())
}

fn sim(
    root: &Path,
    config: Option<&Path>,
    from_opt: Option<PathBuf>,
    wad_opt: Option<PathBuf>,
    port: u16,
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let cfg = load_config(config, root)?;
    let from = output_dir(root, from_opt, &cfg);

    let status = process::Command::new("cargo")
        .current_dir(root)
        .args(["build", "--release", "--offline", "--target", "wasm32-unknown-unknown", "-p", "dp2m-web"])
        .status()
        .map_err(|e| format!("failed to run cargo build for dp2m-web: {e}"))?;
    if !status.success() {
        return Err("wasm32-unknown-unknown build of dp2m-web failed".into());
    }

    let html_path = root.join("web/index.html");
    let wasm_path = root.join("target/wasm32-unknown-unknown/release/dp2m_web.wasm");
    let model = detect_out_model(&from)?;
    let c78_path = from.join(model.m6m_filename());
    let firm_path = from.join("Firm.bin");
    let doom_path = from.join("DOOM.BIN");
    let wad_path = wad_opt.unwrap_or_else(|| from.join("DOOM1.WAD"));
    if !c78_path.is_file() || !firm_path.is_file() {
        return Err(format!(
            "missing {} or Firm.bin in {} (run `dp2m build` first)",
            model.m6m_filename(),
            from.display()
        ));
    }

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr).map_err(|e| format!("bind {addr}: {e}"))?;
    println!("DP2M simulator listening on http://{addr}");

    for stream in listener.incoming().flatten() {
        let html_p = html_path.clone();
        let wasm_p = wasm_path.clone();
        let c78_p = c78_path.clone();
        let firm_p = firm_path.clone();
        let doom_p = doom_path.clone();
        let wad_p = wad_path.clone();
        std::thread::spawn(move || {
            let mut s = stream;
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req = [0u8; 2048];
            let n = s.read(&mut req).unwrap_or(0);
            if n == 0 {
                return;
            }
            let line = String::from_utf8_lossy(&req[..n]);
            let path = line.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/");
            let serve = |p: &Path, ctype, missing: &[u8]| match fs::read(p) {
                Ok(mut body) => {
                    if path == "/Firm.bin" {
                        body.truncate(m5::NOR_END_OFF);
                    }
                    ("200 OK", ctype, body)
                }
                Err(_) => ("404 Not Found", "text/plain", missing.to_vec()),
            };
            let (code, ctype, body) = match path {
                "/" | "/index.html" => serve(&html_p, "text/html; charset=utf-8", b"missing index.html"),
                "/dp2m_web.wasm" => serve(&wasm_p, "application/wasm", b"missing wasm"),
                "/C77FRM.bin" | "/C78FRM.bin" | "/C79FRM.bin" => serve(&c78_p, "application/octet-stream", b"missing M6M image"),
                "/Firm.bin" => serve(&firm_p, "application/octet-stream", b"missing Firm.bin"),
                "/DOOM.BIN" => serve(&doom_p, "application/octet-stream", b"missing DOOM.BIN"),
                "/DOOM1.WAD" => serve(&wad_p, "application/octet-stream", b"missing DOOM1.WAD"),
                "/favicon.ico" => ("204 No Content", "image/x-icon", Vec::new()),
                _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
            };
            let hdr = format!(
                "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(hdr.as_bytes());
            if !body.is_empty() {
                let _ = s.write_all(&body);
            }
        });
    }
    Ok(())
}

fn parse_sim_key(name: &str) -> Result<dp2m_emu::sim::Key, String> {
    use dp2m_emu::sim::Key;
    Ok(match name.to_ascii_lowercase().as_str() {
        "ok" | "enter" => Key::Ok,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "menu" | "m" | "esc" => Key::Menu,
        "disp" | "i" | "v" => Key::Disp,
        "ael" | "l" => Key::Ael,
        "qs" | "q" => Key::Qs,
        "mode" | "o" => Key::Mode,
        "play" | "p" => Key::Play,
        "dialleft" | "[" => Key::DialLeft,
        "dialright" | "]" => Key::DialRight,
        "shutter" | "shoot" | "space" => Key::Shutter,
        other => return Err(format!("unknown sim-trace key '{other}'")),
    })
}

fn sim_trace(
    root: &Path,
    pkg_opt: Option<PathBuf>,
    config: Option<&Path>,
    sd_specs: &[String],
    keys_opt: Option<&str>,
    ppm_opt: Option<PathBuf>,
    watch_text: bool,
) -> Result<(), String> {
    use dp2m_emu::sim::{Camera, LCD_H, LCD_W};

    let cfg = load_config(config, root)?;
    let pkg_path = if let Some(p) = pkg_opt {
        p
    } else {
        let dir = output_dir(root, None, &cfg);
        let model = detect_out_model(&dir)?;
        dir.join(package::file_name(model, &cfg)?)
    };

    let pkg = read(&pkg_path)?;
    let mut cam = Camera::from_package(&pkg)?;
    for spec in sd_specs {
        let (name, path_s) = spec.split_once('=').ok_or_else(|| format!("expected NAME=PATH for --sd '{spec}'"))?;
        let data = read(Path::new(path_s))?;
        cam.mount_sd_file(name, data);
    }
    if watch_text {
        let code_end = cam.model().code_end();
        cam.cpu_mut().set_write_watch(Some((0xA000_0000, code_end)));
    }

    let report = |label: &str, insns: u64, cam: &mut Camera| {
        let st = cam.model().stock();
        let fb = cam.render_lcd();
        let mut sum = [0u64; 3];
        for px in fb.as_chunks::<4>().0 {
            sum[0] += px[0] as u64;
            sum[1] += px[1] as u64;
            sum[2] += px[2] as u64;
        }
        let n = (LCD_W * LCD_H) as f64;
        let osd_nz = cam.cpu().sdram()[0x0213_0000..0x0213_0000 + LCD_W * LCD_H]
            .iter()
            .filter(|&&b| b != 0)
            .count();
        let av_idx = cam.cpu().r16_be(st.ae_out_av_idx);
        let tv_idx = cam.cpu().r16_be(st.ae_out_tv_idx);
        let sv_q16 = cam.cpu().r32_be(st.ae_state + 0x10) as i32;
        println!(
            "{label:<16} scr={:#04x} pb={} expo={} cm={:<2} av={:<2} tv={:<2} sv={:+.2} caps={} osd_nz={:<6} rgb=({:.1},{:.1},{:.1}) insns={insns}",
            cam.screen_id(),
            u8::from(cam.in_playback()),
            cam.expo_mode(),
            cam.color_mode(),
            av_idx,
            tv_idx,
            (sv_q16 as f64) / 65536.0,
            cam.capture_count(),
            osd_nz,
            sum[0] as f64 / n,
            sum[1] as f64 / n,
            sum[2] as f64 / n,
        );
    };

    report("boot", cam.cpu().total_steps, &mut cam);

    if let Some(keys_str) = keys_opt {
        for raw_tok in keys_str.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(rest) = raw_tok.strip_prefix("cm=") {
                let cm: u32 = rest.parse().map_err(|_| format!("invalid cm '{rest}'"))?;
                let before = cam.cpu().total_steps;
                cam.set_color_mode(cm);
                report(raw_tok, cam.cpu().total_steps - before, &mut cam);
            } else if let Some(rest) = raw_tok.strip_prefix("nv:") {
                let (va_s, v_s) = rest.split_once('=').ok_or_else(|| format!("expected nv:<hex>=<u8> in '{raw_tok}'"))?;
                let va = parse_hex(va_s)?;
                let val = u8::try_from(parse_u32_auto(v_s)?).map_err(|_| format!("invalid u8 '{v_s}'"))?;
                let before = cam.cpu().total_steps;
                cam.write_u8(va, val);
                report(raw_tok, cam.cpu().total_steps - before, &mut cam);
            } else {
                let (reps, key_s) = match raw_tok.split_once('*') {
                    Some((n_s, k_s)) => (n_s.parse::<usize>().map_err(|_| format!("invalid repeat '{n_s}'"))?, k_s),
                    None => (1, raw_tok),
                };
                if key_s.eq_ignore_ascii_case("tick") {
                    let before = cam.cpu().total_steps;
                    for _ in 0..reps {
                        let _ = cam.tick();
                        if cam.cpu().last_error.is_some() || !cam.cpu().watch_hits.is_empty() {
                            break;
                        }
                    }
                    report(raw_tok, cam.cpu().total_steps - before, &mut cam);
                } else {
                    let key = parse_sim_key(key_s)?;
                    let mut insns = 0u64;
                    for _ in 0..reps {
                        insns += cam.press(key);
                        if cam.cpu().last_error.is_some() || !cam.cpu().watch_hits.is_empty() {
                            break;
                        }
                    }
                    report(raw_tok, insns, &mut cam);
                }
            }
            if !cam.cpu().watch_hits.is_empty() {
                for &(pc, lr, va) in &cam.cpu().watch_hits {
                    eprintln!("WATCH-TEXT hit: pc={pc:#010x} lr={lr:#010x} write_va={va:#010x}");
                }
                return Err(format!(".text write watchpoint triggered ({} hits)", cam.cpu().watch_hits.len()));
            }
            if let Some(err) = &cam.cpu().last_error {
                return Err(format!("CPU error after '{raw_tok}': {err}"));
            }
        }
    }

    if let Some(ppm_path) = ppm_opt {
        let fb = cam.render_lcd();
        let mut ppm = format!("P6\n{LCD_W} {LCD_H}\n255\n").into_bytes();
        ppm.reserve(LCD_W * LCD_H * 3);
        for px in fb.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        write(&ppm_path, &ppm)?;
        println!("Wrote {} ({}x{} PPM)", ppm_path.display(), LCD_W, LCD_H);
    }
    Ok(())
}

fn default_stock_path(root: &Path, model: CameraModel) -> PathBuf {
    root.join(match model {
        CameraModel::Dp1m => "data/ref/DP1MV104.bin",
        CameraModel::Dp2m => "data/DP2MV105.bin",
        CameraModel::Dp3m => "data/ref/DP3MV102.bin",
    })
}

fn verify_cmd(
    root: &Path,
    target_opt: Option<PathBuf>,
    fw_opt: Option<PathBuf>,
    suite_list: &[String],
    artifacts: Option<&Path>,
    quiet: bool,
) -> Result<(), String> {
    use dp2m_emu::verify::{Build, run_suites_with_artifacts};
    use std::time::Instant;

    let target = target_opt.unwrap_or_else(|| root.join("out"));
    let verbose = !quiet;
    let suites: Vec<&str> = suite_list.iter().map(String::as_str).collect();
    for &s in &suites {
        if !matches!(s, "m6m" | "custom" | "labels" | "m5") {
            return Err(format!("unknown suite '{s}' (expected m6m, custom, labels, or m5)"));
        }
    }

    let t0 = Instant::now();
    if target.is_file() {
        if suites.iter().any(|&s| s != "m5") {
            return Err("single-file verify only supports Firm.bin (use --suite m5 or pass an output directory)".into());
        }
        m5::verify_m5(&read(&target)?)?;
        println!("== summary ({:.2}s)", t0.elapsed().as_secs_f64());
        println!("  {:<7} PASS", "m5");
        return Ok(());
    }

    let m6m_suites: Vec<&str> = suites.iter().copied().filter(|&s| s != "m5").collect();
    let run_m6m = suites.is_empty() || !m6m_suites.is_empty();
    let run_m5 = if suites.is_empty() {
        target.join("Firm.bin").is_file()
    } else {
        suites.contains(&"m5")
    };

    let results = if run_m6m {
        let fw = fw_opt.map_or_else(
            || detect_out_model(&target).map(|model| default_stock_path(root, model)),
            Ok,
        )?;
        let b = Build::load(&target, &fw)?;
        run_suites_with_artifacts(&b, &m6m_suites, verbose, artifacts)
    } else {
        Vec::new()
    };
    let m5_res = run_m5.then(|| {
        let bytes = read(&target.join("Firm.bin"))?;
        m5::verify_m5(&bytes)
    });

    println!("== summary ({:.2}s)", t0.elapsed().as_secs_f64());
    for s in &results {
        let status = if s.skipped { "SKIP" } else if s.failed > 0 { "FAIL" } else { "PASS" };
        println!("  {:<7} {status}  {} pass, {} fail", s.name, s.passed, s.failed);
        for f in &s.fails {
            println!("    FAIL {f}");
        }
    }
    let mut m5_failed = false;
    if let Some(res) = m5_res {
        match res {
            Ok(()) => println!("  {:<7} PASS", "m5"),
            Err(e) => {
                m5_failed = true;
                println!("  {:<7} FAIL", "m5");
                println!("    FAIL {e}");
            }
        }
    }
    if results.iter().any(|s| s.failed > 0) || m5_failed {
        return Err("verification failed".into());
    }
    let skipped: Vec<_> = results.iter().filter(|s| s.skipped).map(|s| s.name).collect();
    if !skipped.is_empty() {
        return Err(format!("verification incomplete: skipped suites: {}", skipped.join(", ")));
    }
    Ok(())
}

fn re_cmd(root: &Path, a: ReArgs) -> Result<(), String> {
    use dp2m_emu::re::{self, ReCtx, dis, xref::{self, RefKind, XrefIndex}};
    use dp2m_emu::stock;

    let fw = a.fw.unwrap_or_else(|| root.join("data/DP2MV105.bin"));
    let img_path = a.image.unwrap_or_else(|| fw.clone());
    let syms = a.syms;

    match a.cmd {
        ReCmd::Package { file } => {
            let p = file.unwrap_or(img_path);
            for line in re::cmd_package(&p, Some(&fw))? {
                println!("{line}");
            }
        }
        ReCmd::Dis { va, end, count, arm } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let va = parse_u32_auto(&va)?;
            let end = end.as_deref().map(parse_u32_auto).transpose()?;
            let (stop, lim) = match end {
                Some(e) => (e, None),
                None => (va.saturating_add(u32::try_from(count.saturating_mul(4)).unwrap_or(u32::MAX)), Some(count)),
            };
            for line in dis::dis_range(&ctx.img, &ctx.names, va, stop, lim, arm) {
                println!("{line}");
            }
        }
        ReCmd::Xrefs { va, kinds } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let val = parse_u32_auto(&va)?;
            let kinds: Option<Vec<RefKind>> = kinds
                .as_deref()
                .map(|ks| ks.split(',').map(|k| RefKind::parse(k).ok_or_else(|| format!("unknown kind '{k}'"))).collect())
                .transpose()?;
            let idx = XrefIndex::build(&ctx.img);
            for r in idx.refs(val, kinds.as_deref()) {
                let slot = if r.slot == r.src { String::new() } else { format!(" slot {:#x}", r.slot) };
                println!("{:08x} {:<5}{slot}  {}", r.src, r.kind.as_str(), ctx.where_va(r.src));
            }
        }
        ReCmd::Callers { va } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let val = parse_u32_auto(&va)?;
            let kinds = [RefKind::Tbl, RefKind::Tblx, RefKind::Abl, RefKind::Ablx];
            let idx = XrefIndex::build(&ctx.img);
            for r in idx.refs(val, Some(&kinds)) {
                let slot = if r.slot == r.src { String::new() } else { format!(" slot {:#x}", r.slot) };
                println!("{:08x} {:<5}{slot}  {}", r.src, r.kind.as_str(), ctx.where_va(r.src));
            }
        }
        ReCmd::Sid { sids, find, lang } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let lang = parse_u32_auto(&lang)?;
            let sids: Vec<u32> = sids.iter().map(|s| parse_u32_auto(s)).collect::<Result<_, _>>()?;
            for line in re::cmd_sid(&ctx, &sids, find.as_deref(), lang) {
                println!("{line}");
            }
        }
        ReCmd::Strings { pattern, min, refs } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            for line in re::cmd_strings(&ctx, pattern.as_deref(), min, refs) {
                println!("{line}");
            }
        }
        ReCmd::Menus { ids } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let ids: Vec<u32> = ids.iter().map(|s| parse_u32_auto(s)).collect::<Result<_, _>>()?;
            for line in re::cmd_menus(&ctx, &ids) {
                println!("{line}");
            }
        }
        ReCmd::Screens => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            for line in re::cmd_screens(&ctx) {
                println!("{line}");
            }
        }
        ReCmd::Icons { ids } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let ids: Vec<u32> = ids.iter().map(|s| parse_u32_auto(s)).collect::<Result<_, _>>()?;
            for line in re::cmd_icons(&ctx, &ids) {
                println!("{line}");
            }
        }
        ReCmd::Nvram { window, block, len, offset } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let st = ctx.img.stock();
            let (lo, hi) = if let Some(w) = window {
                let (a_s, b_s) = w.split_once(':').ok_or("expected LO:HI for --window")?;
                (parse_u32_auto(a_s)?, parse_u32_auto(b_s)?)
            } else {
                let base = st.nv_block & !0xFF;
                (base, base + 0x500)
            };
            let block = block.as_deref().map_or(Ok(st.nv_block), parse_u32_auto)?;
            let len = len.as_deref().map_or(Ok(stock::NV_LEN), |v| parse_u32_auto(v).map(|x| x as usize))?;
            let offsets: Vec<u32> = offset.iter().map(|s| parse_u32_auto(s)).collect::<Result<_, _>>()?;
            let idx = XrefIndex::build(&ctx.img);
            let (acc, calls) = xref::nvram_scan(&ctx.img, lo, hi, &idx, 48);
            eprintln!("{} accesses, {} calls", acc.len(), calls.len());
            for line in xref::nvram_report(&ctx.img, &acc, &calls, block, len, st.nv_defaults, &offsets) {
                println!("{line}");
            }
        }
        ReCmd::Liveness { min_size, stock, elf, tsv } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let min_size = parse_u32_auto(&min_size)?;
            let t0 = std::time::Instant::now();
            let elf_path = elf.or_else(|| {
                img_path.parent().map(|p| p.join("m6m/m6m.elf")).filter(|p| p.is_file())
            });
            let mut used: Vec<(u32, u32)> = Vec::new();
            if let Some(ep) = elf_path.as_deref()
                && let Ok(raw) = fs::read(ep)
                && let Ok(parsed) = elf::Elf::parse(&raw)
            {
                for sec in parsed.sections.iter().filter(|s| s.flags & elf::SHF_ALLOC != 0 && s.kind != elf::SHT_NOBITS && s.size > 0) {
                    used.push((sec.addr, sec.addr.saturating_add(sec.size)));
                }
            } else {
                for s in ctx.syms.values().filter(|s| s.size > 0) {
                    used.push((s.va(), s.va().saturating_add(s.size)));
                }
            }
            let lv = re::liveness::analyse(&ctx.img, &[]);
            let stock_lv = if let Some(sp) = stock {
                let simg = dp2m_emu::image::Image::load(&sp)?;
                Some(re::liveness::analyse(&simg, &[]))
            } else {
                None
            };
            let cands = re::liveness::candidates(&ctx.img, &lv, stock_lv.as_ref(), min_size, &[], &used);
            let mode_note = if used.is_empty() { " (heuristic: no ELF/syms)" } else { "" };
            eprintln!(
                "liveness: {} functions ({} live, {} roots), {} candidates >= {min_size} B{mode_note} ({:.0} ms)",
                lv.ents.len(),
                lv.live.len(),
                lv.roots.len(),
                cands.len(),
                t0.elapsed().as_secs_f64() * 1000.0
            );
            if tsv {
                println!("{}", re::liveness::TSV_HEADER);
                for c in &cands {
                    println!("{}", c.tsv());
                }
            } else {
                for c in &cands {
                    println!("{:#010x}..{:#010x} {:7} B  {:<18} {:3} fns  {}", c.start, c.end, c.size(), c.kind, c.fns, c.hint);
                }
            }
        }
        ReCmd::Text { string, px, style, lang } => {
            let ctx = ReCtx::load(&img_path, syms.as_deref())?;
            let px = parse_u32_auto(&px)?;
            let style = parse_u32_auto(&style)?;
            let lang = parse_u32_auto(&lang)?;
            for line in re::cmd_text(&ctx, &string, px, style, lang)? {
                println!("{line}");
            }
        }
    }
    Ok(())
}

fn x3f_cmd(path: &Path, dump: Option<PathBuf>, show_all: bool) -> Result<(), String> {
    use dp2m_emu::x3f;
    const FILTER: &[&str] = &[
        "Color", "CMCM", "CMCC", "MCAS", "CCMatrix", "WBGain", "TC", "Gamma", "Sat",
        "CP1", "CP2", "Camsettings", "Model", "Firmware", "Sharp", "Contrast", "Noise",
        "Mode", "Capture", "WhiteBalance",
    ];
    let raw = read(path)?;
    let camf = x3f::extract_x3f_camf(&raw)?;
    if let Some(dp) = dump {
        write(&dp, &camf)?;
    }
    let entries = x3f::parse_camf(&camf);
    println!("Decoded {} B CAMF, {} entries from {}", camf.len(), entries.len(), path.display());
    for e in &entries {
        if show_all || FILTER.iter().any(|w| e.name.contains(w)) {
            let line = x3f::format_entry(e);
            if line.len() > 180 {
                println!("  {}...", &line[..line.floor_char_boundary(177)]);
            } else {
                println!("  {line}");
            }
        }
    }
    Ok(())
}

/// top-level error carrying its process exit status (1 unless a subcommand defines its own codes)
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CliError {
    pub(crate) code: u8,
    pub(crate) msg: String,
}

impl CliError {
    pub(crate) fn with_code(code: u8, msg: impl Into<String>) -> Self {
        Self { code, msg: msg.into() }
    }
}

impl From<String> for CliError {
    fn from(msg: String) -> Self {
        Self { code: 1, msg }
    }
}

impl From<&str> for CliError {
    fn from(msg: &str) -> Self {
        Self { code: 1, msg: msg.to_owned() }
    }
}

fn run() -> Result<(), CliError> {
    let cli = Cli::parse();
    let root = repo_root();
    let r = match cli.cmd {
        Cmd::Build { firmware, config, out, pack, skip_verify, boot_trace } => {
            build(&root, firmware, config.as_deref(), out, pack, skip_verify, boot_trace)
        }
        Cmd::BuildDoom { doomgeneric, config, out, warp } => {
            let cfg = load_config(config.as_deref(), &root)?;
            let out = output_dir(&root, out, &cfg);
            let dg = doom::resolve_doomgeneric_dir(&root, doomgeneric.as_deref())?;
            doom::build_doom(&root, &dg, &out, warp).map(|_| ())
        }
        Cmd::Verify { target, fw, suite, artifacts, quiet } => {
            verify_cmd(&root, target, fw, &suite, artifacts.as_deref(), quiet)
        }
        Cmd::Re(a) => re_cmd(&root, a),
        Cmd::X3f { file, dump, all } => x3f_cmd(&file, dump, all),
        Cmd::Lut { input, output, grain, grain_profile, halo, halo_tint, tag } => {
            if input == "inspect" {
                lut::inspect_d2ml(&output)
            } else {
                lut::compile_file(Path::new(&input), &output, grain, grain_profile, halo, halo_tint, tag.as_deref())
            }
        }
        Cmd::Stage { config, from, to, wad } => stage(&root, config.as_deref(), from, to, wad),
        Cmd::Sim { config, from, wad, port } => sim(&root, config.as_deref(), from, wad, port),
        Cmd::SimTrace { pkg, config, sd, keys, ppm, watch_text } => {
            sim_trace(&root, pkg, config.as_deref(), &sd, keys.as_deref(), ppm, watch_text)
        }
        Cmd::Audit(a) => m6m::audit::run(&root, a),
        Cmd::Bench(a) => bench::run(&root, a),
        Cmd::Cam(args) => return cam::run(&root, args),
        Cmd::DisasmFr80 { firm, va_start, va_end } => {
            let buf = read(&firm)?;
            for line in dp2m_emu::fr80::dis_range(&buf, parse_hex(&va_start)?, parse_hex(&va_end)?, m5::DELTA) {
                println!("{line}");
            }
            Ok(())
        }
        Cmd::Inspect { file } => inspect(&file),
    };
    r.map_err(CliError::from)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {}", e.msg);
        process::exit(i32::from(e.code));
    }
}
