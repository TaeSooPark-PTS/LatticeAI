//! `lattice-egressd`, the process that opens connections for the host.
//!
//! The daemon gets one request at a time over its standard input, each with a
//! permit that it judges itself. It holds no user data beyond what it sends,
//! and one life of the daemon serves one generation of permits: a revocation
//! closes every connection, is acknowledged, and ends the process. A daemon
//! that does not acknowledge within [`ACK_LIMIT`] is killed, so that the
//! operating system closes its connections.

use std::time::Duration;

mod link;
mod pin;
mod serve;
mod session;
mod wire;

pub use link::{Egressd, EgressdProgram, Ended, Renewer, Revocation, Tunnel};
pub use pin::ProgramPin;
pub use serve::run;

/// How long the daemon has to confirm a revocation before it is killed.
pub const ACK_LIMIT: Duration = Duration::from_millis(20);
pub(crate) use wire::broken;
