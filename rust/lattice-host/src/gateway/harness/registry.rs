use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use lattice_agent::tools::catalog::native_entries;
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{CallScope, NativeTools, ToolConfig};
use lattice_harness_api::security::{ApprovalBroker, AutonomyMode};
use lattice_harness_api::tool::{Tool, ToolDescriptor, ToolMatch, ToolRegistry};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use super::native::NativeTool;
use super::role_tools::{RoleTool, RoleToolKind};
use super::HarnessRuntime;

pub const EXCLUDED_NATIVE_TOOLS: [&str; 11] = [
    "build_project",
    "computer_click",
    "computer_drag",
    "computer_key",
    "computer_move",
    "computer_open_app",
    "computer_open_url",
    "computer_scroll",
    "computer_type",
    "deploy_project",
    "run_command",
];

pub struct HarnessRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

pub struct RegistryContext {
    pub scope: CallScope,
    pub role: Option<String>,
    pub approvals: Option<Arc<dyn ApprovalBroker>>,
    pub autonomy: AutonomyMode,
}

fn tokens(text: &str) -> BTreeSet<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| token.len() > 2)
        .map(str::to_lowercase)
        .collect()
}

impl HarnessRegistry {
    pub fn from_tools(tools: Vec<Arc<dyn Tool>>) -> Self {
        let tools = tools
            .into_iter()
            .map(|tool| (tool.descriptor().name, tool))
            .collect();
        Self { tools }
    }

    pub fn build(runtime: &HarnessRuntime, context: RegistryContext) -> HarnessResult<Self> {
        let settings = runtime.settings();
        let workspace = Workspace::new(&settings.workspace_root).map_err(|error| {
            HarnessError::invalid(format!(
                "cannot use {} as the harness workspace: {error}",
                settings.workspace_root.display()
            ))
        })?;
        let mut config = ToolConfig::from_env().with_role(context.role.clone());
        config.brain_dir = settings.brain_dir.clone();
        let native = Arc::new(NativeTools::new(
            workspace,
            config,
            runtime.worker().clone(),
        ));
        let mut tools: Vec<Arc<dyn Tool>> = native_entries(&[])
            .into_iter()
            .filter(|entry| entry.name != "final")
            .filter(|entry| !EXCLUDED_NATIVE_TOOLS.contains(&entry.name.as_str()))
            .map(|entry| {
                Arc::new(NativeTool::new(
                    entry,
                    Arc::clone(&native),
                    context.scope.clone(),
                    context.approvals.clone(),
                    context.autonomy,
                )) as Arc<dyn Tool>
            })
            .collect();
        let registered: BTreeSet<String> =
            tools.iter().map(|tool| tool.descriptor().name).collect();
        let catalog: Arc<dyn lattice_agent::tools::catalog::ToolCatalog> = Arc::new(
            crate::gateway::agent_catalog::PlatformCatalog::new(runtime.skills_dir())
                .with_extra_dir(lattice_core::task_spec::skill::task_skills_dir(
                    runtime.data_dir(),
                )),
        );
        tools.extend(super::catalog_tools::catalog_tools(
            catalog,
            &context.scope,
            &registered,
        ));
        let root = settings.workspace_root.to_string_lossy().into_owned();
        for (kind, client) in [
            (RoleToolKind::SandboxExec, runtime.sandbox_client()),
            (RoleToolKind::ApplyPatch, runtime.sandbox_client()),
            (RoleToolKind::ComputerStep, runtime.computer_client()),
        ] {
            tools.push(Arc::new(RoleTool::new(
                kind,
                client,
                root.clone(),
                context.autonomy,
            )));
        }
        Ok(Self::from_tools(tools))
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }
}

impl ToolRegistry for HarnessRegistry {
    fn pinned(&self) -> Vec<ToolDescriptor> {
        self.tools.values().map(|tool| tool.descriptor()).collect()
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<ToolMatch>>> {
        Box::pin(async move {
            let wanted = tokens(query);
            let mut matches: Vec<ToolMatch> = self
                .tools
                .values()
                .map(|tool| tool.descriptor())
                .filter_map(|descriptor| {
                    let have = tokens(&format!("{} {}", descriptor.name, descriptor.summary));
                    let overlap = wanted.intersection(&have).count();
                    (overlap > 0).then(|| ToolMatch {
                        score: overlap as f32 / wanted.len().max(1) as f32,
                        descriptor,
                    })
                })
                .collect();
            matches.sort_by(|left, right| {
                right
                    .score
                    .partial_cmp(&left.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| left.descriptor.name.cmp(&right.descriptor.name))
            });
            matches.truncate(limit);
            Ok(matches)
        })
    }

    fn resolve(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).map(Arc::clone)
    }
}
