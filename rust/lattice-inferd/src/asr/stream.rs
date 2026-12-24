use lattice_harness_api::HarnessResult;
use serde::{Deserialize, Serialize};

use super::Recognizer;
use crate::audio::{SPEECH_FRAME, SPEECH_RATE};

const PER_MS: usize = SPEECH_RATE as usize / 1_000;

/// Marks that a recogniser moves around until the sentence is complete.
const PUNCTUATION: [char; 9] = ['.', ',', '?', '!', ';', ':', '…', '。', '，'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamConfig {
    /// New sound to wait for before the text is worked out again.
    pub step_ms: u64,
    /// Where a stretch that is too long for one pass may be cut at the earliest.
    pub cut_after_ms: u64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            step_ms: 400,
            cut_after_ms: 9_000,
        }
    }
}

/// Text as it becomes known. Times are on the clock of the caller's stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TranscriptEvent {
    /// Words that two passes agreed on, and the ones after them that may still change. The
    /// stable part only grows until the segment ends, so reading ahead may start from it.
    /// Nothing that changes anything may.
    Partial {
        start_ms: u64,
        stable: String,
        tentative: String,
    },
    /// The final text of a segment. It replaces every partial of the segment.
    Segment {
        start_ms: u64,
        end_ms: u64,
        text: String,
    },
}

fn bare(word: &str) -> String {
    word.trim_end_matches(PUNCTUATION).to_lowercase()
}

/// Recognises speech while it arrives, by listening again to the open segment.
pub struct StreamingRecognizer {
    recognizer: Box<dyn Recognizer>,
    config: StreamConfig,
    speech: Vec<f32>,
    start_ms: u64,
    worked_out: usize,
    previous: Vec<String>,
    stable: Vec<String>,
}

impl StreamingRecognizer {
    pub fn new(recognizer: Box<dyn Recognizer>, config: StreamConfig) -> Self {
        let capacity = recognizer.longest();
        Self {
            recognizer,
            config,
            speech: Vec::with_capacity(capacity),
            start_ms: 0,
            worked_out: 0,
            previous: Vec::new(),
            stable: Vec::new(),
        }
    }

    /// Starts an utterance at `start_ms` and forgets the one before.
    pub fn begin(&mut self, start_ms: u64) {
        self.speech.clear();
        self.open(start_ms);
    }

    fn open(&mut self, start_ms: u64) {
        self.start_ms = start_ms;
        self.worked_out = 0;
        self.previous.clear();
        self.stable.clear();
    }

    /// Adds sound without working anything out.
    pub fn push(&mut self, samples: &[i16]) {
        self.speech
            .extend(samples.iter().map(|sample| f32::from(*sample) / 32_768.0));
    }

    /// Works out what is due: segments that are complete, then the words of the open one.
    pub fn advance(&mut self) -> HarnessResult<Vec<TranscriptEvent>> {
        let mut events = Vec::new();
        while self.speech.len() >= self.recognizer.longest() {
            let cut = self.quietest_cut();
            events.extend(self.close(cut)?);
        }
        let step = self.config.step_ms as usize * PER_MS;
        if self.speech.len() >= self.worked_out + step.max(1) {
            self.worked_out = self.speech.len();
            let text = self.recognizer.transcribe(&self.speech)?;
            events.push(self.agree(&text));
        }
        Ok(events)
    }

    /// Ends the utterance and returns its last segments.
    pub fn finish(&mut self) -> HarnessResult<Vec<TranscriptEvent>> {
        let mut events = Vec::new();
        while self.speech.len() > self.recognizer.longest() {
            let cut = self.quietest_cut();
            events.extend(self.close(cut)?);
        }
        events.extend(self.close(self.speech.len())?);
        Ok(events)
    }

    fn agree(&mut self, text: &str) -> TranscriptEvent {
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        let unfinished = 1;
        let agreed = words
            .iter()
            .zip(&self.previous)
            .take_while(|(new, old)| bare(new) == bare(old))
            .count()
            .min(words.len().saturating_sub(unfinished));
        let extends = words.len() >= self.stable.len()
            && words
                .iter()
                .zip(&self.stable)
                .all(|(new, stable)| bare(new) == bare(stable));
        if extends {
            let known = self.stable.len();
            let new = words.iter().take(agreed).skip(known);
            self.stable
                .extend(new.map(|word| word.trim_end_matches(PUNCTUATION).to_owned()));
        }
        let tentative = words
            .iter()
            .skip(self.stable.len())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        self.previous = words;
        TranscriptEvent::Partial {
            start_ms: self.start_ms,
            stable: self.stable.join(" "),
            tentative,
        }
    }

    /// The middle of the quietest tenth of a second in which the open segment may be cut.
    fn quietest_cut(&self) -> usize {
        let longest = self.recognizer.longest();
        let from = (self.config.cut_after_ms as usize * PER_MS).min(longest / 2);
        let span = 10 * SPEECH_FRAME;
        let end = longest.min(self.speech.len());
        let energy = |at: usize| -> f32 {
            self.speech
                .get(at..at + span)
                .unwrap_or_default()
                .iter()
                .map(|sample| sample * sample)
                .sum()
        };
        (from..end.saturating_sub(span))
            .step_by(SPEECH_FRAME)
            .min_by(|left, right| energy(*left).total_cmp(&energy(*right)))
            .map_or(end, |at| at + span / 2)
    }

    fn close(&mut self, length: usize) -> HarnessResult<Option<TranscriptEvent>> {
        let speech = self.speech.get(..length).unwrap_or_default();
        let text = self.recognizer.transcribe(speech)?;
        let (start_ms, end_ms) = (self.start_ms, self.start_ms + (length / PER_MS) as u64);
        self.speech.drain(..length);
        self.open(end_ms);
        Ok((!text.is_empty()).then_some(TranscriptEvent::Segment {
            start_ms,
            end_ms,
            text,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers with one word for each half second, and is unsure about the last one.
    struct Counting;

    impl Recognizer for Counting {
        fn longest(&self) -> usize {
            16_000 * 4
        }

        fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String> {
            assert!(speech.len() <= self.longest());
            let count = speech.len() / 8_000;
            let mut words: Vec<String> = (0..count).map(|word| format!("w{word}")).collect();
            if !speech.len().is_multiple_of(8_000) {
                words.push(format!("maybe{}", speech.len()));
            }
            Ok(words.join(" "))
        }
    }

    fn recognizer() -> StreamingRecognizer {
        StreamingRecognizer::new(
            Box::new(Counting),
            StreamConfig {
                step_ms: 400,
                cut_after_ms: 1_000,
            },
        )
    }

    #[test]
    fn the_stable_part_only_grows() {
        let mut stream = recognizer();
        stream.begin(1_000);
        let mut stable = String::new();
        let mut partials = 0;
        for _ in 0..30 {
            stream.push(&[100; 1_600]);
            for event in stream.advance().expect("advance") {
                let TranscriptEvent::Partial {
                    stable: now,
                    tentative,
                    ..
                } = event
                else {
                    panic!("a short utterance has one segment");
                };
                assert!(now.starts_with(&stable) && !now.contains("maybe"));
                assert!(!tentative.contains("w0") || now.is_empty());
                stable = now;
                partials += 1;
            }
        }
        assert_eq!(partials, 7);
        assert!(stable.ends_with("w3"), "{stable}");
        assert_eq!(
            stream.finish().expect("finish"),
            [TranscriptEvent::Segment {
                start_ms: 1_000,
                end_ms: 4_000,
                text: "w0 w1 w2 w3 w4 w5".into()
            }]
        );
        assert!(stream.finish().expect("finish").is_empty());
    }

    #[test]
    fn long_speech_is_cut_where_it_is_quietest() {
        let mut stream = recognizer();
        stream.begin(0);
        for tenth in 0..60 {
            let level = if tenth == 25 { 0 } else { 5_000 };
            stream.push(&[level; 1_600]);
        }
        let events = stream.advance().expect("advance");
        assert!(matches!(
            events.first(),
            Some(TranscriptEvent::Segment {
                start_ms: 0,
                end_ms: 2_550,
                ..
            })
        ));
        let rest = stream.finish().expect("finish");
        assert!(matches!(
            rest.last(),
            Some(TranscriptEvent::Segment {
                start_ms: 2_550,
                end_ms: 6_000,
                ..
            })
        ));
    }
}
