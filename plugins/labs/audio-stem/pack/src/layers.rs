//! Steps of a network over tables of numbers, each shared among all processors.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use lattice_pack_sdk::PackResult;
use small_model::files::Source;
use small_model::math::{multiply, rows};

const LEAST: f32 = 1e-5;
/// Numbers that one processor gathers at a time.
const TILE: usize = 1 << 21;

/// Channels, each a table with `high` rows of `wide` numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub deep: usize,
    pub high: usize,
    pub wide: usize,
    pub values: Vec<f32>,
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// Does the same to pieces of `size` numbers, each with its place.
pub fn each(values: &mut [f32], size: usize, work: impl Fn(usize, &mut [f32]) + Sync) {
    let pieces = Mutex::new(values.chunks_mut(size.max(1)).enumerate());
    let next = || pieces.lock().unwrap_or_else(PoisonError::into_inner).next();
    std::thread::scope(|scope| {
        for _ in 0..threads() {
            scope.spawn(|| {
                while let Some((at, piece)) = next() {
                    work(at, piece);
                }
            });
        }
    });
}

impl Map {
    pub fn new(deep: usize, high: usize, wide: usize) -> Self {
        let values = vec![0.0; deep * high * wide];
        Self {
            deep,
            high,
            wide,
            values,
        }
    }

    pub fn plane(&self) -> usize {
        self.high * self.wide
    }

    pub fn add(&mut self, other: &Self) {
        let plane = self.plane();
        each(&mut self.values, plane, |at, own| {
            let other = &other.values[at * plane..(at + 1) * plane];
            own.iter_mut().zip(other).for_each(|(a, b)| *a += b);
        });
    }

    /// The error of a bell curve decides how much of each number passes (GELU).
    #[must_use]
    pub fn bent(mut self) -> Self {
        let plane = self.plane();
        each(&mut self.values, plane, |_, own| bend(own));
        self
    }

    /// The second half of the channels says how much of the first half passes.
    #[must_use]
    pub fn gated(mut self) -> Self {
        let plane = self.plane();
        self.deep /= 2;
        let (first, second) = self.values.split_at_mut(self.deep * plane);
        each(first, plane, |at, own| {
            let gate = &second[at * plane..(at + 1) * plane];
            for (value, gate) in own.iter_mut().zip(gate) {
                *value /= 1.0 + (-gate).exp();
            }
        });
        self.values.truncate(self.deep * plane);
        self
    }
}

pub fn bend(values: &mut [f32]) {
    for value in values {
        *value *= 0.5 * (1.0 + error(*value * std::f32::consts::FRAC_1_SQRT_2));
    }
}

/// The error function, to about seven digits (Abramowitz and Stegun 7.1.26).
fn error(x: f32) -> f32 {
    const PARTS: [f64; 5] = [
        1.061_405_429,
        -1.453_152_027,
        1.421_413_741,
        -0.284_496_736,
        0.254_829_592,
    ];
    let far = f64::from(x.abs());
    let near = 1.0 / (1.0 + 0.327_591_1 * far);
    let sum = PARTS.iter().fold(0.0, |sum, part| (sum + part) * near);
    (1.0 - sum * (-far * far).exp()).copysign(f64::from(x)) as f32
}

/// A window over all channels.
pub struct Filter {
    from: usize,
    to: usize,
    /// Rows and columns of the window.
    kernel: (usize, usize),
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl Filter {
    /// `shape` is that of the weight in the file.
    pub fn read(file: &dyn Source, name: &str, shape: &[usize]) -> PackResult<Self> {
        let kernel = match shape[2..] {
            [high] => (high, 1),
            [high, wide] => (high, wide),
            _ => (1, 1),
        };
        Ok(Self {
            from: shape[1],
            to: shape[0],
            kernel,
            weight: file.get(&format!("{name}.weight"), shape)?,
            bias: file.get(&format!("{name}.bias"), &shape[..1])?,
        })
    }

    /// The same window, for sound whose moments stand beside each other in a row.
    #[must_use]
    pub fn along(mut self) -> Self {
        self.kernel = (self.kernel.1, self.kernel.0);
        self
    }

    /// Looks at every `step`th row, at places that are `spread` apart.
    pub fn run(&self, input: &Map, step: usize, spread: usize) -> Map {
        let (tall, broad) = self.kernel;
        let mut out = Map::new(self.to, input.high.div_ceil(step), input.wide);
        let (wide, high) = (input.wide, out.high);
        // WHY: the public models let a window of eight rows with steps of four start two rows early.
        let above = if step == 1 {
            spread * (tall - 1) / 2
        } else {
            (tall - step) / 2
        };
        let before = spread * (broad - 1) / 2;
        let inner = self.from * tall * broad;
        let tile = (TILE / (inner * wide)).clamp(1, high);
        let gather = |first: usize, count: usize| {
            let mut table = vec![0.0; inner * count * wide];
            for (at, own) in table.chunks_exact_mut(count * wide).enumerate() {
                let (channel, row, column) = (at / (tall * broad), at / broad % tall, at % broad);
                let plane = &input.values[channel * input.plane()..][..input.plane()];
                let shift = column * spread;
                for (number, own) in own.chunks_exact_mut(wide).enumerate() {
                    let place = (first + number) * step + row * spread;
                    let Some(place) = place.checked_sub(above).filter(|at| *at < input.high) else {
                        continue;
                    };
                    let line = &plane[place * wide..(place + 1) * wide];
                    if shift >= before {
                        let skip = (shift - before).min(wide);
                        own[..wide - skip].copy_from_slice(&line[skip..]);
                    } else {
                        let skip = (before - shift).min(wide);
                        own[skip..].copy_from_slice(&line[..wide - skip]);
                    }
                }
            }
            let mut done = vec![0.0; self.to * count * wide];
            let weight = rows(&self.weight, inner);
            multiply(weight, rows(&table, count * wide), 1.0, 0.0, &mut done);
            done
        };
        let plane = out.plane();
        let next = AtomicUsize::new(0);
        let whole = Mutex::new(&mut out.values);
        std::thread::scope(|scope| {
            for _ in 0..threads().min(high.div_ceil(tile)) {
                scope.spawn(|| loop {
                    let first = next.fetch_add(tile, Ordering::Relaxed);
                    if first >= high {
                        break;
                    }
                    let count = tile.min(high - first);
                    let done = gather(first, count);
                    let mut whole = whole.lock().unwrap_or_else(PoisonError::into_inner);
                    let parts = done.chunks_exact(count * wide).zip(&self.bias);
                    for (channel, (part, bias)) in parts.enumerate() {
                        let own = &mut whole[channel * plane + first * wide..][..part.len()];
                        own.iter_mut().zip(part).for_each(|(a, b)| *a = b + bias);
                    }
                });
            }
        });
        out
    }
}

/// Spreads every row over eight rows that stand four further each time.
pub struct Widen {
    from: usize,
    to: usize,
    /// For each channel and row that come out, the weights of the channels that go in.
    weight: Vec<f32>,
    bias: Vec<f32>,
}

const TALL: usize = 8;
const STEP: usize = 4;
const EARLY: usize = 2;

impl Widen {
    pub fn read(file: &dyn Source, name: &str, shape: &[usize]) -> PackResult<Self> {
        let (from, to) = (shape[0], shape[1]);
        Ok(Self {
            from,
            to,
            weight: file.get(&format!("{name}.weight"), shape)?,
            bias: file.get(&format!("{name}.bias"), &[to])?,
        })
    }

    pub fn run(&self, input: &Map, high: usize) -> Map {
        let (plane, wide) = (input.plane(), input.wide);
        let mut out = Map::new(self.to, high, wide);
        let size = out.plane();
        each(&mut out.values, size, |channel, own| {
            own.fill(self.bias[channel]);
            let weight = (0..TALL).flat_map(|row| {
                let at = channel * TALL + row;
                (0..self.from).map(move |from| self.weight[from * self.to * TALL + at])
            });
            let weight: Vec<f32> = weight.collect();
            let mut spread = vec![0.0; TALL * plane];
            let table = rows(&input.values, plane);
            multiply(rows(&weight, self.from), table, 1.0, 0.0, &mut spread);
            for (row, part) in spread.chunks_exact(plane).enumerate() {
                for (number, line) in part.chunks_exact(wide).enumerate() {
                    let place = (number * STEP + row).checked_sub(EARLY);
                    let Some(place) = place.filter(|place| *place < high) else {
                        continue;
                    };
                    let own = &mut own[place * wide..(place + 1) * wide];
                    own.iter_mut().zip(line).for_each(|(a, b)| *a += b);
                }
            }
        });
        out
    }
}

/// Brings numbers that belong together to a usual size, then each channel to its own.
pub struct Level {
    scale: Vec<f32>,
    add: Vec<f32>,
}

impl Level {
    pub fn read(file: &dyn Source, name: &str, size: usize) -> PackResult<Self> {
        Ok(Self {
            scale: file.get(&format!("{name}.weight"), &[size])?,
            add: file.get(&format!("{name}.bias"), &[size])?,
        })
    }

    /// Every row of a map for itself, over all channels.
    pub fn rows(&self, map: &mut Map) {
        let (plane, wide) = (map.plane(), map.wide);
        let mut told = vec![(0.0_f32, 0.0_f32); map.high];
        let count = (map.deep * wide) as f64;
        for (row, told) in told.iter_mut().enumerate() {
            let own = || (0..map.deep).map(|at| &map.values[at * plane + row * wide..][..wide]);
            let sum: f64 = own().flatten().map(|value| f64::from(*value)).sum();
            let mean = sum / count;
            let spread = own()
                .flatten()
                .map(|value| (f64::from(*value) - mean).powi(2));
            let spread = spread.sum::<f64>() / count;
            *told = (mean as f32, 1.0 / (spread as f32 + LEAST).sqrt());
        }
        each(&mut map.values, plane, |channel, own| {
            for (line, (mean, by)) in own.chunks_exact_mut(wide).zip(&told) {
                for value in line {
                    *value = (*value - mean) * by * self.scale[channel] + self.add[channel];
                }
            }
        });
    }

    fn put(&self, line: &mut [f32], mean: f32, by: f32) {
        for (value, (scale, add)) in line.iter_mut().zip(self.scale.iter().zip(&self.add)) {
            *value = (*value - mean) * by * scale + add;
        }
    }

    /// Every word of a text for itself. A word is one line with a number for each channel.
    pub fn words(&self, words: &mut [f32]) {
        let size = self.scale.len();
        each(words, size * 64, |_, words| {
            for word in words.chunks_exact_mut(size) {
                let mean = word.iter().sum::<f32>() / size as f32;
                let spread = word.iter().map(|value| (value - mean).powi(2)).sum::<f32>();
                self.put(word, mean, 1.0 / (spread / size as f32 + LEAST).sqrt());
            }
        });
    }

    /// All words together.
    pub fn text(&self, words: &mut [f32]) {
        let count = words.len() as f64;
        let mean = words.iter().map(|value| f64::from(*value)).sum::<f64>() / count;
        let spread = words.iter().map(|value| (f64::from(*value) - mean).powi(2));
        let by = 1.0 / ((spread.sum::<f64>() / count) as f32 + LEAST).sqrt();
        let size = self.scale.len();
        each(words, size * 64, |_, words| {
            let lines = words.chunks_exact_mut(size);
            lines.for_each(|line| self.put(line, mean as f32, by));
        });
    }
}
