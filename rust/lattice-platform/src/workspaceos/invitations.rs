use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_auth::atomic;
use lattice_auth::messages::{detail_error, save_failed};
use lattice_auth::response::json_response;
use lattice_auth::AuthState;
use lattice_base::pyjson::dumps_indent2;
use lattice_base::runtime::sha256_text;
use serde_json::{json, Map, Value};

use crate::workspace::store::StoreError;
use crate::workspaceos::workspace::reqbody::{self, field, Kind};
use crate::workspaceos::workspace::{WorkspaceService, WorkspaceState};
use lattice_auth::audit::append_audit_event;
use lattice_base::pyutil::{iso_seconds_for, now_iso};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/invitations"),
    ("POST", "/invitations"),
    ("POST", "/invitations/:token/accept"),
];

const CREATE: &[reqbody::Field] = &[
    field("email", Kind::OptionalStr),
    field("workspace_id", Kind::OptionalStr),
    field("role", Kind::StrDefault("member")),
    field("expires_hours", Kind::Int(168)),
];

const ROLES: &[&str] = &["owner", "admin", "member", "viewer"];

pub struct InvitationStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl InvitationStore {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(lattice_base::store::tables::state_files::INVITATIONS),
            lock: Mutex::new(()),
        }
    }

    fn load(&self) -> io::Result<Value> {
        let mut data =
            atomic::read_state_for_update(&self.path, json!({"version": 1, "invitations": []}))?;
        let items = &mut data["invitations"];
        if items.is_null() {
            *items = json!([]);
        }
        if !items.is_array() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invitations is not a list",
            ));
        }
        Ok(data)
    }

    fn save(&self, mut data: Value) -> io::Result<()> {
        data["version"] = json!(1);
        atomic::save_state(&self.path, &dumps_indent2(&data)?)
    }

    pub fn list(&self) -> io::Result<Vec<Value>> {
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut data = self.load()?;
        let mut changed = false;
        let mut records = Vec::new();
        if let Some(items) = data.get_mut("invitations").and_then(Value::as_array_mut) {
            for record in items.iter_mut() {
                if expire_if_needed(record) {
                    changed = true;
                }
                records.push(public(record));
            }
        }
        if changed {
            if let Err(error) = self.save(data) {
                tracing::error!(%error, "expired invitations could not be saved");
            }
        }
        Ok(records)
    }

    pub fn create(
        &self,
        email: Option<&str>,
        workspace_id: Option<&str>,
        role: &str,
        created_by: Option<&str>,
        expires_hours: i64,
    ) -> io::Result<Value> {
        let token = token_urlsafe(32);
        let now = now_iso();
        let hours = expires_hours.clamp(1, 24 * 30);
        let expires_at = add_hours(&now, hours);
        let email = email
            .map(str::trim)
            .map(str::to_lowercase)
            .filter(|value| !value.is_empty());
        let record = json!({
            "id": format!("invite-{}", token_hex(8)),
            "token_hash": sha256_text(&token),
            "email": email,
            "workspace_id": workspace_id.filter(|value| !value.is_empty()),
            "role": role,
            "created_by": created_by,
            "created_at": now,
            "expires_at": expires_at,
            "status": "pending",
            "accepted_by": Value::Null,
            "accepted_at": Value::Null,
        });
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut data = self.load()?;
        if let Some(items) = data.get_mut("invitations").and_then(Value::as_array_mut) {
            items.push(record.clone());
        }
        self.save(data)?;
        let mut published = public(&record);
        published["token"] = json!(token);
        Ok(published)
    }

    pub fn accept(
        &self,
        token: &str,
        accepted_by: &str,
        email: Option<&str>,
    ) -> Result<Value, StoreError> {
        let token_hash = sha256_text(token);
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut data = self.load().map_err(StoreError::storage)?;
        let items = data
            .get_mut("invitations")
            .and_then(Value::as_array_mut)
            .cloned()
            .unwrap_or_default();
        let mut found = None;
        let mut updated = items;
        for record in &mut updated {
            if record.get("token_hash").and_then(Value::as_str) == Some(token_hash.as_str()) {
                if expire_if_needed(record) {
                    data["invitations"] = Value::Array(updated);
                    if let Err(error) = self.save(data) {
                        tracing::error!(%error, "an expired invitation could not be saved");
                    }
                    return Err(StoreError::Permission("invitation expired".into()));
                }
                let status = record
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if status != "pending" {
                    return Err(StoreError::Permission(format!("invitation is {status}")));
                }
                let invited = record
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase();
                if !invited.is_empty()
                    && email.map(str::to_lowercase).as_deref() != Some(invited.as_str())
                {
                    return Err(StoreError::Permission(
                        "invitation was issued for a different email".into(),
                    ));
                }
                record["status"] = json!("accepted");
                record["accepted_by"] = json!(accepted_by);
                record["accepted_at"] = json!(now_iso());
                found = Some(public(record));
            }
        }
        let Some(accepted) = found else {
            return Err(StoreError::NotFound("invitation not found".into()));
        };
        data["invitations"] = Value::Array(updated);
        self.save(data).map_err(StoreError::storage)?;
        Ok(accepted)
    }

    /// Lets an accepted invitation be used again when the membership it grants was not saved.
    fn reopen(&self, invitation_id: &Value) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut data = self.load()?;
        for record in data["invitations"].as_array_mut().into_iter().flatten() {
            if record.get("id") == Some(invitation_id) && record["status"] == "accepted" {
                record["status"] = json!("pending");
                record["accepted_by"] = Value::Null;
                record["accepted_at"] = Value::Null;
            }
        }
        self.save(data)
    }
}

fn public(record: &Value) -> Value {
    let Value::Object(map) = record else {
        return json!({});
    };
    let mut out = Map::new();
    for (key, value) in map {
        if key != "token_hash" {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

fn expire_if_needed(record: &mut Value) -> bool {
    if record.get("status").and_then(Value::as_str) != Some("pending") {
        return false;
    }
    let expires = record
        .get("expires_at")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !expires.is_empty() && expires >= now_iso().as_str() {
        return false;
    }
    record["status"] = json!("expired");
    record["expired_at"] = json!(now_iso());
    true
}

fn add_hours(stamp: &str, hours: i64) -> String {
    let Ok(parsed) = chrono_naive_secs(stamp) else {
        return stamp.to_string();
    };
    iso_seconds_for(parsed + hours * 3600)
}

fn chrono_naive_secs(stamp: &str) -> Result<i64, ()> {
    let (date, time) = stamp.split_once('T').ok_or(())?;
    let mut d = date.split('-');
    let year: i64 = d.next().ok_or(())?.parse().map_err(|_| ())?;
    let month: i64 = d.next().ok_or(())?.parse().map_err(|_| ())?;
    let day: i64 = d.next().ok_or(())?.parse().map_err(|_| ())?;
    let mut t = time.split(':');
    let hour: i64 = t.next().ok_or(())?.parse().map_err(|_| ())?;
    let minute: i64 = t.next().ok_or(())?.parse().map_err(|_| ())?;
    let second: i64 = t
        .next()
        .unwrap_or("0")
        .chars()
        .take(2)
        .collect::<String>()
        .parse()
        .map_err(|_| ())?;
    Ok(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn token_urlsafe(nbytes: usize) -> String {
    let mut bytes = vec![0u8; nbytes];
    let _ = getrandom::fill(&mut bytes);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &bytes)
}

fn token_hex(nbytes: usize) -> String {
    let mut bytes = vec![0u8; nbytes];
    let _ = getrandom::fill(&mut bytes);
    lattice_base::runtime::hex_lower(&bytes)
}

#[derive(Clone)]
pub struct InvitationsState {
    pub auth: Arc<AuthState>,
    pub store: Arc<InvitationStore>,
    pub workspace: WorkspaceService,
    pub data_dir: PathBuf,
}

impl InvitationsState {
    pub fn from_workspace(workspace: &WorkspaceState) -> Self {
        Self {
            auth: Arc::clone(&workspace.auth),
            store: Arc::new(InvitationStore::open(&workspace.data_dir)),
            workspace: workspace.resolver(),
            data_dir: workspace.data_dir.clone(),
        }
    }
}

impl axum::extract::FromRef<InvitationsState> for Arc<AuthState> {
    fn from_ref(state: &InvitationsState) -> Self {
        Arc::clone(&state.auth)
    }
}

pub fn router(state: InvitationsState) -> Router {
    Router::new()
        .route(
            "/invitations",
            get(list_invitations).post(create_invitation),
        )
        .route("/invitations/{token}/accept", post(accept_invitation))
        .with_state(state)
}

fn ok(value: &Value) -> Response {
    json_response(
        StatusCode::OK,
        &serde_json::to_string(value).unwrap_or_else(|_| "{}".into()),
        None,
    )
}

async fn list_invitations(State(state): State<InvitationsState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    match state.store.list() {
        Ok(invitations) => ok(&json!({"invitations": invitations})),
        Err(error) => save_failed(&error, &headers),
    }
}

async fn create_invitation(
    State(state): State<InvitationsState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let identity = match state.auth.require_admin(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let parsed = match reqbody::parse(&body, CREATE) {
        Ok(parsed) => parsed,
        Err(refusal) => return refusal,
    };
    let actor_id = state
        .auth
        .users()
        .load()
        .user_id_for_email(if identity.email.is_empty() {
            None
        } else {
            Some(identity.email.as_str())
        });
    if let Some(workspace_id) = parsed.opt_str("workspace_id") {
        match crate::workspace::orgs::require_permission(
            match state
                .workspace
                .store()
                .load_state()
                .get("workspaces")
                .and_then(Value::as_object)
                .and_then(|map| map.get(workspace_id))
            {
                Some(workspace)
                    if workspace.get("type").and_then(Value::as_str) == Some("organization") =>
                {
                    workspace
                }
                Some(_) => {
                    return detail_error(
                        StatusCode::BAD_REQUEST,
                        "operation only valid for organization workspaces",
                    );
                }
                None => {
                    return detail_error(
                        StatusCode::NOT_FOUND,
                        &format!("Workspace not found: {workspace_id}"),
                    );
                }
            },
            actor_id.as_deref(),
            "manage_members",
        ) {
            Ok(()) => {}
            Err(StoreError::Permission(message)) => {
                return detail_error(StatusCode::FORBIDDEN, &message);
            }
            Err(StoreError::Value(message)) => {
                return detail_error(StatusCode::BAD_REQUEST, &message);
            }
            Err(StoreError::NotFound(_)) => {
                return detail_error(
                    StatusCode::NOT_FOUND,
                    &format!("Workspace not found: {workspace_id}"),
                );
            }
            Err(StoreError::Storage(message)) => return save_failed(&message, &headers),
        }
    }
    if !ROLES.contains(&parsed.str("role")) {
        return detail_error(StatusCode::BAD_REQUEST, "unknown invitation role");
    }
    let invitation = match state.store.create(
        parsed.opt_str("email"),
        parsed.opt_str("workspace_id"),
        parsed.str("role"),
        actor_id.as_deref(),
        parsed.int("expires_hours"),
    ) {
        Ok(invitation) => invitation,
        Err(error) => return save_failed(&error, &headers),
    };
    let mut payload = Map::new();
    payload.insert("user_email".into(), json!(identity.email));
    payload.insert(
        "invitation_id".into(),
        invitation.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert("workspace_id".into(), json!(parsed.opt_str("workspace_id")));
    payload.insert("role".into(), json!(parsed.str("role")));
    append_audit_event(
        &state
            .data_dir
            .join(lattice_base::store::tables::state_files::AUDIT_LOG),
        "invitation_created",
        payload,
    );
    ok(&json!({"invitation": invitation}))
}

async fn accept_invitation(
    State(state): State<InvitationsState>,
    headers: HeaderMap,
    AxumPath(token): AxumPath<String>,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let user_id = state
        .auth
        .users()
        .load()
        .user_id_for_email(if identity.email.is_empty() {
            None
        } else {
            Some(identity.email.as_str())
        });
    let Some(user_id) = user_id else {
        return detail_error(StatusCode::UNAUTHORIZED, "Authentication required");
    };
    let invitation = match state.store.accept(
        &token,
        &user_id,
        if identity.email.is_empty() {
            None
        } else {
            Some(identity.email.as_str())
        },
    ) {
        Ok(invitation) => invitation,
        Err(StoreError::NotFound(_)) => {
            return detail_error(StatusCode::NOT_FOUND, "Invitation not found");
        }
        Err(StoreError::Permission(message)) => {
            return detail_error(StatusCode::FORBIDDEN, &message);
        }
        Err(StoreError::Value(message)) => {
            return detail_error(StatusCode::BAD_REQUEST, &message);
        }
        Err(StoreError::Storage(message)) => return save_failed(&message, &headers),
    };
    if let Some(workspace_id) = invitation
        .get("workspace_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        let role = invitation
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("member");
        let actor = invitation.get("created_by").and_then(Value::as_str);
        if let Err(error) = state
            .workspace
            .add_member(workspace_id, &user_id, role, actor)
        {
            if let Err(error) = state.store.reopen(&invitation["id"]) {
                tracing::error!(%error, "an invitation without a membership could not be reopened");
            }
            return match error {
                StoreError::Storage(message) => save_failed(&message, &headers),
                other => detail_error(StatusCode::CONFLICT, &other.to_string()),
            };
        }
    }
    let mut payload = Map::new();
    payload.insert("user_email".into(), json!(identity.email));
    payload.insert(
        "invitation_id".into(),
        invitation.get("id").cloned().unwrap_or(Value::Null),
    );
    payload.insert(
        "workspace_id".into(),
        invitation
            .get("workspace_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    append_audit_event(
        &state
            .data_dir
            .join(lattice_base::store::tables::state_files::AUDIT_LOG),
        "invitation_accepted",
        payload,
    );
    ok(&json!({"invitation": invitation}))
}
