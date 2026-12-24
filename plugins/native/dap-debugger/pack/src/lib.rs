//! Runs a program under a debugger, or looks into one that already runs, and shows where it
//! stands: call stack, local variables and the code around it.
//!
//! Nothing is started or looked into without the owner's approval of exactly that program, and
//! private values are hidden before anything leaves this pack.

mod adapters;
mod client;
mod permit;
mod session;
mod snapshot;
mod target;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    read_all, Blob, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use pack_mask::Masker;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use adapters::Kind;
use permit::{ask_for_step, digest, new_token, Permit, TokenDigest, CONTROL, WRITE};
use session::{io, Breakpoint, Folders, Session, Setup, State};
use snapshot::{Reach, Sources, Thread};
use target::Target;

const MOST_SESSIONS: usize = 4;
const LARGEST_PROGRAM: u64 = 512 * 1024 * 1024;
const LARGEST_SOURCE: u64 = 4 * 1024 * 1024;
const LARGEST_STDIN: u64 = 64 * 1024 * 1024;

#[derive(Default)]
pub struct Debugger {
    sessions: Vec<(TokenDigest, Session)>,
}

#[derive(Deserialize)]
#[serde(default)]
struct Look {
    frames: usize,
    frames_with_variables: usize,
    depth: usize,
    globals: bool,
    all_threads: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            frames: 32,
            frames_with_variables: 5,
            depth: 2,
            globals: false,
            all_threads: false,
        }
    }
}

impl Look {
    fn reach(&self) -> Reach {
        Reach {
            frames: self.frames,
            frames_with_variables: self.frames_with_variables,
            depth: self.depth,
            globals: self.globals,
            all_threads: self.all_threads,
        }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
enum Step {
    #[default]
    Continue,
    Next,
    #[serde(rename = "step_in")]
    Into,
    #[serde(rename = "step_out")]
    Out,
    Pause,
}

impl Step {
    fn command(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Next => "next",
            Self::Into => "stepIn",
            Self::Out => "stepOut",
            Self::Pause => "pause",
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct Start {
    adapter: Option<Kind>,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    breakpoints: Vec<Breakpoint>,
    functions: Vec<String>,
    stop_on_entry: bool,
    stop_on_raise: bool,
    pid: Option<u32>,
    port: Option<u16>,
    max_stops: usize,
    between_stops: Step,
    seconds: u64,
    look: Look,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            adapter: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            breakpoints: Vec::new(),
            functions: Vec::new(),
            stop_on_entry: false,
            stop_on_raise: false,
            pid: None,
            port: None,
            max_stops: 1,
            between_stops: Step::Continue,
            seconds: 30,
            look: Look::default(),
        }
    }
}

#[derive(Deserialize)]
struct Inside {
    token: String,
    #[serde(default)]
    look: Look,
    #[serde(default)]
    step: Step,
    #[serde(default = "ten")]
    seconds: u64,
    #[serde(default)]
    thread: Option<i64>,
    #[serde(default)]
    frame: usize,
    #[serde(default)]
    path: Vec<String>,
    #[serde(default)]
    value: Value,
}

fn answer(body: Value) -> PackResult<Outcome> {
    Ok(Outcome::json(body))
}

fn ten() -> u64 {
    10
}

#[derive(Serialize)]
struct View {
    #[serde(flatten)]
    state: State,
    threads: Vec<Thread>,
}

fn input<T: serde::de::DeserializeOwned>(request: &Request) -> PackResult<T> {
    T::deserialize(&request.input).map_err(|error| PackError::invalid(error.to_string()))
}

/// Only the last part of a name, so that a file cannot land outside its folder.
fn file_name(blob: &Blob) -> PackResult<String> {
    let name = blob.name.rsplit(['/', '\\']).next().unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." || name.contains(char::is_control) {
        return Err(PackError::invalid(format!(
            "`{}` is not a file name",
            blob.name
        )));
    }
    Ok(name.to_owned())
}

/// Text that debuggers read as part of a command must stay on one line.
fn check_line(text: &str, field: &str) -> PackResult<()> {
    if text.contains(char::is_control) {
        return Err(
            PackError::invalid("line breaks and control characters are not allowed").at(field),
        );
    }
    Ok(())
}

fn check_start(start: &Start) -> PackResult<()> {
    for arg in &start.args {
        check_line(arg, "/args")?;
    }
    for (name, value) in &start.env {
        let is_name = !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !is_name {
            return Err(PackError::invalid(format!("`{name}` is not a variable name")).at("/env"));
        }
        check_line(value, "/env")?;
    }
    for breakpoint in &start.breakpoints {
        check_line(&breakpoint.file, "/breakpoints")?;
        check_line(
            breakpoint.condition.as_deref().unwrap_or(""),
            "/breakpoints",
        )?;
    }
    for name in &start.functions {
        check_line(name, "/functions")?;
    }
    Ok(())
}

fn write_program(folders: &Folders, name: &str, bytes: &[u8]) -> PackResult<std::path::PathBuf> {
    let path = folders.program().join(name);
    std::fs::write(&path, bytes).map_err(|error| io(&error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| io(&error))?;
    }
    Ok(path)
}

fn is_python(blob: &Blob, bytes: &[u8]) -> bool {
    let first = bytes
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    std::path::Path::new(&blob.name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("py"))
        || (first.starts_with(b"#!") && first.windows(6).any(|part| part == b"python"))
}

/// Whether the bytes are a program for this system and processor.
fn runs_here(bytes: &[u8]) -> bool {
    if cfg!(target_os = "macos") {
        return matches!(
            bytes.get(..4),
            Some([0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe])
        );
    }
    if cfg!(windows) {
        return bytes.starts_with(b"MZ");
    }
    let machine = bytes
        .get(18..20)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    let own = if cfg!(target_arch = "aarch64") {
        183
    } else {
        62
    };
    bytes.starts_with(b"\x7fELF\x02") && machine == Some(own)
}

/// Starts the program that came with the request.
fn launch(host: &dyn Host, request: &Request, start: Start, seconds: u64) -> PackResult<Session> {
    let blob = request
        .blob("program")
        .ok_or_else(|| PackError::invalid("a program is needed").at("/program"))?;
    let name = file_name(blob)?;
    let bytes = read_all(host, blob, LARGEST_PROGRAM)?;
    let is_python = is_python(blob, &bytes);
    let adapter = adapters::choose(start.adapter, is_python)?;
    if !is_python && !runs_here(&bytes) {
        return Err(PackError::unsupported(
            "this is not a program for this computer; debugging needs one built for it",
        )
        .at("/program"));
    }
    if (adapter.kind == Kind::Python) != is_python {
        return Err(PackError::invalid("this debugger does not fit the program").at("/adapter"));
    }
    let folders = Folders::make()?;
    let program = write_program(&folders, &name, &bytes)?;
    let mut sources = Sources {
        folder: folders.program().display().to_string(),
        ..Sources::default()
    };
    if is_python {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        sources.files.insert(name.clone(), text);
    }
    drop(bytes);
    for blob in request.blobs.iter().filter(|blob| blob.slot == "sources") {
        let name = file_name(blob)?;
        let bytes = read_all(host, blob, LARGEST_SOURCE)?;
        if is_python && !folders.program().join(&name).exists() {
            std::fs::write(folders.program().join(&name), &bytes).map_err(|error| io(&error))?;
        }
        sources
            .files
            .entry(name)
            .or_insert_with(|| String::from_utf8_lossy(&bytes).into_owned());
    }
    let stdin = request.blob("stdin");
    if let Some(blob) = stdin {
        let bytes = read_all(host, blob, LARGEST_STDIN)?;
        std::fs::write(folders.input().join("stdin"), bytes).map_err(|error| io(&error))?;
    }
    let permit = Permit::to_launch(host, request, &name, &blob.sha256)?;
    let setup = Setup {
        program,
        args: start.args,
        env: start.env,
        has_stdin: stdin.is_some(),
        breakpoints: start.breakpoints,
        functions: start.functions,
        stop_on_entry: start.stop_on_entry,
        stop_on_raise: start.stop_on_raise,
    };
    Session::launch(permit, adapter, &setup, folders, sources, seconds)
}

/// Takes hold of a program that already runs, by its number or its debug port.
fn attach(host: &dyn Host, request: &Request, start: Start) -> PackResult<Session> {
    let mut session = match (start.pid, start.port) {
        (Some(pid), None) => {
            if !start.breakpoints.is_empty() || !start.functions.is_empty() {
                return Err(PackError::unsupported(
                    "breakpoints change the program, so they are only for programs started here",
                )
                .at("/breakpoints"));
            }
            let target = Target::find(pid)?;
            let adapter = adapters::choose(start.adapter, false)?;
            let folders = Folders::make()?;
            let permit = Permit::to_attach(host, request, target)?;
            Session::attach(host, permit, adapter, folders)?
        }
        (None, Some(port)) => {
            let permit = Permit::to_connect(host, request, port)?;
            let setup = Setup {
                breakpoints: start.breakpoints,
                functions: start.functions,
                stop_on_raise: start.stop_on_raise,
                ..Setup::default()
            };
            Session::connect(permit, &setup)?
        }
        _ => {
            return Err(
                PackError::invalid("give either the number of a program or a debug port")
                    .at("/pid"),
            )
        }
    };
    for blob in request.blobs.iter().filter(|blob| blob.slot == "sources") {
        let text = String::from_utf8_lossy(&read_all(host, blob, LARGEST_SOURCE)?).into_owned();
        session.sources.files.insert(file_name(blob)?, text);
    }
    Ok(session)
}

fn view(session: &mut Session, look: &Look) -> PackResult<View> {
    let threads = if matches!(session.state, State::Stopped { .. }) {
        session.look(look.reach())?
    } else {
        Vec::new()
    };
    Ok(View {
        state: session.shown_state(),
        threads,
    })
}

fn is_final(state: &State) -> bool {
    match state {
        State::Ended { .. } => true,
        State::Stopped { reason, .. } => matches!(reason.as_str(), "signal" | "exception"),
        State::Running => false,
    }
}

fn masked(masker: &Masker) -> Value {
    masker
        .counts()
        .iter()
        .map(|(kind, count)| (kind.name().to_owned(), json!(count)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Runs the program to each stop, looks around there, and ends it.
fn capture(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let mut start: Start = input(request)?;
    check_start(&start)?;
    let (stops_wanted, step, seconds) = (start.max_stops, start.between_stops, start.seconds);
    let raises = start.stop_on_raise;
    let look = std::mem::take(&mut start.look);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut session = launch(host, request, start, seconds + 20)?;
    let mut stops = Vec::new();
    let mut timed_out = false;
    loop {
        session.wait(host, deadline.saturating_duration_since(Instant::now()))?;
        if session.state == State::Running {
            timed_out = true;
            session.pause(host)?;
            if session.state == State::Running {
                break;
            }
        }
        if matches!(session.state, State::Ended { .. }) {
            break;
        }
        stops.push(view(&mut session, &look)?);
        let permille = u32::try_from(stops.len() * 1000 / stops_wanted.max(1)).unwrap_or(1000);
        host.progress(permille.min(1000), "");
        let ends_here = is_final(&session.state) && !raises;
        if timed_out || ends_here || stops.len() >= stops_wanted {
            break;
        }
        session.go_on(step.command())?;
    }
    let (output, output_cut) = session.take_output();
    let end = session.shown_state();
    let masked = masked(&session.masker);
    drop(session);
    answer(json!({
        "stops": stops,
        "end": end,
        "timed_out": timed_out,
        "output": output,
        "output_cut": output_cut,
        "masked": masked,
    }))
}

/// One look into a running program, which then goes on.
fn inspect(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let mut start: Start = input(request)?;
    check_start(&start)?;
    let look = std::mem::take(&mut start.look);
    let mut session = attach(host, request, start)?;
    hold(host, &mut session, Duration::from_secs(10))?;
    let view = view(&mut session, &look)?;
    let masked = masked(&session.masker);
    session.close();
    answer(json!({"view": view, "masked": masked}))
}

/// Waits for the program to stop by itself, and stops it otherwise.
fn hold(host: &dyn Host, session: &mut Session, patience: Duration) -> PackResult<()> {
    session.wait(host, patience.min(Duration::from_secs(1)))?;
    if session.state == State::Running {
        session.pause(host)?;
    }
    Ok(())
}

/// What a debugger takes as a value without running code: numbers, truth values and, in Python,
/// text and nothing.
fn literal(value: &Value, is_python: bool) -> PackResult<String> {
    match value {
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(truth) if is_python => Ok(if *truth { "True" } else { "False" }.into()),
        Value::Bool(truth) => Ok(truth.to_string()),
        Value::Null if is_python => Ok("None".into()),
        Value::String(text) if is_python => {
            serde_json::to_string(text).map_err(|error| PackError::internal(error.to_string()))
        }
        _ => Err(PackError::unsupported(
            "only numbers and true or false can be written into this program",
        )
        .at("/value")),
    }
}

impl Debugger {
    fn open(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        if self.sessions.len() >= MOST_SESSIONS {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "close another debugging session first",
            ));
        }
        let mut start: Start = input(request)?;
        check_start(&start)?;
        let look = std::mem::take(&mut start.look);
        let seconds = Duration::from_secs(start.seconds);
        let mut session = if request.blob("program").is_some() {
            if start.pid.is_some() || start.port.is_some() {
                return Err(PackError::invalid("give either a program or a running one").at("/pid"));
            }
            let mut session = launch(host, request, start, 15 * 60)?;
            session.wait(host, seconds)?;
            session
        } else {
            let mut session = attach(host, request, start)?;
            hold(host, &mut session, seconds)?;
            session
        };
        let view = view(&mut session, &look)?;
        let (output, _) = session.take_output();
        let (token, kept) = new_token()?;
        let body = json!({
            "token": token,
            "expires_in_s": session.permit().seconds_left(),
            "view": view,
            "output": output,
            "masked": masked(&session.masker),
        });
        if !matches!(session.state, State::Ended { .. }) {
            self.sessions.push((kept, session));
        }
        answer(body)
    }

    fn session(&mut self, token: &str) -> PackResult<&mut Session> {
        let wanted = digest(token);
        self.sessions
            .iter_mut()
            .find(|(digest, _)| *digest == wanted)
            .map(|(_, session)| session)
            .ok_or_else(|| {
                PackError::denied("this debugging session does not exist or has ended").at("/token")
            })
    }

    fn shown(session: &mut Session, look: &Look) -> PackResult<Outcome> {
        let view = view(session, look)?;
        let (output, _) = session.take_output();
        answer(json!({
            "view": view,
            "output": output,
            "masked": masked(&session.masker),
        }))
    }

    fn control(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let wish: Inside = input(request)?;
        let korean = request.locale.starts_with("ko");
        let session = self.session(&wish.token)?;
        let stands = matches!(session.state, State::Stopped { .. });
        if stands == (wish.step == Step::Pause) {
            return Err(PackError::new(
                ErrorCode::Conflict,
                if stands {
                    "the program stands still already"
                } else {
                    "the program is running; pause it first"
                },
            )
            .at("/step"));
        }
        let summary = match (wish.step, korean) {
            (Step::Continue, true) => "멈춘 프로그램을 계속 실행",
            (Step::Continue, false) => "Let the stopped program go on",
            (Step::Pause, true) => "실행 중인 프로그램을 잠시 멈춤",
            (Step::Pause, false) => "Stop the running program for a moment",
            (_, true) => "멈춘 프로그램을 한 단계 실행",
            (_, false) => "Run the stopped program one step further",
        };
        ask_for_step(
            host,
            request,
            session.permit(),
            CONTROL,
            summary.to_owned(),
            json!({"step": wish.step.command()}),
        )?;
        if wish.step == Step::Pause {
            session.pause(host)?;
        } else {
            let deadline = Instant::now() + Duration::from_secs(wish.seconds);
            session.go_on(wish.step.command())?;
            session.wait(host, deadline.saturating_duration_since(Instant::now()))?;
            while session.is_echo_of_attach() && Instant::now() < deadline {
                session.go_on(wish.step.command())?;
                session.wait(host, deadline.saturating_duration_since(Instant::now()))?;
            }
        }
        Self::shown(session, &wish.look)
    }

    fn write(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let wish: Inside = input(request)?;
        let korean = request.locale.starts_with("ko");
        let session = self.session(&wish.token)?;
        if !matches!(session.state, State::Stopped { .. }) {
            return Err(PackError::new(
                ErrorCode::Conflict,
                "the program is running; pause it first",
            ));
        }
        let Some(name) = wish.path.last() else {
            return Err(PackError::invalid("a variable is needed").at("/path"));
        };
        if let Some(thread) = wish.thread {
            session.stopped_thread = thread;
        }
        let value = literal(&wish.value, session.is_python())?;
        let (holder, before) = session.find(wish.frame, &wish.path)?;
        let before = session.masker.named(name, &before);
        let after = session.masker.named(name, &value);
        let shown = wish.path.join(".");
        let summary = if korean {
            format!("실행 중인 프로그램의 {shown} 값을 {before}에서 {after}(으)로 변경")
        } else {
            format!("Change {shown} in the program from {before} to {after}")
        };
        ask_for_step(
            host,
            request,
            session.permit(),
            WRITE,
            summary,
            json!({"path": wish.path, "frame": wish.frame, "before": before, "after": after}),
        )?;
        let after = session.set(holder, name, &value)?;
        answer(json!({"before": before, "after": after}))
    }

    fn close(&mut self, request: &Request) -> PackResult<Outcome> {
        let wish: Inside = input(request)?;
        let went_on = self.session(&wish.token)?.is_guest();
        let wanted = digest(&wish.token);
        self.sessions.retain(|(digest, _)| *digest != wanted);
        answer(json!({"program_goes_on": went_on}))
    }
}

fn list() -> PackResult<Outcome> {
    let shield = pack_confine::shield();
    answer(json!({
        "debuggers": adapters::all(),
        "sandbox": shield.as_ref().map_or("none", |shield| shield.kind),
        "can_launch": shield.is_ok(),
    }))
}

impl Pack for Debugger {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        self.sessions
            .retain(|(_, session)| session.permit().subject().is_ok());
        match request.action.as_str() {
            "debuggers" => list(),
            "capture" => capture(host, request),
            "inspect" => inspect(host, request),
            "open" => self.open(host, request),
            "look" => {
                let wish: Inside = input(request)?;
                let session = self.session(&wish.token)?;
                if let Some(thread) = wish.thread {
                    session.stopped_thread = thread;
                }
                Self::shown(session, &wish.look)
            }
            "control" => self.control(host, request),
            "write" => self.write(host, request),
            "close" => self.close(request),
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
