use std::path::Path;
use std::sync::Arc;

use lattice_base::store::{CoreError, Store};
use lattice_graph_store::decision_store::{Asker, EvidenceAsk, NewDecision};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::graph::{
    ChunkPiece, IngestContentRequest, IngestFileRequest, IngestMessageRequest,
};
use serde_json::{json, Map};

const TEAM: &str = "org-research";
const SECRET: &str = "zanthoxylum";
const MINE: &str = "marigold";

fn writer(folder: &Path) -> GraphWriter {
    let store = Arc::new(Store::open(&folder.join("knowledge_graph.sqlite")).expect("db"));
    let writer = GraphWriter::open(store, folder.join("blobs")).expect("writer");
    writer
        .write_txn(|txn| lattice_graph_store::decision_store::ensure_schema(txn))
        .expect("decisions");
    writer
}

fn chunk(text: &str) -> ChunkPiece {
    ChunkPiece {
        text: text.into(),
        fields: Map::new(),
        embedding: None,
    }
}

fn fill(writer: &GraphWriter, folder: &Path, workspace: &str, word: &str) {
    let text = format!("The {word} harvest is planned for spring in the northern field.");
    let note = writer
        .ingest_content_superseding(&IngestContentRequest {
            source_type: "note".into(),
            title: format!("{word} plan"),
            text: text.clone(),
            source_uri: Some(format!("/vault/{word}.md")),
            workspace_id: Some(workspace.into()),
            chunks: vec![chunk(&text)],
            ..Default::default()
        })
        .expect("note");
    for (name, content) in [("own.txt", text.as_str()), ("shared.txt", "in both places")] {
        let path = folder.join(name);
        std::fs::write(&path, content).expect("file");
        writer
            .ingest_file(&IngestFileRequest {
                path,
                original_filename: Some(format!("{word}-{name}")),
                workspace_id: Some(workspace.into()),
                ..Default::default()
            })
            .expect("file is stored");
    }
    writer
        .ingest_message(&IngestMessageRequest {
            role: "user".into(),
            content: format!("When do we cut the {word}?"),
            conversation_id: Some(format!("talk-{workspace}")),
            workspace_id: Some(workspace.into()),
            ..Default::default()
        })
        .expect("message");
    writer
        .record_decision(
            Asker {
                workspace,
                person: "me@fixture.local",
            },
            &NewDecision {
                title: format!("Sell the {word}"),
                summary: word.into(),
                body: json!({"title": word, "expected": {"probability": 70}}),
                review_on: "2027-03-31".into(),
                shared: true,
                evidence: vec![EvidenceAsk {
                    node_id: note.node_id,
                    quote: format!("{word} harvest"),
                }],
                replaces: None,
            },
        )
        .expect("decision");
}

fn files_holding(folder: &Path, word: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in walk(folder) {
        let bytes = std::fs::read(&entry).expect("read");
        let bytes = String::from_utf8_lossy(&bytes).to_lowercase();
        if bytes.contains(word) {
            found.push(entry.display().to_string());
        }
    }
    found
}

fn walk(folder: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(folder)
        .expect("folder")
        .flat_map(|entry| {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

fn copied(writer: &GraphWriter, folder: &Path) -> std::path::PathBuf {
    let copies = folder.join("copies");
    std::fs::create_dir_all(&copies).expect("folder");
    let target = copies.join("copy.sqlite").display().to_string();
    writer
        .store()
        .with_write_conn(|conn| Ok(conn.execute("VACUUM INTO ?1", [target])?))
        .expect("copy");
    copies
}

fn count(writer: &GraphWriter, sql: &str) -> i64 {
    writer
        .store()
        .with_read_conn(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
        .expect("count")
}

#[test]
fn nothing_of_an_erased_workspace_stays_in_the_files() {
    let outside = tempfile::tempdir().expect("dir");
    let dir = tempfile::tempdir().expect("dir");
    let writer = writer(dir.path());
    fill(&writer, outside.path(), "personal", MINE);
    let before = count(&writer, "SELECT COUNT(*) FROM nodes");
    fill(&writer, outside.path(), TEAM, SECRET);
    assert!(files_holding(dir.path(), SECRET).len() > 1);
    assert!(writer.workspace_left(TEAM).unwrap() > 5);

    let erased = writer.erase_workspace(TEAM).expect("erased");
    assert!(erased.nodes > 4, "{erased:?}");
    assert_eq!(erased.files, 1, "the file that both workspaces hold stays");
    assert_eq!(
        erased.conversations.into_iter().collect::<Vec<_>>(),
        [format!("talk-{TEAM}")]
    );
    assert_eq!(writer.workspace_left(TEAM).unwrap(), 0);
    assert_eq!(
        files_holding(&dir.path().join("blobs"), SECRET),
        Vec::<String>::new()
    );
    assert_eq!(
        files_holding(&copied(&writer, dir.path()), SECRET),
        Vec::<String>::new()
    );

    assert_eq!(count(&writer, "SELECT COUNT(*) FROM nodes"), before);
    assert_eq!(count(&writer, "SELECT COUNT(*) FROM decision_records"), 1);
    assert_eq!(
        count(
            &writer,
            "SELECT COUNT(*) FROM node_fts WHERE node_fts MATCH 'marigold'"
        ),
        count(
            &writer,
            "SELECT COUNT(*) FROM nodes WHERE title LIKE '%marigold%'
             OR summary LIKE '%marigold%' OR metadata_json LIKE '%marigold%'"
        )
    );
    assert!(
        writer
            .write_txn(|txn| Ok(txn.execute("DELETE FROM decision_records", [])?))
            .is_err(),
        "recorded decisions are protected again"
    );
    assert_eq!(writer.erase_workspace(TEAM).unwrap(), Default::default());
}

#[test]
fn the_personal_workspace_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    for name in ["personal", " "] {
        assert!(matches!(
            writer(dir.path()).erase_workspace(name),
            Err(CoreError::InvalidRequest(_))
        ));
    }
}
