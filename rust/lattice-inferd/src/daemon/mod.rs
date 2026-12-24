//! The process that holds the speech models, apart from the host.
//!
//! The host starts it with its standard input and output as pipes and talks to it in frames.
//! Sound goes both ways through the same pipes. Whoever owns the devices also has to remove
//! the echo, or ask for push to talk.

mod engines;
mod hearing;
mod outbox;
mod pool;
mod program;
mod scribe;
mod server;
mod speaker;
mod wire;

pub use engines::{InstalledEngines, SpeechEngines, LEVEL_DETECTOR};
pub use pool::{Lease, Pool, Slot};
pub use program::run;
pub use server::{serve, Limits};
pub use wire::{
    Answer, Attend, Event, Frame, HeardModel, Listen, MeetingSound, Minute, Minutes, Notice, Speak,
    PROTOCOL,
};
