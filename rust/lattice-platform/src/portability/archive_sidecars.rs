use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use lattice_knowledge::archive_limits::{ArchiveBudget, MAX_ENTRY_BYTES};
use serde_json::{json, Map, Value};

use super::archive_tables::check_sqlite_integrity;
use super::bounded_io::copy_entry;
use super::graph::{add_file_to_zip, sha256_file, snapshot_live_db, table_count};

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
        checksums.insert(entry.to_string(), json!(sha256_file(&copy)?));
        add_file_to_zip(zip, options, &copy, entry, budget)?;
    }
    Ok(Value::Object(checksums))
}

pub(super) struct StagedSidecar {
    file_name: &'static str,
    path: PathBuf,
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
            continue;
        }
        let checksum = expected
            .and_then(|map| map.get(entry))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Archive sidecar {entry} has no manifest checksum."))?;
        let path = stage.join(format!("sidecar-{file_name}"));
        let file = File::create(&path).map_err(|err| err.to_string())?;
        let reader = archive.by_name(entry).map_err(|err| err.to_string())?;
        copy_entry(reader, file, MAX_ENTRY_BYTES)?;
        if !super::kdf::ct_eq(sha256_file(&path)?.as_bytes(), checksum.as_bytes()) {
            return Err(format!(
                "Archive sidecar {entry} checksum does not match the manifest."
            ));
        }
        check_sqlite_integrity(&path)?;
        staged.push(StagedSidecar { file_name, path });
    }
    Ok(staged)
}

pub(super) fn apply(
    data_dir: &Path,
    staged: &[StagedSidecar],
    stamp: &str,
) -> Result<Vec<String>, String> {
    let backups = data_dir.join("sidecar_backups");
    let mut restored = Vec::new();
    for sidecar in staged {
        let live = data_dir.join(sidecar.file_name);
        let keep = backups.join(format!("{}.pre-restore-{stamp}", sidecar.file_name));
        snapshot_live_db(&live, &keep)?;
        if !live.exists() {
            std::fs::copy(&sidecar.path, &live).map_err(|err| err.to_string())?;
        } else {
            lattice_base::store::restore_database(&sidecar.path, &live)
                .map_err(|err| format!("Restoring {} failed: {err}", sidecar.file_name))?;
        }
        restored.push(sidecar.file_name.to_string());
    }
    Ok(restored)
}
