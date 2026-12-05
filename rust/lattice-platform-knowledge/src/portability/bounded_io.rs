use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode;
use axum::response::Response;
use lattice_core::archive_limits::{check_size, copy_bounded, MAX_ARCHIVE_BYTES, MAX_ENTRIES};
use tokio::sync::Semaphore;

use super::PortabilityState;
use lattice_auth::http_reply::detail;

static ARCHIVE_LANE: Semaphore = Semaphore::const_new(2);

pub(super) async fn archive_job(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    let Ok(permit) = ARCHIVE_LANE.acquire().await else {
        return detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Archive processing is unavailable.",
        );
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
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

pub(super) fn open_archive(path: &Path) -> Result<zip::ZipArchive<File>, String> {
    let metadata = fs::metadata(path).map_err(|err| err.to_string())?;
    if !metadata.is_file() {
        return Err("Archive path must refer to a regular file.".into());
    }
    check_size(metadata.len(), MAX_ARCHIVE_BYTES).map_err(|err| err.to_string())?;
    let file = File::open(path).map_err(|err| err.to_string())?;
    check_size(
        file.metadata().map_err(|err| err.to_string())?.len(),
        MAX_ARCHIVE_BYTES,
    )
    .map_err(|err| err.to_string())?;
    open_zip(file)
}

pub(super) fn open_zip<R: Read + Seek>(mut reader: R) -> Result<zip::ZipArchive<R>, String> {
    use std::io::SeekFrom;

    const EOCD_LEN: usize = 22;
    const MAX_CENTRAL_DIRECTORY: u64 = 8 * 1024 * 1024;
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

pub(super) fn copy_entry<R: Read + Seek>(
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

pub(super) fn read_entry<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let entry = zip.by_name(name).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    copy_entry(entry, &mut bytes, limit)?;
    Ok(bytes)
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
