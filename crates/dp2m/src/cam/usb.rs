//! native PTP over the Still Image class bulk pipes (nusb), for hosts w/o the ImageCaptureCore helper

use std::time::{Duration, Instant};

use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, ControlOut, ControlType, Direction, In, Out, Recipient, TransferError};
use nusb::{DeviceInfo, Endpoint, ErrorKind, Interface, MaybeFuture};

use super::{le32, PtpReply};

const CT_CMD: u16 = 1;
const CT_DATA: u16 = 2;
const CT_RESP: u16 = 3;
// multiple of any bulk max packet size; a data container & its response may land in one read
const RX_CHUNK: usize = 0x40000;
const NAME_HINTS: [&str; 5] = ["sigma", "dp1", "dp2", "dp3", "eos 5d"];

pub(super) struct UsbPtp {
    ep_in: Endpoint<Bulk, In>,
    ep_out: Endpoint<Bulk, Out>,
    intf: Interface,
    rx: Vec<u8>,
    txid: u32,
    pub(super) name: String,
}

fn dev_name(d: &DeviceInfo) -> String {
    d.product_string()
        .map_or_else(|| format!("{:04x}:{:04x}", d.vendor_id(), d.product_id()), str::to_owned)
}

fn ptp_intf(d: &DeviceInfo) -> Option<u8> {
    d.interfaces()
        .find(|i| i.class() == 6 && i.subclass() == 1 && i.protocol() == 1)
        .map(nusb::InterfaceInfo::interface_number)
}

fn matches(d: &DeviceInfo, filter: &str) -> bool {
    let name = dev_name(d).to_lowercase();
    if filter.is_empty() { NAME_HINTS.iter().any(|h| name.contains(h)) } else { name.contains(filter) }
}

fn left(deadline: Instant) -> Result<Duration, String> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "timed out".to_owned())
}

fn container(ct: u16, op: u16, tid: u32, params: &[u32], payload: &[u8]) -> Vec<u8> {
    let len = 12 + params.len() * 4 + payload.len();
    let mut b = Vec::with_capacity(len);
    b.extend_from_slice(&(len as u32).to_le_bytes());
    b.extend_from_slice(&ct.to_le_bytes());
    b.extend_from_slice(&op.to_le_bytes());
    b.extend_from_slice(&tid.to_le_bytes());
    for p in params {
        b.extend_from_slice(&p.to_le_bytes());
    }
    b.extend_from_slice(payload);
    b
}

/// split one whole container off the front of `rx`, if it has arrived
fn take_container(rx: &mut Vec<u8>) -> Result<Option<Vec<u8>>, String> {
    if rx.len() < 12 {
        return Ok(None);
    }
    let len = le32(rx, 0) as usize;
    if len < 12 {
        rx.clear();
        return Err(format!("bad PTP container length {len}"));
    }
    if rx.len() < len {
        return Ok(None);
    }
    let rest = rx.split_off(len);
    Ok(Some(std::mem::replace(rx, rest)))
}

/// fold one container of transaction `tid` in: keeps the data phase, returns the reply on the response.
/// containers of other transactions (left by an aborted one) & events are dropped
fn absorb(mut c: Vec<u8>, tid: u32, data: &mut Vec<u8>) -> Option<PtpReply> {
    if le32(&c, 8) != tid {
        return None;
    }
    match u16::from_le_bytes([c[4], c[5]]) {
        CT_DATA => *data = c.split_off(12),
        CT_RESP => {
            let code = u16::from_le_bytes([c[6], c[7]]);
            let params = c[12..].as_chunks::<4>().0.iter().take(5).map(|p| u32::from_le_bytes(*p)).collect();
            return Some(PtpReply { code, params, data: std::mem::take(data) });
        }
        _ => {}
    }
    None
}

impl UsbPtp {
    pub(super) fn open(filter: &str, timeout: Duration) -> Result<Self, String> {
        let filter = filter.to_lowercase();
        let t0 = Instant::now();
        // WSL has no /sys/bus/usb until `usbipd attach` loads the usb modules: keep polling through that too
        let mut list_err = String::new();
        let (info, num) = loop {
            let found = match nusb::list_devices().wait() {
                Ok(mut devs) => devs.find_map(|d| ptp_intf(&d).filter(|_| matches(&d, &filter)).map(|n| (d, n))),
                Err(e) => {
                    list_err = format!(" [{e}]");
                    None
                }
            };
            if let Some(f) = found {
                break f;
            }
            if t0.elapsed() >= timeout {
                return Err(format!(
                    "timed out waiting for SIGMA Merrill PTP camera (USB Mode = PTP or EOS; under WSL attach it w/ \
                     `usbipd attach --wsl`){list_err}"
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let name = dev_name(&info);
        let dev = info.open().wait().map_err(|e| {
            let hint = if e.kind() == ErrorKind::PermissionDenied { " (add the udev rule from docs/usage.md)" } else { "" };
            format!("open {name} (bus {} dev {}): {e}{hint}", info.bus_id(), info.device_address())
        })?;
        let intf = dev.detach_and_claim_interface(num).wait().map_err(|e| {
            let hint = if e.kind() == ErrorKind::Busy { " (gvfs / gphoto2 holding it?)" } else { "" };
            format!("claim PTP interface of {name}: {e}{hint}")
        })?;
        let (mut a_in, mut a_out) = (None, None);
        for ep in intf.descriptor().ok_or("no PTP interface descriptor")?.endpoints() {
            if ep.transfer_type() == TransferType::Bulk {
                match ep.direction() {
                    Direction::In => a_in = a_in.or(Some(ep.address())),
                    Direction::Out => a_out = a_out.or(Some(ep.address())),
                }
            }
        }
        let ep_in = intf.endpoint::<Bulk, In>(a_in.ok_or("no bulk IN endpoint")?).map_err(|e| format!("bulk IN: {e}"))?;
        let ep_out =
            intf.endpoint::<Bulk, Out>(a_out.ok_or("no bulk OUT endpoint")?).map_err(|e| format!("bulk OUT: {e}"))?;
        let mut s = Self { ep_in, ep_out, intf, rx: Vec::new(), txid: 0, name };
        s.open_session()?;
        Ok(s)
    }

    // OpenSession goes out w/ txid 0; a session left open by a killed run answers 0x201E, which is fine
    fn open_session(&mut self) -> Result<(), String> {
        self.drain();
        let r = if let Ok(r) = self.txn(0x1002, &[1], &[], Duration::from_secs(5)) {
            r
        } else {
            self.reset()?;
            self.txid = 0;
            self.txn(0x1002, &[1], &[], Duration::from_secs(5))?
        };
        match r.code {
            0x2001 | 0x201E => Ok(()),
            c => Err(format!("OpenSession failed: PTP {c:#06x}")),
        }
    }

    // drop whatever an aborted transaction left in the IN pipe
    fn drain(&mut self) {
        self.rx.clear();
        while self.ep_in.transfer_blocking(Buffer::new(RX_CHUNK), Duration::from_millis(50)).status.is_ok() {}
    }

    // PTP class Device Reset (0x66), then unstall both pipes
    fn reset(&mut self) -> Result<(), String> {
        let req = ControlOut {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: 0x66,
            value: 0,
            index: u16::from(self.intf.interface_number()),
            data: &[],
        };
        self.intf.control_out(req, Duration::from_secs(2)).wait().map_err(|e| format!("PTP device reset: {e}"))?;
        let _ = self.ep_in.clear_halt().wait();
        let _ = self.ep_out.clear_halt().wait();
        self.drain();
        Ok(())
    }

    pub(super) fn send(&mut self, op: u16, params: &[u32], out: &[u8]) -> Result<PtpReply, String> {
        let timeout = match op {
            0x9505 => 60,  // fw stage write
            0x910F => 900, // EOS capture: long exposures run up to 600 s before readout
            _ => 15,
        };
        self.txn(op, params, out, Duration::from_secs(timeout))
    }

    fn txn(&mut self, op: u16, params: &[u32], out: &[u8], timeout: Duration) -> Result<PtpReply, String> {
        let tid = self.txid;
        self.txid = self.txid.wrapping_add(1);
        let deadline = Instant::now() + timeout;
        let err = |e: String| format!("PTP opcode {op:#06x}: {e}");
        self.write(container(CT_CMD, op, tid, params, &[]), deadline).map_err(err)?;
        // no ZLP after a data phase: the fw reads it by the header length
        if !out.is_empty() {
            self.write(container(CT_DATA, op, tid, &[], out), deadline).map_err(err)?;
        }
        let mut data = Vec::new();
        loop {
            let c = self.read_container(deadline).map_err(err)?;
            // CloseSession: the camera has forgotten the transaction by then & answers w/ 0
            let tid = if op == 0x1003 && le32(&c, 8) == 0 { 0 } else { tid };
            if let Some(r) = absorb(c, tid, &mut data) {
                return Ok(r);
            }
        }
    }

    fn write(&mut self, buf: Vec<u8>, deadline: Instant) -> Result<(), String> {
        let c = self.ep_out.transfer_blocking(Buffer::from(buf), left(deadline)?);
        c.status.map_err(|e| if e == TransferError::Cancelled { "timed out".into() } else { format!("USB write: {e}") })
    }

    // a ZLP after a packet-aligned data phase is just an empty read here
    fn read_container(&mut self, deadline: Instant) -> Result<Vec<u8>, String> {
        loop {
            if let Some(c) = take_container(&mut self.rx)? {
                return Ok(c);
            }
            let c = self.ep_in.transfer_blocking(Buffer::new(RX_CHUNK), left(deadline)?);
            match c.status {
                Ok(()) => self.rx.extend_from_slice(&c.buffer),
                Err(TransferError::Cancelled) => return Err("timed out".into()),
                Err(e) => return Err(format!("USB read: {e}")),
            }
        }
    }
}

impl Drop for UsbPtp {
    fn drop(&mut self) {
        let _ = self.txn(0x1003, &[], &[], Duration::from_secs(2)); // CloseSession
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // feed `stream` in `step`-byte reads (0 = one empty read between each, like a ZLP) & run one transaction
    fn run(stream: &[u8], step: usize, tid: u32) -> PtpReply {
        let mut rx = Vec::new();
        let mut data = Vec::new();
        let mut chunks: Vec<&[u8]> = stream.chunks(step.max(1)).collect();
        if step == 0 {
            chunks = chunks.into_iter().flat_map(|c| [c, &[][..]]).collect();
        }
        for ch in chunks {
            rx.extend_from_slice(ch);
            while let Some(c) = take_container(&mut rx).unwrap() {
                if let Some(r) = absorb(c, tid, &mut data) {
                    assert!(rx.is_empty(), "bytes left after the response");
                    return r;
                }
            }
        }
        panic!("no response");
    }

    #[test]
    fn ptp_containers_reassemble() {
        let payload: Vec<u8> = (0..0xFFF0u32).map(|i| (i * 7) as u8).collect();
        let cmd = container(CT_CMD, 0x9502, 5, &[0xA000_0000, 0xFFF0, 0], &[]);
        assert_eq!(cmd.len(), 24);
        assert_eq!(&cmd[..12], &[24, 0, 0, 0, 1, 0, 0x02, 0x95, 5, 0, 0, 0]);
        let stale = container(CT_RESP, 0x9502, 4, &[], &[]);
        let data = container(CT_DATA, 0x9502, 5, &[], &payload);
        let resp = container(CT_RESP, 0x2001, 5, &[7, 8], &[]);
        let stream = [stale, data, resp].concat();
        for step in [0, 1, 11, 12, 512, 0xFFFC, 0x40000] {
            let r = run(&stream, step, 5);
            assert_eq!((r.code, r.params.as_slice()), (0x2001, &[7, 8][..]), "step {step}");
            assert_eq!(r.data, payload, "step {step}");
        }
        let r = run(&container(CT_RESP, 0x2005, 9, &[], &[]), 512, 9);
        assert_eq!((r.code, r.params.len(), r.data.len()), (0x2005, 0, 0));
        assert!(take_container(&mut vec![4, 0, 0, 0, 3, 0, 1, 0x20, 0, 0, 0, 0]).is_err());
    }
}
