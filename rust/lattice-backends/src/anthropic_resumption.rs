use lattice_harness_api::model::{GenerationResponse, TokenUsage};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_RESUMES: u32 = 3;
pub const DEFAULT_MAX_CUMULATIVE_TOKENS: u64 = 200_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptCacheTtl {
    #[default]
    Default5m,
    OneHour,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResumptionCapReason {
    MaxResumesReached {
        resume_count: u32,
        max_resumes: u32,
    },
    TokenCeilingExceeded {
        cumulative_tokens: u64,
        max_tokens: u64,
    },
    CostCeilingExceeded {
        cumulative_cost_usd: f64,
        max_cost_usd: f64,
    },
}

impl std::fmt::Display for ResumptionCapReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MaxResumesReached {
                resume_count,
                max_resumes,
            } => write!(f, "max_resumes_reached ({resume_count}/{max_resumes})"),
            Self::TokenCeilingExceeded {
                cumulative_tokens,
                max_tokens,
            } => write!(
                f,
                "token_ceiling_exceeded ({cumulative_tokens}/{max_tokens} tokens)"
            ),
            Self::CostCeilingExceeded {
                cumulative_cost_usd,
                max_cost_usd,
            } => write!(
                f,
                "cost_ceiling_exceeded (${cumulative_cost_usd:.6}/${max_cost_usd:.6})"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResumptionConfig {
    pub enabled: bool,
    pub long_running_task: bool,
    pub max_resumes: u32,
    pub max_cumulative_tokens: Option<u64>,
    pub max_cumulative_cost_usd: Option<f64>,
}

impl Default for ResumptionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            long_running_task: false,
            max_resumes: DEFAULT_MAX_RESUMES,
            max_cumulative_tokens: Some(DEFAULT_MAX_CUMULATIVE_TOKENS),
            max_cumulative_cost_usd: None,
        }
    }
}

impl ResumptionConfig {
    pub fn opt_in_long_task() -> Self {
        Self {
            enabled: true,
            long_running_task: true,
            ..Self::default()
        }
    }

    pub fn with_max_resumes(mut self, max_resumes: u32) -> Self {
        self.max_resumes = max_resumes;
        self
    }

    pub fn with_max_cumulative_tokens(mut self, max_tokens: u64) -> Self {
        self.max_cumulative_tokens = Some(max_tokens);
        self
    }

    pub fn with_max_cumulative_cost_usd(mut self, max_cost_usd: f64) -> Self {
        self.max_cumulative_cost_usd = Some(max_cost_usd);
        self
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.long_running_task
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResumptionMetadata {
    pub beta_header_sent: bool,
    pub cache_ttl: PromptCacheTtl,
    pub resume_count: u32,
    pub cumulative_usage: TokenUsage,
    pub cumulative_cached_tokens: u64,
    pub cumulative_cost_usd: f64,
    pub cap_hit_reason: Option<ResumptionCapReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResumableGenerationResponse {
    pub response: GenerationResponse,
    pub resumption: ResumptionMetadata,
}
