//! live USB/PTP camera debug, transfer & factory-tethering CLI (`dp2m cam ...`)

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

use dp2m_emu::image::{load_syms, write_rgb_png};

use crate::{parse_hex, read, write, Args};

const CAM_USAGE: &str = "usage:
  dp2m cam info [--device <name>]
  dp2m cam ls [--device <name>]
  dp2m cam pull <handle_hex|all> [--out <file|dir>] [--device <name>]
  dp2m cam bench [--handle <hex>] [--bytes <N>] [--device <name>]
  dp2m cam peek <va|sym> [len] [--syms <m6m.syms>] [--mmio] [--out <file>] [--device <name>]
  dp2m cam poke <va|sym> <val> [--width 1|2|4] [--syms <m6m.syms>] [--device <name>]
  dp2m cam act <screen|post|focus|refresh|flush> [a1] [a2] [--device <name>]
  dp2m cam nvram [--out <file>] [--diff <base.bin>] [--device <name>]
  dp2m cam screen <out.png|out.ppm> [--osd-only] [--device <name>]
  dp2m cam tether <caps|poll|snap|info> [--device <name>]
  dp2m cam raw <opcode_hex> [p1 p2 ...] [--out <file>] [--device <name>]";

const PTP_OK: u16 = 0x2001;
const PTP_OP_NOT_SUPPORTED: u16 = 0x2005;
const PTP_BRIDGE_MAGIC: u32 = 0x314D_3244; // "D2M1"
const PTP_READ_CHUNK: u32 = 0xFFF0; // 65,520 B (<= 0xFFF4 max PTP Data payload, 16B aligned)

/// macOS ImageCaptureCore persistent PTP session bridge (compiled once with swiftc -O and cached)
const SWIFT_HELPER_SRC: &str = r#"import Foundation
import ImageCaptureCore

func readExact(_ fh: FileHandle, _ n: Int) -> Data? {
    var out = Data()
    out.reserveCapacity(n)
    while out.count < n {
        let chunk = fh.readData(ofLength: n - out.count)
        if chunk.isEmpty { return nil }
        out.append(chunk)
    }
    return out
}

func u16le(_ d: Data, _ o: Int) -> UInt16 {
    UInt16(d[o]) | (UInt16(d[o + 1]) << 8)
}

func u32le(_ d: Data, _ o: Int) -> UInt32 {
    UInt32(d[o]) | (UInt32(d[o + 1]) << 8) | (UInt32(d[o + 2]) << 16) | (UInt32(d[o + 3]) << 24)
}

func putU16(_ d: inout Data, _ v: UInt16) {
    d.append(UInt8(v & 0xFF))
    d.append(UInt8((v >> 8) & 0xFF))
}

func putU32(_ d: inout Data, _ v: UInt32) {
    d.append(UInt8(v & 0xFF))
    d.append(UInt8((v >> 8) & 0xFF))
    d.append(UInt8((v >> 16) & 0xFF))
    d.append(UInt8((v >> 24) & 0xFF))
}

class Bridge: NSObject, ICDeviceBrowserDelegate, ICCameraDeviceDelegate {
    let browser = ICDeviceBrowser()
    let filter: String
    let timeoutSec: Double
    var cam: ICCameraDevice?
    var ready = false
    var closed = false
    var txid: UInt32 = 1

    init(filter: String, timeoutSec: Double) {
        self.filter = filter.lowercased()
        self.timeoutSec = timeoutSec
        super.init()
        browser.delegate = self
        browser.browsedDeviceTypeMask = ICDeviceTypeMask(
            rawValue: ICDeviceTypeMask.camera.rawValue | ICDeviceLocationTypeMask.local.rawValue
        )!
    }

    func start() {
        browser.start()
        DispatchQueue.global().asyncAfter(deadline: .now() + timeoutSec) {
            if !self.ready {
                fputs("error: timed out waiting for SIGMA Merrill PTP camera (check USB Mode = PTP & cable)\n", stderr)
                exit(2)
            }
        }
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didAdd device: ICDevice, moreComing: Bool) {
        guard cam == nil, let c = device as? ICCameraDevice else { return }
        let name = (c.name ?? "").lowercased()
        if !filter.isEmpty {
            if !name.contains(filter) { return }
        } else if !(name.contains("sigma") || name.contains("dp1") || name.contains("dp2") || name.contains("dp3")) {
            return
        }
        cam = c
        c.delegate = self
        c.requestOpenSession()
    }

    func deviceBrowser(_ browser: ICDeviceBrowser, didRemove device: ICDevice, moreGoing: Bool) {}
    func device(_ device: ICDevice, didOpenSessionWithError error: Error?) {
        if let e = error {
            fputs("error: open session failed: \(e.localizedDescription)\n", stderr)
            exit(3)
        }
    }
    func device(_ device: ICDevice, didCloseSessionWithError error: Error?) {
        closed = true
        exit(0)
    }
    func didRemove(_ device: ICDevice) { exit(4) }
    func cameraDevice(_ camera: ICCameraDevice, didAdd items: [ICCameraItem]) {}
    func cameraDevice(_ camera: ICCameraDevice, didRemove items: [ICCameraItem]) {}
    func cameraDevice(_ camera: ICCameraDevice, didRenameItems items: [ICCameraItem]) {}
    func cameraDeviceDidChangeCapability(_ camera: ICCameraDevice) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceiveThumbnail thumbnail: CGImage?, for item: ICCameraItem, error: Error?) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceiveMetadata metadata: [AnyHashable: Any]?, for item: ICCameraItem, error: Error?) {}
    func cameraDevice(_ camera: ICCameraDevice, didReceivePTPEvent eventData: Data) {}
    func cameraDeviceDidRemoveAccessRestriction(_ device: ICDevice) {}
    func cameraDeviceDidEnableAccessRestriction(_ device: ICDevice) {}
    func deviceDidBecomeReady(withCompleteContentCatalog camera: ICCameraDevice) {}

    func deviceDidBecomeReady(_ device: ICDevice) {
        guard !ready, let c = cam else { return }
        ready = true
        let nameData = (c.name ?? "SIGMA").data(using: .utf8) ?? Data()
        var hello = Data()
        putU16(&hello, UInt16(nameData.count))
        hello.append(nameData)
        FileHandle.standardOutput.write(hello)

        DispatchQueue.global(qos: .userInitiated).async {
            self.serveLoop(c)
        }
    }

    func serveLoop(_ c: ICCameraDevice) {
        let stdin = FileHandle.standardInput
        let stdout = FileHandle.standardOutput
        while let hdr = readExact(stdin, 3) {
            let op = u16le(hdr, 0)
            let np = Int(hdr[2])
            guard let pBytes = readExact(stdin, np * 4 + 4) else { break }
            var cmd = Data()
            putU32(&cmd, UInt32(12 + np * 4))
            putU16(&cmd, 1) // Command Container
            putU16(&cmd, op)
            putU32(&cmd, txid)
            txid &+= 1
            if np > 0 { cmd.append(pBytes.subdata(in: 0..<(np * 4))) }
            let outLen = Int(u32le(pBytes, np * 4))
            var outData: Data? = nil
            if outLen > 0 {
                guard let od = readExact(stdin, outLen) else { break }
                outData = od
            }

            let sem = DispatchSemaphore(value: 0)
            var respCode: UInt16 = 0
            var respParams = Data()
            var payload = Data()
            var errMsg: String? = nil

            c.requestSendPTPCommand(cmd, outData: outData) { (data: Data, ptpResp: Data, err: Error?) in
                if let e = err {
                    errMsg = e.localizedDescription
                }
                if ptpResp.count >= 12 {
                    respCode = u16le(ptpResp, 6)
                    if ptpResp.count > 12 {
                        respParams = ptpResp.subdata(in: 12..<ptpResp.count)
                    }
                }
                payload = data
                sem.signal()
            }
            if sem.wait(timeout: .now() + 15.0) == .timedOut {
                fputs("error: PTP opcode 0x\(String(op, radix: 16)) timed out\n", stderr)
                exit(5)
            }
            if let m = errMsg, respCode == 0 {
                fputs("error: PTP opcode 0x\(String(op, radix: 16)): \(m)\n", stderr)
                exit(6)
            }
            var reply = Data()
            putU16(&reply, respCode)
            let nr = UInt8(min(respParams.count / 4, 5))
            reply.append(nr)
            if nr > 0 { reply.append(respParams.subdata(in: 0..<(Int(nr) * 4))) }
            putU32(&reply, UInt32(payload.count))
            reply.append(payload)
            stdout.write(reply)
        }
        DispatchQueue.main.async {
            c.requestCloseSession()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { exit(0) }
        }
    }
}

let args = CommandLine.arguments
let filter = args.count > 1 ? args[1] : ""
let timeout = args.count > 2 ? (Double(args[2]) ?? 5.0) : 5.0
let bridge = Bridge(filter: filter, timeoutSec: timeout)
bridge.start()
RunLoop.main.run()
"#;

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
    let src = std::env::temp_dir().join(format!("dp2m-ptp-helper-{tag}.swift"));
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

struct CamSession {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    device_name: String,
}

impl CamSession {
    fn open(filter: &str, timeout_secs: f64) -> Result<Self, String> {
        let bin = ensure_helper_bin()?;
        let mut child = Command::new(&bin)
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
        stdout
            .read_exact(&mut nlen)
            .map_err(|_| "failed to connect to SIGMA Merrill PTP camera".to_owned())?;
        let mut name_buf = vec![0u8; usize::from(u16::from_le_bytes(nlen))];
        stdout
            .read_exact(&mut name_buf)
            .map_err(|e| format!("read device name: {e}"))?;
        let device_name = String::from_utf8_lossy(&name_buf).into_owned();
        Ok(Self { child, stdin: Some(stdin), stdout, device_name })
    }

    fn send(&mut self, opcode: u16, params: &[u32], out_data: &[u8]) -> Result<PtpReply, String> {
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
            out.extend_from_slice(&r.data);
            off += chunk;
        }
        Ok(out)
    }

    fn bridge_info(&mut self) -> Result<BridgeInfo, String> {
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
}

impl BridgeInfo {
    fn parse(d: &[u8]) -> Result<Self, String> {
        if d.len() < 72 {
            return Err(format!("Dp2mInfo truncated ({} B, expected 72 B)", d.len()));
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
        })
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
        size: u32::from_le_bytes(d[8..12].try_into().unwrap()),
        w: u32::from_le_bytes(d[0x1A..0x1E].try_into().unwrap()),
        h: u32::from_le_bytes(d[0x1E..0x22].try_into().unwrap()),
        parent: u32::from_le_bytes(d[0x26..0x2A].try_into().unwrap()),
        filename: read_ptp_str(d, &mut off),
    })
}

fn parse_u32_or_sym(root: &Path, token: &str, syms_opt: Option<PathBuf>) -> Result<u32, String> {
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
            break;
        }
        buf.extend_from_slice(&r.data);
        off += r.data.len() as u32;
    }
    Ok(buf)
}

fn cmd_pull(cam: &mut CamSession, target: &str, out_opt: Option<PathBuf>) -> Result<(), String> {
    if target.eq_ignore_ascii_case("all") {
        let dir = out_opt.unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let handles = fetch_handles(cam)?;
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
            let dest = dir.join(&info.filename);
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
    let dest = out_opt.unwrap_or_else(|| PathBuf::from(&info.filename));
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
        (0x12, "exif_meta"),
        (0x13, "extra_fx(hdf/qdate)"),
    ];
    for (off, name) in labels {
        println!("  +{off:#04x}  {:<26} = {:#04x} ({})", name, nv[off], nv[off]);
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
            let mut px = if let Some((ref y, ref cb, ref cr)) = lv {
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

fn cmd_tether(cam: &mut CamSession, sub: &str) -> Result<(), String> {
    match sub {
        "caps" => {
            let r = cam.send(0x1085, &[], &[])?;
            println!("0x1085 GetCamCanSetInfo -> {:#06x} ({}), {} B", r.code, ptp_resp_name(r.code), r.data.len());
            print_hexdump(0, &r.data);
        }
        "poll" => {
            let r = cam.send(0x1086, &[0], &[])?;
            println!("0x1086 PollCamStatus -> {:#06x} ({}), {} B", r.code, ptp_resp_name(r.code), r.data.len());
            print_hexdump(0, &r.data);
        }
        "snap" => {
            let r = cam.send(0x1084, &[0], &[])?;
            println!("0x1084 SnapCommand -> {:#06x} ({}), {} B", r.code, ptp_resp_name(r.code), r.data.len());
            if !r.data.is_empty() {
                print_hexdump(0, &r.data);
            }
        }
        "info" => {
            let r = cam.send(0x1089, &[0], &[])?;
            println!("0x1089 GetPictFileInfo -> {:#06x} ({}), {} B", r.code, ptp_resp_name(r.code), r.data.len());
            print_hexdump(0, &r.data);
        }
        _ => return Err(format!("unknown tether subcommand '{sub}' (expected caps|poll|snap|info)")),
    }
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> Result<(), String> {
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
            let a = Args::parse(rest, &["--device", "--syms", "--width"], &[])?;
            let tok = a.positional.first().ok_or("usage: dp2m cam poke <va|sym> <val> [--width 1|2|4]")?;
            let val_s = a.positional.get(1).ok_or("usage: dp2m cam poke <va|sym> <val> [--width 1|2|4]")?;
            let va = parse_u32_or_sym(root, tok, a.path("--syms"))?;
            let val = parse_u32_auto(val_s)?;
            let width: u32 = a.get("--width", 4)?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            let r = cam.send(0x9503, &[va, val, width], &[])?;
            if r.code != PTP_OK {
                return Err(format!("Dp2mWriteMem({va:#010x}, {val:#x}, w={width}) failed: {:#06x} ({})", r.code, ptp_resp_name(r.code)));
            }
            println!("wrote {val:#x} ({width} B) -> {va:#010x} [OK]");
            Ok(())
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
            let out = PathBuf::from(a.positional.first().ok_or("usage: dp2m cam screen <out.ppm> [--osd-only]")?);
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_screen(&mut cam, &out, a.has("--osd-only"))
        }
        "tether" => {
            let a = Args::parse(rest, &["--device"], &[])?;
            let tsub = a.positional.first().copied().ok_or("usage: dp2m cam tether <caps|poll|snap|info>")?;
            let mut cam = CamSession::open(a.value("--device").unwrap_or(""), 6.0)?;
            cmd_tether(&mut cam, tsub)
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
    fn helper_swift_compiles_on_macos() {
        if cfg!(target_os = "macos") {
            let bin = ensure_helper_bin().expect("swiftc ImageCaptureCore helper should compile cleanly");
            assert!(bin.is_file());
        }
    }
}
