//! Who a process is: its program, its user and what runs below it.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lattice_control_core::sink::{HostClass, ProcessTty};
use lattice_control_core::target::ProcessIdentity;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_sys::clock;
use sha2::{Digest, Sha256};

use crate::trust;

/// Programs whose windows belong to the script they run.
const INTERPRETERS: [&str; 9] = [
    "gjs", "java", "mono", "node", "perl", "python", "pypy", "ruby", "wine",
];

fn at(pid: u32, name: &str) -> PathBuf {
    PathBuf::from(format!("/proc/{pid}/{name}"))
}

/// The program file, as the kernel names it.
fn image(pid: u32) -> Option<PathBuf> {
    fs::read_link(at(pid, "exe")).ok()
}

/// Name of the program file, without the note that it was replaced.
pub(crate) fn program_name(pid: u32) -> Option<String> {
    let path = image(pid)?;
    let name = path.file_name()?.to_str()?;
    Some(name.trim_end_matches(" (deleted)").to_string())
}

fn is_interpreter(program: &str) -> bool {
    INTERPRETERS.iter().any(|name| {
        program.strip_prefix(name).is_some_and(|rest| {
            rest.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-') || rest.starts_with('-'))
        })
    })
}

enum Script<'a> {
    File(&'a Path),
    Module(&'a str),
}

/// The script or module that the words of an interpreter name. A program given
/// as text has no name.
fn script<'a>(words: impl Iterator<Item = &'a [u8]>) -> Option<Script<'a>> {
    let text = |word| std::str::from_utf8(word).ok();
    let mut words = words.skip(1).filter(|word| !word.is_empty());
    loop {
        match words.next()? {
            b"-c" | b"-e" => return None,
            b"-m" => return text(words.next()?).map(Script::Module),
            b"-jar" => return text(words.next()?).map(|path| Script::File(Path::new(path))),
            option if option.starts_with(b"-") => {}
            path => return text(path).map(|path| Script::File(Path::new(path))),
        }
    }
}

fn words(pid: u32) -> Vec<u8> {
    fs::read(at(pid, "cmdline")).unwrap_or_default()
}

/// The file of the script that an interpreter runs.
fn script_file(pid: u32) -> Option<PathBuf> {
    match script(words(pid).split(|byte| *byte == 0))? {
        Script::File(path) => Some(fs::read_link(at(pid, "cwd")).ok()?.join(path)),
        Script::Module(_) => None,
    }
}

fn sandboxed_id(pid: u32) -> Option<String> {
    let info = fs::read_to_string(at(pid, "root/.flatpak-info")).ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("name="))
        .map(str::to_string)
}

/// How the application of a process is named: the id of a sandboxed
/// application, or else the name of the program and of the script it runs.
pub fn app_id(pid: u32) -> String {
    let named = || {
        let program = program_name(pid)?;
        let words = words(pid);
        let inner = is_interpreter(&program)
            .then(|| script(words.split(|byte| *byte == 0)))
            .flatten()
            .and_then(|script| match script {
                Script::File(path) => path.file_name()?.to_str(),
                Script::Module(name) => Some(name),
            });
        Some(match inner {
            Some(inner) => format!("{program}:{inner}"),
            None => program,
        })
    };
    sandboxed_id(pid)
        .or_else(named)
        .unwrap_or_else(|| format!("pid:{pid}"))
}

/// Whether `other` speaks for the program of `pid`. A sandboxed application
/// reaches the message bus through a helper with the same id.
pub(crate) fn is_same_program(pid: u32, other: u32) -> bool {
    pid == other || sandboxed_id(pid).is_some_and(|id| sandboxed_id(other) == Some(id))
}

/// The user that runs a process.
fn user_of(pid: u32) -> Option<u32> {
    fs::metadata(format!("/proc/{pid}"))
        .ok()
        .map(|entry| entry.uid())
}

/// Refuses a process that this one must not drive.
pub(crate) fn check_rights(pid: u32) -> HarnessResult<()> {
    // SAFETY: geteuid takes nothing and cannot fail.
    let own = unsafe { libc::geteuid() };
    trust::may_drive(own, user_of(pid))
        .map_err(|barrier| HarnessError::denied("input", barrier.reason()))
}

fn terminal_row(pid: u32) -> Option<ProcessTty> {
    let stat = fs::read_to_string(at(pid, "stat")).ok()?;
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().skip(1);
    let parent = fields.next()?.parse().ok()?;
    let tty: i32 = fields.nth(2)?.parse().ok()?;
    Some(ProcessTty {
        pid,
        parent,
        tty: (tty != 0).then_some(u64::from(tty.unsigned_abs())),
    })
}

/// Every running process with its terminal.
fn table() -> HarnessResult<Vec<ProcessTty>> {
    let entries = fs::read_dir("/proc")
        .map_err(|error| HarnessError::internal(format!("list processes: {error}")))?;
    Ok(entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter_map(terminal_row)
        .collect())
}

/// Whether the application behind a process hosts a terminal.
pub(crate) fn host_class(process: &ProcessIdentity) -> HostClass {
    if clock::process_started(process.pid) != Some(process.started) {
        return HostClass::Unknown;
    }
    table().map_or(HostClass::Unknown, |all| {
        trust::host_of(process.pid, &app_id(process.pid), &all)
    })
}

/// Remembers what each process runs, which is slow to find out.
#[derive(Default)]
pub(crate) struct Processes {
    known: Mutex<HashMap<(u32, u64), String>>,
}

impl Processes {
    const REMEMBERED: usize = 256;

    fn known(&self) -> MutexGuard<'_, HashMap<(u32, u64), String>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn identity(&self, pid: u32) -> HarnessResult<ProcessIdentity> {
        let gone = || HarnessError::not_found(format!("process {pid}"));
        let started = clock::process_started(pid).ok_or_else(gone)?;
        let known = self.known().get(&(pid, started)).cloned();
        let signature = match known {
            Some(signature) => signature,
            None => {
                let signature = signature_of(pid)?;
                if clock::process_started(pid) != Some(started) {
                    return Err(gone());
                }
                let mut all = self.known();
                if all.len() >= Self::REMEMBERED {
                    all.clear();
                }
                all.insert((pid, started), signature.clone());
                signature
            }
        };
        Ok(ProcessIdentity {
            pid,
            started,
            signature,
        })
    }
}

/// Names the exact program file and the script it runs. Linux programs carry
/// no signature of their publisher.
fn signature_of(pid: u32) -> HarnessResult<String> {
    let refused = |error| HarnessError::denied("input", format!("open the program: {error}"));
    let program = File::open(at(pid, "exe")).map_err(refused)?;
    let mut signature = format!("sha256:{}", digest(program)?);
    if program_name(pid).is_some_and(|name| is_interpreter(&name)) {
        if let Some(script) = script_file(pid).and_then(|path| File::open(path).ok()) {
            signature.push('+');
            signature.push_str(&digest(script)?);
        }
    }
    Ok(signature)
}

fn digest(mut file: File) -> HarnessResult<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| HarnessError::internal(format!("read the program: {error}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_known_by_its_program_and_start() {
        let pid = std::process::id();
        let all = Processes::default();
        let first = all.identity(pid).expect("identity");
        assert_eq!(all.identity(pid).expect("again"), first);
        assert_eq!(Some(first.started), clock::process_started(pid));
        assert_eq!(first.signature.len(), "sha256:".len() + 64);
        assert!(app_id(pid).starts_with("lattice_desktop_linux"));
        assert_eq!(host_class(&first), HostClass::Ordinary);
        let earlier = ProcessIdentity {
            started: first.started - 1,
            ..first
        };
        assert_eq!(host_class(&earlier), HostClass::Unknown);
    }

    #[test]
    fn only_programs_that_run_scripts_are_interpreters() {
        for name in ["python3", "python3.12", "gjs-console", "node", "java"] {
            assert!(is_interpreter(name), "{name}");
        }
        for name in ["nodepad", "javaws", "rubymine", "gedit"] {
            assert!(!is_interpreter(name), "{name}");
        }
    }

    #[test]
    fn a_script_is_found_behind_the_options() {
        let named = |line: &str| {
            let words: Vec<&[u8]> = line.split(' ').map(str::as_bytes).collect();
            script(words.into_iter()).map(|script| match script {
                Script::File(path) => path.display().to_string(),
                Script::Module(name) => format!("-m {name}"),
            })
        };
        assert_eq!(named("python3 -I tool.py -c"), Some("tool.py".into()));
        assert_eq!(named("java -jar app.jar"), Some("app.jar".into()));
        assert_eq!(
            named("python3 -m http.server"),
            Some("-m http.server".into())
        );
        assert_eq!(named("python3 -c password"), None);
        assert_eq!(named("node"), None);
    }

    #[test]
    fn a_missing_process_has_no_identity() {
        assert!(Processes::default().identity(u32::MAX).is_err());
        assert_eq!(app_id(u32::MAX), format!("pid:{}", u32::MAX));
    }
}
