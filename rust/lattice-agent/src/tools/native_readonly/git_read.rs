use std::time::Duration;

use serde_json::{json, Map, Value};

use super::{int_arg, str_arg};
use crate::tools::command::ALLOWED_GIT_SUBCOMMANDS;
use crate::tools::exec::{sandbox_env, which};
use crate::tools::sandbox::{ToolError, Workspace, MAX_COMMAND_OUTPUT, MAX_COMMAND_SECONDS};

fn tail(text: &str) -> String {
    let count = text.chars().count();
    text.chars()
        .skip(count.saturating_sub(MAX_COMMAND_OUTPUT))
        .collect()
}

pub(super) fn plan(
    workspace: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Vec<String>, ToolError> {
    let argv: Vec<String> = match tool {
        "git_status" => vec!["status".into(), "--short".into()],
        "git_diff" => {
            let mut argv = vec!["diff".to_string(), "--".to_string()];
            let path = str_arg(args, "path", "");
            if !path.trim().is_empty() {
                argv.push(workspace.relative(&workspace.resolve(&path)?));
            }
            argv
        }
        "git_log" => {
            let count = int_arg(args, "max_count", 5).clamp(1, 20);
            vec![
                "log".into(),
                format!("--max-count={count}"),
                "--oneline".into(),
                "--decorate".into(),
            ]
        }
        "git_show" => {
            let revision = str_arg(args, "revision", "HEAD");
            if revision.starts_with('-')
                || ["..", ":", "/", "\\"].iter().any(|t| revision.contains(t))
            {
                return Err(ToolError::tool("Revision is not allowed."));
            }
            vec![
                "show".into(),
                "--stat".into(),
                "--oneline".into(),
                "--decorate".into(),
                revision,
            ]
        }
        other => {
            return Err(ToolError::tool(format!(
                "Git subcommand is not allowed: {other}"
            )))
        }
    };
    if !ALLOWED_GIT_SUBCOMMANDS.contains(&argv[0].as_str()) {
        return Err(ToolError::tool(format!(
            "Git subcommand is not allowed: {}",
            argv[0]
        )));
    }
    if argv.iter().any(|a| {
        ["git@", "http://", "https://", "ssh://"]
            .iter()
            .any(|p| a.starts_with(p))
    }) {
        return Err(ToolError::tool("Remote git targets are not allowed."));
    }
    Ok(argv)
}

pub async fn run(
    workspace: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let argv = plan(workspace, tool, args)?;
    let workdir = workspace.resolve(&str_arg(args, "cwd", "."))?;
    if !workdir.is_dir() {
        return Err(ToolError::tool("Working directory does not exist."));
    }
    let git =
        which("git").ok_or_else(|| ToolError::tool("git is not installed on this machine."))?;
    let mut command = tokio::process::Command::new(git);
    command
        .args(&argv)
        .current_dir(&workdir)
        .env_clear()
        .envs(sandbox_env(workspace.root(), None, None))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(MAX_COMMAND_SECONDS), command.output())
        .await
        .map_err(|_| {
            ToolError::tool(format!(
                "Git command timed out after {MAX_COMMAND_SECONDS} seconds."
            ))
        })?
        .map_err(|e| ToolError::tool(format!("git could not start: {e}")))?;
    Ok(json!({
        "command": format!("git {}", argv.join(" ")),
        "cwd": workspace.relative(&workdir),
        "returncode": output.status.code().unwrap_or(-1),
        "stdout": tail(&String::from_utf8_lossy(&output.stdout)),
        "stderr": tail(&String::from_utf8_lossy(&output.stderr)),
    }))
}
