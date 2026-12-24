use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use lattice_egress::header::{AUTHORIZATION, LINK};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use serde::Deserialize;
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::hf::{
    self, download_candidates, hf_endpoint, hf_model_dir, hf_token, is_commit_sha, is_gated_error,
    model_ready, require_pinned, resolve_local_model, resolve_revision, GGUF_QUANT_PREFERENCE,
    MANAGED_REVISION_FILE,
};
use super::progress::{payload, DownloadBoard, ProgressSink, ProgressUpdate};
use super::providers::EnvLookup;
use crate::assets::hex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFile {
    pub path: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub blob_sha1: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchError {
    pub status: u16,
    pub detail: String,
}

impl FetchError {
    fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

#[derive(Deserialize)]
struct TreeLfs {
    oid: Option<String>,
}

#[derive(Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
    oid: Option<String>,
    lfs: Option<TreeLfs>,
}

pub struct HfFetcher {
    client: lattice_egress::Client,
    endpoint: String,
    token: Option<String>,
}

fn safe_relative(path: &str) -> Option<PathBuf> {
    let candidate = Path::new(path);
    if path.is_empty() || candidate.is_absolute() {
        return None;
    }
    let clean = candidate
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    clean.then(|| candidate.to_path_buf())
}

fn next_link(headers: &lattice_egress::header::HeaderMap) -> Option<String> {
    let raw = headers.get(LINK)?.to_str().ok()?;
    raw.split(',').find_map(|part| {
        let (url, rel) = part.split_once(';')?;
        rel.contains("rel=\"next\"").then(|| {
            url.trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .to_string()
        })
    })
}

pub fn select_files(files: Vec<RepoFile>, provider: &str) -> Result<Vec<RepoFile>, String> {
    select_files_for_budget(files, provider, 0)
}

pub fn select_files_for_budget(
    files: Vec<RepoFile>,
    provider: &str,
    budget_bytes: u64,
) -> Result<Vec<RepoFile>, String> {
    if provider != "llamacpp" {
        return Ok(files);
    }
    let mut ggufs: Vec<RepoFile> = files
        .into_iter()
        .filter(|file| file.path.to_ascii_lowercase().ends_with(".gguf"))
        .collect();
    ggufs.sort_by(|a, b| a.path.cmp(&b.path));
    let primary: Vec<&RepoFile> = ggufs
        .iter()
        .filter(|file| !hf::is_auxiliary_gguf(&file.path))
        .collect();
    let chosen = if budget_bytes > 0 && primary.iter().any(|file| file.size > 0) {
        let candidates: Vec<super::fit_planner::GgufCandidate> = primary
            .iter()
            .map(|file| super::fit_planner::GgufCandidate {
                filename: file.path.clone(),
                size_bytes: (file.size > 0).then_some(file.size),
            })
            .collect();
        super::fit_planner::select_gguf_for_budget(&candidates, budget_bytes)
            .and_then(|picked| primary.iter().find(|file| file.path == picked.filename))
            .or_else(|| primary.first())
            .map(|file| (*file).clone())
    } else {
        GGUF_QUANT_PREFERENCE
            .iter()
            .find_map(|pref| {
                primary
                    .iter()
                    .find(|file| file.path.to_ascii_lowercase().contains(pref))
            })
            .or_else(|| primary.first())
            .map(|file| (*file).clone())
    }
    .ok_or_else(|| "GGUF 파일을 찾지 못했습니다.".to_string())?;
    let base = |file: &RepoFile| {
        Path::new(&file.path)
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let mmprojs: Vec<&RepoFile> = ggufs
        .iter()
        .filter(|file| base(file).starts_with("mmproj-"))
        .collect();
    let mut selected = vec![chosen];
    if let Some(mmproj) = ["bf16", "f16", "f32"]
        .iter()
        .find_map(|pref| {
            mmprojs
                .iter()
                .find(|file| file.path.to_ascii_lowercase().contains(pref))
        })
        .or_else(|| mmprojs.first())
    {
        selected.push((*mmproj).clone());
    }
    Ok(selected)
}

fn git_blob_sha1(size: u64) -> Sha1 {
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {size}\0").as_bytes());
    hasher
}

impl HfFetcher {
    pub fn new(env: EnvLookup<'_>) -> Result<Self, FetchError> {
        let client = HttpClientSpec::new(HttpPurpose::ModelDownload)
            .user_agent("lattice-ai-model-runtime")
            .connect_timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|error| FetchError::new(500, error.to_string()))?;
        Ok(Self {
            client,
            endpoint: hf_endpoint(env),
            token: hf_token(env),
        })
    }

    fn request(&self, url: &str) -> lattice_egress::RequestBuilder {
        let request = self.client.get(url);
        match &self.token {
            Some(token) => request.header(AUTHORIZATION, format!("Bearer {token}")),
            None => request,
        }
    }

    pub async fn list_files(
        &self,
        repo: &str,
        revision: &str,
    ) -> Result<Vec<RepoFile>, FetchError> {
        let mut url = Some(format!(
            "{}/api/models/{repo}/tree/{revision}?recursive=true",
            self.endpoint
        ));
        let mut files = Vec::new();
        while let Some(current) = url.take() {
            let response = self
                .request(&current)
                .send()
                .await
                .map_err(|error| FetchError::new(502, format!("{repo}: {error}")))?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(FetchError::new(
                    status.as_u16(),
                    format!(
                        "{repo} file listing failed ({status}): {}",
                        body.chars().take(400).collect::<String>()
                    ),
                ));
            }
            url = next_link(response.headers());
            let entries: Vec<TreeEntry> = response
                .json()
                .await
                .map_err(|error| FetchError::new(502, format!("{repo}: {error}")))?;
            files.extend(
                entries
                    .into_iter()
                    .filter(|entry| entry.kind == "file")
                    .map(|entry| {
                        let sha256 = entry
                            .lfs
                            .and_then(|lfs| lfs.oid)
                            .map(|oid| oid.trim().to_ascii_lowercase())
                            .filter(|oid| hf::is_sha256_hex(oid));
                        RepoFile {
                            blob_sha1: if sha256.is_none() { entry.oid } else { None },
                            path: entry.path,
                            size: entry.size,
                            sha256,
                        }
                    }),
            );
        }
        Ok(files)
    }

    async fn fetch_file(
        &self,
        repo: &str,
        revision: &str,
        file: &RepoFile,
        target: &Path,
        mut on_bytes: impl FnMut(u64),
        cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<(), FetchError> {
        let relative = safe_relative(&file.path).ok_or_else(|| {
            FetchError::new(400, format!("refusing unsafe repo path {:?}", file.path))
        })?;
        let destination = target.join(&relative);
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| FetchError::new(500, format!("{}: {error}", parent.display())))?;
        }
        if destination.is_file() && verify_existing(&destination, file).unwrap_or(false) {
            on_bytes(file.size);
            return Ok(());
        }
        let partial = destination.with_extension(format!(
            "{}partial",
            destination
                .extension()
                .map(|ext| format!("{}.", ext.to_string_lossy()))
                .unwrap_or_default()
        ));
        let url = format!("{}/{repo}/resolve/{revision}/{}", self.endpoint, file.path);
        let mut response = self
            .request(&url)
            .send()
            .await
            .map_err(|error| FetchError::new(502, format!("{}: {error}", file.path)))?;
        let status = response.status();
        if !status.is_success() {
            return Err(FetchError::new(
                status.as_u16(),
                format!("{} download failed ({status})", file.path),
            ));
        }
        let mut output = tokio::fs::File::create(&partial)
            .await
            .map_err(|error| FetchError::new(500, format!("{}: {error}", partial.display())))?;
        let mut sha256 = Sha256::new();
        let mut sha1 = git_blob_sha1(file.size);
        let mut written = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| FetchError::new(502, format!("{}: {error}", file.path)))?
        {
            if cancelled() {
                drop(output);
                let _ = tokio::fs::remove_file(&partial).await;
                return Err(FetchError::new(499, "모델 다운로드가 취소되었습니다."));
            }
            output
                .write_all(&chunk)
                .await
                .map_err(|error| FetchError::new(500, format!("{}: {error}", partial.display())))?;
            sha256.update(&chunk);
            sha1.update(&chunk);
            written += chunk.len() as u64;
            on_bytes(chunk.len() as u64);
        }
        output
            .flush()
            .await
            .map_err(|error| FetchError::new(500, format!("{}: {error}", partial.display())))?;
        drop(output);
        let mismatch = match (&file.sha256, &file.blob_sha1) {
            (Some(expected), _) => {
                let actual = hex(&sha256.finalize());
                (actual != *expected).then(|| {
                    format!(
                        "SHA-256 mismatch for {}: expected {expected}, got {actual}",
                        file.path
                    )
                })
            }
            (None, Some(expected)) if file.size == written => {
                let actual = hex(&sha1.finalize());
                (actual != expected.to_ascii_lowercase()).then(|| {
                    format!(
                        "git blob SHA-1 mismatch for {}: expected {expected}, got {actual}",
                        file.path
                    )
                })
            }
            (None, Some(_)) => Some(format!(
                "size mismatch for {}: expected {}, got {written}",
                file.path, file.size
            )),
            (None, None) => None,
        };
        if let Some(detail) = mismatch {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(FetchError::new(500, detail));
        }
        tokio::fs::rename(&partial, &destination)
            .await
            .map_err(|error| FetchError::new(500, format!("{}: {error}", destination.display())))
    }
}

fn verify_existing(path: &Path, file: &RepoFile) -> std::io::Result<bool> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() != file.size {
        return Ok(false);
    }
    if let Some(expected) = &file.sha256 {
        return Ok(crate::assets::sha256_file(path)
            .map_err(|error| std::io::Error::other(error.to_string()))?
            == *expected);
    }
    if let Some(expected) = &file.blob_sha1 {
        let bytes = std::fs::read(path)?;
        let mut hasher = git_blob_sha1(bytes.len() as u64);
        hasher.update(&bytes);
        return Ok(hex(&hasher.finalize()) == expected.to_ascii_lowercase());
    }
    Ok(true)
}

pub struct SnapshotRequest<'a> {
    pub home: &'a Path,
    pub repo_id: &'a str,
    pub provider: &'a str,
    pub env: EnvLookup<'a>,
    pub board: &'a DownloadBoard,
    pub progress: Option<ProgressSink>,
}

fn emit(progress: &Option<ProgressSink>, message: &str, update: ProgressUpdate) {
    if let Some(sink) = progress {
        sink(payload("download", message, &update));
    }
}

pub async fn download_snapshot(request: SnapshotRequest<'_>) -> Result<Value, FetchError> {
    let SnapshotRequest {
        home,
        repo_id,
        provider,
        env,
        board,
        progress,
    } = request;
    if let Some(path) = resolve_local_model(home, repo_id, provider, env) {
        emit(
            &progress,
            "이미 다운로드된 모델을 확인했습니다.",
            ProgressUpdate {
                percent: Some(100.0),
                downloaded_bytes: Some(0),
                total_bytes: Some(0),
                eta_seconds: Some(0.0),
                ..ProgressUpdate::default()
            },
        );
        return Ok(json!({"model": repo_id, "path": path.to_string_lossy(), "cached": true}));
    }
    let (candidates, proactive) = download_candidates(repo_id, env);
    let mirrors = hf::public_mirrors(repo_id);
    if proactive {
        for mirror in &mirrors {
            if let Some(path) = resolve_local_model(home, mirror, provider, env) {
                return Ok(json!({
                    "model": mirror,
                    "requested_model": repo_id,
                    "path": path.to_string_lossy(),
                    "cached": true,
                    "gated_fallback": true,
                    "fallback_repo": mirror,
                    "public_mirror_repos": mirrors,
                }));
            }
        }
    }
    let fetcher = HfFetcher::new(env)?;
    let mut last_error = None;
    for (index, candidate) in candidates.iter().enumerate() {
        let used_fallback = candidate != repo_id;
        let context = Attempt {
            fetcher: &fetcher,
            home,
            requested: repo_id,
            provider,
            env,
            board,
            progress: &progress,
        };
        match download_one(&context, candidate, used_fallback).await {
            Ok(mut result) => {
                if used_fallback && !mirrors.is_empty() {
                    result["public_mirror_repos"] = json!(mirrors);
                }
                if !model_ready(home, candidate, provider, env) {
                    return Err(FetchError::new(
                        500,
                        format!("{candidate} 다운로드가 완료되지 않았습니다. 모델 파일을 찾지 못했습니다."),
                    ));
                }
                return Ok(result);
            }
            Err(error) if error.status == 499 || error.status == 400 => return Err(error),
            Err(error) => {
                let more = index + 1 < candidates.len();
                let retry = more
                    && (is_gated_error(&error.detail)
                        || matches!(error.status, 401 | 403)
                        || !mirrors.is_empty());
                last_error = Some(error);
                if !retry {
                    break;
                }
            }
        }
    }
    let detail = last_error
        .map(|error| error.detail)
        .unwrap_or_else(|| "unknown error".into());
    let tail: String = detail
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(FetchError::new(
        500,
        format!("{repo_id} 다운로드 실패: {tail}"),
    ))
}

struct Attempt<'a> {
    fetcher: &'a HfFetcher,
    home: &'a Path,
    requested: &'a str,
    provider: &'a str,
    env: EnvLookup<'a>,
    board: &'a DownloadBoard,
    progress: &'a Option<ProgressSink>,
}

async fn download_one(
    context: &Attempt<'_>,
    active: &str,
    used_fallback: bool,
) -> Result<Value, FetchError> {
    let Attempt {
        fetcher,
        home,
        requested,
        provider,
        env,
        board,
        progress,
    } = *context;
    let request = resolve_revision(active, env);
    require_pinned(&request, env).map_err(|detail| FetchError::new(400, detail))?;
    let revision = request.revision.clone().unwrap_or_else(|| "main".into());
    let target = hf_model_dir(home, active, env);
    tokio::fs::create_dir_all(&target)
        .await
        .map_err(|error| FetchError::new(500, format!("{}: {error}", target.display())))?;
    let fallback = |update: ProgressUpdate| ProgressUpdate {
        gated_fallback: used_fallback.then_some(true),
        fallback_repo: used_fallback.then(|| active.to_string()),
        ..update
    };
    if used_fallback {
        emit(
            progress,
            &format!("인증 토큰 없이 사용 가능한 공개 미러({active})로 전환합니다."),
            fallback(ProgressUpdate {
                percent: Some(0.0),
                detail: Some(active.into()),
                downloaded_bytes: Some(0),
                indeterminate: true,
                ..ProgressUpdate::default()
            }),
        );
    }
    let budget = lattice_base::resource::MemoryBudgetPlan::from_host().model_budget_bytes;
    let files = select_files_for_budget(
        fetcher.list_files(active, &revision).await?,
        provider,
        budget,
    )
    .map_err(|detail| FetchError::new(500, detail))?;
    let total: u64 = files.iter().map(|file| file.size).sum();
    let started = Instant::now();
    let mut done = 0u64;
    let cancelled = || board.is_cancelled(&[active, requested]);
    for file in &files {
        if cancelled() {
            return Err(FetchError::new(499, "모델 다운로드가 취소되었습니다."));
        }
        let mut last_emit = Instant::now();
        let base = done;
        let mut file_done = 0u64;
        fetcher
            .fetch_file(
                active,
                &revision,
                file,
                &target,
                |bytes| {
                    file_done += bytes;
                    if last_emit.elapsed().as_millis() < 250 && file_done < file.size {
                        return;
                    }
                    last_emit = Instant::now();
                    let downloaded = base + file_done;
                    let elapsed = started.elapsed().as_secs_f64();
                    let speed = (elapsed > 0.0).then(|| downloaded as f64 / elapsed);
                    let percent = (total > 0).then(|| downloaded as f64 * 100.0 / total as f64);
                    let eta = speed
                        .filter(|speed| *speed > 0.0 && total > downloaded)
                        .map(|speed| (total - downloaded) as f64 / speed);
                    emit(
                        progress,
                        "모델 파일을 다운로드하는 중입니다.",
                        fallback(ProgressUpdate {
                            percent,
                            detail: Some(active.into()),
                            downloaded_bytes: Some(downloaded),
                            total_bytes: Some(total),
                            speed_bps: speed,
                            eta_seconds: eta,
                            file: Some(file.path.clone()),
                            ..ProgressUpdate::default()
                        }),
                    );
                },
                &cancelled,
            )
            .await?;
        done += file.size;
    }
    hf::verify_snapshot_integrity(&target, active, env)
        .map_err(|detail| FetchError::new(500, detail))?;
    if let Some(revision) = request
        .revision
        .as_deref()
        .filter(|revision| is_commit_sha(revision))
    {
        tokio::fs::write(target.join(MANAGED_REVISION_FILE), revision)
            .await
            .map_err(|error| FetchError::new(500, error.to_string()))?;
    }
    emit(
        progress,
        "모델 다운로드가 완료되었습니다.",
        fallback(ProgressUpdate {
            percent: Some(100.0),
            detail: Some(active.into()),
            downloaded_bytes: Some(total),
            total_bytes: Some(total),
            eta_seconds: Some(0.0),
            ..ProgressUpdate::default()
        }),
    );
    let mut result = json!({
        "model": active,
        "path": target.to_string_lossy(),
        "cached": false,
        "files": files.len(),
        "total_bytes": total,
        "revision": request.revision,
        "revision_source": request.source.as_str(),
    });
    if used_fallback {
        result["requested_model"] = json!(requested);
        result["gated_fallback"] = json!(true);
        result["fallback_repo"] = json!(active);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> RepoFile {
        RepoFile {
            path: path.into(),
            size: 1,
            sha256: None,
            blob_sha1: None,
        }
    }

    #[test]
    fn llamacpp_downloads_only_one_quant_and_its_projector() {
        let files = vec![
            file("README.md"),
            file("m-Q8_0.gguf"),
            file("m-Q4_K_M.gguf"),
            file("mmproj-m-f32.gguf"),
            file("mmproj-m-bf16.gguf"),
        ];
        let picked: Vec<String> = select_files(files.clone(), "llamacpp")
            .expect("ggufs")
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(picked, vec!["m-Q4_K_M.gguf", "mmproj-m-bf16.gguf"]);
        assert_eq!(select_files(files, "local_mlx").expect("all").len(), 5);
        assert!(select_files(vec![file("README.md")], "llamacpp").is_err());
    }

    #[test]
    fn unsafe_repo_paths_are_refused() {
        assert!(safe_relative("a/b.bin").is_some());
        assert!(safe_relative("../etc/passwd").is_none());
        assert!(safe_relative("/abs").is_none());
        assert!(safe_relative("").is_none());
    }

    #[test]
    fn git_blob_hashes_match_git() {
        let mut hasher = git_blob_sha1(6);
        hasher.update(b"hello\n");
        assert_eq!(
            hex(&hasher.finalize()),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn link_headers_page_forward() {
        let mut headers = lattice_egress::header::HeaderMap::new();
        headers.insert(
            LINK,
            lattice_egress::header::HeaderValue::from_static(
                "<https://hf.co/api/x?cursor=2>; rel=\"next\"",
            ),
        );
        assert_eq!(
            next_link(&headers).as_deref(),
            Some("https://hf.co/api/x?cursor=2")
        );
    }

    #[tokio::test]
    async fn snapshots_download_verify_and_mark_their_revision() {
        use axum::routing::get;
        let body = b"{\"a\":1}".to_vec();
        let mut sha1 = git_blob_sha1(body.len() as u64);
        sha1.update(&body);
        let oid = hex(&sha1.finalize());
        let weights = b"weights".to_vec();
        let weights_sha = hex(&Sha256::digest(&weights));
        let tree = json!([
            {"type": "file", "path": "config.json", "size": body.len(), "oid": oid},
            {"type": "file", "path": "tokenizer.json", "size": body.len(), "oid": oid},
            {"type": "file", "path": "model.safetensors", "size": weights.len(), "oid": "x", "lfs": {"oid": weights_sha, "size": weights.len()}},
            {"type": "directory", "path": "sub", "size": 0, "oid": "y"}
        ]);
        let served_body = body.clone();
        let app = axum::Router::new()
            .route(
                "/api/models/{org}/{name}/tree/{rev}",
                get(move || {
                    let tree = tree.clone();
                    async move { axum::Json(tree) }
                }),
            )
            .route(
                "/{org}/{name}/resolve/{rev}/{file}",
                get(
                    move |axum::extract::Path((_, _, _, file)): axum::extract::Path<(
                        String,
                        String,
                        String,
                        String,
                    )>| {
                        let body = served_body.clone();
                        let weights = weights.clone();
                        async move {
                            if file == "model.safetensors" {
                                weights
                            } else {
                                body
                            }
                        }
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let home = tempfile::tempdir().expect("home");
        let endpoint = format!("http://{addr}");
        let env = move |key: &str| match key {
            "HF_ENDPOINT" => Some(endpoint.clone()),
            "LATTICEAI_HF_REVISIONS" => {
                Some("org/model=0123456789abcdef0123456789abcdef01234567".into())
            }
            _ => None,
        };
        let board = DownloadBoard::default();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&events);
        let result = download_snapshot(SnapshotRequest {
            home: home.path(),
            repo_id: "org/model",
            provider: "local_mlx",
            env: &env,
            board: &board,
            progress: Some(std::sync::Arc::new(move |event| {
                seen.lock().expect("lock").push(event)
            })),
        })
        .await
        .expect("download");
        assert_eq!(result["cached"], false);
        assert_eq!(result["files"], 3);
        assert!(model_ready(home.path(), "org/model", "local_mlx", &env));
        assert!(events
            .lock()
            .expect("lock")
            .iter()
            .any(|event| event["percent"] == json!(100.0)));
        let again = download_snapshot(SnapshotRequest {
            home: home.path(),
            repo_id: "org/model",
            provider: "local_mlx",
            env: &env,
            board: &board,
            progress: None,
        })
        .await
        .expect("cached");
        assert_eq!(again["cached"], true);
    }

    #[test]
    fn select_files_for_budget_prefers_highest_quality_that_fits() {
        let gib = 1024u64 * 1024 * 1024;
        let files = vec![
            RepoFile {
                path: "model-Q8_0.gguf".into(),
                size: 10 * gib,
                sha256: None,
                blob_sha1: None,
            },
            RepoFile {
                path: "model-Q4_K_M.gguf".into(),
                size: 5 * gib,
                sha256: None,
                blob_sha1: None,
            },
            RepoFile {
                path: "model-Q2_K.gguf".into(),
                size: 3 * gib,
                sha256: None,
                blob_sha1: None,
            },
        ];
        let large = select_files_for_budget(files.clone(), "llamacpp", 16 * gib).expect("large");
        assert_eq!(large[0].path, "model-Q8_0.gguf");
        let mid = select_files_for_budget(files.clone(), "llamacpp", 8 * gib).expect("mid");
        assert_eq!(mid[0].path, "model-Q4_K_M.gguf");
        let tight = select_files_for_budget(files, "llamacpp", 4 * gib).expect("tight");
        assert_eq!(tight[0].path, "model-Q2_K.gguf");
    }
}
