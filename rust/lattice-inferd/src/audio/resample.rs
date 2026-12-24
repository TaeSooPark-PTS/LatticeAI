/// Zero crossings of the filter on each side of a sample.
const CROSSINGS: usize = 16;

/// Turns a stream of one sample rate into another. After construction it never allocates, so
/// it may run on a real-time thread.
#[derive(Debug, Clone)]
pub struct Resampler {
    up: usize,
    down: usize,
    /// Output samples before the first input sample is centred in the filter.
    lag: usize,
    taps: usize,
    /// `up` filters of `taps` weights, one for each place between two input samples.
    table: Box<[f32]>,
    /// The last `taps` samples, written twice so that they can be read in one piece.
    history: Box<[f32]>,
    place: usize,
    phase: usize,
}

fn common_divisor(left: usize, right: usize) -> usize {
    if right == 0 {
        left
    } else {
        common_divisor(right, left % right)
    }
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let (from, to) = (from.max(1) as usize, to.max(1) as usize);
        let divisor = common_divisor(from, to);
        let (up, down) = (to / divisor, from / divisor);
        let cutoff = (up as f64 / down as f64).min(1.0);
        let lag = (CROSSINGS * up.max(down)).div_ceil(down);
        let half = lag as f64 * down as f64 / up as f64;
        let taps = (2.0 * half).ceil() as usize + 1;
        let mut table = vec![0.0_f32; up * taps];
        for (phase, row) in table.chunks_exact_mut(taps).enumerate() {
            let shift = phase as f64 / up as f64;
            for (index, weight) in row.iter_mut().enumerate() {
                let distance = index as f64 + shift - half;
                let angle = std::f64::consts::PI * distance;
                let sinc = if angle.abs() < 1e-9 {
                    1.0
                } else {
                    (angle * cutoff).sin() / (angle * cutoff)
                };
                let window = 0.5 * (1.0 + (angle / half).cos());
                let window = if distance.abs() < half { window } else { 0.0 };
                *weight = (sinc * window * cutoff) as f32;
            }
            let sum: f32 = row.iter().sum();
            for weight in row {
                *weight /= sum;
            }
        }
        Self {
            up,
            down,
            lag,
            taps,
            table: table.into(),
            history: vec![0.0; 2 * taps].into(),
            place: 0,
            phase: 0,
        }
    }

    /// Takes the next input samples and calls `emit` for each output sample.
    pub fn feed(&mut self, input: impl IntoIterator<Item = f32>, mut emit: impl FnMut(f32)) {
        for sample in input {
            for place in [self.place, self.place + self.taps] {
                if let Some(cell) = self.history.get_mut(place) {
                    *cell = sample;
                }
            }
            self.place = (self.place + 1) % self.taps;
            while self.phase < self.up {
                emit(self.filtered());
                self.phase += self.down;
            }
            self.phase -= self.up;
        }
    }

    fn filtered(&self) -> f32 {
        let row = self.table.iter().skip(self.phase * self.taps);
        let newest_first = self.history.iter().skip(self.place).take(self.taps).rev();
        row.zip(newest_first)
            .map(|(weight, sample)| weight * sample)
            .sum()
    }
}

/// Converts a whole recording.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return samples.to_vec();
    }
    let mut resampler = Resampler::new(from, to);
    let (lag, taps) = (resampler.lag, resampler.taps);
    let wanted = (samples.len() as u64 * u64::from(to) / u64::from(from.max(1))) as usize;
    let mut out = Vec::with_capacity(wanted + 2 * lag);
    let tail = std::iter::repeat_n(0.0, taps);
    resampler.feed(samples.iter().copied().chain(tail), |sample| {
        out.push(sample)
    });
    out.drain(..lag.min(out.len()));
    out.truncate(wanted);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hertz: f32) -> Vec<f32> {
        (0..rate / 2)
            .map(|index| (std::f32::consts::TAU * hertz * index as f32 / rate as f32).sin())
            .collect()
    }

    fn level(samples: &[f32]) -> f32 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        (middle.iter().map(|sample| sample * sample).sum::<f32>() / middle.len() as f32).sqrt()
    }

    #[test]
    fn speech_frequencies_pass_and_higher_ones_do_not_fold_back() {
        for from in [44_100, 48_000, 24_000] {
            let kept = resample(&tone(from, 1_000.0), from, 16_000);
            assert_eq!(kept.len(), 8_000);
            let wanted = tone(16_000, 1_000.0);
            let error: Vec<f32> = kept
                .iter()
                .zip(&wanted)
                .map(|(left, right)| left - right)
                .collect();
            assert!(level(&error) < 0.02, "{from}: {}", level(&error));
            assert!(level(&resample(&tone(from, 10_000.0), from, 16_000)) < 0.01);
        }
    }

    #[test]
    fn a_stream_in_pieces_gives_the_same_samples() {
        let input = tone(48_000, 440.0);
        let mut whole = Vec::new();
        Resampler::new(48_000, 16_000).feed(input.iter().copied(), |sample| whole.push(sample));
        let mut pieces = Vec::new();
        let mut resampler = Resampler::new(48_000, 16_000);
        for piece in input.chunks(37) {
            resampler.feed(piece.iter().copied(), |sample| pieces.push(sample));
        }
        assert_eq!(whole, pieces);
    }
}
