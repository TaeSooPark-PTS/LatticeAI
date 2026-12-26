use std::collections::HashMap;

use lattice_harness_api::HarnessResult;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::cut::{Cutter, Span};
use crate::asr::Recognizer;
use crate::models::hex;
use crate::vad::SpeechDetector;

/// The longest span, 14 s.
const LONGEST: usize = 224_000;

/// Where the sound came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The person at this computer.
    Microphone,
    /// The others, as the computer plays them.
    System,
}

/// One span of speech with its text and its place in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Names the sound and the model. The same key always has the same text.
    pub key: String,
    pub source: Source,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// How many segments needed the model, how many did not, and how many could not be written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub recognized: u64,
    pub reused: u64,
    pub failed: u64,
}

fn to_floats(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| f32::from(*sample) / 32_768.0)
        .collect()
}

/// Writes down what the sources of a meeting say, each span once.
pub struct Recorder {
    model: String,
    recognizer: Box<dyn Recognizer>,
    microphone: Cutter,
    system: Cutter,
    texts: HashMap<String, String>,
    segments: Vec<Segment>,
    /// How many of `segments` were given out as fresh.
    shown: usize,
    written: Written,
}

impl Recorder {
    /// `model` names the recognizer in the keys. Spans whose key is in `texts` are not
    /// recognized again.
    pub fn new(
        model: &str,
        recognizer: Box<dyn Recognizer>,
        detectors: [Box<dyn SpeechDetector>; 2],
        texts: HashMap<String, String>,
    ) -> Self {
        let longest = recognizer.longest().min(LONGEST);
        let [microphone, system] = detectors.map(|detector| Cutter::new(detector, longest));
        Self {
            model: model.to_owned(),
            recognizer,
            microphone,
            system,
            texts,
            segments: Vec::new(),
            shown: 0,
            written: Written::default(),
        }
    }

    fn cutter(&mut self, source: Source) -> &mut Cutter {
        match source {
            Source::Microphone => &mut self.microphone,
            Source::System => &mut self.system,
        }
    }

    /// Adds sound that began at `at_ms`, or right after the last. After a fault the rest is
    /// still written down.
    pub fn hear(
        &mut self,
        source: Source,
        at_ms: Option<u64>,
        samples: &[i16],
    ) -> HarnessResult<()> {
        let skipped = at_ms.and_then(|at_ms| self.cutter(source).skip_to(at_ms));
        let before = self.write(source, skipped);
        let spans = self.cutter(source).push(samples)?;
        before.and(self.write(source, spans))
    }

    /// Ends all sources and writes down what was still open.
    pub fn finish(&mut self) -> HarnessResult<()> {
        let microphone = self.microphone.finish();
        let system = self.system.finish();
        let first = self.write(Source::Microphone, microphone);
        first.and(self.write(Source::System, system))
    }

    /// Segments that were not given out before.
    pub fn fresh(&mut self) -> &[Segment] {
        let shown = std::mem::replace(&mut self.shown, self.segments.len());
        &self.segments[shown..]
    }

    fn write(
        &mut self,
        source: Source,
        spans: impl IntoIterator<Item = Span>,
    ) -> HarnessResult<()> {
        let mut result = Ok(());
        for span in spans {
            let key = self.key(&span.samples);
            let text = if let Some(text) = self.texts.get(&key) {
                self.written.reused += 1;
                text.clone()
            } else {
                match self.recognizer.transcribe(&to_floats(&span.samples)) {
                    Ok(text) => {
                        self.written.recognized += 1;
                        let text = text.trim().to_owned();
                        self.texts.insert(key.clone(), text.clone());
                        text
                    }
                    Err(error) => {
                        self.written.failed += 1;
                        result = Err(error);
                        continue;
                    }
                }
            };
            self.segments.push(Segment {
                key,
                source,
                start_ms: span.start_ms,
                end_ms: span.end_ms,
                text,
            });
        }
        result
    }

    fn key(&self, samples: &[i16]) -> String {
        let mut digest = Sha256::new();
        digest.update(self.model.as_bytes());
        digest.update([0]);
        for sample in samples {
            digest.update(sample.to_le_bytes());
        }
        hex(&digest.finalize())
    }

    pub fn written(&self) -> Written {
        self.written
    }

    /// Every segment in the order in which it was said.
    pub fn segments(&self) -> Vec<Segment> {
        let mut segments = self.segments.clone();
        segments.sort_by_key(|segment| (segment.start_ms, segment.end_ms));
        segments
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vad::LevelDetector;

    struct Counting(u32);

    impl Recognizer for Counting {
        fn longest(&self) -> usize {
            160_000
        }

        fn transcribe(&mut self, _: &[f32]) -> HarnessResult<String> {
            self.0 += 1;
            Ok(format!(" text {} ", self.0))
        }
    }

    fn recorder(texts: HashMap<String, String>) -> Recorder {
        let detector = || Box::new(LevelDetector::new(512, 40.0)) as Box<dyn SpeechDetector>;
        Recorder::new("m", Box::new(Counting(0)), [detector(), detector()], texts)
    }

    fn play(recorder: &mut Recorder) -> Vec<Segment> {
        let mut speech = vec![0_i16; 16_000];
        speech.extend(vec![9_000; 16_000]);
        speech.extend(vec![0; 16_000]);
        let other = vec![7_000_i16; 8_000];
        for piece in speech.chunks(1_000) {
            recorder.hear(Source::Microphone, None, piece).expect("ok");
        }
        recorder
            .hear(Source::System, Some(500), &other)
            .expect("ok");
        recorder.finish().expect("ok");
        recorder.segments()
    }

    #[test]
    fn both_sources_are_written_down_in_the_order_of_speech() {
        let mut recorder = recorder(HashMap::new());
        let segments = play(&mut recorder);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].source, Source::System);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (500, 1_000));
        assert_eq!(segments[1].text, "text 1");
        assert_eq!(recorder.fresh().len(), 2);
        assert!(recorder.fresh().is_empty());
    }

    struct Broken;

    impl Recognizer for Broken {
        fn longest(&self) -> usize {
            160_000
        }

        fn transcribe(&mut self, _: &[f32]) -> HarnessResult<String> {
            Err(lattice_harness_api::HarnessError::internal("broken"))
        }
    }

    #[test]
    fn what_could_not_be_written_down_is_counted() {
        let detector = || Box::new(LevelDetector::new(512, 40.0)) as Box<dyn SpeechDetector>;
        let detectors = [detector(), detector()];
        let mut recorder = Recorder::new("m", Box::new(Broken), detectors, HashMap::new());
        let sound = [vec![9_000_i16; 16_000], vec![0; 16_000]].concat();
        assert!(recorder.hear(Source::System, None, &sound).is_err());
        assert!(recorder.finish().is_ok());
        assert_eq!(recorder.written().failed, 1);
        assert!(recorder.segments().is_empty());
    }

    #[test]
    fn sound_that_was_written_down_before_never_needs_the_model_again() {
        let first = play(&mut recorder(HashMap::new()));
        let texts = first
            .iter()
            .map(|segment| (segment.key.clone(), segment.text.clone()))
            .collect();
        let mut again = recorder(texts);
        assert_eq!(play(&mut again), first);
        let expected = Written {
            recognized: 0,
            reused: 2,
            failed: 0,
        };
        assert_eq!(again.written(), expected);
    }
}
