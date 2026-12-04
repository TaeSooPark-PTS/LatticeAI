use std::collections::HashSet;

use lattice_harness_api::model::SamplingParams;

pub trait TokenMask: Send + Sync {
    fn is_allowed(&self, token_id: u32) -> bool;
}

pub struct AllowListMask {
    allowed: HashSet<u32>,
}

impl AllowListMask {
    pub fn new(tokens: impl IntoIterator<Item = u32>) -> Self {
        Self {
            allowed: tokens.into_iter().collect(),
        }
    }
}

impl TokenMask for AllowListMask {
    fn is_allowed(&self, token_id: u32) -> bool {
        self.allowed.contains(&token_id)
    }
}

pub struct SamplerChain {
    params: SamplingParams,
    rng_state: u64,
}

impl SamplerChain {
    pub fn from_params(params: SamplingParams) -> Self {
        let seed = params.seed.unwrap_or(0x9E37_79B9_7F4A_7C15).max(1);
        Self {
            params,
            rng_state: seed,
        }
    }

    pub fn sample(
        &mut self,
        logits: &[f32],
        recent_tokens: &[u32],
        mask: Option<&dyn TokenMask>,
    ) -> Option<u32> {
        if logits.is_empty() {
            return None;
        }
        let mut scores: Vec<(u32, f32)> = logits
            .iter()
            .enumerate()
            .filter_map(|(idx, &val)| {
                let id = u32::try_from(idx).ok()?;
                if !val.is_finite() {
                    return None;
                }
                if let Some(m) = mask {
                    if !m.is_allowed(id) {
                        return None;
                    }
                }
                Some((id, val))
            })
            .collect();
        if scores.is_empty() {
            return None;
        }

        self.apply_penalties(&mut scores, recent_tokens);
        self.apply_dry(&mut scores, recent_tokens);

        scores.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        if self.params.temperature <= 0.0 {
            return Some(scores[0].0);
        }

        if let Some(k) = self.params.top_k.filter(|&k| k > 0) {
            scores.truncate(k as usize);
        }

        let inv_temp = 1.0 / self.params.temperature.max(1e-5);
        let max_logit = scores[0].1;
        let mut probs: Vec<(u32, f32)> = scores
            .iter()
            .map(|&(id, s)| (id, ((s - max_logit) * inv_temp).exp()))
            .collect();
        let sum: f32 = probs.iter().map(|&(_, p)| p).sum();
        if sum <= 0.0 || !sum.is_finite() {
            return Some(scores[0].0);
        }
        for entry in &mut probs {
            entry.1 /= sum;
        }

        if let Some(min_p) = self.params.min_p.filter(|&v| v > 0.0 && v < 1.0) {
            let threshold = probs[0].1 * min_p;
            let kept: Vec<(u32, f32)> = probs
                .iter()
                .copied()
                .filter(|&(_, p)| p >= threshold)
                .collect();
            if !kept.is_empty() {
                probs = kept;
            }
        }

        if self.params.top_p > 0.0 && self.params.top_p < 1.0 {
            let mut cum = 0.0f32;
            let mut keep = 0usize;
            for &(_, p) in &probs {
                cum += p;
                keep += 1;
                if cum >= self.params.top_p {
                    break;
                }
            }
            probs.truncate(keep.max(1));
        }

        let norm: f32 = probs.iter().map(|&(_, p)| p).sum();
        let draw = self.next_unit_f32() * norm;
        let mut acc = 0.0f32;
        for &(id, p) in &probs {
            acc += p;
            if acc >= draw {
                return Some(id);
            }
        }
        probs.last().map(|&(id, _)| id)
    }

    fn apply_penalties(&self, scores: &mut [(u32, f32)], recent_tokens: &[u32]) {
        if let Some(rep) = self.params.repeat_penalty {
            if rep.penalty > 0.0 && (rep.penalty - 1.0).abs() > 1e-6 {
                let window = rep.last_n.map_or(recent_tokens.len(), |n| n as usize);
                let start = recent_tokens.len().saturating_sub(window);
                let seen: HashSet<u32> = recent_tokens[start..].iter().copied().collect();
                for (id, score) in scores.iter_mut() {
                    if seen.contains(id) {
                        if *score > 0.0 {
                            *score /= rep.penalty;
                        } else {
                            *score *= rep.penalty;
                        }
                    }
                }
            }
        }
        if let Some(pres) = self.params.presence_penalty {
            if pres.abs() > 1e-6 {
                let seen: HashSet<u32> = recent_tokens.iter().copied().collect();
                for (id, score) in scores.iter_mut() {
                    if seen.contains(id) {
                        *score -= pres;
                    }
                }
            }
        }
    }

    fn apply_dry(&self, scores: &mut [(u32, f32)], recent_tokens: &[u32]) {
        let Some(dry) = self.params.dry else {
            return;
        };
        if dry.multiplier <= 0.0 || recent_tokens.len() < 2 {
            return;
        }
        let window = dry
            .penalty_last_n
            .map_or(recent_tokens.len(), |n| n as usize);
        let start = recent_tokens.len().saturating_sub(window);
        let slice = &recent_tokens[start..];
        let allowed = dry.allowed_length.max(1) as usize;
        if slice.len() <= allowed {
            return;
        }
        let tail = &slice[slice.len() - allowed..];
        let mut penalized = HashSet::new();
        for pos in 0..slice.len().saturating_sub(allowed) {
            if &slice[pos..pos + allowed] == tail {
                if let Some(&next_tok) = slice.get(pos + allowed) {
                    penalized.insert(next_tok);
                }
            }
        }
        for (id, score) in scores.iter_mut() {
            if penalized.contains(id) {
                *score -= dry.multiplier * dry.base;
            }
        }
    }

    fn next_unit_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x.max(1);
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }
}

pub fn logits_within_tie_tolerance(logits: &[f32], tok_a: u32, tok_b: u32, tolerance: f32) -> bool {
    if tok_a == tok_b {
        return true;
    }
    let Some(&a) = logits.get(tok_a as usize) else {
        return false;
    };
    let Some(&b) = logits.get(tok_b as usize) else {
        return false;
    };
    (a - b).abs() <= tolerance
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::model::{DryParams, RepeatPenalty};

    #[test]
    fn greedy_and_llguidance_mask_pick_exact_allowed_argmax() {
        let logits = vec![1.0, 9.5, 4.2, 7.1];
        let mut chain = SamplerChain::from_params(SamplingParams {
            temperature: 0.0,
            ..SamplingParams::default()
        });
        assert_eq!(chain.sample(&logits, &[], None), Some(1));
        let mask = AllowListMask::new([0, 2, 3]);
        assert_eq!(chain.sample(&logits, &[], Some(&mask)), Some(3));
    }

    #[test]
    fn seeded_sampling_is_deterministic_and_penalties_suppress_repeats() {
        let logits = vec![5.0, 4.9, 1.0, 0.5];
        let params = SamplingParams {
            temperature: 0.7,
            top_k: Some(3),
            top_p: 0.95,
            min_p: Some(0.05),
            seed: Some(42),
            ..SamplingParams::default()
        };
        let mut a = SamplerChain::from_params(params.clone());
        let mut b = SamplerChain::from_params(params);
        assert_eq!(a.sample(&logits, &[], None), b.sample(&logits, &[], None));

        let mut dry_chain = SamplerChain::from_params(SamplingParams {
            temperature: 0.0,
            repeat_penalty: Some(RepeatPenalty {
                penalty: 1.5,
                last_n: Some(16),
            }),
            dry: Some(DryParams {
                multiplier: 2.0,
                base: 1.75,
                allowed_length: 2,
                penalty_last_n: Some(32),
            }),
            ..SamplingParams::default()
        });
        assert_eq!(
            dry_chain.sample(&logits, &[10, 11, 0, 10, 11], None),
            Some(1)
        );
        assert!(logits_within_tie_tolerance(&logits, 0, 1, 0.15));
        assert!(!logits_within_tie_tolerance(&logits, 0, 2, 0.15));
    }
}
