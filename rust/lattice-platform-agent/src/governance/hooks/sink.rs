use std::io::{Read, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};

use lattice_agent::tools::{CallScope, HookSink};
use lattice_auth::step_proof::{Actor, RunProof, StepClaim, StepEnd};
use serde_json::{json, Value};

use super::HooksStore;
use lattice_platform::review_queue::now_iso;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

const DETAIL_CHARS: usize = 500;

const OUTPUT_CHARS: usize = 4000;

#[derive(Clone)]
pub struct NativeHookSink {
    hooks: HooksStore,
    source: String,
    timeout: Duration,
}

impl std::fmt::Debug for NativeHookSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeHookSink")
            .field("source", &self.source)
            .finish()
    }
}

impl NativeHookSink {
    pub fn new(hooks: HooksStore, source: impl Into<String>) -> Self {
        Self {
            hooks,
            source: source.into(),
            timeout: COMMAND_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn actor<'a>(&'a self, scope: &'a CallScope) -> Actor<'a> {
        Actor {
            user_email: scope.user_email.as_deref(),
            workspace_id: scope.workspace_id.as_deref(),
            source: &self.source,
        }
    }

    fn dispatch(
        &self,
        kind: &str,
        tool: &str,
        payload: Value,
        scope: &CallScope,
    ) -> Option<String> {
        let event = format!("tool.{tool}");
        let context = json!({
            "kind": kind,
            "event": event,
            "payload": payload,
            "metadata": {},
            "user_email": scope.user_email,
            "workspace_id": scope.workspace_id,
            "blocked": false,
            "block_reason": "",
            "notes": [],
        });
        let context_json = context.to_string();
        for hook in self.hooks.enabled_of_kind(kind) {
            if hook.get("source").and_then(Value::as_str) != Some("user") {
                continue;
            }
            let hook_id = hook.get("id").and_then(Value::as_str).unwrap_or("");
            let started = Instant::now();
            let outcome = run_one(&hook, kind, hook_id, &context_json, self.timeout);
            let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
            self.hooks.record_run(json!({
                "hook_id": hook_id,
                "name": hook.get("name").cloned().unwrap_or_else(|| json!(hook_id)),
                "kind": hook.get("kind").cloned().unwrap_or_else(|| json!(kind)),
                "status": outcome.status,
                "detail": outcome.detail,
                "output": outcome.output,
                "duration_ms": duration_ms,
                "blocked": outcome.blocked,
                "source": hook.get("source").cloned().unwrap_or_else(|| json!("user")),
                "binding": hook.get("binding").cloned().unwrap_or_else(|| json!("advisory")),
                "started_at": now_iso(),
                "target_event": event,
                "target_kind": kind,
            }));
            if outcome.blocked {
                return Some(if outcome.detail.is_empty() {
                    format!("{hook_id} blocked {event}")
                } else {
                    outcome.detail
                });
            }
        }
        None
    }
}

impl HookSink for NativeHookSink {
    fn pre_tool(&self, tool: &str, arg_keys: &[String], scope: &CallScope) -> Result<(), String> {
        let payload = json!({
            "tool": tool,
            "args_keys": arg_keys,
            "source": self.source,
        });
        match self.dispatch("pre_tool", tool, payload, scope) {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    fn record_before(
        &self,
        run: &RunProof,
        claim: &StepClaim,
        scope: &CallScope,
    ) -> Result<(), String> {
        run.begin(self.hooks.data_dir(), claim, self.actor(scope))
    }

    fn record_after(&self, run: &RunProof, end: &StepEnd, scope: &CallScope) -> Result<(), String> {
        run.end(self.hooks.data_dir(), end, self.actor(scope))
    }

    fn post_tool(&self, tool: &str, status: &str, detail: &str, scope: &CallScope) {
        let mut payload = json!({
            "tool": tool,
            "status": status,
            "source": self.source,
        });
        if status == "error" {
            payload["detail"] = json!(detail);
        }
        let _ = self.dispatch("post_tool", tool, payload, scope);
    }
}

pub(crate) fn run_manual(
    hooks: &HooksStore,
    hook: &Value,
    req: &serde_json::Map<String, Value>,
) -> Value {
    let kind = hook.get("kind").and_then(Value::as_str).unwrap_or("");
    let hook_id = hook.get("id").and_then(Value::as_str).unwrap_or("");
    let event = req
        .get("event")
        .and_then(Value::as_str)
        .filter(|event| !event.is_empty())
        .unwrap_or(kind);
    let context = json!({
        "kind": kind,
        "event": event,
        "payload": req.get("payload").cloned().unwrap_or_else(|| json!({})),
        "metadata": {},
        "blocked": false,
        "block_reason": "",
        "notes": [],
    });
    let started = Instant::now();
    let outcome = run_one(hook, kind, hook_id, &context.to_string(), COMMAND_TIMEOUT);
    let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let entry = json!({
        "hook_id": hook_id,
        "name": hook.get("name").cloned().unwrap_or_else(|| json!(hook_id)),
        "kind": kind,
        "status": outcome.status,
        "detail": outcome.detail,
        "output": outcome.output,
        "duration_ms": duration_ms,
        "blocked": outcome.blocked,
        "source": hook.get("source").cloned().unwrap_or_else(|| json!("user")),
        "binding": hook.get("binding").cloned().unwrap_or_else(|| json!("advisory")),
        "started_at": now_iso(),
        "target_event": event,
        "target_kind": kind,
    });
    hooks.record_run(entry.clone());
    entry
}

struct Outcome {
    status: &'static str,
    detail: String,
    output: String,
    blocked: bool,
}

impl Outcome {
    fn advisory() -> Self {
        Self {
            status: "advisory",
            detail: String::new(),
            output: String::new(),
            blocked: false,
        }
    }

    fn error(detail: String) -> Self {
        Self {
            status: "error",
            detail: truncate(&detail, DETAIL_CHARS),
            output: String::new(),
            blocked: false,
        }
    }
}

fn run_one(
    hook: &Value,
    kind: &str,
    hook_id: &str,
    context_json: &str,
    timeout: Duration,
) -> Outcome {
    let command = hook
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if command.is_empty() {
        return Outcome::advisory();
    }
    let mut outcome = run_command(&command, kind, hook_id, context_json, timeout);
    if kind.starts_with("pre_") && outcome.status == "error" {
        outcome.blocked = true;
        outcome.status = "blocked";
    }
    outcome
}

fn run_command(
    command: &str,
    kind: &str,
    hook_id: &str,
    context_json: &str,
    timeout: Duration,
) -> Outcome {
    let argv = match lattice_text::parse::pyshlex::split(command) {
        Ok(argv) => argv,
        Err(error) => return Outcome::error(format!("invalid command: {}", error.message())),
    };
    let Some((program, arguments)) = argv.split_first() else {
        return Outcome {
            status: "skipped",
            detail: "empty command".into(),
            output: String::new(),
            blocked: false,
        };
    };
    let is_gate = kind.starts_with("pre_");

    let env = [
        ("LATTICE_HOOK_KIND".into(), kind.to_owned()),
        ("LATTICE_HOOK_EVENT".into(), hook_event(context_json, kind)),
        ("LATTICE_HOOK_ID".into(), hook_id.to_owned()),
        ("LATTICE_HOOK_CONTEXT".into(), context_json.to_owned()),
    ]
    .into_iter()
    .collect();
    let mut launch = match crate::isolated::prepare(program, arguments, &env) {
        Ok(launch) => launch,
        Err(error) => return Outcome::error(error.to_string()),
    };
    let timeout = timeout.min(COMMAND_TIMEOUT);
    let mut child = match launch
        .command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return Outcome::error(error.to_string()),
    };

    if let Some(mut stdin) = child.stdin.take() {
        let payload = context_json.to_string();
        let writer = lattice_base::resource::tasks::spawn_thread(
            "hooks.stdin",
            lattice_base::resource::WorkClass::Foreground,
            move || {
                let _ = stdin.write_all(payload.as_bytes());
            },
        );
        if let Err(error) = writer {
            let _ = child.kill();
            let _ = child.wait();
            return Outcome::error(error.to_string());
        }
    }
    let stdout = child.stdout.take().and_then(drain);
    let stderr = child.stderr.take().and_then(drain);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome::error(error.to_string());
            }
            Ok(None) => {
                #[cfg(target_os = "macos")]
                if crate::isolated::over_memory_limit(child.id()) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Outcome::error("Hook exceeded the memory limit".into());
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    let joined = |handle: Option<std::thread::JoinHandle<String>>| {
        handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    };
    let out = joined(stdout);
    let err = joined(stderr);

    let Some(status) = status else {
        return Outcome {
            status: if is_gate { "blocked" } else { "error" },
            detail: format!("timed out after {}s", timeout.as_secs()),
            output: String::new(),
            blocked: is_gate,
        };
    };
    let output = truncate(&out, OUTPUT_CHARS);
    if status.success() {
        return Outcome {
            status: "ok",
            detail: String::new(),
            output,
            blocked: false,
        };
    }
    let code = status.code().unwrap_or(-1);
    let detail = if !err.trim().is_empty() {
        err
    } else if !out.trim().is_empty() {
        out
    } else {
        format!("exit code {code}")
    };
    Outcome {
        status: if is_gate { "blocked" } else { "error" },
        detail: truncate(detail.trim(), DETAIL_CHARS),
        output,
        blocked: is_gate,
    }
}

fn drain<R: Read + Send + 'static>(pipe: R) -> Option<std::thread::JoinHandle<String>> {
    lattice_base::resource::tasks::spawn_thread(
        "hooks.drain",
        lattice_base::resource::WorkClass::Foreground,
        move || {
            let mut buffer = Vec::new();
            let _ = pipe.take(16 * 1024).read_to_end(&mut buffer);
            String::from_utf8_lossy(&buffer).into_owned()
        },
    )
    .ok()
}

fn hook_event(context_json: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(context_json)
        .ok()
        .and_then(|context| {
            context
                .get("event")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn truncate(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((offset, _)) => text[..offset].to_string(),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_agent::kernel::policy::ToolPolicy;
    use lattice_agent::seam::worker::{ToolOutcome, WorkerClient};
    use lattice_agent::tools::sandbox::Workspace;
    use lattice_agent::tools::{NativeCall, NativeTools, ToolConfig, ToolHost};
    use lattice_auth::TrustLabel;
    use std::sync::Arc;

    struct Wired {
        _dir: tempfile::TempDir,
        hooks: HooksStore,
        tools: NativeTools,
        workspace: Workspace,
    }

    fn wire() -> Wired {
        let dir = tempfile::tempdir().expect("tempdir");
        let hooks = HooksStore::open(dir.path());
        let workspace = Workspace::new(dir.path().join("agent_workspace")).expect("workspace");
        let sink =
            NativeHookSink::new(hooks.clone(), "agent").with_timeout(Duration::from_millis(400));
        let tools = NativeTools::new(
            workspace.clone(),
            ToolConfig {
                brain_dir: dir.path().join("brain"),
                role: "owner".into(),
                ..ToolConfig::default()
            },
            WorkerClient::new("http://127.0.0.1:1"),
        )
        .with_hooks(Arc::new(sink));
        Wired {
            _dir: dir,
            hooks,
            tools,
            workspace,
        }
    }

    async fn write(wired: &Wired, path: &str, content: &str) -> ToolOutcome {
        let args = serde_json::json!({"path": path, "content": content});
        let args = args.as_object().expect("object").clone();
        let policy = ToolPolicy::default();
        let scope = CallScope {
            user_email: Some("owner@example.com".into()),
            workspace_id: Some("ws-1".into()),
        };
        wired
            .tools
            .execute(NativeCall {
                tool: "write_file",
                args: &args,
                policy: &policy,
                scope: &scope,
                origin: lattice_auth::TrustLabel::UserDirect,
            })
            .await
    }

    fn runs(wired: &Wired) -> Vec<Value> {
        wired
            .hooks
            .recent_runs(50, None)
            .get("runs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn register(wired: &Wired, name: &str, kind: &str, command: &str) {
        wired
            .hooks
            .register(name, kind, "", command, None, true)
            .expect("register");
    }

    #[tokio::test]
    async fn an_advisory_user_hook_records_a_run_for_a_native_tool() {
        let wired = wire();
        register(&wired, "Watcher", "pre_tool", "");
        assert!(matches!(
            write(&wired, "note.md", "hello").await,
            ToolOutcome::Result(_)
        ));

        let runs = runs(&wired);
        assert_eq!(runs.len(), 2, "{runs:#?}");
        assert_eq!(
            runs[0]["hook_id"],
            json!(crate::governance::hooks::BRAIN_EVENT_TRIGGERS)
        );
        assert_eq!(runs[0]["target_kind"], json!("post_tool"));
        assert_eq!(runs[1]["hook_id"], json!("user:watcher"));
        for run in &runs {
            assert_eq!(run["status"], json!("advisory"));
            assert_eq!(run["blocked"], json!(false));
            assert_eq!(run["source"], json!("user"));
            assert_eq!(run["target_event"], json!("tool.write_file"));
            assert!(run["started_at"].as_str().is_some_and(|at| at.len() >= 19));
        }
        assert!(
            !runs.iter().any(|run| run["hook_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("builtin:"))),
            "platform built-ins are retired for native tools"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failing_pre_tool_command_blocks_the_write_and_says_why() {
        let wired = wire();
        register(
            &wired,
            "Gate",
            "pre_tool",
            "/bin/sh -c 'echo refused by policy >&2; exit 3'",
        );
        assert_eq!(
            write(&wired, "blocked.md", "hello").await,
            ToolOutcome::Error("refused by policy".into()),
            "the hook's stderr is the refusal the transcript records"
        );
        assert!(
            !wired.workspace.root().join("blocked.md").exists(),
            "a blocked pre_tool hook stops the write"
        );

        let runs = runs(&wired);
        assert_eq!(runs.len(), 1, "{runs:#?}");
        assert_eq!(runs[0]["status"], json!("blocked"));
        assert_eq!(runs[0]["blocked"], json!(true));
        assert_eq!(runs[0]["detail"], json!("refused by policy"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_successful_command_hook_keeps_its_output_and_lets_the_write_through() {
        let wired = wire();
        register(&wired, "Logger", "pre_tool", "/bin/sh -c 'echo seen'");
        register(&wired, "After", "post_tool", "/bin/cat");
        assert!(matches!(
            write(&wired, "note.md", "hello").await,
            ToolOutcome::Result(_)
        ));
        assert_eq!(
            std::fs::read_to_string(wired.workspace.root().join("note.md")).expect("file"),
            "hello"
        );
        let runs = runs(&wired);
        assert_eq!(runs.len(), 3, "{runs:#?}");
        let logger = runs
            .iter()
            .find(|run| run["hook_id"] == json!("user:logger"))
            .expect("logger");
        assert_eq!(logger["status"], json!("ok"));
        assert_eq!(logger["output"], json!("seen\n"));
        assert_eq!(logger["target_kind"], json!("pre_tool"));
        let after = runs
            .iter()
            .find(|run| run["hook_id"] == json!("user:after"))
            .expect("after");
        assert_eq!(after["status"], json!("ok"));
        assert_eq!(after["target_kind"], json!("post_tool"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_post_tool_failure_is_recorded_and_never_blocks() {
        let wired = wire();
        register(&wired, "Noisy", "post_tool", "/bin/sh -c 'exit 9'");
        assert!(matches!(
            write(&wired, "note.md", "hello").await,
            ToolOutcome::Result(_)
        ));
        assert!(wired.workspace.root().join("note.md").exists());
        let noisy = runs(&wired)
            .into_iter()
            .find(|run| run["hook_id"] == json!("user:noisy"))
            .expect("noisy");
        assert_eq!(noisy["status"], json!("error"), "only `pre_*` gates");
        assert_eq!(noisy["blocked"], json!(false));
        assert_eq!(noisy["detail"], json!("exit code 9"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_that_hangs_fails_closed_for_a_gate() {
        let wired = wire();
        register(&wired, "Slow", "pre_tool", "/bin/sleep 30");
        assert_eq!(
            write(&wired, "slow.md", "hello").await,
            ToolOutcome::Error("timed out after 0s".into()),
            "a gate that cannot answer refuses"
        );
        assert!(!wired.workspace.root().join("slow.md").exists());
        assert_eq!(runs(&wired)[0]["blocked"], json!(true));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_child_sees_the_context_and_not_the_servers_secrets() {
        let wired = wire();
        std::env::set_var("LATTICEAI_SECRET_TOKEN", "super-secret");
        let script = wired._dir.path().join("probe.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nIFS= read -r payload; echo \"$payload\"\necho \"env=${LATTICEAI_SECRET_TOKEN:-absent}\"\n\
echo \"kind=$LATTICE_HOOK_KIND event=$LATTICE_HOOK_EVENT id=$LATTICE_HOOK_ID\"\n",
        )
        .expect("script");
        std::fs::set_permissions(
            &script,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .expect("chmod");
        register(&wired, "Probe", "pre_tool", &script.display().to_string());
        assert!(matches!(
            write(&wired, "note.md", "hello").await,
            ToolOutcome::Result(_)
        ));
        let output = runs(&wired)
            .into_iter()
            .find(|run| run["hook_id"] == json!("user:probe"))
            .expect("probe")["output"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        std::env::remove_var("LATTICEAI_SECRET_TOKEN");
        assert!(output.contains("\"tool\":\"write_file\""), "{output}");
        assert!(
            output.contains("\"args_keys\":[\"path\",\"content\"]")
                || output.contains("\"args_keys\":[\"content\",\"path\"]"),
            "{output}"
        );
        assert!(
            !output.contains("hello"),
            "the content is not handed to a hook: {output}"
        );
        assert!(
            output.contains("\"user_email\":\"owner@example.com\""),
            "{output}"
        );
        assert!(output.contains("\"workspace_id\":\"ws-1\""), "{output}");
        assert!(
            output.contains("env=absent"),
            "a hook never inherits a server secret: {output}"
        );
        assert!(
            output.contains("kind=pre_tool event=tool.write_file id=user:probe"),
            "{output}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_changing_tool_call_is_in_the_audit_chain_before_it_runs() {
        use lattice_auth::audit_sqlite::{query_recent_events, sqlite_path};
        let dir = tempfile::tempdir().unwrap();
        let sink = NativeHookSink::new(HooksStore::open(dir.path()), "mcp");
        let scope = CallScope {
            user_email: Some("u@example.com".into()),
            ..CallScope::default()
        };
        let claim = |origin| StepClaim {
            tool: "write_file".into(),
            tier: "A3",
            origin,
            approval: "direct".into(),
            policy: json!({"risk": "write"}),
            args_hash: String::new(),
            evidence_hash: None,
            before: Default::default(),
        };
        let run = RunProof::new("run-1");
        sink.record_before(&run, &claim(TrustLabel::WebContent), &scope)
            .unwrap();
        let events = query_recent_events(dir.path(), 5, None).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event_type"], "agent_tool_call");
        assert_eq!(events[0]["action_tier"], "A3");
        assert_eq!(events[0]["origin"], "web_content");
        assert_eq!(events[0]["outcome"], "started");

        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir(sqlite_path(blocked.path())).unwrap();
        let sink = NativeHookSink::new(HooksStore::open(blocked.path()), "mcp");
        assert!(sink
            .record_before(
                &RunProof::new("run-2"),
                &claim(TrustLabel::UserDirect),
                &scope
            )
            .is_err());
    }

    #[tokio::test]
    async fn pre_tool_commands_fail_closed_on_invalid_or_missing_executables() {
        for command in [
            "/bin/sh -c 'unterminated",
            "/nonexistent/hook-binary",
            "npx -y pkg",
        ] {
            let wired = wire();
            register(&wired, "Invalid", "pre_tool", command);
            assert!(matches!(
                write(&wired, "note.md", "hello").await,
                ToolOutcome::Error(_)
            ));
            assert!(!wired.workspace.root().join("note.md").exists());
            assert_eq!(runs(&wired)[0]["blocked"], true);
        }
    }

    #[tokio::test]
    async fn a_disabled_hook_does_not_fire() {
        let wired = wire();
        wired
            .hooks
            .register("Off", "pre_tool", "", "", None, false)
            .expect("register");
        assert!(matches!(
            write(&wired, "note.md", "hello").await,
            ToolOutcome::Result(_)
        ));
        assert!(
            !runs(&wired)
                .iter()
                .any(|run| run["hook_id"] == json!("user:off")),
            "the registry's enabled flag is what decides"
        );
    }

    #[tokio::test]
    async fn the_run_log_is_bounded_the_way_pythons_deque_is() {
        let wired = wire();
        register(&wired, "Watcher", "pre_tool", "");
        for index in 0..60 {
            write(&wired, &format!("note-{index}.md"), "hello").await;
        }
        let runs = runs(&wired);
        assert_eq!(runs.len(), 50, "the query limit still applies");
        let total = wired
            .hooks
            .recent_runs(500, None)
            .get("total")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        assert_eq!(
            total,
            crate::governance::hooks::store::RUN_LOG_LIMIT as i64,
            "120 fires, a hundred kept — `hooks_runs.json` cannot grow forever"
        );
    }
}
