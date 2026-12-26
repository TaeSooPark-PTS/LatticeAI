//! A network that hears one part of a song: three layers that read the song forwards and backwards
//! between dense ones, in the shape of the public Open-Unmix models.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use lattice_pack_sdk::{PackError, PackResult};
use small_model::files::{Source, Tensors};
use small_model::math::{dot, multiply, rows};

use crate::torch::Saved;
use crate::waves::{Wave, BINS, CHANNELS};

const LEAST: f32 = 1e-5;
/// Moments whose share of the input is worked out together.
const PIECE: usize = 256;

fn wrong(text: impl Into<String>) -> PackError {
    PackError::invalid(text).at("/model")
}

/// Brings each number to a usual size, with what was seen while learning.
struct Even {
    scale: Vec<f32>,
    add: Vec<f32>,
}

impl Even {
    fn read(file: &dyn Source, name: &str, size: usize) -> PackResult<Self> {
        let get = |part: &str| file.get(&format!("{name}.{part}"), &[size]);
        let (weight, bias) = (get("weight")?, get("bias")?);
        let (mean, spread) = (get("running_mean")?, get("running_var")?);
        let scale: Vec<f32> = weight
            .iter()
            .zip(&spread)
            .map(|(weight, spread)| weight / (spread.max(0.0) + LEAST).sqrt())
            .collect();
        let add = bias.iter().zip(&mean).zip(&scale);
        let add = add.map(|((bias, mean), scale)| bias - mean * scale);
        Ok(Self {
            add: add.collect(),
            scale,
        })
    }

    fn apply(&self, values: &mut [f32]) {
        for row in values.chunks_exact_mut(self.scale.len()) {
            let parts = row.iter_mut().zip(&self.scale).zip(&self.add);
            parts.for_each(|((value, scale), add)| *value = *value * scale + add);
        }
    }
}

/// One direction of one layer. What it keeps from moment to moment goes through four gates.
struct Way {
    input: Vec<f32>,
    before: Vec<f32>,
    add: Vec<f32>,
    size: usize,
    back: bool,
}

impl Way {
    fn read(
        file: &dyn Source,
        layer: usize,
        back: bool,
        from: usize,
        size: usize,
    ) -> PackResult<Self> {
        let end = if back { "_reverse" } else { "" };
        let get =
            |part: &str, shape: &[usize]| file.get(&format!("lstm.{part}_l{layer}{end}"), shape);
        let add = get("bias_ih", &[4 * size])?;
        let more = get("bias_hh", &[4 * size])?;
        Ok(Self {
            input: get("weight_ih", &[4 * size, from])?,
            before: get("weight_hh", &[4 * size, size])?,
            add: add.iter().zip(&more).map(|(a, b)| a + b).collect(),
            size,
            back,
        })
    }

    /// Reads all moments and writes what it knew after each.
    fn read_song(&self, song: &[f32], from: usize, work: &Work, out: &mut [f32]) {
        let (size, count) = (self.size, song.len() / from);
        let mut inner = vec![0.0; size];
        let mut last = vec![0.0; size];
        let mut gates = vec![0.0; PIECE * 4 * size];
        let parts = count.div_ceil(PIECE);
        for part in 0..parts {
            if work.stop.load(Ordering::Relaxed) {
                return;
            }
            let part = if self.back { parts - 1 - part } else { part };
            let own = part * PIECE..((part + 1) * PIECE).min(count);
            let gates = &mut gates[..own.len() * 4 * size];
            let song = rows(&song[own.start * from..own.end * from], from);
            multiply(song, rows(&self.input, from).turned(), 1.0, 0.0, gates);
            for number in 0..own.len() {
                let number = if self.back {
                    own.len() - 1 - number
                } else {
                    number
                };
                let gates = &mut gates[number * 4 * size..(number + 1) * 4 * size];
                let weights = self.before.chunks_exact(size).zip(&self.add);
                for (gate, (weights, add)) in gates.iter_mut().zip(weights) {
                    *gate += add + dot(weights, &last);
                }
                let (enter, rest) = gates.split_at(size);
                let (forget, rest) = rest.split_at(size);
                let (new, leave) = rest.split_at(size);
                for at in 0..size {
                    inner[at] = open(forget[at]) * inner[at] + open(enter[at]) * new[at].tanh();
                    last[at] = open(leave[at]) * inner[at].tanh();
                }
                let moment = own.start + number;
                out[moment * size..(moment + 1) * size].copy_from_slice(&last);
            }
            work.done.fetch_add(own.len(), Ordering::Relaxed);
        }
    }
}

fn open(value: f32) -> f32 {
    1.0 / (1.0 + (-value).exp())
}

/// How far the work is, and whether anyone still wants it.
#[derive(Default)]
pub struct Work {
    pub done: AtomicUsize,
    pub stop: AtomicBool,
}

/// The network for one part.
pub struct Net {
    lowest: usize,
    hidden: usize,
    shift: Vec<f32>,
    stretch: Vec<f32>,
    first: Vec<f32>,
    first_even: Even,
    layers: Vec<Vec<Way>>,
    second: Vec<f32>,
    second_even: Even,
    third: Vec<f32>,
    third_even: Even,
    out_scale: Vec<f32>,
    out_add: Vec<f32>,
}

impl Net {
    pub fn open(bytes: &[u8]) -> PackResult<Self> {
        if Saved::is(bytes) {
            let file = Saved::read(bytes)?;
            return Self::read(&file, |name| file.shape(name));
        }
        let file = Tensors::read(&[bytes])?;
        Self::read(&file, |name| file.shape(name))
    }

    fn read<'a>(
        file: &dyn Source,
        shape: impl Fn(&str) -> Option<&'a [usize]>,
    ) -> PackResult<Self> {
        let (Some([hidden, wide]), Some([lowest])) = (shape("fc1.weight"), shape("input_mean"))
        else {
            return Err(wrong("this is not a model that takes songs apart"));
        };
        let (hidden, lowest) = (*hidden, *lowest);
        if !(2..=4_096).contains(&hidden) || !(1..=BINS).contains(&lowest) {
            return Err(wrong("the size of this model is not known"));
        }
        if *wide != lowest * CHANNELS || shape("output_mean") != Some(&[BINS]) {
            return Err(wrong(
                "the model must be for stereo sound in pieces of 4,096 samples",
            ));
        }
        let ways: &[bool] = if file.has("lstm.weight_ih_l0_reverse") {
            &[false, true]
        } else {
            &[false]
        };
        let size = hidden / ways.len();
        let mut layers = Vec::new();
        while layers.len() < 8 && file.has(&format!("lstm.weight_ih_l{}", layers.len())) {
            let from = if layers.is_empty() {
                hidden
            } else {
                size * ways.len()
            };
            let way = |back: &bool| Way::read(file, layers.len(), *back, from, size);
            let layer: Vec<Way> = ways.iter().map(way).collect::<PackResult<_>>()?;
            layers.push(layer);
        }
        if layers.is_empty() {
            return Err(wrong("the model has no layers that listen"));
        }
        let all = BINS * CHANNELS;
        Ok(Self {
            lowest,
            hidden,
            shift: file.get("input_mean", &[lowest])?,
            stretch: file.get("input_scale", &[lowest])?,
            first: file.get("fc1.weight", &[hidden, *wide])?,
            first_even: Even::read(file, "bn1", hidden)?,
            second: file.get("fc2.weight", &[hidden, hidden + size * ways.len()])?,
            second_even: Even::read(file, "bn2", hidden)?,
            third: file.get("fc3.weight", &[all, hidden])?,
            third_even: Even::read(file, "bn3", all)?,
            out_scale: file.get("output_scale", &[BINS])?,
            out_add: file.get("output_mean", &[BINS])?,
            layers,
        })
    }

    pub fn weights(&self) -> usize {
        let ways = self.layers.iter().flatten();
        let ways = ways.map(|way| way.input.len() + way.before.len() + way.add.len());
        self.first.len() + self.second.len() + self.third.len() + ways.sum::<usize>()
    }

    /// Steps that [`listen`](Self::listen) counts for each piece of the song.
    pub fn steps(&self) -> usize {
        self.layers.iter().map(Vec::len).sum()
    }

    /// The first dense layer, for some pieces of the song.
    pub fn take_in(&self, loud: &[f32]) -> Vec<f32> {
        let mut input = Vec::with_capacity(loud.len() / BINS * self.lowest);
        for channel in loud.as_chunks::<BINS>().0 {
            let scales = self.shift.iter().zip(&self.stretch);
            let values = channel.iter().zip(scales);
            input.extend(values.map(|(value, (shift, stretch))| (value + shift) * stretch));
        }
        let wide = self.lowest * CHANNELS;
        let mut out = vec![0.0; input.len() / wide * self.hidden];
        let first = rows(&self.first, wide).turned();
        multiply(rows(&input, wide), first, 1.0, 0.0, &mut out);
        self.first_even.apply(&mut out);
        out.iter_mut().for_each(|value| *value = value.tanh());
        out
    }

    /// Reads the whole song, and says for each piece what the last layer needs.
    pub fn listen(&self, song: &[f32], work: &Work) -> Vec<f32> {
        let count = song.len() / self.hidden;
        let mut now = song.to_vec();
        for layer in &self.layers {
            let from = now.len() / count;
            let mut ways: Vec<Vec<f32>> = layer
                .iter()
                .map(|way| vec![0.0; count * way.size])
                .collect();
            std::thread::scope(|scope| {
                for (way, out) in layer.iter().zip(&mut ways) {
                    let now = &now;
                    scope.spawn(move || way.read_song(now, from, work, out));
                }
            });
            now = beside(&ways.iter().map(|way| &way[..]).collect::<Vec<_>>(), count);
        }
        let both = beside(&[song, &now], count);
        let mut out = vec![0.0; count * self.hidden];
        let wide = both.len() / count;
        let second = rows(&self.second, wide).turned();
        multiply(rows(&both, wide), second, 1.0, 0.0, &mut out);
        self.second_even.apply(&mut out);
        out.iter_mut().for_each(|value| *value = value.max(0.0));
        out
    }

    /// How loud this part is in some pieces of the song, out of what [`listen`](Self::listen) said.
    pub fn loudness(&self, heard: &[f32], loud: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; loud.len()];
        let third = rows(&self.third, self.hidden).turned();
        multiply(rows(heard, self.hidden), third, 1.0, 0.0, &mut out);
        self.third_even.apply(&mut out);
        for (channel, loud) in out
            .as_chunks_mut::<BINS>()
            .0
            .iter_mut()
            .zip(loud.as_chunks::<BINS>().0)
        {
            for at in 0..BINS {
                let share = channel[at] * self.out_scale[at] + self.out_add[at];
                channel[at] = share.max(0.0) * loud[at];
            }
        }
        out
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }
}

/// Rows of several tables put next to each other.
fn beside(tables: &[&[f32]], count: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(tables.iter().map(|table| table.len()).sum());
    for row in 0..count {
        for table in tables {
            let width = table.len() / count;
            out.extend_from_slice(&table[row * width..(row + 1) * width]);
        }
    }
    out
}

pub fn loud(waves: &[Wave]) -> Vec<f32> {
    waves.iter().map(|wave| wave.norm()).collect()
}
