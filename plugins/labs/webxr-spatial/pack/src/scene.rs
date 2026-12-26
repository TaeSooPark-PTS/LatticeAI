//! Places a graph in space and on a plane, and makes the questions that compare the two.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const MOST_NODES: usize = 400;
const ROUNDS: usize = 160;
/// Questions of one comparison, half of them in space.
pub const QUESTIONS: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub title: String,
    pub kind: String,
    pub deep: [f32; 3],
    pub flat: [f32; 3],
}

/// "Which one is connected with both?"
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub from: [usize; 2],
    pub answer: usize,
    pub deep: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub points: Vec<Point>,
    pub lines: Vec<[usize; 2]>,
    pub questions: Vec<Question>,
}

/// Points spread evenly, so that the same graph always gets the same picture.
fn start(count: usize, flat: bool) -> Vec<[f32; 3]> {
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    (0..count)
        .map(|at| {
            let (turn, part) = (at as f32 * golden, (at as f32 + 0.5) / count as f32);
            if flat {
                let far = part.sqrt();
                return [far * turn.cos(), far * turn.sin(), 0.0];
            }
            let high = 1.0 - 2.0 * part;
            let far = (1.0 - high * high).sqrt();
            [far * turn.cos(), high, far * turn.sin()]
        })
        .collect()
}

fn gap(one: &[f32; 3], other: &[f32; 3]) -> ([f32; 3], f32) {
    let gap = [one[0] - other[0], one[1] - other[1], one[2] - other[2]];
    let square = gap.iter().map(|part| part * part).sum::<f32>();
    (gap, square.max(1e-6))
}

/// Pushes all points apart and pulls connected ones together until the picture is quiet, then
/// makes it as large as the unit sphere.
pub fn place(count: usize, lines: &[[usize; 2]], flat: bool) -> Vec<[f32; 3]> {
    let mut points = start(count, flat);
    let power = if flat { 0.5 } else { 1.0 / 3.0 };
    let rest = 1.6 / (count.max(1) as f32).powf(power);
    for round in 0..ROUNDS {
        let mut moves = vec![[0.0_f32; 3]; count];
        for one in 0..count {
            for other in one + 1..count {
                let (gap, square) = gap(&points[one], &points[other]);
                for axis in 0..3 {
                    let push = gap[axis] * rest * rest / square;
                    moves[one][axis] += push;
                    moves[other][axis] -= push;
                }
            }
        }
        for [one, other] in lines {
            let (gap, square) = gap(&points[*one], &points[*other]);
            for axis in 0..3 {
                let pull = gap[axis] * square.sqrt() / rest;
                moves[*one][axis] -= pull;
                moves[*other][axis] += pull;
            }
        }
        let most = 0.2 * (1.0 - round as f32 / ROUNDS as f32);
        for (point, step) in points.iter_mut().zip(&moves) {
            let long = step.iter().map(|part| part * part).sum::<f32>().sqrt();
            let short = (most / long.max(1e-6)).min(1.0);
            for axis in 0..3 {
                // WHY: a weak pull to the middle keeps parts without connections in view.
                point[axis] += step[axis] * short - point[axis] * 0.02;
            }
        }
    }
    let far = points.iter().map(|point| gap(point, &[0.0; 3]).1.sqrt());
    let far = far.fold(1e-3, f32::max);
    for point in &mut points {
        for part in point {
            *part /= far;
        }
    }
    points
}

/// Numbers that only depend on the seed (SplitMix64).
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) % most.max(1) as u64) as usize
    }
}

/// Questions with exactly one right answer. Each two that follow each other have one in space and
/// one on the plane, and their order changes, so that practice helps both alike.
pub fn questions(count: usize, lines: &[[usize; 2]], seed: u64) -> Vec<Question> {
    let mut near = vec![BTreeSet::new(); count];
    for [one, other] in lines {
        near[*one].insert(*other);
        near[*other].insert(*one);
    }
    let mut found = Vec::new();
    for one in 0..count {
        for other in one + 1..count {
            let mut both = near[one].intersection(&near[other]);
            if let (Some(answer), None) = (both.next(), both.next()) {
                found.push(([one, other], *answer));
            }
        }
    }
    let mut dice = Dice(seed);
    for at in (1..found.len()).rev() {
        found.swap(at, dice.below(at + 1));
    }
    let first = dice.below(2) == 1;
    found.truncate(QUESTIONS);
    if found.len() % 2 == 1 {
        found.pop();
    }
    found
        .into_iter()
        .enumerate()
        .map(|(at, (from, answer))| Question {
            from,
            answer,
            deep: matches!(at % 4, 0 | 3) == first,
        })
        .collect()
}
