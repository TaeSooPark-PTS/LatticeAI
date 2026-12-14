use std::collections::BTreeSet;

use lattice_harness_api::memory::{Contradiction, ContradictionDetector, MemoryRecord};
use lattice_harness_api::{BoxFuture, HarnessResult};

use crate::memory::text::{normalize, tokens};

const NEGATIONS: &[&str] = &[
    "not", "no", "never", "dont", "doesnt", "didnt", "isnt", "arent", "wasnt", "werent", "cannot",
    "cant", "wont", "shouldnt", "mustnt", "neither", "nor", "without",
];

const ANTONYMS: &[(&str, &str)] = &[
    ("enable", "disable"),
    ("enabled", "disabled"),
    ("enables", "disables"),
    ("allow", "deny"),
    ("allowed", "denied"),
    ("allows", "denies"),
    ("true", "false"),
    ("on", "off"),
    ("include", "exclude"),
    ("included", "excluded"),
    ("use", "avoid"),
    ("uses", "avoids"),
    ("accept", "reject"),
    ("accepted", "rejected"),
    ("always", "never"),
    ("required", "optional"),
    ("safe", "unsafe"),
    ("valid", "invalid"),
];

const ASSERTION_SEPARATORS: &[&str] = &[" is ", " are ", " equals ", " = ", "=", ": "];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LexicalContradictionDetector {
    pub min_overlap: f32,
}

impl Default for LexicalContradictionDetector {
    fn default() -> Self {
        Self { min_overlap: 0.5 }
    }
}

struct Polarized {
    content: BTreeSet<String>,
    negative: bool,
}

fn is_negation(token: &str) -> bool {
    NEGATIONS.contains(&token)
        || token.contains('\u{c54a}')
        || token.contains('\u{c5c6}')
        || token.starts_with("\u{c544}\u{b2c8}")
        || token == "\u{c548}"
}

fn polarize(text: &str) -> Polarized {
    let mut content = BTreeSet::new();
    let mut negative = false;
    for token in tokens(text) {
        if is_negation(&token) {
            if token == "never" {
                content.insert("always".to_string());
            }
            negative = !negative;
            continue;
        }
        if let Some((positive, _)) = ANTONYMS.iter().find(|(_, negated)| *negated == token) {
            content.insert((*positive).to_string());
            negative = !negative;
            continue;
        }
        content.insert(token);
    }
    Polarized { content, negative }
}

fn jaccard(left: &BTreeSet<String>, right: &BTreeSet<String>) -> f32 {
    let union = left.union(right).count();
    if union == 0 {
        return 0.0;
    }
    left.intersection(right).count() as f32 / union as f32
}

fn split_assertion(text: &str) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    let lowered = normalize(text);
    let (position, separator) = ASSERTION_SEPARATORS
        .iter()
        .filter_map(|separator| lowered.find(separator).map(|index| (index, *separator)))
        .min_by_key(|(index, _)| *index)?;
    let subject: BTreeSet<String> = tokens(&lowered[..position]).into_iter().collect();
    let value: BTreeSet<String> = tokens(&lowered[position + separator.len()..])
        .into_iter()
        .collect();
    if subject.is_empty() || value.is_empty() {
        return None;
    }
    Some((subject, value))
}

fn value_conflict(incoming: &str, existing: &str) -> Option<String> {
    let (left_subject, left_value) = split_assertion(incoming)?;
    let (right_subject, right_value) = split_assertion(existing)?;
    if left_subject != right_subject || left_value == right_value {
        return None;
    }
    let negated = |set: &BTreeSet<String>| set.iter().any(|token| is_negation(token));
    if negated(&left_value) || negated(&right_value) {
        return None;
    }
    Some(format!(
        "assigns a different value to \"{}\"",
        left_subject.into_iter().collect::<Vec<_>>().join(" ")
    ))
}

impl LexicalContradictionDetector {
    pub fn check(&self, incoming: &MemoryRecord, existing: &MemoryRecord) -> Option<Contradiction> {
        if incoming.id == existing.id || normalize(&incoming.text) == normalize(&existing.text) {
            return None;
        }
        if let Some(explanation) = value_conflict(&incoming.text, &existing.text) {
            return Some(Contradiction {
                existing: existing.id.clone(),
                incoming_text: incoming.text.clone(),
                explanation,
                confidence: 0.8,
            });
        }
        let left = polarize(&incoming.text);
        let right = polarize(&existing.text);
        if left.negative == right.negative || left.content.len() < 2 || right.content.len() < 2 {
            return None;
        }
        let similarity = jaccard(&left.content, &right.content);
        if similarity < self.min_overlap {
            return None;
        }
        Some(Contradiction {
            existing: existing.id.clone(),
            incoming_text: incoming.text.clone(),
            explanation: "states the opposite polarity of an existing memory".to_string(),
            confidence: (similarity * 0.9).clamp(0.0, 1.0),
        })
    }
}

impl ContradictionDetector for LexicalContradictionDetector {
    fn detect<'a>(
        &'a self,
        incoming: &'a MemoryRecord,
        neighbors: Vec<MemoryRecord>,
    ) -> BoxFuture<'a, HarnessResult<Vec<Contradiction>>> {
        Box::pin(async move {
            Ok(neighbors
                .iter()
                .filter_map(|existing| self.check(incoming, existing))
                .collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ids::MemoryId;
    use lattice_harness_api::memory::{MemoryKind, MemoryTier};

    fn record(id: &str, text: &str) -> MemoryRecord {
        MemoryRecord {
            id: MemoryId::new(id),
            tier: MemoryTier::Semantic,
            kind: MemoryKind::Fact,
            text: text.to_string(),
            tags: Vec::new(),
            confidence: 0.9,
            verified: false,
            created_ms: 1,
            last_used_ms: 1,
            uses: 1,
            session: None,
            source_run: None,
            supersedes: None,
        }
    }

    #[test]
    fn value_and_polarity_conflicts_are_found() {
        let detector = LexicalContradictionDetector::default();
        let port_a = record("a", "The default port is 8080");
        let port_b = record("b", "the default port is 9090");
        assert!(detector.check(&port_b, &port_a).is_some());
        let tabs = record("c", "Always use tabs for indentation");
        let spaces = record("d", "Never use tabs for indentation");
        assert!(detector.check(&spaces, &tabs).is_some());
        let enable = record("e", "Telemetry is enabled in production builds");
        let disable = record("f", "Telemetry disabled in production builds");
        assert!(detector.check(&disable, &enable).is_some());
    }

    #[test]
    fn agreeing_or_unrelated_records_are_not_conflicts() {
        let detector = LexicalContradictionDetector::default();
        let a = record("a", "The default port is 8080");
        assert!(detector
            .check(&record("b", "The default port is 8080"), &a)
            .is_none());
        assert!(detector
            .check(&record("c", "Cats like warm windows"), &a)
            .is_none());
        assert!(detector
            .check(
                &record("d", "Do not commit secrets"),
                &record("e", "Never push on Fridays")
            )
            .is_none());
    }
}
