use std::sync::Arc;
use std::time::Instant;

use lattice_base::chat_layout::{HistoryMessage, HistoryRole};
use lattice_base::resource::kv::ServerSlots;
use lattice_egress::llm_http::{Completion, LlmHttp, TransportError};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    BackendHealth, ChatMessage, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, ModelTier, PrewarmReport, PromptCaching, Role, StopReason, TokenSink,
    TokenUsage,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use super::stream::StreamSignal;
use super::{max_tokens_of, on_slot, ChatRoute};

pub(super) const BACKEND_LABEL: &str = "llm_http";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct WireTurn {
    model: String,
    image_data: Option<String>,
    temperature: f64,
    max_tokens: i64,
}

impl From<&Completion<'_>> for WireTurn {
    fn from(completion: &Completion<'_>) -> Self {
        Self {
            model: completion.model.to_owned(),
            image_data: completion.image_data.map(str::to_owned),
            temperature: completion.temperature,
            max_tokens: completion.max_tokens,
        }
    }
}

impl WireTurn {
    fn temperature(&self, resolved: f32) -> f64 {
        if resolved.to_bits() == (self.temperature as f32).to_bits() {
            self.temperature
        } else {
            resolved
                .to_string()
                .parse::<f64>()
                .unwrap_or(f64::from(resolved))
        }
    }

    fn max_tokens(&self, resolved: u32) -> i64 {
        if resolved == max_tokens_of(self.max_tokens) {
            self.max_tokens
        } else {
            i64::from(resolved)
        }
    }
}

struct TurnParts {
    system: String,
    history: Vec<HistoryMessage>,
    user: String,
}

fn split_turn(messages: &[ChatMessage]) -> TurnParts {
    let (system, rest) = match messages.split_first() {
        Some((first, rest)) if first.role == Role::System => (first.joined_text(), rest),
        _ => (String::new(), messages),
    };
    let (user, history) = match rest.split_last() {
        Some((last, history)) if last.role == Role::User => (last.joined_text(), history),
        _ => (String::new(), rest),
    };
    TurnParts {
        system,
        history: history
            .iter()
            .map(|message| {
                let role = if message.role == Role::Assistant {
                    HistoryRole::Assistant
                } else {
                    HistoryRole::User
                };
                HistoryMessage::new(role, message.joined_text())
            })
            .collect(),
        user,
    }
}

fn backend_error(error: TransportError) -> HarnessError {
    HarnessError::backend(BACKEND_LABEL, error.to_string(), false)
}

pub(super) struct LlmHttpBackend {
    transport: LlmHttp,
    slots: Option<ServerSlots>,
    profile: ModelCapabilityProfile,
    wire: WireTurn,
    signal: Arc<StreamSignal>,
}

impl LlmHttpBackend {
    pub(super) fn new(route: ChatRoute, wire: WireTurn, signal: Arc<StreamSignal>) -> Self {
        Self {
            transport: route.transport,
            slots: route.slots,
            profile: ModelCapabilityProfile {
                model_id: ModelId::new(wire.model.clone()),
                backend: route.engine,
                tier: ModelTier::Mid,
                locality: route.locality,
                context_window: 8192,
                max_output_tokens: 4096,
                native_tool_calling: false,
                parallel_tool_calls: false,
                grammars: Vec::new(),
                json_mode: false,
                vision: wire.image_data.is_some(),
                supports_prefill: false,
                tool_role: false,
                prompt_caching: PromptCaching::KvPrefix,
                measured_json_reliability: 0.0,
                resident_memory_mb: 0,
                tokens_per_second: 0.0,
                cost_per_mtok_in: 0.0,
                cost_per_mtok_out: 0.0,
                image_caption: false,
                image_generation: false,
            },
            wire,
            signal,
        }
    }

    async fn run(
        &self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> HarnessResult<GenerationResponse> {
        let started = Instant::now();
        let parts = split_turn(&request.messages);
        let completion = Completion {
            model: &self.wire.model,
            system: &parts.system,
            history: &parts.history,
            user: &parts.user,
            max_tokens: self.wire.max_tokens(request.sampling.max_tokens),
            temperature: self.wire.temperature(request.sampling.temperature),
            image_data: self.wire.image_data.as_deref(),
        };
        let mut lease = match &self.slots {
            Some(slots) => Some(slots.lease(&request.cache_key).await),
            None => None,
        };
        let transport = on_slot(self.transport.clone(), lease.as_ref());
        let mut stop_reason = StopReason::EndTurn;
        let text = match sink {
            Some(sink) => {
                let mut stream = transport.stream(completion).await.map_err(backend_error)?;
                if let Some(lease) = &mut lease {
                    lease.accepted();
                }
                self.signal.connect();
                let mut text = String::new();
                while let Some(piece) = stream.next_text().await.map_err(backend_error)? {
                    text.push_str(&piece);
                    if !sink.emit(&piece) {
                        stop_reason = StopReason::Cancelled;
                        break;
                    }
                }
                text
            }
            None => {
                let text = transport
                    .complete(completion)
                    .await
                    .map_err(backend_error)?;
                if let Some(lease) = &mut lease {
                    lease.accepted();
                }
                self.signal.connect();
                text
            }
        };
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

impl ModelBackend for LlmHttpBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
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
pub(super) fn split_for_test(messages: &[ChatMessage]) -> (String, Vec<HistoryMessage>, String) {
    let parts = split_turn(messages);
    (parts.system, parts.history, parts.user)
}
