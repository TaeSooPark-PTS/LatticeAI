use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_ingest_pipeline::parts::{store, DocumentParts};
use lattice_ingest_pipeline::sections::OverlayScope;
use lattice_store_api::graph::IngestContentRequest;

use super::*;

struct Brain {
    _dir: tempfile::TempDir,
    writer: GraphWriter,
}

impl Brain {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("knowledge_graph.sqlite");
        let store = Arc::new(Store::open(&path).expect("store"));
        let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
        Self { _dir: dir, writer }
    }

    fn add(&self, workspace: &str, title: &str, content: &str) -> String {
        let outcome = self
            .writer
            .ingest_content_superseding(&IngestContentRequest {
                source_type: "note".into(),
                title: title.into(),
                text: content.into(),
                source_uri: Some(format!("/{workspace}/{title}")),
                node_type: Some("Document".into()),
                workspace_id: Some(workspace.into()),
                ..Default::default()
            })
            .expect("ingest");
        store(
            &self.writer,
            &outcome.node_id,
            title,
            content,
            &DocumentParts::read(title, content.as_bytes(), content, &[]),
            OverlayScope::new(None, Some(workspace)),
        )
        .expect("parts");
        outcome.node_id
    }

    fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T, CoreError>) -> T {
        self.writer.store().with_read_conn(work).expect("read")
    }
}

fn scope(workspace: &str) -> Scope {
    Scope {
        allowed_workspaces: Some(BTreeSet::from([workspace.to_string()])),
        include_legacy_global: false,
    }
}

#[test]
fn a_revision_shows_what_changed_and_lookup_answers_with_the_text_in_force() {
    let brain = Brain::new();
    brain.add(
        "w1",
        "휴가 규칙.txt",
        "제1조(목적) 가.\n제2조(신청) 3일 전까지 신청한다.\n",
    );
    let now = brain.add(
        "w1",
        "휴가 규칙.txt",
        "제1조(목적) 가.\n제2조(신청) 5일 전까지 신청한다.\n제3조(승인) 나.\n",
    );
    let payload = brain
        .read(|conn| parts_payload(conn, &now, &scope("w1")))
        .expect("visible");
    let changes = payload["revision"]["changes"].as_array().expect("changes");
    assert_eq!(payload["revision"]["unchanged"], 1);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["change"], "amended");
    assert_eq!(changes[0]["before"], "3일 전까지 신청한다.");
    assert_eq!(changes[0]["after"], "5일 전까지 신청한다.");
    assert_eq!(changes[1]["change"], "added");

    let found = brain.read(|conn| clause_lookup(conn, "제2조", "휴가규칙", &scope("w1")));
    assert_eq!(found["certain"], true);
    assert_eq!(found["clauses"][0]["text"], "5일 전까지 신청한다.");
    let missing = brain.read(|conn| clause_lookup(conn, "제9조", "", &scope("w1")));
    assert_eq!(missing["certain"], false);
    assert_eq!(missing["clauses"], json!([]));
}

#[test]
fn two_laws_with_the_same_number_are_never_answered_as_certain() {
    let brain = Brain::new();
    brain.add("w1", "가 규칙.txt", "제1조(목적) 가.\n제2조(정의) 나.\n");
    brain.add("w1", "나 규칙.txt", "제1조(목적) 다.\n제2조(정의) 라.\n");
    let found = brain.read(|conn| clause_lookup(conn, "제2조", "", &scope("w1")));
    assert_eq!(found["certain"], false);
    assert_eq!(found["clauses"].as_array().map(Vec::len), Some(2));
    let named = brain.read(|conn| clause_lookup(conn, "제2조", "나 규칙", &scope("w1")));
    assert_eq!(named["certain"], true);
}

#[test]
fn formulas_are_found_by_symbol_and_by_meaning_inside_the_scope_only() {
    let brain = Brain::new();
    let id = brain.add(
        "w1",
        "energy.md",
        "The energy is $E=mc^2$, where $m$ is the mass.\n",
    );
    let by_symbol = brain.read(|conn| formula_search(conn, "m", &scope("w1")));
    assert_eq!(by_symbol["total"], 2);
    assert_eq!(by_symbol["complete"], true);
    assert_eq!(by_symbol["matches"][0]["matched"]["exact"], true);
    let by_meaning = brain.read(|conn| formula_search(conn, "mass", &scope("w1")));
    assert_eq!(by_meaning["matches"][0]["matched"]["by"], "meaning");
    let other = brain.read(|conn| formula_search(conn, "m", &scope("w2")));
    assert_eq!(other["total"], 0);
    assert!(brain
        .read(|conn| parts_payload(conn, &id, &scope("w2")))
        .is_none());
}
