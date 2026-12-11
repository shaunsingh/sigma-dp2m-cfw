use dp2m_emu::fr80::Emulator as Fr80Emu;
use dp2m_emu::image::CameraModel;
use dp2m_emu::ipc::{
    CMD20_EXT_OFF, CMD20_LEN, Cmd20Ext, IQ_MAGIC_HI, M5DecodedCmd20, m5_expected_decode, validate_cmd20_wire,
};
use dp2m_emu::machine::{Machine, SCRATCH, STACK};
use dp2m_emu::sim::Camera;
use dp2m_emu::verify::Build;

use super::common;

const CMD: u32 = SCRATCH + 0x100;
const META: u32 = SCRATCH + 0x2F60;
const META_BASE: u32 = META - 0xF60;
const NV_CM_EFFECT: u32 = 0x10;
const NV_EXIF_META: u32 = 0x12;
const NV_EXTRA_FX: u32 = 0x13;
const IQ_CUR: u32 = dp2m_emu::stock::CS_IQ_CUR_OFF as u32;

const M5_DELTA: u32 = 0x0003_BF80;
const IPC_UNPACK_SITE: u32 = 0x004E_2862;
const IPC_SLOT_COMMIT: u32 = 0x004D_CC48;
const IQ_HN_SITE: u32 = 0x004D_6EE0;
const STOCK_HN_STAGE: u32 = 0x0054_19BC;
const AFN_HOOK: u32 = 0x0076_2D00;
const SGAIN_BUILD_SITE: u32 = 0x004E_94BA;
const STOCK_SGAIN_BUILD: u32 = 0x0053_DDE4;
const GET_JOB_1D: u32 = 0x004D_D72A;
const SYM_SGAIN_TBLS: u32 = 0x8000_D4D0;
const DUMMY_SGAIN_TBL: u32 = 0x8020_0000;
const SCRATCH_QDATE: u32 = 0x8010_454C;
const SCRATCH_VIG_MAGIC: u32 = 0x8010_47E4;
const SCRATCH_VIG_CACHED: u32 = 0x8010_47E8;
const SCRATCH_VIG_EFF: u32 = 0x8010_47EC;
const SCRATCH_IQ_ACTIVE: u32 = 0x8010_4800;
const SCRATCH_JOB_IQ: u32 = 0x8010_4840;
const VIG_COEFFS_Q10: [u32; 4] = [0, 102, 205, 307];
const M5_FP: u32 = 0x8008_0800;
const M5_SP: u32 = 0x8008_0400;
const AFN_FRAME_KEY: u32 = M5_SP - 5 * 4 - 4 - 44;
const M5_CMD: u32 = 0x8008_1000;
const M5_SLOT: u32 = 0x8008_1200;
const SLOT_P1D: u32 = M5_SLOT + 0x14C;
const SLOT_CM: u32 = M5_SLOT + 0x150;
const M5_JOB: u32 = 0x8008_1400;
const JOB_ID: u32 = 5;
const STOCK_CM: u32 = 3;
const STOCK_P1D: u32 = 1;
const DIRTY: u32 = 0xA5A5_A5A5;

struct Producer {
    m: Machine,
    iq_cur: u32,
    ring: u32,
    set_drp: [u32; 3], // cs.drp setters: knee [2:0], shape [4:3], highlight limit [6:5]
}

impl Producer {
    fn new(build: &Build) -> Self {
        let mut m = Machine::new(&build.img, 0);
        m.load_nv_defaults();
        let s = m.stock();
        for va in [s.nv_engine, s.nv_grain, s.nv_halation, s.nv_fill, s.nv_block + 0x0F] {
            m.w8(va, 0);
        }
        m.call(build.sym("iq_set_chroma_nr"), &[0]).expect("initialize custom IQ state");
        let ring = build.sym_info("cap_ring").addr;
        m.w32(ring, META_BASE);
        m.w32(ring + 4, 0x1_0000);
        m.w16(META - 0x64, 400);
        m.wr(META + 0x1D, &[2, 3]); // Adobe RGB, Standard
        let set_drp = ["iq_set_dr_knee", "iq_set_dr_shape", "iq_set_dr_limit"].map(|n| build.sym(n));
        Self { m, iq_cur: build.sym_info("cs").addr + IQ_CUR, ring, set_drp }
    }

    /// store DR+ shoulder params in cs.drp the way the Image Processing menus do
    fn set_dr_params(&mut self, p: u8) {
        for (&set, v) in self.set_drp.iter().zip([p & 7, (p >> 3) & 3, (p >> 5) & 3]) {
            self.m.call(set, &[u32::from(v)]).expect("set DR+ param");
        }
    }

    fn emit(&mut self, extra_fx: u8, exif_meta: u8, iq_cur: [u8; 2], dr: u8, roll: i8, date: [u8; 3]) -> [u8; CMD20_LEN] {
        let m = &mut self.m;
        let s = m.stock();
        m.w8(s.nv_block + NV_EXTRA_FX, extra_fx);
        m.w8(s.nv_block + NV_EXIF_META, exif_meta);
        m.w8(s.nv_block + NV_CM_EFFECT, 9);
        m.wr(self.iq_cur, &iq_cur);
        m.w8(self.ring + 8, dr);
        m.w8(self.ring + 9, roll as u8);
        m.w16(META - 0x22, 2000 + u16::from(date[0]));
        m.w8(META - 0x20, date[1]);
        m.w8(META - 0x1F, date[2]);

        // poison the extension so omitted stores cannot pass as zero
        let mut cmd = [0; CMD20_LEN];
        cmd[CMD20_EXT_OFF..].fill(0xA5);
        m.wr(CMD, &cmd);
        m.w32(STACK.1 + 4, 1);
        m.w32(STACK.1 + 0x14, META);
        m.run_slice(s.ipc_cmd20, s.ipc_cmd20_end, 20_000, STACK.1, &[(1, 0x3F80_0000), (4, CMD)])
            .expect("run M6M ipc_hook");
        m.w8(CMD + 0x0C, m.u8(STACK.1 + 7));
        m.run_slice(s.ipc_fx23_site, s.ipc_fx23_site + 8, 1_000, STACK.1, &[(0, 7), (6, CMD + 0x20)])
            .expect("run M6M ipc_fx23_hook & stock store");
        m.cpu.read_bytes(CMD, &mut cmd);
        cmd
    }

    fn valid(&mut self, ext: Cmd20Ext, date: [u8; 3]) -> [u8; CMD20_LEN] {
        let extra_fx = (ext.vignette << 5) | (ext.quartz_fmt << 2) | 3;
        let exif_meta = u8::from(ext.lens_dist) << 2;
        // live DR mode is zero, so nonzero DR (shift [1:0], DR+ fit [2]) on wire comes from latch
        let iq_cur = [ext.chroma_nr | (ext.luma_nr << 2) | (ext.sharpness << 4), 0];
        self.set_dr_params(ext.dr_params);
        let dr = ext.dr_shift | (u8::from(ext.dr_fit) << 2);
        self.emit(extra_fx, exif_meta, iq_cur, dr, ext.roll_q, date)
    }
}

struct Consumer<'a> {
    emu: Fr80Emu<'a>,
    ipc_unpack: u32,
    iq_hn: u32,
    sgain_build: u32,
}

impl<'a> Consumer<'a> {
    fn new(firm: &'a [u8]) -> Self {
        let mut e = Fr80Emu::new(firm, M5_DELTA);
        e.map_sdram(0x8000_0000, 0x1_0000);
        e.map_sdram(0x8008_0000, 0x2000);
        e.map_sdram(0x8010_0000, 0x5000);
        e.map_sdram(DUMMY_SGAIN_TBL, 0x2_8000);
        // seed 1.0f corners so sgain_build_hook computes uncapped SCRATCH_VIG_EFF
        for i in 0..12u32 {
            e.w32(SYM_SGAIN_TBLS + 4 * i, DUMMY_SGAIN_TBL);
        }
        for off in [0u32, 308, 960, 15_912, 16_220, 154_240, 155_200] {
            e.w32(DUMMY_SGAIN_TBL + off, 0x3F80_0000);
        }
        for va in [IPC_SLOT_COMMIT, STOCK_HN_STAGE] {
            e.set_handler(va, |cpu| cpu.rp);
        }
        e.set_handler(STOCK_SGAIN_BUILD, |cpu| {
            cpu.r[4] = 1; // report rebuilt so sgain_build_hook refreshes SCRATCH_VIG_EFF
            cpu.rp
        });
        e.set_handler(GET_JOB_1D, |cpu| {
            assert_eq!(cpu.r[4], JOB_ID);
            cpu.r[4] = cpu.r32(SLOT_P1D);
            cpu.rp
        });
        let [ipc_unpack, iq_hn, sgain_build] = [IPC_UNPACK_SITE, IQ_HN_SITE, SGAIN_BUILD_SITE].map(|site| {
            assert_eq!(e.r16(site), 0x9F8C, "expected ldi:32 at {site:#x}");
            e.r32(site + 2)
        });
        Self { emu: e, ipc_unpack, iq_hn, sgain_build }
    }

    fn decode(&mut self, cmd: &[u8; CMD20_LEN]) -> (M5DecodedCmd20, u32, u32, u32) {
        let e = &mut self.emu;
        for (i, &byte) in cmd.iter().enumerate() {
            e.w8(M5_CMD + i as u32, byte);
        }
        let iq_slot = SCRATCH_JOB_IQ + 4 * JOB_ID;
        for addr in [iq_slot, SCRATCH_QDATE, SCRATCH_IQ_ACTIVE, SCRATCH_VIG_MAGIC, SCRATCH_VIG_CACHED, SCRATCH_VIG_EFF] {
            e.w32(addr, DIRTY);
        }
        e.w8(M5_JOB + 0x15, 0xA5);
        e.w32(SLOT_CM, STOCK_CM);
        e.w32(SLOT_P1D, STOCK_P1D);
        e.r[14] = M5_FP;
        e.r[15] = M5_SP;
        e.w32(M5_FP + 8, M5_CMD);
        e.w32(M5_FP - 16, M5_JOB);
        e.r[4] = JOB_ID;
        e.r[5] = M5_SLOT;
        e.run(self.ipc_unpack, 2_000).expect("run M5 ipc_unpack_ext & iq_ipc_ext");

        let decoded = M5DecodedCmd20 {
            slot_cm: e.r32(SLOT_CM),
            slot_p1d: e.r32(SLOT_P1D),
            quartz_word: e.r32(SCRATCH_QDATE),
            job_iq: e.r32(iq_slot),
            job_flag15: e.r8(M5_JOB + 0x15),
        };
        e.w32(M5_FP + 8, JOB_ID);
        e.run(self.iq_hn, 500).expect("latch decoded IQ for stage 2");
        assert_eq!(e.r32(SCRATCH_IQ_ACTIVE), decoded.job_iq);

        // invalid size stops AFN after key extraction, before mesh/DMA
        e.w32(AFN_FRAME_KEY, 0);
        e.w32(M5_FP - 52, 0);
        e.run(AFN_HOOK, 500).expect("run M5 AFN key extraction");
        let afn_key = e.r32(AFN_FRAME_KEY);

        e.w32(M5_FP + 8, M5_JOB);
        e.w32(M5_JOB, JOB_ID);
        e.run(self.sgain_build, 2_000).expect("run M5 SpatialGain vignette selection");
        (decoded, afn_key, e.r32(SCRATCH_VIG_CACHED), e.r32(SCRATCH_VIG_EFF))
    }

    fn check(&mut self, cmd: &[u8; CMD20_LEN], expected: M5DecodedCmd20) {
        let oracle = m5_expected_decode(cmd, STOCK_CM, STOCK_P1D);
        assert_eq!(oracle, expected, "Rust oracle for wire {cmd:02x?}");
        let (actual, afn_key, vig_cached, vig_eff) = self.decode(cmd);
        assert_eq!(actual, expected, "FR80 IPC scratch & job slots for wire {cmd:02x?}");
        assert_eq!(afn_key, oracle.afn_key(), "FR80 AFN key for wire {cmd:02x?}");
        let vig = oracle.vig_mode();
        assert_eq!(vig_cached, vig, "FR80 SCRATCH_VIG_CACHED for wire {cmd:02x?}");
        assert_eq!(vig_eff, VIG_COEFFS_Q10[vig as usize], "FR80 SCRATCH_VIG_EFF for wire {cmd:02x?}");
    }
}

fn expected_m5(ext: Cmd20Ext, hdf: u32) -> M5DecodedCmd20 {
    let roll_bits = (i32::from(ext.roll_q) & 63) as u32;
    M5DecodedCmd20 {
        slot_cm: 3,
        slot_p1d: 2 | (9 << 15) | (hdf << 19) | (u32::from(ext.vignette) << 21)
            | (u32::from(ext.lens_dist) << 24) | (roll_bits << 26),
        quartz_word: u32::from(ext.quartz_fmt) | (u32::from(ext.quartz_year) << 3)
            | (u32::from(ext.quartz_month) << 10) | (u32::from(ext.quartz_day) << 14),
        job_iq: IQ_MAGIC_HI | u32::from(ext.chroma_nr) | (u32::from(ext.luma_nr) << 2)
            | (u32::from(ext.sharpness) << 4) | (u32::from(ext.dr_shift) << 6)
            | (u32::from(ext.dr_fit) << 8) | (u32::from(ext.dr_params) << 9),
        job_flag15: 1,
    }
}

fn check_wire(cmd: &[u8; CMD20_LEN], ext: Cmd20Ext) {
    assert_eq!(validate_cmd20_wire(cmd), Ok(ext), "M6M emitted {cmd:02x?}");
    assert_eq!((cmd[5], cmd[6], cmd[0x0C]), (3, 2, 1));
}

fn sweep(producer: &mut Producer, consumer: &mut Consumer<'_>, rolls: &[i8]) {
    let dates = [[26, 4, 20], [0, 1, 1], [24, 2, 29], [99, 12, 31], [127, 12, 31]];
    let mut count = 0;
    for (quartz_fmt, date) in (0..=4).zip(dates) {
        let [quartz_year, quartz_month, quartz_day] = if quartz_fmt == 0 { [0; 3] } else { date };
        for vignette in 0..=3 {
            for lens_dist in [false, true] {
                for iq in 0..64 {
                    for dr_shift in 0..=2 {
                        let base = Cmd20Ext {
                            quartz_fmt,
                            quartz_year,
                            quartz_month,
                            quartz_day,
                            vignette,
                            lens_dist,
                            chroma_nr: iq & 3,
                            luma_nr: (iq >> 2) & 3,
                            sharpness: iq >> 4,
                            dr_shift,
                            dr_fit: false,
                            dr_params: 0,
                            roll_q: 0,
                        };
                        for &roll_q in rolls {
                            let ext = Cmd20Ext { roll_q, ..base };
                            let cmd = producer.valid(ext, date);
                            check_wire(&cmd, ext);
                            consumer.check(&cmd, expected_m5(ext, 3));
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 7_680 * rolls.len());
}

// DR100+/DR200+/DR400+: every shift x fit x 128 cs.drp shoulder params reaches M5 IQ word bits 8 & [15:9]
fn sweep_dr_plus(producer: &mut Producer, consumer: &mut Consumer<'_>) {
    let mut count = 0;
    for dr_shift in 0..=2 {
        for dr_fit in [false, true] {
            for dr_params in 0..=0x7F {
                let ext = Cmd20Ext { chroma_nr: 1, luma_nr: 2, sharpness: 3, dr_shift, dr_fit, dr_params, roll_q: -5, ..Cmd20Ext::default() };
                let cmd = producer.valid(ext, [0; 3]);
                check_wire(&cmd, ext);
                assert_eq!((cmd[0x32], cmd[0x34]), (u8::from(dr_fit), dr_params));
                consumer.check(&cmd, expected_m5(ext, 3));
                count += 1;
            }
        }
    }
    assert_eq!(count, 768);
    producer.set_dr_params(0);
}

fn check_film_and_sim_capture(build: &Build, firm: &[u8], producer: &mut Producer, consumer: &mut Consumer<'_>) {
    let ext = Cmd20Ext {
        vignette: 3, lens_dist: true, quartz_fmt: 4, quartz_year: 26, quartz_month: 4, quartz_day: 20,
        chroma_nr: 1, luma_nr: 2, sharpness: 3, dr_shift: 2, dr_fit: true, dr_params: 0x5A, roll_q: -31,
    };
    producer.m.w8(META + 0x1E, 25); // Velvia 100
    let film = producer.valid(ext, [26, 4, 20]);
    assert_eq!(validate_cmd20_wire(&film), Ok(ext));
    assert_eq!(film[5], 19);
    consumer.check(&film, M5DecodedCmd20 { slot_cm: 19, ..expected_m5(ext, 3) });
    producer.m.w8(META + 0x1E, 3);

    // sensor sample saturates to -31 before shutter latch
    let s = producer.m.stock();
    producer.m.stub(s.accel_x, Some(u32::from((-9_i8) as u8)));
    producer.m.stub(s.accel_y, Some(100));
    producer.m.call(build.sym("iq_set_auto_horizon"), &[1]).expect("enable auto-horizon");
    let roll = producer.m.call(build.sym("auto_horizon_sample_roll_q"), &[]).expect("sample roll") as i8;
    assert_eq!(roll, -31);

    // live dual-CPU simulator capture verifies M6M wire production & M5 FR80 consumption end-to-end
    let run_sim = |fmt: u8| -> Vec<u8> {
        let mut cam = Camera::new(&build.img.c78, firm).expect("boot dual-CPU simulator");
        assert_eq!(cam.model(), build.img.model);
        let nv = cam.stock().nv_block;
        cam.cpu_mut().w8(nv + NV_EXTRA_FX, (2 << 5) | (fmt << 2));
        cam.set_rtc_date(2026, 4, 20);
        cam.set_tilt(-5, 66);
        for setter in ["iq_set_luma_nr", "iq_set_auto_horizon"] {
            cam.cpu_mut().call(build.sym(setter) | 1, &[1], &[], STACK.1, 10_000).expect("set IQ");
        }
        cam.try_shoot().expect("run dual-CPU capture");
        let mut cmd = [0; CMD20_LEN];
        cam.cpu().read_bytes(CMD, &mut cmd);
        let got = validate_cmd20_wire(&cmd).expect("validate simulated M6M producer");
        assert_eq!((got.vignette, got.luma_nr, got.roll_q, got.quartz_fmt), (2, 1, -27, fmt));
        assert_eq!(&cmd[0x31..], &[0x04, 0, 0x25, 0]);
        let frame = cam.last_capture().expect("capture frame");
        assert!(frame.m5_insns > 0);
        frame.rgba
    };
    let stamped = run_sim(4);
    let plain = run_sim(0);
    assert_ne!(stamped, plain, "{} quartz date stamp must visibly alter capture", build.img.model.name());
}

fn round_trip(model: CameraModel) {
    let Some(m) = common::built_model(model) else {
        return;
    };
    assert_eq!(m.build.img.model, model);
    let mut producer = Producer::new(&m.build);
    let mut consumer = Consumer::new(&m.firm);
    let rolls = [-31, -30, -1, 0, 1, 30, 31];
    sweep(&mut producer, &mut consumer, &rolls);
    sweep_dr_plus(&mut producer, &mut consumer);
    check_film_and_sim_capture(&m.build, &m.firm, &mut producer, &mut consumer);
}

#[test]
fn dp1m_cmd20_round_trip() {
    round_trip(CameraModel::Dp1m);
}

#[test]
fn dp2m_cmd20_round_trip() {
    round_trip(CameraModel::Dp2m);
}

#[test]
fn dp3m_cmd20_round_trip() {
    round_trip(CameraModel::Dp3m);
}
