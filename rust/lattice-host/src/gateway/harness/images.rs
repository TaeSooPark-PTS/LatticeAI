use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_harness_api::{ActionCode, ActionableError, HarnessError};
use lattice_rag::image_index::{ImageEntry, ImageIndex, MAX_TOP_K};
use lattice_rag::onnx::image::dimensions;
use lattice_rag::onnx::{sha256_hex, MAX_IMAGE_BYTES};
use lattice_rag::VisionEncoder;
use serde::Deserialize;
use serde_json::{json, Value};

use super::actionable::{respond_as, with_recommendations};
use super::retrieval_models::LoadedModels;
use super::run::refuse;
use super::HarnessRuntime;
use crate::supervisor::proxy::actionable_body;

pub const MAX_IMAGES_PER_REQUEST: usize = 16;
pub const MAX_REQUEST_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_TOP_K: usize = 10;
pub const MAX_QUERY_CHARS: usize = 2_000;

#[derive(Debug, Clone, Deserialize)]
pub struct ImageUpload {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub source: String,
    pub data: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IndexBody {
    pub images: Vec<ImageUpload>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchBody {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub top_k: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoveBody {
    pub id: String,
}

fn harness_error(error: &HarnessError) -> Response {
    let (status, code, action) = match error {
        HarnessError::InvalidInput { .. } => (
            StatusCode::BAD_REQUEST,
            "invalid_request",
            ActionCode::InvalidRequest,
        ),
        HarnessError::Unsupported { .. } => (
            StatusCode::SERVICE_UNAVAILABLE,
            "vision_model_unavailable",
            ActionCode::VisionModelUnavailable,
        ),
        HarnessError::Storage { .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "image_index_failed",
            ActionCode::StorageFailed,
        ),
        _ => (
            StatusCode::BAD_GATEWAY,
            "vision_inference_failed",
            ActionCode::InferenceFailed,
        ),
    };
    respond_as(
        status,
        code,
        ActionableError::new(action).with_detail(error.to_string()),
    )
}

fn unavailable(loaded: &LoadedModels) -> Response {
    let error = with_recommendations(
        ActionableError::new(ActionCode::VisionModelUnavailable).with_detail(
            loaded.vision.detail.clone().unwrap_or_else(|| {
                "no native vision model is installed; install one with POST /harness/models/setup"
                    .into()
            }),
        ),
    );
    let mut body = actionable_body(&error.code.slug(), &error);
    if let Some(map) = body.as_object_mut() {
        map.insert("vision".into(), json!(loaded.vision));
    }
    (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
}

fn index_or_refuse(runtime: &HarnessRuntime) -> Result<Arc<ImageIndex>, Box<Response>> {
    runtime.image_index().map_err(|detail| {
        Box::new(refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "image_index_failed",
            detail,
        ))
    })
}

pub fn decode_image(raw: &str) -> Result<Vec<u8>, HarnessError> {
    let trimmed = raw.trim();
    let payload = match trimmed.split_once(";base64,") {
        Some((prefix, data)) if prefix.starts_with("data:") => data,
        _ => trimmed,
    };
    if payload.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 + 4 {
        return Err(HarnessError::invalid(format!(
            "image exceeds {MAX_IMAGE_BYTES} bytes"
        )));
    }
    STANDARD
        .decode(payload)
        .map_err(|error| HarnessError::invalid(format!("image is not valid base64: {error}")))
}

async fn vision(runtime: &HarnessRuntime) -> Result<Arc<dyn VisionEncoder>, Box<Response>> {
    let loaded = runtime.retrieval_models().demand(false, false, true).await;
    loaded
        .vision_encoder
        .clone()
        .ok_or_else(|| Box::new(unavailable(&loaded)))
}

pub async fn status(State(runtime): State<Arc<HarnessRuntime>>, headers: HeaderMap) -> Response {
    let identity = match runtime.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let loaded = runtime.retrieval_models().loaded();
    let index = match index_or_refuse(&runtime) {
        Ok(index) => index,
        Err(response) => return *response,
    };
    let model_id = loaded
        .vision_encoder
        .as_ref()
        .map(|encoder| encoder.model_id());
    let (indexed, stale) = match &model_id {
        Some(model_id) => (
            index.count(&identity.email, model_id).unwrap_or(0),
            index.stale(&identity.email, model_id).unwrap_or(0),
        ),
        None => (0, 0),
    };
    Json(json!({
        "available": model_id.is_some(),
        "vision": loaded.vision,
        "model_id": model_id,
        "dimensions": loaded.vision_encoder.as_ref().map(|encoder| encoder.dimensions()),
        "indexed": indexed,
        "stale": stale,
        "max_images_per_request": MAX_IMAGES_PER_REQUEST,
        "max_image_bytes": MAX_IMAGE_BYTES,
    }))
    .into_response()
}

pub async fn index(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    let identity = match runtime.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let body: IndexBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                error.to_string(),
            )
        }
    };
    if body.images.is_empty() || body.images.len() > MAX_IMAGES_PER_REQUEST {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            format!("send 1..={MAX_IMAGES_PER_REQUEST} images per request"),
        );
    }
    let encoder = match vision(&runtime).await {
        Ok(encoder) => encoder,
        Err(response) => return *response,
    };
    let index = match index_or_refuse(&runtime) {
        Ok(index) => index,
        Err(response) => return *response,
    };
    let mut entries = Vec::with_capacity(body.images.len());
    let mut blobs = Vec::with_capacity(body.images.len());
    for upload in body.images {
        let bytes = match decode_image(&upload.data) {
            Ok(bytes) => bytes,
            Err(error) => return harness_error(&error),
        };
        let size = match dimensions(&bytes) {
            Ok(size) => size,
            Err(error) => return harness_error(&error),
        };
        let sha256 = sha256_hex(&bytes);
        let id = upload
            .id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| sha256.clone());
        entries.push(ImageEntry {
            owner: identity.email.clone(),
            id,
            source: upload.source.trim().to_string(),
            sha256,
            width: size.width,
            height: size.height,
        });
        blobs.push(bytes);
    }
    let vectors = match encoder.embed_images(blobs).await {
        Ok(vectors) => vectors,
        Err(error) => return harness_error(&error),
    };
    let model_id = encoder.model_id();
    for (entry, vector) in entries.iter().zip(&vectors) {
        if let Err(error) = index.upsert(entry, &model_id, vector) {
            return harness_error(&error);
        }
    }
    Json(json!({
        "ok": true,
        "model_id": model_id,
        "indexed": entries,
        "total": index.count(&identity.email, &model_id).unwrap_or(0),
    }))
    .into_response()
}

pub async fn search(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    let identity = match runtime.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let body: SearchBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                error.to_string(),
            )
        }
    };
    let query = body
        .query
        .map(|query| query.trim().to_string())
        .filter(|query| !query.is_empty());
    let image = body.image.filter(|image| !image.trim().is_empty());
    let mode = match (&query, &image) {
        (Some(query), None) if query.chars().count() <= MAX_QUERY_CHARS => "text",
        (Some(_), None) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("query must be at most {MAX_QUERY_CHARS} characters"),
            )
        }
        (None, Some(_)) => "image",
        _ => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "send exactly one of query or image",
            )
        }
    };
    let top_k = body.top_k.unwrap_or(DEFAULT_TOP_K).clamp(1, MAX_TOP_K);
    let encoder = match vision(&runtime).await {
        Ok(encoder) => encoder,
        Err(response) => return *response,
    };
    let index = match index_or_refuse(&runtime) {
        Ok(index) => index,
        Err(response) => return *response,
    };
    let embedded = match (query, image) {
        (Some(query), _) => encoder.embed_texts(vec![query]).await,
        (None, Some(image)) => match decode_image(&image) {
            Ok(bytes) => encoder.embed_images(vec![bytes]).await,
            Err(error) => Err(error),
        },
        (None, None) => Ok(Vec::new()),
    };
    let vector = match embedded.map(|mut rows| rows.pop()) {
        Ok(Some(vector)) => vector,
        Ok(None) => {
            return refuse(
                StatusCode::BAD_GATEWAY,
                "vision_inference_failed",
                "the vision model returned no vector",
            )
        }
        Err(error) => return harness_error(&error),
    };
    let model_id = encoder.model_id();
    match index.search(&identity.email, &model_id, &vector, top_k) {
        Ok(hits) => Json(json!({
            "mode": mode,
            "model_id": model_id,
            "hits": hits,
            "stale": index.stale(&identity.email, &model_id).unwrap_or(0),
        }))
        .into_response(),
        Err(error) => harness_error(&error),
    }
}

pub async fn remove(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    let identity = match runtime.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let body: RemoveBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                error.to_string(),
            )
        }
    };
    let index = match index_or_refuse(&runtime) {
        Ok(index) => index,
        Err(response) => return *response,
    };
    match index.remove(&identity.email, body.id.trim()) {
        Ok(removed) => Json(json!({"ok": true, "removed": removed})).into_response(),
        Err(error) => harness_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_payloads_accept_data_urls_and_refuse_garbage() {
        let encoded = STANDARD.encode([1_u8, 2, 3]);
        assert_eq!(decode_image(&encoded).expect("plain"), vec![1, 2, 3]);
        let url = format!("data:image/png;base64,{encoded}");
        assert_eq!(decode_image(&url).expect("data url"), vec![1, 2, 3]);
        assert!(decode_image("%%%").is_err());
        let huge = "A".repeat(MAX_IMAGE_BYTES / 3 * 4 + 64);
        assert!(decode_image(&huge).is_err());
    }

    #[test]
    fn errors_map_to_stable_codes() {
        let unsupported = harness_error(&HarnessError::unsupported("none"));
        assert_eq!(unsupported.status(), StatusCode::SERVICE_UNAVAILABLE);
        let invalid = harness_error(&HarnessError::invalid("bad"));
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let storage = harness_error(&HarnessError::Storage {
            detail: "disk".into(),
        });
        assert_eq!(storage.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let backend = harness_error(&HarnessError::backend("onnx", "boom", false));
        assert_eq!(backend.status(), StatusCode::BAD_GATEWAY);
    }
}
