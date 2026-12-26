//! Small changes that sit on a model without changing it: LoRA and DoRA.

use serde::{Deserialize, Serialize};

use crate::linear::Linear;
use crate::math::{add, dot, multiply, rows, Dice};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Lora,
    /// Also learns how long each row of the weights is.
    Dora,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub method: Method,
    pub rank: usize,
    pub scale: f32,
    /// `rank` rows as wide as what goes in.
    pub down: Vec<f32>,
    /// One row for each output, `rank` wide. It starts at zero, so nothing changes at first.
    pub up: Vec<f32>,
    /// Length of each row, for DoRA.
    pub size: Vec<f32>,
}

/// How the loss changes with each number of an adapter.
#[derive(Debug, Clone, Default)]
pub struct Slope {
    pub down: Vec<f32>,
    pub up: Vec<f32>,
    pub size: Vec<f32>,
}

impl Adapter {
    pub fn new(on: &Linear, method: Method, rank: usize, alpha: f32, dice: &mut Dice) -> Self {
        let spread = 1.0 / (on.from as f32).sqrt();
        let long = |row: &[f32]| dot(row, row).sqrt();
        let size = match method {
            Method::Lora => Vec::new(),
            Method::Dora => on.weight.full().chunks(on.from).map(long).collect(),
        };
        Self {
            method,
            rank,
            scale: alpha / rank as f32,
            down: (0..rank * on.from)
                .map(|_| dice.normal() * spread)
                .collect(),
            up: vec![0.0; on.to * rank],
            size,
        }
    }

    /// From the slope of the whole matrix to the slopes of the parts it is made of. As in the
    /// paper on DoRA, the length of a row counts as a constant for its direction.
    pub fn slope(&self, on: &Linear, whole: &[f32]) -> Slope {
        let mut whole = whole.to_vec();
        let mut size = Vec::new();
        if self.method == Method::Dora {
            let mut sum = on.weight.full().into_owned();
            let up = rows(&self.up, self.rank);
            multiply(up, rows(&self.down, on.from), self.scale, 1.0, &mut sum);
            let both = whole.chunks_mut(on.from).zip(sum.chunks(on.from));
            for ((slope, row), wanted) in both.zip(&self.size) {
                let long = dot(row, row).sqrt().max(1e-12);
                size.push(dot(slope, row) / long);
                slope.iter_mut().for_each(|value| *value *= wanted / long);
            }
        }
        let whole = rows(&whole, on.from);
        let mut up = vec![0.0; self.up.len()];
        let down = rows(&self.down, on.from).turned();
        multiply(whole, down, self.scale, 0.0, &mut up);
        let mut down = vec![0.0; self.down.len()];
        let turned = rows(&self.up, self.rank).turned();
        multiply(turned, whole, self.scale, 0.0, &mut down);
        Slope { down, up, size }
    }
}

impl Slope {
    pub fn add(&mut self, other: &Self) {
        for (own, other) in [
            (&mut self.down, &other.down),
            (&mut self.up, &other.up),
            (&mut self.size, &other.size),
        ] {
            own.resize(other.len(), 0.0);
            add(own, other, 1.0);
        }
    }
}
