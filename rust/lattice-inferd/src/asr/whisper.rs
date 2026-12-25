use lattice_harness_api::{HarnessError, HarnessResult};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::{Recognizer, BUCKET_SECONDS};
use crate::audio::SPEECH_RATE;
use crate::models::InstalledModel;
use crate::runtime::shared_threads;

pub const WEIGHTS_FILE: &str = "weights.bin";

/// Encoder positions for one second of sound, a fifth more than the 50 that it takes.
const POSITIONS_PER_SECOND: usize = 60;
/// The encoder answers nonsense when it hears less than about ten seconds.
const LEAST_POSITIONS: i32 = 512;
const MOST_POSITIONS: i32 = 1_500;
/// The model refuses sound under 1 s, so shorter speech is followed by silence.
const LEAST_SAMPLES: usize = SPEECH_RATE as usize * 11 / 10;
/// Text is dropped when the model itself thinks that nobody spoke.
const NOBODY_SPOKE: f32 = 0.6;
/// Speech up to this long may be a command.
const LONGEST_COMMAND: usize = SPEECH_RATE as usize * 4;
/// What people say to the application. The model repeats the end when it hears only noise, so the
/// last sentences are ones that do nothing.
const KOREAN_COMMANDS: &str =
    "승인해 줘. 승인할 거 있어요? 설정 열어 줘. 기억 화면으로 이동해 줘. \
회의록 보여 줘. 검토함 열어 줘. 그래프 보여 줘. 뒤로 가 줘. 스크롤 내려 줘. 위로 올려 줘. \
요약해 주세요. 도움말 보여 줘. 네, 알겠습니다. 오늘 할 일을 알려 줘. 고맙습니다.";

fn failed(detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::backend("whisper", detail.to_string(), false)
}

/// A Whisper model. It understands many languages, Korean among them.
pub struct Whisper {
    context: WhisperContext,
    language: Option<String>,
    commands: bool,
}

/// The two letters of a language tag such as `ko-KR`.
pub fn language_code(tag: Option<&str>) -> Option<String> {
    let code = tag?.split(['-', '_']).next()?.trim().to_ascii_lowercase();
    whisper_rs::get_lang_id(&code).map(|_| code)
}

/// Encoder positions that cover `samples` with some room.
fn positions(samples: usize) -> i32 {
    let needed = (samples * POSITIONS_PER_SECOND).div_ceil(SPEECH_RATE as usize);
    i32::try_from(needed)
        .unwrap_or(MOST_POSITIONS)
        .clamp(LEAST_POSITIONS, MOST_POSITIONS)
}

impl Whisper {
    /// Opens the model for one language, or for any when `language` is not known.
    pub fn open(model: &InstalledModel, language: Option<&str>) -> HarnessResult<Self> {
        let weights = model.read(WEIGHTS_FILE)?;
        let context = WhisperContext::new_from_buffer_with_params(
            &weights,
            WhisperContextParameters::default(),
        )
        .map_err(failed)?;
        Ok(Self {
            context,
            language: language_code(language),
            commands: false,
        })
    }
}

impl Recognizer for Whisper {
    fn longest(&self) -> usize {
        BUCKET_SECONDS.iter().max().copied().unwrap_or(1) * SPEECH_RATE as usize
    }

    fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String> {
        if speech.is_empty() {
            return Ok(String::new());
        }
        let mut sound = speech.to_vec();
        sound.resize(sound.len().max(LEAST_SAMPLES), 0.0);
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(i32::try_from(shared_threads()).unwrap_or(1));
        params.set_language(Some(self.language.as_deref().unwrap_or("auto")));
        params.set_audio_ctx(positions(sound.len()));
        params.set_no_context(true);
        if self.commands
            && speech.len() <= LONGEST_COMMAND
            && self.language.as_deref() == Some("ko")
        {
            params.set_initial_prompt(KOREAN_COMMANDS);
        }
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        let mut state = self.context.create_state().map_err(failed)?;
        state.full(params, &sound).map_err(failed)?;
        let mut words: Vec<String> = Vec::new();
        for segment in state.as_iter() {
            if segment.no_speech_probability() < NOBODY_SPOKE {
                let text = segment.to_str_lossy().map_err(failed)?;
                words.extend(text.split_whitespace().map(str::to_owned));
            }
        }
        Ok(words.join(" "))
    }

    fn expect_commands(&mut self, expected: bool) {
        self.commands = expected;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_read_from_their_tags() {
        assert_eq!(language_code(Some("ko-KR")).as_deref(), Some("ko"));
        assert_eq!(language_code(Some("EN_us")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("zz")), None);
        assert_eq!(language_code(None), None);
    }

    #[test]
    fn the_encoder_hears_enough_and_never_more_than_it_can() {
        assert_eq!(positions(16_000), LEAST_POSITIONS);
        assert_eq!(positions(15 * 16_000), 900);
        assert_eq!(positions(60 * 16_000), MOST_POSITIONS);
    }
}
