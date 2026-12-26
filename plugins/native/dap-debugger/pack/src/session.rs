//! One debugging session: a debugger, the program it holds, and the approval they run under.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use pack_confine::{ConfineError, Limits, Purpose, Running, Spec, Stop};
use pack_mask::Masker;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::adapters::{Adapter, Kind};
use crate::client::{Client, Event};
use crate::permit::{Permit, Subject};
use crate::snapshot::{self, Reach, Sources, Thread};

/// Most program output that is kept.
const MOST_OUTPUT: usize = 256 * 1024;
/// How often the owner's wish to stop is looked at.
const LOOK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Deserialize)]
pub struct Breakpoint {
    pub file: String,
    pub line: u64,
    #[serde(default)]
    pub condition: Option<String>,
}

/// What to run and where to stop it.
#[derive(Debug, Default)]
pub struct Setup {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub has_stdin: bool,
    pub breakpoints: Vec<Breakpoint>,
    pub functions: Vec<String>,
    pub stop_on_entry: bool,
    pub stop_on_raise: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// It stands still, for example at a breakpoint.
    Stopped {
        reason: String,
        detail: String,
    },
    Running,
    Ended {
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<i64>,
        /// Which limit of the sandbox ended it.
        #[serde(skip_serializing_if = "Option::is_none")]
        limit: Option<&'static str>,
    },
}

/// Folders of a session, made inside the work folder of the pack.
pub struct Folders {
    pub root: PathBuf,
}

impl Folders {
    pub fn make() -> PackResult<Self> {
        let here = std::env::current_dir().map_err(|error| io(&error))?;
        for number in 0..1000 {
            let root = here.join(format!("debug-{}-{number}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => {
                    for name in ["program", "input", "work"] {
                        std::fs::create_dir(root.join(name)).map_err(|error| io(&error))?;
                    }
                    return Ok(Self { root });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io(&error)),
            }
        }
        Err(PackError::internal("no free folder for the session"))
    }

    pub fn program(&self) -> PathBuf {
        self.root.join("program")
    }

    pub fn input(&self) -> PathBuf {
        self.root.join("input")
    }

    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn io(error: &std::io::Error) -> PackError {
    PackError::internal(error.to_string())
}

fn confined(error: &ConfineError) -> PackError {
    let code = match error {
        ConfineError::Unavailable(_) => ErrorCode::Unsupported,
        _ => ErrorCode::Unavailable,
    };
    PackError::new(code, error.to_string())
}

pub struct Session {
    client: Client,
    running: Option<Running>,
    permit: Permit,
    kind: Option<Kind>,
    /// The program was there before the session and goes on after it.
    is_guest: bool,
    pub state: State,
    pub stopped_thread: i64,
    pub masker: Masker,
    pub sources: Sources,
    /// The number of the running program, once the debugger has told it.
    pid: Option<u32>,
    output: String,
    lost_output: bool,
    /// Requests that are answered only once the program runs.
    open_requests: Vec<(u64, &'static str)>,
    _folders: Option<Folders>,
}

fn limits(permit: &Permit, seconds: u64) -> Limits {
    let wall = seconds.min(permit.seconds_left()).max(1) * 1000;
    Limits {
        cpu_ms: wall,
        wall_ms: wall,
        memory_mib: 2048,
        processes: 64,
        disk_mib: 256,
        output_bytes: 256 * 1024 * 1024,
    }
}

fn environment(work: &Path) -> Vec<(OsString, OsString)> {
    let folder = work.as_os_str().to_owned();
    vec![
        ("PATH".into(), "/usr/bin:/bin:/usr/local/bin".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("HOME".into(), folder.clone()),
        ("TMPDIR".into(), folder),
        ("TERM".into(), "dumb".into()),
        ("SHELL".into(), "/bin/sh".into()),
    ]
}

fn start_adapter(spec: &Spec) -> PackResult<(Running, Client)> {
    let mut running = pack_confine::spawn(spec).map_err(|error| confined(&error))?;
    let (Some(stdin), Some(stdout), Some(stderr)) = (
        running.stdin.take(),
        running.stdout.take(),
        running.stderr.take(),
    ) else {
        return Err(PackError::internal("the debugger has no pipes"));
    };
    std::thread::Builder::new()
        .name("dap-noise".into())
        .spawn(move || {
            let mut stderr = stderr;
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        })
        .map_err(|error| io(&error))?;
    Ok((running, Client::new(stdout, stdin)?))
}

impl Session {
    fn new(client: Client, running: Option<Running>, permit: Permit, kind: Option<Kind>) -> Self {
        Self {
            client,
            running,
            is_guest: !matches!(permit.subject(), Ok(Subject::Launch { .. })),
            permit,
            kind,
            state: State::Running,
            stopped_thread: 0,
            masker: Masker::new(),
            sources: Sources::default(),
            pid: None,
            output: String::new(),
            lost_output: false,
            open_requests: Vec::new(),
            _folders: None,
        }
    }

    /// Starts the approved program in the sandbox, under a debugger.
    pub fn launch(
        permit: Permit,
        adapter: &Adapter,
        setup: &Setup,
        folders: Folders,
        sources: Sources,
        seconds: u64,
    ) -> PackResult<Self> {
        let Subject::Launch { .. } = permit.subject()? else {
            return Err(PackError::denied(
                "the approval is not for starting a program",
            ));
        };
        let work = folders.work();
        let spec = Spec {
            program: adapter.program.clone(),
            args: adapter.arguments(&folders.input(), setup.has_stdin)?,
            cwd: work.clone(),
            env: environment(&work),
            read: vec![folders.program(), folders.input()],
            write: vec![work.clone()],
            limits: limits(&permit, seconds),
            purpose: Purpose::Debugger,
            sparse_memory: true,
            ..Spec::default()
        };
        let (running, client) = start_adapter(&spec)?;
        let mut session = Self::new(client, Some(running), permit, Some(adapter.kind));
        session.sources = sources;
        for (name, value) in &setup.env {
            session.masker.named(name, value);
        }
        let mut env: BTreeMap<String, String> = environment(&work)
            .into_iter()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        env.extend(setup.env.clone());
        let mut arguments = json!({
            "program": setup.program,
            "args": setup.args,
            "cwd": work,
            "stopOnEntry": setup.stop_on_entry,
        });
        match adapter.kind {
            Kind::Gdb => {
                arguments["env"] = json!(env);
                arguments["stopAtBeginningOfMainSubprogram"] = json!(setup.stop_on_entry);
            }
            Kind::Lldb => {
                let list: Vec<String> = env
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect();
                arguments["env"] = json!(list);
                let mut commands = vec![
                    "settings set target.load-script-from-symbol-file false".to_owned(),
                    "settings set target.max-string-summary-length 4096".to_owned(),
                ];
                if setup.has_stdin {
                    let path = folders.input().join("stdin");
                    commands.push(format!(
                        "settings set target.input-path \"{}\"",
                        path.display()
                    ));
                }
                arguments["initCommands"] = json!(commands);
            }
            Kind::Python => {
                arguments["env"] = json!(env);
                if setup.has_stdin {
                    arguments["stdinPath"] = json!(folders.input().join("stdin"));
                }
            }
        }
        let program_folder = folders.program();
        session._folders = Some(folders);
        session.begin("launch", &arguments, setup, &program_folder)?;
        Ok(session)
    }

    /// Looks into a program that already runs. The permit says which one; it is checked again
    /// right before and right after the debugger takes hold of it.
    pub fn attach(
        host: &dyn Host,
        permit: Permit,
        adapter: &Adapter,
        folders: Folders,
    ) -> PackResult<Self> {
        let Subject::Attach(target) = permit.subject()?.clone() else {
            return Err(PackError::denied(
                "the approval is not for a running program",
            ));
        };
        if adapter.kind == Kind::Python {
            return Err(PackError::unsupported(
                "a running Python program is reached through a debug port that it opened itself",
            ));
        }
        target.check_unchanged()?;
        let seconds = permit.seconds_left();
        let work = folders.work();
        let spec = Spec {
            program: adapter.program.clone(),
            args: adapter.arguments(&folders.input(), false)?,
            cwd: work.clone(),
            env: environment(&work),
            write: vec![work],
            limits: limits(&permit, seconds),
            purpose: Purpose::Attach,
            sparse_memory: true,
            ..Spec::default()
        };
        let (running, client) = start_adapter(&spec)?;
        let mut session = Self::new(client, Some(running), permit, Some(adapter.kind));
        session._folders = Some(folders);
        let arguments = json!({"pid": target.pid, "stopOnEntry": true});
        session.begin("attach", &arguments, &Setup::default(), Path::new(""))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while session.state == State::Running && Instant::now() < deadline {
            session.wait(host, LOOK).map_err(explain_attach)?;
            if session.open_requests.is_empty() && !target.is_held() {
                break;
            }
        }
        if !target.is_held() {
            return Err(not_held());
        }
        target.check_unchanged()?;
        session.stopped_thread = session.first_thread(target.pid);
        Ok(session)
    }

    /// Talks to a debug adapter that the owner started on this computer.
    pub fn connect(permit: Permit, setup: &Setup) -> PackResult<Self> {
        let Subject::Connect { port } = *permit.subject()? else {
            return Err(PackError::denied("the approval is not for a debug port"));
        };
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream =
            TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(|_| {
                PackError::new(
                    ErrorCode::Unavailable,
                    format!("no debugger waits on port {port} of this computer"),
                )
                .at("/port")
            })?;
        stream.set_nodelay(true).map_err(|error| io(&error))?;
        let reader = stream.try_clone().map_err(|error| io(&error))?;
        let mut session = Self::new(Client::new(reader, stream)?, None, permit, None);
        let arguments = json!({"request": "attach", "justMyCode": true});
        session.begin("attach", &arguments, setup, Path::new(""))?;
        Ok(session)
    }

    /// The thread that the program started with. An attach stops every thread, and a debugger may
    /// name any of them.
    fn first_thread(&mut self, pid: u32) -> i64 {
        let body = self
            .client
            .request("threads", &json!({}))
            .unwrap_or_default();
        let ids = body["threads"].as_array().into_iter().flatten();
        let ids: Vec<i64> = ids.filter_map(|thread| thread["id"].as_i64()).collect();
        let main = i64::from(pid);
        if ids.contains(&main) {
            main
        } else {
            ids.into_iter().min().unwrap_or(self.stopped_thread)
        }
    }

    fn begin(
        &mut self,
        how: &'static str,
        arguments: &Value,
        setup: &Setup,
        program_folder: &Path,
    ) -> PackResult<()> {
        let hello = json!({
            "clientID": "latticeai",
            "adapterID": "latticeai",
            "pathFormat": "path",
            "linesStartAt1": true,
            "columnsStartAt1": true,
            "supportsVariableType": true,
            "supportsVariablePaging": true,
            "supportsMemoryReferences": true,
            "supportsRunInTerminalRequest": false,
        });
        self.client.request("initialize", &hello)?;
        let mut started = None;
        if !self.wait_until_ready(Duration::from_millis(
            1500 * u64::from(self.kind == Some(Kind::Gdb)),
        ))? {
            started = Some(self.client.send(how, arguments)?);
            if !self.wait_until_ready(Duration::from_secs(20))? {
                return Err(PackError::new(
                    ErrorCode::TimedOut,
                    "the debugger did not get ready",
                ));
            }
        }
        self.set_breakpoints(setup, program_folder)?;
        let started = match started {
            Some(started) => started,
            None => self.client.send(how, arguments)?,
        };
        let configured = self.client.send("configurationDone", &json!({}))?;
        self.open_requests = vec![(started, how), (configured, "configurationDone")];
        Ok(())
    }

    /// Debuggers get ready at different moments: gdb right away, others once they know what to run.
    fn wait_until_ready(&mut self, longest: Duration) -> PackResult<bool> {
        let deadline = Instant::now() + longest;
        while let Some(event) = self.client.event(deadline)? {
            if event.name == "initialized" {
                return Ok(true);
            }
            self.take_in(&event);
        }
        Ok(false)
    }

    /// Fails when the debugger could not start or take hold of the program.
    fn check_started(&mut self) -> PackResult<()> {
        let client = &mut self.client;
        let mut failure = Ok(());
        self.open_requests.retain(|(sequence, command)| {
            match client.early_answer(*sequence, command) {
                None => true,
                Some(answer) => {
                    if let Err(error) = answer {
                        failure = Err(error);
                    }
                    false
                }
            }
        });
        failure
    }

    fn set_breakpoints(&mut self, setup: &Setup, folder: &Path) -> PackResult<()> {
        let mut files: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for breakpoint in &setup.breakpoints {
            let mut rule = json!({"line": breakpoint.line});
            if let Some(condition) = &breakpoint.condition {
                rule["condition"] = json!(condition);
            }
            files.entry(&breakpoint.file).or_default().push(rule);
        }
        for (file, rules) in files {
            let path = if self.kind == Some(Kind::Python) {
                folder.join(file).display().to_string()
            } else {
                file.to_owned()
            };
            let name = file.rsplit('/').next().unwrap_or(file);
            let source = json!({"name": name, "path": path});
            let lines: Vec<&Value> = rules.iter().map(|rule| &rule["line"]).collect();
            self.client.request(
                "setBreakpoints",
                &json!({"source": source, "breakpoints": rules, "lines": lines}),
            )?;
        }
        if !setup.functions.is_empty() {
            let rules: Vec<Value> = setup
                .functions
                .iter()
                .map(|name| json!({"name": name}))
                .collect();
            self.client
                .request("setFunctionBreakpoints", &json!({"breakpoints": rules}))?;
        }
        let filters: &[&str] = match (self.kind, setup.stop_on_raise) {
            (Some(Kind::Python) | None, false) => &["uncaught"],
            (Some(Kind::Python) | None, true) => &["uncaught", "raised"],
            (Some(Kind::Gdb), true) => &["throw"],
            (Some(Kind::Lldb), true) => &["cpp_throw"],
            (_, false) => &[],
        };
        if !filters.is_empty() || self.kind == Some(Kind::Lldb) {
            self.client
                .request("setExceptionBreakpoints", &json!({"filters": filters}))?;
        }
        Ok(())
    }

    fn take_in(&mut self, event: &Event) {
        let body = &event.body;
        let text = |field: &str| body[field].as_str().unwrap_or_default().to_owned();
        match event.name.as_str() {
            "output" => {
                let category = body["category"].as_str().unwrap_or("console");
                let wanted = matches!(category, "stdout" | "stderr");
                if wanted && self.output.len() < MOST_OUTPUT {
                    self.output.push_str(&text("output"));
                } else if wanted {
                    self.lost_output = true;
                }
            }
            "process" => {
                self.pid = body["systemProcessId"]
                    .as_u64()
                    .and_then(|pid| pid.try_into().ok());
            }
            "stopped" => {
                self.stopped_thread = body["threadId"].as_i64().unwrap_or(self.stopped_thread);
                let detail = [text("text"), text("description")]
                    .into_iter()
                    .find(|text| !text.is_empty())
                    .unwrap_or_default();
                self.state = State::Stopped {
                    reason: text("reason"),
                    detail,
                };
            }
            "continued" if !matches!(self.state, State::Ended { .. }) => {
                self.state = State::Running
            }
            "exited" => {
                self.state = State::Ended {
                    code: body["exitCode"].as_i64(),
                    limit: None,
                };
            }
            "terminated" if !matches!(self.state, State::Ended { .. }) => {
                self.state = State::Ended {
                    code: None,
                    limit: None,
                };
            }
            _ => {}
        }
    }

    /// Waits until the program stops or ends, or until the time is up.
    pub fn wait(&mut self, host: &dyn Host, longest: Duration) -> PackResult<()> {
        let deadline = Instant::now() + longest;
        while self.state == State::Running && Instant::now() < deadline {
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped by the owner"));
            }
            let event = self.client.event(deadline.min(Instant::now() + LOOK));
            self.check_started()?;
            match event {
                Ok(Some(event)) => self.take_in(&event),
                Ok(None) => {}
                Err(error) => match self.running.as_ref().and_then(Running::stopped_by) {
                    Some(limit) => {
                        self.state = State::Ended {
                            code: None,
                            limit: Some(limit.name()),
                        };
                    }
                    None if self.is_guest => {
                        self.state = State::Ended {
                            code: None,
                            limit: None,
                        };
                    }
                    None => return Err(error),
                },
            }
        }
        Ok(())
    }

    /// Lets the program go on: `continue`, `next`, `stepIn` or `stepOut`.
    pub fn go_on(&mut self, command: &str) -> PackResult<()> {
        self.permit.subject()?;
        self.state = State::Running;
        self.client
            .request(command, &json!({"threadId": self.stopped_thread}))
            .map(|_| ())
    }

    /// After an attach, lldb reports the signal it stopped each thread with once more. The program
    /// did nothing, so it goes on.
    pub fn is_echo_of_attach(&self) -> bool {
        self.is_guest
            && self.kind == Some(Kind::Lldb)
            && matches!(&self.state, State::Stopped { detail, .. } if detail == "signal SIGSTOP")
    }

    /// Stops the running program where it is.
    pub fn pause(&mut self, host: &dyn Host) -> PackResult<()> {
        self.permit.subject()?;
        if self.interrupt() {
            return self.wait(host, Duration::from_secs(5));
        }
        let body = self.client.request("threads", &json!({}));
        let thread = body
            .ok()
            .and_then(|body| body.pointer("/threads/0/id")?.as_i64())
            .unwrap_or(self.stopped_thread.max(1));
        self.client.request("pause", &json!({"threadId": thread}))?;
        self.wait(host, Duration::from_secs(5))
    }

    /// gdb sometimes sleeps through every request while the program runs and wakes only when the
    /// program itself does something. A signal to the program wakes it.
    #[cfg(unix)]
    fn interrupt(&mut self) -> bool {
        if self.kind != Some(Kind::Gdb) {
            return false;
        }
        let held = self.pid.filter(|pid| crate::target::is_held(*pid));
        held.is_some_and(|pid| pack_confine::interrupt(pid).is_ok())
    }

    #[cfg(not(unix))]
    fn interrupt(&mut self) -> bool {
        false
    }

    pub fn look(&mut self, reach: Reach) -> PackResult<Vec<Thread>> {
        self.permit.subject()?;
        self.name_signal();
        snapshot::take(
            &mut self.client,
            self.stopped_thread,
            reach,
            &self.sources,
            &mut self.masker,
        )
    }

    /// gdb says only that a signal came. This asks which one, and for which address.
    fn name_signal(&mut self) {
        let State::Stopped { reason, detail } = &self.state else {
            return;
        };
        if reason != "signal" || !detail.is_empty() || self.kind != Some(Kind::Gdb) {
            return;
        }
        let mut ask = |expression: &str| {
            let body = self
                .client
                .request(
                    "evaluate",
                    &json!({"expression": expression, "context": "watch"}),
                )
                .ok()?;
            Some(body["result"].as_str()?.to_owned())
        };
        let Some(number) = ask("$_siginfo.si_signo").and_then(|text| text.parse::<u32>().ok())
        else {
            return;
        };
        let mut detail = signal_name(number);
        if matches!(number, 7 | 11) {
            if let Some(address) = ask("$_siginfo._sifields._sigfault.si_addr") {
                let address = address.rsplit(' ').next().unwrap_or_default().to_owned();
                detail = format!("{detail} at address {address}");
            }
        }
        self.state = State::Stopped {
            reason: "signal".into(),
            detail,
        };
    }

    pub fn find(&mut self, frame: usize, path: &[String]) -> PackResult<(u64, String)> {
        self.permit.subject()?;
        snapshot::find(&mut self.client, self.stopped_thread, frame, path)?.ok_or_else(|| {
            PackError::new(ErrorCode::NotFound, "the program has no such variable here").at("/path")
        })
    }

    /// Changes one variable. Returns its new value as the debugger shows it.
    pub fn set(&mut self, holder: u64, name: &str, value: &str) -> PackResult<String> {
        self.permit.subject()?;
        let body = self.client.request(
            "setVariable",
            &json!({"variablesReference": holder, "name": name, "value": value}),
        )?;
        let shown = body["value"].as_str().unwrap_or(value).to_owned();
        Ok(self.masker.named(name, &shown))
    }

    /// What the program printed travels beside the news that it stopped, and may come later.
    fn settle(&mut self) {
        let (state, thread) = (self.state.clone(), self.stopped_thread);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            match self
                .client
                .event(Instant::now() + Duration::from_millis(60))
            {
                Ok(Some(event)) => self.take_in(&event),
                _ => break,
            }
        }
        if state != State::Running {
            self.state = state;
            self.stopped_thread = thread;
        }
    }

    /// Program output so far, with private values hidden, and whether some was left out.
    pub fn take_output(&mut self) -> (String, bool) {
        self.settle();
        let output = std::mem::take(&mut self.output);
        (
            self.masker.text(&output),
            std::mem::take(&mut self.lost_output),
        )
    }

    pub fn shown_state(&mut self) -> State {
        match self.state.clone() {
            State::Stopped { reason, detail } => State::Stopped {
                reason,
                detail: self.masker.text(&detail),
            },
            other => other,
        }
    }

    pub fn permit(&self) -> &Permit {
        &self.permit
    }

    pub fn is_python(&self) -> bool {
        self.kind == Some(Kind::Python)
    }

    pub fn is_guest(&self) -> bool {
        self.is_guest
    }

    /// Ends the session. A program that ran before goes on as if nothing had happened.
    pub fn close(&mut self) {
        self.client.patience = Duration::from_secs(5);
        let _ = self.client.request(
            "disconnect",
            &json!({"restart": false, "terminateDebuggee": !self.is_guest}),
        );
        if let Some(running) = self.running.take() {
            let deadline = Instant::now() + Duration::from_secs(if self.is_guest { 3 } else { 0 });
            while !running.has_ended() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            running.stop(Stop::Cancelled);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.running.is_some() || self.is_guest {
            self.close();
        }
    }
}

fn signal_name(number: u32) -> String {
    let name = match number {
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        11 => "SIGSEGV",
        31 => "SIGSYS",
        other => return format!("signal {other}"),
    };
    name.to_owned()
}

fn not_held() -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        "this computer lets a debugger look only into programs it started. The owner can change \
         that in the system settings (on Linux: kernel.yama.ptrace_scope), or start the program \
         here instead",
    )
}

/// Whether Linux lets a debugger look only into programs that it started.
fn only_own_programs() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .is_ok_and(|scope| scope.trim() != "0")
}

/// The system's own words for "not allowed" say nothing about what to do, and lldb says only that
/// the program ended.
fn explain_attach(error: PackError) -> PackError {
    let text = error.message.to_lowercase();
    let is_refused = ["not permitted", "not allowed", "ptrace"]
        .iter()
        .any(|word| text.contains(word));
    if is_refused || (text.contains("exited during launch or attach") && only_own_programs()) {
        not_held()
    } else {
        error
    }
}
