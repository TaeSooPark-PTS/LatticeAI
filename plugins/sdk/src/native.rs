//! Serves a [`Pack`] over standard input and output.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use crate::manifest::Manifest;
use crate::wire::{
    read_frame, write_frame, Answer, Call, Hello, HostCall, InvocationId, Link, Message, Notice,
    RemoteHost,
};
use crate::{Host, Outcome, Pack, PackError, PackResult, Request, PROTOCOL_MAJOR, PROTOCOL_MINOR};

/// Body of `main` in a native pack. Standard output carries messages only, so nothing may print
/// to it; standard error is free for notes.
///
/// The process ends as soon as the application closes the connection, even in the middle of work,
/// so a pack never outlives the application that started it.
pub fn main<P: Pack>() -> ExitCode {
    let connection = Connection::new(std::io::stdout());
    let (calls, inbox) = channel();
    let reader = Arc::clone(&connection);
    let started = std::thread::Builder::new()
        .name("pack-reader".into())
        .spawn(move || {
            let code = match reader.read_all(&mut std::io::stdin().lock(), &calls) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("connection lost: {error}");
                    1
                }
            };
            std::process::exit(code);
        });
    if let Err(error) = started {
        eprintln!("cannot start the reader: {error}");
        return ExitCode::FAILURE;
    }
    match serve::<P, _>(&connection, &inbox) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

struct Connection<W> {
    writer: Mutex<W>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Answer>>>,
    invocation: AtomicU64,
    cancelled: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<W: Write> Connection<W> {
    fn new(writer: W) -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(writer),
            next_id: AtomicU64::new(1),
            pending: Mutex::default(),
            invocation: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
        })
    }

    fn send(&self, message: &Message) -> PackResult<()> {
        write_frame(&mut *lock(&self.writer), message)
            .map_err(|error| PackError::internal(format!("cannot send: {error}")))
    }

    fn read_all(&self, input: &mut impl Read, calls: &Sender<(u64, Call)>) -> std::io::Result<()> {
        while let Some(message) = read_frame::<Message>(input)? {
            match message {
                Message::Call { id, call } => {
                    if calls.send((id, call)).is_err() {
                        break;
                    }
                }
                Message::Answer { id, answer } => {
                    if let Some(waiting) = lock(&self.pending).remove(&id) {
                        drop(waiting.send(answer));
                    }
                }
                Message::Notice {
                    invocation,
                    notice: Notice::Cancel,
                } => {
                    if invocation == self.invocation.load(Ordering::Acquire) {
                        self.cancelled.store(true, Ordering::Release);
                    }
                }
                Message::Notice { .. } | Message::Ask { .. } => {}
            }
        }
        Ok(())
    }
}

struct Running<W> {
    connection: Arc<Connection<W>>,
    invocation: InvocationId,
}

impl<W: Write> Link for Running<W> {
    fn ask(&self, call: HostCall) -> PackResult<Value> {
        let id = self.connection.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, waiting) = channel();
        lock(&self.connection.pending).insert(id, answer);
        self.connection.send(&Message::Ask {
            id,
            invocation: self.invocation,
            call,
        })?;
        waiting
            .recv()
            .map_err(|_| PackError::internal("the connection closed"))?
            .into()
    }

    fn notify(&self, notice: Notice) {
        drop(self.connection.send(&Message::Notice {
            invocation: self.invocation,
            notice,
        }));
    }

    fn cancelled(&self) -> bool {
        self.connection.cancelled.load(Ordering::Acquire)
    }
}

fn serve<P: Pack, W: Write>(
    connection: &Arc<Connection<W>>,
    inbox: &Receiver<(u64, Call)>,
) -> PackResult<()> {
    let manifest = Manifest::parse(P::MANIFEST.as_bytes())
        .map_err(|error| PackError::internal(format!("pack.json: {error}")))?;
    let mut pack = P::default();
    let mut greeted = false;
    while let Ok((id, call)) = inbox.recv() {
        let mut last = false;
        let answer = match call {
            Call::Initialize {
                major,
                minor,
                work_dir,
            } => initialize(&manifest, major, minor, &work_dir).inspect(|_| greeted = true),
            Call::Invoke { .. } if !greeted => Err(PackError::invalid("`initialize` comes first")),
            Call::Invoke {
                invocation,
                request,
            } => {
                connection.cancelled.store(false, Ordering::Release);
                connection.invocation.store(invocation, Ordering::Release);
                let host = RemoteHost(Running {
                    connection: Arc::clone(connection),
                    invocation,
                });
                invoke(&mut pack, &host, &request).and_then(to_value)
            }
            Call::Shutdown => {
                last = true;
                Ok(Value::Null)
            }
        };
        connection.send(&Message::Answer {
            id,
            answer: answer.into(),
        })?;
        if last {
            break;
        }
    }
    Ok(())
}

fn to_value<T: serde::Serialize>(value: T) -> PackResult<Value> {
    serde_json::to_value(value).map_err(|error| PackError::internal(error.to_string()))
}

fn initialize(manifest: &Manifest, major: u32, minor: u32, work_dir: &str) -> PackResult<Value> {
    if major != PROTOCOL_MAJOR || minor < manifest.protocol.minor {
        return Err(PackError::unsupported(format!(
            "this pack needs protocol {PROTOCOL_MAJOR}.{}",
            manifest.protocol.minor
        )));
    }
    std::env::set_current_dir(work_dir)
        .map_err(|error| PackError::internal(format!("cannot use the work folder: {error}")))?;
    to_value(Hello {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        major: PROTOCOL_MAJOR,
        minor: PROTOCOL_MINOR,
    })
}

fn invoke<P: Pack>(pack: &mut P, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let outcome =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pack.invoke(host, request)));
    match outcome {
        Ok(result) => result,
        Err(_) => {
            *pack = P::default();
            Err(PackError::internal("the pack stopped unexpectedly"))
        }
    }
}
