//! The Windows desktop behind the control process.
//!
//! What can be decided without Windows is built and tested everywhere.

pub mod geometry;
pub mod keys;
pub mod patches;
pub mod roles;
pub mod route;
pub mod trust;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod confine;
#[cfg(windows)]
mod d3d;
#[cfg(windows)]
pub mod display;
#[cfg(windows)]
mod dxgi;
#[cfg(windows)]
pub mod guard;
#[cfg(windows)]
mod hud;
#[cfg(windows)]
mod input;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
pub mod permissions;
#[cfg(windows)]
pub mod port;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
mod publisher;
#[cfg(windows)]
pub mod uia;
#[cfg(windows)]
pub mod watch;
#[cfg(windows)]
mod wgc;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub mod window;
#[cfg(windows)]
mod worker;
