//! The parts of `doctor` that change the store: repairing it and putting an old copy back.

use std::path::Path;

use lattice_graph_store::graph_integrity::{awaiting_decision, repair_store, StoreRepair};
use lattice_search::hnsw::upkeep::{damaged_snapshots, discard_snapshots, DamagedSnapshots};
use serde_json::{json, Value};

use super::{failure, usage, Args, Result};

fn existing(db: &Path) -> Result {
    if db.exists() {
        return Ok(());
    }
    Err(failure(format!(
        "there is no knowledge graph at {}",
        db.display()
    )))
}

/// The copies taken before upgrades, newest first.
pub fn backups(db: &Path) -> Result<Value> {
    let known = lattice_graph_store::graph_write::upgrade_backups(db).map_err(failure)?;
    Ok(json!({"path": db, "backups": known}))
}

/// Puts a copy taken before an upgrade back in place.
pub fn restore(db: &Path, name: &str) -> Result<Value> {
    let name = Some(name).filter(|name| *name != "latest");
    let restored =
        lattice_graph_store::graph_write::restore_upgrade_backup(db, name).map_err(failure)?;
    Ok(json!({"path": db, "restored": restored}))
}

fn next_step(repair: &StoreRepair, snapshots: &DamagedSnapshots, apply: bool) -> Option<String> {
    if !repair.left.records.is_empty() {
        return Some(
            "Records are damaged and cannot be computed again. Restore a backup: \
             `ltcai doctor --backups` lists the copies taken before upgrades."
                .into(),
        );
    }
    let work = repair.has_work() || !snapshots.rows.is_empty() || !snapshots.files.is_empty();
    (work && !apply).then(|| "Run `ltcai doctor --repair --apply` to repair.".into())
}

/// Reports what a repair would change and, with `apply`, changes it.
pub fn repair(db: &Path, apply: bool) -> Result<Value> {
    existing(db)?;
    let repair = repair_store(db, apply).map_err(failure)?;
    let mut snapshots = DamagedSnapshots::default();
    let mut dropped = 0;
    if repair.sound() || !apply {
        let conn = if apply {
            lattice_base::store::open_read_write(db)
        } else {
            lattice_base::store::open_read_only(db)
        }
        .map_err(failure)?;
        snapshots = damaged_snapshots(&conn, db).unwrap_or_default();
        if apply {
            dropped = discard_snapshots(&conn, &snapshots).map_err(failure)?;
        }
    }
    let undecided: Vec<&str> = awaiting_decision(&repair.links).collect();
    let sound =
        repair.sound() && (apply || (snapshots.rows.is_empty() && snapshots.files.is_empty()));
    Ok(json!({
        "path": db,
        "status": if sound { "ok" } else { "degraded" },
        "applied": repair.applied || dropped > 0,
        "awaiting_decision": undecided,
        "vector_indexes": {
            "checked": snapshots.checked,
            "damaged": snapshots.rows.len() + snapshots.files.len(),
            "dropped": dropped,
        },
        "next": next_step(&repair, &snapshots, apply),
        "store": repair,
    }))
}

/// Which of the store commands the arguments ask for.
pub enum Request {
    Backups,
    Restore(String),
    Repair { apply: bool },
}

impl Request {
    pub fn read(args: &Args) -> Result<Option<Self>> {
        let asked = [
            args.has("--backups"),
            args.has("--restore-upgrade"),
            args.has("--repair"),
        ];
        if asked.iter().filter(|asked| **asked).count() > 1 {
            return Err(usage(
                "--backups, --restore-upgrade and --repair cannot be combined",
            ));
        }
        if args.has("--apply") && !args.has("--repair") {
            return Err(usage("--apply only goes with --repair"));
        }
        if args.has("--backups") {
            return Ok(Some(Self::Backups));
        }
        if let Some(name) = args.get("--restore-upgrade") {
            return Ok(Some(Self::Restore(name.to_string())));
        }
        Ok(args.has("--repair").then(|| Self::Repair {
            apply: args.has("--apply"),
        }))
    }

    pub fn changes_the_store(&self) -> bool {
        matches!(self, Self::Restore(_) | Self::Repair { apply: true })
    }

    pub fn run(self) -> Result<Value> {
        let db = lattice_base::paths::graph_db_path();
        match self {
            Self::Backups => backups(&db),
            Self::Restore(name) => restore(&db, &name),
            Self::Repair { apply } => repair(&db, apply),
        }
    }
}
