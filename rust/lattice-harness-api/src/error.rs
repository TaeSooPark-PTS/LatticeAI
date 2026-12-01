use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    Transient,
    Permanent,
    Policy,
    Budget,
    Cancelled,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HarnessError {
    PolicyDenied {
        action: String,
        reason: String,
    },
    ApprovalRequired {
        action: String,
        reason: String,
    },
    Ipc {
        detail: String,
    },
    Backend {
        backend: String,
        detail: String,
        transient: bool,
    },
    ModelOutput {
        detail: String,
    },
    Tool {
        tool: String,
        detail: String,
        transient: bool,
    },
    Timeout {
        operation: String,
        millis: u64,
    },
    BudgetExceeded {
        budget: String,
        limit: u64,
        requested: u64,
    },
    InvalidDag {
        detail: String,
    },
    CircuitOpen {
        signature: String,
        failures: u32,
    },
    Cancelled {
        reason: String,
    },
    NotFound {
        what: String,
    },
    InvalidInput {
        detail: String,
    },
    Storage {
        detail: String,
    },
    Unsupported {
        feature: String,
    },
    Internal {
        detail: String,
    },
}

pub type HarnessResult<T> = Result<T, HarnessError>;

impl HarnessError {
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::PolicyDenied { .. } | Self::ApprovalRequired { .. } => ErrorClass::Policy,
            Self::Backend { transient, .. } | Self::Tool { transient, .. } => {
                if *transient {
                    ErrorClass::Transient
                } else {
                    ErrorClass::Permanent
                }
            }
            Self::Timeout { .. } | Self::Ipc { .. } => ErrorClass::Transient,
            Self::BudgetExceeded { .. } | Self::CircuitOpen { .. } => ErrorClass::Budget,
            Self::Cancelled { .. } => ErrorClass::Cancelled,
            Self::ModelOutput { .. }
            | Self::InvalidDag { .. }
            | Self::NotFound { .. }
            | Self::InvalidInput { .. }
            | Self::Unsupported { .. } => ErrorClass::Permanent,
            Self::Storage { .. } | Self::Internal { .. } => ErrorClass::Internal,
        }
    }

    pub fn is_transient(&self) -> bool {
        self.class() == ErrorClass::Transient
    }

    pub fn internal(detail: impl Into<String>) -> Self {
        Self::Internal {
            detail: detail.into(),
        }
    }

    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::InvalidInput {
            detail: detail.into(),
        }
    }

    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound { what: what.into() }
    }

    pub fn unsupported(feature: impl Into<String>) -> Self {
        Self::Unsupported {
            feature: feature.into(),
        }
    }

    pub fn denied(action: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::PolicyDenied {
            action: action.into(),
            reason: reason.into(),
        }
    }

    pub fn tool(tool: impl Into<String>, detail: impl Into<String>, transient: bool) -> Self {
        Self::Tool {
            tool: tool.into(),
            detail: detail.into(),
            transient,
        }
    }

    pub fn backend(backend: impl Into<String>, detail: impl Into<String>, transient: bool) -> Self {
        Self::Backend {
            backend: backend.into(),
            detail: detail.into(),
            transient,
        }
    }

    pub fn ipc(detail: impl Into<String>) -> Self {
        Self::Ipc {
            detail: detail.into(),
        }
    }
}

impl fmt::Display for HarnessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PolicyDenied { action, reason } => {
                write!(formatter, "policy denied {action}: {reason}")
            }
            Self::ApprovalRequired { action, reason } => {
                write!(formatter, "approval required for {action}: {reason}")
            }
            Self::Ipc { detail } => write!(formatter, "ipc failure: {detail}"),
            Self::Backend {
                backend, detail, ..
            } => write!(formatter, "backend {backend} failed: {detail}"),
            Self::ModelOutput { detail } => write!(formatter, "unusable model output: {detail}"),
            Self::Tool { tool, detail, .. } => write!(formatter, "tool {tool} failed: {detail}"),
            Self::Timeout { operation, millis } => {
                write!(formatter, "{operation} timed out after {millis} ms")
            }
            Self::BudgetExceeded {
                budget,
                limit,
                requested,
            } => write!(
                formatter,
                "budget {budget} exceeded: requested {requested}, limit {limit}"
            ),
            Self::InvalidDag { detail } => write!(formatter, "invalid tool graph: {detail}"),
            Self::CircuitOpen {
                signature,
                failures,
            } => write!(
                formatter,
                "circuit open after {failures} identical failures ({signature})"
            ),
            Self::Cancelled { reason } => write!(formatter, "cancelled: {reason}"),
            Self::NotFound { what } => write!(formatter, "not found: {what}"),
            Self::InvalidInput { detail } => write!(formatter, "invalid input: {detail}"),
            Self::Storage { detail } => write!(formatter, "storage failure: {detail}"),
            Self::Unsupported { feature } => write!(formatter, "unsupported: {feature}"),
            Self::Internal { detail } => write!(formatter, "internal error: {detail}"),
        }
    }
}

impl std::error::Error for HarnessError {}
