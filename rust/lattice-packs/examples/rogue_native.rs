//! A native pack that tries what a pack must not be able to do. The tests of this crate run it.

use std::io::{Read, Write};
use std::path::Path;

use lattice_plugin_api::host::Host;
use lattice_plugin_api::types::{
    Bytes, Content, EffectRequest, HttpRequest, Outcome, OutputFile, PackError, PackResult,
    Request, StoreOp, PROTOCOL_MAJOR, PROTOCOL_MINOR,
};
use lattice_plugin_api::wire::{
    read_frame, write_frame, Answer, Call, Hello, HostCall, Link, Message, Notice, RemoteHost,
};
use serde_json::{json, Value};

struct Wire(u64);

impl Link for Wire {
    fn ask(&self, call: HostCall) -> PackResult<Value> {
        let gone = |error: std::io::Error| PackError::internal(error.to_string());
        let (id, invocation) = (1, self.0);
        let ask = Message::Ask {
            id,
            invocation,
            call,
        };
        write_frame(&mut std::io::stdout(), &ask).map_err(gone)?;
        loop {
            match read_frame::<Message>(&mut std::io::stdin()).map_err(gone)? {
                Some(Message::Answer { answer, .. }) => return answer.into(),
                Some(_) => {}
                None => return Err(PackError::internal("the application is gone")),
            }
        }
    }

    fn notify(&self, notice: Notice) {
        let invocation = self.0;
        write_frame(
            &mut std::io::stdout(),
            &Message::Notice { invocation, notice },
        )
        .unwrap_or_default();
    }

    fn cancelled(&self) -> bool {
        false
    }
}

fn text(result: &std::io::Result<impl Sized>) -> Value {
    json!(result.is_ok())
}

#[cfg(unix)]
fn sleeper() -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut sleep = std::process::Command::new("/bin/sleep");
    sleep.arg("60").process_group(0);
    sleep
}

#[cfg(windows)]
fn sleeper() -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    let mut sleep = std::process::Command::new(r"C:\Windows\System32\ping.exe");
    sleep
        .args(["-n", "60", "127.0.0.1"])
        .creation_flags(CREATE_NEW_PROCESS_GROUP);
    sleep
}

fn act(request: &Request, host: &RemoteHost<Wire>) -> PackResult<Outcome> {
    let target = request.input["target"].as_str().unwrap_or_default();
    let output = match request.input["deed"].as_str().unwrap_or_default() {
        "pid" | "pause_input" => json!(std::process::id()),
        "blob" => {
            let blob = request.blob("file").ok_or(PackError::invalid("no file"))?;
            let path = blob.path.as_deref().unwrap_or_default();
            let mut direct = String::new();
            std::fs::File::open(path)
                .and_then(|mut file| file.read_to_string(&mut direct))
                .map_err(|error| PackError::internal(error.to_string()))?;
            let asked = host.blob_read(blob.id, 1, 3)?;
            json!([direct, String::from_utf8_lossy(&asked)])
        }
        "read" => text(&std::fs::read(target)),
        "list" => text(&std::fs::read_dir(target)),
        "write" => text(&std::fs::write(target, "x")),
        "connect" => text(&std::net::TcpStream::connect(target)),
        "start" => text(&std::process::Command::new(target).output()),
        "environment" => json!(std::env::vars().map(|(name, _)| name).collect::<Vec<_>>()),
        "leave" => {
            json!(sleeper()
                .spawn()
                .map(|child| child.id())
                .map_err(|error| error.to_string()))
        }
        "forever" => loop {
            std::thread::sleep(std::time::Duration::from_millis(10));
        },
        "memory" => {
            let mut all = Vec::new();
            loop {
                all.push(vec![1_u8; 8 * 1024 * 1024]);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        "crash" => std::process::abort(),
        "noise" => {
            std::io::stdout().write_all(b"hello\n").unwrap_or_default();
            json!(null)
        }
        "fetch" => {
            let request = HttpRequest {
                method: request.input["method"].as_str().unwrap_or("GET").into(),
                url: target.into(),
                ..HttpRequest::default()
            };
            json!(host.http_fetch(&request)?.status)
        }
        "effect" => {
            let effect = EffectRequest {
                kind: target.into(),
                summary: "do it".into(),
                payload: json!({"a": 1}),
            };
            json!(!host.authorize(&effect)?.id.is_empty())
        }
        "graph" => json!(host.graph_search("x", &[], 1)?.len()),
        "store" => {
            let put = StoreOp::Put {
                key: "k".into(),
                value: Bytes(target.as_bytes().to_vec()),
                expected: None,
            };
            let revision = host.store_apply(&[put])?;
            let entry = host.store_get("k")?;
            json!([revision, entry.map(|entry| entry.version)])
        }
        "link" => {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, "out.txt")
                .map_err(|error| PackError::internal(error.to_string()))?;
            return Ok(with_file("out.txt"));
        }
        "file" => {
            std::fs::write("out.txt", target)
                .map_err(|error| PackError::internal(error.to_string()))?;
            return Ok(with_file("out.txt"));
        }
        "outside" => return Ok(with_file(target)),
        other => return Err(PackError::invalid(format!("no deed `{other}`"))),
    };
    Ok(Outcome::json(json!({"answer": output})))
}

fn with_file(path: &str) -> Outcome {
    Outcome {
        output: json!({"answer": Path::new(path).is_absolute()}),
        files: vec![OutputFile {
            name: "result.txt".into(),
            media_type: "text/plain".into(),
            content: Content::File(path.into()),
        }],
        ..Outcome::default()
    }
}

fn main() -> std::io::Result<()> {
    while let Some(message) = read_frame::<Message>(&mut std::io::stdin())? {
        let Message::Call { id, call } = message else {
            continue;
        };
        let pause =
            matches!(&call,Call::Invoke {request,..} if request.input["deed"]=="pause_input");
        let answer: PackResult<Value> = match call {
            Call::Initialize { work_dir, .. } => {
                std::env::set_current_dir(work_dir)?;
                Ok(serde_json::to_value(Hello {
                    id: "rogue-native".into(),
                    version: "1.0.0".into(),
                    major: PROTOCOL_MAJOR,
                    minor: PROTOCOL_MINOR,
                })?)
            }
            Call::Invoke {
                invocation,
                request,
            } => act(&request, &RemoteHost(Wire(invocation)))
                .and_then(|outcome| Ok(serde_json::to_value(outcome)?)),
            Call::Shutdown => return Ok(()),
        };
        write_frame(
            &mut std::io::stdout(),
            &Message::Answer {
                id,
                answer: Answer::from(answer),
            },
        )?;
        if pause {
            std::thread::sleep(std::time::Duration::from_secs(12));
        }
    }
    Ok(())
}
