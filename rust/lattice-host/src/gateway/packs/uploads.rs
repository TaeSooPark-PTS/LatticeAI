//! Files that wait to be used by a pack. Each belongs to the person who sent it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use futures_util::StreamExt;
use lattice_packs::services::Caller;
use tokio::io::AsyncWriteExt;

/// The largest file that a pack gets.
pub const MOST_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MOST_FILES: usize = 64;
const KEPT: Duration = Duration::from_secs(3_600);

/// A file that was sent.
#[derive(Debug, Clone)]
pub struct Upload {
    pub caller: Caller,
    pub name: String,
    pub media_type: String,
    pub path: PathBuf,
    since: Instant,
}

/// Why a file was not taken.
#[derive(Debug)]
pub enum UploadError {
    TooLarge,
    Io(std::io::Error),
}

impl From<std::io::Error> for UploadError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// The waiting files.
#[derive(Debug)]
pub struct Uploads {
    folder: PathBuf,
    files: Mutex<BTreeMap<String, Upload>>,
}

impl Uploads {
    /// Empties `folder`, since files of an earlier start belong to nobody.
    pub fn open(folder: &Path) -> std::io::Result<Self> {
        if folder.exists() {
            std::fs::remove_dir_all(folder)?;
        }
        std::fs::create_dir_all(folder)?;
        Ok(Self {
            folder: folder.to_path_buf(),
            files: Mutex::default(),
        })
    }

    fn files(&self) -> MutexGuard<'_, BTreeMap<String, Upload>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn drop_old(&self) {
        self.files().retain(|_, file| {
            let keep = file.since.elapsed() < KEPT;
            if !keep {
                discard(&file.path);
            }
            keep
        });
    }

    /// Adds a file. The oldest ones of the same person make room for it.
    fn keep(&self, id: String, upload: Upload) {
        let mut files = self.files();
        let mut own: Vec<(Instant, String)> = files
            .iter()
            .filter(|(_, file)| file.caller == upload.caller)
            .map(|(id, file)| (file.since, id.clone()))
            .collect();
        own.sort();
        let extra = (own.len() + 1).saturating_sub(MOST_FILES);
        for (_, old) in own.into_iter().take(extra) {
            if let Some(file) = files.remove(&old) {
                discard(&file.path);
            }
        }
        files.insert(id, upload);
    }

    /// Copies a file that this computer already has.
    pub async fn copy(
        &self,
        caller: Caller,
        name: String,
        media_type: String,
        from: &Path,
    ) -> Result<(String, u64), UploadError> {
        let content = tokio::fs::read(from).await?;
        self.take(caller, name, media_type, Body::from(content))
            .await
    }

    /// Writes a request body to a new file.
    pub async fn take(
        &self,
        caller: Caller,
        name: String,
        media_type: String,
        body: Body,
    ) -> Result<(String, u64), UploadError> {
        self.drop_old();
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(std::io::Error::other)?;
        let id = lattice_base::runtime::hex_lower(&id);
        let path = self.folder.join(&id);
        let written = write(&path, body).await;
        match written {
            Ok(size) => {
                let upload = Upload {
                    caller,
                    name,
                    media_type,
                    path,
                    since: Instant::now(),
                };
                self.keep(id.clone(), upload);
                Ok((id, size))
            }
            Err(error) => {
                discard(&path);
                Err(error)
            }
        }
    }

    pub fn find(&self, caller: &Caller, id: &str) -> Option<Upload> {
        self.files()
            .get(id)
            .filter(|file| file.caller == *caller)
            .cloned()
    }
}

fn discard(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        tracing::debug!("{} stays: {error}", path.display());
    }
}

async fn write(path: &Path, body: Body) -> Result<u64, UploadError> {
    let mut file = tokio::fs::File::create_new(path).await?;
    let mut parts = body.into_data_stream();
    let mut size = 0_u64;
    while let Some(part) = parts.next().await {
        let part = part.map_err(std::io::Error::other)?;
        size += part.len() as u64;
        if size > MOST_BYTES {
            return Err(UploadError::TooLarge);
        }
        file.write_all(&part).await?;
    }
    file.flush().await?;
    Ok(size)
}
