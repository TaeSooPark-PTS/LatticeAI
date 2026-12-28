use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use lattice_graph_store::graph_write::GraphWriter;
use serde_json::{json, Value};

use super::jobs_checkpoint::{self, ActiveJob, Checkpoint, Cursor, JobPlan};
use super::jobs_store::{create_job, now_stamp, write_job};
use super::{enrich, LocalFilesState};
use crate::worker::{NoteIngestor, NoteSubmission};
use lattice_ingest_pipeline::fingerprint;
use lattice_ingest_pipeline::fingerprint::SkipDecision;
use lattice_ingest_pipeline::watch::{walk_folder, ScannedFile, WatchConfig};

pub(super) struct FolderOutcome {
    pub ingested: usize,
    pub duplicate: usize,
    pub failed: usize,
    pub skipped_unchanged: usize,
    pub deleted: Vec<String>,
    pub errors: Vec<Value>,
    pub status: String,
}

pub(super) async fn ingest_folder_native(
    state: &Arc<LocalFilesState>,
    graph: GraphWriter,
    path: &str,
    recursive: bool,
    background: bool,
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<Value, String> {
    let root = Path::new(path);
    let config = WatchConfig {
        recursive,
        ..WatchConfig::default()
    };
    let files = walk_folder(root, &config).map_err(|error| error.to_string())?;
    let store = state
        .store
        .clone()
        .ok_or_else(|| "the Brain is not wired".to_string())?;
    let now = now_stamp(state);
    let plan = JobPlan {
        root: path.to_string(),
        recursive,
        owner: owner.map(str::to_string),
        workspace_id: workspace_id.map(str::to_string),
    };
    let job_id = create_job(
        &store,
        plan,
        files.len() as i64,
        folder_report(files.len(), 0, 0, &[]),
        now,
    )
    .await?;
    let claim = state.active_jobs().claim(&job_id);

    if background {
        let matched = files.len();
        let state = Arc::clone(state);
        let graph = graph.clone();
        let owner = owner.map(str::to_string);
        let workspace_id = workspace_id.map(str::to_string);
        let job_id_task = job_id.clone();
        let walk_root = root.to_path_buf();
        lattice_base::resource::tasks::spawn(
            "ingest.folder",
            lattice_base::resource::WorkClass::Background,
            async move {
                let _claim = claim;
                let _ = run_folder_items(
                    &state,
                    graph,
                    &files,
                    &job_id_task,
                    &walk_root,
                    owner.as_deref(),
                    workspace_id.as_deref(),
                    Resume::default(),
                )
                .await;
            },
        );
        return Ok(folder_payload(
            path,
            recursive,
            true,
            matched,
            0,
            0,
            0,
            0,
            vec![],
            vec![],
            "scheduled",
            &job_id,
            matched,
        ));
    }

    let outcome = run_folder_items(
        state,
        graph,
        &files,
        &job_id,
        root,
        owner,
        workspace_id,
        Resume::default(),
    )
    .await;
    drop(claim);
    let outcome = outcome?;
    Ok(folder_payload(
        path,
        recursive,
        false,
        files.len(),
        outcome.ingested,
        outcome.duplicate,
        outcome.failed,
        outcome.skipped_unchanged,
        outcome.deleted.clone(),
        outcome.errors,
        &outcome.status,
        &job_id,
        0,
    ))
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Resume {
    pub start: usize,
    pub base_processed: i64,
}

pub(super) async fn with_store<T: Send + 'static>(
    store: &Arc<lattice_base::store::Store>,
    work: impl FnOnce(&rusqlite::Connection) -> Result<T, lattice_base::store::CoreError>
        + Send
        + 'static,
) -> Result<T, String> {
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || store.with_write_conn(|conn| work(conn)))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn run_folder_items(
    state: &Arc<LocalFilesState>,
    graph: GraphWriter,
    files: &[ScannedFile],
    job_id: &str,
    root: &Path,
    owner: Option<&str>,
    workspace_id: Option<&str>,
    resume: Resume,
) -> Result<FolderOutcome, String> {
    let store = state
        .store
        .clone()
        .ok_or_else(|| "the Brain is not wired".to_string())?;
    let mut ingestor = NoteIngestor::new(graph).with_text_models(state.text_models().clone());
    if let Some(seam) = state.seam() {
        ingestor = ingestor.with_seam(seam.clone());
    }
    let mut ingested = 0usize;
    let mut duplicate = 0usize;
    let mut failed = 0usize;
    let mut skipped_unchanged = 0usize;
    let mut errors = Vec::new();
    let mut present = HashSet::new();
    let mut in_flight = tokio::task::JoinSet::new();
    let owner = owner.map(str::to_string);
    let workspace_id = workspace_id.map(str::to_string);
    let seam = state.seam().cloned();
    let mut cursor = Cursor::starting_at(resume.start);
    for file in files {
        present.insert(file.path.display().to_string());
    }
    for (index, file) in files.iter().enumerate().skip(resume.start) {
        while in_flight.len() >= crate::worker::INGEST_INFLIGHT {
            let finished = collect_folder_join(
                &mut in_flight,
                &mut ingested,
                &mut duplicate,
                &mut failed,
                &mut skipped_unchanged,
                &mut errors,
            )
            .await;
            checkpoint(
                state,
                &store,
                job_id,
                files,
                &mut cursor,
                finished,
                resume.base_processed + ingested as i64,
            )
            .await;
        }
        let ingestor = ingestor.clone();
        let store = Arc::clone(&store);
        let seam = seam.clone();
        let file = file.clone();
        let owner = owner.clone();
        let workspace_id = workspace_id.clone();
        in_flight.spawn(async move {
            let relative = file.relative_path.clone();
            let result = ingest_one_folder_file(
                &ingestor,
                store.as_ref(),
                seam.as_ref(),
                &file,
                owner.as_deref(),
                workspace_id.as_deref(),
            )
            .await;
            (index, relative, result)
        });
    }
    while !in_flight.is_empty() {
        let finished = collect_folder_join(
            &mut in_flight,
            &mut ingested,
            &mut duplicate,
            &mut failed,
            &mut skipped_unchanged,
            &mut errors,
        )
        .await;
        checkpoint(
            state,
            &store,
            job_id,
            files,
            &mut cursor,
            finished,
            resume.base_processed + ingested as i64,
        )
        .await;
    }
    let deleted = super::prune::filter_deleted_files(
        &store,
        fingerprint::missing_under_root(store.as_ref(), root, &present),
        super::prune::PruneScope {
            owner: owner.as_deref(),
            workspace_id: workspace_id.as_deref(),
        },
    )?;
    let processed =
        (resume.base_processed as usize + ingested).min(files.len().saturating_sub(failed));
    let status = if failed == 0 {
        "completed"
    } else if ingested > 0 || skipped_unchanged > 0 {
        "partial"
    } else {
        "failed"
    };
    let now = now_stamp(state);
    write_job(
        &store,
        job_id,
        status,
        files.len() as i64,
        processed as i64,
        failed as i64,
        &Value::Array(errors.clone()),
        &folder_report(files.len(), skipped_unchanged, processed, &deleted),
        &now,
    )
    .await?;
    Ok(FolderOutcome {
        ingested,
        duplicate,
        failed,
        skipped_unchanged,
        deleted,
        errors,
        status: status.to_string(),
    })
}

enum FileResult {
    Skipped,
    Ingested { duplicate: bool },
}

type FolderJoin = (usize, String, Result<FileResult, String>);

async fn checkpoint(
    state: &Arc<LocalFilesState>,
    store: &Arc<lattice_base::store::Store>,
    job_id: &str,
    files: &[ScannedFile],
    cursor: &mut Cursor,
    finished: Option<usize>,
    processed: i64,
) {
    let Some(index) = finished else {
        return;
    };
    if !cursor.complete(index) {
        return;
    }
    let position = cursor.position();
    let cursor_path = position
        .checked_sub(1)
        .and_then(|last| files.get(last))
        .map(|file| file.relative_path.clone());
    let job_id = job_id.to_string();
    let now = now_stamp(state);
    let saved = with_store(store, move |conn| {
        jobs_checkpoint::save_cursor(
            conn,
            &job_id,
            position,
            cursor_path.as_deref(),
            processed,
            &now,
        )
    })
    .await;
    if let Err(error) = saved {
        tracing::error!(%error, "how far a folder was read could not be saved");
    }
}

async fn collect_folder_join(
    in_flight: &mut tokio::task::JoinSet<FolderJoin>,
    ingested: &mut usize,
    duplicate: &mut usize,
    failed: &mut usize,
    skipped_unchanged: &mut usize,
    errors: &mut Vec<Value>,
) -> Option<usize> {
    let joined = in_flight.join_next().await?;
    let index = joined
        .as_ref()
        .ok()
        .and_then(|(index, _, result)| result.is_ok().then_some(*index));
    match joined {
        Ok((_, _, Ok(FileResult::Skipped))) => *skipped_unchanged += 1,
        Ok((_, _, Ok(FileResult::Ingested { duplicate: is_dup }))) => {
            *ingested += 1;
            if is_dup {
                *duplicate += 1;
            }
        }
        Ok((_, relative, Err(detail))) => {
            *failed += 1;
            errors.push(json!({"path": relative, "detail": detail}));
        }
        Err(error) => {
            *failed += 1;
            errors.push(json!({"path": "", "detail": error.to_string()}));
        }
    }
    index
}

pub(super) async fn resume_folder_job(
    state: &Arc<LocalFilesState>,
    graph: GraphWriter,
    job_id: &str,
    checkpoint: Checkpoint,
    claim: ActiveJob,
) -> Result<Value, String> {
    let root = std::path::PathBuf::from(&checkpoint.plan.root);
    let config = WatchConfig {
        recursive: checkpoint.plan.recursive,
        ..WatchConfig::default()
    };
    let files = walk_folder(&root, &config).map_err(|error| error.to_string())?;
    let relative: Vec<&str> = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    let start = jobs_checkpoint::resume_index(&relative, &checkpoint);
    let store = state
        .store
        .clone()
        .ok_or_else(|| "the Brain is not wired".to_string())?;
    let marked = job_id.to_string();
    let now = now_stamp(state);
    with_store(&store, move |conn| {
        jobs_checkpoint::mark_running(conn, &marked, &now)
    })
    .await?;
    let remaining = files.len().saturating_sub(start);
    let resume = Resume {
        start,
        base_processed: checkpoint.processed,
    };
    let state = Arc::clone(state);
    let job = job_id.to_string();
    let plan = checkpoint.plan;
    lattice_base::resource::tasks::spawn(
        "ingest.folder",
        lattice_base::resource::WorkClass::Background,
        async move {
            let _claim = claim;
            let _ = run_folder_items(
                &state,
                graph,
                &files,
                &job,
                &root,
                plan.owner.as_deref(),
                plan.workspace_id.as_deref(),
                resume,
            )
            .await;
        },
    );
    Ok(json!({
        "status": "resumed",
        "job_id": job_id,
        "resumed_from": start,
        "remaining": remaining,
    }))
}

async fn ingest_one_folder_file(
    ingestor: &NoteIngestor,
    store: &lattice_base::store::Store,
    seam: Option<&lattice_egress::worker::WorkerSeamClient>,
    file: &ScannedFile,
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<FileResult, String> {
    let uri = file.path.display().to_string();
    let stored = fingerprint::lookup_scoped(store, &uri, owner, workspace_id);
    if fingerprint::decide(stored.as_ref(), file, None) == SkipDecision::SkipByStamp {
        return Ok(FileResult::Skipped);
    }
    let bytes = std::fs::read(&file.path).map_err(|error| error.to_string())?;
    let sha = fingerprint::hash_bytes(&bytes);
    if stored.as_ref().is_some_and(|fp| fp.hash_matches(&sha)) {
        let restamped = fingerprint::restamp_scoped(
            ingestor.graph(),
            &uri,
            file.size,
            file.mtime,
            &sha,
            owner,
            workspace_id,
        );
        if !restamped {
            tracing::warn!("an unchanged file could not be marked as read");
        }
        return Ok(FileResult::Skipped);
    }
    let filename = Path::new(&file.relative_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.relative_path.clone());
    let enrich::FileText {
        text,
        fields: mut metadata,
        table_chunks,
        parts,
    } = enrich::file_text(seam, &filename, &bytes).await?;
    if text.trim().is_empty() {
        return Err("no readable text".into());
    }
    metadata.insert(
        "relative_path".into(),
        Value::from(file.relative_path.as_str()),
    );
    metadata.insert("path".into(), Value::from(uri.as_str()));
    metadata.insert("folder_ingest".into(), Value::Bool(true));
    metadata.insert("detected_by".into(), Value::from("lattice-ingest"));
    fingerprint::attach(&mut metadata, file.size, file.mtime, &sha);
    let note = NoteSubmission {
        title: filename,
        content: text,
        source: Some(uri),
        metadata,
        table_chunks,
        parts,
    };
    let receipt = ingestor
        .ingest_note(&note, owner, workspace_id)
        .await
        .map_err(|error| error.to_string())?;
    Ok(FileResult::Ingested {
        duplicate: receipt.duplicate,
    })
}

pub(super) fn folder_report(
    scanned: usize,
    skipped: usize,
    reingested: usize,
    deleted: &[String],
) -> Value {
    json!({
        "scanned": scanned,
        "skipped": skipped,
        "skipped_unchanged": skipped,
        "reingested": reingested,
        "ingested": reingested,
        "processed": reingested,
        "deleted": deleted,
    })
}

#[allow(clippy::too_many_arguments)]
fn folder_payload(
    path: &str,
    recursive: bool,
    background: bool,
    matched: usize,
    ingested: usize,
    duplicate: usize,
    failed: usize,
    skipped_unchanged: usize,
    deleted: Vec<String>,
    errors: Vec<Value>,
    status: &str,
    job_id: &str,
    scheduled: usize,
) -> Value {
    json!({
        "root": path,
        "recursive": recursive,
        "background": background,
        "scanned": matched,
        "matched": matched,
        "ingested": ingested,
        "reingested": ingested,
        "processed": ingested,
        "duplicate": duplicate,
        "failed": failed,
        "skipped": {
            "ignored": 0,
            "extension": 0,
            "too_large": 0,
            "hidden": 0,
            "unchanged": skipped_unchanged
        },
        "skipped_unchanged": skipped_unchanged,
        "deleted": deleted,
        "truncated": false,
        "errors": errors,
        "status": status,
        "job_id": job_id,
        "scheduled": scheduled
    })
}
