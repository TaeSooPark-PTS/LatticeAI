#[allow(dead_code)]
mod common;

use common::brain::Install;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::temporal::stamp_temporal_fact;
use serde_json::{json, Value};

async fn ask(install: &Install, body: Value) -> (u16, Value) {
    let cookie = format!("session_token={}", install.token);
    let (status, _, text) = install
        .issue(&json!({
            "method": "POST",
            "path": "/api/brain/as-of/ask",
            "query": {},
            "request_headers": {"cookie": cookie, "x-lattice-language": "ko"},
            "request_body": body,
        }))
        .await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn seed(install: &Install) {
    let store =
        lattice_base::store::Store::open(&install.data_dir().join("knowledge_graph.sqlite"))
            .expect("store");
    let writer = GraphWriter::open(
        std::sync::Arc::new(store),
        install.data_dir().join("knowledge_graph_blobs"),
    )
    .expect("writer");
    let nodes = [
        ("firm", "Organization", "새길번역", "personal"),
        (
            "price-1",
            "Claim",
            "번역 계약 금액은 1,250만 원",
            "personal",
        ),
        (
            "price-2",
            "Claim",
            "번역 계약 금액은 1,400만 원",
            "personal",
        ),
        (
            "price-3",
            "Claim",
            "번역 계약 금액은 1,300만 원",
            "personal",
        ),
        (
            "elsewhere",
            "Claim",
            "번역 계약 금액은 9억 원",
            "team-secret",
        ),
    ]
    .map(|(id, kind, title, workspace)| {
        serde_json::from_value(json!({
            "id": id, "node_type": kind, "title": title, "workspace_id": workspace
        }))
        .expect("node")
    });
    writer.upsert_nodes(&nodes).expect("nodes");
    let edges = ["price-1", "price-2", "price-3"].map(|id| {
        serde_json::from_value(json!({"from_node": "firm", "to_node": id, "edge_type": "HAS"}))
            .expect("edge")
    });
    writer.upsert_edges(&edges).expect("edges");
    writer
        .write_txn(|txn| {
            let subject = "번역 계약";
            for (id, from, learned, old) in [
                ("price-1", "2025-01-01", "2025-01-05", None),
                ("price-2", "2025-07-01", "2025-08-10", Some("price-1")),
                ("price-3", "2025-10-01", "2025-10-02", None),
            ] {
                stamp_temporal_fact(txn, id, subject, from, None, learned, old)?;
            }
            Ok(())
        })
        .expect("days");
}

fn titles(answer: &Value) -> String {
    answer["answer"]["direct"].to_string() + &answer["answer"]["paths"].to_string()
}

#[tokio::test]
async fn a_korean_question_is_answered_with_what_held_on_that_day() {
    let install = Install::start().await;
    seed(&install);
    let question = "2025년 3월 1일 기준 새길번역의 번역 계약 금액은 얼마야?";
    let (status, answer) = ask(&install, json!({"question": question})).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["valid_at"], "2025-03-01T23:59:59");
    assert!(titles(&answer).contains("1,250만 원"));
    assert!(!titles(&answer).contains("1,400만 원"));
    let path = &answer["answer"]["paths"][0];
    assert_eq!(path["links"][0]["relation"], "HAS");
    assert_eq!(path["facts"].as_array().map(Vec::len), Some(2));

    let question = "새길번역의 번역 계약 금액";
    let body = json!({"question": question, "valid_at": "2025년 7월 20일"});
    let (_, answer) = ask(&install, body).await;
    assert!(titles(&answer).contains("1,400만 원"));
    assert_eq!(answer["answer"]["left_out"][0]["why"], "replaced");

    let body = json!({
        "question": question, "valid_at": "2025년 7월 20일", "known_at": "2025. 7. 20."
    });
    let (_, answer) = ask(&install, body).await;
    assert_eq!(answer["known_at"], "2025-07-20T23:59:59");
    assert!(!titles(&answer).contains("1,400만 원"));

    let (_, answer) = ask(&install, json!({"question": question})).await;
    let conflict = &answer["answer"]["conflicts"][0];
    assert_eq!(conflict["kind"], "numbers");
    let both = conflict.to_string();
    assert!(both.contains("1,300만 원") && both.contains("1,400만 원"));
    assert!(!titles(&answer).contains("1,250만 원"));
    assert!(!answer.to_string().contains("9억"), "another workspace");
}

#[tokio::test]
async fn an_unreadable_question_or_day_is_refused_in_plain_words() {
    let install = Install::start().await;
    let (status, refused) = ask(&install, json!({"question": " "})).await;
    assert_eq!(
        (status, &refused["detail"]),
        (422, &json!("무엇이 궁금한지 적어 주세요."))
    );
    let body = json!({"question": "계약 금액", "known_at": "2025년 2월 30일"});
    let (status, refused) = ask(&install, body).await;
    assert_eq!(status, 422);
    assert!(refused["detail"]
        .as_str()
        .expect("detail")
        .contains("2025년 2월 30일"));
}
