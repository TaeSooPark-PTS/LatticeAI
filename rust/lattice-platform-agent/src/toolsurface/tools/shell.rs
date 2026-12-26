use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_agent::kernel::breaker::is_circuit_breaker;
use lattice_agent::tools::native_readonly::git_read;
use lattice_agent::tools::{command, shell};
use lattice_egress::child::{confine, ChildReach};
use serde_json::{json, Map, Value};

use crate::toolsurface::mcp::{detail, parse_json_object, require_admin, require_user};

use super::{tool_err, tool_ok, ToolExecError, ToolsState};

pub(crate) fn run_git_status(state: &ToolsState) -> Result<Value, ToolExecError> {
    git_read::run_blocking(&state.workspace, "git_status", &Map::new())
        .map_err(|error| ToolExecError::Message(error.message))
}

pub(crate) async fn git_status(State(state): State<ToolsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    match run_git(&state, "git_status", json!({})).await {
        Ok(result) => tool_ok(&state.workspace, result),
        Err(error) => error.into_response(&json!({})),
    }
}

pub(crate) async fn git_diff(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    git_run(&state, "git_diff", json!({"cwd": cwd})).await
}

pub(crate) async fn git_log(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let max = parsed
        .get("max_count")
        .and_then(Value::as_i64)
        .unwrap_or(5)
        .clamp(1, 20);
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    git_run(&state, "git_log", json!({"cwd": cwd, "max_count": max})).await
}

pub(crate) async fn git_show(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let revision = parsed
        .get("revision")
        .and_then(Value::as_str)
        .unwrap_or("HEAD");
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    git_run(
        &state,
        "git_show",
        json!({"cwd": cwd, "revision": revision}),
    )
    .await
}

async fn run_git(state: &ToolsState, tool: &str, args: Value) -> Result<Value, ToolExecError> {
    let args = args.as_object().cloned().unwrap_or_default();
    git_read::run(&state.workspace, tool, &args)
        .await
        .map_err(|error| ToolExecError::Message(error.message))
}

async fn git_run(state: &ToolsState, tool: &str, args: Value) -> Response {
    match run_git(state, tool, args).await {
        Ok(result) => tool_ok(&state.workspace, result),
        Err(error) => error.into_response(&json!({})),
    }
}

pub(crate) async fn run_command(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_admin(&state.auth, &headers) {
        return r;
    }
    let parsed = match parse_json_object(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let command = parsed.get("command").and_then(Value::as_str).unwrap_or("");
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    let policy = lattice_agent::kernel::policy::ToolPolicy {
        risk: "exec".into(),
        destructive: false,
        shell: true,
        network: false,
        auto_approve: false,
        sandbox: "workspace".into(),
        rollback: "none".into(),
        capability: None,
        scope: None,
    };
    if let Some(reason) = is_circuit_breaker("run_command", &policy, &{
        let mut m = serde_json::Map::new();
        m.insert("command".into(), json!(command));
        m
    }) {
        return detail(
            StatusCode::FORBIDDEN,
            &format!("'run_command' 차단: {reason}"),
        );
    }
    match command::validate(&state.workspace, command, Some(cwd)) {
        Ok(validated) => {
            let mut started = confine(&validated.executable, &validated.args, ChildReach::Nothing);
            started.current_dir(&validated.workdir);
            let output = tokio::process::Command::from(started).output().await;
            match output {
                Ok(out) => {
                    let rel = if cwd.is_empty() { "." } else { cwd };
                    tool_ok(
                        &state.workspace,
                        json!({
                            "command": command,
                            "cwd": rel,
                            "returncode": out.status.code().unwrap_or(1),
                            "stdout": String::from_utf8_lossy(&out.stdout),
                            "stderr": String::from_utf8_lossy(&out.stderr),
                        }),
                    )
                }
                Err(err) => tool_err(&err.to_string()),
            }
        }
        Err(err) => detail(
            StatusCode::FORBIDDEN,
            &format!("'run_command' 차단: {}", err.message),
        ),
    }
}

pub(crate) async fn network_status(
    State(state): State<ToolsState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    tool_ok(
        &state.workspace,
        json!({"hostname": hostname(), "note": "sampled locally"}),
    )
}

fn hostname() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub(crate) async fn build_project(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_admin(&state.auth, &headers) {
        return r;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    let script = parsed
        .get("script")
        .and_then(Value::as_str)
        .unwrap_or("build");
    run_script(&state, cwd, script, false).await
}

pub(crate) async fn deploy_project(
    State(state): State<ToolsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_admin(&state.auth, &headers) {
        return r;
    }
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let cwd = parsed.get("cwd").and_then(Value::as_str).unwrap_or(".");
    let script = parsed
        .get("script")
        .and_then(Value::as_str)
        .unwrap_or("deploy");
    run_script(&state, cwd, script, true).await
}

async fn run_script(state: &ToolsState, cwd: &str, script: &str, deploys: bool) -> Response {
    let mut args = Map::new();
    args.insert("cwd".into(), json!(cwd));
    args.insert("script".into(), json!(script));
    let ran = if deploys {
        shell::deploy_project(&state.workspace, state.bench.as_deref(), &args).await
    } else {
        shell::build_project(&state.workspace, state.bench.as_deref(), &args).await
    };
    match ran {
        Ok(result) => tool_ok(&state.workspace, result),
        Err(error) => tool_err(&error.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_agent::tools::bench::CodeBench;
    use lattice_agent::tools::sandbox::Workspace;
    use std::sync::Arc;

    #[test]
    fn a_missing_script_is_the_only_missing_error() {
        let dir = tempfile::tempdir().expect("tmp");
        let workspace = Workspace::new(dir.path()).expect("ws");
        assert_eq!(
            shell::package_script(&workspace, workspace.root(), "build")
                .unwrap_err()
                .message,
            "package.json does not define a 'build' script."
        );
        std::fs::write(
            workspace.root().join("package.json"),
            r#"{"scripts": {"test": "true"}}"#,
        )
        .expect("manifest");
        assert_eq!(
            shell::package_script(&workspace, workspace.root(), "build")
                .unwrap_err()
                .message,
            "package.json does not define a 'build' script."
        );
        assert_eq!(
            shell::package_script(&workspace, workspace.root(), "test").unwrap(),
            "true"
        );
    }

    #[tokio::test]
    async fn a_defined_script_runs_through_the_workspace_sandbox() {
        let dir = tempfile::tempdir().expect("tmp");
        let workspace = Workspace::new(dir.path().join("ws")).expect("ws");
        std::fs::write(
            workspace.root().join("package.json"),
            r#"{"scripts": {"build": "exit 0"}}"#,
        )
        .expect("manifest");
        let auth = {
            let mut env = std::collections::HashMap::new();
            env.insert("LATTICEAI_REQUIRE_AUTH".into(), "0".into());
            env.insert(
                "LATTICEAI_DATA_DIR".into(),
                dir.path().to_string_lossy().into_owned(),
            );
            lattice_auth::AuthState::new(lattice_auth::AuthConfig::from_map(&env, None))
        };
        let sandbox = lattice_harness::sandbox::GovernedSandbox::new(
            lattice_sandbox::platform_executor(lattice_sandbox::SandboxConfig::new(dir.path())),
        );
        let bench = CodeBench::new(Arc::new(sandbox), dir.path().join("bench"));
        let state = ToolsState::new(auth, workspace, dir.path()).with_bench(Some(Arc::new(bench)));
        let response = run_script(&state, ".", "build", false).await;
        assert_eq!(response.status(), StatusCode::OK, "defined script must run");
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("response body");
        let body: Value = serde_json::from_slice(&bytes).expect("JSON result");
        assert_eq!(body["result"]["returncode"], 0, "{body}");
    }
}
