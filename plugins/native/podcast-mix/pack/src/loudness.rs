//! Loudness after ITU-R BS.1770-4, EBU Tech 3341 and EBU Tech 3342, at 48 kHz.

use std::f64::consts::PI;

use audio_text_edit::resample::{kaiser, sinc};

/// Sample rate of all calculations here.
pub const RATE: u32 = 48_000;

/// Quieter than this counts as silence.
pub const ABSOLUTE_GATE: f64 = -70.0;

const STEP: usize = RATE as usize / 10;
const PHASES: usize = 4;
const TAPS: usize = 24;

/// Second-order filter.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    /// Butterworth high-pass filter.
    pub fn high_pass(frequency: f64) -> Self {
        let k = (PI * frequency / f64::from(RATE)).tan();
        let norm = 1.0 / (1.0 + 2.0_f64.sqrt() * k + k * k);
        Self {
            b: [norm, -2.0 * norm, norm],
            a: [
                2.0 * (k * k - 1.0) * norm,
                (1.0 - 2.0_f64.sqrt() * k + k * k) * norm,
            ],
            z: [0.0; 2],
        }
    }

    /// The two stages of the K weighting, with the numbers of BS.1770-4 for 48 kHz.
    fn k_weighting() -> [Self; 2] {
        [
            Self {
                b: [
                    1.535_124_859_586_97,
                    -2.691_696_189_406_38,
                    1.198_392_810_852_85,
                ],
                a: [-1.690_659_293_182_41, 0.732_480_774_215_85],
                z: [0.0; 2],
            },
            Self {
                b: [1.0, -2.0, 1.0],
                a: [-1.990_047_454_833_98, 0.990_072_250_366_21],
                z: [0.0; 2],
            },
        ]
    }

    #[inline]
    pub fn run(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.z[0];
        self.z[0] = self.b[1] * input - self.a[0] * output + self.z[1];
        self.z[1] = self.b[2] * input - self.a[1] * output;
        output
    }
}

pub fn to_db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

pub fn from_db(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

fn lufs(power: f64) -> f64 {
    to_db(power) - 0.691
}

/// What a finished measurement says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// `None` when all of it is silent.
    pub integrated: Option<f64>,
    pub range: f64,
    pub momentary_max: f64,
    pub short_term_max: f64,
    pub true_peak: f64,
}

/// Measures sound that comes in blocks.
#[derive(Debug)]
pub struct Meter {
    filters: Vec<[Biquad; 2]>,
    peaks: Vec<PeakFinder>,
    steps: Vec<f64>,
    sum: f64,
    filled: usize,
    peak: f32,
}

impl Meter {
    /// Meter for one or two channels.
    pub fn new(channels: usize) -> Self {
        Self {
            filters: vec![Biquad::k_weighting(); channels],
            peaks: vec![PeakFinder::new(); channels],
            steps: Vec::new(),
            sum: 0.0,
            filled: 0,
            peak: 0.0,
        }
    }

    /// Meter that does not look for peaks, which is most of the work.
    pub fn loudness_only(channels: usize) -> Self {
        Self {
            peak: f32::INFINITY,
            ..Self::new(channels)
        }
    }

    /// Takes interleaved samples.
    pub fn push(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.filters.len()) {
            for ((sample, [shelf, pass]), finder) in
                frame.iter().zip(&mut self.filters).zip(&mut self.peaks)
            {
                let weighted = pass.run(shelf.run(f64::from(*sample)));
                self.sum += weighted * weighted;
                self.peak = self.peak.max(finder.push(*sample, self.peak));
            }
            self.filled += 1;
            if self.filled == STEP {
                self.steps.push(self.sum / STEP as f64);
                self.sum = 0.0;
                self.filled = 0;
            }
        }
    }

    pub fn finish(mut self) -> Loudness {
        for finder in &mut self.peaks {
            for _ in 0..TAPS {
                self.peak = self.peak.max(finder.push(0.0, self.peak));
            }
        }
        // WHY: sound shorter than one 400 ms block still has a loudness, over what there is.
        if self.steps.len() < 4 && self.filled > 0 {
            self.steps.push(self.sum / self.filled as f64);
        }
        let windows = |length: usize| -> Vec<f64> {
            if self.steps.is_empty() {
                return Vec::new();
            }
            self.steps
                .windows(length.min(self.steps.len()))
                .map(|window| window.iter().sum::<f64>() / window.len() as f64)
                .collect()
        };
        let loudest = |powers: &[f64]| lufs(powers.iter().copied().fold(0.0, f64::max)).max(-120.0);
        let (momentary, short_term) = (windows(4), windows(30));
        Loudness {
            integrated: gated(&momentary, -10.0).0,
            range: range(&short_term),
            momentary_max: loudest(&momentary),
            short_term_max: loudest(&short_term),
            true_peak: (20.0 * f64::from(self.peak).max(1e-10).log10()).max(-120.0),
        }
    }
}

/// Mean over the blocks that pass both gates, and those blocks.
fn gated(blocks: &[f64], relative: f64) -> (Option<f64>, Vec<f64>) {
    let above = |limit: f64| -> Vec<f64> {
        blocks
            .iter()
            .copied()
            .filter(|power| lufs(*power) > limit)
            .collect()
    };
    let mean = |powers: &[f64]| powers.iter().sum::<f64>() / powers.len() as f64;
    let loud = above(ABSOLUTE_GATE);
    if loud.is_empty() {
        return (None, loud);
    }
    let kept = above((lufs(mean(&loud)) + relative).max(ABSOLUTE_GATE));
    (Some(lufs(mean(&kept))), kept)
}

fn range(blocks: &[f64]) -> f64 {
    let (_, mut kept) = gated(blocks, -20.0);
    if kept.is_empty() {
        return 0.0;
    }
    kept.sort_by(f64::total_cmp);
    let at = |part: f64| lufs(kept[((kept.len() - 1) as f64 * part).round() as usize]);
    at(0.95) - at(0.10)
}

/// Finds peaks between the samples by looking at four times the rate.
#[derive(Debug, Clone)]
pub struct PeakFinder {
    weights: [[f32; TAPS]; PHASES],
    history: [f32; TAPS],
    bound: f32,
}

impl PeakFinder {
    /// Samples that pass before a peak is known.
    pub const DELAY: usize = TAPS / 2;

    pub fn new() -> Self {
        let mut weights = [[0.0; TAPS]; PHASES];
        let half = TAPS as f64 / 2.0;
        for (phase, weights) in weights.iter_mut().enumerate() {
            for (tap, weight) in weights.iter_mut().enumerate() {
                let distance = tap as f64 - (half - 1.0) - phase as f64 / PHASES as f64;
                *weight = (sinc(distance) * kaiser(distance / half)) as f32;
            }
        }
        let bound = weights
            .iter()
            .map(|weights| weights.iter().map(|weight| weight.abs()).sum())
            .fold(1.0, f32::max);
        Self {
            weights,
            history: [0.0; TAPS],
            bound,
        }
    }

    /// Takes a sample. Answers the peak between the samples [`Self::DELAY`] and `DELAY - 1` before
    /// it. When that cannot be above `ignore`, the answer is just some value up to `ignore`.
    #[inline]
    pub fn push(&mut self, sample: f32, ignore: f32) -> f32 {
        self.history.copy_within(1.., 0);
        self.history[TAPS - 1] = sample;
        let largest = self
            .history
            .iter()
            .fold(0.0_f32, |largest, sample| largest.max(sample.abs()));
        if largest * self.bound <= ignore {
            return largest;
        }
        self.weights
            .iter()
            .map(|weights| {
                weights
                    .iter()
                    .zip(&self.history)
                    .map(|(weight, sample)| weight * sample)
                    .sum::<f32>()
                    .abs()
            })
            .fold(0.0, f32::max)
    }
}

impl Default for PeakFinder {
    fn default() -> Self {
        Self::new()
    }
}
