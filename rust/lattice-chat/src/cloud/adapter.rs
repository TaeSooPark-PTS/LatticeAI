use std::time::Duration;

use lattice_egress::llm_http::{Completion, LlmHttp, Provider};
use lattice_egress::worker::{deadline_from_env, DEFAULT_CONNECT_TIMEOUT, DEFAULT_TIMEOUT};
use lattice_harness_api::model::TaskClass;
use serde_json::{json, Map, Value};

use crate::boundary::NetworkMode;
use crate::inference::{ChatGate, ChatRoute};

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

#[derive(Clone)]
pub struct OpenAiCompatibleAdapter {
    pub(super) dispatch: Option<lattice_egress::DispatchStatus>,
    protocol: Provider,
    api_key: String,
    base_url: String,
    default_model: String,
    client: lattice_egress::Client,
    header_timeout: Duration,
    idle_timeout: Duration,
}

impl std::fmt::Debug for OpenAiCompatibleAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenAiCompatibleAdapter")
            .field("protocol", &self.protocol)
            .finish_non_exhaustive()
    }
}

impl OpenAiCompatibleAdapter {
    pub const PROVIDER_NAME: &'static str = "openai_compatible";

    pub fn from_env(client: lattice_egress::Client) -> Self {
        let read = |name: &str| std::env::var(name).unwrap_or_default().trim().to_string();
        let base_url = read(CLOUD_BASE_URL_ENV);
        let model = read(CLOUD_MODEL_ENV);
        Self::assemble(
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
            client,
        )
    }

    pub fn from_parts(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, lattice_egress::http_client::HttpClientError> {
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::ModelProvider,
        )
        .refuse_redirects()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .build()?;
        Ok(Self::assemble(api_key, base_url, model, client))
    }

    fn assemble(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        model: impl Into<String>,
        client: lattice_egress::Client,
    ) -> Self {
        Self {
            dispatch: None,
            protocol: Provider::OpenAi,
            api_key: api_key.into(),
            base_url: base_url.into(),
            default_model: model.into(),
            client,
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

    pub fn with_provider(mut self, provider: Provider) -> Self {
        self.protocol = provider;
        self
    }

    fn transport(&self) -> Result<LlmHttp, String> {
        let mut transport = LlmHttp::new(self.protocol, &self.base_url, &self.api_key)
            .map_err(|error| error.to_string())?
            .with_deadlines(self.header_timeout, self.idle_timeout);
        if self.protocol == Provider::OpenAi {
            transport = transport.with_client(self.client.clone());
        }
        if let Some(dispatch) = &self.dispatch {
            transport = transport.with_dispatch_status(dispatch.clone());
        }
        Ok(transport)
    }

    pub fn with_client(mut self, client: lattice_egress::Client) -> Self {
        self.client = client;
        self
    }

    pub fn with_stream_deadlines(mut self, headers: Duration, idle: Duration) -> Self {
        self.header_timeout = headers;
        self.idle_timeout = idle;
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
        let ids = self
            .transport()?
            .with_deadlines(Duration::from_secs(3), Duration::from_secs(3))
            .models()
            .await
            .map_err(|error| format!("cloud provider unreachable: {error}"))?;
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
        self.stream_gated(None, system, user, context, model, on_piece)
            .await
    }

    pub async fn stream_gated(
        &self,
        gate: Option<ChatGate<'_>>,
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
        let system = if context.is_empty() {
            system.to_owned()
        } else {
            format!("{system}\n\nLocal Knowledge Graph context (minimal related nodes only):\n{context}")
        };
        let completion = Completion {
            history: &[],
            model: chosen,
            system: &system,
            user,
            max_tokens: 0,
            temperature: 0.2,
            image_data: None,
        };
        if let Some(gate) = gate {
            let task = if context.is_empty() {
                TaskClass::Chat
            } else {
                TaskClass::GroundedAnswer
            };
            let route = ChatRoute::cloud(self.transport()?, self.protocol);
            return gate
                .inference
                .open(route, completion, task, gate.caller)
                .await?
                .drain(on_piece)
                .await;
        }
        let mut stream = self
            .transport()?
            .stream(completion)
            .await
            .map_err(|error| error.to_string())?;
        while let Some(piece) = stream
            .next_text()
            .await
            .map_err(|error| error.to_string())?
        {
            if !on_piece(&piece) {
                break;
            }
        }
        Ok(())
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
