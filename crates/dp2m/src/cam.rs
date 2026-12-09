//! live USB/PTP camera debug, transfer & factory-tethering CLI (`dp2m cam ...`)

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

use dp2m_emu::image::{load_syms, write_rgb_png};

use crate::hil::{HilModelSpec, PowerTelemetry, BAT_ACTIVE_MV, BAT_LV_SAG_MV, SOC_LEVEL4_PCT};
use crate::{parse_hex, read, write, Args, CliError};

const CAM_USAGE: &str = "usage:
  dp2m cam info [--device <name>]
  dp2m cam ls [--device <name>]
  dp2m cam pull <handle_hex|all> [--out <file|dir>] [--device <name>]
  dp2m cam bench [--handle <hex>] [--bytes <N>] [--device <name>]
  dp2m cam peek <va|sym> [len] [--syms <m6m.syms>] [--mmio] [--out <file>] [--device <name>]
  dp2m cam poke <va|sym> <val> [--width 1|2|4] [--mmio] [--syms <m6m.syms>] [--device <name>]
  dp2m cam act <screen|post|focus|refresh|flush> [a1] [a2] [--device <name>]
  dp2m cam fpga <read <reg>|write <reg> <val>|dump [--out <file>] [--diff <base.bin>]> [--device <name>]
  dp2m cam imager <read <reg>|write <reg> <val>|dump [--out <file>] [--diff <base.bin>]> [--device <name>]
  dp2m cam snap [--out <file.jpg>] [--timeout <secs>] [--device <name>]
  dp2m cam nvram [--out <file>] [--diff <base.bin>] [--device <name>]
  dp2m cam screen <out.png|out.ppm> [--osd-only] [--device <name>]
  dp2m cam flash <DPxMVxxx.bin> [--stage-only] [--confirm] [--force-battery] [--device <name>]
  dp2m cam hil [--profile readonly|smoke|fpga|peaking] [--json <out.json>] [--baseline <base.json>] [--syms <m6m.syms>]
               [--expect-model dp1m|dp2m|dp3m] [--expect-ver <M.mm>] [--min-bat <mV>] [--max-temp <C>] [--interactive] [--device <name>]
  dp2m cam raw <opcode_hex> [p1 p2 ...] [--out <file>] [--device <name>]";

pub(crate) const PTP_OK: u16 = 0x2001;
const PTP_OP_NOT_SUPPORTED: u16 = 0x2005;
const PTP_BRIDGE_MAGIC: u32 = 0x314D_3244; // "D2M1"
const PTP_READ_CHUNK: u32 = 0xFFF0; // 65,520 B (<= 0xFFF4 max PTP Data payload, 16B aligned)

/// macOS ImageCaptureCore persistent PTP session bridge (compiled once with swiftc -O and cached)
const SWIFT_HELPER_SRC: &str = include_str!("ptp_bridge.swift");

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// ensure the compiled macOS ImageCaptureCore helper binary is up to date in $TMPDIR
fn ensure_helper_bin() -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err("`dp2m cam` ImageCaptureCore transport currently requires macOS".into());
    }
    let tag = format!("{:016x}", fnv1a64(SWIFT_HELPER_SRC.as_bytes()));
    let bin = std::env::temp_dir().join(format!("dp2m-ptp-helper-{tag}"));
    if bin.is_file() {
        return Ok(bin);
    }
    let src = std::env::temp_dir().join(format!("dp2m-ptp-helper-{tag}.{}.swift", std::process::id()));
    let tmp_bin = std::env::temp_dir().join(format!("dp2m-ptp-helper-{tag}.{}.tmp", std::process::id()));
    fs::write(&src, SWIFT_HELPER_SRC).map_err(|e| format!("write helper swift: {e}"))?;
    let swiftc = if Path::new("/usr/bin/swiftc").is_file() { "/usr/bin/swiftc" } else { "swiftc" };
    let out = Command::new(swiftc)
        .env_remove("DEVELOPER_DIR")
        .env_remove("SDKROOT")
        .args(["-O", "-framework", "ImageCaptureCore"])
        .arg(&src)
        .arg("-o")
        .arg(&tmp_bin)
        .output()
        .map_err(|e| format!("run swiftc: {e} (needs Xcode Command Line Tools on macOS)"))?;
    let _ = fs::remove_file(&src);
    if !out.status.success() {
        let _ = fs::remove_file(&tmp_bin);
        return Err(format!(
            "swiftc ImageCaptureCore helper failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let _ = fs::rename(&tmp_bin, &bin);
    Ok(bin)
}

pub(crate) struct PtpReply {
    pub(crate) code: u16,
    params: Vec<u32>,
    pub(crate) data: Vec<u8>,
}

pub(crate) struct CamSession {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    device_name: String,
}

impl CamSession {
    fn open_once(bin: &Path, filter: &str, timeout_secs: f64) -> Result<Self, String> {
        let mut child = Command::new(bin)
            .arg(filter)
            .arg(format!("{timeout_secs:.1}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
        let stdin = child.stdin.take().ok_or("missing helper stdin")?;
        let mut stdout = child.stdout.take().ok_or("missing helper stdout")?;

        let mut nlen = [0u8; 2];
        if stdout.read_exact(&mut nlen).is_err() {
            let _ = child.wait();
            return Err("failed to connect to SIGMA Merrill PTP camera".to_owned());
        }
        let mut name_buf = vec![0u8; usize::from(u16::from_le_bytes(nlen))];
        if let Err(e) = stdout.read_exact(&mut name_buf) {
            let _ = child.wait();
            return Err(format!("read device name: {e}"));
        }
        let device_name = String::from_utf8_lossy(&name_buf).into_owned();
        Ok(Self { child, stdin: Some(stdin), stdout, device_name })
    }

    pub(crate) fn open(filter: &str, timeout_secs: f64) -> Result<Self, String> {
        let bin = ensure_helper_bin()?;
        // Bounded read-only discovery retry (macOS ImageCaptureCore can miss a just-reconnected device on attempt 1)
        let first_timeout = (timeout_secs * 0.5).max(1.5);
        if let Ok(s) = Self::open_once(&bin, filter, first_timeout) { Ok(s) } else {
            std::thread::sleep(std::time::Duration::from_millis(250));
            Self::open_once(&bin, filter, timeout_secs)
        }
    }

    pub(crate) fn send(&mut self, opcode: u16, params: &[u32], out_data: &[u8]) -> Result<PtpReply, String> {
        let stdin = self.stdin.as_mut().ok_or("PTP session closed")?;
        let mut req = Vec::with_capacity(7 + params.len() * 4 + out_data.len());
        req.extend_from_slice(&opcode.to_le_bytes());
        req.push(params.len() as u8);
        for &p in params {
            req.extend_from_slice(&p.to_le_bytes());
        }
        req.extend_from_slice(&(out_data.len() as u32).to_le_bytes());
        req.extend_from_slice(out_data);
        stdin.write_all(&req).map_err(|e| format!("write PTP cmd {opcode:#06x}: {e}"))?;
        stdin.flush().map_err(|e| format!("flush PTP cmd {opcode:#06x}: {e}"))?;

        let mut hdr = [0u8; 3];
        self.stdout
            .read_exact(&mut hdr)
            .map_err(|e| format!("read PTP reply {opcode:#06x}: {e}"))?;
        let code = u16::from_le_bytes([hdr[0], hdr[1]]);
        let nr = usize::from(hdr[2]);
        let mut rest = vec![0u8; nr * 4 + 4];
        self.stdout
            .read_exact(&mut rest)
            .map_err(|e| format!("read PTP params {opcode:#06x}: {e}"))?;
        let mut rparams = Vec::with_capacity(nr);
        for i in 0..nr {
            rparams.push(u32::from_le_bytes(rest[i * 4..i * 4 + 4].try_into().unwrap()));
        }
        let dlen = u32::from_le_bytes(rest[nr * 4..nr * 4 + 4].try_into().unwrap()) as usize;
        let mut data = vec![0u8; dlen];
        if dlen > 0 {
            self.stdout
                .read_exact(&mut data)
                .map_err(|e| format!("read PTP payload {opcode:#06x} ({dlen} B): {e}"))?;
        }
        Ok(PtpReply { code, params: rparams, data })
    }

    pub(crate) fn read_mem(&mut self, va: u32, len: u32, mmio: bool) -> Result<Vec<u8>, String> {
        let flags = if mmio { 0x4D4D_494Fu32 } else { 0 };
        let mut out = Vec::with_capacity(len as usize);
        let mut off = 0u32;
        while off < len {
            let chunk = (len - off).min(PTP_READ_CHUNK);
            let r = self.send(0x9502, &[va.wrapping_add(off), chunk, flags], &[])?;
            if r.code != PTP_OK {
                return Err(format!(
                    "Dp2mReadMem({:#010x}, {chunk}) failed: PTP {:#06x} ({})",
                    va.wrapping_add(off),
                    r.code,
                    ptp_resp_name(r.code)
                ));
            }
            if r.data.len() != chunk as usize {
                return Err(format!(
                    "Dp2mReadMem({:#010x}, {chunk}) returned {} B (expected {chunk} B)",
                    va.wrapping_add(off),
                    r.data.len()
                ));
            }
            out.extend_from_slice(&r.data);
            off += chunk;
        }
        Ok(out)
    }

    pub(crate) fn bridge_info(&mut self) -> Result<BridgeInfo, String> {
        let r = self.send(0x9501, &[], &[])?;
        if r.code == PTP_OP_NOT_SUPPORTED {
            return Err("camera returned 0x2005 (OperationNotSupported) — flash dp2m-fw with PTP debug bridge".into());
        }
        if r.code != PTP_OK {
            return Err(format!("Dp2mInfo failed: PTP {:#06x} ({})", r.code, ptp_resp_name(r.code)));
        }
        BridgeInfo::parse(&r.data)
    }
}

impl Drop for CamSession {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
pub(crate) struct BridgeInfo {
    pub(crate) model_digit: u8,
    pub(crate) ver_minor: u8,
    pub(crate) uptime_ms: u32,
    pub(crate) screen_id: u32,
    pub(crate) cm: u32,
    pub(crate) grid: u32,
    pub(crate) expo_mode: u32,
    pub(crate) exp_comp: u32,
    pub(crate) focus_mode: u32,
    pub(crate) focus_pos: i32,
    pub(crate) nv_block: u32,
    pub(crate) clut: u32,
    pub(crate) osd_fb: u32,
    pub(crate) argb_fb: u32,
    pub(crate) lv_y: u32,
    pub(crate) lv_cb: u32,
    pub(crate) lv_cr: u32,
    pub(crate) lv_fcnt: u32,
    pub(crate) bat_mv: Option<u32>,
    pub(crate) imager_temp: Option<i32>,
    pub(crate) shutter_cnt: Option<u32>,
}

impl BridgeInfo {
    fn parse(d: &[u8]) -> Result<Self, String> {
        if d.len() < 72 {
            return Err(format!("Dp2mInfo truncated ({} B, expected >= 72 B)", d.len()));
        }
        let w = |i: usize| u32::from_le_bytes(d[i * 4..i * 4 + 4].try_into().unwrap());
        if w(0) != PTP_BRIDGE_MAGIC {
            return Err(format!("bad Dp2mInfo magic {:#010x} (expected {PTP_BRIDGE_MAGIC:#010x})", w(0)));
        }
        let mv = w(1);
        Ok(Self {
            model_digit: ((mv >> 8) & 0xFF) as u8,
            ver_minor: (mv & 0xFF) as u8,
            uptime_ms: w(2),
            screen_id: w(3),
            cm: w(4),
            grid: w(5),
            expo_mode: w(6),
            exp_comp: w(7),
            focus_mode: w(8),
            focus_pos: w(9) as i32,
            nv_block: w(10),
            clut: w(11),
            osd_fb: w(12),
            argb_fb: w(13),
            lv_y: w(14),
            lv_cb: w(15),
            lv_cr: w(16),
            lv_fcnt: w(17),
            bat_mv: (d.len() >= 84).then(|| w(18)),
            imager_temp: (d.len() >= 84).then(|| w(19) as i32),
            shutter_cnt: (d.len() >= 84).then(|| w(20)),
        })
    }
}

pub(crate) fn ptp_resp_name(code: u16) -> &'static str {
    match code {
        0x2001 => "OK",
        0x2002 => "GeneralError",
        0x2003 => "SessionNotOpen",
        0x2005 => "OperationNotSupported",
        0x2006 => "ParameterNotSupported",
        0x2008 => "InvalidStorageID",
        0x2009 => "InvalidObjectHandle",
        0x200A => "DevicePropNotSupported",
        0x2019 => "DeviceBusy",
        0x201A => "InvalidParentObject",
        0x201D => "InvalidParameter",
        0x201E => "SessionAlreadyOpen",
        _ => "Unknown",
    }
}

fn ptp_fmt_name(fmt: u16) -> &'static str {
    match fmt {
        0x3001 => "DIR",
        0x3801 => "JPG",
        0x3808 => "JFIF",
        0x300A => "AVI",
        0xB801 => "X3F",
        _ => "BIN",
    }
}

fn read_ptp_str(d: &[u8], off: &mut usize) -> String {
    if *off >= d.len() {
        return String::new();
    }
    let n = usize::from(d[*off]);
    *off += 1;
    let mut s = String::new();
    for _ in 0..n {
        if *off + 2 > d.len() {
            break;
        }
        let ch = u16::from_le_bytes([d[*off], d[*off + 1]]);
        *off += 2;
        if ch != 0 && let Some(c) = char::from_u32(u32::from(ch)) {
            s.push(c);
        }
    }
    s
}

struct ObjInfo {
    format: u16,
    size: u32,
    w: u32,
    h: u32,
    parent: u32,
    filename: String,
}

fn parse_object_info(d: &[u8]) -> Result<ObjInfo, String> {
    if d.len() < 0x35 {
        return Err(format!("ObjectInfo truncated ({} B)", d.len()));
    }
    let mut off = 0x34usize;
    Ok(ObjInfo {
        format: u16::from_le_bytes([d[4], d[5]]),
        size: u32::from_le_bytes(d[8..12].try_into().unwrap()),
        w: u32::from_le_bytes(d[0x1A..0x1E].try_into().unwrap()),
        h: u32::from_le_bytes(d[0x1E..0x22].try_into().unwrap()),
        parent: u32::from_le_bytes(d[0x26..0x2A].try_into().unwrap()),
        filename: read_ptp_str(d, &mut off),
    })
}

pub(crate) fn parse_u32_or_sym(root: &Path, token: &str, syms_opt: Option<PathBuf>) -> Result<u32, String> {
    if token.starts_with("0x") || token.starts_with("0X") || token.chars().all(|c| c.is_ascii_digit()) {
        return parse_u32_auto(token);
    }
    let syms_path = syms_opt.unwrap_or_else(|| root.join("out/m6m/m6m.syms"));
    let syms = load_syms(&syms_path).map_err(|e| format!("resolve symbol '{token}' (pass --syms): {e}"))?;
    syms.get(token)
        .map(|s| s.va())
        .ok_or_else(|| format!("symbol '{token}' not found in {}", syms_path.display()))
}

fn parse_u32_auto(s: &str) -> Result<u32, String> {
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(h, 16).map_err(|_| format!("invalid hex '{s}'"))
    } else {
        s.parse::<u32>().map_err(|_| format!("invalid u32 '{s}'"))
    }
}

fn print_hexdump(base_va: u32, data: &[u8]) {
    for (i, row) in data.chunks(16).enumerate() {
        print!("{:#010x}: ", base_va.wrapping_add((i * 16) as u32));
        for j in 0..16 {
            if j < row.len() {
                print!("{:02x} ", row[j]);
            } else {
                print!("   ");
            }
            if j == 7 {
                print!(" ");
            }
        }
        print!(" |");
        for &b in row {
            print!("{}", if (0x20..0x7F).contains(&b) { b as char } else { '.' });
        }
        println!("|");
    }
}

fn blend_osd(br: u8, bg: u8, bb: u8, ce: [u8; 4]) -> [u8; 3] {
    let a = u32::from(ce[3]);
    if a == 0 {
        return [br, bg, bb];
    }
    if a >= 255 {
        return [ce[0], ce[1], ce[2]];
    }
    let inv = 255 - a;
    [
        ((u32::from(ce[0]) * a + u32::from(br) * inv) / 255) as u8,
        ((u32::from(ce[1]) * a + u32::from(bg) * inv) / 255) as u8,
        ((u32::from(ce[2]) * a + u32::from(bb) * inv) / 255) as u8,
    ]
}

fn ycc_to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let yf = f32::from(y);
    let cbf = f32::from(cb) - 128.0;
    let crf = f32::from(cr) - 128.0;
    let r = (yf + 1.402 * crf).clamp(0.0, 255.0) as u8;
    let g = (yf - 0.344_136 * cbf - 0.714_136 * crf).clamp(0.0, 255.0) as u8;
    let b = (yf + 1.772 * cbf).clamp(0.0, 255.0) as u8;
    [r, g, b]
}

fn cmd_info(cam: &mut CamSession) -> Result<(), String> {
    println!("Device : {}", cam.device_name);
    let gdi = cam.send(0x1001, &[], &[])?;
    if gdi.code == PTP_OK && gdi.data.len() >= 15 {
        let mut off = 8usize;
        let _vdesc = read_ptp_str(&gdi.data, &mut off);
        off += 2; // functional mode
        let skip_u16_arr = |d: &[u8], o: &mut usize| {
            if *o + 4 <= d.len() {
                let n = u32::from_le_bytes(d[*o..*o + 4].try_into().unwrap()) as usize;
                *o += 4 + n * 2;
            }
        };
        skip_u16_arr(&gdi.data, &mut off); // ops
        skip_u16_arr(&gdi.data, &mut off); // events
        skip_u16_arr(&gdi.data, &mut off); // props
        skip_u16_arr(&gdi.data, &mut off); // capture fmts
        skip_u16_arr(&gdi.data, &mut off); // image fmts
        let mfr = read_ptp_str(&gdi.data, &mut off);
        let model = read_ptp_str(&gdi.data, &mut off);
        let ver = read_ptp_str(&gdi.data, &mut off);
        let ser = read_ptp_str(&gdi.data, &mut off);
        println!("PTP    : {mfr} | {model} | v{ver} | S/N {ser}");
    }
    let gsi = cam.send(0x1005, &[0x0001_0001], &[])?;
    if gsi.code == PTP_OK && gsi.data.len() >= 27 {
        let cap = u64::from_le_bytes(gsi.data[6..14].try_into().unwrap());
        let free = u64::from_le_bytes(gsi.data[14..22].try_into().unwrap());
        let mut off = 26usize;
        let desc = read_ptp_str(&gsi.data, &mut off);
        println!(
            "Storage: {desc} — {:.2} GB free / {:.2} GB total",
            free as f64 / 1e9,
            cap as f64 / 1e9
        );
    }
    match cam.bridge_info() {
        Ok(info) => {
            println!(
                "Bridge : DP{}M v1.0{} | uptime {:.2}s | screen {:#04x} | cm {} | grid {} | expo {} | ev {} | af {} (pos {})",
                info.model_digit as char,
                info.ver_minor as char,
                info.uptime_ms as f64 / 1000.0,
                info.screen_id,
                info.cm,
                info.grid,
                info.expo_mode,
                info.exp_comp,
                info.focus_mode,
                info.focus_pos
            );
            println!(
                "Buffers: nv={:#010x} clut={:#010x} osd0={:#010x} argb={:#010x} lv=({:#010x},{:#010x},{:#010x}) fcnt={}",
                info.nv_block, info.clut, info.osd_fb, info.argb_fb, info.lv_y, info.lv_cb, info.lv_cr, info.lv_fcnt
            );
            if let (Some(mv), Some(tc), Some(sc)) = (info.bat_mv, info.imager_temp, info.shutter_cnt) {
                let soc = HilModelSpec::for_bridge(&info)
                    .and_then(|s| PowerTelemetry::read(cam, s))
                    .map_or_else(String::new, |p| {
                        format!(" | soc {}% (ocv {:.2} V)", p.soc_pct, f64::from(p.boot_mv) / 1000.0)
                    });
                println!("Camera : battery {:.2} V ({mv} mV) | imager {tc} C | shutter {sc}{soc}", mv as f64 / 1000.0);
            }
        }
        Err(e) => println!("Bridge : unavailable ({e})"),
    }
    Ok(())
}

fn fetch_handles(cam: &mut CamSession) -> Result<Vec<u32>, String> {
    let r = cam.send(0x1007, &[0x0001_0001, 0, 0], &[])?;
    if r.code != PTP_OK {
        return Err(format!("GetObjectHandles failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
    }
    if r.data.len() < 4 {
        return Ok(Vec::new());
    }
    let cnt = u32::from_le_bytes(r.data[0..4].try_into().unwrap()) as usize;
    let mut out = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let o = 4 + i * 4;
        if o + 4 <= r.data.len() {
            out.push(u32::from_le_bytes(r.data[o..o + 4].try_into().unwrap()));
        }
    }
    Ok(out)
}

fn cmd_ls(cam: &mut CamSession) -> Result<(), String> {
    let handles = fetch_handles(cam)?;
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut rows = Vec::with_capacity(handles.len());
    for h in handles {
        let r = cam.send(0x1008, &[h], &[])?;
        if r.code != PTP_OK {
            continue;
        }
        let info = parse_object_info(&r.data)?;
        if info.format == 0x3001 {
            names.insert(h, info.filename.clone());
        }
        rows.push((h, info));
    }
    println!("{:<10}  {:<4}  {:>10}  {:>9}  PATH", "HANDLE", "FMT", "SIZE", "DIMS");
    for (h, info) in &rows {
        let path = if info.parent == 0 {
            info.filename.clone()
        } else if let Some(pn) = names.get(&info.parent) {
            if info.parent == 0x1000_0000 {
                format!("{pn}/{}", info.filename)
            } else {
                format!("DCIM/{pn}/{}", info.filename)
            }
        } else {
            info.filename.clone()
        };
        let dims = if info.w > 0 && info.h > 0 {
            format!("{}x{}", info.w, info.h)
        } else {
            "-".to_owned()
        };
        println!("{h:#010x}  {:<4}  {:>10}  {:>9}  {path}", ptp_fmt_name(info.format), info.size, dims);
    }
    println!("total: {} objects", rows.len());
    Ok(())
}

fn sanitize_ptp_filename(raw: &str, handle: u32) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| c == '\0' || c.is_control());
    if base.is_empty() || base == "." || base == ".." {
        format!("object_{handle:08x}.bin")
    } else {
        base.to_owned()
    }
}

fn unique_pull_name(seen: &mut std::collections::HashSet<String>, raw: &str, handle: u32) -> String {
    let clean = sanitize_ptp_filename(raw, handle);
    if seen.insert(clean.to_ascii_lowercase()) {
        return clean;
    }
    let stem_ext = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => format!("{s}_{handle:08x}.{e}"),
        _ => format!("{clean}_{handle:08x}"),
    };
    seen.insert(stem_ext.to_ascii_lowercase());
    stem_ext
}

fn pull_handle_bytes(cam: &mut CamSession, handle: u32, size: u32) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(size as usize);
    let mut off = 0u32;
    let chunk = 262_144u32; // 256 KiB GetPartialObject chunks (uses our 64 KiB USB TX speed path)
    while off < size {
        let want = (size - off).min(chunk);
        let r = cam.send(0x101B, &[handle, off, want], &[])?;
        if r.code != PTP_OK {
            return Err(format!("GetPartialObject({handle:#010x}, {off}, {want}) failed: {:#06x}", r.code));
        }
        if r.data.is_empty() {
            return Err(format!(
                "GetPartialObject({handle:#010x}) truncated at {off}/{size} B (empty chunk)"
            ));
        }
        if r.data.len() > want as usize {
            return Err(format!(
                "GetPartialObject({handle:#010x}) returned {} B > requested {want} B",
                r.data.len()
            ));
        }
        buf.extend_from_slice(&r.data);
        off += r.data.len() as u32;
    }
    if buf.len() != size as usize {
        return Err(format!(
            "GetPartialObject({handle:#010x}) length mismatch: got {} B, expected {size} B",
            buf.len()
        ));
    }
    Ok(buf)
}

fn cmd_pull(cam: &mut CamSession, target: &str, out_opt: Option<PathBuf>) -> Result<(), String> {
    if target.eq_ignore_ascii_case("all") {
        let dir = out_opt.unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let handles = fetch_handles(cam)?;
        let mut seen = std::collections::HashSet::new();
        let mut tot_bytes = 0u64;
        let t0 = Instant::now();
        for h in handles {
            let r = cam.send(0x1008, &[h], &[])?;
            if r.code != PTP_OK {
                continue;
            }
            let info = parse_object_info(&r.data)?;
            if info.format == 0x3001 || info.size == 0 {
                continue;
            }
            let t1 = Instant::now();
            let bytes = pull_handle_bytes(cam, h, info.size)?;
            let fname = unique_pull_name(&mut seen, &info.filename, h);
            let dest = dir.join(&fname);
            write(&dest, &bytes)?;
            tot_bytes += bytes.len() as u64;
            let dt = t1.elapsed().as_secs_f64().max(1e-6);
            println!("  {} ({:.2} MB) -> {:.2} MB/s", dest.display(), bytes.len() as f64 / 1e6, bytes.len() as f64 / 1e6 / dt);
        }
        let dt = t0.elapsed().as_secs_f64().max(1e-6);
        println!("pulled {:.2} MB in {:.2}s ({:.2} MB/s)", tot_bytes as f64 / 1e6, dt, tot_bytes as f64 / 1e6 / dt);
        return Ok(());
    }
    let h = parse_hex(target)?;
    let r = cam.send(0x1008, &[h], &[])?;
    if r.code != PTP_OK {
        return Err(format!("GetObjectInfo({h:#010x}) failed: {:#06x}", r.code));
    }
    let info = parse_object_info(&r.data)?;
    let dest = out_opt.unwrap_or_else(|| PathBuf::from(sanitize_ptp_filename(&info.filename, h)));
    let t0 = Instant::now();
    let bytes = pull_handle_bytes(cam, h, info.size)?;
    let dt = t0.elapsed().as_secs_f64().max(1e-6);
    write(&dest, &bytes)?;
    println!(
        "pulled {} ({} B) in {:.3}s ({:.2} MB/s)",
        dest.display(),
        bytes.len(),
        dt,
        bytes.len() as f64 / 1e6 / dt
    );
    Ok(())
}

fn cmd_bench(cam: &mut CamSession, handle_opt: Option<&str>, max_bytes: u32) -> Result<(), String> {
    // 1. Bridge RTT latency (if present)
    let t0 = Instant::now();
    if cam.bridge_info().is_ok() {
        let n = 10u32;
        let tb = Instant::now();
        for _ in 0..n {
            let _ = cam.bridge_info()?;
        }
        println!("Dp2mInfo RTT (10x): {:.2} ms/call", tb.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
    } else {
        println!("Dp2mInfo probe    : unavailable ({:.1} ms)", t0.elapsed().as_secs_f64() * 1000.0);
    }

    // 2. Bulk GetPartialObject throughput
    let (h, sz, name) = if let Some(hs) = handle_opt {
        let h = parse_hex(hs)?;
        let info = parse_object_info(&cam.send(0x1008, &[h], &[])?.data)?;
        (h, info.size.min(max_bytes), info.filename)
    } else {
        let mut best = None;
        for h in fetch_handles(cam)? {
            let r = cam.send(0x1008, &[h], &[])?;
            if r.code == PTP_OK {
                let info = parse_object_info(&r.data)?;
                if info.format != 0x3001 && info.size > 0 && best.as_ref().is_none_or(|&(_, bsz, _)| info.size > bsz) {
                    best = Some((h, info.size, info.filename));
                }
            }
        }
        let (h, sz, n) = best.ok_or("no files on SD card to benchmark")?;
        (h, sz.min(max_bytes), n)
    };
    let t1 = Instant::now();
    let data = pull_handle_bytes(cam, h, sz)?;
    let dt = t1.elapsed().as_secs_f64().max(1e-6);
    println!(
        "GetPartialObject  : {} ({h:#010x}) {:.2} MB in {:.3}s -> {:.2} MB/s",
        name,
        data.len() as f64 / 1e6,
        dt,
        data.len() as f64 / 1e6 / dt
    );
    Ok(())
}

fn decode_nv_exif_meta(b: u8) -> String {
    if b > 0x8F {
        return "invalid >0x8f -> sanitized to 0 (EXIF=On, LongExpNR=Auto, LensDist=Off, Shutter=Mechanical, Snap=Off)".into();
    }
    let exif = if b & 0x01 == 0 { "On" } else { "Off" };
    let nr = if b & 0x02 == 0 { "Auto" } else { "Off" };
    let dist = if b & 0x04 != 0 { "On" } else { "Off" };
    let shutter = if b & 0x08 == 0 { "Mechanical" } else { "Electronic" };
    let snap = (b >> 4) & 0x0F;
    if snap == 0 {
        format!("EXIF={exif}, LongExpNR={nr}, LensDist={dist}, Shutter={shutter}")
    } else {
        format!("EXIF={exif}, LongExpNR={nr}, LensDist={dist}, Shutter={shutter}, Snap={snap}")
    }
}

fn decode_shutter_mode_stock(b: u8) -> &'static str {
    match b {
        1 => "ForceMechSM2",
        2 => "ForceMechSM5",
        3 => "Electronic",
        _ => "Auto (Mechanical)",
    }
}

fn cmd_nvram(cam: &mut CamSession, out_opt: Option<PathBuf>, diff_opt: Option<PathBuf>) -> Result<(), String> {
    let info = cam.bridge_info()?;
    let nv = cam.read_mem(info.nv_block, 0x3C4, false)?;
    if let Some(p) = out_opt {
        write(&p, &nv)?;
        println!("wrote {} B live NVRAM ({:#010x}) to {}", nv.len(), info.nv_block, p.display());
    }
    println!("Live NVRAM @ {:#010x} (0x3C4 B) — dp2m reserved +0x04..+0x13:", info.nv_block);
    let labels = [
        (0x04, "color_paper"),
        (0x05, "engine"),
        (0x06, "fill"),
        (0x07, "minshutter"),
        (0x08, "peakcol/ring/mf/dof/mark"),
        (0x09, "grain"),
        (0x0A, "halation"),
        (0x0B, "bw_paper"),
        (0x0C, "lut_slot"),
        (0x0D, "peaksens/enlarge/afs/wake"),
        (0x0E, "zebralvl/col/frame/usb"),
        (0x0F, "saved_crop"),
        (0x10, "cm_effect"),
        (0x11, "duotone_pal"),
        (0x12, "exif_meta/nr/dist/shutter"),
        (0x13, "extra_fx(hdf/qd/vig)"),
    ];
    let extra_fx = nv[0x13];
    let cached_dfs = extra_fx & 0x80 != 0;
    for (off, name) in labels {
        match off {
            0x12 => {
                let mut desc = decode_nv_exif_meta(nv[off]);
                if cached_dfs && (extra_fx & 0x7F) <= 0x73 && ((extra_fx >> 2) & 7) <= 4 {
                    desc = desc.replace("LongExpNR=Auto", "LongExpNR=Cached");
                }
                println!("  +{off:#04x}  {:<26} = {:#04x} ({}) [{desc}]", name, nv[off], nv[off]);
            }
            0x13 if cached_dfs => println!("  +{off:#04x}  {name:<26} = {extra_fx:#04x} ({extra_fx}) [CachedDFS]"),
            _ => println!("  +{off:#04x}  {:<26} = {:#04x} ({})", name, nv[off], nv[off]),
        }
    }
    if let Ok(df) = cam.read_mem(info.nv_block + 0x40B, 1, false) {
        let mode = match df[0] { 0 => "Auto", 1 => "ForceShort", 2 => "ForceLong", 3 => "Off", _ => "?" };
        println!("  +0x40b {:<26} = {:#04x} ({mode})", "df_nr_stock", df[0]);
    }
    if let Ok(rs) = cam.read_mem(info.nv_block + 0x411, 1, false) {
        let mode = decode_shutter_mode_stock(rs[0]);
        println!("  +0x411 {:<26} = {:#04x} ({mode})", "shutter_mode_stock", rs[0]);
    }
    if let Some(base_path) = diff_opt {
        let base = read(&base_path)?;
        let n = base.len().min(nv.len());
        let mut diffs = 0usize;
        println!("\nDiff vs {}:", base_path.display());
        for i in 0..n {
            if base[i] != nv[i] {
                println!("  +{i:#05x} ({:#010x}): {:#04x} -> {:#04x}", info.nv_block + i as u32, base[i], nv[i]);
                diffs += 1;
            }
        }
        println!("  total: {diffs} byte(s) changed");
    }
    Ok(())
}

fn cmd_screen(cam: &mut CamSession, out_path: &Path, osd_only: bool) -> Result<(), String> {
    let info = cam.bridge_info()?;
    let _ = cam.send(0x9504, &[5, 0, 0], &[])?; // hw_dcache_clean()
    let t0 = Instant::now();
    let clut_raw = cam.read_mem(info.clut, 1024, false)?;
    let osd = cam.read_mem(info.osd_fb, 640 * 480, false)?;
    let argb = cam.read_mem(info.argb_fb, 640 * 480 * 2, false)?;
    let lv = if !osd_only && info.lv_y >= 0xA080_0000 && info.lv_cb >= 0xA080_0000 && info.lv_cr >= 0xA080_0000 {
        let y = cam.read_mem(info.lv_y, 640 * 480, false)?;
        let cb = cam.read_mem(info.lv_cb, 320 * 240, false)?;
        let cr = cam.read_mem(info.lv_cr, 320 * 240, false)?;
        Some((y, cb, cr))
    } else {
        None
    };

    // Milbeaut OSD0 CLUT entries are [alpha(0..15), Y, Cb, Cr]
    let mut clut = [[0u8; 4]; 256];
    for (i, c) in clut.iter_mut().enumerate() {
        let raw = &clut_raw[i * 4..i * 4 + 4];
        let a = raw[0].min(15) * 17;
        if a != 0 {
            let [r, g, b] = ycc_to_rgb(raw[1], raw[2], raw[3]);
            *c = [r, g, b, a];
        }
    }
    let mut pixels = Vec::with_capacity(640 * 480);
    for row in 0..480usize {
        for col in 0..640usize {
            let idx = row * 640 + col;
            let mut px = if let Some((y, cb, cr)) = &lv {
                let cidx = (row / 2) * 320 + (col / 2);
                ycc_to_rgb(y[idx], cb[cidx], cr[cidx])
            } else {
                [0, 0, 0]
            };
            // RGBA4444 big-endian overlay plane
            let a16 = u16::from_be_bytes([argb[idx * 2], argb[idx * 2 + 1]]);
            let aa = (a16 & 0xF) as u8;
            if aa != 0 {
                let r4 = ((a16 >> 12) & 0xF) as u8 * 17;
                let g4 = ((a16 >> 8) & 0xF) as u8 * 17;
                let b4 = ((a16 >> 4) & 0xF) as u8 * 17;
                px = blend_osd(px[0], px[1], px[2], [r4, g4, b4, aa * 17]);
            }
            px = blend_osd(px[0], px[1], px[2], clut[usize::from(osd[idx])]);
            pixels.push(px);
        }
    }
    let is_png = out_path.extension().and_then(|s| s.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if is_png {
        let mut buf = Vec::new();
        write_rgb_png(&mut buf, 640, 480, &pixels).map_err(|e| format!("encode png: {e}"))?;
        write(out_path, &buf)?;
    } else {
        let mut ppm = Vec::with_capacity(15 + pixels.len() * 3);
        ppm.extend_from_slice(b"P6\n640 480\n255\n");
        for p in &pixels {
            ppm.extend_from_slice(p);
        }
        write(out_path, &ppm)?;
    }
    println!(
        "captured 640x480 live screen ({}) -> {} in {:.2}s",
        if lv.is_some() { "LV+ARGB+OSD0" } else { "ARGB+OSD0" },
        out_path.display(),
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

const FW_STAGE_CHUNK: usize = 0xFC00; // 63 KiB (64,512 + 12 = 64,524 B <= 64 KiB tx buf - 512 B USB guard, never % 64)
const FW_UPDATER_SCREEN: u32 = 0x3B; // stock Firmware Update confirmation screen (DP1M/DP2M/DP3M)
const FW_UPDATER_EVT_KIND: u32 = 4; // stock dialog_post event group (screen_post(4, sub))
const FW_UPDATER_EVT_CONFIRM: u32 = 0x12; // dialog "Yes" confirm; screen 0x3B still enforces stock can_update == 1

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FlashOpts {
    stage_only: bool,
    confirm: bool,
    force_battery: bool,
}

/// minimum gauge OCV for the SOC-based live-view sag allowance (mV)
const FLASH_MIN_OCV_MV: u16 = 3700;

/// flash battery gate: plain voltage, or stock-style SOC > 60% with bounded live-view sag
fn check_flash_battery_gate(bat_mv: Option<u32>, power: Option<PowerTelemetry>, force: bool) -> Result<(), String> {
    if force {
        return Ok(());
    }
    let Some(mv) = bat_mv else {
        return Err("REFUSING flash without valid battery telemetry; charge battery or pass --force-battery".into());
    };
    if mv >= BAT_ACTIVE_MV {
        return Ok(());
    }
    if let Some(p) = power
        && p.soc_pct > SOC_LEVEL4_PCT
        && mv >= BAT_LV_SAG_MV
        && p.boot_mv >= FLASH_MIN_OCV_MV
    {
        return Ok(());
    }
    let soc = power.map_or_else(
        || "SOC n/a".into(),
        |p| format!("SOC {}%, OCV {:.2} V", p.soc_pct, f64::from(p.boot_mv) / 1000.0),
    );
    Err(format!(
        "REFUSING flash on low battery ({:.2} V < {:.2} V, {soc}; or need SOC > {SOC_LEVEL4_PCT}% with >= {:.2} V \
         load and >= {:.2} V OCV); charge battery, switch to Playback to cut live-view draw, or pass --force-battery",
        f64::from(mv) / 1000.0,
        f64::from(BAT_ACTIVE_MV) / 1000.0,
        f64::from(BAT_LV_SAG_MV) / 1000.0,
        f64::from(FLASH_MIN_OCV_MV) / 1000.0,
    ))
}

fn validate_flash_opts(opts: FlashOpts) -> Result<(), String> {
    if opts.stage_only && opts.confirm {
        return Err("--confirm cannot be combined with --stage-only".into());
    }
    Ok(())
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

#[derive(Debug, PartialEq, Eq)]
struct FwPkgMeta {
    model_digit: u8,
    ver_num: u32,
    ver_str: String,
}

fn validate_fw_package(bytes: &[u8]) -> Result<FwPkgMeta, String> {
    if bytes.len() < 0x100 || bytes.len() > 0x0200_0000 {
        return Err(format!("firmware package size {} B out of valid range (256 B .. 32 MiB)", bytes.len()));
    }
    if &bytes[0..8] != b"SIGMA.CO" {
        return Err("invalid firmware package: missing 'SIGMA.CO' header at +0x00".into());
    }
    if &bytes[0x80..0x88] != b"FUJITSU!" {
        return Err("invalid firmware package: missing 'FUJITSU!' header at +0x80".into());
    }
    if bytes[8] != b'D' || bytes[9] != b'P' || bytes[11] != b'M' || !matches!(bytes[10], b'1'..=b'3') {
        return Err(format!("unsupported firmware model tag {:?}", String::from_utf8_lossy(&bytes[8..12])));
    }
    if bytes[0x70] != 0x31 {
        return Err(format!("unexpected stage flags {:#04x} at +0x70 (expected 0x31)", bytes[0x70]));
    }
    let pkg = dp2m_emu::image::Package::from_bytes(bytes.to_vec())?;
    if bytes.len() != pkg.model.pkg_len() {
        return Err(format!(
            "invalid {} package size {} B (expected {} B including all segments)",
            pkg.model.name(),
            bytes.len(),
            pkg.model.pkg_len()
        ));
    }
    let firm = pkg.segment("m5");
    let (stored, computed) = (crate::m5::stored_checksum(firm), crate::m5::m5_checksum(firm));
    if stored != computed {
        return Err(format!("M5 checksum mismatch: header {stored:#010x}, computed {computed:#010x}"));
    }

    let model_digit = bytes[10];
    let maj = bytes[0x10];
    let dot = bytes[0x11];
    let m1 = bytes[0x12];
    let m0 = bytes[0x13];
    if !maj.is_ascii_digit() || dot != b'.' || !m1.is_ascii_digit() || !m0.is_ascii_digit() {
        return Err(format!("invalid version field {:?}", String::from_utf8_lossy(&bytes[0x10..0x18])));
    }
    let ver_num = u32::from(maj - b'0') * 100 + u32::from(m1 - b'0') * 10 + u32::from(m0 - b'0');
    let min_ver = match model_digit {
        b'1' => 104,
        b'2' => 105,
        b'3' => 102,
        _ => unreachable!(),
    };
    if ver_num < min_ver {
        return Err(format!(
            "firmware version {}.{:02} is below stock DP{}M floor {}.{:02}",
            ver_num / 100,
            ver_num % 100,
            char::from(model_digit),
            min_ver / 100,
            min_ver % 100
        ));
    }
    Ok(FwPkgMeta {
        model_digit,
        ver_num,
        ver_str: format!("{}.{:02}", ver_num / 100, ver_num % 100),
    })
}

fn fw_upd_state_addr(model_digit: u8) -> u32 {
    let Some(spec) = HilModelSpec::for_digit(model_digit) else { unreachable!() };
    spec.upd_state
}

pub(crate) fn decode_fw_upd_err(err_code: u16) -> String {
    let mut parts = Vec::new();
    for (bit, label) in [
        (0x01u16, "no card"),
        (0x04, "low battery"),
        (0x08, "USB cable"),
        (0x10, "AV cable"),
        (0x20, "remote cable"),
        (0x40, "bad version"),
        (0x80, "flash"),
    ] {
        if err_code & bit != 0 {
            parts.push(label);
        }
    }
    if parts.is_empty() {
        format!("err {err_code:#06x}")
    } else {
        format!("{} ({err_code:#06x})", parts.join(", "))
    }
}

pub(crate) fn parse_fw_upd_state(data: &[u8]) -> Result<(u16, u16), String> {
    if data.len() < 0x16 {
        return Err(format!("short UPD_STATE read ({} B < 22 B)", data.len()));
    }
    let can_update = u16::from_be_bytes([data[6], data[7]]);
    let err_code = u16::from_be_bytes([data[0x14], data[0x15]]);
    Ok((can_update, err_code))
}

fn wait_for_fw_can_update(cam: &mut CamSession, model_digit: u8) -> Result<(), String> {
    let base = fw_upd_state_addr(model_digit);
    let deadline = Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let data = cam.read_mem(base, 24, false)?;
        let (can_update, err_code) = parse_fw_upd_state(&data)?;
        if can_update != 0 {
            return Ok(());
        }
        if err_code != 0 {
            return Err(format!(
                "stock Firmware Update pre-flight refused update: {}; NOT sending --confirm",
                decode_fw_upd_err(err_code)
            ));
        }
        if Instant::now() >= deadline {
            return Err("stock Firmware Update pre-flight did not set can_update within 15s; NOT sending --confirm".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// choose next USB Data-OUT chunk length <= FW_STAGE_CHUNK such that (12 + len) is never a multiple of 64 or 512 B
fn next_fw_chunk_len(remaining: usize) -> usize {
    let mut n = remaining.min(FW_STAGE_CHUNK);
    if n > 16 && (n + 12).is_multiple_of(64) {
        n -= 16;
    }
    n
}

fn cmd_flash(cam: &mut CamSession, fw_path: &Path, opts: FlashOpts) -> Result<(), String> {
    validate_flash_opts(opts)?;
    let bytes = read(fw_path)?;
    let meta = validate_fw_package(&bytes)?;
    let host_crc = crc32_ieee(&bytes);

    let info = cam.bridge_info()?;
    if info.model_digit != meta.model_digit {
        return Err(format!(
            "REFUSING cross-model flash: image is DP{}M v{}, connected camera is DP{}M",
            char::from(meta.model_digit),
            meta.ver_str,
            char::from(info.model_digit)
        ));
    }
    let power = HilModelSpec::for_bridge(&info).and_then(|s| PowerTelemetry::read(cam, s));
    check_flash_battery_gate(info.bat_mv, power, opts.force_battery)?;

    let sd_name = format!("I:\\DP{}MV{:03}.bin", char::from(meta.model_digit), meta.ver_num);
    let soc_str = power.map_or_else(String::new, |p| format!(", SOC {}%", p.soc_pct));
    let bat_str = info
        .bat_mv
        .filter(|&mv| mv != 0)
        .map_or_else(|| "n/a".into(), |mv| format!("{:.2} V{soc_str}", f64::from(mv) / 1000.0));
    println!(
        "Flashing {} -> {} (DP{}M v{}, {:.2} MB, CRC-32 {host_crc:#010x}, battery {bat_str})",
        fw_path.display(),
        sd_name,
        char::from(meta.model_digit),
        meta.ver_str,
        bytes.len() as f64 / 1e6,
    );

    let r = cam.send(0x9505, &[1, meta.ver_num, bytes.len() as u32], &[])?;
    if r.code != PTP_OK {
        return Err(format!(
            "Dp2mFwStage(BEGIN) failed: {:#06x} ({}) — does the camera firmware include 0x9505?",
            r.code,
            ptp_resp_name(r.code)
        ));
    }

    let t0 = Instant::now();
    let mut off = 0usize;
    let mut last_pct = 101usize;
    while off < bytes.len() {
        let n = next_fw_chunk_len(bytes.len() - off);
        let r = cam.send(0x9505, &[2, off as u32, n as u32], &bytes[off..off + n]);
        match r {
            Ok(rep) if rep.code == PTP_OK => {
                off += n;
                let pct = off * 100 / bytes.len();
                if pct != last_pct && (pct.is_multiple_of(5) || off == bytes.len()) {
                    last_pct = pct;
                    let dt = t0.elapsed().as_secs_f64().max(1e-6);
                    eprint!(
                        "\r  staged {:5.2}/{:.2} MB ({:3}%)  {:.2} MB/s",
                        off as f64 / 1e6,
                        bytes.len() as f64 / 1e6,
                        pct,
                        off as f64 / 1e6 / dt
                    );
                    let _ = std::io::stderr().flush();
                }
            }
            Ok(rep) => {
                let _ = cam.send(0x9505, &[4], &[]);
                eprintln!();
                return Err(format!(
                    "Dp2mFwStage(WRITE @{off:#x}, {n} B) failed: {:#06x} ({})",
                    rep.code,
                    ptp_resp_name(rep.code)
                ));
            }
            Err(e) => {
                let _ = cam.send(0x9505, &[4], &[]);
                eprintln!();
                return Err(format!("Dp2mFwStage(WRITE @{off:#x}, {n} B): {e}"));
            }
        }
    }
    eprintln!();
    let dt_stage = t0.elapsed().as_secs_f64().max(1e-6);
    println!(
        "  upload complete: {} B in {:.2}s ({:.2} MB/s); verifying SD read-back CRC-32...",
        bytes.len(),
        dt_stage,
        bytes.len() as f64 / 1e6 / dt_stage
    );

    let tv = Instant::now();
    let rv = cam.send(0x9505, &[3], &[])?;
    if rv.code != PTP_OK || rv.data.len() < 8 {
        return Err(format!(
            "Dp2mFwStage(FINISH_VERIFY) failed: {:#06x} ({}), {} B",
            rv.code,
            ptp_resp_name(rv.code),
            rv.data.len()
        ));
    }
    let cam_bytes = u32::from_le_bytes(rv.data[0..4].try_into().unwrap()) as usize;
    let cam_crc = u32::from_le_bytes(rv.data[4..8].try_into().unwrap());
    if cam_bytes != bytes.len() || cam_crc != host_crc {
        return Err(format!(
            "SD READ-BACK VERIFY FAILED: camera read {cam_bytes} B (CRC {cam_crc:#010x}), expected {} B (CRC {host_crc:#010x}); NOT launching updater!",
            bytes.len()
        ));
    }
    println!(
        "  SD verify PASS: {cam_bytes} B, CRC-32 {cam_crc:#010x} matches host bit-exact ({:.2}s)",
        tv.elapsed().as_secs_f64()
    );

    if opts.stage_only {
        println!("Staged {sd_name} (--stage-only; run `dp2m cam act screen 0x3b` or Setup > Firmware Update to apply).");
        return Ok(());
    }

    let rl = cam.send(0x9504, &[1, FW_UPDATER_SCREEN, 0], &[])?;
    if rl.code != PTP_OK {
        return Err(format!("launch stock updater screen 0x3B failed: {:#06x} ({})", rl.code, ptp_resp_name(rl.code)));
    }
    if !opts.confirm {
        println!(
            "Opened stock Firmware Update screen (0x3B) on camera — select Yes and press OK to flash (or pass --confirm; do not power off!)."
        );
        return Ok(());
    }

    // Wait for UI task to enter screen 0x3B and finish its SD header / battery pre-flight scan before posting Yes confirm
    let wait_t0 = Instant::now();
    let mut on_updater = false;
    while wait_t0.elapsed() < std::time::Duration::from_secs(5) {
        if let Ok(cur) = cam.bridge_info()
            && cur.screen_id == FW_UPDATER_SCREEN
        {
            on_updater = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if !on_updater {
        return Err("camera did not enter Firmware Update screen (0x3B) within 5s; NOT sending --confirm".into());
    }
    // poll the actual stock pre-flight result instead of guessing an SD header-scan duration
    wait_for_fw_can_update(cam, info.model_digit)?;

    let rc = cam.send(0x9504, &[2, FW_UPDATER_EVT_KIND, FW_UPDATER_EVT_CONFIRM], &[])?;
    if rc.code != PTP_OK {
        return Err(format!(
            "confirm Firmware Update (screen 0x3B event 4/0x12) failed: {:#06x} ({})",
            rc.code,
            ptp_resp_name(rc.code)
        ));
    }

    // On can_update == 0, screen 0x3B immediately pops back via screen_back(); on can_update == 1 it stays on 0x3B
    // showing Updating... and reboots (dropping USB)
    std::thread::sleep(std::time::Duration::from_millis(500));
    if let Ok(after) = cam.bridge_info()
        && after.screen_id != FW_UPDATER_SCREEN
    {
        return Err(format!(
            "camera exited Firmware Update screen (0x3B -> {:#04x}): stock pre-flight check refused update (check battery, SD card, version, or USB cable guard on older firmware — if running older firmware, unplug USB and confirm on LCD)",
            after.screen_id
        ));
    }
    println!(
        "Confirmed Firmware Update on camera (screen 0x3B -> event 4/0x12) — flashing in progress; do not power off until camera reboots!"
    );
    Ok(())
}

/// Parse Canon EOS `0x9116` GetEventData records and return any `0xC186` RequestObjectTransfer `(handle, size)` pairs.
fn parse_eos_transfer_events(data: &[u8]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let sz = u32::from_le_bytes(data[off..off + 4].try_into().unwrap()) as usize;
        let code = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap());
        if sz < 8 || off + sz > data.len() {
            break;
        }
        // Match firmware/m6m/usb.c (libgphoto2 PTP_cee_OI_* layout):
        // +0x08 handle, +0x0C format (0x3801), +0x10 reserved (0), +0x14 ObjectSize, +0x18 reserved (0), +0x1C name
        if code == 0xC186 && sz >= 24 {
            let handle = u32::from_le_bytes(data[off + 8..off + 12].try_into().unwrap());
            let obj_sz = u32::from_le_bytes(data[off + 20..off + 24].try_into().unwrap());
            out.push((handle, obj_sz));
        }
        off += sz;
    }
    out
}

fn cmd_reg_io(
    cam: &mut CamSession,
    kind: &str,
    sub: &str,
    pos: &[&str],
    out_opt: Option<PathBuf>,
    diff_opt: Option<PathBuf>,
) -> Result<(), String> {
    let (base_sub, max_reg, label) = match kind {
        "fpga" => (1u32, 0xF4u32, "FPGA"),
        "imager" => (4u32, 0xFBu32, "F20 Imager"),
        _ => unreachable!(),
    };
    match sub {
        "read" => {
            let reg_s = pos.get(1).ok_or_else(|| format!("usage: dp2m cam {kind} read <reg>"))?;
            let reg = parse_u32_auto(reg_s)?;
            if reg >= max_reg {
                return Err(format!("{label} reg {reg:#04x} out of range (0x00..{:#04x})", max_reg - 1));
            }
            let r = cam.send(0x9506, &[base_sub, reg, 0], &[])?;
            if r.code != PTP_OK || r.params.is_empty() {
                return Err(format!("Dp2mRegIO({label} read {reg:#04x}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            let val = r.params[0] & 0xFF;
            println!("{label}[{reg:#04x}] = {val:#04x} ({val})");
            Ok(())
        }
        "write" => {
            let reg_s = pos.get(1).ok_or_else(|| format!("usage: dp2m cam {kind} write <reg> <val>"))?;
            let val_s = pos.get(2).ok_or_else(|| format!("usage: dp2m cam {kind} write <reg> <val>"))?;
            let reg = parse_u32_auto(reg_s)?;
            let val = parse_u32_auto(val_s)?;
            if reg >= max_reg || val > 0xFF {
                return Err(format!("{label} write({reg:#x}, {val:#x}) out of range"));
            }
            let r = cam.send(0x9506, &[base_sub + 1, reg, val], &[])?;
            if r.code != PTP_OK {
                return Err(format!(
                    "Dp2mRegIO({label} write {reg:#04x}={val:#04x}) failed: {:#06x} ({})",
                    r.code,
                    ptp_resp_name(r.code)
                ));
            }
            println!("{label}[{reg:#04x}] <- {val:#04x} [OK]");
            Ok(())
        }
        "dump" => {
            let r = cam.send(0x9506, &[base_sub + 2, 0, 0], &[])?;
            if r.code != PTP_OK || r.data.len() != max_reg as usize {
                return Err(format!(
                    "Dp2mRegIO({label} dump) failed: {:#06x} ({}), {} B",
                    r.code,
                    ptp_resp_name(r.code),
                    r.data.len()
                ));
            }
            if let Some(p) = out_opt {
                write(&p, &r.data)?;
                println!("wrote {} {label} registers to {}", r.data.len(), p.display());
            } else {
                println!("{label} registers (0x00..{:#04x}, {} regs):", max_reg - 1, r.data.len());
                print_hexdump(0, &r.data);
            }
            if let Some(base_path) = diff_opt {
                let base = read(&base_path)?;
                let mut diffs = 0usize;
                println!("\nDiff vs {}:", base_path.display());
                for (i, (&before, &after)) in base.iter().zip(&r.data).enumerate() {
                    if before != after {
                        println!("  reg {i:#04x}: {before:#04x} -> {after:#04x}");
                        diffs += 1;
                    }
                }
                println!("  total: {diffs} register(s) changed");
            }
            Ok(())
        }
        _ => Err(format!("unknown {kind} subcommand '{sub}' (expected read|write|dump)")),
    }
}

fn cmd_snap(cam: &mut CamSession, out_opt: Option<PathBuf>, timeout_secs: u64) -> Result<(), String> {
    let _ = cam.send(0x9114, &[1], &[])?; // SetRemoteMode(1)
    let _ = cam.send(0x9115, &[1], &[])?; // SetEventMode(1)
    let _ = cam.send(0x9116, &[], &[])?;  // drain any stale pending EOS events
    let t0 = Instant::now();
    let r = cam.send(0x910F, &[], &[])?;  // RemoteRelease
    if r.code != PTP_OK {
        return Err(format!(
            "EOS RemoteRelease (0x910F) failed: {:#06x} ({}) — check USB Mode = EOS",
            r.code,
            ptp_resp_name(r.code)
        ));
    }
    let deadline = std::time::Duration::from_secs(timeout_secs.max(1));
    let (handle, size) = loop {
        let ev = cam.send(0x9116, &[], &[])?;
        if ev.code == PTP_OK
            && let Some(&found) = parse_eos_transfer_events(&ev.data).last()
        {
            break found;
        }
        if t0.elapsed() >= deadline {
            return Err(format!("timed out after {timeout_secs}s waiting for EOS 0xC186 capture event"));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    };
    let dt_cap = t0.elapsed().as_secs_f64();
    let oi = cam.send(0x9103, &[handle], &[])?;
    let name = if oi.code == PTP_OK {
        parse_object_info(&oi.data).map_or_else(|_| format!("snap_{handle:08x}.jpg"), |i| sanitize_ptp_filename(&i.filename, handle))
    } else {
        format!("snap_{handle:08x}.jpg")
    };
    let dest = out_opt.unwrap_or_else(|| PathBuf::from(&name));
    let tp = Instant::now();
    let bytes = pull_handle_bytes(cam, handle, size)?;
    let _ = cam.send(0x9117, &[handle], &[])?; // TransferComplete
    let dt_pull = tp.elapsed().as_secs_f64().max(1e-6);
    write(&dest, &bytes)?;
    println!(
        "captured {handle:#010x} ({name}, {} B) in {dt_cap:.2}s; pulled -> {} in {dt_pull:.2}s ({:.2} MB/s)",
        bytes.len(),
        dest.display(),
        bytes.len() as f64 / 1e6 / dt_pull
    );
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> Result<(), CliError> {
    if args.first().map(String::as_str) == Some("hil") {
        let (device, opts) = crate::hil::parse_hil_args(&args[1..])?;
        let mut cam = CamSession::open(&device, 6.0)?;
        return crate::hil::cmd_hil(root, &mut cam, &opts);
    }
    run_cmd(root, args).map_err(CliError::from)
}

fn run_cmd(root: &Path, args: &[String]) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(CAM_USAGE.into());
    };
    let rest = &args[1..];
    match sub {
        "info" => {
            let a = Args::parse(rest, &["--device"], &[])?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_info(&mut cam)
        }
        "ls" => {
            let a = Args::parse(rest, &["--device"], &[])?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_ls(&mut cam)
        }
        "pull" => {
            let a = Args::parse(rest, &["--device", "--out"], &[])?;
            let target = a.positional.first().ok_or("usage: dp2m cam pull <handle_hex|all> [--out <file|dir>]")?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_pull(&mut cam, target, a.path("--out"))
        }
        "bench" => {
            let a = Args::parse(rest, &["--device", "--handle", "--bytes"], &[])?;
            let max_bytes: u32 = a.get("--bytes", 8 * 1024 * 1024)?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_bench(&mut cam, a.value("--handle"), max_bytes)
        }
        "peek" => {
            let a = Args::parse(rest, &["--device", "--syms", "--out"], &["--mmio"])?;
            let tok = a.positional.first().ok_or("usage: dp2m cam peek <va|sym> [len] [--mmio] [--out <file>]")?;
            let va = parse_u32_or_sym(root, tok, a.path("--syms"))?;
            let len = a.positional.get(1).map_or(Ok(64u32), |s| parse_u32_auto(s))?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            let data = cam.read_mem(va, len, a.has("--mmio"))?;
            if let Some(p) = a.path("--out") {
                write(&p, &data)?;
                println!("wrote {} B from {va:#010x} to {}", data.len(), p.display());
            } else {
                print_hexdump(va, &data);
            }
            Ok(())
        }
        "poke" => {
            let a = Args::parse(rest, &["--device", "--syms", "--width"], &["--mmio"])?;
            let tok = a.positional.first().ok_or("usage: dp2m cam poke <va|sym> <val> [--width 1|2|4] [--mmio]")?;
            let val_s = a.positional.get(1).ok_or("usage: dp2m cam poke <va|sym> <val> [--width 1|2|4] [--mmio]")?;
            let va = parse_u32_or_sym(root, tok, a.path("--syms"))?;
            let val = parse_u32_auto(val_s)?;
            let width: u32 = a.get("--width", 4)?;
            let p3 = if a.has("--mmio") {
                if width != 2 && width != 4 {
                    return Err("--mmio poke requires --width 2 or 4".into());
                }
                0x4D4D_4900 | width
            } else {
                width
            };
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            let r = cam.send(0x9503, &[va, val, p3], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mWriteMem({va:#010x}, {val:#x}, w={width}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("wrote {val:#x} ({width} B{}) -> {va:#010x} [OK]", if a.has("--mmio") { " MMIO" } else { "" });
            Ok(())
        }
        "fpga" | "imager" => {
            let a = Args::parse(rest, &["--device", "--out", "--diff"], &[])?;
            let rsub = a.positional.first().copied().ok_or_else(|| {
                format!("usage: dp2m cam {sub} <read <reg>|write <reg> <val>|dump [--out <file>] [--diff <base.bin>]>")
            })?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_reg_io(&mut cam, sub, rsub, &a.positional, a.path("--out"), a.path("--diff"))
        }
        "snap" => {
            let a = Args::parse(rest, &["--device", "--out", "--timeout"], &[])?;
            let timeout: u64 = a.get("--timeout", 20)?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_snap(&mut cam, a.path("--out"), timeout)
        }
        "act" => {
            let a = Args::parse(rest, &["--device"], &[])?;
            let kind = a.positional.first().copied().ok_or("usage: dp2m cam act <screen|post|focus|refresh|flush> [a1] [a2]")?;
            let (id, need) = match kind {
                "screen" => (1u32, 1usize),
                "post" => (2, 2),
                "focus" => (3, 2),
                "refresh" => (4, 0),
                "flush" => (5, 0),
                _ => return Err(format!("unknown action '{kind}' (expected screen|post|focus|refresh|flush)")),
            };
            if a.positional.len() - 1 < need {
                return Err(format!("action '{kind}' requires {need} argument(s)"));
            }
            let a1 = a.positional.get(1).map_or(Ok(0), |s| parse_u32_auto(s))?;
            let a2 = a.positional.get(2).map_or(Ok(0), |s| parse_u32_auto(s))?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            let r = cam.send(0x9504, &[id, a1, a2], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mAction({kind}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("action {kind}({a1:#x}, {a2:#x}) -> OK");
            Ok(())
        }
        "nvram" => {
            let a = Args::parse(rest, &["--device", "--out", "--diff"], &[])?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_nvram(&mut cam, a.path("--out"), a.path("--diff"))
        }
        "screen" => {
            let a = Args::parse(rest, &["--device"], &["--osd-only"])?;
            let out = PathBuf::from(a.positional.first().ok_or("usage: dp2m cam screen <out.png|out.ppm> [--osd-only]")?);
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_screen(&mut cam, &out, a.has("--osd-only"))
        }
        "flash" => {
            let a = Args::parse(rest, &["--device"], &["--stage-only", "--confirm", "--force-battery"])?;
            let fw = PathBuf::from(
                a.positional
                    .first()
                    .ok_or("usage: dp2m cam flash <DPxMVxxx.bin> [--stage-only] [--confirm] [--force-battery]")?,
            );
            let opts = FlashOpts {
                stage_only: a.has("--stage-only"),
                confirm: a.has("--confirm"),
                force_battery: a.has("--force-battery"),
            };
            validate_flash_opts(opts)?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_flash(&mut cam, &fw, opts)
        }
        "raw" => {
            let a = Args::parse(rest, &["--device", "--out"], &[])?;
            let op_s = a.positional.first().ok_or("usage: dp2m cam raw <opcode_hex> [p1 p2 ...] [--out <file>]")?;
            let op = u16::try_from(parse_hex(op_s)?).map_err(|_| format!("opcode '{op_s}' out of u16 range"))?;
            let mut params = Vec::new();
            for p in a.positional.iter().skip(1) {
                params.push(parse_u32_auto(p)?);
            }
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            let r = cam.send(op, &params, &[])?;
            println!(
                "op {op:#06x} -> resp {:#06x} ({}) params={:x?} data={} B",
                r.code,
                ptp_resp_name(r.code),
                r.params,
                r.data.len()
            );
            if let Some(p) = a.path("--out") {
                write(&p, &r.data)?;
                println!("wrote {} B to {}", r.data.len(), p.display());
            } else if !r.data.is_empty() {
                print_hexdump(0, &r.data[..r.data.len().min(256)]);
                if r.data.len() > 256 {
                    println!("... ({} more bytes; pass --out <file> to save all)", r.data.len() - 256);
                }
            }
            Ok(())
        }
        _ => Err(CAM_USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_info_parse_roundtrip() {
        let words: [u32; 18] = [
            PTP_BRIDGE_MAGIC, 0x3235, 98765, 0x15, 14, 7, 2, 18, 1, (-123i32) as u32,
            0xA093_9684, 0xA07D_EC54, 0xA213_0000, 0xA21D_8C00, 0xA240_0000, 0xA245_0000, 0xA247_0000, 42,
        ];
        let mut bytes = Vec::with_capacity(72);
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let info = BridgeInfo::parse(&bytes).expect("parse BridgeInfo");
        assert_eq!(info.model_digit, b'2');
        assert_eq!(info.ver_minor, b'5');
        assert_eq!(info.uptime_ms, 98765);
        assert_eq!(info.focus_pos, -123);
        assert_eq!(info.nv_block, 0xA093_9684);
        assert_eq!(info.lv_fcnt, 42);
    }

    #[test]
    fn pull_filename_sanitizes_and_dedupes() {
        assert_eq!(sanitize_ptp_filename("../../etc/passwd", 0x12), "passwd");
        assert_eq!(sanitize_ptp_filename("D:\\DCIM\\100SIGMA\\SDI0001.JPG", 0x12), "SDI0001.JPG");
        assert_eq!(sanitize_ptp_filename("..", 0xAB), "object_000000ab.bin");
        assert_eq!(sanitize_ptp_filename("", 0xCD), "object_000000cd.bin");
        let mut seen = std::collections::HashSet::new();
        assert_eq!(unique_pull_name(&mut seen, "SDI0001.JPG", 0x0001_0001), "SDI0001.JPG");
        assert_eq!(unique_pull_name(&mut seen, "sdi0001.jpg", 0x0002_0001), "sdi0001_00020001.jpg");
    }

    #[test]
    fn fw_flash_crc_validate_and_chunking() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/DP2MV105.bin"))
            .expect("read stock DP2M package");
        let meta = validate_fw_package(&bytes).expect("valid DP2M 1.05 package");
        assert_eq!(meta, FwPkgMeta { model_digit: b'2', ver_num: 105, ver_str: "1.05".into() });

        // reject version below stock DP2M 1.05 floor
        let mut bad = bytes.clone();
        bad[0x10..0x14].copy_from_slice(b"1.04");
        assert!(validate_fw_package(&bad).is_err());

        // reject bad stage flags
        let mut bad = bytes.clone();
        bad[0x70] = 0x33;
        assert!(validate_fw_package(&bad).is_err());

        // reject truncated packages and M5 checksum corruption before any USB transfer
        assert!(validate_fw_package(&bytes[..bytes.len() - 1]).is_err());
        let mut bad = bytes;
        let m5_flip = dp2m_emu::image::CameraModel::Dp2m.s2_off() + 0x100;
        bad[m5_flip] ^= 1;
        assert!(validate_fw_package(&bad).is_err());

        // big-endian UPD_STATE parsing and fast-fail error decoding
        let mut upd = [0u8; 24];
        upd[6..8].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(parse_fw_upd_state(&upd).unwrap(), (1, 0));
        upd[6..8].copy_from_slice(&0u16.to_be_bytes());
        upd[0x14..0x16].copy_from_slice(&0x0014u16.to_be_bytes());
        assert_eq!(parse_fw_upd_state(&upd).unwrap(), (0, 0x0014));
        let msg = decode_fw_upd_err(0x0014);
        assert!(msg.contains("low battery") && msg.contains("AV cable"), "unexpected err decode: {msg}");
        assert!(parse_fw_upd_state(&upd[..10]).is_err());

        // chunking stays strictly inside the 64 KiB stock tx buffer (with 512 B USB packet guard) and avoids % 64 ZLP
        for rem in [52usize, 116, 500, 1012, 64512, 65524, 65536, 25_968_896] {
            let mut left = rem;
            while left > 0 {
                let n = next_fw_chunk_len(left);
                assert!(n > 0 && n <= left && n <= FW_STAGE_CHUNK);
                assert!(n + 12 + 512 <= 0x10000, "tx overflow risk: rem={rem} left={left} n={n}");
                assert_ne!((n + 12) % 64, 0, "rem={rem} left={left} n={n}");
                left -= n;
            }
        }

        // --stage-only and --confirm are mutually exclusive; all other flag combos are accepted
        assert!(validate_flash_opts(FlashOpts { stage_only: true, confirm: true, force_battery: false }).is_err());
        assert!(validate_flash_opts(FlashOpts { stage_only: true, confirm: true, force_battery: true }).is_err());
        assert!(validate_flash_opts(FlashOpts { stage_only: false, confirm: true, force_battery: false }).is_ok());
        assert!(validate_flash_opts(FlashOpts { stage_only: true, confirm: false, force_battery: false }).is_ok());
        assert!(validate_flash_opts(FlashOpts { stage_only: false, confirm: false, force_battery: false }).is_ok());
        assert_eq!((FW_UPDATER_SCREEN, FW_UPDATER_EVT_KIND, FW_UPDATER_EVT_CONFIRM), (0x3B, 4, 0x12));
    }

    #[test]
    fn flash_battery_gate_voltage_or_level4_soc_with_bounded_sag() {
        let p = |soc: u8, boot_mv: u16| Some(PowerTelemetry { soc_pct: soc, boot_mv, live_mv: 3561 });
        assert!(check_flash_battery_gate(None, None, true).is_ok());
        assert!(check_flash_battery_gate(Some(0), None, true).is_ok());
        assert!(check_flash_battery_gate(None, p(84, 3984), false).unwrap_err().contains("without valid battery telemetry"));
        assert!(check_flash_battery_gate(Some(3650), None, false).is_ok());
        assert!(check_flash_battery_gate(Some(4100), p(5, 2600), false).is_ok(), "voltage alone suffices");
        let e = check_flash_battery_gate(Some(3649), None, false).unwrap_err();
        assert!(e.contains("3.65 V") && e.contains("SOC n/a") && e.contains("Playback"), "{e}");

        // live DP2M: 84% SOC, 3984 mV OCV, 3561 mV under live-view load
        assert!(check_flash_battery_gate(Some(3561), p(84, 3984), false).is_ok());
        assert!(check_flash_battery_gate(Some(3400), p(61, 3700), false).is_ok());
        assert!(check_flash_battery_gate(Some(3561), p(60, 3984), false).is_err(), "SOC must be > 60%");
        assert!(check_flash_battery_gate(Some(3399), p(84, 3984), false).is_err());
        assert!(check_flash_battery_gate(Some(3561), p(84, 3699), false).is_err());
        let e = check_flash_battery_gate(Some(3561), p(55, 3800), false).unwrap_err();
        assert!(e.contains("3.56 V") && e.contains("SOC 55%") && e.contains("OCV 3.80 V") && e.contains("--force-battery"), "{e}");
        assert!(check_flash_battery_gate(Some(3000), p(55, 3800), true).is_ok());
    }

    #[test]
    fn eos_transfer_event_parser_extracts_c186() {
        let mut buf = Vec::new();
        // unrelated 0xC189 event (16 B)
        for w in [16u32, 0xC189, 0xD101, 0x20] {
            buf.extend_from_slice(&w.to_le_bytes());
        }
        // 0xC186 RequestObjectTransfer matching usb.c (44 B): +0x08 handle, +0x0C fmt, +0x10 rsv=0, +0x14 size, +0x18 rsv=0, +0x1C name
        for w in [44u32, 0xC186, 0x2000_0007, 0x3801, 0, 6_384_123, 0] {
            buf.extend_from_slice(&w.to_le_bytes());
        }
        buf.extend_from_slice(b"SDIM0001.JPG\0\0\0\0");
        // terminator record
        for w in [8u32, 0] {
            buf.extend_from_slice(&w.to_le_bytes());
        }
        assert_eq!(parse_eos_transfer_events(&buf), vec![(0x2000_0007, 6_384_123)]);
    }

    #[test]
    fn decode_nv_exif_meta_and_shutter_stock() {
        assert_eq!(
            decode_nv_exif_meta(0x00),
            "EXIF=On, LongExpNR=Auto, LensDist=Off, Shutter=Mechanical"
        );
        assert_eq!(
            decode_nv_exif_meta(0x04),
            "EXIF=On, LongExpNR=Auto, LensDist=On, Shutter=Mechanical"
        );
        assert_eq!(
            decode_nv_exif_meta(0x08),
            "EXIF=On, LongExpNR=Auto, LensDist=Off, Shutter=Electronic"
        );
        assert_eq!(
            decode_nv_exif_meta(0x0F),
            "EXIF=Off, LongExpNR=Off, LensDist=On, Shutter=Electronic"
        );
        assert_eq!(
            decode_nv_exif_meta(0x30),
            "EXIF=On, LongExpNR=Auto, LensDist=Off, Shutter=Mechanical, Snap=3"
        );
        assert!(decode_nv_exif_meta(0x90).contains("LensDist=Off"), "sanitized default is Off");
        for b in 0u8..=0x8Fu8 {
            let s = decode_nv_exif_meta(b);
            assert!(!s.contains("invalid"), "valid byte {b:#04x} must decode cleanly: {s}");
        }
        assert!(decode_nv_exif_meta(0x90).contains("invalid >0x8f"));
        assert!(decode_nv_exif_meta(0xFF).contains("invalid >0x8f"));
        assert_eq!(decode_shutter_mode_stock(0), "Auto (Mechanical)");
        assert_eq!(decode_shutter_mode_stock(1), "ForceMechSM2");
        assert_eq!(decode_shutter_mode_stock(2), "ForceMechSM5");
        assert_eq!(decode_shutter_mode_stock(3), "Electronic");
    }

    #[test]
    fn helper_swift_compiles_on_macos() {
        if cfg!(target_os = "macos") {
            let bin = ensure_helper_bin().expect("swiftc ImageCaptureCore helper should compile cleanly");
            assert!(bin.is_file());
        }
    }
}
