use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lattice_harness_api::code::ExecRequest;
use lattice_harness_api::{HarnessError, HarnessResult};
use windows_sys::Win32::Foundation::{
    SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::config::SandboxConfig;
use crate::output::Captured;
use crate::windows_appcontainer::{wide, AclGrants, AppContainer};
use crate::windows_job::{
    command_line, environment_block, plain_path, root_grants, RawJob, WindowsJobLimits,
};

fn os_error(context: &str) -> HarnessError {
    HarnessError::internal(format!("{context}: {}", std::io::Error::last_os_error()))
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: Every caller passes a handle freshly returned by a successful Win32 create call that nothing else owns, so OwnedHandle may close it.
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

pub(crate) fn validate(request: &ExecRequest) -> HarnessResult<(PathBuf, PathBuf)> {
    let program = Path::new(&request.program);
    if !program.is_absolute() || !program.is_file() {
        return Err(HarnessError::invalid(format!(
            "program {} must be an existing absolute path",
            request.program
        )));
    }
    let cwd = crate::fsutil::canonical_dir(&request.cwd)?;
    let mut roots = crate::seatbelt::canonical_roots(&request.profile.read_roots, "read")?;
    roots.extend(crate::seatbelt::canonical_roots(
        &request.profile.write_roots,
        "write",
    )?);
    if !roots.iter().any(|root| cwd.starts_with(root)) {
        return Err(HarnessError::denied(
            format!("exec cwd {}", request.cwd),
            "working directory is outside every sandbox root",
        ));
    }
    Ok((program.to_path_buf(), cwd))
}

pub(crate) struct Job(OwnedHandle);

impl Job {
    pub(crate) fn with_limits(limits: &WindowsJobLimits) -> HarnessResult<Self> {
        // SAFETY: Null security attributes and a null name create an anonymous job with default security.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(os_error("CreateJobObjectW failed"));
        }
        let job = Job(owned(raw));
        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is plain old data, so the all-zero bit pattern is valid.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | if limits.kill_on_job_close {
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            } else {
                0
            };
        info.BasicLimitInformation.ActiveProcessLimit = limits.max_processes;
        info.ProcessMemoryLimit = limits.max_memory_bytes as usize;
        // SAFETY: `job` owns a live job handle and `info` is a fully initialised struct whose exact size is passed.
        let configured = unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return Err(os_error("SetInformationJobObject failed"));
        }
        Ok(job)
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    pub(crate) fn terminate(&self) {
        // SAFETY: `self` owns a live job handle; terminating its processes has no memory-safety preconditions.
        unsafe {
            TerminateJobObject(self.raw(), 1);
        }
    }

    pub(crate) fn peak_process_memory(&self) -> Option<u64> {
        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is plain old data, so the all-zero bit pattern is valid.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `self` owns a live job handle and `info` is a writable struct whose exact size is passed.
        let ok = unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.PeakProcessMemoryUsed as u64)
    }
}

pub(crate) struct Pipe {
    pub parent: OwnedHandle,
    pub child: OwnedHandle,
}

pub(crate) fn pipe(child_reads: bool) -> HarnessResult<Pipe> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let mut read: HANDLE = std::ptr::null_mut();
    let mut write: HANDLE = std::ptr::null_mut();
    // SAFETY: `read` and `write` are writable locals and `attributes` is a live SECURITY_ATTRIBUTES.
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(os_error("CreatePipe failed"));
    }
    let (read, write) = (owned(read), owned(write));
    let (parent, child) = if child_reads {
        (write, read)
    } else {
        (read, write)
    };
    // SAFETY: `parent` owns a live pipe handle; this only clears its inherit flag.
    if unsafe { SetHandleInformation(parent.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(os_error("SetHandleInformation failed"));
    }
    Ok(Pipe { parent, child })
}

struct AttributeList {
    buffer: Vec<usize>,
}

impl AttributeList {
    fn new(count: u32) -> HarnessResult<Self> {
        let mut size = 0usize;
        // SAFETY: A null list with a live `size` asks only for the required byte count.
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size);
        }
        let words = size.div_ceil(std::mem::size_of::<usize>()).max(1);
        let mut list = Self {
            buffer: vec![0usize; words],
        };
        // SAFETY: `list.buffer` holds at least `size` bytes, word-aligned, and `size` carries that capacity in.
        if unsafe { InitializeProcThreadAttributeList(list.ptr(), count, 0, &mut size) } == 0 {
            list.buffer.clear();
            return Err(os_error("InitializeProcThreadAttributeList failed"));
        }
        Ok(list)
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }

    fn set<T>(&mut self, attribute: u32, value: *const T, bytes: usize) -> HarnessResult<()> {
        // SAFETY: The list was initialised in `new`; callers pass a pointer to a value that stays alive until CreateProcessW consumes the list, with its exact size.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.ptr(),
                0,
                attribute as usize,
                value.cast(),
                bytes,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(os_error("UpdateProcThreadAttribute failed"));
        }
        Ok(())
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            // SAFETY: A non-empty buffer means InitializeProcThreadAttributeList succeeded, so the list is deleted exactly once.
            unsafe { DeleteProcThreadAttributeList(self.ptr()) };
        }
    }
}

pub(crate) struct LaunchSpec<'a> {
    pub program: &'a Path,
    pub command_line: String,
    pub environment: Vec<u16>,
    pub cwd: &'a Path,
}

pub(crate) struct SuspendedChild {
    process: OwnedHandle,
    thread: OwnedHandle,
    resumed: bool,
}

pub(crate) fn spawn_suspended(
    spec: &LaunchSpec<'_>,
    container: Option<&mut AppContainer>,
    stdio: [&OwnedHandle; 3],
) -> HarnessResult<SuspendedChild> {
    let mut inherit: [HANDLE; 3] = stdio.map(|handle| handle.as_raw_handle());
    let mut attributes = AttributeList::new(2)?;
    attributes.set(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        inherit.as_mut_ptr(),
        std::mem::size_of_val(&inherit),
    )?;
    let capabilities = container.map(|container| {
        let (list, count) = container.capabilities();
        SECURITY_CAPABILITIES {
            AppContainerSid: container.sid(),
            Capabilities: list,
            CapabilityCount: count,
            Reserved: 0,
        }
    });
    if let Some(capabilities) = capabilities.as_ref() {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            capabilities as *const SECURITY_CAPABILITIES,
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
        )?;
    }
    // SAFETY: STARTUPINFOEXW is plain old data, so the all-zero bit pattern is valid.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherit[0];
    startup.StartupInfo.hStdOutput = inherit[1];
    startup.StartupInfo.hStdError = inherit[2];
    startup.lpAttributeList = attributes.ptr();
    let application = wide(spec.program.as_os_str());
    let mut command: Vec<u16> = spec
        .command_line
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let cwd = wide(spec.cwd.as_os_str());
    // SAFETY: PROCESS_INFORMATION is plain old data, so the all-zero bit pattern is valid.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `application`, `command`, `cwd` and the environment block are live NUL-terminated UTF-16 buffers; `startup` and its attribute list (with the values it points to) outlive the call, and `info` is writable.
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_SUSPENDED
                | EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_NO_WINDOW,
            spec.environment.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    if created == 0 {
        return Err(os_error("CreateProcessW failed for the sandboxed child"));
    }
    Ok(SuspendedChild {
        process: owned(info.hProcess),
        thread: owned(info.hThread),
        resumed: false,
    })
}

impl SuspendedChild {
    pub(crate) fn process(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    fn kill(&self) {
        // SAFETY: `self.process()` is a live process handle owned by this child.
        unsafe {
            TerminateProcess(self.process(), 1);
        }
    }

    pub(crate) fn assign_and_resume(&mut self, job: HANDLE) -> HarnessResult<()> {
        // SAFETY: `job` is a live job handle owned by the caller and the process handle is owned by this child.
        if unsafe { AssignProcessToJobObject(job, self.process()) } == 0 {
            let error = std::io::Error::last_os_error();
            self.kill();
            return Err(HarnessError::internal(format!(
                "AssignProcessToJobObject failed ({error}); the suspended child was terminated"
            )));
        }
        // SAFETY: `self.thread` owns the suspended primary thread handle.
        if unsafe { ResumeThread(self.thread.as_raw_handle()) } == u32::MAX {
            let error = std::io::Error::last_os_error();
            self.kill();
            return Err(HarnessError::internal(format!(
                "ResumeThread failed ({error}); the child was terminated"
            )));
        }
        self.resumed = true;
        Ok(())
    }

    pub(crate) fn wait(&self, millis: u64) -> HarnessResult<bool> {
        let timeout = u32::try_from(millis).unwrap_or(u32::MAX - 1);
        // SAFETY: `self.process()` is a live process handle owned by this child.
        match unsafe { WaitForSingleObject(self.process(), timeout) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(os_error("WaitForSingleObject failed")),
        }
    }

    pub(crate) fn exit_code(&self) -> i32 {
        let mut code = 0u32;
        // SAFETY: `self.process()` is a live process handle and `code` is a writable local.
        if unsafe { GetExitCodeProcess(self.process(), &mut code) } == 0 {
            return -1;
        }
        code as i32
    }
}

impl Drop for SuspendedChild {
    fn drop(&mut self) {
        if !self.resumed {
            self.kill();
        }
    }
}

fn read_all(handle: OwnedHandle, ceiling: u64) -> Captured {
    let mut file = std::fs::File::from(handle);
    let mut captured = Captured::default();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) | Err(_) => return captured,
            Ok(read) => captured.push(&buffer[..read], ceiling),
        }
    }
}

#[cfg(test)]
fn sandbox_environment(env: &BTreeMap<String, String>) -> HarnessResult<Vec<u16>> {
    environment_block(&with_system_root(env))
}

fn with_system_root(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut merged = env.clone();
    if !merged
        .keys()
        .any(|key| key.eq_ignore_ascii_case("SystemRoot"))
    {
        if let Ok(root) = std::env::var("SystemRoot") {
            merged.insert("SystemRoot".to_string(), root);
        }
    }
    merged
}

const CONTAINER_FOLDER_VARIABLES: [&str; 3] = ["LOCALAPPDATA", "TEMP", "TMP"];

fn container_environment(
    env: &BTreeMap<String, String>,
    container_folder: &Path,
) -> HarnessResult<Vec<u16>> {
    let mut merged = with_system_root(env);
    let folder = container_folder.to_string_lossy().into_owned();
    for variable in CONTAINER_FOLDER_VARIABLES {
        if !merged.keys().any(|key| key.eq_ignore_ascii_case(variable)) {
            merged.insert(variable.to_string(), folder.clone());
        }
    }
    environment_block(&merged)
}

struct LaunchInput {
    program: PathBuf,
    cwd: PathBuf,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    stdin: Option<String>,
    read_roots: Vec<PathBuf>,
    write_roots: Vec<PathBuf>,
    ceiling: u64,
    limits: WindowsJobLimits,
}

pub(crate) async fn run(
    config: &SandboxConfig,
    acl_lock: Arc<Mutex<()>>,
    request: &ExecRequest,
    limits: &WindowsJobLimits,
    program: &Path,
    cwd: &Path,
) -> HarnessResult<RawJob> {
    let canonical = |roots: &[String], kind: &str| -> HarnessResult<Vec<PathBuf>> {
        Ok(crate::seatbelt::canonical_roots(roots, kind)?
            .iter()
            .map(|root| plain_path(root))
            .collect())
    };
    let input = LaunchInput {
        program: plain_path(program),
        cwd: plain_path(cwd),
        args: request.args.clone(),
        env: request.profile.env.clone(),
        stdin: request.stdin.clone(),
        read_roots: canonical(&request.profile.read_roots, "read")?,
        write_roots: canonical(&request.profile.write_roots, "write")?,
        ceiling: config.spool_ceiling_bytes,
        limits: limits.clone(),
    };
    crate::fsutil::blocking(move || run_sync(input, acl_lock)).await
}

fn run_sync(input: LaunchInput, acl_lock: Arc<Mutex<()>>) -> HarnessResult<RawJob> {
    let mut container = AppContainer::create(
        &input.limits.app_container_profile,
        input.limits.network_denied,
    )?;
    let grants = AclGrants::apply(
        &container,
        &root_grants(&input.read_roots, &input.write_roots),
        acl_lock,
    )?;
    let job = Job::with_limits(&input.limits)?;
    let stdin = pipe(true)?;
    let stdout = pipe(false)?;
    let stderr = pipe(false)?;
    let spec = LaunchSpec {
        program: &input.program,
        command_line: command_line(&input.program.to_string_lossy(), &input.args),
        environment: container_environment(&input.env, &container.folder()?)?,
        cwd: &input.cwd,
    };
    let started = Instant::now();
    let mut child = spawn_suspended(
        &spec,
        Some(&mut container),
        [&stdin.child, &stdout.child, &stderr.child],
    )?;
    drop((stdin.child, stdout.child, stderr.child));
    child.assign_and_resume(job.raw())?;
    let ceiling = input.ceiling;
    let wall_ms = input.limits.max_wall_ms;
    let stdin_payload = input.stdin;
    let (finished, out, err) = std::thread::scope(|scope| {
        let out = scope.spawn(move || read_all(stdout.parent, ceiling));
        let err = scope.spawn(move || read_all(stderr.parent, ceiling));
        let writer = stdin.parent;
        scope.spawn(move || {
            let mut file = std::fs::File::from(writer);
            if let Some(payload) = stdin_payload {
                let _ = file.write_all(payload.as_bytes());
            }
        });
        let finished = child.wait(wall_ms);
        job.terminate();
        let _ = child.wait(5_000);
        let out = out.join().unwrap_or_default();
        let err = err.join().unwrap_or_default();
        (finished, out, err)
    });
    let timed_out = !finished?;
    let memory_peaked = job
        .peak_process_memory()
        .is_some_and(|peak| peak.saturating_add(1024 * 1024) >= input.limits.max_memory_bytes);
    let exit_code = child.exit_code();
    drop(job);
    drop(grants);
    drop(container);
    Ok(RawJob {
        exit_code: if timed_out { -1 } else { exit_code },
        stdout: out,
        stderr: err,
        timed_out,
        memory_peaked,
        wall_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd() -> PathBuf {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        PathBuf::from(root).join("System32").join("cmd.exe")
    }

    #[test]
    fn a_failed_job_assignment_terminates_the_suspended_child() {
        let dir = tempfile::tempdir().expect("dir");
        let program = cmd();
        let stdin = pipe(true).expect("stdin");
        let stdout = pipe(false).expect("stdout");
        let stderr = pipe(false).expect("stderr");
        let spec = LaunchSpec {
            program: &program,
            command_line: command_line(
                &program.to_string_lossy(),
                &["/c".to_string(), "echo never".to_string()],
            ),
            environment: sandbox_environment(&BTreeMap::new()).expect("env"),
            cwd: dir.path(),
        };
        let mut child = spawn_suspended(&spec, None, [&stdin.child, &stdout.child, &stderr.child])
            .expect("spawn suspended");
        drop((stdin.child, stdout.child, stderr.child));
        let not_a_job = child.process();
        let error = child
            .assign_and_resume(not_a_job)
            .expect_err("assigning to a non-job handle must fail");
        assert!(error
            .to_string()
            .contains("AssignProcessToJobObject failed"));
        assert!(child.wait(5_000).expect("wait"));
        assert_eq!(child.exit_code(), 1);
        let captured = read_all(stdout.parent, 1024);
        assert!(captured.kept.is_empty());
    }

    #[test]
    fn job_limits_are_applied_and_terminate_kills_members() {
        let dir = tempfile::tempdir().expect("dir");
        let limits = WindowsJobLimits {
            max_memory_bytes: 256 * 1024 * 1024,
            max_wall_seconds: 1,
            max_wall_ms: 1_000,
            max_processes: 4,
            kill_on_job_close: true,
            network_denied: true,
            app_container_profile: "lattice.sandbox.test-limits".to_string(),
        };
        let job = Job::with_limits(&limits).expect("job");
        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is plain old data, so the all-zero bit pattern is valid.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `job` owns a live job handle and `info` is a writable struct whose exact size is passed.
        let ok = unsafe {
            QueryInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(ok, 0);
        assert_eq!(info.ProcessMemoryLimit, 256 * 1024 * 1024);
        assert_eq!(info.BasicLimitInformation.ActiveProcessLimit, 4);
        assert_ne!(
            info.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            0
        );
        let program = cmd();
        let stdin = pipe(true).expect("stdin");
        let stdout = pipe(false).expect("stdout");
        let stderr = pipe(false).expect("stderr");
        let spec = LaunchSpec {
            program: &program,
            command_line: command_line(
                &program.to_string_lossy(),
                &["/c".to_string(), "for /l %i in (0,0,1) do rem".to_string()],
            ),
            environment: sandbox_environment(&BTreeMap::new()).expect("env"),
            cwd: dir.path(),
        };
        let mut child = spawn_suspended(&spec, None, [&stdin.child, &stdout.child, &stderr.child])
            .expect("spawn");
        drop((stdin.child, stdout.child, stderr.child));
        child.assign_and_resume(job.raw()).expect("assign");
        assert!(!child.wait(300).expect("still running"));
        job.terminate();
        assert!(child.wait(5_000).expect("terminated"));
        assert_eq!(child.exit_code(), 1);
    }

    #[test]
    fn container_environment_points_temp_and_local_app_data_at_the_container_folder() {
        let folder = PathBuf::from("C:\\Users\\u\\AppData\\Local\\Packages\\x\\AC");
        let mut env = BTreeMap::new();
        env.insert("tmp".to_string(), "C:\\custom".to_string());
        let block = container_environment(&env, &folder).expect("env");
        let text = String::from_utf16(&block).expect("utf16");
        let expected = folder.to_string_lossy().into_owned();
        assert!(text.contains(&format!("LOCALAPPDATA={expected}\0")));
        assert!(text.contains(&format!("TEMP={expected}\0")));
        assert!(text.contains("tmp=C:\\custom\0"));
        assert!(!text.contains("TMP="));
        assert!(text.contains("SystemRoot="));
    }

    #[test]
    fn a_child_starts_inside_an_app_container() {
        let dir = tempfile::tempdir().expect("dir");
        let mut container =
            AppContainer::create("lattice.sandbox.test-spawn", true).expect("container");
        let folder = container.folder().expect("folder");
        assert!(folder.is_absolute());
        let program = cmd();
        let stdin = pipe(true).expect("stdin");
        let stdout = pipe(false).expect("stdout");
        let stderr = pipe(false).expect("stderr");
        let spec = LaunchSpec {
            program: &program,
            command_line: command_line(
                &program.to_string_lossy(),
                &["/c".to_string(), "echo contained".to_string()],
            ),
            environment: container_environment(&BTreeMap::new(), &folder).expect("env"),
            cwd: &PathBuf::from(
                std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string()),
            ),
        };
        let mut child = spawn_suspended(
            &spec,
            Some(&mut container),
            [&stdin.child, &stdout.child, &stderr.child],
        )
        .expect("spawn inside the AppContainer");
        drop((stdin.child, stdout.child, stderr.child));
        drop(stdin.parent);
        let job = Job::with_limits(&WindowsJobLimits {
            max_memory_bytes: 256 * 1024 * 1024,
            max_wall_seconds: 5,
            max_wall_ms: 5_000,
            max_processes: 4,
            kill_on_job_close: true,
            network_denied: true,
            app_container_profile: "lattice.sandbox.test-spawn".to_string(),
        })
        .expect("job");
        child.assign_and_resume(job.raw()).expect("assign");
        assert!(child.wait(10_000).expect("wait"));
        assert_eq!(child.exit_code(), 0);
        let captured = read_all(stdout.parent, 1024);
        assert_eq!(String::from_utf8_lossy(&captured.kept).trim(), "contained");
        drop(dir);
    }

    #[test]
    fn app_container_profiles_withhold_network_capabilities_when_denied() {
        let denied =
            AppContainer::create("lattice.sandbox.test-denied", true).expect("denied profile");
        assert_eq!(denied.capability_count(), 0);
        assert!(!denied.sid().is_null());
        let open = AppContainer::create("lattice.sandbox.test-open", false).expect("open profile");
        assert_eq!(open.capability_count(), 2);
    }
}
