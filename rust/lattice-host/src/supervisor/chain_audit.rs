use std::path::{Path, PathBuf};

use lattice_auth::audit::record_in_chain;
use lattice_auth::{AuditReceipt, AuditRisk, AuditSinkError};
use lattice_harness_api::security::{AuditEvent, AuditSink};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{json, Map, Value};

/// Writes what the role servers admit or refuse into the shared audit hash chain.
pub(super) struct ChainAudit {
    data_dir: PathBuf,
}

impl ChainAudit {
    pub(super) fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
        }
    }

    fn append(&self, event: AuditEvent, risk: AuditRisk) -> Result<AuditReceipt, AuditSinkError> {
        let mut payload = Map::new();
        payload.insert("actor".into(), json!(event.actor.slug()));
        payload.insert("run_id".into(), json!(event.run_id));
        payload.insert("outcome".into(), Value::String(event.decision));
        payload.insert("at_ms".into(), json!(event.at_ms));
        payload.insert("detail".into(), event.detail);
        record_in_chain(&self.data_dir, &event.action, payload, risk)
    }
}

impl AuditSink for ChainAudit {
    fn record(&self, event: AuditEvent) {
        if let Err(error) = self.append(event, AuditRisk::Low) {
            tracing::error!(target: "lattice_audit", %error, "role audit event not recorded");
        }
    }

    fn record_before_action(&self, event: AuditEvent) -> HarnessResult<()> {
        self.append(event, AuditRisk::High)
            .map(|_| ())
            .map_err(|error| HarnessError::Storage {
                detail: format!("{error}; the action was not run"),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_auth::audit_sqlite::{query_recent_events, sqlite_path, verify_audit_chain};
    use lattice_harness_api::security::ProcessRole;

    fn event(decision: &str) -> AuditEvent {
        AuditEvent {
            at_ms: 1,
            actor: ProcessRole::Orchestrator,
            run_id: None,
            action: "ipc_call".into(),
            decision: decision.into(),
            detail: json!({"method": "sandbox.run"}),
        }
    }

    #[test]
    fn role_events_join_the_shared_chain() {
        let dir = tempfile::tempdir().expect("dir");
        let audit = ChainAudit::new(dir.path());
        audit.record(event("deny"));
        audit.record_before_action(event("allow")).expect("stored");
        let stored = query_recent_events(dir.path(), 10, None).expect("events");
        let outcomes: Vec<_> = stored.iter().map(|event| &event["outcome"]).collect();
        assert_eq!(outcomes, [&json!("deny"), &json!("allow")]);
        assert!(verify_audit_chain(dir.path()).expect("chain").is_intact());
    }

    #[test]
    fn an_action_is_refused_when_the_chain_cannot_be_written() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(sqlite_path(dir.path())).expect("blocker");
        let audit = ChainAudit::new(dir.path());
        assert!(matches!(
            audit.record_before_action(event("allow")),
            Err(HarnessError::Storage { .. })
        ));
    }
}
