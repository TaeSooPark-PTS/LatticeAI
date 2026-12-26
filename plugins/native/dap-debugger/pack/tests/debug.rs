//! Debugs real programs with the debuggers of this computer. Needs `cc`, `rustc`, `python3` and
//! gdb 14 or lldb-dap 22.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use dap_debugger_pack::Debugger;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Pack, PackResult};
use serde_json::{json, Value};

type Try<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SHOP: &str = include_str!("programs/shop.c");
const ORDER: &str = include_str!("programs/order.py");
const WORDS: &str = include_str!("programs/words.rs");
/// Everything in the example programs that must never be shown.
const SECRETS: &[&str] = &[
    "correct-horse",
    "51HxQ2eZ",
    "minji.kim",
    "jun@example",
    "맑은하늘",
    "010-1234",
    "tok-Zx81-9981",
    "tr0ub4dor",
];

/// Compiles an example once.
fn built(source: &str) -> Try<PathBuf> {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let folder = BUILT.get_or_init(|| {
        let folder = std::env::temp_dir().join(format!("dap-programs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let programs = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs");
        for (compiler, args, from, to) in [
            ("cc", &["-g", "-O0", "-pthread"][..], "shop.c", "shop"),
            ("rustc", &["-g", "--edition=2021"][..], "words.rs", "words"),
        ] {
            let done = Command::new(compiler)
                .args(args)
                .arg(format!("{programs}/{from}"))
                .arg("-o")
                .arg(folder.join(to))
                .status()
                .map_err(|error| format!("{compiler}: {error}"))?;
            if !done.success() {
                return Err(format!("{compiler} failed"));
            }
        }
        Ok(folder)
    });
    Ok(folder.clone()?.join(source))
}

fn host() -> PackResult<MemoryHost> {
    MemoryHost::for_pack::<Debugger>()
}

fn with_shop(host: MemoryHost) -> Try<MemoryHost> {
    Ok(host
        .file(
            "program",
            "shop",
            "application/octet-stream",
            &std::fs::read(built("shop")?)?,
        )
        .file("sources", "shop.c", "text/x-c", SHOP.as_bytes()))
}

fn call(
    debugger: &mut Debugger,
    host: &MemoryHost,
    action: &str,
    input: Value,
) -> PackResult<Value> {
    let request = host.request(action, input);
    host.check_request(&request)?;
    let outcome = debugger.invoke(host, &request)?;
    host.check_result(&request, &outcome)?;
    let shown = outcome.output.to_string();
    for secret in SECRETS {
        assert!(!shown.contains(secret), "{action} shows {secret}: {shown}");
    }
    Ok(outcome.output)
}

/// A variable of the innermost frame that has it.
fn variable<'a>(view: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let frames = view["threads"][0]["frames"].as_array()?;
    frames.iter().find_map(|frame| {
        let mut found = &frame["variables"];
        let mut last = None;
        for name in path {
            last = found
                .as_array()?
                .iter()
                .find(|item| item["name"] == json!(name));
            found = &last?["parts"];
        }
        last
    })
}

fn debuggers() -> Try<Vec<String>> {
    let listed = call(&mut Debugger::default(), &host()?, "debuggers", json!({}))?;
    Ok(listed["debuggers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["kind"].as_str().map(str::to_owned))
        .collect())
}

fn native_debuggers() -> Try<Vec<String>> {
    let found: Vec<String> = debuggers()?
        .into_iter()
        .filter(|kind| kind != "python")
        .collect();
    assert!(
        !found.is_empty(),
        "install gdb 14 or lldb-dap 22 to run these tests"
    );
    Ok(found)
}

/// Who traces a program right now, as the system sees it. Zero is nobody.
fn tracer(pid: u32) -> Try<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("TracerPid:"));
    Ok(line.ok_or("no TracerPid")?.trim().parse()?)
}

/// The example program, waiting. It ends with the test.
struct Waiting(Child);

impl Waiting {
    fn start() -> Try<Self> {
        let mut child = Command::new(built("shop")?)
            .arg("wait")
            .stdout(Stdio::piped())
            .spawn()?;
        let mut lines = BufReader::new(child.stdout.take().ok_or("no output")?).lines();
        let waiting = Self(child);
        while lines.next().ok_or("the example ended")?? != "ready" {}
        std::thread::spawn(move || lines.for_each(drop));
        Ok(waiting)
    }

    fn id(&self) -> u32 {
        self.0.id()
    }

    fn lives(&mut self) -> Try<bool> {
        Ok(self.0.try_wait()?.is_none())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_breakpoint_shows_stack_variables_and_code() -> Try {
    let line = SHOP
        .lines()
        .position(|line| line.contains("sum += each->id"))
        .ok_or("line")?
        + 1;
    for kind in native_debuggers()? {
        let host = with_shop(host()?)?;
        let shown = call(
            &mut Debugger::default(),
            &host,
            "capture",
            json!({"adapter": kind, "breakpoints": [{"file": "shop.c", "line": line}], "max_stops": 3}),
        )?;
        let stops = shown["stops"].as_array().ok_or("stops")?;
        assert_eq!(stops.len(), 2, "{kind}: {shown:#}");
        assert_eq!(stops[0]["reason"], json!("breakpoint"), "{kind}");
        let top = &stops[1]["threads"][0]["frames"][0];
        assert!(
            top["function"]
                .as_str()
                .is_some_and(|name| name.starts_with("total")),
            "{top}"
        );
        assert_eq!(top["line"], json!(line));
        assert!(top["code"].to_string().contains("sum += each->id"));
        let value = |path: &[&str]| variable(&stops[1], path).map(|found| found["value"].clone());
        assert_eq!(value(&["sum"]), Some(json!("15")), "{kind}: {shown:#}");
        let shown_text = shown.to_string();
        assert!(shown_text.contains("안녕하세요"), "{kind}: {shown:#}");
        assert!(shown_text.contains("12.5"), "{kind}");
        assert!(shown_text.contains("[masked secret]") && shown_text.contains("[masked email]"));
        assert_eq!(shown["end"], json!({"state": "ended", "code": 0}), "{kind}");
        assert!(
            shown["output"]
                .as_str()
                .is_some_and(|text| text.contains("total 36")),
            "{kind}: {}",
            shown["output"]
        );
        assert_eq!(host.authorized().len(), 1);
    }
    Ok(())
}

#[test]
fn a_crash_is_caught_where_it_happens() -> Try {
    for kind in native_debuggers()? {
        let shown = call(
            &mut Debugger::default(),
            &with_shop(host()?)?,
            "capture",
            json!({"adapter": kind, "args": ["crash"], "max_stops": 5}),
        )?;
        let stop = &shown["stops"][0];
        assert!(
            matches!(stop["reason"].as_str(), Some("signal" | "exception")),
            "{kind}: {shown:#}"
        );
        let top = &stop["threads"][0]["frames"][0];
        assert!(top["function"]
            .as_str()
            .is_some_and(|name| name.starts_with("main")));
        assert!(
            top["code"].to_string().contains("missing->id"),
            "{kind}: {top:#}"
        );
        assert_eq!(shown["stops"].as_array().map(Vec::len), Some(1));
    }
    Ok(())
}

#[test]
fn a_hanging_program_is_paused_and_shown() -> Try {
    for kind in native_debuggers()? {
        let shown = call(
            &mut Debugger::default(),
            &with_shop(host()?)?,
            "capture",
            json!({"adapter": kind, "args": ["hang"], "seconds": 2}),
        )?;
        assert_eq!(shown["timed_out"], json!(true), "{kind}");
        assert!(
            variable(&shown["stops"][0], &["turns"]).is_some(),
            "{kind}: {shown:#}"
        );
    }
    let shown = call(
        &mut Debugger::default(),
        &host()?.file("program", "order.py", "text/x-python", ORDER.as_bytes()),
        "capture",
        json!({"args": ["hang"], "seconds": 2}),
    )?;
    assert!(
        shown["stops"][0]["threads"][0]["frames"][0]["function"] == json!("main"),
        "{shown:#}"
    );
    Ok(())
}

#[test]
fn standard_input_reaches_the_program() -> Try {
    for kind in native_debuggers()? {
        let host =
            with_shop(host()?)?.file("stdin", "in.txt", "text/plain", "가나다 $HOME\n".as_bytes());
        let shown = call(
            &mut Debugger::default(),
            &host,
            "capture",
            json!({"adapter": kind, "args": ["read"], "functions": ["total"]}),
        )?;
        let line = variable(&shown["stops"][0], &["line"]).ok_or("line")?;
        assert!(
            line["value"].to_string().contains("가나다 $HOME"),
            "{kind}: {line}"
        );
    }
    let host = host()?
        .file("program", "order.py", "text/x-python", ORDER.as_bytes())
        .file("stdin", "in.txt", "text/plain", "가나다\n".as_bytes());
    let shown = call(
        &mut Debugger::default(),
        &host,
        "capture",
        json!({"args": ["read"]}),
    )?;
    assert!(
        shown["output"].to_string().contains("읽음 가나다"),
        "{shown:#}"
    );
    Ok(())
}

#[test]
fn python_programs_need_nothing_installed() -> Try {
    let line = ORDER
        .lines()
        .position(|line| line.contains("sum_so_far += "))
        .ok_or("line")?
        + 1;
    let host = host()?.file("program", "order.py", "text/x-python", ORDER.as_bytes());
    let shown = call(
        &mut Debugger::default(),
        &host,
        "capture",
        json!({
            "args": ["crash"],
            "env": {"SHOP_TOKEN": "tok-Zx81-9981"},
            "breakpoints": [{"file": "order.py", "line": line, "condition": "order.name == '배'"}],
            "max_stops": 5,
        }),
    )?;
    let stops = shown["stops"].as_array().ok_or("stops")?;
    assert_eq!(stops.len(), 2, "{shown:#}");
    assert_eq!(
        variable(&stops[0], &["order", "price"]).map(|v| &v["value"]),
        Some(&json!("2500"))
    );
    assert_eq!(
        variable(&stops[0], &["order", "name"]).map(|v| &v["value"]),
        Some(&json!("'배'"))
    );
    assert_eq!(
        variable(&stops[0], &["sum_so_far"]).map(|v| &v["value"]),
        Some(&json!("3600"))
    );
    assert_eq!(
        variable(&stops[0], &["token"]).map(|v| &v["value"]),
        Some(&json!("[masked secret]"))
    );
    assert_eq!(stops[1]["reason"], json!("exception"));
    assert!(
        stops[1]["detail"].to_string().contains("ZeroDivisionError"),
        "{}",
        stops[1]
    );
    assert_eq!(
        variable(&stops[1], &["result"]).map(|v| &v["value"]),
        Some(&json!("8600"))
    );
    assert!(
        shown["output"].to_string().contains("합계 8600"),
        "{shown:#}"
    );
    Ok(())
}

#[test]
fn rust_strings_are_readable_and_panics_are_shown() -> Try {
    let line = WORDS
        .lines()
        .position(|line| line.contains("let words ="))
        .ok_or("line")?
        + 1;
    for kind in native_debuggers()? {
        let host = host()?
            .file(
                "program",
                "words",
                "application/octet-stream",
                &std::fs::read(built("words")?)?,
            )
            .file("sources", "words.rs", "text/x-rust", WORDS.as_bytes());
        let shown = call(
            &mut Debugger::default(),
            &host,
            "capture",
            json!({"adapter": kind, "breakpoints": [{"file": "words.rs", "line": line}]}),
        )?;
        let stop = &shown["stops"][0];
        let text = variable(stop, &["text"]).ok_or("text")?;
        assert_eq!(text["value"], json!("\"하나 둘 셋\""), "{kind}: {shown:#}");
        assert!(stop.to_string().contains("주간 보고"), "{kind}: {stop:#}");
        assert!(stop.to_string().contains("[masked secret]"), "{kind}");
    }
    Ok(())
}

#[test]
fn nothing_starts_or_is_looked_into_without_approval() -> Try {
    let mut waiting = Waiting::start()?;
    let watched = waiting.id();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watcher = {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut seen = 0_u32;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                seen += u32::from(tracer(watched).is_ok_and(|tracer| tracer != 0));
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            seen
        })
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0")?;
    port.set_nonblocking(true)?;
    let number = port.local_addr()?.port();
    let mut debugger = Debugger::default();
    let refusing = with_shop(host()?)?.refusing();
    let bare = host()?.refusing();
    let mut denied = 0;
    for (host, action, input) in [
        (&refusing, "capture", json!({})),
        (&refusing, "open", json!({})),
        (&bare, "inspect", json!({"pid": watched})),
        (&bare, "open", json!({"pid": watched})),
        (&bare, "inspect", json!({"port": number})),
        (&bare, "open", json!({"port": number})),
    ] {
        let error = call(&mut debugger, host, action, input)
            .err()
            .ok_or("it was allowed")?;
        assert_eq!(error.code, ErrorCode::Denied, "{action}: {error:?}");
        denied += 1;
    }
    let token = "0".repeat(64);
    for (action, input) in [
        ("look", json!({"token": token})),
        ("control", json!({"token": token, "step": "continue"})),
        ("write", json!({"token": token, "path": ["go"], "value": 1})),
        ("close", json!({"token": token})),
    ] {
        let error = call(&mut debugger, &host()?, action, input)
            .err()
            .ok_or("it was allowed")?;
        assert_eq!(error.code, ErrorCode::Denied, "{action}: {error:?}");
        denied += 1;
    }
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        watcher.join().map_err(|_| "watcher")?,
        0,
        "somebody traced the program"
    );
    assert!(
        port.accept().is_err(),
        "somebody connected to the debug port"
    );
    assert_eq!(denied, 10);
    assert!(waiting.lives()?);
    Ok(())
}

#[test]
fn a_running_program_is_looked_into_and_goes_on() -> Try {
    for kind in native_debuggers()? {
        let mut waiting = Waiting::start()?;
        let host = host()?.file("sources", "shop.c", "text/x-c", SHOP.as_bytes());
        let shown = call(
            &mut Debugger::default(),
            &host,
            "inspect",
            json!({"adapter": kind, "pid": waiting.id(), "look": {"all_threads": true}}),
        )?;
        let threads = shown["view"]["threads"].as_array().ok_or("threads")?;
        assert_eq!(threads.len(), 2, "{kind}: {shown:#}");
        assert!(shown.to_string().contains("wait_here"), "{kind}");
        assert_eq!(host.authorized().len(), 1);
        assert_eq!(host.authorized()[0].kind, "debug.attach");
        assert!(waiting.lives()?, "{kind}");
        assert_eq!(tracer(waiting.id())?, 0, "{kind}");
    }
    Ok(())
}

#[test]
fn a_session_changes_a_variable_only_with_approval() -> Try {
    for kind in native_debuggers()? {
        let mut waiting = Waiting::start()?;
        let host = host()?;
        let mut debugger = Debugger::default();
        let opened = call(
            &mut debugger,
            &host,
            "open",
            json!({"adapter": kind, "pid": waiting.id()}),
        )?;
        let token = opened["token"].clone();
        assert_ne!(tracer(waiting.id())?, 0);
        let frames = opened["view"]["threads"][0]["frames"]
            .as_array()
            .ok_or("frames")?;
        let frame = frames
            .iter()
            .position(|frame| {
                frame["function"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("main"))
            })
            .ok_or("main")?;
        let change = json!({"token": token, "frame": frame, "path": ["go"], "value": 42});
        let refusing = MemoryHost::for_pack::<Debugger>()?.refusing();
        for (action, input) in [
            ("write", change.clone()),
            ("control", json!({"token": token, "step": "continue"})),
        ] {
            let error = call(&mut debugger, &refusing, action, input)
                .err()
                .ok_or("allowed")?;
            assert_eq!(
                error.code,
                ErrorCode::Denied,
                "{kind} {action}: {error:?} {opened:#}"
            );
        }
        let code =
            json!({"token": token, "frame": frame, "path": ["go"], "value": "system(\"id\")"});
        assert!(call(&mut debugger, &host, "write", code).is_err());
        assert!(waiting.lives()?);
        let written = call(&mut debugger, &host, "write", change)?;
        assert_eq!(written, json!({"before": "0", "after": "42"}), "{kind}");
        let went = call(
            &mut debugger,
            &host,
            "control",
            json!({"token": token, "step": "continue", "seconds": 10}),
        )?;
        assert_eq!(went["view"]["state"], json!("ended"), "{kind}: {went:#}");
        assert!(waiting.0.wait()?.success(), "{kind}");
        let kinds: Vec<String> = host
            .authorized()
            .into_iter()
            .map(|effect| effect.kind)
            .collect();
        assert_eq!(kinds, ["debug.attach", "debug.write", "debug.control"]);
        let shown = json!(host.authorized()).to_string();
        assert!(
            !shown.contains(token.as_str().ok_or("token")?),
            "an approval shows the token"
        );
    }
    Ok(())
}

#[test]
fn closing_leaves_a_program_alone_that_was_there_before() -> Try {
    for kind in native_debuggers()? {
        let mut waiting = Waiting::start()?;
        let host = host()?;
        let mut debugger = Debugger::default();
        let opened = call(
            &mut debugger,
            &host,
            "open",
            json!({"adapter": kind, "pid": waiting.id()}),
        )?;
        let token = opened["token"].clone();
        let closed = call(&mut debugger, &host, "close", json!({"token": token}))?;
        assert_eq!(closed, json!({"program_goes_on": true}));
        assert!(call(&mut debugger, &host, "look", json!({"token": token})).is_err());
        assert!(waiting.lives()?, "{kind}");
        assert_eq!(tracer(waiting.id())?, 0, "{kind}");
    }
    Ok(())
}

#[test]
fn a_python_session_goes_step_by_step() -> Try {
    let host = host()?.file("program", "order.py", "text/x-python", ORDER.as_bytes());
    let mut debugger = Debugger::default();
    let opened = call(
        &mut debugger,
        &host,
        "open",
        json!({"functions": ["charge"]}),
    )?;
    let token = opened["token"].clone();
    let host = MemoryHost::for_pack::<Debugger>()?;
    let mut last = Value::Null;
    for _ in 0..3 {
        last = call(
            &mut debugger,
            &host,
            "control",
            json!({"token": token, "step": "next"}),
        )?;
    }
    assert!(
        variable(&last["view"], &["sum_so_far"]).is_some(),
        "{last:#}"
    );
    let written = call(
        &mut debugger,
        &host,
        "write",
        json!({"token": token, "path": ["sum_so_far"], "value": 100}),
    )?;
    assert_eq!(written, json!({"before": "0", "after": "100"}));
    let end = call(
        &mut debugger,
        &host,
        "control",
        json!({"token": token, "step": "continue"}),
    )?;
    assert!(end["output"].to_string().contains("합계 8700"), "{end:#}");
    Ok(())
}

#[test]
fn the_program_cannot_leave_the_sandbox() -> Try {
    let source = r#"
import os, socket
found = []
for name in ("/etc/passwd", os.path.expanduser("~root/.bashrc"), "/proc/1/environ"):
    try:
        open(name).read()
        found.append(name)
    except OSError:
        pass
try:
    socket.create_connection(("127.0.0.1", 80), 1)
    found.append("network")
except PermissionError:
    pass
except OSError as error:
    found.append(str(error))
print("reached", found)
"#;
    let host = host()?.file("program", "escape.py", "text/x-python", source.as_bytes());
    let shown = call(&mut Debugger::default(), &host, "capture", json!({}))?;
    assert_eq!(shown["output"], json!("reached []\n"), "{shown:#}");
    Ok(())
}

/// Runs where the `debugpy` module of Python is installed.
#[test]
fn a_waiting_python_debugger_is_joined_on_its_port() -> Try {
    let knows = Command::new("python3")
        .args(["-c", "import debugpy"])
        .stderr(Stdio::null())
        .status()?;
    if !knows.success() {
        return Ok(());
    }
    let number = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let order = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/order.py");
    let mut program = Command::new("python3")
        .args(["-Xfrozen_modules=off", "-m", "debugpy", "--listen"])
        .arg(format!("127.0.0.1:{number}"))
        .args(["--wait-for-client", order])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let line = ORDER
        .lines()
        .position(|line| line.contains("def charge"))
        .ok_or("line")?
        + 2;
    let input = json!({"port": number, "breakpoints": [{"file": order, "line": line}]});
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut debugger = Debugger::default();
    let shown = loop {
        let host = host()?;
        match call(&mut debugger, &host, "open", input.clone()) {
            Err(error) if error.code == ErrorCode::Unavailable && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(300));
            }
            shown => break shown,
        }
    };
    let lives = program.try_wait()?.is_none();
    program.kill()?;
    program.wait()?;
    let shown = shown?;
    assert!(lives, "{shown:#}");
    assert_eq!(shown["view"]["state"], json!("stopped"), "{shown:#}");
    assert!(shown.to_string().contains("charge"), "{shown:#}");
    Ok(())
}
