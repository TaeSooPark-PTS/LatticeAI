//! What there is to see.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::Model;

/// One piece of knowledge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub position: [f32; 3],
    pub radius: f32,
    pub colour: [u8; 3],
}

/// The nodes and the model in their middle. It never changes, so it goes to the GPU once.
#[derive(Debug)]
pub struct Scene {
    pub(crate) id: u64,
    pub(crate) nodes: Vec<Node>,
    pub(crate) model: Model,
}

/// The groups of Web Studio: knowledge, source, activity, memory, people and system.
const COLOURS: [[u8; 3]; 6] = [
    [44, 203, 221],
    [122, 162, 255],
    [240, 180, 60],
    [180, 130, 255],
    [72, 199, 142],
    [150, 160, 178],
];

impl Scene {
    pub fn new(nodes: Vec<Node>, model: Model) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            nodes,
            model,
        }
    }

    /// Invented nodes in round groups, the same ones each time, to measure with.
    pub fn sample(count: usize, model: Model) -> Self {
        let turn = TAU * 0.618_034;
        let nodes = (0..count).map(|at| {
            let group = at % COLOURS.len();
            let along = (at / COLOURS.len()) as f32;
            let share = (along + 0.5) / (count as f32 / COLOURS.len() as f32).max(1.0);
            let height = 1.0 - 2.0 * share;
            let ring = (1.0 - height * height).max(0.0).sqrt();
            let (sin, cos) = (along * turn).sin_cos();
            let reach = 1.4 + 0.9 * (along * 0.37).sin().abs();
            let (side, front) = (group as f32 / COLOURS.len() as f32 * TAU).sin_cos();
            Node {
                position: [
                    side * 4.2 + ring * cos * reach,
                    (group % 2) as f32 * 1.6 - 0.8 + height * reach,
                    front * 4.2 + ring * sin * reach,
                ],
                radius: 0.018 + 0.03 * (along * 1.7).cos().abs().powi(8),
                colour: COLOURS[group],
            }
        });
        Self::new(nodes.collect(), model)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_has_every_node_in_reach() {
        for count in [0, 1, 7, 50_000] {
            let scene = Scene::sample(count, Model::default());
            assert_eq!(scene.len(), count);
            let all = scene.nodes.iter().flat_map(|node| node.position);
            assert!(all.into_iter().all(|part| part.abs() < 8.0));
        }
    }
}
