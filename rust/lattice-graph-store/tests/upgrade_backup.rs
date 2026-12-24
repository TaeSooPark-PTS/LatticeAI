use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::{open_read_only, CoreError, Store};
use lattice_graph_store::graph_write::upgrade::{restore_upgrade_backup, upgrade_backups};
use lattice_graph_store::graph_write::{GraphWriter, SystemClock};
use lattice_store_api::graph::NodeSpec;
use rusqlite::{types::Value, Connection};

const OLD_STORES: [&str; 2] = ["parity_store.sqlite", "http/brain_store.sqlite"];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name)
}

fn try_open(path: &Path) -> Result<GraphWriter, CoreError> {
    GraphWriter::with_parts(
        Arc::new(Store::open(path).unwrap()),
        path.with_extension("blobs"),
        LocalEmbeddingModel::new(384),
        Arc::new(SystemClock),
    )
}

fn old_store(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join("knowledge_graph.sqlite");
    std::fs::copy(fixture(name), &path).unwrap();
    path
}

/// Every row of every table, the internal ones of the search index included.
fn contents(path: &Path) -> Vec<(String, Vec<String>)> {
    let conn = open_read_only(path).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut statement = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let width = statement.column_count();
            let mut rows: Vec<String> = statement
                .query_map([], |row| {
                    (0..width)
                        .map(|column| row.get::<_, Value>(column))
                        .collect::<Result<Vec<_>, _>>()
                        .map(|values| format!("{values:?}"))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            rows.sort();
            (table, rows)
        })
        .collect()
}

fn format(path: &Path) -> i64 {
    open_read_only(path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_older_store_is_copied_before_the_upgrade_and_can_be_put_back_whole() {
    for name in OLD_STORES {
        let dir = tempfile::tempdir().unwrap();
        let path = old_store(dir.path(), name);
        let before = contents(&path);
        assert_eq!(format(&path), 4);

        let writer = try_open(&path).unwrap();
        writer
            .upsert_nodes(&[NodeSpec {
                id: "after-the-upgrade".into(),
                node_type: "Concept".into(),
                title: "later".into(),
                ..NodeSpec::default()
            }])
            .unwrap();
        drop(writer);
        assert_eq!(format(&path), 5);
        let upgraded = contents(&path);
        for (table, rows) in &before {
            if [
                "nodes",
                "nodes_v2",
                "edges",
                "edges_v2",
                "chunks",
                "raw_documents",
            ]
            .contains(&table.as_str())
            {
                let (_, now) = upgraded.iter().find(|(known, _)| known == table).unwrap();
                assert!(rows.iter().all(|row| now.contains(row)), "{name}: {table}");
            }
        }

        let backups = upgrade_backups(&path).unwrap();
        assert_eq!(backups.len(), 1, "{name}");
        assert_eq!((backups[0].from_format, backups[0].to_format), (4, 5));
        assert_eq!(backups[0].lineage_before, None);
        assert!(backups[0].lineage_after.is_some());

        let restored = restore_upgrade_backup(&path, Some(&backups[0].file)).unwrap();
        assert_eq!(restored.format, 4);
        assert_eq!(contents(&path), before, "{name}");
        let replaced = restored.replaced_store.unwrap();
        assert_eq!(contents(&replaced), upgraded, "nothing newer is lost");

        try_open(&path).unwrap();
        assert_eq!(format(&path), 5, "a restored store can be upgraded again");
    }
}

#[test]
fn a_store_that_cannot_be_backed_up_is_not_touched() {
    let dir = tempfile::tempdir().unwrap();
    let path = old_store(dir.path(), OLD_STORES[0]);
    let before = contents(&path);
    std::fs::write(dir.path().join("backups"), b"in the way").unwrap();
    let refused = try_open(&path).unwrap_err().to_string();
    assert!(refused.contains("was not upgraded"), "{refused}");
    assert_eq!(format(&path), 4);
    assert_eq!(contents(&path), before);
}

#[test]
fn an_upgrade_that_fails_leaves_the_store_and_no_stray_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = old_store(dir.path(), OLD_STORES[0]);
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER stubborn BEFORE INSERT ON kg_meta BEGIN SELECT RAISE(ABORT, 'no'); END;",
    )
    .unwrap();
    drop(raw);
    let before = contents(&path);
    assert!(try_open(&path).is_err());
    assert_eq!(format(&path), 4);
    assert_eq!(contents(&path), before);
    assert!(upgrade_backups(&path).unwrap().is_empty());
}

#[test]
fn new_and_current_stores_are_not_copied() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("knowledge_graph.sqlite");
    drop(try_open(&path).unwrap());
    drop(try_open(&path).unwrap());
    assert!(upgrade_backups(&path).unwrap().is_empty());
    assert!(!dir.path().join("backups").exists());
}

#[test]
fn a_store_in_use_is_not_replaced_and_a_broken_one_is() {
    let dir = tempfile::tempdir().unwrap();
    let path = old_store(dir.path(), OLD_STORES[0]);
    let before = contents(&path);
    let writer = try_open(&path).unwrap();
    let refused = restore_upgrade_backup(&path, None).unwrap_err().to_string();
    assert!(refused.contains("in use"), "{refused}");
    assert_eq!(format(&path), 5);
    drop(writer);

    std::fs::write(&path, b"this is no longer a database, only scattered words").unwrap();
    let restored = restore_upgrade_backup(&path, None).unwrap();
    assert_eq!(contents(&path), before);
    assert!(restored.replaced_store.unwrap().exists());
    assert!(restore_upgrade_backup(&path, Some("../other.sqlite")).is_err());
}

#[test]
fn only_the_newest_three_copies_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = old_store(dir.path(), OLD_STORES[0]);
    for _ in 0..5 {
        drop(try_open(&path).unwrap());
        restore_upgrade_backup(&path, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let backups = upgrade_backups(&path).unwrap();
    assert_eq!(backups.len(), 3);
    assert!(backups
        .windows(2)
        .all(|pair| pair[0].created_ms > pair[1].created_ms));
}
