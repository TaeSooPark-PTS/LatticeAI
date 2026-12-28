//! What agent runs left behind goes with the person or the workspace it belonged to.

use std::collections::BTreeSet;

use lattice_platform::review_queue::GovernanceState;
use rusqlite::Connection;
use serde_json::Value;

use super::agent_changes::{Ledger, ERASED, RUNNING};
use super::learned_procedures::ProcedureLedger;

/// Whose data is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone<'a> {
    /// An account, in every workspace.
    Person(&'a str),
    /// A workspace, for every member.
    Workspace(&'a str),
}

impl<'a> Gone<'a> {
    fn column(self) -> (&'static str, &'a str) {
        match self {
            Self::Person(email) => ("owner", email.trim()),
            Self::Workspace(id) => ("workspace_id", id.trim()),
        }
    }
}

fn ids(conn: &Connection, sql: &str, whose: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(sql)?
        .query_map([whose], |row| row.get(0))?
        .collect()
}

fn erase_rows(conn: &mut Connection, column: &str, whose: &str) -> rusqlite::Result<Vec<String>> {
    let txn = conn.transaction()?;
    let mut gone = Vec::new();
    for (table, id) in [
        ("action_recovery_runs", "run_id"),
        ("learned_procedures", "procedure_id"),
    ] {
        let sql = format!("SELECT {id} FROM {table} WHERE LOWER({column}) = LOWER(?1)");
        gone.extend(ids(&txn, &sql, whose)?);
    }
    // WHY: a run that is still going needs its copies until it ends, and then it goes as well.
    txn.execute(
        &format!(
            "UPDATE action_recovery_runs SET reason = '{ERASED}'
             WHERE state = '{RUNNING}' AND LOWER({column}) = LOWER(?1)"
        ),
        [whose],
    )?;
    txn.execute(
        &format!(
            "DELETE FROM action_recovery_runs
             WHERE state <> '{RUNNING}' AND LOWER({column}) = LOWER(?1)"
        ),
        [whose],
    )?;
    for table in ["learned_runs", "learned_procedures"] {
        let sql = format!("DELETE FROM {table} WHERE LOWER({column}) = LOWER(?1)");
        txn.execute(&sql, [whose])?;
    }
    txn.commit()?;
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(gone)
}

/// Deletes the kept file copies, runs and procedures, and the review items made from them.
pub fn erase(governance: &GovernanceState, gone: Gone<'_>) -> Result<(), String> {
    let (column, whose) = gone.column();
    if whose.is_empty() {
        return Ok(());
    }
    drop(Ledger::open(&governance.data_dir)?);
    let mut conn = ProcedureLedger::new(governance.clone()).open()?;
    let erased = erase_rows(&mut conn, column, whose).map_err(|error| error.to_string())?;
    let erased: BTreeSet<&str> = erased.iter().map(String::as_str).collect();
    if erased.is_empty() {
        return Ok(());
    }
    let cleared = governance.update_state(|state| {
        if let Some(items) = state.get_mut("review_items").and_then(Value::as_array_mut) {
            items.retain(|item| {
                ["run_id", "procedure_id"].iter().all(|key| {
                    item["payload"][*key]
                        .as_str()
                        .is_none_or(|id| !erased.contains(id))
                })
            });
        }
    });
    cleared.map_err(|error| error.to_string())
}
