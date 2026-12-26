use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use lattice_base::pyjson::OrderedMap;
use lattice_knowledge::archive_limits::{
    check_size, copy_bounded, MAX_ARCHIVE_BYTES, MAX_ENTRIES, MAX_METADATA_BYTES,
};
use lattice_vault::files;
use serde_json::{json, Value};

pub fn sqlite_capabilities(db_path: &Path) -> OrderedMap {
    let mut metadata = OrderedMap::new();
    metadata.insert("db_path", json!(db_path.to_string_lossy().to_string()));
    metadata.insert("sqlite_vec_loaded", json!(false));
    metadata.insert("sqlite_vec_ann_available", json!(false));
    metadata.insert("vector_mode", json!("fallback"));
    metadata.insert("degraded", json!(true));
    metadata.insert(
        "honest_fallback",
        json!("Vector search is available through the deterministic brute-force cosine backend. sqlite-vec ANN is unavailable."),
    );
    let mut map = OrderedMap::new();
    map.insert("engine", json!("sqlite"));
    map.insert("available", json!(true));
    map.insert(
        "reason",
        json!("sqlite-vec Python package not installed: No module named 'sqlite_vec'; using real brute-force cosine fallback, not sqlite-vec ANN"),
    );
    map.insert("vector_backend", json!("bruteforce-cosine"));
    map.insert("vector_available", json!(true));
    map.insert("backup_restore", json!(true));
    map.insert("migrations", json!(true));
    map.insert("encrypted_archives", json!(true));
    map.insert("metadata", json!(metadata));
    map
}

pub fn postgres_capabilities() -> OrderedMap {
    let mut metadata = OrderedMap::new();
    metadata.insert("schema", json!("lattice_brain"));
    let mut map = OrderedMap::new();
    map.insert("engine", json!("postgres"));
    map.insert("available", json!(false));
    map.insert(
        "reason",
        json!("Postgres storage requires LATTICEAI_POSTGRES_DSN; no SQLite fallback is attempted."),
    );
    map.insert("vector_backend", json!("pgvector"));
    map.insert("vector_available", json!(false));
    map.insert("backup_restore", json!(false));
    map.insert("migrations", json!(false));
    map.insert("encrypted_archives", json!(false));
    map.insert("metadata", json!(metadata));
    map
}

pub fn backup_health_payload(dir: &Path) -> OrderedMap {
    let _ = std::fs::create_dir_all(dir);
    let mut backups: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("zip") | Some("latticebrain")
                )
        })
        .collect();
    backups.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    backups.reverse();
    let latest = backups.first();
    let mut map = OrderedMap::new();
    map.insert("available", json!(true));
    map.insert("directory", json!(dir.to_string_lossy().to_string()));
    map.insert("count", json!(backups.len()));
    map.insert(
        "latest",
        json!(latest.map(|p| p.to_string_lossy().to_string())),
    );
    map.insert(
        "latest_bytes",
        json!(latest
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0)),
    );
    map.insert(
        "encrypted_archives",
        json!(backups
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("latticebrain"))
            .count()),
    );
    map.insert(
        "zip_backups",
        json!(backups
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("zip"))
            .count()),
    );
    if let Some(latest) = latest {
        if let Some(manifest) = peek_backup_manifest(latest) {
            map.insert(
                "has_blobs",
                json!(manifest
                    .get("has_blobs")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)),
            );
            map.insert(
                "snapshot",
                json!(manifest
                    .get("snapshot")
                    .and_then(Value::as_str)
                    .unwrap_or("")),
            );
            map.insert(
                "latest_nodes",
                json!(manifest.get("nodes").and_then(Value::as_u64).unwrap_or(0)),
            );
            map.insert(
                "latest_edges",
                json!(manifest.get("edges").and_then(Value::as_u64).unwrap_or(0)),
            );
            map.insert(
                "latest_chunks",
                json!(manifest.get("chunks").and_then(Value::as_u64).unwrap_or(0)),
            );
            map.insert("latest_manifest", manifest);
        }
    }
    map
}

pub fn peek_backup_manifest(path: &Path) -> Option<Value> {
    let mut archive = open_archive(path).ok()?;
    let bytes = read_entry(&mut archive, "manifest.json", MAX_METADATA_BYTES).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn open_archive(path: &Path) -> Result<zip::ZipArchive<files::Reader>, String> {
    let metadata = fs::metadata(path).map_err(|err| err.to_string())?;
    if !metadata.is_file() {
        return Err("Archive path must refer to a regular file.".into());
    }
    check_size(metadata.len(), MAX_ARCHIVE_BYTES).map_err(|err| err.to_string())?;
    let file = files::open(path).map_err(|err| err.to_string())?;
    check_size(
        file.size().map_err(|err| err.to_string())?,
        MAX_ARCHIVE_BYTES,
    )
    .map_err(|err| err.to_string())?;
    open_zip(file)
}

pub fn open_zip<R: Read + Seek>(mut reader: R) -> Result<zip::ZipArchive<R>, String> {
    use std::io::SeekFrom;

    const EOCD_LEN: usize = 22;
    const MAX_CENTRAL_DIRECTORY: u64 = 32 * 1024 * 1024;
    let size = reader
        .seek(SeekFrom::End(0))
        .map_err(|err| err.to_string())?;
    let tail_size = size.min((EOCD_LEN + usize::from(u16::MAX)) as u64) as usize;
    reader
        .seek(SeekFrom::End(-(tail_size as i64)))
        .map_err(|err| err.to_string())?;
    let mut tail = vec![0; tail_size];
    reader
        .read_exact(&mut tail)
        .map_err(|err| err.to_string())?;
    let (position, footer) = tail
        .windows(EOCD_LEN)
        .enumerate()
        .rev()
        .find(|(index, footer)| {
            &footer[..4] == b"PK\x05\x06"
                && *index + EOCD_LEN + usize::from(u16::from_le_bytes([footer[20], footer[21]]))
                    == tail_size
        })
        .ok_or("Archive ZIP directory footer is missing or invalid.")?;
    let count = u16::from_le_bytes([footer[10], footer[11]]) as usize;
    let central_bytes = u64::from(u32::from_le_bytes([
        footer[12], footer[13], footer[14], footer[15],
    ]));
    let offset = u64::from(u32::from_le_bytes([
        footer[16], footer[17], footer[18], footer[19],
    ]));
    if count > MAX_ENTRIES || central_bytes > MAX_CENTRAL_DIRECTORY {
        return Err("Archive ZIP directory exceeds its size or entry limit.".into());
    }
    if footer[4..8] != [0; 4]
        || footer[8..10] != footer[10..12]
        || offset + central_bytes != size - tail_size as u64 + position as u64
    {
        return Err("Archive ZIP directory layout is unsupported.".into());
    }
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|err| err.to_string())?;
    let mut remaining = central_bytes;
    for _ in 0..count {
        let mut header = [0; 46];
        if remaining < header.len() as u64 {
            return Err("Archive ZIP directory size is invalid.".into());
        }
        reader
            .read_exact(&mut header)
            .map_err(|err| err.to_string())?;
        if &header[..4] != b"PK\x01\x02" {
            return Err("Archive ZIP directory entry is invalid.".into());
        }
        let variable = header[28..34]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u64::from(u16::from_le_bytes([pair[0], pair[1]])))
            .sum::<u64>();
        remaining = remaining
            .checked_sub(46 + variable)
            .ok_or("Archive ZIP directory size is invalid.")?;
        reader
            .seek(SeekFrom::Current(variable as i64))
            .map_err(|err| err.to_string())?;
    }
    if remaining != 0 {
        return Err("Archive ZIP directory size is invalid.".into());
    }
    reader.rewind().map_err(|err| err.to_string())?;
    zip::ZipArchive::new(reader).map_err(|err| err.to_string())
}

pub fn copy_entry<R: Read + Seek>(
    entry: zip::read::ZipFile<'_, R>,
    target: impl Write,
    limit: u64,
) -> Result<(), String> {
    let declared = entry.size();
    check_size(declared, limit).map_err(|err| err.to_string())?;
    let measured = copy_bounded(entry, target, declared).map_err(|err| err.to_string())?;
    if measured != declared {
        return Err("Archive entry size does not match its declaration.".into());
    }
    Ok(())
}

pub fn read_entry<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let entry = zip.by_name(name).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    copy_entry(entry, &mut bytes, limit)?;
    Ok(bytes)
}
