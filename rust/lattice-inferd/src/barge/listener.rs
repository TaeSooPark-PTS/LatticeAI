use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use super::gate::ActionGate;
use crate::audio::{AudioEpoch, SPEECH_RATE};
use crate::vad::SpeechDetector;

/// Who keeps the computer's own voice out of the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EchoControl {
    /// The system removes it, so speech may interrupt at any time.
    System,
    /// Nobody does. Only sound heard while the user holds the talk key counts.
    PushToTalk,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BargeConfig {
    /// The likelihood from which a window counts as speech.
    pub onset: f32,
    /// How many windows in a row must count before anything stops.
    pub confirm: u32,
    /// The likelihood from which a single window holds the voice until it is clear whether
    /// somebody speaks.
    pub suspect: f32,
    /// How long the voice is held for that at most.
    pub doubt_ms: u32,
    /// The likelihood under which speech may have ended.
    pub release: f32,
    /// How long it must stay under that before it has.
    pub hangover_ms: u32,
    /// How many detectors share the stream. Their windows are staggered, so that each further
    /// one shortens the wait for the next answer.
    pub lanes: usize,
}

impl Default for BargeConfig {
    fn default() -> Self {
        Self {
            onset: 0.5,
            confirm: 3,
            suspect: 0.05,
            doubt_ms: 250,
            release: 0.35,
            hangover_ms: 500,
            lanes: 4,
        }
    }
}

/// What the listener noticed. Positions count samples since the stream began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BargeEvent {
    /// It may be speech. The voice is silent until the next event.
    SpeechSuspected {
        at: u64,
    },
    /// It was none. The voice goes on where it was.
    SpeechDismissed {
        at: u64,
    },
    SpeechStarted {
        at: u64,
        audio_epoch: u64,
        abort_epoch: u64,
    },
    SpeechEnded {
        at: u64,
        abort_epoch: u64,
    },
}

/// Silences the voice and freezes actions, from any thread.
#[derive(Debug, Clone, Default)]
pub struct Interrupter {
    pub audio: AudioEpoch,
    pub actions: ActionGate,
}

impl Interrupter {
    /// Moves both counters and returns them. Never allocates, locks or waits.
    pub fn interrupt(&self) -> (u64, u64) {
        let abort = self.actions.freeze();
        let audio = self.audio.advance();
        self.audio.pause(false);
        (audio, abort)
    }
}

struct Lane {
    detector: Box<dyn SpeechDetector>,
    window: Vec<f32>,
    /// Samples to let pass before the first window, which staggers the lanes.
    skip: usize,
}

/// Watches 16 kHz sound and interrupts as soon as it holds speech.
pub struct BargeIn {
    config: BargeConfig,
    echo: EchoControl,
    interrupter: Interrupter,
    lanes: Vec<Lane>,
    window: usize,
    heard: u64,
    above: u32,
    /// Since when the voice is held for something that may be speech.
    doubted_since: Option<u64>,
    /// Windows in a row that hold nothing like speech.
    calm: u32,
    quiet_since: Option<u64>,
    speaking: Option<u64>,
    talk_key: bool,
}

impl BargeIn {
    /// `detector` is called once for each lane.
    pub fn new(
        config: BargeConfig,
        echo: EchoControl,
        interrupter: Interrupter,
        detector: impl Fn() -> HarnessResult<Box<dyn SpeechDetector>>,
    ) -> HarnessResult<Self> {
        let count = config.lanes.max(1);
        let detectors = (0..count)
            .map(|_| detector())
            .collect::<HarnessResult<Vec<_>>>()?;
        let window = detectors.first().map_or(0, |first| first.window());
        if window == 0 || detectors.iter().any(|each| each.window() != window) {
            return Err(HarnessError::invalid("the detectors need one window size"));
        }
        let lanes = detectors
            .into_iter()
            .enumerate()
            .map(|(index, detector)| Lane {
                detector,
                window: Vec::with_capacity(window),
                skip: index * window / count,
            })
            .collect();
        Ok(Self {
            config,
            echo,
            interrupter,
            lanes,
            window,
            heard: 0,
            above: 0,
            doubted_since: None,
            calm: u32::MAX,
            quiet_since: None,
            speaking: None,
            talk_key: false,
        })
    }

    pub fn interrupter(&self) -> &Interrupter {
        &self.interrupter
    }

    pub fn speaking(&self) -> bool {
        self.speaking.is_some()
    }

    /// Reports the talk key. Pressing it interrupts at once, whatever the echo control.
    pub fn talk_key(&mut self, down: bool) -> Option<BargeEvent> {
        if self.talk_key == down {
            return None;
        }
        self.talk_key = down;
        match (down, self.speaking) {
            (true, None) => Some(self.start()),
            (false, Some(abort_epoch)) => Some(self.end(abort_epoch)),
            _ => None,
        }
    }

    fn listening(&self) -> bool {
        !self.talk_key && self.echo == EchoControl::System
    }

    /// Takes the next samples of the stream.
    pub fn accept(&mut self, samples: &[i16]) -> HarnessResult<Option<BargeEvent>> {
        if !self.listening() {
            self.heard += samples.len() as u64;
            return Ok(None);
        }
        let mut noticed = None;
        for sample in samples {
            self.heard += 1;
            let value = f32::from(*sample) / 32_768.0;
            for index in 0..self.lanes.len() {
                let Some(probability) = self.lane(index, value)? else {
                    continue;
                };
                if let Some(event) = self.judge(probability) {
                    noticed = Some(event);
                }
            }
        }
        Ok(noticed)
    }

    fn lane(&mut self, index: usize, value: f32) -> HarnessResult<Option<f32>> {
        let Some(lane) = self.lanes.get_mut(index) else {
            return Ok(None);
        };
        if lane.skip > 0 {
            lane.skip -= 1;
            return Ok(None);
        }
        lane.window.push(value);
        if lane.window.len() < self.window {
            return Ok(None);
        }
        let probability = lane.detector.probability(&lane.window);
        lane.window.clear();
        probability.map(Some)
    }

    fn judge(&mut self, probability: f32) -> Option<BargeEvent> {
        match self.speaking {
            None if probability >= self.config.onset => {
                self.above += 1;
                if self.above >= self.config.confirm {
                    Some(self.start())
                } else {
                    self.doubt(probability)
                }
            }
            None => {
                self.above = 0;
                self.doubt(probability)
            }
            Some(abort_epoch) if probability < self.config.release => {
                let since = *self.quiet_since.get_or_insert(self.heard);
                let limit = u64::from(self.config.hangover_ms * (SPEECH_RATE / 1_000));
                (self.heard - since >= limit).then(|| self.end(abort_epoch))
            }
            Some(_) => {
                self.quiet_since = None;
                None
            }
        }
    }

    /// Holds the voice at the first sign of speech, and lets it go on when nothing came of it.
    /// A sound that stays doubtful holds it once, until it was calm again.
    fn doubt(&mut self, probability: f32) -> Option<BargeEvent> {
        let rested = self.calm >= self.config.lanes.max(1) as u32;
        self.calm = if probability >= self.config.suspect {
            0
        } else {
            self.calm.saturating_add(1)
        };
        match self.doubted_since {
            None if self.calm == 0 && rested => {
                self.doubted_since = Some(self.heard);
                self.interrupter.audio.pause(true);
                Some(BargeEvent::SpeechSuspected { at: self.heard })
            }
            Some(since) => {
                let limit = u64::from(self.config.doubt_ms * (SPEECH_RATE / 1_000));
                let over = self.heard - since >= limit;
                if over || self.calm >= self.config.lanes.max(1) as u32 {
                    self.rest()
                } else {
                    None
                }
            }
            None => None,
        }
    }

    /// Lets the voice go on when nobody will listen any more.
    pub fn rest(&mut self) -> Option<BargeEvent> {
        self.doubted_since.take()?;
        self.interrupter.audio.pause(false);
        Some(BargeEvent::SpeechDismissed { at: self.heard })
    }

    fn start(&mut self) -> BargeEvent {
        self.doubted_since = None;
        let (audio_epoch, abort_epoch) = self.interrupter.interrupt();
        self.speaking = Some(abort_epoch);
        self.quiet_since = None;
        BargeEvent::SpeechStarted {
            at: self.heard,
            audio_epoch,
            abort_epoch,
        }
    }

    fn end(&mut self, abort_epoch: u64) -> BargeEvent {
        self.speaking = None;
        self.above = 0;
        self.calm = u32::MAX;
        self.quiet_since = None;
        for lane in &mut self.lanes {
            lane.detector.reset();
        }
        BargeEvent::SpeechEnded {
            at: self.heard,
            abort_epoch,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vad::LevelDetector;

    fn listener(echo: EchoControl) -> BargeIn {
        BargeIn::new(BargeConfig::default(), echo, Interrupter::default(), || {
            Ok(Box::new(LevelDetector::new(512, 40.0)))
        })
        .expect("listener")
    }

    fn everything(listener: &mut BargeIn, level: i16, milliseconds: usize) -> Vec<BargeEvent> {
        (0..milliseconds / 10)
            .filter_map(|_| listener.accept(&[level; 160]).expect("accept"))
            .collect()
    }

    /// Starts and ends of speech, without the doubts before them.
    fn feed(listener: &mut BargeIn, level: i16, milliseconds: usize) -> Vec<BargeEvent> {
        let mut events = everything(listener, level, milliseconds);
        events.retain(|event| {
            matches!(
                event,
                BargeEvent::SpeechStarted { .. } | BargeEvent::SpeechEnded { .. }
            )
        });
        events
    }

    #[test]
    fn speech_moves_both_counters_and_its_end_leaves_the_hold_to_the_caller() {
        let mut listener = listener(EchoControl::System);
        let interrupter = listener.interrupter().clone();
        let plan = interrupter.actions.epoch();
        assert!(feed(&mut listener, 0, 500).is_empty());
        let events = feed(&mut listener, 8_000, 200);
        assert!(matches!(
            events.as_slice(),
            [BargeEvent::SpeechStarted {
                audio_epoch: 1,
                abort_epoch: 1,
                ..
            }]
        ));
        assert!(!interrupter.actions.admits(plan));
        let events = feed(&mut listener, 0, 1_000);
        assert!(matches!(
            events.as_slice(),
            [BargeEvent::SpeechEnded { abort_epoch: 1, .. }]
        ));
        assert!(interrupter.actions.held());
        assert!(interrupter.actions.release(1));
    }

    /// Answers what the test wrote down, one window after the other.
    struct Script(Vec<f32>);

    impl SpeechDetector for Script {
        fn window(&self) -> usize {
            160
        }

        fn probability(&mut self, _: &[f32]) -> HarnessResult<f32> {
            Ok(self.0.pop().unwrap_or(0.0))
        }

        fn reset(&mut self) {}
    }

    fn scripted(windows: &[f32]) -> (Vec<BargeEvent>, BargeIn) {
        let config = BargeConfig {
            lanes: 1,
            ..BargeConfig::default()
        };
        let mut listener =
            BargeIn::new(config, EchoControl::System, Interrupter::default(), || {
                Ok(Box::new(Script(windows.iter().rev().copied().collect())))
            })
            .expect("listener");
        let events = everything(&mut listener, 0, windows.len() * 10);
        (events, listener)
    }

    #[test]
    fn a_doubtful_sound_only_holds_the_voice() {
        let (events, listener) = scripted(&[0.0, 0.2, 0.0, 0.0]);
        assert_eq!(
            events,
            [
                BargeEvent::SpeechSuspected { at: 320 },
                BargeEvent::SpeechDismissed { at: 480 },
            ]
        );
        assert_eq!(listener.interrupter().audio.current(), 0);
        assert!(!listener.interrupter().audio.paused());
        assert!(!listener.interrupter().actions.held());
    }

    #[test]
    fn a_sound_that_stays_doubtful_holds_the_voice_once() {
        let (events, listener) = scripted(&[0.2; 200]);
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(!listener.interrupter().audio.paused());
    }

    #[test]
    fn speech_after_a_doubt_silences_for_good() {
        let (events, mut listener) = scripted(&[0.2, 0.9, 0.9, 0.9]);
        assert!(matches!(
            events.as_slice(),
            [
                BargeEvent::SpeechSuspected { at: 160 },
                BargeEvent::SpeechStarted { audio_epoch: 1, .. },
            ]
        ));
        assert!(!listener.interrupter().audio.paused());
        assert_eq!(listener.rest(), None);
        let (_, mut listener) = scripted(&[0.2]);
        assert!(listener.interrupter().audio.paused());
        assert!(listener.rest().is_some());
        assert!(!listener.interrupter().audio.paused());
    }

    #[test]
    fn a_pause_within_a_sentence_does_not_end_it() {
        let mut listener = listener(EchoControl::System);
        assert_eq!(feed(&mut listener, 8_000, 300).len(), 1);
        assert!(feed(&mut listener, 0, 300).is_empty());
        assert!(feed(&mut listener, 8_000, 300).is_empty());
        assert!(listener.speaking());
    }

    #[test]
    fn a_single_loud_window_is_not_speech() {
        let config = BargeConfig {
            lanes: 1,
            confirm: 2,
            ..BargeConfig::default()
        };
        let mut listener =
            BargeIn::new(config, EchoControl::System, Interrupter::default(), || {
                Ok(Box::new(LevelDetector::new(512, 40.0)))
            })
            .expect("listener");
        assert!(feed(&mut listener, 0, 320).is_empty());
        assert!(feed(&mut listener, 8_000, 10).is_empty());
        assert!(feed(&mut listener, 0, 320).is_empty());
        assert_eq!(listener.interrupter().audio.current(), 0);
    }

    #[test]
    fn without_echo_control_only_the_talk_key_interrupts() {
        let mut listener = listener(EchoControl::PushToTalk);
        assert!(feed(&mut listener, 8_000, 500).is_empty());
        assert!(matches!(
            listener.talk_key(true),
            Some(BargeEvent::SpeechStarted { audio_epoch: 1, .. })
        ));
        assert_eq!(listener.talk_key(true), None);
        assert!(feed(&mut listener, 0, 2_000).is_empty());
        assert!(matches!(
            listener.talk_key(false),
            Some(BargeEvent::SpeechEnded { .. })
        ));
    }
}
