use std::path::Path;

use lattice_backends::assets::{hex, sha256_file, sha256_file_digest};
use sha2::{Digest, Sha256};

pub fn verified_size(path: &Path, expected: &str) -> Result<u64, String> {
    let (digest, bytes) = if path.is_dir() {
        snapshot_digest(path)?
    } else {
        (sha256_file(path).map_err(|e| e.to_string())?, size(path)?)
    };
    if !digest.eq_ignore_ascii_case(expected) {
        return Err(format!("{} failed SHA-256 verification", path.display()));
    }
    Ok(bytes)
}

fn size(path: &Path) -> Result<u64, String> {
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn snapshot_digest(path: &Path) -> Result<(String, u64), String> {
    let mut files = std::fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    files.sort_by_key(|f| f.file_name());
    if files.is_empty() {
        return Err("model snapshot is empty".into());
    }
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    for entry in files {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF-8 snapshot entry")?;
        let file = entry.path();
        if !file.is_file() {
            return Err(format!("{} is not a regular snapshot file", file.display()));
        }
        let raw = sha256_file_digest(&file).map_err(|e| e.to_string())?;
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(raw);
        bytes = bytes
            .checked_add(size(&file)?)
            .ok_or("snapshot size overflow")?;
    }
    Ok((hex(&hash.finalize()), bytes))
}
