//! stock S3 virtual addresses for DP1M v1.04, DP2M v1.05, & DP3M v1.02 M6M

use crate::image::CameraModel;

// model-invariant constants
pub const STOCK_SIDS: u32 = 672;
/// languages in stock UI string table (`0` English, `1` Japanese, `7`/`8` Chinese)
pub const UI_LANGS: u32 = 17;
pub const ICON_MAX: u32 = 0x1A1;
pub const CLUT_N: usize = 0xDB;
pub const ICON_HI: u8 = 0xC8;
pub const OSD: u32 = 0xA213_0000;
pub const ARGB_FB: u32 = 0xA21D_8C00;
pub const LINE_W: usize = 640;
pub const LINE_ROWS: usize = 256;
pub const GLYPH_RASTER: (u32, u32) = (0xA230_4C00, 0xA230_8C00);
pub const FONT_WORK: (u32, u32) = (0xA234_6400, 0xA236_6400);
pub const NV_LEN: usize = 0x44C;
pub const NV_PERSIST: usize = 0x3C4;
pub const MENU_ISO: u32 = 0x01;
pub const RELEASE_PORT: u32 = 0x9000_1018;
pub const UITRON: (u32, u32) = (0xA007_0000, 0xA007_6000);
// idle stock_adc_read ch0..6 (measured on DP1M boot diag)
pub const ADC_IDLE: [u16; 7] = [0x3CA, 0x3C6, 0x3D2, 0, 0x3B1, 0, 0];
pub(crate) const PB_VBUF_DEFAULT_VA: u32 = 0xA235_E600;
pub(crate) const PB_VBUFS: [u32; 5] = [PB_VBUF_DEFAULT_VA, 0xA243_F600, 0xA252_0600, 0xA260_1600, 0xA259_0E00];

// universal custom menu IDs (collision-free across DP1M, DP2M, & DP3M)
pub const MENU_PAPER: u32 = 0x120;
pub const MENU_ENGINE: u32 = 0x121;
pub const MENU_FILL: u32 = 0x122;
pub const MENU_MINSHUTTER: u32 = 0x123;
pub const MENU_PEAKCOL: u32 = 0x124;
pub const MENU_GRAIN: u32 = 0x125;
pub const MENU_HALATION: u32 = 0x126;
pub const MENU_FILM_PAGE: u32 = 0x127;
pub const MENU_PEAKSENS: u32 = 0x128;
pub const MENU_ZEBRALVL: u32 = 0x129;
pub const MENU_SAVED_CROP: u32 = 0x12A;
pub const MENU_CM_EFFECT: u32 = 0x12B;
pub const MENU_EXIF_META: u32 = 0x12C;
pub const MENU_DIFFUSION: u32 = 0x12D;
pub const MENU_QUARTZ_DATE: u32 = 0x12E;
pub const MENU_FOCUSING: u32 = 0x12F;
pub const MENU_FOCUS_RING: u32 = 0x130;
pub const MENU_MF_ENLARGE: u32 = 0x131;
pub const MENU_PEAK_MODE: u32 = 0x132;
pub const MENU_MF_DOF: u32 = 0x133;
pub const MENU_AF_PRIORITY: u32 = 0x134;
pub const MENU_LV_OVERLAYS: u32 = 0x135;
pub const MENU_OUTER_FRAME: u32 = 0x136;
pub const MENU_ZEBRA_COL: u32 = 0x137;
pub const MENU_CENTER_MARK: u32 = 0x138;
pub const MENU_LCD_WAKE: u32 = 0x139;
pub const MENU_USB_MODE: u32 = 0x13A;
pub const MENU_VIGNETTE: u32 = 0x13B;
pub const MENU_LONG_EXP_NR: u32 = 0x13C;
pub const MENU_DISP_POWER: u32 = 0x13D;
pub const MENU_CHROMA_NR: u32 = 0x170;
pub const MENU_LUMA_NR: u32 = 0x171;
pub const MENU_SHARP_MODE: u32 = 0x172;
pub const MENU_TONE_CURVE: u32 = 0x173;
pub const MENU_DR_MODE: u32 = MENU_TONE_CURVE;
pub const MENU_IQ_PIPE: u32 = 0x175;
pub const MENU_AUTO_HORIZON: u32 = 0x177;
pub const MENU_NIGHT_LV: u32 = 0x178;
pub const MENU_FBRK: u32 = 0x179;
pub const MENU_FBRK_STEP: u32 = 0x17A;
pub const MENU_FBRK_COUNT: u32 = 0x17B;
pub const MENU_FBRK_DIR: u32 = 0x17C;
pub const MENU_FBRK_ARM: u32 = 0x17D;
pub const MENU_AE_ETTR: u32 = 0x17E;
pub const MENU_HL_PROTECT: u32 = MENU_AE_ETTR;
pub const MENU_AEL_CUSTOM: u32 = 0x181;
pub const MENU_AEL_TAP: u32 = 0x182;
pub const MENU_AEL_HOLD: u32 = 0x183;
pub const MENU_POCKET_LOCK: u32 = 0x184;
pub const MENU_SNAP_FOCUS: u32 = 0x185;
pub const MENU_ASPECT: u32 = 0x186;
pub const MENU_LEVEL: u32 = 0x187;
pub const MENU_EXPOSURE_HUD: u32 = 0x188;
pub const MENU_X3F_COMPAT: u32 = 0x189;
pub const MENU_PEAK_ON: u32 = 0x18A;
pub const MENU_PEAK_LVL: u32 = 0x18B;
pub const MENU_LV_SETTINGS: u32 = 0x18C;
pub const MENU_DR_KNEE: u32 = 0x18D;
pub const MENU_DR_SHAPE: u32 = 0x18E;
pub const MENU_DR_LIMIT: u32 = 0x18F;
pub const MENU_QS_CAPTION: u32 = 0x190;
pub const MENU_MUTE_DIAL: u32 = 0x191;
pub const CS_MAGIC: u32 = 0x4432_4D32; // "D2M2"
pub const CS_FX_OFF: usize = 0x11C;
pub const CS_FX_BAK_OFF: usize = 0x16C;
pub const CS_QS_OFF: usize = 0x17C;
pub const CS_IQ_CUR_OFF: usize = 0x18C;
pub const CS_PREFS_OFF: usize = 0x18E;
pub const CS_FAV_OFF: usize = 0x19C;
pub const CS_DRP_OFF: usize = 0x1BE;
pub const CS_WB_OFF: usize = 0x1C0;
pub const CS_CRC_OFF: usize = 0x1C4;
pub const CS_SIZE: usize = 0x1C8;
pub const MENU_PAPER_CLS0: u32 = 0x1F0;
pub const MENU_QS_COPY: u32 = 0x200;

/// standard IEEE 802.3 CRC-32 matching firmware `custom.c` over `cs[0..CS_CRC_OFF]`
pub fn cs_crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
        }
    }
    !c
}

#[derive(Clone, Copy, Debug)]
pub struct AfLimitMap {
    pub menu_on_extra: u32,
    pub screen_1c_poster: u32,
    pub get_af_near: u32,
    pub get_af_far: u32,
    pub near_hook: u32,
    pub far_hook: u32,
    pub focus_expect: u32,
    pub mfd_pulse: i32,
    pub mfd_str: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct FocusMap {
    pub mf_spot_state: u32,
    pub mf_spot_st2_ev2: u32,
    pub mf_spot_st2_ev4: u32,
    pub mf_spot_st2_ev3: u32,
    pub mf_ring_count: u32,
    pub wid07_key_site: u32,
    pub wid07_clr_site: u32,
    pub wid07_draw_hook: u32,
    pub lv_av_ram: u32,
    pub s2_rls_hook: u32,
    pub temp_wake_sites: [u32; 5],
    pub focal_mm: u32,
    pub hard_near: i32,
    pub hard_far: i32,
    pub k_fast: i32,
    pub k_med: i32,
    pub k_fine: i32,
}

macro_rules! define_names {
    ($(($name:expr, $a:expr, $b:expr, $c:expr)),* $(,)?) => {
        pub const DP1M_NAMES: &[(u32, &str)] = &[$(($a, $name)),*];
        pub const DP2M_NAMES: &[(u32, &str)] = &[$(($b, $name)),*];
        pub const DP3M_NAMES: &[(u32, &str)] = &[$(($c, $name)),*];
    };
}

define_names! {
    ("get_menu_table", 0xA004_CF1C, 0xA004_CD08, 0xA004_D214),
    ("ui_string", 0xA004_4CC0, 0xA004_4AAC, 0xA004_4FBC),
    ("screen_post", 0xA004_2D00, 0xA004_2AEC, 0xA004_2FFC),
    ("icon_get", 0xA004_2CC0, 0xA004_2AAC, 0xA004_2FBC),
    ("osd_blit", 0xA004_0FEC, 0xA004_0DD8, 0xA004_12E8),
    ("text_draw", 0xA004_2898, 0xA004_2684, 0xA004_2B94),
    ("text_measure", 0xA004_2488, 0xA004_2274, 0xA004_2784),
    ("glyph_raster", 0xA004_21AE, 0xA004_1F9A, 0xA004_24AA),
    ("get_lang", 0xA016_7FEC, 0xA016_7DD4, 0xA016_82EC),
    ("get_cm", 0xA016_7B3E, 0xA016_7926, 0xA016_7E6A),
    ("set_cm_raw", 0xA016_7B5E, 0xA016_7946, 0xA016_7E88),
    ("cm_setter", 0xA016_FA8E, 0xA016_F86E, 0xA016_FDDA),
    ("get_expo_mode", 0xA016_7AAA, 0xA016_7892, 0xA016_7DE4),
    ("expo_setter", 0xA016_FC0C, 0xA016_F9EC, 0xA016_FF58),
    ("expo_program", 0xA016_77F2, 0xA016_75DA, 0xA016_7AF2),
    ("nv_load", 0xA004_0324, 0xA004_0110, 0xA004_0620),
    ("nv_flush", 0xA004_038E, 0xA004_017A, 0xA004_068A),
    ("nv_reset", 0xA016_778C, 0xA016_7574, 0xA016_7A8C),
    ("nor_read", 0xA002_08F4, 0xA002_06CC, 0xA002_0BD8),
    ("nor_write", 0xA002_0922, 0xA002_06FA, 0xA002_0C06),
    ("malloc", 0xA003_DBD4, 0xA003_D9C0, 0xA003_DED0),
    ("free", 0xA003_DBC0, 0xA003_D9AC, 0xA003_DEBC),
    ("memcpy", 0xA000_EEA4, 0xA000_EE68, 0xA000_EEA0),
    ("memset", 0xA000_EEF6, 0xA000_EEBA, 0xA000_EEF2),
    ("__ARM_common_switch8", 0xA017_3588, 0xA017_3358, 0xA017_3918),
    ("bkt_count", 0xA016_8318, 0xA016_8100, 0xA016_85EE),
    ("bkt_ev_q16", 0xA000_2FE4, 0xA000_2FE4, 0xA000_2FE4),
    ("get_bkt_ord", 0xA016_7D54, 0xA016_7B3C, 0xA016_8076),
    ("lv_config", 0xA003_A3B4, 0xA003_A180, 0xA003_A698),
    ("lv_refresh", 0xA003_A494, 0xA003_A260, 0xA003_A778),
    ("lv_mono", 0xA003_9AD0, 0xA003_989C, 0xA003_9DB4),
    ("lv_cmcm", 0xA003_9F16, 0xA003_9CE2, 0xA003_A1FA),
    ("lv_gamma", 0xA003_9A98, 0xA003_9864, 0xA003_9D7C),
    ("b2y_set_gamma", 0xA009_DB54, 0xA009_D940, 0xA009_DE5C),
    ("b2y_set_mat", 0xA009_C548, 0xA009_C334, 0xA009_C850),
    ("b2y_set_mcas", 0xA009_C600, 0xA009_C3EC, 0xA009_C908),
    ("b2y_set_mono", 0xA009_CF90, 0xA009_CD7C, 0xA009_D298),
    ("get_lv_cc7", 0xA016_35E2, 0xA016_33CA, 0xA016_38EA),
    ("get_lv_ccn", 0xA016_35B2, 0xA016_339A, 0xA016_38BA),
    ("qs_screen", 0xA004_45A6, 0xA004_4392, 0xA004_48A2),
    ("pb_screen", 0xA005_77F6, 0xA005_75E2, 0xA005_7AF2),
    ("menu_screen", 0xA005_87DC, 0xA005_85C8, 0xA005_8AD8),
    ("updater_screen", 0xA005_FA2C, 0xA005_F818, 0xA005_FD34),
    ("heap_bounds", 0xA016_59FC, 0xA016_57E4, 0xA016_5D04),
    ("calloc", 0xA003_DBA4, 0xA003_D990, 0xA003_DEA0),
    ("realloc", 0xA003_DBEC, 0xA003_D9D8, 0xA003_DEE8),
    ("dma_2d_copy_mode", 0xA00B_1470, 0xA00B_125C, 0xA00B_1778),
    ("dma_2d_copy", 0xA00B_16B4, 0xA00B_14A0, 0xA00B_19BC),
    ("dma_rect_fill", 0xA00B_1A84, 0xA00B_1870, 0xA00B_1D8C),
    ("dma_mem_copy", 0xA00B_25BC, 0xA00B_23A8, 0xA00B_28C4),
    ("ae_sensor_ev100", 0xA000_273C, 0xA000_273C, 0xA000_273C),
    ("ae_enable_lv_meter", 0xA000_2CB2, 0xA000_2CB2, 0xA000_2CB2),
    ("ae_solve_core", 0xA000_D6A2, 0xA000_D6B6, 0xA000_D69E),
    ("ae_solve_ui", 0xA003_ECD2, 0xA003_EABE, 0xA003_EFCE),
    ("ae_av_to_q16", 0xA000_DDE2, 0xA000_DDF6, 0xA000_DDDE),
    ("ae_tv_to_q16", 0xA000_DE12, 0xA000_DE26, 0xA000_DE0E),
    ("pb_select_vbuf", 0xA000_F25E, 0xA000_F222, 0xA000_F25A),
    ("pb_osd_dispatch", 0xA005_3222, 0xA005_300E, 0xA005_351E),
    ("pb_step_or_cur", 0xA005_3568, 0xA005_3354, 0xA005_3864),
    ("pb_decode_resample", 0xA005_4170, 0xA005_3F5C, 0xA005_446C),
    ("pb_zoom_core", 0xA005_46BC, 0xA005_44A8, 0xA005_49B8),
    ("pb_ycbcr_to_rgb_planar", 0xA005_4CC6, 0xA005_4AB2, 0xA005_4FC2),
    ("pb_iip_hist", 0xA004_A9C0, 0xA004_A7AC, 0xA004_ACBC),
    ("pb_hist_bar_draw", 0xA004_9190, 0xA004_8F7C, 0xA004_948C),
    ("dcf_get_file_info", 0xA011_53E8, 0xA011_51D0, 0xA011_56F0),
    ("dcf_count_images", 0xA013_444C, 0xA013_4234, 0xA013_4754),
    ("dcf_read_jpeg_exif", 0xA013_4504, 0xA013_42EC, 0xA013_480C),
    ("dcf_read_x3f_exif", 0xA013_453E, 0xA013_4326, 0xA013_4846),
    ("get_mpf", 0xA007_1A44, 0xA007_1830, 0xA007_1D4C),
    ("pget_mpf", 0xA007_1B84, 0xA007_1970, 0xA007_1E8C),
    ("rel_mpf", 0xA007_1D14, 0xA007_1B00, 0xA007_201C),
    ("tget_mpf", 0xA007_1E68, 0xA007_1C54, 0xA007_2170),
    ("get_mpl", 0xA007_2144, 0xA007_1F30, 0xA007_244C),
    ("pget_mpl", 0xA007_2340, 0xA007_212C, 0xA007_2648),
    ("tget_mpl", 0xA007_24B4, 0xA007_22A0, 0xA007_27BC),
    ("rel_mpl", 0xA007_259C, 0xA007_2388, 0xA007_28A4),
    ("ref_mbx", 0xA007_2E88, 0xA007_2C74, 0xA007_3190),
    ("get_tid", 0xA007_3D84, 0xA007_3B70, 0xA007_408C),
    ("ref_tsk", 0xA007_54E8, 0xA007_52D4, 0xA007_57F0),
}

macro_rules! define_stock_maps {
    ($($field:ident : $ty:ty = [$a:expr, $b:expr, $c:expr $(,)?]),* $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        pub struct StockMap {
            $(pub $field: $ty,)*
        }

        pub static DP1M: StockMap = StockMap { $($field: $a,)* };
        pub static DP2M: StockMap = StockMap { $($field: $b,)* };
        pub static DP3M: StockMap = StockMap { $($field: $c,)* };
    };
}

define_stock_maps! {
    get_menu_table: u32 = [0xA004_CF1C, 0xA004_CD08, 0xA004_D214],
    ui_string: u32 = [0xA004_4CC0, 0xA004_4AAC, 0xA004_4FBC],
    screen_vt: u32 = [0xA07D_F278, 0xA07D_EB28, 0xA07D_F658],
    screen_post: u32 = [0xA004_2D00, 0xA004_2AEC, 0xA004_2FFC],
    icon_get: u32 = [0xA004_2CC0, 0xA004_2AAC, 0xA004_2FBC],
    icon_result: u32 = [0xA07D_DECC, 0xA07D_D77C, 0xA07D_E2AC],
    icon_tbl: u32 = [0xA07D_DED4, 0xA07D_D784, 0xA07D_E2B4],
    clut: u32 = [0xA07D_F3A4, 0xA07D_EC54, 0xA07D_F784],
    osd_dirty: u32 = [0xA07D_DEB0, 0xA07D_D760, 0xA07D_E290],
    blit: u32 = [0xA004_0FEC, 0xA004_0DD8, 0xA004_12E8],
    fill_box: u32 = [0xA004_13AC, 0xA004_1198, 0xA004_16A8],
    dma_2d_copy_mode: u32 = [0xA00B_1470, 0xA00B_125C, 0xA00B_1778],
    dma_2d_copy: u32 = [0xA00B_16B4, 0xA00B_14A0, 0xA00B_19BC],
    dma_rect_fill: u32 = [0xA00B_1A84, 0xA00B_1870, 0xA00B_1D8C],
    dma_mem_copy: u32 = [0xA00B_25BC, 0xA00B_23A8, 0xA00B_28C4],
    qs_state: u32 = [0xA07D_F758, 0xA07D_F008, 0xA07D_FB38],
    qs_slot_rows: u32 = [0xA004_37EC, 0xA004_35D8, 0xA004_3AE8],
    qs_strip: u32 = [0xA004_4070, 0xA004_3E5C, 0xA004_436C],
    qs_strip_check: u32 = [0xA004_40B0, 0xA004_3E9C, 0xA004_43AC],
    menu_row_count: u32 = [0xA004_D6EA, 0xA004_D4D6, 0xA004_D9E2],
    row_osd_icon: u32 = [0xA004_51E0, 0xA004_4FCC, 0xA004_54DC],
    lv_info_cm: u32 = [0xA016_BE62, 0xA016_BC4A, 0xA016_C1AE],
    strip_bg_clear: u32 = [0xA004_505C, 0xA004_4E48, 0xA004_5358],
    text_draw: u32 = [0xA004_2898, 0xA004_2684, 0xA004_2B94],
    line_buf: u32 = [0xA093_AB7C, 0xA093_A514, 0xA093_D19C],
    font_scale: u32 = [0xA07D_DEC4, 0xA07D_D774, 0xA07D_E2A4],
    get_lang: u32 = [0xA016_7FEC, 0xA016_7DD4, 0xA016_82EC],
    nv_block: u32 = [0xA093_9CEC, 0xA093_9684, 0xA093_C30C],
    nv_defaults: u32 = [0xA07F_A5B8, 0xA07F_9E68, 0xA07F_A998],
    nv_color_paper: u32 = [0xA093_9CF0, 0xA093_9688, 0xA093_C310],
    nv_engine: u32 = [0xA093_9CF1, 0xA093_9689, 0xA093_C311],
    nv_fill: u32 = [0xA093_9CF2, 0xA093_968A, 0xA093_C312],
    nv_minshutter: u32 = [0xA093_9CF3, 0xA093_968B, 0xA093_C313],
    nv_peakcol: u32 = [0xA093_9CF4, 0xA093_968C, 0xA093_C314],
    nv_grain: u32 = [0xA093_9CF5, 0xA093_968D, 0xA093_C315],
    nv_halation: u32 = [0xA093_9CF6, 0xA093_968E, 0xA093_C316],
    nv_bw_paper: u32 = [0xA093_9CF7, 0xA093_968F, 0xA093_C317],
    nv_lut_slot: u32 = [0xA093_9CF8, 0xA093_9690, 0xA093_C318],
    nv_peaksens: u32 = [0xA093_9CF9, 0xA093_9691, 0xA093_C319],
    nv_saved_crop: u32 = [0xA093_9CFB, 0xA093_9693, 0xA093_C31B],
    nv_bw_auto_iso_max: u32 = [0xA093_9CFE, 0xA093_9696, 0xA093_C31E],
    nv_display_mode: u32 = [0xA093_9D00, 0xA093_9698, 0xA093_C320],
    nv_expo: u32 = [0xA093_9D14, 0xA093_96AC, 0xA093_C334],
    nv_cur: u32 = [0xA093_9D28, 0xA093_96C0, 0xA093_C348],
    nv_cm: u32 = [0xA093_9D2B, 0xA093_96C3, 0xA093_C34B],
    nv_wb: u32 = [0xA093_9D54, 0xA093_96EC, 0xA093_C374],
    nv_sharp: u32 = [0xA093_9D3C, 0xA093_96D4, 0xA093_C35C],
    nv_contrast: u32 = [0xA093_9D3D, 0xA093_96D5, 0xA093_C35D],
    nv_sat: u32 = [0xA093_9D3E, 0xA093_96D6, 0xA093_C35E],
    nv_iso: u32 = [0xA093_9D42, 0xA093_96DA, 0xA093_C362],
    nv_auto_iso_min: u32 = [0xA093_9D43, 0xA093_96DB, 0xA093_C363],
    nv_auto_iso_max: u32 = [0xA093_9D44, 0xA093_96DC, 0xA093_C364],
    nv_iso_step: u32 = [0xA093_9D45, 0xA093_96DD, 0xA093_C365],
    nv_bkt_ord: u32 = [0xA093_9D47, 0xA093_96DF, 0xA093_C367],
    nv_exp_comp: u32 = [0xA093_9D50, 0xA093_96E8, 0xA093_C370],
    nv_grid: u32 = [0xA093_9D63, 0xA093_96FB, 0xA093_C383],
    nv_slots: u32 = [0xA093_9E80, 0xA093_9818, 0xA093_C4A0],
    nv_backup: u32 = [0xA093_A024, 0xA093_99BC, 0xA093_C644],
    zoom_active: u32 = [0xA093_A0BA, 0xA093_9A52, 0xA093_C6DA],
    mf_spot_active: u32 = [0xA093_A0BB, 0xA093_9A53, 0xA093_C6DB],
    ael_en: u32 = [0xA093_A130, 0xA093_9AC8, 0xA093_C750],
    flash_state: u32 = [0xA07A_FAB0, 0xA07A_F360, 0xA07A_FE90],
    nv_load: u32 = [0xA004_0324, 0xA004_0110, 0xA004_0620],
    nv_flush: u32 = [0xA004_038E, 0xA004_017A, 0xA004_068A],
    nv_reset: u32 = [0xA016_778C, 0xA016_7574, 0xA016_7A8C],
    nor_read: u32 = [0xA002_08F4, 0xA002_06CC, 0xA002_0BD8],
    nor_write: u32 = [0xA002_0922, 0xA002_06FA, 0xA002_0C06],
    malloc: u32 = [0xA003_DBD4, 0xA003_D9C0, 0xA003_DED0],
    free: u32 = [0xA003_DBC0, 0xA003_D9AC, 0xA003_DEBC],
    calloc: u32 = [0xA003_DBA4, 0xA003_D990, 0xA003_DEA0],
    realloc: u32 = [0xA003_DBEC, 0xA003_D9D8, 0xA003_DEE8],
    ae_sensor_ev100: u32 = [0xA000_273C, 0xA000_273C, 0xA000_273C],
    ae_enable_lv_meter: u32 = [0xA000_2CB2, 0xA000_2CB2, 0xA000_2CB2],
    ae_av_to_q16: u32 = [0xA000_DDE2, 0xA000_DDF6, 0xA000_DDDE],
    ae_tv_to_q16: u32 = [0xA000_DE12, 0xA000_DE26, 0xA000_DE0E],
    ae_solve_ui: u32 = [0xA003_ECD2, 0xA003_EABE, 0xA003_EFCE],
    pb_select_vbuf: u32 = [0xA000_F25E, 0xA000_F222, 0xA000_F25A],
    pb_step_or_cur: u32 = [0xA005_3568, 0xA005_3354, 0xA005_3864],
    pb_decode_resample: u32 = [0xA005_4170, 0xA005_3F5C, 0xA005_446C],
    pb_ycbcr_to_rgb_planar: u32 = [0xA005_4CC6, 0xA005_4AB2, 0xA005_4FC2],
    pb_iip_hist: u32 = [0xA004_A9C0, 0xA004_A7AC, 0xA004_ACBC],
    dcf_get_file_info: u32 = [0xA011_53E8, 0xA011_51D0, 0xA011_56F0],
    dcf_count_images: u32 = [0xA013_444C, 0xA013_4234, 0xA013_4754],
    dcf_read_jpeg_exif: u32 = [0xA013_4504, 0xA013_42EC, 0xA013_480C],
    dcf_read_x3f_exif: u32 = [0xA013_453E, 0xA013_4326, 0xA013_4846],
    get_cm: u32 = [0xA016_7B3E, 0xA016_7926, 0xA016_7E6A],
    get_grid: u32 = [0xA016_81B0, 0xA016_7F98, 0xA016_84A0],
    get_expo_mode: u32 = [0xA016_7AAA, 0xA016_7892, 0xA016_7DE4],
    bkt_count: u32 = [0xA016_8318, 0xA016_8100, 0xA016_85EE],
    bkt_ev_q16: u32 = [0xA000_2FE4, 0xA000_2FE4, 0xA000_2FE4],
    bkt_step_idx: u32 = [0xA07F_C5AA, 0xA07F_BE5A, 0xA07F_C98A],
    bkt_step_tbl: u32 = [0xA017_7144, 0xA017_6F14, 0xA017_74D4],
    autoiso_a: u32 = [0xA000_D82E, 0xA000_D83E, 0xA000_D826],
    ipc_cmd20: u32 = [0xA003_62D6, 0xA003_60A2, 0xA003_65BA],
    m5_cmd20_site: u32 = [0xA001_DA62, 0xA001_D892, 0xA001_DD46], // link task: ldr r0,[sp,#4]; bl m5_cmd20
    m5_cmd20: u32 = [0xA001_E13C, 0xA001_DF6C, 0xA001_E420],
    m5_xfer: u32 = [0xA001_DEC0, 0xA001_DCF0, 0xA001_E1A4],
    cap_job_tbl: u32 = [0xA07B_1088, 0xA07B_0938, 0xA07B_1468], // 0x6C per job, +0x64 = meta - 0xF60
    lv_ycap: u32 = [0xA003_414E, 0xA003_3F1A, 0xA003_4432],
    lv_refresh_dirty: u32 = [0xA003_A494, 0xA003_A260, 0xA003_A778],
    lv_gamma_site: u32 = [0xA003_9AC4, 0xA003_9890, 0xA003_9DA8],
    lv_mono_site: u32 = [0xA003_A41A, 0xA003_A1E6, 0xA003_A6FE],
    lv_cmcm_site: u32 = [0xA003_A43E, 0xA003_A20A, 0xA003_A722],
    version_imm: u32 = [0xA005_FA90, 0xA005_F87C, 0xA005_FD98],
    get_mpf: u32 = [0xA007_1A44, 0xA007_1830, 0xA007_1D4C],
    pget_mpf: u32 = [0xA007_1B84, 0xA007_1970, 0xA007_1E8C],
    tget_mpf: u32 = [0xA007_1E68, 0xA007_1C54, 0xA007_2170],
    rel_mpf: u32 = [0xA007_1D14, 0xA007_1B00, 0xA007_201C],
    ref_mpf: u32 = [0xA007_1C50, 0xA007_1A3C, 0xA007_1F58],
    get_mpl: u32 = [0xA007_2144, 0xA007_1F30, 0xA007_244C],
    pget_mpl: u32 = [0xA007_2340, 0xA007_212C, 0xA007_2648],
    ref_mpl: u32 = [0xA007_24B4, 0xA007_22A0, 0xA007_27BC],
    rel_mpl: u32 = [0xA007_259C, 0xA007_2388, 0xA007_28A4],
    rls_state: u32 = [0xA07A_FAE8, 0xA07A_F398, 0xA07A_FEC8],
    clr_flg: u32 = [0xA007_2774, 0xA007_2560, 0xA007_2A7C],
    pol_flg: u32 = [0xA007_2A84, 0xA007_2870, 0xA007_2D8C],
    twai_flg: u32 = [0xA007_360C, 0xA007_33F8, 0xA007_3914],
    wai_flg: u32 = [0xA007_39CC, 0xA007_37B8, 0xA007_3CD4],
    prcv_mbx: u32 = [0xA007_2BCC, 0xA007_29B8, 0xA007_2ED4],
    rcv_mbx: u32 = [0xA007_2C9C, 0xA007_2A88, 0xA007_2FA4],
    snd_mbx: u32 = [0xA007_329C, 0xA007_3088, 0xA007_35A4],
    trcv_mbx: u32 = [0xA007_3454, 0xA007_3240, 0xA007_375C],
    ref_flg: u32 = [0xA007_2DE0, 0xA007_2BCC, 0xA007_30E8],
    ref_mbx: u32 = [0xA007_2E88, 0xA007_2C74, 0xA007_3190],
    ref_sem: u32 = [0xA007_2F38, 0xA007_2D24, 0xA007_3240],
    get_tid: u32 = [0xA007_3D84, 0xA007_3B70, 0xA007_408C],
    ref_sys: u32 = [0xA007_3DF0, 0xA007_3BDC, 0xA007_40F8],
    dly_tsk: u32 = [0xA007_3FC8, 0xA007_3DB4, 0xA007_42D0],
    get_tim: u32 = [0xA007_4804, 0xA007_45F0, 0xA007_4B0C],
    ref_alm: u32 = [0xA007_4A1C, 0xA007_4808, 0xA007_4D24],
    mdf_open: u32 = [0xA011_13E8, 0xA011_11D0, 0xA011_16F0],
    mdf_close: u32 = [0xA011_1472, 0xA011_125A, 0xA011_177A],
    mdf_read: u32 = [0xA011_14CE, 0xA011_12B6, 0xA011_17D6],
    mdf_fstat: u32 = [0xA011_177A, 0xA011_1562, 0xA011_1A82],
    mdf_lseek: u32 = [0xA012_F064, 0xA012_EE4C, 0xA012_F36C],
    mdf_create: u32 = [0xA011_15F0, 0xA011_13D8, 0xA011_18F8],
    mdf_write: u32 = [0xA011_1504, 0xA011_12EC, 0xA011_180C],
    mdf_opendir: u32 = [0xA011_1800, 0xA011_15E8, 0xA011_1B08],
    mdf_readdir: u32 = [0xA011_1864, 0xA011_164C, 0xA011_1B6C],
    mdf_closedir: u32 = [0xA011_188E, 0xA011_1676, 0xA011_1B96],
    mdf_remove: u32 = [0xA011_1728, 0xA011_1510, 0xA011_1A30],
    ref_cyc: u32 = [0xA007_4B08, 0xA007_48F4, 0xA007_4E10],
    sta_cyc: u32 = [0xA007_4CD4, 0xA007_4AC0, 0xA007_4FDC],
    stp_cyc: u32 = [0xA007_4E64, 0xA007_4C50, 0xA007_516C],
    get_pri: u32 = [0xA007_5404, 0xA007_51F0, 0xA007_570C],
    ref_tsk: u32 = [0xA007_54E8, 0xA007_52D4, 0xA007_57F0],
    libc_memcpy: u32 = [0xA010_4FC4, 0xA010_4DAC, 0xA010_52CC],
    libc_memset: u32 = [0xA010_4FD0, 0xA010_4DB8, 0xA010_52D8],
    libc_aeabi_memset: u32 = [0xA010_4FEC, 0xA010_4DD4, 0xA010_52F4],
    libc_aeabi_memmove: u32 = [0xA010_50D0, 0xA010_4EB8, 0xA010_53D8],
    libc_aeabi_memclr: u32 = [0xA010_51A4, 0xA010_4F8C, 0xA010_54AC],
    libc_aeabi_memclr4: u32 = [0xA010_5248, 0xA010_5030, 0xA010_5550],
    ui_init_a: u32 = [0xA004_0F88, 0xA004_0D74, 0xA004_1284],
    ui_init_b: u32 = [0xA004_0F90, 0xA004_0D7C, 0xA004_128C],
    screen_post_mbox: u32 = [0xA004_2D62, 0xA004_2B4E, 0xA004_305E],
    screen_post_ret: u32 = [0xA004_2D84, 0xA004_2B70, 0xA004_3080],
    ui_dispatch: u32 = [0xA004_3448, 0xA004_3234, 0xA004_3744],
    ui_screen_id: u32 = [0xA004_3550, 0xA004_333C, 0xA004_384C],
    set_card_ready: u32 = [0xA016_82B8, 0xA016_80A0, 0xA016_858E],
    lv_active: u32 = [0xA003_4726, 0xA003_44F2, 0xA003_4A0A],
    accel_x: u32 = [0xA001_A3CE, 0xA001_A38E, 0xA001_A4D6],
    accel_y: u32 = [0xA001_A3E2, 0xA001_A3A2, 0xA001_A4EA],
    ae_state: u32 = [0xA080_0F60, 0xA080_08F8, 0xA080_3580],
    ae_set_mode: u32 = [0xA000_D18E, 0xA000_D1A2, 0xA000_D18A],
    ae_set_auto_iso_min: u32 = [0xA000_D296, 0xA000_D2AA, 0xA000_D292],
    ae_set_auto_iso_max: u32 = [0xA000_D29E, 0xA000_D2B2, 0xA000_D29A],
    ae_sync_iso: u32 = [0xA003_F5BA, 0xA003_F3A6, 0xA003_F8B6],
    ae_map_iso_idx: u32 = [0xA003_F49C, 0xA003_F288, 0xA003_F798],
    ae_sync_tv: u32 = [0xA003_EFE4, 0xA003_EDD0, 0xA003_F2E0],
    ae_sync_av: u32 = [0xA003_F0E0, 0xA003_EECC, 0xA003_F3DC],
    ae_sync_ev: u32 = [0xA003_EE9C, 0xA003_EC88, 0xA003_F198],
    ae_out_av_idx: u32 = [0xA07D_DE30, 0xA07D_D6E0, 0xA07D_E210],
    ae_out_tv_idx: u32 = [0xA07D_DE34, 0xA07D_D6E4, 0xA07D_E214],
    ae_live_exp_idx: u32 = [0xA07F_C5A8, 0xA07F_BE58, 0xA07F_C988],
    ae_gain_f32: u32 = [0xA07D_DE28, 0xA07D_D6D8, 0xA07D_E208],
    get_auto_iso_min_ui: u32 = [0xA016_F71E, 0xA016_F4FE, 0xA016_FA6A],
    get_auto_iso_max_ui: u32 = [0xA016_F776, 0xA016_F556, 0xA016_FAC2],
    get_iso_idx: u32 = [0xA016_F7CE, 0xA016_F5AE, 0xA016_FB1A],
    get_ev_idx: u32 = [0xA016_7E08, 0xA016_7BF0, 0xA016_812C],
    lv_config: u32 = [0xA003_A3B4, 0xA003_A180, 0xA003_A698],
    lv_mark_sharp_dirty: u32 = [0xA003_A48C, 0xA003_A258, 0xA003_A770],
    lv_mark_contrast_dirty: u32 = [0xA003_A49C, 0xA003_A268, 0xA003_A780],
    lv_ycap_end: u32 = [0xA003_4154, 0xA003_3F20, 0xA003_4438],
    lv_lut1024_off: usize = [0x0026_9074, 0x0026_8A14, 0x0026_9454],
    ev_osd_icon_stub: u32 = [0xA004_13AC, 0xA004_1198, 0xA004_16A8],
    get_lv_cc7: u32 = [0xA016_35E2, 0xA016_33CA, 0xA016_38EA],
    get_lv_ccn: u32 = [0xA016_35B2, 0xA016_339A, 0xA016_38BA],
    b2y_set_mat: u32 = [0xA009_C548, 0xA009_C334, 0xA009_C850],
    b2y_set_mcas: u32 = [0xA009_C600, 0xA009_C3EC, 0xA009_C908],
    b2y_set_mono: u32 = [0xA009_CF90, 0xA009_CD7C, 0xA009_D298],
    b2y_set_chroma: u32 = [0xA009_D198, 0xA009_CF84, 0xA009_D4A0],
    b2y_set_sharp_lut: u32 = [0xA009_D864, 0xA009_D650, 0xA009_DB6C],
    b2y_set_gamma: u32 = [0xA009_DB54, 0xA009_D940, 0xA009_DE5C],
    get_color_space: u32 = [0xA016_7B96, 0xA016_797E, 0xA016_7EBE],
    ipc_cmd20_end: u32 = [0xA003_62DC, 0xA003_60A8, 0xA003_65C0],
    mn_cm_site: u32 = [0xA014_8F10, 0xA014_8CF8, 0xA014_9218],
    mn_cm_end: u32 = [0xA014_8F46, 0xA014_8D2E, 0xA014_924E],
    mn_switch_setup: u32 = [0xA014_8EFC, 0xA014_8CE4, 0xA014_9204],
    mn_tag_3d: u32 = [0xA07F_84C8, 0xA07F_7D78, 0xA07F_88A8],
    mn_tag_59: u32 = [0xA07F_8A70, 0xA07F_8320, 0xA07F_8E50],
    pb_cm_parse_start: u32 = [0xA014_7ABE, 0xA014_78A6, 0xA014_7DC6],
    pb_cm_parse_end: u32 = [0xA014_7B54, 0xA014_793C, 0xA014_7E5C],
    pb_hw_jpeg_dec: u32 = [0xA005_37DC, 0xA005_35C8, 0xA005_3AD8],
    pb_open_jpeg_b: u32 = [0xA005_7F54, 0xA005_7D40, 0xA005_8250],
    pb_open_jpeg_a: u32 = [0xA005_7FFA, 0xA005_7DE6, 0xA005_82F6],
    pb_dec_init: u32 = [0xA005_80BC, 0xA005_7EA8, 0xA005_83B8],
    pb_open_image_b: u32 = [0xA005_80C4, 0xA005_7EB0, 0xA005_83C0],
    pb_open_image_a: u32 = [0xA005_812A, 0xA005_7F16, 0xA005_8426],
    dcf_dir_counts: u32 = [0xA096_2DC0, 0xA096_2758, 0xA096_53E0],
    dcf_sync_cur: u32 = [0xA011_4C04, 0xA011_49EC, 0xA011_4F0C],
    sd_mount_status: u32 = [0xA011_6C64, 0xA011_6A4C, 0xA011_6F6C],
    dcf_get_entry: u32 = [0xA013_449E, 0xA013_4286, 0xA013_47A6],
    dcf_scan_ready: u32 = [0xA014_FFFE, 0xA014_FDE6, 0xA015_0306],
    dcf_get_cur: u32 = [0xA015_3BD6, 0xA015_39BE, 0xA015_3EDE],
    dcf_get_total: u32 = [0xA015_3BF6, 0xA015_39DE, 0xA015_3EFE],
    dcf_step_next: u32 = [0xA015_3E3A, 0xA015_3C22, 0xA015_4142],
    dcf_step_prev: u32 = [0xA015_3E96, 0xA015_3C7E, 0xA015_419E],
    dcf_set_cur: u32 = [0xA015_3EFE, 0xA015_3CE6, 0xA015_4206],
    sd_free_space: u32 = [0xA015_535C, 0xA015_5144, 0xA015_5664],
    ae_set_iso_step: u32 = [0xA016_F7FE, 0xA016_F5DE, 0xA016_FB4A],
    set_cm: u32 = [0xA016_FA8E, 0xA016_F86E, 0xA016_FDDA],
    set_grid: u32 = [0xA016_81B8, 0xA016_7FA0, 0xA016_84A6],
    pb_cur_index: u32 = [0xA07F_295C, 0xA07F_220C, 0xA07F_2D3C],
    diag_log_a: u32 = [0xA010_F140, 0xA010_EF28, 0xA010_F448],
    diag_log_b: u32 = [0xA010_F160, 0xA010_EF48, 0xA010_F468],
    rec_counter_set: u32 = [0xA001_B060, 0xA001_B020, 0xA001_B168],
    rec_counter_get: u32 = [0xA001_B066, 0xA001_B026, 0xA001_B16E],
    nv_sync: u32 = [0xA014_354E, 0xA014_3336, 0xA014_3856],
    nv_busy: u32 = [0xA014_5868, 0xA014_5650, 0xA014_5B70],
    rtc_get: u32 = [0xA008_0898, 0xA008_0684, 0xA008_0BA0],
    osd_fb: u32 = [0xA004_1B13, 0xA004_18FF, 0xA004_1E0F],
    bmp_hdr: u32 = [0xA04F_2E80, 0xA04F_2820, 0xA04F_3260],
    main_entry: u32 = [0xA016_5A02, 0xA016_57EA, 0xA016_5D0A],
    mpu_icache_word: u32 = [0xA017_23A0, 0xA017_2170, 0xA017_2730],
    mpu_exec_word: u32 = [0xA017_23C0, 0xA017_2190, 0xA017_2750],
    sw28_guard_site: u32 = [0xA016_92CE, 0xA016_90B6, 0xA016_961A],
    page_template: u32 = [0xA07F_2A36, 0xA07F_22E6, 0xA07F_2E16],
    page_list: u32 = [0xA07F_2A5E, 0xA07F_230E, 0xA07F_2E3E],
    page_reset: u32 = [0xA005_8C1E, 0xA005_8A0A, 0xA005_8F1A],
    tab_geom_base: u32 = [0xA04F_3760, 0xA04F_3100, 0xA04F_3B40],
    qs_slot_gs_base: u32 = [0xA016_8716, 0xA016_84FE, 0xA016_8A04],
    qs_scroll_clamp_site: u32 = [0xA004_40BE, 0xA004_3EAA, 0xA004_43BA],
    qs_sel_clamp_site: u32 = [0xA004_3F1A, 0xA004_3D06, 0xA004_4216],
    menu_sel: u32 = [0xA004_D704, 0xA004_D4F0, 0xA004_D9FC],
    menu_sel_ret: u32 = [0xA004_D72E, 0xA004_D51A, 0xA004_DA26],
    qs_slot_icons: u32 = [0xA004_3B8A, 0xA004_3976, 0xA004_3E86],
    qs_tile_watch: u32 = [0xA004_3F76, 0xA004_3D62, 0xA004_4272],
    labels_boot_site: u32 = [0xA016_8BD6, 0xA016_89BE, 0xA016_8F22],
    disp_init_old: u32 = [0xA016_8F24, 0xA016_8D0C, 0xA016_9270],
    vector_source: u32 = [0xA07F_C36C, 0xA07F_BC1C, 0xA07F_C74C],
    mpu_init_call: u32 = [0xA016_5A04, 0xA016_57EC, 0xA016_5D0C],
    itcm_swi12_src: u32 = [0xA07F_C620, 0xA07F_BED0, 0xA07F_CA00],
    set_auto_iso_min: u32 = [0xA016_F792, 0xA016_F572, 0xA016_FADE],
    iso_next_1ev_up: u32 = [0xA003_F51E, 0xA003_F30A, 0xA003_F81A],
    update_d2_rows: u32 = [0xA004_B864, 0xA004_B650, 0xA004_BB60],
    update_d3_rows: u32 = [0xA004_CE1C, 0xA004_CC08, 0xA004_D114],
    get_committed_iso: u32 = [0xA016_8306, 0xA016_80EE, 0xA016_85DC],
    iso_idx_to_speed: u32 = [0xA000_1C0E, 0xA000_1C0E, 0xA000_1C0E],
    iso_speed_to_m5: u32 = [0xA000_1D04, 0xA000_1D04, 0xA000_1D04],
    iso_speed_to_gain: u32 = [0xA001_495C, 0xA001_491C, 0xA001_4954],
    ipc_iso_load: u32 = [0xA003_6218, 0xA003_5FE4, 0xA003_64FC],
    pb_cm_jpg_site: u32 = [0xA014_7B50, 0xA014_7938, 0xA014_7E58],
    pb_cm_x3f_site: u32 = [0xA013_30B2, 0xA013_2E9A, 0xA013_33BA],
    jpg_save1_site: u32 = [0xA014_36EE, 0xA014_34D6, 0xA014_39F6],
    jpg_save2_site: u32 = [0xA014_36F8, 0xA014_34E0, 0xA014_3A00],
    jpg_save1_fn: u32 = [0xA014_1F34, 0xA014_1D1C, 0xA014_223C],
    jpg_save2_fn: u32 = [0xA014_2188, 0xA014_1F70, 0xA014_2490],
    x3f_save_site: u32 = [0xA014_3592, 0xA014_337A, 0xA014_389A],
    x3f_save_fn: u32 = [0xA014_2324, 0xA014_210C, 0xA014_262C],
    qs_validate_site: u32 = [0xA000_EA9E, 0xA000_EAB2, 0xA000_EA9A],
    upd_validate_site: u32 = [0xA000_EC6A, 0xA000_EC7C, 0xA000_EC66],
    exif_base: u32 = [0xA07F_682C, 0xA07F_60DC, 0xA07F_6C0C],
    app1_srgb_site: u32 = [0xA014_93BE, 0xA014_91A6, 0xA014_96C6],
    app1_argb_site: u32 = [0xA014_9442, 0xA014_922A, 0xA014_974A],
    save1_pad32_site: u32 = [0xA014_2108, 0xA014_1EF0, 0xA014_2410],
    pad_align_fn: u32 = [0xA011_2308, 0xA011_20F0, 0xA011_2610],
    file_write_fn: u32 = [0xA011_21F0, 0xA011_1FD8, 0xA011_24F8],
    exif_meta_base: u32 = [0xA07F_6B6C, 0xA07F_641C, 0xA07F_6F4C],
    exif_dim_x: u32 = [0xA07F_6C88, 0xA07F_6538, 0xA07F_7068],
    exif_dim_y: u32 = [0xA07F_6C94, 0xA07F_6544, 0xA07F_7074],
    qv_black_fn: u32 = [0xA003_3860, 0xA003_362C, 0xA003_3B44],
    pb_clear_buf_fn: u32 = [0xA005_7E02, 0xA005_7BEE, 0xA005_80FE],
    pb_resize_fn: u32 = [0xA012_8720, 0xA012_8508, 0xA012_8A28],
    grid_widget_slot: u32 = [0xA07F_ABF4, 0xA07F_A4A4, 0xA07F_AFD4],
    zoom_draw_slot: u32 = [0xA07F_AD78, 0xA07F_A628, 0xA07F_B158],
    key_post_site: u32 = [0xA004_2DB6, 0xA004_2BA2, 0xA004_30B2],
    lcd_bri_base: u32 = [0xA006_1258, 0xA006_1044, 0xA006_1560],
    get_ev_f64: u32 = [0xA000_2F9F, 0xA000_2F9F, 0xA000_2F9F],
    get_ev_q16: u32 = [0xA000_2DBB, 0xA000_2DBB, 0xA000_2DBB],
    lv_osd_draw: u32 = [0xA016_C095, 0xA016_BE7D, 0xA016_C3E1],
    hw_ae_target: u32 = [0xA00C_5DB4, 0xA00C_5B9C, 0xA00C_60BC],
    timer_start: u32 = [0xA007_360C, 0xA007_33F8, 0xA007_3914],
    lv_ev_notify: u32 = [0xA017_020C, 0xA016_FFEC, 0xA017_0558],
    disp_dispatcher: u32 = [0xA004_3361, 0xA004_314D, 0xA004_365D],
    screen_stack: u32 = [0xA07D_F270, 0xA07D_EB20, 0xA07D_F650],
    expo_shadow: u32 = [0xA07F_C35D, 0xA07F_BC0D, 0xA07F_C73D],
    expo_prev: u32 = [0xA07F_C35C, 0xA07F_BC0C, 0xA07F_C73C],
    custom_state: u32 = [0xA07F_2B34, 0xA07F_23E4, 0xA07F_2F14],
    mode_pool_word: u32 = [0xA005_2690, 0xA005_247C, 0xA005_2988],
    custom_icons_pool_word: u32 = [0xA005_9CF4, 0xA005_9AE0, 0xA005_A004],
    custom_hilite_fn: u32 = [0xA004_1688, 0xA004_1474, 0xA004_1984],
    custom_box_fn: u32 = [0xA004_4D8A, 0xA004_4B76, 0xA004_5086],
    expo_program_fn: u32 = [0xA016_77F2, 0xA016_75DA, 0xA016_7AF2],
    expo_setter_fn: u32 = [0xA016_FC0C, 0xA016_F9EC, 0xA016_FF58],
    cust_scr_yes_fn: u32 = [0xA005_9C5E, 0xA005_9A4A, 0xA005_9F6E],
    slot_same_fn: u32 = [0xA016_7830, 0xA016_7618, 0xA016_7B30],
    widget_vis_word: u32 = [0xA07F_AD8E, 0xA07F_A63E, 0xA07F_B16E],
    lv_widget_draw_fn: u32 = [0xA016_BCFC, 0xA016_BAE4, 0xA016_C048],
    still_apply_sw_fn: u32 = [0xA016_9A92, 0xA016_987A, 0xA016_9DDE],
    stock_expo_menu: u32 = [0xA07E_CFFC, 0xA07E_C8AC, 0xA07E_D3DC],
    mode_scr_draw_fn: u32 = [0xA005_23F0, 0xA005_21DC, 0xA005_26E8],
    mode_scr_key_fn: u32 = [0xA005_24BE, 0xA005_22AA, 0xA005_27B6],
    cust_scr_draw_fn: u32 = [0xA005_99A4, 0xA005_9790, 0xA005_9CB4],
    key0_word: u32 = [0xA07F_B16C, 0xA07F_AA1C, 0xA07F_B54C],
    tick_fallback: u32 = [0xA07F_3EDC, 0xA07F_378C, 0xA07F_42BC],
    autoiso_p: [u32; 2] = [[0xA000_D994, 0xA000_D9D8], [0xA000_D9A2, 0xA000_D9E8], [0xA000_D98A, 0xA000_D9CE]],
    autoiso_default_q16: u32 = [0x0005_0000, 0x0005_AAAA, 0x0006_5555],
    autoiso_p_default_q16: u32 = [0x0008_AAAB, 0x0009_0000, 0x0009_AAAA],
    updater_banners: [u32; 3] = [[0xA005_FE50, 0xA005_FE70, 0xA005_FE90], [0xA005_FC3C, 0xA005_FC5C, 0xA005_FC7C], [0xA006_0158, 0xA006_0178, 0xA006_0198]],
    menu_grid: u32 = [0x37, 0x37, 0x3E],
    menu_iso_auto: u32 = [0x3E, 0x3E, 0x45],
    menu_imager_temp: u32 = [0xA3, 0xA3, 0xAA],
    menu_screenshot_ael: u32 = [0xCA, 0xCA, 0xD1],
    menu_shutter_count: u32 = [0xCB, 0xCB, 0xD2],
    menu_iso_min: u32 = [0xD2, 0xD2, 0xD9],
    menu_iso_max: u32 = [0xD3, 0xD3, 0xDA],
    menu_qs_slot0: u32 = [0xE5, 0xE5, 0xEC],
    shared_literal: (u32, u32) = [(0xA004_D5E4, 0xA07E_F71C), (0xA004_D3D0, 0xA07E_EFCC), (0xA004_D8DC, 0xA07E_FAFC)],
    live_screens: (u32, u32) = [(0xA005_E558, 0xA005_F3B4), (0xA005_E344, 0xA005_F1A0), (0xA005_E868, 0xA005_F6C4)],
    live_vtable: (u32, u32) = [(0xA07D_F348, 0xA07D_F35C), (0xA07D_EBF8, 0xA07D_EC0C), (0xA07D_F728, 0xA07D_F73C)],
    dead_screen_slots: (u32, u32) = [(0xA07D_F2FC, 0xA07D_F340), (0xA07D_EBAC, 0xA07D_EBF0), (0xA07D_F6DC, 0xA07D_F720)],
    code_cave: (u32, u32) = [(0xA005_9F64, 0xA005_DB38), (0xA005_9D50, 0xA005_D924), (0xA005_A274, 0xA005_DE48)],
    reclaimed_menu: (u32, u32) = [(0xA07E_D11C, 0xA07E_E35C), (0xA07E_C9CC, 0xA07E_DC0C), (0xA07E_D4FC, 0xA07E_E73C)],
    lv_dirty: (u32, u32) = [(0xA07B_1AE8, 0xA07B_1AEC), (0xA07B_1398, 0xA07B_139C), (0xA07B_1EC8, 0xA07B_1ECC)],
    page_group_sites: [u32; 6] = [
        [0xA005_8330, 0xA005_8358, 0xA005_8418, 0xA005_84DA, 0xA005_851C, 0xA005_86FC],
        [0xA005_811C, 0xA005_8144, 0xA005_8204, 0xA005_82C6, 0xA005_8308, 0xA005_84E8],
        [0xA005_862C, 0xA005_8654, 0xA005_8714, 0xA005_87D6, 0xA005_8818, 0xA005_89F8],
    ],
    menu_step_sites: [u32; 6] = [
        [0xA005_865E, 0xA005_8668, 0xA005_889E, 0xA005_88B4, 0xA005_8930, 0xA005_8948],
        [0xA005_844A, 0xA005_8454, 0xA005_868A, 0xA005_86A0, 0xA005_871C, 0xA005_8734],
        [0xA005_895A, 0xA005_8964, 0xA005_8B9A, 0xA005_8BB0, 0xA005_8C2C, 0xA005_8C44],
    ],
    pb_menu_slice: (u32, u32) = [(0xA005_8A0C, 0xA005_8A42), (0xA005_87F8, 0xA005_882E), (0xA005_8D08, 0xA005_8D3E)],
    exif_dim_slice: (u32, u32) = [(0xA014_84F0, 0xA014_8502), (0xA014_82D8, 0xA014_82EA), (0xA014_87F8, 0xA014_880A)],
    qv_crop_sites: [u32; 2] = [[0xA003_500A, 0xA016_62EC], [0xA003_4DD6, 0xA016_60D4], [0xA003_52EE, 0xA016_65F4]],
    lv_duotone_sites: [u32; 3] = [[0xA016_63F4, 0xA016_654C, 0xA016_6626], [0xA016_61DC, 0xA016_6334, 0xA016_640E], [0xA016_66FC, 0xA016_6854, 0xA016_692E]],
    idle_wfi_site: u32 = [0xA017_2B4C, 0xA017_291C, 0xA017_2EDC],
    idle_wfi_old: u32 = [0xA00E_C480, 0xA00E_C268, 0xA00E_C788],
    usb_msc_cfg_len: u32 = [0xA056_1466, 0xA056_0E06, 0xA056_1846],
    usb_msc_oth_len: u32 = [0xA056_1472, 0xA056_0E12, 0xA056_1852],
    usb_msc_nep: u32 = [0xA056_14A4, 0xA056_0E44, 0xA056_1884],
    usb_msc_fsin_int: u32 = [0xA056_14BE, 0xA056_0E5E, 0xA056_189E],
    usb_msc_hsin_int: u32 = [0xA056_14EE, 0xA056_0E8E, 0xA056_18CE],
    usb_msc_hsout_int: u32 = [0xA056_14FE, 0xA056_0E9E, 0xA056_18DE],
    usb_msc_ep3_ptrs: [u32; 4] = [
        [0xA07F_37A8, 0xA07F_37C0, 0xA07F_37D8, 0xA07F_37F0],
        [0xA07F_3058, 0xA07F_3070, 0xA07F_3088, 0xA07F_30A0],
        [0xA07F_3B88, 0xA07F_3BA0, 0xA07F_3BB8, 0xA07F_3BD0],
    ],
    usb_scsi_def_bl: u32 = [0xA00F_CD9C, 0xA00F_CB84, 0xA00F_D0A4],
    usb_scsi_def_fn: u32 = [0xA00F_CAA6, 0xA00F_C88E, 0xA00F_CDAE],
    usb_scsi_prev_vt: u32 = [0xA07F_4524, 0xA07F_3DD4, 0xA07F_4904],
    usb_scsi_prev_fn: u32 = [0xA00F_C58B, 0xA00F_C373, 0xA00F_C893],
    usb_lun_base: u32 = [0xA07F_A110, 0xA07F_99C0, 0xA07F_A4F0],
    usb_desc_base: u32 = [0xA056_0E4C, 0xA056_07EC, 0xA056_122C],
    usb_ptp_fsin_int: u32 = [0xA056_14C6, 0xA056_0E66, 0xA056_18A6],
    usb_ptp_fsout_int: u32 = [0xA056_14D6, 0xA056_0E76, 0xA056_18B6],
    usb_ptp_hsin_int: u32 = [0xA056_14F6, 0xA056_0E96, 0xA056_18D6],
    read_boot_keys: u32 = [0xA016_DD98, 0xA016_DB78, 0xA016_E0E4],
    adc_read: u32 = [0xA010_F79E, 0xA010_F586, 0xA010_FAA6],
    usb_mode_bl: u32 = [0xA016_91A8, 0xA016_8F90, 0xA016_94F4],
    usb_get_mode_fn: u32 = [0xA016_76F0, 0xA016_74D8, 0xA016_79F2],
    usb_mode1_arg: u32 = [0xA016_920C, 0xA016_8FF4, 0xA016_9558],
    usb_ep0_cls_fn: u32 = [0xA006_9B60, 0xA006_994C, 0xA006_9E68],
    usb_ep0_cls_bls: [u32; 3] = [[0xA006_7B4A, 0xA006_80F0, 0xA006_8150], [0xA006_7936, 0xA006_7EDC, 0xA006_7F3C], [0xA006_7E52, 0xA006_83F8, 0xA006_8458]],
    usb_class_state: u32 = [0xA07F_3700, 0xA07F_2FB0, 0xA07F_3AE0],
    usb_rst_ptp_chk: u32 = [0xA006_9D10, 0xA006_9AFC, 0xA006_A018],
    usb_disc_ptp_chk: u32 = [0xA006_9DC4, 0xA006_9BB0, 0xA006_A0CC],
    usb_ptp_reset_fn: u32 = [0xA013_CD8A, 0xA013_CB72, 0xA013_D092],
    usb_ptp_state: u32 = [0xA07F_9FB8, 0xA07F_9868, 0xA07F_A398],
    usb_ptp_gno_bl: u32 = [0xA013_E9E0, 0xA013_E7C8, 0xA013_ECE8],
    usb_ptp_gno_fn: u32 = [0xA013_E6CA, 0xA013_E4B2, 0xA013_E9D2],
    usb_ptp_goh_bl: u32 = [0xA013_E9E6, 0xA013_E7CE, 0xA013_ECEE],
    usb_ptp_goh_fn: u32 = [0xA013_E626, 0xA013_E40E, 0xA013_E92E],
    usb_ptp_goi_bl: u32 = [0xA013_E9F6, 0xA013_E7DE, 0xA013_ECFE],
    usb_ptp_goi_fn: u32 = [0xA013_E476, 0xA013_E25E, 0xA013_E77E],
    usb_ptp_goi_send_bl: u32 = [0xA013_DA3C, 0xA013_D824, 0xA013_DD44],
    usb_ptp_gpo_first_bl: u32 = [0xA013_DE86, 0xA013_DC6E, 0xA013_E18E],
    usb_ptp_chunk_fn: u32 = [0xA013_D3CC, 0xA013_D1B4, 0xA013_D6D4],
    usb_ptp_gpo_chunk_sh: u32 = [0xA013_DEAA, 0xA013_DC92, 0xA013_E1B2],
    usb_ptp_gdi_bl: u32 = [0xA013_E9C2, 0xA013_E7AA, 0xA013_ECCA],
    usb_ptp_gdi_fn: u32 = [0xA013_E848, 0xA013_E630, 0xA013_EB50],
    usb_ptp_gsi_bl: u32 = [0xA013_E9DA, 0xA013_E7C2, 0xA013_ECE2],
    usb_ptp_gsi_fn: u32 = [0xA013_E752, 0xA013_E53A, 0xA013_EA5A],
    usb_ptp_def_bl: u32 = [0xA013_EA82, 0xA013_E86A, 0xA013_ED8A],
    usb_ptp_def_fn: u32 = [0xA013_D3A2, 0xA013_D18A, 0xA013_D6AA],
    usb_ptp_send_data: u32 = [0xA013_C9FA, 0xA013_C7E2, 0xA013_CD02],
    usb_ptp_send_resp: u32 = [0xA013_CC82, 0xA013_CA6A, 0xA013_CF8A],
    usb_ptp_send_resp_ex: u32 = [0xA013_CB6C, 0xA013_C954, 0xA013_CE74],
    usb_dcf_select: u32 = [0xA011_4C04, 0xA011_49EC, 0xA011_4F0C],
    usb_dcf_get_path: u32 = [0xA011_49EA, 0xA011_47D2, 0xA011_4CF2],
    usb_ptp_disk_init: u32 = [0xA00B_6CAC, 0xA00B_6A98, 0xA00B_6FB4],
    usb_ptp_disk_stat: u32 = [0xA00B_6C3C, 0xA00B_6A28, 0xA00B_6F44],
    usb_cable_fn: u32 = [0xA016_DF00, 0xA016_DCE0, 0xA016_E24C],
    usb_cable_bl: u32 = [0xA016_DFBC, 0xA016_DD9C, 0xA016_E308],
    av_cable_fn: u32 = [0xA016_DF64, 0xA016_DD44, 0xA016_E2B0],
    av_cable_bl: u32 = [0xA016_DFEC, 0xA016_DDCC, 0xA016_E338],
    usb_vbus_fn: u32 = [0xA006_9DEC, 0xA006_9BD8, 0xA006_A0F4],
    usb_vbus_bls: [u32; 3] = [[0xA006_7CA2, 0xA006_84D8, 0xA013_891E], [0xA006_7A8E, 0xA006_82C4, 0xA013_8706], [0xA006_7FAA, 0xA006_87E0, 0xA013_8C26]],
    pb_hires_sites: [u32; 2] = [[0xA005_2B92, 0xA005_41B2], [0xA005_297E, 0xA005_3F9E], [0xA005_2E8E, 0xA005_44AE]],
    grid_draw_sites: [u32; 2] = [[0xA016_C920, 0xA004_C7C2], [0xA016_C708, 0xA004_C5AE], [0xA016_CC6C, 0xA004_CABA]],
    lcd_bri_sites: [u32; 2] = [[0xA016_8DD2, 0xA016_8DFE], [0xA016_8BBA, 0xA016_8BE6], [0xA016_911E, 0xA016_914A]],
    af_box_save_site: u32 = [0xA004_C816, 0xA004_C602, 0xA004_CB0E],
    argb_clear_site: u32 = [0xA004_1C88, 0xA004_1A74, 0xA004_1F84],
    qs_key_hook: u32 = [0xA004_45BE, 0xA004_43AA, 0xA004_48BA],
    qs_close_hook: u32 = [0xA004_45D0, 0xA004_43BC, 0xA004_48CC],
    qs_draw_open: u32 = [0xA004_467C, 0xA004_4468, 0xA004_4978],
    qs_draw_hook: u32 = [0xA004_44CC, 0xA004_42B8, 0xA004_47C8],
    pic_base: u32 = [0xA006_1B1E, 0xA006_190A, 0xA006_1E26],
    pic_state: u32 = [0xA07F_32CC, 0xA07F_2B7C, 0xA07F_36AC],
    pic_bg_rect: u32 = [0xA04F_3CCC, 0xA04F_366C, 0xA04F_40AC],
    ipc_fx23_site: u32 = [0xA003_6388, 0xA003_6154, 0xA003_666C],
    ipc_cmd20_len_sites: [u32; 4] = [
        [0xA001_E150, 0xA001_E15C, 0xA001_E166, 0xA001_E168],
        [0xA001_DF80, 0xA001_DF8C, 0xA001_DF96, 0xA001_DF98],
        [0xA001_E434, 0xA001_E440, 0xA001_E44A, 0xA001_E44C],
    ],
    af_limit: Option<AfLimitMap> = [
        Some(AfLimitMap {
        menu_on_extra: 0xA07E_F8B8,
        screen_1c_poster: 0xA004_2E0D,
        get_af_near: 0xA016_8A3F,
        get_af_far: 0xA016_8A53,
        near_hook: 0xA016_8A40,
        far_hook: 0xA016_8A56,
        focus_expect: 0xA016_7EE0,
        mfd_pulse: -516,
        mfd_str: "0.20m/0.66ft",
        }),
        Some(AfLimitMap {
        menu_on_extra: 0xA07E_F168,
        screen_1c_poster: 0xA004_2BF9,
        get_af_near: 0xA016_8827,
        get_af_far: 0xA016_883B,
        near_hook: 0xA016_8828,
        far_hook: 0xA016_883E,
        focus_expect: 0xA016_7CC8,
        mfd_pulse: -691,
        mfd_str: "0.28m/0.92ft",
        }),
        None,
    ],
    focus: FocusMap = [
        FocusMap {
        mf_spot_state: 0xA07A_FB50,
        mf_spot_st2_ev2: 0xA07A_FB94,
        mf_spot_st2_ev4: 0xA07A_FB9C,
        mf_spot_st2_ev3: 0xA002_0464,
        mf_ring_count: 0xA07A_FA3C,
        wid07_key_site: 0xA07F_AB14,
        wid07_clr_site: 0xA07F_AB18,
        wid07_draw_hook: 0xA016_D09C,
        lv_av_ram: 0xA07D_DE30,
        s2_rls_hook: 0xA001_F6EC,
        temp_wake_sites: [0xA001_9BD8, 0xA001_F24A, 0xA001_F2B4, 0xA004_0A78, 0xA016_E8E0],
        focal_mm: 19,
        hard_near: -649,
        hard_far: 133,
        k_fast: 8,
        k_med: 4,
        k_fine: 2,
        },
        FocusMap {
        mf_spot_state: 0xA07A_F400,
        mf_spot_st2_ev2: 0xA07A_F444,
        mf_spot_st2_ev4: 0xA07A_F44C,
        mf_spot_st2_ev3: 0xA002_023C,
        mf_ring_count: 0xA07A_F2F4,
        wid07_key_site: 0xA07F_A3C4,
        wid07_clr_site: 0xA07F_A3C8,
        wid07_draw_hook: 0xA016_CE7C,
        lv_av_ram: 0xA07D_D6E0,
        s2_rls_hook: 0xA001_F51C,
        temp_wake_sites: [0xA001_9B98, 0xA001_F07A, 0xA001_F0E4, 0xA004_0864, 0xA016_E6C0],
        focal_mm: 30,
        hard_near: -781,
        hard_far: 90,
        k_fast: 10,
        k_med: 5,
        k_fine: 2,
        },
        FocusMap {
        mf_spot_state: 0xA07A_FF30,
        mf_spot_st2_ev2: 0xA07A_FF74,
        mf_spot_st2_ev4: 0xA07A_FF7C,
        mf_spot_st2_ev3: 0xA002_0748,
        mf_ring_count: 0xA07A_FE1C,
        wid07_key_site: 0xA07F_AEF4,
        wid07_clr_site: 0xA07F_AEF8,
        wid07_draw_hook: 0xA016_D3E0,
        lv_av_ram: 0xA07D_E210,
        s2_rls_hook: 0xA001_F9D0,
        temp_wake_sites: [0xA001_9CE0, 0xA001_F52E, 0xA001_F598, 0xA004_0D74, 0xA016_EC2C],
        focal_mm: 50,
        hard_near: -2355,
        hard_far: 150,
        k_fast: 24,
        k_med: 10,
        k_fine: 3,
        },
    ],
    hdr_words: (u32, u32) = [(0xA07D_DE70, 0xA07D_DE78), (0xA07D_D720, 0xA07D_D728), (0xA07D_E250, 0xA07D_E258)],
    custom_hooks: [(u32, &'static str); 13] = [
        [
        (0xA005_9C92, "slot_save"),
        (0xA016_7834, "slot_ptr"),
        (0xA016_FC4E, "expo_switch_hook"),
        (0xA016_77FA, "program_hook"),
        (0xA016_8BDA, "expo_boot_reload"),
        (0xA016_AA14, "expo_mode_c1"),
        (0xA016_9A9C, "expo_mode_c1"),
        (0xA016_BD00, "expo_mode_c1"),
        (0xA016_BE3E, "widget_icon"),
        (0xA016_BDD2, "widget_slot_same"),
        (0xA004_037C, "nv_load_copy"),
        (0xA004_03FA, "nv_flush_write"),
        (0xA016_7796, "nv_reset_copy"),
        ],
        [
        (0xA005_9A7E, "slot_save"),
        (0xA016_761C, "slot_ptr"),
        (0xA016_FA2E, "expo_switch_hook"),
        (0xA016_75E2, "program_hook"),
        (0xA016_89C2, "expo_boot_reload"),
        (0xA016_A7FC, "expo_mode_c1"),
        (0xA016_9884, "expo_mode_c1"),
        (0xA016_BAE8, "expo_mode_c1"),
        (0xA016_BC26, "widget_icon"),
        (0xA016_BBBA, "widget_slot_same"),
        (0xA004_0168, "nv_load_copy"),
        (0xA004_01E6, "nv_flush_write"),
        (0xA016_757E, "nv_reset_copy"),
        ],
        [
        (0xA005_9FA2, "slot_save"),
        (0xA016_7B34, "slot_ptr"),
        (0xA016_FF9A, "expo_switch_hook"),
        (0xA016_7AFA, "program_hook"),
        (0xA016_8F26, "expo_boot_reload"),
        (0xA016_AD60, "expo_mode_c1"),
        (0xA016_9DE8, "expo_mode_c1"),
        (0xA016_C04C, "expo_mode_c1"),
        (0xA016_C18A, "widget_icon"),
        (0xA016_C11E, "widget_slot_same"),
        (0xA004_0678, "nv_load_copy"),
        (0xA004_06F6, "nv_flush_write"),
        (0xA016_7A96, "nv_reset_copy"),
        ],
    ],
    custom_halfs: [(u32, u16); 13] = [
        [
        (0xA005_24B6, 0x2C0A),
        (0xA005_2500, 0x2109),
        (0xA005_2556, 0x2109),
        (0xA005_25C0, 0x280A),
        (0xA005_2422, 0x2082),
        (0xA005_2424, 0x0080),
        (0xA005_9AAC, 0x4991),
        (0xA005_9B28, 0x4872),
        (0xA005_9B08, 0x2C05),
        (0xA005_9BF8, 0x2104),
        (0xA005_9C16, 0x2104),
        (0xA016_783A, 0x38FF),
        (0xA016_7840, 0x3895),
        ],
        [
        (0xA005_22A2, 0x2C0A),
        (0xA005_22EC, 0x2109),
        (0xA005_2342, 0x2109),
        (0xA005_23AC, 0x280A),
        (0xA005_220E, 0x2082),
        (0xA005_2210, 0x0080),
        (0xA005_9898, 0x4991),
        (0xA005_9914, 0x4872),
        (0xA005_98F4, 0x2C05),
        (0xA005_99E4, 0x2104),
        (0xA005_9A02, 0x2104),
        (0xA016_7622, 0x38FF),
        (0xA016_7628, 0x3895),
        ],
        [
        (0xA005_27AE, 0x2C0A),
        (0xA005_27F8, 0x2109),
        (0xA005_284E, 0x2109),
        (0xA005_28B8, 0x280A),
        (0xA005_271A, 0x2082),
        (0xA005_271C, 0x0080),
        (0xA005_9DBC, 0x4991),
        (0xA005_9E38, 0x4872),
        (0xA005_9E18, 0x2C05),
        (0xA005_9F08, 0x2104),
        (0xA005_9F26, 0x2104),
        (0xA016_7B3A, 0x38FF),
        (0xA016_7B40, 0x3895),
        ],
    ],
    custom_stubs: [(&'static str, u32, Option<u32>); 18] = [
        [
        ("prog_set", 0xA016_FA3E, None),
        ("f_1CEDE", 0xA001_D0AE, None),
        ("f_403EE", 0xA004_0602, None),
        ("f_7B42", 0xA016_7D5A, None),
        ("apply", 0xA016_FB82, None),
        ("still", 0xA003_DC0E, None),
        ("movie", 0xA003_EA6E, None),
        ("f_80FA", 0xA016_8312, Some(0)),
        ("f_809A", 0xA016_82B2, Some(1)),
        ("f_37C68", 0xA003_7E9C, None),
        ("text", 0xA004_1AC2, None),
        ("f_4BB98", 0xA004_BDAC, None),
        ("redraw", 0xA005_2680, None),
        ("f_4190E", 0xA004_1B22, None),
        ("f_41B48", 0xA004_1D5C, None),
        ("close", 0xA004_2D94, None),
        ("f_3E78C", 0xA003_E9A0, Some(0)),
        ("f_3F418", 0xA003_F62C, Some(0)),
        ],
        [
        ("prog_set", 0xA016_F81E, None),
        ("f_1CEDE", 0xA001_CEDE, None),
        ("f_403EE", 0xA004_03EE, None),
        ("f_7B42", 0xA016_7B42, None),
        ("apply", 0xA016_F962, None),
        ("still", 0xA003_D9FA, None),
        ("movie", 0xA003_E85A, None),
        ("f_80FA", 0xA016_80FA, Some(0)),
        ("f_809A", 0xA016_809A, Some(1)),
        ("f_37C68", 0xA003_7C68, None),
        ("text", 0xA004_18AE, None),
        ("f_4BB98", 0xA004_BB98, None),
        ("redraw", 0xA005_246C, None),
        ("f_4190E", 0xA004_190E, None),
        ("f_41B48", 0xA004_1B48, None),
        ("close", 0xA004_2B80, None),
        ("f_3E78C", 0xA003_E78C, Some(0)),
        ("f_3F418", 0xA003_F418, Some(0)),
        ],
        [
        ("prog_set", 0xA016_FD8A, None),
        ("f_1CEDE", 0xA001_D392, None),
        ("f_403EE", 0xA004_08FE, None),
        ("f_7B42", 0xA016_807E, None),
        ("apply", 0xA016_FECE, None),
        ("still", 0xA003_DF0A, None),
        ("movie", 0xA003_ED6A, None),
        ("f_80FA", 0xA016_85E8, Some(0)),
        ("f_809A", 0xA016_8588, Some(1)),
        ("f_37C68", 0xA003_8180, None),
        ("text", 0xA004_1DBE, None),
        ("f_4BB98", 0xA004_C0A8, None),
        ("redraw", 0xA005_2978, None),
        ("f_4190E", 0xA004_1E1E, None),
        ("f_41B48", 0xA004_2058, None),
        ("close", 0xA004_3090, None),
        ("f_3E78C", 0xA003_EC9C, Some(0)),
        ("f_3F418", 0xA003_F928, Some(0)),
        ],
    ],
    widget_vis_slice: (u32, u32) = [(0xA016_AA14, 0xA016_AA32), (0xA016_A7FC, 0xA016_A81A), (0xA016_AD60, 0xA016_AD7E)],
    mode_scr_open_slice: (u32, u32) = [(0xA005_25A2, 0xA005_25C6), (0xA005_238E, 0xA005_23B2), (0xA005_289A, 0xA005_28BE)],
    names: &'static [(u32, &'static str)] = [DP1M_NAMES, DP2M_NAMES, DP3M_NAMES],
    upd_state: u32 = [0xA07F_2F3A, 0xA07F_27EA, 0xA07F_331A],
    img_state: u32 = [0xA080_75B8, 0xA080_6F50, 0xA080_9BD8],
    clk_state: u32 = [0xA080_7938, 0xA080_72D0, 0xA080_9F58],
    power_mgr: u32 = [0xA07D_DE9C, 0xA07D_D74C, 0xA07D_E27C],
    fpga_mirror: u32 = [0xA080_74B8, 0xA080_6E50, 0xA080_9AD8],
    fpga_clients: u32 = [0xA07A_EB26, 0xA07A_E3DE, 0xA07A_EF06],
    dark_cache: u32 = [0xA07B_0F7C, 0xA07B_082C, 0xA07B_135C],
    rec_refcnt: u32 = [0xA07F_40E0, 0xA07F_3990, 0xA07F_44C0],
}

pub const fn for_model(model: CameraModel) -> &'static StockMap {
    match model {
        CameraModel::Dp1m => &DP1M,
        CameraModel::Dp2m => &DP2M,
        CameraModel::Dp3m => &DP3M,
    }
}

/// seed ITCM w/ stock vectors & run `dp2m_itcm_boot` when `s.mpu_init_call` is patched to Thumb `BL`
pub fn boot_itcm(cpu: &mut crate::arm9::Cpu, s3: &[u8], s: &StockMap, sp: u32) {
    let vec_off = (s.vector_source - crate::arm9::SDRAM_BASE) as usize;
    cpu.write_bytes(0, &s3[vec_off..vec_off + 0x338]);
    let hw1 = cpu.r16_be(s.mpu_init_call);
    let hw2 = cpu.r16_be(s.mpu_init_call + 2);
    if let Some(target) = crate::image::decode_thumb_bl(s.mpu_init_call, hw1, hw2) {
        cpu.call(target | 1, &[], &[], sp, 2_000_000)
            .expect("dp2m_itcm_boot failed");
    }
}
