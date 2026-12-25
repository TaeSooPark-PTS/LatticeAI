use std::path::Path;
use std::time::Duration;

use lattice_egress::child::{confine, ChildGateway, ChildReach};
use serde_json::{json, Map, Value};

use crate::tools::args;
use crate::tools::bench::CodeBench;
use crate::tools::sandbox::{ToolError, Workspace, MAX_COMMAND_OUTPUT, MAX_COMMAND_SECONDS};

pub const MAX_BUILD_SECONDS: u64 = 180;
pub const MAX_DEPLOY_SECONDS: u64 = 300;

pub const BUILD_SCRIPT_NAMES: [&str; 4] = ["build", "compile", "test", "typecheck"];

pub const DEPLOY_SCRIPT_NAMES: [&str; 11] = [
    "build:exe",
    "build:installer",
    "build:pkg",
    "deploy",
    "dist",
    "make",
    "package",
    "package:mac",
    "package:win",
    "preview",
    "release",
];

/// The hosts that a deploy script may reach, separated by commas. Without it, none.
pub const DEPLOY_HOSTS_ENV: &str = "LATTICEAI_DEPLOY_HOSTS";

fn deploy_hosts(listed: Option<&str>) -> Vec<String> {
    listed
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect()
}

pub async fn run_command(
    workspace: &Workspace,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let command = args::required_str(arguments, "command")?;
    let cwd = args::truthy_str(arguments, "cwd", ".")?;
    let validated = crate::tools::command::validate(workspace, &command, Some(&cwd))?;
    let execution = crate::tools::exec::execute(
        workspace,
        &validated,
        Duration::from_secs(MAX_COMMAND_SECONDS),
    )
    .await?;
    Ok(json!({
        "command": execution.command,
        "cwd": execution.cwd,
        "returncode": execution.returncode,
        "stdout": execution.stdout,
        "stderr": execution.stderr,
    }))
}

/// Runs a build or test script of the project, only inside the sandbox of `bench`.
pub async fn build_project(
    workspace: &Workspace,
    bench: Option<&CodeBench>,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let script = args::optional_str(arguments, "script", "build")?;
    let (workdir, body) = script_in(workspace, arguments, &script, &BUILD_SCRIPT_NAMES)?;
    confined(
        workspace,
        bench,
        (&workdir, body),
        &script,
        MAX_BUILD_SECONDS,
    )
    .await
}

async fn confined(
    workspace: &Workspace,
    bench: Option<&CodeBench>,
    (workdir, body): (&Path, String),
    script: &str,
    seconds: u64,
) -> Result<Value, ToolError> {
    let bench = bench.ok_or_else(|| {
        ToolError::tool("Nothing was run, because there is no sandbox for builds here.")
    })?;
    let limit = Duration::from_secs(seconds);
    let done = bench
        .build(workspace.root(), workdir, script, limit)
        .await?;
    if done.timed_out {
        return Err(ToolError::tool(format!(
            "npm run {script} timed out after {seconds} seconds."
        )));
    }
    Ok(json!({
        "command": format!("npm run {script}"),
        "cwd": workspace.relative(workdir),
        "script_body": body,
        "returncode": done.exit_code,
        "stdout": tail(&done.stdout),
        "stderr": tail(&done.stderr),
        "sandbox": done.isolation.backend.slug(),
    }))
}

/// The folder and the text of an allowed script.
fn script_in(
    workspace: &Workspace,
    arguments: &Map<String, Value>,
    script: &str,
    allowed: &[&str],
) -> Result<(std::path::PathBuf, String), ToolError> {
    if !allowed.contains(&script) {
        return Err(ToolError::tool(format!(
            "Script is not allowed here: {script}"
        )));
    }
    let cwd = args::truthy_str(arguments, "cwd", ".")?;
    let workdir = workspace.resolve(&cwd)?;
    if !workdir.is_dir() {
        return Err(ToolError::tool("Working directory does not exist."));
    }
    let body = package_script(workspace, &workdir, script)?;
    Ok((workdir, body))
}

/// Runs a packaging or deploy script. Only one that may reach listed hosts leaves the sandbox of
/// `bench`, for the gateway that opens those hosts.
pub async fn deploy_project(
    workspace: &Workspace,
    bench: Option<&CodeBench>,
    arguments: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let script = args::optional_str(arguments, "script", "deploy")?;
    let script = script.as_str();
    let (workdir, body) = script_in(workspace, arguments, script, &DEPLOY_SCRIPT_NAMES)?;

    let hosts = deploy_hosts(std::env::var(DEPLOY_HOSTS_ENV).ok().as_deref());
    if hosts.is_empty() {
        return confined(
            workspace,
            bench,
            (&workdir, body),
            script,
            MAX_DEPLOY_SECONDS,
        )
        .await;
    }
    let gateway = ChildGateway::open(hosts)
        .await
        .map_err(|error| ToolError::tool(format!("no way out for npm: {error}")))?;
    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let mut command = confine(npm, ["run", script], ChildReach::Through(&gateway));
    command.current_dir(&workdir).env_clear();
    gateway.show(&mut command);
    for key in [
        "PATH", "HOME", "USER", "TMPDIR", "TEMP", "TMP", "NODE_ENV", "LANG", "LC_ALL",
    ] {
        if let Ok(val) = std::env::var(key) {
            command.env(key, val);
        }
    }
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    let output =
        match tokio::time::timeout(Duration::from_secs(MAX_DEPLOY_SECONDS), command.output()).await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return Err(ToolError::tool(format!("npm could not start: {error}")));
            }
            Err(_) => {
                return Err(ToolError::tool(format!(
                    "npm run {script} timed out after {MAX_DEPLOY_SECONDS} seconds."
                )))
            }
        };
    Ok(json!({
        "command": format!("npm run {script}"),
        "cwd": workspace.relative(&workdir),
        "script_body": body,
        "returncode": output.status.code().unwrap_or(-1),
        "stdout": tail(&String::from_utf8_lossy(&output.stdout)),
        "stderr": tail(&String::from_utf8_lossy(&output.stderr)),
    }))
}

/// What `script` of the `package.json` in `workdir` runs.
pub fn package_script(
    workspace: &Workspace,
    workdir: &std::path::Path,
    script: &str,
) -> Result<String, ToolError> {
    let manifest = workdir.join("package.json");
    let scripts = if manifest.exists() {
        let resolved = workspace.resolve(&workspace.relative(&manifest))?;
        let raw_bytes = crate::tools::safe_io::safe_read_bytes(
            workspace,
            &resolved,
            crate::tools::sandbox::MAX_FILE_BYTES,
        )?;
        let raw = String::from_utf8(raw_bytes)
            .map_err(|error| ToolError::tool(format!("Could not parse package.json: {error}")))?;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|error| ToolError::tool(format!("Could not parse package.json: {error}")))?;
        parsed
            .get("scripts")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    } else {
        Map::new()
    };
    match scripts.get(script) {
        Some(body) => Ok(lattice_base::pystr::py_str(body)),
        None => Err(ToolError::tool(format!(
            "package.json does not define a '{script}' script."
        ))),
    }
}

fn tail(text: &str) -> String {
    let length = text.chars().count();
    if length <= MAX_COMMAND_OUTPUT {
        return text.to_string();
    }
    text.chars().skip(length - MAX_COMMAND_OUTPUT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::new(dir.path().join("agent_workspace")).expect("workspace");
        (dir, workspace)
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[tokio::test]
    async fn a_read_only_command_runs_and_returns_pythons_five_keys() {
        let (_dir, workspace) = workspace();
        std::fs::write(workspace.root().join("a.txt"), "alpha\n").expect("seed");
        let result = run_command(&workspace, &args(json!({"command": "ls"})))
            .await
            .expect("ls");
        let mut keys: Vec<&String> = result.as_object().expect("object").keys().collect();
        keys.sort();
        assert_eq!(keys, ["command", "cwd", "returncode", "stderr", "stdout"]);
        assert_eq!(result["command"], "ls");
        assert_eq!(result["cwd"], ".");
        assert_eq!(result["returncode"], 0);
        assert!(
            result["stdout"].as_str().expect("stdout").contains("a.txt"),
            "{result}"
        );
    }

    #[tokio::test]
    async fn the_validator_refusals_are_the_command_modules() {
        let (_dir, workspace) = workspace();
        for (command, message) in [
            ("rm -rf /", "Command is not allowed: rm"),
            (
                "git status",
                "Use the read-only git_status, git_diff, git_log, or git_show tools.",
            ),
            ("ls | wc", "Shell operators are not allowed."),
            (
                "cat ../outside",
                "Path traversal in command arguments is not allowed: ../outside",
            ),
            ("", "Command is empty."),
        ] {
            assert_eq!(
                run_command(&workspace, &args(json!({"command": command})))
                    .await
                    .expect_err(command)
                    .message,
                message
            );
        }
        assert_eq!(
            run_command(&workspace, &Map::new())
                .await
                .expect_err("missing")
                .message,
            "'command'"
        );
    }

    #[tokio::test]
    async fn a_missing_working_directory_is_refused_before_the_spawn() {
        let (_dir, workspace) = workspace();
        assert_eq!(
            run_command(
                &workspace,
                &args(json!({"command": "ls", "cwd": "nope/deeper"}))
            )
            .await
            .expect_err("no cwd")
            .message,
            "Working directory does not exist."
        );
    }

    #[tokio::test]
    async fn the_script_allowlists_are_checked_first() {
        let (_dir, workspace) = workspace();
        assert_eq!(
            build_project(&workspace, None, &args(json!({"script": "deploy"})))
                .await
                .expect_err("not a build script")
                .message,
            "Script is not allowed here: deploy"
        );
        assert_eq!(
            deploy_project(&workspace, None, &args(json!({"script": "build"})))
                .await
                .expect_err("not a deploy script")
                .message,
            "Script is not allowed here: build"
        );
    }

    #[tokio::test]
    async fn a_workspace_without_the_script_says_so_rather_than_running_npm() {
        let (_dir, workspace) = workspace();
        assert_eq!(
            build_project(&workspace, None, &Map::new())
                .await
                .expect_err("no package.json")
                .message,
            "package.json does not define a 'build' script."
        );
        std::fs::write(
            workspace.root().join("package.json"),
            r#"{"scripts": {"test": "vitest run"}}"#,
        )
        .expect("manifest");
        assert_eq!(
            build_project(&workspace, None, &args(json!({"script": "build"})))
                .await
                .expect_err("absent script")
                .message,
            "package.json does not define a 'build' script."
        );
        assert_eq!(
            package_script(&workspace, workspace.root(), "test").expect("body"),
            "vitest run"
        );
    }

    #[tokio::test]
    async fn without_a_sandbox_a_script_does_not_run() {
        let (_dir, workspace) = workspace();
        let manifest = r#"{"scripts": {"build": "touch ran"}}"#;
        std::fs::write(workspace.root().join("package.json"), manifest).expect("manifest");
        let refused = build_project(&workspace, None, &Map::new()).await;
        assert!(refused.expect_err("refused").message.contains("no sandbox"));
        assert!(!workspace.root().join("ran").exists());
    }

    #[test]
    fn deploy_hosts_are_a_list_and_none_by_default() {
        assert!(deploy_hosts(None).is_empty());
        assert_eq!(
            deploy_hosts(Some("api.vercel.com, .example.com,")),
            ["api.vercel.com", ".example.com"]
        );
    }

    #[test]
    fn a_broken_manifest_is_a_named_parse_failure() {
        let (_dir, workspace) = workspace();
        std::fs::write(workspace.root().join("package.json"), "{not json").expect("manifest");
        let error = package_script(&workspace, workspace.root(), "build").expect_err("broken");
        assert!(
            error.message.starts_with("Could not parse package.json: "),
            "{}",
            error.message
        );
    }

    #[test]
    fn the_script_allowlists_are_the_python_sets() {
        assert_eq!(BUILD_SCRIPT_NAMES.len(), 4);
        assert_eq!(DEPLOY_SCRIPT_NAMES.len(), 11);
        for (list, name) in [
            (BUILD_SCRIPT_NAMES.to_vec(), "build"),
            (DEPLOY_SCRIPT_NAMES.to_vec(), "deploy"),
        ] {
            let mut sorted = list.clone();
            sorted.sort_unstable();
            assert_eq!(list, sorted, "{name} list must stay sorted");
        }
        assert_eq!(MAX_BUILD_SECONDS, 180);
        assert_eq!(MAX_DEPLOY_SECONDS, 300);
    }

    #[test]
    fn the_output_cap_keeps_the_tail() {
        let long = "x".repeat(MAX_COMMAND_OUTPUT + 10);
        assert_eq!(tail(&long).chars().count(), MAX_COMMAND_OUTPUT);
        assert_eq!(tail("short"), "short");
        let korean = "한".repeat(MAX_COMMAND_OUTPUT + 5);
        assert_eq!(tail(&korean).chars().count(), MAX_COMMAND_OUTPUT);
    }
}
