//! live USB/PTP camera debug, transfer, flasher, & HIL diagnostics (`dp2m cam ...`)

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use dp2m_emu::image::{load_syms, write_rgb_png, CameraModel, Package};
use dp2m_emu::stock::{cs_crc32, StockMap, CS_CRC_OFF, CS_MAGIC, CS_SIZE};

use crate::{parse_hex, parse_u32_auto, read, write};

mod m5;
mod usb;

fn le32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().expect("4-byte LE"))
}

fn le64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().expect("8-byte LE"))
}

const PTP_OK: u16 = 0x2001;
const PTP_OP_NOT_SUPPORTED: u16 = 0x2005;
const PTP_BRIDGE_MAGIC: u32 = 0x314D_3244; // "D2M1"
const PTP_READ_CHUNK: u32 = 0xFFF0; // <= 0xFFF4 max PTP Data payload, 16B aligned

/// macOS ImageCaptureCore persistent PTP session bridge (compiled once w/ swiftc -O & cached)
const SWIFT_HELPER_SRC: &str = include_str!("../../../data/ptp.swift");

fn ensure_helper_bin() -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err("`dp2m cam` ImageCaptureCore transport currently requires macOS".into());
    }
    let tag = format!("{:08x}", crc32fast::hash(SWIFT_HELPER_SRC.as_bytes()));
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

struct PtpReply {
    code: u16,
    params: Vec<u32>,
    data: Vec<u8>,
}

/// macOS: ImageCaptureCore helper process; elsewhere: native USB (nusb)
enum Link {
    Helper { child: Child, stdin: Option<ChildStdin>, stdout: ChildStdout },
    Usb(usb::UsbPtp),
}

struct CamSession {
    link: Link,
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
        Ok(Self { link: Link::Helper { child, stdin: Some(stdin), stdout }, device_name })
    }

    fn open(filter: &str, timeout_secs: f64) -> Result<Self, String> {
        if !cfg!(target_os = "macos") {
            let u = usb::UsbPtp::open(filter, Duration::from_secs_f64(timeout_secs))?;
            return Ok(Self { device_name: u.name.clone(), link: Link::Usb(u) });
        }
        let bin = ensure_helper_bin()?;
        // retry after a brief settle if ImageCaptureCore is still closing or reconnecting a session
        if let Ok(s) = Self::open_once(&bin, filter, timeout_secs) {
            Ok(s)
        } else {
            std::thread::sleep(Duration::from_millis(1500));
            Self::open_once(&bin, filter, timeout_secs)
        }
    }

    fn send(&mut self, opcode: u16, params: &[u32], out_data: &[u8]) -> Result<PtpReply, String> {
        let (stdin, stdout) = match &mut self.link {
            Link::Usb(u) => return u.send(opcode, params, out_data),
            Link::Helper { stdin, stdout, .. } => (stdin.as_mut().ok_or("PTP session closed")?, stdout),
        };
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
        stdout
            .read_exact(&mut hdr)
            .map_err(|e| format!("read PTP reply {opcode:#06x}: {e}"))?;
        let code = u16::from_le_bytes([hdr[0], hdr[1]]);
        let nr = usize::from(hdr[2]);
        let mut rest = vec![0u8; nr * 4 + 4];
        stdout
            .read_exact(&mut rest)
            .map_err(|e| format!("read PTP params {opcode:#06x}: {e}"))?;
        let rparams = (0..nr).map(|i| le32(&rest, i * 4)).collect();
        let dlen = le32(&rest, nr * 4) as usize;
        let mut data = vec![0u8; dlen];
        if dlen > 0 {
            stdout
                .read_exact(&mut data)
                .map_err(|e| format!("read PTP payload {opcode:#06x} ({dlen} B): {e}"))?;
        }
        Ok(PtpReply { code, params: rparams, data })
    }

    fn read_mem(&mut self, va: u32, len: u32, mmio: bool) -> Result<Vec<u8>, String> {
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

    fn read_mmio_u32(&mut self, va: u32) -> Result<u32, u16> {
        let r = self.send(0x9502, &[va, 4, 0x4D4D_494F], &[]).map_err(|_| 0x2002u16)?;
        if r.code != PTP_OK || r.data.len() < 4 {
            return Err(r.code);
        }
        Ok(u32::from_be_bytes([r.data[0], r.data[1], r.data[2], r.data[3]]))
    }

    fn dump_reg_bank(&mut self, sub: u32, expected_len: usize) -> Result<Vec<u8>, String> {
        let r = self.send(0x9506, &[sub, 0, 0], &[])?;
        if r.code != PTP_OK || r.data.len() != expected_len {
            return Err(format!(
                "Dp2mRegIO(sub={sub}) failed: {:#06x} ({}), {} B",
                r.code,
                ptp_resp_name(r.code),
                r.data.len()
            ));
        }
        Ok(r.data)
    }

    fn bridge_info(&mut self) -> Result<BridgeInfo, String> {
        let r = self.send(0x9501, &[], &[])?;
        if r.code == PTP_OP_NOT_SUPPORTED {
            return Err("camera returned 0x2005 (OperationNotSupported) - flash dp2m-fw w/ PTP debug bridge".into());
        }
        if r.code != PTP_OK {
            return Err(format!("Dp2mInfo failed: PTP {:#06x} ({})", r.code, ptp_resp_name(r.code)));
        }
        BridgeInfo::parse(&r.data)
    }
}

impl Drop for CamSession {
    fn drop(&mut self) {
        if let Link::Helper { child, stdin, .. } = &mut self.link {
            stdin.take();
            let _ = child.wait();
        }
    }
}

#[derive(Debug)]
struct BridgeInfo {
    model_digit: u8,
    ver_minor: u8,
    uptime_ms: u32,
    screen_id: u32,
    cm: u32,
    grid: u32,
    expo_mode: u32,
    exp_comp: u32,
    focus_mode: u32,
    focus_pos: i32,
    nv_block: u32,
    clut: u32,
    osd_fb: u32,
    argb_fb: u32,
    lv_y: u32,
    lv_cb: u32,
    lv_cr: u32,
    lv_fcnt: u32,
    bat_mv: u32,
    imager_temp: i32,
    shutter_cnt: u32,
}

impl BridgeInfo {
    fn parse(d: &[u8]) -> Result<Self, String> {
        if d.len() < 84 {
            return Err(format!("Dp2mInfo truncated ({} B, expected >= 84 B)", d.len()));
        }
        let w = |i: usize| le32(d, i * 4);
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
            bat_mv: w(18),
            imager_temp: w(19) as i32,
            shutter_cnt: w(20),
        })
    }

    fn model(&self) -> Option<CameraModel> {
        let m = model_from_digit(self.model_digit)?;
        (m.stock().nv_block == self.nv_block).then_some(m)
    }
}

const fn model_from_digit(d: u8) -> Option<CameraModel> {
    match d {
        b'1' => Some(CameraModel::Dp1m),
        b'2' => Some(CameraModel::Dp2m),
        b'3' => Some(CameraModel::Dp3m),
        _ => None,
    }
}

/// gas-gauge mirror at `StockMap::power_mgr`: +0x00 u8 SOC %, +0x02 BE u16 boot/OCV mV, +0x04 BE u16 live mV
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PowerTelemetry {
    soc_pct: u8,
    boot_mv: u16,
}

impl PowerTelemetry {
    fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < 6 {
            return None;
        }
        let p = Self {
            soc_pct: b[0],
            boot_mv: u16::from_be_bytes([b[2], b[3]]),
        };
        (p.soc_pct <= 100 && (2500..=4500).contains(&p.boot_mv)).then_some(p)
    }

    fn read(cam: &mut CamSession, st: &StockMap) -> Option<Self> {
        let b = cam.read_mem(st.power_mgr, 8, false).ok()?;
        Self::decode(&b)
    }
}

fn ptp_resp_name(code: u16) -> &'static str {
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
        size: le32(d, 8),
        w: le32(d, 0x1A),
        h: le32(d, 0x1E),
        parent: le32(d, 0x26),
        filename: read_ptp_str(d, &mut off),
    })
}

fn parse_u32_or_sym(root: &Path, token: &str, syms_opt: Option<&Path>) -> Result<u32, String> {
    if token.starts_with("0x") || token.starts_with("0X") || token.chars().all(|c| c.is_ascii_digit()) {
        return parse_u32_auto(token);
    }
    let default_path = root.join("out/m6m/m6m.syms");
    let syms_path = syms_opt.unwrap_or(&default_path);
    let syms = load_syms(syms_path).map_err(|e| format!("resolve symbol '{token}' (pass --syms): {e}"))?;
    syms.get(token)
        .map(|s| s.va())
        .ok_or_else(|| format!("symbol '{token}' not found in {}", syms_path.display()))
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

fn print_byte_diff(base_path: &Path, cur: &[u8], base_va: Option<u32>) -> Result<(), String> {
    let base = read(base_path)?;
    let mut diffs = 0usize;
    println!("\nDiff vs {}:", base_path.display());
    for (i, (&before, &after)) in base.iter().zip(cur).enumerate() {
        if before != after {
            if let Some(va) = base_va {
                println!("  +{i:#05x} ({:#010x}): {before:#04x} -> {after:#04x}", va + i as u32);
            } else {
                println!("  reg {i:#04x}: {before:#04x} -> {after:#04x}");
            }
            diffs += 1;
        }
    }
    println!("  total: {diffs} byte(s) changed");
    Ok(())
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
    [
        (yf + 1.402 * crf).clamp(0.0, 255.0) as u8,
        (yf - 0.344_136 * cbf - 0.714_136 * crf).clamp(0.0, 255.0) as u8,
        (yf + 1.772 * cbf).clamp(0.0, 255.0) as u8,
    ]
}

fn cmd_info(cam: &mut CamSession) -> Result<(), String> {
    println!("Device : {}", cam.device_name);
    let gdi = cam.send(0x1001, &[], &[])?;
    if gdi.code == PTP_OK && gdi.data.len() >= 15 {
        let mut off = 8usize;
        let _vdesc = read_ptp_str(&gdi.data, &mut off);
        off += 2;
        for _ in 0..5 {
            if off + 4 <= gdi.data.len() {
                off += 4 + le32(&gdi.data, off) as usize * 2;
            }
        }
        let mfr = read_ptp_str(&gdi.data, &mut off);
        let model = read_ptp_str(&gdi.data, &mut off);
        let ver = read_ptp_str(&gdi.data, &mut off);
        let ser = read_ptp_str(&gdi.data, &mut off);
        println!("PTP    : {mfr} | {model} | v{ver} | S/N {ser}");
    }
    let gsi = cam.send(0x1005, &[0x0001_0001], &[])?;
    if gsi.code == PTP_OK && gsi.data.len() >= 27 {
        let cap = le64(&gsi.data, 6);
        let free = le64(&gsi.data, 14);
        let mut off = 26usize;
        let desc = read_ptp_str(&gsi.data, &mut off);
        println!("Storage: {desc} - {:.2} GB free / {:.2} GB total", free as f64 / 1e9, cap as f64 / 1e9);
    }
    match cam.bridge_info() {
        Ok(info) => {
            println!(
                "Bridge : DP{}M v1.0{} | uptime {:.2}s | screen {:#04x} | cm {} | grid {} | expo {} | ev {} | af {} (pos {})",
                info.model_digit as char,
                info.ver_minor as char,
                f64::from(info.uptime_ms) / 1000.0,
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
            let soc = info
                .model()
                .and_then(|m| PowerTelemetry::read(cam, m.stock()))
                .map_or_else(String::new, |p| format!(" | soc {}% (ocv {:.2} V)", p.soc_pct, f64::from(p.boot_mv) / 1000.0));
            println!(
                "Camera : battery {:.2} V ({} mV) | imager {} C | shutter {}{soc}",
                f64::from(info.bat_mv) / 1000.0,
                info.bat_mv,
                info.imager_temp,
                info.shutter_cnt
            );
        }
        Err(e) => println!("Bridge : unavailable ({e})"),
    }
    Ok(())
}

fn list_objects(cam: &mut CamSession) -> Result<Vec<(u32, ObjInfo)>, String> {
    let r = cam.send(0x1007, &[0x0001_0001, 0, 0], &[])?;
    if r.code != PTP_OK {
        return Err(format!("GetObjectHandles failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
    }
    if r.data.len() < 4 {
        return Ok(Vec::new());
    }
    let cnt = le32(&r.data, 0) as usize;
    let mut rows = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let o = 4 + i * 4;
        if o + 4 > r.data.len() {
            break;
        }
        let h = le32(&r.data, o);
        let oi = cam.send(0x1008, &[h], &[])?;
        if oi.code == PTP_OK {
            rows.push((h, parse_object_info(&oi.data)?));
        }
    }
    Ok(rows)
}

fn cmd_ls(cam: &mut CamSession) -> Result<(), String> {
    let rows = list_objects(cam)?;
    let dirs: HashMap<u32, &str> = rows
        .iter()
        .filter(|(_, info)| info.format == 0x3001)
        .map(|(h, info)| (*h, info.filename.as_str()))
        .collect();
    println!("{:<10}  {:<4}  {:>10}  {:>9}  PATH", "HANDLE", "FMT", "SIZE", "DIMS");
    for (h, info) in &rows {
        let path = match dirs.get(&info.parent) {
            Some(pn) if info.parent == 0x1000_0000 => format!("{pn}/{}", info.filename),
            Some(pn) => format!("DCIM/{pn}/{}", info.filename),
            None => info.filename.clone(),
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

fn base_ptp_name(raw: &str, handle: u32) -> String {
    Path::new(raw.rsplit('\\').next().unwrap_or(raw))
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("object_{handle:08x}.bin"), str::to_owned)
}

fn pull_handle_bytes(cam: &mut CamSession, handle: u32, size: u32) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(size as usize);
    let mut off = 0u32;
    let chunk = 262_144u32; // 256 KiB chunks (uses 64 KiB USB TX fast path)
    while off < size {
        let want = (size - off).min(chunk);
        let r = cam.send(0x101B, &[handle, off, want], &[])?;
        if r.code != PTP_OK {
            return Err(format!("GetPartialObject({handle:#010x}, {off}, {want}) failed: {:#06x}", r.code));
        }
        if r.data.is_empty() || r.data.len() > want as usize {
            return Err(format!("GetPartialObject({handle:#010x}) bad chunk {} B @ {off}/{size}", r.data.len()));
        }
        buf.extend_from_slice(&r.data);
        off += r.data.len() as u32;
    }
    Ok(buf)
}

fn cmd_pull(cam: &mut CamSession, target: &str, out_opt: Option<&Path>) -> Result<(), String> {
    if target.eq_ignore_ascii_case("all") {
        let dir = out_opt.unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let mut seen = HashSet::new();
        let mut tot_bytes = 0u64;
        let t0 = Instant::now();
        for (h, info) in list_objects(cam)? {
            if info.format == 0x3001 || info.size == 0 {
                continue;
            }
            let t1 = Instant::now();
            let bytes = pull_handle_bytes(cam, h, info.size)?;
            let mut fname = base_ptp_name(&info.filename, h);
            if !seen.insert(fname.to_ascii_lowercase()) {
                fname = format!("{h:08x}_{fname}");
            }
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
    let dest = out_opt.map_or_else(|| PathBuf::from(base_ptp_name(&info.filename, h)), Path::to_path_buf);
    let t0 = Instant::now();
    let bytes = pull_handle_bytes(cam, h, info.size)?;
    let dt = t0.elapsed().as_secs_f64().max(1e-6);
    write(&dest, &bytes)?;
    println!("pulled {} ({} B) in {:.3}s ({:.2} MB/s)", dest.display(), bytes.len(), dt, bytes.len() as f64 / 1e6 / dt);
    Ok(())
}

fn cmd_nvram(cam: &mut CamSession, out_opt: Option<&Path>, diff_opt: Option<&Path>) -> Result<(), String> {
    let info = cam.bridge_info()?;
    let nv = cam.read_mem(info.nv_block, 0x3C4, false)?;
    if let Some(p) = out_opt {
        write(p, &nv)?;
        println!("wrote {} B live NVRAM ({:#010x}) to {}", nv.len(), info.nv_block, p.display());
    } else {
        println!("Live NVRAM @ {:#010x} (0x3C4 B):", info.nv_block);
        print_hexdump(info.nv_block, &nv[..0x80]);
    }
    if let Some(base_path) = diff_opt {
        print_byte_diff(base_path, &nv, Some(info.nv_block))?;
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
        Some((
            cam.read_mem(info.lv_y, 640 * 480, false)?,
            cam.read_mem(info.lv_cb, 320 * 240, false)?,
            cam.read_mem(info.lv_cr, 320 * 240, false)?,
        ))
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
            let mut px = lv.as_ref().map_or([0, 0, 0], |(y, cb, cr)| {
                let cidx = (row / 2) * 320 + (col / 2);
                ycc_to_rgb(y[idx], cb[cidx], cr[cidx])
            });
            let a16 = u16::from_be_bytes([argb[idx * 2], argb[idx * 2 + 1]]);
            let aa = (a16 & 0xF) as u8;
            if aa != 0 {
                let r4 = ((a16 >> 12) & 0xF) as u8 * 17;
                let g4 = ((a16 >> 8) & 0xF) as u8 * 17;
                let b4 = ((a16 >> 4) & 0xF) as u8 * 17;
                px = blend_osd(px[0], px[1], px[2], [r4, g4, b4, aa * 17]);
            }
            pixels.push(blend_osd(px[0], px[1], px[2], clut[usize::from(osd[idx])]));
        }
    }
    let mut buf = Vec::new();
    write_rgb_png(&mut buf, 640, 480, &pixels).map_err(|e| format!("encode png: {e}"))?;
    write(out_path, &buf)?;
    println!(
        "captured 640x480 live screen ({}) -> {} in {:.2}s",
        if lv.is_some() { "LV+ARGB+OSD0" } else { "ARGB+OSD0" },
        out_path.display(),
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

// real NAND/NOR flash safety constants
const FW_STAGE_CHUNK: usize = 0xFC00; // <= 64 KiB stock tx buf - 512 B USB guard, never % 64
const MENU_SCREEN: u32 = 0x1B;
const FW_UPDATER_SCREEN: u32 = 0x3B;
const FW_UPDATER_EVT_KIND: u32 = 4;
const FW_UPDATER_EVT_CONFIRM: u32 = 0x12;
const BAT_ACTIVE_MV: u32 = 3650;
const BAT_LV_SAG_MV: u32 = 3400;
const SOC_LEVEL4_PCT: u8 = 60;
const FLASH_MIN_OCV_MV: u16 = 3700;

/// flash battery gate matching stock pre-flight (voltage or high SOC w/ bounded live-view sag)
fn check_flash_battery_gate(bat_mv: u32, power: Option<PowerTelemetry>) -> Result<(), String> {
    if bat_mv == 0 {
        return Err("REFUSING flash without valid battery telemetry; charge battery".into());
    }
    if bat_mv >= BAT_ACTIVE_MV {
        return Ok(());
    }
    if let Some(p) = power
        && p.soc_pct > SOC_LEVEL4_PCT
        && bat_mv >= BAT_LV_SAG_MV
        && p.boot_mv >= FLASH_MIN_OCV_MV
    {
        return Ok(());
    }
    let soc = power.map_or_else(
        || "SOC n/a".into(),
        |p| format!("SOC {}%, OCV {:.2} V", p.soc_pct, f64::from(p.boot_mv) / 1000.0),
    );
    Err(format!(
        "REFUSING flash on low battery ({:.2} V < {:.2} V, {soc}; or need SOC > {SOC_LEVEL4_PCT}% w/ >= {:.2} V \
         load & >= {:.2} V OCV); charge battery or switch to Playback",
        f64::from(bat_mv) / 1000.0,
        f64::from(BAT_ACTIVE_MV) / 1000.0,
        f64::from(BAT_LV_SAG_MV) / 1000.0,
        f64::from(FLASH_MIN_OCV_MV) / 1000.0,
    ))
}

#[derive(Debug, PartialEq, Eq)]
struct FwPkgMeta {
    model: CameraModel,
    model_digit: u8,
    ver_num: u32,
    ver_str: String,
}

fn validate_fw_package(bytes: &[u8]) -> Result<FwPkgMeta, String> {
    let pkg = Package::from_bytes(bytes.to_vec())?;
    if bytes.len() != pkg.model.pkg_len() {
        return Err(format!("invalid {} package size {} B (expected {} B)", pkg.model.name(), bytes.len(), pkg.model.pkg_len()));
    }
    if &bytes[0x80..0x88] != b"FUJITSU!" || bytes[0x70] != 0x31 {
        return Err("invalid firmware package: missing FUJITSU! header or unexpected stage flags".into());
    }
    let firm = pkg.segment("m5");
    let (stored, computed) = (crate::m5::stored_checksum(firm), crate::m5::m5_checksum(firm));
    if stored != computed {
        return Err(format!("M5 checksum mismatch: header {stored:#010x}, computed {computed:#010x}"));
    }
    let (maj, dot, m1, m0) = (bytes[0x10], bytes[0x11], bytes[0x12], bytes[0x13]);
    if !maj.is_ascii_digit() || dot != b'.' || !m1.is_ascii_digit() || !m0.is_ascii_digit() {
        return Err(format!("invalid version field {:?}", String::from_utf8_lossy(&bytes[0x10..0x18])));
    }
    let ver = (maj - b'0', (m1 - b'0') * 10 + (m0 - b'0'));
    let min_ver = pkg.model.stock_version();
    if ver < min_ver {
        return Err(format!(
            "firmware version {}.{:02} is below stock {} floor {}.{:02}",
            ver.0, ver.1, pkg.model.name(), min_ver.0, min_ver.1
        ));
    }
    let ver_num = u32::from(ver.0) * 100 + u32::from(ver.1);
    Ok(FwPkgMeta {
        model: pkg.model,
        model_digit: bytes[10],
        ver_num,
        ver_str: format!("{}.{:02}", ver.0, ver.1),
    })
}

fn decode_fw_upd_err(err_code: u16) -> String {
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

fn parse_fw_upd_state(data: &[u8]) -> Result<(u16, u16), String> {
    if data.len() < 0x16 {
        return Err(format!("short UPD_STATE read ({} B < 22 B)", data.len()));
    }
    Ok((u16::from_be_bytes([data[6], data[7]]), u16::from_be_bytes([data[0x14], data[0x15]])))
}

fn wait_for_fw_can_update(cam: &mut CamSession, model: CameraModel) -> Result<(), String> {
    let base = model.stock().upd_state;
    let deadline = Instant::now() + Duration::from_secs(15);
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
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// choose next USB Data-OUT chunk <= FW_STAGE_CHUNK so (12 + len) is never a multiple of 64 B (avoids ZLP ambiguity)
fn next_fw_chunk_len(remaining: usize) -> usize {
    let mut n = remaining.min(FW_STAGE_CHUNK);
    if n > 16 && (n + 12).is_multiple_of(64) {
        n -= 16;
    }
    n
}

fn cmd_flash(cam: &mut CamSession, fw_path: &Path, stage_only: bool, confirm: bool) -> Result<(), String> {
    let bytes = read(fw_path)?;
    let meta = validate_fw_package(&bytes)?;
    let host_crc = crc32fast::hash(&bytes);

    let info = cam.bridge_info()?;
    if info.model_digit != meta.model_digit {
        return Err(format!(
            "REFUSING cross-model flash: image is {} v{}, connected camera is DP{}M",
            meta.model.name(),
            meta.ver_str,
            char::from(info.model_digit)
        ));
    }
    let power = info.model().and_then(|m| PowerTelemetry::read(cam, m.stock()));
    check_flash_battery_gate(info.bat_mv, power)?;

    let sd_name = format!("I:\\DP{}MV{:03}.bin", char::from(meta.model_digit), meta.ver_num);
    let soc_str = power.map_or_else(String::new, |p| format!(", SOC {}%", p.soc_pct));
    println!(
        "Flashing {} -> {} ({} v{}, {:.2} MB, CRC-32 {host_crc:#010x}, battery {:.2} V{soc_str})",
        fw_path.display(),
        sd_name,
        meta.model.name(),
        meta.ver_str,
        bytes.len() as f64 / 1e6,
        f64::from(info.bat_mv) / 1000.0
    );

    let r = cam.send(0x9505, &[1, meta.ver_num, bytes.len() as u32], &[])?;
    if r.code != PTP_OK {
        return Err(format!("Dp2mFwStage(BEGIN) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
    }

    let t0 = Instant::now();
    let mut off = 0usize;
    let mut last_pct = 101usize;
    while off < bytes.len() {
        let n = next_fw_chunk_len(bytes.len() - off);
        match cam.send(0x9505, &[2, off as u32, n as u32], &bytes[off..off + n]) {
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
                return Err(format!("Dp2mFwStage(WRITE @{off:#x}, {n} B) failed: {:#06x} ({})", rep.code, ptp_resp_name(rep.code)));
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
    println!("  upload complete: {} B in {:.2}s ({:.2} MB/s); verifying SD read-back CRC-32...", bytes.len(), dt_stage, bytes.len() as f64 / 1e6 / dt_stage);

    let tv = Instant::now();
    let rv = cam.send(0x9505, &[3], &[])?;
    if rv.code != PTP_OK || rv.data.len() < 8 {
        return Err(format!("Dp2mFwStage(FINISH_VERIFY) failed: {:#06x} ({}), {} B", rv.code, ptp_resp_name(rv.code), rv.data.len()));
    }
    let (cam_bytes, cam_crc) = (le32(&rv.data, 0) as usize, le32(&rv.data, 4));
    if cam_bytes != bytes.len() || cam_crc != host_crc {
        let _ = cam.send(0x9505, &[4], &[]);
        return Err(format!(
            "SD READ-BACK VERIFY FAILED: camera read {cam_bytes} B (CRC {cam_crc:#010x}), expected {} B (CRC {host_crc:#010x}); unlinked staged file & NOT launching updater",
            bytes.len()
        ));
    }
    println!("  SD verify PASS: {cam_bytes} B, CRC-32 {cam_crc:#010x} matches host ({:.2}s)", tv.elapsed().as_secs_f64());

    if stage_only {
        println!("Staged {sd_name} (--stage-only; run `dp2m cam act screen 0x3b` or Setup > Firmware Update to apply).");
        return Ok(());
    }

    // post screen open (1, id) so Menu 0x1B clears/commits ARGB_FB & stops LV, & 0x3B paints its full backdrop
    let cur_screen = cam.bridge_info().map_or(info.screen_id, |c| c.screen_id);
    if cur_screen != MENU_SCREEN && cur_screen != FW_UPDATER_SCREEN {
        let rm = cam.send(0x9504, &[2, 1, MENU_SCREEN], &[])?;
        if rm.code == PTP_OK {
            let _ = wait_for_screen(cam, MENU_SCREEN, Duration::from_secs(2));
        }
    }

    let rl = cam.send(0x9504, &[2, 1, FW_UPDATER_SCREEN], &[])?;
    if rl.code != PTP_OK {
        return Err(format!("launch stock updater screen 0x3B failed: {:#06x} ({})", rl.code, ptp_resp_name(rl.code)));
    }
    if !confirm {
        println!("Opened stock Firmware Update screen (0x3B) on camera - select Yes & press OK to flash (or pass --confirm).");
        return Ok(());
    }

    if !wait_for_screen(cam, FW_UPDATER_SCREEN, Duration::from_secs(5)) {
        return Err("camera did not enter Firmware Update screen (0x3B) within 5s; NOT sending --confirm".into());
    }
    wait_for_fw_can_update(cam, meta.model)?;

    let rc = cam.send(0x9504, &[2, FW_UPDATER_EVT_KIND, FW_UPDATER_EVT_CONFIRM], &[])?;
    if rc.code != PTP_OK {
        return Err(format!("confirm Firmware Update failed: {:#06x} ({})", rc.code, ptp_resp_name(rc.code)));
    }
    std::thread::sleep(Duration::from_millis(500));
    if let Ok(after) = cam.bridge_info() && after.screen_id != FW_UPDATER_SCREEN {
        return Err(format!("camera exited Firmware Update screen (0x3B -> {:#04x}): stock pre-flight refused update", after.screen_id));
    }
    println!("Confirmed Firmware Update on camera (screen 0x3B -> event 4/0x12) - flashing in progress; do not power off!");
    println!("  USB drops now & nothing is monitored from here. 2/2 can take 10+ min; the camera turns itself off when done.");
    println!("  Don't remove the battery on 2/2, or for 10 min after error 0002 / 0006 (the M5 may still be writing).");
    Ok(())
}

fn wait_for_screen(cam: &mut CamSession, target: u32, timeout: Duration) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if let Ok(cur) = cam.bridge_info() && cur.screen_id == target {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn parse_eos_transfer_events(data: &[u8]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 8 <= data.len() {
        let sz = le32(data, off) as usize;
        let code = le32(data, off + 4);
        if sz < 8 || off + sz > data.len() {
            break;
        }
        if code == 0xC186 && sz >= 24 {
            out.push((le32(data, off + 8), le32(data, off + 20)));
        }
        off += sz;
    }
    out
}

#[derive(Clone, Copy)]
enum RegBank {
    Fpga,
    Imager,
}

#[derive(clap::Subcommand)]
pub(crate) enum RegIoCmd {
    Read { reg: String },
    Write { reg: String, val: String },
    Dump {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        diff: Option<PathBuf>,
    },
}

#[derive(clap::Subcommand)]
pub(crate) enum ActCmd {
    Screen { id: String },
    Post { kind: String, arg: String },
    Focus { a1: String, a2: String },
    Refresh,
    Flush,
}

fn cmd_reg_io(cam: &mut CamSession, bank: RegBank, cmd: RegIoCmd) -> Result<(), String> {
    let (base_sub, max_reg, label) = match bank {
        RegBank::Fpga => (1u32, 0xF4usize, "FPGA"),
        RegBank::Imager => (4u32, 0xFBusize, "F20 Imager"),
    };
    match cmd {
        RegIoCmd::Read { reg } => {
            let reg = parse_u32_auto(&reg)?;
            let r = cam.send(0x9506, &[base_sub, reg, 0], &[])?;
            if r.code != PTP_OK || r.params.is_empty() {
                return Err(format!("Dp2mRegIO({label} read {reg:#04x}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            let val = r.params[0] & 0xFF;
            println!("{label}[{reg:#04x}] = {val:#04x} ({val})");
            Ok(())
        }
        RegIoCmd::Write { reg, val } => {
            let reg = parse_u32_auto(&reg)?;
            let val = parse_u32_auto(&val)?;
            let r = cam.send(0x9506, &[base_sub + 1, reg, val], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mRegIO({label} write {reg:#04x}={val:#04x}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("{label}[{reg:#04x}] <- {val:#04x} [OK]");
            Ok(())
        }
        RegIoCmd::Dump { out, diff } => {
            let data = cam.dump_reg_bank(base_sub + 2, max_reg)?;
            if let Some(p) = out {
                write(&p, &data)?;
                println!("wrote {} {label} registers to {}", data.len(), p.display());
            } else {
                println!("{label} registers (0x00..{:#04x}, {} regs):", max_reg - 1, data.len());
                print_hexdump(0, &data);
            }
            if let Some(base_path) = diff {
                print_byte_diff(&base_path, &data, None)?;
            }
            Ok(())
        }
    }
}

fn cmd_snap(cam: &mut CamSession, out_opt: Option<&Path>, timeout_secs: u64) -> Result<(), String> {
    let _ = cam.send(0x9114, &[1], &[])?;
    let _ = cam.send(0x9115, &[1], &[])?;
    let _ = cam.send(0x9116, &[], &[])?;
    let t0 = Instant::now();
    let r = cam.send(0x910F, &[], &[])?;
    if r.code != PTP_OK {
        return Err(format!("EOS RemoteRelease (0x910F) failed: {:#06x} ({}) - check USB Mode = EOS", r.code, ptp_resp_name(r.code)));
    }
    let deadline = Duration::from_secs(timeout_secs.max(1));
    let (handle, size) = loop {
        let ev = cam.send(0x9116, &[], &[])?;
        if ev.code == PTP_OK && let Some(&found) = parse_eos_transfer_events(&ev.data).last() {
            break found;
        }
        if t0.elapsed() >= deadline {
            return Err(format!("timed out after {timeout_secs}s waiting for EOS 0xC186 capture event"));
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let dt_cap = t0.elapsed().as_secs_f64();
    let oi = cam.send(0x9103, &[handle], &[])?;
    let name = if oi.code == PTP_OK {
        parse_object_info(&oi.data).map_or_else(|_| format!("snap_{handle:08x}.jpg"), |i| base_ptp_name(&i.filename, handle))
    } else {
        format!("snap_{handle:08x}.jpg")
    };
    let dest = out_opt.map_or_else(|| PathBuf::from(&name), Path::to_path_buf);
    let tp = Instant::now();
    let bytes = pull_handle_bytes(cam, handle, size)?;
    let _ = cam.send(0x9117, &[handle], &[])?;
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

fn sample_lv_fps(cam: &mut CamSession) -> f64 {
    let Ok(i0) = cam.bridge_info() else { return 0.0 };
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let Ok(i1) = cam.bridge_info() else { return 0.0 };
    let up_ms = i1.uptime_ms.wrapping_sub(i0.uptime_ms);
    let dt = if up_ms == 0 || up_ms > 10_000 { t0.elapsed().as_secs_f64() } else { f64::from(up_ms) / 1000.0 };
    f64::from(i1.lv_fcnt.wrapping_sub(i0.lv_fcnt)) / dt.max(1e-3)
}

/// read-only live hardware diagnostic probe (never writes NOR/flash)
fn cmd_hil(root: &Path, cam: &mut CamSession, syms: Option<&Path>) -> Result<(), String> {
    let info = cam.bridge_info()?;
    let model = info.model().ok_or_else(|| {
        format!("unrecognized model digit {:#04x} or nv_block mismatch ({:#010x})", info.model_digit, info.nv_block)
    })?;
    let st = model.stock();
    let power = PowerTelemetry::read(cam, st);
    let mut failed = false;
    let mut row = |ok: bool, id: &str, detail: String| {
        if !ok {
            failed = true;
        }
        println!("  [{}] {:<20} {detail}", if ok { "PASS" } else { "FAIL" }, id);
    };

    let soc = power.map_or_else(|| "n/a".to_owned(), |p| format!("{}% (ocv {:.2} V)", p.soc_pct, f64::from(p.boot_mv) / 1000.0));
    println!(
        "HIL {} v1.0{} | screen {:#04x} | bat {} mV ({soc}) | temp {} C | shutter {}",
        model.name(),
        char::from(info.ver_minor),
        info.screen_id,
        info.bat_mv,
        info.imager_temp,
        info.shutter_cnt
    );

    let ptrs_ok = info.osd_fb >= 0xA070_0000 && info.argb_fb >= 0xA070_0000 && info.clut >= 0xA070_0000;
    row(ptrs_ok, "sdram_buffers", format!("osd={:#x} argb={:#x} clut={:#x}", info.osd_fb, info.argb_fb, info.clut));

    match cam.read_mem(st.upd_state, 24, false).and_then(|b| parse_fw_upd_state(&b)) {
        Ok((can, err)) => {
            let ok = info.screen_id == FW_UPDATER_SCREEN || (can == 0 && err == 0);
            row(ok, "upd_state", format!("can={can} err={}", decode_fw_upd_err(err)));
        }
        Err(e) => row(false, "upd_state", e),
    }

    match (cam.read_mmio_u32(0x9000_0120), cam.read_mmio_u32(0x9000_012C)) {
        (Ok(c120), Ok(c12c)) => {
            let rec0_gated = (c12c & (1 << 20)) != 0 && (c120 & 0x0180) == 0x0180;
            let rec1_gated = (c12c & (1 << 21)) != 0 && (c120 & 0x0C00) == 0x0C00;
            row(c12c != 0, "clkstop", format!("120={c120:#010x} 12c={c12c:#010x} rec0_gated={rec0_gated} rec1_gated={rec1_gated}"));
        }
        _ => row(false, "clkstop", "MMIO read failed".to_owned()),
    }
    let gpios: Vec<String> = [
        ("led", 0x9000_100Cu32),
        ("fpga_ack", 0x9000_1010),
        ("vtt", 0x9000_1020),
        ("f20_pwr", 0x9000_1028),
        ("fpga_susp", 0x9000_1034),
    ]
    .into_iter()
    .map(|(n, va)| cam.read_mmio_u32(va).map_or_else(|_| format!("{n}=err"), |v| format!("{n}={v:#x}")))
    .collect();
    println!("  [INFO] {:<20} {}", "gpios", gpios.join(" "));

    if let Ok(rc) = cam.read_mem(st.rec_refcnt, 8, false) {
        println!("  [INFO] {:<20} {}", "rec_refcnt", hex::encode(rc));
    }
    for (name, va) in [("mmio_im_b2y", 0x6002_F000u32), ("mmio_im_rec0", 0x600B_0000), ("mmio_im_disp", 0x600D_0000)] {
        match cam.read_mmio_u32(va) {
            Ok(v) => row(true, name, format!("{v:#010x}")),
            Err(c) => row(false, name, format!("PTP {c:#06x} ({})", ptp_resp_name(c))),
        }
    }

    if info.screen_id == 0x15 {
        let fps = sample_lv_fps(cam);
        println!("  [INFO] {:<20} {fps:.2} fps", "lv_cadence");
    }

    match cam.dump_reg_bank(3, 0xF4) {
        Ok(fpga) => {
            let mir = cam
                .read_mem(st.fpga_mirror, 0xF4, false)
                .ok()
                .map_or_else(|| "n/a".to_owned(), |m| format!("{}/244", fpga.iter().zip(&m).filter(|(a, b)| a == b).count()));
            let clients = cam
                .read_mem(st.fpga_clients, 2, false)
                .ok()
                .map_or_else(|| "n/a".to_owned(), |b| format!("{:#06x}", u16::from_be_bytes([b[0], b[1]])));
            row(
                fpga[0] == 0x10 && fpga[1] == 0x20 && fpga[0x11] == 0x10,
                "fpga_anchors",
                format!("ver={:02x}{:02x} rst={:#04x} lock={:#04x} dfs={:#04x} mirror={mir} clients={clients}", fpga[0], fpga[1], fpga[0x0C], fpga[0x11], fpga[0x60]),
            );
        }
        Err(e) => row(false, "fpga_anchors", e),
    }

    match cam.dump_reg_bank(6, 0xFB) {
        Ok(f20) => {
            let img_st = cam.read_mem(st.img_state, 16, false).ok().map_or_else(|| "n/a".to_owned(), hex::encode);
            row(
                f20[0] == 0x14,
                "f20_anchors",
                format!("id={:#04x} 32..34={:02x}{:02x}{:02x} img_state={img_st}", f20[0], f20[0x32], f20[0x33], f20[0x34]),
            );
        }
        Err(e) => row(false, "f20_anchors", e),
    }

    if let Ok(dc) = cam.read_mem(st.dark_cache, 64, false) {
        let slots: Vec<String> = dc
            .as_chunks::<16>()
            .0
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let owner = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
                let exp = u32::from_be_bytes([b[8], b[9], b[10], b[11]]);
                format!("[{i}]t={}C own={owner:#x} exp={exp}us fb={:#x}", b[0] as i8, b[14])
            })
            .collect();
        println!("  [INFO] {:<20} {}", "dark_cache", slots.join(" | "));
    }

    if let Ok(cs_va) = parse_u32_or_sym(root, "cs", syms) {
        match cam.read_mem(cs_va, CS_SIZE as u32, false) {
            Ok(b) if b.len() == CS_SIZE => {
                let magic = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                let stored = u32::from_be_bytes([b[CS_CRC_OFF], b[CS_CRC_OFF + 1], b[CS_CRC_OFF + 2], b[CS_CRC_OFF + 3]]);
                let calc = cs_crc32(&b[..CS_CRC_OFF]);
                let state = if stored == calc { "clean" } else { "dirty (unflushed)" };
                row(magic == CS_MAGIC, "cs_nor_crc", format!("magic={magic:#010x} {state} crc={stored:#010x}/{calc:#010x}"));
            }
            Ok(b) => row(false, "cs_nor_crc", format!("short read {} B", b.len())),
            Err(e) => row(false, "cs_nor_crc", e),
        }
    }

    if failed { Err("HIL diagnostics reported FAIL".into()) } else { Ok(()) }
}

#[derive(clap::Args)]
pub(crate) struct CamArgs {
    /// USB device name substring filter
    #[arg(long, global = true, default_value = "")]
    pub(crate) device: String,
    #[command(subcommand)]
    pub(crate) cmd: CamCmd,
}

#[derive(clap::Subcommand)]
pub(crate) enum CamCmd {
    /// query bridge info, battery, temp, & framebuffer pointers
    Info,
    /// list SD card objects over PTP
    Ls,
    /// pull one object handle or `all` from SD card
    Pull {
        target: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// read M6M RAM/MMIO by VA or symbol name
    Peek {
        target: String,
        #[arg(default_value = "64")]
        len: String,
        #[arg(long)]
        syms: Option<PathBuf>,
        #[arg(long)]
        mmio: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// write M6M RAM/MMIO by VA or symbol name
    Poke {
        target: String,
        val: String,
        #[arg(long, default_value_t = 4)]
        width: u32,
        #[arg(long)]
        mmio: bool,
        #[arg(long)]
        syms: Option<PathBuf>,
    },
    /// trigger firmware action (screen|post|focus|refresh|flush)
    Act {
        #[command(subcommand)]
        cmd: ActCmd,
    },
    /// read/write/dump FPGA registers
    Fpga {
        #[command(subcommand)]
        cmd: RegIoCmd,
    },
    /// read/write/dump F20 imager registers
    Imager {
        #[command(subcommand)]
        cmd: RegIoCmd,
    },
    /// trigger shutter & pull captured image
    Snap {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 20)]
        timeout: u64,
    },
    /// dump & diff live NVRAM
    Nvram {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        diff: Option<PathBuf>,
    },
    /// capture live LCD (LV + OSD) to PNG
    Screen {
        out: PathBuf,
        #[arg(long)]
        osd_only: bool,
    },
    /// stage or flash updater package over USB PTP
    Flash {
        fw: PathBuf,
        #[arg(long, conflicts_with = "confirm")]
        stage_only: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// compare / write the M5's Bank A over USB, no SD card or updater
    M5 {
        #[command(subcommand)]
        cmd: m5::M5Cmd,
    },
    /// read-only live hardware diagnostics (clocks, MMIO, FPGA/F20, dark-cache, cs CRC)
    Hil {
        #[arg(long)]
        syms: Option<PathBuf>,
    },
    /// send raw PTP opcode w/ optional u32 params
    Raw {
        opcode: String,
        params: Vec<String>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub(crate) fn run(root: &Path, args: CamArgs) -> Result<(), String> {
    let mut cam = CamSession::open(&args.device, 20.0)?;
    match args.cmd {
        CamCmd::Info => cmd_info(&mut cam),
        CamCmd::Ls => cmd_ls(&mut cam),
        CamCmd::Pull { target, out } => cmd_pull(&mut cam, &target, out.as_deref()),
        CamCmd::Peek { target, len, syms, mmio, out } => {
            let va = parse_u32_or_sym(root, &target, syms.as_deref())?;
            let len = parse_u32_auto(&len)?;
            let data = cam.read_mem(va, len, mmio)?;
            if let Some(p) = out {
                write(&p, &data)?;
                println!("wrote {} B from {va:#010x} to {}", data.len(), p.display());
            } else {
                print_hexdump(va, &data);
            }
            Ok(())
        }
        CamCmd::Poke { target, val, width, mmio, syms } => {
            let va = parse_u32_or_sym(root, &target, syms.as_deref())?;
            let val = parse_u32_auto(&val)?;
            let p3 = if mmio {
                if width != 2 && width != 4 {
                    return Err("--mmio poke requires --width 2 or 4".into());
                }
                0x4D4D_4900 | width
            } else {
                width
            };
            let r = cam.send(0x9503, &[va, val, p3], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mWriteMem({va:#010x}, {val:#x}, w={width}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("wrote {val:#x} ({width} B{}) -> {va:#010x} [OK]", if mmio { " MMIO" } else { "" });
            Ok(())
        }
        CamCmd::Fpga { cmd } => cmd_reg_io(&mut cam, RegBank::Fpga, cmd),
        CamCmd::Imager { cmd } => cmd_reg_io(&mut cam, RegBank::Imager, cmd),
        CamCmd::Snap { out, timeout } => cmd_snap(&mut cam, out.as_deref(), timeout),
        CamCmd::Act { cmd } => {
            let (kind, id, v1, v2) = match cmd {
                ActCmd::Screen { id } => ("screen", 2u32, 1, parse_u32_auto(&id)?),
                ActCmd::Post { kind, arg } => ("post", 2, parse_u32_auto(&kind)?, parse_u32_auto(&arg)?),
                ActCmd::Focus { a1, a2 } => ("focus", 3, parse_u32_auto(&a1)?, parse_u32_auto(&a2)?),
                ActCmd::Refresh => ("refresh", 4, 0, 0),
                ActCmd::Flush => ("flush", 5, 0, 0),
            };
            let r = cam.send(0x9504, &[id, v1, v2], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mAction({kind}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("action {kind}({v1:#x}, {v2:#x}) -> OK");
            Ok(())
        }
        CamCmd::Nvram { out, diff } => cmd_nvram(&mut cam, out.as_deref(), diff.as_deref()),
        CamCmd::Screen { out, osd_only } => cmd_screen(&mut cam, &out, osd_only),
        CamCmd::Flash { fw, stage_only, confirm } => cmd_flash(&mut cam, &fw, stage_only, confirm),
        CamCmd::M5 { cmd } => m5::cmd(&mut cam, cmd),
        CamCmd::Hil { syms } => cmd_hil(root, &mut cam, syms.as_deref()),
        CamCmd::Raw { opcode, params, out } => {
            let op = u16::try_from(parse_hex(&opcode)?).map_err(|_| format!("opcode '{opcode}' out of u16 range"))?;
            let pvals: Vec<u32> = params.iter().map(|p| parse_u32_auto(p)).collect::<Result<_, _>>()?;
            let r = cam.send(op, &pvals, &[])?;
            println!("op {op:#06x} -> resp {:#06x} ({}) params={:x?} data={} B", r.code, ptp_resp_name(r.code), r.params, r.data.len());
            if let Some(p) = out {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_info_parse_roundtrip() {
        let words: [u32; 21] = [
            PTP_BRIDGE_MAGIC, 0x3235, 98765, 0x15, 14, 7, 2, 18, 1, (-123i32) as u32,
            0xA093_9684, 0xA07D_EC54, 0xA213_0000, 0xA21D_8C00, 0xA240_0000, 0xA245_0000, 0xA247_0000, 42,
            3950, 29, 6992,
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let info = BridgeInfo::parse(&bytes).expect("parse BridgeInfo");
        assert_eq!((info.model_digit, info.ver_minor, info.focus_pos, info.bat_mv, info.imager_temp, info.shutter_cnt), (b'2', b'5', -123, 3950, 29, 6992));
        assert_eq!(info.model(), Some(CameraModel::Dp2m));
        assert!(BridgeInfo::parse(&bytes[..72]).is_err());
    }

    #[test]
    fn fw_flash_validate_and_chunking() {
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/DP2MV105.bin")).expect("stock DP2M");
        let meta = validate_fw_package(&bytes).expect("valid DP2M 1.05");
        assert_eq!(meta, FwPkgMeta { model: CameraModel::Dp2m, model_digit: b'2', ver_num: 105, ver_str: "1.05".into() });

        let mut bad = bytes.clone();
        bad[0x10..0x14].copy_from_slice(b"1.04");
        assert!(validate_fw_package(&bad).is_err());

        let mut bad = bytes.clone();
        bad[0x70] = 0x33;
        assert!(validate_fw_package(&bad).is_err());

        assert!(validate_fw_package(&bytes[..bytes.len() - 1]).is_err());
        let mut bad = bytes;
        bad[CameraModel::Dp2m.s2_off() + 0x100] ^= 1;
        assert!(validate_fw_package(&bad).is_err());

        let mut upd = [0u8; 24];
        upd[6..8].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(parse_fw_upd_state(&upd).unwrap(), (1, 0));
        upd[6..8].copy_from_slice(&0u16.to_be_bytes());
        upd[0x14..0x16].copy_from_slice(&0x0014u16.to_be_bytes());
        assert_eq!(parse_fw_upd_state(&upd).unwrap(), (0, 0x0014));
        assert!(decode_fw_upd_err(0x0014).contains("low battery"));

        for rem in [52usize, 116, 500, 1012, 64512, 65524, 65536, 25_968_896] {
            let mut left = rem;
            while left > 0 {
                let n = next_fw_chunk_len(left);
                assert!(n > 0 && n <= left && n <= FW_STAGE_CHUNK);
                assert!(n + 12 + 512 <= 0x10000);
                assert_ne!((n + 12) % 64, 0);
                left -= n;
            }
        }
    }

    #[test]
    fn flash_battery_gate_and_power_telemetry() {
        let live = [0x54, 0x01, 0x0F, 0x90, 0x0D, 0xE9, 0x00, 0x00];
        assert_eq!(PowerTelemetry::decode(&live), Some(PowerTelemetry { soc_pct: 84, boot_mv: 3984 }));
        assert!(PowerTelemetry::decode(&live[..5]).is_none());

        let p = |soc: u8, boot_mv: u16| Some(PowerTelemetry { soc_pct: soc, boot_mv });
        assert!(check_flash_battery_gate(0, p(84, 3984)).is_err());
        assert!(check_flash_battery_gate(3650, None).is_ok());
        assert!(check_flash_battery_gate(3649, None).is_err());
        assert!(check_flash_battery_gate(3561, p(84, 3984)).is_ok());
        assert!(check_flash_battery_gate(3400, p(61, 3700)).is_ok());
        assert!(check_flash_battery_gate(3561, p(60, 3984)).is_err());
        assert!(check_flash_battery_gate(3399, p(84, 3984)).is_err());
        assert!(check_flash_battery_gate(3561, p(84, 3699)).is_err());
    }

    #[test]
    fn eos_transfer_event_parser_extracts_c186() {
        let mut buf: Vec<u8> = [16u32, 0xC189, 0xD101, 0x20, 44, 0xC186, 0x2000_0007, 0x3801, 0, 6_384_123, 0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        buf.extend_from_slice(b"SDIM0001.JPG\0\0\0\0");
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse_eos_transfer_events(&buf), vec![(0x2000_0007, 6_384_123)]);
    }
}
