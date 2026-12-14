use std::collections::HashMap;
use std::path::Path;

use axum::http::HeaderMap;
use lattice_auth::Identity;
use serde_json::{json, Value};

use lattice_platform_state::review_queue::WorkflowToolExecutor;

use super::store::WorkflowStore;

#[path = "executor_steps.rs"]
mod steps;
pub(crate) use steps::store_data_dir;
use steps::{execute_graph, execute_notification, execute_output, execute_tool};
pub(super) use steps::{output_writes_timeline, tool_is_read_only};

pub(crate) struct ToolContext<'a> {
    pub tools: &'a dyn WorkflowToolExecutor,
    pub identity: &'a Identity,
    pub headers: &'a HeaderMap,
}

pub(crate) use super::durable_runs::start_run;

pub fn execute_workflow_now(
    data_dir: impl AsRef<Path>,
    workflow: &Value,
    scope: &str,
    user_email: Option<&str>,
    inputs: Value,
    tools: Option<&ToolContext<'_>>,
) -> Value {
    let store = WorkflowStore::open(data_dir.as_ref().join("workspace_os.json"));
    let accepted = start_run(
        &store,
        workflow,
        scope,
        user_email,
        inputs,
        tools,
        Some(data_dir.as_ref()),
    );
    let run_id = accepted
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    store.get_workflow_run(run_id, scope).unwrap_or(accepted)
}

pub(super) struct WorkflowPath<'a> {
    pub(super) steps: &'a [Value],
    by_id: HashMap<String, usize>,
    graph: bool,
}

impl<'a> WorkflowPath<'a> {
    pub(super) fn new(workflow: &'a Value) -> Self {
        let nodes = workflow.get("nodes").and_then(Value::as_array);
        let graph = nodes.is_some_and(|nodes| !nodes.is_empty());
        let steps = if graph {
            nodes
        } else {
            workflow.get("steps").and_then(Value::as_array)
        }
        .map(Vec::as_slice)
        .unwrap_or_default();
        let by_id = steps
            .iter()
            .enumerate()
            .map(|(index, step)| (step_id(step), index))
            .collect();
        Self {
            steps,
            by_id,
            graph,
        }
    }

    pub(super) fn entry(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|step| self.graph && step_kind(step) == "trigger")
            .or_else(|| (!self.steps.is_empty()).then_some(0))
    }

    pub(super) fn index_by_id(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub(super) fn next(&self, index: usize, branch: Option<bool>) -> Option<usize> {
        if !self.graph {
            return (index + 1 < self.steps.len()).then_some(index + 1);
        }
        let step = &self.steps[index];
        let target = match branch {
            Some(branch) => step
                .get("branches")?
                .get(if branch { "true" } else { "false" }),
            None => step.get("next"),
        };
        self.index_by_id(target?.as_str()?)
    }
}

pub(super) fn remember_result(context: &mut serde_json::Map<String, Value>, result: &Value) {
    if let (Some(id), Some(value)) = (
        result.get("node").and_then(Value::as_str),
        result.get("result").filter(|value| !value.is_null()),
    ) {
        context.insert(id.to_string(), value.clone());
    }
}

pub(super) fn evaluate_condition(step: &Value, context: &serde_json::Map<String, Value>) -> bool {
    let config = &step["config"];
    let left = config
        .get("left")
        .and_then(Value::as_str)
        .and_then(|key| context.get(key))
        .or_else(|| config.get("left_value"));
    let Some(left) = left else {
        return false;
    };
    let right = &config["right"];
    let numeric = |value: &Value| {
        value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())
    };
    match config.get("op").and_then(Value::as_str).unwrap_or("truthy") {
        "==" => left == right,
        "!=" => left != right,
        ">" | "<" | ">=" | "<=" => {
            numeric(left)
                .zip(numeric(right))
                .is_some_and(|(left, right)| match config["op"].as_str() {
                    Some(">") => left > right,
                    Some("<") => left < right,
                    Some(">=") => left >= right,
                    _ => left <= right,
                })
        }
        "contains" => match left {
            Value::String(text) => right.as_str().is_some_and(|right| text.contains(right)),
            Value::Array(items) => items.contains(right),
            Value::Object(items) => right
                .as_str()
                .is_some_and(|right| items.contains_key(right)),
            _ => false,
        },
        "truthy" => match left {
            Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
            Value::String(value) => !value.is_empty(),
            Value::Array(value) => !value.is_empty(),
            Value::Object(value) => !value.is_empty(),
        },
        _ => false,
    }
}

pub(super) fn step_id(step: &Value) -> String {
    step.get("id")
        .or_else(|| step.get("node"))
        .and_then(Value::as_str)
        .unwrap_or("step")
        .to_string()
}

pub(super) fn step_kind(step: &Value) -> String {
    step.get("type")
        .or_else(|| step.get("action"))
        .or_else(|| step.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string()
}

pub(super) fn requires_approval(step: &Value) -> bool {
    let kind = step_kind(step);
    if kind == "approval" {
        return true;
    }
    let config = step.get("config").cloned().unwrap_or(json!({}));
    config.get("requires_approval").and_then(Value::as_bool) == Some(true)
        || config.get("await_approval").and_then(Value::as_bool) == Some(true)
        || step.get("requires_approval").and_then(Value::as_bool) == Some(true)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_step(
    step: &Value,
    kind: &str,
    inputs: &Value,
    tools: Option<&ToolContext<'_>>,
    data_dir: Option<&Path>,
    scope: &str,
    user_email: Option<&str>,
    store: &WorkflowStore,
) -> Value {
    let config = step.get("config").cloned().unwrap_or(json!({}));
    match kind {
        "trigger" => json!({
            "status": "ok",
            "detail": "trigger already fired for this run",
        }),
        "tool" => execute_tool(step, &config, inputs, tools),
        "notification" => execute_notification(step, &config, scope, store),
        "graph" => execute_graph(step, &config, data_dir, scope, user_email),
        "output" => execute_output(step, &config, scope, store),
        other => json!({
            "status": "manual",
            "detail": format!("no native executor for step kind '{other}'"),
        }),
    }
}

#[cfg(test)]
#[path = "executor_tests.rs"]
mod tests;
