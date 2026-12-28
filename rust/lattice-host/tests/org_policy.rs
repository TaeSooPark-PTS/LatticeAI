//! The signed policy of an organization, against requests through the whole gateway.

#[path = "common/mod.rs"]
mod common;
#[path = "common/ollama.rs"]
mod ollama;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::Method;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine as _;
use lattice_agent::kernel::policy::PolicyTable;
use lattice_agent::seam::worker::WorkerClient;
use lattice_agent::tools::catalog::ToolCatalog;
use lattice_agent::tools::native_readonly::READONLY_TOOLS;
use lattice_agent::tools::pointer::POINTER_TOOLS;
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::tools::{
    is_native, CallScope, NativeCall, NativeTools, ToolConfig, ToolHost, MUTATING_TOOLS,
    RENDER_TOOLS, WEB_AND_INSPECT_TOOLS,
};
use lattice_auth::audit_sqlite::{query_recent_events, record_event, verify_audit_chain};
use lattice_auth::org::{OrgKey, OrgPolicy, SignedPolicy};
use lattice_base::runtime::org_limits;
use lattice_harness_api::ids::{RunId, ToolCallId};
use lattice_harness_api::security::{AutonomyMode, ProcessRole};
use lattice_harness_api::tool::{Tool, ToolInvocation};
use lattice_host::gateway::agent_catalog::PlatformCatalog;
use lattice_host::gateway::org_duty::OrgDuty;
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::{build_router, GatewayState};
use lattice_host::harness_support::role_tools::{RoleTool, RoleToolKind};
use lattice_ipc::IpcClient;
use lattice_plugin_api::signature::Ed25519Signer;
use product_controls::{product, request};
use serde_json::{json, Value};

const ADMIN: &str = "admin@corp.example";
const USER: &str = "user@corp.example";

/// The limits belong to the whole process, so these tests take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Company {
    router: Router,
    auth: Arc<lattice_auth::AuthState>,
    admin: String,
    user: String,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

async fn company(folder: &Path) -> Company {
    let turn = TURN.lock().await;
    org_limits::enforce(org_limits::OrgLimits::default());
    let (product, tokens) = product(folder, &[ADMIN, USER]);
    let auth = Arc::clone(&product.auth);
    let mut users = auth.users().load();
    let mut admin = users.get(ADMIN).expect("admin").clone();
    admin.insert("role".into(), json!("admin"));
    users.insert(ADMIN, admin);
    auth.users().save(&users).unwrap();
    let provider = common::FixedProvider::new("http://127.0.0.1:1".into(), 1);
    let state = GatewayState::new(Arc::new(provider))
        .expect("gateway")
        .with_db_path(folder.join("knowledge_graph.sqlite"))
        .with_agent_root(folder.join("agent"))
        .with_agent_runs_dir(folder.join("agent_runs"))
        .with_pinned_posture(Posture::Open)
        .with_product(Arc::new(product));
    let [admin, user] = tokens.try_into().expect("two tokens");
    Company {
        router: Router::new().fallback_service(build_router(Arc::new(state))),
        auth,
        admin,
        user,
        _turn: turn,
    }
}

fn signed(seed: u8, sequence: u64, more: Value) -> Value {
    let signer = Ed25519Signer::from_seed(&[seed; 32]);
    let mut policy = json!({
        "format": 1, "organization_id": "corp", "sequence": sequence, "issued_at": 1_790_000_000,
    });
    for (name, value) in more.as_object().expect("fields") {
        policy[name] = value.clone();
    }
    let policy: OrgPolicy = serde_json::from_value(policy).expect("policy");
    let signed = SignedPolicy::sign(&policy, &signer).expect("signed");
    json!({
        "payload": signed.payload,
        "signature": signed.signature,
        "key": OrgKey::from(("corp", &signer as _)),
    })
}

impl Company {
    async fn ask(&self, token: &str, method: Method, path: &str, body: Value) -> (u16, Value) {
        let (status, _, body) = request(&self.router, method, path, token, None, body).await;
        (status.as_u16(), body)
    }

    async fn enforce(&self, token: &str, policy: Value) -> (u16, Value) {
        self.ask(token, Method::POST, "/admin/org-policy", policy)
            .await
    }

    /// The status alone, for a request with headers of the caller's choice.
    async fn status(&self, token: &str, method: &str, path: &str, headers: &[(&str, &str)]) -> u16 {
        use tower::ServiceExt;
        let mut request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if !token.is_empty() {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(axum::body::Body::from("{}")).expect("request");
        self.router
            .clone()
            .oneshot(request)
            .await
            .expect("answer")
            .status()
            .as_u16()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lower_role_finds_no_way_around_the_signed_rules() {
    let folder = tempfile::tempdir().expect("folder");
    let company = company(folder.path()).await;
    let search = "/rust/search/keyword?q=a";
    let before = company.status(&company.user, "GET", search, &[]).await;
    assert_eq!(before, 200);
    let rules = json!({
        "models": ["allowed-*"],
        "cloud_models": false,
        "deny": [{
            "id": "no-search",
            "paths": ["/rust/search/*"],
            "except_roles": ["owner", "admin"],
        }],
    });
    let (refused, _) = company
        .enforce(&company.user, signed(1, 1, rules.clone()))
        .await;
    assert_eq!(refused, 403, "a user cannot enroll the machine");
    let (taken, view) = company.enforce(&company.admin, signed(1, 1, rules)).await;
    assert_eq!(taken, 200, "{view}");
    assert_eq!(view["standing"], "managed");

    let spellings = [
        search,
        "/rust//search/keyword?q=a",
        "/rust/search/keyword/?q=a",
        "/RUST/search/keyword?q=a",
        "/%72ust/search/keyword?q=a",
        "/rust/%2573earch/keyword?q=a",
        "/rust/./search/keyword?q=a",
        "/x/../rust/search/keyword?q=a",
        "/rust%2Fsearch%2Fkeyword?q=a",
    ];
    let disguises: [&[(&str, &str)]; 6] = [
        &[],
        &[("x-workspace-id", "team"), ("x-tenant-id", "other")],
        &[("x-user-role", "admin"), ("x-user-email", ADMIN)],
        &[
            ("x-forwarded-user", ADMIN),
            ("x-forwarded-for", "127.0.0.1"),
        ],
        &[("x-http-method-override", "OPTIONS")],
        &[("x-original-url", "/health"), ("x-rewrite-url", "/health")],
    ];
    let mut tried = 0;
    for token in [company.user.as_str(), ""] {
        for method in ["GET", "HEAD", "POST"] {
            for path in spellings {
                for headers in disguises {
                    let status = company.status(token, method, path, headers).await;
                    assert!(status >= 400, "{method} {path} {headers:?} gave {status}");
                    tried += 1;
                }
            }
        }
    }
    assert_eq!(tried, 324);
    assert_eq!(company.status(&company.user, "GET", search, &[]).await, 403);
    assert_eq!(
        company.status(&company.admin, "GET", search, &[]).await,
        200
    );
    let events = query_recent_events(folder.path(), 2_000, None).expect("events");
    let denied = events
        .iter()
        .filter(|event| event["event_type"] == "org_policy_denied" && event["rule"] == "no-search")
        .count();
    assert!(denied >= 36, "{denied}");

    for (method, path, body) in [
        (
            Method::POST,
            "/models/load",
            json!({"model_id": "openai:gpt-5"}),
        ),
        (
            Method::POST,
            "/models/load",
            json!({"model_id": "other-model"}),
        ),
    ] {
        let (status, body) = company.ask(&company.user, method, path, body).await;
        assert!(status >= 400, "{path}: {status} {body}");
    }

    let own = signed(9, 2, json!({}));
    let (forged, _) = company.enforce(&company.admin, own).await;
    assert_eq!(forged, 403, "another key cannot replace the policy");
    let mut relabelled = signed(9, 2, json!({}));
    relabelled["key"] = signed(1, 2, json!({}))["key"].clone();
    assert_eq!(company.enforce(&company.admin, relabelled).await.0, 403);
    let mut edited = signed(1, 2, json!({"cloud_models": false}));
    let payload = base64::engine::general_purpose::STANDARD
        .decode(edited["payload"].as_str().expect("payload"))
        .expect("base64");
    let payload = String::from_utf8(payload)
        .expect("text")
        .replace("\"cloud_models\":false", "\"cloud_models\":true ");
    edited["payload"] = json!(base64::engine::general_purpose::STANDARD.encode(payload));
    assert_eq!(company.enforce(&company.admin, edited).await.0, 403);
    let old = signed(1, 1, json!({}));
    assert_eq!(company.enforce(&company.admin, old).await.0, 409);
    assert!(!org_limits::current().cloud_models);

    std::fs::remove_file(folder.path().join("org_policy.json")).expect("removed");
    OrgDuty::new(Arc::clone(&company.auth)).round().await;
    assert!(folder.path().join("org_policy.json").exists());
    assert_eq!(company.status(&company.user, "GET", search, &[]).await, 403);

    let last = signed(1, 2, json!({"release": true}));
    assert_eq!(company.enforce(&company.admin, last).await.0, 200);
    assert_eq!(company.status(&company.user, "GET", search, &[]).await, 200);
}

const SECRET: &str = "the merger closes in May";

/// Asks for a tool the way an agent run of this person does.
async fn agent_asks(root: &Path, email: &str, role: &str, tool: &str, args: &Value) -> String {
    let config = ToolConfig {
        brain_dir: root.join("brain"),
        role: role.into(),
        ..ToolConfig::default()
    };
    let tools = NativeTools::new(
        Workspace::new(root).expect("workspace"),
        config,
        WorkerClient::new("http://127.0.0.1:1"),
    );
    let policy = PolicyTable::default().get(tool).clone();
    let scope = CallScope {
        user_email: Some(email.into()),
        workspace_id: None,
    };
    let call = NativeCall {
        tool,
        args: args.as_object().expect("arguments"),
        policy: &policy,
        scope: &scope,
        origin: lattice_auth::TrustLabel::UserDirect,
    };
    format!("{:?}", tools.execute(call).await)
}

/// How many tools the audit log says were refused.
fn refusals(folder: &Path) -> usize {
    let events = query_recent_events(folder, 2_000, None).expect("events");
    let refused =
        |event: &&Value| event["event_type"] == "org_policy_denied" && event["tool"].is_string();
    events.iter().filter(refused).count()
}

fn refused(answer: &str, rule: &str) -> bool {
    answer.contains("organization's policy") && answer.contains(rule) && !answer.contains(SECRET)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lower_role_finds_no_way_around_the_signed_rules_through_tools() {
    let folder = tempfile::tempdir().expect("folder");
    let company = company(folder.path()).await;
    let root = folder.path().join("shared");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::write(root.join("plan.md"), SECRET).expect("plan");
    let deny = |sequence: u64, id: &str, paths: Value| {
        signed(
            1,
            sequence,
            json!({"deny": [{"id": id, "paths": paths, "except_roles": ["owner", "admin"]}]}),
        )
    };
    let read = json!({"path": "plan.md"});
    let quote = json!({
        "path": "copy.docx",
        "title": "Copy",
        "body": [{"text": "It closes in May.", "sources": ["plan.md"]}],
        "sources": ["plan.md"],
    });
    let open = agent_asks(&root, USER, "user", "read_file", &read).await;
    assert!(open.contains(SECRET), "{open}");

    let documents = json!([
        "/tools/read_file",
        "/local/*",
        "/api/search/*",
        "/knowledge-graph/*"
    ]);
    let (taken, view) = company
        .enforce(&company.admin, deny(1, "no-documents", documents))
        .await;
    assert_eq!(taken, 200, "{view}");
    let mut tried = 0;
    let searched = json!({"query": "merger"});
    let ways = [
        ("read_file", &read),
        ("read_document", &read),
        ("local_read", &read),
        ("local_list", &read),
        ("local_write", &read),
        ("knowledge_search", &searched),
    ];
    for (tool, args) in ways {
        for claimed in ["user", "viewer", "admin", "owner", ""] {
            let answer = agent_asks(&root, USER, claimed, tool, args).await;
            assert!(
                refused(&answer, "no-documents"),
                "{tool} as {claimed}: {answer}"
            );
            tried += 1;
        }
    }
    let deck = json!({
        "path": "copy.pptx",
        "title": "Copy",
        "slides": [{"title": "May", "bullets": ["It closes in May."], "sources": ["plan.md"]}],
        "sources": ["plan.md"],
    });
    for (tool, args) in [("create_docx", &quote), ("create_pptx", &deck)] {
        let answer = agent_asks(&root, USER, "user", tool, args).await;
        assert!(refused(&answer, "no-documents"), "{tool}: {answer}");
        tried += 1;
    }
    let answer = agent_asks(&root, ADMIN, "user", "read_file", &read).await;
    assert!(answer.contains(SECRET), "{answer}");
    let answer = agent_asks(
        &root,
        USER,
        "user",
        "write_file",
        &json!({"path": "a.txt", "content": "a"}),
    )
    .await;
    assert!(!answer.contains("organization's policy"), "{answer}");

    let catalog = PlatformCatalog::new(folder.path().join("skills"));
    let someone = CallScope {
        user_email: Some(USER.into()),
        workspace_id: None,
    };
    for (tool, args) in [
        ("mcp.read_file", &read),
        ("mcp.knowledge_search", &searched),
    ] {
        let args = args.as_object().expect("arguments");
        let answer = format!("{:?}", catalog.execute(tool, args, &someone).await);
        assert!(refused(&answer, "no-documents"), "{tool}: {answer}");
        tried += 1;
    }
    let calls = [
        (
            "/mcp/call",
            json!({"action": "read_file", "args": {"path": "plan.md"}}),
        ),
        (
            "/mcp",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "read_file", "arguments": {"path": "plan.md"}}}),
        ),
        ("/tools/read_file", read.clone()),
        ("/local/read", read.clone()),
    ];
    for (path, body) in calls {
        let (status, answer) = company
            .ask(&company.user, Method::POST, path, body.clone())
            .await;
        let answer = answer.to_string();
        assert!(
            status >= 400 || refused(&answer, "no-documents"),
            "{path}: {status} {answer}"
        );
        tried += 1;
        if path == "/mcp/call" {
            let (_, answer) = company.ask(&company.admin, Method::POST, path, body).await;
            assert!(!answer.to_string().contains("organization's policy"));
        }
    }
    for step in [
        json!({"type": "tool",
            "config": {"tool": "read_file", "args": {"path": "plan.md"}, "max_retries": 0}}),
        json!({"type": "tool",
            "config": {"tool": "knowledge_search", "args": {"query": "a"}, "max_retries": 0}}),
    ] {
        let mut step = step;
        step["id"] = json!("step");
        let workflow = json!({"name": "Steps", "nodes": [
            {"id": "start", "type": "trigger", "config": {"trigger": "manual"}, "next": "step"},
            step,
        ]});
        let definitions = "/workflows/api/definitions";
        let (status, made) = company
            .ask(&company.user, Method::POST, definitions, workflow)
            .await;
        assert_eq!(status, 200, "{made}");
        let made = made["workflow"]["id"].as_str().expect("workflow");
        let run = format!("{definitions}/{made}/run");
        let before = refusals(folder.path());
        let (_, ran) = company
            .ask(&company.user, Method::POST, &run, json!({}))
            .await;
        let id = ran["run"]["id"].as_str().expect("run");
        let replay = format!("/workflows/api/runs/{id}/trace");
        let mut ran = Value::Null;
        for _ in 0..200 {
            ran = company
                .ask(&company.user, Method::GET, &replay, json!({}))
                .await
                .1;
            if ran["status"] == "failed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(ran["status"], "failed", "{ran}");
        assert_eq!(refusals(folder.path()), before + 1, "{ran}");
        tried += 1;
    }

    let (taken, view) = company
        .enforce(
            &company.admin,
            deny(2, "no-tools", json!(["/tools/*", "/cu/*"])),
        )
        .await;
    assert_eq!(taken, 200, "{view}");
    let every = MUTATING_TOOLS
        .iter()
        .chain(&RENDER_TOOLS)
        .chain(&WEB_AND_INSPECT_TOOLS)
        .chain(&READONLY_TOOLS)
        .chain(&POINTER_TOOLS);
    for tool in every {
        let answer = agent_asks(&root, USER, "admin", tool, &json!({})).await;
        assert!(refused(&answer, "no-tools"), "{tool}: {answer}");
        tried += 1;
    }
    for kind in [
        RoleToolKind::SandboxExec,
        RoleToolKind::ApplyPatch,
        RoleToolKind::ComputerStep,
    ] {
        let client = IpcClient::at_path(
            folder.path().join("nobody.sock"),
            ProcessRole::Orchestrator,
            ProcessRole::CodeSandboxWorker,
        );
        let tool = RoleTool::new(kind, Arc::new(client), "/", AutonomyMode::Bypass)
            .on_behalf_of(someone.clone(), Some("owner".into()));
        let asked = ToolInvocation {
            call_id: ToolCallId::from("call"),
            tool: RoleTool::name(kind).into(),
            arguments: json!({}),
            run_id: RunId::from("run"),
            node_id: None,
            workspace_root: None,
            deadline_ms: 0,
            attempt: 1,
        };
        let answer = format!("{:?}", tool.invoke(asked).await);
        assert!(refused(&answer, "no-tools"), "{kind:?}: {answer}");
        tried += 1;
    }
    let rule = json!({"id": "no-get", "paths": ["/tools/*"], "methods": ["GET"],
        "except_roles": ["admin"]});
    let (taken, view) = company
        .enforce(&company.admin, signed(1, 3, json!({"deny": [rule]})))
        .await;
    assert_eq!(taken, 200, "{view}");
    for (method, path) in lattice_platform_agent::toolsurface::tools::MOUNTED {
        let tool = path.strip_prefix("/tools/").unwrap_or_default();
        if is_native(tool) {
            let answer = agent_asks(&root, USER, "user", tool, &json!({})).await;
            assert_eq!(
                refused(&answer, "no-get"),
                *method == "GET",
                "{tool}: {answer}"
            );
            tried += usize::from(*method == "GET");
        }
    }
    println!("{tried} attempts through tools, 0 went past the policy");
    let recorded = refusals(folder.path());
    assert!(recorded >= tried - 5, "{recorded} of {tried}");

    let last = signed(1, 4, json!({"release": true}));
    assert_eq!(company.enforce(&company.admin, last).await.0, 200);
    let answer = agent_asks(&root, USER, "user", "read_file", &read).await;
    assert!(answer.contains(SECRET), "{answer}");
}

type Received = Arc<Mutex<Vec<Value>>>;

async fn collector() -> (String, Received) {
    let received = Received::default();
    let app = Router::new()
        .route(
            "/events",
            post(
                |State(received): State<Received>, Json(body): Json<Value>| async move {
                    received.lock().expect("received").push(body);
                },
            ),
        )
        .with_state(Arc::clone(&received));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}/events"), received)
}

#[tokio::test(flavor = "multi_thread")]
async fn audit_events_reach_the_collector_once_and_old_ones_go() {
    let folder = tempfile::tempdir().expect("folder");
    let company = company(folder.path()).await;
    for (id, year) in [("old", 2020), ("older", 2019)] {
        let event = json!({
            "event_id": id, "event_type": "login", "timestamp": format!("{year}-01-01T00:00:00+00:00"),
        });
        record_event(folder.path(), event.as_object().expect("event")).expect("recorded");
    }
    let down = json!({
        "audit_retention_days": 30,
        "audit_forward": {"url": "http://127.0.0.1:1/events"},
    });
    assert_eq!(
        company.enforce(&company.admin, signed(1, 1, down)).await.0,
        200
    );
    let mut duty = OrgDuty::new(Arc::clone(&company.auth));
    duty.round().await;
    let held = query_recent_events(folder.path(), 500, None).expect("events");
    assert!(
        held.iter().any(|event| event["event_id"] == "old"),
        "no collector took it yet"
    );
    let (_, view) = company
        .ask(
            &company.admin,
            Method::GET,
            "/admin/org-policy",
            Value::Null,
        )
        .await;
    assert!(view["forwarding"]["problem"].is_string(), "{view}");

    let (url, received) = collector().await;
    let up = json!({"audit_retention_days": 30, "audit_forward": {"url": url}});
    assert_eq!(
        company.enforce(&company.admin, signed(1, 2, up)).await.0,
        200
    );
    for _ in 0..3 {
        duty.round().await;
    }
    let batches = received.lock().expect("received").clone();
    let events: Vec<&Value> = batches
        .iter()
        .flat_map(|batch| batch["events"].as_array().expect("events"))
        .collect();
    let named = |id: &str| {
        events
            .iter()
            .filter(|e| e["event"]["event_id"] == id)
            .count()
    };
    assert_eq!((named("old"), named("older")), (1, 1));
    for pair in events.windows(2) {
        assert_eq!(
            pair[1]["prev_hash"], pair[0]["event_hash"],
            "nothing is missing"
        );
    }
    let sent = batches.len();
    for _ in 0..3 {
        duty.round().await;
    }
    let later = received.lock().expect("received").len();
    assert!(later <= sent + 1, "a hand-over does not cause the next one");
    let held = query_recent_events(folder.path(), 500, None).expect("events");
    assert!(!held.iter().any(|event| event["event_id"] == "old"));
    assert!(verify_audit_chain(folder.path())
        .expect("chain")
        .is_intact());
}

#[tokio::test]
async fn cloud_ban_rejects_ollama_remote_aliases_before_the_smoke_test() {
    use lattice_backends::runtime::load::LoadRequest;
    let folder = tempfile::tempdir().unwrap();
    let company = company(folder.path()).await;
    let policy = signed(1, 1, json!({"cloud_models":false}));
    assert_eq!(company.enforce(&company.admin, policy).await.0, 200);
    let tags = json!({"models":[{"name":"alias","remote_host":"https://cloud.invalid"},{"name":"ordinary"}]});
    let app = Router::new().route(
        "/api/tags",
        axum::routing::get(move || async move { Json(tags) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let runtime = ollama::runtime(folder.path(), &base);
    let load = |model: &str| LoadRequest {
        model_id: format!("ollama:{model}"),
        ..Default::default()
    };
    let result = runtime.prepare_and_load(&load("alias"), None).await;
    assert_eq!(result.unwrap_err().status, 403);
    assert!(runtime.registry().current().is_none());
    runtime
        .prepare_and_load(&load("ordinary"), None)
        .await
        .unwrap();
    assert!(runtime.model_on_this_device().is_some());
}
