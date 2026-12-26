use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use lattice_egress::RequestBuilder;
use lattice_harness_api::model::{
    BackendHealth, ChatMessage, GenerationRequest, GenerationResponse, GrammarKind, ModelBackend,
    ModelCapabilityProfile, ModelLocality, PrewarmReport, PromptCaching, SamplingParams, TokenSink,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::Value;

use crate::http::{
    constraint_fields, elapsed_ms, emit_prefill, require_native_tools, require_prefill_support,
    with_deadline, HttpBackendConfig, HttpCore,
};
use crate::openai_wire::{build_body, execute, wants_stream, WireOptions};
use crate::render::{prepare_messages, with_prefill};

const BACKEND: &str = "openai_compat";
const CONSTRAINT_FIELDS: &[&str] = &["response_format", "json_schema", "grammar"];

pub struct InFlight<'a>(&'a AtomicU32);

impl<'a> InFlight<'a> {
    pub fn enter(counter: &'a AtomicU32) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct OpenAiCompatBackend {
    config: HttpBackendConfig,
    core: HttpCore,
    in_flight: AtomicU32,
}

impl OpenAiCompatBackend {
    pub fn new(config: HttpBackendConfig) -> HarnessResult<Self> {
        let core = HttpCore::new(BACKEND, &config.base_url, config.connect_timeout_ms)?;
        Ok(Self {
            config,
            core,
            in_flight: AtomicU32::new(0),
        })
    }

    fn options(&self) -> WireOptions {
        let breakpoints = match self.config.profile.prompt_caching {
            PromptCaching::ExplicitBreakpoints { max_breakpoints } => Some(max_breakpoints),
            _ => None,
        };
        WireOptions {
            backend: BACKEND,
            json_schema: self
                .config
                .profile
                .supports_grammar(GrammarKind::JsonSchema),
            gbnf_field: false,
            cache_prompt: false,
            id_slot: None,
            breakpoints,
        }
    }

    async fn authorized(&self, builder: RequestBuilder) -> HarnessResult<RequestBuilder> {
        match &self.config.api_key {
            Some(key) => {
                let secret = key.resolve().await?;
                Ok(builder.bearer_auth(secret.expose()))
            }
            None => Ok(builder),
        }
    }

    async fn generate_inner(
        &self,
        request: &GenerationRequest,
        sink: Option<&Arc<dyn TokenSink>>,
        started: Instant,
    ) -> HarnessResult<GenerationResponse> {
        let profile = &self.config.profile;
        require_prefill_support(BACKEND, profile, &request.prefill)?;
        require_native_tools(BACKEND, profile, &request.tools)?;
        let messages = with_prefill(
            prepare_messages(profile, &request.messages),
            &request.prefill,
        );
        let stream = wants_stream(sink);
        let body = build_body(
            &self.config.wire_model,
            request,
            &messages,
            stream,
            &self.options(),
        )?;
        let builder = self
            .authorized(
                self.core
                    .client
                    .post(self.core.url("/v1/chat/completions"))
                    .json(&body),
            )
            .await?;
        emit_prefill(sink, &request.prefill);
        let fields = constraint_fields(&request.constraint, CONSTRAINT_FIELDS);
        let outcome = execute(&self.core, builder, stream, sink, fields).await?;
        Ok(outcome.into_response(request.model.clone(), &request.prefill, started))
    }

    async fn prewarm_inner(&self, prefix: Vec<ChatMessage>) -> HarnessResult<PrewarmReport> {
        let started = Instant::now();
        let profile = &self.config.profile;
        if profile.prompt_caching == PromptCaching::None || prefix.is_empty() {
            return Ok(PrewarmReport {
                cached_tokens: 0,
                latency_ms: 0,
            });
        }
        let mut request = GenerationRequest::new(profile.model_id.clone(), prefix);
        request.sampling = SamplingParams {
            max_tokens: 1,
            ..SamplingParams::default()
        };
        let messages = prepare_messages(profile, &request.messages);
        let body = build_body(
            &self.config.wire_model,
            &request,
            &messages,
            false,
            &self.options(),
        )?;
        let builder = self
            .authorized(
                self.core
                    .client
                    .post(self.core.url("/v1/chat/completions"))
                    .json(&body),
            )
            .await?;
        let outcome = execute(&self.core, builder, false, None, &[]).await?;
        let cached_tokens = if profile.prompt_caching == PromptCaching::KvPrefix {
            outcome.usage.input
        } else {
            outcome.usage.cache_read + outcome.usage.cache_write
        };
        Ok(PrewarmReport {
            cached_tokens,
            latency_ms: elapsed_ms(started),
        })
    }

    async fn health_inner(&self) -> HarnessResult<BackendHealth> {
        let builder = self
            .authorized(self.core.client.get(self.core.url("/v1/models")))
            .await?;
        let listing = self.core.json(builder, &[]).await?;
        let loaded = listing
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|models| {
                models.iter().any(|model| {
                    model.get("id").and_then(Value::as_str) == Some(self.config.wire_model.as_str())
                })
            });
        Ok(BackendHealth {
            loaded,
            resident_memory_mb: 0,
            queue_depth: self.in_flight.load(Ordering::SeqCst),
        })
    }
}

impl ModelBackend for OpenAiCompatBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.config.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let _guard = InFlight::enter(&self.in_flight);
            let started = Instant::now();
            with_deadline(
                "openai_compat.generate",
                request.timeout_ms,
                self.generate_inner(&request, sink.as_ref(), started),
            )
            .await
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        _cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move { self.prewarm_inner(prefix).await })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move { self.health_inner().await })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            if self.config.profile.locality == ModelLocality::Cloud {
                Ok(())
            } else {
                Err(HarnessError::unsupported(
                    "the OpenAI-compatible protocol has no unload operation",
                ))
            }
        })
    }
}
