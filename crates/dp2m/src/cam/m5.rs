//! M5 NOR over USB (PTP op 0x9507 -> m6m usb/m5svc.c -> m5 service.fr80): 64 KB sectors, only Bank A can be written,
//! so the M5 always starts, answers & can be written again. anything else in the M5 needs the SD updater.
//! `--rescue`: the same through the M5's rescue program (rescue.fr80), which needs nothing else in there

use std::ops::RangeInclusive;
use std::path::Path;
use std::time::{Duration, Instant};

use dp2m_emu::image::Package;

use super::{check_flash_battery_gate, ptp_resp_name, validate_fw_package, CamSession, PowerTelemetry, PtpReply, PTP_OK, PTP_OP_NOT_SUPPORTED};
use crate::{m5, read};

const OP: u16 = 0x9507;
const PTP_DEVICE_BUSY: u16 = 0x2019;
const SECTOR: usize = 0x1_0000;
const DATA_MAX: usize = 0xB400;
const CRC_MAX: u32 = 8;
/// code & start-up data the service & the start need: 0x10..=0x47 in between is the camera's own calibration
const CORE: [RangeInclusive<u8>; 2] = [0x04..=0x0F, 0x48..=0x5C];
const BANK_A: RangeInclusive<u8> = 0x5D..=0x7F;
const TRIES: usize = 3;
/// version the rescue program answers w/
const RESCUE: u8 = 0x81;

trait M5Link {
    fn m5(&mut self, params: [u32; 3], out: &[u8]) -> Result<PtpReply, String>;
}

impl M5Link for CamSession {
    fn m5(&mut self, params: [u32; 3], out: &[u8]) -> Result<PtpReply, String> {
        self.send(OP, &params, out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    rescue: bool,
    result: u8,
    seq: u8,
    sector: u8,
    crc: u32,
}

fn result_name(r: u8) -> &'static str {
    match r {
        0 => "not finished",
        1 => "ok",
        2 => "refused",
        3 => "data got damaged on the way",
        4 => "erase failed",
        5 => "programming failed",
        6 => "doesn't read back right",
        _ => "?",
    }
}

fn sector(firm: &[u8], sec: u8) -> &[u8] {
    &firm[((usize::from(sec) << 16) - m5::DELTA as usize)..][..SECTOR]
}

struct Svc<'a, T: M5Link> {
    cam: &'a mut T,
    poll: Duration,
    /// Bank A isn't complete
    half: bool,
}

impl<T: M5Link> Svc<'_, T> {
    fn op(&mut self, what: &str, params: [u32; 3], out: &[u8]) -> Result<PtpReply, String> {
        let r = self.cam.m5(params, out)?;
        match r.code {
            PTP_OK => Ok(r),
            PTP_OP_NOT_SUPPORTED => Err("this firmware has no M5 service: update once from the SD card".into()),
            PTP_DEVICE_BUSY => Err(format!("M5 {what}: busy, wait for running shots to be saved")),
            c => Err(format!("M5 {what} failed: {c:#06x} ({})", ptp_resp_name(c))),
        }
    }

    /// None: busy
    fn state(&mut self) -> Result<Option<State>, String> {
        let r = self.op("state", [1, 0, 0], &[])?;
        match r.params[..] {
            [1] => Ok(None),
            [0, w, crc] => {
                let [version, result, seq, sector] = w.to_be_bytes();
                if version & 0x7F != 1 {
                    return Err(format!("M5 service version {version:#04x}, this dp2m knows 1"));
                }
                Ok(Some(State { rescue: version == RESCUE, result, seq, sector, crc }))
            }
            _ => Err(format!("M5 state: odd reply {:x?}", r.params)),
        }
    }

    fn crcs(&mut self, secs: RangeInclusive<u8>) -> Result<Vec<(u8, u32)>, String> {
        let mut out = Vec::new();
        let (mut lo, hi) = (u32::from(*secs.start()), u32::from(*secs.end()));
        while lo <= hi {
            let n = CRC_MAX.min(hi + 1 - lo);
            let r = self.op("CRC", [2, lo, n], &[])?;
            if r.data.len() != n as usize * 4 {
                return Err(format!("M5 CRC: {} B for {n} sectors", r.data.len()));
            }
            out.extend((lo..).zip(r.data.as_chunks::<4>().0).map(|(s, c)| (s as u8, u32::from_le_bytes(*c))));
            lo += n;
        }
        Ok(out)
    }

    /// sectors that aren't what `firm` has
    fn differ(&mut self, firm: &[u8], secs: RangeInclusive<u8>) -> Result<Vec<u8>, String> {
        let is = self.crcs(secs)?;
        Ok(is.into_iter().filter(|&(s, crc)| crc != crc32fast::hash(sector(firm, s))).map(|(s, _)| s).collect())
    }

    fn write_once(&mut self, sec: u8, data: &[u8]) -> Result<(), String> {
        let crc = crc32fast::hash(data);
        for (off, c) in (0u32..).step_by(DATA_MAX).zip(data.chunks(DATA_MAX)) {
            self.op("data", [3, off, 0], c)?;
        }
        let r = self.op("write", [4, u32::from(sec), crc], &[])?;
        let seq = *r.params.first().ok_or("M5 write: no sequence number")?;
        // the M5 gives up by itself after 2 tries of ~10 s
        let t0 = Instant::now();
        loop {
            std::thread::sleep(self.poll);
            let s = self.state();
            if t0.elapsed() > Duration::from_secs(60) {
                return Err(format!("M5 write: no result ({s:?})"));
            }
            let Ok(Some(s)) = s else { continue };
            if u32::from(s.seq) != seq || s.sector != sec {
                return Err(format!("M5 write: lost it on the way ({s:?})"));
            }
            return match (s.result, s.crc == crc) {
                (1, true) => Ok(()),
                (0, _) => continue,
                (r, _) => Err(format!("M5 write: {}", result_name(r))),
            };
        }
    }

    fn write(&mut self, sec: u8, data: &[u8]) -> Result<(), String> {
        let mut tries = 1;
        loop {
            match self.write_once(sec, data) {
                Err(e) if tries < TRIES => println!("  {sec:#04x}: {e}, again"),
                r => return r.map_err(|e| format!("sector {sec:#04x}: {e}")),
            }
            tries += 1;
        }
    }

    /// the M5 is the rescue program's from here on
    fn rescue(&mut self) -> Result<(), String> {
        if !self.state()?.is_some_and(|s| s.rescue) {
            self.op("rescue program", [6, 0, 0], &[])?;
        }
        match self.state()? {
            Some(s) if s.rescue => Ok(()),
            s => Err(format!("the M5's rescue program didn't start ({s:?})")),
        }
    }

    /// lets the camera switch the M5 off & shoot again. not after a failed write
    fn end(&mut self) -> Result<(), String> {
        self.op("end", [5, 0, 0], &[]).map(drop)
    }
}

fn list(secs: &[u8]) -> String {
    secs.iter().map(|s| format!("{s:#04x}")).collect::<Vec<_>>().join(" ")
}

/// Bank A sectors to write. Err: `firm` needs another core
fn plan<T: M5Link>(svc: &mut Svc<T>, firm: &[u8], all: bool) -> Result<Vec<u8>, String> {
    let mut core = Vec::new();
    for r in CORE {
        core.extend(svc.differ(firm, r)?);
    }
    if !core.is_empty() {
        return Err(format!("M5 core differs ({}): this one needs the SD updater", list(&core)));
    }
    let mut out = svc.differ(firm, BANK_A)?;
    if all {
        out = BANK_A.filter(|s| out.contains(s) || sector(firm, *s).iter().any(|&b| b != 0)).collect();
    }
    Ok(out)
}

fn write_all<T: M5Link>(svc: &mut Svc<T>, firm: &[u8], secs: &[u8]) -> Result<(), String> {
    svc.half = true;
    for (i, &s) in secs.iter().enumerate() {
        let t0 = Instant::now();
        svc.write(s, sector(firm, s)).map_err(|e| {
            format!(
                "{e}\nBank A is only partly written ({}/{} sectors). the camera still starts, but don't shoot: run this \
                 again or use the SD updater",
                i,
                secs.len()
            )
        })?;
        println!("  {s:#04x} ok, {:.1} s ({}/{})", t0.elapsed().as_secs_f64(), i + 1, secs.len());
    }
    let left = svc.differ(firm, BANK_A)?;
    if !left.is_empty() {
        return Err(format!("still different: {}", list(&left)));
    }
    svc.half = false;
    Ok(())
}

/// a sector nothing uses: noise in, then blank again
fn self_test<T: M5Link>(svc: &mut Svc<T>, sec: u8, seed: u32) -> Result<(), String> {
    let blank = vec![0u8; SECTOR];
    let was = svc.crcs(sec..=sec)?[0].1;
    if was != crc32fast::hash(&blank) {
        return Err(format!("sector {sec:#04x} isn't blank"));
    }
    let mut x = seed | 1;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x >> 11) as u8
    })
    .take(SECTOR)
    .collect();
    for (what, d) in [("noise", &noise), ("blank", &blank)] {
        let t0 = Instant::now();
        svc.write(sec, d)?;
        if svc.crcs(sec..=sec)?[0].1 != crc32fast::hash(d) {
            return Err(format!("sector {sec:#04x}: changed after the write"));
        }
        println!("  {sec:#04x} {what} ok, {:.1} s", t0.elapsed().as_secs_f64());
    }
    Ok(())
}

#[derive(clap::Subcommand)]
pub(crate) enum M5Cmd {
    /// compare the camera's M5 w/ a package, nothing is written
    Diff {
        fw: std::path::PathBuf,
        #[command(flatten)]
        via: Via,
    },
    /// write the Bank A sectors that differ. M5 only, the M6M in the package stays out of it
    Flash {
        fw: std::path::PathBuf,
        /// sectors that already match too
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        via: Via,
    },
    /// write noise to the last sector (nothing uses it), read it back & blank it again
    Test {
        #[command(flatten)]
        via: Via,
    },
}

#[derive(clap::Args, Clone, Copy)]
pub(crate) struct Via {
    /// through the M5's rescue program. no shots after that until the camera has been off
    #[arg(long)]
    rescue: bool,
}

fn load(cam: &mut CamSession, fw: &Path) -> Result<(Vec<u8>, String), String> {
    let bytes = read(fw)?;
    let meta = validate_fw_package(&bytes)?;
    let info = cam.bridge_info()?;
    if info.model_digit != meta.model_digit {
        return Err(format!("{} v{} isn't for this DP{}M", meta.model.name(), meta.ver_str, char::from(info.model_digit)));
    }
    let firm = Package::from_bytes(bytes)?.segment("m5").to_vec();
    Ok((firm, format!("{} v{}", meta.model.name(), meta.ver_str)))
}

fn check_battery(cam: &mut CamSession) -> Result<(), String> {
    let info = cam.bridge_info()?;
    let power = info.model().and_then(|m| PowerTelemetry::read(cam, m.stock()));
    check_flash_battery_gate(info.bat_mv, power)
}

/// `f`, then let go of the M5 unless `f` left something half written
fn with_svc<T>(cam: &mut CamSession, via: Via, f: impl FnOnce(&mut Svc<CamSession>) -> Result<T, String>) -> Result<T, String> {
    let mut svc = Svc { cam, poll: Duration::from_millis(100), half: false };
    let r = if via.rescue { svc.rescue().and_then(|()| f(&mut svc)) } else { f(&mut svc) };
    if !svc.half {
        let end = svc.end();
        let v = r?;
        end?;
        return Ok(v);
    }
    r
}

pub(super) fn cmd(cam: &mut CamSession, cmd: M5Cmd) -> Result<(), String> {
    match cmd {
        M5Cmd::Diff { fw, via } => {
            let (firm, name) = load(cam, &fw)?;
            let secs = with_svc(cam, via, |svc| plan(svc, &firm, false))?;
            if secs.is_empty() {
                println!("M5 matches {name}");
            } else {
                println!("M5 differs from {name} in {} Bank A sectors: {}", secs.len(), list(&secs));
            }
            if via.rescue {
                println!("switch the camera off & on before the next shot");
            }
        }
        M5Cmd::Flash { fw, all, via } => {
            let (firm, name) = load(cam, &fw)?;
            check_battery(cam)?;
            let n = with_svc(cam, via, |svc| {
                let secs = plan(svc, &firm, all)?;
                if !secs.is_empty() {
                    println!("{name}: writing {} Bank A sectors, keep it switched on & don't shoot", secs.len());
                    write_all(svc, &firm, &secs)?;
                }
                Ok(secs.len())
            })?;
            if n == 0 {
                println!("M5 matches {name}, nothing to write");
            }
            if n != 0 || via.rescue {
                println!("done. switch the camera off & on before the next shot (M6M unchanged)");
            }
        }
        M5Cmd::Test { via } => {
            check_battery(cam)?;
            let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos());
            with_svc(cam, via, |svc| self_test(svc, *BANK_A.end(), seed))?;
            println!("M5 {} works", if via.rescue { "rescue program" } else { "service" });
            if via.rescue {
                println!("switch the camera off & on before the next shot");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0x9507 as m6m usb/m5svc.c does it
    struct Fake {
        nor: Vec<u8>,
        buf: Vec<u8>,
        state: [u8; 4],
        crc: u32,
        busy: u32,
        /// results the next writes come back w/ instead of doing it
        fail: Vec<u8>,
        /// ops until the cable's out
        cable: usize,
        writes: Vec<u8>,
        ended: usize,
        no_rescue: bool,
        code: u16,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                nor: vec![0; 0x80_0000 - m5::DELTA as usize],
                buf: vec![0; SECTOR],
                state: [1, 0, 0, 0],
                crc: 0,
                busy: 0,
                fail: Vec::new(),
                cable: usize::MAX,
                writes: Vec::new(),
                ended: 0,
                no_rescue: false,
                code: PTP_OK,
            }
        }
    }

    impl M5Link for Fake {
        #[expect(clippy::panic_in_result_fn, reason = "the fake checks the host")]
        fn m5(&mut self, params: [u32; 3], out: &[u8]) -> Result<PtpReply, String> {
            let p = params;
            self.cable = self.cable.checked_sub(1).ok_or("unplugged")?;
            let mut r = PtpReply { code: self.code, params: vec![], data: vec![] };
            if r.code != PTP_OK {
                return Ok(r);
            }
            if self.busy > 0 {
                self.busy -= 1;
                if p[0] == 1 { r.params = vec![1] } else { r.code = PTP_DEVICE_BUSY }
                return Ok(r);
            }
            match p[0] {
                1 => r.params = vec![0, u32::from_be_bytes(self.state), self.crc],
                2 => {
                    assert!((1..=8).contains(&p[2]) && p[1] >= 4 && p[1] + p[2] <= 0x80);
                    r.data = (p[1]..p[1] + p[2]).flat_map(|s| crc32fast::hash(sector(&self.nor, s as u8)).to_le_bytes()).collect();
                }
                3 => {
                    assert!(p[1].is_multiple_of(240) && !(out.len() + 12).is_multiple_of(64) && out.len() <= DATA_MAX);
                    self.buf[p[1] as usize..][..out.len()].copy_from_slice(out);
                }
                4 => {
                    assert!(BANK_A.contains(&(p[1] as u8)));
                    assert_eq!(p[2], crc32fast::hash(&self.buf));
                    self.writes.push(p[1] as u8);
                    self.state = [self.state[0], self.fail.pop().unwrap_or(1), self.state[2] + 1, p[1] as u8];
                    if self.state[1] == 1 {
                        self.nor[((p[1] as usize) << 16) - m5::DELTA as usize..][..SECTOR].copy_from_slice(&self.buf);
                    }
                    self.crc = crc32fast::hash(sector(&self.nor, p[1] as u8));
                    self.busy = 3;
                    r.params = vec![self.state[2].into()];
                }
                5 => self.ended += 1,
                6 if self.no_rescue => r.code = 0x2002,
                6 => self.state = [RESCUE, 1, self.state[2] + 1, 0],
                _ => unreachable!(),
            }
            Ok(r)
        }
    }

    fn svc(cam: &mut Fake) -> Svc<'_, Fake> {
        Svc { cam, poll: Duration::ZERO, half: false }
    }

    fn put(firm: &mut [u8], sec: u8, v: u8) {
        firm[((usize::from(sec) << 16) - m5::DELTA as usize) + 0x1234] = v;
    }

    #[test]
    fn m5_flash_writes_what_differs() {
        let mut cam = Fake::new();
        let mut firm = cam.nor.clone();
        // the camera's own calibration & custom WB are nobody's business
        put(&mut firm, 0x10, 1);
        put(&mut firm, 0x47, 1);
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(vec![]));
        for s in [0x5D, 0x63, 0x7F] {
            put(&mut firm, s, 7);
        }
        put(&mut cam.nor, 0x70, 9);
        let secs = plan(&mut svc(&mut cam), &firm, false).unwrap();
        assert_eq!(secs, [0x5D, 0x63, 0x70, 0x7F]);
        assert_eq!(cam.writes, []);
        cam.fail = vec![3, 6, 1];
        write_all(&mut svc(&mut cam), &firm, &secs).unwrap();
        assert_eq!(cam.writes, [0x5D, 0x63, 0x63, 0x63, 0x70, 0x7F]);
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(vec![]));
        assert_eq!(plan(&mut svc(&mut cam), &firm, true), Ok(vec![0x5D, 0x63, 0x7F]));

        for s in [0x04, 0x05, 0x0C, 0x0F, 0x48, 0x5C] {
            let mut other = firm.clone();
            put(&mut other, s, 1);
            assert!(plan(&mut svc(&mut cam), &other, false).unwrap_err().contains("SD updater"), "{s:#x}");
        }
    }

    #[test]
    fn m5_flash_stops_on_errors() {
        let mut cam = Fake::new();
        let mut firm = cam.nor.clone();
        put(&mut firm, 0x5D, 7);
        put(&mut firm, 0x5E, 7);
        cam.fail = vec![4; 3];
        let e = write_all(&mut svc(&mut cam), &firm, &[0x5D, 0x5E]).unwrap_err();
        assert!(e.contains("erase failed") && e.contains("0/2"), "{e}");
        assert_eq!(cam.writes, [0x5D; 3]);
        // unplugged in the middle, then again from the start
        cam.cable = 9;
        assert!(write_all(&mut svc(&mut cam), &firm, &[0x5D, 0x5E]).unwrap_err().contains("unplugged"));
        assert_eq!(cam.ended, 0, "shots stay off");
        cam.cable = usize::MAX;
        cam.busy = 0;
        let left = plan(&mut svc(&mut cam), &firm, false).unwrap();
        write_all(&mut svc(&mut cam), &firm, &left).unwrap();
        assert!(cam.nor[(0x5D_0000 - m5::DELTA as usize)..] == firm[(0x5D_0000 - m5::DELTA as usize)..]);

        for (code, want) in [(PTP_OP_NOT_SUPPORTED, "no M5 service"), (PTP_DEVICE_BUSY, "running shots"), (0x2002, "0x2002")] {
            cam.code = code;
            let e = plan(&mut svc(&mut cam), &firm, false).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn m5_rescue_starts_once() {
        let mut cam = Fake::new();
        assert!(!svc(&mut cam).state().unwrap().unwrap().rescue);
        svc(&mut cam).rescue().unwrap();
        assert_eq!(cam.state, [RESCUE, 1, 1, 0]);
        svc(&mut cam).rescue().unwrap();
        assert_eq!(cam.state[2], 1, "runs already");
        self_test(&mut svc(&mut cam), 0x7F, 5).unwrap();
        assert_eq!(cam.state[0], RESCUE);

        let mut cam = Fake { no_rescue: true, ..Fake::new() };
        assert!(svc(&mut cam).rescue().unwrap_err().contains("0x2002"));
        cam.state[0] = 3;
        assert!(svc(&mut cam).state().unwrap_err().contains("version 0x03"));
    }

    #[test]
    fn m5_self_test_leaves_it_blank() {
        let mut cam = Fake::new();
        self_test(&mut svc(&mut cam), 0x7F, 5).unwrap();
        assert_eq!(cam.writes, [0x7F, 0x7F]);
        assert!(cam.nor.iter().all(|&b| b == 0));
        put(&mut cam.nor, 0x7F, 1);
        assert!(self_test(&mut svc(&mut cam), 0x7F, 5).unwrap_err().contains("isn't blank"));
        assert_eq!(cam.writes.len(), 2);
    }
}
