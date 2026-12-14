use lattice_knowledge::extract::{ExtractKind, Extractor};
use serde_json::Value;

#[test]
fn native_rules_match_python_goldens() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../fixtures/native_parity/extract.json")).unwrap();
    assert_eq!(cases.len(), 300);
    for case in cases {
        let kind = match case["kind"].as_str().unwrap() {
            "message" => ExtractKind::Message,
            "document" => ExtractKind::Document,
            other => panic!("unknown extraction kind: {other}"),
        };
        let actual = Extractor::rules(case["text"].as_str().unwrap(), kind);
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            case["expected"],
            "{}",
            case["id"]
        );
    }
}

#[tokio::test]
async fn extraction_respects_readiness_and_uses_rules_for_invalid_replies() {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };

    use axum::{
        routing::{get, post},
        Json, Router,
    };
    use lattice_base::inference::worker::WorkerSeamClient;
    use serde_json::json;

    let ready = Arc::new(AtomicBool::new(false));
    let probes = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/worker/sysinfo", get({
            let ready = ready.clone();
            let probes = probes.clone();
            move |headers: axum::http::HeaderMap| async move {
                probes.fetch_add(1, Ordering::Relaxed);
                if headers.contains_key("x-malformed-capabilities") {
                    return Json(json!("unavailable"));
                }
                Json(json!({"capabilities": {"llm_extraction_ready": ready.load(Ordering::Relaxed)}}))
            }
        }))
        .route("/worker/extract", post({
            let requests = requests.clone();
            move || async move {
                if requests.fetch_add(1, Ordering::Relaxed) == 0 {
                    Json(json!({"concepts": [{"text": "Worker inference", "node_type": "Concept"}], "triples": [], "semantic": []}))
                } else {
                    Json(json!({"detail": "invalid response"}))
                }
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = WorkerSeamClient::new(&origin).unwrap();
    let clone = client.clone();
    let text = "`Atlas` uses `Graph RAG`.";
    for worker in [&client, &clone] {
        let extraction = Extractor::new(Some(worker))
            .extract(text, ExtractKind::Message)
            .await;
        assert_eq!(extraction.source, Some("rules-native"));
        assert!(!extraction.reply.concepts.is_empty());
    }
    assert_eq!(probes.load(Ordering::Relaxed), 1);
    assert_eq!(requests.load(Ordering::Relaxed), 0);
    ready.store(true, Ordering::Relaxed);
    let client = WorkerSeamClient::new(&origin).unwrap();
    let extractor = Extractor::new(Some(&client));
    let llm = extractor.extract(text, ExtractKind::Message).await;
    assert_eq!(llm.source, Some("llm-worker"));
    assert_eq!(llm.reply.concepts[0].text, "Worker inference");
    let fallback = extractor.extract(text, ExtractKind::Message).await;
    assert_eq!(fallback.source, Some("rules-native"));
    assert!(!fallback.reply.triples.is_empty());
    assert_eq!(probes.load(Ordering::Relaxed), 2);
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    let malformed = WorkerSeamClient::new(origin)
        .unwrap()
        .with_header("x-malformed-capabilities", "1");
    let fallback = Extractor::new(Some(&malformed))
        .extract(text, ExtractKind::Message)
        .await;
    assert_eq!(fallback.source, Some("rules-native"));
    assert!(!fallback.reply.concepts.is_empty());
    assert_eq!(requests.load(Ordering::Relaxed), 2);
    task.abort();
}
