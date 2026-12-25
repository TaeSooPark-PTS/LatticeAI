use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_agent::seam::worker::ToolOutcome;
use lattice_agent::tools::catalog::{ArgSpec, CatalogEntry, EntryKind, ToolCatalog};
use lattice_agent::tools::{CallScope, ToolFuture};
use lattice_platform::workspace::skills::scan_installed_skills;
use serde_json::{json, Map, Value};

pub const MCP_TOOLS: &[(&str, &str, &str)] = &[
    ("list_dir", "path", "list a directory in the workspace"),
    ("read_file", "path", "read a workspace file"),
    ("workspace_tree", "path", "show the workspace tree"),
    ("grep", "pattern", "search the workspace for text"),
    (
        "knowledge_search",
        "query",
        "search the knowledge garden for notes",
    ),
    ("knowledge_tree", "", "list the knowledge garden's notes"),
    ("git_status", "", "read-only git status in the workspace"),
];

#[derive(Debug, Clone)]
pub struct PlatformCatalog {
    skills_dir: PathBuf,
    extra_dirs: Vec<PathBuf>,
}

impl PlatformCatalog {
    pub fn new(skills_dir: impl Into<PathBuf>) -> Self {
        Self {
            skills_dir: skills_dir.into(),
            extra_dirs: Vec::new(),
        }
    }

    pub fn with_extra_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.extra_dirs.push(dir.into());
        self
    }

    pub fn skills_dir(&self) -> &Path {
        &self.skills_dir
    }

    fn installed(&self) -> Vec<lattice_platform::workspace::skills::InstalledSkill> {
        scan_all(&self.skills_dir, &self.extra_dirs)
    }

    fn skill_entries(&self) -> Vec<CatalogEntry> {
        self.installed()
            .into_iter()
            .map(|skill| CatalogEntry {
                name: format!(
                    "{}{}",
                    lattice_agent::tools::catalog::SKILL_PREFIX,
                    skill.name
                ),
                kind: EntryKind::Skill,
                summary: first_line(&skill.description),
                required: Vec::new(),
            })
            .collect()
    }
}

fn scan_all(
    primary: &Path,
    extra: &[PathBuf],
) -> Vec<lattice_platform::workspace::skills::InstalledSkill> {
    let mut found = scan_installed_skills(primary);
    for dir in extra {
        for skill in scan_installed_skills(dir) {
            if !found.iter().any(|known| known.name == skill.name) {
                found.push(skill);
            }
        }
    }
    found
}

fn identity_from_scope(scope: &CallScope) -> lattice_auth::Identity {
    match scope.user_email.as_deref() {
        Some(email) if !email.is_empty() && email != "local" => lattice_auth::Identity {
            email: email.to_string(),
            role: "user".into(),
        },
        _ => lattice_auth::Identity::local_owner(),
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= 100 {
        return line.to_string();
    }
    let short: String = line.chars().take(100).collect();
    format!("{short}…")
}

impl ToolCatalog for PlatformCatalog {
    fn entries(&self) -> Vec<CatalogEntry> {
        let mut entries: Vec<CatalogEntry> = lattice_platform_agent::toolsurface::mcp::NATIVE_TOOLS
            .iter()
            .filter(|tool| MCP_TOOLS.iter().any(|(name, _, _)| *name == tool.name))
            .map(|tool| {
                let schema = tool.input_schema_value();
                let required = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|key| {
                        ArgSpec::line(
                            key,
                            schema["properties"][key]["description"]
                                .as_str()
                                .unwrap_or(tool.description),
                        )
                    })
                    .collect();
                CatalogEntry {
                    name: format!("{}{}", lattice_agent::tools::catalog::MCP_PREFIX, tool.name),
                    kind: EntryKind::Mcp,
                    summary: tool.description.into(),
                    required,
                }
            })
            .collect();
        entries.extend(self.skill_entries());
        entries
    }

    fn execute<'a>(
        &'a self,
        name: &'a str,
        args: &'a Map<String, Value>,
        scope: &'a CallScope,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            let role = identity_from_scope(scope).role;
            if let Err(error) =
                lattice_agent::tools::authorize::check_organization(name, scope, &role).await
            {
                return ToolOutcome::Error(error.message);
            }
            let Some(skill_name) = name.strip_prefix(lattice_agent::tools::catalog::SKILL_PREFIX)
            else {
                let identity = identity_from_scope(scope);
                return match lattice_platform_agent::toolsurface::mcp::dispatch_for_agent(
                    None,
                    &self.skills_dir,
                    &identity,
                    name,
                    &Value::Object(args.clone()),
                ) {
                    Ok(result) => ToolOutcome::Result(result),
                    Err(error) => ToolOutcome::Error(error.to_string()),
                };
            };
            let dir = self.skills_dir.clone();
            let extra = self.extra_dirs.clone();
            let wanted = skill_name.to_string();
            let found = tokio::task::spawn_blocking(move || {
                scan_all(&dir, &extra)
                    .into_iter()
                    .find(|skill| skill.name == wanted)
            })
            .await
            .ok()
            .flatten();
            match found {
                Some(skill) => {
                    let mut result = json!({
                        "kind": "skill",
                        "name": skill.name,
                        "description": skill.description,
                        "text": skill.body,
                        "note": "A skill is guidance, not an executable. Follow these instructions \
                                 with the run's own tools.",
                    });
                    if let Some(origin) = skill.task_spec {
                        result["task_spec"] = origin;
                    }
                    ToolOutcome::Result(result)
                }
                None => ToolOutcome::Error(format!(
                    "Skill '{skill_name}' is not installed on this machine."
                )),
            }
        })
    }
}

pub fn skills_dir_for(auth: Arc<lattice_auth::AuthState>, data_dir: &Path) -> PathBuf {
    lattice_platform_agent::toolsurface::mcp::McpState::new(auth, data_dir).skills_dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_agent::tools::catalog::{resolve, Resolved};

    fn scope() -> CallScope {
        CallScope::default()
    }

    #[test]
    fn taught_task_skills_join_the_catalog_without_shadowing_installed_ones() {
        let installed = tempfile::tempdir().expect("installed");
        let taught = tempfile::tempdir().expect("taught");
        for (root, name, description) in [
            (installed.path(), "code_review", "Review code."),
            (
                taught.path(),
                "task_handoff_abc123",
                "Handoff (taught task).",
            ),
            (taught.path(), "code_review", "Shadow attempt."),
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(&path).expect("dir");
            std::fs::write(
                path.join("SKILL.md"),
                format!("name: {name}\ndescription: {description}\n\nBody.\n"),
            )
            .expect("skill");
        }
        let catalog = PlatformCatalog::new(installed.path()).with_extra_dir(taught.path());
        let entries = catalog.entries();
        let review: Vec<&CatalogEntry> = entries
            .iter()
            .filter(|entry| entry.name == "skill.code_review")
            .collect();
        assert_eq!(review.len(), 1);
        assert_eq!(review[0].summary, "Review code.");
        assert!(entries
            .iter()
            .any(|entry| entry.name == "skill.task_handoff_abc123"));
    }

    #[test]
    fn every_published_mcp_tool_is_a_governed_tool_of_the_run() {
        let table = super::super::agent_bind::product_policy_table();
        for (name, _, _) in MCP_TOOLS {
            assert!(
                table.tools.contains_key(*name),
                "mcp.{name} is offered but the run does not govern {name}"
            );
            let qualified = format!("mcp.{name}");
            assert_eq!(
                resolve(&qualified, |bare| table.tools.contains_key(bare)),
                Resolved::Native(name),
                "mcp.{name} must take the kernel's gate chain"
            );
            let policy = &table.tools[*name];
            assert_eq!(policy.risk, "read", "the MCP surface is read-only: {name}");
        }
        assert_eq!(MCP_TOOLS.len(), 7);
    }

    #[test]
    fn a_skill_directory_becomes_menu_rows_named_as_mcp_names_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, description) in [
            ("code_review", "Review code for defects."),
            ("file_edit", "Edit files carefully."),
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(&path).expect("dir");
            std::fs::write(
                path.join("SKILL.md"),
                format!("name: {name}\ndescription: {description}\n\nBody here.\n"),
            )
            .expect("skill");
        }
        std::fs::create_dir_all(dir.path().join("not-a-skill")).expect("dir");

        let catalog = PlatformCatalog::new(dir.path());
        let entries = catalog.entries();
        let skills: Vec<&CatalogEntry> = entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Skill)
            .collect();
        assert_eq!(skills.len(), 2, "{entries:?}");
        assert_eq!(skills[0].name, "skill.code_review");
        assert_eq!(skills[0].summary, "Review code for defects.");
        assert!(
            skills[0].required.is_empty(),
            "a skill is guidance; there is nothing to ask for"
        );
        let read = entries
            .iter()
            .find(|entry| entry.name == "mcp.read_file")
            .expect("mcp.read_file");
        assert_eq!(read.kind, EntryKind::Mcp);
        assert_eq!(read.signature(), "mcp.read_file{path}");
        let status = entries
            .iter()
            .find(|entry| entry.name == "mcp.git_status")
            .expect("mcp.git_status");
        assert!(status.required.is_empty(), "no argument, none invented");
    }

    #[tokio::test]
    async fn choosing_a_skill_returns_its_instructions_and_says_what_it_is() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("file_edit");
        std::fs::create_dir_all(&path).expect("dir");
        std::fs::write(
            path.join("SKILL.md"),
            "description: Edit carefully.\n\nAlways read before you edit.\n",
        )
        .expect("skill");

        let catalog = PlatformCatalog::new(dir.path());
        let outcome = catalog
            .execute("skill.file_edit", &Map::new(), &scope())
            .await;
        match outcome {
            ToolOutcome::Result(result) => {
                assert_eq!(result["kind"], json!("skill"));
                assert!(result["text"]
                    .as_str()
                    .expect("text")
                    .contains("Always read before you edit"));
                assert!(result["note"]
                    .as_str()
                    .expect("note")
                    .contains("guidance, not an executable"));
            }
            other => panic!("expected the skill body, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_uninstalled_skill_refuses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let catalog = PlatformCatalog::new(dir.path());
        match catalog.execute("skill.nope", &Map::new(), &scope()).await {
            ToolOutcome::Error(message) => assert!(message.contains("not installed"), "{message}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_mcp_name_not_in_the_run_policy_table_still_hits_mcp_governance() {
        let dir = tempfile::tempdir().expect("tempdir");
        let catalog = PlatformCatalog::new(dir.path());
        let member = CallScope {
            user_email: Some("member@example.com".into()),
            workspace_id: None,
        };
        let mut args = Map::new();
        args.insert("query".into(), json!("notes"));
        match catalog
            .execute("mcp.knowledge_search", &args, &member)
            .await
        {
            ToolOutcome::Error(message) => {
                assert!(
                    message.contains("명시 승인이 필요"),
                    "governance refusal must surface as a tool error: {message}"
                );
                assert!(
                    !message.contains("second governance check"),
                    "the stub refusal is gone: {message}"
                );
            }
            other => panic!("must not bypass MCP governance: {other:?}"),
        }
        match catalog
            .execute("mcp.some_future_server", &Map::new(), &scope())
            .await
        {
            ToolOutcome::Error(message) => {
                assert!(
                    message.contains("unknown MCP tool"),
                    "an unknown name is a tool error, not a run: {message}"
                );
            }
            other => panic!("an unknown name must never run: {other:?}"),
        }
    }

    #[test]
    fn a_long_description_is_shortened_to_one_menu_line() {
        assert_eq!(first_line("one\ntwo"), "one");
        assert_eq!(first_line("  padded  "), "padded");
        let long = "x".repeat(200);
        let shortened = first_line(&long);
        assert!(shortened.ends_with('…'));
        assert_eq!(shortened.chars().count(), 101);
    }
}
