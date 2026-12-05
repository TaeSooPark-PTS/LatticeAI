pub const CLOUD_API_KEY_ENV: &str = "LATTICEAI_CLOUD_API_KEY";
pub const CLOUD_BASE_URL_ENV: &str = "LATTICEAI_CLOUD_BASE_URL";
pub const CLOUD_MODEL_ENV: &str = "LATTICEAI_CLOUD_MODEL";
pub const DEFAULT_CLOUD_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_CLOUD_BASE_URL: &str = "https://api.openai.com/v1";

pub const HYBRID_SYSTEM_PROMPT: &str =
    "You are assisting a user whose private Knowledge Graph lives on their machine.      Use only the provided context. If the context is insufficient, say so honestly.";

mod adapter;
mod budget;
mod cli_backend;
mod expansion;
pub mod keyref;
mod provider;

pub use adapter::{cloud_egress_event, CloudTurnResult, EgressAudit, OpenAiCompatibleAdapter};
pub use budget::{
    budget_for, record_budget, reset_budget, scope_key, settle_budget, try_reserve_budget,
    TokenBudget, MAX_BUDGET_SCOPES,
};
pub use expansion::{
    extract_candidates, ingest_expansion, plan_kg_expansion, plan_kg_expansion_rich, ExpansionPlan,
    ReviewSink,
};
pub use provider::{
    compose_prompt, CloudMode, CloudProvider, CloudStatus, ResolveInput, AGY_DEFAULT_MODEL,
    CLI_TIMEOUT, CLOUD_PROVIDER_FILE, GROK_DEFAULT_MODEL,
};
