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
    "승인해 줘. 두 번째 거 승인해 주세요. 세 번째 거절해 줘. 승인할 거 있어요? 설정 열어 줘. \
기억 화면으로 이동해 줘. 회의록 보여 줘. 검토함 열어 줘. 그래프 보여 줘. 뒤로 가 줘. \
스크롤 내려 줘. 위로 올려 줘. 멈춰. 그만. 요약해 주세요. 도움말. 네, 알겠습니다. \
오늘 할 일을 알려 줘. 고맙습니다.";

/// Beginnings of words that settle an approval or stop work.
const WEIGHTY: &[&str] = &[
    "승인", "허락", "거절", "거부", "멈", "그만", "중지", "정지", "스톱", "스탑",
];
/// Share of the sounds that may differ between two hearings of the same words.
const MOST_APART: f32 = 0.7;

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

/// The sounds of a text. A Korean syllable is taken apart into its two or three letters.
fn sounds(text: &str) -> Vec<u32> {
    let mut all = Vec::new();
    for letter in text.chars().filter(|letter| letter.is_alphanumeric()) {
        match u32::from(letter).checked_sub(0xAC00) {
            Some(at) if at < 11_172 => {
                all.extend([0x1100 + at / 588, 0x1161 + at % 588 / 28]);
                all.extend((at % 28 > 0).then_some(0x11A7 + at % 28));
            }
            _ => all.push(u32::from(letter)),
        }
    }
    all
}

/// Whether two texts may be hearings of the same words.
fn alike(one: &str, other: &str) -> bool {
    let (one, other) = (sounds(one), sounds(other));
    let mut row: Vec<usize> = (0..=other.len()).collect();
    for (line, sound) in one.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], line + 1);
        for (at, wanted) in other.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = (above + 1)
                .min(row[at] + 1)
                .min(corner + usize::from(sound != wanted));
            corner = above;
        }
    }
    let longest = one.len().max(other.len()).max(1);
    row[other.len()] as f32 / longest as f32 <= MOST_APART
}

fn weighty(text: &str) -> bool {
    WEIGHTY.iter().any(|word| text.contains(word))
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

    fn hear(&self, sound: &[f32], hinted: bool) -> HarnessResult<String> {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(i32::try_from(shared_threads()).unwrap_or(1));
        params.set_language(Some(self.language.as_deref().unwrap_or("auto")));
        params.set_audio_ctx(positions(sound.len()));
        params.set_no_context(true);
        if hinted {
            params.set_initial_prompt(KOREAN_COMMANDS);
        }
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        let mut state = self.context.create_state().map_err(failed)?;
        state.full(params, sound).map_err(failed)?;
        let mut words: Vec<String> = Vec::new();
        for segment in state.as_iter() {
            if segment.no_speech_probability() < NOBODY_SPOKE {
                let text = segment.to_str_lossy().map_err(failed)?;
                words.extend(text.split_whitespace().map(str::to_owned));
            }
        }
        Ok(words.join(" "))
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
        let hinted = self.commands
            && speech.len() <= LONGEST_COMMAND
            && self.language.as_deref() == Some("ko");
        let heard = self.hear(&sound, hinted)?;
        if !hinted || !weighty(&heard) {
            return Ok(heard);
        }
        // WHY: with the hint the model sometimes answers unclear sound with a sentence of the hint.
        let plain = self.hear(&sound, false)?;
        Ok(if alike(&heard, &plain) { heard } else { plain })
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
    fn a_weighty_word_needs_a_second_hearing_that_is_alike() {
        assert_eq!(
            sounds("가각 A!"),
            [0x1100, 0x1161, 0x1100, 0x1161, 0x11A8, 65]
        );
        assert!(weighty("세 번째 거절해 줘.") && weighty("멈췄어") && !weighty("설정 열어 줘"));
        assert!(alike("세 번째 거절.", "세 번 채거지올"));
        assert!(alike(
            "두 번째 거승인해 주세요.",
            "두 번째 거슴인데 주세요."
        ));
        assert!(!alike(
            "세 번째 거절해 줘.",
            "다음에는 몇 년 정도의 일을 할까요?"
        ));
        assert!(!alike("멈춰. 멈춰.", "메이도끝 포어즈!"));
        assert!(alike("", "") && !alike("멈춰", ""));
    }

    #[test]
    fn the_encoder_hears_enough_and_never_more_than_it_can() {
        assert_eq!(positions(16_000), LEAST_POSITIONS);
        assert_eq!(positions(15 * 16_000), 900);
        assert_eq!(positions(60 * 16_000), MOST_POSITIONS);
    }
}
