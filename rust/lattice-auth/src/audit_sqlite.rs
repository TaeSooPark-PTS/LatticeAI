use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use lattice_base::runtime::lock;
use lattice_base::store::schema_v15::apply_v15_migrations;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde_json::{Map, Value};

use crate::audit_chain::{
    append_row, ensure_audit_chain, verify_chain, AuditChainReport, AuditRow,
};

pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const CLOSING_PAUSE: Duration = Duration::from_millis(5);
const CLOSING_TRIES: usize = 2_000;

pub fn sqlite_path(data_dir: &Path) -> PathBuf {
    data_dir.join("audit_events.sqlite")
}

#[derive(Debug)]
pub struct AuditStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

fn text<'a>(event: &'a Map<String, Value>, keys: &[&str], default: &'a str) -> &'a str {
    keys.iter()
        .find_map(|key| event.get(*key).and_then(Value::as_str))
        .unwrap_or(default)
}

pub(crate) fn audit_row(event: &Map<String, Value>) -> Result<AuditRow, String> {
    let event_id = text(event, &["event_id"], "");
    if event_id.is_empty() {
        return Err("an audit event without an event_id cannot be stored".into());
    }
    let detail_json = serde_json::to_string(&Value::Object(event.clone()))
        .map_err(|e| format!("serialize audit event: {e}"))?;
    Ok(AuditRow {
        event_id: event_id.to_string(),
        workspace_id: text(event, &["workspace_id"], "personal").to_string(),
        actor_id: text(event, &["user_email", "actor"], "system").to_string(),
        action: text(event, &["event_type"], "event").to_string(),
        target: text(event, &["target_email", "scope", "conversation_id"], "").to_string(),
        outcome: text(event, &["outcome", "sensitivity"], "ok").to_string(),
        detail_json,
        created_at: text(event, &["timestamp"], "").to_string(),
    })
}

impl AuditStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("create audit directory {}: {e}", data_dir.display()))?;
        let path = sqlite_path(data_dir);
        let mut conn = lattice_base::store::sealed::connect_to_write(&path)
            .map_err(|e| format!("open audit store: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("restrict audit store: {e}"))?;
        }
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|e| format!("set audit busy_timeout: {e}"))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("enable audit WAL: {e}"))?;
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(|e| format!("enable audit durability: {e}"))?;
        for barrier in ["fullfsync", "checkpoint_fullfsync"] {
            conn.pragma_update(None, barrier, true)
                .map_err(|e| format!("enable audit {barrier}: {e}"))?;
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("begin audit migration: {e}"))?;
        apply_v15_migrations(&tx).map_err(|e| format!("migrate audit store: {e}"))?;
        ensure_audit_chain(&tx).map_err(|e| format!("migrate audit chain: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit audit migration: {e}"))?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn with_conn<T>(
        &self,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "the audit store lock was poisoned".to_string())?;
        work(&conn).map_err(|e| format!("audit store: {e}"))
    }

    pub fn record(&self, event: &Map<String, Value>) -> Result<(), String> {
        let row = audit_row(event)?;
        self.with_conn(|conn| {
            let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
            append_row(&tx, &row)?;
            tx.commit()
        })
    }

    /// Appends several events in one durable commit, with one outcome per event.
    ///
    /// A refused event does not stop the others; a failed commit fails them all.
    pub fn record_batch(&self, events: &[Map<String, Value>]) -> Vec<Result<(), String>> {
        if events.is_empty() {
            return Vec::new();
        }
        let rows: Vec<_> = events.iter().map(audit_row).collect();
        let outcomes = self.with_conn(|conn| {
            let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
            let outcomes = rows
                .iter()
                .map(|row| {
                    let row = row.as_ref().map_err(Clone::clone)?;
                    append_row(&tx, row)
                        .map(|_| ())
                        .map_err(|e| format!("audit store: {e}"))
                })
                .collect();
            tx.commit()?;
            Ok(outcomes)
        });
        outcomes.unwrap_or_else(|error| events.iter().map(|_| Err(error.clone())).collect())
    }

    /// Recomputes the hash chain over every stored event.
    pub fn verify_audit_chain(&self) -> Result<AuditChainReport, String> {
        self.with_conn(verify_chain)
    }

    /// The step records of one run in the order they were stored, with their place in the chain.
    pub fn proofs_of(&self, run_id: &str) -> Result<Vec<Value>, String> {
        use crate::step_proof::{ENDED, STARTED};
        let rows = self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT event_id, created_at, prev_hash, event_hash, detail_json
                 FROM audit_events WHERE action IN (?1, ?2)
                 AND json_extract(detail_json, '$.proof.run_id') = ?3 ORDER BY rowid",
            )?;
            let mapped = stmt.query_map(params![STARTED, ENDED, run_id], |row| {
                Ok((
                    serde_json::json!({
                        "event_id": row.get::<_, String>(0)?,
                        "recorded_at": row.get::<_, String>(1)?,
                        "prev_hash": row.get::<_, String>(2)?,
                        "event_hash": row.get::<_, String>(3)?,
                    }),
                    row.get::<_, String>(4)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        rows.into_iter()
            .map(|(mut record, detail)| {
                let mut detail: Value =
                    serde_json::from_str(&detail).map_err(|error| error.to_string())?;
                record["proof"] = detail["proof"].take();
                Ok(record)
            })
            .collect()
    }

    pub fn recent(&self, limit: usize, workspace: Option<&str>) -> Result<Vec<Value>, String> {
        let workspace = workspace.map(str::trim).filter(|scope| !scope.is_empty());
        let rows = self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT detail_json FROM audit_events
                 WHERE (?2 IS NULL OR workspace_id = ?2)
                 ORDER BY created_at DESC, rowid DESC LIMIT ?1",
            )?;
            let mapped = stmt.query_map(params![limit.max(1) as i64, workspace], |row| {
                row.get::<_, String>(0)
            })?;
            mapped.collect::<rusqlite::Result<Vec<String>>>()
        })?;
        let mut out: Vec<Value> = rows
            .iter()
            .filter_map(|item| serde_json::from_str::<Value>(item).ok())
            .collect();
        out.reverse();
        Ok(out)
    }
}

fn pool() -> &'static Mutex<HashMap<PathBuf, Arc<AuditStore>>> {
    static POOL: OnceLock<Mutex<HashMap<PathBuf, Arc<AuditStore>>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn store_for(data_dir: &Path) -> Result<Arc<AuditStore>, String> {
    let key = sqlite_path(data_dir);
    let mut stores = pool()
        .lock()
        .map_err(|_| "the audit store pool lock was poisoned".to_string())?;
    if let Some(store) = stores.get(&key).filter(|store| store.path().exists()) {
        return Ok(Arc::clone(store));
    }
    let store = Arc::new(AuditStore::open(data_dir)?);
    stores.insert(key, Arc::clone(&store));
    Ok(store)
}

/// Runs `work` while nothing here has the audit store of `data_dir` open, so that its file can be
/// replaced. Events that come up meanwhile wait, so `work` must not record any.
pub fn while_closed<T>(data_dir: &Path, work: impl FnOnce() -> T) -> T {
    let key = sqlite_path(data_dir);
    let mut stores = lock(pool());
    if let Some(store) = stores.remove(&key).map(|store| Arc::downgrade(&store)) {
        // WHY: an event that is being written holds the store, and may just now open its queue.
        for _ in 0..CLOSING_TRIES {
            crate::audit_sink::forget_sink(&key);
            if store.strong_count() == 0 {
                break;
            }
            std::thread::sleep(CLOSING_PAUSE);
        }
    }
    work()
}

pub fn record_event(data_dir: &Path, event: &Map<String, Value>) -> Result<(), String> {
    store_for(data_dir)?.record(event)
}

pub fn query_recent_events(
    data_dir: &Path,
    limit: usize,
    workspace: Option<&str>,
) -> Result<Vec<Value>, String> {
    if !sqlite_path(data_dir).exists() {
        return Ok(Vec::new());
    }
    flush(data_dir)?;
    store_for(data_dir)?.recent(limit, workspace)
}

/// The step records of one run, see [`crate::step_proof`].
pub fn proofs_of(data_dir: &Path, run_id: &str) -> Result<Vec<Value>, String> {
    if !sqlite_path(data_dir).exists() {
        return Ok(Vec::new());
    }
    flush(data_dir)?;
    store_for(data_dir)?.proofs_of(run_id)
}

/// Recomputes the audit hash chain stored under `data_dir`.
pub fn verify_audit_chain(data_dir: &Path) -> Result<AuditChainReport, String> {
    flush(data_dir)?;
    store_for(data_dir)?.verify_audit_chain()
}

pub(crate) fn flush(data_dir: &Path) -> Result<(), String> {
    let sink = crate::audit_sink::sink_for(data_dir).map_err(|error| error.to_string())?;
    sink.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(id: &str, ts: &str, workspace: Option<&str>) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("event_id".into(), json!(id));
        map.insert("event_type".into(), json!("login"));
        map.insert("timestamp".into(), json!(ts));
        if let Some(ws) = workspace {
            map.insert("workspace_id".into(), json!(ws));
        }
        map
    }

    #[test]
    fn the_file_can_be_replaced_while_the_store_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        record_event(root, &event("one", "2026-01-01", None)).unwrap();
        flush(root).unwrap();
        let late = std::thread::spawn({
            let root = root.to_path_buf();
            let event = event("two", "2026-01-02", None);
            move || {
                std::thread::sleep(Duration::from_millis(20));
                record_event(&root, &event).unwrap();
            }
        });
        while_closed(root, || {
            let conn = Connection::open(sqlite_path(root)).unwrap();
            conn.query_row("PRAGMA locking_mode=EXCLUSIVE", [], |_| Ok(()))
                .unwrap();
            conn.execute_batch("BEGIN EXCLUSIVE; COMMIT;").unwrap();
            std::thread::sleep(Duration::from_millis(60));
        });
        late.join().unwrap();
        assert_eq!(query_recent_events(root, 10, None).unwrap().len(), 2);
    }

    #[test]
    fn the_newest_events_are_returned_in_chronological_order() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..10 {
            record_event(
                dir.path(),
                &event(
                    &format!("e{index}"),
                    &format!("2026-12-01T00:00:{index:02}+00:00"),
                    None,
                ),
            )
            .unwrap();
        }
        let recent = query_recent_events(dir.path(), 3, None).unwrap();
        let ids: Vec<&str> = recent
            .iter()
            .map(|item| item["event_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["e7", "e8", "e9"]);
    }

    #[test]
    fn the_workspace_filter_runs_before_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        record_event(
            dir.path(),
            &event("a", "2026-12-01T00:00:01+00:00", Some("team")),
        )
        .unwrap();
        for index in 0..5 {
            record_event(
                dir.path(),
                &event(
                    &format!("p{index}"),
                    &format!("2026-12-01T00:01:{index:02}+00:00"),
                    None,
                ),
            )
            .unwrap();
        }
        let team = query_recent_events(dir.path(), 2, Some("team")).unwrap();
        assert_eq!(team.len(), 1);
        assert_eq!(team[0]["event_id"], "a");
        let personal = query_recent_events(dir.path(), 10, Some("personal")).unwrap();
        assert_eq!(personal.len(), 5);
        assert_eq!(
            query_recent_events(dir.path(), 10, Some(" "))
                .unwrap()
                .len(),
            6
        );
    }

    #[test]
    fn a_missing_store_is_empty_and_a_nameless_event_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(query_recent_events(dir.path(), 5, None).unwrap().is_empty());
        assert!(record_event(dir.path(), &Map::new()).is_err());
    }

    #[test]
    fn the_connection_is_pooled_and_follows_platform_file_lifetimes() {
        let dir = tempfile::tempdir().unwrap();
        let first = store_for(dir.path()).unwrap();
        let second = store_for(dir.path()).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        let timeout: i64 = first
            .with_conn(|conn| conn.query_row("PRAGMA busy_timeout", [], |row| row.get(0)))
            .unwrap();
        assert_eq!(timeout, BUSY_TIMEOUT.as_millis() as i64);
        #[cfg(unix)]
        {
            std::fs::remove_file(sqlite_path(dir.path())).unwrap();
            let third = store_for(dir.path()).unwrap();
            assert!(!Arc::ptr_eq(&first, &third));
        }
        #[cfg(windows)]
        {
            assert!(std::fs::remove_file(sqlite_path(dir.path())).is_err());
            assert!(Arc::ptr_eq(&first, &store_for(dir.path()).unwrap()));
        }
    }

    #[test]
    fn an_unwritable_directory_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        assert!(record_event(&blocker, &event("x", "t", None)).is_err());
    }

    #[test]
    fn concurrent_writers_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let handles: Vec<_> = (0..8)
            .map(|thread| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for index in 0..25 {
                        record_event(
                            &path,
                            &event(
                                &format!("t{thread}-{index}"),
                                "2026-12-01T00:00:00+00:00",
                                None,
                            ),
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(query_recent_events(&path, 1000, None).unwrap().len(), 200);
    }
}
