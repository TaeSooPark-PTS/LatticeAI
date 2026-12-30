//! A sandbox for a program that stays and talks over its standard input and output.
//!
//! [`crate::exec`] runs a command to its end. This makes the command for a process that serves
//! many requests, and leaves starting and stopping it to the caller.

use std::path::{Path, PathBuf};
use std::process::Command;

use lattice_harness_api::{HarnessError, HarnessResult};

/// What the program sees of this computer. Everything else is refused.
#[derive(Debug, Clone, Default)]
pub struct Room {
    pub program: PathBuf,
    /// Folder it starts in. It has to lie in one of the folders below.
    pub cwd: PathBuf,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
    pub env: Vec<(String, String)>,
    /// May talk to programs on this computer over the network.
    pub loopback: bool,
    /// May start the programs of the system and those below `read`.
    pub children: bool,
    /// May use the graphics processor.
    pub gpu: bool,
    /// Local sockets of other programs that it may join.
    pub sockets: Vec<PathBuf>,
    /// Devices that it may open, each by its full path.
    pub devices: Vec<PathBuf>,
    /// Most address space in bytes, where the system can limit it.
    pub address_space: Option<u64>,
    /// Largest file it may write.
    pub file_size: u64,
}

/// True where [`command`] can hold a program back.
pub fn is_enforced() -> bool {
    #[cfg(target_os = "macos")]
    return Path::new("/usr/bin/sandbox-exec").exists();
    #[cfg(target_os = "linux")]
    return crate::linux_bwrap::find_bwrap_binary().is_some()
        && crate::seccomp::SeccompArch::native().is_some();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    return false;
}

/// The command that starts the program in its room, in a process group of its own.
///
/// Fails where the system has no sandbox for it, so nothing ever runs outside of one.
pub fn command(room: &Room) -> HarnessResult<Command> {
    let program = room
        .program
        .canonicalize()
        .map_err(|error| HarnessError::not_found(format!("{}: {error}", room.program.display())))?;
    let cwd = crate::fsutil::canonical_dir(&room.cwd.to_string_lossy())?;
    let mut inside = false;
    for root in room.read.iter().chain(&room.write) {
        let root = root
            .canonicalize()
            .map_err(|error| HarnessError::not_found(format!("{}: {error}", root.display())))?;
        inside |= cwd.starts_with(root);
    }
    if !inside {
        return Err(HarnessError::denied(
            format!("start in {}", cwd.display()),
            "the folder is outside of the sandbox",
        ));
    }
    platform(room, &program, &cwd)
}

#[cfg(unix)]
fn profile(room: &Room) -> lattice_harness_api::code::SandboxProfile {
    use lattice_harness_api::security::NetworkPolicy;
    let texts = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    };
    lattice_harness_api::code::SandboxProfile {
        kind: lattice_harness_api::code::SandboxKind::Seatbelt,
        read_roots: texts(&room.read),
        write_roots: texts(&room.write),
        network: if room.loopback {
            NetworkPolicy::LoopbackOnly
        } else {
            NetworkPolicy::DenyAll
        },
        limits: lattice_harness_api::code::ResourceLimits::default(),
        env: room.env.iter().cloned().collect(),
        allow_subprocess: room.children,
    }
}

#[cfg(unix)]
fn in_own_session(command: &mut Command, room: &Room) {
    use std::os::unix::process::CommandExt;
    let (space, file) = (room.address_space, room.file_size.max(1));
    // SAFETY: `setsid`, `getrlimit` and `setrlimit` are async-signal-safe, and nothing here allocates.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            crate::limits::limit_files_and_memory(file, space)
        });
    }
}

/// Metal compiles shaders in a service and talks to the driver, so both have to be reachable.
#[cfg(target_os = "macos")]
const GPU_RULES: &str = concat!(
    "(allow iokit-open (iokit-user-client-class \"AGXDeviceUserClient\")",
    " (iokit-user-client-class \"IOSurfaceRootUserClient\")",
    " (iokit-user-client-class \"AGPMClient\")",
    " (iokit-user-client-class \"AppleGraphicsControlClient\"))\n",
    "(allow iokit-get-properties)\n",
    "(allow mach-lookup (global-name \"com.apple.MTLCompilerService\")",
    " (xpc-service-name \"com.apple.MTLCompilerService\")",
    " (global-name \"com.apple.gpumemd.source\")",
    " (global-name \"com.apple.cvmsServ\")",
    " (global-name \"com.apple.coremedia.videodecoder\")",
    " (global-name \"com.apple.coremedia.videoencoder\"))\n",
    "(allow user-preference-read (preference-domain \"com.apple.Metal\"))\n"
);

/// Paths outside of the folders: sockets to join and devices to open.
#[cfg(target_os = "macos")]
fn door_rules(room: &Room) -> HarnessResult<String> {
    let mut rules = String::new();
    for socket in &room.sockets {
        // WHY: `/tmp` is a link, and the rules compare the path behind it.
        let folder = socket
            .parent()
            .and_then(|folder| folder.canonicalize().ok());
        let (Some(folder), Some(name)) = (folder, socket.file_name()) else {
            continue;
        };
        let real = door(&folder.join(name))?;
        let (given, folder) = (door(socket)?, door(&folder)?);
        let around = socket.parent().map(door).transpose()?.unwrap_or_default();
        rules.push_str(&format!(
            "(allow file-read-metadata (literal {real}) (literal {given}) (literal {folder}) (literal {around}))\n(allow network-outbound (literal {real}))\n"
        ));
    }
    for device in &room.devices {
        let device = door(device)?;
        rules.push_str(&format!(
            "(allow file-read* file-write-data file-ioctl (literal {device}))\n"
        ));
    }
    Ok(rules)
}

#[cfg(target_os = "macos")]
fn door(path: &Path) -> HarnessResult<String> {
    let text = path.to_string_lossy();
    if path.is_absolute() && !text.contains(['"', '\\', '\n']) {
        Ok(format!("\"{text}\""))
    } else {
        Err(HarnessError::denied(
            format!("open {text}"),
            "the path cannot be named in a rule",
        ))
    }
}

#[cfg(target_os = "macos")]
fn platform(room: &Room, program: &Path, cwd: &Path) -> HarnessResult<Command> {
    let mut rules = crate::seatbelt::render(&profile(room), program)?;
    if room.gpu {
        rules.push_str(GPU_RULES);
    }
    rules.push_str(&door_rules(room)?);
    let mut command = lattice_base::sandbox_cmd::seatbelt_command(
        lattice_base::sandbox_cmd::sandbox_exec_path(),
        &rules,
        &[],
        program,
    );
    command
        .current_dir(cwd)
        .env_clear()
        .envs(room.env.iter().cloned());
    in_own_session(&mut command, room);
    Ok(command)
}

#[cfg(target_os = "linux")]
fn platform(room: &Room, program: &Path, cwd: &Path) -> HarnessResult<Command> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    let bwrap = crate::linux_bwrap::find_bwrap_binary()
        .ok_or_else(|| HarnessError::not_found("bubblewrap (bwrap) is not installed"))?;
    let filter = crate::seccomp::SeccompProgram::native(!room.loopback)?;
    let memfd = crate::seccomp::sealed_memfd(&filter.to_bytes())?;
    let request = lattice_harness_api::code::ExecRequest {
        run_id: "piped".into(),
        program: program.to_string_lossy().into_owned(),
        args: Vec::new(),
        cwd: cwd.to_string_lossy().into_owned(),
        stdin: None,
        profile: {
            let mut profile = profile(room);
            let folder = program.parent().unwrap_or(program);
            profile
                .read_roots
                .push(folder.to_string_lossy().into_owned());
            profile
        },
    };
    let mut spec =
        crate::linux_bwrap::build_bwrap_spec(&request, program, cwd, Some(memfd.as_raw_fd()))?;
    let mut doors = Vec::new();
    let mut door = |kind: &str, path: &Path| {
        if path.exists() {
            let path = path.to_string_lossy().into_owned();
            doors.extend([kind.to_owned(), path.clone(), path]);
        }
    };
    if room.gpu {
        door("--dev-bind", Path::new("/dev/dri"));
    }
    for device in &room.devices {
        door("--dev-bind", device);
    }
    for folder in room.sockets.iter().filter_map(|socket| socket.parent()) {
        door("--ro-bind", folder);
    }
    let end = spec.args.iter().position(|part| part == "--").unwrap_or(0);
    spec.args.splice(end..end, doors);
    let mut command = Command::new(bwrap);
    command.args(&spec.args).env_clear();
    in_own_session(&mut command, room);
    // SAFETY: `inherit_into_child` calls only `fcntl`, which is async-signal-safe and allocates nothing.
    unsafe {
        command.pre_exec(move || crate::seccomp::inherit_into_child(memfd.as_raw_fd()));
    }
    Ok(command)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform(_room: &Room, _program: &Path, _cwd: &Path) -> HarnessResult<Command> {
    Err(HarnessError::unsupported(
        "this system has no sandbox for a program that stays",
    ))
}

/// Programs of the session that `leader` opened, whatever group they chose.
#[cfg(target_os = "macos")]
fn session(leader: libc::pid_t) -> Vec<libc::pid_t> {
    const SPARE: usize = 64;
    let size = std::mem::size_of::<libc::pid_t>();
    // SAFETY: without a buffer the call only counts.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut all: Vec<libc::pid_t> = vec![0; usize::try_from(count).unwrap_or(0) + SPARE];
    let room = libc::c_int::try_from(all.len() * size).unwrap_or(libc::c_int::MAX);
    // SAFETY: the buffer has `room` bytes, and the call writes no more.
    let count = unsafe { libc::proc_listallpids(all.as_mut_ptr().cast(), room) };
    all.truncate(usize::try_from(count).unwrap_or(0));
    // SAFETY: `getsid` takes a number and touches no memory.
    all.retain(|pid| *pid > 1 && unsafe { libc::getsid(*pid) } == leader);
    all
}

/// Ends the program and everything it started. Call it before the program is waited for, while
/// its number cannot belong to another one.
#[cfg(unix)]
pub fn end_session(leader: u32) {
    crate::exec_unix::kill_group(leader);
    #[cfg(target_os = "macos")]
    if let Ok(leader) = libc::pid_t::try_from(leader) {
        // WHY: a program may start another one while the list is read, so it is read until it is empty.
        for _ in 0..16 {
            let mut left = session(leader);
            left.retain(|pid| *pid != leader);
            if left.is_empty() {
                break;
            }
            for pid in left {
                // SAFETY: `kill` takes two numbers, and the number is above one.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

/// Ends the program and everything it started.
#[cfg(not(unix))]
pub fn end_session(_leader: u32) {}
