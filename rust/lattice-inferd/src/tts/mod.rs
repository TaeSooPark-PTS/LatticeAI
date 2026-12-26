//! Reading approved text aloud on this computer, and taking it back.

mod narrator;
mod supertonic;
mod text;

use lattice_harness_api::HarnessResult;

pub use narrator::{Disclosure, Narrator, PublicationGate, SpeechReceipt, SpokenReport, Voice};
pub use supertonic::{
    Supertonic, DURATION_FILE, INDEX_FILE, LANGUAGES, SPEECH_FILE, STEPS_FILE, STYLE_FILE,
    TEXT_FILE,
};
pub use text::{language_of, sentences};

/// Turns one sentence into sound.
pub trait Synthesizer: Send {
    /// Samples per second of the sound.
    fn rate(&self) -> u32;
    /// Returns samples from -1 to 1, or nothing when `cancelled` became true on the way.
    fn synthesize(
        &mut self,
        text: &str,
        language: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> HarnessResult<Option<Vec<f32>>>;
}
