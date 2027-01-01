//! Turns the sound of any device into what the host understands, and back.

use std::collections::VecDeque;

use lattice_ui_core::voice::{Input, NoSound, FRAME, RATE};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, WindowFunction};
use tokio::sync::mpsc::Sender;

/// The length of the filter that keeps what 16 kHz cannot carry out of the sound.
const FILTER: usize = 128;

/// Cuts the sound of a microphone into pieces for the host.
pub struct Ear {
    resampler: Option<Async<f32>>,
    waiting: Vec<f32>,
    pieces: Sender<Input>,
}

impl Ear {
    /// An ear for a device with this many samples in a second.
    pub fn new(rate: u32, pieces: Sender<Input>) -> Result<Self, NoSound> {
        let resampler = if rate == RATE {
            None
        } else {
            let ratio = f64::from(RATE) / f64::from(rate);
            let filter = SincInterpolationParameters::new(FILTER, WindowFunction::BlackmanHarris2);
            let fixed = FixedAsync::Output;
            let resampler = Async::new_sinc(ratio, 1.0, &filter, FRAME, 1, fixed);
            Some(resampler.map_err(|error| NoSound::Failed(error.to_string()))?)
        };
        Ok(Self {
            resampler,
            waiting: Vec::new(),
            pieces,
        })
    }

    /// Takes the samples of one channel.
    pub fn hear(&mut self, samples: impl IntoIterator<Item = f32>) {
        self.waiting.extend(samples);
        loop {
            let resampler = self.resampler.as_ref();
            let needed = resampler.map_or(FRAME, Resampler::input_frames_next);
            if self.waiting.len() < needed {
                return;
            }
            let piece = self.piece(needed);
            self.waiting.drain(..needed);
            if let Some(piece) = piece {
                // WHY: a host that is a second behind gets a gap instead of an ever longer delay.
                let _ = self.pieces.try_send(Input::Piece(piece));
            }
        }
    }

    fn piece(&mut self, needed: usize) -> Option<Vec<i16>> {
        let heard = &self.waiting[..needed];
        let Some(resampler) = &mut self.resampler else {
            return Some(heard.iter().copied().map(integer).collect());
        };
        let mut out = [0.0; FRAME];
        let from = InterleavedSlice::new(heard, 1, needed).ok()?;
        let mut to = InterleavedSlice::new_mut(&mut out, 1, FRAME).ok()?;
        resampler.process_into_buffer(&from, &mut to, None).ok()?;
        Some(out.into_iter().map(integer).collect())
    }
}

fn integer(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

/// What is still to be played.
#[derive(Debug, Default)]
pub struct Queue {
    samples: VecDeque<f32>,
    held: bool,
}

impl Queue {
    pub fn push(&mut self, samples: &[i16]) {
        let samples = samples.iter().map(|sample| f32::from(*sample) / 32_768.0);
        self.samples.extend(samples);
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.held = false;
    }

    pub fn hold(&mut self, held: bool) {
        self.held = held;
    }

    /// The next sample, or silence.
    pub fn next(&mut self) -> f32 {
        if self.held {
            return 0.0;
        }
        self.samples.pop_front().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use tokio::sync::mpsc::channel;

    use super::*;

    /// What the host gets from a second of a tone, in buffers of an odd size.
    fn heard(rate: u32, tone: f32) -> Vec<i16> {
        let (pieces, mut input) = channel(200);
        let mut ear = Ear::new(rate, pieces).unwrap();
        let samples: Vec<f32> = (0..rate)
            .map(|at| (at as f32 / rate as f32 * tone * TAU).sin() * 0.5)
            .collect();
        for part in samples.chunks(441) {
            ear.hear(part.iter().copied());
        }
        let mut all = Vec::new();
        while let Ok(Input::Piece(piece)) = input.try_recv() {
            assert_eq!(piece.len(), FRAME);
            all.extend(piece);
        }
        all
    }

    fn loudness(samples: &[i16]) -> f32 {
        let sum: f32 = samples
            .iter()
            .map(|sample| f32::from(*sample).powi(2))
            .sum();
        (sum / samples.len() as f32).sqrt() / f32::from(i16::MAX)
    }

    #[test]
    fn a_voice_passes_and_what_is_too_high_does_not() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let voice = heard(rate, 440.0);
            let seconds = voice.len() as f32 / RATE as f32;
            assert!((0.95..=1.0).contains(&seconds), "{rate}: {seconds}");
            let steady = &voice[FRAME * 5..];
            assert!((loudness(steady) - 0.3535).abs() < 0.01, "{rate}");
            let crossings = steady.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0);
            let tone = crossings.count() as f32 / (steady.len() as f32 / RATE as f32);
            assert!((tone - 440.0).abs() < 4.0, "{rate}: {tone}");
            if rate > RATE {
                let hiss = heard(rate, 12_000.0);
                assert!(loudness(&hiss[FRAME * 5..]) < 0.001, "{rate}: an alias");
            }
        }
    }

    #[test]
    fn what_was_cut_is_not_played() {
        let mut queue = Queue::default();
        queue.push(&[16_384, -16_384, 8_192]);
        assert_eq!(queue.next(), 0.5);
        queue.hold(true);
        assert_eq!(queue.next(), 0.0);
        queue.hold(false);
        assert_eq!(queue.next(), -0.5);
        queue.clear();
        assert_eq!(queue.next(), 0.0);
    }
}
