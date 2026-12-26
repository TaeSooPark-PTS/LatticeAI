//! Writes OTLP JSON lines, in memory while they are few and into the work folder when they grow.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use lattice_pack_sdk::{Bytes, Content, ErrorCode, OutputFile, PackError, PackResult};

use crate::model::{Item, Origin};
use crate::write::Batch;

/// Results up to this size travel inside the answer; larger ones become files.
const INLINE: usize = 256 * 1024;
/// What the application takes from one run.
pub const MOST: u64 = 1_024 * 1_024 * 1_024;

/// Puts neighbours of the same origin into one line, as exporters do.
pub struct Lines {
    folder: PathBuf,
    most: u64,
    batch: Option<Batch>,
    kept: Vec<u8>,
    file: Option<BufWriter<File>>,
    pub written: u64,
    pub items: u64,
}

impl Lines {
    pub fn new(most: u64) -> Self {
        Self {
            folder: ".".into(),
            most: most.min(MOST),
            batch: None,
            kept: Vec::new(),
            file: None,
            written: 0,
            items: 0,
        }
    }

    pub fn add(&mut self, origin: &Origin, item: &Item) -> PackResult<()> {
        if self
            .batch
            .as_ref()
            .is_some_and(|batch| !batch.takes(origin, item))
        {
            self.end_line()?;
        }
        self.batch
            .get_or_insert_with(|| Batch::new(origin, item))
            .add(item);
        self.items += 1;
        Ok(())
    }

    /// Writes what is waiting.
    pub fn end_line(&mut self) -> PackResult<()> {
        let Some(batch) = self.batch.take() else {
            return Ok(());
        };
        let mut line = batch.line().into_bytes();
        line.push(b'\n');
        if self.written + line.len() as u64 > self.most {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "the result would be larger than allowed; choose less with `filter`",
            ));
        }
        self.written += line.len() as u64;
        let broken = |error: std::io::Error| PackError::internal(format!("cannot write: {error}"));
        if self.file.is_none() && self.kept.len() + line.len() > INLINE {
            let file = File::create(self.folder.join(NAME)).map_err(broken)?;
            let mut file = BufWriter::new(file);
            file.write_all(&self.kept).map_err(broken)?;
            self.kept = Vec::new();
            self.file = Some(file);
        }
        match &mut self.file {
            Some(file) => file.write_all(&line).map_err(broken),
            None => {
                self.kept.extend_from_slice(&line);
                Ok(())
            }
        }
    }

    pub fn finish(mut self, name: &str) -> PackResult<OutputFile> {
        self.end_line()?;
        let content = match self.file {
            None => Content::Inline(Bytes(self.kept)),
            Some(mut file) => {
                file.flush()
                    .map_err(|error| PackError::internal(format!("cannot write: {error}")))?;
                Content::File(NAME.into())
            }
        };
        Ok(OutputFile {
            name: name.into(),
            media_type: "application/x-ndjson".into(),
            content,
        })
    }
}

const NAME: &str = "result.part";
