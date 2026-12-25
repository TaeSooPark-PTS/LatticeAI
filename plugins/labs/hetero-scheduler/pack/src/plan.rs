//! Which processor runs which layers, from what was measured on each.
//!
//! Reading a question and writing the answer are planned apart. A question is long and is cut
//! into pieces, so that several processors can work on different pieces at once. An answer grows
//! by one word at a time, so that a second processor only pays where it is faster or where the
//! first one has no more room.

use serde::{Deserialize, Serialize};

/// Below this gain in words for each joule over one processor, the plan is not worth it.
pub const WORTH: f64 = 1.3;

/// What was measured on one processor. Times are seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Costs {
    /// One layer over a whole piece of the question, and the way there and back.
    pub piece: f64,
    pub piece_trip: f64,
    /// One layer over a single word, and the way there and back.
    pub word: f64,
    pub word_trip: f64,
    /// Layers that fit.
    pub most: usize,
    /// Joules for each second of work, beyond what the computer takes anyway.
    pub watts: Option<f64>,
}

/// The text that is coming.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Text {
    pub pieces: usize,
    pub words: usize,
    /// Size of what a layer remembers of a piece, as a part of the size of the piece itself.
    pub memory: f64,
    /// Joules for each second that the computer takes while it only waits.
    pub idle: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Aim {
    #[default]
    Fast,
    Saving,
}

/// Layers for each processor, in the order of the processors. The first one runs the first layers.
pub type Share = Vec<usize>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub question: Share,
    pub answer: Share,
    pub seconds: f64,
    pub joules: Option<f64>,
}

fn shares(layers: usize, room: &[usize]) -> Vec<Share> {
    let Some((most, others)) = room.split_first() else {
        return if layers == 0 {
            vec![Vec::new()]
        } else {
            Vec::new()
        };
    };
    (0..=layers.min(*most))
        .flat_map(|own| {
            shares(layers - own, others).into_iter().map(move |rest| {
                let mut share = vec![own];
                share.extend(rest);
                share
            })
        })
        .collect()
}

/// The processor that runs each layer.
pub fn owners(share: &[usize]) -> Vec<usize> {
    let each = share.iter().enumerate();
    each.flat_map(|(at, count)| std::iter::repeat_n(at, *count))
        .collect()
}

fn stage(count: usize, layer: f64, trip: f64) -> f64 {
    if count == 0 {
        0.0
    } else {
        layer * count as f64 + trip
    }
}

pub fn judge(costs: &[Costs], text: &Text, question: &Share, answer: &Share) -> Plan {
    let pieces = text.pieces as f64;
    let stages = question.iter().zip(costs);
    let stages: Vec<f64> = stages
        .map(|(count, cost)| stage(*count, cost.piece, cost.piece_trip))
        .collect();
    let slowest = stages.iter().copied().fold(0.0, f64::max);
    let mut seconds = stages.iter().sum::<f64>() + (pieces - 1.0).max(0.0) * slowest;
    let mut busy: Vec<f64> = stages.iter().map(|stage| stage * pieces).collect();
    for (from, to) in owners(question).iter().zip(owners(answer)) {
        if *from != to {
            let trips = costs[*from].piece_trip + costs[to].piece_trip;
            seconds += trips / 2.0 * text.memory * pieces;
        }
    }
    for ((count, cost), busy) in answer.iter().zip(costs).zip(&mut busy) {
        let words = stage(*count, cost.word, cost.word_trip) * text.words as f64;
        *busy += words;
        seconds += words;
    }
    let spent = busy.iter().zip(costs);
    let joules: Option<f64> = spent
        .map(|(busy, cost)| cost.watts.map(|watts| watts * busy))
        .sum();
    Plan {
        question: question.clone(),
        answer: answer.clone(),
        seconds,
        joules: joules.map(|joules| joules + seconds * text.idle),
    }
}

fn better(aim: Aim) -> impl Fn(&Plan, &Plan) -> std::cmp::Ordering {
    move |one, other| {
        let cost = |plan: &Plan| match aim {
            Aim::Fast => plan.seconds,
            Aim::Saving => plan.joules.unwrap_or(f64::INFINITY),
        };
        cost(one)
            .total_cmp(&cost(other))
            .then(one.seconds.total_cmp(&other.seconds))
    }
}

/// The best plan that fits, or nothing when the layers do not fit anywhere.
pub fn best(costs: &[Costs], layers: usize, text: &Text, aim: Aim) -> Option<Plan> {
    let room: Vec<usize> = costs.iter().map(|cost| cost.most).collect();
    let all = shares(layers, &room);
    let same = all.iter().map(|share| judge(costs, text, share, share));
    let same = same.min_by(better(aim))?;
    let asked = Text { words: 0, ..*text };
    let said = Text { pieces: 0, ..*text };
    let first = |text: &Text| {
        let plans = all.iter().map(|share| judge(costs, text, share, share));
        plans.min_by(better(aim))
    };
    let apart = judge(costs, text, &first(&asked)?.question, &first(&said)?.answer);
    [same, apart].into_iter().min_by(better(aim))
}

/// Each processor alone, where the model fits.
pub fn alone(costs: &[Costs], layers: usize, text: &Text) -> Vec<Option<Plan>> {
    (0..costs.len())
        .map(|at| {
            let mut share = vec![0; costs.len()];
            share[at] = layers;
            (layers <= costs[at].most).then(|| judge(costs, text, &share, &share))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Costs = Costs {
        piece: 0.040,
        piece_trip: 0.0,
        word: 0.002,
        word_trip: 0.0,
        most: 32,
        watts: Some(30.0),
    };
    const GRAPHICS: Costs = Costs {
        piece: 0.004,
        piece_trip: 0.002,
        word: 0.003,
        word_trip: 0.004,
        most: 32,
        watts: Some(60.0),
    };
    const TEXT: Text = Text {
        pieces: 16,
        words: 100,
        memory: 0.5,
        idle: 5.0,
    };

    #[test]
    fn each_phase_goes_where_it_is_fast() {
        let plan = best(&[MAIN, GRAPHICS], 32, &TEXT, Aim::Fast);
        assert_eq!(plan.as_ref().map(|plan| &plan.answer), Some(&vec![32, 0]));
        assert!(plan.is_some_and(|plan| plan.question[1] > 24));
    }

    #[test]
    fn two_equal_processors_share_a_long_question() {
        let twin = Costs {
            piece_trip: 0.001,
            ..MAIN
        };
        let text = Text { words: 0, ..TEXT };
        let plan = best(&[MAIN, twin], 32, &text, Aim::Fast);
        assert_eq!(
            plan.as_ref().map(|plan| &plan.question),
            Some(&vec![16, 16])
        );
        let single = alone(&[MAIN, twin], 32, &text)[0].clone();
        let gain = single
            .zip(plan)
            .map(|(one, plan)| one.seconds / plan.seconds);
        assert!(gain.is_some_and(|gain| gain > 1.8), "{gain:?}");
    }

    #[test]
    fn it_never_does_worse_than_one_processor() {
        for (piece, word) in [(0.001, 0.02), (0.1, 0.0001), (0.04, 0.002), (1.0, 1.0)] {
            let other = Costs {
                piece,
                word,
                ..GRAPHICS
            };
            let costs = [MAIN, other];
            for aim in [Aim::Fast, Aim::Saving] {
                let plan = best(&costs, 24, &TEXT, aim);
                let least = alone(&costs, 24, &TEXT).into_iter().flatten();
                let least = least.min_by(better(aim));
                let fine = plan.zip(least).is_some_and(|(plan, one)| {
                    better(aim)(&plan, &one) != std::cmp::Ordering::Greater
                });
                assert!(fine, "{piece} {word} {aim:?}");
            }
        }
    }

    #[test]
    fn a_saving_plan_leaves_a_hungry_processor_alone() {
        let hungry = Costs {
            watts: Some(3_000.0),
            ..GRAPHICS
        };
        let plan = best(&[MAIN, hungry], 32, &TEXT, Aim::Saving);
        assert_eq!(plan.map(|plan| plan.question), Some(vec![32, 0]));
    }

    #[test]
    fn a_model_too_large_for_one_is_split_or_refused() {
        let small = |most: usize| [Costs { most, ..MAIN }, Costs { most, ..GRAPHICS }];
        let plan = best(&small(20), 32, &TEXT, Aim::Fast);
        assert!(plan.is_some_and(|plan| plan.answer.iter().all(|count| *count >= 12)));
        assert_eq!(best(&small(12), 32, &TEXT, Aim::Fast), None);
    }
}
