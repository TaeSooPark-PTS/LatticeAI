mod as_of;
mod branches;
pub mod communities;
pub mod consistency;
pub mod decisions;
use lattice_search::state::desk;
pub mod digest;
pub mod extensions;
pub mod health;
pub mod proactive;
pub mod proposals;
use lattice_base::pyutil;
pub mod quality;
pub mod routes;
pub mod sampling;
pub mod task_specs;
pub mod whatif;

pub use routes::{router, MOUNTED};

use axum::extract::Request;
use axum::response::Response;
use lattice_base::store::CoreError;
use serde_json::{json, Value};

use lattice_search::state::shared::{detail_response, BrainState};

fn auth_scope(
    state: &BrainState,
    req: &Request,
    write: bool,
) -> Result<(String, String), Response> {
    let identity = state.require_user(req.headers())?;
    let ws = if write {
        state.gate_write(req.headers(), req.uri().query(), &identity.email)?
    } else {
        state.gate_read(req.headers(), req.uri().query(), &identity.email)?
    };
    Ok((identity.email, ws.unwrap_or_else(|| "personal".to_string())))
}

fn map_domain_err(err: CoreError) -> Response {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("cross-workspace") || lower.contains("forbidden") {
        detail_response(403, &msg)
    } else if lower.contains("not found") || lower.contains("unknown ") {
        detail_response(404, &msg)
    } else {
        detail_response(400, &msg)
    }
}

async fn parse_json_body(req: Request) -> Result<Value, Response> {
    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .map_err(|e| detail_response(400, &e.to_string()))?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes).map_err(|e| detail_response(400, &format!("invalid JSON: {e}")))
}
