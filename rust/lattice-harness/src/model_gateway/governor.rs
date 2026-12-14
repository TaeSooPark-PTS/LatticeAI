use super::*;
use lattice_harness_api::model::{ContentPart, ModelLocality};

#[derive(Clone, Copy, Debug)]
pub struct InferenceGovernor {
    pub kv_bytes_per_token: u64,
    pub max_attempt_microunits: Option<u64>,
}

impl Default for InferenceGovernor {
    fn default() -> Self {
        Self {
            kv_bytes_per_token: 256 * 1024,
            max_attempt_microunits: None,
        }
    }
}

fn estimate(text: &str) -> u64 {
    (text.len() as u64).div_ceil(3)
}

fn prompt_tokens(request: &GenerationRequest) -> u64 {
    let mut tokens = estimate(&request.prefill);
    if !request.tools.is_empty() {
        tokens += estimate(&PromptCompiler::canonical_tool_specs(&request.tools));
    }
    for message in &request.messages {
        tokens += 4;
        for part in &message.parts {
            tokens += match part {
                ContentPart::Text { text } | ContentPart::ToolResult { content: text, .. } => {
                    estimate(text)
                }
                ContentPart::Image { .. } => 1024,
                ContentPart::ToolCall { call } => {
                    estimate(&call.name) + estimate(&call.arguments.to_string())
                }
            };
        }
    }
    tokens
}

impl InferenceGovernor {
    pub(crate) async fn generate(
        &self,
        ctx: &ExecContext,
        backend: &dyn ModelBackend,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> HarnessResult<GenerationResponse> {
        self.generate_inner(ctx, backend, request, sink, None).await
    }
    async fn generate_inner(
        &self,
        ctx: &ExecContext,
        backend: &dyn ModelBackend,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
        attempt: Option<&mut lattice_harness_api::model_kv::KvAttempt<'_>>,
    ) -> HarnessResult<GenerationResponse> {
        ctx.check()?;
        let profile = backend.profile();
        let input = prompt_tokens(&request);
        let output = u64::from(request.sampling.max_tokens);
        let total = input.saturating_add(output);
        if let Some(limit) = self.max_attempt_microunits {
            let price =
                profile.cost_per_mtok_in * input as f64 + profile.cost_per_mtok_out * output as f64;
            if !price.is_finite()
                || profile.cost_per_mtok_in < 0.
                || profile.cost_per_mtok_out < 0.
                || price.ceil() > limit as f64
                || (profile.locality == ModelLocality::Cloud && price == 0.)
            {
                return Err(HarnessError::BudgetExceeded {
                    budget: "inference_microunits".into(),
                    limit,
                    requested: if price.is_finite() && price > 0. {
                        price.ceil() as u64
                    } else {
                        u64::MAX
                    },
                });
            }
        }
        let _memory = if profile.locality == ModelLocality::Local {
            Some(ctx.reserve("kv_cache", total.saturating_mul(self.kv_bytes_per_token))?)
        } else {
            None
        };
        let tokens = ctx.budget().reserve_tokens(total)?;
        let expiry = async {
            match ctx.deadline() {
                Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                None => std::future::pending::<()>().await,
            }
        };
        let decode = async {
            match attempt {
                Some(attempt) => backend.generate_kv(request, attempt).await,
                None => backend.generate(request, sink).await,
            }
        };
        let response = tokio::select! {
            biased;
            _ = ctx.cancelled() => return Err(HarnessError::Cancelled{reason:"inference cancelled".into()}),
            _ = expiry => return Err(HarnessError::Timeout { operation: ctx.ids().label.clone(), millis: ctx.budget().wall_deadline_ms() }),
            result = decode => result?,
        };
        let used = if response.usage.input == 0 && response.usage.output == 0 {
            input.saturating_add(estimate(&response.text))
        } else {
            response.usage.input.saturating_add(response.usage.output)
        };
        tokens.settle(used)?;
        Ok(response)
    }
}

use lattice_harness_api::model::{
    BackendHealth, ChatMessage, ModelCapabilityProfile, PrewarmReport,
};

pub(super) struct GovernedBackend<'a> {
    pub ctx: &'a ExecContext,
    pub inner: &'a dyn ModelBackend,
    pub governor: &'a InferenceGovernor,
}

impl GovernedBackend<'_> {
    fn scope(&self, request: &mut GenerationRequest) {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for field in [
            &self.ctx.principal().subject,
            &self.ctx.workspace().workspace_id,
            &self.ctx.ids().session_id,
            &request.cache_key,
        ] {
            hash.update((field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        request.cache_key = lattice_base::runtime::hex_lower(&hash.finalize());
    }
}
impl ModelBackend for GovernedBackend<'_> {
    fn profile(&self) -> ModelCapabilityProfile {
        self.inner.profile()
    }
    fn generate<'a>(
        &'a self,
        mut request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        self.scope(&mut request);
        Box::pin(self.governor.generate(self.ctx, self.inner, request, sink))
    }
    fn generate_kv<'a>(
        &'a self,
        mut request: GenerationRequest,
        attempt: &'a mut lattice_harness_api::model_kv::KvAttempt<'_>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        self.scope(&mut request);
        Box::pin(
            self.governor
                .generate_inner(self.ctx, self.inner, request, None, Some(attempt)),
        )
    }
    fn prewarm(
        &self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'_, HarnessResult<PrewarmReport>> {
        self.inner.prewarm(prefix, cache_key)
    }
    fn health(&self) -> BoxFuture<'_, HarnessResult<BackendHealth>> {
        self.inner.health()
    }
    fn unload(&self) -> BoxFuture<'_, HarnessResult<()>> {
        self.inner.unload()
    }
}
