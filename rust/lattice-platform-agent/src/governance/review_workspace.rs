use lattice_agent::tools::sandbox::{is_shared_workspace_id, IsolatedRootSpec, Workspace};
use lattice_auth::{AuthState, Identity};
use lattice_platform::review_queue::GovernanceState;
use lattice_platform::workspace::WorkspaceService;
use std::path::PathBuf;
use std::sync::Arc;

pub struct ReviewWorkspace {
    auth: Arc<AuthState>,
    service: WorkspaceService,
    base: PathBuf,
}

impl ReviewWorkspace {
    pub fn new(state: &GovernanceState) -> Self {
        let auth = state.auth.clone();
        let service = WorkspaceService::new(
            state.store().clone(),
            Arc::new(move |email| auth.users().load().user_id_for_email(email)),
        );
        Self {
            auth: state.auth.clone(),
            service,
            base: state.agent_root.clone(),
        }
    }

    pub fn resolve(&self, email: &str, workspace: Option<&str>) -> Result<Workspace, String> {
        self.resolve_staged(email, workspace, None)
    }

    pub fn resolve_staged(
        &self,
        email: &str,
        workspace: Option<&str>,
        digest: Option<&str>,
    ) -> Result<Workspace, String> {
        let identity = Identity {
            email: email.to_owned(),
            role: String::new(),
        };
        let tenant_id = self
            .auth
            .verify_tenant_access(&identity, None)
            .map_err(|_| "Tenant access denied")?;
        let user_id = (!email.is_empty()).then(|| email.to_owned());
        let shared = is_shared_workspace_id(workspace);
        let workspace_id = if shared {
            Some(
                self.service
                    .resolve_write(workspace, user_id.as_deref())
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        let mut spec = IsolatedRootSpec {
            base_root: self.base.canonicalize().map_err(|e| e.to_string())?,
            require_user_isolation: self.auth.config().require_auth || user_id.is_some(),
            user_id,
            tenant_id,
            workspace_id,
            shared_authorized: shared,
        };
        let candidate = |spec: &IsolatedRootSpec| {
            lattice_agent::tools::sandbox::resolve_isolated_agent_root(spec).map_err(|e| e.message)
        };
        let mut expected = candidate(&spec)?;
        if let Some(digest) = digest {
            let matches = |path: &std::path::Path| {
                lattice_base::runtime::sha256_text(&path.to_string_lossy()) == digest
            };
            if !matches(&expected) {
                let users = self.auth.users().load();
                let allowed = users
                    .get(email)
                    .map(lattice_auth::enterprise::allowed_tenants_of_user)
                    .unwrap_or_default();
                for tenant in allowed {
                    spec.tenant_id = self
                        .auth
                        .verify_tenant_access(&identity, Some(&tenant))
                        .map_err(|_| "Tenant access denied")?;
                    expected = candidate(&spec)?;
                    if matches(&expected) {
                        break;
                    }
                }
                if !matches(&expected) {
                    return Err("Workspace changed. Recreate this proposal.".into());
                }
            }
        }
        let folder = Workspace::for_isolated_scope(&spec).map_err(|e| e.message)?;
        if folder.root() != expected {
            return Err("Review folder was redirected".into());
        }
        Ok(folder)
    }
}

pub(super) fn prepare_text(
    workspace: &Workspace,
    kind: &str,
    payload: &mut serde_json::Value,
) -> Result<(), String> {
    use lattice_auth::governance::proposals::{MAX_DIFF_LINES, MAX_STAGED_BYTES};
    use lattice_base::runtime::sha256_text;
    use lattice_text::pydiff::{splitlines, unified_diff};
    use serde_json::json;
    let path = payload["path"].as_str().ok_or("Missing path")?;
    let (exists, original) = super::change_proposals::snapshot(workspace, path)
        .map_err(|_| "Cannot read the base file")?;
    let hash = if exists {
        sha256_text(&original)
    } else {
        String::new()
    };
    if payload["base_exists"] != exists
        || payload["base_sha256"] != hash
        || (kind == "file_delete" && !exists)
    {
        return Err("Missing or stale base. Recreate this proposal.".into());
    }
    let next = if kind == "file_delete" {
        ""
    } else {
        payload["new_content"].as_str().ok_or("Missing content")?
    };
    if next.len() > MAX_STAGED_BYTES {
        return Err("Staged content too large".into());
    }
    let mut diff = if original
        .lines()
        .take(4097)
        .count()
        .max(next.lines().take(4097).count())
        > 4096
    {
        original
            .lines()
            .map(|s| format!("-{s}"))
            .chain(next.lines().map(|s| format!("+{s}")))
            .take(MAX_DIFF_LINES)
            .collect()
    } else {
        unified_diff(
            &splitlines(&original),
            &splitlines(next),
            &format!("a/{path}"),
            &format!("b/{path}"),
            3,
        )
    };
    diff.truncate(MAX_DIFF_LINES);
    let size = next.len();
    payload["before_bytes"] = json!(original.len());
    payload["after_bytes"] = json!(size);
    payload["diff"] = json!(diff);
    if kind == "file_delete" {
        payload["new_content"] = serde_json::Value::Null;
        payload["deleted_content"] = serde_json::Value::String(original);
    }
    Ok(())
}

#[test]
fn http_previews_come_from_the_checked_content() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    std::fs::write(dir.path().join("a"), "old").unwrap();
    let mut proposal = serde_json::json!({"path":"a","diff":["fake"],"new_content":"new","base_exists":true,"base_sha256":lattice_base::runtime::sha256_text("old")});
    prepare_text(&ws, "file_update", &mut proposal).unwrap();
    assert_eq!(proposal["diff"][4], "+new");
    std::fs::write(dir.path().join("a"), "changed").unwrap();
    assert!(prepare_text(&ws, "file_update", &mut proposal).is_err());
}
