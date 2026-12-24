use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::eval::{TrajectoryEvent, TrajectoryRecord, TrajectorySink};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::modality::{
    CaptionRequest, ImageGenerationRequest, Modality, ModalityStatus,
};
use lattice_harness_api::security::{ActionKind, ActionRequest, AutonomyMode, ProcessRole};
use lattice_harness_api::tool::Verdict;
use lattice_harness_api::{ActionCode, ActionableError, HarnessError};
use lattice_rag::onnx::catalog::recommended;
use lattice_rag::onnx::image::dimensions;
use lattice_rag::onnx::{ModelKind, MAX_IMAGE_BYTES};
use serde::Deserialize;
use serde_json::{json, Value};

use super::actionable::{respond, respond_harness};
use super::images::decode_image;
use super::media_runtime::{verify_caption, verify_image};
use super::HarnessRuntime;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CaptionBody {
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GenerateBody {
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub negative_prompt: Option<String>,
    #[serde(default)]
    pub size: Option<u32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub steps: Option<u32>,
}

fn invalid(detail: impl Into<String>) -> Response {
    respond(ActionableError::new(ActionCode::InvalidRequest).with_detail(detail))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn record(runtime: &HarnessRuntime, event: TrajectoryEvent) {
    if let Some(sink) = runtime.trajectories() {
        let at_ms = now_ms();
        sink.record(TrajectoryRecord {
            run_id: RunId::new(format!("media-{at_ms}")),
            sequence: 0,
            at_ms,
            event,
        });
    }
}

fn policy_gate(
    runtime: &HarnessRuntime,
    modality: Modality,
    model: &str,
) -> Result<(), Box<Response>> {
    if runtime.kill_switch().engaged() {
        return Err(Box::new(respond(
            ActionableError::new(ActionCode::KillSwitchEngaged)
                .with_detail(runtime.kill_switch().reason().unwrap_or_default()),
        )));
    }
    let decision = runtime.media_policy().evaluate(&ActionRequest::new(
        ProcessRole::Orchestrator,
        AutonomyMode::Strict,
        ActionKind::LocalInference {
            model: model.to_string(),
            modality,
        },
    ));
    record(
        runtime,
        TrajectoryEvent::PolicyDecision {
            action: "local_inference".into(),
            decision: decision.label().into(),
            rule: modality.slug().into(),
        },
    );
    if decision.is_allowed() {
        Ok(())
    } else {
        Err(Box::new(respond(
            ActionableError::new(ActionCode::PolicyDenied).with_detail(format!("{decision:?}")),
        )))
    }
}

fn read_image_ref(runtime: &HarnessRuntime, raw: &str) -> Result<Vec<u8>, Box<Response>> {
    let candidate = PathBuf::from(raw.trim());
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        runtime.settings().workspace_root.join(candidate)
    };
    let resolved = joined
        .canonicalize()
        .map_err(|_| Box::new(invalid(format!("{raw} is not a readable image"))))?;
    let decision = runtime.policy().evaluate(&ActionRequest::new(
        ProcessRole::Orchestrator,
        AutonomyMode::Strict,
        ActionKind::FileRead {
            path: resolved.to_string_lossy().into_owned(),
        },
    ));
    if !decision.is_allowed() {
        return Err(Box::new(respond(
            ActionableError::new(ActionCode::SandboxDenied).with_detail(format!(
                "{} is outside the folders Lattice AI may read",
                resolved.display()
            )),
        )));
    }
    let size = std::fs::metadata(&resolved)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if size == 0 || size > MAX_IMAGE_BYTES as u64 {
        return Err(Box::new(invalid(format!(
            "image must be 1..={MAX_IMAGE_BYTES} bytes"
        ))));
    }
    std::fs::read(&resolved).map_err(|error| {
        Box::new(respond_harness(&HarnessError::Storage {
            detail: error.to_string(),
        }))
    })
}

fn status_body(status: ModalityStatus, kind: ModelKind) -> Value {
    let available = status.available();
    let mut body = serde_json::to_value(&status).unwrap_or_else(|_| json!({}));
    if let Some(map) = body.as_object_mut() {
        map.insert("available".into(), json!(available));
        map.insert("recommended_models".into(), json!(recommended(kind)));
    }
    body
}

pub async fn caption_status(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    Json(status_body(
        runtime.media().status(Modality::ImageCaption),
        ModelKind::Caption,
    ))
    .into_response()
}

pub async fn generate_status(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    Json(status_body(
        runtime.media().status(Modality::ImageGeneration),
        ModelKind::ImageGen,
    ))
    .into_response()
}

pub async fn modalities(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    Json(json!({
        "modalities": runtime.modalities().await,
        "search_independent": true,
    }))
    .into_response()
}

fn installed_model(status: &ModalityStatus, code: ActionCode) -> Result<String, Box<Response>> {
    status.model_id.clone().ok_or_else(|| {
        Box::new(respond(
            ActionableError::new(code).with_detail(status.detail.clone().unwrap_or_default()),
        ))
    })
}

pub async fn caption(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let body: CaptionBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => return invalid(error.to_string()),
    };
    let image = match (
        body.image.filter(|value| !value.trim().is_empty()),
        body.path,
    ) {
        (Some(data), None) => match decode_image(&data) {
            Ok(bytes) => bytes,
            Err(error) => return respond_harness(&error),
        },
        (None, Some(path)) if !path.trim().is_empty() => match read_image_ref(&runtime, &path) {
            Ok(bytes) => bytes,
            Err(response) => return *response,
        },
        _ => return invalid("send exactly one of image (base64) or path"),
    };
    if let Err(error) = dimensions(&image) {
        return respond_harness(&error);
    }
    let media = runtime.media();
    let status = media.status(Modality::ImageCaption);
    let model = match installed_model(&status, ActionCode::CaptionModelUnavailable) {
        Ok(model) => model,
        Err(response) => return *response,
    };
    if let Err(response) = policy_gate(&runtime, Modality::ImageCaption, &model) {
        return *response;
    }
    let lease = match media.acquire_captioner().await {
        Ok(lease) => lease,
        Err(error) => return respond(*error),
    };
    let started = Instant::now();
    let captioner = Arc::clone(&lease.value);
    let outcome = captioner
        .caption(CaptionRequest {
            image,
            max_tokens: body.max_tokens,
        })
        .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    media.release_captioner(lease).await;
    let caption = match outcome {
        Ok(caption) => caption,
        Err(error) => return respond_harness(&error),
    };
    let reasons = verify_caption(&caption.text);
    record(
        &runtime,
        TrajectoryEvent::ModalityCall {
            modality: Modality::ImageCaption,
            model: caption.model_id.clone(),
            provider: caption.provider.clone(),
            latency_ms,
            verdict: if reasons.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
            reasons: reasons.clone(),
        },
    );
    if !reasons.is_empty() {
        return respond(
            ActionableError::new(ActionCode::OutputUnverified).with_detail(reasons.join("; ")),
        );
    }
    Json(json!({
        "caption": caption.text,
        "model_id": caption.model_id,
        "provider": caption.provider,
        "tokens": caption.tokens,
        "latency_ms": latency_ms,
        "verdict": "pass",
    }))
    .into_response()
}

pub async fn generate(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let body: GenerateBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => return invalid(error.to_string()),
    };
    if body.prompt.trim().is_empty() {
        return invalid("prompt is required");
    }
    let media = runtime.media();
    let status = media.status(Modality::ImageGeneration);
    if status.state == lattice_harness_api::modality::ModalityState::Disabled {
        return respond(
            ActionableError::new(ActionCode::PolicyDenied)
                .with_detail(status.detail.unwrap_or_default()),
        );
    }
    let model = match installed_model(&status, ActionCode::ImageGenModelUnavailable) {
        Ok(model) => model,
        Err(response) => return *response,
    };
    if let Err(response) = policy_gate(&runtime, Modality::ImageGeneration, &model) {
        return *response;
    }
    let lease = match media.acquire_generator().await {
        Ok(lease) => lease,
        Err(error) => return respond(*error),
    };
    let started = Instant::now();
    let generator = Arc::clone(&lease.value);
    let outcome = generator
        .generate(ImageGenerationRequest {
            prompt: body.prompt,
            negative_prompt: body.negative_prompt,
            width: body.width.or(body.size),
            height: body.height.or(body.size),
            seed: body.seed,
            steps: body.steps,
        })
        .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    media.release_generator(lease).await;
    media.relieve_pressure();
    let image = match outcome {
        Ok(image) => image,
        Err(error) => return respond_harness(&error),
    };
    let reasons = verify_image(&image.png, image.width, image.height);
    record(
        &runtime,
        TrajectoryEvent::ModalityCall {
            modality: Modality::ImageGeneration,
            model: image.model_id.clone(),
            provider: image.provider.clone(),
            latency_ms,
            verdict: if reasons.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
            reasons: reasons.clone(),
        },
    );
    if !reasons.is_empty() {
        return respond(
            ActionableError::new(ActionCode::OutputUnverified).with_detail(reasons.join("; ")),
        );
    }
    Json(json!({
        "image": format!("data:image/png;base64,{}", STANDARD.encode(&image.png)),
        "model_id": image.model_id,
        "provider": image.provider,
        "seed": image.seed,
        "steps": image.steps,
        "width": image.width,
        "height": image.height,
        "latency_ms": latency_ms,
        "verdict": "pass",
    }))
    .into_response()
}
