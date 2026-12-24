use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_harness_api::{ActionCode, ActionableError, BoxFuture, HarnessError, HarnessResult};
use lattice_rag::onnx::catalog::{all_recommended, recommended, recommended_spec};
use lattice_rag::onnx::{
    activate, cancelled_error, setup_model_observed, ModelFetcher, ModelKind, ModelSpec,
    NoopObserver, SetupObserver,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::actionable::{respond, respond_as, with_recommendations};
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
    client: lattice_egress::Client,
    max_bytes: u64,
}

impl HttpModelFetcher {
    pub fn new() -> HarnessResult<Self> {
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::ModelDownload,
        )
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| HarnessError::internal(format!("download client: {error}")))?;
        Ok(Self {
            client,
            max_bytes: MAX_MODEL_FILE_BYTES,
        })
    }

    async fn download(
        &self,
        url: &str,
        destination: &Path,
        progress: Option<(&str, &dyn SetupObserver)>,
    ) -> HarnessResult<u64> {
        let parsed = lattice_egress::Url::parse(url)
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
        let expected = response.content_length();
        let storage = |error: std::io::Error| HarnessError::Storage {
            detail: format!("{}: {error}", destination.display()),
        };
        let file = std::fs::File::create(destination).map_err(storage)?;
        let mut writer = std::io::BufWriter::new(file);
        let mut total = 0_u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| fetch_error(&error.into()))?
        {
            if let Some((_, observer)) = progress {
                if observer.cancelled() {
                    drop(writer);
                    let _ = std::fs::remove_file(destination);
                    return Err(cancelled_error());
                }
            }
            total = total.saturating_add(chunk.len() as u64);
            if total > self.max_bytes {
                return Err(HarnessError::BudgetExceeded {
                    budget: "model_download_bytes".into(),
                    limit: self.max_bytes,
                    requested: total,
                });
            }
            writer.write_all(&chunk).map_err(storage)?;
            if let Some((file, observer)) = progress {
                observer.bytes(file, total, expected);
            }
        }
        writer.flush().map_err(storage)?;
        Ok(total)
    }
}

pub fn download_allowed(url: &lattice_egress::Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => matches!(
            url.host_str(),
            Some("127.0.0.1") | Some("localhost") | Some("[::1]")
        ),
        _ => false,
    }
}

fn fetch_error(error: &lattice_egress::Error) -> HarnessError {
    let transient = error.is_timeout() || error.is_connect() || error.is_request();
    HarnessError::backend("model_download", error.to_string(), transient)
}

impl ModelFetcher for HttpModelFetcher {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(self.download(url, destination, None))
    }

    fn fetch_observed<'a>(
        &'a self,
        url: &'a str,
        destination: &'a Path,
        file: &'a str,
        observer: &'a dyn SetupObserver,
    ) -> BoxFuture<'a, HarnessResult<u64>> {
        Box::pin(self.download(url, destination, Some((file, observer))))
    }
}

pub async fn install(
    runtime: &HarnessRuntime,
    body: SetupBody,
    fetcher: &dyn ModelFetcher,
) -> HarnessResult<Value> {
    install_observed(runtime, body, fetcher, &NoopObserver).await
}

pub async fn install_observed(
    runtime: &HarnessRuntime,
    body: SetupBody,
    fetcher: &dyn ModelFetcher,
    observer: &dyn SetupObserver,
) -> HarnessResult<Value> {
    let models = runtime.retrieval_models();
    let root = models.models_root();
    let report = setup_model_observed(&body.spec, &root, fetcher, observer).await?;
    if body.activate {
        activate(&root, report.kind, &report.name)?;
    }
    match report.kind {
        ModelKind::Caption => {
            runtime.media().unload_captioner_if_idle();
        }
        ModelKind::ImageGen => {
            runtime.media().unload_generator_if_idle();
        }
        _ => models.invalidate(),
    }
    let loaded = models.current().await;
    Ok(json!({
        "ok": true,
        "model": report,
        "activated": body.activate,
        "retrieval_models": loaded.status_json(),
        "modalities": runtime.modalities().await,
    }))
}

pub fn parse_request(raw: &Value) -> Result<(SetupBody, bool), Box<ActionableError>> {
    let background = raw
        .get("background")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let activate = raw.get("activate").and_then(Value::as_bool).unwrap_or(true);
    if let Some(id) = raw.get("recommended").and_then(Value::as_str) {
        let spec = recommended_spec(id).ok_or_else(|| {
            ActionableError::new(ActionCode::InvalidRequest)
                .with_detail(format!("{id} is not a recommended model"))
        })?;
        return Ok((SetupBody { spec, activate }, background));
    }
    serde_json::from_value::<SetupBody>(raw.clone())
        .map(|body| (body, background))
        .map_err(|error| {
            Box::new(
                ActionableError::new(ActionCode::InvalidRequest).with_detail(error.to_string()),
            )
        })
}

fn admin_refusal(runtime: &HarnessRuntime, headers: &HeaderMap) -> Option<Response> {
    runtime.auth().require_admin(headers).err().map(|response| {
        let status = response.status();
        respond_as(
            status,
            "admin_required",
            ActionableError::new(ActionCode::AdminRequired),
        )
    })
}

pub async fn setup(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    if let Some(response) = admin_refusal(&runtime, &headers) {
        return response;
    }
    let (body, background) = match parse_request(&raw) {
        Ok(parsed) => parsed,
        Err(error) => return respond(*error),
    };
    let fetcher = match HttpModelFetcher::new() {
        Ok(fetcher) => fetcher,
        Err(error) => return respond(ActionableError::from_harness(&error)),
    };
    let (job, created) = runtime.setup_jobs().start_or_attach(
        &body.spec.name,
        body.spec.kind,
        body.spec.declared_bytes(),
    );
    if created {
        let worker = Arc::clone(&runtime);
        let tracked = Arc::clone(&job);
        lattice_base::resource::tasks::spawn(
            "harness.model_setup",
            lattice_base::resource::WorkClass::Foreground,
            async move {
                let outcome = install_observed(&worker, body, &fetcher, tracked.as_ref())
                    .await
                    .map_err(|error| with_recommendations(ActionableError::from_harness(&error)));
                tracked.finish(outcome);
            },
        );
    }
    if background {
        return (
            StatusCode::ACCEPTED,
            Json(json!({"job": job.snapshot(), "attached": !created})),
        )
            .into_response();
    }
    let finished = job.wait().await;
    match (finished.result, finished.error) {
        (Some(result), _) => Json(result).into_response(),
        (None, Some(error)) => respond(error),
        (None, None) => respond(ActionableError::new(ActionCode::Internal)),
    }
}

pub async fn progress(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    match query.get("name").map(|name| name.trim()) {
        Some(name) if !name.is_empty() => {
            let job = runtime.setup_jobs().get(name).map(|job| job.snapshot());
            Json(json!({"job": job})).into_response()
        }
        _ => Json(json!({"jobs": runtime.setup_jobs().snapshots()})).into_response(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CancelBody {
    pub name: String,
}

pub async fn cancel(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    if let Some(response) = admin_refusal(&runtime, &headers) {
        return response;
    }
    let body: CancelBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return respond(
                ActionableError::new(ActionCode::InvalidRequest).with_detail(error.to_string()),
            )
        }
    };
    match runtime.setup_jobs().get(body.name.trim()) {
        Some(job) => {
            let cancelled = job.cancel();
            Json(json!({"cancelled": cancelled, "job": job.snapshot()})).into_response()
        }
        None => Json(json!({"cancelled": false, "job": null})).into_response(),
    }
}

pub async fn recommended_models(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let models = match query.get("kind") {
        Some(raw) => match ModelKind::parse(raw) {
            Some(kind) => recommended(kind),
            None => {
                return respond(
                    ActionableError::new(ActionCode::InvalidRequest)
                        .with_detail(format!("unknown model kind {raw}")),
                )
            }
        },
        None => all_recommended(),
    };
    Json(json!({"models": models})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_a_recommended_model_or_carry_a_full_spec() {
        let (body, background) = parse_request(
            &json!({"recommended": "vit-gpt2-image-captioning-q8", "background": true}),
        )
        .expect("recommended");
        assert!(background && body.activate);
        assert_eq!(body.spec.kind, ModelKind::Caption);
        let unknown = parse_request(&json!({"recommended": "nope"})).expect_err("unknown");
        assert_eq!(unknown.code, ActionCode::InvalidRequest);
        let broken = parse_request(&json!({"name": "x"})).expect_err("broken");
        assert!(broken.detail.is_some());
        let (body, background) = parse_request(&json!({
            "recommended": "sd-turbo",
            "activate": false,
        }))
        .expect("generation");
        assert!(!background && !body.activate);
        assert_eq!(body.spec.kind, ModelKind::ImageGen);
    }
}
