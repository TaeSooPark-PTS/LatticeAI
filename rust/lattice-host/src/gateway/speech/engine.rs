//! The process that holds the speech models, seen from the application.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use lattice_base::resource::tasks::spawn_service;
use lattice_base::resource::WorkClass;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_inferd::daemon::{Frame, PROTOCOL};
use lattice_ipc_proto::{read_frame, write_frame};
use lattice_sandbox::piped::{self, Room};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const PROGRAM: &str = "lattice-inferd";
/// Messages that wait in either direction. A side that sends more is slowed down.
const MOST_WAITING: usize = 256;
const GREETING: u64 = 0;

/// Both ends of a running speech process.
pub struct Pipes {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    pub child: Option<Child>,
}

/// Starts a speech process.
pub trait Connector: Send + Sync + 'static {
    fn connect(&self) -> HarnessResult<Pipes>;
    /// Why speech cannot work here, when it cannot.
    fn missing(&self) -> Option<String> {
        None
    }
}

/// The program that is installed with this application. It has no network and may read nothing
/// but the models.
pub struct SpeechProgram {
    program: Option<PathBuf>,
    models: PathBuf,
}

impl SpeechProgram {
    pub fn installed(models: PathBuf) -> Self {
        Self::at(lattice_base::helpers::find(PROGRAM), models)
    }

    pub fn at(program: Option<PathBuf>, models: PathBuf) -> Self {
        Self { program, models }
    }
}

impl Connector for SpeechProgram {
    fn connect(&self) -> HarnessResult<Pipes> {
        let Some(program) = &self.program else {
            return Err(HarnessError::unsupported("speech, its program is missing"));
        };
        std::fs::create_dir_all(&self.models)
            .map_err(|error| HarnessError::internal(format!("the speech models: {error}")))?;
        let models = self
            .models
            .canonicalize()
            .map_err(|error| HarnessError::internal(format!("the speech models: {error}")))?;
        let mut command = piped::command(&Room {
            program: program.clone(),
            cwd: models.clone(),
            read: vec![models.clone()],
            ..Room::default()
        })?;
        command
            .arg("--models")
            .arg(models)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                HarnessError::unsupported(format!("speech, its program did not start: {error}"))
            })?;
        match (child.stdout.take(), child.stdin.take()) {
            (Some(reader), Some(writer)) => Ok(Pipes {
                reader: Box::new(reader),
                writer: Box::new(writer),
                child: Some(child),
            }),
            _ => Err(HarnessError::internal("the speech process has no pipes")),
        }
    }

    fn missing(&self) -> Option<String> {
        if self.program.is_none() {
            return Some("not_installed".into());
        }
        (!piped::is_enforced()).then(|| "no_sandbox".into())
    }
}

struct Link {
    calls: mpsc::Sender<Frame>,
    frames: mpsc::Receiver<Value>,
    pumps: [JoinHandle<()>; 2],
    _child: Option<Child>,
}

impl Drop for Link {
    fn drop(&mut self) {
        for pump in &self.pumps {
            pump.abort();
        }
    }
}

/// One speech process that starts at the first call and again after it ended.
pub struct Engine {
    connector: Arc<dyn Connector>,
    link: Option<Link>,
    next: u64,
}

impl Engine {
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            link: None,
            next: GREETING + 1,
        }
    }

    /// Ends the process. The next call starts another.
    pub fn end(&mut self) {
        self.link = None;
    }

    pub fn is_running(&self) -> bool {
        self.link.is_some()
    }

    fn open(&self) -> HarnessResult<Link> {
        let Pipes {
            mut reader,
            mut writer,
            child,
        } = self.connector.connect()?;
        let (calls, mut queue) = mpsc::channel::<Frame>(MOST_WAITING);
        let (tell, frames) = mpsc::channel::<Value>(MOST_WAITING);
        let writes = spawn_service("speech.write", WorkClass::Foreground, async move {
            while let Some(frame) = queue.recv().await {
                if write_frame(&mut writer, &frame).await.is_err() {
                    return;
                }
            }
        });
        let reads = spawn_service("speech.read", WorkClass::Foreground, async move {
            while let Ok(Some(frame)) = read_frame::<_, Value>(&mut reader).await {
                if tell.send(frame).await.is_err() {
                    return;
                }
            }
        });
        Ok(Link {
            calls,
            frames,
            pumps: [writes, reads],
            _child: child,
        })
    }

    async fn send(&mut self, frame: Frame) -> HarnessResult<()> {
        if self.link.is_none() {
            let link = self.open()?;
            let greeting = Frame {
                id: Some(GREETING),
                method: "hello".into(),
                params: Value::Null,
            };
            let _ = link.calls.send(greeting).await;
            self.link = Some(link);
        }
        let ended = || HarnessError::ipc("the speech process ended");
        let link = self.link.as_ref().ok_or_else(ended)?;
        link.calls.send(frame).await.map_err(|_| ended())
    }

    /// Asks for something. The answer carries the number that is returned here.
    pub async fn call(&mut self, method: &str, params: Value) -> HarnessResult<u64> {
        let id = self.next;
        self.next += 1;
        self.send(Frame {
            id: Some(id),
            method: method.into(),
            params,
        })
        .await?;
        Ok(id)
    }

    /// Says something that needs no answer. Sound for a process that is gone is dropped.
    pub async fn tell(&mut self, method: &str, params: Value) {
        if let Some(link) = &self.link {
            let frame = Frame {
                id: None,
                method: method.into(),
                params,
            };
            let _ = link.calls.send(frame).await;
        }
    }

    /// The next frame, or nothing once the process has ended. Waits forever when none runs.
    pub async fn frame(&mut self) -> Option<Value> {
        let Some(link) = &mut self.link else {
            return std::future::pending().await;
        };
        loop {
            match link.frames.recv().await {
                Some(frame) if frame["id"] == json!(GREETING) => {
                    if frame["result"]["protocol"] != json!(PROTOCOL) {
                        tracing::error!("the speech process is of another version");
                        break;
                    }
                }
                Some(frame) => return Some(frame),
                None => break,
            }
        }
        self.link = None;
        None
    }
}
