use std::sync::{Arc, PoisonError, RwLockReadGuard};
use std::time::{Duration, Instant};

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::regenerate_lineage;
use rusqlite::Connection;

use super::*;
use crate::hnsw::invalidate_db;

const MODEL: &str = "fence-model";
const DIM: usize = 8;

struct Brain {
    dir: tempfile::TempDir,
    writer: GraphWriter,
    reader: Connection,
    _cached: RwLockReadGuard<'static, ()>,
}

fn brain() -> Brain {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("kg.sqlite");
    let store = Arc::new(Store::open(&db).unwrap());
    let writer = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
    let reader = Connection::open(&db).unwrap();
    let cached = crate::hnsw::CACHE_USERS
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    Brain {
        dir,
        writer,
        reader,
        _cached: cached,
    }
}

fn vector(seed: usize) -> Vec<f32> {
    (0..DIM)
        .map(|axis| (((seed * 31 + axis * 17) % 97) as f32 - 48.0) / 48.0)
        .collect()
}

fn axis(which: usize) -> Vec<f32> {
    let mut unit = vec![0.0; DIM];
    unit[which] = 1.0;
    unit
}

fn query(vector: &[f32]) -> Vec<f64> {
    vector.iter().map(|value| f64::from(*value)).collect()
}

impl Brain {
    fn workspace_node(&self, workspace: &str) {
        self.writer
            .write_txn(|txn| {
                txn.execute(
                    "INSERT INTO nodes(id, type, title, summary, raw_json, metadata_json, created_at, updated_at)
                     VALUES (?1, 'Document', ?1, '', '{}', '{}', '2026-12-01', '2026-12-01')",
                    [format!("doc:{workspace}")],
                )?;
                txn.execute(
                    "INSERT OR REPLACE INTO nodes_v2(id, type, label, workspace_id, created_at, updated_at)
                     VALUES (?1, 'Document', ?1, ?2, '2026-12-01', '2026-12-01')",
                    [&format!("doc:{workspace}"), workspace],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn put(&self, workspace: &str, rows: &[(String, Vec<f32>)], at: &str) {
        self.writer
            .write_txn(|txn| {
                let mut statement = txn.prepare_cached(
                    "INSERT INTO vector_embeddings(item_id, item_type, source_node, text_hash,
                       embedding, embedding_dim, embedding_model, metadata_json, indexed_at)
                     VALUES (?1, 'chunk', ?2, ?1 || ?5, ?3, ?4, ?6, '{}', ?5)
                     ON CONFLICT(item_id) DO UPDATE SET text_hash=excluded.text_hash,
                       embedding=excluded.embedding, indexed_at=excluded.indexed_at",
                )?;
                for (id, values) in rows {
                    let blob: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
                    statement.execute(rusqlite::params![
                        id,
                        format!("doc:{workspace}"),
                        blob,
                        DIM as i64,
                        at,
                        MODEL
                    ])?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn fill(&self, workspace: &str, count: usize) {
        self.workspace_node(workspace);
        let rows: Vec<_> = (0..count)
            .map(|n| (format!("{workspace}-{n:05}"), vector(n)))
            .collect();
        self.put(workspace, &rows, "2026-12-01T00:00:00");
    }

    fn read(&self, vector: &[f32], scope: &str) -> Result<FencedCandidates, String> {
        query_fenced(&self.reader, MODEL, DIM, &query(vector), 5, scope)
    }

    /// The key of the cached index, whose path is the one SQLite resolved.
    fn key(&self) -> GraphKey {
        let path = self.reader.path().unwrap();
        (path.into(), MODEL.to_string(), DIM)
    }

    /// Waits until no catch-up holds the index any more.
    fn rest(&self) {
        let key = self.key();
        let entry = crate::hnsw::cache().checkout(&key).entry;
        let deadline = Instant::now() + Duration::from_secs(60);
        while entry.catching_up.load(std::sync::atomic::Ordering::Acquire) {
            assert!(Instant::now() < deadline, "the catch-up never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn settle(&self) -> FencedCandidates {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match self.read(&axis(0), "*") {
                Ok(found) if found.state == FenceState::Current => {
                    self.rest();
                    return found;
                }
                _ if Instant::now() > deadline => panic!("the index never caught up"),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

const LARGE: usize = INLINE_SYNC_ROWS as usize + 200;

#[test]
fn a_small_index_is_synced_by_the_reader() {
    let brain = brain();
    brain.fill("w1", 20);
    assert_eq!(
        brain.read(&axis(0), "w1").unwrap().state,
        FenceState::Current
    );
    brain.put("w1", &[("fresh".into(), axis(3))], "2026-12-02T00:00:00");
    let found = brain.read(&axis(3), "w1").unwrap();
    assert_eq!(found.state, FenceState::Current);
    assert_eq!(found.ids[0], "fresh");
}

#[test]
fn a_large_index_is_built_in_the_background_and_then_serves_new_rows_at_once() {
    let brain = brain();
    brain.fill("w1", LARGE);
    let cold = brain.read(&axis(0), "w1").unwrap_err();
    assert!(cold.contains("in the background"), "{cold}");
    assert_eq!(brain.settle().index_size, LARGE);

    brain.put("w1", &[("fresh".into(), axis(3))], "2026-12-02T00:00:00");
    let found = brain.read(&axis(3), "w1").unwrap();
    assert_eq!(found.ids[0], "fresh");
    assert_eq!(found.state, FenceState::Merged { rows: 1 });
    assert_eq!(brain.settle().index_size, LARGE + 1);
    assert_eq!(brain.read(&axis(3), "w1").unwrap().ids[0], "fresh");
}

#[test]
fn an_updated_row_is_ranked_by_its_new_vector_before_the_catch_up() {
    let brain = brain();
    brain.fill("w1", LARGE);
    let _ = brain.read(&axis(0), "w1");
    brain.settle();
    brain.put("w1", &[("w1-00000".into(), axis(5))], "2026-12-03T00:00:00");
    let found = brain.read(&axis(5), "w1").unwrap();
    assert_eq!(found.ids[0], "w1-00000");
    assert_eq!(found.ids.iter().filter(|id| *id == "w1-00000").count(), 1);
}

#[test]
fn another_workspaces_commits_do_not_lag_a_scoped_reader() {
    let brain = brain();
    brain.fill("w1", LARGE);
    brain.workspace_node("w2");
    let _ = brain.read(&axis(0), "w1");
    brain.settle();
    brain.put("w2", &[("other".into(), axis(3))], "2026-12-02T00:00:00");
    assert_eq!(
        brain.read(&axis(3), "w1").unwrap().state,
        FenceState::Current
    );
    assert_eq!(
        brain.read(&axis(3), "*").unwrap().state,
        FenceState::Merged { rows: 1 }
    );
}

#[test]
fn more_missing_rows_than_one_reader_scores_is_reported_as_pending() {
    let brain = brain();
    brain.fill("w1", LARGE);
    let _ = brain.read(&axis(0), "w1");
    brain.settle();
    let key = brain.key();
    let entry = crate::hnsw::cache().checkout(&key).entry;
    entry
        .catching_up
        .store(true, std::sync::atomic::Ordering::Release);
    let late: Vec<_> = (0..MERGE_ROWS + 40)
        .map(|n| (format!("late-{n:04}"), vector(n + 7)))
        .collect();
    brain.put("w1", &late, "2026-12-02T00:00:00");
    brain.put("w1", &[("newest".into(), axis(3))], "2026-12-03T00:00:00");
    let found = brain.read(&axis(3), "w1").unwrap();
    assert_eq!(found.state, FenceState::Pending { scored: MERGE_ROWS });
    assert_eq!(found.ids[0], "newest");
    entry
        .catching_up
        .store(false, std::sync::atomic::Ordering::Release);
    assert_eq!(brain.settle().index_size, LARGE + late.len() + 1);
}

#[test]
fn a_restored_store_never_answers_from_the_previous_lineage() {
    let brain = brain();
    brain.fill("w1", LARGE);
    let _ = brain.read(&axis(0), "w1");
    brain.settle();
    brain
        .writer
        .write_txn(|txn| {
            txn.execute("DELETE FROM vector_embeddings WHERE item_id='w1-00001'", [])?;
            regenerate_lineage(txn)?;
            Ok(())
        })
        .unwrap();
    let error = brain.read(&axis(0), "w1").unwrap_err();
    assert!(error.contains("in the background"), "{error}");
    assert_eq!(brain.settle().index_size, LARGE - 1);
}

#[test]
fn a_held_index_makes_the_reader_scan_instead_of_waiting() {
    let brain = brain();
    brain.fill("w1", 10);
    brain.read(&axis(0), "w1").unwrap();
    let key = brain.key();
    let entry = crate::hnsw::cache().checkout(&key).entry;
    let _held = entry.write();
    let started = Instant::now();
    assert!(brain.read(&axis(0), "w1").unwrap_err().contains("busy"));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn deleted_rows_leave_the_index_and_its_snapshot_is_tied_to_the_lineage() {
    let brain = brain();
    brain.fill("w1", LARGE);
    let _ = brain.read(&axis(0), "w1");
    brain.settle();
    brain
        .writer
        .write_txn(|txn| {
            txn.execute(
                "DELETE FROM vector_embeddings WHERE item_id < 'w1-00010'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let _ = brain.read(&axis(0), "w1");
    assert_eq!(brain.settle().index_size, LARGE - 10);
    crate::hnsw::flush_dirty();
    let db = brain.dir.path().join("kg.sqlite");
    invalidate_db(&db);
    assert_eq!(brain.read(&axis(0), "w1").unwrap().index_size, LARGE - 10);
    invalidate_db(&db);
    brain
        .writer
        .write_txn(|txn| regenerate_lineage(txn).map(|_| ()))
        .unwrap();
    assert!(brain.read(&axis(0), "w1").is_err());
    brain.settle();
}
