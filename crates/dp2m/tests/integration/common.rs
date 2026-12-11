use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dp2m_emu::image::CameraModel;
use dp2m_emu::verify::Build;
use rand::SeedableRng;
use rand::rngs::StdRng;

/// built firmware package, M5 image, stock ROM, & verify artifacts cached once per model
pub struct BuiltModel {
    pub build: Build,
    pub pkg: Vec<u8>,
    pub firm: Vec<u8>,
    pub stock: Vec<u8>,
}

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build_once(fw: &Path, pass_fw_arg: bool) -> BuiltModel {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).expect("system clock").as_nanos();
    let out = BuildDir(std::env::temp_dir().join(format!(
        "dp2m-test-build-{}-{seq}-{nonce}",
        std::process::id()
    )));
    std::fs::create_dir_all(&out.0).expect("create private test build directory");
    // never consume a user's out/ or local dp2m.fnl; tests target dp2m.example.fnl
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dp2m"));
    cmd.current_dir(&root).arg("build");
    if pass_fw_arg {
        cmd.arg(fw);
    }
    let result = cmd
        .args(["--config", "dp2m.example.fnl", "--out"])
        .arg(&out.0)
        .env("SOURCE_DATE_EPOCH", "1767225600")
        .output()
        .expect("run matching dp2m builder (clang & ld.lld must be on PATH)");
    assert!(
        result.status.success(),
        "private test firmware build failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let build = Build::load(&out.0, fw).expect("load fresh build artifacts");
    let pkg = std::fs::read(out.0.join(&build.pkg_name)).expect("read built package");
    let firm = std::fs::read(out.0.join("Firm.bin")).expect("read built Firm.bin");
    let stock = std::fs::read(fw).expect("read stock firmware package");
    std::fs::remove_dir_all(&out.0).expect("remove private test build artifacts");
    let _ = std::mem::ManuallyDrop::new(out);
    BuiltModel { build, pkg, firm, stock }
}

pub fn built_dp2m() -> &'static BuiltModel {
    static DP2M: OnceLock<BuiltModel> = OnceLock::new();
    DP2M.get_or_init(|| {
        let fw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/DP2MV105.bin");
        build_once(&fw, false)
    })
}

pub fn built_model(model: CameraModel) -> Option<&'static BuiltModel> {
    static DP1M: OnceLock<Option<BuiltModel>> = OnceLock::new();
    static DP3M: OnceLock<Option<BuiltModel>> = OnceLock::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    match model {
        CameraModel::Dp2m => Some(built_dp2m()),
        CameraModel::Dp1m => DP1M
            .get_or_init(|| {
                let fw = std::env::var_os("DP1M_FW")
                    .map_or_else(|| root.join("data/ref/DP1MV104.bin"), PathBuf::from);
                fw.is_file().then(|| build_once(&fw, true))
            })
            .as_ref(),
        CameraModel::Dp3m => DP3M
            .get_or_init(|| {
                let fw = std::env::var_os("DP3M_FW")
                    .map_or_else(|| root.join("data/ref/DP3MV102.bin"), PathBuf::from);
                fw.is_file().then(|| build_once(&fw, true))
            })
            .as_ref(),
    }
}

/// deterministic RNG honoring `DP2M_PBT_SEED` (decimal or `0x` hex) mixed w/ per-test tag
pub fn seeded_rng(tag: u64) -> StdRng {
    let base = std::env::var("DP2M_PBT_SEED")
        .ok()
        .and_then(|s| {
            let s = s.trim();
            s.strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .map_or_else(|| s.parse::<u64>().ok(), |h| u64::from_str_radix(h, 16).ok())
        })
        .unwrap_or(0xD200_2026_5EED_0001);
    StdRng::seed_from_u64(base ^ tag.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}
