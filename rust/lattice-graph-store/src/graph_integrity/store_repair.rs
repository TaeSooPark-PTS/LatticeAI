//! Repairs a store that nothing else has open: indexes first, then links between records.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::Serialize;

use lattice_base::store::CoreError;

use super::derived::{find_store_damage, rebuild_derived, StoreDamage};
use super::{
    execute_integrity_repair, table_exists, PlannedRepairAction, RepairOptions, RepairSafety,
};
use crate::graph_write::upgrade::{copy_for_repair, hold_alone};

/// What was wrong with a store and what was done about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoreRepair {
    pub applied: bool,
    pub damage: StoreDamage,
    /// Damage that is still there. Equal to `damage` when nothing was applied.
    pub left: StoreDamage,
    /// Links and index rows that do not match the records, with the ones a repair may change.
    pub links: Vec<PlannedRepairAction>,
    pub rows_repaired: usize,
    pub journal_mode: String,
    /// The store as it was before the repair.
    pub backup: Option<PathBuf>,
}

impl StoreRepair {
    /// Whether a repair would change something.
    pub fn has_work(&self) -> bool {
        self.damage.records.is_empty()
            && (!self.damage.is_empty()
                || !self.journal_mode.eq_ignore_ascii_case("wal")
                || self.links.iter().any(|link| link.will_execute))
    }

    /// Whether the store is fit for use as it stands now.
    pub fn sound(&self) -> bool {
        self.left.is_empty()
    }
}

fn journal_mode(conn: &Connection) -> Result<String, CoreError> {
    Ok(conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?)
}

/// Finds what is wrong with the store at `db` and, with `apply`, repairs what can be computed
/// again or belongs to nothing.
///
/// The repair needs the store to itself and copies it aside before the first change. Records are
/// never changed: a store whose records are damaged is left as it is for a backup to replace.
pub fn repair_store(db: &Path, apply: bool) -> Result<StoreRepair, CoreError> {
    if apply {
        hold_alone(db)?;
    }
    let mut conn = if apply {
        let conn = lattice_base::store::sealed::connect_to_write(db)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn
    } else {
        lattice_base::store::open_read_only(db)?
    };
    let damage = find_store_damage(&conn)?;
    let mut report = StoreRepair {
        applied: false,
        left: damage.clone(),
        damage,
        links: Vec::new(),
        rows_repaired: 0,
        journal_mode: journal_mode(&conn)?,
        backup: None,
    };
    if !report.damage.records.is_empty() {
        return Ok(report);
    }
    let options = |dry_run| RepairOptions {
        dry_run,
        ..RepairOptions::default()
    };
    let graph = table_exists(&conn, "nodes") && table_exists(&conn, "edges");
    let readable = report.damage.is_empty();
    if graph && readable {
        report.links = execute_integrity_repair(&mut conn, &options(true))?
            .plan
            .actions;
    }
    if !apply || !report.has_work() {
        return Ok(report);
    }
    report.backup = Some(copy_for_repair(db)?);
    if !readable {
        report.left = rebuild_derived(&mut conn, &report.damage)?;
        if !report.left.is_empty() {
            report.applied = true;
            return Ok(report);
        }
    }
    if graph {
        let done = execute_integrity_repair(&mut conn, &options(false))?;
        report.links = done.plan.actions;
        report.rows_repaired = done.rows_repaired;
    }
    if !report.journal_mode.eq_ignore_ascii_case("wal") {
        report.journal_mode = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    }
    report.left = find_store_damage(&conn)?;
    report.applied = true;
    Ok(report)
}

/// The repairs that change what records mean and so wait for a person's decision.
pub fn awaiting_decision(links: &[PlannedRepairAction]) -> impl Iterator<Item = &str> {
    links
        .iter()
        .filter(|link| link.safety == RepairSafety::RequiresApproval && !link.will_execute)
        .map(|link| link.action_id.as_str())
}
