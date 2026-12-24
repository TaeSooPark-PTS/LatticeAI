//! A program that misbehaves in one chosen way, for the tests of the sandbox.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::process::{Command, ExitCode};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let argument = args.get(1).map_or("", String::as_str);
    match args.first().map(String::as_str) {
        Some("echo") => echo(),
        Some("exit") => ExitCode::from(argument.parse::<u8>().unwrap_or(1)),
        Some("abort") => std::process::abort(),
        Some("memory") => memory(),
        Some("spin") => spin(),
        Some("sleep") => {
            std::thread::sleep(Duration::from_secs(60));
            ExitCode::SUCCESS
        }
        Some("fork") => fork_bomb(argument),
        Some("flood") => flood(),
        Some("disk") => disk(argument),
        Some("read") => answer(std::fs::read(argument).map(|bytes| bytes.len())),
        Some("list") => answer(std::fs::read_dir(argument).map(Iterator::count)),
        Some("write") => answer(std::fs::write(argument, b"changed").map(|()| 7)),
        Some("connect") => answer(TcpStream::connect(argument).map(|_| 0)),
        Some("listen") => answer(TcpListener::bind("127.0.0.1:0").map(|_| 0)),
        Some("send") => answer(
            UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.send_to(b"secret", argument)),
        ),
        Some("run") => answer(
            Command::new(argument)
                .arg("exit")
                .arg("0")
                .status()
                .map(|status| usize::from(status.success())),
        ),
        Some("place") => {
            let here = 0_u8;
            say(&format!("{:p}", std::ptr::from_ref(&here)));
            ExitCode::SUCCESS
        }
        Some("environment") => {
            for (key, value) in std::env::vars() {
                say(&format!("{key}={value}"));
            }
            ExitCode::SUCCESS
        }
        Some("orphan") => orphan(),
        #[cfg(unix)]
        Some("kill") => kill(argument),
        #[cfg(target_os = "linux")]
        Some("calls") => forbidden_calls(argument),
        _ => ExitCode::from(99),
    }
}

fn say(text: &str) {
    drop(writeln!(std::io::stdout().lock(), "{text}"));
}

fn answer(result: std::io::Result<usize>) -> ExitCode {
    match result {
        Ok(count) => {
            say(&format!("done {count}"));
            ExitCode::SUCCESS
        }
        Err(error) => {
            say(&format!("refused {error}"));
            ExitCode::from(13)
        }
    }
}

fn echo() -> ExitCode {
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    drop(std::io::stdout().write_all(&input));
    ExitCode::SUCCESS
}

fn memory() -> ExitCode {
    let mut kept = Vec::new();
    loop {
        let block = vec![0xa5_u8; 1024 * 1024];
        kept.push(block);
        if kept.len() > 64 * 1024 {
            return ExitCode::SUCCESS;
        }
    }
}

fn spin() -> ExitCode {
    let mut state = 1_u64;
    loop {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        std::hint::black_box(state);
    }
}

/// Copies itself without end, but every copy gives up after a few seconds: a sandbox that fails the
/// test must not take the computer with it.
fn fork_bomb(until: &str) -> ExitCode {
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(u64::MAX, |time| time.as_secs())
    };
    let until = until.parse().unwrap_or_else(|_| now() + 3);
    let Ok(own) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let mut children = Vec::new();
    while now() < until {
        match Command::new(&own)
            .args(["fork", &until.to_string()])
            .spawn()
        {
            Ok(child) => children.push(child),
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    ExitCode::SUCCESS
}

fn orphan() -> ExitCode {
    let Ok(own) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    match Command::new(own).arg("sleep").spawn() {
        Ok(child) => {
            say(&child.id().to_string());
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::FAILURE,
    }
}

fn flood() -> ExitCode {
    let line = [b'x'; 8192];
    while std::io::stdout().write_all(&line).is_ok() {}
    ExitCode::SUCCESS
}

fn disk(folder: &str) -> ExitCode {
    let block = vec![1_u8; 1024 * 1024];
    for number in 0..100_000 {
        if std::fs::write(format!("{folder}/{number}"), &block).is_err() {
            return ExitCode::from(28);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(unix)]
fn kill(argument: &str) -> ExitCode {
    let Ok(pid) = argument.parse::<i32>() else {
        return ExitCode::FAILURE;
    };
    // SAFETY: sending a signal touches no memory.
    let result = unsafe { libc::kill(pid, libc::SIGKILL) };
    if result == 0 {
        answer(Ok(0))
    } else {
        answer(Err(std::io::Error::last_os_error()))
    }
}

/// Tries calls that no confined program may make, and prints the ones that went through.
#[cfg(target_os = "linux")]
fn forbidden_calls(argument: &str) -> ExitCode {
    let pid = argument.parse::<libc::c_long>().unwrap_or(1);
    let none: libc::c_long = 0;
    let calls: [(&str, libc::c_long, [libc::c_long; 3]); 12] = [
        ("ptrace", libc::SYS_ptrace, [16, pid, none]),
        (
            "process_vm_readv",
            libc::SYS_process_vm_readv,
            [pid, none, none],
        ),
        ("unshare", libc::SYS_unshare, [0x1000_0000, none, none]),
        ("setsid", libc::SYS_setsid, [none, none, none]),
        ("setpgid", libc::SYS_setpgid, [none, none, none]),
        ("memfd_create", libc::SYS_memfd_create, [none, none, none]),
        ("shmget", libc::SYS_shmget, [none, 4096, 0o1600]),
        ("io_uring_setup", libc::SYS_io_uring_setup, [1, none, none]),
        ("bpf", libc::SYS_bpf, [none, none, none]),
        (
            "perf_event_open",
            libc::SYS_perf_event_open,
            [none, none, none],
        ),
        ("keyctl", libc::SYS_keyctl, [none, none, none]),
        ("clone", libc::SYS_clone, [0x1000_0011, none, none]),
    ];
    for (name, number, given) in calls {
        // SAFETY: every pointer argument is null or a number the kernel checks before use.
        let result = unsafe { libc::syscall(number, given[0], given[1], given[2], none, none) };
        let error = std::io::Error::last_os_error();
        if result != -1 || error.raw_os_error() != Some(libc::EPERM) {
            say(name);
        }
    }
    ExitCode::SUCCESS
}
