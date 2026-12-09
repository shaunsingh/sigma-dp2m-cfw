//! host LLVM check: published packages are built by CI with clang/lld [`RELEASE_LLVM_MAJOR`];
//! other majors still build & verify, but their M6M/DOOM code bytes differ from releases

use std::process::Command;
use std::sync::Once;

/// LLVM major of the CI release build (`.github/workflows/ci.yml`, `flake.nix`)
pub const RELEASE_LLVM_MAJOR: u32 = 21;

/// warn once per process when `clang` / `ld.lld` on PATH are not LLVM [`RELEASE_LLVM_MAJOR`];
/// a missing tool is left to the build step, which reports it as an error
pub fn warn_if_not_release_llvm() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for (tool, marker) in [("clang", "version "), ("ld.lld", "LLD ")] {
            let Ok(out) = Command::new(tool).arg("--version").output() else {
                continue;
            };
            let text = String::from_utf8_lossy(&out.stdout);
            if parse_major(&text, marker) != Some(RELEASE_LLVM_MAJOR) {
                eprintln!(
                    "  warning: {tool} on PATH is `{}`; releases use LLVM {RELEASE_LLVM_MAJOR}, so this build verifies but is not byte-identical to published packages",
                    text.lines().next().unwrap_or("").trim()
                );
            }
        }
    });
}

/// major version after `marker` on the first line (`Ubuntu clang version 18.1.3`, `LLD 21.1.6 (...)`)
fn parse_major(text: &str, marker: &str) -> Option<u32> {
    let line = text.lines().next()?;
    let rest = &line[line.find(marker)? + marker.len()..];
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::parse_major;

    #[test]
    fn llvm_version_strings() {
        assert_eq!(parse_major("Ubuntu clang version 18.1.3 (1ubuntu1)\nTarget: x86_64", "version "), Some(18));
        assert_eq!(parse_major("clang version 21.1.6 (https://github.com/llvm/llvm-project a832a52)", "version "), Some(21));
        assert_eq!(parse_major("Ubuntu LLD 18.1.3 (compatible with GNU linkers)", "LLD "), Some(18));
        assert_eq!(parse_major("LLD 21.1.6 (https://github.com/llvm/llvm-project a832a52) (compatible with GNU linkers)", "LLD "), Some(21));
        assert_eq!(parse_major("GNU ld (GNU Binutils) 2.42", "LLD "), None);
        assert_eq!(parse_major("", "version "), None);
    }
}
