//! Runs a built pack against a host in this process.

use std::io::BufReader;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use protocol::host::Host;
use protocol::manifest::Manifest;
use protocol::types::{
    ErrorCode, Outcome, PackError, PackResult, Request, PROTOCOL_MAJOR, PROTOCOL_MINOR,
};
use protocol::wire::{dispatch, read_frame, write_frame, Call, Hello, Message, Notice};
use serde_json::Value;
use wasmtime::component::types::ComponentItem;
use wasmtime::component::Component;
use wasmtime::Engine;

use crate::bindings::PluginPre;
use crate::bridge::{base_config, invoke, linker, Invocation, SharedHost, EPOCH_TICK};
use crate::Result;

const IMPORTS: [&str; 2] = ["lattice:plugin/types@3.0.0", "lattice:plugin/host@3.0.0"];
const EXPORT: &str = "lattice:plugin/pack@3.0.0";

/// A compiled component, ready to run any number of times.
pub struct WasmPack {
    prepared: PluginPre<Invocation>,
}

impl WasmPack {
    /// Compiles a component and refuses one that wants anything beyond `plugin.wit`.
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let text = |error: wasmtime::Error| format!("{error:#}");
        let engine = Engine::new(&base_config()).map_err(text)?;
        let component = Component::new(&engine, bytes).map_err(text)?;
        let shape = component.component_type();
        for (name, item) in shape.imports(&engine) {
            if !IMPORTS.contains(&name) {
                return Err(format!("the component imports `{name}`"));
            }
            if !matches!(item.ty, ComponentItem::ComponentInstance(_)) {
                return Err(format!("the import `{name}` is not an interface"));
            }
        }
        if !shape.exports(&engine).any(|(name, _)| name == EXPORT) {
            return Err(format!("the component does not export `{EXPORT}`"));
        }
        let prepared = linker(&engine)
            .and_then(|linker| linker.instantiate_pre(&component))
            .and_then(PluginPre::new)
            .map_err(text)?;
        Ok(Self { prepared })
    }

    pub fn run(
        &self,
        host: SharedHost,
        manifest: &Manifest,
        request: &Request,
    ) -> PackResult<Outcome> {
        let engine = self.prepared.engine();
        let running = AtomicBool::new(true);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while running.load(Ordering::Acquire) {
                    std::thread::sleep(EPOCH_TICK);
                    engine.increment_epoch();
                }
            });
            let result = invoke(
                &self.prepared,
                host,
                &manifest.capabilities,
                &manifest.limits,
                request,
            );
            running.store(false, Ordering::Release);
            result
        })
    }
}

/// Starts a native pack, runs one action and stops it.
///
/// This is for checking packs that you wrote. It has no sandbox; the application adds one.
pub fn run_native(
    program: &Path,
    work: &Path,
    host: &Arc<dyn Host + Send + Sync>,
    manifest: &Manifest,
    request: &Request,
) -> PackResult<Outcome> {
    let mut child = Command::new(program)
        .current_dir(work)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| failure(&error.to_string()))?;
    let result = converse(&mut child, work, host, manifest, request);
    drop(child.kill());
    drop(child.wait());
    result
}

fn failure(message: &str) -> PackError {
    PackError::internal(format!("the pack process: {message}"))
}

fn converse(
    child: &mut Child,
    work: &Path,
    host: &Arc<dyn Host + Send + Sync>,
    manifest: &Manifest,
    request: &Request,
) -> PackResult<Outcome> {
    let mut input = child.stdin.take().ok_or_else(|| failure("no input"))?;
    let output = child.stdout.take().ok_or_else(|| failure("no output"))?;
    let (sender, messages) = channel();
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
        .map_err(|error| failure(&error.to_string()))?;
    let deadline = Instant::now() + Duration::from_millis(manifest.limits.timeout_ms.into());
    let mut call = |id: u64, call: Call| -> PackResult<Value> {
        send(&mut input, &Message::Call { id, call })?;
        let mut told = false;
        loop {
            if host.cancelled() && !told {
                told = true;
                let invocation = 1;
                let notice = Notice::Cancel;
                send(&mut input, &Message::Notice { invocation, notice })?;
            }
            if Instant::now() > deadline {
                return Err(PackError::new(ErrorCode::TimedOut, "took too long"));
            }
            match messages.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(Some(Message::Answer {
                    id: answered,
                    answer,
                }))) if answered == id => {
                    return answer.into();
                }
                Ok(Ok(Some(Message::Ask { id, call, .. }))) => {
                    let answer = dispatch(host.as_ref(), call).into();
                    send(&mut input, &Message::Answer { id, answer })?;
                }
                Ok(Ok(Some(Message::Notice { notice, .. }))) => match notice {
                    Notice::Progress { permille, message } => host.progress(permille, &message),
                    Notice::Log { level, message } => host.log(level, &message),
                    Notice::Cancel => {}
                },
                Ok(Ok(Some(_))) => return Err(failure("sent a message out of turn")),
                Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(failure("ended before it answered"));
                }
                Ok(Err(error)) => return Err(failure(&error.to_string())),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    };
    let hello = call(
        1,
        Call::Initialize {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
            work_dir: work.to_string_lossy().into_owned(),
        },
    )?;
    let hello: Hello = serde_json::from_value(hello)?;
    if (hello.id.as_str(), hello.version.as_str()) != (&manifest.id, &manifest.version) {
        return Err(failure(&format!(
            "says it is {} {}",
            hello.id, hello.version
        )));
    }
    let outcome = call(
        2,
        Call::Invoke {
            invocation: 1,
            request: Box::new(request.clone()),
        },
    )?;
    let outcome = serde_json::from_value(outcome)?;
    call(3, Call::Shutdown)?;
    Ok(outcome)
}

fn send(input: &mut ChildStdin, message: &Message) -> PackResult<()> {
    write_frame(input, message).map_err(|error| failure(&error.to_string()))
}
