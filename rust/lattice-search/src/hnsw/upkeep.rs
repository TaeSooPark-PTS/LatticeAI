//! Finds saved vector indexes that cannot be read, so they can be dropped and built again.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{external, snapshot};

/// Saved vector indexes that are of no use any more. The vectors themselves are kept elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DamagedSnapshots {
    pub rows: Vec<i64>,
    pub files: Vec<PathBuf>,
    pub checked: usize,
}

/// Reads every index saved in or beside the store at `db`.
pub fn damaged_snapshots(conn: &Connection, db: &Path) -> rusqlite::Result<DamagedSnapshots> {
    let mut found = DamagedSnapshots::default();
    if snapshot::snapshot_table_exists(conn)? {
        let mut statement =
            conn.prepare("SELECT rowid, dimension, node_count FROM hnsw_snapshots")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (rowid, dimension, nodes): (i64, i64, i64) =
                (row.get(0)?, row.get(1)?, row.get(2)?);
            found.checked += 1;
            if dimension <= 0 || nodes < 0 || snapshot::decode_stored_snapshot(conn, rowid).is_err()
            {
                found.rows.push(rowid);
            }
        }
    }
    let (checked, files) = external::unreadable(db);
    found.checked += checked;
    found.files = files;
    Ok(found)
}

/// Drops the damaged indexes. The next search over those vectors builds them again.
pub fn discard_snapshots(conn: &Connection, damaged: &DamagedSnapshots) -> rusqlite::Result<usize> {
    let mut dropped = 0;
    for rowid in &damaged.rows {
        dropped += conn.execute("DELETE FROM hnsw_snapshots WHERE rowid = ?1", [rowid])?;
    }
    for file in &damaged.files {
        if std::fs::remove_file(file).is_ok() {
            dropped += 1;
        }
        let _ = std::fs::remove_file(file.with_extension("index"));
    }
    Ok(dropped)
}

/// Whether the store still holds indexes that earlier versions kept in it.
pub fn holds_stored_snapshots(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(snapshot::snapshot_table_exists(conn)?
        && conn.query_row("SELECT EXISTS(SELECT 1 FROM hnsw_snapshots)", [], |row| {
            row.get(0)
        })?)
}

/// Drops the indexes that earlier versions kept in the store. Nothing reads them any more.
pub fn discard_stored_snapshots(conn: &Connection) -> rusqlite::Result<usize> {
    if !snapshot::snapshot_table_exists(conn)? {
        return Ok(0);
    }
    conn.execute("DELETE FROM hnsw_snapshots", [])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_indexes_are_found_and_dropped_and_sound_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph.sqlite");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE hnsw_snapshots(dimension, node_count, payload_blob); INSERT INTO hnsw_snapshots VALUES(3, 1, x'0011');").unwrap();
        let mut graph = crate::hnsw::graph::NativeHnswGraph::new(2);
        graph.upsert("a".into(), "1".into(), &[1., 0.]);
        external::save(&db, "sound", &graph, "t").unwrap();
        let broken = dir.path().join("ann").join("broken.v2");
        std::fs::write(&broken, b"noise").unwrap();
        std::fs::write(broken.with_extension("index"), b"more noise").unwrap();

        let damaged = damaged_snapshots(&conn, &db).unwrap();
        assert_eq!(damaged.checked, 3);
        assert_eq!(damaged.rows, [1]);
        assert_eq!(damaged.files, [broken]);
        assert_eq!(discard_snapshots(&conn, &damaged).unwrap(), 2);
        let left = damaged_snapshots(&conn, &db).unwrap();
        assert_eq!((left.checked, left.rows.len(), left.files.len()), (1, 0, 0));
        assert!(external::load(&db, "sound", 2).unwrap().is_some());
    }
}
