//! a DP1M on USB/IP, for trying `dp2m cam` w/ a real host controller driver but no camera (WSL's & Linux' vhci):
//!   DP2M_USBIP=127.0.0.1:3240 cargo test --release -p dp2m --test integration usbip_camera -- --ignored --nocapture
//!   sudo modprobe vhci-hcd ; sudo usbip attach -r 127.0.0.1 -b 1-1 ; dp2m cam info
//! descriptors are the camera's, vendor ops run in the built M6M firmware, 0x9507 goes on into the M5's.
//! DP2M_USBIP_PKG: package the M5's NOR comes from, for `m5 diff` & `m5 flash`.
//! `dp2m cam raw 0x95FF n`: the "camera" goes off after n more vendor ops & can be attached again.
//! 4 MB of noise to `peek` at 0xA6000000

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA};
use dp2m_emu::image::{CameraModel, Package};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common;
use super::m5svc::Camera;

const BUSID: &[u8] = b"1-1";
const MAX_PKT: usize = 512;
const EPIPE: i32 = -32;
const ECONNRESET: i32 = -104;

/// PTP over bulk 0x81 & 0x02, events (never any) on 0x83
const CONFIG: [u8; 39] = [
    9, 2, 39, 0, 1, 1, 0, 0xC0, 1, //
    9, 4, 0, 0, 3, 6, 1, 1, 0, //
    7, 5, 0x81, 2, 0, 2, 0, //
    7, 5, 0x02, 2, 0, 2, 0, //
    7, 5, 0x83, 3, 8, 0, 10,
];

fn ptp_str(s: &str) -> Vec<u8> {
    let mut v = vec![s.len() as u8 + 1];
    v.extend(s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    v
}

fn container(ct: u16, code: u16, tid: u32, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::from((body.len() as u32 + 12).to_le_bytes());
    v.extend(ct.to_le_bytes());
    v.extend(code.to_le_bytes());
    v.extend(tid.to_le_bytes());
    v.extend(body);
    v
}

struct Urb {
    seq: u32,
    len: usize,
    buf: Vec<u8>,
}

struct Usb<'a> {
    cam: Camera<'a>,
    name: &'static str,
    device: Vec<u8>,
    rx: Vec<u8>,
    /// command waiting for its data phase
    cmd: Option<(u16, u32, [u32; 3])>,
    session: bool,
    /// packets for bulk IN, & the transfers waiting for them
    tx: VecDeque<Vec<u8>>,
    urbs: VecDeque<Urb>,
    /// vendor ops until it goes off
    off_in: Option<u32>,
}

impl Usb<'_> {
    fn push(&mut self, c: &[u8]) {
        self.tx.extend(c.chunks(MAX_PKT).map(<[u8]>::to_vec));
        if c.len().is_multiple_of(MAX_PKT) {
            self.tx.push_back(Vec::new());
        }
    }

    fn reply(&mut self, tid: u32, op: u16, (code, params, data): (u16, Vec<u32>, Vec<u8>)) {
        if !data.is_empty() {
            self.push(&container(2, op, tid, &data));
        }
        self.push(&container(3, code, tid, &params.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>()));
    }

    fn run(&mut self, op: u16, tid: u32, p: [u32; 3], data: &[u8]) {
        let r = match op {
            0x1002 => {
                let code = if std::mem::replace(&mut self.session, true) { 0x201E } else { 0x2001 };
                (code, vec![], vec![])
            }
            0x1003 => {
                self.session = false;
                (0x2001, vec![], vec![])
            }
            0x1001 => {
                let mut d = [&[100, 0, 6, 0, 0, 0, 100, 0][..], &ptp_str(""), &[0, 0], &[0; 20]].concat();
                for s in ["SIGMA", self.name, "emulated", "00000000"] {
                    d.extend(ptp_str(s));
                }
                (0x2001, vec![], d)
            }
            0x95FF => {
                self.off_in = Some(p[0]);
                (0x2001, vec![], vec![])
            }
            0x9500..=0x95FE => {
                self.off_in = self.off_in.map(|n| n.saturating_sub(1));
                self.cam.vendor(op, p, data)
            }
            _ => (0x2005, vec![], vec![]),
        };
        println!("{op:#06x} {p:x?} +{} B -> {:#06x} {:x?} +{} B", data.len(), r.0, r.1, r.2.len());
        // like the real one: CloseSession's reply comes w/ transaction 0
        self.reply(if op == 0x1003 { 0 } else { tid }, op, r);
    }

    fn bulk_out(&mut self, d: &[u8]) {
        self.rx.extend_from_slice(d);
        while self.rx.len() >= 12 {
            let w = |i: usize| u32::from_le_bytes(self.rx[i..i + 4].try_into().unwrap());
            let (len, tid) = (w(0) as usize, w(8));
            let [ct, op] = [4, 6].map(|i| u16::from_le_bytes([self.rx[i], self.rx[i + 1]]));
            assert!(len >= 12, "container of {len} B");
            if self.rx.len() < len {
                return;
            }
            let c: Vec<u8> = self.rx.drain(..len).skip(12).collect();
            match ct {
                1 => {
                    let mut p = [0; 3];
                    for (p, c) in p.iter_mut().zip(c.as_chunks::<4>().0) {
                        *p = u32::from_le_bytes(*c);
                    }
                    if matches!((op, p[0]), (0x9507, 3) | (0x9505, 2)) {
                        self.cmd = Some((op, tid, p));
                    } else {
                        self.run(op, tid, p, &[]);
                    }
                }
                2 => {
                    let (o, t, p) = self.cmd.take().expect("data w/o a command");
                    assert_eq!((o, t), (op, tid));
                    self.run(op, tid, p, &c);
                }
                _ => panic!("container type {ct}"),
            }
        }
    }

    /// `None`: stall
    fn control(&mut self, s: [u8; 8]) -> Option<Vec<u8>> {
        let index = s[2];
        Some(match (s[0], s[1], s[3]) {
            (0x80, 6, 1) => self.device.clone(),
            (0x80, 6, 2) => CONFIG.to_vec(),
            (0x80, 6, 3) => {
                let text = match index {
                    0 => return Some(vec![4, 3, 9, 4]),
                    1 => "SIGMA",
                    2 => self.name,
                    3 => "00000000",
                    _ => return None,
                };
                let mut v = vec![2 + 2 * text.len() as u8, 3];
                v.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
                v
            }
            (0x80..=0x82, 0, _) => vec![0, 0],
            (0x80, 8, _) => vec![1],
            (0x00..=0x02, 1 | 3 | 9 | 11, _) => vec![],
            // class: device reset, status
            (0x21, 0x66, _) => {
                self.tx.clear();
                self.rx.clear();
                self.cmd = None;
                self.session = false;
                println!("device reset");
                vec![]
            }
            (0xA1, 0x67, _) => vec![4, 0, 1, 0x20],
            _ => return None,
        })
    }
}

fn be(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}

fn device_info(device: &[u8]) -> Vec<u8> {
    let mut v = vec![0; 256 + 32];
    v[..9].copy_from_slice(b"/emu/dp1m");
    v[256..256 + BUSID.len()].copy_from_slice(BUSID);
    for w in [1u32, 2, 3] {
        v.extend(w.to_be_bytes()); // bus, device, high speed
    }
    for i in [8, 10, 12] {
        v.extend([device[i + 1], device[i]]);
    }
    v.extend([0, 0, 0, 1, 1, 1]); // class from the interface, config 1 of 1, 1 interface
    v
}

fn ret_submit(s: &mut TcpStream, seq: u32, status: i32, actual: usize, data: &[u8]) -> std::io::Result<()> {
    let mut v = Vec::with_capacity(48 + data.len());
    for w in [3, seq, 0, 0, 0, status as u32, actual as u32, 0, 0, 0, 0, 0] {
        v.extend(w.to_be_bytes());
    }
    v.extend(data);
    s.write_all(&v)
}

/// until the host lets go or the camera does
#[expect(clippy::panic_in_result_fn, reason = "Err = the other end let go")]
fn urbs(s: &mut TcpStream, usb: &mut Usb) -> std::io::Result<()> {
    loop {
        // a transfer ends w/ a short packet or when it's full
        while let Some(u) = usb.urbs.front_mut() {
            let mut done = false;
            while !done && let Some(p) = usb.tx.pop_front() {
                assert!(u.buf.len() + p.len() <= u.len, "babble");
                u.buf.extend_from_slice(&p);
                done = p.len() < MAX_PKT || u.buf.len() == u.len;
            }
            if !done {
                break;
            }
            let u = usb.urbs.pop_front().unwrap();
            ret_submit(s, u.seq, 0, u.buf.len(), &u.buf)?;
        }
        if usb.off_in == Some(0) {
            println!("camera off");
            return Ok(());
        }
        let mut h = [0; 48];
        s.read_exact(&mut h)?;
        let (seq, dir, ep, len) = (be(&h, 4), be(&h, 12), be(&h, 16), be(&h, 24) as usize);
        match (be(&h, 0), dir, ep) {
            (1, _, 0) => {
                let setup: [u8; 8] = h[40..48].try_into().unwrap();
                if dir == 0 {
                    s.read_exact(&mut vec![0; len])?;
                }
                match usb.control(setup) {
                    Some(mut d) => {
                        d.truncate(len);
                        let n = if dir == 0 { len } else { d.len() };
                        ret_submit(s, seq, 0, n, if dir == 0 { &[] } else { &d })?;
                    }
                    None => ret_submit(s, seq, EPIPE, 0, &[])?,
                }
            }
            (1, 0, 2) => {
                let mut d = vec![0; len];
                s.read_exact(&mut d)?;
                usb.bulk_out(&d);
                ret_submit(s, seq, 0, len, &[])?;
            }
            (1, 1, 1) => usb.urbs.push_back(Urb { seq, len, buf: Vec::new() }),
            (1, 1, 3) => {} // no events, ever
            (2, ..) => {
                let of = be(&h, 20);
                let n = usb.urbs.len();
                usb.urbs.retain(|u| u.seq != of);
                let status = if usb.urbs.len() < n { ECONNRESET } else { 0 };
                let mut v = Vec::new();
                for w in [4, seq, 0, 0, 0, status as u32, 0, 0, 0, 0, 0, 0] {
                    v.extend(w.to_be_bytes());
                }
                s.write_all(&v)?;
            }
            c => panic!("URB {c:?}"),
        }
    }
}

#[expect(clippy::panic_in_result_fn, reason = "Err = the other end let go")]
fn serve(s: &mut TcpStream, usb: &mut Usb) -> std::io::Result<()> {
    s.set_nodelay(true)?;
    let mut h = [0; 8];
    s.read_exact(&mut h)?;
    let info = device_info(&usb.device);
    match u16::from_be_bytes([h[2], h[3]]) {
        0x8005 => {
            let mut v = vec![1, 0x11, 0, 5, 0, 0, 0, 0, 0, 0, 0, 1];
            v.extend(info);
            v.extend([6, 1, 1, 0]);
            s.write_all(&v)
        }
        0x8003 => {
            let mut id = [0; 32];
            s.read_exact(&mut id)?;
            let ok = id.starts_with(BUSID);
            s.write_all(&[1, 0x11, 0, 3, 0, 0, 0, u8::from(!ok)])?;
            if !ok {
                return Ok(());
            }
            s.write_all(&info)?;
            println!("attached");
            usb.tx.clear();
            usb.rx.clear();
            usb.urbs.clear();
            (usb.cmd, usb.session, usb.off_in) = (None, false, None);
            let r = urbs(s, usb);
            println!("detached");
            r
        }
        c => panic!("USB/IP request {c:#x}"),
    }
}

#[test]
#[ignore = "serves until it's killed"]
fn usbip_camera() {
    let env = |n: &str| std::env::var(n).ok();
    let b = common::built_model(CameraModel::Dp1m).expect("DP1M_FW");
    // the PTP one of the 3 in the stock firmware
    let at = b.stock.windows(12).position(|w| w == [0x12, 1, 0, 2, 0, 0, 0, 0x40, 3, 0x10, 0x71, 0xC7]).unwrap();
    let mut cam = Camera::new(b, 1);
    let sym = |n: &str| b.build.sym(n);
    cam.m.stub_on(sym("stock_bat_mv"), |c| {
        c.write_bytes(c.r[0], &4000u16.to_be_bytes());
        Some(0)
    });
    cam.m.stub_on(sym("stock_imager_temp"), |c| {
        c.write_bytes(c.r[0], &[25]);
        Some(0)
    });
    let power = cam.m.stock().power_mgr;
    cam.m.wr(power, &[80, 0, 0x0F, 0xA0, 0x0F, 0xA0, 0, 0]);
    if let Some(p) = env("DP2M_USBIP_PKG") {
        let pkg = Package::from_bytes(std::fs::read(p).unwrap()).unwrap();
        cam.set_nor(&pkg.segment("m5")[(NOR_VA - 0x0003_BF80) as usize..][..NOR_LEN]);
    }
    let mut noise = vec![0; 4 << 20];
    StdRng::seed_from_u64(1).fill(&mut *noise);
    cam.m.wr(0xA600_0000, &noise);
    println!("crc32 of the noise: {:08x}", crc32fast::hash(&noise));
    let mut usb = Usb {
        cam,
        name: "SIGMA DP1 Merrill",
        device: b.stock[at..at + 18].to_vec(),
        rx: Vec::new(),
        cmd: None,
        session: false,
        tx: VecDeque::new(),
        urbs: VecDeque::new(),
        off_in: None,
    };
    let l = TcpListener::bind(env("DP2M_USBIP").as_deref().unwrap_or("127.0.0.1:3240")).unwrap();
    println!("listening on {}", l.local_addr().unwrap());
    for s in l.incoming() {
        match serve(&mut s.unwrap(), &mut usb) {
            Err(e) if ![ErrorKind::UnexpectedEof, ErrorKind::ConnectionReset, ErrorKind::BrokenPipe].contains(&e.kind()) => panic!("{e}"),
            _ => {}
        }
    }
}
