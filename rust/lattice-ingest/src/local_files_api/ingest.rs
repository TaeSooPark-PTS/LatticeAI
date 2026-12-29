use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_auth::messages::save_failed;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use super::enrich::{ExtractKind, Extractor};
use super::http::{
    detail, http_error, http_error_with, language, ok, optional, required, FieldSpec, Kind, Model,
    Query,
};
use super::jobs_store::{bridge_status, list_jobs, load_job, remaining_of, JobScope};
use super::watch_bridge::{
    disable_watch, enable_watch, ensure_poller, read_watch_file, vault_watch_on,
};
use super::LocalFilesState;

const FOLDER_REQUEST: &[FieldSpec] = &[
    required("path", Kind::Str(0)),
    optional("recursive", Kind::Bool),
    optional("background", Kind::Bool),
    optional("workspace_id", Kind::OptStr),
    optional("approved", Kind::Bool),
    optional("approval_token", Kind::OptStr),
];

const FOLDER_PRUNE_REQUEST: &[FieldSpec] = &[
    required("path", Kind::Str(0)),
    optional("workspace_id", Kind::OptStr),
    optional("confirm", Kind::Bool),
    optional("include_missing_root", Kind::Bool),
];

const OBSIDIAN_REQUEST: &[FieldSpec] = &[
    required("path", Kind::Str(0)),
    optional("workspace_id", Kind::OptStr),
    optional("dry_run", Kind::Bool),
    optional("approved", Kind::Bool),
    optional("approval_token", Kind::OptStr),
];

const INTEROP_REQUEST: &[FieldSpec] = &[
    required("source", Kind::Str(0)),
    required("path", Kind::Str(0)),
    optional("workspace_id", Kind::OptStr),
    optional("dry_run", Kind::Bool),
    optional("max_commits", Kind::Int),
    optional("approved", Kind::Bool),
    optional("approval_token", Kind::OptStr),
];

const WATCH_ENABLE_REQUEST: &[FieldSpec] = &[
    required("path", Kind::Str(0)),
    optional("recursive", Kind::Bool),
    optional("workspace_id", Kind::OptStr),
    optional("kind", Kind::OptStr),
    optional("approved", Kind::Bool),
    optional("approval_token", Kind::OptStr),
];

pub(super) async fn jobs(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let scope = match JobScope::resolve(&state, &headers) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let limit = match Query::parse(raw.as_deref()).int_or("limit", 20) {
        Ok(limit) => limit.clamp(1, 100),
        Err(refusal) => return refusal,
    };
    let store = state.store.clone().expect("require_graph");
    match store.read(move |conn| list_jobs(conn, limit, &scope)).await {
        Ok(jobs) => {
            let mut payload = OrderedMap::new();
            payload.insert("jobs", Value::Array(jobs));
            ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
        }
        Err(_) => {
            let mut payload = OrderedMap::new();
            payload.insert("jobs", json!([]));
            ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
        }
    }
}

pub(super) async fn job_detail(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
) -> Response {
    let scope = match JobScope::resolve(&state, &headers) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    let store = match state.require_graph(lang) {
        Ok(store) => store.clone(),
        Err(refusal) => return refusal,
    };
    match store
        .read(move |conn| load_job(conn, &job_id, &scope))
        .await
    {
        Ok(Some(job)) => ok(&job),
        Ok(None) => http_error(404, "ingestion.job_not_found", lang),
        Err(_) => http_error(404, "ingestion.job_not_found", lang),
    }
}

pub(super) async fn job_resume(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    AxumPath(job_id): AxumPath<String>,
) -> Response {
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    let store = match state.require_graph(lang) {
        Ok(store) => store.clone(),
        Err(refusal) => return refusal,
    };
    let scope = match JobScope::resolve(&state, &headers) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let id = job_id.clone();
    let loaded = store
        .read(move |conn| {
            let job = load_job(conn, &id, &scope)?;
            let checkpoint = match job {
                Some(_) => super::jobs_checkpoint::load_checkpoint(conn, &id).unwrap_or(None),
                None => None,
            };
            Ok((job, checkpoint))
        })
        .await;
    let (job, checkpoint) = match loaded {
        Ok((Some(job), checkpoint)) => (job, checkpoint),
        Ok((None, _)) | Err(_) => return http_error(404, "ingestion.job_not_found", lang),
    };
    let reply = |status: &str, extra: &[(&'static str, Value)], job: Value| {
        let mut payload = OrderedMap::new();
        payload.insert("status", json!(status));
        payload.insert("job_id", json!(job_id));
        for (key, value) in extra {
            payload.insert(*key, value.clone());
        }
        payload.insert("job", job);
        ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
    };
    let status = job.get("status").and_then(Value::as_str).unwrap_or("");
    if status == "running" && state.active_jobs().contains(&job_id) {
        return reply("already_running", &[], job);
    }
    let remaining = remaining_of(&job);
    if status == "completed" {
        return reply("nothing_to_resume", &[("remaining", json!(remaining))], job);
    }
    let Some(checkpoint) = checkpoint else {
        return reply(
            "not_resumable",
            &[
                ("remaining", json!(remaining)),
                ("reason", json!("the job has no page checkpoint")),
            ],
            job,
        );
    };
    let caller = if user.is_empty() { None } else { Some(user) };
    if checkpoint.plan.owner != caller {
        return http_error(404, "ingestion.job_not_found", lang);
    }
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    let Some(claim) = state.active_jobs().claim(&job_id) else {
        return reply("already_running", &[], job);
    };
    match super::folder::resume_folder_job(&state, graph, &job_id, checkpoint, claim).await {
        Ok(value) => ok(&value),
        Err(message) => detail(400, &message),
    }
}

pub(super) async fn folder(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, FOLDER_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let path = model.str("path").trim().to_string();
    if path.is_empty() {
        return http_error(400, "common.path_required", lang);
    }
    if !model.bool("approved", false) {
        return ok(&state.permissions.probe(&path, "read", &user, ""));
    }
    if let Err(refusal) = state.permissions.require(
        model.get("approval_token").and_then(Value::as_str),
        &path,
        "read",
        &user,
        "",
    ) {
        return refusal;
    }
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    let recursive = model.bool("recursive", true);
    let background = model.bool("background", false);
    let workspace_id = match state.watch_workspace(
        &headers,
        model.get("workspace_id").and_then(Value::as_str),
        &user,
    ) {
        Ok(workspace) => workspace.filter(|id| id != "personal"),
        Err(refusal) => return refusal,
    };
    let owner = if user.is_empty() { None } else { Some(user) };
    match super::folder::ingest_folder_native(
        &state,
        graph,
        &path,
        recursive,
        background,
        owner.as_deref(),
        workspace_id.as_deref(),
    )
    .await
    {
        Ok(value) => ok(&value),
        Err(message) => detail(400, &message),
    }
}

pub(super) async fn folder_prune(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, FOLDER_PRUNE_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let path = model.str("path").trim().to_string();
    if path.is_empty() {
        return http_error(400, "common.path_required", lang);
    }
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    let confirm = model.bool("confirm", false);
    let workspace_id = match state.watch_workspace(
        &headers,
        model.get("workspace_id").and_then(Value::as_str),
        &user,
    ) {
        Ok(workspace) => workspace.filter(|id| id != "personal"),
        Err(refusal) => return refusal,
    };
    let scope = super::prune::PruneScope {
        owner: (!user.is_empty()).then_some(user.as_str()),
        workspace_id: workspace_id.as_deref(),
    };
    match super::prune::prune_with_options(
        &graph,
        std::path::Path::new(&path),
        confirm,
        scope,
        model.bool("include_missing_root", false),
    ) {
        Ok(value) => ok(&value),
        Err(message) => detail(400, &message),
    }
}

pub(super) async fn obsidian(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, OBSIDIAN_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let user = match state.require_local_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let path = model.str("path").trim().to_string();
    if path.is_empty() {
        return http_error(400, "ingestion.vault_path_required", lang);
    }
    if !model.bool("approved", false) {
        return ok(&state.permissions.probe(&path, "read", &user, ""));
    }
    if let Err(refusal) = state.permissions.require(
        model.get("approval_token").and_then(Value::as_str),
        &path,
        "read",
        &user,
        "",
    ) {
        return refusal;
    }
    let dry_run = model.bool("dry_run", false);
    let workspace_id = match state.watch_workspace(
        &headers,
        model.get("workspace_id").and_then(Value::as_str),
        &user,
    ) {
        Ok(workspace) => workspace.filter(|id| id != "personal"),
        Err(refusal) => return refusal,
    };
    let owner = if user.is_empty() { None } else { Some(user) };
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    match super::interop::ingest_obsidian_native(
        &state,
        graph,
        &path,
        dry_run,
        owner.as_deref(),
        workspace_id.as_deref(),
    )
    .await
    {
        Ok(value) => ok(&value),
        Err(message) => detail(400, &message),
    }
}

pub(super) async fn interop_status(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.require_user(&headers) {
        return refusal;
    }
    ok(&bridge_status())
}

pub(super) async fn interop_ingest(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, INTEROP_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let user = match state.require_local_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let path = model.str("path").trim().to_string();
    if path.is_empty() {
        return http_error(400, "ingestion.interop_path_required", lang);
    }
    let source = model.str("source");
    let limit = match model.get("max_commits").and_then(Value::as_i64) {
        Some(value) if source == "git" && !(1..=1000).contains(&value) => {
            return detail(400, "max_commits must be between 1 and 1000")
        }
        Some(value) => value,
        None => 100,
    };
    if !matches!(source, "notion" | "git" | "mail") {
        return http_error_with(
            400,
            "ingestion.interop_unknown_source",
            lang,
            &[("source", source)],
        );
    }
    if !model.bool("approved", false) {
        return ok(&state.permissions.probe(&path, "read", &user, ""));
    }
    if let Err(refusal) = state.permissions.require(
        model.get("approval_token").and_then(Value::as_str),
        &path,
        "read",
        &user,
        "",
    ) {
        return refusal;
    }
    let dry_run = model.bool("dry_run", false);
    let workspace_id = match state.watch_workspace(
        &headers,
        model.get("workspace_id").and_then(Value::as_str),
        &user,
    ) {
        Ok(workspace) => workspace.filter(|id| id != "personal"),
        Err(refusal) => return refusal,
    };
    let owner = if user.is_empty() { None } else { Some(user) };
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    match super::interop::ingest_interop_native(
        &state,
        graph,
        source,
        &path,
        super::interop::ImportOptions {
            dry_run,
            max_commits: limit,
        },
        owner.as_deref(),
        workspace_id.as_deref(),
    )
    .await
    {
        Ok(value) => ok(&value),
        Err(message) => detail(400, &message),
    }
}

pub(super) async fn watch_status(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
) -> Response {
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let workspace = match state.watch_workspace(&headers, None, &user) {
        Ok(workspace) => workspace,
        Err(refusal) => return refusal,
    };
    let scope = workspace.as_deref().unwrap_or("personal");
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    ok(&read_watch_file(state.config.data_dir(), &user, scope))
}

pub(super) async fn watch_enable(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, WATCH_ENABLE_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let user = match state.require_local_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let path = model.str("path").trim().to_string();
    if path.is_empty() {
        return http_error(400, "common.path_required", lang);
    }
    if !model.bool("approved", false) {
        return ok(&state.permissions.probe(&path, "read", &user, ""));
    }
    if let Err(refusal) = state.permissions.require(
        model.get("approval_token").and_then(Value::as_str),
        &path,
        "read",
        &user,
        "",
    ) {
        return refusal;
    }
    let kind = model
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("folder");
    if kind == "vault" && !vault_watch_on() {
        return detail(
            403,
            "vault watch is off by default; turn it on to let an external vault re-sync in the background (LATTICEAI_VAULT_WATCH)",
        );
    }
    let workspace_id = match state.watch_workspace(
        &headers,
        model.get("workspace_id").and_then(Value::as_str),
        &user,
    ) {
        Ok(workspace) => workspace,
        Err(refusal) => return refusal,
    };
    let enabled = enable_watch(
        &state,
        &path,
        kind,
        model.bool("recursive", true),
        &user,
        workspace_id.as_deref(),
    );
    if enabled["status"] != "ok" {
        return save_failed(&enabled["detail"], &headers);
    }
    ensure_poller(&state);
    ok(&enabled)
}

pub(super) async fn watch_disable(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let workspace = match state.watch_workspace(&headers, None, &user) {
        Ok(workspace) => workspace,
        Err(refusal) => return refusal,
    };
    let scope = workspace.as_deref().unwrap_or("personal");
    let lang = language(&headers);
    if let Err(refusal) = state.require_graph(lang) {
        return refusal;
    }
    let query = Query::parse(raw.as_deref());
    let watch_id = query.raw("watch_id").unwrap_or("").to_string();
    let path = query.raw("path").unwrap_or("").to_string();
    if watch_id.is_empty() && path.is_empty() {
        return http_error(400, "ingestion.watch_selector_required", lang);
    }
    match disable_watch(
        state.config.data_dir(),
        &watch_id,
        &path,
        Some((&user, scope)),
    ) {
        Ok(Some(result)) => ok(&result),
        Ok(None) => http_error(404, "ingestion.watch_not_found", lang),
        Err(error) => save_failed(&error, &headers),
    }
}

pub(super) async fn upload_document(
    State(state): State<Arc<LocalFilesState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match state.require_user(&headers) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let workspace_id = match state.watch_workspace(&headers, None, &user) {
        Ok(scope) => scope.filter(|id| id != "personal"),
        Err(refusal) => return refusal,
    };
    let owner = Some(user).filter(|email| !email.is_empty());
    let lang = language(&headers);
    let Some(graph) = state.graph().cloned() else {
        return http_error(503, "capture.ingestion_disabled", lang);
    };
    let (filename, bytes, upload_visibility) =
        super::enrich::unwrap_upload_with_visibility(&headers, &body);
    let mime = super::enrich::mime_hint(&filename);
    let needs_parse = super::enrich::needs_parse(&filename, &bytes);
    let document = if needs_parse {
        match super::enrich::parse_document(state.seam(), &filename, &bytes).await {
            Ok(parsed) => parsed,
            Err(error) => {
                let status = if matches!(error, lattice_ingest_pipeline::parse::ParseError::Limit) {
                    413
                } else {
                    422
                };
                return http_error_with(
                    status,
                    "worker_compute.parse_failed",
                    lang,
                    &[("reason", &error.to_string())],
                );
            }
        }
    } else {
        None
    };
    let (mut parsed, tables) = match document {
        Some(document) => (
            Some(document.fields),
            (document.blocks, document.table_issues),
        ),
        None => (None, (Vec::new(), Vec::new())),
    };
    if let Some(recognize) = state.scan_recognizer {
        super::scans::enrich(&mut parsed, &bytes, recognize).await;
    }
    let parse_failed = needs_parse && parsed.is_none();
    let text = if needs_parse {
        parsed
            .as_ref()
            .map(super::enrich::parsed_text)
            .unwrap_or_default()
    } else {
        lattice_text::legacy::readable_text(&bytes).unwrap_or_default()
    };
    let extract_text = if text.trim().is_empty() {
        String::new()
    } else {
        format!("{filename}\n{text}")
    };
    let extracted = Extractor::new(state.seam())
        .extract(&extract_text, ExtractKind::Document)
        .await;
    let doc_embed = if extract_text.trim().is_empty() {
        None
    } else {
        Some(
            super::enrich::embed_texts_with_contract(
                state.text_models(),
                std::slice::from_ref(&extract_text),
            )
            .await,
        )
    };
    let embedding = super::enrich::first_vector_from_batch(
        doc_embed
            .as_ref()
            .and_then(super::enrich::SeamEmbedOutcome::batch),
    );
    let mut extracted_map = serde_json::Map::new();
    extracted.record(&mut extracted_map);
    let extracted = extracted.reply;
    if !text.is_empty() {
        extracted_map.insert("content".into(), json!(text));
    }
    if let Some(parsed) = parsed {
        for (key, value) in parsed {
            if key != "content" && key != "filename" {
                extracted_map.entry(key).or_insert(value);
            }
        }
    }
    let parts = super::enrich::document_parts(&filename, &bytes, &text, &tables.0).await;
    let mut structure_plan =
        lattice_ingest_pipeline::document_structure::extract_document_structure(
            &filename,
            mime.as_deref().unwrap_or(""),
            &text,
            &extracted_map,
            state.ocr_provider(),
        );
    if !tables.0.is_empty() || !tables.1.is_empty() {
        structure_plan.adopt_tables(&tables.0, &tables.1);
    }
    if let Some(audit) = &parts.sheet_audit {
        structure_plan
            .structure
            .insert("sheet_audit".into(), audit.clone());
    }
    let mut receipt = serde_json::Map::new();
    for key in [
        "sheet_audit",
        "truncated",
        "char_limit",
        "extraction",
        "ocr_pending_pages",
        "section_count",
        "page_count",
        "table_count",
        "table_issues",
        "expanded_bytes",
    ] {
        if let Some(value) = structure_plan.structure.get(key) {
            receipt.insert(key.into(), value.clone());
        }
    }
    receipt.insert("parse_failed".into(), json!(parse_failed));
    let chunk_set = lattice_ingest_pipeline::chunk_pieces::chunk_set_for(
        &text,
        &filename,
        mime.as_deref().unwrap_or(""),
        &filename,
    );
    let parents = chunk_set.parents;
    let mut chunks = chunk_set.children;
    chunks.extend(structure_plan.table_chunks.clone());
    let chunk_texts: Vec<String> = lattice_ingest_pipeline::chunk_pieces::embedding_inputs(&chunks);
    let chunk_embed = if chunk_texts.is_empty() {
        None
    } else {
        Some(super::enrich::embed_texts_with_contract(state.text_models(), &chunk_texts).await)
    };
    chunks = super::enrich::attach_chunk_embeddings_from_batch(
        chunks,
        chunk_embed
            .as_ref()
            .and_then(super::enrich::SeamEmbedOutcome::batch),
        true,
    );
    let tmp = match stage_upload(&bytes) {
        Ok(file) => file,
        Err(error) => return detail(500, &error.to_string()),
    };
    let has_supplied_vectors =
        embedding.is_some() || chunks.iter().any(|piece| piece.embedding.is_some());
    let incoming_contract = chunk_embed
        .as_ref()
        .and_then(super::enrich::SeamEmbedOutcome::contract)
        .or_else(|| {
            doc_embed
                .as_ref()
                .and_then(super::enrich::SeamEmbedOutcome::contract)
        })
        .cloned();
    let chunks_for_overlay = chunks.clone();
    let (overlay_owner, overlay_workspace) = (owner.clone(), workspace_id.clone());
    let overlay_visibility = upload_visibility.clone();
    let request = lattice_store_api::graph::IngestFileRequest {
        path: tmp.path().to_path_buf(),
        source_uri: Some(lattice_graph_store::graph_write::identity::upload_source_uri(&filename)),
        original_filename: Some(filename.clone()),
        owner,
        workspace_id,
        visibility: upload_visibility,
        mime_type: mime,
        extracted: extracted_map,
        structure: structure_plan.structure.clone(),
        structure_nodes: structure_plan.structure_nodes.clone(),
        chunks,
        parents,
        concepts: extracted.concepts,
        triples: extracted.triples,
        semantic: extracted.semantic,
        embedding,
        ..Default::default()
    };
    let (outcome, reindex_required, active_contract, overlay_warning, stored_parts) =
        match tokio::task::spawn_blocking(move || {
            let _upload=tmp;
            let prior_contract = graph.current_index_contract().ok().flatten();
            let reindex = prior_contract
                .as_ref()
                .zip(incoming_contract.as_ref())
                .is_some_and(|(prev, next)| !prev.is_compatible_with(next));
            let outcome = graph.ingest_file_superseding(&request)?;
            let overlay_warning =
                match lattice_ingest_pipeline::document_structure::persist_structure_and_multimodal_overlay(
                    &graph,
                    &outcome.node_id,
                    &chunks_for_overlay,
                    &outcome.chunk_ids,
                    &structure_plan,
                    lattice_ingest_pipeline::sections::OverlayScope::new(
                        overlay_owner.as_deref(),
                        overlay_workspace.as_deref(),
                    )
                    .with_visibility(overlay_visibility.as_deref()),
                ) {
                    Ok(_) => None,
                    Err(err) => {
                        tracing::warn!(
                            "structure overlay persist failed for {}: {err}",
                            outcome.node_id
                        );
                        Some(err.to_string())
                    }
                };
            let stored_parts = lattice_ingest_pipeline::parts::store(
                &graph,
                &outcome.node_id,
                &filename,
                &text,
                &parts,
                lattice_ingest_pipeline::sections::OverlayScope::new(
                    overlay_owner.as_deref(),
                    overlay_workspace.as_deref(),
                )
                .with_visibility(overlay_visibility.as_deref()),
            )
            .map_err(|error| {
                tracing::warn!("document parts were not stored for {}: {error}", outcome.node_id);
                error.to_string()
            });
            let active = graph
                .current_index_contract()
                .ok()
                .flatten()
                .or(incoming_contract);
            Ok::<_, lattice_base::store::CoreError>((
                outcome,
                reindex,
                active,
                overlay_warning,
                stored_parts,
            ))
        })
        .await
        {
            Ok(Ok(res)) => res,
            Ok(Err(error)) => {
                return detail(500, &error.to_string());
            }
            Err(error) => {
                return detail(500, &error.to_string());
            }
        };
    let telemetry = super::enrich::build_enrichment_telemetry(
        parse_failed,
        doc_embed.as_ref(),
        chunk_embed.as_ref(),
        reindex_required,
        has_supplied_vectors || !parse_failed,
        active_contract,
    );
    let mut payload = outcome.to_json();
    if let Some(object) = payload.as_object_mut() {
        telemetry.apply_to_json(object);
        object.extend(receipt);
        match stored_parts {
            Ok(stored) => {
                if let Some(counts) = stored.as_json() {
                    object.insert("document_parts".into(), counts);
                }
            }
            Err(error) => {
                object.insert("document_parts_warning".into(), json!(error));
            }
        }
        if let Some(warning) = overlay_warning {
            object.insert("structure_overlay_warning".into(), json!(warning));
        }
    }
    ok(&payload)
}

fn stage_upload(bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix("lattice-upload-")
        .tempfile()?;
    file.write_all(bytes)?;
    Ok(file)
}

#[cfg(test)]
mod upload_tests {
    #[test]
    fn staged_upload_is_private_and_removed_on_drop() {
        let staged = super::stage_upload(b"confidential").unwrap();
        let path = std::convert::AsRef::<std::path::Path>::as_ref(&staged).to_owned();
        let metadata = path.metadata().unwrap();
        drop(staged);
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
            panic!("staged upload leaked");
        }
        assert_eq!(metadata.len(), 12);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }
    }
}
