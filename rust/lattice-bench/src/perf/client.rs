use std::time::{Duration, Instant};

use lattice_backends::http::{sse_data, u64_at, LineBuffer};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

use super::schema::{StepSample, TimingSource};

pub const MLX_WORKER_KIND: &str = "mlx-worker";
const MLX_WORKER_TOKEN_HEADER: &str = "x-lattice-worker-token";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Protocol {
    #[default]
    OpenAi,
    MlxWorker,
}

impl Protocol {
    pub fn for_kind(kind: &str) -> Self {
        if kind == MLX_WORKER_KIND {
            Self::MlxWorker
        } else {
            Self::OpenAi
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatClient {
    http: lattice_egress::Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
    protocol: Protocol,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleOptions {
    pub temperature: f32,
    pub seed: u64,
    pub max_tokens: u32,
    pub thinking: Option<bool>,
    pub prompt_cache: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatTurn {
    pub text: String,
    pub sample: StepSample,
    pub engine_build: Option<String>,
}

#[derive(Debug, Default)]
pub struct StreamState {
    text: String,
    reasoning: String,
    first_token_ms: Option<f64>,
    finish: Option<String>,
    usage: Value,
    timings: Value,
    build: Option<String>,
}

impl StreamState {
    pub fn feed(&mut self, chunk: &Value, elapsed_ms: f64) {
        if self.build.is_none() {
            self.build = chunk
                .get("system_fingerprint")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
        }
        if chunk["usage"].is_object() {
            self.usage.clone_from(&chunk["usage"]);
        }
        if chunk["timings"].is_object() {
            self.timings.clone_from(&chunk["timings"]);
        }
        let Some(choice) = chunk.get("choices").and_then(|choices| choices.get(0)) else {
            return;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(reason.to_string());
        }
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
        let mut produced = false;
        for key in ["content", "reasoning_content", "reasoning"] {
            if let Some(piece) = delta.get(key).and_then(Value::as_str) {
                if !piece.is_empty() {
                    produced = true;
                    if key == "content" {
                        self.text.push_str(piece);
                    } else {
                        self.reasoning.push_str(piece);
                    }
                }
            }
        }
        if produced && self.first_token_ms.is_none() {
            self.first_token_ms = Some(elapsed_ms);
        }
    }

    pub fn finish(self, step: u32, total_ms: f64) -> Result<ChatTurn, String> {
        let ttft_ms = self
            .first_token_ms
            .ok_or("stream ended before its first token")?;
        if self.finish.is_none() {
            return Err("stream ended without a finish reason".into());
        }
        let output_sha256 = output_digest(&self.reasoning, &self.text);
        let usage = self.usage;
        let timings = self.timings;
        let draft_tokens = timings.get("draft_n").and_then(Value::as_u64);
        let draft_accepted = timings.get("draft_n_accepted").and_then(Value::as_u64);
        let has_timings = timings.is_object();
        let float = |key: &str| timings.get(key).and_then(Value::as_f64);
        let cached = usage
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .or_else(|| timings["cache_n"].as_u64());
        let prefill_tokens = if has_timings {
            u64_at(&timings, &["prompt_n"])
        } else {
            u64_at(&usage, &["prompt_tokens"]).saturating_sub(cached.unwrap_or(0))
        };
        let mut prompt_tokens = u64_at(&usage, &["prompt_tokens"]);
        if prompt_tokens == 0 {
            prompt_tokens = prefill_tokens.saturating_add(cached.unwrap_or(0));
        }
        let mut decode_tokens = u64_at(&usage, &["completion_tokens"]);
        if decode_tokens == 0 {
            decode_tokens = u64_at(&timings, &["predicted_n"]);
        }
        let (prefill_ms, decode_ms, source) = if has_timings {
            (
                float("prompt_ms"),
                float("predicted_ms"),
                TimingSource::Engine,
            )
        } else {
            (
                None,
                Some((total_ms - ttft_ms).max(0.0)),
                TimingSource::Client,
            )
        };
        Ok(ChatTurn {
            text: self.text,
            sample: StepSample {
                quality: None,
                action_parsed: None,
                action_latency_ms: None,
                step,
                prompt_tokens,
                cached_tokens: cached,
                prefill_tokens,
                prefill_ms,
                ttft_ms,
                decode_tokens,
                decode_ms,
                total_ms,
                source,
                finish: self.finish,
                draft_tokens,
                draft_accepted,
                output_sha256: Some(output_sha256),
                prompt_sha256: None,
            },
            engine_build: self.build,
        })
    }
}

impl ChatClient {
    pub fn new(
        base_url: &str,
        model: &str,
        api_key: Option<String>,
        timeout: Duration,
    ) -> Result<Self, String> {
        let url =
            lattice_egress::Url::parse(base_url).map_err(|e| format!("invalid engine URL: {e}"))?;
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        if !(host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()))
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "expected a loopback engine URL without credentials, query or fragment".into(),
            );
        }
        let http = HttpClientSpec::new(HttpPurpose::LocalService)
            .bypass_proxy()
            .refuse_redirects()
            .timeout(timeout)
            .build()
            .map_err(|err| format!("http client: {err}"))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            api_key,
            protocol: Protocol::OpenAi,
        })
    }

    pub fn speaking(mut self, protocol: Protocol) -> Self {
        self.protocol = protocol;
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn body(&self, messages: &[Value], options: SampleOptions) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "temperature": options.temperature,
            "seed": options.seed,
            "max_tokens": options.max_tokens,
            "cache_prompt": options.prompt_cache,
        });
        if let Some(thinking) = options.thinking {
            body["chat_template_kwargs"] = json!({"enable_thinking": thinking});
        }
        body
    }

    pub fn mlx_body(&self, messages: &[Value], options: SampleOptions) -> Value {
        json!({
            "model_id": self.model,
            "messages": messages,
            "temperature": options.temperature,
            "seed": options.seed,
            "max_tokens": options.max_tokens,
            "prompt_cache": options.prompt_cache,
        })
    }

    pub(super) async fn native(&self, path: &str, payload: &Value) -> Result<Value, String> {
        let mut request = self
            .http
            .post(format!("{}/{path}", self.base_url))
            .json(payload);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        request
            .send()
            .await
            .and_then(|r| Ok(r.error_for_status()?))
            .map_err(|e| format!("{path}: {e}"))?
            .json()
            .await
            .map_err(|e| format!("{path}: {e}"))
    }

    pub async fn chat(
        &self,
        step: u32,
        messages: &[Value],
        options: SampleOptions,
    ) -> Result<ChatTurn, String> {
        let (url, body) = match self.protocol {
            Protocol::OpenAi => (
                format!("{}/v1/chat/completions", self.base_url),
                self.body(messages, options),
            ),
            Protocol::MlxWorker => (
                format!("{}/mlx/stream", self.base_url),
                self.mlx_body(messages, options),
            ),
        };
        let mut request = self.http.post(&url).json(&body);
        if let Some(key) = &self.api_key {
            request = match self.protocol {
                Protocol::OpenAi => request.bearer_auth(key),
                Protocol::MlxWorker => request.header(MLX_WORKER_TOKEN_HEADER, key),
            };
        }
        let started = Instant::now();
        let mut response = request
            .send()
            .await
            .map_err(|err| format!("POST {url}: {err}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let detail = response.text().await.unwrap_or_default();
            return Err(format!(
                "POST {url}: {status} {}",
                detail.chars().take(400).collect::<String>()
            ));
        }
        let mut lines = LineBuffer::new();
        let mut state = StreamState::default();
        let elapsed = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
        while let Some(bytes) = response
            .chunk()
            .await
            .map_err(|err| format!("stream: {err}"))?
        {
            for line in lines.push(&bytes) {
                feed_line(&mut state, &line, elapsed(started), self.protocol)?;
            }
        }
        if let Some(line) = lines.finish() {
            feed_line(&mut state, &line, elapsed(started), self.protocol)?;
        }
        let mut turn = state.finish(step, elapsed(started))?;
        turn.sample.prompt_sha256 = Some(prompt_digest(messages));
        Ok(turn)
    }
}

pub fn prompt_digest(messages: &[Value]) -> String {
    let encoded = serde_json::to_vec(messages).unwrap_or_default();
    lattice_backends::assets::hex(&Sha256::digest(&encoded))
}

pub fn output_digest(reasoning: &str, content: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [reasoning, content] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    lattice_backends::assets::hex(&hasher.finalize())
}

pub fn mlx_frame_chunk(frame: &Value) -> Value {
    if let Some(text) = frame.get("text").and_then(Value::as_str) {
        return json!({"choices": [{"delta": {"content": text}}]});
    }
    let Some(metrics) = frame.get("metrics").filter(|m| m.is_object()) else {
        return frame.clone();
    };
    let count = |key: &str| metrics.get(key).and_then(Value::as_u64).unwrap_or(0);
    let finish = metrics
        .get("finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop");
    json!({
        "choices": [{"delta": {}, "finish_reason": finish}],
        "usage": {
            "prompt_tokens": count("prompt_tokens"),
            "completion_tokens": count("generation_tokens"),
            "prompt_tokens_details": {"cached_tokens": count("cached_tokens")},
        },
    })
}

fn feed_line(
    state: &mut StreamState,
    line: &str,
    elapsed_ms: f64,
    protocol: Protocol,
) -> Result<(), String> {
    let Some(data) = sse_data(line) else {
        return Ok(());
    };
    if data.trim() == "[DONE]" {
        return Ok(());
    }
    let mut chunk: Value =
        serde_json::from_str(data).map_err(|e| format!("invalid completion event: {e}"))?;
    if protocol == Protocol::MlxWorker {
        chunk = mlx_frame_chunk(&chunk);
    }
    if chunk.get("error").is_some_and(|e| !e.is_null()) {
        return Err("engine reported a streaming error".into());
    }
    state.feed(&chunk, elapsed_ms);
    Ok(())
}
