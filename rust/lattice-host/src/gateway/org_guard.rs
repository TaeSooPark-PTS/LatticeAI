//! Applies the signed rules of the user's organization to every request.
//!
//! Role, address and tenant are taken from the account behind the session. Nothing that a
//! caller writes into a request, such as a workspace or a tenant header, changes the answer.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_auth::audit::record_in_chain;
use lattice_auth::org::{Caller, Standing};
use lattice_auth::{AuditRisk, AuthState, Identity, AUTH_PATHS};
use serde_json::json;

/// Stays open to administrators, so that a policy can always be replaced by the next one.
const POLICY_PATH: &str = "/admin/org-policy";
const ANONYMOUS: &str = "anonymous";
/// The rule named when the policy of a managed machine cannot be read.
const UNREADABLE: &str = "policy-unreadable";

pub async fn enforce_org_policy(
    State(auth): State<Arc<AuthState>>,
    request: Request,
    next: Next,
) -> Response {
    match refusal(&auth, &request) {
        None => next.run(request).await,
        Some(rule) => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "org_policy",
                "detail": "Your organization's policy does not allow this.",
                "rule": rule,
            })),
        )
            .into_response(),
    }
}

/// The rule that forbids this request, after it was written to the audit log.
fn refusal(auth: &AuthState, request: &Request) -> Option<String> {
    let standing = auth.org().standing();
    if standing == Standing::Free {
        return None;
    }
    let caller = auth.identity_of(request.headers());
    let role = caller
        .as_ref()
        .map_or(ANONYMOUS, |identity| identity.role.as_str());
    let administers = matches!(role, "owner" | "admin");
    let path = request.uri().path();
    if administers && path == POLICY_PATH {
        return None;
    }
    let rule = match standing {
        Standing::Free => None,
        Standing::Broken(_) => {
            let sign_in = AUTH_PATHS.contains(&path)
                || super::host_guard::is_bootstrap_path(request.method(), path);
            (!administers && !sign_in).then(|| UNREADABLE.to_owned())
        }
        Standing::Managed(policy) => {
            let email = caller
                .as_ref()
                .map_or("", |identity| identity.email.as_str());
            let tenant = auth
                .users()
                .load()
                .get(email)
                .and_then(lattice_auth::tenant_of_user);
            let asked = Caller {
                method: request.method().as_str(),
                path,
                role,
                email,
                tenant: tenant.as_deref(),
                now: auth.clock().now() as i64,
            };
            policy.denies(&asked).map(|rule| rule.id.clone())
        }
    }?;
    record(auth, request, caller.as_ref(), role, &rule);
    Some(rule)
}

fn record(auth: &AuthState, request: &Request, caller: Option<&Identity>, role: &str, rule: &str) {
    let event = json!({
        "user_email": caller.map(|identity| identity.email.as_str()),
        "role": role,
        "method": request.method().as_str(),
        "path": request.uri().path(),
        "rule": rule,
    });
    let event = event.as_object().cloned().unwrap_or_default();
    let kept = record_in_chain(
        &auth.config().data_dir,
        "org_policy_denied",
        event,
        AuditRisk::Low,
    );
    if let Err(error) = kept {
        tracing::error!(target: "lattice_audit", %error, "a refusal could not be recorded");
    }
}
