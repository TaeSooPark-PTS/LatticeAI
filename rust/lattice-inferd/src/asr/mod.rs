//! Turning speech into text on this computer, while the person is still talking.

mod moonshine;
mod stream;
mod vocabulary;
mod whisper;

use lattice_harness_api::HarnessResult;

pub use moonshine::{Moonshine, DECODER_FILE, ENCODER_FILE, VOCABULARY_FILE};
pub use stream::{StreamConfig, StreamingRecognizer, TranscriptEvent};
pub use whisper::{Whisper, WEIGHTS_FILE};

/// The input lengths that recognition runs at. Shorter sound is padded with silence, so that
/// the memory of a few shapes is reused instead of growing with every new length.
pub const BUCKET_SECONDS: [usize; 3] = [1, 5, 15];

/// Recognises one stretch of 16 kHz speech.
pub trait Recognizer: Send {
    /// The longest stretch in samples.
    fn longest(&self) -> usize;
    fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String>;
    /// Tells whether a person talks to the application, so that short speech may be a command.
    fn expect_commands(&mut self, _expected: bool) {}
}

/// The samples that a stretch of `length` samples is padded to.
pub fn bucket(length: usize) -> Option<usize> {
    BUCKET_SECONDS
        .iter()
        .map(|seconds| seconds * crate::audio::SPEECH_RATE as usize)
        .find(|samples| length <= *samples)
}
