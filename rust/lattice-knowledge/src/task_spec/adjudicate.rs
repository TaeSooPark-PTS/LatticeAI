use serde::{Deserialize, Serialize};

use super::{FieldKind, FieldSpec, SpecBody};
use crate::numeric::parse_numbers;

pub const MAX_RETRIES: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedField {
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum FieldVerdict {
    Accepted {
        value: String,
        evidence: String,
        offset: usize,
    },
    Unknown {
        value: String,
        reason: String,
    },
    NeedsReview {
        value: String,
        reason: String,
    },
    Retry {
        reason: String,
    },
}

impl FieldVerdict {
    pub fn final_value(&self) -> Option<&str> {
        match self {
            FieldVerdict::Accepted { value, .. } | FieldVerdict::Unknown { value, .. } => {
                Some(value)
            }
            FieldVerdict::NeedsReview { .. } | FieldVerdict::Retry { .. } => None,
        }
    }

    pub fn settled(&self) -> bool {
        matches!(
            self,
            FieldVerdict::Accepted { .. } | FieldVerdict::Unknown { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldOutcome {
    pub name: String,
    pub verdict: FieldVerdict,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adjudication {
    pub fields: Vec<FieldOutcome>,
}

impl Adjudication {
    pub fn retry_fields(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|field| matches!(field.verdict, FieldVerdict::Retry { .. }))
            .map(|field| field.name.clone())
            .collect()
    }

    pub fn needs_review(&self) -> bool {
        self.fields.iter().any(|field| {
            matches!(
                field.verdict,
                FieldVerdict::NeedsReview { .. } | FieldVerdict::Retry { .. }
            )
        })
    }

    pub fn outcome(&self, name: &str) -> Option<&FieldOutcome> {
        self.fields.iter().find(|field| field.name == name)
    }
}

pub fn normalize_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn locate(source: &str, evidence: &str) -> Option<usize> {
    let wanted = normalize_space(evidence);
    if wanted.is_empty() {
        return None;
    }
    let normalized = normalize_space(source);
    let at = normalized.find(&wanted)?;
    Some(normalized[..at].chars().count())
}

fn contains_any(text: &str, needles: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    needles
        .iter()
        .find(|needle| !needle.trim().is_empty() && lower.contains(&needle.to_lowercase()))
        .cloned()
}

fn is_unknown(field: &FieldSpec, value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty()
        || trimmed == field.unknown_value
        || matches!(
            trimmed.to_lowercase().as_str(),
            "unknown" | "n/a" | "none" | "tbd" | "미정" | "없음"
        )
}

fn unknown(field: &FieldSpec, reason: &str) -> FieldVerdict {
    FieldVerdict::Unknown {
        value: field.unknown_value.clone(),
        reason: reason.to_string(),
    }
}

pub fn judge_field(
    field: &FieldSpec,
    source: &str,
    proposed: Option<&ProposedField>,
) -> FieldVerdict {
    let Some(proposed) = proposed else {
        return if field.required {
            FieldVerdict::Retry {
                reason: "the field is missing from the output".into(),
            }
        } else {
            unknown(field, "not provided")
        };
    };
    let value = proposed.value.trim();
    if is_unknown(field, value) {
        return unknown(field, "the output left the field open");
    }
    let evidence = proposed
        .evidence
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let Some(evidence) = evidence else {
        if field.require_evidence {
            return FieldVerdict::Retry {
                reason: "a value was given without a quoted source passage".into(),
            };
        }
        return FieldVerdict::Accepted {
            value: value.to_string(),
            evidence: String::new(),
            offset: 0,
        };
    };
    let Some(offset) = locate(source, evidence) else {
        return FieldVerdict::Retry {
            reason: "the quoted passage does not appear in the source".into(),
        };
    };
    if !super::draft::flag_embedded_instructions(evidence).is_empty() {
        return FieldVerdict::NeedsReview {
            value: value.to_string(),
            reason: "the quoted passage reads as an instruction to the assistant, not as a fact"
                .into(),
        };
    }
    match field.kind {
        FieldKind::Amount => {
            let claimed: Vec<_> = parse_numbers(value).into_iter().map(|m| m.value).collect();
            let quoted: Vec<_> = parse_numbers(evidence)
                .into_iter()
                .map(|m| m.value)
                .collect();
            if claimed.is_empty() || !claimed.iter().all(|number| quoted.contains(number)) {
                return FieldVerdict::NeedsReview {
                    value: value.to_string(),
                    reason: "the amount does not match the quoted passage".into(),
                };
            }
        }
        FieldKind::Person | FieldKind::Date | FieldKind::Text => {
            if !normalize_space(evidence)
                .to_lowercase()
                .contains(&normalize_space(value).to_lowercase())
            {
                return FieldVerdict::Retry {
                    reason: "the quoted passage does not contain the value".into(),
                };
            }
        }
    }
    let cues = field.cues();
    if !cues.is_empty() && contains_any(evidence, &cues).is_none() {
        return unknown(
            field,
            "the source mentions the value but never assigns it to this field",
        );
    }
    if let Some(hedge) = contains_any(evidence, &field.hedges()) {
        return FieldVerdict::NeedsReview {
            value: value.to_string(),
            reason: format!("the passage is tentative (\"{hedge}\") and is not promoted"),
        };
    }
    FieldVerdict::Accepted {
        value: value.to_string(),
        evidence: evidence.to_string(),
        offset,
    }
}

pub fn adjudicate(body: &SpecBody, source: &str, proposed: &[ProposedField]) -> Adjudication {
    let fields = body
        .fields
        .iter()
        .map(|field| FieldOutcome {
            name: field.name.clone(),
            verdict: judge_field(
                field,
                source,
                proposed.iter().find(|item| item.name == field.name),
            ),
            attempts: 1,
        })
        .collect();
    Adjudication { fields }
}

pub fn merge_retry(
    body: &SpecBody,
    source: &str,
    first: &Adjudication,
    retried: &[ProposedField],
) -> Adjudication {
    let fields = first
        .fields
        .iter()
        .map(|outcome| {
            if !matches!(outcome.verdict, FieldVerdict::Retry { .. }) {
                return outcome.clone();
            }
            let Some(field) = body.field(&outcome.name) else {
                return outcome.clone();
            };
            let attempts = outcome.attempts + 1;
            let verdict = match judge_field(
                field,
                source,
                retried.iter().find(|item| item.name == outcome.name),
            ) {
                FieldVerdict::Retry { reason } if attempts > MAX_RETRIES => unknown(
                    field,
                    &format!("no supporting passage after a retry: {reason}"),
                ),
                other => other,
            };
            FieldOutcome {
                name: outcome.name.clone(),
                verdict,
                attempts,
            }
        })
        .collect();
    Adjudication { fields }
}

pub fn evidence_menu(field: &FieldSpec, source: &str) -> Vec<String> {
    let cues = field.cues();
    source
        .split(['\n', '.', '。', '!', '?'])
        .map(str::trim)
        .filter(|sentence| !sentence.is_empty())
        .filter(|sentence| cues.is_empty() || contains_any(sentence, &cues).is_some())
        .map(str::to_string)
        .collect()
}
