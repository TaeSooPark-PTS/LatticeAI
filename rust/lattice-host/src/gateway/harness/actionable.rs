use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_harness_api::{ActionCode, ActionableError, HarnessError};
use lattice_rag::onnx::catalog::recommended;
use lattice_rag::onnx::ModelKind;
use serde_json::{json, Value};

pub fn with_recommendations(mut error: ActionableError) -> ActionableError {
    if error.recommended_models.is_empty() {
        if let Some(kind) = error.action.installs().and_then(ModelKind::parse) {
            error.recommended_models = recommended(kind);
        }
    }
    error
}

pub fn body(legacy: &str, error: &ActionableError) -> Value {
    json!({
        "error": legacy,
        "detail": error.detail.clone().unwrap_or_else(|| error.message.clone()),
        "code": error.code,
        "message": error.message,
        "action": error.action,
        "remediation_steps": error.remediation_steps,
        "recommended_models": error.recommended_models,
        "retryable": error.retryable,
        "action_target": error.action_target,
    })
}

pub fn respond_as(status: StatusCode, legacy: &str, error: ActionableError) -> Response {
    let error = with_recommendations(error);
    (status, Json(body(legacy, &error))).into_response()
}

pub fn respond(error: ActionableError) -> Response {
    let status =
        StatusCode::from_u16(error.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let legacy = error.code.slug();
    respond_as(status, &legacy, error)
}

pub fn respond_harness(error: &HarnessError) -> Response {
    respond(ActionableError::from_harness(error))
}

pub fn unavailable(code: ActionCode, detail: Option<String>) -> Response {
    let mut error = ActionableError::new(code);
    if let Some(detail) = detail {
        error = error.with_detail(detail);
    }
    respond(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn json_of(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    #[tokio::test]
    async fn model_errors_carry_install_actions_and_recommendations() {
        let (status, value) = json_of(unavailable(ActionCode::CaptionModelUnavailable, None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(value["code"], "caption_model_unavailable");
        assert_eq!(value["error"], "caption_model_unavailable");
        assert_eq!(value["action"], "install_caption_model");
        assert_eq!(value["recommended_models"][0]["kind"], "caption");
        assert!(value["recommended_models"][0]["size_hint"].is_string());
        assert_eq!(value["retryable"], true);
        let (status, value) = json_of(unavailable(
            ActionCode::ImageGenModelUnavailable,
            Some("none installed".into()),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(value["action"], "install_image_gen_model");
        assert_eq!(value["recommended_models"][0]["kind"], "image_gen");
        assert_eq!(value["detail"], "none installed");
    }

    #[tokio::test]
    async fn non_model_errors_point_at_their_fix_without_models() {
        let (status, value) = json_of(respond_harness(&HarnessError::denied("tcc", "no"))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(value["action"], "open_permission_settings");
        assert!(value["action_target"].as_str().is_some());
        assert_eq!(value["recommended_models"], json!([]));
        let (status, value) = json_of(respond_as(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            ActionableError::new(ActionCode::InvalidRequest),
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(value["error"], "invalid_request");
        assert_eq!(value["retryable"], false);
    }
}
