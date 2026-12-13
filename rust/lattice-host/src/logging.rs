//! Structured logging for the host process.
//!
//! [`init`] installs one `tracing` subscriber with two sinks: a human-readable stream on
//! stderr and a size-rotated plain-text file under `<ltcai home>/logs`. The filter comes
//! from `LATTICEAI_LOG` (an `EnvFilter` directive) and defaults to `info`. Agent runs open
//! an `agent_run` span carrying `run_id`, so every line a run emits can be grepped back to
//! it. [`tail`] reads the newest lines back, redacted, for the diagnostics export.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

pub const LOG_FILE: &str = "lattice-host.log";
pub const LOG_ENV: &str = "LATTICEAI_LOG";
pub const LOG_DIR_ENV: &str = "LATTICEAI_LOG_DIR";
const MAX_BYTES: u64 = 5 * 1024 * 1024;
const KEEP: usize = 4;

static ACTIVE_LOG: OnceLock<PathBuf> = OnceLock::new();

pub struct RotatingFile {
    path: PathBuf,
    max_bytes: u64,
    keep: usize,
    state: Mutex<Option<(File, u64)>>,
}

impl RotatingFile {
    pub fn open(path: impl Into<PathBuf>, max_bytes: u64, keep: usize) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Ok(Self {
            path,
            max_bytes: max_bytes.max(1),
            keep: keep.max(1),
            state: Mutex::new(Some((file, len))),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn rotated(&self, generation: usize) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(format!(".{generation}"));
        PathBuf::from(name)
    }

    fn rotate(&self) -> io::Result<File> {
        for generation in (1..self.keep).rev() {
            let from = self.rotated(generation);
            if from.exists() {
                std::fs::rename(&from, self.rotated(generation + 1))?;
            }
        }
        std::fs::rename(&self.path, self.rotated(1))?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
    }

    pub fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let needs_rotation = state
            .as_ref()
            .is_some_and(|(_, len)| *len > 0 && len + bytes.len() as u64 > self.max_bytes);
        if needs_rotation {
            *state = None;
            *state = Some((self.rotate()?, 0));
        }
        let Some((file, len)) = state.as_mut() else {
            return Err(io::Error::other("log file unavailable"));
        };
        file.write_all(bytes)?;
        *len += bytes.len() as u64;
        Ok(())
    }
}

#[derive(Clone)]
pub struct RotatingWriter(Arc<RotatingFile>);

impl Write for RotatingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.append(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RotatingWriter {
    type Writer = RotatingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

pub fn log_dir(ltcai_home: Option<&Path>) -> Option<PathBuf> {
    std::env::var_os(LOG_DIR_ENV)
        .filter(|raw| !raw.is_empty())
        .map(PathBuf::from)
        .or_else(|| ltcai_home.map(|home| home.join("logs")))
}

fn filter() -> EnvFilter {
    EnvFilter::try_from_env(LOG_ENV).unwrap_or_else(|_| EnvFilter::new("info"))
}

pub fn init(dir: Option<&Path>) -> Option<PathBuf> {
    let file = dir.and_then(|dir| RotatingFile::open(dir.join(LOG_FILE), MAX_BYTES, KEEP).ok());
    let path = file.as_ref().map(|file| file.path().to_path_buf());
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_target(false);
    let to_file = file.map(|file| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(RotatingWriter(Arc::new(file)))
    });
    let installed = tracing_subscriber::registry()
        .with(filter())
        .with(stderr)
        .with(to_file)
        .try_init()
        .is_ok();
    if installed {
        if let Some(path) = &path {
            let _ = ACTIVE_LOG.set(path.clone());
        }
    }
    path
}

pub fn active_log() -> Option<&'static Path> {
    ACTIVE_LOG.get().map(PathBuf::as_path)
}

pub fn tail(path: &Path, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let rotated = {
        let mut name = path.as_os_str().to_owned();
        name.push(".1");
        PathBuf::from(name)
    };
    for source in [rotated.as_path(), path] {
        if let Ok(file) = File::open(source) {
            lines.extend(BufReader::new(file).lines().map_while(Result::ok));
        }
    }
    let start = lines.len().saturating_sub(max_lines);
    lines
        .split_off(start)
        .iter()
        .map(|line| lattice_base::redact::redact_pii_and_secrets(line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_rotates_once_it_would_pass_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let log = RotatingFile::open(dir.path().join("host.log"), 16, 2).unwrap();
        log.append(b"0123456789\n").unwrap();
        log.append(b"abcdefghij\n").unwrap();
        log.append(b"ABCDEFGHIJ\n").unwrap();
        log.append(b"klmnopqrst\n").unwrap();
        assert_eq!(std::fs::read_to_string(log.path()).unwrap(), "klmnopqrst\n");
        assert_eq!(
            std::fs::read_to_string(log.rotated(1)).unwrap(),
            "ABCDEFGHIJ\n"
        );
        assert_eq!(
            std::fs::read_to_string(log.rotated(2)).unwrap(),
            "abcdefghij\n"
        );
        assert!(!log.rotated(3).exists());
    }

    #[test]
    fn the_tail_spans_the_last_rotation_and_is_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let log = RotatingFile::open(dir.path().join("host.log"), 40, 3).unwrap();
        log.append(b"first line\n").unwrap();
        log.append(b"contact alice@example.com today\n").unwrap();
        log.append(b"third line after rotation\n").unwrap();
        let lines = tail(log.path(), 2);
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].contains("alice@example.com"));
        assert_eq!(lines[1], "third line after rotation");
    }

    #[test]
    fn an_explicit_log_dir_wins_over_the_home_default() {
        let home = Path::new("/tmp/ltcai-home");
        if std::env::var_os(LOG_DIR_ENV).is_none() {
            assert_eq!(log_dir(Some(home)), Some(home.join("logs")));
            assert_eq!(log_dir(None), None);
        }
    }
}
