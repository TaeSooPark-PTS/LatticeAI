//! Short pieces of sound as frequencies and back.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// Pieces of `size` samples that overlap by half. Without a change the sound comes back exactly.
pub struct Spectrum {
    size: usize,
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
}

impl Spectrum {
    pub fn new(size: usize) -> Self {
        let mut planner = FftPlanner::new();
        let window =
            (0..size).map(|at| (std::f32::consts::PI * (at as f32 + 0.5) / size as f32).sin());
        Self {
            size,
            window: window.collect(),
            forward: planner.plan_fft_forward(size),
            back: planner.plan_fft_inverse(size),
        }
    }

    pub fn bins(&self) -> usize {
        self.size / 2 + 1
    }

    pub fn hop(&self) -> usize {
        self.size / 2
    }

    /// Frames of a sound. The first one begins half a frame before the sound.
    pub fn split(&self, samples: &[f32]) -> Vec<Vec<Complex<f32>>> {
        let frames = samples.len().div_ceil(self.hop()) + 1;
        let frame = |number: usize| {
            let start = number * self.hop();
            let mut buffer: Vec<Complex<f32>> = (0..self.size)
                .map(|at| {
                    let place = (start + at).checked_sub(self.hop());
                    let sample = place
                        .and_then(|place| samples.get(place))
                        .copied()
                        .unwrap_or(0.0);
                    Complex::new(sample * self.window[at], 0.0)
                })
                .collect();
            self.forward.process(&mut buffer);
            buffer.truncate(self.bins());
            buffer
        };
        (0..frames).map(frame).collect()
    }

    pub fn join(&self, frames: &[Vec<Complex<f32>>], length: usize) -> Vec<f32> {
        let mut out = vec![0.0; length];
        for (number, frame) in frames.iter().enumerate() {
            let mut buffer = frame.clone();
            buffer.extend((1..self.size / 2).rev().map(|bin| frame[bin].conj()));
            self.back.process(&mut buffer);
            for (at, value) in buffer.iter().enumerate() {
                let place = (number * self.hop() + at).checked_sub(self.hop());
                if let Some(sample) = place.and_then(|place| out.get_mut(place)) {
                    *sample += value.re * self.window[at] / self.size as f32;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_comes_back() {
        let samples: Vec<f32> = (0..5_001)
            .map(|at| ((at * at) as f32 * 0.001).sin())
            .collect();
        let spectrum = Spectrum::new(512);
        let back = spectrum.join(&spectrum.split(&samples), samples.len());
        assert!(samples.iter().zip(&back).all(|(a, b)| (a - b).abs() < 1e-4));
    }
}
