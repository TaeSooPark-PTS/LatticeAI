use std::io::{Read, Seek};
use std::path::PathBuf;

use lattice_graph_store::graph_write::schema::KG_DB_FORMAT_VERSION;
use lattice_knowledge::archive_limits::{check_size, MAX_ENTRY_BYTES, MAX_PAYLOAD_BYTES};
use serde_json::{json, Value};

use super::archive::{ArchiveMode, GRAPH_EXPORT_ENTRY, SQLITE_ENTRY};
use super::archive_blobs::{BlobChange, StagedBlobs};
use super::archive_merge::MergeReport;
use super::archive_recovery::{self, BlobPlan};
use super::archive_sidecars::{self, StagedSidecar};
use super::archive_tables::{
    check_sqlite_integrity, query_live_counts, restore_tables_transactionally,
    verify_post_restore_counts, LiveTableCounts,
};
use super::bounded_io::read_entry;
use super::graph::{blobs_dir, place_database, snapshot_live_db, write_backup_snapshot};
use super::PortabilityState;

/// Refuses a graph that a newer build wrote, before anything of this installation is replaced.
pub(super) fn refuse_newer_graph(format: i64) -> Result<(), String> {
    if format > KG_DB_FORMAT_VERSION {
        return Err(format!(
            "This backup holds knowledge graph format {format}, newer than this build reads \
             ({KG_DB_FORMAT_VERSION}). Nothing was changed. Update Lattice AI, then restore it."
        ));
    }
    Ok(())
}

pub(super) struct PreparedRestore {
    stage: tempfile::TempDir,
    sqlite: Option<PathBuf>,
    sqlite_sha: String,
    json: Option<Value>,
    blobs: StagedBlobs,
}

pub(super) struct RestoreResult {
    pub(super) current: LiveTableCounts,
    pub(super) resulting: LiveTableCounts,
    pub(super) merge: MergeReport,
    pub(super) blobs: usize,
    current_blobs: usize,
    pub(super) backup: Option<String>,
    pub(super) sidecars: Vec<String>,
}

impl PreparedRestore {
    pub(super) fn new<R: Read + Seek>(
        state: &PortabilityState,
        archive: &mut zip::ZipArchive<R>,
        names: &[String],
        mode: ArchiveMode,
    ) -> Result<Self, String> {
        let stage = tempfile::tempdir_in(state.config.data_dir()).map_err(|err| err.to_string())?;
        let has = |wanted| names.iter().any(|name| name == wanted);
        let mut sqlite_sha = String::new();
        let sqlite = if mode == ArchiveMode::Replace && has(SQLITE_ENTRY) {
            let path = stage.path().join("replacement.sqlite");
            sqlite_sha = place_database(archive, SQLITE_ENTRY, &path)?;
            check_sqlite_integrity(&path)?;
            let conn = lattice_base::store::open_read_only(&path).map_err(|err| err.to_string())?;
            refuse_newer_graph(
                conn.query_row("PRAGMA user_version", [], |row| row.get(0))
                    .map_err(|err| err.to_string())?,
            )?;
            for table in ["nodes", "edges", "chunks"] {
                conn.prepare(&format!("SELECT id FROM {table} LIMIT 0"))
                    .map_err(|_| format!("Archive snapshot is missing a valid {table} table."))?;
            }
            let mut schema_stmt = conn
                .prepare("SELECT type, name, COALESCE(sql, '') FROM sqlite_master WHERE type IN ('trigger', 'view')")
                .map_err(|err| err.to_string())?;
            let objects = schema_stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .and_then(Iterator::collect::<Result<Vec<_>, _>>)
                .map_err(|err| err.to_string())?;
            let unexpected: Vec<String> = objects
                .into_iter()
                .filter(|(kind, name, sql)| {
                    !matches!(
                        (kind.as_str(), name.as_str()),
                        ("view", "kgv2_nodes" | "kgv2_edges")
                            | ("trigger", "node_fts_ai" | "node_fts_au" | "node_fts_ad")
                    ) && !lattice_base::store::workspace::is_schema_object(sql)
                        && !(kind == "trigger"
                            && (lattice_graph_store::is_touch_trigger(name, sql)
                                || lattice_graph_store::node_terms::is_term_trigger(name, sql)
                                || lattice_graph_store::decision_store::is_decision_guard(
                                    name, sql,
                                )
                                || state
                                    .known_index_trigger
                                    .is_some_and(|known| known(name, sql))))
                })
                .map(|(kind, name, _)| format!("{kind}:{name}"))
                .collect();
            if !unexpected.is_empty() {
                return Err(format!(
                    "Archive snapshot contains disallowed schema objects: {}",
                    unexpected.join(", ")
                ));
            }
            Some(path)
        } else {
            None
        };
        let data = if sqlite.is_none() {
            if !has(GRAPH_EXPORT_ENTRY) {
                return Err(if mode == ArchiveMode::Merge {
                    "archive.merge_requires_export"
                } else {
                    "Encrypted archive contains neither knowledge_graph.sqlite nor graph_export.json."
                }.into());
            }
            let bytes = read_entry(archive, GRAPH_EXPORT_ENTRY, MAX_PAYLOAD_BYTES)?;
            Some(
                serde_json::from_slice(&bytes)
                    .map_err(|err| format!("Corrupt graph_export.json: {err}"))?,
            )
        } else {
            None
        };
        let blobs = StagedBlobs::extract(
            archive,
            names,
            stage.path().join("attachments"),
            &blobs_dir(state),
        )?;
        Ok(Self {
            stage,
            sqlite,
            sqlite_sha,
            json: data,
            blobs,
        })
    }

    pub(super) fn verify_snapshot_checksum(&self, expected: &str) -> Result<(), String> {
        if expected.is_empty() {
            return Ok(());
        }
        if self.sqlite.is_none() {
            return Err("Backup SQLite snapshot is missing.".into());
        }
        if super::crypto::ct_eq(self.sqlite_sha.as_bytes(), expected.as_bytes()) {
            Ok(())
        } else {
            Err("Backup SQLite snapshot checksum does not match the manifest.".into())
        }
    }

    pub(super) fn run(
        self,
        state: &PortabilityState,
        manifest: &Value,
        mode: ArchiveMode,
        dry_run: bool,
        sidecars: &[StagedSidecar],
    ) -> Result<RestoreResult, String> {
        let work = || self.run_isolated(state, manifest, mode, dry_run, sidecars);
        if let Some(graph) = &state.graph {
            graph
                .store()
                .with_maintenance(work)
                .map_err(|err| err.to_string())?
        } else {
            work()
        }
    }

    fn run_isolated(
        self,
        state: &PortabilityState,
        manifest: &Value,
        mode: ArchiveMode,
        dry_run: bool,
        sidecars: &[StagedSidecar],
    ) -> Result<RestoreResult, String> {
        let live = state.config.graph_db_path();
        let current = query_live_counts(&live)?;
        let dest = blobs_dir(state);
        let mut merge = MergeReport::default();
        let stage_db = self.stage.path().join("tables.sqlite");
        let replace = mode == ArchiveMode::Replace;
        let staged = if let Some(sqlite) = &self.sqlite {
            sqlite
        } else {
            snapshot_live_db(&live, &stage_db)?;
            let size = std::fs::metadata(&stage_db)
                .map_err(|err| err.to_string())?
                .len();
            check_size(size, MAX_ENTRY_BYTES).map_err(|err| err.to_string())?;
            let mut conn =
                lattice_base::store::open_read_write(&stage_db).map_err(|err| err.to_string())?;
            lattice_graph_store::register_graph_writer_functions(&mut conn)
                .map_err(|err| err.to_string())?;
            let data = self.json.as_ref().ok_or("Archive graph data is missing.")?;
            merge = restore_tables_transactionally(&mut conn, data, replace)
                .map_err(|err| format!("Transactional archive restore failed: {err}"))?;
            &stage_db
        };
        if !dry_run {
            let mut conn =
                lattice_base::store::open_read_write(staged).map_err(|e| e.to_string())?;
            lattice_graph_store::graph_write::GraphWriter::restore_spatial_exports(
                &mut conn,
                state.config.data_dir(),
            )
            .map_err(|e| e.to_string())?;
        }
        let resulting = query_live_counts(staged)?;
        let mut to_add = Vec::new();
        let blobs = if replace {
            verify_post_restore_counts(manifest, &resulting)?;
            self.blobs.len()
        } else {
            let (counts, additions) = self.blobs.merge_plan(&dest)?;
            let added = counts.additions;
            *merge.tally("blobs") = counts;
            merge.summarize();
            to_add = additions;
            added
        };
        let current_blobs = if replace && dry_run {
            super::archive_blobs::walk_blob_files(&dest, |_| Ok(()))?
        } else {
            0
        };
        let mut result = RestoreResult {
            current,
            resulting,
            merge,
            blobs,
            current_blobs,
            backup: None,
            sidecars: Vec::new(),
        };
        if dry_run {
            return Ok(result);
        }

        let _turn = archive_recovery::turn(state.config.data_dir())?;
        let old_db = self.stage.path().join("pre-restore.sqlite");
        let had_graph = snapshot_live_db(&live, &old_db)?;
        let backup = write_backup_snapshot(state, None, Some(&old_db), "kg-pre-restore")?;
        result.backup = backup
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let plan = archive_sidecars::prepare(state.config.data_dir(), sidecars)?;
        let mut changes = BlobChange::default();
        let previous_blobs = self.stage.path().join("previous-attachments");
        let recorded = archive_recovery::record(
            state.config.data_dir(),
            self.stage.path(),
            had_graph.then_some(old_db.as_path()),
            if replace {
                BlobPlan::Replace(&previous_blobs)
            } else {
                BlobPlan::Add(&to_add)
            },
            &plan,
        )?;
        let apply = if replace {
            self.blobs
                .apply_replace(&dest, &previous_blobs, &mut changes)
        } else {
            self.blobs.apply_merge(&dest, &to_add, &mut changes)
        };
        let apply = apply.and_then(|()| {
            if !replace && result.merge.additions == result.blobs {
                return Ok(());
            }
            lattice_base::store::restore_database(staged, &live).map_err(|err| err.to_string())
        });
        let apply = apply.and_then(|()| match archive_sidecars::apply(&plan) {
            Ok(names) => {
                result.sidecars = names;
                Ok(())
            }
            Err(err) => match lattice_base::store::restore_database(&old_db, &live) {
                Ok(()) => Err(err),
                Err(reason) => Err(format!(
                    "{err}. Graph rollback failed: {reason}. Backup: {}",
                    result.backup.as_deref().unwrap_or_default()
                )),
            },
        });
        let apply = apply.map_err(|err| {
            let Err(rollback) = changes.rollback(&dest) else {
                return err;
            };
            let recovery = if previous_blobs.exists() {
                let target = state.config.data_dir().join(format!(
                    "knowledge_graph_blobs.recovery-{}",
                    super::bounded_io::unique_stamp()
                ));
                if std::fs::rename(&previous_blobs, &target).is_ok() {
                    format!(" Preserved previous attachments at {}.", target.display())
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            format!(
                "Archive restore failed: {err}. Attachment rollback failed: {rollback}.{recovery} Backup: {}",
                result.backup.as_deref().unwrap_or_default()
            )
        });
        if let Err(err) = recorded.finish() {
            let _kept = self.stage.keep();
            apply?;
            return Err(format!(
                "The restore could not be concluded and is undone at the next start: {err}. Backup: {}",
                result.backup.as_deref().unwrap_or_default()
            ));
        }
        apply?;
        if let Some(hook) = &state.on_database_restored {
            hook(&live);
        }
        Ok(result)
    }

    pub(super) fn preview(result: &RestoreResult, mode: ArchiveMode) -> Value {
        let mut estimate = if mode == ArchiveMode::Replace {
            json!({
                "current_counts": result.current,
                "resulting_counts": result.resulting,
            })
        } else {
            json!({"merge": result.merge})
        };
        if mode == ArchiveMode::Replace {
            estimate["current_counts"]["blobs"] = json!(result.current_blobs);
            estimate["resulting_counts"]["blobs"] = json!(result.blobs);
        }
        estimate["point_in_time"] = json!(true);
        estimate
    }
}
