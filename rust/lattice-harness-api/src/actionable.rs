use serde::{Deserialize, Serialize};

use crate::error::HarnessError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionCode {
    CaptionModelUnavailable,
    ImageGenModelUnavailable,
    VisionModelUnavailable,
    EmbeddingModelUnavailable,
    RerankerModelUnavailable,
    TccPermissionDenied,
    BackendOffline,
    InsufficientDiskSpace,
    InsufficientMemory,
    SandboxDenied,
    PolicyDenied,
    RateLimited,
    NetworkUnavailable,
    KillSwitchEngaged,
    AdminRequired,
    DownloadFailed,
    ChecksumMismatch,
    DownloadCancelled,
    ModelTooLarge,
    InvalidRequest,
    OutputUnverified,
    InferenceFailed,
    StorageFailed,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemediationAction {
    InstallCaptionModel,
    InstallImageGenModel,
    InstallVisionModel,
    InstallEmbeddingModel,
    InstallRerankerModel,
    OpenPermissionSettings,
    ReconnectBackend,
    FreeDiskSpace,
    FreeMemory,
    ReviewPolicy,
    Retry,
    RetryLater,
    CheckNetwork,
    ReleaseKillSwitch,
    SignInAsAdmin,
    ChangeRequest,
}

impl RemediationAction {
    pub fn installs(self) -> Option<&'static str> {
        match self {
            Self::InstallCaptionModel => Some("caption"),
            Self::InstallImageGenModel => Some("image_gen"),
            Self::InstallVisionModel => Some("vision"),
            Self::InstallEmbeddingModel => Some("embedding"),
            Self::InstallRerankerModel => Some("reranker"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecommendedModel {
    pub id: String,
    pub name: String,
    pub size_hint: String,
    pub kind: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub license: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    pub key: String,
    pub en: String,
    pub ko: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionableError {
    pub code: ActionCode,
    pub message: String,
    pub action: RemediationAction,
    pub remediation_steps: Vec<String>,
    pub recommended_models: Vec<RecommendedModel>,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<LocalizedText>,
}

struct Template {
    message: &'static str,
    action: RemediationAction,
    steps: &'static [&'static str],
    retryable: bool,
    target: Option<&'static str>,
}

const INSTALL_STEPS: &[&str] = &[
    "Choose a recommended model.",
    "Select Download & Use; the file is verified with SHA-256 before it is installed.",
    "Your request runs again automatically when the install finishes.",
];

fn template(code: ActionCode) -> Template {
    use ActionCode as C;
    use RemediationAction as A;
    let install = |message, action| Template {
        message,
        action,
        steps: INSTALL_STEPS,
        retryable: true,
        target: Some("/harness/models/setup"),
    };
    match code {
        C::CaptionModelUnavailable => install(
            "An image-to-text model is needed to describe images.",
            A::InstallCaptionModel,
        ),
        C::ImageGenModelUnavailable => install(
            "A text-to-image model is needed to create images.",
            A::InstallImageGenModel,
        ),
        C::VisionModelUnavailable => install(
            "An image search model is needed to search images.",
            A::InstallVisionModel,
        ),
        C::EmbeddingModelUnavailable => install(
            "A text embedding model is needed for meaning-based search.",
            A::InstallEmbeddingModel,
        ),
        C::RerankerModelUnavailable => install(
            "A reranking model is needed to sort results by relevance.",
            A::InstallRerankerModel,
        ),
        C::TccPermissionDenied => Template {
            message: "macOS has not granted the permission this step needs.",
            action: A::OpenPermissionSettings,
            steps: &[
                "Open System Settings > Privacy & Security.",
                "Allow Lattice AI under Accessibility and Screen Recording.",
                "Return here and try again.",
            ],
            retryable: true,
            target: Some(
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
            ),
        },
        C::BackendOffline => Template {
            message: "The local model backend is not responding.",
            action: A::ReconnectBackend,
            steps: &[
                "Start Ollama or llama.cpp, or pick another model in Settings.",
                "Select Reconnect.",
            ],
            retryable: true,
            target: Some("/host/health"),
        },
        C::InsufficientDiskSpace => Template {
            message: "There is not enough free disk space to finish.",
            action: A::FreeDiskSpace,
            steps: &[
                "Free up disk space or remove models you no longer use.",
                "Try again.",
            ],
            retryable: true,
            target: None,
        },
        C::InsufficientMemory => Template {
            message: "There is not enough free memory to load this model right now.",
            action: A::FreeMemory,
            steps: &[
                "Close other models or apps that use a lot of memory.",
                "Try again in a moment.",
            ],
            retryable: true,
            target: None,
        },
        C::SandboxDenied => Template {
            message: "The sandbox blocked this action to keep your files safe.",
            action: A::ReviewPolicy,
            steps: &["Check the permission mode in Settings, then try again."],
            retryable: false,
            target: Some("#/system"),
        },
        C::PolicyDenied => Template {
            message: "The local safety policy does not allow this action.",
            action: A::ReviewPolicy,
            steps: &["Review the permission mode or network boundary in Settings."],
            retryable: false,
            target: Some("#/system"),
        },
        C::RateLimited => Template {
            message: "Too many requests arrived at once.",
            action: A::RetryLater,
            steps: &["Wait a few seconds, then try again."],
            retryable: true,
            target: None,
        },
        C::NetworkUnavailable => Template {
            message: "The network could not be reached.",
            action: A::CheckNetwork,
            steps: &["Check your internet connection, then try again."],
            retryable: true,
            target: None,
        },
        C::KillSwitchEngaged => Template {
            message: "The emergency stop is on, so nothing new can run.",
            action: A::ReleaseKillSwitch,
            steps: &["Release the emergency stop in the Harness panel, then try again."],
            retryable: true,
            target: Some("/harness/kill"),
        },
        C::AdminRequired => Template {
            message: "Only an administrator can install models.",
            action: A::SignInAsAdmin,
            steps: &["Ask an administrator to install the model, or sign in as one."],
            retryable: false,
            target: None,
        },
        C::DownloadFailed => Template {
            message: "The model download did not finish.",
            action: A::Retry,
            steps: &["Check your connection and select Try again."],
            retryable: true,
            target: None,
        },
        C::ChecksumMismatch => Template {
            message: "The downloaded file did not match its SHA-256 checksum, so it was discarded.",
            action: A::Retry,
            steps: &["Select Try again to download a fresh copy."],
            retryable: true,
            target: None,
        },
        C::DownloadCancelled => Template {
            message: "The download was cancelled. Nothing was installed.",
            action: A::Retry,
            steps: &["Select Try again whenever you are ready."],
            retryable: true,
            target: None,
        },
        C::ModelTooLarge => Template {
            message: "The model is too large to download or to run on this device.",
            action: A::ChangeRequest,
            steps: &["Choose a smaller recommended model."],
            retryable: false,
            target: None,
        },
        C::InvalidRequest => Template {
            message: "The request could not be understood.",
            action: A::ChangeRequest,
            steps: &["Check the input and try again."],
            retryable: false,
            target: None,
        },
        C::OutputUnverified => Template {
            message: "The model's answer did not pass verification, so it was withheld.",
            action: A::Retry,
            steps: &["Try again, or try a different image or prompt."],
            retryable: true,
            target: None,
        },
        C::InferenceFailed => Template {
            message: "The model could not finish this request.",
            action: A::Retry,
            steps: &["Try again. If it keeps failing, reinstall the model."],
            retryable: true,
            target: None,
        },
        C::StorageFailed => Template {
            message: "Lattice AI could not read or write its local data.",
            action: A::Retry,
            steps: &["Check that the data folder is writable, then try again."],
            retryable: true,
            target: None,
        },
        C::Internal => Template {
            message: "Something went wrong inside Lattice AI.",
            action: A::Retry,
            steps: &["Try again. If it keeps happening, restart Lattice AI."],
            retryable: true,
            target: None,
        },
    }
}

impl ActionCode {
    pub fn slug(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn parse(raw: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
    }

    pub fn from_legacy(raw: &str) -> Self {
        if let Some(code) = Self::parse(raw) {
            return code;
        }
        match raw {
            "invalid_request" | "invalid_task" | "invalid_autonomy" => Self::InvalidRequest,
            "download_denied" | "forbidden" | "policy" => Self::PolicyDenied,
            "model_too_large" => Self::ModelTooLarge,
            "download_failed" => Self::DownloadFailed,
            "model_refused" | "checksum_mismatch" => Self::ChecksumMismatch,
            "unauthorized" | "admin_required" => Self::AdminRequired,
            "kill_switch" | "kill_switch_engaged" | "harness_stopped" => Self::KillSwitchEngaged,
            "worker_unavailable" | "no_model" | "model_unavailable" | "backend_unavailable" => {
                Self::BackendOffline
            }
            "image_index_failed" | "storage" => Self::StorageFailed,
            "vision_inference_failed" | "inference_failed" => Self::InferenceFailed,
            "rate_limited" | "too_many_requests" => Self::RateLimited,
            _ => Self::Internal,
        }
    }
}

impl ActionableError {
    pub fn new(code: ActionCode) -> Self {
        let template = template(code);
        Self {
            code,
            message: template.message.to_string(),
            action: template.action,
            remediation_steps: template.steps.iter().map(|step| step.to_string()).collect(),
            recommended_models: Vec::new(),
            retryable: template.retryable,
            action_target: template.target.map(str::to_string),
            detail: None,
            explanation: None,
        }
    }

    pub fn with_explanation(mut self, explanation: LocalizedText) -> Self {
        self.explanation = Some(explanation);
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        self.detail = (!detail.trim().is_empty()).then_some(detail);
        self
    }

    pub fn with_models(mut self, models: Vec<RecommendedModel>) -> Self {
        self.recommended_models = models;
        self
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.action_target = Some(target.into());
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn status_code(&self) -> u16 {
        use ActionCode as C;
        match self.code {
            C::CaptionModelUnavailable
            | C::ImageGenModelUnavailable
            | C::VisionModelUnavailable
            | C::EmbeddingModelUnavailable
            | C::RerankerModelUnavailable
            | C::BackendOffline
            | C::InsufficientMemory => 503,
            C::InsufficientDiskSpace => 507,
            C::TccPermissionDenied | C::SandboxDenied | C::PolicyDenied | C::AdminRequired => 403,
            C::RateLimited => 429,
            C::NetworkUnavailable | C::DownloadFailed | C::InferenceFailed => 502,
            C::KillSwitchEngaged | C::ChecksumMismatch => 409,
            C::DownloadCancelled => 499,
            C::ModelTooLarge => 413,
            C::InvalidRequest => 400,
            C::OutputUnverified => 422,
            C::StorageFailed | C::Internal => 500,
        }
    }

    pub fn from_harness(error: &HarnessError) -> Self {
        let code = match error {
            HarnessError::PolicyDenied { action, .. } if action.starts_with("sandbox") => {
                ActionCode::SandboxDenied
            }
            HarnessError::PolicyDenied { action, .. } if action == "tcc" => {
                ActionCode::TccPermissionDenied
            }
            HarnessError::PolicyDenied { .. } | HarnessError::ApprovalRequired { .. } => {
                ActionCode::PolicyDenied
            }
            HarnessError::BudgetExceeded { budget, .. } if budget == "unified_memory" => {
                ActionCode::InsufficientMemory
            }
            HarnessError::BudgetExceeded { budget, .. } if budget == "disk_space" => {
                ActionCode::InsufficientDiskSpace
            }
            HarnessError::BudgetExceeded { budget, .. } if budget == "rate" => {
                ActionCode::RateLimited
            }
            HarnessError::BudgetExceeded { .. } => ActionCode::ModelTooLarge,
            HarnessError::Cancelled { .. } => ActionCode::DownloadCancelled,
            HarnessError::InvalidInput { .. } | HarnessError::InvalidDag { .. } => {
                ActionCode::InvalidRequest
            }
            HarnessError::Backend { backend, .. } if backend == "model_download" => {
                ActionCode::DownloadFailed
            }
            HarnessError::Backend { detail, .. } if detail.contains("sha256 mismatch") => {
                ActionCode::ChecksumMismatch
            }
            HarnessError::Backend {
                transient: true, ..
            }
            | HarnessError::Timeout { .. }
            | HarnessError::Ipc { .. }
            | HarnessError::CircuitOpen { .. } => ActionCode::BackendOffline,
            HarnessError::Backend { .. } | HarnessError::Tool { .. } => ActionCode::InferenceFailed,
            HarnessError::ModelOutput { .. } => ActionCode::OutputUnverified,
            HarnessError::Storage { .. } => ActionCode::StorageFailed,
            HarnessError::NotFound { .. }
            | HarnessError::Unsupported { .. }
            | HarnessError::Internal { .. } => ActionCode::Internal,
        };
        Self::new(code).with_detail(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_code_points_at_an_install_action() {
        for (code, kind) in [
            (ActionCode::CaptionModelUnavailable, "caption"),
            (ActionCode::ImageGenModelUnavailable, "image_gen"),
            (ActionCode::VisionModelUnavailable, "vision"),
            (ActionCode::EmbeddingModelUnavailable, "embedding"),
            (ActionCode::RerankerModelUnavailable, "reranker"),
        ] {
            let error = ActionableError::new(code);
            assert_eq!(error.action.installs(), Some(kind));
            assert_eq!(error.status_code(), 503);
            assert!(error.retryable);
        }
    }

    #[test]
    fn codes_round_trip_and_legacy_codes_map_to_actions() {
        assert_eq!(
            ActionCode::CaptionModelUnavailable.slug(),
            "caption_model_unavailable"
        );
        assert_eq!(
            ActionCode::parse("image_gen_model_unavailable"),
            Some(ActionCode::ImageGenModelUnavailable)
        );
        assert_eq!(
            ActionCode::from_legacy("worker_unavailable"),
            ActionCode::BackendOffline
        );
        assert_eq!(
            ActionCode::from_legacy("model_refused"),
            ActionCode::ChecksumMismatch
        );
        assert_eq!(
            ActionCode::from_legacy("something_new"),
            ActionCode::Internal
        );
    }

    #[test]
    fn harness_errors_become_actionable_without_losing_the_detail() {
        let memory = ActionableError::from_harness(&HarnessError::BudgetExceeded {
            budget: "unified_memory".into(),
            limit: 1,
            requested: 2,
        });
        assert_eq!(memory.code, ActionCode::InsufficientMemory);
        assert_eq!(memory.action, RemediationAction::FreeMemory);
        let disk = ActionableError::from_harness(&HarnessError::BudgetExceeded {
            budget: "disk_space".into(),
            limit: 1,
            requested: 2,
        });
        assert_eq!(disk.status_code(), 507);
        let sandbox = ActionableError::from_harness(&HarnessError::denied("sandbox_exec", "no"));
        assert_eq!(sandbox.code, ActionCode::SandboxDenied);
        let tcc = ActionableError::from_harness(&HarnessError::denied("tcc", "no"));
        assert_eq!(tcc.action, RemediationAction::OpenPermissionSettings);
        assert!(tcc.action_target.is_some());
        let offline = ActionableError::from_harness(&HarnessError::backend("ollama", "x", true));
        assert_eq!(offline.code, ActionCode::BackendOffline);
        let sha = ActionableError::from_harness(&HarnessError::backend(
            "onnx",
            "sha256 mismatch for model.onnx",
            false,
        ));
        assert_eq!(sha.code, ActionCode::ChecksumMismatch);
        let cancelled = ActionableError::from_harness(&HarnessError::Cancelled {
            reason: "user".into(),
        });
        assert_eq!(cancelled.code, ActionCode::DownloadCancelled);
        assert!(cancelled.detail.is_some());
        let unverified = ActionableError::from_harness(&HarnessError::ModelOutput {
            detail: "empty".into(),
        });
        assert_eq!(unverified.status_code(), 422);
    }

    #[test]
    fn builders_adjust_the_contract() {
        let error = ActionableError::new(ActionCode::Internal)
            .with_detail("  ")
            .with_target("#/system")
            .with_retryable(false)
            .with_models(vec![RecommendedModel {
                id: "a".into(),
                name: "A".into(),
                size_hint: "1 MB".into(),
                kind: "caption".into(),
                size_bytes: 1,
                license: String::new(),
            }]);
        assert!(error.detail.is_none());
        assert_eq!(error.action_target.as_deref(), Some("#/system"));
        assert!(!error.retryable);
        assert_eq!(error.recommended_models.len(), 1);
        let json = serde_json::to_value(&error).expect("json");
        assert_eq!(json["code"], "internal");
        assert_eq!(json["action"], "retry");
    }
}
