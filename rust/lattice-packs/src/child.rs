//! The process of one native pack, in its sandbox.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use lattice_plugin_api::host::Host;
use lattice_plugin_api::manifest::Manifest;
use lattice_plugin_api::types::{
    ErrorCode, Outcome, PackError, PackResult, Request, PROTOCOL_MAJOR, PROTOCOL_MINOR,
};
use lattice_plugin_api::wire::{dispatch, read_frame, write_frame, Call, Hello, Message, Notice};
use lattice_sandbox::piped::{self, Room};
use serde_json::Value;

use crate::doors::Doors;

const TICK: Duration = Duration::from_millis(20);
const START_LIMIT: Duration = Duration::from_secs(20);
/// Time that a cancelled pack has to answer before it is ended.
const CANCEL_LIMIT: Duration = Duration::from_secs(5);
const MIB: u64 = 1024 * 1024;
/// Messages that wait here. A pack that sends more is slowed down, not buffered.
const MOST_WAITING: usize = 64;

/// Folders where the programs that a manifest names may lie. The user's own `PATH` is not used,
/// since any program there could take a known name.
const PROGRAM_FOLDERS: [&str; 6] = [
    "/Applications/Blender.app/Contents/MacOS",
    "/usr/bin",
    "/bin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/Library/Developer/CommandLineTools/usr/bin",
];

const HOMEBREW_PROGRAMS: &str = "/opt/homebrew/Cellar";

/// Programs from Homebrew load the libraries of each other through these.
const HOMEBREW_LIBRARIES: [&str; 3] = [HOMEBREW_PROGRAMS, "/opt/homebrew/opt", "/opt/homebrew/lib"];

pub(crate) struct Worker {
    child: Child,
    input: std::sync::mpsc::SyncSender<Message>,
    written: Receiver<std::io::Result<()>>,
    messages: Receiver<std::io::Result<Option<Message>>>,
    folder: PathBuf,
    next: u64,
    most_memory: u64,
    /// The process answered its last call, so it can take another.
    healthy: bool,
}

fn failure(message: impl std::fmt::Display) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("the pack process: {message}"),
    )
}

/// Folders that the named programs need: where they lie and what they load.
///
/// A computer may have several of one name, and the pack chooses among them.
fn program_folders(names: &[String]) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let found = names.iter().flat_map(|name| {
        PROGRAM_FOLDERS
            .iter()
            .map(move |folder| Path::new(folder).join(name))
    });
    for path in found {
        let Ok(real) = path.canonicalize() else {
            continue;
        };
        if real.starts_with(HOMEBREW_PROGRAMS) {
            folders.extend(HOMEBREW_LIBRARIES.map(PathBuf::from));
        }
        if let Some(folder) = path.parent() {
            folders.push(folder.to_path_buf());
        }
        let home = real
            .ancestors()
            .find(|folder| folder.extension().is_some_and(|kind| kind == "app"))
            .or_else(|| {
                real.parent()
                    .filter(|folder| folder.ends_with("bin"))
                    .and_then(Path::parent)
            })
            .or_else(|| real.parent());
        if let Some(home) = home.filter(|home| home.components().count() > 2) {
            folders.push(home.to_path_buf());
        }
    }
    folders.sort();
    folders.dedup();
    folders
}

/// Checks that the program that answered is the pack that its signed manifest describes.
fn recognize(hello: &Hello, manifest: &Manifest) -> PackResult<()> {
    if hello.id != manifest.id || hello.version != manifest.version {
        return Err(failure(format!(
            "says it is {} {}",
            hello.id, hello.version
        )));
    }
    let declared = &manifest.protocol;
    if hello.major != declared.major || hello.minor < declared.minor {
        return Err(failure(format!(
            "speaks protocol {}.{}, not the {}.{} it declares",
            hello.major, hello.minor, declared.major, declared.minor
        )));
    }
    Ok(())
}

impl Worker {
    /// Starts the program. `folder` is new and belongs to this process alone.
    pub fn start(
        manifest: &Manifest,
        program: &Path,
        bundle: &Path,
        doors: &Doors,
        folder: PathBuf,
    ) -> PackResult<Self> {
        let (inputs, work) = (folder.join("in"), folder.join("work"));
        std::fs::create_dir_all(&inputs).map_err(failure)?;
        std::fs::create_dir_all(work.join("tmp")).map_err(failure)?;
        let work = work.canonicalize().map_err(failure)?;
        let native = manifest.capabilities.native.clone().unwrap_or_default();
        let mut read = vec![bundle.to_path_buf(), inputs];
        let programs = program_folders(&native.child_processes);
        let path = programs
            .iter()
            .map(|folder| folder.join("bin").to_string_lossy().into_owned())
            .chain(PROGRAM_FOLDERS.map(str::to_owned))
            .collect::<Vec<_>>()
            .join(":");
        read.extend(programs);
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let memory = u64::from(manifest.limits.memory_mib) * MIB;
        let room = Room {
            program: program.to_path_buf(),
            cwd: work.clone(),
            read,
            write: vec![work.clone()],
            env: vec![
                ("PATH".into(), path),
                ("HOME".into(), text(&work)),
                ("TMPDIR".into(), text(&work.join("tmp"))),
                ("LANG".into(), "C.UTF-8".into()),
            ],
            loopback: native.loopback,
            children: !native.child_processes.is_empty(),
            gpu: native.gpu,
            sockets: doors.sockets.clone(),
            devices: doors.devices.clone(),
            // WHY: threads and mapped files take addresses without memory, so the space is larger than the limit.
            address_space: Some(memory.saturating_mul(4).max(4096 * MIB)),
            file_size: u64::from(manifest.limits.output_mib.max(1)) * MIB * 4,
        };
        let mut child = piped::command(&room)
            .map_err(failure)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failure)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failure("no connection"));
        };
        let (sender, messages) = sync_channel(MOST_WAITING);
        let (requests, writes) = sync_channel::<Message>(1);
        let (answers, written) = sync_channel(1);
        let mut worker = Self {
            child,
            input: requests,
            written,
            messages,
            folder,
            next: 0,
            most_memory: memory,
            healthy: true,
        };
        std::thread::Builder::new()
            .name("pack-input".into())
            .spawn(move || {
                let mut input = input;
                while let Ok(message) = writes.recv() {
                    let result = write_frame(&mut input, &message);
                    drop(message);
                    if answers.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(failure)?;
        std::thread::Builder::new()
            .name("pack-output".into())
            .spawn(move || {
                let mut output = BufReader::new(output);
                loop {
                    let message = read_frame::<Message>(&mut output);
                    let last = !matches!(message, Ok(Some(_)));
                    if sender.send(message).is_err() || last {
                        break;
                    }
                }
            })
            .map_err(failure)?;
        worker.greet(manifest, &work)?;
        Ok(worker)
    }

    fn greet(&mut self, manifest: &Manifest, work: &Path) -> PackResult<()> {
        let call = Call::Initialize {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
            work_dir: work.to_string_lossy().into_owned(),
        };
        let hello = self.call(call, None, START_LIMIT)?;
        let hello: Hello = serde_json::from_value(hello).map_err(failure)?;
        recognize(&hello, manifest)
    }

    pub fn inputs(&self) -> PathBuf {
        self.folder.join("in")
    }

    pub fn work(&self) -> PathBuf {
        self.folder.join("work")
    }

    /// Runs one action. After an error of the connection the process is not used again.
    pub fn invoke(
        &mut self,
        manifest: &Manifest,
        request: &Request,
        host: &dyn Host,
    ) -> PackResult<Outcome> {
        let call = Call::Invoke {
            invocation: self.next + 1,
            request: Box::new(request.clone()),
        };
        let limit = Duration::from_millis(manifest.limits.timeout_ms.into());
        let outcome = self.call(call, Some(host), limit)?;
        serde_json::from_value(outcome)
            .map_err(|error| PackError::internal(format!("unreadable result: {error}")))
    }

    /// True while the process waits for the next call.
    pub fn is_ready(&mut self) -> bool {
        self.healthy && matches!(self.child.try_wait(), Ok(None))
    }

    fn send(
        &mut self,
        message: Message,
        deadline: Instant,
        host: Option<&dyn Host>,
    ) -> PackResult<()> {
        self.input.try_send(message).map_err(failure)?;
        loop {
            if host.is_some_and(Host::cancelled) {
                return Err(PackError::new(
                    ErrorCode::Cancelled,
                    "the run was cancelled",
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PackError::new(ErrorCode::TimedOut, "pack input timed out"));
            }
            if lattice_sandbox::limits::resident_bytes(self.child.id())
                .is_some_and(|bytes| bytes > self.most_memory)
            {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "the pack used too much memory",
                ));
            }
            match self.written.recv_timeout(left.min(TICK)) {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::InvalidData => {
                    return Err(PackError::new(ErrorCode::LimitExceeded, error.to_string()))
                }
                Ok(Err(error)) => return Err(failure(error)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(error) => return Err(failure(error)),
            }
        }
    }

    fn call(&mut self, call: Call, host: Option<&dyn Host>, limit: Duration) -> PackResult<Value> {
        self.next += 1;
        self.healthy = false;
        let id = self.next;
        let mut deadline = Instant::now() + limit;
        self.send(Message::Call { id, call }, deadline, host)?;
        let mut told = false;
        loop {
            if !told && host.is_some_and(Host::cancelled) {
                told = true;
                deadline = deadline.min(Instant::now() + CANCEL_LIMIT);
                self.send(
                    Message::Notice {
                        invocation: id,
                        notice: Notice::Cancel,
                    },
                    deadline,
                    None,
                )?;
            }
            if Instant::now() > deadline {
                let (code, text) = if told {
                    (ErrorCode::Cancelled, "the run was cancelled")
                } else {
                    (ErrorCode::TimedOut, "took too long")
                };
                return Err(PackError::new(code, text));
            }
            let memory = lattice_sandbox::limits::resident_bytes(self.child.id());
            if memory.is_some_and(|bytes| bytes > self.most_memory) {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "the pack used too much memory",
                ));
            }
            let message = match self.messages.recv_timeout(TICK) {
                Ok(Ok(Some(message))) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(Err(error)) => return Err(failure(error)),
                Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(failure("ended before it answered"));
                }
            };
            match (message, host) {
                (
                    Message::Answer {
                        id: answered,
                        answer,
                    },
                    _,
                ) if answered == id => {
                    self.healthy = true;
                    return answer.into();
                }
                (Message::Ask { id, call, .. }, Some(host)) => {
                    let asked = Instant::now();
                    let answer = dispatch(host, call);
                    deadline += asked.elapsed();
                    let sent = self.send(
                        Message::Answer {
                            id,
                            answer: answer.into(),
                        },
                        deadline,
                        Some(host),
                    );
                    match sent {
                        Err(error) if error.code == ErrorCode::LimitExceeded => {
                            self.send(
                                Message::Answer {
                                    id,
                                    answer: Err(error).into(),
                                },
                                deadline,
                                Some(host),
                            )?;
                        }
                        other => other?,
                    }
                }
                (Message::Notice { notice, .. }, host) => match (notice, host) {
                    (Notice::Progress { permille, message }, Some(host)) => {
                        host.progress(permille, &message);
                    }
                    (Notice::Log { level, message }, Some(host)) => host.log(level, &message),
                    _ => {}
                },
                _ => return Err(failure("sent a message out of turn")),
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        piped::end_session(self.child.id());
        drop(self.child.kill());
        drop(self.child.wait());
        if let Err(error) = std::fs::remove_dir_all(&self.folder) {
            tracing::warn!("a pack left {}: {error}", self.folder.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_must_be_the_pack_and_speak_the_protocol_of_its_manifest() {
        let text = serde_json::json!({"en": "Quiet", "ko": "조용"});
        let manifest = serde_json::json!({
            "schema": "lattice.pack.v1", "id": "quiet", "version": "1.0.0", "kind": "native",
            "pool": "data", "protocol": {"major": 3, "minor": 0}, "name": text,
            "description": text, "license": "MIT",
            "capabilities": {"native": {}},
            "limits": {"memory_mib": 64, "timeout_ms": 1000, "output_mib": 1},
            "actions": [{
                "name": "run", "title": text, "description": text,
                "input": {"type": "object", "additionalProperties": false, "properties": {}},
                "output": {"type": "object", "additionalProperties": false, "properties": {}}
            }]
        });
        let manifest = Manifest::parse(manifest.to_string().as_bytes()).expect("manifest");
        let answer = |id: &str, major, minor| {
            let hello = Hello {
                id: id.into(),
                version: "1.0.0".into(),
                major,
                minor,
            };
            recognize(&hello, &manifest).map_err(|error| error.message)
        };
        assert_eq!(answer("quiet", 3, 0), Ok(()));
        assert_eq!(answer("quiet", 3, 4), Ok(()));
        assert!(answer("other", 3, 0).unwrap_err().contains("says it is"));
        for major in [2, 4] {
            let refused = answer("quiet", major, 0).unwrap_err();
            assert!(refused.contains("speaks protocol"), "{refused}");
        }
    }
}
