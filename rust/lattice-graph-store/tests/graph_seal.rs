use std::path::Path;
use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::{open_read_write, CoreError, Store};
use lattice_graph_store::graph_write::seal::{
    inspect_seal, is_touch_trigger, register_graph_writer_functions, remove_touch_guards,
    TRACKED_TABLES,
};
use lattice_graph_store::graph_write::{GraphWriter, SystemClock};
use lattice_graph_store::record_mark;
use lattice_graph_store::{
    capture_fence, graph_revision, prune_expired_outbox, prune_outbox, read_epoch, read_outbox,
    regenerate_lineage,
};
use lattice_store_api::epoch::GraphEpoch;
use lattice_store_api::graph::NodeSpec;
use rusqlite::Connection;

/// Three changes of each table that holds the words of a source.
const REFERENCE_TRIGGERS: usize = 9;

const ROWS: [(&str, &str); 8] = [
    ("nodes_v2", "INSERT INTO nodes_v2(id,type,label,workspace_id,created_at,updated_at) VALUES('n','T','L','w1','t','t')"),
    ("edges_v2", "INSERT INTO edges_v2(id,source,target,type,created_at) VALUES('e','n','n','R','t')"),
    ("chunks", "INSERT INTO chunks VALUES('c','n','x','{}','t')"),
    ("chunk_parents", "INSERT INTO chunk_parents VALUES('p','n',0,'x','{}','t')"),
    ("ingestion_provenance", "INSERT INTO ingestion_provenance(id,node_id,source_type,pipeline,workspace_id,created_at) VALUES('i','n','s','p','w1','t')"),
    ("knowledge_sources", "INSERT INTO knowledge_sources(id,root_path,os_type,status,consent_json,created_at,updated_at) VALUES('k','/r','mac','active','{}','t','t')"),
    ("entity_do_not_merge", "INSERT INTO entity_do_not_merge VALUES('a','b','w1','','t')"),
    ("vector_embeddings", "INSERT INTO vector_embeddings VALUES('n','node','n','h',x'00',1,'m','{}','t')"),
];

fn open(path: &Path) -> GraphWriter {
    GraphWriter::with_parts(
        Arc::new(Store::open(path).unwrap()),
        path.with_extension("blobs"),
        LocalEmbeddingModel::new(384),
        Arc::new(SystemClock),
    )
    .unwrap()
}

fn node(id: &str, workspace: &str) -> NodeSpec {
    NodeSpec {
        id: id.into(),
        node_type: "Concept".into(),
        title: id.into(),
        workspace_id: Some(workspace.into()),
        ..NodeSpec::default()
    }
}

fn epoch(writer: &GraphWriter) -> GraphEpoch {
    writer
        .store()
        .with_read_conn(read_epoch)
        .unwrap()
        .expect("a sealed store has an epoch")
}

fn sealed_store(path: &Path) -> GraphWriter {
    let writer = open(path);
    writer
        .write_txn(|txn| {
            txn.execute_batch(lattice_graph_store::graph_write::chunk_parents::CHUNK_PARENTS_SQL)?;
            lattice_graph_store::entity_resolution_ext::ensure_entity_resolution_tables(txn)?;
            txn.execute_batch("INSERT INTO nodes VALUES('n','T','L','','{}','{}','t','t')")?;
            for (_, sql) in ROWS {
                txn.execute(sql, [])?;
            }
            Ok(())
        })
        .unwrap();
    writer
}

#[test]
fn unregistered_connections_can_read_but_not_write_any_tracked_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    let writer = sealed_store(&path);
    let before = epoch(&writer);
    let raw = Connection::open(&path).unwrap();
    assert_eq!(ROWS.map(|(table, _)| table), TRACKED_TABLES);
    for (table, _) in ROWS {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1, "{table}");
        for sql in [
            format!("DELETE FROM {table}"),
            format!("UPDATE {table} SET rowid = rowid"),
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table}"),
        ] {
            let error = raw.execute(&sql, []).expect_err(&sql).to_string();
            assert!(
                error.contains("no such function: lattice_"),
                "{sql}: {error}"
            );
        }
    }
    assert_eq!(epoch(&writer), before);
}

#[test]
fn one_transaction_appends_one_row_with_every_scope() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    let start = epoch(&writer).seq;
    writer
        .upsert_nodes(&[node("a", "w1"), node("b", "w2"), node("c", "w1")])
        .unwrap();
    writer.upsert_nodes(&[node("d", "w1")]).unwrap();
    let entries = writer
        .store()
        .with_read_conn(|conn| read_outbox(conn, start, 10))
        .unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!([entries[0].seq, entries[1].seq], [start + 1, start + 2]);
    assert!(entries[0].affects("w1") && entries[0].affects("w2"));
    assert!(entries[1].affects("w1") && !entries[1].affects("w2"));
    assert!(!entries[0]
        .effects
        .iter()
        .any(|touch| touch.visibility_changed));
}

#[test]
fn a_deletion_names_the_workspace_it_withdrew_from() {
    let dir = tempfile::tempdir().unwrap();
    let writer = sealed_store(&dir.path().join("graph.sqlite"));
    let withdrawn_by = |sql: &str| {
        let before = epoch(&writer).seq;
        writer.write_txn(|txn| Ok(txn.execute_batch(sql)?)).unwrap();
        writer
            .store()
            .with_read_conn(|conn| read_outbox(conn, before, 10))
            .unwrap()
            .into_iter()
            .flat_map(|entry| entry.effects)
            .filter(|touch| touch.visibility_changed)
            .map(|touch| (touch.kind, touch.scope, touch.records))
            .collect::<Vec<_>>()
    };
    let named = |table: &str, records: &[&str]| {
        let mut records: Vec<String> = records.iter().map(|id| record_mark(id)).collect();
        records.sort();
        vec![(table.to_string(), "w1".to_string(), records)]
    };
    assert_eq!(
        withdrawn_by("DELETE FROM vector_embeddings; DELETE FROM ingestion_provenance"),
        []
    );
    assert_eq!(withdrawn_by("DELETE FROM chunks"), named("chunks", &["n"]));
    assert_eq!(
        withdrawn_by("DELETE FROM edges_v2"),
        named("edges_v2", &["n"])
    );
    assert_eq!(
        withdrawn_by("DELETE FROM nodes_v2 WHERE id='n'"),
        named("nodes_v2", &["n"])
    );
}

#[test]
fn moving_a_node_dirties_both_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    writer.upsert_nodes(&[node("a", "w1")]).unwrap();
    let before = epoch(&writer).seq;
    writer
        .write_txn(|txn| {
            txn.execute("UPDATE nodes_v2 SET workspace_id='w2' WHERE id='a'", [])?;
            Ok(())
        })
        .unwrap();
    let entries = writer
        .store()
        .with_read_conn(|conn| read_outbox(conn, before, 10))
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].affects("w1") && entries[0].affects("w2"));
    assert!(entries[0]
        .effects
        .iter()
        .all(|touch| touch.visibility_changed));
}

#[test]
fn rollbacks_leave_no_row_and_savepoints_do_not_lose_later_writes() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    let before = epoch(&writer);
    let failed: Result<(), CoreError> = writer.write_txn(|txn| {
        txn.execute(ROWS[0].1, [])?;
        Err(CoreError::InvalidRequest("abort".into()))
    });
    assert!(failed.is_err());
    assert_eq!(epoch(&writer), before);
    writer
        .write_txn(|txn| {
            txn.execute_batch("SAVEPOINT s")?;
            txn.execute(ROWS[0].1, [])?;
            txn.execute_batch("ROLLBACK TO s; RELEASE s")?;
            txn.execute(ROWS[0].1, [])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(epoch(&writer).seq, before.seq + 1);
}

#[test]
fn a_writer_survives_pool_maintenance() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    writer.store().with_maintenance(|| ()).unwrap();
    writer.upsert_nodes(&[node("a", "w1")]).unwrap();
}

#[test]
fn a_v4_store_is_migrated_in_place_and_reopening_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    open(&path).upsert_nodes(&[node("a", "w1")]).unwrap();
    let raw = Connection::open(&path).unwrap();
    remove_touch_guards(&raw).unwrap();
    raw.execute_batch(
        "DROP TABLE graph_outbox; DELETE FROM kg_meta WHERE key='lineage';
         UPDATE kg_meta SET value='4' WHERE key='db_format_version'; PRAGMA user_version=4;",
    )
    .unwrap();
    assert!(read_epoch(&raw).unwrap().is_none());
    assert_eq!(graph_revision(&raw), 0);
    drop(raw);

    let writer = open(&path);
    let migrated = epoch(&writer);
    let raw = Connection::open(&path).unwrap();
    assert!(inspect_seal(&raw).unwrap().is_sealed());
    let (version, nodes): (i64, i64) = raw
        .query_row(
            "SELECT (SELECT user_version FROM pragma_user_version), COUNT(*) FROM nodes_v2",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((version, nodes), (5, 1));
    drop(writer);
    assert_eq!(epoch(&open(&path)), migrated);
}

#[test]
fn a_restored_store_never_satisfies_an_older_fence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    let writer = open(&path);
    writer.upsert_nodes(&[node("a", "w1")]).unwrap();
    let before = epoch(&writer);
    let revision = writer
        .store()
        .with_read_conn(|conn| Ok(graph_revision(conn)))
        .unwrap();
    let fence = writer
        .store()
        .with_read_conn(|conn| capture_fence(conn, "w1"))
        .unwrap()
        .unwrap();
    assert!(fence.is_satisfied_by(&before));
    let mut raw = open_read_write(&path).unwrap();
    GraphWriter::restore_spatial_exports(&mut raw, dir.path()).unwrap();
    let after = epoch(&writer);
    assert_eq!(after.seq, before.seq);
    assert_ne!(after.lineage, before.lineage);
    assert!(!fence.is_satisfied_by(&after));
    assert!(!fence.is_satisfied_by(&GraphEpoch {
        seq: u64::MAX,
        ..after
    }));
    assert_ne!(graph_revision(&raw), revision);
    assert_ne!(regenerate_lineage(&raw).unwrap(), Some(after.lineage));
}

#[test]
fn doctor_removes_the_guards_and_the_next_open_restores_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    let writer = sealed_store(&path);
    let before = epoch(&writer);
    drop(writer);
    let raw = Connection::open(&path).unwrap();
    assert_eq!(
        remove_touch_guards(&raw).unwrap().len(),
        ROWS.len() * 3 + REFERENCE_TRIGGERS
    );
    assert!(remove_touch_guards(&raw).unwrap().is_empty());
    raw.execute("UPDATE nodes_v2 SET label='repaired'", [])
        .unwrap();
    assert!(!inspect_seal(&raw).unwrap().is_sealed());
    let writer = open(&path);
    assert_ne!(epoch(&writer).lineage, before.lineage);
    assert!(raw.execute("DELETE FROM nodes_v2", []).is_err());
}

#[test]
fn pruning_keeps_the_newest_row_so_sequences_never_restart() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    for id in ["a", "b", "c"] {
        writer.upsert_nodes(&[node(id, "w1")]).unwrap();
    }
    let before = epoch(&writer);
    writer.write_txn(|txn| prune_outbox(txn, u64::MAX)).unwrap();
    assert_eq!(epoch(&writer), before);
    writer.upsert_nodes(&[node("d", "w1")]).unwrap();
    assert_eq!(epoch(&writer).seq, before.seq + 1);
}

#[test]
fn expired_commits_are_pruned_and_recent_ones_stay() {
    let dir = tempfile::tempdir().unwrap();
    let writer = open(&dir.path().join("graph.sqlite"));
    for id in ["a", "b", "c", "d"] {
        writer.upsert_nodes(&[node(id, "w1")]).unwrap();
    }
    let last = epoch(&writer).seq;
    let commits = |from: u64| {
        writer
            .store()
            .with_read_conn(|conn| read_outbox(conn, from, 100))
            .unwrap()
    };
    let kept = commits(last - 2);
    let now = kept[1].at_ms;
    let week = lattice_graph_store::graph_write::outbox::OUTBOX_RETENTION_MS;
    writer
        .write_txn(|txn| {
            txn.execute(
                "UPDATE graph_outbox SET at_ms = at_ms - ?1 - 1000 WHERE seq <= ?2",
                [week, last as i64 - 2],
            )?;
            Ok(())
        })
        .unwrap();
    let pruned = writer
        .write_txn(|txn| prune_expired_outbox(txn, now))
        .unwrap();
    assert!(pruned >= 2);
    assert_eq!(commits(0), kept);
    assert_eq!(epoch(&writer).seq, last);
    assert_eq!(
        writer
            .write_txn(|txn| prune_expired_outbox(txn, now))
            .unwrap(),
        0
    );
}

#[test]
fn an_embedding_touches_the_workspace_of_its_node_and_hides_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let writer = sealed_store(&dir.path().join("graph.sqlite"));
    let before = epoch(&writer).seq;
    writer
        .write_txn(|txn| {
            txn.execute("UPDATE vector_embeddings SET embedding = x'01'", [])?;
            Ok(())
        })
        .unwrap();
    let entries = writer
        .store()
        .with_read_conn(|conn| read_outbox(conn, before, 10))
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].effects.len(), 1);
    let touch = &entries[0].effects[0];
    assert_eq!(touch.kind, "vector_embeddings");
    assert!(!touch.visibility_changed);
    assert!(entries[0].affects("w1") && !entries[0].affects("w2"));
}

#[test]
fn registration_is_idempotent() {
    let mut conn = Connection::open_in_memory().unwrap();
    assert!(register_graph_writer_functions(&mut conn).unwrap());
    assert!(!register_graph_writer_functions(&mut conn).unwrap());
}

#[test]
fn only_the_exact_trigger_bodies_are_recognised() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.sqlite");
    drop(sealed_store(&path));
    let conn = open_read_write(&path).unwrap();
    let mut statement = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE type='trigger' AND name LIKE 'lattice_touch_%'")
        .unwrap();
    let triggers: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        triggers.len(),
        TRACKED_TABLES.len() * 3 + REFERENCE_TRIGGERS
    );
    for (name, sql) in &triggers {
        assert!(is_touch_trigger(name, sql), "{name}");
        let forged = sql.replace("; END", "; DELETE FROM nodes_v2; END");
        assert!(!is_touch_trigger(name, &forged), "{name}");
    }
}
