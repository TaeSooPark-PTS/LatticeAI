use std::path::{Path, PathBuf};

use lattice_egress::header::{CONTENT_LENGTH, RANGE};
use lattice_egress::{StatusCode, Url};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::http::{for_each_line, transport_error, HttpCore};

const BACKEND: &str = "download";
const PARTIAL_SUFFIX: &str = ".partial";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    pub url: String,
    pub file_name: String,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub resumed_from: u64,
}

pub type Progress<'a> = &'a (dyn Fn(u64, Option<u64>) + Send + Sync);

pub struct Downloader {
    core: HttpCore,
    dest_dir: PathBuf,
    allowed_hosts: Vec<String>,
}

fn storage(path: &Path, error: std::io::Error) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{}: {error}", path.display()),
    }
}

fn hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn safe_file_name(name: &str) -> HarnessResult<&str> {
    let valid = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !name.starts_with('.');
    if valid {
        Ok(name)
    } else {
        Err(HarnessError::invalid(format!(
            "unsafe download file name {name:?}"
        )))
    }
}

pub(crate) fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

impl Downloader {
    pub fn new(dest_dir: impl Into<PathBuf>, allowed_hosts: Vec<String>) -> HarnessResult<Self> {
        Ok(Self {
            core: HttpCore::for_downloads(BACKEND, 10_000)?,
            dest_dir: dest_dir.into(),
            allowed_hosts,
        })
    }

    pub fn check_url(&self, url: &str) -> HarnessResult<Url> {
        let parsed = Url::parse(url)
            .map_err(|error| HarnessError::invalid(format!("download url: {error}")))?;
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if !self
            .allowed_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host))
        {
            return Err(HarnessError::denied(
                "download",
                format!("host {host} is not on the download allowlist"),
            ));
        }
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_loopback(&host)) {
            return Err(HarnessError::denied(
                "download",
                "downloads require https outside loopback",
            ));
        }
        Ok(parsed)
    }

    async fn hash_existing(path: &Path) -> HarnessResult<(Sha256, u64)> {
        let mut hasher = Sha256::new();
        let mut length = 0u64;
        let mut file = match tokio::fs::File::open(path).await {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((hasher, 0)),
            Err(error) => return Err(storage(path, error)),
        };
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .await
                .map_err(|error| storage(path, error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            length += read as u64;
        }
        Ok((hasher, length))
    }

    pub async fn download(
        &self,
        request: &DownloadRequest,
        progress: Option<Progress<'_>>,
    ) -> HarnessResult<DownloadedFile> {
        let url = self.check_url(&request.url)?;
        let name = safe_file_name(&request.file_name)?;
        tokio::fs::create_dir_all(&self.dest_dir)
            .await
            .map_err(|error| storage(&self.dest_dir, error))?;
        let final_path = self.dest_dir.join(name);
        let partial = self.dest_dir.join(format!("{name}{PARTIAL_SUFFIX}"));
        let (mut hasher, mut existing) = Self::hash_existing(&partial).await?;
        let mut builder = self.core.client.get(url);
        if existing > 0 {
            builder = builder.header(RANGE, format!("bytes={existing}-"));
        }
        let mut response = self.core.send(builder, &[]).await?;
        let resumed = existing > 0 && response.status() == StatusCode::PARTIAL_CONTENT;
        if !resumed {
            hasher = Sha256::new();
            existing = 0;
        }
        let remaining = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let total = remaining.map(|length| length + existing);
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&partial)
            .await
            .map_err(|error| storage(&partial, error))?;
        let mut written = existing;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| transport_error(BACKEND, &error.into()))?
        {
            file.write_all(&chunk)
                .await
                .map_err(|error| storage(&partial, error))?;
            hasher.update(&chunk);
            written += chunk.len() as u64;
            if let Some(progress) = progress {
                progress(written, total);
            }
        }
        file.flush()
            .await
            .map_err(|error| storage(&partial, error))?;
        drop(file);
        let digest = hex(&hasher.finalize());
        if let Some(expected) = &request.sha256 {
            if !expected.eq_ignore_ascii_case(&digest) {
                let _ = tokio::fs::remove_file(&partial).await;
                return Err(HarnessError::backend(
                    BACKEND,
                    format!("sha256 mismatch for {name}: expected {expected}, got {digest}"),
                    false,
                ));
            }
        }
        tokio::fs::rename(&partial, &final_path)
            .await
            .map_err(|error| storage(&final_path, error))?;
        Ok(DownloadedFile {
            path: final_path,
            bytes: written,
            sha256: digest,
            resumed_from: if resumed { existing } else { 0 },
        })
    }
}

pub async fn ollama_pull(
    base_url: &str,
    model: &str,
    progress: Option<Progress<'_>>,
) -> HarnessResult<()> {
    let core = HttpCore::new("ollama", base_url, 5_000)?;
    let builder = core
        .client
        .post(core.url("/api/pull"))
        .json(&json!({"model": model, "stream": true}));
    let response = core.send(builder, &[]).await?;
    let mut finished = false;
    let mut failure: Option<HarnessError> = None;
    for_each_line("ollama", response, |line| {
        if line.trim().is_empty() {
            return Ok(true);
        }
        let event: Value = serde_json::from_str(line).map_err(|error| {
            HarnessError::backend(
                "ollama",
                format!("pull progress is not JSON: {error}"),
                false,
            )
        })?;
        if let Some(error) = event.get("error").and_then(Value::as_str) {
            failure = Some(HarnessError::backend(
                "ollama",
                format!("pull failed: {error}"),
                false,
            ));
            return Ok(false);
        }
        if let (Some(progress), Some(completed)) =
            (progress, event.get("completed").and_then(Value::as_u64))
        {
            progress(completed, event.get("total").and_then(Value::as_u64));
        }
        if event.get("status").and_then(Value::as_str) == Some("success") {
            finished = true;
            return Ok(false);
        }
        Ok(true)
    })
    .await?;
    if let Some(error) = failure {
        return Err(error);
    }
    if finished {
        Ok(())
    } else {
        Err(HarnessError::backend(
            "ollama",
            "pull stream ended before success",
            true,
        ))
    }
}
