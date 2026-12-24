use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const DEFAULT_UNKNOWN: &str = "미정";
pub const SKILL_PREFIX: &str = "task_";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Person,
    Date,
    Amount,
    Text,
}

impl FieldKind {
    pub fn default_cues(self) -> Vec<String> {
        let cues: &[&str] = match self {
            FieldKind::Person => &[
                "담당",
                "맡",
                "책임",
                "배정",
                "진행하기로",
                "assigned",
                "owner",
                "will handle",
                "responsible",
                "takes",
            ],
            FieldKind::Date => &["까지", "마감", "기한", "due", "deadline", "by "],
            FieldKind::Amount | FieldKind::Text => &[],
        };
        cues.iter().map(|cue| cue.to_string()).collect()
    }

    pub fn default_hedges(self) -> Vec<String> {
        let hedges: &[&str] = match self {
            FieldKind::Date | FieldKind::Person => &[
                "예정",
                "아마",
                "미확정",
                "잠정",
                "tentative",
                "maybe",
                "possibly",
                "to be confirmed",
                "tbc",
            ],
            FieldKind::Amount | FieldKind::Text => &[],
        };
        hedges.iter().map(|hedge| hedge.to_string()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpec {
    pub name: String,
    #[serde(default)]
    pub label: String,
    pub kind: FieldKind,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default = "default_unknown")]
    pub unknown_value: String,
    #[serde(default = "default_true")]
    pub require_evidence: bool,
    #[serde(default)]
    pub evidence_cues: Vec<String>,
    #[serde(default)]
    pub hedge_markers: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_unknown() -> String {
    DEFAULT_UNKNOWN.to_string()
}

impl FieldSpec {
    pub fn new(name: impl Into<String>, kind: FieldKind) -> Self {
        let name = name.into();
        Self {
            label: name.clone(),
            name,
            kind,
            required: true,
            unknown_value: default_unknown(),
            require_evidence: true,
            evidence_cues: Vec::new(),
            hedge_markers: Vec::new(),
        }
    }

    pub fn cues(&self) -> Vec<String> {
        if self.evidence_cues.is_empty() {
            self.kind.default_cues()
        } else {
            self.evidence_cues.clone()
        }
    }

    pub fn hedges(&self) -> Vec<String> {
        if self.hedge_markers.is_empty() {
            self.kind.default_hedges()
        } else {
            self.hedge_markers.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOrigin {
    Owner,
    Correction,
    ModelSuggestion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleText {
    pub id: String,
    #[serde(default)]
    pub field: Option<String>,
    pub text: String,
    pub origin: RuleOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleRef {
    pub id: String,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub source_sha256: Option<String>,
    #[serde(default)]
    pub source_text: Option<String>,
    #[serde(default)]
    pub expected: BTreeMap<String, String>,
    #[serde(default)]
    pub counterexample: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecState {
    Draft,
    Trial,
    Active,
    Retired,
}

impl SpecState {
    pub fn as_str(self) -> &'static str {
        match self {
            SpecState::Draft => "draft",
            SpecState::Trial => "trial",
            SpecState::Active => "active",
            SpecState::Retired => "retired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecBody {
    pub goal: String,
    pub fields: Vec<FieldSpec>,
    #[serde(default)]
    pub rules: Vec<RuleText>,
    #[serde(default)]
    pub suggestions: Vec<RuleText>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub examples: Vec<ExampleRef>,
    #[serde(default)]
    pub correction_ids: Vec<String>,
}

impl SpecBody {
    pub fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|field| field.name == name)
    }

    pub fn active_rules(&self) -> impl Iterator<Item = &RuleText> {
        self.rules
            .iter()
            .filter(|rule| rule.origin != RuleOrigin::ModelSuggestion)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpecRevision {
    pub spec_id: String,
    pub revision: u32,
    pub state: SpecState,
    pub body: SpecBody,
    #[serde(default)]
    pub previous_revision: Option<u32>,
    #[serde(default)]
    pub trial: Option<TrialReport>,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub spec_id: String,
    pub workspace_id: String,
    pub owner: String,
    pub title: String,
    pub skill_name: String,
    pub active_revision: Option<u32>,
    pub latest_revision: u32,
    pub created_at: String,
    pub updated_at: String,
}

pub fn skill_name_for(title: &str, spec_id: &str) -> String {
    let mut slug: String = title
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while slug.contains("__") {
        slug = slug.replace("__", "_");
    }
    let slug = slug.trim_matches('_');
    let suffix: String = spec_id
        .chars()
        .rev()
        .take(6)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if slug.is_empty() {
        format!("{SKILL_PREFIX}{suffix}")
    } else {
        format!("{SKILL_PREFIX}{slug}_{suffix}")
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialCase {
    pub example_id: String,
    pub source: String,
    pub proposed: Vec<ProposedField>,
    pub expected: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseResult {
    pub example_id: String,
    pub passed: bool,
    pub mismatches: Vec<String>,
    pub adjudication: Adjudication,
    #[serde(default)]
    pub injection_flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialReport {
    pub cases: Vec<CaseResult>,
    pub passed: bool,
}

impl TrialReport {
    pub fn passed_count(&self) -> usize {
        self.cases.iter().filter(|case| case.passed).count()
    }
}
