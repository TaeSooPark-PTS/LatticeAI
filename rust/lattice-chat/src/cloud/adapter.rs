use std::time::Duration;

use lattice_core::worker::{
    deadline_from_env, read_body, read_stream_chunk, send_headers, DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_TIMEOUT,
};
use serde_json::{json, Map, Value};

use crate::boundary::NetworkMode;

use super::{
    CLOUD_API_KEY_ENV, CLOUD_BASE_URL_ENV, CLOUD_MODEL_ENV, DEFAULT_CLOUD_BASE_URL,
    DEFAULT_CLOUD_MODEL,
};

pub trait EgressAudit: Send + Sync {
    fn record(&self, event: &Value);
}

#[allow(clippy::too_many_arguments)]
pub fn cloud_egress_event(
    node_ids: &[String],
    token_estimate: i64,
    mode: NetworkMode,
    provider: &str,
    model: Option<&str>,
    user_email: Option<&str>,
    workspace_id: Option<&str>,
    outcome: &str,
    detail: Option<&str>,
    reason: Option<&str>,
) -> Value {
    let mut event = Map::new();
    event.insert("event".into(), json!("cloud_egress"));
    event.insert("outcome".into(), json!(outcome));
    event.insert("mode".into(), json!(mode.as_str()));
    event.insert("provider".into(), json!(provider));
    event.insert("model".into(), json!(model));
    event.insert("node_ids".into(), json!(node_ids));
    event.insert("node_count".into(), json!(node_ids.len()));
    event.insert("token_estimate".into(), json!(token_estimate));
    event.insert("user_email".into(), json!(user_email));
    event.insert("workspace_id".into(), json!(workspace_id));
    if let Some(detail) = detail.filter(|detail| !detail.is_empty()) {
        event.insert("detail".into(), json!(detail));
    }
    if let Some(reason) = reason.filter(|reason| !reason.is_empty()) {
        event.insert("reason".into(), json!(reason));
    }
    Value::Object(event)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloudTurnResult {
    pub user_message: String,
    pub answer_text: String,
    pub sent_node_ids: Vec<String>,
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone)]
pub struct OpenAiCompatibleAdapter {
    api_key: String,
    base_url: String,
    default_model: String,
    client: reqwest::Client,
    header_timeout: Duration,
    idle_timeout: Duration,
}

impl OpenAiCompatibleAdapter {
    pub const PROVIDER_NAME: &'static str = "openai_compatible";

    pub fn from_env(client: reqwest::Client) -> Self {
        let read = |name: &str| std::env::var(name).unwrap_or_default().trim().to_string();
        let base_url = read(CLOUD_BASE_URL_ENV);
        let model = read(CLOUD_MODEL_ENV);
        Self::from_parts(
            read(CLOUD_API_KEY_ENV),
            if base_url.is_empty() {
                DEFAULT_CLOUD_BASE_URL.to_string()
            } else {
                base_url
            },
            if model.is_empty() {
                DEFAULT_CLOUD_MODEL.to_string()
            } else {
                model
            },
        )
        .with_client(client)
    }

    pub fn from_parts(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: base_url.into(),
            default_model: model.into(),
            client: reqwest::Client::builder()
                .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
                .build()
                .expect("default cloud transport configuration"),
            header_timeout: deadline_from_env(
                "LATTICEAI_CLOUD_HEADER_TIMEOUT_SECONDS",
                DEFAULT_TIMEOUT,
            ),
            idle_timeout: deadline_from_env(
                "LATTICEAI_CLOUD_IDLE_TIMEOUT_SECONDS",
                DEFAULT_TIMEOUT,
            ),
        }
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    pub fn with_stream_deadlines(mut self, headers: Duration, idle: Duration) -> Self {
        self.header_timeout = headers;
        self.idle_timeout = idle;
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_api_key(mut self, api_key: impl Into<String>) -> Self {
        self.api_key = api_key.into();
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.default_model = model.into();
        self
    }

    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    pub fn configured(&self) -> bool {
        !self.api_key.is_empty()
    }

    pub async fn probe_models(&self) -> Result<Vec<String>, String> {
        if !self.configured() {
            return Err("The API key is empty.".into());
        }
        let url = format!("{}/models", self.base_url.trim_end_matches('/'));
        let request = self
            .client
            .get(&url)
            .header("authorization", format!("Bearer {}", self.api_key))
            .header("content-type", "application/json")
            .timeout(Duration::from_secs(3));
        let response = send_headers(request, "/models", Duration::from_secs(3))
            .await
            .map_err(|error| format!("cloud provider unreachable: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "cloud provider answered {}",
                response.status().as_u16()
            ));
        }
        let bytes = read_body(response, "/models")
            .await
            .map_err(|error| format!("cloud /models body failed: {error}"))?;
        let body: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("cloud /models was not JSON: {error}"))?;
        let ids = body
            .get("data")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .or_else(|| {
                body.get("models").and_then(Value::as_array).map(|rows| {
                    rows.iter()
                        .filter_map(|row| {
                            row.as_str()
                                .or_else(|| row.get("id").and_then(Value::as_str))
                        })
                        .map(str::to_string)
                        .collect()
                })
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return Err("cloud /models listed no models".into());
        }
        Ok(ids)
    }

    pub fn messages(system: &str, user: &str, context: &str) -> Value {
        let mut messages = vec![json!({"role": "system", "content": system})];
        if !context.is_empty() {
            messages.push(json!({
                "role": "system",
                "content": format!(
                    "Local Knowledge Graph context (minimal related nodes only):\n{context}"
                ),
            }));
        }
        messages.push(json!({"role": "user", "content": user}));
        Value::Array(messages)
    }

    pub async fn stream(
        &self,
        system: &str,
        user: &str,
        context: &str,
        model: Option<&str>,
        on_piece: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        if !self.configured() {
            return Err(
                "Cloud adapter is not configured. Set LATTICEAI_CLOUD_API_KEY \
                 (and optionally LATTICEAI_CLOUD_BASE_URL / LATTICEAI_CLOUD_MODEL)."
                    .to_string(),
            );
        }
        let chosen = model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(&self.default_model);
        let body = json!({
            "model": chosen,
            "messages": Self::messages(system, user, context),
            "stream": true,
            "temperature": 0.2,
        });
        let request = self
            .client
            .post(format!(
                "{}/chat/completions",
                self.base_url.trim_end_matches('/')
            ))
            .header("authorization", format!("Bearer {}", self.api_key))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).map_err(|error| error.to_string())?);
        let mut response = send_headers(request, "/chat/completions", self.header_timeout)
            .await
            .map_err(|error| format!("cloud provider unreachable: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "cloud provider answered {}",
                response.status().as_u16()
            ));
        }
        let mut reader = crate::worker::FrameReader::new();
        loop {
            let chunk = read_stream_chunk(&mut response, "/chat/completions", self.idle_timeout)
                .await
                .map_err(|error| format!("cloud stream failed: {error}"))?;
            let Some(chunk) = chunk else { break };
            for frame in reader.push_data(&chunk) {
                if !Self::emit(&frame, on_piece) {
                    return Ok(());
                }
            }
        }
        if let Some(frame) = reader.finish_data() {
            Self::emit(&frame, on_piece);
        }
        Ok(())
    }

    fn emit(
        frame: &crate::worker::DataFrame,
        on_piece: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> bool {
        let crate::worker::DataFrame::Payload(payload) = frame else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(payload) else {
            return true;
        };
        let piece = Self::delta_text(&parsed);
        if piece.is_empty() {
            return true;
        }
        on_piece(&piece)
    }

    pub fn delta_text(payload: &Value) -> String {
        payload
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("delta"))
            .and_then(|delta| delta.get("content"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
