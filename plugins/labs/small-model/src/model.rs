//! The model: words in, layers, words out. The layers can run in parts, on several computers.

use std::collections::BTreeMap;
use std::ops::Range;

use lattice_pack_sdk::PackResult;

use crate::config::Config;
use crate::files::{Named, Source};
use crate::linear::{Kept, Linear, Quarter};
use crate::math::{multiply, rows, softmax, Dice, Rope};

pub const PARTS: [&str; 7] = [
    "self_attn.q_proj",
    "self_attn.k_proj",
    "self_attn.v_proj",
    "self_attn.o_proj",
    "mlp.gate_proj",
    "mlp.up_proj",
    "mlp.down_proj",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// In the order of [`PARTS`].
    pub parts: [Linear; 7],
    pub before: Vec<f32>,
    pub between: Vec<f32>,
}

impl Layer {
    fn absent() -> Self {
        Self {
            parts: std::array::from_fn(|_| Linear::new(Vec::new(), None, 1)),
            before: Vec::new(),
            between: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub config: Config,
    pub words: Vec<f32>,
    pub layers: Vec<Layer>,
    pub last: Vec<f32>,
    /// Absent when the words come out through the table they go in through.
    pub out: Option<Vec<f32>>,
}

/// Where a word stands: its place in the text, and the word that it follows, counted from the
/// first one after those that the cache keeps. Without one it follows only the kept ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub position: usize,
    pub after: Option<usize>,
}

/// One text after another, from `start`.
pub fn line(start: usize, count: usize) -> Vec<Step> {
    (0..count)
        .map(|at| Step {
            position: start + at,
            after: at.checked_sub(1),
        })
        .collect()
}

/// Keys and values of the words of before, for each layer and each group of heads.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    layers: BTreeMap<usize, Vec<[Vec<f32>; 2]>>,
    /// Words that count for all that follow.
    kept: usize,
    /// Words after those, which count only for the ones that follow them.
    loose: Vec<Step>,
}

impl Cache {
    pub fn len(&self) -> usize {
        self.kept
    }

    pub fn is_empty(&self) -> bool {
        self.kept == 0
    }

    /// Words since the last time that it kept some.
    pub fn loose(&self) -> usize {
        self.loose.len()
    }

    /// Keeps these of the words since the last time, in this order, and forgets the others.
    pub fn keep(&mut self, chosen: &[usize], head: usize) {
        for groups in self.layers.values_mut() {
            for side in groups.iter_mut().flatten() {
                for (at, from) in chosen.iter().enumerate() {
                    let start = (self.kept + from) * head;
                    side.copy_within(start..start + head, (self.kept + at) * head);
                }
                side.truncate((self.kept + chosen.len()) * head);
            }
        }
        self.kept += chosen.len();
        self.loose.clear();
    }

    /// The kept keys and values of a layer, one row for each word with all groups in it.
    pub fn rows(&self, layer: usize, head: usize) -> [Vec<f32>; 2] {
        let groups = self.layers.get(&layer);
        [0, 1].map(|side| {
            (0..self.kept)
                .flat_map(|word| {
                    let groups = groups.into_iter().flatten();
                    groups.flat_map(move |both| &both[side][word * head..(word + 1) * head])
                })
                .copied()
                .collect()
        })
    }

    /// Takes the keys and values of a layer that ran elsewhere.
    pub fn fill(&mut self, layer: usize, rows: &[Vec<f32>; 2], (groups, head): (usize, usize)) {
        let known = (0..groups)
            .map(|group| [0, 1].map(|side: usize| head_of(&rows[side], groups, head, group)));
        self.layers.insert(layer, known.collect());
        self.kept = rows[0].len() / (groups * head);
        self.loose.clear();
    }

    /// Goes back to the first words.
    pub fn shorten(&mut self, count: usize, head: usize) {
        for side in self.layers.values_mut().flatten().flatten() {
            side.truncate(count * head);
        }
        self.kept = self.kept.min(count);
        self.loose.clear();
    }
}

pub fn scaled(x: &[f32], sizes: &[f32], eps: f32) -> Vec<f32> {
    let mut y = x.to_vec();
    for row in y.chunks_mut(sizes.len()) {
        let mean = row.iter().map(|value| value * value).sum::<f32>() / sizes.len() as f32;
        let part = 1.0 / (mean + eps).sqrt();
        row.iter_mut()
            .zip(sizes)
            .for_each(|(value, size)| *value *= part * size);
    }
    y
}

pub fn sum(mut one: Vec<f32>, other: &[f32]) -> Vec<f32> {
    crate::math::add(&mut one, other, 1.0);
    one
}

/// The feed-forward half of a layer.
pub fn feed(layer: &Layer, x: &[f32]) -> Vec<f32> {
    let [.., gate, up, down] = &layer.parts;
    let mut open = gate.forward(x);
    let up = up.forward(x);
    for (value, up) in open.iter_mut().zip(up) {
        *value = *value / (1.0 + (-*value).exp()) * up;
    }
    down.forward(&open)
}

/// One head out of rows that hold all heads.
pub fn head_of(all: &[f32], heads: usize, head: usize, at: usize) -> Vec<f32> {
    all.chunks(heads * head)
        .flat_map(|row| &row[at * head..(at + 1) * head])
        .copied()
        .collect()
}

impl Model {
    pub fn read(config: Config, tensors: &dyn Source) -> PackResult<Self> {
        let layers = 0..config.layers;
        Self::part(config, tensors, layers, true)
    }

    /// Only some of the layers, with the tables that words go in and out through or without.
    /// The other layers are there but cannot run.
    pub fn part(
        config: Config,
        tensors: &dyn Source,
        chosen: Range<usize>,
        ends: bool,
    ) -> PackResult<Self> {
        let size = &config;
        let sizes = [
            (size.width, size.heads * size.head),
            (size.width, size.groups * size.head),
            (size.width, size.groups * size.head),
            (size.heads * size.head, size.width),
            (size.width, size.inner),
            (size.width, size.inner),
            (size.inner, size.width),
        ];
        let table = |name: &str| tensors.get(name, &[size.vocab, size.width]);
        let mut words = Vec::new();
        if ends {
            words = table("model.embed_tokens.weight")?;
        }
        let mut layers = Vec::with_capacity(size.layers);
        for at in 0..size.layers {
            if !chosen.contains(&at) {
                layers.push(Layer::absent());
                continue;
            }
            let name = |part: &str| format!("model.layers.{at}.{part}.weight");
            let part = |index: usize| -> PackResult<Linear> {
                let (from, to) = sizes[index];
                let weight = tensors.get(&name(PARTS[index]), &[to, from])?;
                let bias = format!("model.layers.{at}.{}.bias", PARTS[index]);
                let bias = (size.bias && index < 3).then(|| tensors.get(&bias, &[to]));
                Ok(Linear::new(weight, bias.transpose()?, from))
            };
            layers.push(Layer {
                parts: [
                    part(0)?,
                    part(1)?,
                    part(2)?,
                    part(3)?,
                    part(4)?,
                    part(5)?,
                    part(6)?,
                ],
                before: tensors.get(&name("input_layernorm"), &[size.width])?,
                between: tensors.get(&name("post_attention_layernorm"), &[size.width])?,
            });
        }
        let own = ends && !size.tied && tensors.has("lm_head.weight");
        let out = own.then(|| table("lm_head.weight"));
        Ok(Self {
            words,
            layers,
            last: tensors.get("model.norm.weight", &[size.width])?,
            out: out.transpose()?,
            config,
        })
    }

    /// A model that knows nothing yet.
    pub fn blank(config: Config, dice: &mut Dice) -> Self {
        let size = config.clone();
        let mut random = |count: usize, spread: f32| -> Vec<f32> {
            (0..count).map(|_| dice.normal() * spread).collect()
        };
        let deep = 0.02 / (2.0 * size.layers as f32).sqrt();
        let words = random(size.vocab * size.width, 0.02);
        let layers = (0..size.layers)
            .map(|_| {
                let mut part = |from: usize, to: usize, spread: f32, bias: bool| {
                    let bias = bias.then(|| vec![0.0; to]);
                    Linear::new(random(from * to, spread), bias, from)
                };
                let (all, shared) = (size.heads * size.head, size.groups * size.head);
                Layer {
                    parts: [
                        part(size.width, all, 0.02, size.bias),
                        part(size.width, shared, 0.02, size.bias),
                        part(size.width, shared, 0.02, size.bias),
                        part(all, size.width, deep, false),
                        part(size.width, size.inner, 0.02, false),
                        part(size.width, size.inner, 0.02, false),
                        part(size.inner, size.width, deep, false),
                    ],
                    before: vec![1.0; size.width],
                    between: vec![1.0; size.width],
                }
            })
            .collect();
        let out = (!size.tied).then(|| random(size.vocab * size.width, 0.02));
        Self {
            words,
            layers,
            last: vec![1.0; size.width],
            out,
            config,
        }
    }

    /// The tensors as a file names them. A part in four bits is not a file of its own.
    pub fn named(&self) -> Named<'_> {
        let size = &self.config;
        let table = vec![size.vocab, size.width];
        let mut all = BTreeMap::new();
        all.insert(
            "model.embed_tokens.weight".to_string(),
            (table.clone(), &self.words[..]),
        );
        all.insert(
            "model.norm.weight".to_string(),
            (vec![size.width], &self.last[..]),
        );
        if let Some(out) = &self.out {
            all.insert("lm_head.weight".to_string(), (table, &out[..]));
        }
        for (at, layer) in self.layers.iter().enumerate() {
            let name = |part: &str, kind: &str| format!("model.layers.{at}.{part}.{kind}");
            for (part, called) in layer.parts.iter().zip(PARTS) {
                if let Kept::Full(weight) = &part.weight {
                    all.insert(
                        name(called, "weight"),
                        (vec![part.to, part.from], &weight[..]),
                    );
                }
                if let Some(bias) = &part.bias {
                    all.insert(name(called, "bias"), (vec![part.to], &bias[..]));
                }
            }
            let norms = [
                ("input_layernorm", &layer.before),
                ("post_attention_layernorm", &layer.between),
            ];
            for (called, sizes) in norms {
                all.insert(name(called, "weight"), (vec![size.width], &sizes[..]));
            }
        }
        all
    }

    /// Keeps the large matrices of the layers in four bits.
    pub fn shrink(&mut self) {
        for part in self.layers.iter_mut().flat_map(|layer| &mut layer.parts) {
            part.weight = Kept::Quarter(Quarter::of(&part.weight.full()));
        }
    }

    pub fn bytes(&self) -> usize {
        let parts = self.layers.iter().flat_map(|layer| &layer.parts);
        let layers: usize = parts.map(|part| part.weight.bytes()).sum();
        layers + (self.words.len() + self.out.as_ref().map_or(0, Vec::len)) * 4
    }

    pub fn enter(&self, words: &[u32]) -> Vec<f32> {
        let width = self.config.width;
        words
            .iter()
            .flat_map(|word| &self.words[*word as usize * width..][..width])
            .copied()
            .collect()
    }

    pub fn leave(&self, x: &[f32]) -> Vec<f32> {
        let width = self.config.width;
        let x = scaled(x, &self.last, self.config.eps);
        let table = self.out.as_ref().unwrap_or(&self.words);
        let mut y = vec![0.0; x.len() / width * self.config.vocab];
        multiply(
            rows(&x, width),
            rows(table, width).turned(),
            1.0,
            0.0,
            &mut y,
        );
        y
    }

    /// Runs some of the layers and adds the words to the cache, which belongs to these layers.
    /// The caller says with [`Cache::keep`] which of them stay.
    pub fn run(
        &self,
        layers: Range<usize>,
        mut x: Vec<f32>,
        steps: &[Step],
        cache: &mut Cache,
    ) -> Vec<f32> {
        let rope = Rope::new(self.config.head, self.config.theta);
        cache.loose.extend(steps);
        let seen = visible(&cache.loose, steps.len());
        for at in layers {
            let layer = &self.layers[at];
            let quiet = scaled(&x, &layer.before, self.config.eps);
            x = sum(x, &self.attend(at, &quiet, (steps, &seen), cache, &rope));
            let quiet = scaled(&x, &layer.between, self.config.eps);
            x = sum(x, &feed(layer, &quiet));
        }
        x
    }

    fn attend(
        &self,
        at: usize,
        x: &[f32],
        (steps, seen): (&[Step], &[Vec<bool>]),
        cache: &mut Cache,
        rope: &Rope,
    ) -> Vec<f32> {
        let Config {
            heads,
            groups,
            head,
            ..
        } = self.config;
        let [query, key, value, out, ..] = &self.layers[at].parts;
        let mut query = query.forward(x);
        let mut key = key.forward(x);
        let value = value.forward(x);
        for (row, step) in query.chunks_mut(heads * head).zip(steps) {
            row.chunks_mut(head)
                .for_each(|one| rope.turn(one, step.position, false));
        }
        for (row, step) in key.chunks_mut(groups * head).zip(steps) {
            row.chunks_mut(head)
                .for_each(|one| rope.turn(one, step.position, false));
        }
        let kept = cache.kept;
        let known = cache.layers.entry(at).or_default();
        known.resize_with(groups, Default::default);
        for (group, [keys, values]) in known.iter_mut().enumerate() {
            keys.extend(head_of(&key, groups, head, group));
            values.extend(head_of(&value, groups, head, group));
        }
        let mut all = vec![0.0; steps.len() * heads * head];
        let count = kept + cache.loose.len();
        for one in 0..heads {
            let [keys, values] = &known[one * groups / heads];
            let own = head_of(&query, heads, head, one);
            let mut scores = vec![0.0; steps.len() * count];
            let scale = 1.0 / (head as f32).sqrt();
            multiply(
                rows(&own, head),
                rows(keys, head).turned(),
                scale,
                0.0,
                &mut scores,
            );
            for (row, seen) in scores.chunks_mut(count).zip(seen) {
                for (score, seen) in row[kept..].iter_mut().zip(seen) {
                    if !seen {
                        *score = f32::NEG_INFINITY;
                    }
                }
                softmax(row);
            }
            let mut mixed = vec![0.0; steps.len() * head];
            multiply(
                rows(&scores, count),
                rows(values, head),
                1.0,
                0.0,
                &mut mixed,
            );
            for (row, mixed) in all.chunks_mut(heads * head).zip(mixed.chunks(head)) {
                row[one * head..(one + 1) * head].copy_from_slice(mixed);
            }
        }
        out.forward(&all)
    }

    /// All layers at once: what comes next after each of the words.
    pub fn step(&self, words: &[u32], steps: &[Step], cache: &mut Cache) -> Vec<f32> {
        let x = self.run(0..self.layers.len(), self.enter(words), steps, cache);
        self.leave(&x)
    }
}

/// Which of these words the last `count` may look at: each at itself and those it follows.
fn visible(steps: &[Step], count: usize) -> Vec<Vec<bool>> {
    let mut all: Vec<Vec<bool>> = Vec::with_capacity(steps.len());
    for (at, step) in steps.iter().enumerate() {
        let mut row = match step.after {
            Some(before) => all[before].clone(),
            None => vec![false; steps.len()],
        };
        row[at] = true;
        all.push(row);
    }
    all.split_off(steps.len() - count)
}
