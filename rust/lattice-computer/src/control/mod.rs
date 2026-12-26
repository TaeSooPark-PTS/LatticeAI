//! The only code that may touch the desktop on the assistant's behalf.
//!
//! It runs in its own process, `lattice-control`, which has no network. The
//! application reaches it through [`ControlClient`] and never links the
//! platform code itself.

mod arrangement;
pub mod classify;
pub mod client;
pub mod guard;
pub mod guardrails;
pub mod isolation;
pub mod ledger;
mod outline;
pub(crate) mod platform;
pub mod program;
pub mod serve;
pub mod session;
pub mod watch;

/// What a helper is told about the session it runs in.
pub(crate) const SESSION_VARIABLES: &[&str] = if cfg!(target_os = "linux") {
    &[
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_SESSION_TYPE",
        "XDG_CURRENT_DESKTOP",
        "XDG_STATE_HOME",
        "DBUS_SESSION_BUS_ADDRESS",
    ]
} else if cfg!(windows) {
    &["SystemRoot", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA"]
} else {
    &[]
};

pub(crate) fn told(
    names: impl IntoIterator<Item = &'static str>,
) -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    names
        .into_iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (name, value)))
}

pub use client::{Connector, ControlClient, HelperProgram, Pipes};
pub use session::{BootClock, ControlSession, Desktop, InputGuard};
