use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_backends::engine_adapters::LlamaCppEngine;
use lattice_backends::runtime::ModelRuntime;
use lattice_base::resource::engines::EngineController;
use lattice_harness_api::engine::{
    Engine, EngineCommand, EngineHosting, EngineId, EngineState, EngineStatus,
};
use lattice_harness_api::{ActionCode, ActionableError, BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use super::actionable::respond_as;
use super::media_runtime::MediaRuntime;
use super::retrieval_models::RetrievalModels;
use super::run::refuse;
use super::HarnessRuntime;
use crate::supervisor::Supervisor;
use crate::worker_gateway::runtime_api::NativeRuntime;

const RETRIEVAL_EMBED_ESTIMATE_BYTES: u64 = 380 * 1024 * 1024;
const RETRIEVAL_VISION_ESTIMATE_BYTES: u64 = 520 * 1024 * 1024;
const RETRIEVAL_RERANK_ESTIMATE_BYTES: u64 = 320 * 1024 * 1024;
const MEDIA_MODEL_ESTIMATE_BYTES: u64 = 640 * 1024 * 1024;

pub struct MlxEngine {
    supervisor: Option<Supervisor>,
    models: Arc<ModelRuntime>,
}

impl MlxEngine {
    pub fn new(supervisor: Option<Supervisor>, models: Arc<ModelRuntime>) -> Self {
        Self { supervisor, models }
    }

    async fn snapshot(&self) -> EngineStatus {
        let base = EngineStatus::new(
            EngineId::Mlx,
            EngineHosting::ExternalProcess,
            EngineState::Unloaded,
        );
        if !self.models.host().apple_silicon() {
            return EngineStatus {
                state: EngineState::Unavailable,
                controllable: false,
                ..base
            }
            .with_detail("MLX requires Apple Silicon macOS");
        }
        let Some(supervisor) = &self.supervisor else {
            return EngineStatus {
                state: EngineState::Unloaded,
                controllable: false,
                ..base
            }
            .with_detail("MLX supervisor is not attached");
        };
        let worker = supervisor.status();
        let active_model = self
            .models
            .registry()
            .loaded_ids()
            .into_iter()
            .find(|id| !id.contains(':'));
        if worker.healthy {
            let mut status = EngineStatus {
                state: EngineState::Loaded,
                ..base
            }
            .with_pid(worker.pid)
            .with_model(active_model);
            let sysinfo = self.models.sysinfo().await;
            if sysinfo.get("mlx_available").and_then(Value::as_bool) == Some(true) {
                if let Some(gb) = sysinfo.get("gpu_mem_gb").and_then(Value::as_f64) {
                    let bytes = (gb.max(0.0) * 1024.0 * 1024.0 * 1024.0) as u64;
                    status = status.with_memory(bytes, false);
                }
            }
            return status;
        }
        if worker.running {
            return EngineStatus {
                state: EngineState::Starting,
                ..base
            }
            .with_pid(worker.pid);
        }
        if let Some(error) = worker.last_error {
            return EngineStatus {
                state: EngineState::Failed,
                ..base
            }
            .with_detail(error);
        }
        base
    }
}

impl Engine for MlxEngine {
    fn id(&self) -> EngineId {
        EngineId::Mlx
    }

    fn hosting(&self) -> EngineHosting {
        EngineHosting::ExternalProcess
    }

    fn status(&self) -> BoxFuture<'_, EngineStatus> {
        Box::pin(self.snapshot())
    }

    fn on(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            if !self.models.host().apple_silicon() {
                return Err(HarnessError::unsupported(
                    "MLX requires Apple Silicon macOS",
                ));
            }
            let Some(supervisor) = &self.supervisor else {
                return Err(HarnessError::unsupported("MLX supervisor is not attached"));
            };
            supervisor
                .start()
                .await
                .map_err(|error| HarnessError::backend("mlx", error.to_string(), true))?;
            Ok(self.snapshot().await)
        })
    }

    fn off(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            self.models.forget_mlx_models().await;
            if let Some(supervisor) = &self.supervisor {
                supervisor.stop().await;
            }
            Ok(self.snapshot().await)
        })
    }
}

pub struct OrtEngine {
    retrieval: Arc<RetrievalModels>,
    media: Arc<MediaRuntime>,
}

impl OrtEngine {
    pub fn new(retrieval: Arc<RetrievalModels>, media: Arc<MediaRuntime>) -> Self {
        Self { retrieval, media }
    }

    fn snapshot(&self) -> EngineStatus {
        let base = EngineStatus::new(
            EngineId::Ort,
            EngineHosting::Embedded,
            EngineState::Unloaded,
        );
        let enabled = self.retrieval.is_enabled() || self.media.is_enabled();
        let mut bytes = 0u64;
        let mut model_id = None;
        if let Some(loaded) = self.retrieval.resident() {
            if let Some(embedder) = &loaded.embedder {
                bytes = bytes.saturating_add(RETRIEVAL_EMBED_ESTIMATE_BYTES);
                model_id = Some(embedder.index_model_id());
            }
            if let Some(vision) = &loaded.vision_encoder {
                bytes = bytes.saturating_add(RETRIEVAL_VISION_ESTIMATE_BYTES);
                if model_id.is_none() {
                    model_id = Some(vision.model_id());
                }
            }
            if loaded.reranker.is_some() {
                bytes = bytes.saturating_add(RETRIEVAL_RERANK_ESTIMATE_BYTES);
                if model_id.is_none() {
                    model_id = loaded.rerank.model.clone();
                }
            }
        }
        let media_models = self.media.resident_models();
        if !media_models.is_empty() {
            bytes = bytes.saturating_add(
                MEDIA_MODEL_ESTIMATE_BYTES.saturating_mul(media_models.len() as u64),
            );
            if model_id.is_none() {
                model_id = media_models.first().map(|id| id.0.clone());
            }
        }
        if enabled {
            let mut status = EngineStatus {
                state: EngineState::Loaded,
                ..base
            }
            .with_model(model_id);
            if bytes > 0 {
                status = status.with_memory(bytes, true);
            }
            status
        } else {
            base
        }
    }
}

impl Engine for OrtEngine {
    fn id(&self) -> EngineId {
        EngineId::Ort
    }

    fn hosting(&self) -> EngineHosting {
        EngineHosting::Embedded
    }

    fn status(&self) -> BoxFuture<'_, EngineStatus> {
        Box::pin(async move { self.snapshot() })
    }

    fn on(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            self.retrieval.set_enabled(true);
            self.media.set_enabled(true);
            let _ = self.retrieval.current().await;
            Ok(self.snapshot())
        })
    }

    fn off(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            self.retrieval.set_enabled(false);
            self.media.set_enabled(false);
            Ok(self.snapshot())
        })
    }
}

pub fn build_controller(
    supervisor: Option<Supervisor>,
    native: &NativeRuntime,
    retrieval: Arc<RetrievalModels>,
    media: Arc<MediaRuntime>,
) -> EngineController {
    EngineController::builder()
        .register(Arc::new(MlxEngine::new(
            supervisor,
            Arc::clone(&native.models),
        )))
        .register(Arc::new(LlamaCppEngine::new(Arc::clone(&native.models))))
        .register(Arc::new(OrtEngine::new(retrieval, media)))
        .register(native.whisper.engine())
        .register(native.pdfium.engine())
        .build()
}

pub async fn list_engines(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    Json(runtime.engines().report().await).into_response()
}

pub async fn turn_on(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    AxumPath(engine): AxumPath<String>,
) -> Response {
    dispatch(runtime, headers, &engine, EngineCommand::On).await
}

pub async fn turn_off(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    AxumPath(engine): AxumPath<String>,
) -> Response {
    dispatch(runtime, headers, &engine, EngineCommand::Off).await
}

pub async fn command_engine(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    AxumPath(engine): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let command = body
        .get("command")
        .and_then(Value::as_str)
        .and_then(EngineCommand::parse)
        .or_else(|| {
            body.get("enabled").and_then(Value::as_bool).map(|flag| {
                if flag {
                    EngineCommand::On
                } else {
                    EngineCommand::Off
                }
            })
        });
    let Some(command) = command else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid_engine_command",
            "expected command ('on' | 'off') or enabled (boolean)",
        );
    };
    dispatch(runtime, headers, &engine, command).await
}

async fn dispatch(
    runtime: Arc<HarnessRuntime>,
    headers: HeaderMap,
    raw_engine: &str,
    command: EngineCommand,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let Some(id) = EngineId::parse(raw_engine) else {
        return refuse(
            StatusCode::NOT_FOUND,
            "unknown_engine",
            format!("unknown engine '{raw_engine}'"),
        );
    };
    match runtime.engines().command(id, command).await {
        Ok(status) => Json(json!({
            "status": "ok",
            "engine": status,
            "report": runtime.engines().report().await,
        }))
        .into_response(),
        Err(error) => engine_failure(&error),
    }
}

pub fn engine_failure(error: &HarnessError) -> Response {
    let code = match error {
        HarnessError::NotFound { .. } => StatusCode::NOT_FOUND,
        HarnessError::Unsupported { .. }
        | HarnessError::InvalidInput { .. }
        | HarnessError::Cancelled { .. } => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let actionable = match error {
        HarnessError::Cancelled { .. } => ActionableError::new(ActionCode::Internal),
        other => ActionableError::from_harness(other),
    }
    .with_detail(error.to_string());
    respond_as(code, "engine_command_failed", actionable)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn body(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    #[tokio::test]
    async fn engine_failures_are_actionable_and_keep_the_legacy_error() {
        let (status, value) = body(engine_failure(&HarnessError::Cancelled {
            reason: "engine was turned off while it was loading".into(),
        }))
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(value["error"], "engine_command_failed");
        assert_eq!(value["code"], "internal");
        assert_eq!(value["action"], "retry");
        assert_eq!(value["retryable"], true);
        assert!(value["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("turned off while it was loading"));
        let (status, value) = body(engine_failure(&HarnessError::not_found("model missing"))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(value["code"], "internal");
        let (status, value) = body(engine_failure(&HarnessError::Backend {
            backend: "mlx".into(),
            detail: "worker down".into(),
            transient: true,
        }))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(value["code"], "backend_offline");
        assert_eq!(value["action"], "reconnect_backend");
    }
}
