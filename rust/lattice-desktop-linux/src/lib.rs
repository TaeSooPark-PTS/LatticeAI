//! The Linux desktop behind the control process.
//!
//! What can be decided without a desktop is built and tested everywhere.

pub mod advice;
pub mod caps;
pub mod fit;
pub mod geometry;
pub mod keys;
pub mod layout;
pub mod patches;
pub mod pixels;
pub mod pod;
pub mod report;
pub mod ring;
pub mod roles;
pub mod trust;

#[cfg(target_os = "linux")]
pub mod atspi;
#[cfg(target_os = "linux")]
mod bus;
#[cfg(target_os = "linux")]
pub mod clipboard;
#[cfg(target_os = "linux")]
pub mod confine;
#[cfg(target_os = "linux")]
mod panel;
#[cfg(target_os = "linux")]
pub mod probe;
#[cfg(target_os = "linux")]
pub mod process;
#[cfg(target_os = "linux")]
mod random;
#[cfg(target_os = "linux")]
pub mod stop;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
mod worker;
#[cfg(target_os = "linux")]
pub mod x11;
