use std::collections::BTreeSet;
use std::sync::Arc;

use lattice_agent::surface::worker::ToolOutcome;
use lattice_agent::tools::catalog::{CatalogEntry, ToolCatalog, MCP_PREFIX};
use lattice_agent::tools::CallScope;
use lattice_harness_api::security::{ProcessRole, RiskLevel};
use lattice_harness_api::tool::{
    ResourceClaim, SideEffect, Tool, ToolDescriptor, ToolInvocation, ToolOutput,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::harness_support::native::{parameters, render_value};

pub struct CatalogTool {
    entry: CatalogEntry,
    catalog: Arc<dyn ToolCatalog>,
    scope: CallScope,
}

impl CatalogTool {
    pub fn new(entry: CatalogEntry, catalog: Arc<dyn ToolCatalog>, scope: CallScope) -> Self {
        Self {
            entry,
            catalog,
            scope,
        }
    }
}

pub fn catalog_tools(
    catalog: &Arc<dyn ToolCatalog>,
    scope: &CallScope,
    registered: &BTreeSet<String>,
) -> Vec<Arc<dyn Tool>> {
    catalog
        .entries()
        .into_iter()
        .filter(|entry| !registered.contains(&entry.name))
        .filter(|entry| {
            entry
                .name
                .strip_prefix(MCP_PREFIX)
                .is_none_or(|bare| !registered.contains(bare))
        })
        .map(|entry| {
            Arc::new(CatalogTool::new(entry, Arc::clone(catalog), scope.clone())) as Arc<dyn Tool>
        })
        .collect()
}

impl Tool for CatalogTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: self.entry.name.clone(),
            summary: self.entry.summary.clone(),
            parameters: parameters(&self.entry),
            risk: RiskLevel::ReadOnly,
            side_effect: SideEffect::None,
            idempotent: true,
            parallel_safe: true,
            timeout_ms: 30_000,
            max_output_tokens: 2_048,
            owner: ProcessRole::Orchestrator,
            tags: vec![self.entry.kind.label().to_string()],
        }
    }

    fn claims(&self, _arguments: &serde_json::Value) -> ResourceClaim {
        ResourceClaim::default()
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
            match self
                .catalog
                .execute(&self.entry.name, &args, &self.scope)
                .await
            {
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
    use lattice_agent::tools::catalog::{ArgSpec, EntryKind};
    use lattice_agent::tools::ToolFuture;
    use lattice_harness_api::ids::{RunId, ToolCallId};
    use serde_json::{json, Map, Value};

    #[derive(Debug)]
    struct StubCatalog;

    impl ToolCatalog for StubCatalog {
        fn entries(&self) -> Vec<CatalogEntry> {
            vec![
                CatalogEntry {
                    name: "skill.handoff_table".into(),
                    kind: EntryKind::Skill,
                    summary: "Fill the handoff table.".into(),
                    required: Vec::<ArgSpec>::new(),
                },
                CatalogEntry {
                    name: "mcp.read_file".into(),
                    kind: EntryKind::Mcp,
                    summary: "Duplicate native tool".into(),
                    required: Vec::new(),
                },
                CatalogEntry {
                    name: "mcp.knowledge_search".into(),
                    kind: EntryKind::Mcp,
                    summary: "Search knowledge".into(),
                    required: Vec::new(),
                },
            ]
        }

        fn execute<'a>(
            &'a self,
            name: &'a str,
            _args: &'a Map<String, Value>,
            _scope: &'a CallScope,
        ) -> ToolFuture<'a> {
            Box::pin(async move {
                ToolOutcome::Result(json!({
                    "tool": name,
                    "body": "Owner is 미정 unless assigned."
                }))
            })
        }
    }

    #[tokio::test]
    async fn installed_skills_reach_the_harness_as_read_only_tools() {
        let catalog: Arc<dyn ToolCatalog> = Arc::new(StubCatalog);
        let registered: BTreeSet<String> = ["read_file".to_string()].into_iter().collect();
        let scope = CallScope {
            user_email: Some("a@x".into()),
            workspace_id: Some("team".into()),
        };
        let tools = catalog_tools(&catalog, &scope, &registered);
        let names: Vec<String> = tools.iter().map(|tool| tool.descriptor().name).collect();
        assert!(
            names.contains(&"skill.handoff_table".to_string()),
            "{names:?}"
        );
        assert!(!names.contains(&"mcp.read_file".to_string()), "{names:?}");
        assert!(
            names.contains(&"mcp.knowledge_search".to_string()),
            "{names:?}"
        );
        let skill = tools
            .iter()
            .find(|tool| tool.descriptor().name == "skill.handoff_table")
            .expect("skill tool");
        assert_eq!(skill.descriptor().risk, RiskLevel::ReadOnly);
        let output = skill
            .invoke(ToolInvocation {
                call_id: ToolCallId::new("c0"),
                tool: "skill.handoff_table".into(),
                arguments: json!({}),
                run_id: RunId::new("r"),
                node_id: None,
                workspace_root: None,
                deadline_ms: 0,
                attempt: 0,
            })
            .await
            .expect("invoke");
        assert!(output.content.contains("미정"), "{}", output.content);
    }
}
