//! A deck that the agent makes names its sources, and is reported when one of them changes.
//! Everything goes through the front door of the product.

#[allow(dead_code)]
#[path = "common/product_controls.rs"]
mod product_controls;

use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex};

use axum::http::Method;
use axum::routing::post;
use axum::{Json, Router};
use lattice_agent::tools::sandbox::{resolve_isolated_agent_root, IsolatedRootSpec};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_host::gateway::agent_bind::{bind_agent_run, AgentBindState};
use lattice_host::gateway::product::product_router;
use lattice_store_api::graph::NodeSpec;
use serde_json::{json, Value};

use product_controls::{product_with_worker, request};

const EMAIL: &str = "owner@lattice.test";
const DECK: &str = "generated_presentations/sales.pptx";
const STALE: &str = "/knowledge-graph/references/stale";

type Shared<T> = Arc<Mutex<T>>;

struct App {
    dir: tempfile::TempDir,
    router: Router,
    token: String,
    graph: GraphWriter,
    replies: Shared<VecDeque<Value>>,
    prompts: Shared<Vec<String>>,
}

impl App {
    async fn open() -> Self {
        let replies = Shared::<VecDeque<Value>>::default();
        let prompts = Shared::<Vec<String>>::default();
        let (queue, seen) = (replies.clone(), prompts.clone());
        let model = Router::new().route(
            "/agent/llm",
            post(move |Json(asked): Json<Value>| async move {
                seen.lock().unwrap().push(asked.to_string());
                let reply = queue.lock().unwrap().pop_front();
                Json(json!({"text": reply.map(|reply| reply.to_string()).unwrap_or_default()}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let (state, tokens) = product_with_worker(dir.path(), &[EMAIL], &origin);
        let bind = AgentBindState::from_product(&state);
        let router = product_router(&state)
            .layer(axum::middleware::from_fn_with_state(bind, bind_agent_run));
        Self {
            dir,
            router,
            token: tokens[0].clone(),
            graph: state.graph.clone(),
            replies,
            prompts,
        }
    }

    fn knows(&self, id: &str, summary: &str, private_to: Option<&str>) {
        self.graph
            .upsert_nodes(&[NodeSpec {
                id: id.into(),
                node_type: "Fact".into(),
                title: "분기 매출".into(),
                summary: summary.into(),
                owner: Some(private_to.unwrap_or(EMAIL).into()),
                visibility: private_to.map(|_| "private".into()),
                ..NodeSpec::default()
            }])
            .unwrap();
    }

    async fn send(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        let (status, _, value) = request(&self.router, method, path, &self.token, None, body).await;
        (status.as_u16(), value)
    }

    async fn run(&self, steps: &[Value]) -> Value {
        let plan = json!({"action": "plan", "goal": "매출 발표 자료", "steps": steps
            .iter()
            .map(|step| json!({"action": step["action"], "args": {}}))
            .collect::<Vec<_>>()});
        let ends = [
            json!({"action": "final", "message": "발표 자료를 만들었습니다."}),
            json!({"action": "verdict", "verdict": "PASS", "next_state": "DONE",
                   "reason": "확인했습니다.", "corrections": []}),
        ];
        self.replies.lock().unwrap().clear();
        self.replies
            .lock()
            .unwrap()
            .extend([plan].into_iter().chain(steps.iter().cloned()).chain(ends));
        let body = json!({"message": "매출 발표 자료를 pptx로 만들어줘", "language_hint": "Korean",
                          "permission_mode": "trusted"});
        let (status, first) = self.send(Method::POST, "/agent", body).await;
        assert_eq!(status, 200, "{first}");
        let Some(token) = first["approval"]["token"].as_str() else {
            return first;
        };
        let body = json!({"run_id": first["run_id"], "approval_token": token, "approved": true});
        self.send(Method::POST, "/agent/resume", body).await.1
    }

    fn part(&self, file: &str, name: &str) -> String {
        let root = resolve_isolated_agent_root(&IsolatedRootSpec {
            base_root: self.dir.path().join("agent"),
            user_id: Some(EMAIL.into()),
            tenant_id: None,
            workspace_id: None,
            shared_authorized: false,
            require_user_isolation: true,
        })
        .unwrap();
        let bytes = std::fs::read(root.join(file)).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    }
}

fn deck(slides: &Value) -> Value {
    json!({"action": "create_pptx", "args": {
        "filename": "sales.pptx", "title": "매출", "slides": slides}})
}

#[tokio::test]
async fn a_deck_carries_its_sources_and_is_reported_when_one_changes() {
    let app = App::open().await;
    app.knows("fact:sales", "2분기 매출은 120억원이고 비중은 35%다.", None);
    let done = app
        .run(&[
            json!({"action": "knowledge_search", "args": {"query": "분기 매출"}}),
            deck(&json!([{"title": "요약", "bullets": [
                {"text": "2분기 매출은 120억원", "sources": ["fact:sales"]},
                {"text": "내년 매출은 150억원", "sources": ["fact:sales"]}]}])),
        ])
        .await;
    let made = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["action"] == "create_pptx")
        .unwrap_or_else(|| panic!("{done}"));
    assert_eq!(made["result"]["sources"], 1, "{made}");
    assert_eq!(
        made["result"]["undecided_numbers"],
        json!(["150억"]),
        "{made}"
    );
    assert!(
        app.prompts
            .lock()
            .unwrap()
            .iter()
            .any(|asked| asked.contains("fact:sales") && asked.contains("120억원이고")),
        "the search tells the agent which sources it may name"
    );

    let shown = app.part(DECK, "ppt/slides/slide2.xml");
    assert!(shown.contains("확인 필요"), "{shown}");
    let notes = app.part(DECK, "ppt/notesSlides/notesSlide2.xml");
    assert!(notes.contains("fact:sales"), "{notes}");

    let (_, before) = app.send(Method::GET, STALE, Value::Null).await;
    assert_eq!(before["total"], 0, "{before}");
    app.knows("fact:sales", "2분기 매출은 118억원이고 비중은 35%다.", None);
    let (_, after) = app
        .send(
            Method::GET,
            &format!("{STALE}?after={}", before["version"]),
            Value::Null,
        )
        .await;
    assert_eq!(after["total"], 2, "{after}");
    let copy = &after["references"][0];
    assert_eq!(copy["derived_id"], DECK, "{copy}");
    assert_eq!(copy["source_title"], "분기 매출", "{copy}");
}

#[tokio::test]
async fn a_deck_may_not_rest_on_what_belongs_to_someone_else() {
    let app = App::open().await;
    app.knows(
        "fact:secret",
        "비공개 매출은 77억원이다.",
        Some("other@lattice.test"),
    );
    let done = app
        .run(&[
            json!({"action": "knowledge_search", "args": {"query": "비공개 매출"}}),
            deck(&json!([{"title": "요약", "bullets": [
                {"text": "매출은 77억원", "sources": ["fact:secret"]}]}])),
        ])
        .await;
    assert!(!done["steps"].to_string().contains("77억원이다"), "{done}");
    let refused = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["action"] == "create_pptx")
        .unwrap_or_else(|| panic!("{done}"));
    assert!(refused["error"].is_string(), "{refused}");
}
