use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_harness_api::code::SandboxProfile;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::sandbox::SandboxReport;
use lattice_harness_api::security::ProcessRole;
use lattice_ipc::{migrate_plaintext_secrets, restore_plaintext_secrets, KeychainSecretStore};
use serde_json::{json, Value};

use super::models::configured_lanes;
use super::run::refuse;
use super::HarnessRuntime;

pub fn kill_switch_json(runtime: &HarnessRuntime) -> Value {
    let switch = runtime.kill_switch();
    json!({
        "engaged": switch.engaged(),
        "reason": switch.reason(),
        "engagements": switch.engagements(),
        "abort_epoch": switch.engagements(),
    })
}

pub fn sandbox_report(workspace_root: &str) -> SandboxReport {
    let profile = SandboxProfile::workspace_default(workspace_root);
    SandboxReport::from_isolation(lattice_sandbox::platform_isolation(&profile))
}

pub async fn status(State(runtime): State<Arc<HarnessRuntime>>, headers: HeaderMap) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let roles: Vec<Value> = runtime
        .role_states()
        .await
        .into_iter()
        .map(|state| {
            json!({
                "role": state.role.slug(),
                "socket": state.socket.to_string_lossy(),
                "running": state.running,
                "error": state.error,
            })
        })
        .collect();
    let lanes: Vec<Value> = configured_lanes(runtime.data_dir(), &|name| std::env::var(name).ok())
        .into_iter()
        .map(|lane| {
            json!({
                "label": lane.label,
                "model": lane.model,
                "locality": lane.locality(),
                "location": lane.location,
                "keyed": lane.key.is_some(),
            })
        })
        .collect();
    let retrieval = runtime.retrieval_models().observed();
    let sandbox = sandbox_report(&runtime.settings().workspace_root.to_string_lossy());
    let memory = runtime.memory_monitor().latest();
    let pressure_notice = runtime.ledger().pressure_notice();
    let cpu_plan = runtime.cpu_governor().plan();
    Json(json!({
        "enabled": true,
        "retrieval_models": retrieval.status_json(),
        "kill_switch": kill_switch_json(&runtime),
        "tcc": lattice_computer::tcc_report(),
        "desktop_advice": lattice_computer::desktop_advice(),
        "roles": roles,
        "model_lanes": lanes,
        "keychain_available": KeychainSecretStore::available(),
        "workspace_root": runtime.settings().workspace_root.to_string_lossy(),
        "sandbox": sandbox,
        "memory": memory,
        "pressure_notice": pressure_notice,
        "cpu_plan": cpu_plan,
    }))
    .into_response()
}

pub async fn kill(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(response) = runtime.auth().require_user(&headers) {
        return response;
    }
    let Some(engage) = body.get("engage").and_then(Value::as_bool) else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "engage must be a boolean",
        );
    };
    let switch = runtime.kill_switch();
    if engage {
        let reason = body
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .unwrap_or("engaged from the harness panel");
        switch.engage(reason);
    } else {
        switch.reset();
    }
    Json(json!({"kill_switch": kill_switch_json(&runtime)})).into_response()
}

/// Copies the moved keys into the stored accounts, which would otherwise still hold the old ones.
fn keys_moved(runtime: &HarnessRuntime, headers: &HeaderMap, report: Value) -> Response {
    let accounts = runtime.auth().users();
    let saved = accounts
        .load_for_update()
        .and_then(|users| accounts.save(&users));
    match saved {
        Ok(()) => Json(json!({"ok": true, "report": report})).into_response(),
        Err(error) => lattice_auth::messages::save_failed(&error, headers),
    }
}

pub async fn migrate_secrets(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_admin(&headers) {
        return response;
    }
    let secrets = runtime.secrets();
    match migrate_plaintext_secrets(
        runtime.data_dir(),
        secrets.as_ref(),
        ProcessRole::ModelBackend,
    )
    .await
    {
        Ok(report) => keys_moved(&runtime, &headers, json!(report)),
        Err(error) => refuse(StatusCode::CONFLICT, "migration_failed", error.to_string()),
    }
}

pub async fn restore_secrets(
    State(runtime): State<Arc<HarnessRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = runtime.auth().require_admin(&headers) {
        return response;
    }
    let secrets = runtime.secrets();
    match restore_plaintext_secrets(
        runtime.data_dir(),
        secrets.as_ref(),
        ProcessRole::ModelBackend,
    )
    .await
    {
        Ok(report) => keys_moved(&runtime, &headers, json!(report)),
        Err(error) => refuse(StatusCode::CONFLICT, "restore_failed", error.to_string()),
    }
}
