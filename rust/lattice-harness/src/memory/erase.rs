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
    let mut discard = BTreeSet::new();
    let mut preserve = BTreeSet::new();
    {
        let mut stmt = conn.prepare(
            "SELECT m.text, r.origin, m.source_run, m.session
             FROM memory_reviews r JOIN memory_records m ON m.id = r.memory_id
             WHERE r.status = 'rejected'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let run: Option<String> = row.get(2)?;
            let session: Option<String> = row.get(3)?;
            let keys = if run.is_some_and(|id| marks.runs.contains(&id))
                || session.is_some_and(|id| marks.conversations.contains(&id))
            {
                &mut discard
            } else {
                &mut preserve
            };
            keys.insert(super::review::text_key(&row.get::<_, String>(0)?));
            keys.extend(row.get::<_, Option<String>>(1)?);
        }
    }
    let mut delete = conn.prepare("DELETE FROM memory_rejections WHERE key=?1")?;
    for key in discard.difference(&preserve) {
        delete.execute([key])?;
    }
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
        conn.execute_batch(
            "UPDATE memory_reviews SET status='rejected',origin='origin:'||memory_id;
             UPDATE memory_records SET text='shared' WHERE id IN ('b','c');
             UPDATE memory_records SET text='vanishingibex' WHERE id='a';
             INSERT INTO memory_rejections(key,decided_ms)
             VALUES ('origin:a',1),('origin:b',1),('origin:c',1),('unknown',1);",
        )
        .unwrap();
        for text in ["vanishingibex", "shared"] {
            conn.execute(
                "INSERT INTO memory_rejections(key,decided_ms) VALUES (?1,1)",
                [crate::memory::review::text_key(text)],
            )
            .unwrap();
        }
        let contains_word = || {
            let bytes = std::fs::read(root.join(schema::DB_FILE_NAME)).unwrap();
            bytes
                .windows(b"vanishingibex".len())
                .any(|w| w == b"vanishingibex")
        };
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        assert!(contains_word());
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
        assert!(!contains_word());
        let keys = conn
            .prepare("SELECT key FROM memory_rejections")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<BTreeSet<String>, _>>()
            .unwrap();
        assert_eq!(
            keys,
            BTreeSet::from([
                "origin:c".to_string(),
                "unknown".to_string(),
                crate::memory::review::text_key("shared")
            ])
        );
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
