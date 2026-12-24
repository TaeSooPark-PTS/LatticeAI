use lattice_harness_api::code::ResourceLimits;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RlimitPlan {
    pub cpu_seconds: u64,
    pub address_space_bytes: u64,
    pub file_size_bytes: u64,
    pub processes: u64,
}

impl RlimitPlan {
    pub fn from_limits(limits: &ResourceLimits, existing_user_processes: u64) -> Self {
        Self {
            cpu_seconds: u64::from(limits.cpu_seconds.max(1)),
            address_space_bytes: u64::from(limits.memory_mb.max(1)) * 1024 * 1024,
            file_size_bytes: limits.max_file_bytes.max(1),
            processes: existing_user_processes + u64::from(limits.max_processes.max(1)),
        }
    }
}

#[cfg(target_os = "macos")]
pub fn user_process_count() -> u64 {
    const PROC_UID_ONLY: u32 = 4;
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut capacity = 4096usize;
    loop {
        let mut pids = vec![0 as libc::pid_t; capacity];
        let bytes = (capacity * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: `pids` owns `capacity` pid slots and `bytes` is exactly their size, so the kernel cannot write past the buffer.
        let written =
            unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), bytes) };
        if written <= 0 {
            return 0;
        }
        let count = written as usize / std::mem::size_of::<libc::pid_t>();
        if count < capacity {
            return pids[..count].iter().filter(|pid| **pid > 0).count() as u64;
        }
        capacity *= 2;
    }
}

#[cfg(not(target_os = "macos"))]
pub fn user_process_count() -> u64 {
    0
}

#[cfg(unix)]
fn set(resource: libc::c_int, value: u64) -> std::io::Result<()> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `current` is a live, writable rlimit the call fills in.
    if unsafe { libc::getrlimit(resource as _, &mut current) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let wanted = value as libc::rlim_t;
    let hard = if current.rlim_max == libc::RLIM_INFINITY {
        wanted
    } else {
        current.rlim_max.min(wanted)
    };
    let limit = libc::rlimit {
        rlim_cur: wanted.min(hard),
        rlim_max: hard,
    };
    // SAFETY: `limit` is a fully initialised rlimit that outlives the call; setrlimit only reads it.
    if unsafe { libc::setrlimit(resource as _, &limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn resident_bytes(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: `info` is a zeroed `proc_taskinfo` and `size` is its exact byte length, the layout PROC_PIDTASKINFO writes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: `proc_pidinfo` reported writing the full struct, which also started zeroed.
    Some(unsafe { info.assume_init() }.pti_resident_size)
}

#[cfg(not(target_os = "macos"))]
pub fn resident_bytes(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

#[cfg(unix)]
pub fn apply(plan: &RlimitPlan) -> std::io::Result<()> {
    apply_resource_limits(plan)?;
    set(libc::RLIMIT_NPROC as libc::c_int, plan.processes)?;
    Ok(())
}

#[cfg(unix)]
pub fn apply_resource_limits(plan: &RlimitPlan) -> std::io::Result<()> {
    set(libc::RLIMIT_CPU as libc::c_int, plan.cpu_seconds)?;
    match set(libc::RLIMIT_AS as libc::c_int, plan.address_space_bytes) {
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {}
        other => other?,
    }
    set(libc::RLIMIT_FSIZE as libc::c_int, plan.file_size_bytes)?;
    Ok(())
}

/// Limits for a process that stays: its files, and its address space where the system can.
#[cfg(unix)]
pub(crate) fn limit_files_and_memory(file: u64, space: Option<u64>) -> std::io::Result<()> {
    set(libc::RLIMIT_CORE as libc::c_int, 0)?;
    set(libc::RLIMIT_FSIZE as libc::c_int, file)?;
    match space.map(|space| set(libc::RLIMIT_AS as libc::c_int, space)) {
        Some(Err(error)) if error.raw_os_error() != Some(libc::EINVAL) => Err(error),
        _ => Ok(()),
    }
}
