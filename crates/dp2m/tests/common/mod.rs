use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use dp2m_emu::image::{load_syms, Sym};
use rand::rngs::StdRng;
use rand::SeedableRng;

/// built DP2M firmware package, M5 image, & M6M symbol table cached once per test binary
#[expect(clippy::allow_attributes, reason = "shared helper used by a subset of integration test binaries")]
#[allow(dead_code, reason = "shared across integration test targets")]
pub struct BuiltDp2m {
    pub pkg: Vec<u8>,
    pub firm: Vec<u8>,
    pub syms: BTreeMap<String, Sym>,
}

#[expect(clippy::allow_attributes, reason = "shared helper used by a subset of integration test binaries")]
#[allow(dead_code, reason = "shared across integration test targets")]
pub fn built_dp2m() -> &'static BuiltDp2m {
    static IMG: OnceLock<BuiltDp2m> = OnceLock::new();
    IMG.get_or_init(|| {
        with_fresh_build(|out, _| {
            let pkg = std::fs::read(out.join("DP2MV200.bin")).expect("read DP2MV200.bin");
            let firm = std::fs::read(out.join("Firm.bin")).expect("read Firm.bin");
            let syms = load_syms(&out.join("m6m/m6m.syms")).expect("read m6m.syms");
            BuiltDp2m { pkg, firm, syms }
        })
    })
}

/// deterministic RNG honoring `DP2M_PBT_SEED` (decimal or `0x` hex) mixed w/ per-test tag
#[expect(clippy::allow_attributes, reason = "shared helper used by a subset of integration test binaries")]
#[allow(dead_code, reason = "shared across integration test targets")]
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

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// build firmware once into a private temp dir via `dp2m` (`dp2m.example.fnl`, pinned `SOURCE_DATE_EPOCH`)
#[expect(clippy::allow_attributes, reason = "shared helper used by a subset of integration test binaries")]
#[allow(dead_code, reason = "shared across integration test targets")]
pub fn with_fresh_build<T>(f: impl FnOnce(&Path, &Path) -> T) -> T {
    with_fresh_build_for(None, f)
}

pub fn with_fresh_build_for<T>(fw: Option<&Path>, f: impl FnOnce(&Path, &Path) -> T) -> T {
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
    if let Some(fw) = fw {
        cmd.arg(fw);
    }
    let result = cmd
        .args(["--config", "dp2m.example.fnl", "--out"])
        .arg(&out.0)
        .env("SOURCE_DATE_EPOCH", "1767225600")
        .output()
        .expect("run matching dp2m builder (clang and ld.lld must be on PATH)");
    assert!(
        result.status.success(),
        "private test firmware build failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let val = f(&out.0, &root);
    std::fs::remove_dir_all(&out.0).expect("remove private test build artifacts");
    let _ = std::mem::ManuallyDrop::new(out);
    val
}
