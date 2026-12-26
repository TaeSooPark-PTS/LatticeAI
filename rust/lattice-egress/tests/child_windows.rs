//! Programs that this one starts on Windows, which keeps them on this machine once an
//! administrator has set the rule of the installer.
#![cfg(windows)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use lattice_egress::child::{confine, is_enforced, ChildReach};

const NO_CONNECTION: i32 = 7;
const NO_NAME: i32 = 6;

/// Puts the keeper where the installer does: beside the program that starts others.
fn installed() -> &'static Path {
    static KEEPER: OnceLock<PathBuf> = OnceLock::new();
    KEEPER.get_or_init(|| {
        let own = std::env::current_exe().expect("own path");
        let place = own.parent().expect("folder").join("lattice-egressd.exe");
        let built = std::fs::read(env!("CARGO_BIN_EXE_lattice-egressd")).expect("keeper");
        let own = place.with_extension(format!("{}.new", std::process::id()));
        let start = Instant::now();
        // WHY: other tests put the same file there at the same time, and Windows locks it while it runs.
        while std::fs::read(&place).ok().as_ref() != Some(&built) {
            assert!(start.elapsed() < Duration::from_secs(20), "cannot install");
            std::fs::write(&own, &built).expect("write");
            if std::fs::rename(&own, &place).is_err() {
                thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = std::fs::remove_file(&own);
        place
    })
}

/// Whether the rule holds here. The job that sets it says so, and there it must.
fn holds() -> bool {
    installed();
    let expected = std::env::var_os("LATTICE_NETWORK_RULE").is_some();
    let holds = is_enforced();
    assert!(holds || !expected, "Windows does not keep programs here");
    holds
}

fn run(program: &str, args: &[&str]) -> Output {
    installed();
    confine(program, args, ChildReach::ThisMachine)
        .output()
        .expect("start")
}

fn curl(address: &str) -> Vec<String> {
    ["--noproxy", "*", "-sS", "-m", "5", "-o", "NUL", address]
        .map(str::to_owned)
        .to_vec()
}

/// A page on this machine.
fn page() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            answer(stream);
        }
    });
    port
}

fn answer(mut stream: TcpStream) {
    let mut asked = [0u8; 1024];
    if stream.read(&mut asked).is_ok() {
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    }
}

#[test]
fn a_started_program_reaches_this_machine_and_nothing_beyond_it() {
    let here = curl(&format!("http://127.0.0.1:{}/", page()));
    let here: Vec<&str> = here.iter().map(String::as_str).collect();
    let output = run("curl", &here);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    if !holds() {
        return;
    }
    for address in [
        "http://1.1.1.1/",
        "https://github.com/",
        "http://[2606:4700:4700::1111]/",
    ] {
        let args = curl(address);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let kept = run("curl", &args);
        let code = kept.status.code();
        assert!(
            code == Some(NO_CONNECTION) || code == Some(NO_NAME),
            "{address}: {kept:?}"
        );
        // WHY: what a kept program starts, and a script, must be kept as well.
        let line = args.join(" ");
        let nested = run("cmd", &["/d", "/c", &format!("curl {line}")]);
        assert_ne!(nested.status.code(), Some(0), "{address}: {nested:?}");
    }
    // WHY: a datagram that is dropped looks sent, so only the missing answer tells.
    let ask = ["-timeout=3", "-retry=1", "github.com", "1.1.1.1"];
    let answered = |output: &Output| {
        String::from_utf8_lossy(&output.stdout)
            .to_lowercase()
            .contains("name:")
    };
    let kept = run("nslookup", &ask);
    assert!(!answered(&kept), "{kept:?}");
    let free = Command::new("nslookup").args(ask).output().expect("start");
    assert!(answered(&free), "{free:?}");
    let free = Command::new("curl")
        .args(curl("https://github.com/"))
        .status()
        .expect("start");
    assert!(free.success(), "programs of the person must not be kept");
}

#[test]
fn arguments_output_and_the_exit_code_pass_through() {
    let folder = tempfile::tempdir().expect("folder");
    let script = folder.path().join("say it.cmd");
    std::fs::write(&script, "@echo off\r\necho [%~1] [%~2]\r\nexit /b 37\r\n").expect("write");
    let script = script.to_str().expect("text");
    let output = run(script, &["one two", "셋"]);
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.starts_with("[one two] ["), "{said}");
}

#[test]
fn a_missing_program_does_not_start() {
    installed();
    for program in ["lattice-no-such-program", r"C:\no\such\program.exe"] {
        let error = confine(program, ["x"], ChildReach::Nothing)
            .spawn()
            .expect_err("missing");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}

#[test]
fn ending_the_start_ends_the_program() {
    installed();
    let folder = tempfile::tempdir().expect("folder");
    let mark = folder.path().join("alive");
    let command = format!(
        "while ($true) {{ [IO.File]::WriteAllText('{}', [string](Get-Date).Ticks); Start-Sleep -Milliseconds 100 }}",
        mark.display()
    );
    let mut child = confine(
        "powershell",
        ["-NoProfile", "-Command", &command],
        ChildReach::Nothing,
    )
    .stdout(Stdio::null())
    .spawn()
    .expect("start");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !mark.exists() {
        assert!(Instant::now() < deadline, "the program did not run");
        thread::sleep(Duration::from_millis(50));
    }
    child.kill().expect("kill");
    child.wait().expect("wait");
    thread::sleep(Duration::from_millis(500));
    std::fs::remove_file(&mark).expect("nobody writes any more");
    thread::sleep(Duration::from_millis(600));
    assert!(
        !mark.exists(),
        "the program outlived the one that started it"
    );
}
