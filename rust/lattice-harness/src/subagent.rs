use std::collections::BTreeSet;
use std::sync::Arc;

use lattice_harness_api::eval::RunStatus;
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{ProcessRole, RiskLevel};
use lattice_harness_api::tool::{
    ResourceClaim, SideEffect, SubAgentBrief, SubAgentReport, SubAgentSpawner, Tool,
    ToolDescriptor, ToolInvocation, ToolMatch, ToolOutput, ToolRegistry,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use crate::compaction::fit_prefix;
use crate::orchestrator::{Orchestrator, OrchestratorConfig, OrchestratorDeps, TaskRequest};
use crate::runtime::CancelToken;

pub const DELEGATE_TOOL_NAME: &str = "delegate_exploration";

pub struct AllowlistRegistry {
    inner: Arc<dyn ToolRegistry>,
    allow: BTreeSet<String>,
}

impl AllowlistRegistry {
    pub fn new(inner: Arc<dyn ToolRegistry>, allow: impl IntoIterator<Item = String>) -> Self {
        let mut allow: BTreeSet<String> = allow.into_iter().collect();
        allow.remove(DELEGATE_TOOL_NAME);
        Self { inner, allow }
    }
}

impl ToolRegistry for AllowlistRegistry {
    fn pinned(&self) -> Vec<ToolDescriptor> {
        self.allow
            .iter()
            .filter_map(|name| self.inner.resolve(name))
            .map(|tool| tool.descriptor())
            .collect()
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<ToolMatch>>> {
        Box::pin(async move {
            let found = self.inner.search(query, limit).await?;
            Ok(found
                .into_iter()
                .filter(|candidate| self.allow.contains(&candidate.descriptor.name))
                .collect())
        })
    }

    fn resolve(&self, name: &str) -> Option<Arc<dyn Tool>> {
        if self.allow.contains(name) {
            self.inner.resolve(name)
        } else {
            None
        }
    }
}

pub struct SubAgentRunner {
    deps: OrchestratorDeps,
    config: OrchestratorConfig,
}

impl SubAgentRunner {
    pub fn new(deps: OrchestratorDeps, config: OrchestratorConfig) -> Self {
        Self { deps, config }
    }
}

impl SubAgentSpawner for SubAgentRunner {
    fn spawn<'a>(&'a self, brief: SubAgentBrief) -> BoxFuture<'a, HarnessResult<SubAgentReport>> {
        Box::pin(async move {
            let mut deps = self.deps.clone();
            deps.tools = Arc::new(AllowlistRegistry::new(
                Arc::clone(&self.deps.tools),
                brief.tool_allowlist.iter().cloned(),
            ));
            deps.memory = None;
            let mut config = self.config.clone();
            config.max_steps = brief.step_budget.max(1);
            config.verify = false;
            config.tool_search_limit = 0;
            let orchestrator = Orchestrator::new(deps, config);
            let mut request = TaskRequest::new(
                RunId::new(format!("{}-sub", brief.parent_run)),
                brief.objective.clone(),
            );
            request.workspace_root = brief.workspace_root.clone();
            let outcome = orchestrator.run(request, CancelToken::new()).await?;
            let summary = fit_prefix(
                &*self.deps.counter,
                &outcome.answer,
                brief.token_budget.max(64),
            )
            .to_string();
            let handles = outcome
                .tool_reports
                .iter()
                .filter_map(|report| report.output.as_ref())
                .flat_map(|output| output.handles.clone())
                .collect();
            Ok(SubAgentReport {
                summary,
                handles,
                tokens_used: outcome.usage.total(),
                steps: outcome.steps,
                success: outcome.status == RunStatus::Succeeded,
            })
        })
    }
}

pub struct DelegateTool {
    spawner: Arc<dyn SubAgentSpawner>,
    allowlist: Vec<String>,
    token_budget: u32,
    step_budget: u32,
}

impl DelegateTool {
    pub fn new(
        spawner: Arc<dyn SubAgentSpawner>,
        allowlist: Vec<String>,
        token_budget: u32,
        step_budget: u32,
    ) -> Self {
        Self {
            spawner,
            allowlist,
            token_budget,
            step_budget,
        }
    }
}

impl Tool for DelegateTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: DELEGATE_TOOL_NAME.to_string(),
            summary: "Hand a noisy read-only exploration or log analysis to an isolated helper and receive only its summary."
                .to_string(),
            parameters: json!({
                "type": "object",
                "required": ["objective"],
                "properties": {"objective": {"type": "string"}}
            }),
            risk: RiskLevel::ReadOnly,
            side_effect: SideEffect::None,
            idempotent: false,
            parallel_safe: true,
            timeout_ms: 300_000,
            max_output_tokens: self.token_budget,
            owner: ProcessRole::Orchestrator,
            tags: vec!["delegation".to_string()],
        }
    }

    fn claims(&self, _arguments: &Value) -> ResourceClaim {
        ResourceClaim::default()
    }

    fn invoke<'a>(
        &'a self,
        invocation: ToolInvocation,
    ) -> BoxFuture<'a, HarnessResult<ToolOutput>> {
        Box::pin(async move {
            let objective = invocation
                .arguments
                .get("objective")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|objective| !objective.is_empty())
                .ok_or_else(|| HarnessError::invalid("objective is required"))?
                .to_string();
            let report = self
                .spawner
                .spawn(SubAgentBrief {
                    parent_run: invocation.run_id.clone(),
                    objective,
                    tool_allowlist: self.allowlist.clone(),
                    token_budget: self.token_budget,
                    step_budget: self.step_budget,
                    workspace_root: invocation.workspace_root.clone(),
                })
                .await?;
            if !report.success && report.summary.trim().is_empty() {
                return Err(HarnessError::tool(
                    DELEGATE_TOOL_NAME,
                    "the helper finished without a result",
                    false,
                ));
            }
            let mut output = ToolOutput::text(invocation.call_id.clone(), report.summary);
            output.handles = report.handles;
            Ok(output)
        })
    }
}
