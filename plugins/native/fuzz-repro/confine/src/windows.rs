//! The Windows sandbox: the AppContainer that the application puts around the pack, which every
//! child inherits, and a job object that holds the limits of one run.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{GetTokenInformation, TokenIsAppContainer, TOKEN_QUERY};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, OpenThread, ResumeThread, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
};

use crate::usage::Usage;
use crate::{ConfineError, ConfineResult, Ending, Limits, Shield, Spec, Stop};

pub(crate) struct Last {
    pub ending: Ending,
    pub stop: Option<Stop>,
    pub cpu_ms: u64,
    pub memory_kib: u64,
}

pub(crate) fn program_folders() -> Vec<PathBuf> {
    [
        r"C:\Program Files\LLVM\bin",
        r"C:\msys64\ucrt64\bin",
        r"C:\msys64\mingw64\bin",
        r"C:\Program Files\Python314",
        r"C:\Program Files\Python313",
        r"C:\Program Files\Python312",
        r"C:\Program Files\nodejs",
        r"C:\Program Files\Go\bin",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn in_app_container() -> io::Result<bool> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing and `token` is a place for the new handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut answer = 0_u32;
    let mut written = 0_u32;
    // SAFETY: `answer` has the four bytes that the call is told about.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            std::ptr::from_mut(&mut answer).cast(),
            4,
            &mut written,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(answer != 0)
}

pub(crate) fn shield() -> ConfineResult<Shield> {
    match in_app_container() {
        Ok(true) => Ok(Shield {
            kind: "appcontainer+job",
            inherited: true,
            signals: false,
        }),
        Ok(false) => Err(ConfineError::Unavailable(
            "on Windows the application has to start this pack inside an AppContainer".into(),
        )),
        Err(error) => Err(ConfineError::Unavailable(error.to_string())),
    }
}

pub(crate) fn seal_self() -> ConfineResult<bool> {
    Ok(false)
}

/// One confined program and everything it starts.
pub(crate) struct Process {
    id: u32,
    job: OwnedHandle,
    child: Mutex<OwnedHandle>,
}

fn job(limits: &Limits) -> io::Result<OwnedHandle> {
    // SAFETY: no name and no security attributes; the new handle has no other owner.
    let job = unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(job)
    };
    // SAFETY: the structure holds numbers only, for which zero is valid.
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_JOB_TIME
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    info.BasicLimitInformation.ActiveProcessLimit = limits.processes;
    info.BasicLimitInformation.PerJobUserTimeLimit =
        i64::try_from(limits.cpu_ms.saturating_mul(10_000)).unwrap_or(i64::MAX);
    info.JobMemoryLimit =
        usize::try_from(limits.memory_mib.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
    // SAFETY: `info` lives through the call and its size is passed with it.
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Lets a program run that was started suspended.
fn resume(process: u32) -> io::Result<()> {
    // SAFETY: the snapshot handle is checked, used and closed here alone.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == process {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    resumed |= ResumeThread(thread) != u32::MAX;
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("the program did not start"))
        }
    }
}

impl Process {
    pub fn start(spec: &Spec) -> ConfineResult<(Self, Child)> {
        shield()?;
        let job = job(&spec.limits).map_err(ConfineError::Io)?;
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .env_clear()
            .envs(spec.env.iter().map(|(key, value)| (key, value)))
            .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()
            .map_err(ConfineError::Start)?;
        // SAFETY: both handles are open.
        let joined =
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
        if joined == 0 {
            let error = io::Error::last_os_error();
            drop(child.kill());
            drop(child.wait());
            return Err(ConfineError::Unavailable(format!("no job object: {error}")));
        }
        let id = child.id();
        let own = std::os::windows::io::AsHandle::as_handle(&child)
            .try_clone_to_owned()
            .map_err(ConfineError::Io)?;
        resume(id).map_err(|error| {
            drop(child.kill());
            ConfineError::Start(error)
        })?;
        let process = Self {
            id,
            job,
            child: Mutex::new(own),
        };
        Ok((process, child))
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    fn accounting(&self) -> JOBOBJECT_BASIC_ACCOUNTING_INFORMATION {
        // SAFETY: the structure holds numbers only, for which zero is valid, and its size is passed.
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut info).cast(),
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            );
            info
        }
    }

    fn peak_kib(&self) -> u64 {
        // SAFETY: the structure holds numbers only, for which zero is valid, and its size is passed.
        let info = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_mut(&mut info).cast(),
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            );
            info
        };
        info.PeakJobMemoryUsed as u64 / 1024
    }

    /// The job itself enforces memory and the number of programs, so only time is watched here.
    pub fn usage(&self) -> Usage {
        let info = self.accounting();
        let time = info.TotalUserTime.saturating_add(info.TotalKernelTime);
        Usage {
            cpu_ms: u64::try_from(time / 10_000).unwrap_or(0),
            memory_kib: 0,
            processes: info.ActiveProcesses,
        }
    }

    pub fn members(&self) -> Vec<u32> {
        const MOST: usize = 1024;
        let mut buffer = vec![0_usize; MOST + 2];
        // SAFETY: the buffer is aligned for the list and its size in bytes is passed with it.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<usize>()) as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        // SAFETY: the call filled the head of the list, which fits in the buffer.
        let count = unsafe {
            (*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()).NumberOfProcessIdsInList
        } as usize;
        let head = 8 / std::mem::size_of::<usize>();
        buffer
            .iter()
            .skip(head)
            .take(count)
            .filter_map(|id| u32::try_from(*id).ok())
            .collect()
    }

    pub fn kill(&self) {
        // SAFETY: the job handle is open for as long as this value lives.
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), KILLED);
        }
    }

    pub fn has_ended(&self) -> bool {
        self.wait_for(Duration::ZERO)
    }

    pub fn wait_for(&self, time: Duration) -> bool {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        let wait = u32::try_from(time.as_millis()).unwrap_or(u32::MAX - 1);
        let child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_raw_handle();
        // SAFETY: the process handle stays open while this value lives.
        unsafe { WaitForSingleObject(child, wait) == WAIT_OBJECT_0 }
    }

    pub fn wait_and_clear(&self) -> io::Result<Last> {
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;
        while !self.wait_for(Duration::from_secs(1)) {}
        let child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_raw_handle();
        let mut code = 0_u32;
        // SAFETY: the handle is open and `code` is a place for the answer.
        if unsafe { GetExitCodeProcess(child, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.kill();
        let start = Instant::now();
        while !self.members().is_empty() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let used = self.usage();
        Ok(Last {
            ending: ending(code),
            stop: (code == OVER_JOB_TIME).then_some(Stop::Cpu),
            cpu_ms: used.cpu_ms,
            memory_kib: self.peak_kib(),
        })
    }
}

/// Exit code of programs that were stopped from here.
const KILLED: u32 = 0xe000_dead;
/// Exit code that Windows gives when a job runs out of processor time.
const OVER_JOB_TIME: u32 = 1816;

/// Windows reports a crash as an exit code with the two highest bits set.
fn ending(code: u32) -> Ending {
    let signed = i32::from_ne_bytes(code.to_ne_bytes());
    if code >= 0xc000_0000 {
        Ending::Signal(signed)
    } else {
        Ending::Exit(signed)
    }
}
