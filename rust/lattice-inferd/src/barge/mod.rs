//! Stopping when the user starts to talk.
//!
//! The moment speech is heard, and before anything knows what was said, two counters move:
//! the [`ActionGate`] so that no planned action goes on, and the
//! [`AudioEpoch`](crate::audio::AudioEpoch) so that nothing queued is heard.

mod gate;
mod listener;
mod service;

pub use gate::ActionGate;
pub use listener::{BargeConfig, BargeEvent, BargeIn, EchoControl, Interrupter};
pub use service::{Capture, Heard, Listener};
