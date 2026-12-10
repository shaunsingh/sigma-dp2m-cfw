//! Unified Merrill emulation, simulation, RE, & verification core.
//! Zero external deps on `wasm32-unknown-unknown` so `dp2m-web` stays self-contained.
#![forbid(unsafe_code)]

pub mod arm9;
pub mod fr80;
pub mod image;
pub mod ipc;
pub mod machine;
#[cfg(not(target_arch = "wasm32"))]
pub mod re;
pub mod sim;
pub mod stock;
#[cfg(not(target_arch = "wasm32"))]
pub mod verify;
pub mod x3f;
