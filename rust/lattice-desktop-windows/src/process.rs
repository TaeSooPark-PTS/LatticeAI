//! Who a process is: its program, its rights and its publisher.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lattice_control_core::sink::HostClass;
use lattice_control_core::target::ProcessIdentity;
use lattice_harness_api::{HarnessError, HarnessResult};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{FILETIME, WAIT_OBJECT_0};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

use crate::publisher::{self, Publisher};
use crate::trust::{self, Running};
use crate::win::{failed, sized_text, text, Owned};

const END_WAIT: Duration = Duration::from_secs(2);

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> HarnessResult<Owned> {
    // SAFETY: The call takes plain values and hands over an owned handle.
    unsafe { OpenProcess(access, false, pid) }
        .map(Owned)
        .map_err(failed("open process"))
}

fn image_path(process: &Owned) -> HarnessResult<String> {
    sized_text(|buffer, length| {
        // SAFETY: `buffer` holds `length` writable units.
        unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, buffer, length) }
            .map_err(failed("read program path"))
    })
}

/// Name of the program file in lower case.
pub(crate) fn program_name(pid: u32) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let path = image_path(&process).ok()?;
    path.rsplit('\\').next().map(str::to_lowercase)
}

/// How the application of a process is named: the identity of a packaged
/// application, or else the name of the program file.
pub fn app_id(pid: u32) -> String {
    packaged_id(pid)
        .or_else(|| program_name(pid))
        .unwrap_or_else(|| format!("pid:{pid}"))
}

fn packaged_id(pid: u32) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    sized_text(|buffer, length| {
        // SAFETY: `buffer` holds `length` writable units.
        let status = unsafe { GetApplicationUserModelId(process.0, length, Some(buffer)) };
        status.ok().map_err(failed("read application id"))
    })
    .ok()
    .filter(|id| !id.is_empty())
}

/// When a process started, in units of 100 nanoseconds since 1601.
fn creation_time(process: &Owned) -> HarnessResult<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: All four pointers lead to writable times.
    unsafe { GetProcessTimes(process.0, created, ended, kernel, user) }
        .map_err(failed("read process times"))?;
    Ok(u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime))
}

/// When the process `pid` started, or `None` if there is none.
pub fn started(pid: u32) -> Option<u64> {
    creation_time(&open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?).ok()
}

/// The integrity level of a process, or `None` if Windows does not tell.
pub fn integrity(pid: u32) -> Option<u32> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut token = Owned(Default::default());
    // SAFETY: `token` receives an owned handle, which `Owned` closes.
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token.0) }.ok()?;
    let mut buffer = [0u64; 16];
    let mut length = 0;
    // SAFETY: The buffer is writable for the length given and aligned for a label.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    }
    .ok()?;
    // SAFETY: The call above filled the buffer with a label whose SID lies in the same buffer.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let count = *GetSidSubAuthorityCount(label.Label.Sid);
        let last = u32::from(count).checked_sub(1)?;
        Some(*GetSidSubAuthority(label.Label.Sid, last))
    }
}

/// Refuses a window of a process that this one must not drive.
pub(crate) fn check_rights(pid: u32) -> HarnessResult<()> {
    trust::may_drive(integrity(std::process::id()), integrity(pid))
        .map_err(|barrier| HarnessError::denied("input", barrier.reason()))
}

/// Ends the process if it is still the one that started at `start`.
pub(crate) fn end(pid: u32, start: u64) -> bool {
    let access = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let Ok(process) = open(pid, access) else {
        return started(pid) != Some(start);
    };
    if creation_time(&process).ok() != Some(start) {
        return true;
    }
    // SAFETY: The handle is open with the right to end and to wait for the process.
    unsafe {
        let _ = TerminateProcess(process.0, 1);
        WaitForSingleObject(process.0, END_WAIT.as_millis() as u32) == WAIT_OBJECT_0
    }
}

/// Every running process.
pub(crate) fn running() -> HarnessResult<Vec<Running>> {
    // SAFETY: The call takes plain values and hands over an owned handle.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map(Owned)
        .map_err(failed("list processes"))?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: The snapshot is open, and `entry` states its own size.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while more.is_ok() {
        found.push(Running {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            program: text(&entry.szExeFile),
        });
        // SAFETY: As above.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    Ok(found)
}

/// Whether the application behind a process hosts a terminal.
pub(crate) fn host_class(process: &ProcessIdentity) -> HostClass {
    if started(process.pid) != Some(process.started) {
        return HostClass::Unknown;
    }
    running().map_or(HostClass::Unknown, |all| trust::host_of(process.pid, &all))
}

/// Remembers the publisher of each process, which is slow to find out.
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
        let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let started = creation_time(&process)?;
        let known = self.known().get(&(pid, started)).cloned();
        let signature = match known {
            Some(signature) => signature,
            None => {
                let signature = signature_of(&image_path(&process)?)?;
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

/// Names the publisher of a program, or the exact file when it has none.
fn signature_of(path: &str) -> HarnessResult<String> {
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)
        .map_err(|error| HarnessError::denied("input", format!("open the program: {error}")))?;
    match publisher::of(&file, path) {
        Publisher::Known(certificate) => Ok(format!("signed:{}", hex(&certificate))),
        Publisher::Broken => Err(HarnessError::denied(
            "input",
            "the program was changed after its publisher signed it",
        )),
        Publisher::None => Ok(format!("unsigned:{}", hex(&digest(&mut file)?))),
    }
}

fn digest(file: &mut File) -> HarnessResult<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| HarnessError::internal(format!("read the program: {error}")))?;
        if read == 0 {
            return Ok(hasher.finalize().into());
        }
        hasher.update(&buffer[..read]);
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
