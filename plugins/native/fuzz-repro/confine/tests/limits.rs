//! Each test runs a program that breaks one rule and measures that the rule holds.

use std::path::{Path, PathBuf};
use std::time::Instant;

use pack_confine::{run, spawn, Ending, Finished, Limits, Purpose, Spec, Stop};

type Outcome = Result<(), Box<dyn std::error::Error>>;

const PROBE: &str = env!("CARGO_BIN_EXE_confine-probe");

fn folder(name: &str) -> std::io::Result<PathBuf> {
    let path =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    if path.exists() {
        std::fs::remove_dir_all(&path)?;
    }
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

fn spec(work: &Path, args: &[&str]) -> Spec {
    Spec {
        program: PathBuf::from(PROBE),
        args: args.iter().map(Into::into).collect(),
        cwd: work.to_path_buf(),
        write: vec![work.to_path_buf()],
        ..Spec::default()
    }
}

fn try_it(name: &str, args: &[&str]) -> Result<Finished, Box<dyn std::error::Error>> {
    Ok(run(&spec(&folder(name)?, args))?)
}

#[test]
fn an_ordinary_program_gets_its_input_and_answers() -> Outcome {
    let work = folder("echo")?;
    let mut spec = spec(&work, &["echo"]);
    spec.stdin = "크래시 입력".repeat(50_000).into_bytes();
    let done = run(&spec)?;
    assert!(done.succeeded(), "{done:?}");
    assert_eq!(done.stdout, spec.stdin);
    assert_eq!(try_it("exit", &["exit", "7"])?.ending, Ending::Exit(7));
    Ok(())
}

#[test]
fn a_program_that_ignores_its_input_is_no_failure() -> Outcome {
    let work = folder("ignore")?;
    let mut spec = spec(&work, &["exit", "0"]);
    spec.stdin = vec![b'x'; 4 * 1024 * 1024];
    assert!(run(&spec)?.succeeded());
    Ok(())
}

#[test]
fn memory_stops_at_the_limit() -> Outcome {
    for sparse in [false, true] {
        let mut spec = spec(&folder(&format!("memory-{sparse}"))?, &["memory"]);
        spec.limits.memory_mib = 200;
        spec.sparse_memory = sparse;
        let done = run(&spec)?;
        assert!(!done.succeeded());
        if sparse {
            assert_eq!(done.stop, Some(Stop::Memory));
        }
        assert!(
            done.peak_memory_kib < 800 * 1024,
            "{} KiB",
            done.peak_memory_kib
        );
    }
    Ok(())
}

#[test]
fn processor_time_stops_at_the_limit() -> Outcome {
    let mut spec = spec(&folder("spin")?, &["spin"]);
    spec.limits.cpu_ms = 400;
    let done = run(&spec)?;
    assert_eq!(done.stop, Some(Stop::Cpu));
    assert!((300..1500).contains(&done.cpu_ms), "{} ms", done.cpu_ms);
    Ok(())
}

#[test]
fn a_program_that_waits_stops_at_the_time_limit() -> Outcome {
    let mut spec = spec(&folder("sleep")?, &["sleep"]);
    spec.limits.wall_ms = 300;
    let started = Instant::now();
    assert_eq!(run(&spec)?.stop, Some(Stop::Wall));
    assert!(started.elapsed().as_millis() < 3000);
    Ok(())
}

#[test]
fn a_fork_bomb_is_stopped_with_all_its_copies() -> Outcome {
    let mut spec = spec(&folder("fork")?, &["fork"]);
    spec.read.push(PathBuf::from(PROBE));
    spec.limits.processes = 12;
    let running = spawn(&spec)?;
    let started = Instant::now();
    while running.stopped_by().is_none() && started.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let id = running.id();
    assert_eq!(running.wait()?.stop, Some(Stop::Processes));
    #[cfg(target_os = "linux")]
    assert_eq!(in_group(id)?, 0);
    #[cfg(not(target_os = "linux"))]
    let _ = id;
    Ok(())
}

/// The kernel holds the number of tasks even when the watcher gets no time to look. It never does so
/// for root, so a run of root counts as a user of its own.
#[cfg(target_os = "linux")]
#[test]
fn the_kernel_caps_the_number_of_tasks_too() -> Outcome {
    let mut spec = spec(&folder("tasks")?, &["sleep"]);
    spec.limits.processes = 4;
    let running = spawn(&spec)?;
    let about = |name: &str| std::fs::read_to_string(format!("/proc/{}/{name}", running.id()));
    let (limits, status) = (about("limits")?, about("status")?);
    let number = |text: &str, start: &str, at: usize| -> Option<u64> {
        let line = text.lines().find_map(|line| line.strip_prefix(start))?;
        line.split_whitespace().nth(at)?.parse().ok()
    };
    assert_ne!(number(&status, "Uid:", 0), Some(0), "{status}");
    assert!(number(&limits, "Max processes", 1).is_some(), "{limits}");
    let rights = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name))?;
        u64::from_str_radix(line.trim(), 16).ok()
    };
    for name in ["CapEff:", "CapPrm:", "CapBnd:"] {
        let held = rights(name).ok_or("no capabilities listed")?;
        assert!(
            held & !0b0110 == 0
                || name == "CapBnd:" && number(&status, "NoNewPrivs:", 0) == Some(1),
            "{name} {status}"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn in_group(group: u32) -> std::io::Result<usize> {
    let wanted = group.to_string();
    let mut count = 0;
    for entry in std::fs::read_dir("/proc")?.flatten() {
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let field = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(2));
        let zombie = stat.contains(") Z ");
        count += usize::from(field == Some(wanted.as_str()) && !zombie);
    }
    Ok(count)
}

#[test]
fn nothing_stays_behind_when_the_first_program_ends() -> Outcome {
    let mut spec = spec(&folder("orphan")?, &["orphan"]);
    spec.read.push(PathBuf::from(PROBE));
    let started = Instant::now();
    let done = run(&spec)?;
    assert!(done.succeeded(), "{done:?}");
    assert!(started.elapsed().as_secs() < 10);
    let pid = String::from_utf8(done.stdout)?.trim().parse::<u32>()?;
    #[cfg(target_os = "linux")]
    assert!(!std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| !stat.contains(") Z ")));
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
    Ok(())
}

#[test]
fn output_and_disk_stop_at_the_limit() -> Outcome {
    let mut flood = spec(&folder("flood")?, &["flood"]);
    flood.limits.output_bytes = 100_000;
    let done = run(&flood)?;
    assert_eq!(done.stop, Some(Stop::Output));
    assert_eq!(done.stdout.len(), 100_000);

    let work = folder("disk")?;
    let path = work.display().to_string();
    let mut disk = spec(&work, &["disk", &path]);
    disk.limits.disk_mib = 32;
    let done = run(&disk)?;
    assert_eq!(done.stop, Some(Stop::Disk));
    let used: u64 = std::fs::read_dir(&work)?
        .flatten()
        .filter_map(|entry| Some(entry.metadata().ok()?.len()))
        .sum();
    assert!(used < 600 * 1024 * 1024, "{used}");
    std::fs::remove_dir_all(&work)?;
    Ok(())
}

#[test]
fn there_is_no_network() -> Outcome {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?.to_string();
    for args in [["connect", &address], ["listen", ""], ["send", &address]] {
        let done = try_it("network", &args)?;
        assert_eq!(done.ending, Ending::Exit(13), "{args:?}");
    }
    listener.set_nonblocking(true)?;
    assert!(listener.accept().is_err());
    Ok(())
}

#[test]
fn only_the_given_folders_are_there() -> Outcome {
    let outside = folder("outside")?;
    let secret = outside.join("비밀.txt");
    std::fs::write(&secret, "secret")?;
    let secret_path = secret.display().to_string();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    let refused = [
        ["read", &secret_path],
        ["write", &secret_path],
        ["list", &home],
        ["read", "/etc/passwd"],
        ["read", "/etc/shadow"],
        ["list", "/tmp"],
        ["list", "/proc/1"],
    ];
    for args in refused {
        let done = try_it("folders", &args)?;
        assert_eq!(done.ending, Ending::Exit(13), "{args:?}");
    }
    assert_eq!(std::fs::read_to_string(&secret)?, "secret");

    let work = folder("allowed")?;
    let mut read = spec(&work, &["read", &secret_path]);
    read.read.push(outside.clone());
    assert!(run(&read)?.succeeded());
    let mut write = spec(&work, &["write", &secret_path]);
    write.read.push(outside);
    assert_eq!(run(&write)?.ending, Ending::Exit(13));
    Ok(())
}

#[test]
fn a_written_file_cannot_be_run() -> Outcome {
    let work = folder("written")?;
    let copy = work.join("copy");
    std::fs::copy(PROBE, &copy)?;
    let path = copy.display().to_string();
    assert_eq!(run(&spec(&work, &["run", &path]))?.ending, Ending::Exit(13));
    Ok(())
}

#[test]
fn the_environment_is_exactly_what_was_given() -> Outcome {
    let mut spec = spec(&folder("environment")?, &["environment"]);
    spec.env = vec![("LANG".into(), "ko_KR.UTF-8".into())];
    let done = run(&spec)?;
    assert_eq!(String::from_utf8(done.stdout)?, "LANG=ko_KR.UTF-8\n");
    Ok(())
}

#[test]
#[cfg(unix)]
fn other_programs_cannot_be_stopped() -> Outcome {
    let mut other = std::process::Command::new("/bin/sleep").arg("30").spawn()?;
    let done = try_it("kill", &["kill", &other.id().to_string()])?;
    let alive = other.try_wait()?.is_none();
    other.kill()?;
    other.wait()?;
    assert!(alive);
    assert_eq!(done.ending, Ending::Exit(13));
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn addresses_repeat_and_kernel_doors_are_shut() -> Outcome {
    let first = try_it("place", &["place"])?.stdout;
    assert_eq!(first, try_it("place", &["place"])?.stdout);
    let done = try_it("calls", &["calls", &std::process::id().to_string()])?;
    assert!(done.succeeded(), "{done:?}");
    assert_eq!(String::from_utf8(done.stdout)?, "");
    Ok(())
}

#[test]
fn a_crash_is_told_apart_from_a_limit() -> Outcome {
    let done = try_it("abort", &["abort"])?;
    assert_eq!(done.stop, None);
    #[cfg(unix)]
    assert_eq!(done.ending, Ending::Signal(6));
    Ok(())
}

#[test]
fn a_debugger_is_confined_too() -> Outcome {
    for purpose in [Purpose::Debugger, Purpose::Attach] {
        let mut spec = spec(
            &folder(&format!("{purpose:?}"))?,
            &["connect", "127.0.0.1:9"],
        );
        spec.purpose = purpose;
        spec.limits = Limits::default();
        let done = run(&spec)?;
        assert_eq!(done.ending, Ending::Exit(13), "{done:?}");
    }
    Ok(())
}
