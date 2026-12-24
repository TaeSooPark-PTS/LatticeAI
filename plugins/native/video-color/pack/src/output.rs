//! Hands results over: small ones in the answer, large ones as files in the work folder.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicU32, Ordering};

use lattice_pack_sdk::{Bytes, Content, ErrorCode, OutputFile, PackError, PackResult};

const MAX_INLINE_BYTES: u64 = 2 * 1024 * 1024;

/// Hands over bytes that are in memory.
pub fn deliver(name: &str, media_type: &str, bytes: Vec<u8>) -> PackResult<OutputFile> {
    let content = if bytes.len() as u64 > MAX_INLINE_BYTES {
        let mut file = WorkFile::create()?;
        file.write(&bytes)?;
        file.finish()?
    } else {
        Content::Inline(Bytes(bytes))
    };
    Ok(OutputFile {
        name: name.into(),
        media_type: media_type.into(),
        content,
    })
}

/// A file in the work folder, which is the current folder. It goes away unless it is delivered.
#[derive(Debug)]
pub struct WorkFile {
    path: String,
    out: Option<BufWriter<File>>,
}

impl WorkFile {
    pub fn create() -> PackResult<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = format!("color-{}-{number}.part", std::process::id());
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| failed(&error))?;
        Ok(Self {
            path,
            out: Some(BufWriter::with_capacity(1 << 20, file)),
        })
    }

    pub fn write(&mut self, bytes: &[u8]) -> PackResult<()> {
        self.out
            .as_mut()
            .map_or(Ok(()), |out| out.write_all(bytes))
            .map_err(|error| failed(&error))
    }

    pub fn deliver(self, name: &str, media_type: &str) -> PackResult<OutputFile> {
        Ok(OutputFile {
            name: name.into(),
            media_type: media_type.into(),
            content: self.finish()?,
        })
    }

    fn finish(mut self) -> PackResult<Content> {
        self.out
            .as_mut()
            .map_or(Ok(()), Write::flush)
            .map_err(|error| failed(&error))?;
        let size = std::fs::metadata(&self.path)
            .map_err(|error| failed(&error))?
            .len();
        if size <= MAX_INLINE_BYTES {
            let bytes = std::fs::read(&self.path).map_err(|error| failed(&error))?;
            return Ok(Content::Inline(Bytes(bytes)));
        }
        self.out = None;
        Ok(Content::File(self.path.clone()))
    }
}

impl Drop for WorkFile {
    fn drop(&mut self) {
        if self.out.take().is_some() {
            drop(std::fs::remove_file(&self.path));
        }
    }
}

fn failed(error: &std::io::Error) -> PackError {
    match error.kind() {
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
            PackError::new(ErrorCode::LimitExceeded, "the work folder is full")
        }
        _ => PackError::internal(format!("work file: {error}")),
    }
}
