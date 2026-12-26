//! Recorded decisions. A row is written once: SQLite itself refuses to change or delete it.
//!
//! The store does not read what a decision says. It pins the evidence as it was at that moment
//! and keeps later results as rows of their own.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::graph_write::seal::object_sql;
use crate::graph_write::GraphWriter;
use crate::learning_loop::node_effective_workspace;
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};

mod evidence;
pub(crate) use evidence::content_of;
pub use evidence::{evidence_states, EvidenceAsk, EvidencePin, EvidenceState};

pub const DECISIONS_TABLE: &str = "decision_records";
pub const OUTCOMES_TABLE: &str = "decision_outcomes";
const NODE_KEY: &str = "decision_id";

const TABLES_SQL: &str = "CREATE TABLE IF NOT EXISTS decision_records (
    decision_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    shared INTEGER NOT NULL DEFAULT 0 CHECK (shared IN (0, 1)),
    review_on TEXT NOT NULL,
    body_json TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    replaces TEXT REFERENCES decision_records(decision_id),
    node_id TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_decision_records_ws ON decision_records(workspace_id, owner);
CREATE UNIQUE INDEX IF NOT EXISTS idx_decision_records_replaces
    ON decision_records(replaces) WHERE replaces IS NOT NULL;
CREATE TABLE IF NOT EXISTS decision_outcomes (
    decision_id TEXT NOT NULL REFERENCES decision_records(decision_id),
    sequence INTEGER NOT NULL,
    report_json TEXT NOT NULL,
    comparison_json TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
    created_at TEXT NOT NULL,
    PRIMARY KEY (decision_id, sequence)
);";

const GUARDS: [(&str, &str); 4] = [
    (
        "decision_records_no_update",
        "CREATE TRIGGER decision_records_no_update BEFORE UPDATE ON decision_records BEGIN \
         SELECT RAISE(ABORT, 'a recorded decision cannot be changed'); END",
    ),
    (
        "decision_records_no_delete",
        "CREATE TRIGGER decision_records_no_delete BEFORE DELETE ON decision_records BEGIN \
         SELECT RAISE(ABORT, 'a recorded decision cannot be deleted'); END",
    ),
    (
        "decision_outcomes_no_update",
        "CREATE TRIGGER decision_outcomes_no_update BEFORE UPDATE ON decision_outcomes BEGIN \
         SELECT RAISE(ABORT, 'a recorded result cannot be changed'); END",
    ),
    (
        "decision_outcomes_no_delete",
        "CREATE TRIGGER decision_outcomes_no_delete BEFORE DELETE ON decision_outcomes BEGIN \
         SELECT RAISE(ABORT, 'a recorded result cannot be deleted'); END",
    ),
];

/// Reports whether a trigger is exactly one that keeps decisions unchangeable.
pub fn is_decision_guard(name: &str, sql: &str) -> bool {
    GUARDS.contains(&(name, sql))
}

pub fn ensure_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(TABLES_SQL)?;
    for (name, sql) in GUARDS {
        if object_sql(conn, "trigger", name)?.as_deref() != Some(sql) {
            conn.execute_batch(&format!("DROP TRIGGER IF EXISTS {name}; {sql};"))?;
        }
    }
    Ok(())
}

/// A refusal that names a message of the server's catalog, so it reaches people in their language.
fn refused(reason: &str) -> CoreError {
    CoreError::InvalidRequest(format!("decision.{reason}"))
}

/// Who asks, and in which workspace.
#[derive(Debug, Clone, Copy)]
pub struct Asker<'a> {
    pub workspace: &'a str,
    pub person: &'a str,
}

#[derive(Debug, Clone)]
pub struct NewDecision {
    pub title: String,
    /// The searchable text of the graph node. It must not hold the probability.
    pub summary: String,
    pub body: Value,
    pub review_on: String,
    /// Whether other members of the workspace may read it.
    pub shared: bool,
    pub evidence: Vec<EvidenceAsk>,
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutcome {
    pub sequence: i64,
    pub report: Value,
    pub comparison: Value,
    pub created_at: String,
    pub intact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub decision_id: String,
    pub workspace_id: String,
    pub owner: String,
    pub shared: bool,
    pub review_on: String,
    pub body: Value,
    pub evidence: Vec<EvidencePin>,
    pub replaces: Option<String>,
    pub replaced_by: Option<String>,
    pub node_id: String,
    pub created_at: String,
    /// Whether the stored rows still match the hashes that were taken when they were written.
    pub intact: bool,
    /// Every reported result, oldest first. The last one counts.
    pub outcomes: Vec<DecisionOutcome>,
}

fn encode<T: Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| CoreError::Runtime(error.to_string()))
}

fn decode<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, CoreError> {
    serde_json::from_str(text).map_err(|error| CoreError::Runtime(error.to_string()))
}

fn hash_of(parts: &[&str]) -> Result<String, CoreError> {
    Ok(sha256_text(&encode(&parts)?))
}

struct Row {
    decision_id: String,
    workspace_id: String,
    owner: String,
    shared: bool,
    review_on: String,
    body: String,
    evidence: String,
    replaces: Option<String>,
    node_id: String,
    content_hash: String,
    created_at: String,
}

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            decision_id: row.get(0)?,
            workspace_id: row.get(1)?,
            owner: row.get(2)?,
            shared: row.get(3)?,
            review_on: row.get(4)?,
            body: row.get(5)?,
            evidence: row.get(6)?,
            replaces: row.get(7)?,
            node_id: row.get(8)?,
            content_hash: row.get(9)?,
            created_at: row.get(10)?,
        })
    }

    fn hash(&self) -> Result<String, CoreError> {
        hash_of(&[
            &self.decision_id,
            &self.workspace_id,
            &self.owner,
            if self.shared { "1" } else { "0" },
            &self.review_on,
            &self.body,
            &self.evidence,
            self.replaces.as_deref().unwrap_or(""),
            &self.node_id,
            &self.created_at,
        ])
    }

    fn open(self, conn: &Connection, asker: Asker<'_>) -> Result<DecisionRecord, CoreError> {
        let outcomes = outcomes_of(conn, &self.decision_id)?;
        let replaced_by = conn
            .query_row(
                "SELECT decision_id FROM decision_records WHERE replaces = ?1",
                [&self.decision_id],
                |row| row.get(0),
            )
            .optional()?;
        let intact =
            self.hash()? == self.content_hash && outcomes.iter().all(|outcome| outcome.intact);
        let mut evidence = decode::<Vec<EvidencePin>>(&self.evidence)?;
        if self.owner != asker.person {
            evidence::redact(conn, asker, &mut evidence)?;
        }
        Ok(DecisionRecord {
            body: decode(&self.body)?,
            evidence,
            decision_id: self.decision_id,
            workspace_id: self.workspace_id,
            owner: self.owner,
            shared: self.shared,
            review_on: self.review_on,
            replaces: self.replaces,
            replaced_by,
            node_id: self.node_id,
            created_at: self.created_at,
            intact,
            outcomes,
        })
    }
}

const COLUMNS: &str = "decision_id, workspace_id, owner, shared, review_on, body_json, \
     evidence_json, replaces, node_id, content_hash, created_at";

fn outcomes_of(conn: &Connection, decision_id: &str) -> Result<Vec<DecisionOutcome>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT sequence, report_json, comparison_json, content_hash, created_at
         FROM decision_outcomes WHERE decision_id = ?1 ORDER BY sequence",
    )?;
    let rows = statement
        .query_map([decision_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(sequence, report, comparison, hash, created_at)| {
            let expected = outcome_hash(decision_id, sequence, &report, &comparison, &created_at)?;
            Ok(DecisionOutcome {
                sequence,
                report: decode(&report)?,
                comparison: decode(&comparison)?,
                created_at,
                intact: expected == hash,
            })
        })
        .collect()
}

fn outcome_hash(
    decision_id: &str,
    sequence: i64,
    report: &str,
    comparison: &str,
    created_at: &str,
) -> Result<String, CoreError> {
    let sequence = sequence.to_string();
    hash_of(&[decision_id, &sequence, report, comparison, created_at])
}

/// The decisions a person may read: their own, and those that members of the workspace share.
pub fn list_decisions(
    conn: &Connection,
    asker: Asker<'_>,
) -> Result<Vec<DecisionRecord>, CoreError> {
    if object_sql(conn, "table", DECISIONS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM decision_records
         WHERE workspace_id = ?1 AND (owner = ?2 OR shared = 1)
         ORDER BY created_at DESC, rowid DESC"
    ))?;
    let rows = statement
        .query_map(params![asker.workspace, asker.person], Row::read)?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().map(|row| row.open(conn, asker)).collect()
}

pub fn load_decision(
    conn: &Connection,
    asker: Asker<'_>,
    decision_id: &str,
) -> Result<Option<DecisionRecord>, CoreError> {
    if object_sql(conn, "table", DECISIONS_TABLE)?.is_none() {
        return Ok(None);
    }
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM decision_records
             WHERE decision_id = ?1 AND workspace_id = ?2 AND (owner = ?3 OR shared = 1)"
        ),
        params![decision_id, asker.workspace, asker.person],
        Row::read,
    )
    .optional()?
    .map(|row| row.open(conn, asker))
    .transpose()
}

fn own_decision(
    conn: &Connection,
    asker: Asker<'_>,
    decision_id: &str,
) -> Result<DecisionRecord, CoreError> {
    let found = load_decision(conn, asker, decision_id)?.ok_or_else(|| refused("not_found"))?;
    if found.owner != asker.person {
        return Err(refused("not_owner"));
    }
    Ok(found)
}

/// Refuses to delete the graph node of a decision that is on record.
pub(crate) fn refuse_if_recorded(conn: &Connection, node_id: &str) -> Result<(), CoreError> {
    if object_sql(conn, "table", DECISIONS_TABLE)?.is_none() {
        return Ok(());
    }
    let recorded: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM decision_records WHERE node_id = ?1)",
        [node_id],
        |row| row.get(0),
    )?;
    if recorded {
        return Err(CoreError::InvalidRequest(
            "a recorded decision cannot be deleted".into(),
        ));
    }
    Ok(())
}

impl GraphWriter {
    /// Records a decision with its evidence as it is now, and adds it to the graph.
    ///
    /// The record, the pinned evidence and the graph node are written in one transaction.
    pub fn record_decision(
        &self,
        asker: Asker<'_>,
        new: &NewDecision,
    ) -> Result<DecisionRecord, CoreError> {
        let now = self.clock().now_iso();
        self.write_txn(|txn| {
            ensure_schema(txn)?;
            let replaced = match new.replaces.as_deref() {
                Some(id) => {
                    let old = own_decision(txn, asker, id)?;
                    if old.replaced_by.is_some() {
                        return Err(refused("already_replaced"));
                    }
                    Some(old)
                }
                None => None,
            };
            let pins = evidence::pin(txn, asker, &new.evidence, &now)?;
            let body = encode(&new.body)?;
            let count: i64 = txn.query_row("SELECT COUNT(*) FROM decision_records", [], |row| {
                row.get(0)
            })?;
            let seed = hash_of(&[
                asker.workspace,
                asker.person,
                &body,
                &now,
                &count.to_string(),
            ])?;
            let key = seed.get(..24).unwrap_or(&seed);
            let row = Row {
                decision_id: format!("dec:{key}"),
                workspace_id: asker.workspace.into(),
                owner: asker.person.into(),
                shared: new.shared,
                review_on: new.review_on.clone(),
                body,
                evidence: encode(&pins)?,
                replaces: new.replaces.clone(),
                node_id: format!("decision:ledger:{key}"),
                content_hash: String::new(),
                created_at: now.clone(),
            };
            let hash = row.hash()?;
            txn.execute(
                "INSERT INTO decision_records(decision_id, workspace_id, owner, shared, review_on,
                    body_json, evidence_json, replaces, node_id, content_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    row.decision_id,
                    row.workspace_id,
                    row.owner,
                    row.shared,
                    row.review_on,
                    row.body,
                    row.evidence,
                    row.replaces,
                    row.node_id,
                    hash,
                    row.created_at,
                ],
            )?;
            self.project_decision(txn, &row, &new.title, &new.summary, &pins)?;
            crate::temporal::stamp_temporal_fact(
                txn,
                &row.node_id,
                &new.title,
                &now,
                None,
                &now,
                replaced.as_ref().map(|old| old.node_id.as_str()),
            )?;
            load_decision(txn, asker, &row.decision_id)?
                .ok_or_else(|| CoreError::Runtime("the decision is missing after insert".into()))
        })
    }

    fn project_decision(
        &self,
        txn: &Transaction<'_>,
        row: &Row,
        title: &str,
        summary: &str,
        pins: &[EvidencePin],
    ) -> Result<(), CoreError> {
        let visibility = if row.shared { "workspace" } else { "private" };
        let mut metadata = Map::new();
        for (key, value) in [
            (NODE_KEY, json!(row.decision_id)),
            ("local_only", json!(true)),
            ("owner", json!(row.owner)),
            ("visibility", json!(visibility)),
            ("workspace_id", json!(row.workspace_id)),
        ] {
            metadata.insert(key.into(), value);
        }
        self.upsert_node(
            txn,
            &NodeSpec {
                id: row.node_id.clone(),
                node_type: "Decision".into(),
                title: title.into(),
                summary: summary.into(),
                metadata,
                raw: Map::new(),
                owner: Some(row.owner.clone()),
                workspace_id: Some(row.workspace_id.clone()),
                visibility: Some(visibility.into()),
            },
        )?;
        for pin in pins {
            let mut metadata = Map::new();
            metadata.insert("content_hash".into(), json!(pin.content_hash));
            self.upsert_edge(
                txn,
                &EdgeSpec {
                    from_node: row.node_id.clone(),
                    to_node: pin.node_id.clone(),
                    edge_type: "REFERENCES".into(),
                    weight: 1.0,
                    metadata,
                    legacy_label: None,
                },
            )?;
        }
        Ok(())
    }

    /// Adds a result to a decision. Earlier results stay on record.
    ///
    /// `judge` gets the recorded body and returns the report and its comparison.
    pub fn record_decision_outcome(
        &self,
        asker: Asker<'_>,
        decision_id: &str,
        judge: impl FnOnce(&Value) -> Result<(Value, Value), CoreError>,
    ) -> Result<DecisionRecord, CoreError> {
        let now = self.clock().now_iso();
        self.write_txn(|txn| {
            ensure_schema(txn)?;
            let decision = own_decision(txn, asker, decision_id)?;
            let (report, comparison) = judge(&decision.body)?;
            let (report, comparison) = (encode(&report)?, encode(&comparison)?);
            let sequence = decision.outcomes.last().map_or(1, |last| last.sequence + 1);
            txn.execute(
                "INSERT INTO decision_outcomes(decision_id, sequence, report_json,
                    comparison_json, content_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    decision_id,
                    sequence,
                    report,
                    comparison,
                    outcome_hash(decision_id, sequence, &report, &comparison, &now)?,
                    now,
                ],
            )?;
            own_decision(txn, asker, decision_id)
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
