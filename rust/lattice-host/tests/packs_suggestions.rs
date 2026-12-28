#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/pack_streams.rs"]
mod streams;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use axum::Router;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::packs::models::PackModels;
use lattice_host::gateway::packs::sign_ins::SignIns;
use lattice_host::gateway::packs::streams::Streams;
use lattice_host::gateway::packs::AppServices;
use lattice_host::gateway::product::product_router;
use lattice_ingest_pipeline::parse::read_workbook;
use lattice_packs::runs::{Finished, SavedFile};
use lattice_packs::services::{Caller, Services};
use lattice_plugin_api::types::{EffectRequest, Proposal, ProposalTarget, TrustLabel};
use lattice_render::{render_xlsx, Cell};
use lattice_retrieval::search_api::RetrievalApiState;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use lattice_store_api::mutation::{GraphWritePort, MutationBatch};
use serde_json::{json, Value};

use product_controls::{product, request};

const OWNER: &str = "owner@lattice.test";

struct Desk {
    state: OneDoorState,
    router: Router,
    token: String,
    services: AppServices,
    folder: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (state, tokens) = product(folder.path(), &[OWNER, "peer@lattice.test"]);
        let router = product_router(&state);
        let retrieval = RetrievalApiState::new(
            Arc::clone(&state.auth),
            Some(Arc::clone(&state.store)),
            state.config.clone(),
        )
        .with_graph(state.graph.clone());
        let services = AppServices {
            runtime: None,
            store: Arc::clone(&state.store),
            retrieval: Arc::new(retrieval),
            models: Arc::clone(&state.native_runtime.models),
            governance: state.governance.clone(),
            blobs: folder.path().into(),
            sign_ins: Arc::new(SignIns::open(folder.path())),
            streams: Streams::default(),
            inference: PackModels::installed(folder.path()),
        };
        Self {
            token: tokens[0].clone(),
            state,
            router,
            services,
            folder,
        }
    }

    fn root(&self, email: &str) -> std::path::PathBuf {
        lattice_platform_agent::governance::review_workspace::ReviewWorkspace::new(
            &self.state.governance,
        )
        .resolve(email, Some("personal"))
        .unwrap()
        .root()
        .to_owned()
    }

    async fn call(&self, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let workspace = Some("personal");
        let answer = request(&self.router, method, path, &self.token, workspace, body).await;
        (answer.0, answer.2)
    }

    /// Hands a result to the review queue and gives the new entries.
    async fn suggest(
        &self,
        proposals: Vec<Proposal>,
        effects: Vec<EffectRequest>,
        file: &[u8],
    ) -> Vec<Value> {
        let path = self.folder.path().join("0");
        std::fs::write(&path, file).unwrap();
        let result = Finished {
            output: json!({}),
            files: vec![SavedFile {
                name: "made".into(),
                media_type: "text/plain".into(),
                size: file.len() as u64,
                sha256: String::new(),
                path,
            }],
            proposals,
            effects,
            evidence: Vec::new(),
            label: TrustLabel::user_direct(),
        };
        let caller = Caller {
            user: OWNER.into(),
            workspace: "personal".into(),
        };
        self.services.propose(&caller, "maker", &result).unwrap();
        let path = "/automation/reviews?status=pending";
        let (_, answer) = self.call(Method::GET, path, json!({})).await;
        answer["items"].as_array().unwrap().clone()
    }

    async fn approve(&self, item: &Value) -> (StatusCode, Value) {
        let id = item["id"].as_str().unwrap();
        let path = format!("/automation/reviews/{id}/approve");
        self.call(Method::POST, &path, json!({})).await
    }
}

fn new_file(path: &str) -> Proposal {
    Proposal {
        target: ProposalTarget::NewFile(path.into()),
        format: "file".into(),
        patch: json!({"file": "made"}),
        summary: "테스트 추가".into(),
        evidence: Vec::new(),
    }
}

fn effect(kind: &str, payload: Value) -> EffectRequest {
    EffectRequest {
        kind: kind.into(),
        summary: "기한 알림".into(),
        payload,
    }
}

#[tokio::test]
async fn a_new_file_appears_only_after_approval_and_never_replaces_another() {
    let desk = Desk::new();
    let place = desk.root(OWNER).join("시험/재현.py");
    let text = "print('주문 3건')\n".as_bytes();
    let items = desk
        .suggest(vec![new_file("시험/재현.py")], Vec::new(), text)
        .await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["source"], "change_proposal");
    assert_eq!(items[0]["payload"]["diff"][3], "+print('주문 3건')");
    assert!(!place.exists());
    assert_eq!(desk.approve(&items[0]).await.0, StatusCode::OK);
    assert_eq!(std::fs::read(&place).unwrap(), text);

    let items = desk
        .suggest(vec![new_file("시험/재현.py")], Vec::new(), b"other\n")
        .await;
    assert_eq!(desk.approve(&items[0]).await.0, StatusCode::CONFLICT);
    assert_eq!(std::fs::read(&place).unwrap(), text);
}

#[tokio::test]
async fn a_file_that_is_no_text_is_written_byte_for_byte_inside_the_folder() {
    let desk = Desk::new();
    let bytes = [0xff, 0, 0xfe, b'a'];
    let items = desk
        .suggest(vec![new_file("cases/input.bin")], Vec::new(), &bytes)
        .await;
    let place = desk.root(OWNER).join("cases/input.bin");
    let peer = desk.root("peer@lattice.test").join("cases/input.bin");
    std::fs::create_dir_all(peer.parent().unwrap()).unwrap();
    std::fs::write(&peer, b"untouched").unwrap();
    assert!(!place.exists());
    assert_eq!(desk.approve(&items[0]).await.0, StatusCode::OK);
    assert_eq!(std::fs::read(place).unwrap(), bytes);

    assert_eq!(std::fs::read(&peer).unwrap(), b"untouched");
    let items = desk
        .suggest(vec![new_file("../outside.bin")], Vec::new(), &bytes)
        .await;
    assert_ne!(desk.approve(&items[0]).await.0, StatusCode::OK);
    assert!(!desk.folder.path().join("outside.bin").exists());
}

#[tokio::test]
async fn drafted_cells_reach_the_workbook_only_after_approval() {
    let desk = Desk::new();
    let place = desk.root(OWNER).join("가계부.xlsx");
    let peer = desk.root("peer@lattice.test").join("가계부.xlsx");
    let rows = [
        vec![Cell::Text("항목".into()), Cell::Text("금액".into())],
        vec![Cell::Text("식비".into()), Cell::Number(12000.0)],
    ];
    let before = render_xlsx("가계부", &rows).unwrap();
    std::fs::write(&place, &before).unwrap();
    std::fs::write(&peer, &before).unwrap();
    std::fs::write(desk.state.agent_root.join("가계부.xlsx"), b"unrelated").unwrap();
    let draft = |value: &str| Proposal {
        target: ProposalTarget::Document {
            document_id: "가계부.xlsx".into(),
            base_revision: "1".into(),
        },
        format: "cell-patch".into(),
        patch: json!({"target": "B3", "value": value, "change": "Formula", "revision": 1}),
        summary: "시트 변경".into(),
        evidence: Vec::new(),
    };
    let items = desk
        .suggest(vec![draft("=SUM(B2:B2)"), draft("=B2*2")], Vec::new(), b"")
        .await;
    assert_eq!(items.len(), 2);
    assert_eq!(std::fs::read(&place).unwrap(), before);
    let sum = items
        .iter()
        .find(|item| item["payload"]["patch"]["value"] == "=SUM(B2:B2)")
        .unwrap();
    assert_eq!(
        sum["payload"]["diff"],
        json!(["@@ 가계부!B3 @@", "+=SUM(B2:B2)"])
    );
    assert_eq!(desk.approve(sum).await.0, StatusCode::OK);
    let after = std::fs::read(&place).unwrap();
    assert_eq!(std::fs::read(&peer).unwrap(), before);
    let book = read_workbook("a.xlsx", &after).unwrap().unwrap();
    let formula = book.sheets[0].cells[&(2, 1)].formula.clone();
    assert_eq!(formula.as_deref(), Some("SUM(B2:B2)"));

    let late = items.iter().find(|item| item["id"] != sum["id"]).unwrap();
    let (status, answer) = desk.approve(late).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["detail"].as_str().unwrap().contains("changed after"));
    assert_eq!(std::fs::read(&place).unwrap(), after);
}

#[tokio::test]
async fn an_approved_deadline_becomes_something_to_do() {
    let desk = Desk::new();
    let asked = json!({"clause": "제4조", "reminder": "2027년 1월 5일", "obligations": ["갱신"]});
    let items = desk
        .suggest(Vec::new(), vec![effect("reminder.draft", asked)], b"")
        .await;
    let known = || {
        desk.state
            .store
            .with_read_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*), MAX(metadata_json) FROM nodes WHERE type = 'ActionItem'",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
                )?)
            })
            .unwrap()
    };
    assert_eq!(known().0, 0);
    let (status, answer) = desk.approve(&items[0]).await;
    assert_eq!(
        (status, &answer["status"]),
        (StatusCode::OK, &json!("approved"))
    );
    let (count, metadata) = known();
    let metadata: Value = serde_json::from_str(&metadata.unwrap()).unwrap();
    assert_eq!(count, 1);
    assert_eq!(metadata["due"]["on"], "2027-01-05");
    assert_eq!(metadata["status"], "open");
    assert_eq!(desk.approve(&items[0]).await.0, StatusCode::CONFLICT);
    assert_eq!(known().0, 1);
}

#[tokio::test]
async fn an_approved_drawing_becomes_a_board_of_the_canvas() {
    let desk = Desk::new();
    let node = |id: &str, title: &str| NodeSpec {
        id: id.into(),
        node_type: "Concept".into(),
        title: title.into(),
        owner: Some(OWNER.into()),
        workspace_id: Some("personal".into()),
        ..NodeSpec::default()
    };
    let edge = EdgeSpec {
        from_node: "a".into(),
        to_node: "b".into(),
        edge_type: "relates_to".into(),
        weight: 1.0,
        metadata: serde_json::Map::new(),
        legacy_label: None,
    };
    let batch = MutationBatch::overlay(vec![node("a", "주문"), node("b", "결제")], vec![edge]);
    desk.state.graph.commit(&batch).unwrap();
    let drawing = Proposal {
        target: ProposalTarget::Graph,
        format: "graph-mutation".into(),
        patch: json!({"positions": {"a": [20, 30], "b": [200, 30], "gone": [380, 30]}}),
        summary: "주문 흐름".into(),
        evidence: Vec::new(),
    };
    let items = desk.suggest(vec![drawing], Vec::new(), b"").await;
    let (status, answer) = desk.approve(&items[0]).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let (_, boards) = desk.call(Method::GET, "/canvas/boards", json!({})).await;
    assert_eq!(boards["boards"][0]["name"], "주문 흐름");
    let id = boards["boards"][0]["board_id"].as_str().unwrap();
    let (_, board) = desk
        .call(Method::GET, &format!("/canvas/boards/{id}"), json!({}))
        .await;
    let content: Value = serde_json::from_str(board["content"].as_str().unwrap()).unwrap();
    assert_eq!(content["cards"].as_array().unwrap().len(), 2);
    assert_eq!(content["cards"][0]["title"], "주문");
    assert_eq!(content["links"], json!([["node:a", "node:b"]]));
}

#[tokio::test]
async fn what_cannot_be_carried_out_is_told_and_stays_open() {
    let desk = Desk::new();
    let items = desk
        .suggest(Vec::new(), vec![effect("rocket.start", json!({}))], b"")
        .await;
    let (status, answer) = desk.approve(&items[0]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["detail"].as_str().unwrap().contains("rocket.start"));
    let path = format!("/automation/reviews/{}", items[0]["id"].as_str().unwrap());
    let (_, item) = desk.call(Method::GET, &path, json!({})).await;
    assert_eq!(item["status"], "pending");
}

#[tokio::test]
async fn nobody_can_write_a_suggestion_in_the_name_of_a_pack() {
    let desk = Desk::new();
    let forged = json!({
        "title": "x", "source": "pack", "kind": "pack_proposal",
        "payload": {"target": {"new_file": "forged.txt"}, "content": "YQ=="},
    });
    let (status, _) = desk.call(Method::POST, "/automation/reviews", forged).await;
    assert!(status.is_client_error());
    let disguised = json!({
        "title": "x", "source": "workflow_run", "kind": "pack_proposal",
        "payload": {"target": {"new_file": "forged.txt"}, "content": "YQ=="},
    });
    let (_, item) = desk
        .call(Method::POST, "/automation/reviews", disguised)
        .await;
    if item["id"].is_string() {
        assert_ne!(desk.approve(&item).await.0, StatusCode::OK);
    }
    assert!(!desk.state.agent_root.join("forged.txt").exists());
}
