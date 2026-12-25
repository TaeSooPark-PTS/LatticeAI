//! Desktop observation and input, performed by a separate control process.

pub mod capture;
pub mod clipboard;
pub mod control;
mod hotkey;
pub mod permissions;
pub mod png;
pub mod stub;

pub use capture::RegionCapturer;
pub use control::ControlClient;
pub use hotkey::{register_kill_hotkey, HotkeyGuard};
pub use permissions::{desktop_advice, tcc_report};
