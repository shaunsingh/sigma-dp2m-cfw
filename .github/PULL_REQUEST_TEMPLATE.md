## Summary

-

## Verification

- [ ] `cargo clippy --release --workspace --all-targets -- -D warnings`
- [ ] `cargo build --release -p dp2m-web --target wasm32-unknown-unknown`
- [ ] `cargo run --release -p dp2m -- build --out out`
- [ ] `cargo test --release --workspace`
- [ ] `cargo run --release -p dp2m -- verify out`
- [ ] `cargo run --release -p dp2m -- verify-m5 out/Firm.bin`
- [ ] Tested on physical DP2 Merrill hardware (leave unchecked if emulated-only)
