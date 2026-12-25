//! The signed policy of an organization, against requests through the whole gateway.

#[path = "common/mod.rs"]
mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::Method;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine as _;
use lattice_auth::audit_sqlite::{query_recent_events, record_event, verify_audit_chain};
use lattice_auth::org::{OrgKey, OrgPolicy, SignedPolicy};
use lattice_base::runtime::org_limits;
use lattice_host::gateway::org_duty::OrgDuty;
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::{build_router, GatewayState};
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
    auth.users().save(&users);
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
