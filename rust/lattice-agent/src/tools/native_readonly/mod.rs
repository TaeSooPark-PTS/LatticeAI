mod bridge;
mod document_read;
mod fs_read;
pub mod git_read;
mod knowledge_read;
mod network_read;
mod screenshot;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::tools::code_index::{self, CodeIndex};
use crate::tools::formats::DocumentFormats;
use crate::tools::host::CallScope;
use crate::tools::sandbox::{ToolError, Workspace};
use crate::tools::sources::{listing, SourceBook};

pub use bridge::{bridge_act, bridge_configured, pointer_payload};
pub(crate) use document_read::read_document;
pub use document_read::DOCUMENT_MAX_READ_BYTES;
pub use screenshot::computer_screenshot;

pub const READONLY_TOOLS: [&str; 27] = [
    "chrome_status",
    "code_impact",
    "code_usages",
    "computer_screenshot",
    "computer_status",
    "computer_use_status",
    "desktop_bridge_status",
    "git_diff",
    "git_log",
    "git_show",
    "git_status",
    "grep",
    "inspect_html",
    "knowledge_search",
    "knowledge_tree",
    "list_dir",
    "local_list",
    "local_read",
    "network_status",
    "obsidian_search",
    "obsidian_tree",
    "preview_url",
    "read_document",
    "read_file",
    "search_files",
    "todo_read",
    "workspace_tree",
];

pub fn is_readonly(tool: &str) -> bool {
    READONLY_TOOLS.binary_search(&tool).is_ok()
}

pub fn runs_natively(tool: &str) -> bool {
    match tool {
        "computer_status" => bridge_configured(),
        "computer_screenshot" => true,
        other => is_readonly(other),
    }
}

#[derive(Debug, Clone)]
pub struct ReadContext {
    pub workspace: Workspace,
    pub brain_dir: PathBuf,
    pub user_email: Option<String>,
    pub workspace_id: Option<String>,
    pub formats: Option<Arc<dyn DocumentFormats>>,
    pub sources: Option<Arc<dyn SourceBook>>,
    pub code: Arc<CodeIndex>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReadOutcome {
    Done(Value),
    Unsupported(String),
}

pub(crate) fn int_arg(args: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match args.get(key) {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|v| v as i64))
            .unwrap_or(default),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        Some(Value::Bool(flag)) => i64::from(*flag),
        _ => default,
    }
}

pub(crate) fn bool_arg(args: &Map<String, Value>, key: &str, default: bool) -> bool {
    match args.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|v| v != 0.0),
        _ => default,
    }
}

pub(crate) fn str_arg(args: &Map<String, Value>, key: &str, default: &str) -> String {
    match args.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => default.to_string(),
        Some(other) => lattice_base::pystr::py_str(other),
    }
}

async fn blocking<F>(work: F) -> Result<Value, ToolError>
where
    F: FnOnce() -> Result<Value, ToolError> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|join| ToolError::tool(format!("native read-only tool failed: {join}")))?
}

pub async fn dispatch(
    ctx: &ReadContext,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<ReadOutcome, ToolError> {
    let workspace = ctx.workspace.clone();
    let owned = args.clone();
    let value = match tool {
        "list_dir" => blocking(move || fs_read::list_dir(&workspace, &owned)).await?,
        "workspace_tree" => blocking(move || fs_read::workspace_tree(&workspace, &owned)).await?,
        "read_file" => blocking(move || fs_read::read_file(&workspace, &owned)).await?,
        "grep" => blocking(move || fs_read::grep(&workspace, &owned)).await?,
        "search_files" => blocking(move || fs_read::search_files(&workspace, &owned)).await?,
        "todo_read" => blocking(move || fs_read::todo_read(&workspace)).await?,
        "inspect_html" => blocking(move || fs_read::inspect_html(&workspace, &owned)).await?,
        "preview_url" => blocking(move || fs_read::preview_url(&workspace, &owned)).await?,
        "git_status" | "git_diff" | "git_log" | "git_show" => {
            git_read::run(&ctx.workspace, tool, args).await?
        }
        "knowledge_search" | "obsidian_search" | "knowledge_tree" | "obsidian_tree" => {
            let root = knowledge_read::scope_root_for(ctx)?;
            let name = tool.to_string();
            let sources = ctx.sources.clone().filter(|_| tool == "knowledge_search");
            let scope = CallScope {
                user_email: ctx.user_email.clone(),
                workspace_id: ctx.workspace_id.clone(),
            };
            blocking(move || {
                let mut found = knowledge_read::run(&root, &name, &owned)?;
                if let Some(book) = sources {
                    let query = str_arg(&owned, "query", "");
                    found["sources"] = listing(book.as_ref(), &query, &scope)?;
                }
                Ok(found)
            })
            .await?
        }
        "code_impact" | "code_usages" => code_index::run(&ctx.code, &workspace, tool, args).await?,
        "read_document" => {
            let formats = ctx.formats.clone();
            return blocking(move || {
                document_read::read_document(&workspace, formats.as_deref(), &owned)
            })
            .await
            .map(|value| match value {
                Value::Null => ReadOutcome::Unsupported(
                    "read_document cannot read this format natively".into(),
                ),
                other => ReadOutcome::Done(other),
            });
        }
        "local_list" => blocking(move || document_read::local_list(&workspace, &owned)).await?,
        "local_read" => blocking(move || document_read::local_read(&workspace, &owned)).await?,
        "desktop_bridge_status" | "chrome_status" | "computer_use_status" => {
            network_read::desktop_bridge_status()
        }
        "network_status" => network_read::network_status().await,
        "computer_screenshot" => screenshot::computer_screenshot().await?,
        "computer_status" => screenshot::computer_status().await?,
        other => {
            return Err(ToolError::tool(format!(
                "{other} is not a native read-only tool"
            )))
        }
    };
    Ok(ReadOutcome::Done(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_read_only_table_is_sorted_and_unique() {
        let mut sorted = READONLY_TOOLS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, READONLY_TOOLS.to_vec());
        assert_eq!(READONLY_TOOLS.len(), 27);
        assert!(is_readonly("read_file"));
        assert!(!is_readonly("write_file"));
    }

    #[test]
    fn argument_helpers_accept_loose_model_output() {
        let args = serde_json::json!({"n": "7", "f": 2.9, "b": "yes", "s": 3, "z": null});
        let args = args.as_object().unwrap();
        assert_eq!(int_arg(args, "n", 0), 7);
        assert_eq!(int_arg(args, "f", 0), 2);
        assert_eq!(int_arg(args, "missing", 5), 5);
        assert!(bool_arg(args, "b", false));
        assert!(!bool_arg(args, "missing", false));
        assert_eq!(str_arg(args, "s", ""), "3");
        assert_eq!(str_arg(args, "z", "d"), "d");
    }
}
