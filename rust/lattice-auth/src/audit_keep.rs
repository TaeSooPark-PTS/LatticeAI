//! How long audit events are kept, and which of them were handed to a collector.
//!
//! Both leave the hash chain verifiable: the chain then starts at the last event that was
//! removed, and an event inside the chain names that point.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Map, Value};

use crate::audit_chain::{append_row, base};
use crate::audit_sqlite::{audit_row, flush, sqlite_path, store_for};

pub(crate) const PRUNED: &str = "audit_pruned";

/// Events taken from the chain for a collector, with the place to continue from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outbox {
    /// Each event with its hashes, so that a collector can check that none is missing.
    pub events: Vec<Value>,
    pub until: i64,
}

fn cursor(conn: &Connection) -> rusqlite::Result<i64> {
    let stored = conn
        .query_row(
            "SELECT sent_until FROM audit_forward WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.unwrap_or(0))
}

/// The oldest events that were not marked as sent yet.
pub fn unsent(data_dir: &Path, limit: usize) -> Result<Outbox, String> {
    flush(data_dir)?;
    store_for(data_dir)?.with_conn(|conn| {
        let mut statement = conn.prepare(
            "SELECT rowid, detail_json, prev_hash, event_hash FROM audit_events
             WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
        )?;
        let from = cursor(conn)?;
        let mut rows = statement.query(params![from, limit.clamp(1, 10_000) as i64])?;
        let mut outbox = Outbox {
            events: Vec::new(),
            until: from,
        };
        while let Some(row) = rows.next()? {
            outbox.until = row.get(0)?;
            let detail: String = row.get(1)?;
            let event: Value = serde_json::from_str(&detail).unwrap_or(Value::String(detail));
            outbox.events.push(json!({
                "event": event,
                "prev_hash": row.get::<_, String>(2)?,
                "event_hash": row.get::<_, String>(3)?,
            }));
        }
        Ok(outbox)
    })
}

/// Marks every event up to `until` as sent. The mark never moves back.
pub fn mark_sent(data_dir: &Path, until: i64) -> Result<(), String> {
    store_for(data_dir)?.with_conn(|conn| {
        conn.execute(
            "INSERT INTO audit_forward(id, sent_until) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET sent_until = max(sent_until, excluded.sent_until)",
            [until],
        )
        .map(|_| ())
    })
}

/// Removes the events before `cutoff_iso` from the start of the chain and says how many.
///
/// With `sent_only`, an event that no collector took yet stays. The removal is itself an event.
pub fn prune_chain(data_dir: &Path, cutoff_iso: &str, sent_only: bool) -> Result<u64, String> {
    if !sqlite_path(data_dir).exists() {
        return Ok(0);
    }
    flush(data_dir)?;
    store_for(data_dir)?.with_conn(|conn| {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let removed = remove_before(&tx, cutoff_iso, sent_only)?;
        tx.commit()?;
        Ok(removed)
    })
}

fn remove_before(tx: &Connection, cutoff_iso: &str, sent_only: bool) -> rusqlite::Result<u64> {
    let first_kept: Option<i64> = tx.query_row(
        "SELECT min(rowid) FROM audit_events WHERE created_at >= ?1",
        [cutoff_iso],
        |row| row.get(0),
    )?;
    let mut end = first_kept.unwrap_or(i64::MAX);
    if sent_only {
        end = end.min(cursor(tx)?.saturating_add(1));
    }
    let last: Option<(i64, String)> = tx
        .query_row(
            "SELECT rowid, event_hash FROM audit_events WHERE rowid < ?1
             ORDER BY rowid DESC LIMIT 1",
            [end],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((last, hash)) = last else {
        return Ok(0);
    };
    let held = base(tx)?;
    let mut fields = Map::new();
    fields.insert("removed_through".into(), json!(hash));
    fields.insert("older_than".into(), json!(cutoff_iso));
    let (_, event) =
        crate::audit::seal_event(PRUNED, fields).map_err(rusqlite::Error::InvalidParameterName)?;
    // WHY: the new event goes in first, so that a row number is never used twice.
    let row = audit_row(&event).map_err(rusqlite::Error::InvalidParameterName)?;
    append_row(tx, &row)?;
    tx.execute_batch("DROP TRIGGER audit_events_no_delete")?;
    let removed = tx.execute("DELETE FROM audit_events WHERE rowid <= ?1", [last])? as i64;
    crate::audit_chain::store_base(tx, held.0 + removed, &hash)?;
    crate::audit_chain::ensure_audit_chain(tx)?;
    Ok(removed.unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_sqlite::{query_recent_events, record_event, verify_audit_chain};

    fn put(dir: &Path, id: &str, day: u32) {
        let event = json!({
            "event_id": id,
            "event_type": "login",
            "timestamp": format!("2026-12-{day:02}T00:00:00+00:00"),
        });
        record_event(dir, event.as_object().unwrap()).unwrap();
    }

    fn filled() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for day in 1..=6 {
            put(dir.path(), &format!("e{day}"), day);
        }
        dir
    }

    const CUTOFF: &str = "2026-12-04T00:00:00+00:00";

    #[test]
    fn a_shortened_chain_still_verifies_and_shows_what_was_done() {
        let dir = filled();
        assert_eq!(prune_chain(dir.path(), CUTOFF, false).unwrap(), 3);
        let left = query_recent_events(dir.path(), 20, None).unwrap();
        assert_eq!(left.len(), 4);
        assert!(left.iter().any(|event| event["event_type"] == PRUNED));
        let report = verify_audit_chain(dir.path()).unwrap();
        assert!(report.is_intact(), "{report:?}");
        put(dir.path(), "e7", 7);
        assert_eq!(prune_chain(dir.path(), CUTOFF, false).unwrap(), 0);
        let late = "2027-06-01T00:00:00+00:00";
        assert_eq!(prune_chain(dir.path(), late, false).unwrap(), 5);
        assert!(verify_audit_chain(dir.path()).unwrap().is_intact());
    }

    #[test]
    fn events_cut_off_by_hand_break_the_chain() {
        let dir = filled();
        prune_chain(dir.path(), CUTOFF, false).unwrap();
        let conn = Connection::open(sqlite_path(dir.path())).unwrap();
        assert!(conn.execute("DELETE FROM audit_events", []).is_err());
        let next: String = conn
            .query_row(
                "SELECT event_hash FROM audit_events ORDER BY rowid LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        conn.execute_batch("DROP TRIGGER audit_events_no_delete")
            .unwrap();
        conn.execute(
            "DELETE FROM audit_events WHERE event_hash = ?1",
            [next.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE audit_chain_base SET events = events + 1, event_hash = ?1",
            [next],
        )
        .unwrap();
        drop(conn);
        assert!(!verify_audit_chain(dir.path()).unwrap().is_intact());
    }

    #[test]
    fn an_event_waits_for_its_collector() {
        let dir = filled();
        assert_eq!(prune_chain(dir.path(), CUTOFF, true).unwrap(), 0);
        let first = unsent(dir.path(), 2).unwrap();
        assert_eq!(first.events[0]["event"]["event_id"], "e1");
        assert_eq!(first.events[1]["prev_hash"], first.events[0]["event_hash"]);
        mark_sent(dir.path(), first.until).unwrap();
        mark_sent(dir.path(), 0).unwrap();
        assert_eq!(
            unsent(dir.path(), 9).unwrap().events[0]["event"]["event_id"],
            "e3"
        );
        assert_eq!(prune_chain(dir.path(), CUTOFF, true).unwrap(), 2);
        assert_eq!(
            unsent(dir.path(), 9).unwrap().events[0]["event"]["event_id"],
            "e3"
        );
        assert!(verify_audit_chain(dir.path()).unwrap().is_intact());
    }
}
