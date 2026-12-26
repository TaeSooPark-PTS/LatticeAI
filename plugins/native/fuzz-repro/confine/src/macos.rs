//! The macOS sandbox: Seatbelt, either the application's own or one made for the run.

use std::ffi::{c_char, c_int, c_void, CStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;

use crate::unix::{self, Rlimits};
use crate::usage::Usage;
use crate::{ConfineError, ConfineResult, Purpose, Shield, Spec};

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// What a pack that only reads files gives up. The system ships a profile with a similar name, but
/// macOS 27 ends a process that asks for it.
const SEALED: &CStr =
    c"(version 1)(allow default)(deny network*)(deny process-fork)(deny process-exec*)";

unsafe extern "C" {
    fn sandbox_check(pid: c_int, operation: *const c_char, kind: c_int, ...) -> c_int;
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
}

/// How many nanoseconds one tick of the system clock is, as a fraction.
#[repr(C)]
#[derive(Clone, Copy)]
struct Timebase {
    numer: u32,
    denom: u32,
}

/// What every program may read: the system itself, without anyone's settings or data.
const SYSTEM: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Apple",
    "/Library/Developer",
    "/Library/Frameworks",
    "/Applications/Xcode.app",
    "/opt/homebrew",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
    "/private/etc/localtime",
    "/nix/store",
];

const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"];

pub(crate) fn program_folders() -> Vec<PathBuf> {
    [
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/opt/homebrew/opt/llvm/bin",
        "/usr/local/opt/llvm/bin",
        "/Library/Developer/CommandLineTools/usr/bin",
        "/Applications/Xcode.app/Contents/Developer/usr/bin",
        "/Library/Frameworks/Python.framework/Versions/Current/bin",
        "/usr/bin",
        "/bin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn already_confined() -> bool {
    // SAFETY: a null operation asks only whether the process has a sandbox.
    unsafe { sandbox_check(libc::getpid(), std::ptr::null(), 0) != 0 }
}

pub(crate) fn shield() -> ConfineResult<Shield> {
    let inherited = already_confined();
    if !inherited && !Path::new(SANDBOX_EXEC).is_file() {
        return Err(ConfineError::Unavailable(format!(
            "{SANDBOX_EXEC} is missing"
        )));
    }
    Ok(Shield {
        kind: "seatbelt",
        inherited,
        signals: !inherited,
    })
}

pub(crate) fn seal_self() -> ConfineResult<bool> {
    if already_confined() {
        return Ok(false);
    }
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: `SEALED` is a terminated string and `error` a place for the pointer the call may set.
    let answer = unsafe { sandbox_init(SEALED.as_ptr(), 0, &mut error) };
    if !error.is_null() {
        // SAFETY: the pointer came from `sandbox_init` just now and is freed once.
        unsafe { sandbox_free_error(error) };
    }
    Ok(answer == 0)
}

/// Writes a path as a string of the profile language.
fn quoted(path: &Path) -> ConfineResult<String> {
    let text = path.to_str().ok_or_else(|| {
        ConfineError::Unavailable(format!("the path {} is not Unicode", path.display()))
    })?;
    if text.contains(['\n', '\r', '\0']) {
        return Err(ConfineError::Unavailable("a path has a line break".into()));
    }
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// Seatbelt compares real paths, so `/tmp` and `/var` have to be resolved first.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn profile(spec: &Spec) -> ConfineResult<String> {
    use std::fmt::Write;
    if spec.purpose == Purpose::Attach {
        return Ok("(version 1)\n(allow default)\n(deny network*)\n".into());
    }
    let mut text = String::from(
        "(version 1)\n(deny default)\n(deny network*)\n\
         (allow process-fork)\n(allow signal (target same-sandbox))\n\
         (allow sysctl-read)\n(allow file-read-metadata)\n(allow file-read* (literal \"/\"))\n\
         (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\"))\n",
    );
    if spec.purpose != Purpose::Program {
        text.push_str(
            "(allow process-info*)\n(allow mach-priv-task-port)\n(allow mach-task-name)\n\
             (allow mach-lookup)\n(allow mach-register)\n(allow pseudo-tty)\n\
             (allow file-read* file-write* file-ioctl (regex #\"^/dev/(ptmx|ttys[0-9]+)$\"))\n",
        );
    }
    let mut add = |operations: &str, kind: &str, path: &Path| -> ConfineResult<()> {
        writeln!(text, "(allow {operations} ({kind} {}))", quoted(path)?)
            .map_err(|error| ConfineError::Io(io::Error::other(error)))
    };
    for path in SYSTEM {
        add(
            "file-read* process-exec* file-map-executable",
            "subpath",
            Path::new(path),
        )?;
    }
    for path in DEVICES {
        add(
            "file-read* file-write-data file-ioctl",
            "literal",
            Path::new(path),
        )?;
    }
    add(
        "file-read* process-exec* file-map-executable",
        "literal",
        &real(&spec.program),
    )?;
    for path in &spec.read {
        add(
            "file-read* process-exec* file-map-executable",
            "subpath",
            &real(path),
        )?;
    }
    for path in &spec.write {
        add("file-read* file-write*", "subpath", &real(path))?;
    }
    Ok(text)
}

/// One confined program and everything it starts.
pub(crate) struct Process {
    pid: i32,
    ticks_to_nanos: (u64, u64),
}

impl Process {
    pub fn start(spec: &Spec) -> ConfineResult<(Self, Child)> {
        let shield = shield()?;
        let mut command = if shield.inherited {
            unix::command(spec, &spec.program)
        } else {
            let mut args: Vec<OsString> = vec![
                "-p".into(),
                profile(spec)?.into(),
                // WHY: a Python environment is known only by the path of its link.
                spec.program.clone().into(),
            ];
            args.extend(spec.args.iter().cloned());
            let wrapped = Spec {
                args,
                ..spec.clone()
            };
            unix::command(&wrapped, Path::new(SANDBOX_EXEC))
        };
        let limits = Rlimits::new(&spec.limits, true, || tasks_of_user(unix::user()));
        // SAFETY: the closure runs between fork and exec and only makes system calls.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, move || limits.enter());
        }
        let child = command.spawn().map_err(ConfineError::Start)?;
        let pid =
            i32::try_from(child.id()).map_err(|error| ConfineError::Io(io::Error::other(error)))?;
        let mut base = Timebase { numer: 1, denom: 1 };
        // SAFETY: `base` is a plain structure that the call fills.
        unsafe { mach_timebase_info(&mut base) };
        let process = Self {
            pid,
            ticks_to_nanos: (u64::from(base.numer), u64::from(base.denom.max(1))),
        };
        Ok((process, child))
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    pub fn usage(&self) -> Usage {
        let mut total = Usage::default();
        let mut ticks = 0_u64;
        for pid in self.run_members() {
            let Some(info) = task_info(pid) else {
                continue;
            };
            total.processes += 1;
            total.memory_kib += info.pti_resident_size / 1024;
            ticks = ticks
                .saturating_add(info.pti_total_user)
                .saturating_add(info.pti_total_system);
        }
        let (numer, denom) = self.ticks_to_nanos;
        total.cpu_ms = ticks.saturating_mul(numer) / denom / 1_000_000;
        total
    }

    pub fn run_members(&self) -> Vec<i32> {
        let mut found = vec![self.pid];
        found.extend(listed(|buffer, size| {
            // SAFETY: `buffer` has room for `size` bytes.
            unsafe { libc::proc_listpgrppids(self.pid, buffer, size) }
        }));
        let mut index = 0;
        while let Some(parent) = found.get(index).copied() {
            found.extend(listed(|buffer, size| {
                // SAFETY: `buffer` has room for `size` bytes.
                unsafe { libc::proc_listchildpids(parent, buffer, size) }
            }));
            index += 1;
            let mut seen = std::collections::BTreeSet::new();
            found.retain(|pid| *pid > 0 && seen.insert(*pid));
        }
        found
    }
}

const MOST_LISTED: usize = 4096;

/// Calls a function that fills a list of process numbers and answers how many there are.
fn listed(fill: impl Fn(*mut c_void, c_int) -> c_int) -> Vec<i32> {
    let mut buffer = vec![0_i32; MOST_LISTED];
    let size = c_int::try_from(MOST_LISTED * std::mem::size_of::<i32>()).unwrap_or(0);
    let count = usize::try_from(fill(buffer.as_mut_ptr().cast(), size)).unwrap_or(0);
    buffer.truncate(count);
    buffer
}

fn task_info(pid: i32) -> Option<libc::proc_taskinfo> {
    // SAFETY: the structure holds numbers only, for which zero is valid.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: `info` has room for `size` bytes.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    (filled == size).then_some(info)
}

fn tasks_of_user(uid: u32) -> u64 {
    listed(|buffer, size| {
        // SAFETY: `buffer` has room for `size` bytes.
        unsafe { libc::proc_listpids(4, uid, buffer, size) / 4 }
    })
    .len() as u64
}
