use std::collections::HashMap;

use lattice_harness_api::model::DecisionCode;

pub fn detect_duplicate_bos(tokens: &[u32], bos_token_id: Option<u32>) -> bool {
    let Some(bos) = bos_token_id else {
        return false;
    };
    tokens.len() >= 2 && tokens[0] == bos && tokens[1] == bos
}

pub fn strip_duplicate_bos(tokens: &mut Vec<u32>, bos_token_id: Option<u32>) -> bool {
    if detect_duplicate_bos(tokens, bos_token_id) {
        tokens.remove(0);
        true
    } else {
        false
    }
}

pub fn check_template_conformance(
    local_tokens: &[u32],
    engine_tokens: &[u32],
) -> Result<(), DecisionCode> {
    if local_tokens == engine_tokens {
        Ok(())
    } else {
        Err(DecisionCode::TemplateMismatch)
    }
}

pub fn derive_stop_strings(template: &str) -> Vec<String> {
    let mut stops = Vec::new();
    for candidate in [
        "<|im_end|>",
        "<|eot_id|>",
        "<end_of_turn>",
        "<|end|>",
        "<|return|>",
        "</s>",
        "<|im_start|>user",
        "<start_of_turn>user",
    ] {
        if template.contains(candidate) && !stops.iter().any(|s| s == candidate) {
            stops.push(candidate.to_string());
        }
    }
    stops
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TokenCacheKey {
    pub tokenizer_digest: String,
    pub segment_hash: String,
}

struct CachedTokens {
    tokens: Vec<u32>,
    last_tick: u64,
}

pub struct TokenIdCache {
    capacity: usize,
    tick: u64,
    entries: HashMap<TokenCacheKey, CachedTokens>,
}

impl TokenIdCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            tick: 0,
            entries: HashMap::with_capacity(capacity.min(256)),
        }
    }

    pub fn get(&mut self, key: &TokenCacheKey) -> Option<&[u32]> {
        self.tick = self.tick.saturating_add(1);
        let entry = self.entries.get_mut(key)?;
        entry.last_tick = self.tick;
        Some(&entry.tokens)
    }

    pub fn insert(&mut self, key: TokenCacheKey, tokens: Vec<u32>) {
        self.tick = self.tick.saturating_add(1);
        if self.entries.len() >= self.capacity && !self.entries.contains_key(&key) {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_tick)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(
            key,
            CachedTokens {
                tokens,
                last_tick: self.tick,
            },
        );
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_strips_duplicate_bos_by_token_prefix() {
        let mut tokens = vec![1, 1, 42, 99];
        assert!(detect_duplicate_bos(&tokens, Some(1)));
        assert!(strip_duplicate_bos(&mut tokens, Some(1)));
        assert_eq!(tokens, vec![1, 42, 99]);
        assert!(!strip_duplicate_bos(&mut tokens, Some(1)));
    }

    #[test]
    fn derives_stop_strings_from_template_and_detects_conformance_mismatch() {
        let tmpl = "{% for m in messages %}<|im_start|>{{m.role}}\n{{m.content}}<|im_end|>{% endfor %}<|im_start|>user";
        let stops = derive_stop_strings(tmpl);
        assert!(stops.contains(&"<|im_end|>".to_string()));
        assert!(stops.contains(&"<|im_start|>user".to_string()));
        assert_eq!(check_template_conformance(&[1, 2], &[1, 2]), Ok(()));
        assert_eq!(
            check_template_conformance(&[1, 2], &[1, 3]),
            Err(DecisionCode::TemplateMismatch)
        );
    }

    #[test]
    fn token_id_cache_evicts_lru_entry() {
        let mut cache = TokenIdCache::new(2);
        let k1 = TokenCacheKey {
            tokenizer_digest: "tok".into(),
            segment_hash: "s1".into(),
        };
        let k2 = TokenCacheKey {
            tokenizer_digest: "tok".into(),
            segment_hash: "s2".into(),
        };
        let k3 = TokenCacheKey {
            tokenizer_digest: "tok".into(),
            segment_hash: "s3".into(),
        };
        cache.insert(k1.clone(), vec![10, 11]);
        cache.insert(k2.clone(), vec![20, 21]);
        assert_eq!(cache.get(&k1), Some(&[10, 11][..]));
        cache.insert(k3.clone(), vec![30, 31]);
        assert_eq!(cache.get(&k2), None);
        assert_eq!(cache.get(&k1), Some(&[10, 11][..]));
        assert_eq!(cache.get(&k3), Some(&[30, 31][..]));
    }
}
