//! Rebuilds the ground between the contours as a grid of heights.

use crate::tidy::{Line, PARTS};

/// Heights in rows from the top of the map.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    pub columns: usize,
    pub rows: usize,
    /// Pixels of the map for one cell.
    pub cell: f64,
    pub heights: Vec<f32>,
}

struct Layer {
    columns: usize,
    rows: usize,
    fixed: Vec<Option<f32>>,
}

impl Layer {
    fn half(&self) -> Self {
        let (columns, rows) = (self.columns.div_ceil(2), self.rows.div_ceil(2));
        let mut sums = vec![(0.0_f32, 0_u32); columns * rows];
        for (index, value) in self.fixed.iter().enumerate() {
            if let Some(value) = value {
                let at = index / self.columns / 2 * columns + index % self.columns / 2;
                sums[at].0 += value;
                sums[at].1 += 1;
            }
        }
        Self {
            columns,
            rows,
            fixed: sums
                .into_iter()
                .map(|(sum, count)| (count > 0).then(|| sum / count as f32))
                .collect(),
        }
    }

    /// Lets the free cells settle between their neighbours.
    fn settle(&self, values: &mut [f32], rounds: usize) {
        let (columns, rows) = (self.columns, self.rows);
        for round in 0..rounds * 2 {
            for y in 0..rows {
                for x in ((y + round) % 2..columns).step_by(2) {
                    let at = y * columns + x;
                    if self.fixed[at].is_some() {
                        continue;
                    }
                    let left = if x > 0 {
                        at - 1
                    } else {
                        at + usize::from(columns > 1)
                    };
                    let right = if x + 1 < columns { at + 1 } else { left };
                    let above = if y > 0 {
                        at - columns
                    } else {
                        at + columns * usize::from(rows > 1)
                    };
                    let below = if y + 1 < rows { at + columns } else { above };
                    let middle =
                        (values[left] + values[right] + values[above] + values[below]) / 4.0;
                    values[at] += 1.7 * (middle - values[at]);
                }
            }
        }
    }

    fn solve(&self) -> Vec<f32> {
        let mut values = if self.columns <= 4 || self.rows <= 4 {
            let known: Vec<f32> = self.fixed.iter().flatten().copied().collect();
            let middle = known.iter().sum::<f32>() / known.len().max(1) as f32;
            vec![middle; self.fixed.len()]
        } else {
            let half = self.half();
            let coarse = half.solve();
            (0..self.fixed.len())
                .map(|at| coarse[at / self.columns / 2 * half.columns + at % self.columns / 2])
                .collect()
        };
        for (value, fixed) in values.iter_mut().zip(&self.fixed) {
            if let Some(fixed) = fixed {
                *value = *fixed;
            }
        }
        self.settle(&mut values, 60);
        values
    }
}

/// Fills a grid over a map of `width` by `height` pixels. Every line comes with its height.
pub fn rebuild(lines: &[(&Line, f32)], width: usize, height: usize, cell: f64) -> Option<Grid> {
    if lines.is_empty() {
        return None;
    }
    let columns = (width as f64 / cell).ceil().max(1.0) as usize;
    let rows = (height as f64 / cell).ceil().max(1.0) as usize;
    let mut fixed = vec![None; columns * rows];
    let unit = cell * PARTS as f64;
    for (line, value) in lines {
        for piece in 0..line.segments() {
            let (a, b) = line.segment(piece);
            let long = ((b.0 - a.0) as f64).hypot((b.1 - a.1) as f64);
            let steps = (long / unit * 4.0).ceil().max(1.0) as usize;
            for step in 0..=steps {
                let part = step as f64 / steps as f64;
                let at = |from: i64, to: i64, most: usize| {
                    let place = from as f64 + (to - from) as f64 * part;
                    ((place / unit) as usize).min(most - 1)
                };
                fixed[at(a.1, b.1, rows) * columns + at(a.0, b.0, columns)] = Some(*value);
            }
        }
    }
    let layer = Layer {
        columns,
        rows,
        fixed,
    };
    Some(Grid {
        columns,
        rows,
        cell,
        heights: layer.solve(),
    })
}
