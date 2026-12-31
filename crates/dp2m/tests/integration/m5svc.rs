//! USB op 0x9507 (m6m usb/m5svc.c) all the way into the M5's NOR (m5 service.fr80, rescue.fr80)

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use dp2m_emu::fr80::Emulator;
use dp2m_emu::fr80::nor::{NOR_LEN, NOR_VA, Nor, NorOp};
use dp2m_emu::fr80::sio::Sio;
use dp2m_emu::image::CameraModel;
use dp2m_emu::machine::{Machine, SCRATCH};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::common::{self, BuiltModel};
use super::m5boot::{self, Start, digest};
use super::m5rescue::{self, Rescue};

const M5_DELTA: u32 = 0x0003_BF80;
const REPLY_SITE: u32 = 0x004E_14DE;
const EXEC_SITE: u32 = 0x004E_2A7A;
const LINK_MSG: u32 = 0x8008_0600;
const LINK_RX: u32 = 0x8001_6B06;
const LINK_TX: u32 = 0x8001_6A04;
const M5_SP: u32 = 0x8008_0100;
const RX: u32 = SCRATCH;
const TX: u32 = SCRATCH + 0x1_0000;
const SECTOR: usize = 0x1_0000;
/// ldi:20 #0x82B88, r12 ; jmp @r12
const JUMP: [u8; 6] = [0x9B, 0x8C, 0x2B, 0x88, 0x97, 0x0C];

const OK: u16 = 0x2001;
const FAILED: u16 = 0x2002;
const BAD_PARAM: u16 = 0x201D;
const BUSY: u16 = 0x2019;

fn sector(img: &[u8], sec: u32) -> &[u8] {
    &img[((sec << 16) - NOR_VA) as usize..][..SECTOR]
}

/// the M5 as the link sees it
struct M5 {
    nor: Option<Nor>,
    e: Option<Emulator<'static>>,
    rescue: Option<Rescue>,
    /// hold count: w/o one the M6M cuts the power after every frame
    holds: i32,
    /// the busy line stays up for this many looks after a command
    slow: u32,
    busy: u32,
    /// frames until the link fails
    fail_in: Option<u32>,
    /// never heard of 0x6E
    stock: bool,
    /// the M5 may get any frame again
    rng: StdRng,
    frames: usize,
    sem: i32,
}

impl M5 {
    fn power(&mut self, on: bool) {
        if !on {
            if let Some(e) = self.e.take().or_else(|| Some(self.rescue.take()?.e)) {
                self.nor = e.nor;
            }
        } else if self.e.is_none() && self.rescue.is_none() {
            let nor = match m5boot::power_on(self.nor.take().unwrap(), self.rng.random()) {
                Start::Core(nor) => nor,
                Start::Rescue(r) => return self.rescue = Some(*r),
            };
            let mut e = Emulator::new(&[], 0);
            e.nor = Some(nor);
            e.sio = Some(Sio::default());
            e.map_sdram(0x8000_0000, 0x20_0000);
            e.sdram[0].data.fill(0xA5);
            e.w8(0x5A7, 0);
            self.e = Some(e);
        }
    }

    fn nor(&self) -> &Nor {
        let on = self.e.as_ref().or_else(|| Some(&self.rescue.as_ref()?.e));
        self.nor.as_ref().or_else(|| on?.nor.as_ref()).unwrap()
    }

    fn busy(&mut self) -> bool {
        if let Some(r) = &mut self.rescue {
            r.sleep(1);
            return r.busy();
        }
        let b = self.busy > 0;
        self.busy = self.busy.saturating_sub(1);
        b
    }

    fn xfer(&mut self, f: &[u8]) -> Option<Vec<u8>> {
        // the link task asks for the version before anybody else is there
        let version = f == [0x86, 0x7A];
        assert!(self.sem == 1 || version || f == [0x6E, 1, 0, 0x91], "link semaphore");
        assert_eq!(self.busy, 0, "the stock sender would hang here for as long as the line is up");
        assert!(f.len() <= 251, "{} B: M5 RX buffer", f.len());
        assert!(version || f.len() == f[1] as usize + 3);
        assert_eq!(f.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0, "checksum");
        self.frames += 1;
        if let Some(n) = &mut self.fail_in {
            if *n == 0 {
                self.fail_in = None;
                return None;
            }
            *n -= 1;
        }
        self.power(true);
        if let Some(r) = &mut self.rescue {
            return r.xfer(f);
        }
        if version {
            return Some(vec![0xF1, 8, 0, 1, 2, 3, 4, 5, 6, 7, 0]);
        }
        if self.stock {
            return Some(vec![0xF8, 1, f[0], 0u8.wrapping_sub(0xF9).wrapping_sub(f[0])]);
        }
        let again = self.rng.random_ratio(1, 8);
        let e = self.e.as_mut().unwrap();
        let mut reply = Vec::new();
        for _ in 0..=u8::from(again) {
            for (a, &v) in (LINK_RX..).zip(&f[2..f.len() - 1]) {
                e.w8(a, v);
            }
            e.w8(LINK_MSG, f[0]);
            e.w8(LINK_MSG + 1, f[1]);
            e.w32(LINK_MSG + 4, LINK_RX);
            for site in [REPLY_SITE, EXEC_SITE] {
                let hook = e.r32(site + 2);
                e.r[4] = LINK_MSG;
                e.r[15] = M5_SP;
                let mut r = e.run(hook, 1_000_000);
                while let Err(err) = &r {
                    assert!(Emulator::at_step_limit(err), "{err}");
                    if m5rescue::runs(e) {
                        self.rescue = Some(Rescue::on(self.e.take().unwrap(), 100_000));
                        return Some(reply);
                    }
                    r = e.resume(1_000_000);
                }
                if site == REPLY_SITE {
                    reply = (0..e.r[4]).map(|i| e.r8(LINK_TX + i)).collect();
                }
            }
        }
        if f[2] != 1 && f[2] != 0 {
            self.busy = self.slow;
        }
        if self.holds == 0 {
            self.power(false);
        }
        Some(reply)
    }
}

/// response codes & params, length of the data phase
#[derive(Default)]
struct Reply {
    codes: Vec<u16>,
    params: Vec<u32>,
    data: usize,
}

pub(crate) struct Camera<'a> {
    b: &'a BuiltModel,
    pub(crate) m: Machine,
    m5: Rc<RefCell<M5>>,
    out: Rc<RefCell<Reply>>,
    usb: Rc<RefCell<VecDeque<Vec<u8>>>>,
    jobs: Rc<RefCell<(u32, u32)>>,
}

impl<'a> Camera<'a> {
    pub(crate) fn new(b: &'a BuiltModel, seed: u64) -> Self {
        let sym = |n: &str| b.build.sym(n);
        let image = b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN].to_vec();
        let m5 = Rc::new(RefCell::new(M5 {
            nor: Some(Nor::new(&image, seed)),
            e: None,
            rescue: None,
            holds: 0,
            slow: 0,
            busy: 0,
            fail_in: None,
            stock: false,
            rng: StdRng::seed_from_u64(seed),
            frames: 0,
            sem: 0,
        }));
        let mut m = b.build.mach(0);
        for (name, d) in [("stock_wai_sem", 1), ("stock_sig_sem", -1)] {
            let l = Rc::clone(&m5);
            m.stub_on(sym(name), move |c| {
                assert_eq!(c.r[0], 0x17);
                l.borrow_mut().sem += d;
                Some(0)
            });
        }
        for (name, d) in [("stock_m5_hold", 1), ("stock_m5_release", -1)] {
            let l = Rc::clone(&m5);
            m.stub_on(sym(name), move |_| {
                let mut l = l.borrow_mut();
                l.holds += d;
                assert!(l.holds >= 0);
                let on = l.holds > 0;
                l.power(on);
                Some(0)
            });
        }
        let l = Rc::clone(&m5);
        m.stub_on(sym("stock_m5_busy"), move |_| {
            Some(l.borrow_mut().busy().into())
        });
        let l = Rc::clone(&m5);
        m.stub_on(sym("stock_dly_tsk"), move |c| {
            if let Some(r) = &mut l.borrow_mut().rescue {
                r.sleep(c.r[0].into());
            }
            Some(0)
        });
        let l = Rc::clone(&m5);
        m.stub_on(sym("stock_m5_xfer"), move |c| {
            let mut f = vec![0; c.r[1] as usize];
            c.read_bytes(c.r[0], &mut f);
            let r = l.borrow_mut().xfer(&f);
            let Some(r) = r else { return Some(2) };
            c.write_bytes(c.r[2], &r);
            Some(0)
        });
        let jobs = Rc::new(RefCell::new((0, 0)));
        let j = Rc::clone(&jobs);
        m.stub_on(sym("stock_m5_jobs_cnt"), move |_| Some(j.borrow().0));
        let j = Rc::clone(&jobs);
        m.stub_on(sym("stock_cap_pending_any"), move |_| Some(j.borrow().1));

        let out = Rc::new(RefCell::new(Reply::default()));
        let o = Rc::clone(&out);
        m.stub_on(sym("stock_ptp_send_resp"), move |c| {
            o.borrow_mut().codes.push(c.r[0] as u16);
            None
        });
        let o = Rc::clone(&out);
        m.stub_on(sym("stock_ptp_send_resp_ex"), move |c| {
            let mut o = o.borrow_mut();
            o.codes.push(c.r[1] as u16);
            let all = [c.r[2], c.r[3], c.r32_be(c.r[13]), c.r32_be(c.r[13] + 4), c.r32_be(c.r[13] + 8)];
            o.params = all[..c.r[0] as usize].to_vec();
            None
        });
        let o = Rc::clone(&out);
        m.stub_on(sym("stock_ptp_send_data"), move |c| {
            o.borrow_mut().data = c.r[0] as usize;
            None
        });
        let usb = Rc::new(RefCell::new(VecDeque::<Vec<u8>>::new()));
        let u = Rc::clone(&usb);
        m.stub_on(sym("stock_usb_rx_packet"), move |c| {
            let p = u.borrow_mut().pop_front().unwrap_or_default();
            c.write_bytes(c.r[0], &p);
            Some(p.len() as u32)
        });
        m.stub(sym("stock_usb_ep_maxpkt"), Some(512));
        m.stub(sym("stock_usb_rx_done"), None);
        let st = m.stock().usb_ptp_state;
        m.w32(st + 0x18, TX);
        m.w32(st + 0x1C, RX);
        Self { b, m, m5, out, usb, jobs }
    }

    fn op(&mut self, params: [u32; 3], data: &[u8]) -> (u16, Vec<u32>, Vec<u8>) {
        self.vendor(0x9507, params, data)
    }

    /// another firmware in the M5. it has to be off
    pub(crate) fn set_nor(&mut self, image: &[u8]) {
        *self.m5.borrow_mut().nor.as_mut().unwrap() = Nor::new(image, 1);
    }

    /// code, params, data
    pub(crate) fn vendor(&mut self, op: u16, params: [u32; 3], data: &[u8]) -> (u16, Vec<u32>, Vec<u8>) {
        *self.out.borrow_mut() = Reply::default();
        if !data.is_empty() {
            let mut c = Vec::from(((data.len() + 12) as u32).to_le_bytes());
            c.extend_from_slice(&[2, 0, op as u8, (op >> 8) as u8, 0, 0, 0, 0]);
            c.extend_from_slice(data);
            *self.usb.borrow_mut() = c.chunks(512).map(<[u8]>::to_vec).collect();
        }
        self.m.w16(self.m.stock().usb_ptp_state + 0x0C, 3);
        self.m.w16(RX + 6, op);
        for (i, p) in params.iter().enumerate() {
            self.m.wr(RX + 0x0C + i as u32 * 4, &p.to_le_bytes());
        }
        self.m.call_ext(self.b.build.sym("ptp_default_hook"), &[], &[], 50_000_000).unwrap();
        assert_eq!(self.m5.borrow().sem, 0);
        let r = std::mem::take(&mut *self.out.borrow_mut());
        assert_eq!(r.codes.len(), 1, "one response per request");
        (r.codes[0], r.params, self.m.rd(TX + 0x0C, r.data))
    }

    /// (busy, version, result, seq, sector, crc)
    fn state(&mut self) -> Vec<u32> {
        let (code, p, _) = self.op([1, 0, 0], &[]);
        assert_eq!(code, OK);
        if p.len() == 1 {
            return p;
        }
        vec![p[0], p[1] >> 24, (p[1] >> 16) & 0xFF, (p[1] >> 8) & 0xFF, p[1] & 0xFF, p[2]]
    }

    fn upload(&mut self, data: &[u8]) -> u16 {
        for (off, c) in (0..).step_by(0xB400).zip(data.chunks(0xB400)) {
            let r = self.op([3, off, 0], c).0;
            if r != OK {
                return r;
            }
        }
        OK
    }

    /// result, crc after the write
    fn write(&mut self, sec: u32, crc: u32) -> (u32, u32) {
        self.job([4, sec, crc])
    }

    fn job(&mut self, params: [u32; 3]) -> (u32, u32) {
        let (code, p, _) = self.op(params, &[]);
        assert_eq!((code, p.len()), (OK, 1));
        let sec = if [4, 8].contains(&params[0]) { params[1] } else { 0 };
        for _ in 0..1000 {
            let s = self.state();
            if s[0] == 0 {
                assert_eq!((s[1] & 0x7F, s[3], s[4]), (1, p[0], sec));
                return (s[2], s[5]);
            }
        }
        panic!("busy forever");
    }

    /// camera on: the link task's first word w/ the M5
    fn start(&mut self) {
        let f = (self.b.build.sym("stock_m5_xfer") & !1) - 0xA001_DEC0 + 0xA001_D674;
        self.m.call(f | 1, &[]).unwrap();
        assert_eq!(self.m5.borrow().holds, 0);
    }

    fn crcs(&mut self) -> Vec<u32> {
        let mut all = vec![0; 4];
        for lo in (4..0x80).step_by(8) {
            let (code, _, d) = self.op([2, lo, 8.min(0x80 - lo)], &[]);
            assert_eq!(code, OK);
            all.extend(d.as_chunks::<4>().0.iter().map(|&c| u32::from_le_bytes(c)));
        }
        all
    }

    fn shutter_ready(&mut self) -> bool {
        self.m.stub(self.b.build.sym("stock_rls_ready"), Some(1));
        self.m.call(self.b.build.sym("focus_rls_ready_hook"), &[0x20]).unwrap() != 0
    }
}

#[test]
fn m5_service_over_usb() {
    let models: Vec<_> = [CameraModel::Dp1m, CameraModel::Dp2m, CameraModel::Dp3m]
        .into_iter()
        .filter_map(|c| common::built_model(c).map(|b| (c, b)))
        .collect();
    std::thread::scope(|s| {
        for (model, b) in models {
            s.spawn(move || run(model, b));
        }
    });
}

fn run(model: CameraModel, b: &'static BuiltModel) {
    let image = &b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN];
    let mut rng = StdRng::seed_from_u64(9);
    let mut c = Camera::new(b, 9);
    c.start();
    assert!(c.shutter_ready());

    // what's in there
    assert_eq!(c.state(), [0, 1, 0, 0, 0, 0], "{model:?}");
    assert_eq!(c.m5.borrow().holds, 1);
    c.m5.borrow_mut().slow = 30;
    for lo in (4..0x80).step_by(8) {
        let n = 8.min(0x80 - lo);
        let (code, _, d) = c.op([2, lo, n], &[]);
        let want: Vec<u8> = (lo..lo + n).flat_map(|s| crc32fast::hash(sector(image, s)).to_le_bytes()).collect();
        assert_eq!((code, d), (OK, want), "{lo:#x}");
    }
    assert!(c.shutter_ready(), "reading doesn't get in the way of shots");
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert_eq!(c.op([5, 0, 0], &[]).0, OK, "twice");
    assert_eq!(c.m5.borrow().holds, 0);

    // 2 sectors, one w/ hiccups on the way
    let mut want = image.to_vec();
    for (sec, fail) in [(0x5D, None), (0x7F, Some(100))] {
        let mut new = vec![0; SECTOR];
        rng.fill(&mut *new);
        let crc = crc32fast::hash(&new);
        c.m5.borrow_mut().fail_in = fail;
        if fail.is_some() {
            assert_eq!(c.upload(&new), FAILED);
            assert_eq!(c.write(sec, crc).0, 3, "half an upload");
        }
        assert_eq!(c.upload(&new), OK);
        c.m5.borrow_mut().slow = 200;
        assert_eq!(c.write(sec, crc), (1, crc), "{sec:#x}");
        assert!(!c.shutter_ready(), "no shots before the host is through");
        want[((sec << 16) - NOR_VA) as usize..][..SECTOR].copy_from_slice(&new);
    }
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert!(c.shutter_ready());
    assert_eq!(c.m5.borrow().holds, 0);
    assert!(c.m5.borrow().nor().data() == want);

    // the M5 itself says no to these
    for p in [[4, 0x5C, 0], [4, 0x50, 0], [4, 8, 0], [7, 0, digest(image)], [8, 0, crc32fast::hash(sector(image, 8))]] {
        assert_eq!(c.job(p).0, 2, "{p:x?}");
    }
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    c.state();

    // nonsense never gets to the M5
    let sent = c.m5.borrow().frames;
    for p in [[0, 0, 0], [9, 0, 0], [2, 4, 0], [2, 4, 9], [2, 0x7C, 5], [2, u32::MAX, 4], [4, 3, 0], [4, 0x80, 0], [4, 0x15D, 0], [u32::MAX, 0, 0]] {
        assert_eq!(c.op(p, &[]).0, BAD_PARAM, "{p:x?}");
    }
    for (off, n) in [(1, 240), (0xFFF0, 240), (0x1_0000, 1), (0xFFFF_FF00, 240), (0x7080, 0xB400)] {
        assert_eq!(c.op([3, off, 0], &vec![0; n]).0, BAD_PARAM, "{off:#x}");
    }
    assert_eq!(c.op([3, 0, 0], &vec![0; 0xB401]).0, 0x2007);
    // nor does anything while the M5 has a shot
    for j in [(1, 0), (0, 1)] {
        *c.jobs.borrow_mut() = j;
        for p in [[1, 0, 0], [2, 4, 1], [4, 0x5D, 0]] {
            assert_eq!(c.op(p, &[]).0, BUSY);
        }
        assert_eq!(c.op([3, 0, 0], &[0; 240]).0, BUSY);
    }
    *c.jobs.borrow_mut() = (0, 0);
    // a line that stays up: the stock sender would wait forever
    c.m5.borrow_mut().busy = u32::MAX;
    assert_eq!(c.op([1, 0, 0], &[]), (OK, vec![1], vec![]));
    assert_eq!(c.op([2, 4, 1], &[]).0, BUSY);
    assert_eq!(c.m5.borrow().frames, sent);
    let m5 = c.m5.borrow();
    assert!(m5.nor().data() == want);
    let erased = m5.nor().ops.iter().filter(|o| matches!(o, NorOp::Erase(_))).count();
    assert_eq!(erased, 0, "since the last power on");
}

#[test]
fn m5_rescue_over_usb() {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            if let Some(b) = common::built_model(model) {
                s.spawn(move || run_rescue(model, b));
            }
        }
    });
}

fn run_rescue(model: CameraModel, b: &'static BuiltModel) {
    let image = &b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN];
    let mut c = Camera::new(b, 11);
    assert_eq!(c.op([6, 0, 0], &[]).0, OK, "{model:?}");
    assert!(c.m5.borrow().rescue.is_some());
    assert_eq!(c.state()[..3], [0, 0x81, 1]);
    assert_eq!(c.op([6, 0, 0], &[]).0, OK, "it's on already");

    let (code, _, d) = c.op([2, 4, 8], &[]);
    let want: Vec<u8> = (4..12).flat_map(|s| crc32fast::hash(sector(image, s)).to_le_bytes()).collect();
    assert_eq!((code, d), (OK, want));
    let mut new = vec![0; SECTOR];
    StdRng::seed_from_u64(12).fill(&mut *new);
    let crc = crc32fast::hash(&new);
    assert_eq!(c.upload(&new), OK);
    assert_eq!(c.write(0x7F, crc), (1, crc));
    assert_eq!(c.write(0x7E, crc ^ 1).0, 3);

    // the M5 is off after that & starts as usual, still no shots before the M6M was off as well
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert_eq!((c.m5.borrow().holds, c.m5.borrow().rescue.is_some()), (0, false));
    assert!(!c.shutter_ready());
    assert_eq!(c.state()[1], 1);
    let mut want = image.to_vec();
    want[((0x7F << 16) - NOR_VA) as usize..][..SECTOR].copy_from_slice(&new);
    assert!(c.m5.borrow().nor().data() == want);

    // not there or not whole: the service carries on
    for damage in [vec![0; 0x800], vec![image[(0x8_0123 - NOR_VA) as usize] ^ 0x10]] {
        let mut c = Camera::new(b, 13);
        let at = if damage.len() == 1 { 0x8_0123 } else { 0x8_0000 };
        c.m5.borrow_mut().nor.as_mut().unwrap().patch(at, &damage);
        assert_eq!(c.op([6, 0, 0], &[]).0, FAILED);
        assert_eq!(c.state()[1..3], [1, 2]);
        assert!(c.shutter_ready());
    }
}

/// the core got cut: the M5 starts w/ the rescue program, the camera sees it, & a PC puts everything back
#[test]
fn m5_core_over_usb() {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            if let Some(b) = common::built_model(model) {
                s.spawn(move || run_core(model, b));
            }
        }
    });
}

fn run_core(model: CameraModel, b: &'static BuiltModel) {
    let plain = &b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN];
    let at = |sec: u32| ((sec << 16) - NOR_VA) as usize;

    // armed over USB
    let mut c = Camera::new(b, 17);
    assert_eq!(c.op([6, 0, 0], &[]).0, OK, "{model:?}");
    assert_eq!(c.job([7, 0, digest(plain)]).0, 1);
    assert_eq!(c.job([8, 0, crc32fast::hash(sector(plain, 8))]).0, 1);
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert_eq!(c.state()[1], 1, "starts as usual");
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    let image = m5boot::armed(plain);
    // the log's got an entry, begun & ended
    let same = |c: &Camera| {
        let m5 = c.m5.borrow();
        let is = m5.nor().data();
        is[..at(9)] == image[..at(9)] && is[at(10)..] == image[at(10)..]
    };
    assert!(same(&c));

    let mut broken = image.clone();
    broken[at(0x48)..][..SECTOR].fill(0xFF);
    broken[at(0x5C) + 0x4000..][..0xC000].fill(0xFF);
    broken[at(0x60)..][..0x100].fill(0);
    broken[at(9)..][..2].fill(0);
    let mut c = Camera::new(b, 18);
    c.set_nor(&broken);
    c.start();
    assert!(!c.shutter_ready(), "a shot would never be done");
    // one that was on its way before: still in the table, for good
    *c.jobs.borrow_mut() = (1, 1);
    assert_eq!(c.state()[..2], [0, 0x81]);
    let want: Vec<u32> = (0..0x80).map(|s| if s < 4 { 0 } else { crc32fast::hash(sector(&image, s)) }).collect();
    let differ = |c: &mut Camera| {
        let is = c.crcs();
        (4..0x80).filter(|&s| s != 9 && is[s] != want[s]).collect::<Vec<_>>()
    };
    assert_eq!(differ(&mut c), [0x48, 0x5C, 0x60]);
    assert_eq!(c.job([7, 0, digest(&image)]).0, 3);
    for (k, s) in [0x60, 0x48, 0x5C].into_iter().enumerate() {
        assert_eq!(c.upload(sector(&image, s)), OK);
        assert_eq!(c.write(s, want[s as usize]), (1, want[s as usize]), "{s:#x}");
        // off & on in between
        if k == 1 {
            assert_eq!(c.op([5, 0, 0], &[]).0, OK);
            assert_eq!(c.state()[1], 0x81);
        }
    }
    assert_eq!(differ(&mut c), []);
    for s in [8, 9, 0xF, 0x10, 0x47] {
        assert_eq!(c.write(s, want[0x5C]).0, 2, "{s:#x}");
    }
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert_eq!(c.state()[1], 0x81, "nobody has said that it's whole");
    assert_eq!(c.job([7, 0, digest(&image)]).0, 1);
    assert_eq!(c.op([5, 0, 0], &[]).0, OK);
    assert!(!c.shutter_ready(), "the M6M wasn't off yet");
    c.start();
    assert!(same(&c));
    *c.jobs.borrow_mut() = (0, 0);
    assert_eq!(c.state()[1], 1, "stock's start & the service again");
}

/// a first install (m5first.rs) that a PC takes over, w/ the M6M's part in & the M5 anywhere from stock's on
#[test]
fn m5_first_install_over_usb() {
    std::thread::scope(|s| {
        for model in CameraModel::ALL {
            if let Some(b) = common::built_model(model) {
                s.spawn(move || run_first(model, b));
            }
        }
    });
}

fn run_first(model: CameraModel, b: &'static BuiltModel) {
    let image = &b.firm[(NOR_VA - M5_DELTA) as usize..][..NOR_LEN];
    let at = |sec: u32| ((sec << 16) - NOR_VA) as usize;
    let crc = |s: u32| crc32fast::hash(sector(image, s));

    // stock's M5: no shots, version 0 & nothing else goes
    let mut c = Camera::new(b, 21);
    c.m5.borrow_mut().stock = true;
    c.start();
    assert!(!c.shutter_ready(), "{model:?}");
    assert_eq!(c.state(), [0, 0, 0, 0, 0, 0]);
    for p in [[2, 4, 8], [4, 0x5D, 0], [6, 0, 0], [7, 0, 0], [8, 0x48, 0]] {
        assert_eq!(c.op(p, &[]).0, FAILED, "{p:x?}");
    }
    assert_eq!(c.op([3, 0, 0], &[0; 240]).0, FAILED);
    assert!(!c.shutter_ready());

    for key in [0x78u32, 0x68] {
        let mut half = image.to_vec();
        half[at(9)..][..2].fill(0);
        half[at(0xF) + 0xFFFD] = key as u8;
        half[at(0x68) + 0x2B88..][..6].copy_from_slice(&JUMP);
        if key == 0x78 {
            half[at(0x78) + 0x2B88..][..6].copy_from_slice(&JUMP);
        }
        half[at(0x48)..][..SECTOR].fill(0xFF);
        let mut c = Camera::new(b, 22 + u64::from(key));
        c.set_nor(&half);
        c.start();
        assert!(!c.shutter_ready());
        assert_eq!(c.state()[..2], [0, 0x81], "{model:?} {key:#x}");
        let put = |c: &mut Camera, s: u32| {
            assert_eq!(c.upload(sector(image, s)), OK);
            c.write(s, crc(s))
        };
        // never what it starts from, nor w/ 2 bits at once
        assert_eq!(put(&mut c, key).0, 2);
        let key_crc = crc32fast::hash(sector(&half, 0x68));
        if key == 0x78 {
            assert_eq!(put(&mut c, 0x48).0, 2, "a cut in there would be the end");
            assert_eq!(c.job([8, 0x48, crc(0x48)]).0, 2);
            assert_eq!(c.job([8, 0x68, key_crc ^ 1]).0, 3);
            assert_eq!(c.job([8, 0x68, key_crc]).0, 1);
        }
        assert_eq!(c.job([8, 0x68, key_crc]).0, 1, "once more");
        assert_eq!(c.job([8, 0, crc(8)]).0, 2);
        assert_eq!(c.job([8, 0x48, crc(0x48)]).0, 2, "the core isn't whole");
        assert_eq!(put(&mut c, 0x48), (1, crc(0x48)));
        // off & on in between
        assert_eq!(c.op([5, 0, 0], &[]).0, OK);
        assert_eq!(c.state()[1], 0x81);
        assert_eq!(c.job([7, 0, digest(image)]).0, 1);
        assert_eq!(c.job([8, 0x48, crc(0x48)]).0, 1);
        for s in [0x68, 0x78] {
            assert_eq!(put(&mut c, s), (1, crc(s)));
        }
        assert_eq!(c.op([5, 0, 0], &[]).0, OK);
        c.start();
        assert_eq!(c.state()[1], 1);
        assert!(c.shutter_ready());
        let m5 = c.m5.borrow();
        let is = m5.nor().data();
        assert!(is[..at(9)] == image[..at(9)] && is[at(10)..] == image[at(10)..]);
    }
}
