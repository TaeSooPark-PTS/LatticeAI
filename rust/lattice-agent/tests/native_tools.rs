mod common;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::loop_golden;
use lattice_agent::kernel::agentloop::{LoopDeps, RunRequest, Runtime};
use lattice_agent::kernel::policy::PolicyTable;
use lattice_agent::kernel::state::{AgentRunContext, AgentState};
use lattice_agent::seam::worker::{
    Completion, CompletionFuture, CompletionTransport, WorkerClient,
};
use lattice_agent::tools::pointer::{PointerActuator, PointerFuture, PointerRequest};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{
    NativeCall, NativeTools, ToolConfig, ToolFuture, ToolHost, MUTATING_TOOLS, RENDER_TOOLS,
};
use lattice_auth::TrustLabel;
use lattice_control_core::layout::LayoutEpoch;
use lattice_control_core::ScreenOutline;
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalRect, UiElement, UiSnapshot};
use serde_json::{json, Map, Value};

#[derive(Debug, Default)]
struct CountingWorker {
    completions: Mutex<VecDeque<String>>,
    render_calls: Mutex<Vec<Value>>,
}

impl CountingWorker {
    fn render_kinds(&self) -> Vec<String> {
        self.render_calls
            .lock()
            .expect("lock")
            .iter()
            .map(|call| call["kind"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

struct Server {
    origin: String,
    worker: Arc<CountingWorker>,
}

async fn start_worker() -> Server {
    let worker = Arc::new(CountingWorker::default());
    let app = axum::Router::new()
        .route(
            "/agent/llm",
            axum::routing::post({
                let state = Arc::clone(&worker);
                move |_body: axum::Json<Value>| {
                    let state = Arc::clone(&state);
                    async move {
                        let text = state
                            .completions
                            .lock()
                            .expect("lock")
                            .pop_front()
                            .unwrap_or_default();
                        axum::Json(json!({"text": text}))
                    }
                }
            }),
        )
        .route(
            "/worker/render/{kind}",
            axum::routing::post({
                let state = Arc::clone(&worker);
                move |axum::extract::Path(kind): axum::extract::Path<String>,
                      axum::Json(body): axum::Json<Value>| {
                    let state = Arc::clone(&state);
                    async move {
                        state
                            .render_calls
                            .lock()
                            .expect("lock")
                            .push(json!({"kind": kind, "body": body}));
                        axum::Json(json!({"content_b64": "UkVOREVSRUQ="}))
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Server { origin, worker }
}

#[derive(Debug)]
struct CountingHost {
    inner: NativeTools,
    calls: Arc<Mutex<Vec<String>>>,
}

impl ToolHost for CountingHost {
    fn handles(&self, tool: &str) -> bool {
        self.inner.handles(tool)
    }

    fn execute<'a>(&'a self, call: NativeCall<'a>) -> ToolFuture<'a> {
        self.calls.lock().expect("lock").push(call.tool.to_string());
        self.inner.execute(call)
    }
}

fn scratch(name: &str) -> (PathBuf, Workspace) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_tools")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let workspace = Workspace::new(dir.join("agent_workspace")).expect("workspace");
    (dir, workspace)
}

fn policies() -> PolicyTable {
    serde_json::from_value(loop_golden("policies.json")).expect("policy table")
}

fn deps(
    server: &Server,
    dir: &std::path::Path,
    workspace: &Workspace,
    role: &str,
) -> (LoopDeps, Arc<Mutex<Vec<String>>>) {
    let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let native = Arc::new(CountingHost {
        inner: NativeTools::new(
            workspace.clone(),
            ToolConfig {
                brain_dir: dir.join("brain"),
                role: role.to_string(),
                ..ToolConfig::default()
            },
            WorkerClient::new(&server.origin),
        ),
        calls: Arc::clone(&calls),
    });
    let table = policies();
    let tool_names: Vec<String> = table.tools.keys().cloned().collect();
    let deps = LoopDeps {
        policies: table,
        tool_names,
        native,
        proposals: Arc::new(lattice_auth::governance::proposals::JsonProposalStore::new(
            dir.join("data"),
        )),
        ..LoopDeps::new(WorkerClient::new(&server.origin), workspace.clone())
    };
    (deps, calls)
}

fn request() -> RunRequest {
    RunRequest {
        message: "do the thing".into(),
        user_email: Some("owner@example.com".into()),
        workspace_id: Some("personal".into()),
        permission_mode: Some("bypass".into()),
        max_steps: 4,
        ..RunRequest::default()
    }
}

const FINAL: &str = r#"{"action": "final", "message": "done"}"#;

fn script(tool: &str, args: &Value) -> Vec<String> {
    vec![
        json!({"thoughts": "t", "action": tool, "args": args}).to_string(),
        FINAL.to_string(),
    ]
}

fn cases(dir: &std::path::Path) -> Vec<(&'static str, Value)> {
    let local = dir.join("home/local.txt").display().to_string();
    vec![
        ("write_file", json!({"path": "note.md", "content": "hello"})),
        (
            "edit_file",
            json!({"path": "seed.md", "old_string": "one", "new_string": "1"}),
        ),
        ("todo_write", json!({"todos": [{"content": "a"}]})),
        ("create_web_project", json!({"path": "site"})),
        ("local_write", json!({"path": local, "content": "x"})),
        ("knowledge_save", json!({"content": "a note"})),
        ("obsidian_save", json!({"content": "a note"})),
        ("run_command", json!({"command": "pwd"})),
        ("build_project", json!({})),
        ("deploy_project", json!({})),
        ("computer_open_app", json!({"app": "   "})),
        ("computer_open_url", json!({"url": "  "})),
        ("create_docx", json!({"title": "t", "body": "b"})),
        ("create_xlsx", json!({"rows": [[1, 2]]})),
        ("create_pptx", json!({"title": "t", "slides": []})),
        ("create_pdf", json!({"title": "t", "body": "b"})),
        ("computer_click", json!({"x": 10, "y": 20})),
        ("computer_type", json!({"text": "hi"})),
        ("computer_key", json!({"key": "return"})),
        ("computer_scroll", json!({"x": 1, "y": 2})),
        ("computer_move", json!({"x": 1, "y": 2})),
        ("computer_drag", json!({"x1": 1, "y1": 2, "x2": 3, "y2": 4})),
    ]
}

fn plan(tool: &str, args: &Value) -> Map<String, Value> {
    let plan = json!({"goal": "g", "steps": [{"action": tool, "args": args}]});
    plan.as_object().expect("plan").clone()
}

#[tokio::test]
async fn an_approved_plan_lets_no_other_call_through() {
    let server = start_worker().await;
    let shown = json!({"url": "https://a.example/"});
    for (planned, args, tried, runs) in [
        ("computer_open_url", &shown, shown.clone(), true),
        (
            "computer_open_url",
            &shown,
            json!({"url": "https://b.example/"}),
            false,
        ),
        (
            "computer_open_app",
            &json!({"app": "Notes"}),
            shown.clone(),
            false,
        ),
    ] {
        for mode in ["strict", "trusted", "bypass"] {
            let (dir, workspace) = scratch("approved_plan");
            let (deps, dispatched) = deps(&server, &dir, &workspace, "owner");
            let mut runtime = Runtime::new(deps);
            *server.worker.completions.lock().expect("lock") =
                script("computer_open_url", &tried).into();
            let mut ctx = AgentRunContext::new();
            ctx.state = AgentState::Executing;
            ctx.approved_by_human = true;
            ctx.permission_mode = Some(mode.into());
            ctx.plan = plan(planned, args);
            runtime
                .execute(&mut ctx, &request())
                .await
                .expect("execute");
            let ran = !dispatched.lock().expect("lock").is_empty();
            assert_eq!(
                ran, runs,
                "{mode}: {planned} {args} let {tried} through or not"
            );
            let error = ctx.transcript[0]["error"].to_string();
            assert_eq!(error.contains("does not hold this call"), !runs, "{error}");
        }
    }
}

#[tokio::test]
async fn no_native_tool_reaches_the_worker_and_every_one_of_them_runs() {
    let server = start_worker().await;
    let mut covered: Vec<&str> = Vec::new();

    for (tool, args) in cases(&PathBuf::from(env!("CARGO_TARGET_TMPDIR"))) {
        let (dir, workspace) = scratch(tool);
        let args = match tool {
            "local_write" => json!({"path": dir.join("home/local.txt").display().to_string(),
                                    "content": "x"}),
            _ => args,
        };
        std::fs::write(workspace.root().join("seed.md"), "one\ntwo\n").expect("seed");

        let (deps, dispatched) = deps(&server, &dir, &workspace, "owner");
        let mut runtime = Runtime::new(deps);
        *server.worker.completions.lock().expect("lock") = script(tool, &args).into();
        let mut ctx = AgentRunContext::new();
        ctx.state = AgentState::Executing;
        ctx.approved_by_human = matches!(tool, "computer_open_app" | "computer_open_url");
        ctx.plan = plan(tool, &args);
        let req = request();
        runtime.execute(&mut ctx, &req).await.expect("execute");

        assert_eq!(
            dispatched.lock().expect("lock").clone(),
            vec![tool.to_string()],
            "{tool} was not dispatched natively exactly once"
        );
        let step = &ctx.transcript[0];
        assert_eq!(step["action"], tool);
        assert!(
            step.get("result").is_some() || step.get("error").is_some(),
            "{tool}: {step}"
        );
        covered.push(tool);
    }

    let mut expected: Vec<&str> = MUTATING_TOOLS
        .iter()
        .chain(RENDER_TOOLS.iter())
        .filter(|tool| lattice_agent::tools::is_native(tool))
        .copied()
        .collect();
    expected.sort_unstable();
    covered.sort_unstable();
    assert_eq!(covered, expected, "every native tool must be swept");
    assert_eq!(expected.len(), 22, "eighteen mutating + four render");
    assert!(
        server.worker.render_kinds().is_empty(),
        "native rendering must not call the worker render route"
    );
}

#[tokio::test]
async fn a_pointer_tool_without_an_actuator_refuses_natively() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("pointer_refusal");
    let (deps, dispatched) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(deps);
    *server.worker.completions.lock().expect("lock") =
        script("computer_click", &json!({"x": 10, "y": 20})).into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");
    assert_eq!(
        dispatched.lock().expect("lock").clone(),
        vec!["computer_click".to_string()]
    );
    assert_eq!(
        ctx.transcript[0]["error"],
        lattice_agent::tools::pointer::NO_POINTER_CONTROL
    );
}

#[tokio::test]
async fn the_writes_actually_land_where_python_put_them() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("effects");
    let (write_deps, _) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(write_deps);
    *server.worker.completions.lock().expect("lock") = script(
        "write_file",
        &json!({"path": "notes/a.md", "content": "hello"}),
    )
    .into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");
    assert_eq!(
        ctx.transcript[0]["result"],
        json!({"path": "notes/a.md", "bytes": 5})
    );
    assert_eq!(
        std::fs::read_to_string(workspace.root().join("notes/a.md")).expect("file"),
        "hello"
    );

    let (creator_deps, _) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(creator_deps);
    *server.worker.completions.lock().expect("lock") =
        script("create_docx", &json!({"title": "t", "filename": "report"})).into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");
    let rendered =
        std::fs::read(workspace.root().join("generated_documents/report.docx")).expect("file");
    assert!(rendered.starts_with(b"PK\x03\x04"));
    assert_eq!(
        ctx.transcript[0]["result"],
        json!({"path": "generated_documents/report.docx", "bytes": rendered.len()})
    );
}

#[tokio::test]
async fn the_default_role_refuses_the_admin_only_tools_without_calling_anyone() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("role");
    let (deps, dispatched) = deps(&server, &dir, &workspace, "user");
    let mut runtime = Runtime::new(deps);
    *server.worker.completions.lock().expect("lock") =
        script("run_command", &json!({"command": "pwd"})).into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");

    assert_eq!(
        ctx.transcript[0]["error"],
        "'run_command' 툴은 관리자 전용입니다."
    );
    assert_eq!(
        dispatched.lock().expect("lock").len(),
        1,
        "it was dispatched"
    );
}

#[tokio::test]
async fn a_scoped_knowledge_write_uses_the_servers_scope_not_the_models() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("scope");
    let (deps, _) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(deps);
    *server.worker.completions.lock().expect("lock") = script(
        "knowledge_save",
        &json!({"content": "secret", "workspace_id": "someone-elses",
                "user_email": "attacker@example.com"}),
    )
    .into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");

    let path = ctx.transcript[0]["result"]["path"]
        .as_str()
        .expect("path")
        .to_string();
    assert!(
        path.starts_with(&dir.join("brain").display().to_string()),
        "{path}"
    );
    let scopes = dir.join("brain/.lattice-scopes");
    let partitions = std::fs::read_dir(&scopes)
        .expect("scopes")
        .filter_map(Result::ok)
        .count();
    assert_eq!(partitions, 1, "one workspace partition, the run's");
}

#[tokio::test]
async fn a_blocked_gate_never_reaches_the_native_tools() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("blocked");
    let (deps, dispatched) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(deps);
    *server.worker.completions.lock().expect("lock") = script(
        "write_file",
        &json!({"path": "/etc/hosts", "content": "127.0.0.1 evil"}),
    )
    .into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");

    assert!(ctx.transcript[0]["error"]
        .as_str()
        .expect("error")
        .starts_with("BLOCKED: "));
    assert!(
        dispatched.lock().expect("lock").is_empty(),
        "the tool set was never asked"
    );
}

#[tokio::test]
async fn a_tool_no_host_handles_is_refused_without_a_worker_call() {
    let server = start_worker().await;
    let (dir, workspace) = scratch("compute");
    let (deps, dispatched) = deps(&server, &dir, &workspace, "owner");
    let mut runtime = Runtime::new(deps);
    *server.worker.completions.lock().expect("lock") =
        script("read_file", &json!({"path": "seed.md"})).into();
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime
        .execute(&mut ctx, &request())
        .await
        .expect("execute");

    assert_eq!(ctx.transcript[0]["error"], "Unknown tool: read_file");
    assert!(dispatched.lock().expect("lock").is_empty());
}

#[derive(Debug, Default)]
struct RecordingPointer {
    origins: Mutex<Vec<TrustLabel>>,
}

impl PointerActuator for RecordingPointer {
    fn status(&self) -> Value {
        json!({"available": true})
    }

    fn actuate<'a>(&'a self, request: PointerRequest<'a>) -> PointerFuture<'a> {
        self.origins
            .lock()
            .expect("lock")
            .push(request.behalf.origin);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn what_the_run_read_decides_how_far_a_click_is_trusted() {
    let click = json!({"thoughts": "t", "action": "computer_click", "args": {"x": 1, "y": 2}});
    let command = json!({"thoughts": "t", "action": "run_command", "args": {"command": "pwd"}});
    let runs = [
        ("origin_user", vec![&click], TrustLabel::UserDirect),
        (
            "origin_plugin",
            vec![&command, &click],
            TrustLabel::UntrustedPlugin,
        ),
    ];
    for (name, script, expected) in runs {
        let server = start_worker().await;
        let (dir, workspace) = scratch(name);
        let pointer = Arc::new(RecordingPointer::default());
        let (mut deps, _) = deps(&server, &dir, &workspace, "owner");
        deps.native = Arc::new(
            NativeTools::new(
                workspace.clone(),
                ToolConfig {
                    brain_dir: dir.join("brain"),
                    role: "owner".into(),
                    ..ToolConfig::default()
                },
                WorkerClient::new(&server.origin),
            )
            .with_pointer(Arc::clone(&pointer) as Arc<dyn PointerActuator>),
        );
        *server.worker.completions.lock().expect("lock") = script
            .iter()
            .map(ToString::to_string)
            .chain([FINAL.to_string()])
            .collect();
        let mut ctx = AgentRunContext::new();
        ctx.state = AgentState::Executing;
        Runtime::new(deps)
            .execute(&mut ctx, &request())
            .await
            .expect("execute");
        assert_eq!(*pointer.origins.lock().expect("lock"), [expected], "{name}");
    }
}

fn button(id: &str, label: &str, y: f64) -> UiElement {
    UiElement {
        id: id.into(),
        role: "AXButton".into(),
        label: label.into(),
        value: None,
        frame: LogicalRect {
            x: 10.0,
            y,
            width: 80.0,
            height: 20.0,
        },
        enabled: true,
        focused: false,
        secure: false,
        actions: vec!["AXPress".into()],
        children: Vec::new(),
    }
}

/// A desktop with one "Save" and two "Send later" buttons.
#[derive(Debug, Default)]
struct SeeingPointer {
    clicks: Mutex<Vec<(InputEvent, TrustLabel)>>,
}

impl PointerActuator for SeeingPointer {
    fn status(&self) -> Value {
        json!({"available": true})
    }

    fn outline(&self) -> lattice_harness_api::BoxFuture<'_, Option<ScreenOutline>> {
        let logical = LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        };
        let snapshot = UiSnapshot {
            app_bundle_id: "org.example.mail".into(),
            app_name: "Mail".into(),
            window_title: "Draft".into(),
            elements: vec![
                button("save", "Save", 10.0),
                button("first", "Send later", 50.0),
                button("second", "Send later", 90.0),
            ],
            display: DisplayInfo {
                display_id: 1,
                scale_factor: 1.0,
                logical,
                pixel_width: 400,
                pixel_height: 300,
            },
            captured_ms: 0,
            truncated: false,
        };
        let outline = ScreenOutline::of(&snapshot, 1, LayoutEpoch::default());
        Box::pin(async move { Some(outline) })
    }

    fn actuate<'a>(&'a self, request: PointerRequest<'a>) -> PointerFuture<'a> {
        self.clicks
            .lock()
            .expect("lock")
            .push((request.event, request.behalf.origin));
        Box::pin(async { Ok(()) })
    }
}

/// A model whose engine can hold it to a grammar.
#[derive(Debug, Default)]
struct HeldModel {
    replies: Mutex<VecDeque<String>>,
    short: Mutex<VecDeque<String>>,
    asked: Mutex<Vec<(u32, String, String)>>,
}

impl CompletionTransport for HeldModel {
    fn label(&self) -> String {
        "held".into()
    }

    fn complete<'a>(&'a self, _request: Completion<'a>) -> CompletionFuture<'a> {
        let reply = self.replies.lock().expect("lock").pop_front();
        Box::pin(async move { Ok(reply.unwrap_or_default()) })
    }

    fn constrained<'a>(
        &'a self,
        _scope: Option<&'a lattice_harness_api::exec::ExecContext>,
        request: Completion<'a>,
        grammar: &'a str,
    ) -> CompletionFuture<'a> {
        self.asked.lock().expect("lock").push((
            request.max_tokens,
            request.message.to_string(),
            grammar.to_string(),
        ));
        let reply = self.short.lock().expect("lock").pop_front();
        Box::pin(async move { Ok(reply.unwrap_or_default()) })
    }
}

struct Clicked {
    clicks: Vec<(InputEvent, TrustLabel)>,
    asked: Vec<(u32, String, String)>,
    decisions: Vec<Value>,
}

async fn click_on(name: &str, label: &str, short: &[&str]) -> Clicked {
    let server = start_worker().await;
    let (dir, workspace) = scratch(name);
    let pointer = Arc::new(SeeingPointer::default());
    let click = json!({"thoughts": "t", "action": "computer_click", "args": {"element": label}});
    let model = Arc::new(HeldModel {
        replies: Mutex::new([click.to_string(), FINAL.to_string()].into()),
        short: Mutex::new(short.iter().map(ToString::to_string).collect()),
        asked: Mutex::default(),
    });
    let (mut deps, _) = deps(&server, &dir, &workspace, "owner");
    deps.worker = WorkerClient::new(&server.origin)
        .with_direct_completion(Arc::clone(&model) as Arc<dyn CompletionTransport>);
    deps.native = Arc::new(
        NativeTools::new(
            workspace.clone(),
            ToolConfig {
                brain_dir: dir.join("brain"),
                role: "owner".into(),
                ..ToolConfig::default()
            },
            WorkerClient::new(&server.origin),
        )
        .with_pointer(Arc::clone(&pointer) as Arc<dyn PointerActuator>),
    );
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    Runtime::new(deps)
        .execute(&mut ctx, &request())
        .await
        .expect("execute");
    let clicks = std::mem::take(&mut *pointer.clicks.lock().expect("lock"));
    let asked = std::mem::take(&mut *model.asked.lock().expect("lock"));
    let decisions = ctx.trace.events.to_vec();
    Clicked {
        clicks,
        asked,
        decisions,
    }
}

fn clicked_at(done: &Clicked) -> Option<(f64, f64)> {
    match done.clicks.as_slice() {
        [(InputEvent::Click { at, .. }, _)] => Some((at.x, at.y)),
        _ => None,
    }
}

#[tokio::test]
async fn a_name_that_fits_one_element_is_clicked_without_asking_the_model() {
    let done = click_on("pick_one", "save", &[]).await;
    assert_eq!(clicked_at(&done), Some((50.0, 20.0)));
    assert_eq!(done.clicks[0].1, TrustLabel::UserDirect);
    assert!(done.asked.is_empty());
}

#[tokio::test]
async fn a_name_that_fits_several_is_settled_by_two_short_numbers() {
    let done = click_on("pick_several", "Send later", &["1,2"]).await;
    assert_eq!(clicked_at(&done), Some((50.0, 100.0)));
    assert_eq!(done.clicks[0].1, TrustLabel::ScreenPixels);
    let [(max_tokens, message, grammar)] = done.asked.as_slice() else {
        panic!("asked once: {:?}", done.asked);
    };
    assert_eq!(*max_tokens, 8);
    assert!(
        message.contains("2 Button \"Send later\" at 10,90"),
        "{message}"
    );
    assert!(grammar.contains("index ::= \"1\" | \"2\""), "{grammar}");
    assert!(done
        .decisions
        .iter()
        .any(|event| event["decision"] == "ui_element_resolved" && event["by"] == "choice"));
}

#[tokio::test]
async fn an_answer_that_was_not_offered_clicks_nothing() {
    for (name, reply) in [
        ("pick_none", "0,1"),
        ("pick_other", "1,7"),
        ("pick_words", "the second one"),
    ] {
        let done = click_on(name, "Send later", &[reply]).await;
        assert!(done.clicks.is_empty(), "{reply}: {:?}", done.clicks);
        assert!(done
            .decisions
            .iter()
            .any(|event| event["decision"] == "ui_element_ambiguous"));
    }
}
