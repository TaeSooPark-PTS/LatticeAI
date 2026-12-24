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
pub(crate) mod platform;
pub mod program;
pub mod serve;
pub mod session;
pub mod watch;

pub use client::{Connector, ControlClient, HelperProgram, Pipes};
pub use session::{BootClock, ControlSession, Desktop, InputGuard};
