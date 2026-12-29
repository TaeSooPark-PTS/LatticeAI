use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use lattice_knowledge::archive_limits::ArchiveBudget;
use serde_json::{json, Map, Value};

use super::archive_tables::check_sqlite_integrity;
use super::graph::{add_database_to_zip, place_database, snapshot_live_db, table_count};

pub(super) const HARNESS_MEMORY_DB: &str = "harness_memory.sqlite";

pub(super) const SIDECARS: [(&str, &str); 2] = [
    (
        "sidecars/durable_workflows.sqlite",
        lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME,
    ),
    ("sidecars/harness_memory.sqlite", HARNESS_MEMORY_DB),
];

pub(super) const LEDGER_TABLES: [&str; 14] = [
    "canvas_boards",
    lattice_graph_store::graph_write::references::REFERENCES_TABLE,
    "meeting_records",
    "meeting_segments",
    "spatial_bookmarks",
    "spatial_export_jobs",
    "knowledge_corrections",
    "task_specs",
    "task_spec_revisions",
    "task_spec_events",
    "whatif_scenarios",
    "decision_records",
    "decision_outcomes",
    "durable_workflow_runs",
];

pub(super) fn ledger_counts(snapshot: &Path) -> Value {
    let mut counts = Map::new();
    if let Ok(conn) = lattice_base::store::open_read_only(snapshot) {
        for table in LEDGER_TABLES {
            counts.insert(table.to_string(), json!(table_count(&conn, table)));
        }
    }
    Value::Object(counts)
}

pub(super) fn capture<W: Write + Seek>(
    data_dir: &Path,
    stage: &Path,
    zip: &mut zip::ZipWriter<W>,
    options: zip::write::SimpleFileOptions,
    budget: &mut ArchiveBudget,
) -> Result<Value, String> {
    let mut checksums = Map::new();
    for (entry, file_name) in SIDECARS {
        let live = data_dir.join(file_name);
        let copy = stage.join(file_name);
        if !snapshot_live_db(&live, &copy)? {
            continue;
        }
        let checksum = add_database_to_zip(zip, options, &copy, entry, budget)?;
        checksums.insert(entry.to_string(), json!(checksum));
    }
    Ok(Value::Object(checksums))
}

pub(super) struct StagedSidecar {
    file_name: &'static str,
    path: PathBuf,
}

#[cfg(test)]
impl StagedSidecar {
    pub(super) fn new(file_name: &'static str, path: PathBuf) -> Self {
        Self { file_name, path }
    }
}

pub(super) fn stage<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    names: &[String],
    manifest: &Value,
    stage: &Path,
) -> Result<Vec<StagedSidecar>, String> {
    let expected = manifest.get("sidecars").and_then(Value::as_object);
    let mut staged = Vec::new();
    for (entry, file_name) in SIDECARS {
        if !names.iter().any(|name| name == entry) {
            if expected.is_some_and(|map| map.contains_key(entry)) {
                return Err(format!("Missing sidecar listed in manifest: {entry}"));
            }
            continue;
        }
        let checksum = expected
            .and_then(|map| map.get(entry))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Archive sidecar {entry} has no manifest checksum."))?;
        let path = stage.join(format!("sidecar-{file_name}"));
        let found = place_database(archive, entry, &path)?;
        if !super::kdf::ct_eq(found.as_bytes(), checksum.as_bytes()) {
            return Err(format!(
                "Archive sidecar {entry} checksum does not match the manifest."
            ));
        }
        check_sqlite_integrity(&path)?;
        staged.push(StagedSidecar { file_name, path });
    }
    Ok(staged)
}

pub(super) struct Replacement<'a> {
    incoming: &'a StagedSidecar,
    live: PathBuf,
    backup: Option<PathBuf>,
}

pub(super) fn prepare<'a>(
    data_dir: &Path,
    staged: &'a [StagedSidecar],
) -> Result<Vec<Replacement<'a>>, String> {
    let backups = data_dir.join("sidecar_backups");
    let stamp = super::bounded_io::unique_stamp();
    let mut plan = Vec::new();
    for incoming in staged {
        let live = data_dir.join(incoming.file_name);
        let backup = match std::fs::symlink_metadata(&live) {
            Ok(metadata) if metadata.is_file() => {
                let path = backups.join(format!("{}.pre-restore-{stamp}", incoming.file_name));
                if !snapshot_live_db(&live, &path)? {
                    return Err(format!("{} disappeared during backup", live.display()));
                }
                check_sqlite_integrity(&path)?;
                Some(path)
            }
            Ok(_) => {
                return Err(format!(
                    "Expected regular database file at {}",
                    live.display()
                ))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.to_string()),
        };
        plan.push(Replacement {
            incoming,
            live,
            backup,
        });
    }
    Ok(plan)
}

impl Replacement<'_> {
    pub(super) fn live(&self) -> &Path {
        &self.live
    }

    pub(super) fn backup(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    fn install(&self) -> Result<(), String> {
        if self.backup.is_some() {
            lattice_base::store::restore_database(&self.incoming.path, &self.live)
                .map_err(|err| err.to_string())
        } else {
            let parent = self.live.parent().ok_or("Missing database directory")?;
            let mut file =
                tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
            let mut source =
                std::fs::File::open(&self.incoming.path).map_err(|err| err.to_string())?;
            std::io::copy(&mut source, &mut file).map_err(|err| err.to_string())?;
            file.persist_noclobber(&self.live)
                .map_err(|err| err.to_string())?;
            Ok(())
        }
    }

    fn rollback(&self) -> Result<(), String> {
        if let Some(path) = &self.backup {
            lattice_base::store::restore_database(path, &self.live)
                .map_err(|err| format!("{} from {}: {err}", self.live.display(), path.display()))
        } else {
            std::fs::remove_file(&self.live)
                .map_err(|err| format!("{}: {err}", self.live.display()))
        }
    }
}

pub(super) fn apply(plan: &[Replacement<'_>]) -> Result<Vec<String>, String> {
    let mut restored = Vec::new();
    for (index, entry) in plan.iter().enumerate() {
        if let Err(err) = entry.install() {
            let mut error = format!("Restoring {} failed: {err}", entry.incoming.file_name);
            let touched = index + usize::from(entry.backup.is_some());
            for applied in plan[..touched].iter().rev() {
                if let Err(reason) = applied.rollback() {
                    error.push_str(&format!(". Sidecar rollback failed for {reason}"));
                }
            }
            return Err(error);
        }
        restored.push(entry.incoming.file_name.to_owned());
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sidecar_listed_in_the_manifest_must_be_present() {
        let buffer = std::io::Cursor::new(Vec::new());
        let buffer = zip::ZipWriter::new(buffer).finish().unwrap();
        let mut archive = zip::ZipArchive::new(buffer).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let manifest = json!({"sidecars":{"sidecars/harness_memory.sqlite":"checksum"}});
        assert!(stage(&mut archive, &[], &manifest, dir.path()).is_err());
    }

    #[test]
    fn a_failure_after_install_restores_existing_and_removes_new_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut staged = Vec::new();
        for file_name in ["one.sqlite", "new.sqlite", "two.sqlite"] {
            let path = root.join(format!("incoming-{file_name}"));
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch("PRAGMA user_version=1")
                .unwrap();
            if file_name != "new.sqlite" {
                rusqlite::Connection::open(root.join(file_name))
                    .unwrap()
                    .execute_batch("PRAGMA user_version=2")
                    .unwrap();
            }
            staged.push(StagedSidecar { file_name, path });
        }
        let plan = prepare(root, &staged).unwrap();
        std::fs::remove_file(&staged[2].path).unwrap();
        assert!(apply(&plan).is_err());
        assert!(!root.join("new.sqlite").exists());
        for file in ["one.sqlite", "two.sqlite"] {
            assert_eq!(
                rusqlite::Connection::open(root.join(file))
                    .unwrap()
                    .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
    }
}
