use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use lattice_graph_store::graph_write::chunk_parents::export_chunk_parents;
use lattice_knowledge::archive_limits::{
    check_size, copy_bounded, ArchiveBudget, MAX_ENTRY_BYTES, MAX_METADATA_BYTES,
};
use lattice_vault::files;
use rusqlite::Connection;
use serde_json::{json, Value};

use lattice_auth::http_reply;
use lattice_auth::http_reply::{detail, json_ok, parse_json_object};
use lattice_auth::messages::save_failed;

use super::archive::ArchiveMode;
use super::archive_restore::PreparedRestore;
use super::bounded_io::{archive_job, destination, open_archive, read_entry, unique_stamp};
use super::crypto::{sha256_hex, validate_archive_entry_name, validate_zip_entries};
use super::status::{graph_refusal, schema_versions};
use super::*;

const SNAPSHOT_KIND: &str = "vacuum-into";
pub(super) const BLOBS_PREFIX: &str = "knowledge_graph_blobs/";

fn export_artifact(state: &PortabilityState) -> OrderedMap {
    let (nodes, edges, chunks) = export_rows(&state.config.graph_db_path());
    let parents = export_parents(&state.config.graph_db_path());
    let mut header = schema_versions();
    header.insert("format", json!(FORMAT));
    let mut ordered = OrderedMap::new();
    ordered.insert("format", json!(FORMAT));
    ordered.insert("format_version", json!(FORMAT_VERSION));
    for (k, v) in schema_versions().iter() {
        ordered.insert(k, v.clone());
    }
    ordered.insert("exported_at", json!(http_reply::now_iso_utc()));
    ordered.insert("workspace_id", Value::Null);
    ordered.insert("include_legacy_global", json!(false));
    let mut counts = OrderedMap::new();
    counts.insert("nodes", json!(nodes.len()));
    counts.insert("edges", json!(edges.len()));
    counts.insert("chunks", json!(chunks.len()));
    counts.insert("knowledge_sources", json!(0));
    counts.insert("provenance", json!(0));
    if !parents.is_empty() {
        counts.insert("chunk_parents", json!(parents.len()));
    }
    ordered.insert("counts", json!(counts));
    let mut artifact = OrderedMap::new();
    artifact.insert("header", json!(ordered));
    artifact.insert("nodes", json!(nodes));
    artifact.insert("edges", json!(edges));
    artifact.insert("chunks", json!(chunks));
    artifact.insert("knowledge_sources", json!([]));
    artifact.insert("provenance", json!([]));
    if !parents.is_empty() {
        artifact.insert("chunk_parents", json!(parents));
    }
    let mut sig = OrderedMap::new();
    sig.insert("algorithm", json!("ed25519"));
    sig.insert("public_key", json!(state.identity.public_key_b64()));
    sig.insert("fingerprint", json!(state.identity.fingerprint()));
    sig.insert("signature", json!(state.identity.sign(b"header")));
    artifact.insert("signature", json!(sig));
    artifact
}

pub(super) fn export_parents(path: &Path) -> Vec<Value> {
    if !path.exists() {
        return Vec::new();
    }
    lattice_base::store::open_read_only(path)
        .ok()
        .and_then(|conn| export_chunk_parents(&conn).ok())
        .unwrap_or_default()
}

fn export_rows(path: &Path) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    if !path.exists() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let Ok(conn) = lattice_base::store::open_read_only(path) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    (
        query_values(
            &conn,
            "SELECT id, type, title, summary, metadata_json, raw_json, created_at, updated_at FROM nodes",
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "type": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2).unwrap_or_default(),
                    "summary": row.get::<_, String>(3).unwrap_or_default(),
                    "metadata_json": row.get::<_, String>(4).unwrap_or_default(),
                    "raw_json": row.get::<_, String>(5).unwrap_or_default(),
                    "created_at": row.get::<_, String>(6).unwrap_or_default(),
                    "updated_at": row.get::<_, String>(7).unwrap_or_default(),
                }))
            },
        ),
        query_values(
            &conn,
            "SELECT id, from_node, to_node, type, weight, metadata_json, created_at FROM edges",
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "from_node": row.get::<_, String>(1).unwrap_or_default(),
                    "to_node": row.get::<_, String>(2).unwrap_or_default(),
                    "type": row.get::<_, String>(3).unwrap_or_default(),
                    "weight": row.get::<_, f64>(4).unwrap_or(1.0),
                    "metadata_json": row.get::<_, String>(5).unwrap_or_default(),
                    "created_at": row.get::<_, String>(6).unwrap_or_default(),
                }))
            },
        ),
        query_values(
            &conn,
            "SELECT id, source_node, text, metadata_json, created_at FROM chunks",
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "source_node": row.get::<_, String>(1).unwrap_or_default(),
                    "text": row.get::<_, String>(2).unwrap_or_default(),
                    "metadata_json": row.get::<_, String>(3).unwrap_or_default(),
                    "created_at": row.get::<_, String>(4).unwrap_or_default(),
                }))
            },
        ),
    )
}

pub(super) fn query_values(
    conn: &Connection,
    sql: &str,
    map: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<Value>,
) -> Vec<Value> {
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], map) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub(super) fn table_count(conn: &Connection, table: &str) -> u64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get::<_, i64>(0)
    })
    .map(|n| n as u64)
    .unwrap_or(0)
}

pub(super) fn snapshot_counts(path: &Path) -> (u64, u64, u64) {
    let Ok(conn) = lattice_base::store::open_read_only(path) else {
        return (0, 0, 0);
    };
    (
        table_count(&conn, "nodes"),
        table_count(&conn, "edges"),
        table_count(&conn, "chunks"),
    )
}

pub(crate) async fn export_graph(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    json_ok(export_artifact(&state))
}

pub(crate) async fn export_graph_file(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let artifact = export_artifact(&state);
    let dir = state.exports_dir();
    let path = dir.join(format!("kg-export-{}.json", unique_stamp()));
    let text = match serde_json::to_string_pretty(&artifact) {
        Ok(text) => text,
        Err(error) => return save_failed(&error, &headers),
    };
    if let Err(error) = lattice_auth::atomic::try_write_text(&path, &text) {
        return save_failed(&error, &headers);
    }
    let mut map = OrderedMap::new();
    map.insert("path", json!(path.to_string_lossy().to_string()));
    map.insert(
        "header",
        artifact.get("header").cloned().unwrap_or(json!({})),
    );
    map.insert("bytes", json!(text.len()));
    json_ok(map)
}

pub(crate) async fn import_graph(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let object = match parse_json_object(&body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let artifact = object.get("artifact").cloned().unwrap_or(json!({}));
    if !artifact.is_object() || artifact.get("nodes").is_none() {
        return detail(
            axum::http::StatusCode::BAD_REQUEST,
            "Invalid Knowledge Graph export artifact.",
        );
    }
    let mode = object
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("merge");
    let dry_run = object
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(graph) = state.graph.clone() {
        let request = lattice_store_api::graph::ImportRequest {
            data: artifact.as_object().cloned().unwrap_or_default(),
            mode: mode.to_string(),
            dry_run,
        };
        match tokio::task::spawn_blocking(move || graph.import_graph_data(&request)).await {
            Ok(Ok(outcome)) => json_ok(outcome.to_json()),
            Ok(Err(err)) => detail(axum::http::StatusCode::BAD_REQUEST, &err.to_string()),
            Err(err) => detail(axum::http::StatusCode::BAD_GATEWAY, &err.to_string()),
        }
    } else {
        detail(
            axum::http::StatusCode::BAD_REQUEST,
            "Invalid Knowledge Graph export artifact.",
        )
    }
}

pub(crate) async fn backup_graph(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let dest = if body.is_empty() {
        None
    } else {
        parse_json_object(&body)
            .ok()
            .and_then(|o| o.get("path").and_then(Value::as_str).map(str::to_string))
    };
    archive_job(move || {
        let work = || {
            let dir =
                tempfile::tempdir_in(state.config.data_dir()).map_err(|err| err.to_string())?;
            let snapshot = dir.path().join("snapshot.sqlite");
            let live = state.config.graph_db_path();
            let written = snapshot_live_db(&live, &snapshot)?;
            write_backup_snapshot(
                &state,
                dest.as_deref(),
                written.then_some(snapshot.as_path()),
                "kg-backup",
            )
        };
        let result = if let Some(graph) = &state.graph {
            graph
                .store()
                .with_maintenance(work)
                .map_err(|err| err.to_string())
                .and_then(|result| result)
        } else {
            work()
        };
        match result {
            Ok(map) => json_ok(map),
            Err(message) => detail(axum::http::StatusCode::BAD_REQUEST, &message),
        }
    })
    .await
}

pub(super) fn write_backup_snapshot(
    state: &PortabilityState,
    dest: Option<&str>,
    snapshot: Option<&Path>,
    prefix: &str,
) -> Result<OrderedMap, String> {
    let default = state
        .exports_dir()
        .join(format!("{prefix}-{}.zip", unique_stamp()));
    let dest = destination(state, dest.map(Path::new).unwrap_or(&default))?;
    let blobs = blobs_dir(state);
    let parent = dest
        .parent()
        .ok_or("Missing backup destination directory.")?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
    let stored = files::Writer::new(&dest, file.as_file_mut()).map_err(|err| err.to_string())?;
    let mut zip = zip::ZipWriter::new_stream(stored);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut db_sha = String::new();
    let mut budget = if prefix == "kg-pre-restore" {
        ArchiveBudget::with_limits(65_536, 2 * 1024 * 1024 * 1024, 4 * 1024 * 1024 * 1024)
    } else {
        ArchiveBudget::default()
    };
    if let Some(snapshot) = snapshot {
        db_sha = add_database_to_zip(
            &mut zip,
            options,
            snapshot,
            "knowledge_graph.sqlite",
            &mut budget,
        )?;
    }
    let blob_count = if blobs.is_dir() {
        add_dir_to_zip(
            &mut zip,
            options,
            &blobs,
            "knowledge_graph_blobs",
            &mut budget,
        )?
    } else {
        0
    };
    let has_blobs = blob_count > 0;
    let (nodes, edges, chunks) = snapshot.map(snapshot_counts).unwrap_or_default();
    let mut manifest = schema_versions();
    manifest.insert("format", json!("latticeai.kg.backup"));
    manifest.insert("format_version", json!(FORMAT_VERSION));
    manifest.insert("created_at", json!(http_reply::now_iso_utc()));
    manifest.insert("db_sha256", json!(db_sha));
    manifest.insert("has_blobs", json!(has_blobs));
    manifest.insert("blob_count", json!(blob_count));
    manifest.insert("snapshot", json!(SNAPSHOT_KIND));
    manifest.insert("nodes", json!(nodes));
    manifest.insert("edges", json!(edges));
    manifest.insert("chunks", json!(chunks));
    zip.start_file("manifest.json", options)
        .map_err(|e| e.to_string())?;
    let manifest_text = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".into());
    budget
        .add_entry(manifest_text.len() as u64)
        .map_err(|err| err.to_string())?;
    zip.write_all(manifest_text.as_bytes())
        .map_err(|e| e.to_string())?;
    let stored = zip.finish().map_err(|e| e.to_string())?.into_inner();
    stored.finish().map_err(|err| err.to_string())?;
    file.as_file().sync_all().map_err(|err| err.to_string())?;
    file.persist_noclobber(&dest)
        .map_err(|err| err.to_string())?;
    let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    let mut map = OrderedMap::new();
    map.insert("path", json!(dest.to_string_lossy().to_string()));
    map.insert("bytes", json!(bytes));
    map.insert("manifest", json!(manifest));
    Ok(map)
}

pub(super) fn snapshot_live_db(db: &Path, dest: &Path) -> Result<bool, String> {
    if !db.exists() {
        return Ok(false);
    }
    let conn = lattice_base::store::open_read_write(db).map_err(|err| err.to_string())?;
    // WHY: an encrypted database gives its page size as text.
    let size: i64 = conn
        .query_row(
            "SELECT page_count * CAST(page_size AS INTEGER)
             FROM pragma_page_count, pragma_page_size",
            [],
            |row| row.get(0),
        )
        .map_err(|err| err.to_string())?;
    check_size(u64::try_from(size).unwrap_or(u64::MAX), MAX_ENTRY_BYTES)
        .map_err(|err| err.to_string())?;
    lattice_base::store::backup_database(&conn, dest).map_err(|err| err.to_string())?;
    Ok(true)
}

pub(super) fn blobs_dir(state: &PortabilityState) -> PathBuf {
    state
        .config
        .data_dir()
        .join(state_files::KNOWLEDGE_GRAPH_BLOBS)
}

pub(super) fn add_dir_to_zip<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    options: zip::write::SimpleFileOptions,
    root: &Path,
    prefix: &str,
    budget: &mut ArchiveBudget,
) -> Result<usize, String> {
    super::archive_blobs::walk_blob_files(root, |path| {
        let relative = path.strip_prefix(root).map_err(|err| err.to_string())?;
        let relative = relative
            .iter()
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        add_file_to_zip(zip, options, path, &format!("{prefix}/{relative}"), budget)
    })
}

pub(super) fn add_file_to_zip<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    options: zip::write::SimpleFileOptions,
    path: &Path,
    name: &str,
    budget: &mut ArchiveBudget,
) -> Result<(), String> {
    validate_archive_entry_name(name)?;
    let metadata = std::fs::symlink_metadata(path).map_err(|err| err.to_string())?;
    if !metadata.is_file() {
        return Err("Archive entries must be regular files.".into());
    }
    let file = files::open(path).map_err(|err| err.to_string())?;
    let size = file.size().map_err(|err| err.to_string())?;
    budget.add_entry(size).map_err(|err| err.to_string())?;
    zip.start_file(name, options)
        .map_err(|err| err.to_string())?;
    if copy_bounded(file, zip, size).map_err(|err| err.to_string())? != size {
        return Err("Archive source file changed during capture.".into());
    }
    Ok(())
}

/// Adds a database in the form that any computer can open, and returns its digest.
pub(super) fn add_database_to_zip<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    options: zip::write::SimpleFileOptions,
    path: &Path,
    name: &str,
    budget: &mut ArchiveBudget,
) -> Result<String, String> {
    validate_archive_entry_name(name)?;
    let image = lattice_base::store::sealed::image(path).map_err(|err| err.to_string())?;
    check_size(image.len() as u64, MAX_ENTRY_BYTES).map_err(|err| err.to_string())?;
    budget
        .add_entry(image.len() as u64)
        .map_err(|err| err.to_string())?;
    zip.start_file(name, options)
        .and_then(|()| zip.write_all(&image).map_err(Into::into))
        .map_err(|err| err.to_string())?;
    Ok(sha256_hex(&image))
}

/// Puts a database from an archive at `path`, encrypted where the data folder is protected.
/// Returns the digest of what the archive held.
pub(super) fn place_database<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    path: &Path,
) -> Result<String, String> {
    let image = read_entry(archive, name, MAX_ENTRY_BYTES)?;
    lattice_base::store::sealed::place_image(&image, path).map_err(|err| err.to_string())?;
    Ok(sha256_hex(&image))
}

pub(crate) async fn restore_graph(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let object = match parse_json_object(&body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let path = object.get("path").and_then(Value::as_str).unwrap_or("");
    if !Path::new(path).exists() {
        return detail(
            axum::http::StatusCode::BAD_REQUEST,
            &format!("Backup archive not found: {path}"),
        );
    }
    let confirm = object
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = object
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !confirm && !dry_run {
        return detail(
            axum::http::StatusCode::BAD_REQUEST,
            "Explicit confirmation is required before restoring a Knowledge Graph backup.",
        );
    }
    let path = PathBuf::from(path);
    archive_job(move || match restore_backup_zip(&state, &path, dry_run) {
        Ok(map) => json_ok(map),
        Err(message) => detail(axum::http::StatusCode::BAD_REQUEST, &message),
    })
    .await
}

fn restore_backup_zip(
    state: &PortabilityState,
    archive_path: &Path,
    dry_run: bool,
) -> Result<OrderedMap, String> {
    let mut archive = open_archive(archive_path)?;
    let names = validate_zip_entries(&mut archive)?;
    let manifest = read_archive_manifest(&mut archive)?;
    let restore = PreparedRestore::new(state, &mut archive, &names, ArchiveMode::Replace)?;
    let expected = manifest
        .get("db_sha256")
        .and_then(Value::as_str)
        .unwrap_or_default();
    restore.verify_snapshot_checksum(expected)?;
    let result = restore.run(state, &Value::Null, ArchiveMode::Replace, dry_run, &[])?;
    let mut map = OrderedMap::new();
    map.insert("path", json!(archive_path.to_string_lossy()));
    map.insert("has_blobs", json!(result.blobs > 0));
    map.insert("manifest", manifest);
    if dry_run {
        map.insert("dry_run", json!(true));
        map.insert("mode", json!("replace"));
        map.insert(
            "preview",
            PreparedRestore::preview(&result, ArchiveMode::Replace),
        );
    } else {
        map.insert("restored", json!(true));
        map.insert("pre_restore_backup", json!(result.backup));
        map.insert("nodes", json!(result.resulting.nodes));
        map.insert("edges", json!(result.resulting.edges));
        map.insert("chunks", json!(result.resulting.chunks));
        map.insert("blobs", json!(result.blobs));
    }
    Ok(map)
}

pub(super) fn verify_backup(
    state: &PortabilityState,
    path: &Path,
    archive: &mut zip::ZipArchive<files::Reader>,
    names: &[String],
) -> Result<OrderedMap, String> {
    let manifest = read_archive_manifest(archive)?;
    if manifest["format"] != "latticeai.kg.backup" || manifest["format_version"] != FORMAT_VERSION {
        return Err("Unknown backup format or version.".into());
    }
    let expected = manifest["db_sha256"]
        .as_str()
        .filter(|s| s.len() == 64)
        .ok_or("Missing backup database checksum.")?;
    let mut blobs = 0u64;
    for name in names {
        if name.starts_with(BLOBS_PREFIX) {
            blobs += 1;
        } else if name != "manifest.json" && name != "knowledge_graph.sqlite" {
            return Err(format!("Unexpected backup entry {name}"));
        }
    }
    if manifest["blob_count"] != blobs || manifest["has_blobs"] != (blobs > 0) {
        return Err("Backup attachment count mismatch.".into());
    }
    let restore = PreparedRestore::new(state, archive, names, ArchiveMode::Replace)?;
    restore.verify_snapshot_checksum(expected)?;
    let mut map = OrderedMap::new();
    map.insert("status", json!("verified"));
    map.insert("path", json!(path));
    map.insert("valid", json!(true));
    map.insert("verified", json!(true));
    map.insert("signature_verified", json!(false));
    map.insert("integrity_check", json!("ok"));
    map.insert("format", manifest["format"].clone());
    map.insert("format_version", manifest["format_version"].clone());
    map.insert("manifest", manifest);
    Ok(map)
}

fn read_archive_manifest(archive: &mut zip::ZipArchive<files::Reader>) -> Result<Value, String> {
    if !archive
        .file_names()
        .any(|name| name.is_ok_and(|name| name == "manifest.json"))
    {
        return Ok(json!({}));
    }
    let bytes = read_entry(archive, "manifest.json", MAX_METADATA_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|err| format!("Invalid backup manifest: {err}"))
}
