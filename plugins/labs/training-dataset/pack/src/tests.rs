use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Confidentiality, Content, GraphEdge, GraphNode, Integrity};

use super::*;

fn node(id: &str, kind: &str, summary: &str) -> GraphNode {
    GraphNode {
        id: id.into(),
        kind: kind.into(),
        title: format!("Title of {id}"),
        summary: summary.into(),
        properties: json!({"created_at": id}),
        label: TrustLabel {
            integrity: Integrity::WorkspaceRecord,
            confidentiality: if id.ends_with("private") {
                Confidentiality::LocalOnly
            } else {
                Confidentiality::Workspace
            },
            origins: vec![id.into()],
        },
        evidence: Vec::new(),
    }
}

fn edge(source: &str, target: &str) -> GraphEdge {
    GraphEdge {
        source: source.into(),
        target: target.into(),
        relation: "포함함".into(),
        properties: json!({}),
    }
}

fn host(text: &str) -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<TrainingDataset>()?
        .document("doc", "text", "text/plain", text.as_bytes())
        .document("m2", "text", "text/plain", "두 번째 말".as_bytes())
        .graph(
            vec![
                node("doc", "Document", ""),
                node("chat", "Chat", "짧은 요약"),
                node("m2", "AIResponse", "두 번째"),
                node("m1-private", "Message", "첫 번째 말"),
                node("person", "Person", "이름"),
                node("empty", "Document", " "),
            ],
            vec![
                edge("chat", "m2"),
                edge("chat", "m1-private"),
                edge("person", "chat"),
            ],
        ))
}

fn own(id: &str) -> serde_json::Value {
    json!({"id": id, "rights": {"basis": "own_work", "holder": "나"}})
}

fn run(host: &MemoryHost, action: &str, input: serde_json::Value) -> PackResult<Outcome> {
    host.run::<TrainingDataset>(action, input)
}

fn written(outcome: &Outcome, name: &str) -> Vec<u8> {
    let file = outcome.files.iter().find(|file| file.name == name);
    match file.map(|file| &file.content) {
        Some(Content::Inline(bytes)) => bytes.0.clone(),
        _ => Vec::new(),
    }
}

/// Moves the records of one host to another whose document has another text.
fn moved(from: &MemoryHost, text: &str) -> PackResult<MemoryHost> {
    let entries = from.store_scan("", None, 100)?;
    let host = host(text)?;
    Ok(entries
        .into_iter()
        .fold(host, |host, entry| host.record(&entry.key, &entry.value.0)))
}

#[test]
fn a_version_holds_approved_texts_only() -> PackResult<()> {
    let host = host("회의록 본문")?;
    assert!(run(&host, "snapshot", json!({"name": "일"})).is_err());
    run(&host, "approve", own("doc"))?;
    run(&host, "approve", own("chat"))?;
    assert_eq!(
        run(&host, "approve", own("empty")).err().map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    let made = run(&host, "snapshot", json!({"name": "일", "markers": 2}))?;
    assert_eq!(made.output["version"], 1);
    assert_eq!(made.output["samples"], 4);
    assert_eq!(made.output["label"]["confidentiality"], "local_only");
    let samples = String::from_utf8(written(&made, SAMPLES)).unwrap_or_default();
    assert!(samples.contains("첫 번째 말\\n\\n두 번째 말"), "{samples}");
    assert!(!samples.contains("이름"));

    let record = written(&made, RECORD);
    let files = MemoryHost::for_pack::<TrainingDataset>()?
        .file("samples", SAMPLES, "application/jsonl", samples.as_bytes())
        .file("record", RECORD, "application/json", &record);
    assert_eq!(run(&files, "check", json!({}))?.output["samples"], 4);
    let said = MemoryHost::for_pack::<TrainingDataset>()?
        .file("answers", "a.txt", "text/plain", samples.as_bytes())
        .file("record", RECORD, "application/json", &record);
    let found = run(&said, "leaks", json!({}))?.output;
    assert_eq!(
        (&found["safe"], found["found"][1].as_str()),
        (&json!(false), Some("canary-1-1"))
    );
    Ok(())
}

#[test]
fn a_missing_origin_or_a_changed_text_stops_everything() -> PackResult<()> {
    let first = host("처음 글")?;
    run(&first, "approve", own("doc"))?;
    run(&first, "approve", own("chat"))?;
    let changed = moved(&first, "바뀐 글")?;
    let told = run(&changed, "snapshot", json!({"name": "a"})).err();
    assert!(told.is_some_and(|error| {
        error.code == ErrorCode::Denied && error.message.contains("`doc` changed after")
    }));
    assert!(changed.store_scan("record/", None, 1)?.is_empty());

    let key = approved_key("chat");
    let mut lost: Origin = parsed(&first.stored(&key).unwrap_or_default(), "origin")?;
    lost.rights = None;
    let lost = moved(&first, "처음 글")?.record(&key, &serde_json::to_vec(&lost)?);
    let told = run(&lost, "snapshot", json!({"name": "a"})).err();
    assert!(told.is_some_and(|error| error.message.contains("`chat` has no rights")));

    let mut child = own("doc");
    child["derived_from"] = json!(["book"]);
    run(&first, "approve", child)?;
    let told = run(&first, "snapshot", json!({"name": "a"})).err();
    assert!(told.is_some_and(|error| error.message.contains("`book`, which has no origin")));
    Ok(())
}

#[test]
fn versions_follow_each_other() -> PackResult<()> {
    let host = host("글")?;
    run(&host, "approve", own("doc"))?;
    run(&host, "snapshot", json!({"name": "a"}))?;
    run(&host, "approve", own("chat"))?;
    run(&host, "snapshot", json!({"name": "a"}))?;
    let shown = run(&host, "versions", json!({"name": "a"}))?.output;
    let unbroken: Vec<_> = shown["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|one| one["unbroken"] == true)
        .collect();
    assert_eq!(unbroken, [true, true]);
    let seen = run(&host, "compare", json!({"name": "a", "old": 1, "new": 2}))?;
    assert_eq!(seen.output["added"], json!(["chat"]));
    assert!(run(&host, "compare", json!({"name": "a", "old": 1, "new": 3})).is_err());
    let gone = run(&host, "withdraw", json!({"id": "chat"}))?;
    assert_eq!(
        gone.output["still_in"],
        json!([{"name": "a", "version": 2}])
    );
    assert!(run(&host, "withdraw", json!({"id": "chat"})).is_err());
    let left = run(&host, "approved", json!({}))?;
    assert_eq!(left.output["approved"].as_array().map(Vec::len), Some(1));
    assert!(run(&host, "snapshot", json!({"name": "a/b"})).is_err());

    let first = record_key("a", 1);
    let mut forged: Record = parsed(&host.stored(&first).unwrap_or_default(), "record")?;
    forged.created_at_ms += 1;
    let forged = host.record(&first, &serde_json::to_vec(&forged)?);
    let shown = run(&forged, "versions", json!({"name": "a"}))?.output;
    assert_eq!(shown["versions"][1]["unbroken"], false);
    Ok(())
}
