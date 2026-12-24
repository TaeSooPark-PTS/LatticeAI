use std::collections::VecDeque;

use lattice_harness_api::HarnessResult;

use crate::audio::SPEECH_RATE;
use crate::vad::SpeechDetector;

const ONSET: f32 = 0.5;
const RELEASE: f32 = 0.35;
/// Silence that ends a span, 600 ms.
const HANGOVER: usize = 9_600;
/// Sound kept before and after the speech, 200 ms.
const MARGIN: usize = 3_200;
/// Windows that must hold speech, so that a click is not a span.
const LEAST_WINDOWS: usize = 3;
/// How far back a long span looks for a quiet place to be cut, 4 s.
const LOOK_BACK: usize = 64_000;
/// A clock that is ahead by more than this skips silence, 100 ms.
const JUMP: u64 = 1_600;

/// One stretch of speech.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start_ms: u64,
    pub end_ms: u64,
    pub samples: Vec<i16>,
}

struct Open {
    start: u64,
    samples: Vec<i16>,
    speech_windows: usize,
    quiet: usize,
}

/// Cuts 16 kHz sound into spans of speech. The spans do not depend on the pieces in which the
/// sound arrives.
pub struct Cutter {
    detector: Box<dyn SpeechDetector>,
    window: Vec<i16>,
    longest: usize,
    /// Samples since the beginning, up to the start of `window`.
    heard: u64,
    lead: VecDeque<i16>,
    open: Option<Open>,
}

fn milliseconds(samples: u64) -> u64 {
    samples * 1_000 / u64::from(SPEECH_RATE)
}

impl Open {
    fn span(self, margin: usize) -> Option<Span> {
        let mut samples = self.samples;
        samples.truncate(samples.len() - self.quiet.saturating_sub(margin));
        (self.speech_windows >= LEAST_WINDOWS).then(|| Span {
            start_ms: milliseconds(self.start),
            end_ms: milliseconds(self.start + samples.len() as u64),
            samples,
        })
    }

    /// Splits at the quietest window near the end.
    fn split(&mut self, window: usize) -> Span {
        let total = self.samples.len();
        let first = (total.saturating_sub(LOOK_BACK) / window).max(1);
        let quietest = (first..total / window)
            .min_by_key(|index| {
                self.samples[index * window..(index + 1) * window]
                    .iter()
                    .map(|sample| u64::from(sample.unsigned_abs()))
                    .sum::<u64>()
            })
            .map_or(total, |index| index * window + window / 2);
        let rest = self.samples.split_off(quietest);
        let samples = std::mem::replace(&mut self.samples, rest);
        let start = self.start;
        self.start += samples.len() as u64;
        self.quiet = self.quiet.min(self.samples.len());
        Span {
            start_ms: milliseconds(start),
            end_ms: milliseconds(self.start),
            samples,
        }
    }
}

impl Cutter {
    /// `longest` is the most samples that a span may have.
    pub fn new(detector: Box<dyn SpeechDetector>, longest: usize) -> Self {
        let size = detector.window();
        Self {
            window: Vec::with_capacity(size),
            longest: longest.max(size * 4),
            detector,
            heard: 0,
            lead: VecDeque::with_capacity(MARGIN + size),
            open: None,
        }
    }

    /// Moves the clock forward to `at_ms`, for a source that sends nothing while it is silent.
    pub fn skip_to(&mut self, at_ms: u64) -> Option<Span> {
        let target = at_ms * u64::from(SPEECH_RATE) / 1_000;
        if target <= self.heard + self.window.len() as u64 + JUMP {
            return None;
        }
        let span = self.finish();
        self.heard = target;
        span
    }

    /// Adds sound and returns the spans that ended in it.
    pub fn push(&mut self, samples: &[i16]) -> HarnessResult<Vec<Span>> {
        let size = self.detector.window();
        let mut spans = Vec::new();
        for sample in samples {
            self.window.push(*sample);
            if self.window.len() == size {
                spans.extend(self.step()?);
            }
        }
        Ok(spans)
    }

    fn step(&mut self) -> HarnessResult<Option<Span>> {
        let floats: Vec<f32> = self
            .window
            .iter()
            .map(|sample| f32::from(*sample) / 32_768.0)
            .collect();
        let size = self.window.len();
        let start = self.heard - self.lead.len() as u64;
        self.heard += size as u64;
        let likely = match self.detector.probability(&floats) {
            Ok(likely) => likely,
            Err(error) => {
                self.window.clear();
                self.lead.clear();
                self.open = None;
                return Err(error);
            }
        };
        let Some(open) = &mut self.open else {
            self.lead.extend(self.window.drain(..));
            if likely >= ONSET {
                self.open = Some(Open {
                    start,
                    samples: self.lead.drain(..).collect(),
                    speech_windows: 1,
                    quiet: 0,
                });
            } else {
                let excess = self.lead.len().saturating_sub(MARGIN);
                self.lead.drain(..excess);
            }
            return Ok(None);
        };
        open.samples.append(&mut self.window);
        open.quiet = if likely < RELEASE {
            open.quiet + size
        } else {
            0
        };
        open.speech_windows += usize::from(likely >= ONSET);
        if open.quiet >= HANGOVER {
            return Ok(self.close());
        }
        Ok((open.samples.len() + size > self.longest).then(|| open.split(size)))
    }

    fn close(&mut self) -> Option<Span> {
        let open = self.open.take()?;
        let kept = open.quiet.saturating_sub(MARGIN).min(MARGIN);
        let tail = open.samples.len() - kept;
        self.lead.clear();
        self.lead.extend(&open.samples[tail..]);
        open.span(MARGIN)
    }

    /// Ends the sound and returns what was still open.
    pub fn finish(&mut self) -> Option<Span> {
        let rest = std::mem::take(&mut self.window);
        self.heard += rest.len() as u64;
        let span = self.open.take().and_then(|mut open| {
            open.samples.extend(rest);
            open.span(MARGIN)
        });
        self.lead.clear();
        self.detector.reset();
        span
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vad::LevelDetector;

    fn cutter(longest: usize) -> Cutter {
        Cutter::new(Box::new(LevelDetector::new(512, 40.0)), longest)
    }

    fn sound(parts: &[(i16, usize)]) -> Vec<i16> {
        parts
            .iter()
            .flat_map(|(level, ms)| {
                (0..ms * 16).map(move |index| if index % 2 == 0 { *level } else { -level })
            })
            .collect()
    }

    fn cut(cutter: &mut Cutter, sound: &[i16], piece: usize) -> Vec<Span> {
        let mut spans: Vec<Span> = sound
            .chunks(piece)
            .flat_map(|piece| cutter.push(piece).expect("spans"))
            .collect();
        spans.extend(cutter.finish());
        spans
    }

    #[test]
    fn spans_hold_the_speech_with_a_margin_whatever_the_pieces() {
        let sound = sound(&[(0, 1_000), (8_000, 900), (0, 1_500), (8_000, 700)]);
        let spans = cut(&mut cutter(160_000), &sound, 160);
        assert_eq!(spans.len(), 2);
        assert!((700..=1_000).contains(&spans[0].start_ms), "{spans:?}");
        assert!((1_900..=2_200).contains(&spans[0].end_ms));
        assert!((3_100..=3_400).contains(&spans[1].start_ms));
        assert_eq!(spans[1].end_ms, 4_100);
        for span in &spans {
            let from = span.start_ms as usize * 16;
            assert_eq!(span.samples, sound[from..from + span.samples.len()]);
        }
        assert_eq!(cut(&mut cutter(160_000), &sound, 7_777), spans);
    }

    #[test]
    fn long_speech_is_cut_where_it_is_quietest_and_nothing_is_lost() {
        let sound = sound(&[(8_000, 7_000), (1_500, 100), (8_000, 9_000)]);
        let spans = cut(&mut cutter(160_000), &sound, 1_600);
        assert!(
            (7_000..=7_100).contains(&spans[0].end_ms),
            "{}",
            spans[0].end_ms
        );
        assert!(spans.iter().all(|span| span.samples.len() <= 160_000));
        let whole: Vec<i16> = spans.into_iter().flat_map(|span| span.samples).collect();
        assert_eq!(whole, sound);
    }

    #[test]
    fn a_click_is_no_speech_and_a_silent_source_keeps_the_time() {
        let mut cutter = cutter(160_000);
        assert!(cut(&mut cutter, &sound(&[(0, 500), (8_000, 40), (0, 900)]), 160).is_empty());
        assert!(cutter.skip_to(1_450).is_none());
        assert!(cutter.push(&sound(&[(8_000, 500)])).expect("ok").is_empty());
        let span = cutter.skip_to(60_000).expect("span");
        assert!((1_300..1_500).contains(&span.start_ms), "{span:?}");
        let later = cut(&mut cutter, &sound(&[(8_000, 500)]), 160);
        assert_eq!((later[0].start_ms, later[0].end_ms), (60_000, 60_500));
    }
}
