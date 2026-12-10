//! dual-CPU Sigma DP1/DP2/DP3 Merrill firmware simulator (`arm9` M6M + `fr80` M5Slave)
//!
//! The host drives selected `C77/C78/C79FRM.bin` (ARM9) and `Firm.bin` (FR80) routines
//! and supplies virtual peripherals, capture fixtures and playback buffers.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use crate::arm9::{Cpu, SDRAM_BASE};
use crate::image::{CameraModel, IPL_LEN, S2_LEN, S3_LEN};
use crate::stock::{ARGB_FB, NV_LEN, OSD, PB_VBUF_DEFAULT_VA, PB_VBUFS, RELEASE_PORT, StockMap};
mod hooks;
mod isp;
mod m5;

use hooks::{clear_yuv420_buf, install_m6m_hooks};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use hooks::{ImRecFns, REC_E_BUSY};
pub(crate) use hooks::{im_rec_fns, install_im_rec};
use isp::{invert_monotonic_lut, default_scene_srgb, mean_scene_luma, sv_to_iso_speed, sensor_noise_rgb, hue_sector_12, apply_contrast_u8, apply_luma_sharpness, read_cstr, stock_cm_name, wb_q7_matrix, tv_idx_rational, av_idx_rational, ycbcr_to_rgb};
use m5::{M5_DELTA, M5_FLASH_LIMIT, M5_STD_LUT_VA};

pub const LCD_W: usize = 640;
pub const LCD_H: usize = 480;
pub const LV_H: usize = 424;

pub(crate) const PKG_C78_LEN: usize = IPL_LEN + S3_LEN;

// LCD planes in M6M SDRAM
pub(crate) const OSD_OFF: usize = (OSD - SDRAM_BASE) as usize;
pub(crate) const ARGB_OFF: usize = (ARGB_FB - SDRAM_BASE) as usize;
pub(crate) const LV_Y_VA: u32 = 0xA2A0_0000;
pub(crate) const LV_CB_VA: u32 = LV_Y_VA + 0x4_B000;
pub(crate) const LV_CR_VA: u32 = LV_CB_VA + 0x1_2C00;
pub(crate) const LV_Y_OFF: usize = (LV_Y_VA - SDRAM_BASE) as usize;
pub(crate) const LV_CB_OFF: usize = (LV_CB_VA - SDRAM_BASE) as usize;
pub(crate) const LV_CR_OFF: usize = (LV_CR_VA - SDRAM_BASE) as usize;
pub(crate) const PB_PLANE_Y_LEN: usize = LCD_W * LCD_H;
pub(crate) const PB_PLANE_C_LEN: usize = (LCD_W / 2) * (LCD_H / 2);
pub(crate) const CALL_SP: u32 = 0xA200_1000;
pub(crate) const SCRATCH_VA: u32 = 0xA2B0_0000;
// start above DP3M stock .bss end (0xA0A22020) and stay below payload .bss (0xA1C00000)
const HEAP_LO: std::ops::Range<u32> = 0xA0A3_0000..0xA1C0_0000;
const HEAP_HI: std::ops::Range<u32> = 0xA300_0000..0xA7F0_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Key {
    Ok = 0x01,
    Up = 0x02,
    Down = 0x03,
    Left = 0x04,
    Right = 0x05,
    Menu = 0x06,
    Disp = 0x07,
    Ael = 0x08,
    Qs = 0x09,
    Mode = 0x0A,
    Play = 0x0C,
    DialLeft = 0x20,
    DialRight = 0x40,
    Shutter = 0xFE,
}

impl Key {
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0x01 => Self::Ok,
            0x02 => Self::Up,
            0x03 => Self::Down,
            0x04 => Self::Left,
            0x05 => Self::Right,
            0x06 => Self::Menu,
            0x07 => Self::Disp,
            0x08 => Self::Ael,
            0x09 => Self::Qs,
            0x0A => Self::Mode,
            0x0C => Self::Play,
            0x20 => Self::DialLeft,
            0x40 => Self::DialRight,
            0xFE => Self::Shutter,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct CaptureFrame {
    pub cm: u8,
    pub decoded_cm: u8,
    pub packed_cm: u8,
    pub p1d: u8,
    pub width: u16,
    pub height: u16,
    pub tag3d: String,
    pub tag59: String,
    pub iso: u16,
    pub tv_num: u32,
    pub tv_den: u32,
    pub av_num: u32,
    pub av_den: u32,
    pub ev_steps: i32,
    pub expo_prog: u8,
    pub wb: u8,
    pub cs: u8,
    pub sharp: u8,
    pub contrast: u8,
    pub sat: u8,
    pub m5_insns: u64,
    pub rgba: Vec<u8>, // 640 * 424 * 4 RGBA8888
}

pub(crate) struct HeapBlock {
    pub(crate) va: u32,
    pub(crate) cap: u32,
}

pub(crate) struct OpenSdFile {
    pub(crate) data: Rc<[u8]>,
    pub(crate) pos: usize,
    /// `mdf_create` handle: (key, bytes written), stored into `sd_files` by `mdf_close`
    pub(crate) wr: Option<(String, Vec<u8>)>,
}

/// `mdf_opendir` handle: (name, is_dir) entries snapshotted at open, next index
pub(crate) type SdDir = (Vec<(String, bool)>, usize);

/// FAT 8.3 alias reported in `mdf_readdir` (+0x200) & accepted in `mdf_open`
pub(crate) fn sd_alias83(name: &str) -> String {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let short = |s: &str, n: usize| s.len() <= n && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if short(stem, 8) && short(ext, 3) && !stem.is_empty() {
        return name.to_owned();
    }
    let clean = |s: &str, n: usize| -> String {
        s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).take(n).collect()
    };
    let ext = clean(ext, 3);
    format!("{}~1{}{ext}", clean(stem, 6), if ext.is_empty() { "" } else { "." })
}

pub(crate) type SleepHook = Box<dyn FnMut(&mut Cpu, &mut HwState, usize)>;

pub(crate) fn normalize_sd_name(path: &str) -> String {
    let mut s = path.trim();
    if let Some((_, rest)) = s.split_once(':') {
        s = rest;
    }
    s = s.trim_start_matches(['\\', '/']);
    s.replace('/', "\\").to_ascii_uppercase()
}

pub(crate) struct HwState {
    pub(crate) events: VecDeque<(u32, u32)>,
    pub(crate) mbx_packets: VecDeque<u32>,
    pub(crate) nor: [u8; 0x800],
    pub(crate) heap_bump: u32,
    pub(crate) free_list: Vec<HeapBlock>,
    pub(crate) alloc_caps: Vec<(u32, u32, bool)>,
    pub(crate) b2y_mat: [i32; 9],
    pub(crate) b2y_mcas_en: bool,
    pub(crate) b2y_mcas: [[i32; 9]; 12],
    pub(crate) b2y_gamma: [u8; 1024],
    pub(crate) b2y_mono_en: bool,
    pub(crate) b2y_mono_cb: i8,
    pub(crate) b2y_mono_cr: i8,
    pub(crate) b2y_chroma_gain: u8,
    pub(crate) accel_x: i8,
    pub(crate) accel_y: i8,
    pub(crate) lv_active: bool,
    pub(crate) scene_ev100_q16: i32,
    pub(crate) captures: Vec<CaptureFrame>,
    pub(crate) dcf_cur: usize,
    pub(crate) pb_open_idx: Option<usize>,
    pub(crate) pb_vbuf_va: u32,
    pub(crate) sim_tid: u16,
    pub(crate) sim_ms: u64,
    pub(crate) sleep_calls: usize,
    pub(crate) sleep_hook: Option<SleepHook>,
    pub(crate) sd_files: Vec<(String, Rc<[u8]>)>,
    pub(crate) sd_fds: [Option<OpenSdFile>; 16],
    pub(crate) sd_dirs: [Option<SdDir>; 4],
    pub(crate) rtc_date: (u16, u8, u8),
    pub(crate) b2y_mcas_calls: usize,
    pub(crate) early_boot_mcas_calls: usize,
}

impl HwState {
    fn new(b2y_gamma: &[u8; 1024]) -> Self {
        Self {
            events: VecDeque::with_capacity(16),
            mbx_packets: VecDeque::new(),
            nor: [0u8; 0x800],
            heap_bump: HEAP_LO.start,
            free_list: Vec::new(),
            alloc_caps: Vec::new(),
            b2y_mat: [128, 0, 0, 0, 128, 0, 0, 0, 128],
            b2y_mcas_en: false,
            b2y_mcas: [[1024, 0, 0, 0, 1024, 0, 0, 0, 1024]; 12],
            b2y_gamma: *b2y_gamma,
            b2y_mono_en: false,
            b2y_mono_cb: 0,
            b2y_mono_cr: 0,
            b2y_chroma_gain: 200,
            accel_x: 0,
            accel_y: 64,
            lv_active: true,
            scene_ev100_q16: 9 * 65536,
            captures: Vec::new(),
            dcf_cur: 0,
            pb_open_idx: None,
            pb_vbuf_va: PB_VBUF_DEFAULT_VA,
            sim_tid: 0,
            sim_ms: 1_000,
            sleep_calls: 0,
            sleep_hook: None,
            sd_files: Vec::new(),
            sd_fds: std::array::from_fn(|_| None),
            sd_dirs: std::array::from_fn(|_| None),
            rtc_date: (2026, 4, 17),
            b2y_mcas_calls: 0,
            early_boot_mcas_calls: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ExposureParams {
    pub(crate) gain_q8: i32, // 256 == 1.0x linear sensor light
    pub(crate) noise_amp: i32,
    pub(crate) av_idx: u16,
    pub(crate) tv_idx: u16,
    pub(crate) iso_speed: u16,
    pub(crate) ev_steps: i32,
    pub(crate) expo_prog: u8,
}

pub struct Camera {
    pub(crate) model: CameraModel,
    pub(crate) cpu: Cpu,
    pub(crate) hw: Rc<RefCell<HwState>>,
    pub(crate) m5_flash: Vec<u8>,
    pub(crate) sd_luts: [Option<Rc<[u8]>>; 8],
    pub(crate) lv_inv_lut: [u16; 256],
    pub(crate) m5_inv_lut: [u16; 256],
    pub(crate) scene_srgb: Vec<[u8; 3]>, // 640 * 424
    pub(crate) ref_scene_luma: f32,
    pub(crate) scene_bv_ev: f32,
    pub(crate) last_screen_id: u32,
    pub(crate) pb_menu_parent: bool,
    pub(crate) lcd_rgba: Vec<u8>, // 640 * 480 * 4
    pub(crate) lcd_dirty: bool,
    pub(crate) luma_src: Vec<u8>,
    last_shoot_err: Option<String>,
}

impl Camera {
    pub fn model(&self) -> CameraModel {
        self.model
    }

    pub fn stock(&self) -> &'static StockMap {
        self.model.stock()
    }

    pub fn from_package(pkg: &[u8]) -> Result<Self, &'static str> {
        let model = CameraModel::from_pkg_bytes(pkg)
            .ok_or("not a valid DP1/DP2/DP3 Merrill firmware package")?;
        if pkg.len() < model.s3_off() + PKG_C78_LEN {
            return Err("firmware package truncated");
        }
        let firm = &pkg[model.s2_off()..model.s2_off() + S2_LEN];
        let c78 = &pkg[model.s3_off()..model.s3_off() + PKG_C78_LEN];
        Self::new(c78, firm)
    }

    pub fn nor_bytes(&self) -> [u8; 0x800] {
        self.hw.borrow().nor
    }

    pub fn set_rtc_date(&mut self, year: u16, month: u8, day: u8) {
        self.hw.borrow_mut().rtc_date = (year, month, day);
    }

    pub fn early_boot_mcas_calls(&self) -> usize {
        self.hw.borrow().early_boot_mcas_calls
    }

    pub fn b2y_mcas_calls(&self) -> usize {
        self.hw.borrow().b2y_mcas_calls
    }

    /// Cold-boots from a package with optional persisted NOR snapshot, dirty payload `.bss` (`0xA5`),
    /// and an optional early `lv_config` (`lv_gamma_hook`) call before `ui_init` (`labels_boot`)
    pub fn from_package_cold_boot(
        pkg: &[u8],
        nor: Option<&[u8; 0x800]>,
        dirty_bss: bool,
        early_lv_gamma: bool,
    ) -> Result<Self, &'static str> {
        Self::from_package_cold_boot_fill(pkg, nor, dirty_bss.then_some(0xA5), early_lv_gamma)
    }

    /// cold-boots from a package with an arbitrary dirty `.bss` fill byte (`0x00..=0xFF`)
    pub fn from_package_cold_boot_fill(
        pkg: &[u8],
        nor: Option<&[u8; 0x800]>,
        dirty_bss_fill: Option<u8>,
        early_lv_gamma: bool,
    ) -> Result<Self, &'static str> {
        Self::from_package_cold_boot_custom(pkg, nor, dirty_bss_fill, &[], early_lv_gamma)
    }

    /// Cold-boots with dirty `.bss` plus explicit SDRAM `(va, u32)` pre-boot patches
    /// (e.g. retained `cache.magic` / `gamma.boot_magic` / `gamma.mcas_magic` across a warm power cycle)
    pub fn from_package_cold_boot_custom(
        pkg: &[u8],
        nor: Option<&[u8; 0x800]>,
        dirty_bss_fill: Option<u8>,
        bss_words: &[(u32, u32)],
        early_lv_gamma: bool,
    ) -> Result<Self, &'static str> {
        let model = CameraModel::from_pkg_bytes(pkg)
            .ok_or("not a valid DP1/DP2/DP3 Merrill firmware package")?;
        if pkg.len() < model.s3_off() + PKG_C78_LEN {
            return Err("firmware package truncated");
        }
        let firm = &pkg[model.s2_off()..model.s2_off() + S2_LEN];
        let c78 = &pkg[model.s3_off()..model.s3_off() + PKG_C78_LEN];
        Self::new_with_boot(c78, firm, nor, dirty_bss_fill, bss_words, early_lv_gamma)
    }

    /// Lightweight header validation before dropping an existing `Camera` (e.g. WASM 128 MiB SDRAM reuse)
    pub fn validate_split(c78: &[u8], firm: &[u8]) -> Result<CameraModel, &'static str> {
        if c78.len() < IPL_LEN + S3_LEN {
            return Err("M6M firmware image truncated");
        }
        if firm.len() < M5_FLASH_LIMIT || !firm.starts_with(b"SIGMA.CODSLRSD15") {
            return Err("Firm.bin truncated or invalid M5 header");
        }
        CameraModel::from_c78_bytes(c78).ok_or("unrecognized DP1/DP2/DP3 Merrill M6M image")
    }

    pub fn validate_package(pkg: &[u8]) -> Result<CameraModel, &'static str> {
        let model = CameraModel::from_pkg_bytes(pkg)
            .ok_or("not a valid DP1/DP2/DP3 Merrill firmware package")?;
        if pkg.len() < model.s3_off() + PKG_C78_LEN {
            return Err("firmware package truncated");
        }
        let firm = &pkg[model.s2_off()..model.s2_off() + S2_LEN];
        let c78 = &pkg[model.s3_off()..model.s3_off() + PKG_C78_LEN];
        Self::validate_split(c78, firm)
    }

    pub fn new(c78: &[u8], firm: &[u8]) -> Result<Self, &'static str> {
        Self::new_with_boot(c78, firm, None, None, &[], false)
    }

    fn new_with_boot(
        c78: &[u8],
        firm: &[u8],
        nor: Option<&[u8; 0x800]>,
        dirty_bss_fill: Option<u8>,
        bss_words: &[(u32, u32)],
        early_lv_gamma: bool,
    ) -> Result<Self, &'static str> {
        let model = Self::validate_split(c78, firm)?;
        let s = model.stock();
        let s3 = &c78[IPL_LEN..IPL_LEN + S3_LEN];

        let lv_lut_off = s.lv_lut1024_off;
        let lv_inv_lut = invert_monotonic_lut(&s3[lv_lut_off..lv_lut_off + 1024], 1023);
        let m5_std_off = (M5_STD_LUT_VA - M5_DELTA) as usize;
        let m5_inv_lut = invert_monotonic_lut(&firm[m5_std_off..m5_std_off + 4096], 4095);

        let mut b2y_gamma = [0u8; 1024];
        b2y_gamma.copy_from_slice(&s3[lv_lut_off..lv_lut_off + 1024]);

        let hw = Rc::new(RefCell::new(HwState::new(&b2y_gamma)));
        if let Some(saved_nor) = nor {
            hw.borrow_mut().nor.copy_from_slice(saved_nor);
        }

        let mut cpu = Cpu::new();
        cpu.sdram_mut()[..S3_LEN].copy_from_slice(s3);
        let bss_start = (model.bss() - SDRAM_BASE) as usize;
        let bss_end = (model.bss_end() - SDRAM_BASE) as usize;
        cpu.sdram_mut()[bss_start..bss_end].fill(0);
        if let Some(fill) = dirty_bss_fill {
            // pre-boot SDRAM poison before dp2m_itcm_boot zeroes payload .bss
            let p_start = (0xA1C0_0000u32 - SDRAM_BASE) as usize;
            let p_end = (0xA1E0_0000u32 - SDRAM_BASE) as usize;
            cpu.sdram_mut()[p_start..p_end].fill(fill);
        }
        for &(va, val) in bss_words {
            cpu.w32(va, val);
        }
        crate::stock::boot_itcm(&mut cpu, s3, s, CALL_SP);
        cpu.w32(s.font_scale, 1);
        cpu.w32(s.font_scale + 4, 1);

        for &vbuf_va in &PB_VBUFS {
            clear_yuv420_buf(cpu.sdram_mut(), vbuf_va);
        }

        install_m6m_hooks(&mut cpu, &hw, model);

        let nv_def_off = (s.nv_defaults - SDRAM_BASE) as usize;
        cpu.write_bytes(s.nv_block, &s3[nv_def_off..nv_def_off + NV_LEN]);

        let scene_srgb = default_scene_srgb();
        let ref_scene_luma = mean_scene_luma(&scene_srgb);

        let mut cam = Self {
            model,
            cpu,
            hw,
            m5_flash: firm[..M5_FLASH_LIMIT].to_vec(),
            sd_luts: Default::default(),
            lv_inv_lut,
            m5_inv_lut,
            scene_srgb,
            ref_scene_luma,
            scene_bv_ev: 9.0,
            last_screen_id: 0x15,
            pb_menu_parent: false,
            lcd_rgba: vec![0u8; LCD_W * LCD_H * 4],
            lcd_dirty: true,
            luma_src: Vec::new(),
            last_shoot_err: None,
        };

        cam.boot_m6m(nor.is_some(), early_lv_gamma);
        Ok(cam)
    }

    fn boot_m6m(&mut self, use_saved_nor: bool, early_lv_gamma: bool) {
        let s = self.model.stock();
        if !use_saved_nor {
            // default NV_DISP_LV = 4 (status bar + icons + grid, without unpopulated HW luma histogram)
            self.cpu.w8(s.nv_display_mode, 4);
            self.call_thumb(s.nv_flush, &[]);
        }
        self.call_thumb(s.nv_load, &[s.nv_block]);
        if early_lv_gamma {
            // faithful DP2M shooting-mode cold-boot order (0xA01658AC):
            // 1. early PREPRO lv_config runs with persisted NV_CM BEFORE WaitLVStabization & labels_boot
            let (exp, _) = self.sync_ae_and_solve();
            let boot_cm = self.call_thumb(s.get_cm, &[]);
            self.call_thumb(s.lv_config, &[2, boot_cm, exp.iso_speed as u32]);
            // 2. ui_init_a + early SCREEN_LV draw (osd_cm -> osd_icon + widget_icon) run BEFORE labels_boot
            self.call_thumb(s.ui_init_a, &[]);
            {
                let mut st = self.hw.borrow_mut();
                st.events.push_back((1, 0x15)); // open SCREEN_LV before labels_boot
                st.events.push_back((4, 0));    // LV enter
                st.events.push_back((4, 3));    // LV periodic widget refresh
            }
            self.drain_events();
            let early_mcas = self.hw.borrow().b2y_mcas_calls;
            self.hw.borrow_mut().early_boot_mcas_calls = early_mcas;
        } else {
            self.call_thumb(s.ui_init_a, &[]);
        }
        // WaitLVStabization complete: 0xA01689BE calls labels_boot() on patched FW (or stock_disp_init on stock FW)
        let hw1 = self.cpu.r16_be(s.labels_boot_site);
        let hw2 = self.cpu.r16_be(s.labels_boot_site + 2);
        if (hw1 & 0xF800) == 0xF000 && (hw2 & 0xF800) == 0xF800 {
            let off = ((((hw1 as u32 & 0x7FF) << 12) | ((hw2 as u32 & 0x7FF) << 1)) as i32) << 9 >> 9;
            let target = s.labels_boot_site.wrapping_add(4).wrapping_add(off as u32);
            self.call_thumb(target, &[]);
        }
        self.call_thumb(s.ui_init_b, &[]);
        // enable Live View AE metering path, mark flash detached (1), and mark SD card ready
        self.call_thumb(s.ae_enable_lv_meter, &[1, 1]);
        self.cpu.w8(s.flash_state, 1);
        self.call_thumb(s.set_card_ready, &[2]);
        // Shutter release lines (bits 3 and 2) read 1 while the switches are open
        self.cpu.w32(RELEASE_PORT, 0x0000_000C);

        self.refresh_lv_isp_and_ycap();
        {
            let mut st = self.hw.borrow_mut();
            st.events.push_back((1, 0x15)); // open SCREEN_LV
            st.events.push_back((4, 0));    // LV enter
            st.events.push_back((4, 3));    // LV periodic widget refresh
        }
        self.drain_events();
        self.lcd_dirty = true;
    }

    fn call_thumb(&mut self, va: u32, args: &[u32]) -> u32 {
        self.cpu.call(va | 1, args, &[], CALL_SP, 25_000_000)
            .map_or(0, |(r0, _)| r0)
    }

    fn drain_events(&mut self) -> u64 {
        let s = self.model.stock();
        let mut total = 0u64;
        let mut guard = 0usize;
        while guard < 64 {
            let ev = self.hw.borrow_mut().events.pop_front();
            let Some((ty, val)) = ev else { break };
            guard += 1;
            if let Ok((_, n)) = self.cpu.call(s.ui_dispatch | 1, &[ty, val], &[], CALL_SP, 250_000_000) {
                total += n;
            }
        }
        let scr = self.call_thumb(s.ui_screen_id, &[]);
        if scr == 0x19 {
            self.pb_menu_parent = true;
        } else if scr != 0x1B {
            self.pb_menu_parent = false;
        }
        self.last_screen_id = scr;
        self.hw.borrow_mut().lv_active = scr != 0x19 && !(scr == 0x1B && self.pb_menu_parent);
        total
    }

    // supply scene EV through the sensor hook and invoke the AE solver
    fn sync_ae_and_solve(&mut self) -> (ExposureParams, u64) {
        let s = self.model.stock();
        let mut insns = 0u64;
        let scene_ev100_q16 = (self.scene_bv_ev * 65536.0).round() as i32;
        self.hw.borrow_mut().scene_ev100_q16 = scene_ev100_q16;

        // map UI expo_mode -> active AE program (1=M, 2=P, 3=A, 4=S) and AE_STATE[0] (1=M, 2=A, 3=S, 4=P)
        let ui_mode = self.cpu.r8(s.nv_expo);
        let prog = match ui_mode {
            0 => 1u8, // M
            1 => 4u8, // S
            2 => 3u8, // A
            3 => 2u8, // P
            _ => self.cpu.r8(s.nv_cur).clamp(1, 4),
        };
        self.cpu.w8(s.nv_cur, prog);
        let ae_mode = match prog {
            1 => 1u32, // M
            2 => 4u32, // P
            3 => 2u32, // A (user Av, solve Tv)
            _ => 3u32, // S (user Tv, solve Av)
        };

        let iso_ext = self.cpu.r8(s.nv_iso_step) as u32;
        let min_iso_ui = self.call_thumb(s.get_auto_iso_min_ui, &[]);
        let max_iso_ui = self.call_thumb(s.get_auto_iso_max_ui, &[]);
        let min_iso_ae = self.call_thumb(s.ae_map_iso_idx, &[min_iso_ui]);
        let max_iso_ae = self.call_thumb(s.ae_map_iso_idx, &[max_iso_ui]);
        let iso_idx = self.call_thumb(s.get_iso_idx, &[]);
        let ev_idx = self.call_thumb(s.get_ev_idx, &[]);
        for (fn_va, arg) in [
            (s.ae_set_mode, Some(ae_mode)),
            (s.ae_set_iso_step, Some(iso_ext)),
            (s.ae_set_auto_iso_min, Some(min_iso_ae)),
            (s.ae_set_auto_iso_max, Some(max_iso_ae)),
            (s.ae_sync_iso, Some(iso_idx)),
            (s.ae_sync_av, None),
            (s.ae_sync_tv, None),
            (s.ae_sync_ev, Some(ev_idx)),
            (s.ae_solve_ui, None),
        ] {
            if let Ok((_, n)) = self.cpu.call(fn_va | 1, arg.as_slice(), &[], CALL_SP, 1_000_000) {
                insns += n;
            }
        }

        let av_idx = self.cpu.r16_be(s.ae_out_av_idx).min(15);
        let tv_idx = self.cpu.r16_be(s.ae_out_tv_idx).min(48);
        let sv_q16 = self.cpu.r32_be(s.ae_state + 0x10) as i32;
        let av_q16 = self.call_thumb(s.ae_av_to_q16, &[av_idx as u32]) as i32;
        let tv_q16 = self.call_thumb(s.ae_tv_to_q16, &[tv_idx as u32]) as i32;

        // M6M 0xA000D6B6 uncompensated APEX law: EV_scene = (scene_ev100_q16 - 5.0_Q16) + SV_Q16
        let uncomp_ev_q16 = (scene_ev100_q16 - 0x0005_0000).saturating_add(sv_q16);
        let actual_ev_q16 = av_q16.saturating_add(tv_q16);
        let delta_ev = ((uncomp_ev_q16 - actual_ev_q16) as f32 / 65536.0).clamp(-6.0, 6.0);
        let gain_q8 = if delta_ev.abs() < 0.06 {
            256
        } else {
            (256.0 * delta_ev.exp2()).round().clamp(4.0, 16384.0) as i32
        };
        let sv = (sv_q16 as f32) / 65536.0;
        let iso_speed = sv_to_iso_speed(sv);
        let noise_amp = if sv > 6.4 {
            (((sv - 6.0) * 0.65).exp2() * 5.0).round().clamp(0.0, 96.0) as i32
        } else {
            0
        };

        let params = ExposureParams {
            gain_q8,
            noise_amp,
            av_idx,
            tv_idx,
            iso_speed,
            ev_steps: match ev_idx {
                0..=24 => ev_idx as i32 - 9,
                25..=30 => ev_idx as i32 - 40,
                _ => 0,
            },
            expo_prog: prog,
        };
        (params, insns)
    }

    pub fn press(&mut self, key: Key) -> u64 {
        let prev_scr = self.screen_id();
        if key == Key::Shutter && prev_scr != 0x21 {
            if prev_scr == 0x19 || (prev_scr == 0x1B && self.pb_menu_parent) {
                let mut insns = 0u64;
                if prev_scr == 0x1B {
                    insns += self.press(Key::Menu);
                }
                insns += self.press(Key::Play);
                return insns;
            }
            return self.shoot();
        }

        if key == Key::Play && prev_scr == 0x15 && self.hw.borrow().captures.is_empty() {
            let vbuf = self.hw.borrow().pb_vbuf_va;
            clear_yuv420_buf(self.cpu.sdram_mut(), vbuf);
        }

        self.hw.borrow_mut().events.push_back((5, key as u32));
        let mut insns = self.drain_events();
        let new_scr = self.last_screen_id;
        self.lcd_dirty = true;
        if new_scr == 0x15 {
            insns += self.refresh_lv_isp_and_ycap();
            {
                let mut st = self.hw.borrow_mut();
                if prev_scr != 0x15 {
                    st.events.push_back((4, 0));
                }
                st.events.push_back((4, 3));
            }
            insns += self.drain_events();
        } else if matches!(new_scr, 0x16 | 0x17 | 0x1A | 0x43) {
            insns += self.refresh_lv_isp_and_ycap();
        }
        insns
    }

    /// Manually advances animated HUD overlays or active applet screens for tests.
    /// Hardware does not autonomously post `(4,3)`; this call is the explicit test driver.
    pub fn tick(&mut self) -> bool {
        if self.last_screen_id == 0x21 {
            self.hw.borrow_mut().events.push_back((4, 3));
            self.drain_events();
            self.lcd_dirty = true;
            return true;
        }
        if self.last_screen_id != 0x15 {
            return false;
        }
        if self.meter_mode() == 1 {
            // advance by 4 frames so grid_widget_get's (fcnt >> 2) dirty key triggers redraw
            for _ in 0..4 {
                self.step_lv_ycap();
            }
            self.hw.borrow_mut().events.push_back((4, 3));
            self.drain_events();
            self.lcd_dirty = true;
            return true;
        }
        false
    }

    /// persists the current in-RAM NVRAM block to virtual NOR flash (same as stock `nv_flush`)
    pub fn flush_nvram(&mut self) {
        self.call_thumb(self.model.stock().nv_flush, &[]);
    }

    /// Advances virtual wall-clock time by `ms` milliseconds, runs the periodic main-loop
    /// `sw28_guard` hook (which polls QS idle auto-restore), and drains any posted UI events
    pub fn advance_ms(&mut self, ms: u64) -> u64 {
        {
            let mut st = self.hw.borrow_mut();
            st.sim_ms = st.sim_ms.wrapping_add(ms);
        }
        let site = self.model.stock().sw28_guard_site;
        let hi = self.cpu.r16_be(site);
        let lo = self.cpu.r16_be(site + 2);
        let mut insns = 0u64;
        if (hi & 0xF800) == 0xF000 && (lo & 0xF800) == 0xF800 {
            let off = ((((hi & 0x7FF) as i32) << 21) >> 9) | (((lo & 0x7FF) as i32) << 1);
            let target = site.wrapping_add(4).wrapping_add(off as u32);
            if let Ok((_, n)) = self.cpu.call(target | 1, &[], &[], CALL_SP, 5_000_000) {
                insns += n;
            }
        }
        insns += self.drain_events();
        self.lcd_dirty = true;
        insns
    }

    pub fn set_tilt(&mut self, ax: i8, ay: i8) {
        {
            let mut st = self.hw.borrow_mut();
            if st.accel_x == ax && st.accel_y == ay {
                return;
            }
            st.accel_x = ax;
            st.accel_y = ay;
        }
        if self.last_screen_id == 0x15 {
            {
                let mut st = self.hw.borrow_mut();
                st.sim_ms = st.sim_ms.wrapping_add(64);
                st.events.push_back((4, 3));
            }
            self.drain_events();
            self.lcd_dirty = true;
        }
    }

    pub fn write_u8(&mut self, va: u32, val: u8) {
        self.cpu.w8(va, val);
        if matches!(self.last_screen_id, 0x15..=0x17 | 0x1A | 0x43) {
            self.refresh_lv_pipeline();
        } else {
            self.lcd_dirty = true;
        }
    }

    pub fn set_scene_rgba(&mut self, rgba: &[u8], w: usize, h: usize) {
        let Some(min_len) = w.checked_mul(h).and_then(|px| px.checked_mul(4)) else {
            return;
        };
        if w == 0 || h == 0 || rgba.len() < min_len {
            return;
        }
        if w == LCD_W && h == LV_H {
            for (dst, &[r, g, b, _]) in self.scene_srgb.iter_mut().zip(rgba[..min_len].as_chunks::<4>().0) {
                *dst = [r, g, b];
            }
        } else {
            let dst_aspect = (LCD_W as f32) / (LV_H as f32);
            let src_aspect = (w as f32) / (h as f32);
            let (crop_w, crop_h, x0, y0) = if src_aspect > dst_aspect {
                let cw = (h as f32) * dst_aspect;
                (cw, h as f32, ((w as f32) - cw) * 0.5, 0.0)
            } else {
                let ch = (w as f32) / dst_aspect;
                (w as f32, ch, 0.0, ((h as f32) - ch) * 0.5)
            };

            for dy in 0..LV_H {
                let sy = y0 + ((dy as f32) + 0.5) * (crop_h / (LV_H as f32)) - 0.5;
                let iy = (sy.floor() as isize).clamp(0, (h - 1) as isize) as usize;
                let iy1 = (iy + 1).min(h - 1);
                let fy = ((sy - sy.floor()) * 256.0) as u32;
                for dx in 0..LCD_W {
                    let sx = x0 + ((dx as f32) + 0.5) * (crop_w / (LCD_W as f32)) - 0.5;
                    let ix = (sx.floor() as isize).clamp(0, (w - 1) as isize) as usize;
                    let ix1 = (ix + 1).min(w - 1);
                    let fx = ((sx - sx.floor()) * 256.0) as u32;

                    let p00 = (iy * w + ix) * 4;
                    let p10 = (iy * w + ix1) * 4;
                    let p01 = (iy1 * w + ix) * 4;
                    let p11 = (iy1 * w + ix1) * 4;

                    let mut rgb = [0u8; 3];
                    for c in 0..3 {
                        let top = (rgba[p00 + c] as u32) * (256 - fx) + (rgba[p10 + c] as u32) * fx;
                        let bot = (rgba[p01 + c] as u32) * (256 - fx) + (rgba[p11 + c] as u32) * fx;
                        rgb[c] = ((top * (256 - fy) + bot * fy + 32768) >> 16) as u8;
                    }
                    self.scene_srgb[dy * LCD_W + dx] = rgb;
                }
            }
        }
        let luma = mean_scene_luma(&self.scene_srgb);
        self.scene_bv_ev = (9.0 + (luma / self.ref_scene_luma.max(1.0)).max(1.0 / 64.0).log2()).clamp(-2.0, 15.0);
        self.lcd_dirty = true;
        self.refresh_lv_pipeline();
    }

    pub fn set_color_mode(&mut self, cm: u32) {
        self.call_thumb(self.model.stock().set_cm, &[cm]);
        self.refresh_lv_pipeline();
    }

    pub fn set_grid_mode(&mut self, grid: u32) {
        self.call_thumb(self.model.stock().set_grid, &[grid]);
        self.refresh_lv_pipeline();
    }

    fn call_menu_set(&mut self, menu_id: u32, val: u32) {
        let tbl = self.call_thumb(self.model.stock().get_menu_table, &[menu_id]);
        if tbl != 0 {
            let set_fn = self.cpu.r32(tbl + 24) & !1;
            if set_fn != 0 {
                self.call_thumb(set_fn, &[val]);
            }
        }
        self.refresh_lv_pipeline();
    }

    pub fn set_aspect_mode(&mut self, aspect: u32) {
        self.call_menu_set(crate::stock::MENU_ASPECT, aspect);
    }

    pub fn set_level_mode(&mut self, on: u32) {
        self.call_menu_set(crate::stock::MENU_LEVEL, on);
    }

    pub fn set_peaking_mode(&mut self, level: u32) {
        self.call_menu_set(crate::stock::MENU_PEAKSENS, level);
    }

    pub fn set_meter_mode(&mut self, meter: u32) {
        self.call_menu_set(crate::stock::MENU_EXPOSURE_HUD, meter);
    }

    pub fn aspect_mode(&mut self) -> u32 {
        let tbl = self.call_thumb(self.model.stock().get_menu_table, &[crate::stock::MENU_ASPECT]);
        if tbl == 0 {
            return 0;
        }
        let get_fn = self.cpu.r32(tbl + 20) & !1;
        if get_fn == 0 { 0 } else { self.call_thumb(get_fn, &[]) }
    }

    pub fn meter_mode(&mut self) -> u32 {
        let tbl = self.call_thumb(self.model.stock().get_menu_table, &[crate::stock::MENU_EXPOSURE_HUD]);
        if tbl == 0 {
            return 0;
        }
        let get_fn = self.cpu.r32(tbl + 20) & !1;
        if get_fn == 0 { 0 } else { self.call_thumb(get_fn, &[]) }
    }

    /// Mounts a 4160-byte `D2ML` binary into `D:\LUT{slot}.BIN` (`slot = 1..=8`), sets
    /// `NV_LUT_SLOT = slot`, enables the 3D LUT engine, and selects the `SD Custom LUT` film entry if present.
    pub fn set_sd_lut(&mut self, slot: usize, data: Vec<u8>) -> bool {
        if !(1..=8).contains(&slot) || data.len() < 0x1040 || &data[0..4] != b"D2ML" {
            return false;
        }
        let s = self.model.stock();
        self.sd_luts[slot - 1] = Some(Rc::from(data));
        self.cpu.w8(s.nv_lut_slot, slot as u8);
        self.cpu.w8(s.nv_engine, 1); // enable 3D LUT engine
        let cmd_va = SCRATCH_VA + 0x100;
        let meta_va = SCRATCH_VA + 0x200;
        for cand in 9u8..64 {
            self.cpu.w8(meta_va + 0x1D, 0);
            self.cpu.w8(meta_va + 0x1E, cand);
            self.cpu.w32(CALL_SP + 0x14, meta_va);
            self.cpu.r[4] = cmd_va;
            self.cpu.r[1] = 0x3F80_0000;
            self.cpu.r[13] = CALL_SP;
            self.cpu.branch_exchange(s.ipc_cmd20 | 1);
            if self.cpu.run(s.ipc_cmd20_end, 50_000).is_ok() {
                let p = self.cpu.r8(cmd_va + 5);
                if (191..=198).contains(&p) {
                    self.set_color_mode(cand as u32);
                    break;
                }
            }
        }
        true
    }

    fn refresh_lv_isp_and_ycap(&mut self) -> u64 {
        let s = self.model.stock();
        let (exp, mut insns) = self.sync_ae_and_solve();
        for dirty_fn in [s.lv_mark_sharp_dirty, s.lv_refresh_dirty, s.lv_mark_contrast_dirty] {
            if let Ok((_, n)) = self.cpu.call(dirty_fn | 1, &[], &[], CALL_SP, 100_000) {
                insns += n;
            }
        }
        if let Ok((_, n)) = self.cpu.call(s.lv_config | 1, &[2, 2, exp.iso_speed as u32], &[], CALL_SP, 2_000_000) {
            insns += n;
        }
        self.develop_lv_planes(exp);
        insns += self.step_lv_ycap();
        insns += self.step_lv_duotone();
        insns
    }

    fn refresh_lv_pipeline(&mut self) -> u64 {
        let mut insns = self.refresh_lv_isp_and_ycap();
        if self.last_screen_id == 0x15 {
            self.hw.borrow_mut().events.push_back((4, 3));
            insns += self.drain_events();
        }
        self.lcd_dirty = true;
        insns
    }

    fn develop_lv_planes(&mut self, exp: ExposureParams) {
        let st = self.hw.borrow();
        let mat = &st.b2y_mat;
        let mcas_en = st.b2y_mcas_en;
        let mcas = &st.b2y_mcas;
        let gamma = &st.b2y_gamma;
        let mono_en = st.b2y_mono_en;
        let mono_cb = st.b2y_mono_cb;
        let mono_cr = st.b2y_mono_cr;
        let chroma_gain = st.b2y_chroma_gain;
        let s = self.model.stock();
        let sharp = self.cpu.r8(s.nv_sharp).min(10) as i32;
        let contrast = self.cpu.r8(s.nv_contrast).min(10) as i32;
        let sat = self.cpu.r8(s.nv_sat).min(10) as i32;
        let contrast_q8 = 256 + (contrast - 5) * 26;
        let chroma_q8 = ((chroma_gain as i32) * (256 + (sat - 5) * 32) / 200).clamp(0, 640);

        let inv = &self.lv_inv_lut;
        let sdram = self.cpu.sdram_mut();
        for by in (0..LV_H).step_by(2) {
            let c_row = (by >> 1) * (LCD_W / 2);
            for pair in 0..(LCD_W / 2) {
                let mut rs = 0i32;
                let mut gs = 0i32;
                let mut bs = 0i32;
                for dy in 0..2 {
                    let y = by + dy;
                    let row_px = y * LCD_W;
                    let y_row = LV_Y_OFF + y * LCD_W;
                    for k in 0..2 {
                        let px_idx = row_px + pair * 2 + k;
                        let srgb = self.scene_srgb[px_idx];
                        let mut r_in = ((inv[srgb[0] as usize] as i32) * exp.gain_q8 + 128) >> 8;
                        let mut g_in = ((inv[srgb[1] as usize] as i32) * exp.gain_q8 + 128) >> 8;
                        let mut b_in = ((inv[srgb[2] as usize] as i32) * exp.gain_q8 + 128) >> 8;
                        if exp.noise_amp > 0 {
                            let [nr, ng, nb] = sensor_noise_rgb(px_idx as u32, exp.noise_amp);
                            r_in += nr >> 2;
                            g_in += ng >> 2;
                            b_in += nb >> 2;
                        }
                        r_in = r_in.clamp(0, 1023);
                        g_in = g_in.clamp(0, 1023);
                        b_in = b_in.clamp(0, 1023);

                        let mut r_m = ((mat[0] * r_in + mat[1] * g_in + mat[2] * b_in + 64) >> 7).clamp(0, 1023);
                        let mut g_m = ((mat[3] * r_in + mat[4] * g_in + mat[5] * b_in + 64) >> 7).clamp(0, 1023);
                        let mut b_m = ((mat[6] * r_in + mat[7] * g_in + mat[8] * b_in + 64) >> 7).clamp(0, 1023);
                        if mcas_en {
                            let m = &mcas[hue_sector_12(r_m, g_m, b_m)];
                            let rm = ((m[0] * r_m + m[1] * g_m + m[2] * b_m + 512) >> 10).clamp(0, 1023);
                            let gm = ((m[3] * r_m + m[4] * g_m + m[5] * b_m + 512) >> 10).clamp(0, 1023);
                            let bm = ((m[6] * r_m + m[7] * g_m + m[8] * b_m + 512) >> 10).clamp(0, 1023);
                            r_m = rm;
                            g_m = gm;
                            b_m = bm;
                        }

                        let mut r = gamma[r_m as usize] as i32;
                        let mut g = gamma[g_m as usize] as i32;
                        let mut b = gamma[b_m as usize] as i32;
                        if contrast_q8 != 256 {
                            r = apply_contrast_u8(r, contrast_q8);
                            g = apply_contrast_u8(g, contrast_q8);
                            b = apply_contrast_u8(b, contrast_q8);
                        }
                        let yv = (77 * r + 150 * g + 29 * b + 128) >> 8;
                        sdram[y_row + pair * 2 + k] = yv.clamp(0, 255) as u8;
                        rs += r;
                        gs += g;
                        bs += b;
                    }
                }
                let (cb, cr) = if mono_en {
                    (128 + mono_cb as i32, 128 + mono_cr as i32)
                } else {
                    let r_avg = (rs + 2) >> 2;
                    let g_avg = (gs + 2) >> 2;
                    let b_avg = (bs + 2) >> 2;
                    let mut cb_d = (-43 * r_avg - 85 * g_avg + 128 * b_avg + 128) >> 8;
                    let mut cr_d = (128 * r_avg - 107 * g_avg - 21 * b_avg + 128) >> 8;
                    if chroma_q8 != 256 {
                        cb_d = (cb_d * chroma_q8 + 128) >> 8;
                        cr_d = (cr_d * chroma_q8 + 128) >> 8;
                    }
                    (cb_d + 128, cr_d + 128)
                };
                sdram[LV_CB_OFF + c_row + pair] = cb.clamp(0, 255) as u8;
                sdram[LV_CR_OFF + c_row + pair] = cr.clamp(0, 255) as u8;
            }
        }
        // rows 424..426 match real 640x426 active LV buffer before stock_qv_black zeroes 426..480
        sdram[LV_Y_OFF + LV_H * LCD_W..LV_Y_OFF + 426 * LCD_W].fill(0);
        sdram[LV_CB_OFF + (LV_H / 2) * (LCD_W / 2)..LV_CB_OFF + 213 * (LCD_W / 2)].fill(128);
        sdram[LV_CR_OFF + (LV_H / 2) * (LCD_W / 2)..LV_CR_OFF + 213 * (LCD_W / 2)].fill(128);
        if sharp != 5 {
            apply_luma_sharpness(&mut sdram[LV_Y_OFF..LV_Y_OFF + LCD_W * LV_H], LCD_W, LV_H, sharp - 5, &mut self.luma_src);
        }
    }

    fn step_lv_ycap(&mut self) -> u64 {
        self.cpu.w32(SCRATCH_VA, LV_Y_VA);
        self.cpu.w32(SCRATCH_VA + 4, LV_CB_VA);
        self.cpu.w32(SCRATCH_VA + 8, LV_CR_VA);
        self.cpu.r[0] = SCRATCH_VA;
        self.cpu.r[13] = CALL_SP;
        let s = self.model.stock();
        self.cpu.branch_exchange(s.lv_ycap | 1);
        self.cpu.run(s.lv_ycap_end, 10_000).unwrap_or(0)
    }

    fn step_lv_duotone(&mut self) -> u64 {
        let s = self.model.stock();
        let site = s.lv_duotone_sites[0];
        let hi = self.cpu.r16_be(site) as u32;
        let lo = self.cpu.r16_be(site + 2) as u32;
        if (hi & 0xF800) != 0xF000 || (lo & 0xF800) != 0xF800 {
            return 0;
        }
        let off = ((((hi & 0x7FF) << 12) | ((lo & 0x7FF) << 1)) as i32) << 9 >> 9;
        let target = site.wrapping_add(4).wrapping_add(off as u32);
        self.cpu.w32(SCRATCH_VA, LV_Y_VA + 0x4_2900);
        self.cpu.w32(SCRATCH_VA + 4, LV_CB_VA + 0x1_0A40);
        self.cpu.w32(SCRATCH_VA + 8, LV_CR_VA + 0x1_0A40);
        self.cpu.call(target | 1, &[SCRATCH_VA, 640, 54], &[], CALL_SP, 2_000_000).map_or(0, |(_, n)| n)
    }

    /// last error recorded by `shoot()`, if any
    pub fn last_shoot_error(&self) -> Option<&str> {
        self.last_shoot_err.as_deref()
    }

    /// run M6M + M5 capture routines and present the simulated frame in playback; returns 0 without publishing on CPU error
    pub fn shoot(&mut self) -> u64 {
        match self.try_shoot() {
            Ok(n) => {
                self.last_shoot_err = None;
                n
            }
            Err(e) => {
                self.last_shoot_err = Some(e);
                0
            }
        }
    }

    /// fallible capture: propagates any ARM9 or FR80 fault instead of publishing a partial frame
    pub fn try_shoot(&mut self) -> Result<u64, String> {
        let mut pre_insns = 0u64;
        if self.last_screen_id == 0x1B {
            pre_insns += self.press(Key::Menu);
        } else if self.last_screen_id == 0x1A {
            pre_insns += self.press(Key::Ok);
        } else if self.last_screen_id == 0x17 {
            pre_insns += self.press(Key::Mode);
        }
        let s = self.model.stock();
        let (exp, ae_insns) = self.sync_ae_and_solve();
        let mut total_insns = pre_insns + ae_insns;
        let cm = self.color_mode() as u8;
        let cs_meta = (self.call_thumb(s.get_color_space, &[]) as u8).clamp(1, 2);
        let wb = self.cpu.r8(s.nv_wb).max(1);
        let sharp = self.cpu.r8(s.nv_sharp).min(10);
        let contrast = self.cpu.r8(s.nv_contrast).min(10);
        let sat = self.cpu.r8(s.nv_sat).min(10);

        let cmd_va = SCRATCH_VA + 0x100;
        let meta_va = SCRATCH_VA + 0x200;
        self.cpu.sdram_mut()[(cmd_va - SDRAM_BASE) as usize..(cmd_va - SDRAM_BASE) as usize + 64].fill(0);
        self.cpu.sdram_mut()[(meta_va - 0x22 - SDRAM_BASE) as usize..(meta_va - SDRAM_BASE) as usize + 64].fill(0);
        let (ry, rm, rd) = self.hw.borrow().rtc_date;
        self.cpu.w16(meta_va - 0x22, ry);
        self.cpu.w8(meta_va - 0x20, rm);
        self.cpu.w8(meta_va - 0x1F, rd);
        self.cpu.w8(meta_va + 0x1D, cs_meta);
        self.cpu.w8(meta_va + 0x1E, cm);
        self.cpu.w32(CALL_SP + 0x04, u32::from(cs_meta == 2));
        self.cpu.w32(CALL_SP + 0x14, meta_va);
        self.cpu.r[4] = cmd_va;
        self.cpu.r[1] = 0x3F80_0000;
        self.cpu.r[13] = CALL_SP;
        self.cpu.branch_exchange(s.ipc_cmd20 | 1);
        total_insns += self.cpu.run(s.ipc_cmd20_end, 500_000).map_err(|e| format!("M6M ipc_cmd20: {e}"))?;
        // mirror stock cmd[0x0C] = (u8)caller_sp[1]
        let cs_crop = self.cpu.r32(CALL_SP + 0x04) as u8;
        self.cpu.w8(cmd_va + 0x0C, cs_crop);
        // mirror stock 0xA0036154..0xA003615C (hooked by ipc_fx23_hook): packs NV_CM_EFFECT into cmd[0x23][7:4]
        self.cpu.w8(cmd_va + 0x23, 0);
        self.cpu.r[0] = 0;
        self.cpu.r[6] = cmd_va + 0x20;
        self.cpu.r[13] = CALL_SP;
        let fx23 = self.stock().ipc_fx23_site;
        self.cpu.branch_exchange(fx23 | 1);
        total_insns += self.cpu.run(fx23 + 8, 50_000).map_err(|e| format!("M6M ipc_fx23: {e}"))?;
        let raw_packed_cm = self.cpu.r8(cmd_va + 5);
        let packed_cm = if raw_packed_cm != 0 { raw_packed_cm } else { cm };
        let raw_p1d = self.cpu.r8(cmd_va + 6);
        let p1d = if raw_p1d != 0 { raw_p1d } else { cs_meta };

        let t3d_va = SCRATCH_VA + 0x300;
        let t59_va = SCRATCH_VA + 0x340;
        let rec_va = SCRATCH_VA + 0x380;
        self.cpu.sdram_mut()[(t3d_va - SDRAM_BASE) as usize..(t3d_va - SDRAM_BASE) as usize + 0xC0].fill(0);
        let (tag3d, tag59) = if cm >= 9 {
            self.cpu.w32(CALL_SP + 0x44, t3d_va);
            self.cpu.w32(CALL_SP + 0x40, t59_va);
            self.cpu.r[3] = cm as u32;
            self.cpu.r[13] = CALL_SP;
            self.cpu.branch_exchange(s.mn_cm_site | 1);
            total_insns += self.cpu.run(s.mn_cm_end, 500_000).map_err(|e| format!("M6M mn_cm: {e}"))?;
            (read_cstr(&self.cpu, t3d_va, 16), read_cstr(&self.cpu, t59_va, 32))
        } else {
            let name = stock_cm_name(cm);
            self.cpu.write_bytes(t3d_va, name.as_bytes());
            (name.into(), name.into())
        };

        self.cpu.r[7] = t3d_va;
        self.cpu.r[4] = rec_va;
        self.cpu.r[13] = CALL_SP;
        self.cpu.branch_exchange(s.pb_cm_parse_start | 1);
        total_insns += self.cpu.run(s.pb_cm_parse_end, 200_000).map_err(|e| format!("M6M pb_cm_parse: {e}"))?;
        let d = self.cpu.r8(rec_va + 0x17);
        let decoded_cm = if d != 0 { d } else { cm };

        let wb_mat = wb_q7_matrix(&self.cpu, s);
        let (rgba, (width, height), m5_insns) =
            m5::run_m5_capture(self, cmd_va, packed_cm, p1d, exp, wb_mat, sharp, contrast, sat)?;
        total_insns += m5_insns;

        let (tv_num, tv_den) = tv_idx_rational(exp.tv_idx);
        let (av_num, av_den) = av_idx_rational(exp.av_idx);

        {
            let mut st = self.hw.borrow_mut();
            st.captures.push(CaptureFrame {
                cm,
                decoded_cm,
                packed_cm,
                p1d,
                width,
                height,
                tag3d,
                tag59,
                iso: exp.iso_speed,
                tv_num,
                tv_den,
                av_num,
                av_den,
                ev_steps: exp.ev_steps,
                expo_prog: exp.expo_prog,
                wb,
                cs: cs_meta,
                sharp,
                contrast,
                sat,
                m5_insns,
                rgba,
            });
            let len = st.captures.len();
            st.dcf_cur = len - 1;
            st.pb_open_idx = Some(len - 1);
            self.cpu.w32(s.dcf_dir_counts, len as u32);
        }
        // reset PB_STATE current DCF index (+0x34) to 0 so SCREEN_PB queries PB_STEP_OR_CUR for the newest photo
        self.cpu.w32(s.pb_cur_index, 0);
        if self.last_screen_id == 0x15 {
            // if LV EV/dial bar is active (0xA0020148() == 2), first Play dismisses it, second enters SCREEN_PB
            for _ in 0..2 {
                if self.last_screen_id == 0x19 {
                    break;
                }
                self.hw.borrow_mut().events.push_back((5, Key::Play as u32));
                total_insns += self.drain_events();
            }
        } else {
            {
                let mut st = self.hw.borrow_mut();
                if self.last_screen_id != 0x19 {
                    st.events.push_back((1, 0x19));
                }
                st.events.push_back((4, 0));
            }
            total_insns += self.drain_events();
        }
        self.lcd_dirty = true;
        Ok(total_insns)
    }

    /// Composites all 3 Milbeaut LCD planes (`YCbCr` video + `RGBA4444` overlay + `8bpp` CLUT OSD)
    /// into a `640×480` RGBA8888 buffer.
    pub fn render_lcd(&mut self) -> &[u8] {
        if !self.lcd_dirty {
            return &self.lcd_rgba;
        }
        self.lcd_dirty = false;

        let scr = self.screen_id();
        self.last_screen_id = scr;
        let (pb_vbuf_va, has_captures) = {
            let st = self.hw.borrow();
            (st.pb_vbuf_va, !st.captures.is_empty())
        };
        let sdram = self.cpu.sdram();

        let clut_off = (self.model.stock().clut - SDRAM_BASE) as usize;
        let mut clut_rgba = [[0u8; 4]; 256];
        for (i, entry) in clut_rgba.iter_mut().enumerate() {
            let c = &sdram[clut_off + i * 4..clut_off + i * 4 + 4];
            let a = c[0].min(15);
            if a > 0 {
                let [r, g, b] = ycbcr_to_rgb(c[1] as i32, c[2] as i32, c[3] as i32);
                *entry = [r, g, b, a];
            }
        }

        let show_lv_video = matches!(scr, 0x15..=0x17 | 0x1A | 0x43);
        let pb_y_off = (pb_vbuf_va.saturating_sub(SDRAM_BASE)) as usize;
        let pb_cb_off = pb_y_off + PB_PLANE_Y_LEN;
        let pb_cr_off = pb_cb_off + PB_PLANE_C_LEN;
        let show_pb_video = scr == 0x19 && has_captures && pb_vbuf_va >= SDRAM_BASE && pb_cr_off + PB_PLANE_C_LEN <= sdram.len();
        let show_argb_hud = matches!(scr, 0x15 | 0x1A | 0x21);

        if !show_lv_video && !show_pb_video && !show_argb_hud {
            // no lower plane visible, blend palette over black once
            let clut_on_black = clut_rgba.map(|[r, g, b, a]| {
                let blend = |c| (((u32::from(c) * u32::from(a) + 7) * 0x1111) >> 16) as u8;
                [blend(r), blend(g), blend(b), 255]
            });
            let osd = &sdram[OSD_OFF..OSD_OFF + LCD_W * LCD_H];
            for (out, &index) in self.lcd_rgba.as_chunks_mut::<4>().0.iter_mut().zip(osd) {
                *out = clut_on_black[index as usize];
            }
            return &self.lcd_rgba;
        }

        for y in 0..LCD_H {
            let row_px = y * LCD_W;
            let osd_row = &sdram[OSD_OFF + row_px..OSD_OFF + row_px + LCD_W];
            let argb_row = show_argb_hud.then(|| &sdram[ARGB_OFF + row_px * 2..ARGB_OFF + (row_px + LCD_W) * 2]);
            let video_rows = if show_lv_video && y < LV_H {
                let c_row = (y >> 1) * (LCD_W / 2);
                Some((
                    &sdram[LV_Y_OFF + row_px..LV_Y_OFF + row_px + LCD_W],
                    &sdram[LV_CB_OFF + c_row..LV_CB_OFF + c_row + LCD_W / 2],
                    &sdram[LV_CR_OFF + c_row..LV_CR_OFF + c_row + LCD_W / 2],
                ))
            } else if show_pb_video {
                let c_row = (y >> 1) * (LCD_W / 2);
                Some((
                    &sdram[pb_y_off + row_px..pb_y_off + row_px + LCD_W],
                    &sdram[pb_cb_off + c_row..pb_cb_off + c_row + LCD_W / 2],
                    &sdram[pb_cr_off + c_row..pb_cr_off + c_row + LCD_W / 2],
                ))
            } else {
                None
            };
            let out_row = self.lcd_rgba[row_px * 4..(row_px + LCD_W) * 4].as_chunks_mut::<4>().0;

            match (video_rows, argb_row) {
                (Some((yr, cbr, crr)), None) => {
                    composite_ycc_row::<false>(out_row, osd_row, yr, cbr, crr, &[], &clut_rgba);
                }
                (Some((yr, cbr, crr)), Some(ar)) => {
                    composite_ycc_row::<true>(out_row, osd_row, yr, cbr, crr, ar, &clut_rgba);
                }
                (None, Some(ar)) => {
                    for x in 0..LCD_W {
                        let ce = clut_rgba[osd_row[x] as usize];
                        if ce[3] >= 15 {
                            out_row[x] = [ce[0], ce[1], ce[2], 255];
                        } else {
                            let px16 = u16::from_be_bytes([ar[x * 2], ar[x * 2 + 1]]);
                            let (r, g, b) = blend_argb(0, 0, 0, px16);
                            out_row[x] = blend_osd(r, g, b, ce);
                        }
                    }
                }
                (None, None) => {
                    for (out, &index) in out_row.iter_mut().zip(osd_row) {
                        *out = blend_osd(0, 0, 0, clut_rgba[index as usize]);
                    }
                }
            }
        }

        &self.lcd_rgba
    }

    pub fn screen_id(&mut self) -> u32 {
        let scr = self.call_thumb(self.model.stock().ui_screen_id, &[]);
        self.last_screen_id = scr;
        scr
    }

    pub fn color_mode(&mut self) -> u32 {
        self.call_thumb(self.model.stock().get_cm, &[])
    }

    pub fn expo_mode(&mut self) -> u32 {
        self.call_thumb(self.model.stock().get_expo_mode, &[])
    }

    pub fn grid_mode(&mut self) -> u32 {
        self.call_thumb(self.model.stock().get_grid, &[])
    }

    pub fn in_playback(&self) -> bool {
        self.last_screen_id == 0x19 || (self.last_screen_id == 0x1B && self.pb_menu_parent)
    }

    pub fn capture_count(&self) -> usize {
        self.hw.borrow().captures.len()
    }

    pub fn captures(&self) -> Vec<CaptureFrame> {
        self.hw.borrow().captures.clone()
    }

    pub fn last_capture(&self) -> Option<CaptureFrame> {
        self.hw.borrow().captures.last().cloned()
    }

    pub fn with_last_capture<R>(&self, f: impl FnOnce(&CaptureFrame) -> R) -> Option<R> {
        self.hw.borrow().captures.last().map(f)
    }

    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }

    pub fn mount_sd_file(&mut self, path: &str, data: Vec<u8>) {
        let key = normalize_sd_name(path);
        let rc = Rc::from(data);
        let mut st = self.hw.borrow_mut();
        if let Some(entry) = st.sd_files.iter_mut().find(|(k, _)| k == &key) {
            entry.1 = rc;
        } else {
            st.sd_files.push((key, rc));
        }
    }

    pub fn clear_sd_files(&mut self) {
        let mut st = self.hw.borrow_mut();
        st.sd_files.clear();
        for slot in &mut st.sd_fds {
            *slot = None;
        }
        st.sd_dirs = std::array::from_fn(|_| None);
    }

    /// Contents of an SD file (mounted or written by firmware via `mdf_create`/`mdf_write`)
    pub fn sd_file(&self, path: &str) -> Option<Vec<u8>> {
        let key = normalize_sd_name(path);
        self.hw.borrow().sd_files.iter().find(|(k, _)| k == &key).map(|(_, d)| d.to_vec())
    }

    pub fn live_heap_allocations(&self) -> usize {
        self.hw.borrow().alloc_caps.iter().filter(|&&(_, _, is_c)| is_c).count()
    }

    pub fn open_sd_fds(&self) -> usize {
        self.hw.borrow().sd_fds.iter().filter(|slot| slot.is_some()).count()
    }

    /// Exercises an autonomous task-driven screen (`sim_tid != 0`) by invoking `on_sleep`
    /// on each `dly_tsk` call so tests can drive live hardware GPIO/shutter/dial registers.
    pub fn run_autonomous_open(
        &mut self,
        screen_id: u32,
        tid: u16,
        max_insns: u64,
        mut on_sleep: impl FnMut(&mut Cpu, usize) + 'static,
    ) -> Result<u64, String> {
        {
            let mut st = self.hw.borrow_mut();
            st.sim_tid = tid;
            st.sleep_calls = 0;
            st.sleep_hook = Some(Box::new(move |cpu, _hw, step| on_sleep(cpu, step)));
            st.events.push_back((1, screen_id));
        }
        let mut total = 0u64;
        let mut res = Ok(());
        let mut guard = 0usize;
        while guard < 64 {
            let ev = self.hw.borrow_mut().events.pop_front();
            let Some((ty, val)) = ev else { break };
            guard += 1;
            match self.cpu.call(self.model.stock().ui_dispatch | 1, &[ty, val], &[], CALL_SP, max_insns) {
                Ok((_, n)) => total += n,
                Err(e) => {
                    res = Err(format!("UI_DISPATCH({ty}, {val:#x}) trap: {e:?}"));
                    break;
                }
            }
        }
        {
            let mut st = self.hw.borrow_mut();
            st.sim_tid = 0;
            st.sleep_hook = None;
        }
        let scr = self.call_thumb(self.model.stock().ui_screen_id, &[]);
        self.last_screen_id = scr;
        if scr == 0x15 {
            total += self.refresh_lv_isp_and_ycap();
            {
                let mut st = self.hw.borrow_mut();
                st.events.push_back((4, 0));
                st.events.push_back((4, 3));
            }
            total += self.drain_events();
        }
        self.lcd_dirty = true;
        res.map(|()| total)
    }

    pub fn enqueue_mbx_packet(&mut self, pkt_va: u32) {
        self.hw.borrow_mut().mbx_packets.push_back(pkt_va);
    }

    pub fn pending_mbx_packets(&self) -> usize {
        self.hw.borrow().mbx_packets.len()
    }

    pub fn cpu_mut(&mut self) -> &mut Cpu {
        self.lcd_dirty = true;
        &mut self.cpu
    }
}

#[inline(always)]
fn blend_argb(mut r: u32, mut g: u32, mut b: u32, px16: u16) -> (u32, u32, u32) {
    let a4 = (px16 & 0xF) as u32;
    if a4 > 0 {
        let r4 = ((px16 >> 12) & 0xF) as u32 * 17;
        let g4 = ((px16 >> 8) & 0xF) as u32 * 17;
        let b4 = ((px16 >> 4) & 0xF) as u32 * 17;
        if a4 >= 15 {
            return (r4, g4, b4);
        }
        let inv_a = 15 - a4;
        r = ((r * inv_a + r4 * a4 + 7) * 0x1111) >> 16;
        g = ((g * inv_a + g4 * a4 + 7) * 0x1111) >> 16;
        b = ((b * inv_a + b4 * a4 + 7) * 0x1111) >> 16;
    }
    (r, g, b)
}

#[inline(always)]
fn blend_osd(mut r: u32, mut g: u32, mut b: u32, ce: [u8; 4]) -> [u8; 4] {
    let oa = ce[3] as u32;
    if oa > 0 {
        if oa >= 15 {
            return [ce[0], ce[1], ce[2], 255];
        }
        let inv_a = 15 - oa;
        r = ((r * inv_a + (ce[0] as u32) * oa + 7) * 0x1111) >> 16;
        g = ((g * inv_a + (ce[1] as u32) * oa + 7) * 0x1111) >> 16;
        b = ((b * inv_a + (ce[2] as u32) * oa + 7) * 0x1111) >> 16;
    }
    [r as u8, g as u8, b as u8, 255]
}

#[inline(always)]
fn composite_ycc_row<const WITH_ARGB: bool>(
    out_row: &mut [[u8; 4]],
    osd_row: &[u8],
    yr: &[u8],
    cbr: &[u8],
    crr: &[u8],
    ar: &[u8],
    clut_rgba: &[[u8; 4]; 256],
) {
    for k in 0..LCD_W / 2 {
        let x = k * 2;
        let ce0 = clut_rgba[osd_row[x] as usize];
        let ce1 = clut_rgba[osd_row[x + 1] as usize];
        if ce0[3] >= 15 && ce1[3] >= 15 {
            out_row[x] = [ce0[0], ce0[1], ce0[2], 255];
            out_row[x + 1] = [ce1[0], ce1[1], ce1[2], 255];
            continue;
        }
        let dc = cbr[k] as i32 - 128;
        let dr = crr[k] as i32 - 128;
        let cr_r = (359 * dr + 128) >> 8;
        let cbcr_g = (88 * dc + 183 * dr + 128) >> 8;
        let cb_b = (454 * dc + 128) >> 8;
        for (dx, ce) in [(0, ce0), (1, ce1)] {
            let px = x + dx;
            if ce[3] >= 15 {
                out_row[px] = [ce[0], ce[1], ce[2], 255];
            } else {
                let yv = yr[px] as i32;
                let (mut r, mut g, mut b) = (
                    (yv + cr_r).clamp(0, 255) as u32,
                    (yv - cbcr_g).clamp(0, 255) as u32,
                    (yv + cb_b).clamp(0, 255) as u32,
                );
                if WITH_ARGB {
                    let px16 = u16::from_be_bytes([ar[px * 2], ar[px * 2 + 1]]);
                    (r, g, b) = blend_argb(r, g, b, px16);
                }
                out_row[px] = blend_osd(r, g, b, ce);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar_composite_row(
        osd_row: &[u8],
        yr: &[u8],
        cbr: &[u8],
        crr: &[u8],
        ar: Option<&[u8]>,
        clut_rgba: &[[u8; 4]; 256],
    ) -> Vec<[u8; 4]> {
        let mut out = vec![[0u8; 4]; LCD_W];
        for x in 0..LCD_W {
            let ce = clut_rgba[osd_row[x] as usize];
            if ce[3] >= 15 {
                out[x] = [ce[0], ce[1], ce[2], 255];
                continue;
            }
            let k = x / 2;
            let dc = cbr[k] as i32 - 128;
            let dr = crr[k] as i32 - 128;
            let yv = yr[x] as i32;
            let mut r = (yv + ((359 * dr + 128) >> 8)).clamp(0, 255) as u32;
            let mut g = (yv - ((88 * dc + 183 * dr + 128) >> 8)).clamp(0, 255) as u32;
            let mut b = (yv + ((454 * dc + 128) >> 8)).clamp(0, 255) as u32;
            if let Some(argb) = ar {
                let px16 = u16::from_be_bytes([argb[x * 2], argb[x * 2 + 1]]);
                (r, g, b) = blend_argb(r, g, b, px16);
            }
            out[x] = blend_osd(r, g, b, ce);
        }
        out
    }

    #[test]
    fn composite_ycc_row_matches_scalar_reference() {
        let mut clut = [[0u8; 4]; 256];
        for (i, c) in clut.iter_mut().enumerate() {
            *c = [((i * 37) & 0xFF) as u8, ((i * 73) & 0xFF) as u8, ((i * 113) & 0xFF) as u8, (i & 15) as u8];
        }
        let osd: Vec<u8> = (0..LCD_W)
            .map(|x| match x % 7 {
                0 => 15,
                1 => 0,
                _ => (x % 256) as u8,
            })
            .collect();
        let yr: Vec<u8> = (0..LCD_W).map(|x| ((x * 29 + 7) & 0xFF) as u8).collect();
        let cbr: Vec<u8> = (0..LCD_W / 2).map(|k| ((k * 53 + 11) & 0xFF) as u8).collect();
        let crr: Vec<u8> = (0..LCD_W / 2).map(|k| ((k * 97 + 193) & 0xFF) as u8).collect();
        let mut ar = vec![0u8; LCD_W * 2];
        for x in 0..LCD_W {
            let px16 = (((x & 15) as u16) << 12)
                | ((((x * 3) & 15) as u16) << 8)
                | ((((x * 5) & 15) as u16) << 4)
                | (((x * 7) & 15) as u16);
            ar[x * 2..x * 2 + 2].copy_from_slice(&px16.to_be_bytes());
        }

        let mut got_no_argb = vec![[0u8; 4]; LCD_W];
        composite_ycc_row::<false>(&mut got_no_argb, &osd, &yr, &cbr, &crr, &[], &clut);
        assert_eq!(got_no_argb, scalar_composite_row(&osd, &yr, &cbr, &crr, None, &clut));

        let mut got_argb = vec![[0u8; 4]; LCD_W];
        composite_ycc_row::<true>(&mut got_argb, &osd, &yr, &cbr, &crr, &ar, &clut);
        assert_eq!(got_argb, scalar_composite_row(&osd, &yr, &cbr, &crr, Some(&ar), &clut));
    }
}
