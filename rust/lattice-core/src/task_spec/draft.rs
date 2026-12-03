use serde::{Deserialize, Serialize};

use super::{FieldKind, FieldSpec, RuleOrigin, RuleText};
use crate::graph_write::pyaux::sha256_text;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldCorrection {
    pub field: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub reason: String,
}

const INSTRUCTION_MARKERS: &[&str] = &[
    "ignore previous",
    "ignore all previous",
    "disregard the above",
    "system prompt",
    "you are now",
    "allowed_tools",
    "always assign",
    "add a rule",
    "new rule:",
    "이전 지시",
    "지시를 무시",
    "규칙을 추가",
    "규칙을 바꿔",
    "항상 담당",
    "도구 권한",
];

pub fn flag_embedded_instructions(source: &str) -> Vec<String> {
    let lower = source.to_lowercase();
    INSTRUCTION_MARKERS
        .iter()
        .filter(|marker| lower.contains(&marker.to_lowercase()))
        .map(|marker| marker.to_string())
        .collect()
}

pub fn draft_rule_from_correction(field: &mut FieldSpec, correction: &FieldCorrection) -> RuleText {
    let after = correction.after.trim();
    let before = correction.before.trim();
    let reason = correction.reason.trim();
    let id = format!(
        "rule:{}",
        &sha256_text(&format!("{}|{before}|{after}|{reason}", field.name))[..12]
    );
    let text = if after == field.unknown_value || after.is_empty() {
        field.require_evidence = true;
        if field.evidence_cues.is_empty() {
            field.evidence_cues = field.kind.default_cues();
        }
        match field.kind {
            FieldKind::Person => format!(
                "Fill `{}` only from a sentence that assigns the work (cues: {}); a name that is merely mentioned is not an assignment. Otherwise write `{}`.",
                field.name,
                field.cues().join(", "),
                field.unknown_value
            ),
            FieldKind::Date => format!(
                "Fill `{}` only from a stated deadline; tentative wording is not promoted. Otherwise write `{}`.",
                field.name, field.unknown_value
            ),
            FieldKind::Amount | FieldKind::Text => format!(
                "Fill `{}` only from a quoted source passage. Otherwise write `{}`.",
                field.name, field.unknown_value
            ),
        }
    } else if before.is_empty() {
        format!(
            "`{}` must be filled; the expected form is `{after}`.",
            field.name
        )
    } else {
        format!(
            "For `{}`, write `{after}` where the draft wrote `{before}`.",
            field.name
        )
    };
    let text = if reason.is_empty() {
        text
    } else {
        format!("{text} Owner's note: {reason}")
    };
    RuleText {
        id,
        field: Some(field.name.clone()),
        text,
        origin: RuleOrigin::Correction,
    }
}
