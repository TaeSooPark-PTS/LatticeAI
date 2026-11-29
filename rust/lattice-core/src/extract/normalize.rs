use std::collections::HashMap;
use std::sync::LazyLock;

use icu_normalizer::ComposingNormalizer;

use super::concepts::is_hangul;

const UNCONDITIONAL: &[&str] = &[
    "에서는",
    "으로는",
    "에게는",
    "로부터",
    "이라는",
    "이라고",
    "에서도",
    "으로도",
    "에서의",
    "으로서",
    "으로써",
    "에게서",
    "에게도",
    "라고는",
    "만큼은",
    "에서",
    "에게",
    "한테",
    "께서",
    "으로",
    "부터",
    "까지",
    "보다",
    "처럼",
    "만큼",
    "마다",
    "조차",
    "밖에",
    "라는",
    "라고",
    "라도",
    "이나",
    "을",
    "를",
];
const EVIDENCE: &[&str] = &[
    "은", "는", "이", "가", "의", "와", "과", "도", "로", "만", "나",
];

pub fn strip_particle<'a>(term: &'a str, text: &str) -> &'a str {
    let term = term.trim();
    if !term.chars().next_back().is_some_and(is_hangul) {
        return term;
    }
    for (particles, needs_evidence) in [(UNCONDITIONAL, false), (EVIDENCE, true)] {
        for &particle in particles {
            if let Some(stem) = term.strip_suffix(particle) {
                if stem.chars().count() >= 2
                    && stem.chars().next_back().is_some_and(is_hangul)
                    && (!needs_evidence
                        || text
                            .match_indices(stem)
                            .any(|(at, _)| !text[at + stem.len()..].starts_with(particle)))
                {
                    return stem;
                }
            }
        }
    }
    term
}

pub fn normalize_entity(term: &str, text: &str) -> String {
    let nfkc = ComposingNormalizer::new_nfkc().normalize(term);
    let mut cleaned = nfkc.split_whitespace().collect::<Vec<_>>().join(" ");
    for _ in 0..3 {
        let mut term = cleaned.as_str();
        if let Some((left, right)) = [
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('<', '>'),
            ('«', '»'),
            ('“', '”'),
            ('‘', '’'),
            ('「', '」'),
            ('『', '』'),
            ('《', '》'),
            ('〈', '〉'),
            ('"', '"'),
            ('\'', '\''),
            ('`', '`'),
        ]
        .into_iter()
        .find(|(left, right)| term.starts_with(*left) && term.ends_with(*right))
        {
            if term.chars().take(3).count() == 3 {
                term = term[left.len_utf8()..term.len() - right.len_utf8()].trim();
            }
        }
        term = term
            .trim_end_matches(|ch| ".,;:!?…·~-–—/\\|".contains(ch))
            .trim();
        if term == cleaned {
            break;
        }
        cleaned = term.to_owned();
    }
    static POSSESSIVE: LazyLock<fancy_regex::Regex> =
        LazyLock::new(|| super::build(r"(?i)(?:['’]s|['’])$"));
    strip_particle(POSSESSIVE.replace(&cleaned, "").trim(), text).to_owned()
}

fn entity_key(surface: &str) -> String {
    let mut key = String::with_capacity(surface.len());
    for ch in ComposingNormalizer::new_nfkc().normalize(surface).chars() {
        match ch {
            '_' | '-' => {}
            ch if ch.is_whitespace() => {}
            'ı' => key.push(ch),
            'ẞ' => key.push_str("ss"),
            '\u{13a0}'..='\u{13f5}' | '\u{13f8}'..='\u{13fd}' | '\u{ab70}'..='\u{abbf}' => {
                key.extend(ch.to_uppercase());
            }
            ch if ch.is_ascii() => key.push(ch.to_ascii_lowercase()),
            ch => key.extend(ch.to_uppercase().flat_map(char::to_lowercase)),
        }
    }
    key
}

pub fn merge_entity_aliases(terms: impl IntoIterator<Item = String>, text: &str) -> Vec<String> {
    let mut groups = HashMap::new();
    let mut surfaces = Vec::new();
    for term in terms {
        let surface = normalize_entity(&term, text);
        let key = entity_key(&surface);
        if key.is_empty() {
            continue;
        }
        let rank = (
            text.matches(&surface).count(),
            surface
                .split_whitespace()
                .filter(|word| word.starts_with(char::is_uppercase))
                .count(),
            surface.chars().count(),
        );
        let index = *groups.entry(key).or_insert(surfaces.len());
        if let Some((best, best_rank)) = surfaces.get_mut(index) {
            if rank > *best_rank {
                *best = surface;
                *best_rank = rank;
            }
        } else {
            surfaces.push((surface, rank));
        }
    }
    surfaces.into_iter().map(|(surface, _)| surface).collect()
}
