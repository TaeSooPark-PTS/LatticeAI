use std::time::{Duration, Instant};

use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::exec::InferenceRequest;
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    BackendHealth, BackendKind, ChatMessage, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, ModelLocality, ModelTier, PrewarmReport, PromptCaching, Role,
    StopReason, TaskClass, TokenSink, TokenUsage,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use super::provider::{run_cli, CliSpec};

pub(crate) const CLI_BACKEND: &str = "cloud_cli";

pub(crate) fn cli_engine(provider: &str) -> BackendKind {
    let name = provider.trim().to_ascii_lowercase();
    if name.contains("claude") || name.contains("anthropic") {
        BackendKind::Anthropic
    } else if name.contains("gemini") || name.contains("agy") {
        BackendKind::Gemini
    } else {
        BackendKind::OpenAiCompatible
    }
}

pub(crate) fn cli_request(prompt: &str, task: TaskClass, timeout: Duration) -> InferenceRequest {
    let mut request = InferenceRequest::new(
        task,
        vec![PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::Turn,
            message: ChatMessage::text(Role::User, prompt),
        }],
    );
    request.timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    request
}

pub(crate) struct CliBackend {
    spec: CliSpec,
    model: String,
    profile: ModelCapabilityProfile,
}

impl CliBackend {
    pub(crate) fn new(spec: CliSpec, provider: &str, model: &str) -> Self {
        Self {
            spec,
            model: model.to_owned(),
            profile: ModelCapabilityProfile {
                model_id: ModelId::new(model),
                backend: cli_engine(provider),
                tier: ModelTier::Frontier,
                locality: ModelLocality::Cloud,
                context_window: 8192,
                max_output_tokens: 4096,
                native_tool_calling: false,
                parallel_tool_calls: false,
                grammars: Vec::new(),
                json_mode: false,
                vision: false,
                supports_prefill: false,
                tool_role: false,
                prompt_caching: PromptCaching::None,
                measured_json_reliability: 0.0,
                resident_memory_mb: 0,
                tokens_per_second: 0.0,
                cost_per_mtok_in: 0.0,
                cost_per_mtok_out: 0.0,
                image_caption: false,
                image_generation: false,
            },
        }
    }

    async fn run(
        &self,
        request: GenerationRequest,
        sink: Option<std::sync::Arc<dyn TokenSink>>,
    ) -> HarnessResult<GenerationResponse> {
        let started = Instant::now();
        let prompt = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User)
            .map(ChatMessage::joined_text)
            .unwrap_or_default();
        let text = run_cli(&self.spec, &prompt, &self.model)
            .await
            .map_err(|detail| HarnessError::backend(CLI_BACKEND, detail, false))?;
        let mut stop_reason = StopReason::EndTurn;
        if let Some(sink) = sink {
            if !text.is_empty() && !sink.emit(&text) {
                stop_reason = StopReason::Cancelled;
            }
        }
        Ok(GenerationResponse {
            model: request.model,
            text,
            tool_calls: Vec::new(),
            stop_reason,
            usage: TokenUsage::default(),
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
}

impl ModelBackend for CliBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<std::sync::Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(self.run(request, sink))
    }

    fn prewarm<'a>(
        &'a self,
        _prefix: Vec<ChatMessage>,
        _cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async { Ok(PrewarmReport::default()) })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async {
            Ok(BackendHealth {
                loaded: true,
                resident_memory_mb: 0,
                queue_depth: 0,
            })
        })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_follow_the_cli_vendor() {
        assert_eq!(cli_engine("claude"), BackendKind::Anthropic);
        assert_eq!(cli_engine(" Agy "), BackendKind::Gemini);
        assert_eq!(cli_engine("gemini-cli"), BackendKind::Gemini);
        assert_eq!(cli_engine("codex"), BackendKind::OpenAiCompatible);
        assert_eq!(cli_engine("grok"), BackendKind::OpenAiCompatible);
    }
}
