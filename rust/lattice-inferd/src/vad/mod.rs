//! Telling speech from everything else, a few milliseconds at a time.

mod level;
mod silero;

use lattice_harness_api::HarnessResult;

pub use level::LevelDetector;
pub use silero::{SileroDetector, SILERO_CONTEXT, SILERO_WINDOW};

/// Decides how likely it is that a short window of 16 kHz sound holds speech.
pub trait SpeechDetector: Send {
    /// Samples in one window. The windows of one stream follow each other without a gap.
    fn window(&self) -> usize;
    /// The likelihood of speech in the next window, from 0 to 1.
    fn probability(&mut self, window: &[f32]) -> HarnessResult<f32>;
    /// Forgets the stream, so that the next window starts a new one.
    fn reset(&mut self);
}
