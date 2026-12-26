//! Where a pack writes a result of unknown size.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use lattice_pack_sdk::{Bytes, Content, OutputFile, PackError, PackResult};

/// Results up to this size travel inside the answer; larger ones become files.
const INLINE: usize = 256 * 1024;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A result that starts in memory and moves to the work folder when it grows.
pub struct Sink {
    form: Form,
    folder: PathBuf,
    written: Arc<AtomicU64>,
}

enum Form {
    Memory(Vec<u8>),
    File(BufWriter<File>, String),
}

impl Default for Sink {
    fn default() -> Self {
        Self::in_folder(".")
    }
}

impl Sink {
    /// Files go to `folder`, which is the work folder unless a test says otherwise.
    pub fn in_folder(folder: impl Into<PathBuf>) -> Self {
        Self {
            form: Form::Memory(Vec::new()),
            folder: folder.into(),
            written: Arc::default(),
        }
    }

    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    /// A count that goes on while some library holds the sink.
    pub fn counter(&self) -> Arc<AtomicU64> {
        self.written.clone()
    }

    /// Ends the result and names it for the application.
    pub fn finish(self, name: &str, media_type: &str) -> PackResult<OutputFile> {
        let content = match self.form {
            Form::Memory(bytes) => Content::Inline(Bytes(bytes)),
            Form::File(mut file, path) => {
                file.flush()
                    .map_err(|error| PackError::internal(format!("cannot write: {error}")))?;
                Content::File(path)
            }
        };
        Ok(OutputFile {
            name: name.into(),
            media_type: media_type.into(),
            content,
        })
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Form::Memory(kept) = &self.form {
            if kept.len() + bytes.len() > INLINE {
                let path = format!("result-{}.part", NEXT.fetch_add(1, Ordering::Relaxed));
                let mut file = BufWriter::new(File::create(self.folder.join(&path))?);
                file.write_all(kept)?;
                self.form = Form::File(file, path);
            }
        }
        match &mut self.form {
            Form::Memory(kept) => kept.extend_from_slice(bytes),
            Form::File(file, _) => file.write_all(bytes)?,
        }
        self.written
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.form {
            Form::Memory(_) => Ok(()),
            Form::File(file, _) => file.flush(),
        }
    }
}

/// A plain file name with this stem and extension. Characters that some system refuses go away.
pub fn file_name(stem: &str, extension: &str) -> String {
    let clean: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let clean = clean.trim_matches(['.', ' ']);
    let stem = if clean.is_empty() { "data" } else { clean };
    let name = format!("{stem}.{extension}");
    if lattice_pack_sdk::wire::is_plain_file_name(&name) {
        name
    } else {
        format!("_{name}")
    }
}

/// The part of a file name before its last extension.
pub fn stem(name: &str) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_results_stay_inside_and_large_ones_become_files(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir();
        let mut small = Sink::in_folder(&folder);
        small.write_all(b"abc")?;
        let file = small.finish("a.csv", "text/csv")?;
        assert_eq!(file.content, Content::Inline(Bytes(b"abc".to_vec())));

        let mut large = Sink::in_folder(&folder);
        let part = vec![7_u8; 100_000];
        for _ in 0..5 {
            large.write_all(&part)?;
        }
        assert_eq!(large.written(), 500_000);
        let Content::File(path) = large.finish("a.csv", "text/csv")?.content else {
            return Err("stayed in memory".into());
        };
        let path = folder.join(path);
        assert_eq!(std::fs::read(&path)?, vec![7_u8; 500_000]);
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn names_are_safe_on_every_system() {
        assert_eq!(file_name("매출 2026/1분기", "csv"), "매출 2026_1분기.csv");
        assert_eq!(file_name("..", "csv"), "data.csv");
        assert_eq!(file_name("con", "csv"), "_con.csv");
        assert_eq!(stem("dir/a.b.parquet"), "a.b");
        assert_eq!(stem(".hidden"), ".hidden");
    }
}
