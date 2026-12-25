//! Shows the signed policy of the organization and takes the next one.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_auth::org::{OrgError, OrgKey, OrgPolicy, SignedPolicy, Standing};
use lattice_auth::AuthState;
use lattice_base::resource::tenants;
use serde::Deserialize;
use serde_json::{json, Value};

use super::AdminState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offered {
    payload: String,
    signature: String,
    /// The key of the organization, for the first policy of a machine.
    #[serde(default)]
    key: Option<OrgKey>,
}

/// What each tenant holds of the models right now, or `null` while nothing is shared out.
fn tenants_now() -> Value {
    if !tenants::is_enforced() {
        return Value::Null;
    }
    let turns = tenants::generations();
    json!({ "capacity": turns.capacity(), "in_use": turns.usage() })
}

fn describe(auth: &AuthState) -> Value {
    let org = auth.org();
    let holder = org.holder();
    let mut view = json!({
        "standing": "free",
        "organization_id": holder.as_ref().map(|(organization, _)| organization),
        "key": holder.as_ref().map(|(_, key)| key),
        "policy": null,
        "expired": false,
        "problem": null,
        "forwarding": null,
        "tenants_now": tenants_now(),
    });
    match org.standing() {
        Standing::Free => {}
        Standing::Managed(policy) => {
            view["standing"] = json!("managed");
            view["expired"] = json!(policy.is_expired(auth.clock().now() as i64));
            view["policy"] = json!(*policy);
            if policy.audit_forward.is_some() {
                view["forwarding"] = json!(org.forwarding());
            }
        }
        Standing::Broken(problem) => {
            view["standing"] = json!("broken");
            view["problem"] = json!(problem);
        }
    }
    view
}

pub(crate) async fn admin_org_policy(
    State(state): State<AdminState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    state.auth.require_admin(&headers)?;
    Ok(Json(describe(&state.auth)).into_response())
}

pub(crate) async fn admin_accept_org_policy(
    State(state): State<AdminState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    let admin = state.auth.require_admin(&headers)?;
    let refuse = |status: StatusCode, detail: String| {
        (status, Json(json!({ "detail": detail }))).into_response()
    };
    let offered: Offered = serde_json::from_slice(&body)
        .map_err(|error| refuse(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    let signed = SignedPolicy {
        payload: offered.payload,
        signature: offered.signature,
    };
    let auth = std::sync::Arc::clone(&state.auth);
    // WHY: the change is written to disk, and withdraws every permit before it returns.
    let taken = tokio::task::spawn_blocking(move || {
        auth.org()
            .accept(&signed, offered.key.as_ref(), Some(&admin.email))
    })
    .await
    .map_err(|error| refuse(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    match taken {
        Ok(_) => Ok(Json(describe(&state.auth)).into_response()),
        Err(error) => {
            let status = match error {
                OrgError::BadSignature | OrgError::HeldByAnother | OrgError::OtherOrganization => {
                    StatusCode::FORBIDDEN
                }
                OrgError::Older { .. } => StatusCode::CONFLICT,
                OrgError::Malformed(_) | OrgError::KeyNeeded => StatusCode::UNPROCESSABLE_ENTITY,
                OrgError::Storage(_) => StatusCode::SERVICE_UNAVAILABLE,
            };
            Err(refuse(status, error.to_string()))
        }
    }
}

/// Says in the overview which of its abilities the policy in force uses.
pub(crate) fn mark_enforced(overview: &mut Value, policy: &OrgPolicy) {
    let used = [
        ("admin_policy_packs", true),
        ("rbac_abac_advanced", !policy.deny.is_empty()),
        (
            "compliance_retention",
            policy.audit_retention_days.is_some(),
        ),
        ("siem_export", policy.audit_forward.is_some()),
        ("air_gapped_deployment", !policy.outside_network),
        ("tenant_isolation", !policy.tenants.is_empty()),
    ];
    for (name, used) in used {
        for list in [
            "/edition/capabilities",
            "/organization_settings/governance_capabilities",
        ] {
            let slot = overview
                .pointer_mut(list)
                .and_then(|list| list.get_mut(name));
            if let Some(slot) = slot {
                *slot = json!(used);
            }
        }
    }
    let details = [
        ("/admin_policies/enabled", json!(true)),
        ("/admin_policies/enforced", json!(true)),
        (
            "/admin_policies/effective_policy/managed_policy_packs",
            json!([format!("{}#{}", policy.organization_id, policy.sequence)]),
        ),
        (
            "/audit_export/siem_streaming/enabled",
            json!(policy.audit_forward.is_some()),
        ),
        (
            "/audit_export/compliance_retention/enabled",
            json!(policy.audit_retention_days.is_some()),
        ),
        (
            "/siem_export/enabled",
            json!(policy.audit_forward.is_some()),
        ),
        (
            "/siem_export/streamed",
            json!(policy.audit_forward.is_some()),
        ),
        (
            "/siem_export/destination",
            json!(policy.audit_forward.as_ref().map(|to| &to.url)),
        ),
    ];
    for (place, value) in details {
        if let Some(slot) = overview.pointer_mut(place) {
            *slot = value;
        }
    }
}
