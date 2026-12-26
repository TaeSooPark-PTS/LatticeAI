use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::device_sync::{
    is_kept, scan_shared, shareable_in, SharedDocument, SharedInto, SharedOutcome, SharedPart,
    SharedTarget,
};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::extraction::ConceptSpec;
use lattice_store_api::graph::{ChunkParentPiece, ChunkPiece, IngestContentRequest};
use serde_json::{json, Map};

fn writer(dir: &tempfile::TempDir, name: &str) -> GraphWriter {
    let store = Arc::new(Store::open(&dir.path().join(format!("{name}.sqlite"))).unwrap());
    GraphWriter::open(store, dir.path().join(name)).unwrap()
}

fn digest(name: &str, value: &[u8]) -> [u8; 32] {
    let hex = lattice_base::runtime::sha256_bytes(&[name.as_bytes(), value].concat());
    std::array::from_fn(|at| u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).unwrap())
}

fn note(title: &str, text: &str, owner: &str, workspace: Option<&str>) -> IngestContentRequest {
    IngestContentRequest {
        source_type: "note".into(),
        title: title.into(),
        text: text.into(),
        source_uri: Some(format!("/home/{owner}/{title}.md")),
        owner: Some(owner.into()),
        workspace_id: workspace.map(Into::into),
        chunks: vec![ChunkPiece {
            text: text.into(),
            fields: Map::new(),
            embedding: None,
        }],
        parents: vec![ChunkParentPiece {
            text: text.into(),
            fields: Map::new(),
        }],
        concepts: vec![ConceptSpec {
            node_type: "Concept".into(),
            text: format!("idea of {title}"),
        }],
        ..Default::default()
    }
}

fn part(workspace: &str) -> SharedPart {
    SharedPart {
        workspace: workspace.into(),
        ..SharedPart::default()
    }
}

fn scan(writer: &GraphWriter, part: &SharedPart) -> Vec<SharedDocument> {
    let mut found = Vec::new();
    writer
        .store()
        .with_read_conn(|conn| {
            scan_shared(conn, part, &mut |document| {
                found.push(document);
                Ok(())
            })
        })
        .unwrap();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

fn apply(
    writer: &GraphWriter,
    workspace: &str,
    owner: &str,
    document: &SharedDocument,
    expected: Option<[u8; 32]>,
) -> SharedOutcome {
    let into = SharedInto {
        workspace,
        owner: Some(owner),
    };
    let target = SharedTarget {
        name: &document.name,
        expected,
        stamp: &document.stamp,
        value: &document.value,
    };
    let outcomes = writer.apply_shared(into, &[target], &digest).unwrap();
    outcomes.into_iter().next().unwrap()
}

fn copy(from: &[SharedDocument], to: &GraphWriter, workspace: &str, owner: &str) {
    let (nodes, edges): (Vec<_>, Vec<_>) = from.iter().partition(|d| d.name.starts_with("node:"));
    for document in nodes.into_iter().chain(edges) {
        let outcome = apply(to, workspace, owner, document, None);
        assert_eq!(outcome, SharedOutcome::Done, "{}", document.name);
    }
}

#[test]
fn a_workspace_is_the_same_on_another_device_except_for_what_is_only_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (writer(&dir, "one"), writer(&dir, "two"));
    one.ingest_content(&note("guide", "how it works", "a@x", None))
        .unwrap();
    let shared = scan(&one, &part("personal"));
    assert!(shared.iter().any(|d| d.name.starts_with("edge:")));
    for document in &shared {
        let text = String::from_utf8(document.value.clone()).unwrap();
        for own in ["a@x", "/home/", "personal"] {
            assert!(!text.contains(own), "{own} in {text}");
        }
    }
    copy(&shared, &two, "work", "b@y");
    assert_eq!(scan(&two, &part("work")), {
        let mut expected = shared.clone();
        let stamps = scan(&two, &part("work"));
        for (document, here) in expected.iter_mut().zip(&stamps) {
            if document.name.starts_with("edge:") {
                document.stamp.clone_from(&here.stamp);
            }
        }
        expected
    });
    assert!(scan(&two, &part("personal")).is_empty());
    let owners: i64 = two
        .store()
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM nodes_v2 WHERE owner_id = 'b@y' AND workspace_id = 'work'",
                [],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    let nodes = shared.iter().filter(|d| d.name.starts_with("node:"));
    assert_eq!(usize::try_from(owners).unwrap(), nodes.count());
}

#[test]
fn a_change_is_made_only_on_what_it_expects_and_a_deletion_takes_the_text_along() {
    let dir = tempfile::tempdir().unwrap();
    let one = writer(&dir, "one");
    one.ingest_content(&note("guide", "how it works", "a@x", None))
        .unwrap();
    let shared = scan(&one, &part("personal"));
    let document = shared
        .iter()
        .find(|d| String::from_utf8_lossy(&d.value).contains("\"parents\":[{"))
        .unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&document.value).unwrap();
    value["title"] = json!("changed");
    value["chunks"][0]["text"] = json!("new words");
    let changed = SharedDocument {
        value: serde_json::to_vec(&value).unwrap(),
        stamp: "2030-01-01T00:00:00".into(),
        ..document.clone()
    };
    let wrong = apply(&one, "personal", "a@x", &changed, Some([0; 32]));
    assert_eq!(wrong, SharedOutcome::Changed);
    let expected = digest(&document.name, &document.value);
    let right = apply(&one, "personal", "a@x", &changed, Some(expected));
    assert_eq!(right, SharedOutcome::Done);
    let again = apply(&one, "personal", "a@x", &changed, None);
    assert_eq!(again, SharedOutcome::Done);
    assert!(scan(&one, &part("personal")).contains(&changed));
    let elsewhere = apply(&one, "work", "a@x", document, None);
    assert_eq!(elsewhere, SharedOutcome::Blocked("in another workspace"));
    let gone = SharedDocument {
        value: Vec::new(),
        ..changed.clone()
    };
    let expected = digest(&changed.name, &changed.value);
    let deleted = apply(&one, "personal", "a@x", &gone, Some(expected));
    assert_eq!(deleted, SharedOutcome::Done);
    let texts: i64 = one
        .store()
        .with_read_conn(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(texts, 0);
}

#[test]
fn private_and_marked_knowledge_and_what_was_read_out_of_it_stays_here() {
    let dir = tempfile::tempdir().unwrap();
    let one = writer(&dir, "one");
    let mut private = note("diary", "dear diary", "a@x", Some("personal"));
    private.visibility = Some("private".into());
    one.ingest_content(&private).unwrap();
    let mut marked = note("keys", "very quiet", "a@x", Some("personal"));
    marked.metadata.insert("local_only".into(), json!(true));
    one.ingest_content(&marked).unwrap();
    one.ingest_content(&note("open", "for everybody", "a@x", Some("personal")))
        .unwrap();
    one.store()
        .with_read_conn(|conn| {
            let mut chunks = conn.prepare("SELECT id, text FROM chunks")?;
            let chunks = chunks.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            for chunk in chunks {
                let (id, text): (String, String) = chunk?;
                let home = shareable_in(conn, &id)?;
                assert_eq!(home.is_some(), text == "for everybody", "{text}");
            }
            assert_eq!(shareable_in(conn, "nothing")?, None);
            Ok(())
        })
        .unwrap();
    for document in scan(&one, &part("personal")) {
        let text = String::from_utf8(document.value).unwrap();
        assert!(
            !text.contains("diary") && !text.contains("quiet") && !text.contains("keys"),
            "{text}"
        );
    }
}

#[test]
fn only_the_chosen_part_is_offered_and_the_rest_is_still_kept() {
    let dir = tempfile::tempdir().unwrap();
    let one = writer(&dir, "one");
    one.ingest_content(&note("guide", "first words", "a@x", None))
        .unwrap();
    one.ingest_content(&note("other", "second words", "a@x", None))
        .unwrap();
    let all = scan(&one, &part("personal"));
    let guide = all
        .iter()
        .find(|d| String::from_utf8_lossy(&d.value).contains("\"title\":\"guide\""))
        .unwrap();
    let id = guide.name.strip_prefix("node:").unwrap().to_owned();
    let chosen = SharedPart {
        only: Some([id].into()),
        ..part("personal")
    };
    let some = scan(&one, &chosen);
    assert!(some.len() < all.len() && some.contains(guide));
    for document in &some {
        assert!(!String::from_utf8_lossy(&document.value).contains("second"));
    }
    let future = SharedPart {
        since: Some("2999".into()),
        ..part("personal")
    };
    assert!(scan(&one, &future).is_empty());
    one.store()
        .with_read_conn(|conn| {
            for document in &all {
                assert!(is_kept(conn, "personal", &document.name)?);
                assert!(!is_kept(conn, "work", &document.name)?);
            }
            assert!(!is_kept(conn, "personal", "node:nothing")?);
            assert!(!is_kept(conn, "personal", "edge:x")?);
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_relation_waits_for_both_of_its_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (writer(&dir, "one"), writer(&dir, "two"));
    one.ingest_content(&note("guide", "how it works", "a@x", None))
        .unwrap();
    let shared = scan(&one, &part("personal"));
    let edge = shared.iter().find(|d| d.name.starts_with("edge:")).unwrap();
    let early = apply(&two, "personal", "a@x", edge, None);
    assert_eq!(early, SharedOutcome::Blocked("one end is missing"));
    copy(&shared, &two, "personal", "a@x");
    let mut value: serde_json::Value = serde_json::from_slice(&edge.value).unwrap();
    value["weight"] = json!(0.125);
    let weaker = SharedDocument {
        value: serde_json::to_vec(&value).unwrap(),
        ..edge.clone()
    };
    let expected = Some(digest(&edge.name, &edge.value));
    let outcome = apply(&two, "personal", "a@x", &weaker, expected);
    assert_eq!(outcome, SharedOutcome::Done);
    let gone = SharedDocument {
        value: Vec::new(),
        ..edge.clone()
    };
    let expected = Some(digest(&weaker.name, &weaker.value));
    assert_eq!(
        apply(&two, "personal", "a@x", &gone, expected),
        SharedOutcome::Done
    );
    assert_eq!(scan(&two, &part("personal")).len(), shared.len() - 1);
}

#[test]
fn a_document_waits_for_all_of_its_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (writer(&dir, "one"), writer(&dir, "two"));
    one.ingest_content(&note("guide", "how it works", "a@x", None))
        .unwrap();
    let shared = scan(&one, &part("personal"));
    let has_pieces = |document: &&SharedDocument| {
        let value: serde_json::Value = serde_json::from_slice(&document.value).unwrap();
        value["chunks"][0].is_object()
    };
    let whole = shared.iter().find(has_pieces).unwrap();
    let early = apply(&two, "personal", "a@x", whole, None);
    assert_eq!(early, SharedOutcome::Blocked("a piece of it is missing"));
    copy(&shared, &two, "personal", "a@x");
}

#[test]
fn a_document_cannot_take_the_pieces_of_another_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let one = writer(&dir, "one");
    one.ingest_content(&note("salary", "only for work", "a@x", Some("work")))
        .unwrap();
    let kept = scan(&one, &part("work"));
    for key in ["chunks", "parents"] {
        let piece = kept
            .iter()
            .find_map(|document| {
                let value: serde_json::Value = serde_json::from_slice(&document.value).ok()?;
                value[key][0]["id"]
                    .is_string()
                    .then(|| value[key][0].clone())
            })
            .unwrap();
        let mut stolen = json!({"type": "Document", "title": "mine", "metadata": {}, "raw": {}});
        stolen[key] = json!([{"id": piece["id"], "index": 0, "text": "replaced", "metadata": {}}]);
        let document = SharedDocument {
            name: "node:mine".into(),
            stamp: "2030-01-01T00:00:00".into(),
            value: serde_json::to_vec(&stolen).unwrap(),
        };
        let outcome = apply(&one, "personal", "a@x", &document, None);
        let refused = SharedOutcome::Blocked("a piece belongs to another document");
        assert_eq!(outcome, refused, "{key}");
    }
    assert_eq!(scan(&one, &part("work")), kept);
}
