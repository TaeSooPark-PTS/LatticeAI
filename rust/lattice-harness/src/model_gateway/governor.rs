use super::*;
use lattice_auth::TrustLabel;
use lattice_base::resource::tenants;
use lattice_base::runtime::epoch::{self, ScopedKey};
use lattice_harness_api::model::{ContentPart, ModelLocality};

/// The least trusted text that may be put in a prompt cache ahead of the request that needs it.
const LEAST_TRUSTED_PREWARM: TrustLabel = TrustLabel::LocalDocument;

#[derive(Clone, Copy, Debug)]
pub struct InferenceGovernor {
    pub kv_bytes_per_token: u64,
    pub max_attempt_microunits: Option<u64>,
}

impl Default for InferenceGovernor {
    fn default() -> Self {
        Self {
            kv_bytes_per_token: tenants::BYTES_PER_TOKEN,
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
    /// Current policy epoch, part of every scoped prompt-cache key.
    pub fn policy_epoch() -> u64 {
        epoch::policy()
    }

    /// Makes every prompt cached so far unreachable. Call after a policy or access change.
    pub fn advance_policy_epoch() -> u64 {
        epoch::advance_policy()
    }

    /// The backend cache key for a prompt, unique to its workspace, principal, session,
    /// workspace epoch, policy epoch and graph lineage.
    pub fn scoped_cache_key(ctx: &ExecContext, cache_key: &str) -> String {
        scoped_key(ctx, cache_key).to_string()
    }

    /// Fills the backend's cache for a prefix under the key its generation will use.
    ///
    /// Refuses a prefix that holds text from an untrusted origin, and one of a cancelled run.
    pub async fn prewarm(
        ctx: &ExecContext,
        backend: &dyn ModelBackend,
        prefix: Vec<ChatMessage>,
        label: TrustLabel,
        cache_key: &str,
    ) -> HarnessResult<PrewarmReport> {
        ctx.check()?;
        if label > LEAST_TRUSTED_PREWARM {
            return Err(HarnessError::denied(
                "prewarm_trust",
                "a prefix with untrusted text is not cached ahead of time",
            ));
        }
        backend
            .prewarm(prefix, Self::scoped_cache_key(ctx, cache_key))
            .await
    }

    /// Waits for the turn of the tenant this work belongs to.
    async fn turn(
        &self,
        ctx: &ExecContext,
        context_bytes: u64,
    ) -> HarnessResult<Option<tenants::Grant>> {
        let principal = ctx.principal();
        let person = (!principal.local_user).then_some(principal.subject.as_str());
        tenants::turn_at_the_model(person, context_bytes)
            .await
            .map_err(|refusal| HarnessError::denied(tenants::DENIED, refusal.to_string()))
    }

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
        let expiry = async {
            match ctx.deadline() {
                Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                None => std::future::pending::<()>().await,
            }
        };
        let answer = async {
            let context_bytes = total.saturating_mul(self.kv_bytes_per_token);
            let is_local = profile.locality == ModelLocality::Local;
            let _turn = match is_local {
                true => self.turn(ctx, context_bytes).await?,
                false => None,
            };
            let _memory = match is_local {
                true => Some(ctx.reserve("kv_cache", context_bytes)?),
                false => None,
            };
            let tokens = ctx.budget().reserve_tokens(total)?;
            let decode = async {
                match attempt {
                    Some(attempt) => backend.generate_kv(request, attempt).await,
                    None => backend.generate(request, sink).await,
                }
            };
            let response = tenants::within_a_turn(decode).await?;
            Ok::<_, HarnessError>((response, tokens))
        };
        let (response, tokens) = tokio::select! {
            biased;
            _ = ctx.cancelled() => return Err(HarnessError::Cancelled{reason:"inference cancelled".into()}),
            _ = expiry => return Err(HarnessError::Timeout { operation: ctx.ids().label.clone(), millis: ctx.budget().wall_deadline_ms() }),
            result = answer => result?,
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

fn scoped_key(ctx: &ExecContext, cache_key: &str) -> ScopedKey {
    ScopedKey::new(
        &ctx.workspace().workspace_id,
        &[&ctx.principal().subject, &ctx.ids().session_id, cache_key],
    )
}

impl GovernedBackend<'_> {
    fn scope(&self, request: &mut GenerationRequest) {
        request.cache_key = InferenceGovernor::scoped_cache_key(self.ctx, &request.cache_key);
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
        Box::pin(async move {
            self.ctx.check()?;
            let key = InferenceGovernor::scoped_cache_key(self.ctx, &cache_key);
            self.inner.prewarm(prefix, key).await
        })
    }
    fn health(&self) -> BoxFuture<'_, HarnessResult<BackendHealth>> {
        self.inner.health()
    }
    fn unload(&self) -> BoxFuture<'_, HarnessResult<()>> {
        self.inner.unload()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use lattice_harness_api::exec::{Principal, Priority, RunScope, WorkspaceScope};
    use lattice_harness_api::model::{ModelTier, Role, StopReason, TokenUsage};

    #[derive(Default)]
    struct KeyLog {
        generated: Mutex<Vec<String>>,
        prewarmed: Mutex<Vec<String>>,
    }

    impl ModelBackend for KeyLog {
        fn profile(&self) -> ModelCapabilityProfile {
            crate::mock::mock_profile("key-log", ModelTier::Slm)
        }
        fn generate<'a>(
            &'a self,
            request: GenerationRequest,
            _sink: Option<Arc<dyn TokenSink>>,
        ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
            self.generated.lock().unwrap().push(request.cache_key);
            Box::pin(async move {
                Ok(GenerationResponse {
                    model: request.model,
                    text: "ok".into(),
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: TokenUsage::default(),
                    latency_ms: 1,
                })
            })
        }
        fn prewarm(
            &self,
            _prefix: Vec<ChatMessage>,
            cache_key: String,
        ) -> BoxFuture<'_, HarnessResult<PrewarmReport>> {
            self.prewarmed.lock().unwrap().push(cache_key);
            Box::pin(async { Ok(PrewarmReport::default()) })
        }
        fn health(&self) -> BoxFuture<'_, HarnessResult<BackendHealth>> {
            Box::pin(async { Ok(BackendHealth::default()) })
        }
        fn unload(&self) -> BoxFuture<'_, HarnessResult<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn context(subject: &str, workspace: &str) -> ExecContext {
        let principal = Principal {
            subject: subject.into(),
            ..Principal::local_owner()
        };
        let workspace = WorkspaceScope {
            workspace_id: workspace.into(),
            root: None,
        };
        let scope = RunScope::new("run", "test", principal, workspace).with_session("session");
        ExecContext::detached(scope, Priority::Interactive)
    }

    async fn keys(ctx: &ExecContext) -> (String, String) {
        let log = KeyLog::default();
        let governor = InferenceGovernor::default();
        let backend = GovernedBackend {
            ctx,
            inner: &log,
            governor: &governor,
        };
        backend.prewarm(Vec::new(), "prefix".into()).await.unwrap();
        let mut request =
            GenerationRequest::new("key-log".into(), vec![ChatMessage::text(Role::User, "hi")]);
        request.cache_key = "prefix".into();
        backend.generate(request, None).await.unwrap();
        let prewarmed = log.prewarmed.lock().unwrap().remove(0);
        let generated = log.generated.lock().unwrap().remove(0);
        (prewarmed, generated)
    }

    #[tokio::test]
    async fn prewarm_and_generate_share_a_key_that_no_other_scope_can_reach() {
        let (prewarmed, generated) = keys(&context("alice", "ws-1")).await;
        assert_eq!(prewarmed, generated);
        assert_ne!(prewarmed, "prefix");
        assert_ne!(keys(&context("alice", "ws-2")).await.0, prewarmed);
        assert_ne!(keys(&context("bob", "ws-1")).await.0, prewarmed);
        assert_ne!(keys(&context("alicews", "-1")).await.0, prewarmed);
    }

    #[tokio::test]
    async fn a_cancelled_run_does_not_prewarm() {
        let ctx = context("alice", "ws-1");
        ctx.cancel();
        let log = KeyLog::default();
        let governor = InferenceGovernor::default();
        let backend = GovernedBackend {
            ctx: &ctx,
            inner: &log,
            governor: &governor,
        };
        assert!(backend.prewarm(Vec::new(), "prefix".into()).await.is_err());
        let label = TrustLabel::VerifiedLocal;
        let direct = InferenceGovernor::prewarm(&ctx, &log, Vec::new(), label, "prefix").await;
        assert!(direct.is_err());
        assert!(log.prewarmed.lock().unwrap().is_empty());
    }
}
