//! M5 NOR over USB (PTP op 0x9507 -> m6m usb/m5svc.c -> m5 service.fr80): 64 KB sectors, only Bank A can be written,
//! so the M5 always starts, answers & can be written again. anything else in the M5 needs the SD updater.
//! `--rescue`: the same through the M5's rescue program (rescue.fr80), which needs nothing else in there. once the reset
//! vector points to the start-up check (boot.fr80, `arm`), that's also what the M5 starts w/ after a cut in the core, &
//! then the core can be written like this as well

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
/// in the core, but not from the package once it's armed: start-up check & rescue program, log of core writes, vectors
const BOOT: u8 = 0x08;
const LOG: u8 = 0x09;
const VECTORS: u8 = 0x0F;
/// where the reset vector goes meanwhile in a first install (firmware/rescue/install.c), 1 bit on each time
const KEY0: u8 = 0x78;
const KEY: u8 = 0x68;
const STOCK: u8 = 0x48;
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

/// vector sector w/ the reset vector on sector `to`
fn vectors(firm: &[u8], to: u8) -> Vec<u8> {
    let mut v = sector(firm, VECTORS).to_vec();
    v[0xFFFC..0xFFFE].copy_from_slice(&[0, to]);
    v
}

/// what belongs in there as long as the reset vector goes to `to`: the ways in jump to the start-up check
fn want(firm: &[u8], sec: u8, to: u8) -> Vec<u8> {
    let mut v = sector(firm, sec).to_vec();
    if sec == KEY && [KEY, KEY0].contains(&to) || sec == KEY0 && to == KEY0 {
        v[0x2B88..0x2B8E].copy_from_slice(&[0x9B, 0x8C, 0x2B, 0x88, 0x97, 0x0C]);
    }
    v
}

/// what the log guards
fn guarded(sec: u8) -> bool {
    CORE.iter().any(|r| r.contains(&sec)) && ![BOOT, LOG, VECTORS].contains(&sec)
}

/// the rescue program ends a core write only if the core adds up to this
fn core_sum(firm: &[u8]) -> u32 {
    (0..=0x7F).filter(|&s| guarded(s)).fold(0, |a: u32, s| a.wrapping_mul(33).wrapping_add(crc32fast::hash(sector(firm, s))))
}

fn sector(firm: &[u8], sec: u8) -> &[u8] {
    &firm[((usize::from(sec) << 16) - m5::DELTA as usize)..][..SECTOR]
}

struct Svc<'a, T: M5Link> {
    cam: &'a mut T,
    poll: Duration,
    /// something isn't complete
    half: bool,
}

/// what a package means for the M5 in the camera
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    bank_a: Vec<u8>,
    /// goes last. only w/ the rescue program & the start-up check
    core: Vec<u8>,
    armed: bool,
    /// a first install that isn't through, this is where the reset vector goes
    key: Option<u8>,
    /// start-up check & rescue program of another build. fine, they stay
    other_boot: bool,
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
            [0, 0, 0] => Err("the M5's part of the firmware isn't in yet: that's for `dp2m installer`'s DOOM.BIN".into()),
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

    fn write_once(&mut self, sec: u8, data: &[u8]) -> Result<(), String> {
        let crc = crc32fast::hash(data);
        for (off, c) in (0u32..).step_by(DATA_MAX).zip(data.chunks(DATA_MAX)) {
            self.op("data", [3, off, 0], c)?;
        }
        match self.job("write", [4, u32::from(sec), crc])? {
            s if s.result == 1 && s.crc == crc => Ok(()),
            s => Err(format!("M5 write: {}", result_name(s.result))),
        }
    }

    /// a command that takes the M5 a while
    fn job(&mut self, what: &str, params: [u32; 3]) -> Result<State, String> {
        let r = self.op(what, params, &[])?;
        let seq = *r.params.first().ok_or_else(|| format!("M5 {what}: no sequence number"))?;
        // the M5 gives up by itself after 2 tries of ~10 s. 60 s, less if USB is gone
        let (t0, mut last) = (Instant::now(), None);
        for _ in 0..600 {
            std::thread::sleep(self.poll);
            last = Some(self.state());
            if t0.elapsed() > Duration::from_secs(60) {
                break;
            }
            let Some(Ok(Some(s))) = last else { continue };
            if u32::from(s.seq) != seq || u32::from(s.sector) != if [4, 8].contains(&params[0]) { params[1] } else { 0 } {
                return Err(format!("M5 {what}: lost it on the way ({s:?})"));
            }
            if s.result != 0 {
                return Ok(s);
            }
        }
        Err(format!("M5 {what}: no result ({last:?})"))
    }

    /// the core is `firm`'s: from here on the M5 starts w/ it again
    fn end_core(&mut self, firm: &[u8]) -> Result<(), String> {
        for _ in 0..TRIES {
            let s = self.job("end of the core", [7, 0, core_sum(firm)])?;
            let weak = (s.crc >> 16) as u8;
            match s.result {
                1 => return Ok(()),
                // half written by a cut, reads right now & then
                6 if guarded(weak) => {
                    println!("  {weak:#04x} again");
                    self.write(weak, sector(firm, weak))?;
                }
                3 => {
                    for w in plan(self, firm, false)?.core {
                        self.write(w, sector(firm, w))?;
                    }
                }
                r => return Err(format!("M5 end of the core: {}", result_name(r))),
            }
        }
        Err("M5 end of the core: doesn't add up".into())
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

    /// reset vector 1 bit on, to sector `to`. false: the rescue program says no
    fn step(&mut self, to: u8) -> Result<bool, String> {
        let crc = self.crcs(to..=to)?[0].1;
        match self.job("reset vector", [8, if to == BOOT { 0 } else { to.into() }, crc])?.result {
            1 => Ok(true),
            2 => Ok(false),
            r => Err(format!("M5 reset vector: {}", result_name(r))),
        }
    }

    /// where the reset vector goes, for good. a cut may have left a bit undecided: the furthest it reads as in 16 looks
    /// counts & gets written once more, see find_vector in install.c
    fn settle(&mut self, firm: &[u8]) -> Result<u8, String> {
        const TO: [u8; 4] = [BOOT, STOCK, KEY, KEY0];
        let known = TO.map(|t| crc32fast::hash(&vectors(firm, t)));
        let mut k = TO.len();
        for _ in 0..16 {
            let is = self.crcs(VECTORS..=VECTORS)?[0].1;
            k = known.iter().position(|&c| c == is).map_or(k, |i| k.min(i));
        }
        let to = *TO.get(k).ok_or("unknown reset vector")?;
        let jump = self.crcs(KEY..=KEY)?[0].1 == crc32fast::hash(&want(firm, KEY, KEY));
        let ok = match to {
            BOOT => {
                self.step(BOOT)?; // no: a core write is on, so it has been through
                true
            }
            STOCK => !jump || self.step(STOCK)?,
            KEY if self.step(STOCK)? => return Ok(STOCK), // only takes a whole core
            KEY => self.step(KEY)?,
            _ if jump && self.step(KEY)? => return Ok(KEY),
            _ => !jump,
        };
        if ok { Ok(to) } else { Err("the reset vector can't be written".into()) }
    }

    /// lets the camera switch the M5 off & shoot again. not after a failed write
    fn end(&mut self) -> Result<(), String> {
        self.op("end", [5, 0, 0], &[]).map(drop)
    }
}

fn list(secs: &[u8]) -> String {
    secs.iter().map(|s| format!("{s:#04x}")).collect::<Vec<_>>().join(" ")
}

/// what to write. Err: `firm` needs another core & there's no safe way to write it from here
fn plan<T: M5Link>(svc: &mut Svc<T>, firm: &[u8], all: bool) -> Result<Plan, String> {
    let mut p = Plan::default();
    for r in CORE {
        for (s, crc) in svc.crcs(r)? {
            if s == LOG || crc == crc32fast::hash(sector(firm, s)) {
                continue;
            }
            let to = [BOOT, KEY, KEY0].into_iter().find(|&t| s == VECTORS && crc == crc32fast::hash(&vectors(firm, t)));
            match to {
                Some(BOOT) => p.armed = true,
                Some(_) => p.key = to,
                None => p.core.push(s),
            }
        }
    }
    // stays the way it is, the M5 can't start w/o it
    if p.armed || p.key.is_some() {
        p.other_boot = p.core.contains(&BOOT);
        p.core.retain(|&s| s != BOOT);
    }
    if !p.core.is_empty() {
        let how = match (p.armed || p.key.is_some(), svc.state()?.is_some_and(|s| s.rescue)) {
            _ if p.core.contains(&VECTORS) => "this one needs the SD updater",
            (true, true) => "",
            (true, false) => "this one needs --rescue or the SD updater",
            _ => "this one needs the SD updater",
        };
        if !how.is_empty() {
            return Err(format!("M5 core differs ({}): {how}", list(&p.core)));
        }
    }
    let to = p.key.unwrap_or(STOCK);
    p.bank_a = svc.crcs(BANK_A)?.into_iter().filter(|&(s, crc)| crc != crc32fast::hash(&want(firm, s, to))).map(|(s, _)| s).collect();
    if all {
        p.bank_a = BANK_A.filter(|s| p.bank_a.contains(s) || sector(firm, *s).iter().any(|&b| b != 0)).collect();
    }
    Ok(p)
}

fn write_all<T: M5Link>(svc: &mut Svc<T>, firm: &[u8], p: &Plan) -> Result<(), String> {
    svc.half = true;
    let n = p.bank_a.len() + p.core.len();
    for (i, &s) in p.bank_a.iter().chain(&p.core).enumerate() {
        let t0 = Instant::now();
        svc.write(s, sector(firm, s)).map_err(|e| {
            let what = if p.core.is_empty() {
                "Bank A is only partly written. the camera still starts, but don't shoot: run this again or use the SD updater"
            } else {
                "the M5 is only partly written & starts w/ its rescue program: run this again w/ --rescue"
            };
            format!("{e}\n{i}/{n} sectors: {what}")
        })?;
        println!("  {s:#04x} ok, {:.1} s ({}/{n})", t0.elapsed().as_secs_f64(), i + 1);
    }
    let left = plan(svc, firm, false)?;
    if !left.bank_a.is_empty() || !left.core.is_empty() {
        return Err(format!("still different: {} {}", list(&left.bank_a), list(&left.core)));
    }
    if p.armed && svc.state()?.is_some_and(|s| s.rescue) {
        svc.end_core(firm).map_err(|e| format!("{e}\nuntil that's through the M5 starts w/ its rescue program: run this again w/ --rescue"))?;
    }
    svc.half = false;
    Ok(())
}

/// core sectors that aren't `firm`'s
fn core_left<T: M5Link>(svc: &mut Svc<T>, firm: &[u8]) -> Result<Vec<u8>, String> {
    let mut left = Vec::new();
    for r in CORE {
        left.extend(svc.crcs(r)?.into_iter().filter(|&(s, crc)| guarded(s) && crc != crc32fast::hash(sector(firm, s))).map(|(s, _)| s));
    }
    Ok(left)
}

/// a first install that's been cut (rescue/install.c), from wherever it got to. w/ the rescue program
fn go_on<T: M5Link>(svc: &mut Svc<T>, firm: &[u8]) -> Result<(), String> {
    svc.half = true;
    let mut to = svc.settle(firm)?;
    let put = |svc: &mut Svc<T>, s: u8, data: &[u8]| {
        let t0 = Instant::now();
        svc.write(s, data)?;
        println!("  {s:#04x} ok, {:.1} s", t0.elapsed().as_secs_f64());
        Ok::<_, String>(())
    };
    let refused = |ok: bool| if ok { Ok(()) } else { Err("the M5 won't move its reset vector".to_owned()) };
    // what the cut has left may only look right, so all of them
    for s in BANK_A.filter(|&s| s != to) {
        let data = want(firm, s, to);
        if data.iter().any(|&b| b != 0) || svc.crcs(s..=s)?[0].1 != crc32fast::hash(&data) {
            put(svc, s, &data)?;
        }
    }
    if to == KEY0 {
        refused(svc.step(KEY)?)?;
        to = KEY;
    }
    let core = core_left(svc, firm)?;
    if to == STOCK && !core.is_empty() {
        refused(svc.step(BOOT)?)?;
        to = BOOT;
    }
    if to != STOCK {
        for s in core {
            put(svc, s, sector(firm, s))?;
        }
        svc.end_core(firm)?;
    }
    if to == KEY {
        refused(svc.step(STOCK)?)?;
    }
    // the ways in
    for s in plan(svc, firm, false)?.bank_a {
        put(svc, s, sector(firm, s))?;
    }
    let left = plan(svc, firm, false)?;
    if !left.bank_a.is_empty() || !left.core.is_empty() || left.key.is_some() {
        return Err(format!("still different: {} {}", list(&left.bank_a), list(&left.core)));
    }
    svc.half = false;
    Ok(())
}

/// reset vector -> start-up check. for good, only the stock updater takes it back
fn arm<T: M5Link>(svc: &mut Svc<T>, firm: &[u8]) -> Result<(), String> {
    let p = plan(svc, firm, false)?;
    if !p.bank_a.is_empty() || !p.core.is_empty() || p.key.is_some() {
        return Err(format!("the M5 has another firmware in it ({} {}), install this one first", list(&p.bank_a), list(&p.core)));
    }
    // a build w/o it has 0 there, & a program that's all 0 has the right CRC as well
    if sector(firm, BOOT)[0x2B88..0x2B8C] == [0; 4] {
        return Err("this firmware has no start-up check".into());
    }
    if svc.crcs(BOOT..=BOOT)?[0].1 != crc32fast::hash(sector(firm, BOOT)) {
        return Err("the start-up check in the camera is another one".into());
    }
    svc.end_core(firm)?;
    if !svc.step(BOOT)? {
        return Err(format!("M5 reset vector: {}", result_name(2)));
    }
    if svc.crcs(VECTORS..=VECTORS)?[0].1 != crc32fast::hash(&vectors(firm, BOOT)) {
        return Err("reset vector: reads wrong. don't switch the camera off, run this again".into());
    }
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
    /// write the Bank A sectors that differ (w/ --rescue the core's too, if `arm` was there before). M5 only, the M6M in
    /// the package stays out of it
    Flash {
        fw: std::path::PathBuf,
        /// sectors that already match too
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        via: Via,
    },
    /// let the M5 check its core when it starts: after a cut in an update it comes up w/ its rescue program instead of
    /// not at all. fw = what's in the camera. changes the reset vector, only the stock updater takes that back
    Arm { fw: std::path::PathBuf },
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
            let p = with_svc(cam, via, |svc| plan(svc, &firm, false))?;
            if p.bank_a.is_empty() && p.core.is_empty() {
                println!("M5 matches {name}");
            } else {
                println!("M5 differs from {name}: Bank A [{}], core [{}]", list(&p.bank_a), list(&p.core));
            }
            if p.key.is_some() {
                println!("its first install isn't through: Setup > DOOM on the camera again, or `cam m5 flash --rescue`");
            }
            if p.armed {
                println!("it checks its core when it starts{}", if p.other_boot { ", w/ the check of another build" } else { "" });
            }
            if via.rescue {
                println!("switch the camera off & on before the next shot");
            }
        }
        M5Cmd::Flash { fw, all, via } => {
            let (firm, name) = load(cam, &fw)?;
            check_battery(cam)?;
            let n = with_svc(cam, via, |svc| {
                let p = plan(svc, &firm, all)?;
                if p.key.is_some() && !via.rescue {
                    return Err("its first install isn't through: Setup > DOOM on the camera again, or --rescue".into());
                }
                if p.key.is_some() || via.rescue && svc.crcs(KEY..=KEY)?[0].1 == crc32fast::hash(&want(&firm, KEY, KEY)) {
                    println!("{name}: going on w/ the first install, keep it switched on");
                    go_on(svc, &firm)?;
                    return Ok(1);
                }
                let n = p.bank_a.len() + p.core.len();
                if n != 0 {
                    println!("{name}: writing {} Bank A & {} core sectors, keep it switched on & don't shoot", p.bank_a.len(), p.core.len());
                }
                // w/ nothing to write the last run may still have been cut right before its end
                if n != 0 || via.rescue && p.armed {
                    write_all(svc, &firm, &p)?;
                }
                Ok(n)
            })?;
            if n == 0 {
                println!("M5 matches {name}, nothing to write");
            }
            if n != 0 || via.rescue {
                println!("done. switch the camera off & on before the next shot (M6M unchanged)");
            }
        }
        M5Cmd::Arm { fw } => {
            let (firm, name) = load(cam, &fw)?;
            check_battery(cam)?;
            with_svc(cam, Via { rescue: true }, |svc| arm(svc, &firm))?;
            println!("{name}: the M5 checks its core from now on. switch the camera off & on");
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
        /// a core write that isn't through
        open: bool,
        /// sector w/ a half-written cell
        weak: Option<u8>,
    }

    impl Fake {
        fn new() -> Self {
            let mut nor = vec![0; 0x80_0000 - m5::DELTA as usize];
            nor[at(VECTORS, 0xFFFC)..][..4].copy_from_slice(&[0, 0x48, 0x2B, 0x88]);
            nor[at(BOOT, 0x2B88)..][..4].fill(0x9F);
            Self {
                nor,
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
                open: false,
                weak: None,
            }
        }

        /// started by the check w/ the core cut
        fn cut(firm: &[u8]) -> Self {
            let mut c = Self { nor: firm.to_vec(), state: [RESCUE, 0, 0, 0], open: true, ..Self::new() };
            c.nor[at(VECTORS, 0xFFFC)..][..2].copy_from_slice(&[0, 8]);
            c
        }

        /// a first install, cut w/ the vector on `key`. its log starts w/ an open entry
        fn first(firm: &[u8], key: u8) -> Self {
            let mut c = Self { nor: firm.to_vec(), state: [RESCUE, 0, 0, 0], open: key != STOCK, ..Self::new() };
            c.vector(key);
            for s in [KEY, KEY0] {
                c.nor[at(s, 0)..][..SECTOR].copy_from_slice(&want(firm, s, key));
            }
            c
        }

        fn vector(&mut self, to: u8) {
            self.nor[at(VECTORS, 0xFFFC)..][..2].copy_from_slice(&[0, to]);
        }

        fn goes_to(&self) -> u8 {
            self.nor[at(VECTORS, 0xFFFD)]
        }

        /// it'd get to stock's start w/ a whole core, or to the check
        fn starts(&self, core: &[u8]) -> bool {
            let to = self.goes_to();
            match to {
                BOOT => true,
                STOCK => !self.open && (0..0x5D).filter(|&s| guarded(s)).all(|s| sector(&self.nor, s) == sector(core, s)),
                _ => self.nor[at(to, 0x2B88)..][..6] == [0x9B, 0x8C, 0x2B, 0x88, 0x97, 0x0C],
            }
        }

        fn armed(&self) -> bool {
            self.goes_to() == BOOT
        }

        fn done(&mut self, result: u8, sec: u8, crc: u32) -> Vec<u32> {
            self.state = [self.state[0], result, self.state[2] + 1, sec];
            self.crc = crc;
            self.busy = 3;
            vec![self.state[2].into()]
        }
    }

    fn at(sec: u8, off: usize) -> usize {
        (usize::from(sec) << 16) - m5::DELTA as usize + off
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
                    let sec = p[1] as u8;
                    assert_eq!(p[2], crc32fast::hash(&self.buf));
                    self.writes.push(sec);
                    let core = self.state[0] == RESCUE && [BOOT, KEY].contains(&self.goes_to()) && guarded(sec);
                    let r1 = if BANK_A.contains(&sec) && sec != self.goes_to() || core { self.fail.pop().unwrap_or(1) } else { 2 };
                    if r1 == 1 {
                        self.nor[at(sec, 0)..][..SECTOR].copy_from_slice(&self.buf);
                        self.open |= core;
                        self.weak = self.weak.filter(|&w| w != sec);
                    }
                    let crc = crc32fast::hash(sector(&self.nor, sec));
                    r.params = self.done(r1, sec, crc);
                }
                7 | 8 if self.state[0] != RESCUE => r.params = self.done(2, 0, 0),
                7 => {
                    let ok = p[2] == core_sum(&self.nor);
                    let weak = self.weak.filter(|_| ok);
                    self.open &= !ok || weak.is_some();
                    r.params = self.done(if weak.is_some() { 6 } else if ok { 1 } else { 3 }, 0, weak.map_or(0, |w| (u32::from(w) << 16) + 0xFFFE));
                }
                8 => {
                    // 1 bit on or the same once more
                    let (is, sec) = (self.goes_to(), if p[1] == 0 { BOOT } else { p[1] as u8 });
                    let from = match sec {
                        KEY => KEY0,
                        STOCK => KEY,
                        BOOT => STOCK,
                        _ => 0xFF,
                    };
                    let r1 = if sec != KEY && self.open || ![from, sec].contains(&is) {
                        2
                    } else if p[2] != crc32fast::hash(sector(&self.nor, sec)) {
                        3
                    } else {
                        self.vector(sec);
                        1
                    };
                    r.params = self.done(r1, p[1] as u8, 0);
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
        firm[at(sec, 0x1234)] = v;
    }

    fn bank_a(secs: &[u8]) -> Plan {
        Plan { bank_a: secs.to_vec(), ..Plan::default() }
    }

    #[test]
    fn m5_flash_writes_what_differs() {
        let mut cam = Fake::new();
        let mut firm = cam.nor.clone();
        // the camera's own calibration & custom WB are nobody's business
        put(&mut firm, 0x10, 1);
        put(&mut firm, 0x47, 1);
        // so is the log
        put(&mut firm, LOG, 1);
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(Plan::default()));
        for s in [0x5D, 0x63, 0x7F] {
            put(&mut firm, s, 7);
        }
        put(&mut cam.nor, 0x70, 9);
        let secs = plan(&mut svc(&mut cam), &firm, false).unwrap();
        assert_eq!(secs, bank_a(&[0x5D, 0x63, 0x70, 0x7F]));
        assert_eq!(cam.writes, []);
        cam.fail = vec![3, 6, 1];
        write_all(&mut svc(&mut cam), &firm, &secs).unwrap();
        assert_eq!(cam.writes, [0x5D, 0x63, 0x63, 0x63, 0x70, 0x7F]);
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(Plan::default()));
        assert_eq!(plan(&mut svc(&mut cam), &firm, true), Ok(bank_a(&[0x5D, 0x63, 0x7F])));

        // no start-up check: not from here, w/ the rescue program neither
        for rescue in [1, RESCUE] {
            cam.state[0] = rescue;
            for s in [0x04, 0x05, 0x08, 0x0C, 0x0F, 0x48, 0x5C] {
                let mut other = firm.clone();
                put(&mut other, s, 1);
                assert!(plan(&mut svc(&mut cam), &other, false).unwrap_err().contains("this one needs the SD updater"), "{s:#x}");
            }
        }
    }

    #[test]
    fn m5_flash_writes_the_core_if_a_cut_there_is_harmless() {
        let mut firm = Fake::new().nor;
        put(&mut firm, 0x04, 1);
        put(&mut firm, 0x5C, 2);
        put(&mut firm, 0x7F, 3);
        let mut cam = Fake::cut(&firm);
        put(&mut cam.nor, LOG, 9);
        put(&mut cam.nor, 0x48, 9);
        put(&mut cam.nor, 0x5C, 9);
        put(&mut cam.nor, 0x60, 9);
        // rescue program of another build
        put(&mut cam.nor, BOOT, 9);
        let p = plan(&mut svc(&mut cam), &firm, false).unwrap();
        assert_eq!(p, Plan { bank_a: vec![0x60], core: vec![0x48, 0x5C], armed: true, other_boot: true, key: None });

        // the service is part of what would be erased
        cam.state[0] = 1;
        assert!(plan(&mut svc(&mut cam), &firm, false).unwrap_err().contains("needs --rescue"));
        cam.state[0] = RESCUE;
        // vectors: neither ours nor the package's
        let v = sector(&cam.nor, VECTORS).to_vec();
        put(&mut cam.nor, VECTORS, 9);
        assert!(plan(&mut svc(&mut cam), &firm, false).unwrap_err().contains("this one needs the SD updater"));
        cam.nor[at(VECTORS, 0)..][..SECTOR].copy_from_slice(&v);

        // unplugged at some point: always "again w/ --rescue", & the next run gets it done
        for n in 0..200 {
            let nor = cam.nor.clone();
            let mut c = Fake { nor, cable: n, ..Fake::cut(&firm) };
            let r = write_all(&mut svc(&mut c), &firm, &p);
            // done & the answer got lost: that's an error as well
            assert!(r.is_err() || !c.open, "{n}: {r:?}");
            if r.is_ok() {
                assert!(n > 20);
                break;
            }
            c.cable = usize::MAX;
            c.busy = 0;
            let left = plan(&mut svc(&mut c), &firm, false).unwrap();
            assert!(left.armed);
            write_all(&mut svc(&mut c), &firm, &left).unwrap();
            assert!(!c.open && c.ended == 0 && n < 199);
            assert_eq!(plan(&mut svc(&mut c), &firm, false), Ok(Plan { armed: true, other_boot: true, ..Plan::default() }));
        }

        // a cell the cut left in between, that sector once more
        cam.weak = Some(0x4A);
        write_all(&mut svc(&mut cam), &firm, &p).unwrap();
        assert_eq!(cam.writes, [0x60, 0x48, 0x5C, 0x4A]);
        assert!(!cam.open);
        assert_eq!((sector(&cam.nor, BOOT)[0x1234], sector(&cam.nor, LOG)[0x1234]), (9, 9));
    }

    /// `flash --rescue` on what the installer has left
    fn finish(cam: &mut Fake, firm: &[u8]) -> Result<(), String> {
        svc(cam).rescue()?;
        go_on(&mut svc(cam), firm)
    }

    #[test]
    fn m5_flash_finishes_a_first_install() {
        let mut firm = Fake::new().nor;
        for (sec, v) in [(0x04, 1), (0x5C, 2), (0x60, 3), (KEY, 4), (0x7E, 5)] {
            put(&mut firm, sec, v);
        }
        for key in [KEY0, KEY, STOCK] {
            let mut cam = Fake::first(&firm, key);
            put(&mut cam.nor, 0x60, 9);
            if key == STOCK {
                // the ways in go last
                cam.nor[at(KEY, 0)..][..SECTOR].copy_from_slice(&want(&firm, KEY, KEY));
            } else {
                put(&mut cam.nor, 0x04, 9);
                put(&mut cam.nor, 0x5C, 9);
            }
            // looking changes nothing
            let p = plan(&mut svc(&mut cam), &firm, false).unwrap();
            assert_eq!(p.key, Some(key).filter(|&k| k != STOCK));
            assert_eq!(p.bank_a, if key == STOCK { vec![0x60, KEY] } else { vec![0x60] });
            if key != STOCK {
                assert!(arm(&mut svc(&mut cam), &firm).unwrap_err().contains("another firmware"));
                cam.state[0] = 1;
                assert!(plan(&mut svc(&mut cam), &firm, false).unwrap_err().contains("needs --rescue"));
                cam.state[0] = RESCUE;
            }
            assert_eq!(cam.writes, []);

            // unplugged anywhere it still starts, & the next run gets it done
            let mut whole = false;
            for n in 0..1000 {
                let mut c = Fake { cable: n, nor: cam.nor.clone(), ..Fake::first(&firm, key) };
                whole = finish(&mut c, &firm).is_ok();
                assert!(c.starts(&firm), "{key:#x} {n}");
                c.cable = usize::MAX;
                c.busy = 0;
                if !whole {
                    finish(&mut c, &firm).unwrap();
                }
                assert!(c.nor == firm && !c.open && c.ended == 0, "{key:#x} {n}");
                if whole {
                    assert!(n > 60);
                    break;
                }
            }
            assert!(whole);
        }
    }

    #[test]
    fn m5_first_install_of_another_build() {
        let old = Fake::new().nor;
        let mut firm = old.clone();
        put(&mut firm, 0x05, 1);
        put(&mut firm, 0x70, 1);
        // whole already, only the last step is missing or undecided: then the core isn't touched before the check is on
        let mut cam = Fake { open: false, ..Fake::first(&old, KEY) };
        finish(&mut cam, &firm).unwrap();
        assert!(cam.armed() && !cam.open);
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(Plan { armed: true, ..Plan::default() }));
        // not one of ours
        let mut cam = Fake::first(&old, KEY);
        cam.vector(0x40);
        assert!(finish(&mut cam, &firm).unwrap_err().contains("unknown reset vector"));
        assert_eq!(cam.writes, []);
        // stock's M5
        let mut cam = Fake { state: [0; 4], ..Fake::new() };
        assert!(plan(&mut svc(&mut cam), &firm, false).is_err());
        assert!(svc(&mut cam).state().unwrap_err().contains("dp2m installer"));
    }

    #[test]
    fn m5_arm_needs_a_whole_m5() {
        let mut cam = Fake::new();
        let firm = cam.nor.clone();
        let start = |cam: &mut Fake| {
            cam.busy = 0;
            svc(cam).rescue().unwrap();
        };
        for s in [0x04, BOOT, VECTORS, 0x5C, 0x5D] {
            let mut other = firm.clone();
            put(&mut other, s, 1);
            start(&mut cam);
            arm(&mut svc(&mut cam), &other).unwrap_err();
            assert!(cam.nor == firm, "{s:#x}");
        }
        // older build
        let mut cam = Fake::new();
        cam.nor[at(BOOT, 0)..][..SECTOR].fill(0);
        start(&mut cam);
        let old = cam.nor.clone();
        assert!(arm(&mut svc(&mut cam), &old).unwrap_err().contains("no start-up check"));

        let mut cam = Fake::new();
        assert!(arm(&mut svc(&mut cam), &firm).is_err(), "w/o the rescue program");
        start(&mut cam);
        arm(&mut svc(&mut cam), &firm).unwrap();
        assert!(cam.armed() && cam.writes.is_empty());
        cam.busy = 0;
        arm(&mut svc(&mut cam), &firm).unwrap();
        assert_eq!(plan(&mut svc(&mut cam), &firm, false), Ok(Plan { armed: true, ..Plan::default() }));
    }

    #[test]
    fn m5_flash_stops_on_errors() {
        let mut cam = Fake::new();
        let mut firm = cam.nor.clone();
        put(&mut firm, 0x5D, 7);
        put(&mut firm, 0x5E, 7);
        cam.fail = vec![4; 3];
        let e = write_all(&mut svc(&mut cam), &firm, &bank_a(&[0x5D, 0x5E])).unwrap_err();
        assert!(e.contains("erase failed") && e.contains("0/2"), "{e}");
        assert_eq!(cam.writes, [0x5D; 3]);
        // unplugged in the middle, then again from the start
        cam.cable = 9;
        assert!(write_all(&mut svc(&mut cam), &firm, &bank_a(&[0x5D, 0x5E])).unwrap_err().contains("unplugged"));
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
        assert!(cam.nor == Fake::new().nor);
        put(&mut cam.nor, 0x7F, 1);
        assert!(self_test(&mut svc(&mut cam), 0x7F, 5).unwrap_err().contains("isn't blank"));
        assert_eq!(cam.writes.len(), 2);
    }
}
