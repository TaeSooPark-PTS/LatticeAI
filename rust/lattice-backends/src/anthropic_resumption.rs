use lattice_harness_api::model::{GenerationResponse, ModelCapabilityProfile, TokenUsage};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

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

pub(super) fn is_incomplete_event(event: &Value) -> bool {
    event.get("incomplete").and_then(Value::as_bool) == Some(true)
        || event
            .get("delta")
            .and_then(|d| d.get("incomplete"))
            .and_then(Value::as_bool)
            == Some(true)
        || event
            .get("content_block")
            .and_then(|b| b.get("incomplete"))
            .and_then(Value::as_bool)
            == Some(true)
}

pub(super) fn is_replayed_event(event: &Value) -> bool {
    event.get("replayed").and_then(Value::as_bool) == Some(true)
        || event
            .get("delta")
            .and_then(|d| d.get("replayed"))
            .and_then(Value::as_bool)
            == Some(true)
}

pub(super) fn extract_resumption(event: &Value) -> Option<String> {
    let from_delta = event
        .get("delta")
        .and_then(|d| d.get("stop_details"))
        .and_then(|details| details.get("resumption"));
    let from_root = event
        .get("stop_details")
        .and_then(|details| details.get("resumption"));
    let resumption = from_delta.or(from_root)?;
    let kind = resumption.get("type").and_then(Value::as_str)?;
    if kind != "available" {
        return None;
    }
    resumption
        .get("token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

fn has_strict_tool(body: &Map<String, Value>) -> bool {
    body.get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool.get("strict").and_then(Value::as_bool) == Some(true))
        })
}

pub(super) fn apply_resumption(
    body: &mut Map<String, Value>,
    resumption_active: bool,
    token: Option<&str>,
) -> HarnessResult<()> {
    let token = token.filter(|value| !value.is_empty());
    if !resumption_active && token.is_none() {
        return Ok(());
    }
    if body.contains_key("output_config") {
        return Err(HarnessError::invalid(
            "anthropic resumption cannot be combined with output_config",
        ));
    }
    if has_strict_tool(body) {
        return Err(HarnessError::invalid(
            "anthropic resumption cannot be combined with strict tools",
        ));
    }
    let field = match token {
        Some(token) => json!({"type": "enabled", "token": token}),
        None => json!({"type": "enabled"}),
    };
    body.insert("resumption".into(), field);
    Ok(())
}

pub(super) fn append_completed_assistant_blocks(
    conversation: &mut Vec<Value>,
    completed_blocks: &[Value],
) {
    if completed_blocks.is_empty() {
        return;
    }
    if let Some(last) = conversation.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("assistant") {
            if let Some(content) = last.get_mut("content").and_then(Value::as_array_mut) {
                content.extend(completed_blocks.iter().cloned());
                return;
            }
        }
    }
    conversation.push(json!({
        "role": "assistant",
        "content": completed_blocks,
    }));
}

pub(super) fn estimate_resumption_cost_usd(
    profile: &ModelCapabilityProfile,
    usage: &TokenUsage,
    cache_ttl: PromptCacheTtl,
) -> f64 {
    let in_rate = profile.cost_per_mtok_in;
    let out_rate = profile.cost_per_mtok_out;
    let cache_write_multiplier = match cache_ttl {
        PromptCacheTtl::Default5m => 1.25,
        PromptCacheTtl::OneHour => 2.0,
    };
    (usage.input as f64 * in_rate
        + usage.output as f64 * out_rate
        + usage.cache_read as f64 * in_rate * 0.1
        + usage.cache_write as f64 * in_rate * cache_write_multiplier)
        / 1_000_000.0
}

fn cumulative_billed_tokens(usage: &TokenUsage) -> u64 {
    usage
        .input
        .saturating_add(usage.output)
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
}

pub(super) fn check_resumption_caps(
    policy: &ResumptionConfig,
    resume_count: u32,
    usage: &TokenUsage,
    cumulative_cost_usd: f64,
) -> Option<ResumptionCapReason> {
    if resume_count >= policy.max_resumes {
        return Some(ResumptionCapReason::MaxResumesReached {
            resume_count,
            max_resumes: policy.max_resumes,
        });
    }
    let cumulative_tokens = cumulative_billed_tokens(usage);
    if let Some(max_tokens) = policy.max_cumulative_tokens {
        if cumulative_tokens >= max_tokens {
            return Some(ResumptionCapReason::TokenCeilingExceeded {
                cumulative_tokens,
                max_tokens,
            });
        }
    }
    if let Some(max_cost_usd) = policy.max_cumulative_cost_usd {
        if !max_cost_usd.is_finite() || max_cost_usd <= 0.0 || cumulative_cost_usd >= max_cost_usd {
            return Some(ResumptionCapReason::CostCeilingExceeded {
                cumulative_cost_usd,
                max_cost_usd,
            });
        }
    }
    None
}

pub(super) enum ActiveBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        partial_json: String,
    },
    Thinking {
        thinking: String,
        signature: String,
    },
    Raw(Value),
}

impl ActiveBlock {
    pub(super) fn from_start(start: Value) -> Self {
        let str_at = |key: &str| {
            start
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        match start.get("type").and_then(Value::as_str) {
            Some("text") => Self::Text {
                text: str_at("text"),
            },
            Some("tool_use") => Self::ToolUse {
                id: str_at("id"),
                name: str_at("name"),
                partial_json: String::new(),
            },
            Some("thinking") => Self::Thinking {
                thinking: str_at("thinking"),
                signature: str_at("signature"),
            },
            _ => Self::Raw(start),
        }
    }
}
