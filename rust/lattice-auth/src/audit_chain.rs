use lattice_base::runtime::sha256_text;
use rusqlite::{params, Connection, OptionalExtension};

/// `prev_hash` of the first event in a chain.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const CHAIN_SQL: &str = "
CREATE TABLE IF NOT EXISTS audit_chain_head (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    events INTEGER NOT NULL,
    event_hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS audit_chain_base (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    events INTEGER NOT NULL,
    event_hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS audit_forward (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sent_until INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS audit_events_no_update BEFORE UPDATE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
CREATE TRIGGER IF NOT EXISTS audit_events_no_delete BEFORE DELETE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
CREATE TRIGGER IF NOT EXISTS audit_events_no_replace BEFORE INSERT ON audit_events
WHEN EXISTS (SELECT 1 FROM audit_events WHERE event_id = NEW.event_id OR rowid = NEW.rowid)
BEGIN SELECT RAISE(ABORT, 'audit_events is append-only'); END;
";

const COLUMNS: &str =
    "event_id, workspace_id, actor_id, action, target, outcome, detail_json, created_at";

/// The stored columns of one audit event, in hashing order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRow {
    pub event_id: String,
    pub workspace_id: String,
    pub actor_id: String,
    pub action: String,
    pub target: String,
    pub outcome: String,
    pub detail_json: String,
    pub created_at: String,
}

impl AuditRow {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            event_id: row.get(0)?,
            workspace_id: row.get(1)?,
            actor_id: row.get(2)?,
            action: row.get(3)?,
            target: row.get(4)?,
            outcome: row.get(5)?,
            detail_json: row.get(6)?,
            created_at: row.get(7)?,
        })
    }

    fn canonical(&self) -> String {
        serde_json::Value::from(vec![
            self.event_id.as_str(),
            self.workspace_id.as_str(),
            self.actor_id.as_str(),
            self.action.as_str(),
            self.target.as_str(),
            self.outcome.as_str(),
            self.detail_json.as_str(),
            self.created_at.as_str(),
        ])
        .to_string()
    }

    /// `SHA256(prev_hash || canonical_event)` as lowercase hex.
    pub fn chain_hash(&self, prev_hash: &str) -> String {
        sha256_text(&format!("{prev_hash}{}", self.canonical()))
    }
}

/// The first event at which a chain stops matching its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditChainBreak {
    pub position: u64,
    pub event_id: String,
    pub reason: &'static str,
}

/// Result of recomputing a whole audit chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditChainReport {
    pub events: u64,
    pub head: String,
    pub broken_at: Option<AuditChainBreak>,
}

impl AuditChainReport {
    pub fn is_intact(&self) -> bool {
        self.broken_at.is_none()
    }
}

fn head(conn: &Connection) -> rusqlite::Result<Option<(i64, String)>> {
    conn.query_row(
        "SELECT events, event_hash FROM audit_chain_head WHERE id = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
}

fn store_head(conn: &Connection, events: i64, hash: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit_chain_head(id, events, event_hash) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET events = excluded.events, event_hash = excluded.event_hash",
        params![events, hash],
    )?;
    Ok(())
}

/// The number of events removed from the start of the chain and the hash of the last of them.
pub(crate) fn base(conn: &Connection) -> rusqlite::Result<(i64, String)> {
    let stored = conn
        .query_row(
            "SELECT events, event_hash FROM audit_chain_base WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(stored.unwrap_or_else(|| (0, GENESIS_HASH.to_string())))
}

pub(crate) fn store_base(conn: &Connection, events: i64, hash: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit_chain_base(id, events, event_hash) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET events = excluded.events, event_hash = excluded.event_hash",
        params![events, hash],
    )?;
    Ok(())
}

/// Adds the chain columns and append-only triggers, sealing any existing events as they stand.
///
/// Runs inside the caller's transaction and is safe to repeat.
pub fn ensure_audit_chain(conn: &Connection) -> rusqlite::Result<()> {
    let columns: Vec<String> = {
        let mut statement = conn.prepare("PRAGMA table_info(audit_events)")?;
        let rows = statement.query_map([], |row| row.get(1))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let chained = columns.iter().any(|column| column == "event_hash");
    if !chained {
        conn.execute_batch(
            "ALTER TABLE audit_events ADD COLUMN prev_hash TEXT NOT NULL DEFAULT '';
             ALTER TABLE audit_events ADD COLUMN event_hash TEXT NOT NULL DEFAULT '';",
        )?;
        let rows: Vec<(i64, AuditRow)> = {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS}, rowid FROM audit_events ORDER BY rowid"
            ))?;
            let rows = statement.query_map([], |row| Ok((row.get(8)?, AuditRow::read(row)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut previous = GENESIS_HASH.to_string();
        let mut events = 0;
        for (rowid, row) in rows {
            let hash = row.chain_hash(&previous);
            conn.execute(
                "UPDATE audit_events SET prev_hash = ?1, event_hash = ?2 WHERE rowid = ?3",
                params![previous, hash, rowid],
            )?;
            previous = hash;
            events += 1;
        }
        conn.execute_batch(CHAIN_SQL)?;
        return store_head(conn, events, &previous);
    }
    conn.execute_batch(CHAIN_SQL)
}

/// Appends one event to the chain. The caller must hold a write transaction.
pub fn append_row(conn: &Connection, row: &AuditRow) -> rusqlite::Result<String> {
    let (events, previous) = head(conn)?.unwrap_or_else(|| (0, GENESIS_HASH.to_string()));
    let hash = row.chain_hash(&previous);
    conn.execute(
        &format!(
            "INSERT INTO audit_events ({COLUMNS}, prev_hash, event_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
        ),
        params![
            row.event_id,
            row.workspace_id,
            row.actor_id,
            row.action,
            row.target,
            row.outcome,
            row.detail_json,
            row.created_at,
            previous,
            hash,
        ],
    )?;
    store_head(conn, events + 1, &hash)?;
    Ok(hash)
}

fn names_start(row: &AuditRow, start: &str) -> bool {
    row.action == crate::audit_keep::PRUNED
        && serde_json::from_str::<serde_json::Value>(&row.detail_json)
            .is_ok_and(|detail| detail["removed_through"] == start)
}

/// Recomputes every hash and compares the result with the stored chain head.
///
/// This detects edits, deletions, insertions and truncation. It cannot detect an attacker who
/// rewrites the entire file, including the head; compare `head` with an external copy for that.
pub fn verify_chain(conn: &Connection) -> rusqlite::Result<AuditChainReport> {
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS}, prev_hash, event_hash FROM audit_events ORDER BY rowid"
    ))?;
    let mut rows = statement.query([])?;
    let (removed, mut previous) = base(conn)?;
    let removed = u64::try_from(removed).unwrap_or(0);
    let start = previous.clone();
    let mut named = removed == 0;
    let mut events = 0u64;
    let mut broken_at = None;
    while let Some(raw) = rows.next()? {
        events += 1;
        let row = AuditRow::read(raw)?;
        let prev_hash: String = raw.get(8)?;
        let event_hash: String = raw.get(9)?;
        let reason = if prev_hash != previous {
            Some("the event does not follow its predecessor")
        } else if row.chain_hash(&prev_hash) != event_hash {
            Some("the event does not match its hash")
        } else {
            None
        };
        if let Some(reason) = reason {
            broken_at.get_or_insert(AuditChainBreak {
                position: events,
                event_id: row.event_id.clone(),
                reason,
            });
        }
        named = named || names_start(&row, &start);
        previous = event_hash;
    }
    if !named {
        broken_at.get_or_insert(AuditChainBreak {
            position: 0,
            event_id: String::new(),
            reason: "no event says why the start of the chain is missing",
        });
    }
    let stored = head(conn)?;
    let matches_head = stored.as_ref().is_some_and(|(count, hash)| {
        u64::try_from(*count).ok() == Some(removed + events) && *hash == previous
    });
    if !matches_head {
        broken_at.get_or_insert(AuditChainBreak {
            position: events,
            event_id: String::new(),
            reason: "the chain does not end at the stored head",
        });
    }
    Ok(AuditChainReport {
        events,
        head: previous,
        broken_at,
    })
}
