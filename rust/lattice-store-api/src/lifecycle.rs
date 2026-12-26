use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn default_lifecycle_version() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeLifecycleState {
    #[default]
    Active,
    Superseded,
    Deprecated,
    Disputed,
    PendingVerification,
}

impl KnowledgeLifecycleState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Deprecated => "deprecated",
            Self::Disputed => "disputed",
            Self::PendingVerification => "pending_verification",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "active" => Some(Self::Active),
            "superseded" => Some(Self::Superseded),
            "deprecated" => Some(Self::Deprecated),
            "disputed" => Some(Self::Disputed),
            "pending_verification" | "pending-verification" | "pending" => {
                Some(Self::PendingVerification)
            }
            _ => None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }

    pub fn is_superseded_or_deprecated(&self) -> bool {
        matches!(self, Self::Superseded | Self::Deprecated)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleHistoryEntry {
    pub timestamp: String,
    pub state: KnowledgeLifecycleState,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default = "default_lifecycle_version")]
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeLifecycleMetadata {
    #[serde(default)]
    pub state: KnowledgeLifecycleState,
    #[serde(default = "default_lifecycle_version")]
    pub version: u32,
    #[serde(default)]
    pub effective_from: Option<String>,
    #[serde(default)]
    pub valid_until: Option<String>,
    #[serde(default)]
    pub deprecated_at: Option<String>,
    #[serde(default)]
    pub authority: Option<String>,
    #[serde(default)]
    pub approver: Option<String>,
    #[serde(default)]
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub supersedes: Vec<String>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
    #[serde(default)]
    pub evidence_node_ids: Vec<String>,
    #[serde(default)]
    pub history: Vec<LifecycleHistoryEntry>,
}

impl Default for KnowledgeLifecycleMetadata {
    fn default() -> Self {
        Self {
            state: KnowledgeLifecycleState::Active,
            version: default_lifecycle_version(),
            effective_from: None,
            valid_until: None,
            deprecated_at: None,
            authority: None,
            approver: None,
            superseded_by: None,
            supersedes: Vec::new(),
            conflicts_with: Vec::new(),
            evidence_node_ids: Vec::new(),
            history: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KnowledgeLifecycleUpdate {
    #[serde(default)]
    pub state: Option<KnowledgeLifecycleState>,
    #[serde(default)]
    pub version: Option<u32>,
    #[serde(default)]
    pub effective_from: Option<String>,
    #[serde(default)]
    pub valid_until: Option<String>,
    #[serde(default)]
    pub deprecated_at: Option<String>,
    #[serde(default)]
    pub authority: Option<String>,
    #[serde(default)]
    pub approver: Option<String>,
    #[serde(default)]
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub supersedes: Vec<String>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
    #[serde(default)]
    pub evidence_node_ids: Vec<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub bump_version: bool,
}

pub fn read_lifecycle_from_metadata(
    metadata: &Map<String, Value>,
    superseded_by: Option<&str>,
    valid_from: Option<&str>,
    valid_to: Option<&str>,
) -> KnowledgeLifecycleMetadata {
    let mut lifecycle = metadata
        .get("lifecycle")
        .and_then(|raw| serde_json::from_value::<KnowledgeLifecycleMetadata>(raw.clone()).ok())
        .unwrap_or_default();

    let clean_sup = superseded_by.map(str::trim).filter(|s| !s.is_empty());
    if lifecycle.superseded_by.is_none() {
        if let Some(sup) = clean_sup {
            lifecycle.superseded_by = Some(sup.to_string());
        }
    }
    if lifecycle.superseded_by.is_some() && lifecycle.state == KnowledgeLifecycleState::Active {
        lifecycle.state = KnowledgeLifecycleState::Superseded;
    }
    if lifecycle.effective_from.is_none() {
        lifecycle.effective_from = valid_from
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    if lifecycle.valid_until.is_none() {
        lifecycle.valid_until = valid_to
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    if lifecycle.version == 0 {
        lifecycle.version = 1;
    }
    lifecycle
}
