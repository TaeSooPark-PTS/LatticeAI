//! Shared v16.3 adapter ("Add-ons") contracts with zero I/O.

use std::any::Any;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::actionable::{ActionCode, ActionableError, LocalizedText};
use crate::cancel::CancelHandle;
use crate::contract::Version;
use crate::error::{HarnessError, HarnessResult};
use crate::BoxFuture;

/// Fixed-point unit scale (`1000` equals `1.0`).
pub const SCALE_UNIT_MILLI: u16 = 1_000;

/// Maximum number of active adapters permitted per request in contract `1.0`.
pub const MAX_ADAPTERS_V1: usize = 1;

/// Content-addressed identifier for a verified or registered adapter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdapterId(String);

impl AdapterId {
    /// Creates an adapter identifier after validating that it is non-empty.
    pub fn new(raw: impl Into<String>) -> HarnessResult<Self> {
        let value = raw.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(HarnessError::invalid("adapter id must not be empty"));
        }
        Ok(Self(trimmed.to_string()))
    }

    /// Returns the raw identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AdapterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for AdapterId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for AdapterId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

/// One adapter paired with its integer milli-scale (`1000` = `1.0`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AdapterUse {
    pub adapter: AdapterId,
    pub scale_milli: u16,
}

impl AdapterUse {
    /// Creates an adapter reference with explicit milli-scale.
    pub fn new(adapter: AdapterId, scale_milli: u16) -> Self {
        Self {
            adapter,
            scale_milli,
        }
    }

    /// Creates an adapter reference at unit scale (`1.0`).
    pub fn unit(adapter: AdapterId) -> Self {
        Self::new(adapter, SCALE_UNIT_MILLI)
    }
}

/// Ordered list of adapters selected for a request or teammate.
///
/// An empty list always represents the base model with no adapter applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdapterSelection(Vec<AdapterUse>);

impl AdapterSelection {
    /// Creates an empty selection representing the base model.
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    /// Creates a selection containing a single adapter use.
    pub fn single(entry: AdapterUse) -> Self {
        Self(vec![entry])
    }

    /// Creates a selection from an arbitrary list of adapter uses.
    pub fn from_uses(entries: Vec<AdapterUse>) -> Self {
        Self(entries)
    }

    /// Returns the underlying slice of selected adapters.
    pub fn as_slice(&self) -> &[AdapterUse] {
        &self.0
    }

    /// Returns `true` when no adapter is selected (base model only).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the number of selected adapters.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Validates that the selection complies with contract `1.0` limits.
    pub fn validate_v1(&self) -> HarnessResult<()> {
        if self.0.len() > MAX_ADAPTERS_V1 {
            return Err(HarnessError::invalid(format!(
                "adapter contract 1.0 permits at most {MAX_ADAPTERS_V1} active adapter, got {}",
                self.0.len()
            )));
        }
        for entry in &self.0 {
            if entry.adapter.as_str().trim().is_empty() {
                return Err(HarnessError::invalid("adapter id must not be empty"));
            }
            if entry.scale_milli == 0 {
                return Err(HarnessError::invalid(
                    "selected adapter scale_milli must be greater than zero",
                ));
            }
        }
        Ok(())
    }
}

/// Provenance class that grants load eligibility to an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterOrigin {
    Official,
    Pinned,
}

/// Lifecycle state of an adapter managed by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterState {
    Found,
    Verified,
    Evaluating,
    Ready,
    Rejected,
    Attaching,
    Attached,
    Detaching,
    Failed,
    Blocked,
    Revoked,
}

/// Canonical model, engine, and adapter tuple shared across LoRA, Swarm, and UI.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExecutionTarget {
    pub model_id: String,
    pub engine: String,
    #[serde(default)]
    pub adapters: AdapterSelection,
}

impl ExecutionTarget {
    /// Creates a target for the base model with no adapter selected.
    pub fn base(model_id: impl Into<String>, engine: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            engine: engine.into(),
            adapters: AdapterSelection::empty(),
        }
    }

    /// Creates a target with an explicit adapter selection.
    pub fn with_adapters(
        model_id: impl Into<String>,
        engine: impl Into<String>,
        adapters: AdapterSelection,
    ) -> Self {
        Self {
            model_id: model_id.into(),
            engine: engine.into(),
            adapters,
        }
    }
}

/// Snapshot of an engine attachment and its current lease count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentView {
    pub target: ExecutionTarget,
    pub state: AdapterState,
    pub generation: u64,
    pub resident_bytes: u64,
    pub active_leases: u32,
}

/// Request payload for manually attaching an adapter to a running engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachRequest {
    pub adapter: AdapterId,
    pub model_id: String,
    pub engine: String,
    pub expected_generation: u64,
    pub idempotency_key: String,
    #[serde(default)]
    pub force: bool,
}

/// Request payload for manually detaching an adapter from a running engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachRequest {
    pub adapter: AdapterId,
    pub model_id: String,
    pub engine: String,
    pub expected_generation: u64,
    pub idempotency_key: String,
    #[serde(default)]
    pub force: bool,
}

/// RAII lease guarding a target model and adapter generation against eviction.
///
/// The host attaches its `ModelLease` as an opaque guard so both Swarm and
/// adapter callers share one unified lease count per resident model.
pub struct AdapterLease {
    target: ExecutionTarget,
    generation: u64,
    _guard: Option<Box<dyn Any + Send + Sync>>,
}

impl AdapterLease {
    /// Creates a lease holding an opaque RAII guard (such as `ModelLease`).
    pub fn with_guard<G>(target: ExecutionTarget, generation: u64, guard: G) -> Self
    where
        G: Any + Send + Sync,
    {
        Self {
            target,
            generation,
            _guard: Some(Box::new(guard)),
        }
    }

    /// Creates a lease without a backing guard for contract tests and mocks.
    pub fn detached(target: ExecutionTarget, generation: u64) -> Self {
        Self {
            target,
            generation,
            _guard: None,
        }
    }

    /// Returns the execution target covered by this lease.
    pub fn target(&self) -> &ExecutionTarget {
        &self.target
    }

    /// Returns the attachment generation pinned by this lease.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns `true` if this lease still matches the active engine generation.
    pub fn matches_generation(&self, active_generation: u64) -> bool {
        self.generation == active_generation
    }
}

impl fmt::Debug for AdapterLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdapterLease")
            .field("target", &self.target)
            .field("generation", &self.generation)
            .field("guarded", &self._guard.is_some())
            .finish()
    }
}

/// Runtime contract implemented by the host backend for adapter operations.
pub trait AdapterRuntime: Send + Sync {
    /// Attaches an adapter under `expected_generation` control.
    fn attach<'a>(
        &'a self,
        request: AttachRequest,
        cancel: CancelHandle,
    ) -> BoxFuture<'a, HarnessResult<AttachmentView>>;

    /// Detaches an adapter under `expected_generation` control.
    fn detach<'a>(&'a self, request: DetachRequest)
        -> BoxFuture<'a, HarnessResult<AttachmentView>>;

    /// Acquires a unified lease for `target`.
    fn lease<'a>(
        &'a self,
        target: &'a ExecutionTarget,
    ) -> BoxFuture<'a, HarnessResult<AdapterLease>>;

    /// Returns a snapshot of all current attachments.
    fn snapshot(&self) -> Vec<AttachmentView>;
}

/// Server-sent event emitted on `GET /models/adapters/events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AdapterEvent {
    AdapterStateChanged {
        contract: Version,
        seq: u64,
        at_ms: u64,
        adapter: AdapterId,
        model_id: String,
        engine: String,
        generation: u64,
        state: AdapterState,
    },
    AdapterBlocked {
        contract: Version,
        seq: u64,
        at_ms: u64,
        adapter: AdapterId,
        model_id: String,
        engine: String,
        generation: u64,
        state: AdapterState,
        expected_sha256: String,
        found_sha256: String,
    },
    AdapterRevoked {
        contract: Version,
        seq: u64,
        at_ms: u64,
        adapter: AdapterId,
        model_id: String,
        engine: String,
        generation: u64,
        state: AdapterState,
    },
}

impl AdapterEvent {
    /// Returns the monotonic stream sequence number for gap detection.
    pub fn seq(&self) -> u64 {
        match self {
            Self::AdapterStateChanged { seq, .. }
            | Self::AdapterBlocked { seq, .. }
            | Self::AdapterRevoked { seq, .. } => *seq,
        }
    }

    /// Returns the attachment generation carried by this event.
    pub fn generation(&self) -> u64 {
        match self {
            Self::AdapterStateChanged { generation, .. }
            | Self::AdapterBlocked { generation, .. }
            | Self::AdapterRevoked { generation, .. } => *generation,
        }
    }
}

/// Stable machine-readable reason codes carried alongside `ActionableError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterErrorReason {
    NotRegistered,
    UntrustedSignature,
    Revoked,
    WorkspaceMismatch,
    StaleGeneration,
    Busy,
    NotEvaluated,
    NotAttached,
    PinMismatch,
    DigestMismatch,
    BaseMismatch,
    UnsupportedMethod,
    UnsupportedEngine,
    MalformedAdapter,
    AdapterBudget,
    AdapterUnavailable,
}

impl AdapterErrorReason {
    /// Returns the stable snake_case reason slug.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotRegistered => "not_registered",
            Self::UntrustedSignature => "untrusted_signature",
            Self::Revoked => "revoked",
            Self::WorkspaceMismatch => "workspace_mismatch",
            Self::StaleGeneration => "stale_generation",
            Self::Busy => "busy",
            Self::NotEvaluated => "not_evaluated",
            Self::NotAttached => "not_attached",
            Self::PinMismatch => "pin_mismatch",
            Self::DigestMismatch => "digest_mismatch",
            Self::BaseMismatch => "base_mismatch",
            Self::UnsupportedMethod => "unsupported_method",
            Self::UnsupportedEngine => "unsupported_engine",
            Self::MalformedAdapter => "malformed_adapter",
            Self::AdapterBudget => "adapter_budget",
            Self::AdapterUnavailable => "adapter_unavailable",
        }
    }

    /// Parses a stable snake_case reason slug.
    pub fn parse(raw: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
    }

    /// Maps the reason to its existing `ActionCode` without expanding that enum.
    pub const fn action_code(self) -> ActionCode {
        match self {
            Self::NotRegistered
            | Self::UntrustedSignature
            | Self::Revoked
            | Self::WorkspaceMismatch => ActionCode::PolicyDenied,
            Self::StaleGeneration
            | Self::Busy
            | Self::NotEvaluated
            | Self::NotAttached
            | Self::UnsupportedMethod
            | Self::UnsupportedEngine
            | Self::MalformedAdapter => ActionCode::InvalidRequest,
            Self::PinMismatch | Self::DigestMismatch | Self::BaseMismatch => {
                ActionCode::ChecksumMismatch
            }
            Self::AdapterBudget => ActionCode::InsufficientMemory,
            Self::AdapterUnavailable => ActionCode::BackendOffline,
        }
    }

    /// Returns the HTTP status code mandated by the v16.3 unified contract.
    pub const fn http_status(self) -> u16 {
        match self {
            Self::NotRegistered
            | Self::UntrustedSignature
            | Self::Revoked
            | Self::WorkspaceMismatch => 403,
            Self::StaleGeneration
            | Self::Busy
            | Self::NotEvaluated
            | Self::NotAttached
            | Self::PinMismatch
            | Self::DigestMismatch
            | Self::BaseMismatch => 409,
            Self::UnsupportedMethod | Self::UnsupportedEngine | Self::MalformedAdapter => 400,
            Self::AdapterBudget | Self::AdapterUnavailable => 503,
        }
    }

    /// Builds a localized `ActionableError` adhering to the "Add-ons" terminology rule.
    pub fn to_actionable_error(self) -> ActionableError {
        let (en, ko) = match self {
            Self::NotRegistered => (
                "This add-on is not registered yet. Register it before use.",
                "이 특화 팩은 아직 등록되지 않았습니다. 사용하기 전에 등록해 주세요.",
            ),
            Self::UntrustedSignature => (
                "This add-on's signature could not be trusted.",
                "이 특화 팩의 서명을 신뢰할 수 없습니다.",
            ),
            Self::Revoked => (
                "This add-on has been revoked and cannot be used.",
                "이 특화 팩은 폐기되어 사용할 수 없습니다.",
            ),
            Self::WorkspaceMismatch => (
                "This add-on is not available in the current workspace.",
                "현재 작업 공간에서는 이 특화 팩을 사용할 수 없습니다.",
            ),
            Self::StaleGeneration => (
                "The model state changed. Refresh and try again.",
                "모델 상태가 변경되었습니다. 새로 고친 뒤 다시 시도해 주세요.",
            ),
            Self::Busy => (
                "This model is currently in use. Wait for running requests to finish and try again.",
                "이 모델은 현재 사용 중입니다. 실행 중인 요청이 끝난 뒤 다시 시도해 주세요.",
            ),
            Self::NotEvaluated => (
                "This add-on has not passed its check yet.",
                "이 특화 팩은 아직 확인을 통과하지 않았습니다.",
            ),
            Self::NotAttached => (
                "This add-on is not currently in use with the selected model.",
                "이 특화 팩은 선택한 모델에서 현재 사용 중이 아닙니다.",
            ),
            Self::PinMismatch | Self::DigestMismatch => (
                "The file has changed, so this add-on was stopped.",
                "파일이 바뀌어 이 특화 팩을 중지했습니다.",
            ),
            Self::BaseMismatch => (
                "This add-on does not match the selected base model.",
                "이 특화 팩은 선택한 기본 모델과 일치하지 않습니다.",
            ),
            Self::UnsupportedMethod => (
                "This add-on method is not supported.",
                "이 특화 팩 방식은 지원하지 않습니다.",
            ),
            Self::UnsupportedEngine => (
                "This model engine does not support this add-on.",
                "이 모델 엔진에서는 이 특화 팩을 지원하지 않습니다.",
            ),
            Self::MalformedAdapter => (
                "This add-on file is incomplete or unreadable.",
                "이 특화 팩 파일이 손상되었거나 읽을 수 없습니다.",
            ),
            Self::AdapterBudget => (
                "There is not enough free memory to load this add-on right now.",
                "지금은 이 특화 팩을 불러올 여유 메모리가 부족합니다.",
            ),
            Self::AdapterUnavailable => (
                "This add-on is not available now. Nothing was answered without it.",
                "지금은 이 특화 팩을 쓸 수 없습니다. 특화 팩 없이 대신 답하지 않았습니다.",
            ),
        };
        let mut error = ActionableError::new(self.action_code())
            .with_detail(self.as_str())
            .with_explanation(LocalizedText {
                key: format!("addons.reason.{}", self.as_str()),
                en: en.to_string(),
                ko: ko.to_string(),
            });
        error.message = en.to_string();
        error
    }
}

impl fmt::Display for AdapterErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
