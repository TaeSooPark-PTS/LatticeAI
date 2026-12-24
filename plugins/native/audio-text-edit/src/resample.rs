//! Changes the sample rate with a windowed sinc filter.

use std::f64::consts::PI;

use lattice_pack_sdk::{Host, PackError, PackResult};

use crate::pcm::{Pcm, PcmWriter, BLOCK};
use crate::work::checkpoint;

const ZERO_CROSSINGS: f64 = 32.0;
const KAISER_BETA: f64 = 9.0;
const MAX_TABLE: u64 = 1 << 24;

/// Filters for every position of an output sample between two input samples.
#[derive(Debug)]
pub struct Resampler {
    up: u64,
    down: u64,
    taps: usize,
    table: Vec<f32>,
}

impl Resampler {
    /// `passband` is the kept part of the narrower band, for example 0.95.
    pub fn new(from: u32, to: u32, passband: f64) -> PackResult<Self> {
        let divisor = gcd(from, to).max(1);
        let (up, down) = (u64::from(to / divisor), u64::from(from / divisor));
        let cutoff = (up as f64 / down as f64).min(1.0) * passband;
        let half = (ZERO_CROSSINGS / cutoff).ceil();
        let taps = 2 * half as usize;
        if up == 0 || down == 0 || up.saturating_mul(taps as u64) > MAX_TABLE {
            return Err(PackError::unsupported(format!(
                "cannot convert {from} Hz to {to} Hz"
            )));
        }
        let mut table = Vec::with_capacity(up as usize * taps);
        for phase in 0..up {
            let fraction = phase as f64 / up as f64;
            let weights: Vec<f64> = (0..taps)
                .map(|tap| {
                    let distance = tap as f64 - (half - 1.0) - fraction;
                    sinc(distance * cutoff) * kaiser(distance / half)
                })
                .collect();
            let sum: f64 = weights.iter().sum();
            table.extend(weights.iter().map(|weight| (weight / sum) as f32));
        }
        Ok(Self {
            up,
            down,
            taps,
            table,
        })
    }

    /// Converts a whole recording. Times stay the same: no delay is added.
    pub fn run(&self, host: &dyn Host, input: &mut Pcm, to: u32) -> PackResult<Pcm> {
        let channels = input.channels;
        let frames = (input.frames * self.up).div_ceil(self.down);
        let mut writer = PcmWriter::create(channels, to)?;
        let mut source = Vec::new();
        let mut out = Vec::with_capacity(BLOCK * channels);
        let mut start = 0;
        while start < frames {
            checkpoint(host)?;
            let end = (start + BLOCK as u64).min(frames);
            let before = self.taps as i64 / 2 - 1;
            let first = (start * self.down / self.up) as i64 - before;
            let last = ((end - 1) * self.down / self.up) as i64 + self.taps as i64 / 2;
            source.resize((last - first + 1) as usize * channels, 0.0);
            input.read(first, &mut source)?;
            out.clear();
            for index in start..end {
                let position = index * self.down;
                let phase = (position % self.up) as usize;
                let weights = &self.table[phase * self.taps..(phase + 1) * self.taps];
                let from = ((position / self.up) as i64 - before - first) as usize * channels;
                let window = &source[from..from + self.taps * channels];
                for channel in 0..channels {
                    out.push(dot(weights, &window[channel..], channels));
                }
            }
            writer.write(&out)?;
            start = end;
        }
        writer.finish()
    }
}

fn dot(weights: &[f32], samples: &[f32], step: usize) -> f32 {
    if step == 1 {
        let (mut sums, mut rest) = ([0.0_f32; 8], 0.0);
        let (weights, samples) = (weights.as_chunks::<8>(), samples.as_chunks::<8>());
        for (weight, sample) in weights.1.iter().zip(samples.1) {
            rest += weight * sample;
        }
        for (weights, samples) in weights.0.iter().zip(samples.0) {
            for ((sum, weight), sample) in sums.iter_mut().zip(weights).zip(samples) {
                *sum += weight * sample;
            }
        }
        return sums.iter().sum::<f32>() + rest;
    }
    weights
        .iter()
        .zip(samples.iter().step_by(step))
        .map(|(weight, sample)| weight * sample)
        .sum()
}

/// Converts a recording, or hands it back when it has the rate already.
pub fn to_rate(host: &dyn Host, mut input: Pcm, to: u32) -> PackResult<Pcm> {
    if input.rate == to {
        return Ok(input);
    }
    Resampler::new(input.rate, to, 0.95)?.run(host, &mut input, to)
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// `sin(πx) / πx`.
pub fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Kaiser window at `x` from -1 to 1.
pub fn kaiser(x: f64) -> f64 {
    if x.abs() > 1.0 {
        return 0.0;
    }
    bessel(KAISER_BETA * (1.0 - x * x).sqrt()) / bessel(KAISER_BETA)
}

fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
    }
    sum
}

#[cfg(test)]
mod tests {
    use lattice_pack_sdk::manifest::Manifest;
    use lattice_pack_sdk::testing::MemoryHost;

    use super::*;

    fn host() -> PackResult<MemoryHost> {
        Manifest::parse(include_bytes!("../pack/pack.json"))
            .map(MemoryHost::new)
            .map_err(|error| PackError::internal(error.to_string()))
    }

    #[test]
    fn keeps_tones_exact_and_in_time() -> PackResult<()> {
        for (from, to) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (48_000, 8_000),
            (16_000, 48_000),
        ] {
            let tone = |rate: u32, count: usize| -> Vec<f32> {
                (0..count)
                    .map(|n| (2.0 * PI * 997.0 * n as f64 / f64::from(rate)).sin() as f32 * 0.5)
                    .collect()
            };
            let input = Pcm::from_samples(&tone(from, from as usize), 1, from)?;
            let output = to_rate(&host()?, input, to)?.to_vec()?;
            assert_eq!(output.len(), to as usize);
            let edge = to as usize / 20;
            let expected = tone(to, output.len());
            let worst = output[edge..output.len() - edge]
                .iter()
                .zip(&expected[edge..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(worst < 2e-5, "{from} to {to}: {worst}");
        }
        Ok(())
    }

    #[test]
    fn removes_what_the_lower_rate_cannot_hold() -> PackResult<()> {
        let hiss: Vec<f32> = (0..48_000)
            .flat_map(|n| {
                let value = (2.0 * PI * 9_000.0 * f64::from(n) / 48_000.0).sin() as f32;
                [value, -value]
            })
            .collect();
        let input = Pcm::from_samples(&hiss, 2, 48_000)?;
        let output = to_rate(&host()?, input, 16_000)?.to_vec()?;
        let worst = output[2_000..30_000]
            .iter()
            .fold(0.0_f32, |worst, value| worst.max(value.abs()));
        assert!(worst < 1e-4, "{worst}");
        Ok(())
    }
}
