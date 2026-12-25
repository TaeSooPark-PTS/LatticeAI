//! A layer that multiplies, kept in full or in four bits, with or without an adapter.

use std::borrow::Cow;

use crate::adapter::{Adapter, Method};
use crate::math::{add, dot, multiply, rows};

/// The 16 levels of NF4: quantiles of the normal distribution, scaled to one.
const LEVELS: [f32; 16] = [
    -1.0,
    -0.696_192_8,
    -0.525_073_05,
    -0.394_917_5,
    -0.284_441_38,
    -0.184_773_43,
    -0.091_050_04,
    0.0,
    0.079_580_3,
    0.160_930_2,
    0.246_112_3,
    0.337_915_24,
    0.440_709_83,
    0.562_617,
    0.722_956_84,
    1.0,
];
const BLOCK: usize = 64;

/// Weights in four bits, with a scale for every 64 of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Quarter {
    codes: Vec<u8>,
    scales: Vec<f32>,
    count: usize,
}

impl Quarter {
    pub fn of(weights: &[f32]) -> Self {
        let scales: Vec<f32> = weights
            .chunks(BLOCK)
            .map(|block| {
                block
                    .iter()
                    .fold(1e-12, |most: f32, value| most.max(value.abs()))
            })
            .collect();
        let code = |at: usize| {
            let Some(value) = weights.get(at) else {
                return 0;
            };
            let value = value / scales[at / BLOCK];
            let above = LEVELS.partition_point(|level| *level < value).min(15);
            let below = above.saturating_sub(1);
            let nearer = value - LEVELS[below] < LEVELS[above] - value;
            (if nearer { below } else { above }) as u8
        };
        let codes = (0..weights.len())
            .step_by(2)
            .map(|at| code(at) | code(at + 1) << 4)
            .collect();
        Self {
            codes,
            scales,
            count: weights.len(),
        }
    }

    pub fn full(&self) -> Vec<f32> {
        (0..self.count)
            .map(|at| {
                let code = self.codes[at / 2] >> (4 * (at % 2)) & 15;
                LEVELS[usize::from(code)] * self.scales[at / BLOCK]
            })
            .collect()
    }

    pub fn bytes(&self) -> usize {
        self.codes.len() + self.scales.len() * 4
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kept {
    Full(Vec<f32>),
    Quarter(Quarter),
}

impl Kept {
    pub fn full(&self) -> Cow<'_, [f32]> {
        match self {
            Self::Full(weights) => Cow::Borrowed(weights),
            Self::Quarter(quarter) => Cow::Owned(quarter.full()),
        }
    }

    pub fn bytes(&self) -> usize {
        match self {
            Self::Full(weights) => weights.len() * 4,
            Self::Quarter(quarter) => quarter.bytes(),
        }
    }
}

/// `y = x Wᵀ + b`. A row of the weights belongs to one output.
#[derive(Debug, Clone, PartialEq)]
pub struct Linear {
    pub weight: Kept,
    pub bias: Option<Vec<f32>>,
    pub from: usize,
    pub to: usize,
    pub adapter: Option<Adapter>,
}

impl Linear {
    pub fn new(weight: Vec<f32>, bias: Option<Vec<f32>>, from: usize) -> Self {
        Self {
            to: weight.len() / from,
            weight: Kept::Full(weight),
            bias,
            from,
            adapter: None,
        }
    }

    /// The weights that count: those of the model with the adapter on them.
    pub fn weights(&self) -> Cow<'_, [f32]> {
        let base = self.weight.full();
        let Some(adapter) = &self.adapter else {
            return base;
        };
        let mut sum = base.into_owned();
        let up = rows(&adapter.up, adapter.rank);
        let down = rows(&adapter.down, self.from);
        multiply(up, down, adapter.scale, 1.0, &mut sum);
        if adapter.method == Method::Dora {
            for (row, size) in sum.chunks_mut(self.from).zip(&adapter.size) {
                let long = dot(row, row).sqrt().max(1e-12);
                row.iter_mut().for_each(|value| *value *= size / long);
            }
        }
        Cow::Owned(sum)
    }

    /// Puts the adapter into the weights for good, so that answers need no more work with it.
    pub fn fold(&mut self) {
        if self.adapter.is_some() {
            self.weight = Kept::Full(self.weights().into_owned());
            self.adapter = None;
        }
    }

    pub fn apply(&self, weights: &[f32], x: &[f32]) -> Vec<f32> {
        let x = rows(x, self.from);
        let mut y = vec![0.0; x.rows * self.to];
        multiply(x, rows(weights, self.from).turned(), 1.0, 0.0, &mut y);
        if let Some(bias) = &self.bias {
            y.chunks_mut(self.to).for_each(|row| add(row, bias, 1.0));
        }
        y
    }

    pub fn forward(&self, x: &[f32]) -> Vec<f32> {
        self.apply(&self.weights(), x)
    }
}
