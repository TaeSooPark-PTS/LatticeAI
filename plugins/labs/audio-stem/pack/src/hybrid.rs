//! A network that takes a song apart into four parts at once, in the shape of the public HTDemucs
//! models. It hears the song as frequencies and as samples, and both tell each other what they hear.

use std::f64::consts::PI;
use std::sync::Arc;

use lattice_pack_sdk::{PackError, PackResult};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use small_model::files::{Source, Tensors};
use small_model::math::{multiply, rows, softmax};

use crate::layers::{bend, each, Filter, Level, Map, Widen};
use crate::torch::Saved;

/// Samples that the network hears at once, 7.8 seconds.
pub const HEARD: usize = 343_980;
/// Parts in the order in which the network tells them.
pub const PARTS: usize = 4;
const CHANNELS: usize = 2;
const SIZE: usize = 4_096;
const HOP: usize = 1_024;
const BINS: usize = SIZE / 2;
const MOMENTS: usize = HEARD.div_ceil(HOP);
/// Samples before the first piece of frequencies begins to count.
const EARLY: usize = 1_536;
const DEPTH: usize = 4;
const STEP: usize = 4;
const HEADS: usize = 8;
const LAYERS: usize = 5;
const LEAST: f32 = 1e-5;

fn wrong(text: impl Into<String>) -> PackError {
    PackError::invalid(text).at("/model")
}

/// Small windows that hear what comes shortly before and after.
struct Near {
    narrow: Filter,
    first: Level,
    back: Filter,
    second: Level,
    scale: Vec<f32>,
}

impl Near {
    fn read(file: &dyn Source, name: &str, deep: usize, own: bool) -> PackResult<Vec<Self>> {
        let small = deep / 8;
        let one = |layer: usize| {
            let name = format!("{name}.dconv.layers.{layer}");
            let narrow = Filter::read(file, &format!("{name}.0"), &[small, deep, 3])?;
            Ok(Self {
                narrow: if own { narrow } else { narrow.along() },
                first: Level::read(file, &format!("{name}.1"), small)?,
                back: Filter::read(file, &format!("{name}.3"), &[2 * deep, small, 1])?,
                second: Level::read(file, &format!("{name}.4"), 2 * deep)?,
                scale: file.get(&format!("{name}.6.scale"), &[deep])?,
            })
        };
        (0..2).map(one).collect()
    }

    fn run(&self, map: &mut Map, spread: usize, own: bool) {
        // WHY: samples stand in rows, and a level is found over all of them.
        let level = |level: &Level, map: &mut Map| {
            if own {
                std::mem::swap(&mut map.high, &mut map.wide);
                level.rows(map);
                std::mem::swap(&mut map.high, &mut map.wide);
            } else {
                level.rows(map);
            }
        };
        let mut now = self.narrow.run(map, 1, spread);
        level(&self.first, &mut now);
        let mut now = self.back.run(&now.bent(), 1, 1);
        level(&self.second, &mut now);
        let now = now.gated();
        let plane = now.plane();
        each(&mut map.values, plane, |channel, own| {
            let new = &now.values[channel * plane..(channel + 1) * plane];
            let scale = self.scale[channel];
            own.iter_mut().zip(new).for_each(|(a, b)| *a += b * scale);
        });
    }
}

struct Down {
    first: Filter,
    near: Vec<Near>,
    second: Filter,
    own: bool,
}

struct Up {
    first: Filter,
    near: Vec<Near>,
    second: Widen,
    own: bool,
}

/// Shape of a window in the file. Those over samples have one side less.
fn shape(to: usize, from: usize, tall: usize, broad: usize, own: bool) -> Vec<usize> {
    let mut shape = vec![to, from, tall, broad];
    shape.truncate(if own { 3 } else { 4 });
    shape
}

impl Down {
    fn read(file: &dyn Source, name: &str, sizes: [usize; 2], own: bool) -> PackResult<Self> {
        let [from, to] = sizes;
        let filter =
            |part: &str, shape: &[usize]| Filter::read(file, &format!("{name}.{part}"), shape);
        Ok(Self {
            first: filter("conv", &shape(to, from, 8, 1, own))?,
            near: Near::read(file, name, to, own)?,
            second: filter("rewrite", &shape(2 * to, to, 1, 1, own))?,
            own,
        })
    }

    fn run(&self, map: &Map) -> Map {
        let mut now = self.first.run(map, STEP, 1).bent();
        for (at, near) in self.near.iter().enumerate() {
            near.run(&mut now, 1 << at, self.own);
        }
        self.second.run(&now, 1, 1).gated()
    }
}

impl Up {
    fn read(file: &dyn Source, name: &str, sizes: [usize; 2], own: bool) -> PackResult<Self> {
        let [from, to] = sizes;
        let first = Filter::read(
            file,
            &format!("{name}.rewrite"),
            &shape(2 * from, from, 3, 3, own),
        )?;
        let second = shape(from, to, 8, 1, own);
        Ok(Self {
            first,
            near: Near::read(file, name, from, own)?,
            second: Widen::read(file, &format!("{name}.conv_tr"), &second)?,
            own,
        })
    }

    fn run(&self, mut map: Map, before: &Map, high: usize) -> Map {
        map.add(before);
        let mut now = self.first.run(&map, 1, 1).gated();
        for (at, near) in self.near.iter().enumerate() {
            near.run(&mut now, 1 << at, self.own);
        }
        self.second.run(&now, high)
    }
}

/// A dense layer.
struct Dense {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl Dense {
    fn read(file: &dyn Source, name: &str, to: usize, from: usize) -> PackResult<Self> {
        Ok(Self {
            weight: file.get(&format!("{name}.weight"), &[to, from])?,
            bias: file.get(&format!("{name}.bias"), &[to])?,
        })
    }

    fn run(&self, words: &[f32]) -> Vec<f32> {
        let to = self.bias.len();
        let from = self.weight.len() / to;
        let mut out = vec![0.0; words.len() / from * to];
        each(&mut out, to * 256, |at, out| {
            let words = &words[at * from * 256..][..out.len() / to * from];
            let weight = rows(&self.weight, from).turned();
            multiply(rows(words, from), weight, 1.0, 0.0, out);
            for line in out.chunks_exact_mut(to) {
                line.iter_mut().zip(&self.bias).for_each(|(a, b)| *a += b);
            }
        });
        out
    }
}

/// Words that look at each other, or at the words of the other way of hearing.
struct Look {
    /// Numbers of one word.
    word: usize,
    ask: Level,
    /// Only for the words of the other way.
    told: Option<Level>,
    before: Level,
    sides: [Dense; 3],
    join: Dense,
    wide: Dense,
    narrow: Dense,
    scales: [Vec<f32>; 2],
    after: Level,
}

impl Look {
    fn read(file: &dyn Source, name: &str, word: usize, other: bool) -> PackResult<Self> {
        let at = |part: &str| format!("{name}.{part}");
        let level = |part: &str| Level::read(file, &at(part), word);
        let look = at(if other { "cross_attn" } else { "self_attn" });
        let weight = file.get(&format!("{look}.in_proj_weight"), &[3 * word, word])?;
        let bias = file.get(&format!("{look}.in_proj_bias"), &[3 * word])?;
        let side = |at: usize| Dense {
            weight: weight[at * word * word..(at + 1) * word * word].to_vec(),
            bias: bias[at * word..(at + 1) * word].to_vec(),
        };
        Ok(Self {
            word,
            ask: level("norm1")?,
            told: other.then(|| level("norm2")).transpose()?,
            before: level(if other { "norm3" } else { "norm2" })?,
            sides: [side(0), side(1), side(2)],
            join: Dense::read(file, &format!("{look}.out_proj"), word, word)?,
            wide: Dense::read(file, &at("linear1"), 4 * word, word)?,
            narrow: Dense::read(file, &at("linear2"), word, 4 * word)?,
            scales: [
                file.get(&at("gamma_1.scale"), &[word])?,
                file.get(&at("gamma_2.scale"), &[word])?,
            ],
            after: level("norm_out")?,
        })
    }

    fn look(&self, ask: &[f32], told: &[f32]) -> Vec<f32> {
        let word = self.word;
        let size = word / HEADS;
        let [ask, key, value] = [
            self.sides[0].run(ask),
            self.sides[1].run(told),
            self.sides[2].run(told),
        ];
        let part = |words: &[f32], head: usize| -> Vec<f32> {
            let lines = words.chunks_exact(word);
            lines
                .flat_map(|line| &line[head * size..(head + 1) * size])
                .copied()
                .collect()
        };
        let (many, others) = (ask.len() / word, key.len() / word);
        let mut found = vec![0.0; ask.len()];
        each(&mut found, many * size, |head, found| {
            let [ask, key, value] = [&ask, &key, &value].map(|words| part(words, head));
            let mut shares = vec![0.0; many.min(256) * others];
            for (ask, found) in ask.chunks(256 * size).zip(found.chunks_mut(256 * size)) {
                let shares = &mut shares[..ask.len() / size * others];
                let scale = 1.0 / (size as f32).sqrt();
                let key = rows(&key, size).turned();
                multiply(rows(ask, size), key, scale, 0.0, shares);
                shares.chunks_exact_mut(others).for_each(softmax);
                multiply(rows(shares, others), rows(&value, size), 1.0, 0.0, found);
            }
        });
        let mut words = vec![0.0; ask.len()];
        each(&mut words, word, |at, own| {
            for (head, own) in own.chunks_exact_mut(size).enumerate() {
                own.copy_from_slice(&found[(head * many + at) * size..][..size]);
            }
        });
        self.join.run(&words)
    }

    fn run(&self, words: &[f32], other: &[f32]) -> Vec<f32> {
        let size = self.word;
        let add = |words: &mut [f32], new: &[f32], scale: &[f32]| {
            for (word, new) in words.chunks_exact_mut(size).zip(new.chunks_exact(size)) {
                let parts = word.iter_mut().zip(new).zip(scale);
                parts.for_each(|((word, new), scale)| *word += new * scale);
            }
        };
        let mut ask = words.to_vec();
        self.ask.words(&mut ask);
        let found = match &self.told {
            Some(level) => {
                let mut told = other.to_vec();
                level.words(&mut told);
                self.look(&ask, &told)
            }
            None => self.look(&ask, &ask),
        };
        let mut words = words.to_vec();
        add(&mut words, &found, &self.scales[0]);
        let mut now = words.clone();
        self.before.words(&mut now);
        let mut now = self.wide.run(&now);
        each(&mut now, 1 << 16, |_, part| bend(part));
        add(&mut words, &self.narrow.run(&now), &self.scales[1]);
        self.after.text(&mut words);
        words
    }
}

/// One of the two ways to hear.
struct Way {
    word: usize,
    down: Vec<Down>,
    enter: Filter,
    first: Level,
    looks: Vec<Look>,
    leave: Filter,
    up: Vec<Up>,
}

impl Way {
    /// Names in the file end in `_t` or begin with `t` for the way that hears samples.
    fn read(file: &dyn Source, [base, word]: [usize; 2], own: bool) -> PackResult<Self> {
        let (begin, end) = if own { ("t", "_t") } else { ("", "") };
        let sound = if own { CHANNELS } else { 2 * CHANNELS };
        let size = |at: usize| base << at;
        let deep = size(DEPTH - 1);
        let down = |at: usize| {
            let from = if at == 0 { sound } else { size(at - 1) };
            Down::read(file, &format!("{begin}encoder.{at}"), [from, size(at)], own)
        };
        let up = |at: usize| {
            let from = size(DEPTH - 1 - at);
            let to = if at + 1 == DEPTH {
                PARTS * sound
            } else {
                from / 2
            };
            Up::read(file, &format!("{begin}decoder.{at}"), [from, to], own)
        };
        let look = |at: usize| {
            let name = format!("crosstransformer.layers{end}.{at}");
            Look::read(file, &name, word, at % 2 == 1)
        };
        let change = |name: &str, to: usize, from: usize| {
            Filter::read(file, &format!("{name}{end}"), &[to, from, 1])
        };
        Ok(Self {
            word,
            down: (0..DEPTH).map(down).collect::<PackResult<_>>()?,
            enter: change("channel_upsampler", word, deep)?,
            first: Level::read(file, &format!("crosstransformer.norm_in{end}"), word)?,
            looks: (0..LAYERS).map(look).collect::<PackResult<_>>()?,
            leave: change("channel_downsampler", deep, word)?,
            up: (0..DEPTH).map(up).collect::<PackResult<_>>()?,
        })
    }

    /// Words out of a map, moment after moment, each with a number for its place.
    fn words(&self, map: &Map, place: impl Fn(usize, usize) -> [f64; 2]) -> Vec<f32> {
        let map = self.enter.run(map, 1, 1);
        let mut words = vec![0.0; map.values.len()];
        let plane = map.plane();
        for (at, word) in words.chunks_exact_mut(self.word).enumerate() {
            let from = at % map.high * map.wide + at / map.high;
            for (channel, value) in word.iter_mut().enumerate() {
                *value = map.values[channel * plane + from];
            }
        }
        self.first.words(&mut words);
        for (at, word) in words.chunks_exact_mut(self.word).enumerate() {
            let place = place(at / map.high, at % map.high);
            mark(word, place, map.high > 1);
        }
        words
    }

    fn back(&self, words: &[f32], high: usize, wide: usize) -> Map {
        let mut map = Map::new(self.word, high, wide);
        let plane = map.plane();
        for (at, word) in words.chunks_exact(self.word).enumerate() {
            let to = at % high * wide + at / high;
            for (channel, value) in word.iter().enumerate() {
                map.values[channel * plane + to] = *value;
            }
        }
        self.leave.run(&map, 1, 1)
    }
}

/// Adds waves of many lengths that tell a word where it stands: in a song, or in moment and pitch.
fn mark(word: &mut [f32], [first, second]: [f64; 2], both: bool) {
    let half = word.len() / 2;
    if both {
        let quarter = half / 2;
        for at in 0..quarter {
            let speed = (-(10_000_f64.ln()) * (2 * at) as f64 / half as f64).exp();
            for (start, place) in [(0, first), (half, second)] {
                let (sin, cos) = (place * speed).sin_cos();
                word[start + 2 * at] += sin as f32;
                word[start + 2 * at + 1] += cos as f32;
            }
        }
        return;
    }
    for at in 0..half {
        let speed = 10_000_f64.powf(-(at as f64) / (half - 1) as f64);
        let (sin, cos) = (first * speed).sin_cos();
        word[at] += cos as f32;
        word[half + at] += sin as f32;
    }
}

/// The network for all parts.
pub struct Hybrid {
    waves: Way,
    samples: Way,
    pitch: Vec<f32>,
    weights: usize,
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
}

/// Mean and one part of the spread, as the network was taught with.
fn usual(values: &[f32]) -> (f32, f32) {
    let count = values.len() as f64;
    let mean = values.iter().map(|value| f64::from(*value)).sum::<f64>() / count;
    let spread = values
        .iter()
        .map(|value| (f64::from(*value) - mean).powi(2));
    (
        mean as f32,
        (spread.sum::<f64>() / (count - 1.0)).sqrt() as f32,
    )
}

impl Hybrid {
    /// Reads a file, or nothing if it holds a network of another kind.
    pub fn open(bytes: &[u8]) -> PackResult<Option<Self>> {
        if Saved::is(bytes) {
            let file = Saved::read(bytes)?;
            let known = Self::is(&file);
            return known
                .then(|| Self::read(&file, |name| file.shape(name), file.count()))
                .transpose();
        }
        let file = Tensors::read(&[bytes])?;
        let sizes = file.names().filter_map(|name| file.shape(name));
        let count = sizes.map(|shape| shape.iter().product::<usize>()).sum();
        Self::is(&file)
            .then(|| Self::read(&file, |name| file.shape(name), count))
            .transpose()
    }

    /// Whether a file holds such a network, by the names in it.
    pub fn is(file: &dyn Source) -> bool {
        file.has("tencoder.0.conv.weight") && file.has("crosstransformer.norm_in.weight")
    }

    pub fn read<'a>(
        file: &dyn Source,
        shape: impl Fn(&str) -> Option<&'a [usize]>,
        weights: usize,
    ) -> PackResult<Self> {
        let first = shape("encoder.0.conv.weight");
        let Some([base, 4, 8, 1]) = first else {
            return Err(wrong("the size of this model is not known"));
        };
        let word = shape("crosstransformer.norm_in.weight");
        let Some([word]) = word.filter(|size| (1..=256).any(|part| **size == [HEADS * part * 2]))
        else {
            return Err(wrong("the size of the words of this model is not known"));
        };
        let sizes = [*base, *word];
        let parts = shape("tdecoder.3.conv_tr.bias");
        let known = base.is_multiple_of(8) && (8..=256).contains(base);
        if !known || parts != Some(&[PARTS * CHANNELS]) || file.has("encoder.4.conv.weight") {
            return Err(wrong(
                "only models for four parts with four steps are known",
            ));
        }
        let turn = 2.0 * PI / SIZE as f64;
        let window = |at: usize| (0.5 - 0.5 * (turn * at as f64).cos()) as f32;
        let mut plan = FftPlanner::new();
        Ok(Self {
            waves: Way::read(file, sizes, false)?,
            samples: Way::read(file, sizes, true)?,
            pitch: file.get("freq_emb.embedding.weight", &[BINS / STEP, *base])?,
            weights,
            window: (0..SIZE).map(window).collect(),
            forward: plan.plan_fft_forward(SIZE),
            back: plan.plan_fft_inverse(SIZE),
        })
    }

    pub fn weights(&self) -> usize {
        self.weights
    }

    /// Frequencies of both channels, their two sides as channels of their own.
    fn frequencies(&self, sound: &Map) -> Map {
        let mut out = Map::new(2 * CHANNELS, BINS, MOMENTS);
        let plane = out.plane();
        each(&mut out.values, 2 * plane, |channel, out| {
            let (real, other) = out.split_at_mut(plane);
            let sound = &sound.values[channel * HEARD..(channel + 1) * HEARD];
            let mut buffer = vec![Complex::default(); SIZE];
            for moment in 0..MOMENTS {
                for (at, own) in buffer.iter_mut().enumerate() {
                    let place = moment * HOP + at;
                    let place = if place < EARLY {
                        EARLY - place
                    } else if place - EARLY < HEARD {
                        place - EARLY
                    } else {
                        2 * (HEARD - 1) - (place - EARLY)
                    };
                    *own = Complex::new(sound[place] * self.window[at] / 64.0, 0.0);
                }
                self.forward.process(&mut buffer);
                for (bin, wave) in buffer[..BINS].iter().enumerate() {
                    real[bin * MOMENTS + moment] = wave.re;
                    other[bin * MOMENTS + moment] = wave.im;
                }
            }
        });
        out
    }

    /// Adds what frequencies sound like to samples.
    fn sound(&self, waves: &Map, (mean, spread): (f32, f32), out: &mut [f32]) {
        let plane = waves.plane();
        each(out, HEARD, |channel, out| {
            let own = &waves.values[2 * channel * plane..][..2 * plane];
            let (real, other) = own.split_at(plane);
            let mut buffer = vec![Complex::default(); SIZE];
            for moment in 0..MOMENTS {
                buffer[HALF] = Complex::default();
                for bin in 0..BINS {
                    let at = bin * MOMENTS + moment;
                    let wave =
                        Complex::new(real[at], other[at]) * spread + Complex::new(mean, mean);
                    buffer[bin] = wave;
                    if bin > 0 {
                        buffer[SIZE - bin] = wave.conj();
                    }
                }
                buffer[0].im = 0.0;
                self.back.process(&mut buffer);
                for (at, wave) in buffer.iter().enumerate() {
                    let place = (moment * HOP + at).checked_sub(EARLY);
                    if let Some(sample) = place.and_then(|place| out.get_mut(place)) {
                        // WHY: windows that move by a quarter of themselves add up to 1.5 when squared.
                        *sample += wave.re * self.window[at] / (64.0 * 1.5);
                    }
                }
            }
        });
    }

    /// Takes 7.8 seconds of both channels apart. Every part comes with its channels one after the
    /// other.
    pub fn part(&self, sound: Vec<f32>) -> Vec<f32> {
        let mut now = Map {
            deep: CHANNELS,
            high: HEARD,
            wide: 1,
            values: sound,
        };
        let mut waves = self.frequencies(&now);
        let (loud, bright) = (usual(&now.values), usual(&waves.values));
        for (map, (mean, spread)) in [(&mut now, loud), (&mut waves, bright)] {
            let plane = map.plane();
            each(&mut map.values, plane, |_, own| {
                for value in own {
                    *value = (*value - mean) / (LEAST + spread);
                }
            });
        }
        let (mut kept, mut kept_waves) = (Vec::new(), Vec::new());
        for (at, (down, down_waves)) in self.samples.down.iter().zip(&self.waves.down).enumerate() {
            let next = down.run(&now);
            kept.push((std::mem::replace(&mut now, next.clone()).high, next));
            let mut next = down_waves.run(&waves);
            if at == 0 {
                self.mark_pitch(&mut next);
            }
            kept_waves.push((std::mem::replace(&mut waves, next.clone()).high, next));
        }
        let (high, wide) = (waves.high, waves.wide);
        let mut words = self
            .waves
            .words(&waves, |moment, pitch| [moment as f64, pitch as f64]);
        let turned = Map {
            high: 1,
            wide: now.high,
            ..now
        };
        let mut others = self
            .samples
            .words(&turned, |moment, _| [moment as f64, 0.0]);
        let long = turned.wide;
        for (look, other) in self.waves.looks.iter().zip(&self.samples.looks) {
            let next = look.run(&words, &others);
            others = other.run(&others, &words);
            words = next;
        }
        waves = self.waves.back(&words, high, wide);
        now = self.samples.back(&others, long, 1);
        for (at, (up, up_waves)) in self.samples.up.iter().zip(&self.waves.up).enumerate() {
            let last = at + 1 == DEPTH;
            for (map, kept, up) in [
                (&mut now, &mut kept, up),
                (&mut waves, &mut kept_waves, up_waves),
            ] {
                if let Some((high, before)) = kept.pop() {
                    let next = up.run(std::mem::replace(map, Map::new(0, 0, 0)), &before, high);
                    *map = if last { next } else { next.bent() };
                }
            }
        }
        let mut out = now.values;
        out.iter_mut()
            .for_each(|value| *value = *value * loud.1 + loud.0);
        self.sound(&waves, bright, &mut out);
        out
    }

    fn mark_pitch(&self, map: &mut Map) {
        let (plane, wide, deep) = (map.plane(), map.wide, map.deep);
        each(&mut map.values, plane, |channel, own| {
            for (row, line) in own.chunks_exact_mut(wide).enumerate() {
                let own = 2.0 * self.pitch[row * deep + channel];
                line.iter_mut().for_each(|value| *value += own);
            }
        });
    }
}

const HALF: usize = SIZE / 2;
