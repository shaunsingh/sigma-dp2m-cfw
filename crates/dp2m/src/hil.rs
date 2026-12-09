//! automated multi-camera HIL runner (`dp2m cam hil`) & `dp2m-hil-v1` JSON telemetry ledger

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dp2m_emu::image::CameraModel;

use crate::cam::{
    decode_fw_upd_err, parse_fw_upd_state, parse_u32_or_sym, ptp_resp_name, BridgeInfo, CamSession, PTP_OK,
};
use crate::{read, write, Args, CliError};

pub(crate) const HIL_USAGE: &str = "usage: dp2m cam hil [--profile readonly|smoke|fpga|peaking] [--json <out.json>] \
[--baseline <base.json>] [--syms <m6m.syms>] [--expect-model dp1m|dp2m|dp3m] [--expect-ver <M.mm>] \
[--min-bat <mV>] [--max-temp <C>] [--interactive] [--device <name>]";

/// canonical JSON ledger schema identifier
pub const HIL_SCHEMA_V1: &str = "dp2m-hil-v1";

/// stock dark-frame cache exposure cutoff in microseconds (2.5 s, verified on DP1M/DP2M/DP3M)
pub const DARK_CACHE_CUTOFF_US: u32 = 0x0026_25A0;

/// model-invariant Milbeaut M-6M SoC MMIO addresses (verified across DP1M/DP2M/DP3M)
pub const MMIO_CLKSTOP_120: u32 = 0x9000_0120;
pub const MMIO_CLKSTOP_12C: u32 = 0x9000_012C;
pub const MMIO_GPIO_LED: u32 = 0x9000_100C;
pub const MMIO_GPIO_FPGA_ACK: u32 = 0x9000_1010;
pub const MMIO_GPIO_VTT: u32 = 0x9000_1020;
pub const MMIO_GPIO_F20_PWR: u32 = 0x9000_1028;
pub const MMIO_GPIO_FPGA_SUSP: u32 = 0x9000_1034;
pub const MMIO_IM_B2Y_HIST: u32 = 0x6002_F000;
pub const MMIO_IM_MBCH: u32 = 0x6009_0000;
pub const MMIO_IM_REC0: u32 = 0x600B_0000;
pub const MMIO_IM_REC1: u32 = 0x600C_0000;
pub const MMIO_IM_DISP: u32 = 0x600D_0000;
pub const MMIO_IM_VLD_WARN: u32 = 0x600D_0030;

const FPGA_REG_COUNT: usize = 0xF4;
const F20_REG_COUNT: usize = 0xFB;
const CS_STRUCT_SIZE: u32 = 0x1B0;

const NV_EXIF_META_MAX: u8 = 0x8F;
const NV_EXTRA_FX_MAX: u8 = 0xF3;

/// hard battery floor that no `--min-bat` override may go below (mV)
pub const BAT_FLOOR_MV: u32 = 3200;
/// readonly runs between the floor and this level get a warning row (mV)
pub const BAT_WARN_MV: u32 = 3450;
/// default floor for profiles that drive the UI or run longer (mV)
pub const BAT_ACTIVE_MV: u32 = 3650;
/// live-view sag floor accepted when the gas gauge reports SOC above `SOC_LEVEL4_PCT` (mV)
pub const BAT_LV_SAG_MV: u32 = 3400;
/// stock FW Update screen 0x3B gate (DP2M `0xA004_0CE0` / `0xA005_FD6A`): SOC > 60% = level 4, 3 bars
pub const SOC_LEVEL4_PCT: u8 = 60;
/// imager temperature ceiling (C); `--max-temp` may only tighten it
pub const DEFAULT_MAX_TEMP_C: i32 = 55;

/// `dp2m cam hil` process exit status (0 = PASS, 1 = FAIL or runtime error)
pub const HIL_EXIT_FAIL: u8 = 1;
pub const HIL_EXIT_DIFF: u8 = 2;
pub const HIL_EXIT_PREFLIGHT: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HilProfile {
    Readonly,
    Smoke,
    Fpga,
    Peaking,
}

impl HilProfile {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "readonly" => Ok(Self::Readonly),
            "smoke" => Ok(Self::Smoke),
            "fpga" => Ok(Self::Fpga),
            "peaking" => Ok(Self::Peaking),
            _ => Err(format!("unknown HIL profile '{s}' (expected readonly|smoke|fpga|peaking)")),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Readonly => "readonly",
            Self::Smoke => "smoke",
            Self::Fpga => "fpga",
            Self::Peaking => "peaking",
        }
    }

    pub const fn default_min_bat_mv(self, interactive: bool) -> u32 {
        match self {
            Self::Smoke => BAT_ACTIVE_MV,
            Self::Readonly | Self::Fpga | Self::Peaking => {
                if interactive {
                    BAT_ACTIVE_MV
                } else {
                    BAT_FLOOR_MV
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct HilOpts {
    pub profile: HilProfile,
    pub json_out: Option<PathBuf>,
    pub baseline: Option<PathBuf>,
    pub syms: Option<PathBuf>,
    pub expect_model: Option<CameraModel>,
    pub expect_ver: Option<String>,
    pub min_bat_mv: Option<u32>,
    pub max_temp_c: i32,
    pub interactive: bool,
}

impl Default for HilOpts {
    fn default() -> Self {
        Self {
            profile: HilProfile::Readonly,
            json_out: None,
            baseline: None,
            syms: None,
            expect_model: None,
            expect_ver: None,
            min_bat_mv: None,
            max_temp_c: DEFAULT_MAX_TEMP_C,
            interactive: false,
        }
    }
}

fn parse_expect_model(s: &str) -> Result<CameraModel, String> {
    match s.to_ascii_lowercase().as_str() {
        "dp1m" => Ok(CameraModel::Dp1m),
        "dp2m" => Ok(CameraModel::Dp2m),
        "dp3m" => Ok(CameraModel::Dp3m),
        _ => Err(format!("unknown --expect-model '{s}' (expected dp1m|dp2m|dp3m)")),
    }
}

/// parse `dp2m cam hil` flags into (device filter, options) without touching USB
pub(crate) fn parse_hil_args(args: &[String]) -> Result<(String, HilOpts), String> {
    let a = Args::parse(
        args,
        &[
            "--device",
            "--profile",
            "--json",
            "--baseline",
            "--syms",
            "--expect-model",
            "--expect-ver",
            "--min-bat",
            "--max-temp",
        ],
        &["--interactive"],
    )?;
    if let Some(p) = a.positional.first() {
        return Err(format!("unexpected argument '{p}'\n{HIL_USAGE}"));
    }
    let profile = a.value("--profile").map_or(Ok(HilProfile::Readonly), HilProfile::parse)?;
    let expect_model = a.value("--expect-model").map(parse_expect_model).transpose()?;
    let expect_ver = a.value("--expect-ver").map(str::to_owned);
    if let Some(v) = &expect_ver {
        let b = v.as_bytes();
        if !(b.len() == 4 && b[0].is_ascii_digit() && b[1] == b'.' && b[2].is_ascii_digit() && b[3].is_ascii_digit()) {
            return Err(format!("invalid --expect-ver '{v}' (expected M.mm, e.g. 1.05)"));
        }
    }
    let min_bat_mv = a
        .value("--min-bat")
        .map(|v| v.parse::<u32>().map_err(|_| format!("invalid --min-bat '{v}'")))
        .transpose()?;
    if let Some(mv) = min_bat_mv
        && mv < BAT_FLOOR_MV
    {
        return Err(format!("--min-bat {mv} mV is below the {BAT_FLOOR_MV} mV hard floor"));
    }
    let max_temp_c: i32 = a.get("--max-temp", DEFAULT_MAX_TEMP_C)?;
    if !(-99..=DEFAULT_MAX_TEMP_C).contains(&max_temp_c) {
        return Err(format!("--max-temp {max_temp_c} C outside -99..={DEFAULT_MAX_TEMP_C} C (may only tighten)"));
    }
    let opts = HilOpts {
        profile,
        json_out: a.path("--json"),
        baseline: a.path("--baseline"),
        syms: a.path("--syms"),
        expect_model,
        expect_ver,
        min_bat_mv,
        max_temp_c,
        interactive: a.has("--interactive"),
    };
    Ok((a.value("--device").unwrap_or("").to_owned(), opts))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HilModelSpec {
    pub model: CameraModel,
    pub model_digit: u8,
    pub nv_block: u32,
    pub upd_state: u32,
    pub img_state: u32,
    pub clk_state: u32,
    pub clkstop_12c: u32,
    pub clkstop_120: u32,
    pub gpio_led: u32,
    pub gpio_fpga_susp: u32,
    pub gpio_fpga_ack: u32,
    pub gpio_vtt: u32,
    pub gpio_f20_pwr: u32,
    pub power_mgr: u32,
    pub fpga_mirror: Option<u32>,
    pub fpga_clients: Option<u32>,
    pub dark_cache: Option<u32>,
    pub rec_refcnt: Option<u32>,
}

/// DP1M V1.04 HIL addresses verified from `data/ref/DP1MV104.bin` S3 ROM literal pools:
/// - `fpga_mirror` 0xA080_74B8 @ 0xA001_5C80 / 0xA001_5F68
/// - `fpga_clients` 0xA07A_EB26 @ 0xA001_2298 / 0xA001_3D8C
/// - `dark_cache` 0xA07B_0F7C @ 0xA003_5510 (cutoff 0x0026_25A0 @ 0xA003_5514)
/// - `rec_refcnt` 0xA07F_40E0 @ 0xA00A_7B8C / 0xA00A_8F18
/// - `power_mgr` 0xA07D_DE9C (BQ27xxx SOC/OCV/load mirror)
const HIL_DP1M: HilModelSpec = HilModelSpec {
    model: CameraModel::Dp1m,
    model_digit: b'1',
    nv_block: 0xA093_9CEC,
    upd_state: 0xA07F_2F3A,
    img_state: 0xA080_75B8,
    clk_state: 0xA080_7938,
    clkstop_12c: MMIO_CLKSTOP_12C,
    clkstop_120: MMIO_CLKSTOP_120,
    gpio_led: MMIO_GPIO_LED,
    gpio_fpga_susp: MMIO_GPIO_FPGA_SUSP,
    gpio_fpga_ack: MMIO_GPIO_FPGA_ACK,
    gpio_vtt: MMIO_GPIO_VTT,
    gpio_f20_pwr: MMIO_GPIO_F20_PWR,
    power_mgr: 0xA07D_DE9C,
    fpga_mirror: Some(0xA080_74B8),
    fpga_clients: Some(0xA07A_EB26),
    dark_cache: Some(0xA07B_0F7C),
    rec_refcnt: Some(0xA07F_40E0),
};

/// DP2M V1.05 HIL addresses verified from `data/DP2MV105.bin` S3 ROM literal pools & live silicon:
/// - `fpga_mirror` 0xA080_6E50 @ 0xA001_5C40 / 0xA001_5F28
/// - `fpga_clients` 0xA07A_E3DE @ 0xA001_2258 / 0xA001_3D4C
/// - `dark_cache` 0xA07B_082C @ 0xA003_52DC (cutoff 0x0026_25A0 @ 0xA003_52E0)
/// - `rec_refcnt` 0xA07F_3990 @ 0xA00A_7978 / 0xA00A_8D04
/// - `power_mgr` 0xA07D_D74C (live: `54 01 0f90 0de9` = 84%, 3984 mV OCV, 3561 mV under LV load)
const HIL_DP2M: HilModelSpec = HilModelSpec {
    model: CameraModel::Dp2m,
    model_digit: b'2',
    nv_block: 0xA093_9684,
    upd_state: 0xA07F_27EA,
    img_state: 0xA080_6F50,
    clk_state: 0xA080_72D0,
    clkstop_12c: MMIO_CLKSTOP_12C,
    clkstop_120: MMIO_CLKSTOP_120,
    gpio_led: MMIO_GPIO_LED,
    gpio_fpga_susp: MMIO_GPIO_FPGA_SUSP,
    gpio_fpga_ack: MMIO_GPIO_FPGA_ACK,
    gpio_vtt: MMIO_GPIO_VTT,
    gpio_f20_pwr: MMIO_GPIO_F20_PWR,
    power_mgr: 0xA07D_D74C,
    fpga_mirror: Some(0xA080_6E50),
    fpga_clients: Some(0xA07A_E3DE),
    dark_cache: Some(0xA07B_082C),
    rec_refcnt: Some(0xA07F_3990),
};

/// DP3M V1.02 HIL addresses verified from `data/ref/DP3MV102.bin` S3 ROM literal pools:
/// - `fpga_mirror` 0xA080_9AD8 @ 0xA001_5C78 / 0xA001_5F60
/// - `fpga_clients` 0xA07A_EF06 @ 0xA001_2290 / 0xA001_3D84
/// - `dark_cache` 0xA07B_135C @ 0xA003_57F4 (cutoff 0x0026_25A0 @ 0xA003_57F8)
/// - `rec_refcnt` 0xA07F_44C0 @ 0xA00A_7E94 / 0xA00A_9220
/// - `power_mgr` 0xA07D_E27C (BQ27xxx SOC/OCV/load mirror)
const HIL_DP3M: HilModelSpec = HilModelSpec {
    model: CameraModel::Dp3m,
    model_digit: b'3',
    nv_block: 0xA093_C30C,
    upd_state: 0xA07F_331A,
    img_state: 0xA080_9BD8,
    clk_state: 0xA080_9F58,
    clkstop_12c: MMIO_CLKSTOP_12C,
    clkstop_120: MMIO_CLKSTOP_120,
    gpio_led: MMIO_GPIO_LED,
    gpio_fpga_susp: MMIO_GPIO_FPGA_SUSP,
    gpio_fpga_ack: MMIO_GPIO_FPGA_ACK,
    gpio_vtt: MMIO_GPIO_VTT,
    gpio_f20_pwr: MMIO_GPIO_F20_PWR,
    power_mgr: 0xA07D_E27C,
    fpga_mirror: Some(0xA080_9AD8),
    fpga_clients: Some(0xA07A_EF06),
    dark_cache: Some(0xA07B_135C),
    rec_refcnt: Some(0xA07F_44C0),
};

impl HilModelSpec {
    pub const fn for_digit(digit: u8) -> Option<&'static Self> {
        match digit {
            b'1' => Some(&HIL_DP1M),
            b'2' => Some(&HIL_DP2M),
            b'3' => Some(&HIL_DP3M),
            _ => None,
        }
    }

    /// spec for a live bridge, only when its `nv_block` matches so model RAM offsets are trusted
    pub(crate) fn for_bridge(info: &BridgeInfo) -> Option<&'static Self> {
        Self::for_digit(info.model_digit).filter(|s| s.nv_block == info.nv_block)
    }
}

/// gas-gauge mirror at `HilModelSpec::power_mgr`: `+0x00` u8 SOC %, `+0x02` BE u16 boot/OCV mV,
/// `+0x04` BE u16 live load mV
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PowerTelemetry {
    pub soc_pct: u8,
    pub boot_mv: u16,
    pub live_mv: u16,
}

impl PowerTelemetry {
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() < 6 {
            return None;
        }
        let p = Self {
            soc_pct: b[0],
            boot_mv: u16::from_be_bytes([b[2], b[3]]),
            live_mv: u16::from_be_bytes([b[4], b[5]]),
        };
        (p.soc_pct <= 100 && (2500..=4500).contains(&p.boot_mv)).then_some(p)
    }

    /// best-effort read; `None` on any USB/PTP error or implausible gauge data
    pub fn read(cam: &mut CamSession, spec: &HilModelSpec) -> Option<Self> {
        let b = cam.read_mem(spec.power_mgr, 8, false).ok()?;
        Self::decode(&b)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Skip,
}

impl CheckStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "pass" => Ok(Self::Pass),
            "warn" => Ok(Self::Warn),
            "fail" => Ok(Self::Fail),
            "skip" => Ok(Self::Skip),
            _ => Err(format!("invalid check status '{s}'")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRow {
    pub id: String,
    pub status: CheckStatus,
    pub observed: String,
    pub expected: String,
}

impl CheckRow {
    fn new(id: &str, status: CheckStatus, observed: impl Into<String>, expected: impl Into<String>) -> Self {
        Self { id: id.to_owned(), status, observed: observed.into(), expected: expected.into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HilVerdict {
    Pass,
    Diff,
    Fail,
}

impl HilVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Diff => "DIFF",
            Self::Fail => "FAIL",
        }
    }

    pub const fn exit_code(self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::Diff => HIL_EXIT_DIFF,
            Self::Fail => HIL_EXIT_FAIL,
        }
    }
}

/// dual-clock decode for Im_REC0/1 (`0x9000_0120` AXI/core + `0x9000_012C` APB PCLK)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DualClockState {
    pub clk_120: u32,
    pub clk_12c: u32,
}

impl DualClockState {
    pub const fn decode(clk_120: u32, clk_12c: u32) -> Self {
        Self { clk_120, clk_12c }
    }

    pub const fn rec0_pclk_stopped(self) -> bool {
        (self.clk_12c & (1 << 20)) != 0
    }

    pub const fn rec1_pclk_stopped(self) -> bool {
        (self.clk_12c & (1 << 21)) != 0
    }

    pub const fn rec0_axi_stopped(self) -> bool {
        (self.clk_120 & 0x0180) == 0x0180
    }

    pub const fn rec1_axi_stopped(self) -> bool {
        (self.clk_120 & 0x0C00) == 0x0C00
    }

    pub const fn rec0_fully_gated(self) -> bool {
        self.rec0_pclk_stopped() && self.rec0_axi_stopped()
    }

    pub const fn rec1_fully_gated(self) -> bool {
        self.rec1_pclk_stopped() && self.rec1_axi_stopped()
    }
}

/// 16-byte stock FPGA dark-frame cache descriptor (4 entries = 64 B at `HilModelSpec::dark_cache`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DarkCacheDesc {
    pub slot: u8,
    pub temp_c: i8,
    pub owner: u32,
    pub exposure_us: u32,
    pub reset_mode: u8,
    pub size: u8,
    pub fbid: u8,
}

impl DarkCacheDesc {
    pub fn decode_one(slot: u8, b: &[u8]) -> Result<Self, String> {
        if b.len() < 16 {
            return Err(format!("dark_cache slot {slot} truncated ({} B < 16 B)", b.len()));
        }
        Ok(Self {
            slot,
            temp_c: b[0] as i8,
            owner: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            exposure_us: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            reset_mode: b[12],
            size: b[13],
            fbid: b[14],
        })
    }

    pub fn decode_all(bytes: &[u8]) -> Result<[Self; 4], String> {
        if bytes.len() < 64 {
            return Err(format!("dark_cache buffer truncated ({} B < 64 B)", bytes.len()));
        }
        Ok([
            Self::decode_one(0, &bytes[0..16])?,
            Self::decode_one(1, &bytes[16..32])?,
            Self::decode_one(2, &bytes[32..48])?,
            Self::decode_one(3, &bytes[48..64])?,
        ])
    }

    /// true when exposure key is strictly below stock 2.5 s lookup cutoff (`0x0026_25A0`)
    pub const fn is_cacheable(self) -> bool {
        self.exposure_us < DARK_CACHE_CUTOFF_US
    }
}

/// decoded custom NOR/BSS extension record (`cs` in `firmware/m6m/custom.c`, 0x1B0 B)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsRecordState {
    pub magics: [String; 6],
    pub iq_cur: [u8; 2],
    pub prefs: u16,
    pub pocket_lock: bool,
}

impl CsRecordState {
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        if b.len() < CS_STRUCT_SIZE as usize {
            return Err(format!("cs struct truncated ({} B < {CS_STRUCT_SIZE} B)", b.len()));
        }
        let magic_str = |off: usize| -> String {
            b[off..off + 4]
                .iter()
                .map(|&c| if c.is_ascii_graphic() { char::from(c) } else { '?' })
                .collect()
        };
        let prefs = u16::from_be_bytes([b[0x19A], b[0x19B]]);
        Ok(Self {
            magics: [
                magic_str(0x000),
                magic_str(0x11C),
                magic_str(0x180),
                magic_str(0x194),
                magic_str(0x19C),
                magic_str(0x1A4),
            ],
            iq_cur: [b[0x198], b[0x199]],
            prefs,
            pocket_lock: (prefs & (1 << 9)) != 0,
        })
    }

    pub fn all_magics_valid(&self) -> bool {
        self.magics == ["C4C5", "FX07", "QS04", "GL01", "AE01", "CM01"]
    }

    /// mirrors `gl_pref_set` masking and the fbrk_cnt/fbrk_dir clamps in `custom.c`
    pub fn prefs_clean(&self) -> bool {
        (self.prefs & !0x03FF) == 0 && ((self.prefs >> 4) & 7) <= 4 && ((self.prefs >> 7) & 3) <= 2
    }

    /// mirrors `iq_pair_sanitize` in `custom.c`
    pub fn iq_cur_valid(&self) -> bool {
        let [iq0, iq1] = self.iq_cur;
        (iq0 >> 6) <= 2 && (iq1 & 0xC0) == 0 && ((iq1 >> 2) & 0xF) <= 9
    }
}

/// stock firmware version from the bridge (`M_USB_VER_MINOR` is an ASCII digit, `'5'` -> `1.05`)
pub fn bridge_ver(info: &BridgeInfo) -> String {
    if info.ver_minor.is_ascii_digit() {
        format!("1.0{}", char::from(info.ver_minor))
    } else {
        format!("1.?({:#04x})", info.ver_minor)
    }
}

/// fail-closed pre-flight guard validation (zero camera writes)
pub(crate) fn check_preflight_guards(
    info: &BridgeInfo,
    power: Option<PowerTelemetry>,
    opts: &HilOpts,
) -> Result<&'static HilModelSpec, String> {
    let spec = HilModelSpec::for_digit(info.model_digit).ok_or_else(|| {
        format!("PREFLIGHT_ABORT: unrecognized model digit {:#04x}", info.model_digit)
    })?;
    if let Some(exp) = opts.expect_model
        && exp != spec.model
    {
        return Err(format!(
            "PREFLIGHT_ABORT: connected camera is {}, expected {}",
            spec.model.name(),
            exp.name()
        ));
    }
    if !info.ver_minor.is_ascii_digit() {
        return Err(format!("PREFLIGHT_ABORT: malformed bridge version minor {:#04x}", info.ver_minor));
    }
    if let Some(exp_ver) = &opts.expect_ver {
        let got = bridge_ver(info);
        if exp_ver != &got {
            return Err(format!("PREFLIGHT_ABORT: bridge version {got} != expected {exp_ver}"));
        }
    }
    if info.nv_block != spec.nv_block {
        return Err(format!(
            "PREFLIGHT_ABORT: {} nv_block mismatch (live {:#010x} != spec {:#010x})",
            spec.model.name(),
            info.nv_block,
            spec.nv_block
        ));
    }
    let default_floor = opts.profile.default_min_bat_mv(opts.interactive);
    let min_bat = opts.min_bat_mv.unwrap_or(default_floor).max(BAT_FLOOR_MV);
    let soc = power.map(|p| p.soc_pct);
    // a healthy pack sags ~400 mV under the 1.2 A live-view load; trust the gauge like stock screen 0x3B does
    let lv_sag_ok = |mv: u32| {
        opts.min_bat_mv.is_none()
            && default_floor == BAT_ACTIVE_MV
            && soc.is_some_and(|s| s > SOC_LEVEL4_PCT)
            && mv >= BAT_LV_SAG_MV
    };
    match info.bat_mv {
        Some(mv) if mv < BAT_FLOOR_MV => {
            return Err(format!("PREFLIGHT_ABORT: battery {mv} mV < hard floor {BAT_FLOOR_MV} mV"));
        }
        Some(mv) if mv >= min_bat || lv_sag_ok(mv) => {}
        Some(mv) => {
            let soc_s = soc.map_or_else(|| "soc n/a".into(), |s| format!("soc {s}%"));
            return Err(format!(
                "PREFLIGHT_ABORT: battery {mv} mV ({soc_s}) < floor {min_bat} mV for profile '{}'",
                opts.profile.as_str()
            ));
        }
        None => {
            return Err("PREFLIGHT_ABORT: bridge returned no battery telemetry (flash newer dp2m-fw)".into());
        }
    }
    match info.imager_temp {
        Some(t) if t > -100 && t <= opts.max_temp_c => {}
        Some(t) => {
            return Err(format!(
                "PREFLIGHT_ABORT: imager temperature {t} C outside safe range (-99..={} C)",
                opts.max_temp_c
            ));
        }
        None => {
            return Err("PREFLIGHT_ABORT: bridge returned no imager temperature telemetry".into());
        }
    }
    Ok(spec)
}

/// inspect live NVRAM (`0x3C4` B) for enum hygiene and absence of legacy v2.0 QS IDs
pub fn check_nvram_hygiene(nv: &[u8]) -> Vec<CheckRow> {
    let mut rows = Vec::new();
    if nv.len() < 0x128 {
        rows.push(CheckRow::new(
            "nvram_len",
            CheckStatus::Fail,
            format!("{} B", nv.len()),
            ">= 296 B",
        ));
        return rows;
    }
    let bounds: &[(usize, &str, u8)] = &[
        (0x04, "nv_color_paper", 10),
        (0x05, "nv_engine", 1),
        (0x06, "nv_fill", 3),
        (0x07, "nv_minshutter", 6),
        (0x09, "nv_grain", 4),
        (0x0A, "nv_halation", 4),
        (0x0B, "nv_bw_paper", 10),
        (0x0C, "nv_lut_slot", 8),
        (0x0F, "nv_saved_crop", 1),
        (0x10, "nv_cm_effect", 10),
        (0x11, "nv_duotone_pal", 8),
        (0x12, "nv_exif_meta", NV_EXIF_META_MAX),
    ];
    let mut bad = Vec::new();
    for &(off, name, max) in bounds {
        let v = nv[off];
        if v > max {
            bad.push(format!("{name}({off:#04x})={v:#04x}>{max:#04x}"));
        }
    }
    // a plain <= 0x73 bound still admits QuartzDate 5..7 in [4:2]
    let xfx = nv[0x13];
    if (xfx & 0x7F) > (NV_EXTRA_FX_MAX & 0x7F) || ((xfx >> 2) & 7) > 4 {
        bad.push(format!("nv_extra_fx(0x13)={xfx:#04x} (low 7 bits <=0x73, QuartzDate<=4)"));
    }
    rows.push(CheckRow::new(
        "nvram_custom_bounds",
        if bad.is_empty() { CheckStatus::Pass } else { CheckStatus::Fail },
        if bad.is_empty() { "all in bounds".into() } else { bad.join(", ") },
        "NV_EXIF_META<=0x8F, NV_EXTRA_FX fields valid, all enums valid",
    ));

    let mut legacy = Vec::new();
    for k in 0..8usize {
        let o = 0x108 + k * 4;
        let id = u32::from_be_bytes([nv[o], nv[o + 1], nv[o + 2], nv[o + 3]]);
        if (0x02F0..=0x02FA).contains(&id) {
            legacy.push(format!("slot{k}={id:#06x}"));
        }
    }
    rows.push(CheckRow::new(
        "nvram_qs_v20_migrated",
        if legacy.is_empty() { CheckStatus::Pass } else { CheckStatus::Fail },
        if legacy.is_empty() { "clean".into() } else { legacy.join(", ") },
        "no 0x2F0..0x2FA legacy QS IDs",
    ));
    rows
}

#[derive(Clone, Debug, PartialEq)]
pub struct HilSnapshot {
    pub schema: String,
    pub timestamp_utc: u64,
    pub profile: String,
    pub model: String,
    pub bridge_ver: String,
    pub uptime_ms: u32,
    pub battery_mv: u32,
    pub battery_soc_pct: Option<u8>,
    pub battery_boot_mv: Option<u16>,
    pub temp_c: i32,
    pub shutter_count: u32,
    pub screen_id: u32,
    pub fcnt: u32,
    pub fps: f64,
    pub clk_120: Option<u32>,
    pub clk_12c: Option<u32>,
    pub gpio_led: Option<u32>,
    pub gpio_fpga_susp: Option<u32>,
    pub gpio_fpga_ack: Option<u32>,
    pub gpio_vtt: Option<u32>,
    pub gpio_f20_pwr: Option<u32>,
    pub mmio_widened_ok: Option<bool>,
    pub rec_refcnt_hex: Option<String>,
    pub upd_can_update: Option<u16>,
    pub upd_err_code: Option<u16>,
    pub img_state_hex: Option<String>,
    pub fpga_clients: Option<u16>,
    pub fpga_anchors: BTreeMap<String, String>,
    pub fpga_mirror_match: Option<u32>,
    pub fpga_dump_hex: Option<String>,
    pub f20_anchors: BTreeMap<String, String>,
    pub f20_dump_hex: Option<String>,
    pub dark_cache: Vec<DarkCacheDesc>,
    pub cs_magics: Vec<String>,
    pub checks: Vec<CheckRow>,
    pub verdict: String,
}

impl HilSnapshot {
    pub fn to_json(&self) -> String {
        let mut s = String::with_capacity(4096);
        s.push_str("{\n");
        let _ = writeln!(s, "  \"schema\": {},", json_str(&self.schema));
        let _ = writeln!(s, "  \"timestamp_utc\": {},", self.timestamp_utc);
        let _ = writeln!(s, "  \"profile\": {},", json_str(&self.profile));
        let _ = writeln!(s, "  \"model\": {},", json_str(&self.model));
        let _ = writeln!(s, "  \"bridge_ver\": {},", json_str(&self.bridge_ver));
        let _ = writeln!(s, "  \"uptime_ms\": {},", self.uptime_ms);
        let _ = writeln!(s, "  \"battery_mv\": {},", self.battery_mv);
        let _ = writeln!(
            s,
            "  \"battery_soc_pct\": {},",
            self.battery_soc_pct.map_or_else(|| "null".into(), |v| v.to_string())
        );
        let _ = writeln!(
            s,
            "  \"battery_boot_mv\": {},",
            self.battery_boot_mv.map_or_else(|| "null".into(), |v| v.to_string())
        );
        let _ = writeln!(s, "  \"temp_c\": {},", self.temp_c);
        let _ = writeln!(s, "  \"shutter_count\": {},", self.shutter_count);
        let _ = writeln!(s, "  \"screen_id\": {},", json_hex32(self.screen_id));
        let _ = writeln!(s, "  \"fcnt\": {},", self.fcnt);
        let _ = writeln!(s, "  \"fps\": {:.2},", self.fps);
        let _ = writeln!(s, "  \"clk_120\": {},", json_opt_hex32(self.clk_120));
        let _ = writeln!(s, "  \"clk_12c\": {},", json_opt_hex32(self.clk_12c));
        let _ = writeln!(s, "  \"gpio_led\": {},", json_opt_hex32(self.gpio_led));
        let _ = writeln!(s, "  \"gpio_fpga_susp\": {},", json_opt_hex32(self.gpio_fpga_susp));
        let _ = writeln!(s, "  \"gpio_fpga_ack\": {},", json_opt_hex32(self.gpio_fpga_ack));
        let _ = writeln!(s, "  \"gpio_vtt\": {},", json_opt_hex32(self.gpio_vtt));
        let _ = writeln!(s, "  \"gpio_f20_pwr\": {},", json_opt_hex32(self.gpio_f20_pwr));
        let _ = writeln!(
            s,
            "  \"mmio_widened_ok\": {},",
            self.mmio_widened_ok.map_or("null", |b| if b { "true" } else { "false" })
        );
        let _ = writeln!(s, "  \"rec_refcnt_hex\": {},", json_opt_str(self.rec_refcnt_hex.as_deref()));
        let _ = writeln!(
            s,
            "  \"upd_can_update\": {},",
            self.upd_can_update.map_or_else(|| "null".into(), |v| v.to_string())
        );
        let _ = writeln!(
            s,
            "  \"upd_err_code\": {},",
            self.upd_err_code.map_or_else(|| "null".into(), |v| v.to_string())
        );
        let _ = writeln!(s, "  \"img_state_hex\": {},", json_opt_str(self.img_state_hex.as_deref()));
        let _ = writeln!(
            s,
            "  \"fpga_clients\": {},",
            self.fpga_clients.map_or_else(|| "null".into(), |v| json_str(&format!("{v:#06x}")))
        );
        s.push_str("  \"fpga_anchors\": {");
        for (i, (k, v)) in self.fpga_anchors.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let _ = write!(s, "{}: {}", json_str(k), json_str(v));
        }
        s.push_str("},\n");
        let _ = writeln!(
            s,
            "  \"fpga_mirror_match\": {},",
            self.fpga_mirror_match.map_or_else(|| "null".into(), |v| v.to_string())
        );
        let _ = writeln!(s, "  \"fpga_dump_hex\": {},", json_opt_str(self.fpga_dump_hex.as_deref()));
        s.push_str("  \"f20_anchors\": {");
        for (i, (k, v)) in self.f20_anchors.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            let _ = write!(s, "{}: {}", json_str(k), json_str(v));
        }
        s.push_str("},\n");
        let _ = writeln!(s, "  \"f20_dump_hex\": {},", json_opt_str(self.f20_dump_hex.as_deref()));
        s.push_str("  \"dark_cache\": [");
        for (i, d) in self.dark_cache.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(
                s,
                "\n    {{\"slot\": {}, \"temp_c\": {}, \"owner\": {}, \"exposure_us\": {}, \"reset_mode\": {}, \"size\": {}, \"fbid\": {}, \"cacheable\": {}}}",
                d.slot,
                d.temp_c,
                json_hex32(d.owner),
                d.exposure_us,
                d.reset_mode,
                d.size,
                d.fbid,
                if d.is_cacheable() { "true" } else { "false" }
            );
        }
        if !self.dark_cache.is_empty() {
            s.push_str("\n  ");
        }
        s.push_str("],\n");
        s.push_str("  \"cs_magics\": [");
        for (i, m) in self.cs_magics.iter().enumerate() {
            if i > 0 {
                s.push_str(", ");
            }
            s.push_str(&json_str(m));
        }
        s.push_str("],\n");
        s.push_str("  \"checks\": [");
        for (i, c) in self.checks.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(
                s,
                "\n    {{\"id\": {}, \"status\": {}, \"observed\": {}, \"expected\": {}}}",
                json_str(&c.id),
                json_str(c.status.as_str()),
                json_str(&c.observed),
                json_str(&c.expected)
            );
        }
        if !self.checks.is_empty() {
            s.push_str("\n  ");
        }
        s.push_str("],\n");
        let _ = writeln!(s, "  \"verdict\": {}", json_str(&self.verdict));
        s.push_str("}\n");
        s
    }

    pub fn from_json(src: &str) -> Result<Self, String> {
        let root = JsonVal::parse(src)?;
        let obj = root.as_obj()?;
        let schema = obj.req_str("schema")?.to_owned();
        if schema != HIL_SCHEMA_V1 {
            return Err(format!("unsupported HIL ledger schema '{schema}' (expected '{HIL_SCHEMA_V1}')"));
        }
        let mut dark_cache = Vec::new();
        for item in obj.req_arr("dark_cache")? {
            let d = item.as_obj()?;
            dark_cache.push(DarkCacheDesc {
                slot: d.req_int("slot")?,
                temp_c: d.req_int("temp_c")?,
                owner: d.req_hex_u32("owner")?,
                exposure_us: d.req_int("exposure_us")?,
                reset_mode: d.req_int("reset_mode")?,
                size: d.req_int("size")?,
                fbid: d.req_int("fbid")?,
            });
        }
        let mut cs_magics = Vec::new();
        for item in obj.req_arr("cs_magics")? {
            cs_magics.push(item.as_str()?.to_owned());
        }
        let mut checks = Vec::new();
        for item in obj.req_arr("checks")? {
            let c = item.as_obj()?;
            checks.push(CheckRow {
                id: c.req_str("id")?.to_owned(),
                status: CheckStatus::parse(c.req_str("status")?)?,
                observed: c.req_str("observed")?.to_owned(),
                expected: c.req_str("expected")?.to_owned(),
            });
        }
        Ok(Self {
            schema,
            timestamp_utc: obj.req_u64("timestamp_utc")?,
            profile: obj.req_str("profile")?.to_owned(),
            model: obj.req_str("model")?.to_owned(),
            bridge_ver: obj.req_str("bridge_ver")?.to_owned(),
            uptime_ms: obj.req_int("uptime_ms")?,
            battery_mv: obj.req_int("battery_mv")?,
            battery_soc_pct: obj.opt_int("battery_soc_pct")?,
            battery_boot_mv: obj.opt_int("battery_boot_mv")?,
            temp_c: obj.req_int("temp_c")?,
            shutter_count: obj.req_int("shutter_count")?,
            screen_id: obj.req_hex_u32("screen_id")?,
            fcnt: obj.req_int("fcnt")?,
            fps: obj.req_f64("fps")?,
            clk_120: obj.opt_hex_u32("clk_120")?,
            clk_12c: obj.opt_hex_u32("clk_12c")?,
            gpio_led: obj.opt_hex_u32("gpio_led")?,
            gpio_fpga_susp: obj.opt_hex_u32("gpio_fpga_susp")?,
            gpio_fpga_ack: obj.opt_hex_u32("gpio_fpga_ack")?,
            gpio_vtt: obj.opt_hex_u32("gpio_vtt")?,
            gpio_f20_pwr: obj.opt_hex_u32("gpio_f20_pwr")?,
            mmio_widened_ok: obj.opt_bool("mmio_widened_ok")?,
            rec_refcnt_hex: obj.opt_str("rec_refcnt_hex")?.map(str::to_owned),
            upd_can_update: obj.opt_int("upd_can_update")?,
            upd_err_code: obj.opt_int("upd_err_code")?,
            img_state_hex: obj.opt_str("img_state_hex")?.map(str::to_owned),
            fpga_clients: obj
                .opt_hex_u32("fpga_clients")?
                .map(|v| u16::try_from(v).map_err(|_| format!("JSON key 'fpga_clients' out of range: {v:#x}")))
                .transpose()?,
            fpga_anchors: obj.req_str_map("fpga_anchors")?,
            fpga_mirror_match: obj.opt_int("fpga_mirror_match")?,
            fpga_dump_hex: obj.opt_str("fpga_dump_hex")?.map(str::to_owned),
            f20_anchors: obj.req_str_map("f20_anchors")?,
            f20_dump_hex: obj.opt_str("f20_dump_hex")?.map(str::to_owned),
            dark_cache,
            cs_magics,
            checks,
            verdict: obj.req_str("verdict")?.to_owned(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaselineDiff {
    pub verdict: HilVerdict,
    pub regressions: Vec<String>,
    pub drifts: Vec<String>,
    /// live-AE/clock changes that are reported but never affect the verdict
    pub volatile_notes: Vec<String>,
}

/// `0x9000_0120` bit 14 toggles on its own in live view (`0xc14b4db6 <-> 0xc14b0db6` on DP2M)
const CLK_120_VOLATILE: u32 = 0x0000_4000;

/// F20 exposure/AE registers that legitimately move between two healthy Still LV captures
const fn f20_reg_volatile(reg: usize) -> bool {
    matches!(reg, 0x03 | 0x27 | 0x32..=0x34 | 0x78..=0x83 | 0xB6..=0xBF)
}

/// FPGA `0x20` is a live status/AE byte (`0xa1 -> 0x00` between healthy captures)
const fn fpga_reg_volatile(reg: usize) -> bool {
    reg == 0x20
}

fn diff_dump(
    drifts: &mut Vec<String>,
    notes: &mut Vec<String>,
    name: &str,
    base: Option<&str>,
    cur: Option<&str>,
    volatile: fn(usize) -> bool,
) {
    let (Some(bd), Some(cd)) = (base, cur) else { return };
    if bd == cd {
        return;
    }
    let (Ok(bb), Ok(cb)) = (parse_hex_bytes(bd), parse_hex_bytes(cd)) else {
        drifts.push(format!("{name}: unparseable hex dump"));
        return;
    };
    if bb.len() != cb.len() {
        drifts.push(format!("{name}: length {} -> {} B", bb.len(), cb.len()));
    }
    for (idx, (&x, &y)) in bb.iter().zip(&cb).enumerate() {
        if x != y {
            let line = format!("{name}[{idx:#04x}]: {x:#04x} -> {y:#04x}");
            if volatile(idx) { notes.push(line) } else { drifts.push(line) }
        }
    }
}

/// semantic baseline comparison ignoring volatile telemetry (`timestamp_utc`, `uptime_ms`, `battery_*`, `temp_c`,
/// `shutter_count`, `fcnt`, live-AE registers, `clk_120` bit 14), with `fps` only failing on a > 10% drop at the
/// same screen
pub fn diff_baseline(cur: &HilSnapshot, base: &HilSnapshot) -> BaselineDiff {
    let mut regressions = Vec::new();
    let mut drifts = Vec::new();
    let mut volatile_notes = Vec::new();

    if cur.model != base.model {
        regressions.push(format!("model changed: {} -> {}", base.model, cur.model));
    }
    if cur.mmio_widened_ok == Some(false) && base.mmio_widened_ok == Some(true) {
        regressions.push("mmio_widened_ok regressed: true -> false".into());
    }
    if cur.screen_id == base.screen_id && base.fps > 0.0 && cur.fps < base.fps * 0.9 {
        regressions.push(format!(
            "lv_fps regressed > 10%: {:.2} -> {:.2} (screen {:#04x})",
            base.fps, cur.fps, cur.screen_id
        ));
    }

    let base_checks: BTreeMap<&str, &CheckRow> = base.checks.iter().map(|c| (c.id.as_str(), c)).collect();
    for c in &cur.checks {
        if c.status == CheckStatus::Fail {
            regressions.push(format!("check '{}' failed: {} (expected {})", c.id, c.observed, c.expected));
        } else if let Some(b) = base_checks.get(c.id.as_str())
            && b.status == CheckStatus::Pass
            && c.status == CheckStatus::Warn
        {
            regressions.push(format!("check '{}' regressed pass -> warn: {}", c.id, c.observed));
        }
    }
    for b in &base.checks {
        if b.status == CheckStatus::Pass && !cur.checks.iter().any(|c| c.id == b.id) {
            drifts.push(format!("check '{}' missing (passed in baseline)", b.id));
        }
    }

    let cmp_opt_hex = |drifts: &mut Vec<String>, name: &str, b: Option<u32>, c: Option<u32>| {
        if let (Some(bv), Some(cv)) = (b, c)
            && bv != cv
        {
            drifts.push(format!("{name}: {bv:#010x} -> {cv:#010x}"));
        }
    };
    if let (Some(bv), Some(cv)) = (base.clk_120, cur.clk_120)
        && bv != cv
    {
        let line = format!("clk_120: {bv:#010x} -> {cv:#010x}");
        if (bv ^ cv) & !CLK_120_VOLATILE == 0 { volatile_notes.push(line) } else { drifts.push(line) }
    }
    cmp_opt_hex(&mut drifts, "clk_12c", base.clk_12c, cur.clk_12c);
    cmp_opt_hex(&mut drifts, "gpio_fpga_susp", base.gpio_fpga_susp, cur.gpio_fpga_susp);
    cmp_opt_hex(&mut drifts, "gpio_fpga_ack", base.gpio_fpga_ack, cur.gpio_fpga_ack);
    cmp_opt_hex(&mut drifts, "gpio_vtt", base.gpio_vtt, cur.gpio_vtt);
    cmp_opt_hex(&mut drifts, "gpio_f20_pwr", base.gpio_f20_pwr, cur.gpio_f20_pwr);

    if let (Some(bf), Some(cf)) = (base.fpga_clients, cur.fpga_clients)
        && bf != cf
    {
        drifts.push(format!("fpga_clients: {bf:#06x} -> {cf:#06x}"));
    }
    if let (Some(br), Some(cr)) = (&base.rec_refcnt_hex, &cur.rec_refcnt_hex)
        && br != cr
    {
        drifts.push(format!("rec_refcnt: {br} -> {cr}"));
    }
    for (k, bv) in &base.fpga_anchors {
        if let Some(cv) = cur.fpga_anchors.get(k)
            && bv != cv
        {
            drifts.push(format!("fpga[{k}]: {bv} -> {cv}"));
        }
    }
    for (k, bv) in &base.f20_anchors {
        if let Some(cv) = cur.f20_anchors.get(k)
            && bv != cv
        {
            let line = format!("f20[{k}]: {bv} -> {cv}");
            let reg = k.strip_prefix("0x").and_then(|h| usize::from_str_radix(h, 16).ok());
            if reg.is_some_and(f20_reg_volatile) { volatile_notes.push(line) } else { drifts.push(line) }
        }
    }
    diff_dump(
        &mut drifts,
        &mut volatile_notes,
        "fpga_dump",
        base.fpga_dump_hex.as_deref(),
        cur.fpga_dump_hex.as_deref(),
        fpga_reg_volatile,
    );
    diff_dump(
        &mut drifts,
        &mut volatile_notes,
        "f20_dump",
        base.f20_dump_hex.as_deref(),
        cur.f20_dump_hex.as_deref(),
        f20_reg_volatile,
    );
    if base.dark_cache.len() != cur.dark_cache.len() {
        drifts.push(format!("dark_cache: {} -> {} descriptors", base.dark_cache.len(), cur.dark_cache.len()));
    }
    for (bd, cd) in base.dark_cache.iter().zip(&cur.dark_cache) {
        if (bd.owner, bd.exposure_us, bd.reset_mode, bd.size, bd.fbid)
            != (cd.owner, cd.exposure_us, cd.reset_mode, cd.size, cd.fbid)
        {
            drifts.push(format!(
                "dark_cache[{}]: owner {:#x}->{:#x} exp {}->{}us mode {}->{} size {}->{} fbid {:#x}->{:#x}",
                cd.slot,
                bd.owner,
                cd.owner,
                bd.exposure_us,
                cd.exposure_us,
                bd.reset_mode,
                cd.reset_mode,
                bd.size,
                cd.size,
                bd.fbid,
                cd.fbid
            ));
        }
    }
    if !base.cs_magics.is_empty() && !cur.cs_magics.is_empty() && base.cs_magics != cur.cs_magics {
        regressions.push(format!("cs_magics changed: {:?} -> {:?}", base.cs_magics, cur.cs_magics));
    }

    let verdict = if !regressions.is_empty() {
        HilVerdict::Fail
    } else if !drifts.is_empty() {
        HilVerdict::Diff
    } else {
        HilVerdict::Pass
    };
    BaselineDiff { verdict, regressions, drifts, volatile_notes }
}

fn read_mmio_u32(cam: &mut CamSession, va: u32) -> Result<u32, u16> {
    let r = cam
        .send(0x9502, &[va, 4, 0x4D4D_494F], &[])
        .map_err(|_| 0x2002u16)?;
    if r.code != PTP_OK || r.data.len() < 4 {
        return Err(r.code);
    }
    Ok(u32::from_be_bytes([r.data[0], r.data[1], r.data[2], r.data[3]]))
}

fn probe_mmio_widened(cam: &mut CamSession, va: u32, id: &str) -> (CheckRow, bool) {
    match read_mmio_u32(cam, va) {
        Ok(v) => (
            CheckRow::new(id, CheckStatus::Pass, format!("{v:#010x}"), "PTP_OK (dbg_mmio_ok <= 0x60100000)"),
            true,
        ),
        Err(code @ (0x201D | 0x2019)) => (
            CheckRow::new(
                id,
                CheckStatus::Warn,
                format!("PTP {code:#06x} ({}) — legacy dbg_mmio_ok <= 0x60080000", ptp_resp_name(code)),
                "PTP_OK on post-Round-1 firmware",
            ),
            false,
        ),
        Err(code) => (
            CheckRow::new(
                id,
                CheckStatus::Fail,
                format!("PTP {code:#06x} ({})", ptp_resp_name(code)),
                "PTP_OK",
            ),
            false,
        ),
    }
}

fn dump_reg_bank(cam: &mut CamSession, sub: u32, expected_len: usize) -> Result<Vec<u8>, String> {
    let r = cam.send(0x9506, &[sub, 0, 0], &[])?;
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

/// LV frame rate over the camera RTOS clock, falling back to host time when the uptime delta is 0 or > 10 s
pub(crate) fn compute_lv_fps(fcnt0: u32, up0_ms: u32, fcnt1: u32, up1_ms: u32, host_dt_s: f64) -> f64 {
    let up_dt_ms = up1_ms.wrapping_sub(up0_ms);
    let dt = if up_dt_ms == 0 || up_dt_ms > 10_000 { host_dt_s } else { f64::from(up_dt_ms) / 1000.0 };
    f64::from(fcnt1.wrapping_sub(fcnt0)) / dt.max(1e-3)
}

// both counter samples bracket the sleep; reusing the preflight `lv_fcnt` counted ~1.2 s of frames as 1 s
fn sample_lv_fps(cam: &mut CamSession, fallback_fcnt: u32) -> (u32, f64) {
    let Ok(info0) = cam.bridge_info() else {
        return (fallback_fcnt, 0.0);
    };
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_millis(1000));
    let Ok(info1) = cam.bridge_info() else {
        return (info0.lv_fcnt, 0.0);
    };
    let host_dt = t0.elapsed().as_secs_f64();
    (info1.lv_fcnt, compute_lv_fps(info0.lv_fcnt, info0.uptime_ms, info1.lv_fcnt, info1.uptime_ms, host_dt))
}

fn collect_fpga_anchors(fpga: &[u8]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for reg in [
        0x00usize, 0x01, 0x0C, 0x11, 0x2B, 0x2C, 0x2D, 0x2E, 0x60, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B,
        0x6C, 0x6D, 0x6E, 0x6F,
    ] {
        if let Some(&v) = fpga.get(reg) {
            m.insert(format!("{reg:#04x}"), format!("{v:#04x}"));
        }
    }
    m
}

fn collect_f20_anchors(f20: &[u8]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for reg in [0x00usize, 0x32, 0x33, 0x34] {
        if let Some(&v) = f20.get(reg) {
            m.insert(format!("{reg:#04x}"), format!("{v:#04x}"));
        }
    }
    m
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn parse_hex_bytes(hex: &str) -> Result<Vec<u8>, String> {
    // byte-slicing a non-ASCII &str would panic on a char boundary
    if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
        return Err("hex dump must be an even-length ASCII string".into());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let b = u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| format!("bad hex byte '{}'", &hex[i..i + 2]))?;
        out.push(b);
    }
    Ok(out)
}

/// execute `dp2m cam hil` on a connected Merrill camera (never writes NOR/flash)
pub(crate) fn cmd_hil(root: &Path, cam: &mut CamSession, opts: &HilOpts) -> Result<(), CliError> {
    // a bad baseline should fail before any camera traffic
    let base = match &opts.baseline {
        Some(p) => {
            let txt = String::from_utf8(read(p)?).map_err(|e| format!("invalid UTF-8 baseline {}: {e}", p.display()))?;
            Some(HilSnapshot::from_json(&txt).map_err(|e| format!("baseline {}: {e}", p.display()))?)
        }
        None => None,
    };
    let info = cam.bridge_info()?;
    let power = HilModelSpec::for_bridge(&info).and_then(|s| PowerTelemetry::read(cam, s));
    let spec = check_preflight_guards(&info, power, opts).map_err(|e| CliError::with_code(HIL_EXIT_PREFLIGHT, e))?;

    let mut checks = Vec::new();
    let bat_mv = info.bat_mv.unwrap_or(0);
    let soc_s = power.map_or_else(|| "n/a".into(), |p| format!("{}%", p.soc_pct));
    checks.push(CheckRow::new(
        "bridge_preflight",
        CheckStatus::Pass,
        format!(
            "{} v{} bat={bat_mv}mV soc={soc_s} temp={}C",
            spec.model.name(),
            bridge_ver(&info),
            info.imager_temp.unwrap_or(-128)
        ),
        "D2M1 + model/nv_block/battery/temp guards OK",
    ));
    if opts.profile == HilProfile::Readonly {
        checks.push(CheckRow::new(
            "battery_margin",
            if bat_mv >= BAT_WARN_MV { CheckStatus::Pass } else { CheckStatus::Warn },
            format!("{bat_mv} mV"),
            format!(">= {BAT_WARN_MV} mV"),
        ));
    }
    let ptrs_ok = info.osd_fb >= 0xA070_0000 && info.argb_fb >= 0xA070_0000 && info.clut >= 0xA070_0000;
    checks.push(CheckRow::new(
        "sdram_buffers",
        if ptrs_ok { CheckStatus::Pass } else { CheckStatus::Fail },
        format!("osd={:#x} argb={:#x} clut={:#x}", info.osd_fb, info.argb_fb, info.clut),
        ">= 0xA0700000",
    ));

    // UPD_STATE
    let (mut upd_can, mut upd_err) = (None, None);
    if let Ok(upd_raw) = cam.read_mem(spec.upd_state, 24, false)
        && let Ok((can, err)) = parse_fw_upd_state(&upd_raw)
    {
        upd_can = Some(can);
        upd_err = Some(err);
        let ok = info.screen_id == 0x3B || (can == 0 && err == 0);
        checks.push(CheckRow::new(
            "upd_state_idle",
            if ok { CheckStatus::Pass } else { CheckStatus::Fail },
            format!("can={can} err={}", decode_fw_upd_err(err)),
            "can=0 err=0 outside screen 0x3B",
        ));
    } else {
        checks.push(CheckRow::new("upd_state_idle", CheckStatus::Fail, "UPD_STATE read failed", "24 B readable"));
    }

    // dual clock + GPIO baseline
    let clk_120 = read_mmio_u32(cam, spec.clkstop_120).ok();
    let clk_12c = read_mmio_u32(cam, spec.clkstop_12c).ok();
    let gpio_led = read_mmio_u32(cam, spec.gpio_led).ok();
    let gpio_fpga_susp = read_mmio_u32(cam, spec.gpio_fpga_susp).ok();
    let gpio_fpga_ack = read_mmio_u32(cam, spec.gpio_fpga_ack).ok();
    let gpio_vtt = read_mmio_u32(cam, spec.gpio_vtt).ok();
    let gpio_f20_pwr = read_mmio_u32(cam, spec.gpio_f20_pwr).ok();

    if let (Some(c120), Some(c12c)) = (clk_120, clk_12c) {
        let dc = DualClockState::decode(c120, c12c);
        checks.push(CheckRow::new(
            "clkstop_dual",
            if c12c != 0 { CheckStatus::Pass } else { CheckStatus::Fail },
            format!("120={c120:#010x} 12c={c12c:#010x} rec0_gated={} rec1_gated={}", dc.rec0_fully_gated(), dc.rec1_fully_gated()),
            "CLKSTOP readable & valid",
        ));
    } else {
        checks.push(CheckRow::new("clkstop_dual", CheckStatus::Fail, "MMIO read failed", "0x90000120/0x9000012C readable"));
    }
    if let Some(susp) = gpio_fpga_susp {
        let active_ok = info.screen_id != 0x15 || (susp & 0x08) == 0;
        checks.push(CheckRow::new(
            "gpio_fpga_susp",
            if active_ok { CheckStatus::Pass } else { CheckStatus::Warn },
            format!("{susp:#010x}"),
            "bit 3 clear in active Still LV",
        ));
    }

    // Im_REC refcount & widened dbg_mmio_ok probes
    let mut rec_refcnt_hex = None;
    if let Some(va) = spec.rec_refcnt {
        if let Ok(rc) = cam.read_mem(va, 8, false) {
            rec_refcnt_hex = Some(encode_hex(&rc));
            let idle = rc[..6].iter().all(|&b| b == 0);
            checks.push(CheckRow::new(
                "rec_refcnt_idle",
                if idle || info.screen_id != 0x15 { CheckStatus::Pass } else { CheckStatus::Warn },
                encode_hex(&rc),
                "000000000000 in Still LV",
            ));
        }
    } else {
        checks.push(CheckRow::new("rec_refcnt_idle", CheckStatus::Skip, "unverified_va_for_model", "0"));
    }

    let (row_rec0, ok_rec0) = probe_mmio_widened(cam, MMIO_IM_REC0, "mmio_im_rec0");
    let (row_disp, ok_disp) = probe_mmio_widened(cam, MMIO_IM_DISP, "mmio_im_disp");
    checks.push(row_rec0);
    checks.push(row_disp);
    let b2y_ok = read_mmio_u32(cam, MMIO_IM_B2Y_HIST).is_ok();
    checks.push(CheckRow::new(
        "mmio_im_b2y_hist",
        if b2y_ok { CheckStatus::Pass } else { CheckStatus::Fail },
        if b2y_ok { "PTP_OK" } else { "err" },
        "0x6002F000 readable",
    ));
    let mmio_widened_ok = Some(ok_rec0 && ok_disp);

    // peaking profile extra accelerator probes
    if opts.profile == HilProfile::Peaking {
        let (row_rec1, _) = probe_mmio_widened(cam, MMIO_IM_REC1, "mmio_im_rec1");
        let (row_mbch, _) = probe_mmio_widened(cam, MMIO_IM_MBCH, "mmio_im_mbch");
        let (row_vld, _) = probe_mmio_widened(cam, MMIO_IM_VLD_WARN, "mmio_im_vld_warn");
        checks.push(row_rec1);
        checks.push(row_mbch);
        checks.push(row_vld);
    }

    // LV cadence
    let (fcnt, fps) = if info.screen_id == 0x15 {
        let (f1, r) = sample_lv_fps(cam, info.lv_fcnt);
        checks.push(CheckRow::new(
            "lv_cadence_fps",
            if (24.0..=32.0).contains(&r) { CheckStatus::Pass } else { CheckStatus::Warn },
            format!("{r:.2} fps"),
            "24.0..32.0 fps in Still LV",
        ));
        (f1, r)
    } else {
        (info.lv_fcnt, 0.0)
    };

    // F20 state + FPGA/F20 dumps + mirror + clients + dark_cache
    let img_state_hex = cam.read_mem(spec.img_state, 16, false).ok().map(|b| encode_hex(&b));
    let fpga_clients = spec.fpga_clients.and_then(|va| {
        cam.read_mem(va, 2, false)
            .ok()
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    });

    let mut fpga_anchors = BTreeMap::new();
    let mut fpga_mirror_match = None;
    let mut fpga_dump_hex = None;
    if let Ok(fpga) = dump_reg_bank(cam, 3, FPGA_REG_COUNT) {
        fpga_anchors = collect_fpga_anchors(&fpga);
        let ver_ok = fpga[0x00] == 0x10 && fpga[0x01] == 0x20;
        let lock_ok = fpga[0x11] == 0x10;
        checks.push(CheckRow::new(
            "fpga_anchors",
            if ver_ok && lock_ok { CheckStatus::Pass } else { CheckStatus::Warn },
            format!("ver={:02x}{:02x} rst={:#04x} lock={:#04x} dfs={:#04x}", fpga[0], fpga[1], fpga[0x0C], fpga[0x11], fpga[0x60]),
            "ver=1020 lock=0x10",
        ));
        if let Some(mva) = spec.fpga_mirror
            && let Ok(mir) = cam.read_mem(mva, FPGA_REG_COUNT as u32, false)
        {
            let m = fpga.iter().zip(&mir).filter(|(a, b)| a == b).count() as u32;
            fpga_mirror_match = Some(m);
        }
        if opts.profile == HilProfile::Fpga {
            fpga_dump_hex = Some(encode_hex(&fpga));
        }
    } else {
        checks.push(CheckRow::new("fpga_anchors", CheckStatus::Fail, "0x9506 FPGA dump failed", "244 B dump"));
    }

    let mut f20_anchors = BTreeMap::new();
    let mut f20_dump_hex = None;
    if let Ok(f20) = dump_reg_bank(cam, 6, F20_REG_COUNT) {
        f20_anchors = collect_f20_anchors(&f20);
        checks.push(CheckRow::new(
            "f20_anchors",
            if f20[0x00] == 0x14 { CheckStatus::Pass } else { CheckStatus::Warn },
            format!("id={:#04x} 32..34={:02x}{:02x}{:02x}", f20[0x00], f20[0x32], f20[0x33], f20[0x34]),
            "id=0x14",
        ));
        if opts.profile == HilProfile::Fpga {
            f20_dump_hex = Some(encode_hex(&f20));
        }
    } else {
        checks.push(CheckRow::new("f20_anchors", CheckStatus::Fail, "0x9506 F20 dump failed", "251 B dump"));
    }

    let mut dark_cache = Vec::new();
    if let Some(dva) = spec.dark_cache
        && let Ok(raw) = cam.read_mem(dva, 64, false)
        && let Ok(descs) = DarkCacheDesc::decode_all(&raw)
    {
        dark_cache.extend_from_slice(&descs);
    }

    // NVRAM hygiene
    if let Ok(nv) = cam.read_mem(spec.nv_block, 0x3C4, false) {
        checks.extend(check_nvram_hygiene(&nv));
    } else {
        checks.push(CheckRow::new("nvram_read", CheckStatus::Fail, "read_mem failed", "0x3C4 B"));
    }

    // smoke profile checks (cs BSS magics + optional interactive guided checks)
    let mut cs_magics = Vec::new();
    if opts.profile == HilProfile::Smoke {
        match parse_u32_or_sym(root, "cs", opts.syms.clone()) {
            Ok(cs_va) => match cam.read_mem(cs_va, CS_STRUCT_SIZE, false).and_then(|b| CsRecordState::decode(&b)) {
                Ok(cs) => {
                    cs_magics = cs.magics.to_vec();
                    let ok = cs.all_magics_valid() && cs.prefs_clean() && cs.iq_cur_valid();
                    checks.push(CheckRow::new(
                        "cs_nor_magics",
                        if ok { CheckStatus::Pass } else { CheckStatus::Fail },
                        format!(
                            "{:?} iq_cur={:02x}{:02x} prefs={:#06x} pocket_lock={}",
                            cs.magics, cs.iq_cur[0], cs.iq_cur[1], cs.prefs, cs.pocket_lock
                        ),
                        "C4C5/FX07/QS04/GL01/AE01/CM01 + sanitized iq_cur/prefs",
                    ));
                }
                Err(e) => checks.push(CheckRow::new("cs_nor_magics", CheckStatus::Fail, e, "valid cs struct")),
            },
            Err(e) => checks.push(CheckRow::new("cs_nor_magics", CheckStatus::Skip, e, "pass --syms for cs check")),
        }
        if opts.interactive && info.screen_id != 0x15 {
            checks.push(CheckRow::new(
                "smoke_menu_roundtrip",
                CheckStatus::Skip,
                format!("screen {:#04x}", info.screen_id),
                "start from Still LV (0x15)",
            ));
        } else if opts.interactive {
            let enter_menu = cam.send(0x9504, &[1, 0x1B, 0], &[]).is_ok_and(|r| r.code == PTP_OK);
            std::thread::sleep(Duration::from_millis(250));
            let back_lv = cam.send(0x9504, &[1, 0x15, 0], &[]).is_ok_and(|r| r.code == PTP_OK);
            checks.push(CheckRow::new(
                "smoke_menu_roundtrip",
                if enter_menu && back_lv { CheckStatus::Pass } else { CheckStatus::Fail },
                format!("menu={enter_menu} lv={back_lv}"),
                "0x15 -> 0x1B -> 0x15",
            ));
        }
    }

    let has_fail = checks.iter().any(|c| c.status == CheckStatus::Fail);
    let mut final_verdict = if has_fail { HilVerdict::Fail } else { HilVerdict::Pass };

    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut snap = HilSnapshot {
        schema: HIL_SCHEMA_V1.to_owned(),
        timestamp_utc: ts,
        profile: opts.profile.as_str().to_owned(),
        model: spec.model.name().to_owned(),
        bridge_ver: bridge_ver(&info),
        uptime_ms: info.uptime_ms,
        battery_mv: info.bat_mv.unwrap_or(0),
        battery_soc_pct: power.map(|p| p.soc_pct),
        battery_boot_mv: power.map(|p| p.boot_mv),
        temp_c: info.imager_temp.unwrap_or(-128),
        shutter_count: info.shutter_cnt.unwrap_or(0),
        screen_id: info.screen_id,
        fcnt,
        fps,
        clk_120,
        clk_12c,
        gpio_led,
        gpio_fpga_susp,
        gpio_fpga_ack,
        gpio_vtt,
        gpio_f20_pwr,
        mmio_widened_ok,
        rec_refcnt_hex,
        upd_can_update: upd_can,
        upd_err_code: upd_err,
        img_state_hex,
        fpga_clients,
        fpga_anchors,
        fpga_mirror_match,
        fpga_dump_hex,
        f20_anchors,
        f20_dump_hex,
        dark_cache,
        cs_magics,
        checks,
        verdict: final_verdict.as_str().to_owned(),
    };

    if let Some(base) = &base {
        let diff = diff_baseline(&snap, base);
        if diff.verdict == HilVerdict::Fail {
            final_verdict = HilVerdict::Fail;
        } else if diff.verdict == HilVerdict::Diff && final_verdict == HilVerdict::Pass {
            final_verdict = HilVerdict::Diff;
        }
        final_verdict.as_str().clone_into(&mut snap.verdict);
        if !diff.regressions.is_empty() {
            println!("Baseline regressions:");
            for r in &diff.regressions {
                println!("  [REGR] {r}");
            }
        }
        if !diff.drifts.is_empty() {
            println!("Baseline drifts:");
            for d in &diff.drifts {
                println!("  [DIFF] {d}");
            }
        }
        if !diff.volatile_notes.is_empty() {
            println!("Baseline volatile (live AE/clock, informational):");
            for n in &diff.volatile_notes {
                println!("  [VOL ] {n}");
            }
        }
    }

    let soc_sum = snap.battery_soc_pct.map_or_else(String::new, |s| format!(" soc {s}%"));
    println!(
        "HIL [{}] {} v{} | bat {} mV{soc_sum} | temp {} C | LV {:.2} fps | verdict {}",
        snap.profile, snap.model, snap.bridge_ver, snap.battery_mv, snap.temp_c, snap.fps, snap.verdict
    );
    for c in &snap.checks {
        println!("  [{:<4}] {:<24} {}  (expect: {})", c.status.as_str(), c.id, c.observed, c.expected);
    }
    if let Some(jp) = &opts.json_out {
        write(jp, snap.to_json().as_bytes())?;
        println!("wrote HIL ledger -> {}", jp.display());
    }

    let msg = match final_verdict {
        HilVerdict::Pass => return Ok(()),
        HilVerdict::Diff => "HIL verdict DIFF: register/state drift detected vs baseline",
        HilVerdict::Fail => "HIL verdict FAIL: one or more invariants or regressions failed",
    };
    Err(CliError::with_code(final_verdict.exit_code(), msg))
}

// minimal zero-dependency JSON writer and parser for `dp2m-hil-v1`

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_opt_str(s: Option<&str>) -> String {
    s.map_or_else(|| "null".into(), json_str)
}

fn json_hex32(v: u32) -> String {
    json_str(&format!("{v:#010x}"))
}

fn json_opt_hex32(v: Option<u32>) -> String {
    v.map_or_else(|| "null".into(), json_hex32)
}

#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(BTreeMap<String, JsonVal>),
}

struct JsonObj<'a>(&'a BTreeMap<String, JsonVal>);

impl<'a> JsonObj<'a> {
    fn get(&self, k: &str) -> Result<&'a JsonVal, String> {
        self.0.get(k).ok_or_else(|| format!("missing JSON key '{k}'"))
    }
    fn req_str(&self, k: &str) -> Result<&'a str, String> {
        self.get(k)?.as_str()
    }
    fn opt_str(&self, k: &str) -> Result<Option<&'a str>, String> {
        match self.0.get(k) {
            None | Some(JsonVal::Null) => Ok(None),
            Some(v) => Ok(Some(v.as_str()?)),
        }
    }
    fn opt_bool(&self, k: &str) -> Result<Option<bool>, String> {
        match self.0.get(k) {
            None | Some(JsonVal::Null) => Ok(None),
            Some(JsonVal::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(format!("JSON key '{k}' expected bool or null")),
        }
    }
    fn req_u64(&self, k: &str) -> Result<u64, String> {
        match self.get(k)? {
            JsonVal::Num(n) => n.parse::<u64>().map_err(|_| format!("bad u64 for '{k}': {n}")),
            _ => Err(format!("JSON key '{k}' expected number")),
        }
    }
    fn opt_u64(&self, k: &str) -> Result<Option<u64>, String> {
        match self.0.get(k) {
            None | Some(JsonVal::Null) => Ok(None),
            Some(JsonVal::Num(n)) => n.parse::<u64>().map(Some).map_err(|_| format!("bad u64 for '{k}': {n}")),
            Some(_) => Err(format!("JSON key '{k}' expected number or null")),
        }
    }
    fn req_i64(&self, k: &str) -> Result<i64, String> {
        match self.get(k)? {
            JsonVal::Num(n) => n.parse::<i64>().map_err(|_| format!("bad i64 for '{k}': {n}")),
            _ => Err(format!("JSON key '{k}' expected integer")),
        }
    }
    fn req_int<T: TryFrom<i64>>(&self, k: &str) -> Result<T, String> {
        let v = self.req_i64(k)?;
        T::try_from(v).map_err(|_| format!("JSON key '{k}' out of range: {v}"))
    }
    fn opt_int<T: TryFrom<u64>>(&self, k: &str) -> Result<Option<T>, String> {
        self.opt_u64(k)?
            .map(|v| T::try_from(v).map_err(|_| format!("JSON key '{k}' out of range: {v}")))
            .transpose()
    }
    fn req_f64(&self, k: &str) -> Result<f64, String> {
        match self.get(k)? {
            JsonVal::Num(n) => n.parse::<f64>().map_err(|_| format!("bad f64 for '{k}': {n}")),
            _ => Err(format!("JSON key '{k}' expected float")),
        }
    }
    fn req_hex_u32(&self, k: &str) -> Result<u32, String> {
        let s = self.req_str(k)?;
        let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
        u32::from_str_radix(h, 16).map_err(|_| format!("bad hex u32 for '{k}': {s}"))
    }
    fn opt_hex_u32(&self, k: &str) -> Result<Option<u32>, String> {
        match self.opt_str(k)? {
            None => Ok(None),
            Some(s) => {
                let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
                u32::from_str_radix(h, 16)
                    .map(Some)
                    .map_err(|_| format!("bad hex u32 for '{k}': {s}"))
            }
        }
    }
    fn req_arr(&self, k: &str) -> Result<&'a [JsonVal], String> {
        match self.get(k)? {
            JsonVal::Arr(v) => Ok(v),
            _ => Err(format!("JSON key '{k}' expected array")),
        }
    }
    fn req_str_map(&self, k: &str) -> Result<BTreeMap<String, String>, String> {
        let o = self.get(k)?.as_obj()?;
        let mut out = BTreeMap::new();
        for (mk, mv) in o.0 {
            out.insert(mk.clone(), mv.as_str()?.to_owned());
        }
        Ok(out)
    }
}

impl JsonVal {
    fn as_obj(&self) -> Result<JsonObj<'_>, String> {
        match self {
            Self::Obj(m) => Ok(JsonObj(m)),
            _ => Err("expected JSON object".into()),
        }
    }

    fn as_str(&self) -> Result<&str, String> {
        match self {
            Self::Str(s) => Ok(s),
            _ => Err("expected JSON string".into()),
        }
    }

    fn parse(src: &str) -> Result<Self, String> {
        let mut p = JsonParser { b: src.as_bytes(), i: 0, depth: 0 };
        let v = p.val()?;
        p.ws();
        if p.i != p.b.len() {
            return Err(format!("trailing JSON bytes at offset {}", p.i));
        }
        Ok(v)
    }
}

/// ledger nesting is 2 levels; the cap keeps hostile baselines from overflowing the stack
const JSON_MAX_DEPTH: usize = 16;

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl JsonParser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, ch: u8) -> Result<(), String> {
        self.ws();
        if self.peek() == Some(ch) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at offset {}", char::from(ch), self.i))
        }
    }

    fn val(&mut self) -> Result<JsonVal, String> {
        self.ws();
        match self.peek().ok_or("unexpected EOF in JSON")? {
            c @ (b'{' | b'[') => {
                if self.depth >= JSON_MAX_DEPTH {
                    return Err(format!("JSON nesting exceeds {JSON_MAX_DEPTH} levels at offset {}", self.i));
                }
                self.depth += 1;
                let v = if c == b'{' { self.obj() } else { self.arr() };
                self.depth -= 1;
                v
            }
            b'"' => self.str_val().map(JsonVal::Str),
            b't' => self.lit(b"true", JsonVal::Bool(true)),
            b'f' => self.lit(b"false", JsonVal::Bool(false)),
            b'n' => self.lit(b"null", JsonVal::Null),
            b'-' | b'0'..=b'9' => self.num(),
            c => Err(format!("unexpected JSON char '{}' at offset {}", char::from(c), self.i)),
        }
    }

    fn lit(&mut self, pat: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.b[self.i..].starts_with(pat) {
            self.i += pat.len();
            Ok(val)
        } else {
            Err(format!("invalid JSON literal at offset {}", self.i))
        }
    }

    fn num(&mut self) -> Result<JsonVal, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while self.i < self.b.len()
            && matches!(self.b[self.i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
        {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "invalid UTF-8 number")?;
        Ok(JsonVal::Num(s.to_owned()))
    }

    fn str_val(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.b.get(self.i).ok_or("unterminated JSON escape")?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = self.b.get(self.i..self.i + 4).ok_or("short \\u escape")?;
                            self.i += 4;
                            let code = u32::from_str_radix(
                                std::str::from_utf8(hex).map_err(|_| "bad \\u utf8")?,
                                16,
                            )
                            .map_err(|_| "bad \\u hex")?;
                            out.push(char::from_u32(code).ok_or("invalid unicode scalar")?);
                        }
                        other => return Err(format!("unknown JSON escape '\\{}'", char::from(other))),
                    }
                }
                _ => {
                    let start = self.i - 1;
                    while self.i < self.b.len() && self.b[self.i] != b'"' && self.b[self.i] != b'\\' {
                        self.i += 1;
                    }
                    let chunk = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "invalid UTF-8 in JSON string")?;
                    out.push_str(chunk);
                }
            }
        }
        Err("unterminated JSON string".into())
    }

    fn arr(&mut self) -> Result<JsonVal, String> {
        self.eat(b'[')?;
        let mut out = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(JsonVal::Arr(out));
        }
        loop {
            out.push(self.val()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(JsonVal::Arr(out));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.i)),
            }
        }
    }

    fn obj(&mut self) -> Result<JsonVal, String> {
        self.eat(b'{')?;
        let mut out = BTreeMap::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(JsonVal::Obj(out));
        }
        loop {
            self.ws();
            let k = self.str_val()?;
            self.eat(b':')?;
            let v = self.val()?;
            out.insert(k, v);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(JsonVal::Obj(out));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.i)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bridge_info(model_digit: u8, bat_mv: Option<u32>, temp_c: Option<i32>) -> BridgeInfo {
        let spec = HilModelSpec::for_digit(model_digit).unwrap_or(&HIL_DP2M);
        BridgeInfo {
            model_digit,
            ver_minor: b'5',
            uptime_ms: 453_710,
            screen_id: 0x15,
            cm: 15,
            grid: 3,
            expo_mode: 6,
            exp_comp: 9,
            focus_mode: 3,
            focus_pos: 0,
            nv_block: spec.nv_block,
            clut: 0xA07D_EC54,
            osd_fb: 0xA213_0000,
            argb_fb: 0xA21D_8C00,
            lv_y: 0xA243_F600,
            lv_cb: 0xA248_A600,
            lv_cr: 0xA249_D200,
            lv_fcnt: 12_351,
            bat_mv,
            imager_temp: temp_c,
            shutter_cnt: Some(6992),
        }
    }

    fn sample_snapshot() -> HilSnapshot {
        let mut fpga_anchors = BTreeMap::new();
        fpga_anchors.insert("0x00".into(), "0x10".into());
        fpga_anchors.insert("0x01".into(), "0x20".into());
        fpga_anchors.insert("0x0c".into(), "0x21".into());
        fpga_anchors.insert("0x11".into(), "0x10".into());
        fpga_anchors.insert("0x60".into(), "0x80".into());

        let mut f20_anchors = BTreeMap::new();
        f20_anchors.insert("0x00".into(), "0x14".into());
        f20_anchors.insert("0x32".into(), "0x00".into());
        f20_anchors.insert("0x33".into(), "0x01".into());
        f20_anchors.insert("0x34".into(), "0x25".into());

        HilSnapshot {
            schema: HIL_SCHEMA_V1.into(),
            timestamp_utc: 1_767_225_600,
            profile: "readonly".into(),
            model: "DP2M".into(),
            bridge_ver: "1.05".into(),
            uptime_ms: 453_710,
            battery_mv: 3434,
            battery_soc_pct: Some(84),
            battery_boot_mv: Some(3984),
            temp_c: 29,
            shutter_count: 6992,
            screen_id: 0x15,
            fcnt: 12_351,
            fps: 29.02,
            clk_120: Some(0x0000_0D80),
            clk_12c: Some(0x227E_0000),
            gpio_led: Some(0),
            gpio_fpga_susp: Some(0x37),
            gpio_fpga_ack: Some(0x08),
            gpio_vtt: Some(0x20),
            gpio_f20_pwr: Some(0x08),
            mmio_widened_ok: Some(true),
            rec_refcnt_hex: Some("0000000000000000".into()),
            upd_can_update: Some(0),
            upd_err_code: Some(0),
            img_state_hex: Some("00030800010000000804000000005a0a".into()),
            fpga_clients: Some(0x0004),
            fpga_anchors,
            fpga_mirror_match: Some(244),
            fpga_dump_hex: None,
            f20_anchors,
            f20_dump_hex: None,
            dark_cache: vec![DarkCacheDesc {
                slot: 0,
                temp_c: 29,
                owner: 0xFFFF_FFFF,
                exposure_us: 1_000_000,
                reset_mode: 1,
                size: 1,
                fbid: 0x1C,
            }],
            cs_magics: vec!["C4C5".into(), "FX07".into(), "QS04".into(), "GL01".into(), "AE01".into(), "CM01".into()],
            checks: vec![
                CheckRow::new("bridge_preflight", CheckStatus::Pass, "DP2M v1.05", "OK"),
                CheckRow::new("mmio_im_rec0", CheckStatus::Pass, "0x00000000", "PTP_OK"),
            ],
            verdict: "PASS".into(),
        }
    }

    #[test]
    fn model_specs_cover_all_three_merrill_models_with_consistent_deltas() {
        let (s1, s2, s3) = (&HIL_DP1M, &HIL_DP2M, &HIL_DP3M);
        for (s, digit, model) in [(s1, b'1', CameraModel::Dp1m), (s2, b'2', CameraModel::Dp2m), (s3, b'3', CameraModel::Dp3m)] {
            assert_eq!(HilModelSpec::for_digit(digit), Some(s));
            assert_eq!((s.model, s.model_digit), (model, digit));
        }
        assert_eq!(HilModelSpec::for_digit(b'9'), None);

        // cross-model RAM deltas verified across all 3 ROMs
        assert_eq!(s1.fpga_mirror.unwrap() - s2.fpga_mirror.unwrap(), 0x668);
        assert_eq!(s3.fpga_mirror.unwrap() - s2.fpga_mirror.unwrap(), 0x2C88);
        assert_eq!(s1.dark_cache.unwrap() - s2.dark_cache.unwrap(), 0x750);
        assert_eq!(s3.dark_cache.unwrap() - s2.dark_cache.unwrap(), 0xB30);
        assert_eq!(s1.rec_refcnt.unwrap() - s2.rec_refcnt.unwrap(), 0x750);
        assert_eq!(s3.rec_refcnt.unwrap() - s2.rec_refcnt.unwrap(), 0xB30);
        assert_eq!(s1.fpga_clients.unwrap() - s2.fpga_clients.unwrap(), 0x748);
        assert_eq!(s3.fpga_clients.unwrap() - s2.fpga_clients.unwrap(), 0xB28);
        assert_eq!(s1.power_mgr - s2.power_mgr, 0x750);
        assert_eq!(s3.power_mgr - s2.power_mgr, 0xB30);
        assert_eq!((s1.power_mgr, s2.power_mgr, s3.power_mgr), (0xA07D_DE9C, 0xA07D_D74C, 0xA07D_E27C));

        let mut wrong_nv = sample_bridge_info(b'2', Some(3800), Some(29));
        assert_eq!(HilModelSpec::for_bridge(&wrong_nv), Some(s2));
        wrong_nv.nv_block = s1.nv_block;
        assert_eq!(HilModelSpec::for_bridge(&wrong_nv), None);
    }

    #[test]
    fn lv_fps_uses_rtos_uptime_handles_wrap_and_falls_back_to_host() {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // 30 frames over exactly 1000 ms of camera uptime
        assert!(close(compute_lv_fps(12_351, 453_710, 12_381, 454_710, 1.0), 30.0));
        // RTOS clock wins over a slow host (USB round trips stretch host dt to 1.2 s)
        assert!(close(compute_lv_fps(100, 5_000, 130, 6_000, 1.2), 30.0));
        assert!(close(compute_lv_fps(0, 0, 29, 1_000, 0.97), 29.0));
        // frame counter and uptime both wrap
        assert!(close(compute_lv_fps(u32::MAX - 9, u32::MAX - 499, 20, 500, 1.0), 30.0));
        // zero or > 10 s uptime delta uses host time
        assert!(close(compute_lv_fps(0, 7_000, 30, 7_000, 1.0), 30.0));
        assert!(close(compute_lv_fps(0, 7_000, 30, 17_001, 1.0), 30.0));
        assert!(close(compute_lv_fps(0, 7_000, 30, 6_000, 1.0), 30.0), "backwards uptime wraps > 10 s");
        assert!(close(compute_lv_fps(0, 7_000, 300, 17_000, 2.0), 30.0), "exactly 10 s stays on RTOS clock");
        // degenerate host dt never divides by zero
        assert!(compute_lv_fps(0, 0, 0, 0, 0.0).is_finite());
    }

    #[test]
    fn power_telemetry_decodes_live_dp2m_gauge_and_rejects_garbage() {
        let live = [0x54, 0x01, 0x0F, 0x90, 0x0D, 0xE9, 0x00, 0x00];
        assert_eq!(
            PowerTelemetry::decode(&live),
            Some(PowerTelemetry { soc_pct: 84, boot_mv: 3984, live_mv: 3561 })
        );
        assert_eq!(PowerTelemetry::decode(&live[..6]).map(|p| p.live_mv), Some(3561));
        assert!(PowerTelemetry::decode(&live[..5]).is_none());
        let mut b = live;
        b[0] = 100;
        assert!(PowerTelemetry::decode(&b).is_some());
        b[0] = 101;
        assert!(PowerTelemetry::decode(&b).is_none());
        for (mv, ok) in [(2499u16, false), (2500, true), (4500, true), (4501, false), (0, false), (0xFFFF, false)] {
            let mut b = live;
            b[2..4].copy_from_slice(&mv.to_be_bytes());
            assert_eq!(PowerTelemetry::decode(&b).is_some(), ok, "boot_mv={mv}");
        }
    }

    #[test]
    fn preflight_allows_lv_sag_only_with_gauge_soc_above_level4() {
        let p = |soc: u8| Some(PowerTelemetry { soc_pct: soc, boot_mv: 3984, live_mv: 3561 });
        let lv = |mv: u32| sample_bridge_info(b'2', Some(mv), Some(29));
        let smoke = HilOpts { profile: HilProfile::Smoke, ..HilOpts::default() };
        assert!(check_preflight_guards(&lv(3561), p(84), &smoke).is_ok(), "live DP2M LV sag at 84% SOC");
        assert!(check_preflight_guards(&lv(3400), p(61), &smoke).is_ok());
        assert!(check_preflight_guards(&lv(3399), p(84), &smoke).is_err());
        assert!(check_preflight_guards(&lv(3561), p(60), &smoke).is_err(), "level 4 is strictly > 60%");
        let e = check_preflight_guards(&lv(3561), None, &smoke).unwrap_err();
        assert!(e.contains("soc n/a") && e.contains("3650"), "{e}");
        assert!(check_preflight_guards(&lv(3199), p(100), &smoke).is_err(), "hard floor");

        // an explicit --min-bat is always enforced, even with a full gauge
        let pinned = HilOpts { min_bat_mv: Some(3650), ..smoke };
        assert!(check_preflight_guards(&lv(3561), p(84), &pinned).is_err());
        assert!(check_preflight_guards(&lv(3650), p(84), &pinned).is_ok());

        // readonly interactive also defaults to the 3650 mV floor and gets the same allowance
        let ro_int = HilOpts { interactive: true, ..HilOpts::default() };
        assert!(check_preflight_guards(&lv(3561), p(84), &ro_int).is_ok());
        assert!(check_preflight_guards(&lv(3561), None, &ro_int).is_err());
        // plain readonly keeps its 3200 mV floor regardless of SOC
        let ro = HilOpts::default();
        assert!(check_preflight_guards(&lv(3200), p(5), &ro).is_ok());
        assert!(check_preflight_guards(&lv(3199), p(100), &ro).is_err());
    }

    #[test]
    fn verdict_exit_codes_are_distinct() {
        assert_eq!(HilVerdict::Pass.exit_code(), 0);
        assert_eq!(HilVerdict::Fail.exit_code(), HIL_EXIT_FAIL);
        assert_eq!(HilVerdict::Diff.exit_code(), HIL_EXIT_DIFF);
        assert_eq!((HIL_EXIT_FAIL, HIL_EXIT_DIFF, HIL_EXIT_PREFLIGHT), (1, 2, 3));
        assert_eq!(CliError::from("x".to_owned()).code, 1);
        assert_eq!(CliError::with_code(HIL_EXIT_PREFLIGHT, "PREFLIGHT_ABORT").code, 3);
    }

    #[test]
    fn preflight_guards_fail_closed_on_battery_temp_model_and_nv_mismatch() {
        let ro = HilOpts::default();
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3200), Some(55)), None, &ro).is_ok());
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3199), Some(29)), None, &ro).is_err());
        assert!(check_preflight_guards(&sample_bridge_info(b'2', None, Some(29)), None, &ro).is_err());
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3800), Some(56)), None, &ro).is_err());
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3800), Some(-128)), None, &ro).is_err());
        assert!(check_preflight_guards(&sample_bridge_info(b'9', Some(3800), Some(29)), None, &ro).is_err());

        let smoke = HilOpts { profile: HilProfile::Smoke, ..HilOpts::default() };
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3649), Some(29)), None, &smoke).is_err());
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3650), Some(29)), None, &smoke).is_ok());

        let mut bad_nv = sample_bridge_info(b'1', Some(3800), Some(29));
        bad_nv.nv_block = HIL_DP2M.nv_block;
        assert!(check_preflight_guards(&bad_nv, None, &ro).is_err());

        let exp_dp3 = HilOpts { expect_model: Some(CameraModel::Dp3m), ..HilOpts::default() };
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3800), Some(29)), None, &exp_dp3).is_err());
    }

    #[test]
    fn dark_cache_decoder_enforces_2p5s_cutoff_and_big_endian_fields() {
        let mut raw = [0u8; 64];
        // slot 0: temp -5 C, idle owner, 2,499,999 us (0x0026_259F -> cacheable), size=1 (4 slots), fbid=0x1C
        raw[0] = (-5i8) as u8;
        raw[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        raw[8..12].copy_from_slice(&(DARK_CACHE_CUTOFF_US - 1).to_be_bytes());
        raw[12] = 2;
        raw[13] = 1;
        raw[14] = 0x1C;
        // slot 1: temp 31 C, active owner 7, 2,500,000 us (0x0026_25A0 -> NOT cacheable), size=5 (1 slot), fbid=0x1D
        raw[16] = 31;
        raw[20..24].copy_from_slice(&7u32.to_be_bytes());
        raw[24..28].copy_from_slice(&DARK_CACHE_CUTOFF_US.to_be_bytes());
        raw[28] = 1;
        raw[29] = 5;
        raw[30] = 0x1D;
        // slot 2: size=3 (2 slots), fbid=0x1E
        raw[45] = 3;
        raw[46] = 0x1E;
        raw[62] = 0x1F;

        let descs = DarkCacheDesc::decode_all(&raw).expect("decode 64 B dark_cache");
        assert_eq!(descs[0].temp_c, -5);
        assert_eq!(descs[0].owner, 0xFFFF_FFFF);
        assert_eq!(descs[0].exposure_us, 0x0026_259F);
        assert!(descs[0].is_cacheable());
        assert_eq!(descs[0].fbid, 0x1C);

        assert_eq!(descs[1].temp_c, 31);
        assert_eq!(descs[1].owner, 7);
        assert_eq!(descs[1].exposure_us, 0x0026_25A0);
        assert!(!descs[1].is_cacheable(), "exact 2.5s cutoff must NOT be cacheable");
        assert_eq!(descs[1].fbid, 0x1D);

        assert_eq!((descs[2].size, descs[2].fbid), (3, 0x1E));
        assert_eq!(descs[3].fbid, 0x1F);
    }

    #[test]
    fn dual_clock_and_cs_record_and_nvram_hygiene_decoders() {
        // live DP2M idle CLKSTOP 0x9000_012C = 0x227E_0000 + AXI bits 11,10,8,7 set
        let idle = DualClockState::decode(0x0000_0D80, 0x227E_0000);
        assert!(idle.rec0_fully_gated());
        assert!(idle.rec1_fully_gated());
        // ungating REC0 PCLK (bit 20) alone leaves AXI gated
        let half = DualClockState::decode(0x0000_0D80, 0x226E_0000);
        assert!(!half.rec0_pclk_stopped() && half.rec0_axi_stopped() && !half.rec0_fully_gated());
        // ungating REC0 AXI bits 8,7 too
        let running = DualClockState::decode(0x0000_0C00, 0x226E_0000);
        assert!(!running.rec0_pclk_stopped() && !running.rec0_axi_stopped() && running.rec1_fully_gated());

        let mut cs_buf = vec![0u8; CS_STRUCT_SIZE as usize];
        cs_buf[0x000..0x004].copy_from_slice(b"C4C5");
        cs_buf[0x11C..0x120].copy_from_slice(b"FX07");
        cs_buf[0x180..0x184].copy_from_slice(b"QS04");
        cs_buf[0x194..0x198].copy_from_slice(b"GL01");
        cs_buf[0x19A..0x19C].copy_from_slice(&0x0200u16.to_be_bytes());
        cs_buf[0x19C..0x1A0].copy_from_slice(b"AE01");
        cs_buf[0x1A4..0x1A8].copy_from_slice(b"CM01");
        let cs = CsRecordState::decode(&cs_buf).expect("decode cs");
        assert!(cs.all_magics_valid() && cs.prefs_clean() && cs.pocket_lock);

        let mut nv = vec![0u8; 0x3C4];
        nv[0x12] = NV_EXIF_META_MAX;
        nv[0x13] = NV_EXTRA_FX_MAX;
        assert!(check_nvram_hygiene(&nv).iter().all(|r| r.status == CheckStatus::Pass));
        nv[0x12] = NV_EXIF_META_MAX + 1;
        nv[0x108..0x10C].copy_from_slice(&0x02F5u32.to_be_bytes());
        let bad = check_nvram_hygiene(&nv);
        assert_eq!(bad[0].status, CheckStatus::Fail);
        assert_eq!(bad[1].status, CheckStatus::Fail);
    }

    #[test]
    fn json_roundtrip_and_baseline_semantic_diff() {
        let base = sample_snapshot();
        let json = base.to_json();
        let parsed = HilSnapshot::from_json(&json).expect("round-trip parse dp2m-hil-v1 JSON");
        assert_eq!(parsed, base);

        // volatile-only changes must PASS with zero drifts
        let mut volatile = base.clone();
        volatile.timestamp_utc += 3600;
        volatile.uptime_ms += 90_000;
        volatile.battery_mv = 4010;
        volatile.temp_c = 34;
        volatile.shutter_count += 12;
        volatile.fcnt += 5000;
        volatile.fps = 28.40;
        volatile.battery_soc_pct = Some(41);
        volatile.battery_boot_mv = None;
        let d_ok = diff_baseline(&volatile, &base);
        assert_eq!(d_ok.verdict, HilVerdict::Pass);
        assert!(d_ok.regressions.is_empty() && d_ok.drifts.is_empty() && d_ok.volatile_notes.is_empty());

        // FPGA anchor register drift must report DIFF
        let mut drifted = volatile.clone();
        drifted.fpga_anchors.insert("0x60".into(), "0x87".into());
        let d_drift = diff_baseline(&drifted, &base);
        assert_eq!(d_drift.verdict, HilVerdict::Diff);
        assert!(d_drift.drifts.iter().any(|s| s.contains("fpga[0x60]")));

        // invariant regression must report FAIL
        let mut regressed = volatile;
        regressed.checks[1].status = CheckStatus::Fail;
        let d_fail = diff_baseline(&regressed, &base);
        assert_eq!(d_fail.verdict, HilVerdict::Fail);
        assert!(d_fail.regressions.iter().any(|s| s.contains("mmio_im_rec0")));
    }

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|&x| x.to_owned()).collect()
    }

    #[test]
    fn hil_cli_defaults_flags_and_fail_closed_rejections() {
        let (dev, o) = parse_hil_args(&[]).expect("empty argv uses defaults");
        assert_eq!(dev, "");
        assert_eq!(o.profile, HilProfile::Readonly);
        assert_eq!((o.max_temp_c, o.min_bat_mv, o.interactive), (DEFAULT_MAX_TEMP_C, None, false));
        assert!(o.json_out.is_none() && o.baseline.is_none() && o.syms.is_none());
        assert!(o.expect_model.is_none() && o.expect_ver.is_none());

        let (dev, o) = parse_hil_args(&argv(&[
            "--device", "SIGMA", "--profile", "smoke", "--json", "/tmp/h.json", "--baseline", "/tmp/b.json",
            "--syms", "out/m6m/m6m.syms", "--expect-model", "DP3M", "--expect-ver", "1.02", "--min-bat", "3700",
            "--max-temp", "45", "--interactive",
        ]))
        .expect("full flag set");
        assert_eq!(dev, "SIGMA");
        assert_eq!(o.profile, HilProfile::Smoke);
        assert_eq!(o.json_out.as_deref(), Some(Path::new("/tmp/h.json")));
        assert_eq!(o.baseline.as_deref(), Some(Path::new("/tmp/b.json")));
        assert_eq!(o.syms.as_deref(), Some(Path::new("out/m6m/m6m.syms")));
        assert_eq!(o.expect_model, Some(CameraModel::Dp3m));
        assert_eq!(o.expect_ver.as_deref(), Some("1.02"));
        assert_eq!((o.min_bat_mv, o.max_temp_c, o.interactive), (Some(3700), 45, true));

        for p in ["readonly", "smoke", "fpga", "peaking"] {
            let (_, o) = parse_hil_args(&argv(&["--profile", p])).expect("known profile");
            assert_eq!(o.profile.as_str(), p);
        }
        for bad in [
            &["--profile", "write"][..],
            &["--profile"],
            &["--profile", "--interactive"],
            &["--bogus"],
            &["--min-bat-mv", "3300"],
            &["stray"],
            &["--expect-model", "dp4m"],
            &["--expect-ver", "105"],
            &["--expect-ver", "1.5"],
            &["--min-bat", "3199"],
            &["--min-bat", "-1"],
            &["--max-temp", "56"],
            &["--max-temp", "-100"],
            &["--max-temp", "hot"],
        ] {
            assert!(parse_hil_args(&argv(bad)).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn bridge_version_is_ascii_minor_and_battery_floor_is_hard() {
        let info = sample_bridge_info(b'2', Some(3800), Some(29));
        assert_eq!(bridge_ver(&info), "1.05");
        let ok_ver = HilOpts { expect_ver: Some("1.05".into()), ..HilOpts::default() };
        assert!(check_preflight_guards(&info, None, &ok_ver).is_ok());
        let bad_ver = HilOpts { expect_ver: Some("1.04".into()), ..HilOpts::default() };
        assert!(check_preflight_guards(&info, None, &bad_ver).is_err());

        let mut raw_minor = sample_bridge_info(b'2', Some(3800), Some(29));
        raw_minor.ver_minor = 5;
        assert!(check_preflight_guards(&raw_minor, None, &HilOpts::default()).is_err());

        // a struct-built override below the floor must still refuse a 3199 mV pack
        let lowered = HilOpts { min_bat_mv: Some(1000), ..HilOpts::default() };
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3199), Some(29)), None, &lowered).is_err());
        let raised = HilOpts { min_bat_mv: Some(3900), ..HilOpts::default() };
        assert!(check_preflight_guards(&sample_bridge_info(b'2', Some(3800), Some(29)), None, &raised).is_err());
    }

    #[test]
    fn nvram_extra_fx_and_cs_sanitizer_mirror_firmware_clamps() {
        let mut nv = vec![0u8; 0x3C4];
        for v in 0..=u8::MAX {
            let ok = matches!(v & 0x1C, 0 | 4 | 8 | 12 | 16);
            nv[0x13] = v;
            let rows = check_nvram_hygiene(&nv);
            assert_eq!(rows[0].status == CheckStatus::Pass, ok, "nv_extra_fx={v:#04x}");
        }

        let mut cs_buf = vec![0u8; CS_STRUCT_SIZE as usize];
        let mut cs = CsRecordState::decode(&cs_buf).expect("decode zeroed cs");
        assert!(!cs.all_magics_valid() && cs.prefs_clean() && cs.iq_cur_valid());
        cs.iq_cur = [0xC0, 0];
        assert!(!cs.iq_cur_valid(), "dr=3 is sanitized to 0 by firmware");
        cs.iq_cur = [0x80, 0x24];
        assert!(cs.iq_cur_valid(), "dr=2 long_exp=9");
        cs.iq_cur = [0, 0x28];
        assert!(!cs.iq_cur_valid(), "long_exp=10");
        cs.prefs = 5 << 4;
        assert!(!cs.prefs_clean(), "fbrk_cnt=5");
        cs.prefs = 3 << 7;
        assert!(!cs.prefs_clean(), "fbrk_dir=3");
        assert!(CsRecordState::decode(&cs_buf[..0x1AF]).is_err());
        cs_buf[0x198] = 0xC0;
        assert!(!CsRecordState::decode(&cs_buf).unwrap().iq_cur_valid());
    }

    #[test]
    fn baseline_diff_catches_fps_drop_missing_checks_and_dump_drift() {
        let base = sample_snapshot();

        let mut slow = base.clone();
        slow.fps = 25.0;
        let d = diff_baseline(&slow, &base);
        assert_eq!(d.verdict, HilVerdict::Fail);
        assert!(d.regressions.iter().any(|s| s.contains("lv_fps")));
        slow.screen_id = 0x1B;
        assert_eq!(diff_baseline(&slow, &base).verdict, HilVerdict::Pass, "fps only compared at same screen");

        let mut missing = base.clone();
        missing.checks.pop();
        let d = diff_baseline(&missing, &base);
        assert_eq!(d.verdict, HilVerdict::Diff);
        assert!(d.drifts.iter().any(|s| s.contains("mmio_im_rec0") && s.contains("missing")));

        let mut no_dark = base.clone();
        no_dark.dark_cache.clear();
        assert!(diff_baseline(&no_dark, &base).drifts.iter().any(|s| s.starts_with("dark_cache")));

        let mut b2 = base.clone();
        let mut c2 = base;
        b2.f20_dump_hex = Some("1400".into());
        c2.f20_dump_hex = Some("1401".into());
        assert!(diff_baseline(&c2, &b2).drifts.iter().any(|s| s == "f20_dump[0x01]: 0x00 -> 0x01"));
        c2.f20_dump_hex = Some("14\u{e9}0".into());
        assert!(diff_baseline(&c2, &b2).drifts.iter().any(|s| s.contains("unparseable")));
        c2.f20_dump_hex = Some("140000".into());
        assert!(diff_baseline(&c2, &b2).drifts.iter().any(|s| s.contains("length 2 -> 3")));
    }

    #[test]
    fn older_v1_ledgers_without_battery_gauge_fields_still_parse() {
        let base = sample_snapshot();
        let json = base.to_json();
        assert!(json.contains("\"battery_soc_pct\": 84,") && json.contains("\"battery_boot_mv\": 3984,"));
        let old = json.replace("  \"battery_soc_pct\": 84,\n", "").replace("  \"battery_boot_mv\": 3984,\n", "");
        assert!(!old.contains("battery_soc_pct") && !old.contains("battery_boot_mv"));
        let parsed = HilSnapshot::from_json(&old).expect("pre-gauge dp2m-hil-v1 ledger");
        assert_eq!((parsed.battery_soc_pct, parsed.battery_boot_mv), (None, None));
        assert_eq!(parsed, HilSnapshot { battery_soc_pct: None, battery_boot_mv: None, ..base.clone() });

        let none = HilSnapshot { battery_soc_pct: None, battery_boot_mv: None, ..base };
        let nj = none.to_json();
        assert!(nj.contains("\"battery_soc_pct\": null,"));
        assert_eq!(HilSnapshot::from_json(&nj).expect("null gauge fields"), none);
        assert!(HilSnapshot::from_json(&json.replace("\"battery_soc_pct\": 84,", "\"battery_soc_pct\": 256,")).is_err());
    }

    #[test]
    fn baseline_diff_treats_live_ae_and_clk120_bit14_as_volatile() {
        // healthy Still LV captures minutes apart on real DP2M silicon
        let mut base = sample_snapshot();
        base.clk_120 = Some(0xC14B_4DB6);
        let mut f20 = vec![0u8; F20_REG_COUNT];
        f20[0x00] = 0x14;
        let mut fpga = vec![0u8; FPGA_REG_COUNT];
        fpga[0x00] = 0x10;
        fpga[0x0C] = 0x21;
        fpga[0x20] = 0xA1;
        base.f20_dump_hex = Some(encode_hex(&f20));
        base.fpga_dump_hex = Some(encode_hex(&fpga));

        let mut cur = base.clone();
        cur.clk_120 = Some(0xC14B_0DB6);
        let mut f20c = f20.clone();
        for reg in [0x03usize, 0x27, 0x32, 0x33, 0x34, 0x78, 0x7F, 0x83, 0xB6, 0xBA, 0xBF] {
            f20c[reg] ^= 0x5A;
        }
        cur.f20_dump_hex = Some(encode_hex(&f20c));
        cur.f20_anchors = collect_f20_anchors(&f20c);
        base.f20_anchors = collect_f20_anchors(&f20);
        let mut fpgac = fpga.clone();
        fpgac[0x20] = 0x00;
        cur.fpga_dump_hex = Some(encode_hex(&fpgac));

        let d = diff_baseline(&cur, &base);
        assert_eq!(d.verdict, HilVerdict::Pass, "drifts: {:?}", d.drifts);
        assert!(d.drifts.is_empty() && d.regressions.is_empty());
        assert!(d.volatile_notes.iter().any(|s| s == "clk_120: 0xc14b4db6 -> 0xc14b0db6"));
        assert!(d.volatile_notes.iter().any(|s| s == "fpga_dump[0x20]: 0xa1 -> 0x00"));
        assert!(d.volatile_notes.iter().any(|s| s.starts_with("f20[0x33]")));
        assert!(d.volatile_notes.iter().any(|s| s.starts_with("f20_dump[0xbf]")));
        // 11 dump bytes + 3 anchors + clk_120 + fpga 0x20
        assert_eq!(d.volatile_notes.len(), 16);

        // REC0 AXI gate bit 8 is structural even when bit 14 also toggles
        let mut rec0 = cur.clone();
        rec0.clk_120 = Some(0xC14B_0CB6);
        let d = diff_baseline(&rec0, &base);
        assert_eq!(d.verdict, HilVerdict::Diff);
        assert!(d.drifts.iter().any(|s| s.starts_with("clk_120")));
        let mut rec1 = cur.clone();
        rec1.clk_120 = Some(0xC14B_45B6);
        assert_eq!(diff_baseline(&rec1, &base).verdict, HilVerdict::Diff, "REC1 bit 11");
        let mut other = cur.clone();
        other.clk_120 = Some(0xC14B_4DB7);
        assert_eq!(diff_baseline(&other, &base).verdict, HilVerdict::Diff, "bit 0");

        // F20 sensor ID stays a strict anchor in both the anchor map and the dump
        let mut sensor = cur.clone();
        let mut f20s = f20c.clone();
        f20s[0x00] = 0x15;
        sensor.f20_dump_hex = Some(encode_hex(&f20s));
        sensor.f20_anchors = collect_f20_anchors(&f20s);
        let d = diff_baseline(&sensor, &base);
        assert_eq!(d.verdict, HilVerdict::Diff);
        assert!(d.drifts.iter().any(|s| s == "f20[0x00]: 0x14 -> 0x15"));
        assert!(d.drifts.iter().any(|s| s == "f20_dump[0x00]: 0x14 -> 0x15"));
        // neighbours of the volatile ranges are structural
        for reg in [0x02usize, 0x26, 0x35, 0x77, 0x84, 0xB5, 0xC0] {
            let mut n = cur.clone();
            let mut f = f20c.clone();
            f[reg] ^= 1;
            n.f20_dump_hex = Some(encode_hex(&f));
            assert_eq!(diff_baseline(&n, &base).verdict, HilVerdict::Diff, "f20 reg {reg:#04x}");
        }

        // FPGA reset/anchor byte 0x0c stays strict in the dump and the anchor map
        let mut rst = cur.clone();
        let mut fr = fpgac.clone();
        fr[0x0C] = 0x20;
        rst.fpga_dump_hex = Some(encode_hex(&fr));
        rst.fpga_anchors.insert("0x0c".into(), "0x20".into());
        let d = diff_baseline(&rst, &base);
        assert_eq!(d.verdict, HilVerdict::Diff);
        assert!(d.drifts.iter().any(|s| s == "fpga_dump[0x0c]: 0x21 -> 0x20"));
        assert!(d.drifts.iter().any(|s| s == "fpga[0x0c]: 0x21 -> 0x20"));
        let mut fneigh = cur.clone();
        let mut fnb = fpgac.clone();
        fnb[0x21] = 1;
        fneigh.fpga_dump_hex = Some(encode_hex(&fnb));
        assert_eq!(diff_baseline(&fneigh, &base).verdict, HilVerdict::Diff, "fpga 0x21");

        // a check flipping to fail on top of volatile noise is still FAIL
        let mut failed = cur;
        failed.checks[1].status = CheckStatus::Fail;
        assert_eq!(diff_baseline(&failed, &base).verdict, HilVerdict::Fail);
    }

    #[test]
    fn json_parser_escapes_and_rejects_malformed_or_out_of_range() {
        let mut s = sample_snapshot();
        s.checks[0].observed = "quote\" back\\ nl\n tab\t ctl\u{1} uni \u{e9}".into();
        s.fpga_anchors.insert("k\"ey".into(), "v\\al".into());
        let parsed = HilSnapshot::from_json(&s.to_json()).expect("escaped strings round-trip");
        assert_eq!(parsed, s);

        let good = sample_snapshot().to_json();
        assert!(HilSnapshot::from_json(&good.replace("dp2m-hil-v1", "dp2m-hil-v2")).is_err());
        assert!(HilSnapshot::from_json(&good.replace("\"slot\": 0", "\"slot\": 256")).is_err());
        assert!(HilSnapshot::from_json(&good.replace("\"temp_c\": 29,", "\"temp_c\": 300,")).is_err());
        assert!(HilSnapshot::from_json(&good.replace("\"fpga_clients\": \"0x0004\"", "\"fpga_clients\": \"0x10000\"")).is_err());
        assert!(HilSnapshot::from_json(&good.replace("\"status\": \"pass\"", "\"status\": \"ok\"")).is_err());
        assert!(HilSnapshot::from_json(&good[..good.len() - 3]).is_err());
        assert!(HilSnapshot::from_json(&format!("{good}x")).is_err());
        assert!(JsonVal::parse(&"[".repeat(10_000)).is_err());
        assert!(JsonVal::parse(&format!("{}{}", "[".repeat(JSON_MAX_DEPTH), "]".repeat(JSON_MAX_DEPTH))).is_ok());
        assert!(JsonVal::parse(&format!("{}{}", "[".repeat(JSON_MAX_DEPTH + 1), "]".repeat(JSON_MAX_DEPTH + 1))).is_err());
        assert!(JsonVal::parse("\"\\ud800\"").is_err());
        assert!(JsonVal::parse("\"\\u00").is_err());
    }
}
