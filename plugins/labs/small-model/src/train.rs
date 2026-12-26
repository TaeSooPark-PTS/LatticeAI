//! Learning: slopes of the loss by going back through the layers, and steps with AdamW.
//!
//! What goes into each layer is kept and the rest is worked out again on the way back, so that
//! memory grows with the number of layers only by their inputs.

use std::collections::BTreeMap;

use crate::adapter::Slope;
use crate::linear::Linear;
use crate::math::{add, multiply, rows, softmax, Rope};
use crate::model::{head_of, scaled, sum, Layer, Model, PARTS};

/// What may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Learn {
    /// Every number of the model.
    Everything,
    /// Only the adapters on it.
    Adapters,
}

/// Likely next words that are remembered for each place. The others are held as one.
const REMEMBERED: usize = 32;

/// A text and what a model thinks at each place of it, so that it can be held to that later.
#[derive(Debug, Clone)]
pub struct Held {
    words: Vec<u32>,
    likely: Vec<Vec<(usize, f32)>>,
}

impl Held {
    /// Sets the row to its slope and gives how far it is from what was remembered.
    fn compare(likely: &[(usize, f32)], row: &mut [f32]) -> f32 {
        softmax(row);
        let now: f32 = likely.iter().map(|(word, _)| row[*word]).sum();
        let then: f32 = likely.iter().map(|(_, part)| part).sum();
        let (now, then) = ((1.0 - now).max(1e-6), (1.0 - then).max(0.0));
        let mut far = then * (then.max(1e-30) / now).ln();
        let kept: Vec<f32> = likely.iter().map(|(word, _)| row[*word]).collect();
        row.iter_mut().for_each(|part| *part *= 1.0 - then / now);
        for ((word, part), kept) in likely.iter().zip(kept) {
            far += part * (part.max(1e-30) / kept.max(1e-30)).ln();
            row[*word] = kept - part;
        }
        far
    }
}

/// Slopes by the name of what they belong to.
pub type Slopes = BTreeMap<String, Vec<f32>>;

/// Adds slopes, each times `scale`.
pub fn blend(slopes: &mut Slopes, others: &Slopes, scale: f32) {
    for (name, slope) in others {
        match slopes.get_mut(name) {
            Some(own) => add(own, slope, scale),
            None => {
                let slope = slope.iter().map(|value| value * scale).collect();
                slopes.insert(name.clone(), slope);
            }
        }
    }
}

fn gather(slopes: &mut Slopes, name: String, slope: &[f32]) {
    match slopes.get_mut(&name) {
        Some(own) => add(own, slope, 1.0),
        None => {
            slopes.insert(name, slope.to_vec());
        }
    }
}

struct Back<'a> {
    learn: Learn,
    slopes: &'a mut Slopes,
    layer: usize,
}

impl Back<'_> {
    /// Back through a multiplication: notes the slopes of its weights and gives that of `x`.
    fn linear(
        &mut self,
        index: usize,
        part: &Linear,
        weights: &[f32],
        x: &[f32],
        slope: &[f32],
    ) -> Vec<f32> {
        let name = |kind: &str| format!("model.layers.{}.{}.{kind}", self.layer, PARTS[index]);
        let (inner, outer) = (rows(x, part.from), rows(slope, part.to));
        if self.learn == Learn::Everything || part.adapter.is_some() {
            let mut whole = vec![0.0; weights.len()];
            multiply(outer.turned(), inner, 1.0, 0.0, &mut whole);
            match (&part.adapter, self.learn) {
                (Some(adapter), Learn::Adapters) => {
                    let Slope { down, up, size } = adapter.slope(part, &whole);
                    gather(self.slopes, name("lora_A.weight"), &down);
                    gather(self.slopes, name("lora_B.weight"), &up);
                    if !size.is_empty() {
                        gather(self.slopes, name("lora_magnitude_vector"), &size);
                    }
                }
                _ => {
                    gather(self.slopes, name("weight"), &whole);
                    if part.bias.is_some() {
                        let mut all = vec![0.0; part.to];
                        slope
                            .chunks(part.to)
                            .for_each(|row| add(&mut all, row, 1.0));
                        gather(self.slopes, name("bias"), &all);
                    }
                }
            }
        }
        let mut back = vec![0.0; x.len()];
        multiply(outer, rows(weights, part.from), 1.0, 0.0, &mut back);
        back
    }

    fn norm(&mut self, name: &str, x: &[f32], sizes: &[f32], eps: f32, slope: &[f32]) -> Vec<f32> {
        let width = sizes.len();
        let mut own = vec![0.0; width];
        let mut back = Vec::with_capacity(x.len());
        for (x, slope) in x.chunks(width).zip(slope.chunks(width)) {
            let mean = x.iter().map(|value| value * value).sum::<f32>() / width as f32 + eps;
            let part = 1.0 / mean.sqrt();
            let along: f32 = (0..width).map(|at| slope[at] * sizes[at] * x[at]).sum();
            let along = along / (width as f32 * mean);
            for at in 0..width {
                own[at] += slope[at] * x[at] * part;
                back.push(part * (slope[at] * sizes[at] - x[at] * along));
            }
        }
        if self.learn == Learn::Everything {
            gather(self.slopes, name.to_string(), &own);
        }
        back
    }
}

struct Attention {
    weights: Vec<Vec<f32>>,
    query: Vec<f32>,
    key: Vec<f32>,
    value: Vec<f32>,
    /// How much each word looks at each other one, for every head.
    looks: Vec<Vec<f32>>,
    all: Vec<f32>,
}

impl Model {
    fn attention(&self, layer: &Layer, x: &[f32], rope: &Rope) -> (Attention, Vec<f32>) {
        let (heads, groups, head) = (self.config.heads, self.config.groups, self.config.head);
        let count = x.len() / self.config.width;
        let weights: Vec<_> = layer.parts[..4]
            .iter()
            .map(|part| part.weights().into_owned())
            .collect();
        let part = |at: usize, x: &[f32]| layer.parts[at].apply(&weights[at], x);
        let (mut query, mut key, value) = (part(0, x), part(1, x), part(2, x));
        for (rows, width) in [(&mut query, heads * head), (&mut key, groups * head)] {
            for (position, row) in rows.chunks_mut(width).enumerate() {
                row.chunks_mut(head)
                    .for_each(|one| rope.turn(one, position, false));
            }
        }
        let mut all = vec![0.0; count * heads * head];
        let mut looks = Vec::with_capacity(heads);
        for one in 0..heads {
            let group = one * groups / heads;
            let own = head_of(&query, heads, head, one);
            let keys = head_of(&key, groups, head, group);
            let values = head_of(&value, groups, head, group);
            let mut look = vec![0.0; count * count];
            let scale = 1.0 / (head as f32).sqrt();
            multiply(
                rows(&own, head),
                rows(&keys, head).turned(),
                scale,
                0.0,
                &mut look,
            );
            for (at, row) in look.chunks_mut(count).enumerate() {
                row[at + 1..].fill(f32::NEG_INFINITY);
                softmax(row);
            }
            let mut mixed = vec![0.0; count * head];
            multiply(
                rows(&look, count),
                rows(&values, head),
                1.0,
                0.0,
                &mut mixed,
            );
            for (row, mixed) in all.chunks_mut(heads * head).zip(mixed.chunks(head)) {
                row[one * head..(one + 1) * head].copy_from_slice(mixed);
            }
            looks.push(look);
        }
        let y = part(3, &all);
        let done = Attention {
            weights,
            query,
            key,
            value,
            looks,
            all,
        };
        (done, y)
    }

    fn back_attention(
        &self,
        layer: &Layer,
        x: &[f32],
        done: &Attention,
        slope: &[f32],
        rope: &Rope,
        back: &mut Back,
    ) -> Vec<f32> {
        let (heads, groups, head) = (self.config.heads, self.config.groups, self.config.head);
        let count = x.len() / self.config.width;
        let slope = back.linear(3, &layer.parts[3], &done.weights[3], &done.all, slope);
        let mut queries = vec![0.0; done.query.len()];
        let mut keys = vec![0.0; done.key.len()];
        let mut values = vec![0.0; done.value.len()];
        let scale = 1.0 / (head as f32).sqrt();
        let put = |into: &mut [f32], heads: usize, at: usize, one: &[f32]| {
            for (row, one) in into.chunks_mut(heads * head).zip(one.chunks(head)) {
                add(&mut row[at * head..(at + 1) * head], one, 1.0);
            }
        };
        for one in 0..heads {
            let group = one * groups / heads;
            let look = &done.looks[one];
            let slope = head_of(&slope, heads, head, one);
            let value = head_of(&done.value, groups, head, group);
            let mut own = vec![0.0; count * head];
            multiply(
                rows(look, count).turned(),
                rows(&slope, head),
                1.0,
                0.0,
                &mut own,
            );
            put(&mut values, groups, group, &own);
            let mut scores = vec![0.0; count * count];
            multiply(
                rows(&slope, head),
                rows(&value, head).turned(),
                1.0,
                0.0,
                &mut scores,
            );
            for (scores, look) in scores.chunks_mut(count).zip(look.chunks(count)) {
                let mean = crate::math::dot(scores, look);
                scores
                    .iter_mut()
                    .zip(look)
                    .for_each(|(score, look)| *score = look * (*score - mean));
            }
            let key = head_of(&done.key, groups, head, group);
            multiply(rows(&scores, count), rows(&key, head), scale, 0.0, &mut own);
            put(&mut queries, heads, one, &own);
            let query = head_of(&done.query, heads, head, one);
            multiply(
                rows(&scores, count).turned(),
                rows(&query, head),
                scale,
                0.0,
                &mut own,
            );
            put(&mut keys, groups, group, &own);
        }
        for (rows, width) in [(&mut queries, heads * head), (&mut keys, groups * head)] {
            for (position, row) in rows.chunks_mut(width).enumerate() {
                row.chunks_mut(head)
                    .for_each(|one| rope.turn(one, position, true));
            }
        }
        let mut all = back.linear(0, &layer.parts[0], &done.weights[0], x, &queries);
        for (index, slope) in [(1, &keys), (2, &values)] {
            let own = back.linear(index, &layer.parts[index], &done.weights[index], x, slope);
            add(&mut all, &own, 1.0);
        }
        all
    }

    /// The loss of one text and its slopes. Only the marked words count as answers.
    pub fn learn(&self, words: &[u32], counts: &[bool], learn: Learn) -> (f32, usize, Slopes) {
        let (input, answers) = (&words[..words.len() - 1], &words[1..]);
        let mut counted = 0;
        let (loss, slopes) = self.slopes(input, learn, |at, row| {
            if !counts[at + 1] {
                row.fill(0.0);
                return 0.0;
            }
            softmax(row);
            let answer = answers[at] as usize;
            let loss = -row[answer].max(1e-30).ln();
            row[answer] -= 1.0;
            counted += 1;
            loss
        });
        (loss, counted, slopes)
    }

    /// Remembers what this model thinks of a text.
    pub fn remember(&self, words: &[u32]) -> Held {
        let line = crate::model::line(0, words.len());
        let mut scores = self.step(words, &line, &mut crate::model::Cache::default());
        let likely = scores.chunks_mut(self.config.vocab).map(|row| {
            softmax(row);
            let mut all: Vec<(usize, f32)> = row.iter().copied().enumerate().collect();
            let most = REMEMBERED.min(all.len());
            if most < all.len() {
                all.select_nth_unstable_by(most, |one, other| other.1.total_cmp(&one.1));
            }
            all.truncate(most);
            all
        });
        Held {
            likely: likely.collect(),
            words: words.to_vec(),
        }
    }

    /// How far the model has moved from what was remembered, and the slopes of that.
    pub fn hold(&self, held: &Held, learn: Learn) -> (f32, usize, Slopes) {
        let (far, slopes) = self.slopes(&held.words, learn, |at, row| {
            Held::compare(&held.likely[at], row)
        });
        (far, held.words.len(), slopes)
    }

    /// `judge` sees the scores after each word, turns them into slopes and gives the loss.
    fn slopes(
        &self,
        input: &[u32],
        learn: Learn,
        mut judge: impl FnMut(usize, &mut [f32]) -> f32,
    ) -> (f32, Slopes) {
        let mut slopes = Slopes::new();
        let config = &self.config;
        let rope = Rope::new(config.head, config.theta);
        let mut inputs = Vec::with_capacity(self.layers.len());
        let mut x = self.enter(input);
        for layer in &self.layers {
            inputs.push(x.clone());
            let quiet = scaled(&x, &layer.before, config.eps);
            x = sum(x, &self.attention(layer, &quiet, &rope).1);
            let quiet = scaled(&x, &layer.between, config.eps);
            x = sum(x, &crate::model::feed(layer, &quiet));
        }
        let mut scores = self.leave(&x);
        let rows_of = scores.chunks_mut(config.vocab).enumerate();
        let loss = rows_of.map(|(at, row)| judge(at, row)).sum();
        let mut back = Back {
            learn,
            slopes: &mut slopes,
            layer: 0,
        };
        let table = self.out.as_ref().unwrap_or(&self.words);
        let scores = rows(&scores, config.vocab);
        if learn == Learn::Everything {
            let quiet = scaled(&x, &self.last, config.eps);
            let mut own = vec![0.0; table.len()];
            multiply(
                scores.turned(),
                rows(&quiet, config.width),
                1.0,
                0.0,
                &mut own,
            );
            let name = if self.out.is_some() {
                "lm_head.weight"
            } else {
                "model.embed_tokens.weight"
            };
            gather(back.slopes, name.to_string(), &own);
        }
        let mut slope = vec![0.0; x.len()];
        multiply(scores, rows(table, config.width), 1.0, 0.0, &mut slope);
        slope = back.norm("model.norm.weight", &x, &self.last, config.eps, &slope);
        for (at, layer) in self.layers.iter().enumerate().rev() {
            back.layer = at;
            let x = inputs.pop().unwrap_or_default();
            let name = |part: &str| format!("model.layers.{at}.{part}.weight");
            let quiet = scaled(&x, &layer.before, config.eps);
            let (done, mixed) = self.attention(layer, &quiet, &rope);
            let middle = sum(x.clone(), &mixed);
            let own = self.back_feed(layer, &middle, &slope, &mut back);
            let own = back.norm(
                &name("post_attention_layernorm"),
                &middle,
                &layer.between,
                config.eps,
                &own,
            );
            add(&mut slope, &own, 1.0);
            let own = self.back_attention(layer, &quiet, &done, &slope, &rope, &mut back);
            let own = back.norm(
                &name("input_layernorm"),
                &x,
                &layer.before,
                config.eps,
                &own,
            );
            add(&mut slope, &own, 1.0);
        }
        if learn == Learn::Everything {
            let mut own = vec![0.0; self.words.len()];
            for (word, slope) in input.iter().zip(slope.chunks(config.width)) {
                add(
                    &mut own[*word as usize * config.width..][..config.width],
                    slope,
                    1.0,
                );
            }
            gather(back.slopes, "model.embed_tokens.weight".to_string(), &own);
        }
        (loss, slopes)
    }

    fn back_feed(&self, layer: &Layer, middle: &[f32], slope: &[f32], back: &mut Back) -> Vec<f32> {
        let x = scaled(middle, &layer.between, self.config.eps);
        let [.., gate, up, down] = &layer.parts;
        let weights = [gate.weights(), up.weights(), down.weights()];
        let (gated, upped) = (gate.apply(&weights[0], &x), up.apply(&weights[1], &x));
        let open = |value: f32| 1.0 / (1.0 + (-value).exp());
        let both: Vec<f32> = gated
            .iter()
            .zip(&upped)
            .map(|(gate, up)| gate * open(*gate) * up)
            .collect();
        let slope = back.linear(6, down, &weights[2], &both, slope);
        let mut to_gate = Vec::with_capacity(slope.len());
        let mut to_up = Vec::with_capacity(slope.len());
        for ((slope, gate), up) in slope.iter().zip(&gated).zip(&upped) {
            let part = open(*gate);
            to_gate.push(slope * up * part * (1.0 + gate * (1.0 - part)));
            to_up.push(slope * gate * part);
        }
        let mut all = back.linear(4, gate, &weights[0], &x, &to_gate);
        add(&mut all, &back.linear(5, up, &weights[1], &x, &to_up), 1.0);
        all
    }

    /// The numbers that belong to a slope.
    fn number(&mut self, name: &str) -> Option<&mut Vec<f32>> {
        match name {
            "model.embed_tokens.weight" => return Some(&mut self.words),
            "model.norm.weight" => return Some(&mut self.last),
            "lm_head.weight" => return self.out.as_mut(),
            _ => {}
        }
        let (at, rest) = name.strip_prefix("model.layers.")?.split_once('.')?;
        let layer = self.layers.get_mut(at.parse::<usize>().ok()?)?;
        match rest {
            "input_layernorm.weight" => return Some(&mut layer.before),
            "post_attention_layernorm.weight" => return Some(&mut layer.between),
            _ => {}
        }
        let (index, kind) = PARTS
            .iter()
            .enumerate()
            .find_map(|(index, part)| Some((index, rest.strip_prefix(part)?.strip_prefix('.')?)))?;
        let part = &mut layer.parts[index];
        match kind {
            "weight" => match &mut part.weight {
                crate::linear::Kept::Full(weight) => Some(weight),
                crate::linear::Kept::Quarter(_) => None,
            },
            "bias" => part.bias.as_mut(),
            "lora_A.weight" => part.adapter.as_mut().map(|adapter| &mut adapter.down),
            "lora_B.weight" => part.adapter.as_mut().map(|adapter| &mut adapter.up),
            "lora_magnitude_vector" => part.adapter.as_mut().map(|adapter| &mut adapter.size),
            _ => None,
        }
    }

    /// Learns from several texts side by side, one after another when they are many.
    pub fn learn_all(
        &self,
        texts: &[(&[u32], &[bool])],
        learn: Learn,
        threads: usize,
    ) -> (f32, usize, Slopes) {
        Self::together(texts, threads, |(words, counts)| {
            self.learn(words, counts, learn)
        })
    }

    /// Holds the model to several texts side by side.
    pub fn hold_all(&self, held: &[&Held], learn: Learn, threads: usize) -> (f32, usize, Slopes) {
        Self::together(held, threads, |held| self.hold(held, learn))
    }

    fn together<One: Sync>(
        texts: &[One],
        threads: usize,
        work: impl Fn(&One) -> (f32, usize, Slopes) + Sync,
    ) -> (f32, usize, Slopes) {
        let work = &work;
        let share = texts.len().div_ceil(threads.max(1)).max(1);
        let parts: Vec<_> = std::thread::scope(|scope| {
            let started: Vec<_> = texts
                .chunks(share)
                .map(|texts| {
                    scope.spawn(move || {
                        let mut all = (0.0, 0, Slopes::new());
                        for text in texts {
                            let (loss, counted, slopes) = work(text);
                            all.0 += loss;
                            all.1 += counted;
                            slopes
                                .into_iter()
                                .for_each(|(name, slope)| gather(&mut all.2, name, &slope));
                        }
                        all
                    })
                })
                .collect();
            started
                .into_iter()
                .filter_map(|one| one.join().ok())
                .collect()
        });
        let mut all = (0.0, 0, Slopes::new());
        for (loss, counted, slopes) in parts {
            all.0 += loss;
            all.1 += counted;
            slopes
                .into_iter()
                .for_each(|(name, slope)| gather(&mut all.2, name, &slope));
        }
        all
    }
}

/// AdamW, with a limit on how large one step can be.
#[derive(Debug, Clone)]
pub struct Learner {
    pub rate: f32,
    pub decay: f32,
    step: i32,
    seen: BTreeMap<String, [Vec<f32>; 2]>,
}

impl Learner {
    pub fn new(rate: f32, decay: f32) -> Self {
        Self {
            rate,
            decay,
            step: 0,
            seen: BTreeMap::new(),
        }
    }

    /// Moves everything that has a slope. `part` scales the rate for this step.
    pub fn step(&mut self, model: &mut Model, slopes: &Slopes, counted: usize, part: f32) {
        self.step += 1;
        let share = 1.0 / counted.max(1) as f32;
        let long = slopes
            .values()
            .flatten()
            .map(|slope| (slope * share).powi(2))
            .sum::<f32>()
            .sqrt();
        let share = share * (1.0 / long.max(1.0));
        let (first, second) = (0.9_f32, 0.999_f32);
        let (up, down) = (1.0 - first.powi(self.step), 1.0 - second.powi(self.step));
        let rate = self.rate * part;
        for (name, slope) in slopes {
            let Some(numbers) = model.number(name) else {
                continue;
            };
            let zeros = || [vec![0.0; slope.len()], vec![0.0; slope.len()]];
            let [mean, spread] = self.seen.entry(name.clone()).or_insert_with(zeros);
            let decay = if name.ends_with("proj.weight") || name.contains("lora_") {
                self.decay
            } else {
                0.0
            };
            for at in 0..slope.len() {
                let value = slope[at] * share;
                mean[at] = first * mean[at] + (1.0 - first) * value;
                spread[at] = second * spread[at] + (1.0 - second) * value * value;
                let step = mean[at] / up / ((spread[at] / down).sqrt() + 1e-8);
                numbers[at] -= rate * (step + decay * numbers[at]);
            }
        }
    }
}
