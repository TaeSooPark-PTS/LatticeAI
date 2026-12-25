//! The media programs of this computer, always run inside the sandbox.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use pack_confine::{
    find_program, run_with, spawn, ConfineError, Finished, Limits, Running, Spec, Stop,
};

const MIB: usize = 1024 * 1024;
/// Notes of a program that are kept to explain a failure.
const MAX_NOTES: u64 = 256 * 1024;

/// FFmpeg and its sibling that describes files.
#[derive(Debug, Clone)]
pub struct Tools {
    convert: PathBuf,
    describe: PathBuf,
}

fn confined(error: &ConfineError) -> PackError {
    let code = match error {
        ConfineError::Unavailable(_) => ErrorCode::Unsupported,
        _ => ErrorCode::Unavailable,
    };
    PackError::new(code, error.to_string())
}

/// Answers an error once nobody waits for the result.
pub type Check<'a> = &'a dyn Fn() -> PackResult<()>;

/// Arguments of a command, from text and paths.
#[derive(Debug, Clone, Default)]
pub struct Args(Vec<OsString>);

impl Args {
    pub fn of(words: &[&str]) -> Self {
        Self::default().and(words)
    }

    #[must_use]
    pub fn and(mut self, words: &[&str]) -> Self {
        self.0.extend(words.iter().map(OsString::from));
        self
    }

    #[must_use]
    pub fn path(mut self, path: &Path) -> Self {
        self.0.push(path.into());
        self
    }
}

fn stopped(stop: Stop) -> PackError {
    match stop {
        Stop::Cancelled => PackError::new(ErrorCode::Cancelled, "stopped"),
        Stop::Cpu | Stop::Wall => PackError::new(ErrorCode::TimedOut, "the video took too long"),
        other => PackError::new(
            ErrorCode::LimitExceeded,
            format!("the video program used too much: {}", other.name()),
        ),
    }
}

/// The last lines that a program wrote, without the paths of this computer.
fn reason(notes: &[u8]) -> String {
    let text = String::from_utf8_lossy(notes);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty() && !line.contains('/'))
        .unwrap_or("it cannot be decoded");
    line.chars().take(300).collect()
}

impl Tools {
    pub fn find() -> PackResult<Self> {
        let found = |name: &str| {
            find_program(&[name]).ok_or_else(|| {
                PackError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "`{name}` is not installed on this computer; only uncompressed Y4M video \
                         works without it"
                    ),
                )
            })
        };
        Ok(Self {
            convert: found("ffmpeg")?,
            describe: found("ffprobe")?,
        })
    }

    fn spec(program: &Path, args: Args, input: Option<&Path>, output: usize) -> PackResult<Spec> {
        let here = std::env::current_dir()
            .and_then(|here| here.canonicalize())
            .map_err(|error| PackError::internal(format!("work folder: {error}")))?;
        Ok(Spec {
            program: program.to_path_buf(),
            args: args.0,
            cwd: here.clone(),
            env: vec![
                ("HOME".into(), here.clone().into()),
                ("TMPDIR".into(), here.clone().into()),
                ("LANG".into(), "C.UTF-8".into()),
            ],
            read: input.map(Path::to_path_buf).into_iter().collect(),
            write: vec![here],
            limits: Limits {
                cpu_ms: 8 * 3_600_000,
                wall_ms: 3_600_000,
                memory_mib: 4_096,
                processes: 4,
                disk_mib: 16_384,
                output_bytes: output,
            },
            sparse_memory: true,
            ..Spec::default()
        })
    }

    fn run(host: &dyn Host, program: &Path, args: Args, input: &Path) -> PackResult<Finished> {
        let spec = Self::spec(program, args, Some(input), 512 * MIB)?;
        let finished = run_with(&spec, &|| host.cancelled()).map_err(|error| confined(&error))?;
        match finished.stop {
            Some(stop) => Err(stopped(stop)),
            None => Ok(finished),
        }
    }

    /// Runs FFprobe and answers what it wrote.
    pub fn describe(&self, host: &dyn Host, args: Args, input: &Path) -> PackResult<Vec<u8>> {
        let finished = Self::run(host, &self.describe, args.path(input), input)?;
        if finished.succeeded() {
            Ok(finished.stdout)
        } else {
            Err(PackError::invalid(format!(
                "not a readable video: {}",
                reason(&finished.stderr)
            )))
        }
    }

    /// Runs FFmpeg to its end.
    pub fn convert(&self, host: &dyn Host, args: Args, input: &Path) -> PackResult<Finished> {
        let finished = Self::run(host, &self.convert, args, input)?;
        if finished.succeeded() {
            Ok(finished)
        } else {
            Err(PackError::new(
                ErrorCode::Unsupported,
                format!("the video program failed: {}", reason(&finished.stderr)),
            ))
        }
    }

    /// Runs FFmpeg and hands over its output in parts of `size` bytes, until `each` answers false.
    pub fn stream(
        &self,
        check: Check<'_>,
        args: Args,
        input: &Path,
        size: usize,
        mut each: impl FnMut(&[u8]) -> PackResult<bool>,
    ) -> PackResult<()> {
        let spec = Self::spec(&self.convert, args, Some(input), usize::MAX)?;
        let mut running = spawn(&spec).map_err(|error| confined(&error))?;
        drop(running.stdin.take());
        let (Some(mut output), Some(notes)) = (running.stdout.take(), running.stderr.take()) else {
            return Err(PackError::internal("the video program has no output"));
        };
        let notes = keep_notes(notes)?;
        let mut part = vec![0; size];
        loop {
            check()?;
            match output.read_exact(&mut part) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(error) => return Err(PackError::internal(error.to_string())),
            }
            if !each(&part)? {
                return Ok(());
            }
        }
        ended(running, notes)
    }

    /// Starts FFmpeg and lets it read from its standard input.
    pub fn feed(&self, args: Args) -> PackResult<Feed> {
        let spec = Self::spec(&self.convert, args, None, 512 * MIB)?;
        let mut running = spawn(&spec).map_err(|error| confined(&error))?;
        let (Some(input), Some(notes)) = (running.stdin.take(), running.stderr.take()) else {
            return Err(PackError::internal("the video program has no input"));
        };
        drop(running.stdout.take());
        Ok(Feed(Some((running, input, keep_notes(notes)?))))
    }
}

type Notes = std::thread::JoinHandle<Vec<u8>>;

fn keep_notes(notes: impl Read + Send + 'static) -> PackResult<Notes> {
    std::thread::Builder::new()
        .name("video-notes".into())
        .spawn(move || {
            let mut notes = notes;
            let mut kept = Vec::new();
            drop((&mut notes).take(MAX_NOTES).read_to_end(&mut kept));
            drop(std::io::copy(&mut notes, &mut std::io::sink()));
            kept
        })
        .map_err(|error| PackError::internal(error.to_string()))
}

fn ended(running: Running, notes: Notes) -> PackResult<()> {
    let closed = running.wait().map_err(|error| confined(&error))?;
    let notes = notes.join().unwrap_or_default();
    match (closed.stop, closed.ending) {
        (Some(stop), _) => Err(stopped(stop)),
        (None, pack_confine::Ending::Exit(0)) => Ok(()),
        _ => Err(PackError::new(
            ErrorCode::Unsupported,
            format!("the video program failed: {}", reason(&notes)),
        )),
    }
}

/// A running FFmpeg that is given its input piece by piece. It is stopped when this value goes.
pub struct Feed(Option<(Running, std::process::ChildStdin, Notes)>);

impl Feed {
    pub fn write(&mut self, bytes: &[u8]) -> PackResult<()> {
        let taken = self
            .0
            .as_mut()
            .is_some_and(|(_, input, _)| input.write_all(bytes).is_ok());
        if taken {
            return Ok(());
        }
        self.close()?;
        Err(PackError::internal("the video program ended too early"))
    }

    pub fn finish(mut self) -> PackResult<()> {
        self.close()
    }

    fn close(&mut self) -> PackResult<()> {
        let Some((running, input, notes)) = self.0.take() else {
            return Ok(());
        };
        drop(input);
        ended(running, notes)
    }
}
