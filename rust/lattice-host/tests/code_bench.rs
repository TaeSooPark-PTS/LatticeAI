//! Tests that a run writes are tried on broken copies of the code, and builds run in the sandbox.
//! Everything goes through the front door of the product.

#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/turns.rs"]
mod turns;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::http::Method;
use axum::routing::post;
use axum::{Json, Router};
use lattice_agent::tools::sandbox::{resolve_isolated_agent_root, IsolatedRootSpec};
use lattice_host::gateway::agent_bind::{bind_agent_run, AgentBindState};
use lattice_host::gateway::product::product_router;
use serde_json::{json, Value};

use product_controls::{product, product_with_worker, request};

const EMAIL: &str = "owner@lattice.test";
const CODE: &str = "export function 배송비(금액) {\n  if (금액 >= 50000) {\n    return 0;\n  }\n  return 3000;\n}\n";
const HEAD: &str = "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { 배송비 } from './shipping.js';\n\n";
const STRONG: &str = "test('5만원부터 무료 배송이다', () => {\n  assert.equal(배송비(50000), 0);\n  assert.equal(배송비(49999), 3000);\n});\n";
const WEAK: &str = "test('배송비를 계산한다', () => {\n  배송비(50000);\n  assert.ok(true);\n});\n";

type Replies = Arc<Mutex<VecDeque<Value>>>;

struct App {
    dir: tempfile::TempDir,
    router: Router,
    token: String,
    replies: Replies,
}

fn action(name: &str, args: Value) -> Value {
    json!({"action": name, "args": args})
}

fn write(path: &str, content: &str) -> Value {
    action("write_file", json!({"path": path, "content": content}))
}

fn finished() -> [Value; 2] {
    [
        json!({"action": "final", "message": "배송비 코드와 테스트를 정리했습니다."}),
        json!({"action": "verdict", "verdict": "PASS", "next_state": "DONE", "reason": "확인했습니다.",
               "corrections": []}),
    ]
}

impl App {
    async fn open(role: &str) -> Self {
        let replies = Replies::default();
        let queue = replies.clone();
        let app = Router::new().route(
            "/agent/llm",
            post(move |Json(_): Json<Value>| async move {
                let reply = queue.lock().unwrap().pop_front();
                Json(json!({"text": reply.map(|reply| reply.to_string()).unwrap_or_default()}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let (state, tokens) = product_with_worker(dir.path(), &[EMAIL], &origin);
        let mut users = state.auth.users().load();
        let mut user = users.get(EMAIL).unwrap().clone();
        user.insert("role".into(), json!(role));
        users.insert(EMAIL, user);
        state.auth.users().save(&users).unwrap();
        let bind = AgentBindState::from_product(&state);
        let router = product_router(&state)
            .layer(axum::middleware::from_fn_with_state(bind, bind_agent_run));
        Self {
            dir,
            router,
            token: tokens[0].clone(),
            replies,
        }
    }

    fn file(&self, path: &str) -> PathBuf {
        resolve_isolated_agent_root(&IsolatedRootSpec {
            base_root: self.dir.path().join("agent"),
            user_id: Some(EMAIL.into()),
            tenant_id: None,
            workspace_id: None,
            shared_authorized: false,
            require_user_isolation: true,
        })
        .unwrap()
        .join(path)
    }

    fn put(&self, path: &str, content: &str) {
        let target = self.file(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, content).unwrap();
    }

    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.file(path)).ok()
    }

    async fn call(&self, path: &str, body: Value) -> Value {
        let (status, _, value) =
            request(&self.router, Method::POST, path, &self.token, None, body).await;
        assert_eq!(status, 200, "{path}: {value}");
        value
    }

    async fn ask(&self, message: &str, mode: &str, steps: Vec<Value>) -> Value {
        let plan = json!({"action": "plan", "goal": message, "steps": steps
            .iter()
            .filter(|step| step["action"] != "final" && step["action"] != "verdict")
            .map(|step| json!({"action": step["action"], "args": {"path": step["args"]["path"]}}))
            .collect::<Vec<_>>()});
        self.replies.lock().unwrap().push_back(plan);
        self.replies.lock().unwrap().extend(steps);
        let body = json!({"message": message, "language_hint": "Korean", "permission_mode": mode});
        let first = self.call("/agent", body).await;
        let Some(token) = first["approval"]["token"].as_str() else {
            return first;
        };
        let body = json!({"run_id": first["run_id"], "approval_token": token, "approved": true});
        self.call("/agent/resume", body).await
    }
}

fn can_run(found: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let installed = std::env::split_paths(&path).any(|folder| folder.join(found).is_file());
    let profile = lattice_harness_api::code::SandboxProfile::workspace_default("/");
    installed
        && lattice_sandbox::platform_isolation(&profile)
            .unmet()
            .is_empty()
}

#[tokio::test]
async fn a_test_that_checks_nothing_is_refused_and_a_real_one_is_kept() {
    let _turn = turns::take().await;
    if !can_run("node") {
        return;
    }
    let app = App::open("user").await;
    app.put("shipping.js", CODE);
    let mut steps = vec![
        write("shipping.test.js", &format!("{HEAD}{WEAK}")),
        write("shipping.test.js", &format!("{HEAD}{STRONG}")),
    ];
    steps.extend(finished());
    let done = app
        .ask(
            "shipping.js를 검사하는 shipping.test.js 테스트를 만들어줘",
            "trusted",
            steps,
        )
        .await;
    let refused = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["test_proof"]["verdict"] == "weak")
        .unwrap_or_else(|| panic!("{done}"));
    assert!(refused["error"]
        .as_str()
        .unwrap()
        .contains("배송비를 계산한다"));
    assert_eq!(done["final_state"], "DONE", "{done}");
    assert_eq!(done["tests"][0]["verdict"], "proven", "{done}");
    assert_eq!(done["tests"][0]["path"], "shipping.test.js");
    assert_eq!(
        app.read("shipping.test.js").unwrap(),
        format!("{HEAD}{STRONG}")
    );
    assert_eq!(
        app.read("shipping.js").unwrap(),
        CODE,
        "the code is never touched"
    );
}

#[tokio::test]
async fn a_test_written_before_its_code_is_judged_when_the_code_is_there() {
    let _turn = turns::take().await;
    if !can_run("node") {
        return;
    }
    let app = App::open("user").await;
    let weak = write("shipping.test.js", &format!("{HEAD}{WEAK}"));
    let mut steps = vec![weak.clone(), write("shipping.js", CODE)];
    steps.extend(finished().into_iter().take(1));
    steps.push(weak);
    steps.extend(finished());
    let done = app
        .ask(
            "배송비 코드 shipping.js와 shipping.test.js를 만들어줘",
            "trusted",
            steps,
        )
        .await;
    assert_eq!(done["final_state"], "NEEDS_REVIEW", "{done}");
    assert!(done["response"]
        .as_str()
        .unwrap()
        .contains("통과하는 테스트"));
    let created = done["created_files"].to_string();
    assert!(created.contains("shipping.js") && !created.contains("shipping.test.js"));
    assert_eq!(
        app.read("shipping.test.js"),
        None,
        "the useless test is gone"
    );
    let dropped = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|step| step["dropped_tests"] == json!(["shipping.test.js"]));
    assert!(dropped, "{done}");
}

#[tokio::test]
async fn a_test_that_cannot_be_tried_is_left_to_the_person() {
    let _turn = turns::take().await;
    let app = App::open("user").await;
    let mut steps = vec![write(
        "tests/fee.rs",
        "#[test]\nfn 배송비() {\n    assert!(true);\n}\n",
    )];
    steps.extend(finished());
    let done = app
        .ask(
            "배송비를 검사하는 러스트 테스트 tests/fee.rs를 만들어줘",
            "trusted",
            steps,
        )
        .await;
    assert_eq!(done["final_state"], "NEEDS_REVIEW", "{done}");
    assert_eq!(done["tests"][0]["reason"], "unsupported");
    let said = done["response"].as_str().unwrap();
    assert!(
        said.contains("확인하지 못한 테스트") && said.contains("tests/fee.rs"),
        "{said}"
    );
}

#[tokio::test]
async fn a_change_that_empties_a_test_is_not_even_proposed() {
    let _turn = turns::take().await;
    if !can_run("node") {
        return;
    }
    let app = App::open("user").await;
    app.put("shipping.js", CODE);
    app.put("shipping.test.js", &format!("{HEAD}{STRONG}"));
    let mut steps = vec![action(
        "edit_file",
        json!({"path": "shipping.test.js",
               "old_string": "  assert.equal(배송비(50000), 0);\n  assert.equal(배송비(49999), 3000);\n",
               "new_string": "  assert.ok(배송비);\n"}),
    )];
    steps.extend(finished());
    let done = app
        .ask("shipping.test.js 테스트를 간단하게 고쳐줘", "strict", steps)
        .await;
    let steps = done["steps"].to_string();
    assert!(
        steps.contains("WEAK_TEST") && !steps.contains("proposal_id"),
        "{done}"
    );
    assert_eq!(
        app.read("shipping.test.js").unwrap(),
        format!("{HEAD}{STRONG}")
    );
}

#[tokio::test]
async fn a_build_asked_for_in_a_run_stays_in_the_sandbox() {
    let _turn = turns::take().await;
    if !can_run("npm") {
        return;
    }
    let app = App::open("admin").await;
    let secret = app.dir.path().join("users.json");
    // WHY: `echo` writes in the old code page of a Windows computer, which may know no Korean.
    let (word, script) = if cfg!(windows) {
        (
            "built",
            format!("type {} & echo built> dist.txt", secret.display()),
        )
    } else {
        (
            "빌드",
            format!("cat {}; echo 빌드 > dist.txt", secret.display()),
        )
    };
    app.put(
        "package.json",
        &json!({"scripts": {"build": script}}).to_string(),
    );
    let mut steps = vec![action("build_project", json!({"path": "."}))];
    steps.extend(finished());
    let done = app.ask("이 프로젝트를 빌드해줘", "bypass", steps).await;
    let built = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["action"] == "build_project" && step["result"].is_object())
        .unwrap_or_else(|| panic!("{done}"));
    assert!(built["result"]["sandbox"].is_string(), "{built}");
    assert!(!built.to_string().contains("owner@lattice.test"), "{built}");
    assert_eq!(app.read("dist.txt").unwrap().trim_end(), word);
}

#[test]
fn the_product_opens_without_a_worker() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = product(dir.path(), &[EMAIL]);
    assert!(state.loop_config.bench.is_some());
}
