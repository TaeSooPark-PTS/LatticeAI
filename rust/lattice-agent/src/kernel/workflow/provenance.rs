use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::recovery::WorkflowRunRecord;
use super::sha256_hex;

pub fn compute_idempotency_key(
    workflow_id: &str,
    step_id: &str,
    action: &str,
    args: &Value,
) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_else(|_| "null".into());
    sha256_hex(&format!("{workflow_id}|{step_id}|{action}|{canonical}"))
}

impl WorkflowRunRecord {
    pub fn brain_provenance_payload(&self) -> Value {
        let wf_node_id = format!("workflow:{}", self.spec.workflow_id);
        let mut consulted: BTreeSet<String> = BTreeSet::new();
        let mut artifacts: BTreeSet<String> = BTreeSet::new();
        for st in self.steps.values() {
            for nid in &st.spec.consulted_node_ids {
                if !nid.trim().is_empty() {
                    consulted.insert(nid.clone());
                }
            }
        }
        for receipt in self.idempotency_ledger.values() {
            for art in &receipt.generated_artifacts {
                if !art.trim().is_empty() {
                    artifacts.insert(art.clone());
                }
            }
        }

        let mut edges = Vec::new();
        for nid in &consulted {
            edges.push(json!({
                "from_node": nid,
                "to_node": wf_node_id,
                "type": "USED_BY_AGENT",
            }));
        }
        for art in &artifacts {
            edges.push(json!({
                "from_node": art,
                "to_node": wf_node_id,
                "type": "GENERATED_BY",
            }));
        }

        json!({
            "workflow_node": {
                "id": wf_node_id,
                "type": "Workflow",
                "title": self.spec.goal,
                "status": self.status,
                "workspace_id": self.spec.workspace_id,
            },
            "consulted_node_ids": consulted.into_iter().collect::<Vec<_>>(),
            "generated_artifacts": artifacts.into_iter().collect::<Vec<_>>(),
            "edges": edges,
        })
    }
}
