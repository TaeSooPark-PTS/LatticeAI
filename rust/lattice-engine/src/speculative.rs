use serde::{Deserialize, Serialize};

use crate::sampler::logits_within_tie_tolerance;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeculativeStats {
    pub proposed: u64,
    pub accepted: u64,
    pub rounds: u64,
}

impl SpeculativeStats {
    pub fn acceptance_rate(&self) -> f32 {
        if self.proposed == 0 {
            0.0
        } else {
            self.accepted as f32 / self.proposed as f32
        }
    }

    pub fn speedup_estimate(&self) -> f32 {
        if self.rounds == 0 {
            1.0
        } else {
            (self.accepted + self.rounds) as f32 / self.rounds as f32
        }
    }

    pub fn should_disable(&self) -> bool {
        self.rounds >= 8 && self.speedup_estimate() < 1.1
    }
}

pub struct NgramDrafter {
    ngram_size: usize,
    max_draft: usize,
}

impl NgramDrafter {
    pub fn new(ngram_size: usize, max_draft: usize) -> Self {
        Self {
            ngram_size: ngram_size.max(2),
            max_draft: max_draft.max(1),
        }
    }

    pub fn propose(&self, context: &[u32]) -> Vec<u32> {
        if context.len() <= self.ngram_size {
            return Vec::new();
        }
        let needle = &context[context.len() - self.ngram_size..];
        let search_end = context.len() - self.ngram_size;
        for start in (0..search_end).rev() {
            if &context[start..start + self.ngram_size] == needle {
                let draft_start = start + self.ngram_size;
                let draft_end = (draft_start + self.max_draft).min(context.len());
                return context[draft_start..draft_end].to_vec();
            }
        }
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationOutcome {
    pub accepted_tokens: Vec<u32>,
    pub bonus_token: u32,
    pub proposed: usize,
}

pub struct SpeculativeVerifier {
    tie_tolerance: f32,
}

impl Default for SpeculativeVerifier {
    fn default() -> Self {
        Self {
            tie_tolerance: 1e-4,
        }
    }
}

impl SpeculativeVerifier {
    pub fn new(tie_tolerance: f32) -> Self {
        Self { tie_tolerance }
    }

    pub fn verify_greedy(
        &self,
        draft: &[u32],
        target_logits_per_step: &[Vec<f32>],
        stats: &mut SpeculativeStats,
    ) -> Option<VerificationOutcome> {
        if target_logits_per_step.len() < draft.len() + 1 {
            return None;
        }
        let mut accepted = Vec::with_capacity(draft.len());
        stats.rounds = stats.rounds.saturating_add(1);
        stats.proposed = stats.proposed.saturating_add(draft.len() as u64);

        for (step, &proposed_tok) in draft.iter().enumerate() {
            let logits = &target_logits_per_step[step];
            let target_tok = argmax(logits)?;
            if target_tok == proposed_tok
                || logits_within_tie_tolerance(logits, target_tok, proposed_tok, self.tie_tolerance)
            {
                accepted.push(proposed_tok);
                stats.accepted = stats.accepted.saturating_add(1);
            } else {
                return Some(VerificationOutcome {
                    accepted_tokens: accepted,
                    bonus_token: target_tok,
                    proposed: draft.len(),
                });
            }
        }

        let bonus = argmax(&target_logits_per_step[draft.len()])?;
        Some(VerificationOutcome {
            accepted_tokens: accepted,
            bonus_token: bonus,
            proposed: draft.len(),
        })
    }
}

fn argmax(logits: &[f32]) -> Option<u32> {
    logits
        .iter()
        .enumerate()
        .filter(|(_, v)| v.is_finite())
        .max_by(|(ia, a), (ib, b)| a.total_cmp(b).then_with(|| ib.cmp(ia)))
        .and_then(|(idx, _)| u32::try_from(idx).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ngram_drafter_and_verifier_preserve_greedy_distribution() {
        let drafter = NgramDrafter::new(3, 4);
        let ctx = vec![1, 2, 3, 4, 5, 6, 9, 1, 2, 3];
        let draft = drafter.propose(&ctx);
        assert_eq!(draft, vec![4, 5, 6, 9]);

        let verifier = SpeculativeVerifier::default();
        let mut stats = SpeculativeStats::default();
        let make_logits = |winner: usize| {
            let mut v = vec![0.0f32; 12];
            v[winner] = 10.0;
            v
        };
        let target_logits = vec![
            make_logits(4),
            make_logits(5),
            make_logits(7),
            make_logits(9),
            make_logits(10),
        ];
        let out = verifier
            .verify_greedy(&draft, &target_logits, &mut stats)
            .expect("verify");
        assert_eq!(out.accepted_tokens, vec![4, 5]);
        assert_eq!(out.bonus_token, 7);
        assert_eq!(stats.proposed, 4);
        assert_eq!(stats.accepted, 2);
        assert!((stats.acceptance_rate() - 0.5).abs() < 1e-6);
    }
}
