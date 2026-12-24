//! The macOS desktop behind the control process. Empty on every other system.
#![cfg(target_os = "macos")]

pub mod ax;
pub mod cg_input;
pub mod desktop;
mod ffi;
pub mod hotkey;
pub mod permissions;
pub mod sck;
