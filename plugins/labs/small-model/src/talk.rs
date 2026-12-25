//! Answers, one word after another.

use crate::math::{largest, softmax, Dice};
use crate::model::{line, Cache, Model};

/// How the next word is chosen.
#[derive(Debug)]
pub enum Pick<'a> {
    /// The most likely one, so that the same question always gets the same answer.
    Best,
    /// By chance, the likely ones more often. A higher heat gives more surprising answers.
    Chance(f32, &'a mut Dice),
}

impl Pick<'_> {
    pub fn choose(&mut self, scores: &[f32]) -> u32 {
        let chosen = match self {
            Self::Best => largest(scores),
            Self::Chance(heat, dice) => {
                let mut row: Vec<f32> = scores.iter().map(|score| score / *heat).collect();
                softmax(&mut row);
                let mut left = dice.part();
                let found = row.iter().position(|part| {
                    left -= part;
                    left < 0.0
                });
                found.unwrap_or_else(|| largest(&row))
            }
        };
        chosen as u32
    }
}

impl Model {
    /// Continues a text by at most `most` words. `ends` sees the answer so far and may stop it.
    pub fn answer(
        &self,
        asked: &[u32],
        most: usize,
        pick: &mut Pick,
        mut ends: impl FnMut(&[u32]) -> bool,
    ) -> Vec<u32> {
        let mut answer = Vec::new();
        let mut cache = Cache::default();
        let mut now = asked.to_vec();
        while answer.len() < most && !now.is_empty() {
            let steps = line(cache.len(), now.len());
            let scores = self.step(&now, &steps, &mut cache);
            let all: Vec<usize> = (0..now.len()).collect();
            cache.keep(&all, self.config.head);
            let next = pick.choose(&scores[scores.len() - self.config.vocab..]);
            answer.push(next);
            if ends(&answer) {
                break;
            }
            now = vec![next];
        }
        answer
    }
}
