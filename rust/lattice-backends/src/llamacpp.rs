use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use lattice_egress::StatusCode;
use lattice_harness_api::model::{
    BackendHealth, ChatMessage, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, PrewarmReport, PromptCaching, SamplingParams, TokenSink,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::Value;

use crate::http::{
    constraint_fields, elapsed_ms, emit_prefill, require_native_tools, require_prefill_support,
    transport_error, with_deadline, HttpBackendConfig, HttpCore,
};
use crate::openai_compat::InFlight;
use crate::openai_wire::{build_body, execute, wants_stream, WireOptions};
use crate::render::{prepare_messages, with_prefill};

const BACKEND: &str = "llamacpp";
const CONSTRAINT_FIELDS: &[&str] = &["grammar", "json_schema", "response_format"];

struct SlotEntry {
    cache_key: String,
    last_used: u64,
}

pub struct KvSlots {
    capacity: usize,
    clock: AtomicU64,
    entries: Mutex<Vec<SlotEntry>>,
}

impl KvSlots {
    pub fn new(capacity: u32) -> Self {
        Self {
            capacity: usize::try_from(capacity.max(1)).unwrap_or(1),
            clock: AtomicU64::new(0),
            entries: Mutex::new(Vec::new()),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Vec<SlotEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn assign(&self, cache_key: &str) -> u32 {
        let tick = self.clock.fetch_add(1, Ordering::SeqCst) + 1;
        let mut entries = self.entries();
        let index = if let Some(found) = entries
            .iter()
            .position(|entry| entry.cache_key == cache_key)
        {
            found
        } else if entries.len() < self.capacity {
            entries.push(SlotEntry {
                cache_key: cache_key.to_string(),
                last_used: tick,
            });
            entries.len() - 1
        } else {
            let oldest = entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
                .map_or(0, |(index, _)| index);
            entries[oldest].cache_key = cache_key.to_string();
            oldest
        };
        entries[index].last_used = tick;
        u32::try_from(index).unwrap_or(0)
    }

    pub fn assigned(&self) -> Vec<(u32, String)> {
        self.entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| (u32::try_from(index).unwrap_or(0), entry.cache_key.clone()))
            .collect()
    }

    pub fn clear(&self) {
        self.entries().clear();
    }
}

pub trait ServerRelease: Send + Sync {
    fn release(&self) -> BoxFuture<'_, HarnessResult<bool>>;
}

pub struct ManagedServerRelease {
    servers: crate::runtime::servers::ServerManager,
    label: String,
}

impl ManagedServerRelease {
    pub fn new(servers: crate::runtime::servers::ServerManager, label: impl Into<String>) -> Self {
        Self {
            servers,
            label: label.into(),
        }
    }
}

impl ServerRelease for ManagedServerRelease {
    fn release(&self) -> BoxFuture<'_, HarnessResult<bool>> {
        Box::pin(async move {
            self.servers
                .release(&self.label)
                .await
                .map_err(|error| HarnessError::backend(BACKEND, error.detail, true))
        })
    }
}

pub struct LlamaCppBackend {
    config: HttpBackendConfig,
    core: HttpCore,
    slots: KvSlots,
    in_flight: AtomicU32,
    release: Option<Arc<dyn ServerRelease>>,
    released: AtomicBool,
}

impl LlamaCppBackend {
    pub fn new(config: HttpBackendConfig, slot_count: u32) -> HarnessResult<Self> {
        let core = HttpCore::new(BACKEND, &config.base_url, config.connect_timeout_ms)?;
        Ok(Self {
            config,
            core,
            slots: KvSlots::new(slot_count),
            in_flight: AtomicU32::new(0),
            release: None,
            released: AtomicBool::new(false),
        })
    }

    pub fn with_server_release(mut self, release: Arc<dyn ServerRelease>) -> Self {
        self.release = Some(release);
        self
    }

    pub fn process_released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }

    pub fn slots(&self) -> &KvSlots {
        &self.slots
    }

    fn options(&self, cache_key: &str) -> WireOptions {
        let kv = self.config.profile.prompt_caching == PromptCaching::KvPrefix;
        WireOptions {
            backend: BACKEND,
            json_schema: true,
            gbnf_field: true,
            cache_prompt: kv,
            id_slot: (kv && !cache_key.is_empty()).then(|| self.slots.assign(cache_key)),
            breakpoints: None,
        }
    }

    fn post(&self, body: &Value) -> lattice_egress::RequestBuilder {
        self.core
            .client
            .post(self.core.url("/v1/chat/completions"))
            .json(body)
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
        let options = self.options(&request.cache_key);
        let body = build_body(
            &self.config.wire_model,
            request,
            &messages,
            stream,
            &options,
        )?;
        let builder = self.post(&body);
        emit_prefill(sink, &request.prefill);
        let fields = constraint_fields(&request.constraint, CONSTRAINT_FIELDS);
        let outcome = execute(&self.core, builder, stream, sink, fields).await?;
        Ok(outcome.into_response(request.model.clone(), &request.prefill, started))
    }

    async fn prewarm_inner(
        &self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> HarnessResult<PrewarmReport> {
        let started = Instant::now();
        let profile = &self.config.profile;
        if profile.prompt_caching != PromptCaching::KvPrefix || prefix.is_empty() {
            return Ok(PrewarmReport::default());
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
            &self.options(&cache_key),
        )?;
        let outcome = execute(&self.core, self.post(&body), false, None, &[]).await?;
        Ok(PrewarmReport {
            cached_tokens: outcome.usage.input,
            latency_ms: elapsed_ms(started),
        })
    }

    async fn health_inner(&self) -> HarnessResult<BackendHealth> {
        let response = self
            .core
            .client
            .get(self.core.url("/health"))
            .send()
            .await
            .map_err(|error| transport_error(BACKEND, &error))?;
        let status = response.status();
        let loaded = if status == StatusCode::SERVICE_UNAVAILABLE {
            false
        } else if status.is_success() {
            let body: Value = response.json().await.unwrap_or(Value::Null);
            body.get("status")
                .and_then(Value::as_str)
                .is_none_or(|state| state == "ok")
        } else {
            let text = response.text().await.unwrap_or_default();
            return Err(crate::http::status_error(BACKEND, status, &text, &[]));
        };
        Ok(BackendHealth {
            loaded,
            resident_memory_mb: if loaded {
                self.config.profile.resident_memory_mb
            } else {
                0
            },
            queue_depth: self.in_flight.load(Ordering::SeqCst),
        })
    }

    async fn erase_slots(&self) -> HarnessResult<()> {
        for (slot, _) in self.slots.assigned() {
            let url = self.core.url(&format!("/slots/{slot}?action=erase"));
            self.core
                .send(self.core.client.post(url), &[])
                .await
                .map_err(|error| match error {
                    HarnessError::Backend {
                        detail, transient, ..
                    } => HarnessError::backend(
                        BACKEND,
                        format!("erasing slot {slot}: {detail}"),
                        transient,
                    ),
                    other => other,
                })?;
        }
        Ok(())
    }

    async fn unload_inner(&self) -> HarnessResult<()> {
        let erased = self.erase_slots().await;
        let Some(release) = &self.release else {
            erased?;
            self.slots.clear();
            return Ok(());
        };
        let released = release.release().await?;
        if !released {
            erased?;
        }
        self.slots.clear();
        self.released.store(released, Ordering::SeqCst);
        Ok(())
    }
}

impl ModelBackend for LlamaCppBackend {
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
                "llamacpp.generate",
                request.timeout_ms,
                self.generate_inner(&request, sink.as_ref(), started),
            )
            .await
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move { self.prewarm_inner(prefix, cache_key).await })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move { self.health_inner().await })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { self.unload_inner().await })
    }
}

#[cfg(test)]
mod tests {
    use super::KvSlots;

    #[test]
    fn one_slot_per_cache_key_with_lru_reuse() {
        let slots = KvSlots::new(2);
        assert_eq!(slots.assign("a"), 0);
        assert_eq!(slots.assign("b"), 1);
        assert_eq!(slots.assign("a"), 0);
        assert_eq!(slots.assign("c"), 1);
        assert_eq!(slots.assign("a"), 0);
        assert_eq!(slots.assigned().len(), 2);
    }
}
