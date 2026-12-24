//! Files in the work folder of a native pack, which is its current folder.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lattice_pack_sdk::{Bytes, Content, ErrorCode, Host, OutputFile, PackError, PackResult};

/// Results up to this size travel inside the answer. Larger ones stay files, because one message
/// holds at most 8 MiB.
const MAX_INLINE_BYTES: u64 = 2 * 1024 * 1024;

/// A file that is removed when this value goes away.
#[derive(Debug)]
pub struct Scratch {
    path: PathBuf,
    keep: bool,
}

impl Scratch {
    /// Creates an empty file with a name that nothing else uses.
    pub fn create(extension: &str) -> PackResult<(Self, File)> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("part-{}-{number}.{extension}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| failed(&error))?;
        Ok((Self { path, keep: false }, file))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Turns the finished file into a result called `name`.
    pub fn deliver(mut self, name: &str, media_type: &str) -> PackResult<OutputFile> {
        let size = std::fs::metadata(&self.path)
            .map_err(|error| failed(&error))?
            .len();
        let content = if size <= MAX_INLINE_BYTES {
            Content::Inline(Bytes(
                std::fs::read(&self.path).map_err(|error| failed(&error))?,
            ))
        } else {
            self.keep = true;
            Content::File(self.path.to_string_lossy().into_owned())
        };
        Ok(OutputFile {
            name: name.into(),
            media_type: media_type.into(),
            content,
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.keep {
            drop(std::fs::remove_file(&self.path));
        }
    }
}

/// Error for a work file that cannot be read or written.
pub fn failed(error: &std::io::Error) -> PackError {
    match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
            PackError::new(ErrorCode::LimitExceeded, "the work folder is full")
        }
        _ => PackError::internal(format!("work file: {error}")),
    }
}

/// Stops a long loop once nobody waits for the result.
pub fn checkpoint(host: &dyn Host) -> PackResult<()> {
    if host.cancelled() {
        Err(PackError::new(ErrorCode::Cancelled, "stopped"))
    } else {
        Ok(())
    }
}
