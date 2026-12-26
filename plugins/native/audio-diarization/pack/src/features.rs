//! Mel features as speaker models expect them, and where somebody speaks.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const RATE: u32 = 16_000;
/// Samples between two frames, which are 10 ms.
pub const HOP: usize = 160;
pub const BINS: usize = 80;
const FRAME: usize = 400;
const SIZE: usize = 512;
const LIKELY: f32 = 0.5;
const UNLIKELY: f32 = 0.35;
/// Steps without speech that still belong to the same turn.
const PAUSE: usize = 30;

/// Turns frames of sound into 80 logarithmic mel energies, in the way of Kaldi.
pub struct Features {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// First bin and weights of every triangle.
    filters: Vec<(usize, Vec<f32>)>,
}

fn mel(frequency: f64) -> f64 {
    1_127.0 * (1.0 + frequency / 700.0).ln()
}

impl Default for Features {
    fn default() -> Self {
        let window = (0..FRAME).map(|at| {
            let phase = std::f64::consts::TAU * at as f64 / (FRAME - 1) as f64;
            (0.54 - 0.46 * phase.cos()) as f32
        });
        let (low, high) = (mel(20.0), mel(f64::from(RATE) / 2.0));
        let step = (high - low) / (BINS + 1) as f64;
        let filters = (0..BINS).map(|bin| {
            let left = low + bin as f64 * step;
            let weight = |place: usize| {
                let at = mel(place as f64 * f64::from(RATE) / SIZE as f64);
                ((at - left) / step)
                    .min((left + 2.0 * step - at) / step)
                    .max(0.0) as f32
            };
            let first = (0..SIZE / 2)
                .find(|place| weight(*place) > 0.0)
                .unwrap_or(0);
            let weights = (first..SIZE / 2)
                .map(weight)
                .take_while(|weight| *weight > 0.0);
            (first, weights.collect())
        });
        Self {
            fft: FftPlanner::new().plan_fft_forward(SIZE),
            window: window.collect(),
            filters: filters.collect(),
        }
    }
}

impl Features {
    /// Features of all whole frames of a piece, with the mean of every bin taken away.
    pub fn of(&self, samples: &[f32]) -> Vec<f32> {
        let count = (samples.len() + HOP).saturating_sub(FRAME) / HOP;
        let mut out = Vec::with_capacity(count * BINS);
        let mut buffer = vec![Complex::default(); SIZE];
        for frame in samples.windows(FRAME).step_by(HOP) {
            let mean = frame.iter().sum::<f32>() / FRAME as f32;
            buffer.fill(Complex::default());
            for at in 0..FRAME {
                let before = frame[at.saturating_sub(1)] - mean;
                let sample = (frame[at] - mean) - 0.97 * before;
                buffer[at].re = sample * 32_768.0 * self.window[at];
            }
            self.fft.process(&mut buffer);
            for (first, weights) in &self.filters {
                let power: f32 = weights
                    .iter()
                    .zip(&buffer[*first..])
                    .map(|(weight, value)| weight * value.norm_sqr())
                    .sum();
                out.push(power.max(f32::EPSILON).ln());
            }
        }
        let frames = (out.len() / BINS).max(1) as f32;
        for bin in 0..BINS {
            let mean = out.iter().skip(bin).step_by(BINS).sum::<f32>() / frames;
            for value in out.iter_mut().skip(bin).step_by(BINS) {
                *value -= mean;
            }
        }
        out
    }
}

/// Loudness of a piece in dB below full scale.
pub fn level(samples: &[f32]) -> f32 {
    let power = samples.iter().map(|sample| sample * sample).sum::<f32>();
    10.0 * (power / samples.len().max(1) as f32 + 1e-12).log10()
}

/// Ranges of 10 ms steps in which a model heard somebody. Speech has to be likely to begin and
/// unlikely to end.
pub fn likely(chances: &[f32]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut open = false;
    for (step, chance) in chances.iter().enumerate() {
        open = *chance >= if open { UNLIKELY } else { LIKELY };
        if !open {
            continue;
        }
        match ranges.last_mut() {
            Some((_, end)) if step <= *end + PAUSE => *end = step + 1,
            _ => ranges.push((step, step + 1)),
        }
    }
    ranges.retain(|(start, end)| end - start >= 20);
    ranges
}

/// Ranges of 10 ms steps that are loud enough for speech.
pub fn speech(levels: &[f32]) -> Vec<(usize, usize)> {
    if levels.is_empty() {
        return Vec::new();
    }
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |share: f32| sorted[((sorted.len() - 1) as f32 * share) as usize];
    let (quiet, loud) = (at(0.05), at(0.95));
    // WHY: without pauses the quietest steps are speech too, so a fixed limit has to decide.
    let limit = if loud - quiet < 10.0 {
        -50.0
    } else {
        (quiet + (loud - quiet) * 0.35).max(-60.0)
    };
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (step, level) in levels.iter().enumerate() {
        if *level < limit {
            continue;
        }
        match ranges.last_mut() {
            Some((_, end)) if step <= *end + 30 => *end = step + 1,
            _ => ranges.push((step, step + 1)),
        }
    }
    ranges.retain(|(start, end)| end - start >= 20);
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_loudest_in_its_own_band() {
        let tone: Vec<f32> = (0..16_000)
            .map(|at| {
                let time = at as f32 / RATE as f32;
                let frequency = if at < 8_000 { 440.0 } else { 3_000.0 };
                0.3 * (std::f32::consts::TAU * frequency * time).sin()
            })
            .collect();
        let features = Features::default().of(&tone);
        assert_eq!(features.len(), 98 * BINS);
        let loudest = |frame: usize| {
            let row = &features[frame * BINS..(frame + 1) * BINS];
            row.iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(bin, _)| bin)
        };
        let band = |frequency: f64| {
            ((mel(frequency) - mel(20.0)) / (mel(8_000.0) - mel(20.0)) * 81.0 - 1.0).round()
        };
        assert_eq!(loudest(10).map(|bin| bin as f64), Some(band(440.0)));
        assert_eq!(loudest(90).map(|bin| bin as f64), Some(band(3_000.0)));
    }

    #[test]
    fn pauses_part_speech() {
        let mut levels = vec![-70.0; 100];
        levels.extend([-20.0; 200]);
        levels.extend([-68.0; 20]);
        levels.extend([-22.0; 100]);
        levels.extend([-70.0; 100]);
        levels.extend([-20.0; 5]);
        levels.extend([-70.0; 100]);
        assert_eq!(speech(&levels), [(100, 420)]);
        assert_eq!(speech(&[-20.0; 100]), [(0, 100)]);
        assert!(speech(&[-90.0; 100]).is_empty());
    }
}
