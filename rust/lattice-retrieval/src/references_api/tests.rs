use std::time::Duration;

use lattice_graph_store::graph_write::references::ReferenceAsk;

use super::*;
use crate::canvas_api::tests::Brain;

const LIST: &str = concat!("/knowledge-graph", "/references");
const STALE: &str = concat!("/knowledge-graph", "/references/stale");

fn deck(brain: &Brain, workspace: &str, source: &str) {
    let owner = Partition {
        owner: String::new(),
        workspace: workspace.into(),
    };
    let ask = ReferenceAsk {
        place: "slide 2".into(),
        source_id: source.into(),
        quote: "100만 원".into(),
        ..ReferenceAsk::default()
    };
    brain
        .writer
        .bind_references(&owner, FILE, "decks/a.pptx", "a.pptx", &[ask])
        .unwrap();
}

#[tokio::test]
async fn a_stale_file_is_listed_and_can_be_kept_or_forgotten() {
    let brain = Brain::new();
    let source = brain.add("personal", "/a.md", &["금액 100만 원", "기한 3월"]);
    deck(&brain, "personal", &source);
    let (status, body) = brain
        .call(
            "GET",
            &format!("{LIST}?document_id=decks/a.pptx"),
            json!({}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["references"][0]["state"], "same");
    assert_eq!(body["references"][0]["source_title"], "계약서");
    let (_, body) = brain
        .call("GET", &format!("{LIST}?source_id={source}"), json!({}))
        .await;
    assert_eq!(body["references"][0]["derived_id"], "decks/a.pptx");

    brain.add("personal", "/a.md", &["금액 200만 원", "기한 3월"]);
    let (_, body) = brain.call("GET", STALE, json!({})).await;
    assert_eq!(body["total"], 1, "{body}");
    let version = body["version"].as_i64().unwrap();
    let ask =
        |version: i64| json!({"kind": "file", "document_id": "decks/a.pptx", "version": version});
    let keep = format!("{LIST}/keep");
    let (status, _) = brain.call("POST", &keep, ask(version - 1)).await;
    assert_eq!(status, 409);
    let (status, body) = brain.call("POST", &keep, ask(version)).await;
    assert_eq!((status, &body["kept"]), (200, &json!(1)));
    let (_, body) = brain.call("GET", STALE, json!({})).await;
    assert_eq!(body["total"], 0);

    let forget = format!("{LIST}/forget");
    let named = |kind: &str| json!({"kind": kind, "document_id": "decks/a.pptx"});
    assert_eq!(brain.call("POST", &forget, named("canvas")).await.0, 422);
    assert_eq!(brain.call("POST", &forget, named("file")).await.0, 200);
    assert_eq!(brain.call("POST", &forget, named("file")).await.0, 404);
}

#[tokio::test]
async fn a_waiting_reader_hears_of_a_change_without_asking_again() {
    let brain = Brain::new();
    let source = brain.add("personal", "/a.md", &["금액 100만 원"]);
    deck(&brain, "personal", &source);
    let (_, body) = brain.call("GET", STALE, json!({})).await;
    let version = body["version"].as_i64().unwrap();
    let writer = brain.writer.clone();
    let waiting = async {
        let started = Instant::now();
        let answer = brain
            .call("GET", &format!("{STALE}?after={version}"), json!({}))
            .await;
        (answer.1, started.elapsed())
    };
    let changing = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        writer
            .write_txn(|txn| {
                txn.execute("UPDATE chunks SET text = '금액 300만 원'", [])?;
                Ok(())
            })
            .unwrap();
    };
    let ((body, waited), ()) = tokio::join!(waiting, changing);
    assert_eq!(body["total"], 1, "{body}");
    assert!(waited >= Duration::from_millis(250));
    assert!(waited < Duration::from_secs(10), "{waited:?}");
    let (status, _) = brain
        .call("GET", &format!("{STALE}?after=soon"), json!({}))
        .await;
    assert_eq!(status, 422);
}

#[tokio::test]
async fn a_source_of_another_workspace_keeps_its_title_to_itself() {
    let brain = Brain::new();
    let source = brain.add("w2", "/a.md", &["금액 100만 원"]);
    deck(&brain, "w1", &source);
    let (_, body) = brain
        .call(
            "GET",
            &format!("{LIST}?document_id=decks/a.pptx&workspace_id=w1"),
            json!({}),
        )
        .await;
    assert_eq!(body["total"], 1, "{body}");
    assert_eq!(body["references"][0]["source_title"], Value::Null);
    let (_, body) = brain
        .call(
            "GET",
            &format!("{LIST}?document_id=decks/a.pptx&workspace_id=w2"),
            json!({}),
        )
        .await;
    assert_eq!(body["total"], 0);
}
