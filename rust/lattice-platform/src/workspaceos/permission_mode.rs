use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use lattice_auth::messages::detail_error;
use lattice_auth::response::json_response;
use lattice_auth::{AuthState, Identity};
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use serde::Deserialize;
use serde_json::{json, Value};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/permission-mode"),
    ("POST", "/api/permission-mode"),
    ("GET", "/api/permission-mode/catalog"),
];

const BYPASS_ACK: &str = "bypass mode requires acknowledge_risk=true \
(YOLO inside the agent workspace; circuit breakers still apply)";

#[derive(Clone)]
pub struct PermissionModeState {
    auth: Arc<AuthState>,
    store: Arc<ModeStore>,
}

impl PermissionModeState {
    pub fn new(auth: Arc<AuthState>, data_dir: impl AsRef<Path>) -> Self {
        Self::with_default(auth, data_dir, "strict")
    }

    pub fn with_default(
        auth: Arc<AuthState>,
        data_dir: impl AsRef<Path>,
        default_mode: &str,
    ) -> Self {
        let path = data_dir.as_ref().join(state_files::PERMISSION_MODE);
        Self {
            auth,
            store: Arc::new(ModeStore::open(path, default_mode)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.store.path
    }
}

pub fn router(state: PermissionModeState) -> Router {
    Router::new()
        .route("/api/permission-mode", get(get_mode).post(set_mode))
        .route("/api/permission-mode/catalog", get(get_catalog))
        .with_state(state)
}

pub fn normalize_mode(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "strict" | "default" | "manual" => "strict",
        "trusted" | "acceptedits" | "accept_edits" | "workspace" => "trusted",
        "bypass"
        | "bypasspermissions"
        | "bypass_permissions"
        | "yolo"
        | "dangerously-skip-permissions" => "bypass",
        _ => "strict",
    }
}

fn catalog_entries() -> Vec<OrderedMap> {
    vec![
        catalog_row(
            "strict",
            "Strict",
            "엄격",
            "Reads auto; writes and exec need approval or review proposals.",
            "읽기는 자동, 쓰기·실행은 승인 또는 변경 제안.",
            "low",
            false,
            None,
            None,
        ),
        catalog_row(
            "trusted",
            "Trusted",
            "신뢰",
            "Workspace writes and knowledge reads auto-run; exec/desktop control still gated.",
            "워크스페이스 쓰기·지식 읽기 자동. 실행·데스크톱 제어는 승인 필요.",
            "medium",
            false,
            None,
            None,
        ),
        catalog_row(
            "bypass",
            "Bypass",
            "바이패스",
            "YOLO inside the agent workspace. Hard circuit breakers still apply.",
            "에이전트 워크스페이스 안에서 전부 자동. 하드 차단만 남음.",
            "high",
            true,
            Some(
                "Bypass skips routine approval prompts. Destructive system paths, \
root/home wipes, and blocked prefixes remain denied.",
            ),
            Some(
                "바이패스는 일상 승인 프롬프트를 건너뜁니다. 시스템 경로 파괴, \
루트/홈 삭제, 차단 접두사는 계속 거부됩니다.",
            ),
        ),
    ]
}

#[allow(clippy::too_many_arguments)]
fn catalog_row(
    id: &str,
    label: &str,
    label_ko: &str,
    summary: &str,
    summary_ko: &str,
    risk: &str,
    requires_ack: bool,
    warning: Option<&str>,
    warning_ko: Option<&str>,
) -> OrderedMap {
    let mut row = OrderedMap::new();
    row.insert("id", json!(id));
    row.insert("label", json!(label));
    row.insert("label_ko", json!(label_ko));
    row.insert("summary", json!(summary));
    row.insert("summary_ko", json!(summary_ko));
    row.insert("risk", json!(risk));
    row.insert("requires_ack", json!(requires_ack));
    if let Some(warning) = warning {
        row.insert("warning", json!(warning));
    }
    if let Some(warning_ko) = warning_ko {
        row.insert("warning_ko", json!(warning_ko));
    }
    row
}

fn entry_for(mode: &str) -> OrderedMap {
    catalog_entries()
        .into_iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(mode))
        .unwrap_or_else(|| catalog_entries().remove(0))
}

fn mode_contract(mode: &str, user_email: Option<&str>, workspace_id: Option<&str>) -> OrderedMap {
    let mode = normalize_mode(mode);
    let entry = entry_for(mode);
    let mut body = OrderedMap::new();
    body.insert("mode", json!(mode));
    body.insert(
        "label",
        entry.get("label").cloned().unwrap_or(json!("Strict")),
    );
    body.insert(
        "label_ko",
        entry.get("label_ko").cloned().unwrap_or(json!("엄격")),
    );
    body.insert("risk", entry.get("risk").cloned().unwrap_or(json!("low")));
    body.insert(
        "requires_ack",
        entry.get("requires_ack").cloned().unwrap_or(json!(false)),
    );
    body.insert("proposal_first", json!(mode == "strict"));
    body.insert(
        "workspace_writes_auto",
        json!(mode == "trusted" || mode == "bypass"),
    );
    body.insert(
        "knowledge_reads_auto",
        json!(mode == "trusted" || mode == "bypass"),
    );
    body.insert("exec_auto", json!(mode == "bypass"));
    body.insert(
        "computer_observation_auto",
        json!(mode == "trusted" || mode == "bypass"),
    );
    body.insert("computer_control_auto", json!(mode == "bypass"));
    body.insert("circuit_breakers", json!(true));
    let catalog: Vec<Value> = catalog_entries()
        .into_iter()
        .map(|row| serde_json::to_value(row).unwrap_or(json!({})))
        .collect();
    body.insert("catalog", json!(catalog));
    let mut scope = OrderedMap::new();
    scope.insert("user_email", json!(user_email));
    scope.insert("workspace_id", json!(workspace_id));
    body.insert(
        "scope",
        serde_json::to_value(scope).unwrap_or(json!({"user_email": null, "workspace_id": null})),
    );
    body
}

struct ModeStore {
    path: PathBuf,
    default_mode: String,
    lock: Mutex<()>,
}

impl ModeStore {
    fn open(path: PathBuf, default_mode: &str) -> Self {
        Self {
            path,
            default_mode: normalize_mode(default_mode).to_string(),
            lock: Mutex::new(()),
        }
    }

    fn empty(&self) -> OrderedMap {
        let mut data = OrderedMap::new();
        data.insert("default", json!(self.default_mode));
        data.insert("users", json!({}));
        data.insert("workspaces", json!({}));
        data
    }

    fn read(&self) -> OrderedMap {
        let Ok(text) = lattice_base::store::local_state::read(&self.path) else {
            return self.empty();
        };
        let Ok(data) = serde_json::from_str::<OrderedMap>(&text) else {
            return self.empty();
        };
        let mut data = data;
        if data.get("default").is_none() {
            data.insert("default", json!(self.default_mode));
        }
        if data.get("users").is_none() {
            data.insert("users", json!({}));
        }
        if data.get("workspaces").is_none() {
            data.insert("workspaces", json!({}));
        }
        data
    }

    fn resolve_from(
        &self,
        data: &OrderedMap,
        user_email: Option<&str>,
        workspace_id: Option<&str>,
    ) -> String {
        if let Some(workspace_id) = workspace_id.filter(|value| !value.is_empty()) {
            if let Some(mode) = data
                .get("workspaces")
                .and_then(Value::as_object)
                .and_then(|map| map.get(workspace_id))
                .and_then(Value::as_str)
            {
                return normalize_mode(mode).to_string();
            }
        }
        if let Some(user_email) = user_email.filter(|value| !value.is_empty()) {
            let key = user_email.to_ascii_lowercase();
            if let Some(mode) = data
                .get("users")
                .and_then(Value::as_object)
                .and_then(|map| map.get(&key))
                .and_then(Value::as_str)
            {
                return normalize_mode(mode).to_string();
            }
        }
        let fallback = data
            .get("default")
            .and_then(Value::as_str)
            .unwrap_or(self.default_mode.as_str());
        normalize_mode(fallback).to_string()
    }

    fn get(&self, user_email: Option<&str>, workspace_id: Option<&str>) -> OrderedMap {
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let data = self.read();
        drop(_guard);
        let mode = self.resolve_from(&data, user_email, workspace_id);
        mode_contract(&mode, user_email, workspace_id)
    }

    fn set_mode(
        &self,
        mode: &str,
        user_email: Option<&str>,
        workspace_id: Option<&str>,
    ) -> std::io::Result<OrderedMap> {
        let mode = normalize_mode(mode);
        let guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut data = crate::settings::read_for_update(&self.path)?;
        for (key, default) in self.empty().iter() {
            if let Some(value) = data.get(key) {
                if default.is_object() != value.is_object()
                    || default.is_string() != value.is_string()
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Invalid permission mode settings",
                    ));
                }
            } else {
                data.insert(key, default.clone());
            }
        }
        if let Some(workspace_id) = workspace_id.filter(|value| !value.is_empty()) {
            let mut workspaces = data
                .get("workspaces")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            workspaces.insert(workspace_id.to_string(), json!(mode));
            data.insert("workspaces", Value::Object(workspaces));
        } else if let Some(user_email) = user_email.filter(|value| !value.is_empty()) {
            let mut users = data
                .get("users")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            users.insert(user_email.to_ascii_lowercase(), json!(mode));
            data.insert("users", Value::Object(users));
        } else {
            data.insert("default", json!(mode));
        }
        crate::settings::save(&self.path, &data)?;
        drop(guard);
        Ok(mode_contract(
            &self.resolve_from(&data, user_email, workspace_id),
            user_email,
            workspace_id,
        ))
    }
}

#[derive(Debug, Deserialize)]
struct GetQuery {
    workspace_id: Option<String>,
}

fn require_user(state: &PermissionModeState, headers: &HeaderMap) -> Result<Identity, Response> {
    state.auth.require_user(headers)
}

fn header_workspace(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-workspace-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn ok(body: &OrderedMap) -> Response {
    let rendered = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    json_response(StatusCode::OK, &rendered, None)
}

async fn get_mode(
    State(state): State<PermissionModeState>,
    headers: HeaderMap,
    Query(query): Query<GetQuery>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = query
        .workspace_id
        .filter(|value| !value.is_empty())
        .or_else(|| header_workspace(&headers));
    let user_email = if user.email.is_empty() {
        None
    } else {
        Some(user.email.as_str())
    };
    Ok(ok(&state.store.get(user_email, scope.as_deref())))
}

async fn get_catalog(
    State(state): State<PermissionModeState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    require_user(&state, &headers)?;
    let modes: Vec<Value> = catalog_entries()
        .into_iter()
        .map(|row| serde_json::to_value(row).unwrap_or(json!({})))
        .collect();
    let mut body = OrderedMap::new();
    body.insert("modes", json!(modes));
    Ok(ok(&body))
}

async fn set_mode(
    State(state): State<PermissionModeState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    let parsed = parse_set_body(&body)?;
    let user = require_user(&state, &headers)?;
    let scope = parsed
        .workspace_id
        .filter(|value| !value.is_empty())
        .or_else(|| header_workspace(&headers));
    let user_email = if user.email.is_empty() {
        None
    } else {
        Some(user.email.as_str())
    };
    if normalize_mode(&parsed.mode) == "bypass" && !parsed.acknowledge_risk {
        return Err(detail_error(StatusCode::BAD_REQUEST, BYPASS_ACK));
    }
    match state
        .store
        .set_mode(&parsed.mode, user_email, scope.as_deref())
    {
        Ok(contract) => Ok(ok(&contract)),
        Err(error) => {
            tracing::error!(%error, "permission mode storage failed");
            Err(detail_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not save permission mode.",
            ))
        }
    }
}

struct SetBody {
    mode: String,
    workspace_id: Option<String>,
    acknowledge_risk: bool,
}

fn parse_set_body(bytes: &[u8]) -> Result<SetBody, Response> {
    let parsed: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => {
            return Err(validation_errors(&[problem(
                "json_invalid",
                json!(["body", 0]),
                "JSON decode error",
                json!({}),
                Some(json!({ "error": error.to_string() })),
            )]))
        }
    };
    let Some(object) = parsed.as_object() else {
        return Err(validation_errors(&[problem(
            "model_attributes_type",
            json!(["body"]),
            "Input should be a valid dictionary or object to extract fields from",
            parsed,
            None,
        )]));
    };

    let mut problems: Vec<OrderedMap> = Vec::new();
    let mode = match object.get("mode") {
        None => {
            problems.push(problem(
                "missing",
                json!(["body", "mode"]),
                "Field required",
                parsed.clone(),
                None,
            ));
            String::new()
        }
        Some(Value::String(text)) => text.clone(),
        Some(other) => {
            problems.push(problem(
                "string_type",
                json!(["body", "mode"]),
                "Input should be a valid string",
                other.clone(),
                None,
            ));
            String::new()
        }
    };
    let workspace_id = match object.get("workspace_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => {
            problems.push(problem(
                "string_type",
                json!(["body", "workspace_id"]),
                "Input should be a valid string",
                other.clone(),
                None,
            ));
            None
        }
    };
    let acknowledge_risk = match object.get("acknowledge_risk") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(other) => {
            problems.push(problem(
                "bool_type",
                json!(["body", "acknowledge_risk"]),
                "Input should be a valid boolean",
                other.clone(),
                None,
            ));
            false
        }
    };
    if !problems.is_empty() {
        return Err(validation_errors(&problems));
    }
    Ok(SetBody {
        mode,
        workspace_id,
        acknowledge_risk,
    })
}

fn problem(kind: &str, loc: Value, msg: &str, input: Value, ctx: Option<Value>) -> OrderedMap {
    let mut entry = OrderedMap::new();
    entry.insert("type", json!(kind));
    entry.insert("loc", loc);
    entry.insert("msg", json!(msg));
    entry.insert("input", input);
    if let Some(ctx) = ctx {
        entry.insert("ctx", ctx);
    }
    entry
}

fn validation_errors(problems: &[OrderedMap]) -> Response {
    let rendered: Vec<String> = problems
        .iter()
        .filter_map(|entry| serde_json::to_string(entry).ok())
        .collect();
    json_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        &format!("{{\"detail\":[{}]}}", rendered.join(",")),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_input_is_strict() {
        assert_eq!(normalize_mode("nonsense"), "strict");
        assert_eq!(normalize_mode(""), "strict");
        assert_eq!(normalize_mode("  TRUSTED  "), "trusted");
        assert_eq!(normalize_mode("yolo"), "bypass");
    }

    #[test]
    fn catalog_lists_the_three_dials_in_order() {
        let ids: Vec<_> = catalog_entries()
            .iter()
            .map(|row| row.get("id").and_then(Value::as_str).unwrap().to_string())
            .collect();
        assert_eq!(ids, ["strict", "trusted", "bypass"]);
    }
}
