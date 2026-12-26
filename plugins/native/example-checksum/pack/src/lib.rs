//! Computes SHA-256 checksums. The smallest useful native pack: it reads large files in parts,
//! reports progress, stops when asked and returns a file.

use lattice_pack_sdk::{
    Blob, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request, MAX_BLOB_READ,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Default)]
pub struct Checksum;

#[derive(Serialize)]
struct Output {
    files: Vec<Sum>,
}

#[derive(Serialize)]
struct Sum {
    name: String,
    size: u64,
    sha256: String,
}

impl Pack for Checksum {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let total: u64 = request.blobs.iter().map(|blob| blob.size).sum();
        let mut done = 0;
        let mut files = Vec::with_capacity(request.blobs.len());
        for blob in &request.blobs {
            files.push(Sum {
                name: blob.name.clone(),
                size: blob.size,
                sha256: checksum(host, blob, &mut done, total)?,
            });
        }
        let list: String = files
            .iter()
            .map(|file| format!("{}  {}\n", file.sha256, file.name))
            .collect();
        Ok(Outcome::of(&Output { files })?.with_file(
            "SHA256SUMS.txt",
            "text/plain",
            list.into_bytes(),
        ))
    }
}

fn checksum(host: &dyn Host, blob: &Blob, done: &mut u64, total: u64) -> PackResult<String> {
    let mut hasher = Sha256::new();
    let mut offset = 0;
    while offset < blob.size {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let part = host.blob_read(blob.id, offset, MAX_BLOB_READ)?;
        if part.is_empty() {
            return Err(PackError::internal(format!("`{}` ended early", blob.name)));
        }
        hasher.update(&part);
        offset += part.len() as u64;
        *done += part.len() as u64;
        let permille = done.saturating_mul(1_000) / total.max(1);
        host.progress(permille.min(1_000) as u32, &blob.name);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use lattice_pack_sdk::testing::MemoryHost;
    use serde_json::json;

    use super::*;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn writes_a_list_and_reports_progress() -> PackResult<()> {
        let host = MemoryHost::for_pack::<Checksum>()?
            .file("files", "abc.txt", "text/plain", b"abc")
            .file("files", "empty.bin", "application/octet-stream", b"");
        let outcome = host.run::<Checksum>("sum", json!({}))?;
        assert_eq!(outcome.output["files"][0]["sha256"], ABC);
        assert_eq!(outcome.output["files"][1]["size"], 0);
        assert_eq!(outcome.files.len(), 1);
        assert_eq!(host.reported_progress(), [(1_000, "abc.txt".to_string())]);
        Ok(())
    }

    #[test]
    fn stops_when_asked() -> PackResult<()> {
        let host = MemoryHost::for_pack::<Checksum>()?.file("files", "a", "text/plain", b"abc");
        host.cancel();
        let result = host.run::<Checksum>("sum", json!({}));
        assert_eq!(
            result.err().map(|error| error.code),
            Some(ErrorCode::Cancelled)
        );
        Ok(())
    }
}
