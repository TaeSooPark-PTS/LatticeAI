pub mod agent_registry;
pub mod agents;
pub mod computer_use;
pub mod marketplace;
pub mod mcp;
pub mod plugins;
pub mod tools;

fn unsupported(feature: &str) -> axum::response::Response {
    use axum::response::IntoResponse;
    use lattice_harness_api::{actionable::ActionableError, HarnessError};
    let mut error = ActionableError::from_harness(&HarnessError::unsupported(feature));
    error.message = format!("{feature} is unsupported by this runtime.");
    error.remediation_steps = vec!["Use a runtime that supports this operation.".into()];
    error.action = lattice_harness_api::actionable::RemediationAction::ChangeRequest;
    error.retryable = false;
    (
        axum::http::StatusCode::NOT_IMPLEMENTED,
        axum::Json(serde_json::json!({
            "status":"error","code":"unsupported","error":error
        })),
    )
        .into_response()
}
