use std::io::Read;
use std::path::Path;

use lattice_harness_api::{HarnessError, HarnessResult};
use sha2::{Digest, Sha256};

pub fn hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn sha256_file(path: &Path) -> HarnessResult<String> {
    sha256_file_digest(path).map(|digest| hex(&digest))
}

pub fn sha256_file_digest(path: &Path) -> HarnessResult<[u8; 32]> {
    let mut file = std::fs::File::open(path).map_err(|error| HarnessError::Storage {
        detail: format!("{}: {error}", path.display()),
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| HarnessError::Storage {
                detail: format!("{}: {error}", path.display()),
            })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

pub fn installed_with_size(path: &Path, bytes: u64) -> Option<String> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() == bytes => None,
        Ok(meta) if meta.is_file() => Some(format!(
            "{} is {} bytes; expected {bytes}; reinstall it",
            path.display(),
            meta.len()
        )),
        _ => Some(format!("{} is not installed", path.display())),
    }
}

pub fn verify_sha256(path: &Path, expected: &str) -> HarnessResult<()> {
    let actual = sha256_file(path)?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(HarnessError::invalid(format!(
            "{} failed SHA-256 verification: expected {expected}, got {actual}",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_and_sizes_are_checked() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("asset.bin");
        std::fs::write(&path, b"abc").expect("write");
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_file(&path).expect("hash"), digest);
        assert!(verify_sha256(&path, digest).is_ok());
        assert!(verify_sha256(&path, &"0".repeat(64)).is_err());
        assert_eq!(installed_with_size(&path, 3), None);
        assert!(installed_with_size(&path, 4).is_some());
        assert!(installed_with_size(&dir.path().join("missing"), 3)
            .unwrap_or_default()
            .contains("not installed"));
    }
}
