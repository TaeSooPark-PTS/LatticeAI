//! Keeps peaks below a ceiling, also the ones between the samples.

use std::collections::VecDeque;

use crate::loudness::{PeakFinder, RATE};

/// Frames over which the gain moves down before a peak: 2 ms.
const ATTACK: usize = RATE as usize / 500;
const RELEASE_SECONDS: f64 = 0.08;

/// Stereo limiter that sees peaks before they are heard.
#[derive(Debug)]
pub struct Limiter {
    gain: f32,
    ceiling: f32,
    finders: [PeakFinder; 2],
    waiting: VecDeque<[f32; 2]>,
    /// Smallest wanted gains of the last frames, rising from front to back.
    lowest: VecDeque<(usize, f32)>,
    release: f32,
    recovering: f32,
    smooth: VecDeque<f32>,
    sum: f64,
    seen: usize,
    deepest: f32,
}

impl Limiter {
    /// Multiplies with `gain`, then keeps peaks below `ceiling`. Both are factors.
    pub fn new(gain: f64, ceiling: f64) -> Self {
        Self {
            gain: gain as f32,
            ceiling: ceiling as f32,
            finders: [PeakFinder::new(), PeakFinder::new()],
            waiting: VecDeque::new(),
            lowest: VecDeque::new(),
            release: (1.0 - (-1.0 / (RELEASE_SECONDS * f64::from(RATE))).exp()) as f32,
            recovering: 1.0,
            smooth: std::iter::repeat_n(1.0, ATTACK).collect(),
            sum: ATTACK as f64,
            seen: 0,
            deepest: 1.0,
        }
    }

    /// Smallest factor so far.
    pub fn deepest(&self) -> f32 {
        self.deepest
    }

    /// Takes stereo samples and appends finished ones to `out`. They come later than they went in.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        for frame in samples.as_chunks::<2>().0 {
            self.step(frame.map(|sample| sample * self.gain), out);
        }
    }

    /// Appends what is still inside.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let mut inside = self.waiting.len();
        while inside > 0 {
            let before = out.len();
            self.step([0.0; 2], out);
            inside -= usize::from(out.len() > before);
        }
        self.waiting.clear();
    }

    fn step(&mut self, frame: [f32; 2], out: &mut Vec<f32>) {
        self.waiting.push_back(frame);
        let peak = self
            .finders
            .iter_mut()
            .zip(frame)
            .map(|(finder, sample)| finder.push(sample, self.ceiling))
            .fold(0.0, f32::max);
        let wanted = if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        };
        while self.lowest.back().is_some_and(|(_, gain)| *gain >= wanted) {
            self.lowest.pop_back();
        }
        self.lowest.push_back((self.seen, wanted));
        // WHY: one frame more than the average below, because a peak lies between two samples.
        while self
            .lowest
            .front()
            .is_some_and(|(at, _)| at + ATTACK < self.seen)
        {
            self.lowest.pop_front();
        }
        let floor = self.lowest.front().map_or(1.0, |(_, gain)| *gain);
        self.recovering = floor.min(self.recovering + (1.0 - self.recovering) * self.release);
        self.sum += f64::from(self.recovering);
        self.smooth.push_back(self.recovering);
        if let Some(old) = self.smooth.pop_front() {
            self.sum -= f64::from(old);
        }
        self.seen += 1;
        if self.seen >= PeakFinder::DELAY + ATTACK {
            let gain = (self.sum / ATTACK as f64).min(1.0) as f32;
            self.deepest = self.deepest.min(gain);
            if let Some(frame) = self.waiting.pop_front() {
                out.extend(frame.map(|sample| sample * gain));
            }
        }
    }
}
