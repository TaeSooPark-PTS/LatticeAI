use std::path::Path;
use std::time::Duration;

use lattice_egress::child::{confine, ChildReach};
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

/// Settings of a repository that would start programs of its choice.
const NO_PROGRAMS: [&str; 4] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
];

/// `git` without a network, without programs of the repository and without questions.
fn git(
    workspace: &Workspace,
    workdir: &Path,
    arguments: Vec<&str>,
) -> Result<std::process::Command, ToolError> {
    let program =
        which("git").ok_or_else(|| ToolError::tool("git is not installed on this machine."))?;
    let mut command = confine(program, arguments, ChildReach::Nothing);
    command
        .current_dir(workdir)
        .env_clear()
        .envs(sandbox_env(workspace.root(), None, None))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0");
    Ok(command)
}

async fn finish(command: std::process::Command) -> Result<std::process::Output, ToolError> {
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(MAX_COMMAND_SECONDS), command.output())
        .await
        .map_err(|_| {
            ToolError::tool(format!(
                "Git command timed out after {MAX_COMMAND_SECONDS} seconds."
            ))
        })?
        .map_err(|e| ToolError::tool(format!("git could not start: {e}")))
}

async fn whole_output(
    workspace: &Workspace,
    folder: &Path,
    arguments: &[&str],
) -> Result<String, ToolError> {
    let mut started: Vec<&str> = NO_PROGRAMS.to_vec();
    started.extend(arguments);
    let output = finish(git(workspace, folder, started)?).await?;
    if !output.status.success() {
        return Err(ToolError::tool(format!(
            "git could not list the changes: {}",
            tail(&String::from_utf8_lossy(&output.stderr))
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The difference between the last commit and the files below `folder`.
pub(in crate::tools) async fn changes(
    workspace: &Workspace,
    folder: &Path,
) -> Result<String, ToolError> {
    let arguments = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
    ];
    whole_output(workspace, folder, &arguments).await
}

/// Files below `folder` that git neither tracks nor ignores.
pub(in crate::tools) async fn untracked(
    workspace: &Workspace,
    folder: &Path,
) -> Result<Vec<String>, ToolError> {
    let arguments = ["ls-files", "--others", "--exclude-standard", "-z"];
    let listed = whole_output(workspace, folder, &arguments).await?;
    Ok(listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

struct Prepared {
    command: std::process::Command,
    shown: String,
    cwd: String,
}

impl Prepared {
    fn new(
        workspace: &Workspace,
        tool: &str,
        args: &Map<String, Value>,
    ) -> Result<Self, ToolError> {
        let argv = plan(workspace, tool, args)?;
        let workdir = workspace.resolve(&str_arg(args, "cwd", "."))?;
        if !workdir.is_dir() {
            return Err(ToolError::tool("Working directory does not exist."));
        }
        let mut started: Vec<&str> = NO_PROGRAMS.to_vec();
        started.extend(argv.first().map(String::as_str));
        if tool != "git_status" {
            started.extend(["--no-ext-diff", "--no-textconv"]);
        }
        started.extend(argv.iter().skip(1).map(String::as_str));
        Ok(Self {
            command: git(workspace, &workdir, started)?,
            shown: format!("git {}", argv.join(" ")),
            cwd: workspace.relative(&workdir),
        })
    }
}

fn report(shown: &str, cwd: &str, output: &std::process::Output) -> Value {
    json!({
        "command": shown,
        "cwd": cwd,
        "returncode": output.status.code().unwrap_or(-1),
        "stdout": tail(&String::from_utf8_lossy(&output.stdout)),
        "stderr": tail(&String::from_utf8_lossy(&output.stderr)),
    })
}

/// The same as [`run`] for callers that cannot wait asynchronously.
pub fn run_blocking(
    workspace: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let mut prepared = Prepared::new(workspace, tool, args)?;
    let output = prepared
        .command
        .output()
        .map_err(|e| ToolError::tool(format!("git could not start: {e}")))?;
    Ok(report(&prepared.shown, &prepared.cwd, &output))
}

pub async fn run(
    workspace: &Workspace,
    tool: &str,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let prepared = Prepared::new(workspace, tool, args)?;
    let output = finish(prepared.command).await?;
    Ok(report(&prepared.shown, &prepared.cwd, &output))
}
