use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use lattice_auth::governance::proposals::{NewReviewItem, ProposalStore};
use lattice_auth::AuthState;
use lattice_egress::worker::WorkerSeamClient;
use serde_json::{json, Value};

use crate::workspace::store::{StoreError, WorkspaceOsStore};

pub mod clock;
pub mod http;
pub mod os;
pub mod store;
pub mod workflows;

pub use http::{
    gate_read, gate_write, http_detail, into_value, json_ok, json_status, language, map_str,
    now_iso, parse_object, parse_object_optional, require_admin, require_field, require_user,
    string_field, string_field_or,
};
pub use store::{
    create_review_item, list_review_items, load_own_review_item, load_review_item,
    review_item_raw_view, transition_dismiss, update_review_item, ReviewError,
};
pub use workflows::{
    create_workflow, daily_memory_digest_definition, get_workflow, list_agent_runs,
    list_workflow_runs, list_workflows, update_workflow_metadata,
};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/automation/reviews"),
    ("POST", "/automation/reviews"),
    ("GET", "/automation/reviews/counts"),
    ("POST", "/automation/reviews/bulk/approve"),
    ("POST", "/automation/reviews/bulk/dismiss"),
    ("GET", "/automation/reviews/:item_id"),
    ("POST", "/automation/reviews/:item_id/approve"),
    ("POST", "/automation/reviews/:item_id/dismiss"),
    ("POST", "/automation/reviews/:item_id/snooze"),
    ("POST", "/automation/reviews/:item_id/unsnooze"),
    ("POST", "/automation/reviews/:item_id/run_now"),
];

pub const DEFAULT_WORKSPACE_ID: &str = "personal";
pub const BULK_ACTION_CAP: usize = 200;

pub const REVIEW_TIMELINE_AREA: &str = "review";
pub const REVIEW_ITEM_CREATED_EVENT: &str = "review_item_created";
pub const REVIEW_ITEM_UPDATED_EVENT: &str = "review_item_updated";

pub const REVIEW_SOURCES: &[&str] = &[
    "agent_followup",
    "change_proposal",
    "chat_followup",
    "kg_change_digest",
    "trigger",
    "workflow_run",
];

pub const REVIEW_ITEM_KEYS: &[&str] = &[
    "id",
    "status",
    "effective_status",
    "title",
    "summary",
    "source",
    "kind",
    "payload",
    "provenance",
    "snoozed_until",
    "user_email",
    "workspace_id",
    "created_at",
    "updated_at",
];

pub trait WorkflowToolExecutor: Send + Sync {
    fn is_native_tool(&self, name: &str) -> bool;

    fn dispatch(
        &self,
        identity: &lattice_auth::Identity,
        headers: &axum::http::HeaderMap,
        name: &str,
        args: &Value,
    ) -> Result<Value, String>;
}

/// Carries out approved items that a part of the application put into the queue.
pub trait ReviewEffects: Send + Sync {
    /// Whether items of this kind are carried out here.
    fn handles(&self, kind: &str) -> bool;

    /// Does what the item says, for the person who approved it. The item stays open when this
    /// fails, and a second try does not do it twice. Blocks.
    fn carry_out(&self, item: &Value, user: &str, workspace: Option<&str>)
        -> Result<Value, String>;
}

#[derive(Clone)]
pub struct GovernanceState {
    pub auth: Arc<AuthState>,
    pub data_dir: PathBuf,
    pub agent_root: PathBuf,
    pub worker: Option<WorkerSeamClient>,
    pub tool_executor: Option<Arc<dyn WorkflowToolExecutor>>,
    os: Arc<WorkspaceOsStore>,
    effects: Arc<OnceLock<Arc<dyn ReviewEffects>>>,
}

impl GovernanceState {
    pub fn open(
        auth: Arc<AuthState>,
        data_dir: impl Into<PathBuf>,
        agent_root: impl Into<PathBuf>,
        worker: Option<WorkerSeamClient>,
    ) -> Self {
        let data_dir = data_dir.into();
        Self::with_store(
            auth,
            WorkspaceOsStore::shared(&data_dir),
            agent_root,
            worker,
        )
    }

    pub fn with_store(
        auth: Arc<AuthState>,
        os: Arc<WorkspaceOsStore>,
        agent_root: impl Into<PathBuf>,
        worker: Option<WorkerSeamClient>,
    ) -> Self {
        let agent_root = agent_root.into();
        let _ = std::fs::create_dir_all(&agent_root);
        Self {
            auth,
            data_dir: os.data_dir().to_path_buf(),
            agent_root,
            worker,
            tool_executor: None,
            os,
            effects: Arc::default(),
        }
    }

    pub fn with_tool_executor(mut self, executor: Arc<dyn WorkflowToolExecutor>) -> Self {
        self.tool_executor = Some(executor);
        self
    }

    /// Every clone of this state carries out approved items with the first effects it gets.
    pub fn set_effects(&self, effects: Arc<dyn ReviewEffects>) {
        if self.effects.set(effects).is_err() {
            tracing::debug!("approved items are already carried out");
        }
    }

    pub fn effects(&self, kind: &str) -> Option<Arc<dyn ReviewEffects>> {
        self.effects
            .get()
            .filter(|effects| effects.handles(kind))
            .cloned()
    }

    pub fn store(&self) -> &Arc<WorkspaceOsStore> {
        &self.os
    }

    pub fn state_path(&self) -> PathBuf {
        self.os.state_path().to_path_buf()
    }

    pub fn with_state<T>(&self, f: impl FnOnce(&Value) -> T) -> T {
        f(&self.os.load_state())
    }

    pub fn update_state<T>(&self, f: impl FnOnce(&mut Value) -> T) -> T {
        let mut produced: Option<T> = None;
        let _: Result<(), StoreError> = self.os.mutate(|doc| {
            produced = Some(f(doc));
            Ok(())
        });
        produced.expect("mutate always runs the body it was given")
    }

    fn build_review_event_payload(item: &Value, action: &str) -> (String, Value) {
        let workspace = item
            .get("workspace_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_WORKSPACE_ID)
            .to_string();
        let payload = json!({
            "item_id": item.get("id").cloned().unwrap_or(Value::Null),
            "action": action,
            "status": item.get("status").cloned().unwrap_or(Value::Null),
            "source": item.get("source").cloned().unwrap_or(Value::Null),
            "workspace_id": workspace,
        });
        (workspace, payload)
    }

    pub fn update_state_with_review_event(
        &self,
        event_type: &str,
        action: &str,
        f: impl FnOnce(&mut Value) -> Value,
    ) -> Value {
        let mut produced: Option<(Value, Value)> = None;
        let _: Result<(), StoreError> = self.os.mutate(|doc| {
            let item = f(doc);
            let (workspace, payload) = Self::build_review_event_payload(&item, action);
            let entry = WorkspaceOsStore::append_timeline_to_state(
                doc,
                REVIEW_TIMELINE_AREA,
                event_type,
                payload,
                Some(workspace.as_str()),
            );
            produced = Some((item, entry));
            Ok(())
        });
        let (item, entry) = produced.expect("mutate always runs the body it was given");
        self.os.notify_timeline_entry(&entry);
        item
    }

    pub fn try_update_state_with_review_event<E>(
        &self,
        event_type: &str,
        action: &str,
        f: impl FnOnce(&mut Value) -> Result<Value, E>,
    ) -> Result<Value, E> {
        let mut refusal: Option<E> = None;
        let outcome = self.os.mutate(|doc| match f(doc) {
            Ok(item) => {
                let (workspace, payload) = Self::build_review_event_payload(&item, action);
                let entry = WorkspaceOsStore::append_timeline_to_state(
                    doc,
                    REVIEW_TIMELINE_AREA,
                    event_type,
                    payload,
                    Some(workspace.as_str()),
                );
                Ok((item, entry))
            }
            Err(error) => {
                refusal = Some(error);
                Err(StoreError::Value(String::new()))
            }
        });
        match outcome {
            Ok((item, entry)) => {
                self.os.notify_timeline_entry(&entry);
                Ok(item)
            }
            Err(_) => Err(refusal.expect("a refusal is the only way mutate fails here")),
        }
    }

    pub fn seed_recipe_workflow(&self, workflow_id: &str) -> Value {
        let now = now_iso();
        let definition = daily_memory_digest_definition(false);
        let mut workflow = json!({
            "id": workflow_id,
            "name": definition["name"],
            "steps": [{"action": "agent", "goal": definition["nodes"][1]["config"]["goal"]}],
            "user_email": "owner@lattice.test",
            "workspace_id": DEFAULT_WORKSPACE_ID,
            "metadata": definition["metadata"],
            "nodes": definition["nodes"],
            "events": [{"type": "created", "timestamp": now}],
            "created_at": now,
            "updated_at": now,
        });
        self.update_state(|state| {
            let workflows = state
                .as_object_mut()
                .expect("state object")
                .entry("workflows")
                .or_insert_with(|| json!([]));
            if let Some(list) = workflows.as_array_mut() {
                list.retain(|row| row.get("id").and_then(Value::as_str) != Some(workflow_id));
                list.push(workflow.clone());
            }
        });
        if let Some(meta) = workflow.get_mut("metadata").and_then(Value::as_object_mut) {
            meta.entry("suggestion_id").or_insert(Value::Null);
        }
        workflow
    }

    pub fn seed_plain_workflow(&self, workflow_id: &str) -> Value {
        let now = now_iso();
        let workflow = json!({
            "id": workflow_id,
            "name": "Fixture workflow",
            "steps": [],
            "user_email": "owner@lattice.test",
            "workspace_id": DEFAULT_WORKSPACE_ID,
            "metadata": {"origin": "fixture"},
            "nodes": [
                {"id": "trigger", "type": "trigger", "name": "Manual start", "config": {"trigger": "manual"}, "next": "output"},
                {"id": "output", "type": "output", "name": "Output", "config": {}, "next": null}
            ],
            "events": [{"type": "created", "timestamp": now}],
            "created_at": now,
            "updated_at": now,
        });
        self.update_state(|state| {
            let workflows = state
                .as_object_mut()
                .expect("state object")
                .entry("workflows")
                .or_insert_with(|| json!([]));
            if let Some(list) = workflows.as_array_mut() {
                list.retain(|row| row.get("id").and_then(Value::as_str) != Some(workflow_id));
                list.push(workflow.clone());
            }
        });
        workflow
    }
}

impl axum::extract::FromRef<GovernanceState> for Arc<AuthState> {
    fn from_ref(state: &GovernanceState) -> Self {
        Arc::clone(&state.auth)
    }
}

impl std::fmt::Debug for GovernanceState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GovernanceState")
            .field("data_dir", &self.data_dir)
            .field("agent_root", &self.agent_root)
            .finish()
    }
}

impl ProposalStore for GovernanceState {
    fn create(&self, item: &NewReviewItem) -> Result<Value, String> {
        if item.title.trim().is_empty() {
            return Err("title is required".into());
        }
        Ok(create_review_item(
            self,
            &item.title,
            &item.summary,
            &item.source,
            &item.kind,
            item.payload.clone(),
            item.provenance.clone(),
            item.user_email.as_deref(),
            item.workspace_id.as_deref(),
        ))
    }
}
