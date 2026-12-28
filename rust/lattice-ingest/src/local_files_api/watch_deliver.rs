use std::path::Path;

use lattice_egress::worker::WorkerSeamClient;

use crate::local_files_api::enrich;
use crate::worker::{NoteIngestor, NoteSubmission};
use lattice_ingest_pipeline::incremental_sync::{
    commit_incremental_sync, plan_incremental_sync, IncrementalSyncRequest,
};

pub(super) enum Delivered {
    Ingested,
    Skipped,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn deliver(
    ingestor: &NoteIngestor,
    store: Option<&lattice_base::store::Store>,
    seam: Option<&WorkerSeamClient>,
    root: &Path,
    relative_path: &str,
    watch_id: &str,
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<Delivered, String> {
    let absolute = root.join(relative_path);
    let uri = absolute.display().to_string();
    let metadata = std::fs::metadata(&absolute).map_err(|error| error.to_string())?;
    let size = metadata.len();
    let mtime = lattice_base::pystr::round3(mtime_seconds(&metadata));
    let stored = store.and_then(|store| {
        lattice_ingest_pipeline::fingerprint::lookup_scoped(store, &uri, owner, workspace_id)
    });
    if let Some(fp) = stored.as_ref() {
        if fp.stamp_matches(size, mtime) {
            return Ok(Delivered::Skipped);
        }
    }
    let bytes =
        lattice_ingest_pipeline::watch::read_watched(root, relative_path, &Default::default())
            .map_err(|error| error.to_string())?;
    let sha = lattice_ingest_pipeline::fingerprint::hash_bytes(&bytes);
    if let Some(fp) = stored.as_ref() {
        if fp.hash_matches(&sha) {
            let _ = lattice_ingest_pipeline::fingerprint::restamp_scoped(
                ingestor.graph(),
                &uri,
                size,
                mtime,
                &sha,
                owner,
                workspace_id,
            );
            return Ok(Delivered::Skipped);
        }
    }
    let filename = Path::new(relative_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| relative_path.to_string());
    let parsed = enrich::file_text(seam, &filename, &bytes).await?;
    drop(bytes);
    if parsed.text.trim().is_empty() {
        return Err("no readable text".into());
    }
    let mut note =
        NoteSubmission::from_watched_file(root, relative_path, &parsed.text, Some(watch_id));
    note.metadata.extend(parsed.fields);
    note.table_chunks = parsed.table_chunks;
    note.parts = parsed.parts;
    lattice_ingest_pipeline::fingerprint::attach(&mut note.metadata, size, mtime, &sha);
    if stored.is_some()
        && try_incremental_sync_async(ingestor, &note, &uri, None, owner, workspace_id).await
    {
        return Ok(Delivered::Ingested);
    }
    ingestor
        .ingest_note(&note, owner, workspace_id)
        .await
        .map(|_| Delivered::Ingested)
        .map_err(|error| error.to_string())
}

pub(super) async fn deliver_moved_file(
    ingestor: &NoteIngestor,
    seam: Option<&WorkerSeamClient>,
    root: &Path,
    relative: &str,
    from_relative: &str,
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> Result<Delivered, String> {
    let target = root.join(relative);
    let bytes = lattice_ingest_pipeline::watch::read_watched(root, relative, &Default::default())
        .map_err(|e| e.to_string())?;
    let filename = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(relative);
    let sha = lattice_ingest_pipeline::fingerprint::hash_bytes(&bytes);
    let parsed = enrich::file_text(seam, filename, &bytes).await?;
    drop(bytes);
    if parsed.text.trim().is_empty() {
        return Err("no readable text".into());
    }
    let uri = target.display().to_string();
    let from_uri = root.join(from_relative).display().to_string();
    let mut note = NoteSubmission::from_watched_file(root, relative, &parsed.text, None);
    note.metadata.extend(parsed.fields);
    note.table_chunks = parsed.table_chunks;
    note.parts = parsed.parts;
    note.metadata
        .insert("moved_from_uri".to_string(), serde_json::json!(from_uri));
    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    lattice_ingest_pipeline::fingerprint::attach(&mut note.metadata, meta.len(), mtime, &sha);
    if try_incremental_sync_async(ingestor, &note, &uri, Some(&from_uri), owner, workspace_id).await
    {
        return Ok(Delivered::Ingested);
    }
    ingestor
        .ingest_note(&note, owner, workspace_id)
        .await
        .map(|_| Delivered::Ingested)
        .map_err(|error| error.to_string())
}

async fn try_incremental_sync_async(
    ingestor: &NoteIngestor,
    note: &NoteSubmission,
    uri: &str,
    moved_from_uri: Option<&str>,
    owner: Option<&str>,
    workspace_id: Option<&str>,
) -> bool {
    let Ok(Some(contract)) = ingestor.graph().current_index_contract() else {
        return false;
    };
    let sync_req = IncrementalSyncRequest {
        title: note.title.clone(),
        text: note.content.clone(),
        source_uri: uri.to_string(),
        moved_from_uri: moved_from_uri.map(str::to_string),
        workspace_id: workspace_id.map(str::to_string),
        owner: owner.map(str::to_string),
        modified_at: None,
        metadata: note.metadata.clone(),
        table_chunks: note.table_chunks.clone(),
        parts: note.parts.clone(),
    };
    let graph = ingestor.graph().clone();
    let plan_contract = contract.clone();
    let Ok(Ok(plan)) = tokio::task::spawn_blocking(move || {
        plan_incremental_sync(&graph, &sync_req, &plan_contract)
    })
    .await
    else {
        return false;
    };

    let texts = plan.texts_to_embed().to_vec();
    let computed = if texts.is_empty() {
        None
    } else if contract.is_semantic() {
        let outcome = enrich::embed_texts_with_contract(ingestor.text_models(), &texts).await;
        let Some(batch) = outcome.batch() else {
            return false;
        };
        if batch.rows.len() != texts.len()
            || batch.contract.dimension != contract.dimension
            || batch.contract.model_id != contract.model_id
        {
            return false;
        }
        Some(batch.rows.clone())
    } else {
        let local_model = lattice_base::embeddings::LocalEmbeddingModel::new(contract.dimension);
        Some(texts.iter().map(|t| local_model.embed(t)).collect())
    };

    let graph = ingestor.graph().clone();
    let commit_contract = contract.clone();
    matches!(
        tokio::task::spawn_blocking(move || {
            commit_incremental_sync(&graph, plan, &commit_contract, computed)
        })
        .await,
        Ok(Ok(_))
    )
}

fn mtime_seconds(metadata: &std::fs::Metadata) -> f64 {
    use std::time::UNIX_EPOCH;
    let Ok(modified) = metadata.modified() else {
        return 0.0;
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs_f64(),
        Err(error) => -error.duration().as_secs_f64(),
    }
}
