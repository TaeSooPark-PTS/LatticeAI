use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub(super) use crate::storage_status::{copy_entry, open_archive, open_zip, read_entry};
use axum::http::StatusCode;
use axum::response::Response;
use tokio::sync::Semaphore;

use super::PortabilityState;
use lattice_auth::http_reply::detail;

static ARCHIVE_LANE: Semaphore = Semaphore::const_new(2);

/// Runs archive work, two pieces at most at the same time. An archive passes the whole graph
/// through memory in small pieces, so what is free afterwards goes back to the system here.
pub(super) async fn archive_job(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    let Ok(permit) = ARCHIVE_LANE.acquire().await else {
        return detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Archive processing is unavailable.",
        );
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let response = work();
        let _ = lattice_sys::trim_allocator_memory();
        response
    })
    .await
    .unwrap_or_else(|_| {
        detail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Archive processing failed.",
        )
    })
}

pub(super) fn destination(state: &PortabilityState, path: &Path) -> Result<PathBuf, String> {
    let default_root = state.exports_dir();
    let path = if path.is_absolute() || path.starts_with(&default_root) {
        path.to_path_buf()
    } else {
        default_root.join(path)
    };
    for root in std::iter::once(&default_root).chain(state.config.archive_export_roots()) {
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            continue;
        }
        if root == &default_root {
            match fs::create_dir(root) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.to_string()),
            }
        }
        if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()) {
            return Err("The archive export root must be an existing directory.".into());
        }
        let mut target = root.canonicalize().map_err(|err| err.to_string())?;
        for part in relative.parent().unwrap_or(Path::new("")).components() {
            target.push(part.as_os_str());
            if !fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_dir()) {
                return Err(
                    "Archive destination directories must exist and cannot be symlinks.".into(),
                );
            }
        }
        target.push(
            relative
                .file_name()
                .ok_or("Archive destination is missing a filename.")?,
        );
        match fs::symlink_metadata(&target) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(target),
            Err(err) => return Err(err.to_string()),
            Ok(_) => return Err("Archive destination already exists.".into()),
        }
    }
    Err("Archive destination must be inside an approved export root.".into())
}

pub(super) fn unique_stamp() -> String {
    let mut entropy = [0u8; 8];
    if getrandom::fill(&mut entropy).is_err() {
        return super::postgres::stamp();
    }
    format!(
        "{}-{:016x}",
        super::postgres::stamp(),
        u64::from_le_bytes(entropy)
    )
}
