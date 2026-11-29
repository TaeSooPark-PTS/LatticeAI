use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::fs_read::{children, walk_files};
use super::{int_arg, str_arg, ReadContext};
use crate::tools::sandbox::{ToolError, MAX_FILE_BYTES};
use crate::tools::vault::{scope_root, KNOWLEDGE_FOLDERS};

pub(super) fn scope_root_for(ctx: &ReadContext) -> Result<PathBuf, ToolError> {
    let workspace = ctx
        .workspace_id
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_string();
    let user = ctx
        .user_email
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match (workspace.is_empty(), user.is_empty()) {
        (true, true) => Ok(ctx.brain_dir.clone()),
        (false, false) => Ok(scope_root(&ctx.brain_dir, &workspace, &user)),
        _ => Err(ToolError::tool(
            "Knowledge tools require both workspace_id and user_email.",
        )),
    }
}

fn markdown_under(root: &Path) -> Result<Vec<PathBuf>, ToolError> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    walk_files(root, false, &mut files)?;
    let mut paths: Vec<PathBuf> = files
        .into_iter()
        .filter(|f| {
            f.path.extension().is_some_and(|e| e == "md") && f.size.unwrap_or(0) <= MAX_FILE_BYTES
        })
        .map(|f| f.path)
        .collect();
    paths.sort();
    Ok(paths)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn search(root: &Path, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let query = str_arg(args, "query", "");
    if query.is_empty() {
        return Err(ToolError::tool("Query is required."));
    }
    let max_results = int_arg(args, "max_results", 5).clamp(1, 20) as usize;
    let needle = query.to_lowercase();
    let mut results = Vec::new();
    for path in markdown_under(root)? {
        if results.len() >= max_results {
            break;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if content.to_lowercase().contains(&needle) || name.contains(&needle) {
            results.push(json!({
                "path": path.display().to_string(),
                "relative_path": relative(root, &path),
                "preview": content.chars().take(500).collect::<String>(),
            }));
        }
    }
    Ok(json!({"query": query, "results": results}))
}

fn tree(root: &Path) -> Result<Value, ToolError> {
    let mut entries = Vec::new();
    for folder in KNOWLEDGE_FOLDERS {
        for path in markdown_under(&root.join(folder))? {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            entries.push(
                json!({"folder": folder, "relative_path": relative(root, &path), "size": size}),
            );
        }
    }
    Ok(json!({"root": root.display().to_string(), "entries": entries}))
}

pub(super) fn run(root: &Path, tool: &str, args: &Map<String, Value>) -> Result<Value, ToolError> {
    if root.exists() && children(root).is_err() {
        return Err(ToolError::tool("Knowledge garden is not readable."));
    }
    match tool {
        "knowledge_search" => search(root, args),
        "obsidian_search" => {
            let mut result = search(root, args)?;
            result["vault_root"] = json!(root.display().to_string());
            Ok(result)
        }
        _ => tree(root),
    }
}
