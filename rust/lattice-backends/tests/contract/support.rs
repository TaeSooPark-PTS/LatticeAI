use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use lattice_backends::http::ApiKey;
use lattice_harness::api::ids::ModelId;
use lattice_harness::api::model::{
    BackendKind, GrammarKind, ModelCapabilityProfile, ModelLocality, ModelTier, PromptCaching,
    TokenSink, ToolSpec,
};
use lattice_harness::api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_harness::api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct Captured {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub delay_ms: u64,
    pub headers: Vec<(&'static str, String)>,
}

impl Reply {
    pub fn json(value: Value) -> Self {
        Self::status(200, value)
    }

    pub fn status(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: value.to_string().into_bytes(),
            delay_ms: 0,
            headers: Vec::new(),
        }
    }

    pub fn raw(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type,
            body: body.into(),
            delay_ms: 0,
            headers: Vec::new(),
        }
    }

    pub fn delayed(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }
}

type Handler = Arc<dyn Fn(&Captured) -> Reply + Send + Sync>;

#[derive(Clone)]
struct StubState {
    captured: Arc<Mutex<Vec<Captured>>>,
    handler: Handler,
}

pub struct Stub {
    pub base: String,
    captured: Arc<Mutex<Vec<Captured>>>,
}

impl Stub {
    pub async fn with_handler(
        handler: impl Fn(&Captured) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let state = StubState {
            captured: captured.clone(),
            handler: Arc::new(handler),
        };
        let router = Router::new().fallback(handle).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            base: format!("http://{address}"),
            captured,
        }
    }

    pub async fn scripted(replies: Vec<Reply>) -> Self {
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        Self::with_handler(move |_| {
            queue
                .lock()
                .expect("queue")
                .pop_front()
                .unwrap_or_else(|| Reply::status(500, json!({"error": "script exhausted"})))
        })
        .await
    }

    pub fn requests(&self) -> Vec<Captured> {
        self.captured.lock().expect("captured").clone()
    }

    pub fn last(&self) -> Captured {
        self.requests()
            .last()
            .cloned()
            .expect("a request reached the stub")
    }
}

async fn handle(
    State(state): State<StubState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let captured = Captured {
        method: method.to_string(),
        path: uri.path_and_query().map_or_else(
            || uri.path().to_string(),
            |value| value.as_str().to_string(),
        ),
        headers: headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or("").to_string(),
                )
            })
            .collect(),
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    state
        .captured
        .lock()
        .expect("captured")
        .push(captured.clone());
    let reply = (state.handler)(&captured);
    if reply.delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(reply.delay_ms)).await;
    }
    let mut response = (
        StatusCode::from_u16(reply.status).expect("status"),
        [(axum::http::header::CONTENT_TYPE, reply.content_type)],
        reply.body,
    )
        .into_response();
    for (name, value) in reply.headers {
        response
            .headers_mut()
            .insert(name, value.parse().expect("header value"));
    }
    response
}

pub async fn dead_base() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    drop(listener);
    format!("http://{address}")
}

pub fn sse(events: &[Value]) -> Vec<u8> {
    let mut out = String::new();
    for event in events {
        out.push_str("data: ");
        out.push_str(&event.to_string());
        out.push_str("\n\n");
    }
    out.push_str("data: [DONE]\n\n");
    out.into_bytes()
}

pub fn ndjson(lines: &[Value]) -> Vec<u8> {
    let mut out = String::new();
    for line in lines {
        out.push_str(&line.to_string());
        out.push('\n');
    }
    out.into_bytes()
}

pub fn profile(backend: BackendKind, locality: ModelLocality) -> ModelCapabilityProfile {
    ModelCapabilityProfile {
        model_id: ModelId::new("stub-model"),
        backend,
        tier: ModelTier::Mid,
        locality,
        context_window: 32_768,
        max_output_tokens: 2048,
        native_tool_calling: true,
        parallel_tool_calls: true,
        grammars: vec![GrammarKind::JsonSchema],
        json_mode: true,
        vision: false,
        supports_prefill: true,
        tool_role: true,
        prompt_caching: PromptCaching::None,
        measured_json_reliability: 0.0,
        resident_memory_mb: 4096,
        tokens_per_second: 20.0,
        cost_per_mtok_in: 0.0,
        cost_per_mtok_out: 0.0,
        image_caption: false,
        image_generation: false,
    }
}

pub fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "read_file".to_string(),
        description: "Read a file".to_string(),
        parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
    }]
}

#[derive(Default)]
pub struct MemorySecrets {
    pub requesters: Mutex<Vec<ProcessRole>>,
}

impl SecretStore for MemorySecrets {
    fn get<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async move {
            self.requesters.lock().expect("requesters").push(requester);
            if requester == ProcessRole::ModelBackend && secret.service == "stub" {
                Ok(SecretValue::new(format!("key-for-{}", secret.account)))
            } else {
                Err(HarnessError::denied("secret", "unknown secret"))
            }
        })
    }

    fn put<'a>(
        &'a self,
        _requester: ProcessRole,
        _secret: &'a SecretRef,
        _value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { Err(HarnessError::unsupported("read-only test store")) })
    }

    fn delete<'a>(
        &'a self,
        _requester: ProcessRole,
        _secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { Err(HarnessError::unsupported("read-only test store")) })
    }
}

pub fn api_key(store: Arc<MemorySecrets>) -> ApiKey {
    ApiKey::new(
        store,
        SecretRef {
            service: "stub".to_string(),
            account: "acct".to_string(),
        },
    )
}

#[derive(Default)]
pub struct Collect(pub Mutex<String>);

impl TokenSink for Collect {
    fn on_text(&self, delta: &str) {
        self.0.lock().expect("sink").push_str(delta);
    }
}

pub fn is_transient_backend(error: &HarnessError) -> bool {
    matches!(
        error,
        HarnessError::Backend {
            transient: true,
            ..
        }
    )
}

pub fn is_permanent_backend(error: &HarnessError) -> bool {
    matches!(
        error,
        HarnessError::Backend {
            transient: false,
            ..
        }
    )
}
