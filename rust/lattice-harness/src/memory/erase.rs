//! Taking what runs of an erased workspace remembered out of the memory, and their recordings.

use std::collections::BTreeSet;
use std::path::Path;

use lattice_base::store::erase::Marks;
use lattice_harness_api::ids::RunId;
use lattice_harness_api::HarnessResult;

use super::schema::{self, io_error, storage_error};
use super::trajectory::trajectory_path;

/// Rows of the memory by what named their origin. `memory_reviews` goes with the memory it is on.
const NAMED: &[(&str, &str, bool)] = &[
    ("memory_records", "source_run", true),
    ("memory_records", "session", false),
    ("memory_episodes", "run_id", true),
    ("memory_episodes", "session", false),
];

fn rows(conn: &rusqlite::Connection, marks: &Marks) -> rusqlite::Result<usize> {
    let mut gone = 0;
    for (table, column, by_run) in NAMED {
        let names: &BTreeSet<String> = if *by_run {
            &marks.runs
        } else {
            &marks.conversations
        };
        let mut statement = conn.prepare(&format!("DELETE FROM {table} WHERE {column} = ?1"))?;
        for name in names {
            gone += statement.execute([name])?;
        }
    }
    conn.execute(
        "DELETE FROM memory_reviews WHERE memory_id NOT IN (SELECT id FROM memory_records)",
        [],
    )?;
    Ok(gone)
}

/// Deletes the memories, episodes and recordings of the named runs and conversations.
///
/// A memory that was saved without either is not found, since nothing says where it came from.
pub fn erase(data_dir: &Path, marks: &Marks) -> HarnessResult<usize> {
    for run in &marks.runs {
        match std::fs::remove_file(trajectory_path(data_dir, &RunId::from(run.as_str()))) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(io_error(error))
            }
            _ => {}
        }
    }
    let path = data_dir.join(schema::DB_FILE_NAME);
    if !path.exists() {
        return Ok(0);
    }
    let mut conn = schema::open(&path)?;
    conn.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))
        .map_err(storage_error)?;
    let txn = conn.transaction().map_err(storage_error)?;
    let gone = rows(&txn, marks).map_err(storage_error)?;
    txn.commit().map_err(storage_error)?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .map_err(storage_error)?;
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_named_runs_and_conversations_left_goes() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let conn = schema::open(&root.join(schema::DB_FILE_NAME)).unwrap();
        for (id, session, run) in [
            ("a", Some("talk-1"), None),
            ("b", None, Some("run-1")),
            ("c", Some("talk-2"), Some("run-2")),
            ("d", None, None),
        ] {
            conn.execute(
                "INSERT INTO memory_records
                    (id, tier, kind, text, norm_text, token_key, confidence, created_ms,
                     last_used_ms, session, source_run)
                 VALUES (?1, 'semantic', 'fact', ?1, ?1, ?1, 1.0, 1, 1, ?2, ?3)",
                rusqlite::params![id, session, run],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO memory_reviews(memory_id, reason, staged_ms) VALUES (?1, 'new', 1)",
                [id],
            )
            .unwrap();
        }
        let recording = |run: &str| trajectory_path(root, &RunId::from(run));
        std::fs::create_dir_all(recording("run-1").parent().unwrap()).unwrap();
        for run in ["run-1", "run-2"] {
            std::fs::write(recording(run), "{}\n").unwrap();
        }
        let marks = Marks {
            workspace: "team".into(),
            runs: ["run-1".into()].into(),
            conversations: ["talk-1".into()].into(),
            ..Marks::default()
        };
        assert_eq!(erase(root, &marks).unwrap(), 2);
        assert_eq!(erase(root, &marks).unwrap(), 0);
        for table in ["memory_records", "memory_reviews"] {
            let left: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(left, 2, "{table}");
        }
        assert!(!recording("run-1").exists());
        assert!(recording("run-2").exists());
    }
}
