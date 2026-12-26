//! Arrow files and a running pack for the tests of the data packs.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use arrow::array::{ArrayRef, RecordBatch};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::wire::{dispatch, read_frame, write_frame, Call, Message, Notice};
use lattice_pack_sdk::{
    Content, Outcome, PackError, PackResult, Request, PROTOCOL_MAJOR, PROTOCOL_MINOR,
};
use serde_json::Value;

use crate::sink::Sink;
use crate::write::{Format, TableWriter, WriteOptions};

pub const ARROW: &str = "application/vnd.apache.arrow.file";

pub fn problem(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

/// An Arrow file with one batch of these columns.
pub fn arrow_file(columns: Vec<(&str, ArrayRef)>) -> PackResult<Vec<u8>> {
    table_file(columns, Format::Arrow)
}

pub fn table_file(columns: Vec<(&str, ArrayRef)>, format: Format) -> PackResult<Vec<u8>> {
    let columns = columns
        .into_iter()
        .map(|(name, column)| (name, column, true));
    let batch = RecordBatch::try_from_iter_with_nullable(columns).map_err(problem)?;
    batches_file(&[batch], format, &WriteOptions::default())
}

pub fn batches_file(
    batches: &[RecordBatch],
    format: Format,
    options: &WriteOptions,
) -> PackResult<Vec<u8>> {
    let folder = Folder::new()?;
    let first = batches.first().ok_or_else(|| problem("no batch"))?;
    let mut writer = TableWriter::new(Sink::in_folder(&folder.0), first.schema(), format, options)?;
    for batch in batches {
        writer.write(batch)?;
    }
    content(&writer.finish("test")?.content, &folder.0)
}

/// Bytes of a result, wherever it is.
pub fn content(content: &Content, folder: &Path) -> PackResult<Vec<u8>> {
    match content {
        Content::Inline(bytes) => Ok(bytes.0.clone()),
        Content::File(path) => std::fs::read(folder.join(path)).map_err(problem),
    }
}

/// An empty folder that goes away with this value.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> PackResult<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("lattice-data-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).map_err(problem)?;
        Ok(Self(folder))
    }

    /// Puts a file here and points an input at it, as the application does.
    pub fn place(&self, request: &mut Request, slot: &str, bytes: &[u8]) -> PackResult<()> {
        let blob = request
            .blobs
            .iter_mut()
            .find(|blob| blob.slot == slot && blob.path.is_none())
            .ok_or_else(|| problem(format!("no input `{slot}`")))?;
        let path = self.0.join(format!("input-{:?}", blob.id));
        std::fs::write(&path, bytes).map_err(problem)?;
        blob.size = bytes.len() as u64;
        blob.path = Some(path.to_string_lossy().into_owned());
        Ok(())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// A pack that runs as its own process and stays between actions, as in the application.
pub struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pub work: Folder,
    calls: u64,
}

impl Process {
    pub fn start(program: &str) -> PackResult<Self> {
        Self::start_command(Command::new(program))
    }

    /// Starts a prepared command, for example one that a shell limits.
    pub fn start_command(mut command: Command) -> PackResult<Self> {
        let work = Folder::new()?;
        let mut child = command
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(problem)?;
        let closed = || problem("no pipe");
        let input = child.stdin.take().ok_or_else(closed)?;
        let output = BufReader::new(child.stdout.take().ok_or_else(closed)?);
        let mut process = Self {
            child,
            input,
            output,
            work,
            calls: 0,
        };
        let hello = Call::Initialize {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
            work_dir: process.work.0.to_string_lossy().into_owned(),
        };
        process.call(None, hello)?;
        Ok(process)
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Runs an action and says how long it took on this side of the pipe.
    pub fn invoke(
        &mut self,
        host: &MemoryHost,
        request: &Request,
    ) -> PackResult<(Outcome, Duration)> {
        let call = Call::Invoke {
            invocation: self.calls + 1,
            request: Box::new(request.clone()),
        };
        let started = Instant::now();
        let answer = self.call(Some(host), call)?;
        let took = started.elapsed();
        Ok((serde_json::from_value(answer).map_err(problem)?, took))
    }

    fn call(&mut self, host: Option<&MemoryHost>, call: Call) -> PackResult<Value> {
        self.calls += 1;
        let id = self.calls;
        self.send(&Message::Call { id, call })?;
        loop {
            let message = read_frame::<Message>(&mut self.output)
                .map_err(problem)?
                .ok_or_else(|| problem("the pack ended"))?;
            match (message, host) {
                (
                    Message::Answer {
                        id: answered,
                        answer,
                    },
                    _,
                ) if answered == id => {
                    return answer.into();
                }
                (Message::Ask { id, call, .. }, Some(host)) => {
                    let answer = dispatch(host, call).into();
                    self.send(&Message::Answer { id, answer })?;
                }
                (
                    Message::Notice {
                        notice: Notice::Progress { .. } | Notice::Log { .. },
                        ..
                    },
                    _,
                ) => {}
                (other, _) => return Err(problem(format!("unexpected: {other:?}"))),
            }
        }
    }

    fn send(&mut self, message: &Message) -> PackResult<()> {
        write_frame(&mut self.input, message).map_err(problem)
    }

    /// Most memory that the process held at once, in bytes.
    #[cfg(target_os = "linux")]
    pub fn peak_memory(&self) -> PackResult<u64> {
        let status =
            std::fs::read_to_string(format!("/proc/{}/status", self.id())).map_err(problem)?;
        status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|rest| rest.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
            .map(|kib| kib * 1024)
            .ok_or_else(|| problem("no VmHWM"))
    }

    /// Most memory that the process held at once, in bytes.
    #[cfg(target_os = "macos")]
    pub fn peak_memory(&self) -> PackResult<u64> {
        let report = std::process::Command::new("/usr/bin/footprint")
            .args(["-f", "bytes", "-p", &self.id().to_string()])
            .output()
            .map_err(problem)?;
        String::from_utf8_lossy(&report.stdout)
            .lines()
            .find_map(|line| line.trim().strip_prefix("phys_footprint_peak:"))
            .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
            .ok_or_else(|| problem("no phys_footprint_peak"))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}
