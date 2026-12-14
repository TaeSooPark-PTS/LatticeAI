use std::collections::BTreeSet;

use lattice_base::store::CoreError;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::run::{Acknowledgement, CompletedRun};
use super::store::Owner;

pub(super) const RUNS_PER_OWNER: i64 = 128;

pub(super) fn ensure_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS collection_runs (
            run_id TEXT PRIMARY KEY,
            owner TEXT NOT NULL,
            workspace TEXT NOT NULL,
            collection TEXT NOT NULL,
            revision INTEGER NOT NULL,
            generation INTEGER NOT NULL,
            boot TEXT NOT NULL,
            watermark REAL NOT NULL,
            result_ids TEXT NOT NULL DEFAULT '[]',
            result_hash TEXT NOT NULL DEFAULT '',
            new_count INTEGER NOT NULL DEFAULT 0,
            local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
            recorded_at REAL NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_collection_runs_owner
            ON collection_runs(owner, workspace, collection, recorded_at);",
    )?;
    Ok(())
}

pub(super) fn result_ids(results: &Value) -> Vec<String> {
    results["matches"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn result_hash(ids: &[String]) -> String {
    let set: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let mut hasher = Sha256::new();
    for id in set {
        hasher.update(id.as_bytes());
        hasher.update([0u8]);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn previous(
    conn: &Connection,
    owner: &Owner,
    collection: &str,
) -> Result<Option<(String, Vec<String>, String)>, CoreError> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT run_id, result_ids, result_hash FROM collection_runs
             WHERE owner = ?1 AND workspace = ?2 AND collection = ?3
             ORDER BY recorded_at DESC, rowid DESC LIMIT 1",
            params![owner.id, owner.workspace, collection],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(row
        .map(|(run_id, ids, hash)| (run_id, serde_json::from_str(&ids).unwrap_or_default(), hash)))
}

pub(super) fn record(
    conn: &Connection,
    run: &CompletedRun,
    boot: &str,
    ids: &[String],
    new_count: i64,
    recorded_at: f64,
) -> Result<Value, CoreError> {
    ensure_schema(conn)?;
    let hash = result_hash(ids);
    let change = match previous(conn, &run.owner, &run.collection)? {
        None => json!({"first_run": true, "changed": false, "added": [], "removed": []}),
        Some((previous_run, before, before_hash)) => {
            let old: BTreeSet<&str> = before.iter().map(String::as_str).collect();
            let new: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
            json!({
                "first_run": false,
                "previous_run": previous_run,
                "changed": before_hash != hash,
                "added": new.difference(&old).collect::<Vec<_>>(),
                "removed": old.difference(&new).collect::<Vec<_>>(),
            })
        }
    };
    conn.execute(
        "INSERT INTO collection_runs(run_id, owner, workspace, collection, revision, generation,
            boot, watermark, result_ids, result_hash, new_count, local_only, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, ?12)",
        params![
            run.id,
            run.owner.id,
            run.owner.workspace,
            run.collection,
            run.revision,
            i64::try_from(run.generation).unwrap_or(i64::MAX),
            boot,
            run.watermark,
            serde_json::to_string(ids).unwrap_or_else(|_| "[]".into()),
            hash,
            new_count,
            recorded_at
        ],
    )?;
    conn.execute(
        "DELETE FROM collection_runs WHERE owner = ?1 AND workspace = ?2 AND run_id NOT IN (
            SELECT run_id FROM collection_runs WHERE owner = ?1 AND workspace = ?2
            ORDER BY recorded_at DESC, rowid DESC LIMIT ?3)",
        params![run.owner.id, run.owner.workspace, RUNS_PER_OWNER],
    )?;
    Ok(change)
}

pub(super) fn watermark(
    conn: &Connection,
    owner: &Owner,
    collection: &str,
    ack: &Acknowledgement,
    generation: u64,
    boot: &str,
) -> Result<Option<f64>, CoreError> {
    ensure_schema(conn)?;
    let row: Option<(i64, String, f64)> = conn
        .query_row(
            "SELECT generation, boot, watermark FROM collection_runs
             WHERE run_id = ?1 AND owner = ?2 AND workspace = ?3 AND collection = ?4
               AND revision = ?5",
            params![
                ack.run_id,
                owner.id,
                owner.workspace,
                collection,
                ack.revision
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(row.and_then(|(stored_generation, stored_boot, watermark)| {
        let same_epoch = stored_boot != boot
            || u64::try_from(stored_generation).is_ok_and(|value| value == generation);
        same_epoch.then_some(watermark)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, generation: u64) -> CompletedRun {
        CompletedRun {
            id: id.into(),
            owner: Owner {
                id: "alice".into(),
                workspace: "personal".into(),
            },
            collection: "c1".into(),
            revision: 1,
            generation,
            watermark: 10.0,
        }
    }

    fn ack(id: &str) -> Acknowledgement {
        Acknowledgement {
            run_id: id.into(),
            revision: 1,
        }
    }

    #[test]
    fn runs_survive_a_restart_but_not_a_restore_in_the_same_process() {
        let conn = Connection::open_in_memory().expect("db");
        let ids = vec!["b".to_string(), "a".to_string()];
        let first = record(&conn, &run("r1", 3), "boot-1", &ids, 2, 1.0).expect("record");
        assert_eq!(first["first_run"], true);
        let owner = run("r1", 3).owner;
        assert_eq!(
            watermark(&conn, &owner, "c1", &ack("r1"), 3, "boot-1").expect("same"),
            Some(10.0)
        );
        assert_eq!(
            watermark(&conn, &owner, "c1", &ack("r1"), 4, "boot-1").expect("restored"),
            None
        );
        assert_eq!(
            watermark(&conn, &owner, "c1", &ack("r1"), 0, "boot-2").expect("restarted"),
            Some(10.0)
        );
        let reordered = vec!["a".to_string(), "b".to_string()];
        let second = record(&conn, &run("r2", 3), "boot-1", &reordered, 0, 2.0).expect("record");
        assert_eq!(second["changed"], false);
        let grown = vec!["a".to_string(), "c".to_string()];
        let third = record(&conn, &run("r3", 3), "boot-1", &grown, 1, 3.0).expect("record");
        assert_eq!(third["changed"], true);
        assert_eq!(third["added"], json!(["c"]));
        assert_eq!(third["removed"], json!(["b"]));
        for index in 0..RUNS_PER_OWNER + 5 {
            record(
                &conn,
                &run(&format!("bulk{index}"), 3),
                "boot-1",
                &grown,
                0,
                10.0 + index as f64,
            )
            .expect("bulk");
        }
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM collection_runs", [], |row| row.get(0))
            .expect("count");
        assert_eq!(kept, RUNS_PER_OWNER);
    }
}
