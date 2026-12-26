use std::sync::Arc;

use lattice_agent::kernel::governor::{
    classify_tool_call, Classification, CHANGE_ADDITIVE, CHANGE_DESTRUCTIVE, CHANGE_EXEC,
    CHANGE_MUTATION,
};
use lattice_agent::kernel::policy::ToolPolicy;
use lattice_agent::surface::worker::ToolOutcome;
use lattice_agent::tools::catalog::{ArgKind, CatalogEntry};
use lattice_agent::tools::native_readonly;
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeCall, NativeTools, ToolHost};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{
    ActionKind, ActionRequest, ApprovalBroker, ApprovalOutcome, AutonomyMode, ProcessRole,
    RiskLevel,
};
use lattice_harness_api::tool::{
    ResourceClaim, SideEffect, Tool, ToolDescriptor, ToolInvocation, ToolOutput,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Map, Value};

pub const PATH_ARGUMENTS: [&str; 6] = ["path", "filename", "file", "directory", "dir", "root"];

pub const WEB_TOOLS: [&str; 2] = ["web_fetch", "web_search"];

pub fn tool_policy(name: &str) -> ToolPolicy {
    if native_readonly::is_readonly(name) {
        ToolPolicy::read_only()
    } else {
        ToolPolicy::default()
    }
}

pub fn risk_of(classification: &Classification) -> RiskLevel {
    match classification.change_class.as_str() {
        CHANGE_DESTRUCTIVE => RiskLevel::Destructive,
        CHANGE_MUTATION => RiskLevel::Mutation,
        CHANGE_EXEC => RiskLevel::Exec,
        CHANGE_ADDITIVE => RiskLevel::Additive,
        _ => RiskLevel::ReadOnly,
    }
}

fn strictness(risk: RiskLevel) -> u8 {
    match risk {
        RiskLevel::ReadOnly => 0,
        RiskLevel::Additive => 1,
        RiskLevel::Exec => 2,
        RiskLevel::External => 3,
        RiskLevel::Mutation => 4,
        RiskLevel::Destructive => 5,
    }
}

pub fn declared_risk(name: &str) -> RiskLevel {
    if WEB_TOOLS.contains(&name) {
        return RiskLevel::External;
    }
    risk_of(&classify_tool_call(
        name,
        &Map::new(),
        &tool_policy(name),
        &|_| false,
    ))
}

fn side_effect(name: &str, risk: RiskLevel) -> SideEffect {
    if WEB_TOOLS.contains(&name) {
        return SideEffect::NetworkRead;
    }
    match risk {
        RiskLevel::ReadOnly => SideEffect::None,
        RiskLevel::Exec => SideEffect::ProcessExec,
        RiskLevel::External => SideEffect::ExternalWrite,
        RiskLevel::Additive | RiskLevel::Mutation | RiskLevel::Destructive => {
            SideEffect::WorkspaceWrite
        }
    }
}

pub fn parameters(entry: &CatalogEntry) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for spec in &entry.required {
        let mut property = json!({"type": "string", "description": spec.hint});
        if spec.kind == ArgKind::Text {
            property["format"] = json!("multiline");
        }
        if let Some(default) = &spec.default {
            property["default"] = json!(default);
        } else {
            required.push(json!(spec.name));
        }
        properties.insert(spec.name.clone(), property);
    }
    json!({"type": "object", "properties": properties, "required": required})
}

pub fn path_claims(workspace: &Workspace, arguments: &Value, writes: bool) -> ResourceClaim {
    let mut claim = ResourceClaim::default();
    let Some(object) = arguments.as_object() else {
        return claim;
    };
    for key in PATH_ARGUMENTS {
        if let Some(raw) = object.get(key).and_then(Value::as_str) {
            let resolved = workspace
                .resolve(raw)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| raw.to_string());
            if writes {
                claim.writes.push(resolved);
            } else {
                claim.reads.push(resolved);
            }
        }
    }
    claim
}

pub fn render_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

pub struct NativeTool {
    entry: CatalogEntry,
    tools: Arc<NativeTools>,
    scope: CallScope,
    approvals: Option<Arc<dyn ApprovalBroker>>,
    autonomy: AutonomyMode,
}

impl NativeTool {
    pub fn new(
        entry: CatalogEntry,
        tools: Arc<NativeTools>,
        scope: CallScope,
        approvals: Option<Arc<dyn ApprovalBroker>>,
        autonomy: AutonomyMode,
    ) -> Self {
        Self {
            entry,
            tools,
            scope,
            approvals,
            autonomy,
        }
    }

    fn classify(&self, args: &Map<String, Value>) -> RiskLevel {
        let workspace = self.tools.workspace().clone();
        let exists = move |path: &str| workspace.resolve(path).is_ok_and(|path| path.exists());
        risk_of(&classify_tool_call(
            &self.entry.name,
            args,
            &tool_policy(&self.entry.name),
            &exists,
        ))
    }

    async fn escalate(
        &self,
        run_id: &RunId,
        risk: RiskLevel,
        arguments: &Value,
    ) -> HarnessResult<()> {
        let request = ActionRequest::new(
            ProcessRole::Orchestrator,
            self.autonomy,
            ActionKind::ToolCall {
                tool: self.entry.name.clone(),
                risk,
            },
        )
        .for_run(run_id.clone())
        .with_context(json!({"arguments": arguments}));
        let reason = format!(
            "{} targets existing content and must be reviewed",
            self.entry.name
        );
        let Some(broker) = &self.approvals else {
            return Err(HarnessError::ApprovalRequired {
                action: self.entry.name.clone(),
                reason,
            });
        };
        match broker.request(&request, &reason).await? {
            ApprovalOutcome::Approved => Ok(()),
            ApprovalOutcome::Rejected { reason } => {
                Err(HarnessError::denied(self.entry.name.clone(), reason))
            }
            ApprovalOutcome::Staged { proposal_id } => Err(HarnessError::ApprovalRequired {
                action: self.entry.name.clone(),
                reason: format!("staged for review as proposal {proposal_id}"),
            }),
        }
    }
}

pub fn native_descriptor(entry: &CatalogEntry) -> ToolDescriptor {
    let risk = declared_risk(&entry.name);
    ToolDescriptor {
        name: entry.name.clone(),
        summary: entry.summary.clone(),
        parameters: parameters(entry),
        risk,
        side_effect: side_effect(&entry.name, risk),
        idempotent: risk == RiskLevel::ReadOnly,
        parallel_safe: risk == RiskLevel::ReadOnly,
        timeout_ms: 60_000,
        max_output_tokens: 2_048,
        owner: ProcessRole::Orchestrator,
        tags: vec!["native".to_string()],
    }
}

impl Tool for NativeTool {
    fn descriptor(&self) -> ToolDescriptor {
        native_descriptor(&self.entry)
    }

    fn claims(&self, arguments: &Value) -> ResourceClaim {
        let writes = declared_risk(&self.entry.name) != RiskLevel::ReadOnly;
        path_claims(self.tools.workspace(), arguments, writes)
    }

    fn invoke<'a>(
        &'a self,
        invocation: ToolInvocation,
    ) -> BoxFuture<'a, HarnessResult<ToolOutput>> {
        Box::pin(async move {
            let args = invocation
                .arguments
                .as_object()
                .cloned()
                .unwrap_or_default();
            let declared = declared_risk(&self.entry.name);
            let actual = self.classify(&args);
            if strictness(actual) > strictness(declared) {
                self.escalate(&invocation.run_id, actual, &invocation.arguments)
                    .await?;
            }
            let policy = tool_policy(&self.entry.name);
            let outcome = self
                .tools
                .execute(NativeCall {
                    tool: &self.entry.name,
                    args: &args,
                    policy: &policy,
                    scope: &self.scope,
                    origin: lattice_auth::TrustLabel::default(),
                })
                .await;
            match outcome {
                ToolOutcome::Result(value) => {
                    let mut output =
                        ToolOutput::text(invocation.call_id.clone(), render_value(&value));
                    output.structured = Some(value);
                    Ok(output)
                }
                ToolOutcome::Error(message) => {
                    Err(HarnessError::tool(self.entry.name.clone(), message, false))
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governor_classes_map_onto_harness_risk_levels() {
        assert_eq!(declared_risk("read_file"), RiskLevel::ReadOnly);
        assert_eq!(declared_risk("edit_file"), RiskLevel::Mutation);
        assert_eq!(declared_risk("write_file"), RiskLevel::Additive);
        assert_eq!(declared_risk("web_fetch"), RiskLevel::External);
        assert!(strictness(RiskLevel::Mutation) > strictness(RiskLevel::Additive));
    }

    #[test]
    fn path_arguments_become_resource_claims_inside_the_workspace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path()).expect("workspace");
        let claim = path_claims(&workspace, &json!({"path": "notes.md", "n": 1}), true);
        assert_eq!(claim.writes.len(), 1);
        assert!(claim.writes[0].ends_with("notes.md"));
        assert!(claim.reads.is_empty());
        let read = path_claims(&workspace, &json!({"directory": "src"}), false);
        assert_eq!(read.reads.len(), 1);
        assert!(path_claims(&workspace, &json!("x"), false).reads.is_empty());
    }
}
