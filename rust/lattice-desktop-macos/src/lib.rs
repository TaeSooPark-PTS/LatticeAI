//! The macOS desktop behind the control process. Empty on every other system.
#![cfg(target_os = "macos")]

pub mod ax;
mod cg_input;
pub mod desktop;
mod ffi;
pub mod guard;
pub mod hud;
mod panel;
pub mod permissions;
pub mod port;
mod process;
pub mod sandbox;
pub mod sck;
mod stream;
pub mod tap;
