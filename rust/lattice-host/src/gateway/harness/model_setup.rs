use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::onnx::{activate, setup_model, ModelFetcher, ModelSpec};
use serde::Deserialize;
use serde_json::{json, Value};

use super::run::refuse;
use super::HarnessRuntime;

pub const MAX_MODEL_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

fn default_activate() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetupBody {
    #[serde(flatten)]
    pub spec: ModelSpec,
    #[serde(default = "default_activate")]
    pub activate: bool,
}

pub struct HttpModelFetcher {
    client: reqwest::Client,
    max_bytes: u64,
}

impl HttpModelFetcher {
    pub fn new() -> HarnessResult<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| HarnessError::internal(format!("download client: {error}")))?;
        Ok(Self {
            client,
            max_bytes: MAX_MODEL_FILE_BYTES,
        })
    }
}

pub fn download_allowed(url: &reqwest::Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => matches!(
            url.host_str(),
            Some("127.0.0.1") | Some("localhost") | Some("[::1]")
        ),
        _ => false,
    }
}

fn fetch_error(error: &reqwest::Error) -> HarnessError {
    let transient = error.is_timeout() || error.is_connect() || error.is_request();
    HarnessError::backend("model_download", error.to_string(), transient)
}

impl ModelFetcher for HttpModelFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(async move {
            let parsed = reqwest::Url::parse(url)
                .map_err(|error| HarnessError::invalid(format!("model url {url}: {error}")))?;
            if !download_allowed(&parsed) {
                return Err(HarnessError::denied(
                    "model_download",
                    format!("{url} must be https (or http on loopback)"),
                ));
            }
            let mut response = self
                .client
                .get(parsed)
                .send()
                .await
                .map_err(|error| fetch_error(&error))?;
            if !download_allowed(response.url()) {
                return Err(HarnessError::denied(
                    "model_download",
                    format!("{url} redirected to a disallowed location"),
                ));
            }
            let status = response.status();
            if !status.is_success() {
                let transient = status.is_server_error() || status.as_u16() == 429;
                return Err(HarnessError::backend(
                    "model_download",
                    format!("{url} answered {status}"),
                    transient,
                ));
            }
            let file =
                std::fs::File::create(destination).map_err(|error| HarnessError::Storage {
                    detail: format!("{}: {error}", destination.display()),
                })?;
            let mut writer = std::io::BufWriter::new(file);
            let mut total = 0_u64;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| fetch_error(&error))?
            {
                total = total.saturating_add(chunk.len() as u64);
                if total > self.max_bytes {
                    return Err(HarnessError::BudgetExceeded {
                        budget: "model_download_bytes".into(),
                        limit: self.max_bytes,
                        requested: total,
                    });
                }
                writer
                    .write_all(&chunk)
                    .map_err(|error| HarnessError::Storage {
                        detail: format!("{}: {error}", destination.display()),
                    })?;
            }
            writer.flush().map_err(|error| HarnessError::Storage {
                detail: format!("{}: {error}", destination.display()),
            })?;
            Ok(total)
        })
    }
}

pub async fn install(
    runtime: &HarnessRuntime,
    body: SetupBody,
    fetcher: &dyn ModelFetcher,
) -> HarnessResult<Value> {
    let models = runtime.retrieval_models();
    let root = models.models_root();
    let report = setup_model(&body.spec, &root, fetcher).await?;
    if body.activate {
        activate(&root, report.kind, &report.name)?;
    }
    models.invalidate();
    let loaded = models.current().await;
    Ok(json!({
        "ok": true,
        "model": report,
        "activated": body.activate,
        "retrieval_models": loaded.status_json(),
    }))
}

fn status_of(error: &HarnessError) -> (StatusCode, &'static str) {
    match error {
        HarnessError::InvalidInput { .. } => (StatusCode::BAD_REQUEST, "invalid_request"),
        HarnessError::PolicyDenied { .. } => (StatusCode::FORBIDDEN, "download_denied"),
        HarnessError::BudgetExceeded { .. } => (StatusCode::PAYLOAD_TOO_LARGE, "model_too_large"),
        HarnessError::Backend {
            transient: true, ..
        }
        | HarnessError::Timeout { .. } => (StatusCode::BAD_GATEWAY, "download_failed"),
        HarnessError::Backend { .. } => (StatusCode::CONFLICT, "model_refused"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "setup_failed"),
    }
}

pub async fn setup(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    if let Err(response) = runtime.auth().require_admin(&headers) {
        return response;
    }
    let body: SetupBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                error.to_string(),
            )
        }
    };
    let fetcher = match HttpModelFetcher::new() {
        Ok(fetcher) => fetcher,
        Err(error) => {
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "setup_failed",
                error.to_string(),
            )
        }
    };
    match install(&runtime, body, &fetcher).await {
        Ok(payload) => Json(payload).into_response(),
        Err(error) => {
            let (status, code) = status_of(&error);
            refuse(status, code, error.to_string())
        }
    }
}
