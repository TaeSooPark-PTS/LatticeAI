//! What a conversation needs from the sound devices of a computer.

use std::fmt;

use tokio::sync::mpsc;

use super::Cancellation;

/// Samples in a second of what the host listens to.
pub const RATE: u32 = 16_000;
/// Samples in one piece of it, which lasts 10 ms.
pub const FRAME: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// [`FRAME`] samples at [`RATE`], of one channel.
    Piece(Vec<i16>),
    /// The device is gone, and nothing more will come.
    Lost,
}

/// Plays what the host reads aloud.
pub trait Speaker: Send {
    /// Samples in a second of what it plays.
    fn rate(&self) -> u32;
    fn play(&self, samples: &[i16]);
    /// Forgets what was not played yet.
    fn cut(&self);
    /// Waits with the rest, or goes on with it.
    fn hold(&self, held: bool);
}

/// The open devices. Dropping it closes them.
pub struct Sound {
    pub input: mpsc::Receiver<Input>,
    pub cancellation: Cancellation,
    /// Nothing when the computer has no speaker.
    pub speaker: Option<Box<dyn Speaker>>,
}

/// Why no microphone could be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoSound {
    Missing,
    /// The settings of the system do not let this application listen.
    Forbidden,
    Failed(String),
}

impl fmt::Display for NoSound {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str("there is no microphone"),
            Self::Forbidden => formatter.write_str("the system does not allow the microphone"),
            Self::Failed(detail) => write!(formatter, "the microphone failed: {detail}"),
        }
    }
}

impl std::error::Error for NoSound {}
