//! A stereo sound as short overlapping pieces of frequencies, and back.

use std::sync::Arc;

use audio_text_edit::pcm::Pcm;
use lattice_pack_sdk::PackResult;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// Samples of a piece.
pub const SIZE: usize = 4_096;
/// Samples from one piece to the next.
pub const HOP: usize = 1_024;
/// Frequencies of a piece.
pub const BINS: usize = SIZE / 2 + 1;
pub const CHANNELS: usize = 2;
pub const RATE: u32 = 44_100;
const HALF: usize = SIZE / 2;

pub type Wave = Complex<f32>;

fn window() -> Vec<f32> {
    let turn = 2.0 * std::f64::consts::PI / SIZE as f64;
    let at = |at: usize| (0.5 - 0.5 * (turn * at as f64).cos()) as f32;
    (0..SIZE).map(at).collect()
}

/// Pieces that exist for so many samples.
pub fn pieces(samples: u64) -> usize {
    (samples / HOP as u64) as usize + 1
}

/// Reads pieces of a sound from any place.
pub struct Ear {
    sound: Pcm,
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    raw: Vec<f32>,
}

impl Ear {
    pub fn new(sound: Pcm) -> Self {
        Self {
            sound,
            window: window(),
            forward: FftPlanner::new().plan_fft_forward(SIZE),
            raw: Vec::new(),
        }
    }

    pub fn samples(&self) -> u64 {
        self.sound.frames
    }

    /// Samples of both channels. Before its beginning and after its end the sound runs backwards.
    fn samples_from(&mut self, start: i64, count: usize) -> PackResult<()> {
        let width = self.sound.channels;
        let mut raw = vec![0.0; count * width];
        self.sound.read(start, &mut raw)?;
        let length = self.sound.frames as i64;
        let mut one = vec![0.0; width];
        for at in 0..count {
            let place = start + at as i64;
            if (0..length).contains(&place) {
                continue;
            }
            let other = if place < 0 {
                -place
            } else {
                2 * (length - 1) - place
            };
            self.sound.read(other, &mut one)?;
            raw[at * width..(at + 1) * width].copy_from_slice(&one);
        }
        let right = 1.min(width - 1);
        self.raw.clear();
        for frame in raw.chunks_exact(width) {
            self.raw.extend([frame[0], frame[right]]);
        }
        Ok(())
    }

    /// Frequencies of `count` pieces, each with its channels one after the other.
    pub fn pieces(&mut self, first: usize, count: usize) -> PackResult<Vec<Wave>> {
        let start = (first * HOP) as i64 - HALF as i64;
        self.samples_from(start, (count - 1) * HOP + SIZE)?;
        let mut out = vec![Wave::default(); count * CHANNELS * BINS];
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let share = count.div_ceil(threads);
        let (raw, window, forward) = (&self.raw, &self.window, &self.forward);
        std::thread::scope(|scope| {
            for (part, out) in out.chunks_mut(share * CHANNELS * BINS).enumerate() {
                scope.spawn(move || {
                    let mut buffer = vec![Wave::default(); SIZE];
                    for (number, out) in out.as_chunks_mut::<BINS>().0.iter_mut().enumerate() {
                        let (piece, channel) =
                            (part * share + number / CHANNELS, number % CHANNELS);
                        let own = &raw[piece * HOP * CHANNELS..];
                        for at in 0..SIZE {
                            let sample = own[at * CHANNELS + channel];
                            buffer[at] = Wave::new(sample * window[at], 0.0);
                        }
                        forward.process(&mut buffer);
                        out.copy_from_slice(&buffer[..BINS]);
                    }
                });
            }
        });
        Ok(out)
    }
}

/// Puts pieces together again, in their order.
pub struct Voice {
    window: Vec<f32>,
    back: Arc<dyn Fft<f32>>,
    /// What later pieces still add to.
    open: Vec<f32>,
    weight: Vec<f32>,
    skip: usize,
}

impl Voice {
    pub fn new() -> Self {
        Self {
            window: window(),
            back: FftPlanner::new().plan_fft_inverse(SIZE),
            open: vec![0.0; (SIZE - HOP) * CHANNELS],
            weight: vec![0.0; SIZE - HOP],
            skip: HALF,
        }
    }

    /// Samples that these pieces complete. At the end, those that are left come too.
    pub fn say(&mut self, waves: &[Wave], last: bool) -> Vec<f32> {
        let count = waves.len() / (CHANNELS * BINS);
        let length = count * HOP + SIZE - HOP;
        self.open.resize(length * CHANNELS, 0.0);
        self.weight.resize(length, 0.0);
        let mut buffer = vec![Wave::default(); SIZE];
        for (number, wave) in waves.as_chunks::<BINS>().0.iter().enumerate() {
            let (start, channel) = (number / CHANNELS * HOP, number % CHANNELS);
            buffer[..BINS].copy_from_slice(wave);
            for at in 1..HALF {
                buffer[SIZE - at] = wave[at].conj();
            }
            self.back.process(&mut buffer);
            for at in 0..SIZE {
                let value = buffer[at].re * self.window[at] / SIZE as f32;
                self.open[(start + at) * CHANNELS + channel] += value;
                if channel == 0 {
                    self.weight[start + at] += self.window[at] * self.window[at];
                }
            }
        }
        let done = if last { length } else { count * HOP };
        let ready = self.weight[..done]
            .iter()
            .zip(self.open.as_chunks::<CHANNELS>().0);
        let sounds = ready.flat_map(|(weight, frame)| {
            let share = if *weight > 1e-11 { 1.0 / weight } else { 1.0 };
            [frame[0] * share, frame[1] * share]
        });
        let skipped = self.skip.min(done);
        let out = sounds.skip(skipped * CHANNELS).collect();
        self.skip -= skipped;
        self.open.drain(..done * CHANNELS);
        self.weight.drain(..done);
        out
    }
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}
