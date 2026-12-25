use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use lattice_knowledge::archive_limits::{
    check_size, ArchiveBudget, PayloadBuffer, MAX_ENTRY_BYTES, MAX_PAYLOAD_BYTES,
};
use serde_json::{json, Value};

use lattice_auth::http_reply::{detail, json_ok, message_detail, parse_json_object};

use super::archive_restore::{refuse_newer_graph, PreparedRestore};
use super::archive_tables::{check_sqlite_integrity, export_counts_json, export_full_tables};
use super::bounded_io::{archive_job, copy_entry, destination, open_zip, read_entry, unique_stamp};
use super::crypto::{
    ct_eq, read_archive_envelope, seal_and_write_archive, sha256_hex, validate_zip_entries,
    verify_and_decrypt_archive, EncryptionMode, ARCHIVE_CIPHER, ARCHIVE_FORMAT,
    ARCHIVE_FORMAT_VERSION,
};
use super::graph::{add_dir_to_zip, add_file_to_zip, blobs_dir, sha256_file, snapshot_live_db};
use super::share::emit_portability_audit;
use super::status::{graph_refusal, schema_versions};
use super::*;

pub(super) const GRAPH_EXPORT_ENTRY: &str = "graph_export.json";
pub(super) const SQLITE_ENTRY: &str = "knowledge_graph.sqlite";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArchiveMode {
    Merge,
    Replace,
}

impl ArchiveMode {
    fn parse(value: Option<&Value>, is_restore: bool) -> Result<Self, &'static str> {
        match value {
            None if is_restore => Ok(Self::Replace),
            None => Ok(Self::Merge),
            Some(Value::String(mode)) if mode == "replace" => Ok(Self::Replace),
            Some(Value::String(mode)) if mode == "merge" && !is_restore => Ok(Self::Merge),
            Some(_) if is_restore => Err("archive.invalid_restore_mode"),
            Some(_) => Err("archive.invalid_import_mode"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Replace => "replace",
        }
    }
}

pub(crate) async fn encrypted_archive(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    archive_job(move || encrypted_archive_blocking(&state, &headers, &body)).await
}

fn encrypted_archive_blocking(
    state: &PortabilityState,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    if let Err(refusal) = state.auth.require_admin(headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(state, headers) {
        return refusal;
    }
    let object = match parse_json_object(body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let passphrase = object
        .get("passphrase")
        .and_then(Value::as_str)
        .unwrap_or("");
    if passphrase.is_empty() {
        return detail(
            StatusCode::BAD_REQUEST,
            "A passphrase is required for encrypted .latticebrain archives.",
        );
    }
    let dest = object
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            state
                .exports_dir()
                .join(format!("kg-archive-{}.latticebrain", unique_stamp()))
        });

    let dest = match destination(state, &dest) {
        Ok(dest) => dest,
        Err(err) => return detail(StatusCode::BAD_REQUEST, &err),
    };
    let result = build_and_write_encrypted_archive(state, &dest, passphrase);
    match result {
        Ok(map) => {
            emit_portability_audit(
                state,
                "archive_created",
                json!({
                    "path": dest.to_string_lossy(),
                    "counts": map.get("counts").cloned().unwrap_or(Value::Null),
                }),
            );
            json_ok(map)
        }
        Err(err) => detail(StatusCode::BAD_REQUEST, &err),
    }
}

pub(crate) async fn archive_inspect(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    archive_job(move || archive_inspect_blocking(&state, &headers, &body)).await
}

fn archive_inspect_blocking(
    state: &PortabilityState,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    if let Err(refusal) = state.auth.require_admin(headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(state, headers) {
        return refusal;
    }
    let object = match parse_json_object(body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let path = object.get("path").and_then(Value::as_str).unwrap_or("");
    let archive_path = Path::new(path);
    if !archive_path.exists() {
        return missing_archive(path);
    }
    let passphrase = object
        .get("passphrase")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match inspect_archive_file(state, archive_path, passphrase) {
        Ok(map) => json_ok(map),
        Err(err) => detail(StatusCode::BAD_REQUEST, &err),
    }
}

pub(crate) async fn archive_verify(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    archive_job(move || archive_verify_blocking(&state, &headers, &body)).await
}

fn archive_verify_blocking(state: &PortabilityState, headers: &HeaderMap, body: &[u8]) -> Response {
    if let Err(refusal) = state.auth.require_admin(headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(state, headers) {
        return refusal;
    }
    let object = match parse_json_object(body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let path = object.get("path").and_then(Value::as_str).unwrap_or("");
    let archive_path = Path::new(path);
    if !archive_path.exists() {
        return missing_archive(path);
    }
    let passphrase = object
        .get("passphrase")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match verify_archive_file(state, archive_path, passphrase) {
        Ok(map) => {
            emit_portability_audit(
                state,
                "archive_verified",
                json!({
                    "path": path,
                    "valid": true,
                }),
            );
            json_ok(map)
        }
        Err(err) => {
            emit_portability_audit(
                state,
                "archive_verify_failed",
                json!({
                    "path": path,
                    "error": err,
                }),
            );
            detail(StatusCode::BAD_REQUEST, &err)
        }
    }
}

pub(crate) async fn archive_import(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    archive_job(move || archive_restore_or_import(&state, &headers, &body, false)).await
}

pub(crate) async fn archive_restore(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    archive_job(move || archive_restore_or_import(&state, &headers, &body, true)).await
}

fn archive_restore_or_import(
    state: &PortabilityState,
    headers: &HeaderMap,
    body: &Bytes,
    is_restore: bool,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(state, headers) {
        return refusal;
    }
    let object = match parse_json_object(body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let dry_run = object
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = match ArchiveMode::parse(object.get("mode"), is_restore) {
        Ok(mode) => mode,
        Err(key) => return message_detail(400, key, headers),
    };
    if mode == ArchiveMode::Replace && !dry_run && object.get("confirm") != Some(&Value::Bool(true))
    {
        return message_detail(400, "archive.confirm_replacement", headers);
    }
    let path = object.get("path").and_then(Value::as_str).unwrap_or("");
    let archive_path = Path::new(path);
    if !archive_path.exists() {
        return missing_archive(path);
    }
    let passphrase = object
        .get("passphrase")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match execute_archive_restore(state, archive_path, passphrase, dry_run, mode, is_restore) {
        Ok(map) => {
            if !dry_run {
                emit_portability_audit(
                    state,
                    if is_restore {
                        "archive_restored"
                    } else {
                        "archive_imported"
                    },
                    json!({
                        "path": path,
                        "mode": mode.as_str(),
                        "pre_restore_backup": map.get("pre_restore_backup").cloned().unwrap_or(Value::Null),
                    }),
                );
            }
            json_ok(map)
        }
        Err(err) if err == "archive.merge_requires_export" => message_detail(400, &err, headers),
        Err(err) => detail(StatusCode::BAD_REQUEST, &err),
    }
}

pub(super) fn missing_archive(path: &str) -> Response {
    detail(
        StatusCode::BAD_REQUEST,
        &format!("Brain archive not found: {path}"),
    )
}

fn build_and_write_encrypted_archive(
    state: &PortabilityState,
    dest: &Path,
    passphrase: &str,
) -> Result<OrderedMap, String> {
    let capture = || capture_archive_payload(state);
    let (plaintext, mut manifest, counts) = if let Some(graph) = &state.graph {
        graph
            .store()
            .with_maintenance(capture)
            .map_err(|err| err.to_string())??
    } else {
        capture()?
    };
    let blob_count = counts["blobs"].as_u64().unwrap_or_default();
    let (header, manifest_val) = seal_and_write_archive(
        dest,
        "full",
        &plaintext,
        &mut manifest,
        EncryptionMode::Passphrase(passphrase),
        &state.identity,
    )?;

    let bytes = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    let mut map = OrderedMap::new();
    map.insert("status", json!("created"));
    map.insert("path", json!(dest.to_string_lossy().to_string()));
    map.insert("bytes", json!(bytes));
    map.insert("format", json!(ARCHIVE_FORMAT));
    map.insert("format_version", json!(ARCHIVE_FORMAT_VERSION));
    map.insert("encrypted", json!(true));
    map.insert("kdf", json!("scrypt"));
    map.insert("cipher", json!(ARCHIVE_CIPHER));
    map.insert("nodes", json!(counts["nodes"]));
    map.insert("edges", json!(counts["edges"]));
    map.insert("chunks", json!(counts["chunks"]));
    map.insert("vectors", json!(counts["vectors"]));
    map.insert("vector_embeddings", json!(counts["vector_embeddings"]));
    map.insert("provenance", json!(counts["provenance"]));
    map.insert("knowledge_sources", json!(counts["knowledge_sources"]));
    map.insert("blobs", json!(blob_count));
    map.insert("counts", counts);
    map.insert("header", header);
    map.insert("manifest", manifest_val);
    Ok(map)
}

fn capture_archive_payload(
    state: &PortabilityState,
) -> Result<(Vec<u8>, OrderedMap, Value), String> {
    let stage = tempfile::tempdir_in(state.config.data_dir()).map_err(|err| err.to_string())?;
    let snapshot_path = stage.path().join("snapshot.sqlite");
    let db_path = state.config.graph_db_path();
    let snapshot_written = snapshot_live_db(&db_path, &snapshot_path)?;
    if snapshot_written {
        let size = std::fs::metadata(&snapshot_path)
            .map_err(|err| err.to_string())?
            .len();
        check_size(size, MAX_ENTRY_BYTES).map_err(|err| err.to_string())?;
    }
    let export_payload = export_full_tables(&snapshot_path);
    let mut export_bytes = PayloadBuffer::default();
    serde_json::to_writer(&mut export_bytes, &export_payload)
        .map_err(|err| format!("Failed to encode graph export JSON: {err}"))?;
    let export_bytes = export_bytes.into_inner();
    let export_sha = sha256_hex(&export_bytes);
    let mut inner_buf = PayloadBuffer::default();
    let mut budget = ArchiveBudget::default();
    let mut db_sha = String::new();
    let blob_count;
    let sidecars;
    {
        let mut inner_zip = zip::ZipWriter::new(&mut inner_buf);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if snapshot_written {
            db_sha = sha256_file(&snapshot_path)?;
            add_file_to_zip(
                &mut inner_zip,
                options,
                &snapshot_path,
                SQLITE_ENTRY,
                &mut budget,
            )?;
        }
        budget
            .add_entry(export_bytes.len() as u64)
            .map_err(|err| err.to_string())?;
        inner_zip
            .start_file(GRAPH_EXPORT_ENTRY, options)
            .map_err(|err| err.to_string())?;
        inner_zip
            .write_all(&export_bytes)
            .map_err(|err| err.to_string())?;
        sidecars = super::archive_sidecars::capture(
            state.config.data_dir(),
            stage.path(),
            &mut inner_zip,
            options,
            &mut budget,
        )?;
        let blobs = blobs_dir(state);
        blob_count = if blobs.is_dir() {
            add_dir_to_zip(
                &mut inner_zip,
                options,
                &blobs,
                "knowledge_graph_blobs",
                &mut budget,
            )?
        } else {
            0
        };
        inner_zip.finish().map_err(|err| err.to_string())?;
    }
    let plaintext = inner_buf.into_inner();
    let counts = export_counts_json(&export_payload, blob_count);
    let mut manifest = schema_versions();
    manifest.insert("has_sqlite_snapshot", json!(snapshot_written));
    manifest.insert("has_blobs", json!(blob_count > 0));
    manifest.insert("sidecars", sidecars);
    manifest.insert(
        "ledgers",
        super::archive_sidecars::ledger_counts(&snapshot_path),
    );
    manifest.insert("counts", counts.clone());
    manifest.insert(
        "checksums",
        json!({
            "db_sha256": db_sha,
            "export_json_sha256": export_sha,
        }),
    );

    Ok((plaintext, manifest, counts))
}

fn inspect_archive_file(
    state: &PortabilityState,
    archive_path: &Path,
    passphrase: Option<&str>,
) -> Result<OrderedMap, String> {
    let envelope = read_archive_envelope(archive_path)?;
    drop(envelope.ciphertext);
    let (verified, inner_entries) = if let Some(pw) = passphrase {
        let verified_map = verify_archive_file(state, archive_path, Some(pw))?;
        let entries = verified_map
            .get("inner_entries")
            .cloned()
            .unwrap_or_else(|| json!([]));
        (true, entries)
    } else {
        (false, json!([]))
    };

    let counts = envelope
        .manifest
        .get("counts")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let bytes = std::fs::metadata(archive_path)
        .map(|m| m.len())
        .unwrap_or(0);

    let mut map = OrderedMap::new();
    map.insert("status", json!("inspected"));
    map.insert("path", json!(archive_path.to_string_lossy().to_string()));
    map.insert("bytes", json!(bytes));
    map.insert(
        "format",
        envelope
            .header
            .get("format")
            .cloned()
            .unwrap_or_else(|| json!(ARCHIVE_FORMAT)),
    );
    map.insert(
        "format_version",
        envelope
            .header
            .get("format_version")
            .cloned()
            .unwrap_or_else(|| json!(ARCHIVE_FORMAT_VERSION)),
    );
    map.insert(
        "version",
        envelope
            .header
            .get("format_version")
            .cloned()
            .unwrap_or_else(|| json!(ARCHIVE_FORMAT_VERSION)),
    );
    map.insert(
        "kind",
        envelope
            .header
            .get("kind")
            .cloned()
            .unwrap_or_else(|| json!("full")),
    );
    map.insert("encrypted", json!(true));
    map.insert("verified", json!(verified));
    map.insert(
        "encryption",
        envelope
            .header
            .get("encryption")
            .cloned()
            .unwrap_or_else(|| json!("passphrase")),
    );
    map.insert(
        "created_at",
        envelope
            .manifest
            .get("created_at")
            .cloned()
            .unwrap_or(Value::Null),
    );
    map.insert(
        "nodes",
        json!(counts.get("nodes").and_then(Value::as_u64).unwrap_or(0)),
    );
    map.insert(
        "edges",
        json!(counts.get("edges").and_then(Value::as_u64).unwrap_or(0)),
    );
    map.insert(
        "chunks",
        json!(counts.get("chunks").and_then(Value::as_u64).unwrap_or(0)),
    );
    map.insert(
        "vectors",
        json!(counts.get("vectors").and_then(Value::as_u64).unwrap_or(0)),
    );
    map.insert(
        "provenance",
        json!(counts
            .get("provenance")
            .and_then(Value::as_u64)
            .unwrap_or(0)),
    );
    map.insert("counts", counts);
    map.insert("outer_entries", json!(envelope.outer_entries));
    map.insert("inner_entries", inner_entries);
    map.insert("header", envelope.header);
    map.insert("manifest", envelope.manifest);
    Ok(map)
}

fn verify_archive_file(
    state: &PortabilityState,
    archive_path: &Path,
    passphrase: Option<&str>,
) -> Result<OrderedMap, String> {
    verify_archive_with_decrypted(state, archive_path, passphrase).map(|(map, _)| map)
}

fn verify_archive_with_decrypted(
    state: &PortabilityState,
    archive_path: &Path,
    passphrase: Option<&str>,
) -> Result<(OrderedMap, super::crypto::DecryptedArchive), String> {
    let decrypted = verify_and_decrypt_archive(archive_path, passphrase, &state.identity)?;

    let cursor = Cursor::new(&decrypted.plaintext);
    let mut inner_zip = open_zip(cursor).map_err(|e| format!("Corrupt inner ZIP payload: {e}"))?;
    let inner_entries = validate_zip_entries(&mut inner_zip)?;

    let checksums = decrypted.manifest.get("checksums");
    let expected_db_sha = checksums
        .and_then(|c| c.get("db_sha256"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let expected_json_sha = checksums
        .and_then(|c| c.get("export_json_sha256"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let mut integrity_status = "skipped".to_string();
    if inner_entries.iter().any(|e| e == SQLITE_ENTRY) {
        let stage = tempfile::tempdir_in(state.config.data_dir()).map_err(|err| err.to_string())?;
        let path = stage.path().join("verify.sqlite");
        let file = std::fs::File::create(&path).map_err(|err| err.to_string())?;
        let entry = inner_zip
            .by_name(SQLITE_ENTRY)
            .map_err(|err| err.to_string())?;
        copy_entry(entry, file, MAX_ENTRY_BYTES)?;
        if !expected_db_sha.is_empty()
            && !ct_eq(expected_db_sha.as_bytes(), sha256_file(&path)?.as_bytes())
        {
            return Err("Archive verification failed: SQLite snapshot SHA-256 mismatch.".into());
        }
        integrity_status = check_sqlite_integrity(&path)?;
    }
    if inner_entries.iter().any(|e| e == GRAPH_EXPORT_ENTRY) {
        let json_bytes = read_entry(&mut inner_zip, GRAPH_EXPORT_ENTRY, MAX_PAYLOAD_BYTES)?;
        if !expected_json_sha.is_empty()
            && !ct_eq(
                expected_json_sha.as_bytes(),
                sha256_hex(&json_bytes).as_bytes(),
            )
        {
            return Err("Archive verification failed: graph export JSON SHA-256 mismatch.".into());
        }
    }

    for name in inner_entries
        .iter()
        .filter(|name| name.as_str() != SQLITE_ENTRY && name.as_str() != GRAPH_EXPORT_ENTRY)
    {
        let entry = inner_zip.by_name(name).map_err(|err| err.to_string())?;
        copy_entry(entry, std::io::sink(), MAX_ENTRY_BYTES)?;
    }

    let counts = decrypted
        .manifest
        .get("counts")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let mut map = OrderedMap::new();
    map.insert("status", json!("verified"));
    map.insert("valid", json!(true));
    map.insert("verified", json!(true));
    map.insert("signature_verified", json!(decrypted.signature_verified));
    map.insert("integrity_check", json!(integrity_status));
    map.insert("path", json!(archive_path.to_string_lossy().to_string()));
    map.insert("format", json!(ARCHIVE_FORMAT));
    map.insert("format_version", json!(ARCHIVE_FORMAT_VERSION));
    map.insert("outer_entries", json!(decrypted.outer_entries));
    map.insert("inner_entries", json!(inner_entries));
    map.insert("counts", counts);
    map.insert("checksums", checksums.cloned().unwrap_or_else(|| json!({})));
    map.insert("header", decrypted.header.clone());
    map.insert("manifest", decrypted.manifest.clone());
    Ok((map, decrypted))
}

fn execute_archive_restore(
    state: &PortabilityState,
    archive_path: &Path,
    passphrase: Option<&str>,
    dry_run: bool,
    mode: ArchiveMode,
    is_restore: bool,
) -> Result<OrderedMap, String> {
    let (verified, decrypted) = verify_archive_with_decrypted(state, archive_path, passphrase)?;

    let mut archive = open_zip(Cursor::new(&decrypted.plaintext))
        .map_err(|err| format!("Invalid inner ZIP payload: {err}"))?;
    if decrypted.header.get("kind").and_then(Value::as_str) != Some("full") {
        return Err("Expected a full Knowledge Graph archive.".into());
    }
    let format = decrypted.manifest.get("db_format_version");
    refuse_newer_graph(format.and_then(Value::as_i64).unwrap_or_default())?;
    let names = validate_zip_entries(&mut archive)?;
    let sidecar_stage =
        tempfile::tempdir_in(state.config.data_dir()).map_err(|err| err.to_string())?;
    let sidecars = if mode == ArchiveMode::Replace {
        super::archive_sidecars::stage(
            &mut archive,
            &names,
            &decrypted.manifest,
            sidecar_stage.path(),
        )?
    } else {
        Vec::new()
    };
    let prepared = PreparedRestore::new(state, &mut archive, &names, mode)?;
    let result = prepared.run(state, &decrypted.manifest, mode, dry_run)?;
    let sidecars_restored = if dry_run {
        Vec::new()
    } else {
        super::archive_sidecars::apply(state.config.data_dir(), &sidecars, &unique_stamp())?
    };
    let mut map = OrderedMap::new();
    map.insert("verified", json!(true));
    map.insert("mode", json!(mode.as_str()));
    map.insert("path", json!(archive_path.to_string_lossy()));
    map.insert(
        "counts",
        verified.get("counts").cloned().unwrap_or_else(|| json!({})),
    );
    map.insert("manifest", decrypted.manifest);
    if dry_run {
        map.insert("status", json!("dry_run"));
        map.insert("dry_run", json!(true));
        map.insert("preview", PreparedRestore::preview(&result, mode));
    } else {
        map.insert(
            "status",
            json!(if is_restore { "restored" } else { "imported" }),
        );
        map.insert("restored", json!(true));
        map.insert("imported", json!(true));
        map.insert("integrity_check", json!("ok"));
        map.insert("pre_restore_backup", json!(result.backup));
        map.insert("nodes", json!(result.resulting.nodes));
        map.insert("edges", json!(result.resulting.edges));
        map.insert("chunks", json!(result.resulting.chunks));
        map.insert("vectors", json!(result.resulting.vector_embeddings));
        map.insert(
            "vector_embeddings",
            json!(result.resulting.vector_embeddings),
        );
        map.insert("provenance", json!(result.resulting.ingestion_provenance));
        map.insert(
            "ingestion_provenance",
            json!(result.resulting.ingestion_provenance),
        );
        map.insert(
            "knowledge_sources",
            json!(result.resulting.knowledge_sources),
        );
        map.insert("blobs", json!(result.blobs));
        map.insert("sidecars_restored", json!(sidecars_restored));
        if mode == ArchiveMode::Merge {
            map.insert("merge", json!(result.merge));
        }
    }
    Ok(map)
}
