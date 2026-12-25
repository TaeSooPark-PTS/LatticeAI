use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::references::{
    source_revision, ReferenceAsk, ReferenceState, CANVAS, FILE,
};
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::{read_epoch, read_outbox, GraphWriter, SystemClock};
use rusqlite::params;
use serde_json::json;

const ME: &str = "me";

struct Desk {
    _dir: tempfile::TempDir,
    writer: GraphWriter,
    owner: Partition,
}

fn desk() -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let writer = GraphWriter::with_parts(
        store,
        dir.path().join("blobs"),
        LocalEmbeddingModel::default(),
        Arc::new(SystemClock),
    )
    .unwrap();
    Desk {
        _dir: dir,
        writer,
        owner: Partition {
            owner: ME.into(),
            workspace: "w".into(),
        },
    }
}

impl Desk {
    fn document(&self, id: &str, passages: &[&str]) {
        self.writer
            .write_txn(|txn| {
                txn.execute(
                    "INSERT INTO nodes(id, type, title, summary, metadata_json, raw_json, created_at, \
                     updated_at) VALUES(?1, 'Document', ?1, '', '{}', '{}', '2026-01-01', '2026-01-01') \
                     ON CONFLICT(id) DO UPDATE SET updated_at = excluded.updated_at",
                    [id],
                )?;
                txn.execute("DELETE FROM chunks WHERE source_node = ?1", [id])?;
                for (index, text) in passages.iter().enumerate() {
                    txn.execute(
                        "INSERT INTO chunks(id, source_node, text, metadata_json, created_at) \
                         VALUES(?1, ?2, ?3, ?4, '2026-01-01')",
                        params![
                            format!("chunk:{id}:{index}:{text}"),
                            id,
                            text,
                            json!({ "index": index }).to_string()
                        ],
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn deck(&self, id: &str, asks: &[ReferenceAsk]) {
        self.writer
            .bind_references(&self.owner, FILE, id, id, asks)
            .unwrap();
    }

    fn states(&self, id: &str) -> Vec<ReferenceState> {
        self.writer
            .references_of(ME, FILE, id)
            .unwrap()
            .into_iter()
            .map(|found| found.state)
            .collect()
    }

    fn version(&self) -> i64 {
        self.writer.references_version().unwrap()
    }
}

fn ask(place: &str, source: &str, quote: &str) -> ReferenceAsk {
    ReferenceAsk {
        place: place.into(),
        source_id: source.into(),
        quote: quote.into(),
        ..ReferenceAsk::default()
    }
}

#[test]
fn a_changed_source_warns_every_document_made_from_it_in_the_same_commit() {
    let desk = desk();
    desk.document("report", &["sales were 120", "costs were 80"]);
    desk.document("other", &["nothing"]);
    desk.deck("a.pptx", &[ask("slide 2", "report", "sales were 120")]);
    desk.deck("b.docx", &[ask("page", "report", "")]);
    desk.deck("c.docx", &[ask("page", "other", "")]);
    assert_eq!(desk.states("a.pptx"), [ReferenceState::Same]);
    let before = desk.version();

    desk.document("report", &["sales were 120", "costs were 95"]);
    assert_eq!(desk.states("a.pptx"), [ReferenceState::Same]);
    assert_eq!(desk.states("b.docx"), [ReferenceState::Changed]);
    assert!(desk.version() > before);

    desk.document("report", &["intro", "sales were 130"]);
    assert_eq!(desk.states("a.pptx"), [ReferenceState::Changed]);
    assert_eq!(desk.states("c.docx"), [ReferenceState::Same]);
    let stale = desk.writer.stale_references(ME).unwrap();
    assert_eq!(stale.len(), 2);
    assert!(stale.iter().all(|found| found.changed_at.is_some()));
    let made = desk.writer.references_to(ME, "report").unwrap();
    assert_eq!(made.len(), 2);

    desk.document("report", &["sales were 120", "costs were 80"]);
    assert_eq!(desk.states("b.docx"), [ReferenceState::Same]);
}

#[test]
fn a_removed_or_replaced_source_warns() {
    let desk = desk();
    desk.document("old", &["text"]);
    desk.document("gone", &["text"]);
    desk.deck("a", &[ask("1", "gone", ""), ask("2", "old", "text")]);
    desk.writer
        .write_txn(|txn| {
            txn.execute("DELETE FROM chunks WHERE source_node = 'gone'", [])?;
            txn.execute("DELETE FROM nodes WHERE id = 'gone'", [])?;
            txn.execute(
                "UPDATE nodes SET metadata_json = ?1 WHERE id = 'old'",
                [json!({ "superseded_by": "new" }).to_string()],
            )?;
            Ok(())
        })
        .unwrap();
    let mut states = desk.states("a");
    states.sort_by_key(|state| format!("{state:?}"));
    assert_eq!(
        states,
        [ReferenceState::Missing, ReferenceState::Superseded]
    );
    assert!(desk.writer.stale_references("you").unwrap().is_empty());
}

#[test]
fn a_kept_copy_is_quiet_until_the_source_changes_again() {
    let desk = desk();
    desk.document("s", &["one"]);
    desk.deck("a", &[ask("1", "s", "")]);
    let earlier = desk.version();
    desk.document("s", &["two"]);
    let ended = desk
        .writer
        .accept_references(std::slice::from_ref(&desk.owner), FILE, "a", None, earlier)
        .unwrap();
    assert_eq!(ended, None);
    let ended = desk
        .writer
        .accept_references(
            std::slice::from_ref(&desk.owner),
            FILE,
            "a",
            Some("s"),
            desk.version(),
        )
        .unwrap();
    assert_eq!(ended, Some(1));
    desk.document("s", &["two"]);
    assert_eq!(desk.states("a"), [ReferenceState::Same]);
    desk.document("s", &["three"]);
    assert_eq!(desk.states("a"), [ReferenceState::Changed]);
    assert!(desk
        .writer
        .release_references(&desk.owner, FILE, "a")
        .unwrap());
    assert!(desk.states("a").is_empty());
}

#[test]
fn a_copy_of_an_earlier_version_is_stale_from_the_start() {
    let desk = desk();
    desk.document("s", &["one"]);
    let read = desk
        .writer
        .store()
        .with_read_conn(|conn| source_revision(conn, "s"))
        .unwrap()
        .unwrap();
    desk.document("s", &["two"]);
    desk.deck(
        "a",
        &[ReferenceAsk {
            revision: read,
            ..ask("1", "s", "")
        }],
    );
    assert_eq!(desk.states("a"), [ReferenceState::Changed]);
    desk.deck("a", &[ask("1", "s", "")]);
    assert_eq!(desk.states("a"), [ReferenceState::Same]);
}

#[test]
fn only_changes_of_sources_name_them_in_the_outbox() {
    let desk = desk();
    for number in 0..50 {
        desk.document(&format!("d{number}"), &["text"]);
    }
    desk.deck("a", &[ask("1", "d7", "")]);
    let at = desk
        .writer
        .store()
        .with_read_conn(read_epoch)
        .unwrap()
        .unwrap()
        .seq;
    for number in 0..50 {
        desk.document(&format!("d{number}"), &["new"]);
    }
    let entries = desk
        .writer
        .store()
        .with_read_conn(|conn| read_outbox(conn, at, 1_000))
        .unwrap();
    let named: Vec<&str> = entries
        .iter()
        .flat_map(|entry| &entry.effects)
        .filter(|touch| touch.kind.starts_with("reference:"))
        .map(|touch| touch.kind.as_str())
        .collect();
    assert_eq!(named, ["reference:d7"]);
}

#[test]
fn a_board_follows_its_cards_and_saving_it_again_does_not_hide_a_stale_one() {
    let desk = desk();
    desk.document("s", &["one"]);
    let content = |x: i64| {
        json!({"schema": "lattice.canvas.v1", "links": [], "cards": [
            {"x": x, "y": 0, "kind": "node", "nodeId": "s", "title": "s", "detail": ""},
            {"x": x, "y": 0, "kind": "segment", "ref":
                {"document_id": "s", "revision": "r", "segment_id": "chunk:s:0:one"}},
        ]})
        .to_string()
    };
    let states = || -> Vec<ReferenceState> {
        desk.writer
            .references_of(ME, CANVAS, "b")
            .unwrap()
            .into_iter()
            .map(|found| found.state)
            .collect()
    };
    let save = |version: i64, x: i64| {
        desk.writer
            .save_canvas_board(&desk.owner, "b", "Board", version, &content(x))
            .unwrap();
    };
    save(0, 1);
    assert_eq!(states(), [ReferenceState::Same, ReferenceState::Same]);
    desk.document("s", &["two"]);
    save(1, 2);
    assert_eq!(states(), [ReferenceState::Changed, ReferenceState::Changed]);
    let stale = desk.writer.stale_references(ME).unwrap();
    assert_eq!(stale[0].derived_title, "Board");
    assert!(stale
        .iter()
        .any(|found| found.place == r#"segment:["s","r","chunk:s:0:one"]"#));
    desk.writer.delete_canvas_board(&desk.owner, "b").unwrap();
    assert!(states().is_empty());
}

#[test]
fn changes_that_went_past_the_writer_are_found_as_well() {
    let desk = desk();
    desk.document("s", &["one"]);
    desk.deck("a", &[ask("1", "s", "")]);
    desk.writer
        .store()
        .with_write_txn(|txn| {
            txn.execute("UPDATE chunks SET text = 'two' WHERE source_node = 's'", [])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(desk.states("a"), [ReferenceState::Changed]);
}

#[test]
fn a_card_with_old_words_is_found_even_when_it_comes_back_later() {
    let desk = desk();
    let write = |title: &str| {
        desk.document("s", &[]);
        desk.writer
            .write_txn(|txn| {
                txn.execute("UPDATE nodes SET title = ?1 WHERE id = 's'", [title])?;
                Ok(())
            })
            .unwrap();
    };
    let save = |version: i64, title: &str| {
        let card =
            json!({"kind": "node", "nodeId": "s", "title": title, "detail": "", "x": version});
        let content = json!({ "cards": [card] }).to_string();
        desk.writer
            .save_canvas_board(&desk.owner, "b", "Board", version, &content)
            .unwrap();
        let found = desk.writer.references_of(ME, CANVAS, "b").unwrap();
        assert_eq!(found.len(), 1);
        found[0].state
    };
    write("one and more");
    assert_eq!(save(0, "one"), ReferenceState::Same);
    write("two");
    assert_eq!(save(1, "one"), ReferenceState::Changed);
    assert_eq!(save(2, "two"), ReferenceState::Same);
    assert_eq!(
        save(3, "one"),
        ReferenceState::Changed,
        "undone on the screen"
    );
    let version = desk.writer.references_version().unwrap();
    let place = std::slice::from_ref(&desk.owner);
    desk.writer
        .accept_references(place, CANVAS, "b", Some("s"), version)
        .unwrap()
        .unwrap();
    assert_eq!(save(4, "one"), ReferenceState::Same, "kept as it is");
    write("three");
    assert_eq!(save(5, "one"), ReferenceState::Changed);
}
