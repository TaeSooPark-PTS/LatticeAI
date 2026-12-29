use serde_json::{json, Value};

use super::clock::{json_hash, now_iso};
use super::os::scoped;
use super::store::ReviewError;
use super::{GovernanceState, DEFAULT_WORKSPACE_ID};
use crate::workspace::store::WorkspaceOsStore;

pub fn list_workflows(
    state: &GovernanceState,
    workspace_id: Option<&str>,
    viewer: Option<&str>,
) -> Vec<Value> {
    state.with_state(|doc| {
        let mut rows = doc
            .get("workflows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        rows.retain(|row| scoped(row, workspace_id) && WorkspaceOsStore::visible_to(row, viewer));
        rows.reverse();
        rows
    })
}

pub fn get_workflow(
    state: &GovernanceState,
    workflow_id: &str,
    workspace_id: Option<&str>,
    viewer: Option<&str>,
) -> Result<Value, ReviewError> {
    state.with_state(|doc| {
        let rows = doc.get("workflows").and_then(Value::as_array);
        let item = rows
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("id").and_then(Value::as_str) == Some(workflow_id))
                    .cloned()
            })
            .ok_or(ReviewError::NotFound)?;
        if workspace_id.is_some() && !scoped(&item, workspace_id)
            || !WorkspaceOsStore::visible_to(&item, viewer)
        {
            return Err(ReviewError::NotFound);
        }
        Ok(item)
    })
}

pub fn create_workflow(
    state: &GovernanceState,
    name: &str,
    steps: Value,
    nodes: Value,
    metadata: Value,
    user_email: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<Value, ReviewError> {
    let now = now_iso();
    let resolved = workspace_id.unwrap_or(DEFAULT_WORKSPACE_ID);
    let workflow_id = format!(
        "workflow-{}",
        &json_hash(&json!([name, steps, user_email, now]))[..16]
    );
    let mut workflow = json!({
        "id": workflow_id,
        "name": name,
        "steps": null,
        "user_email": user_email,
        "workspace_id": resolved,
        "metadata": null,
        "nodes": null,
        "events": [{"type": "created", "timestamp": now}],
        "created_at": now,
        "updated_at": now,
    });
    workflow["steps"] = steps;
    workflow["nodes"] = nodes;
    workflow["metadata"] = metadata;
    state.update_state(|doc| {
        let list = doc
            .as_object_mut()
            .expect("state object")
            .entry("workflows")
            .or_insert_with(|| json!([]));
        if let Some(rows) = list.as_array_mut() {
            rows.push(workflow.clone());
        }
    })?;
    Ok(workflow)
}

pub fn update_workflow_metadata(
    state: &GovernanceState,
    workflow_id: &str,
    patch: Value,
    workspace_id: Option<&str>,
) -> Result<Value, ReviewError> {
    state.update_state(|doc| {
        let rows = doc
            .as_object_mut()
            .and_then(|obj| obj.get_mut("workflows"))
            .and_then(Value::as_array_mut)
            .ok_or(ReviewError::NotFound)?;
        let item = rows
            .iter_mut()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(workflow_id))
            .ok_or(ReviewError::NotFound)?;
        if workspace_id.is_some() && !scoped(item, workspace_id) {
            return Err(ReviewError::NotFound);
        }
        let mut metadata = item.get("metadata").cloned().unwrap_or_else(|| json!({}));
        if let (Some(dst), Value::Object(src)) = (metadata.as_object_mut(), patch) {
            for (key, value) in src {
                dst.insert(key, value);
            }
        }
        item["metadata"] = metadata;
        item["updated_at"] = json!(now_iso());
        Ok(item.clone())
    })?
}

pub fn list_agent_runs(
    state: &GovernanceState,
    workspace_id: Option<&str>,
    viewer: Option<&str>,
) -> Vec<Value> {
    state.with_state(|doc| {
        doc.get("agent_runs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| scoped(row, workspace_id) && WorkspaceOsStore::visible_to(row, viewer))
            .collect()
    })
}

pub fn list_workflow_runs(
    state: &GovernanceState,
    workspace_id: Option<&str>,
    limit: usize,
) -> Vec<Value> {
    state.with_state(|doc| {
        let mut rows: Vec<Value> = doc
            .get("workflow_runs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| scoped(row, workspace_id))
            .collect();
        rows.reverse();
        rows.truncate(limit);
        rows
    })
}

pub fn daily_memory_digest_definition(enabled: bool) -> Value {
    let prompt = "Review today's new Brain memories and draft a concise digest with important decisions, unresolved questions, and suggested next actions. Do not contact external services.";
    json!({
        "name": "Daily Memory Digest",
        "nodes": [
            {
                "id": "trigger",
                "type": "trigger",
                "name": "User-enabled schedule",
                "config": {
                    "trigger": "interval",
                    "interval_seconds": 86400,
                    "enabled": enabled,
                    "review_queue": true,
                    "consent_required": true,
                    "local_only": true,
                    "external_actions": false
                },
                "next": "draft"
            },
            {
                "id": "draft",
                "type": "agent",
                "name": "Draft Brain review",
                "config": {
                    "agent": "agent:planner",
                    "goal": prompt,
                    "prompt": prompt,
                    "roles": ["researcher", "planner", "executor", "reviewer"],
                    "mode": "draft",
                    "local_only": true,
                    "external_actions": false,
                    "requires_review": true
                },
                "next": "output"
            },
            {
                "id": "output",
                "type": "output",
                "name": "Review before saving",
                "config": {
                    "value": "Draft ready for review. Save, edit, or discard it before it becomes durable memory."
                },
                "next": null
            }
        ],
        "metadata": {
            "created_from": "brain_automation_recipe",
            "recipe_id": "daily-memory-digest",
            "recipe_summary": "Collects the day's new memories into a short review draft.",
            "recipe_user_value": "Users see what the Brain kept today without searching through chats.",
            "automation_state": if enabled { "enabled" } else { "draft_disabled" },
            "local_only": true,
            "external_actions": false,
            "requires_user_enable": !enabled,
            "creates": ["memory digest", "decision summary", "next-action suggestions"]
        }
    })
}
