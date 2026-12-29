use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_core::Stream;
use serde_json::Value;

use lattice_base::extract_types::ExtractionWorker;
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_harness_api::BoxFuture;

use crate::{Client, RequestBuilder};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const ERROR_BODY_CHARS: usize = 400;
pub const MAX_SUCCESS_BODY: usize = 32 * 1024 * 1024;
pub const MAX_ERROR_BODY: usize = 16 * 1024;

pub fn deadline_from_env(name: &str, default: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(Duration::from_secs)
        .unwrap_or(default)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerSeamError {
    Client(String),
    Transport {
        path: String,
        detail: String,
    },
    Rejected {
        path: String,
        status: u16,
        detail: String,
    },
    BodyTooLarge {
        path: String,
        limit: usize,
    },
    Malformed {
        path: String,
        detail: String,
    },
}

impl WorkerSeamError {
    pub fn status(&self) -> Option<u16> {
        match self {
            WorkerSeamError::Rejected { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            WorkerSeamError::Client(_) => None,
            WorkerSeamError::Transport { path, .. }
            | WorkerSeamError::Rejected { path, .. }
            | WorkerSeamError::BodyTooLarge { path, .. }
            | WorkerSeamError::Malformed { path, .. } => Some(path),
        }
    }

    pub fn is_transient(&self) -> bool {
        match self {
            WorkerSeamError::Transport { .. } => true,
            WorkerSeamError::Rejected { status, .. } => {
                matches!(*status, 429 | 502 | 503 | 504)
            }
            WorkerSeamError::Client(_)
            | WorkerSeamError::BodyTooLarge { .. }
            | WorkerSeamError::Malformed { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerRetryPolicy {
    pub max_retries: usize,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for WorkerRetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 2,
            initial_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(500),
        }
    }
}

impl std::fmt::Display for WorkerSeamError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerSeamError::Client(detail) => write!(formatter, "worker client: {detail}"),
            WorkerSeamError::Transport { path, detail } => {
                write!(formatter, "worker seam {path} unreachable: {detail}")
            }
            WorkerSeamError::Rejected {
                path,
                status,
                detail,
            } => write!(formatter, "worker seam {path} answered {status}: {detail}"),
            WorkerSeamError::BodyTooLarge { path, limit } => {
                write!(formatter, "upstream {path} response exceeds {limit} bytes")
            }
            WorkerSeamError::Malformed { path, detail } => {
                write!(formatter, "worker seam {path} answered non-JSON: {detail}")
            }
        }
    }
}

impl std::error::Error for WorkerSeamError {}

#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct WorkerCapabilities {
    #[serde(default)]
    pub llm_extraction_ready: bool,
    pub hash_embedding_contract: Option<EmbeddingIndexContract>,
}

/// Worker paths that this process answers itself.
pub trait InProcessRoutes: Send + Sync {
    /// The answer, or `None` when the worker has to be asked.
    fn answer<'a>(
        &'a self,
        method: &'a http::Method,
        path: &'a str,
        body: &'a [u8],
    ) -> BoxFuture<'a, Option<http::Response<reqwest::Body>>>;
}

#[derive(Clone, Default)]
struct InProcessSlot(Arc<std::sync::RwLock<Option<Arc<dyn InProcessRoutes>>>>);

impl std::fmt::Debug for InProcessSlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("InProcessSlot")
            .field(&self.routes().is_some())
            .finish()
    }
}

impl InProcessSlot {
    fn routes(&self) -> Option<Arc<dyn InProcessRoutes>> {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[derive(Debug, Clone)]
pub struct WorkerSeamClient {
    in_process: InProcessSlot,
    client: Client,
    origin: String,
    headers: BTreeMap<String, String>,
    timeout: Duration,
    idle_timeout: Duration,
    capabilities: Arc<tokio::sync::Mutex<Option<(Instant, WorkerCapabilities)>>>,
}

impl ExtractionWorker for WorkerSeamClient {
    fn ready(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move { self.capabilities().await.llm_extraction_ready })
    }

    fn extract<'a>(&'a self, text: &'a str, kind: &'a str) -> BoxFuture<'a, Option<Value>> {
        Box::pin(async move {
            let body = serde_json::json!({ "text": text, "kind": kind });
            self.post_idempotent_compute("/worker/extract", &body)
                .await
                .ok()
        })
    }
}

impl WorkerSeamClient {
    pub fn new(origin: impl AsRef<str>) -> Result<Self, WorkerSeamError> {
        let client =
            crate::http_client::HttpClientSpec::new(crate::http_client::HttpPurpose::LocalWorker)
                .bypass_proxy()
                .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
                .build()
                .map_err(|error| WorkerSeamError::Client(error.to_string()))?;
        Ok(Self::with_client(client, origin))
    }

    pub fn with_client(client: Client, origin: impl AsRef<str>) -> Self {
        let origin = origin.as_ref().trim().trim_end_matches('/').to_string();
        Self {
            in_process: InProcessSlot::default(),
            client: client.for_origin(&origin),
            origin,
            headers: BTreeMap::new(),
            capabilities: Arc::default(),
            timeout: deadline_from_env("LATTICEAI_WORKER_TIMEOUT_SECONDS", DEFAULT_TIMEOUT),
            idle_timeout: deadline_from_env(
                "LATTICEAI_WORKER_IDLE_TIMEOUT_SECONDS",
                DEFAULT_TIMEOUT,
            ),
        }
    }

    /// Lets this client and all its clones ask `routes` before the worker.
    pub fn serve_in_process(&self, routes: Arc<dyn InProcessRoutes>) {
        *self
            .in_process
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(routes);
    }

    /// The same worker, asked over the network whatever this process could answer itself.
    pub fn past_this_process(&self) -> Self {
        Self {
            in_process: InProcessSlot::default(),
            ..self.clone()
        }
    }

    async fn send(
        &self,
        request: RequestBuilder,
        method: http::Method,
        path: &str,
        body: &[u8],
        limit: Duration,
    ) -> Result<reqwest::Response, WorkerSeamError> {
        if let Some(routes) = self.in_process.routes() {
            let answer = tokio::time::timeout(limit, routes.answer(&method, path, body))
                .await
                .map_err(|_| deadline_error(path, "request"))?;
            if let Some(answer) = answer {
                return Ok(answer.into());
            }
        }
        request
            .send()
            .await
            .map_err(|error| request_error(path, error))
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self.capabilities = Arc::default();
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("{}{path}", self.origin)
        } else {
            format!("{}/{path}", self.origin)
        }
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, WorkerSeamError> {
        read_json(self.json_post(path, body).await?, path).await
    }

    pub async fn post_json_status(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<(u16, Value), WorkerSeamError> {
        let response = tokio::time::timeout(self.timeout, self.json_post(path, body))
            .await
            .map_err(|_| deadline_error(path, "response headers"))??;
        let status = response.status();
        let bytes = read_body(response, path).await?;
        let value = if status.is_success() {
            decode_json(&bytes, path)?
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                serde_json::json!({"detail": truncate(String::from_utf8_lossy(&bytes).trim(), ERROR_BODY_CHARS)})
            })
        };
        Ok((status.as_u16(), value))
    }

    async fn json_post(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<reqwest::Response, WorkerSeamError> {
        let payload =
            serde_json::to_vec(body).map_err(|error| WorkerSeamError::Client(error.to_string()))?;
        let request = self
            .request(reqwest::Method::POST, path)
            .header("content-type", "application/json")
            .timeout(self.timeout)
            .body(payload.clone());
        self.send(request, http::Method::POST, path, &payload, self.timeout)
            .await
    }

    pub async fn post_idempotent_compute(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<Value, WorkerSeamError> {
        self.post_idempotent_compute_with_policy(path, body, WorkerRetryPolicy::default())
            .await
    }

    pub async fn post_idempotent_compute_with_policy(
        &self,
        path: &str,
        body: &Value,
        policy: WorkerRetryPolicy,
    ) -> Result<Value, WorkerSeamError> {
        let payload =
            serde_json::to_vec(body).map_err(|error| WorkerSeamError::Client(error.to_string()))?;
        let mut key_input = Vec::with_capacity(path.len() + 1 + payload.len());
        key_input.extend_from_slice(path.as_bytes());
        key_input.push(b'\n');
        key_input.extend_from_slice(&payload);
        let digest = lattice_base::runtime::sha256_bytes(&key_input);
        let key = format!("compute-{}", &digest[..32]);
        self.post_idempotent_json(path, &key, body, policy).await
    }

    pub async fn post_idempotent_json(
        &self,
        path: &str,
        idempotency_key: &str,
        body: &Value,
        policy: WorkerRetryPolicy,
    ) -> Result<Value, WorkerSeamError> {
        let payload =
            serde_json::to_vec(body).map_err(|error| WorkerSeamError::Client(error.to_string()))?;
        let mut attempt = 0usize;
        let mut backoff = policy.initial_backoff;
        let started = tokio::time::Instant::now();
        loop {
            let remaining = self.timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(deadline_error(path, "request"));
            }
            let mut request = self
                .request(reqwest::Method::POST, path)
                .header("content-type", "application/json")
                .timeout(remaining)
                .body(payload.clone());
            if !idempotency_key.trim().is_empty() {
                request = request.header("x-lattice-idempotency-key", idempotency_key.trim());
            }
            let sent = self.send(request, http::Method::POST, path, &payload, remaining);
            let answer = match sent.await {
                Ok(response) => read_json(response, path).await,
                Err(error) => Err(error),
            };
            match answer {
                Ok(val) => return Ok(val),
                Err(err) if attempt < policy.max_retries && err.is_transient() => {
                    if backoff >= self.timeout.saturating_sub(started.elapsed()) {
                        return Err(err);
                    }
                    attempt += 1;
                    if !backoff.is_zero() {
                        tokio::time::sleep(backoff).await;
                    }
                    backoff = backoff.saturating_mul(2).min(policy.max_backoff);
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub async fn capabilities(&self) -> WorkerCapabilities {
        let mut cache = self.capabilities.lock().await;
        if let Some((checked, capabilities)) = &*cache {
            if checked.elapsed() < Duration::from_secs(10) {
                return capabilities.clone();
            }
        }
        let path = "/worker/sysinfo";
        let capabilities: WorkerCapabilities = self
            .get_json_within(path, self.timeout.min(Duration::from_secs(1)))
            .await
            .ok()
            .and_then(|mut payload| payload.get_mut("capabilities").map(Value::take))
            .and_then(|capabilities| serde_json::from_value(capabilities).ok())
            .unwrap_or_default();
        *cache = Some((Instant::now(), capabilities.clone()));
        capabilities
    }

    pub async fn get_json(&self, path: &str) -> Result<Value, WorkerSeamError> {
        self.get_json_within(path, self.timeout).await
    }

    async fn get_json_within(&self, path: &str, limit: Duration) -> Result<Value, WorkerSeamError> {
        let request = self.request(reqwest::Method::GET, path).timeout(limit);
        let response = self
            .send(request, http::Method::GET, path, &[], limit)
            .await?;
        read_json(response, path).await
    }

    pub async fn stream_sse(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<SseUpstream, WorkerSeamError> {
        let payload =
            serde_json::to_vec(body).map_err(|error| WorkerSeamError::Client(error.to_string()))?;
        let request = self
            .request(reqwest::Method::POST, path)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .body(payload.clone());
        let sent = self.send(request, http::Method::POST, path, &payload, self.timeout);
        let response = tokio::time::timeout(self.timeout, sent)
            .await
            .map_err(|_| deadline_error(path, "response headers"))??;
        let status = response.status();
        if !status.is_success() {
            let body = tokio::time::timeout(self.idle_timeout, read_body(response, path))
                .await
                .map_err(|_| deadline_error(path, "error body"))??;
            return Err(rejected(path, status, &body));
        }
        Ok(SseUpstream {
            response,
            idle_timeout: self.idle_timeout,
            path: path.to_owned(),
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        let mut request = self.client.request(method, self.url(path));
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        request
    }
}

#[derive(Debug)]
pub struct SseUpstream {
    response: reqwest::Response,
    idle_timeout: Duration,
    path: String,
}

impl SseUpstream {
    pub fn status(&self) -> reqwest::StatusCode {
        self.response.status()
    }

    pub fn headers(&self) -> &reqwest::header::HeaderMap {
        self.response.headers()
    }

    pub fn content_type(&self) -> Option<&str> {
        self.response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
    }

    pub async fn chunk(&mut self) -> Result<Option<Bytes>, WorkerSeamError> {
        read_stream_chunk(&mut self.response, &self.path, self.idle_timeout).await
    }

    pub fn into_byte_stream(self) -> impl Stream<Item = Result<Bytes, WorkerSeamError>> {
        futures_util::stream::try_unfold(self, |mut upstream| async move {
            Ok(upstream.chunk().await?.map(|bytes| (bytes, upstream)))
        })
    }
}

fn transport_error(path: &str, error: impl std::fmt::Display) -> WorkerSeamError {
    WorkerSeamError::Transport {
        path: path.to_owned(),
        detail: error.to_string(),
    }
}

/// A refusal by the egress policy is final, so it is not a transport error.
fn request_error(path: &str, error: crate::Error) -> WorkerSeamError {
    match error.denied() {
        Some(denied) => WorkerSeamError::Client(denied.to_string()),
        None => transport_error(path, error.without_url()),
    }
}

fn deadline_error(path: &str, phase: &str) -> WorkerSeamError {
    transport_error(path, format!("{phase} timed out"))
}

pub async fn send_headers(
    request: RequestBuilder,
    path: &str,
    timeout: Duration,
) -> Result<reqwest::Response, WorkerSeamError> {
    tokio::time::timeout(timeout, request.send())
        .await
        .map_err(|_| deadline_error(path, "response headers"))?
        .map_err(|error| request_error(path, error))
}

pub async fn read_stream_chunk(
    response: &mut reqwest::Response,
    path: &str,
    timeout: Duration,
) -> Result<Option<Bytes>, WorkerSeamError> {
    tokio::time::timeout(timeout, response.chunk())
        .await
        .map_err(|_| deadline_error(path, "idle stream read"))?
        .map_err(|error| transport_error(path, error.without_url()))
}

pub async fn read_body(
    mut response: reqwest::Response,
    path: &str,
) -> Result<Vec<u8>, WorkerSeamError> {
    let limit = if response.status().is_success() {
        MAX_SUCCESS_BODY
    } else {
        MAX_ERROR_BODY
    };
    let oversized = || WorkerSeamError::BodyTooLarge {
        path: path.to_owned(),
        limit,
    };
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(oversized());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| transport_error(path, err.without_url()))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(oversized());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn read_json(response: reqwest::Response, path: &str) -> Result<Value, WorkerSeamError> {
    let status = response.status();
    let bytes = read_body(response, path).await?;
    if !status.is_success() {
        return Err(rejected(path, status, &bytes));
    }
    decode_json(&bytes, path)
}

fn rejected(path: &str, status: reqwest::StatusCode, body: &[u8]) -> WorkerSeamError {
    WorkerSeamError::Rejected {
        path: path.to_owned(),
        status: status.as_u16(),
        detail: truncate(String::from_utf8_lossy(body).trim(), ERROR_BODY_CHARS),
    }
}

fn decode_json(bytes: &[u8], path: &str) -> Result<Value, WorkerSeamError> {
    serde_json::from_slice(bytes).map_err(|_| WorkerSeamError::Malformed {
        path: path.to_owned(),
        detail: truncate(String::from_utf8_lossy(bytes).trim(), ERROR_BODY_CHARS),
    })
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_origin_loses_its_trailing_slash_exactly_once() {
        let client = WorkerSeamClient::new("http://127.0.0.1:4825/").expect("client");
        assert_eq!(client.origin(), "http://127.0.0.1:4825");
        assert_eq!(client.url("/health"), "http://127.0.0.1:4825/health");
        assert_eq!(client.url("health"), "http://127.0.0.1:4825/health");
        let bare = WorkerSeamClient::new("  http://127.0.0.1:4825  ").expect("client");
        assert_eq!(bare.origin(), client.origin());
    }

    #[test]
    fn the_timeout_is_configurable_and_defaults_to_the_ingest_seams() {
        let client = WorkerSeamClient::new("http://127.0.0.1:4825").expect("client");
        assert_eq!(client.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(
            client.with_timeout(Duration::from_secs(2)).timeout(),
            Duration::from_secs(2)
        );
    }

    #[test]
    fn errors_say_what_went_wrong_and_carry_the_status() {
        let rejected = WorkerSeamError::Rejected {
            path: "/agent/llm".into(),
            status: 403,
            detail: "forbidden".into(),
        };
        assert_eq!(rejected.status(), Some(403));
        assert_eq!(rejected.path(), Some("/agent/llm"));
        assert!(rejected.to_string().contains("403"));

        let transport = WorkerSeamError::Transport {
            path: "/health".into(),
            detail: "connection refused".into(),
        };
        assert_eq!(transport.status(), None);
        assert!(transport.to_string().contains("unreachable"));

        let malformed = WorkerSeamError::Malformed {
            path: "/models".into(),
            detail: "<html>".into(),
        };
        assert!(malformed.to_string().contains("non-JSON"));
        assert_eq!(malformed.path(), Some("/models"));

        let client = WorkerSeamError::Client("bad url".into());
        assert_eq!(client.path(), None);
        assert!(client.to_string().contains("worker client"));
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        assert_eq!(truncate("한국어", 10), "한국어");
        assert_eq!(truncate("한국어입니다", 3), "한국어…");
    }

    #[tokio::test]
    async fn idempotent_post_recovers_from_transient_503_and_stops_on_400() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_server = Arc::clone(&hits);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let n = hits_server.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                let read_n = socket.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..read_n]);
                assert!(
                    req_str
                        .to_ascii_lowercase()
                        .contains("x-lattice-idempotency-key: job-123"),
                    "missing idempotency header in request: {req_str}"
                );
                let response = match n {
                    0 => {
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 12\r\nConnection: close\r\n\r\nrestarting.."
                    }
                    1 => {
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
                    }
                    _ => {
                        "HTTP/1.1 400 Bad Request\r\nContent-Length: 11\r\nConnection: close\r\n\r\nbad payload"
                    }
                };
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });

        let client = WorkerSeamClient::new(format!("http://{addr}")).expect("client");
        let policy = WorkerRetryPolicy {
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
        };
        let ok = client
            .post_idempotent_json(
                "/worker/extract",
                "job-123",
                &serde_json::json!({"q": "hi"}),
                policy,
            )
            .await
            .expect("retry succeeds on second attempt");
        assert_eq!(ok["ok"], true);
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let err = client
            .post_idempotent_json(
                "/worker/extract",
                "job-123",
                &serde_json::json!({"q": "bad"}),
                policy,
            )
            .await
            .expect_err("400 should not retry");
        assert!(!err.is_transient());
        assert_eq!(err.status(), Some(400));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }
}
