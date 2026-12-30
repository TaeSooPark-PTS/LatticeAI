use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

const PATH: &str = "/opt/homebrew/bin:/usr/bin:/bin:/usr/local/bin";

pub(crate) struct Launch {
    pub command: Command,
    _cwd: tempfile::TempDir,
    #[cfg(target_os = "linux")]
    _filter: std::fs::File,
}

fn denied(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

fn check_launcher(value: &str) -> io::Result<()> {
    let name = value
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or_default();
    if matches!(stem, "npx" | "npx-cli" | "uvx" | "pnpx" | "bunx") {
        return Err(denied(
            "Unverified package launcher. Configure a locally installed executable.",
        ));
    }
    Ok(())
}

fn resolve(program: &str) -> io::Result<PathBuf> {
    check_launcher(program)?;
    let path = if Path::new(program).is_absolute() {
        PathBuf::from(program)
    } else if !program.contains(['/', '\\']) {
        PATH.split(':')
            .map(|dir| Path::new(dir).join(program))
            .find(|p| p.is_file())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "local executable not found"))?
    } else {
        return Err(denied("Use an absolute executable path"));
    };
    let path = path.canonicalize()?;
    check_launcher(&path.to_string_lossy())?;
    if !path.is_file() {
        return Err(denied("Expected a local executable"));
    }
    Ok(path)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn prepare(
    program: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
) -> io::Result<Launch> {
    use std::os::unix::process::CommandExt;
    let program = resolve(program)?;
    for token in args.iter().flat_map(|arg| arg.split_ascii_whitespace()) {
        check_launcher(token.trim_matches(['\'', '"', ';']))?;
    }
    for key in env.keys() {
        let upper = key.to_ascii_uppercase();
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || upper.starts_with("DYLD_")
            || upper.starts_with("LD_")
            || matches!(
                upper.as_str(),
                "PATH" | "HOME" | "TMPDIR" | "ENV" | "BASH_ENV" | "GCONV_PATH" | "LOCPATH"
            )
        {
            return Err(denied("Unsafe child environment key"));
        }
    }
    let cwd = tempfile::tempdir()?;
    let root = cwd.path().canonicalize()?;
    #[cfg(target_os = "macos")]
    let mut command = mac_command(&program, &root)?;
    #[cfg(target_os = "linux")]
    let (mut command, filter) = linux_command(&program, &root)?;
    command
        .args(args)
        .current_dir(&root)
        .env_clear()
        .env("PATH", PATH)
        .env("HOME", &root)
        .env("TMPDIR", &root)
        .envs(env)
        .process_group(0);
    apply_limits(&mut command);
    Ok(Launch {
        command,
        _cwd: cwd,
        #[cfg(target_os = "linux")]
        _filter: filter,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn prepare(
    program: &str,
    _: &[String],
    _: &BTreeMap<String, String>,
) -> io::Result<Launch> {
    resolve(program)?;
    Err(denied("Enforced streaming sandbox unavailable"))
}

#[cfg(target_os = "macos")]
fn mac_command(program: &Path, root: &Path) -> io::Result<Command> {
    let framework = program
        .parent()
        .and_then(Path::parent)
        .filter(|path| {
            path.starts_with("/opt/homebrew/Cellar")
                && program
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("python3"))
        })
        .map(|path| path.join("Resources/Python.app/Contents/MacOS/Python"))
        .filter(|p| p.is_file());
    let program = framework.as_deref().unwrap_or(program);
    let profile = r#"(version 1)
(deny default)
(allow sysctl-read)
(allow process-info* (target self))
(allow signal (target self))
(allow process-exec (literal (param "EXEC")) (literal "/bin/sh") (literal "/bin/bash"))
(allow file-read-metadata)
(allow file-read* (literal "/") (literal (param "EXEC")) (subpath "/System") (subpath "/usr/lib")
 (subpath "/usr/share") (subpath "/usr/bin") (subpath "/bin") (subpath "/Library/Developer")
 (subpath "/opt/homebrew/Cellar") (subpath "/opt/homebrew/opt")
 (subpath "/private/var/db/dyld") (subpath "/private/var/db/timezone")
 (literal "/dev/random") (literal "/dev/urandom") (literal "/dev/null") (literal "/dev/zero"))
(allow file-read* file-write* (subpath (param "ROOT")))
(allow file-write-data (literal "/dev/null"))
"#;
    let exec_param = program.display().to_string();
    let root_param = root.display().to_string();
    let command = lattice_base::sandbox_cmd::seatbelt_command(
        lattice_base::sandbox_cmd::sandbox_exec_path(),
        profile,
        &[("EXEC", &exec_param), ("ROOT", &root_param)],
        program,
    );
    Ok(command)
}

#[cfg(target_os = "linux")]
fn linux_command(program: &Path, root: &Path) -> io::Result<(Command, std::fs::File)> {
    use std::io::{Seek, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (arch, blocked): (u32, &[u32]) = match (std::env::consts::ARCH, usize::BITS) {
        ("x86_64", 64) => (
            0xc000003e,
            &[41, 53, 56, 57, 58, 101, 165, 272, 308, 321, 435],
        ),
        ("aarch64", 64) => (0xc00000b7, &[40, 97, 117, 198, 199, 220, 268, 280, 435]),
        _ => return Err(denied("Unsupported seccomp architecture")),
    };
    let mut filter = tempfile::tempfile()?;
    let mut emit = |opcode: u16, yes: u8, no: u8, value: u32| -> io::Result<()> {
        filter.write_all(&opcode.to_ne_bytes())?;
        filter.write_all(&[yes, no])?;
        filter.write_all(&value.to_ne_bytes())
    };
    emit(0x20, 0, 0, 4)?;
    emit(0x15, 1, 0, arch)?;
    emit(6, 0, 0, 0x80000000)?;
    emit(0x20, 0, 0, 0)?;
    emit(0x35, 0, 1, 0x40000000)?;
    emit(6, 0, 0, 0x80000000)?;
    for &nr in blocked {
        emit(0x15, 0, 1, nr)?;
        emit(6, 0, 0, 0x50001)?;
    }
    emit(6, 0, 0, 0x7fff0000)?;
    filter.rewind()?;
    let fd = filter.as_raw_fd();
    let mut args = lattice_base::sandbox_cmd::bwrap_base_args(false);
    for path in ["/usr", "/lib", "/lib64", "/bin"] {
        if Path::new(path).exists() {
            args.extend(["--ro-bind".to_string(), path.to_string(), path.to_string()]);
        }
    }
    let program_str = program.to_string_lossy().into_owned();
    let root_str = root.to_string_lossy().into_owned();
    args.extend([
        "--ro-bind".to_string(),
        program_str.clone(),
        program_str.clone(),
        "--bind".to_string(),
        root_str.clone(),
        root_str.clone(),
        "--chdir".to_string(),
        root_str,
        "--seccomp".to_string(),
        fd.to_string(),
        "--".to_string(),
        program_str,
    ]);
    let mut cmd =
        lattice_base::sandbox_cmd::bwrap_command(lattice_base::sandbox_cmd::bwrap_path(), &args);
    unsafe extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    // SAFETY: The launch retains the filter through spawn. Only async-signal-safe F_SETFD runs in the child.
    unsafe {
        cmd.pre_exec(move || {
            if fcntl(fd, 2, 0i32) < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    Ok((cmd, filter))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn apply_limits(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    #[repr(C)]
    struct Limit {
        soft: u64,
        hard: u64,
    }
    unsafe extern "C" {
        fn setrlimit(resource: i32, limit: *const Limit) -> i32;
    }
    #[cfg(target_os = "macos")]
    let limits = [(0, 60), (1, 16 * 1024 * 1024)];
    #[cfg(target_os = "linux")]
    let limits = [(0, 60), (1, 16 * 1024 * 1024), (9, 1024 * 1024 * 1024)];
    // SAFETY: On Darwin and 64-bit Linux rlimit holds two u64 fields. The child only calls async-signal-safe setrlimit with a live stack value.
    unsafe {
        command.pre_exec(move || {
            for (resource, bytes) in limits {
                let limit = Limit {
                    soft: bytes,
                    hard: bytes,
                };
                if setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn over_memory_limit(pid: u32) -> bool {
    unsafe extern "C" {
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut std::ffi::c_void,
            size: i32,
        ) -> i32;
    }
    const PROC_PIDTASKINFO: i32 = 4;
    let mut info = [0u64; 12];
    let size = std::mem::size_of_val(&info) as i32;
    // SAFETY: The aligned buffer holds Darwin's 96-byte proc_taskinfo, whose second u64 is the resident byte count.
    let written = unsafe {
        proc_pidinfo(
            pid as i32,
            PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    written == size && info[1] > 512 * 1024 * 1024
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_prepare_uses_unified_sandbox_builder_and_blocks_unsafe_inputs() {
        let err = prepare("npx", &[], &BTreeMap::new())
            .err()
            .expect("npx launcher blocked");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let mut bad_env = BTreeMap::new();
        bad_env.insert(
            "DYLD_INSERT_LIBRARIES".to_string(),
            "/tmp/evil.dylib".to_string(),
        );
        let env_err = prepare("/bin/echo", &["ok".to_string()], &bad_env)
            .err()
            .expect("unsafe env blocked");
        assert_eq!(env_err.kind(), io::ErrorKind::PermissionDenied);

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let launch = prepare("/bin/echo", &["hello".to_string()], &BTreeMap::new())
                .expect("prepare succeeds for /bin/echo");
            #[cfg(target_os = "macos")]
            assert_eq!(
                launch.command.get_program(),
                lattice_base::sandbox_cmd::sandbox_exec_path()
            );
            #[cfg(target_os = "linux")]
            {
                assert_eq!(
                    launch.command.get_program(),
                    lattice_base::sandbox_cmd::bwrap_path()
                );
                let args: Vec<String> = launch
                    .command
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                assert!(!args.contains(&"--share-net".to_string()));
            }
        }
    }
}
