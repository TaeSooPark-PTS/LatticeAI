use std::path::Path;
use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_integrity::repair_store;
use lattice_graph_store::graph_write::GraphWriter;
use rusqlite::Connection;

fn fixture(dir: &Path) -> std::path::PathBuf {
    let db = dir.join("graph.sqlite");
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/http/brain_store.sqlite"
        ),
        &db,
    )
    .unwrap();
    db
}

fn count(db: &Path, sql: &str) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_dry_run_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = fixture(dir.path());
    Connection::open(&db)
        .unwrap()
        .query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
        .unwrap();
    let before = std::fs::read(&db).unwrap();
    let report = repair_store(&db, false).unwrap();
    assert!(!report.applied);
    assert!(report.has_work());
    assert!(report.backup.is_none());
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn lost_word_index_rows_come_back_and_the_store_before_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = fixture(dir.path());
    let nodes = count(&db, "SELECT COUNT(*) FROM nodes");
    assert!(nodes > 1);
    Connection::open(&db)
        .unwrap()
        .execute_batch("DELETE FROM node_fts_data WHERE id > 10")
        .unwrap();
    let report = repair_store(&db, true).unwrap();
    assert!(report.applied && report.sound(), "{report:?}");
    assert!(report.damage.word_indexes.contains("node_fts"));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM nodes"), nodes);
    assert_eq!(
        count(&db, "SELECT COUNT(DISTINCT node_id) FROM node_fts"),
        nodes
    );
    assert!(report.backup.unwrap().is_file());
    let again = repair_store(&db, true).unwrap();
    assert!(!again.applied && !again.has_work(), "{again:?}");
}

#[test]
fn a_damaged_analyzed_word_index_is_built_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = fixture(dir.path());
    let open = || {
        let store = Arc::new(Store::open(&db).unwrap());
        GraphWriter::open(store, dir.path().join("blobs")).unwrap()
    };
    let waiting = "SELECT COUNT(*) FROM node_term_docs WHERE rules = 0";
    drop(open());
    let nodes = count(&db, "SELECT COUNT(*) FROM nodes");
    assert_eq!(count(&db, waiting), 0);
    Connection::open(&db)
        .unwrap()
        .execute_batch("DELETE FROM node_terms_data WHERE id > 10")
        .unwrap();

    let report = repair_store(&db, true).unwrap();
    assert!(report.applied && report.sound(), "{report:?}");
    assert!(report.damage.word_indexes.contains("node_terms"));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM nodes"), nodes);

    drop(open());
    assert_eq!(count(&db, waiting), 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM node_term_docs"), nodes);
    let again = repair_store(&db, true).unwrap();
    assert!(!again.applied && !again.has_work(), "{again:?}");
}

#[test]
fn a_store_in_use_is_not_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let db = fixture(dir.path());
    let user = Connection::open(&db).unwrap();
    user.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .unwrap();
    user.query_row("SELECT COUNT(*) FROM nodes", [], |_| Ok(()))
        .unwrap();
    let refused = repair_store(&db, true).unwrap_err().to_string();
    assert!(refused.contains("in use"), "{refused}");
}
