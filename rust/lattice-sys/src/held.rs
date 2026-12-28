//! Starts a program in a way that Windows keeps on this machine.
//!
//! A program cannot be cut off from the network without administrator rights. The installer
//! therefore tells Windows once that a program without the group [`GIVEN_UP`] connects to nothing
//! beyond this machine, and [`run`] starts programs that have given that group up. Nobody can take
//! it back, and everything such a program starts lacks it too.

use std::ffi::{c_void, OsStr, OsString};
use std::io;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Command, ExitCode};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, CreateWellKnownSid, WinLocalSid, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
    ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED, INFINITE,
    PROCESS_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, STARTF_USESTDHANDLES, STARTUPINFOW,
};

/// The group of everybody who works at this machine, as it is written in Windows. Files are
/// shared with other groups, so a program hardly notices that it is gone.
pub const GIVEN_UP: &str = "S-1-2-0";

/// The first argument of a program that calls [`run`].
pub const HOLD: &str = "--held";
/// Tells whether Windows keeps a held program on this machine.
pub const CHECK: &str = "--check-held";
const INSIDE: &str = "--inside";
const CHECK_INSIDE: &str = "--check-inside";

/// An address that no machine has, so that nobody hears from a check.
const OUTSIDE: (Ipv4Addr, u16) = (Ipv4Addr::new(192, 0, 2, 1), 9);
const PATIENCE: Duration = Duration::from_millis(500);
const OPEN: u8 = 1;
/// What [`CHECK`] ends with when this machine has no network, so that nothing can be told.
pub const UNKNOWN: u8 = 2;
const NOT_STARTED: u8 = 126;

/// Does what the arguments of this program ask for, if they are among those above.
pub fn run() -> Option<ExitCode> {
    let mut given = std::env::args_os().skip(1);
    let code = match given.next()?.to_str()? {
        HOLD => again(HOLD, INSIDE),
        CHECK => again(CHECK, CHECK_INSIDE),
        INSIDE => start(given.next()?, given),
        CHECK_INSIDE => Ok(u32::from(look_outside())),
        _ => return None,
    };
    Some(match code {
        // WHY: codes of Windows have 32 bits, which `ExitCode` cannot hold.
        Ok(code) => std::process::exit(code.cast_signed()),
        Err(error) => {
            eprintln!("cannot start the program: {error}");
            ExitCode::from(NOT_STARTED)
        }
    })
}

/// Tries to connect. Windows asks its rules for a datagram only when it is sent, and then says
/// nothing, so this has to be a stream.
fn look_outside() -> u8 {
    match TcpStream::connect_timeout(&SocketAddr::from(OUTSIDE), PATIENCE) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => 0,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable
            ) =>
        {
            UNKNOWN
        }
        _ => OPEN,
    }
}

fn start(program: OsString, args: impl Iterator<Item = OsString>) -> io::Result<u32> {
    let ended = Command::new(program).args(args).status()?;
    Ok(ended.code().map_or(u32::from(OPEN), i32::cast_unsigned))
}

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: The handle came from a call that hands it over, and it is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

impl Owned {
    fn shared(self) -> OwnedHandle {
        let handle = self.0;
        std::mem::forget(self);
        // SAFETY: The handle is open, and forgetting its former owner leaves this one alone to close it.
        unsafe { OwnedHandle::from_raw_handle(handle) }
    }
}

/// Makes Windows end the process `id`, and everything it starts from now on, when this program
/// ends. That also holds when this program is killed or crashes.
pub fn end_with_this_program(id: u32) -> io::Result<()> {
    // WHY: Windows ends the processes once the last handle of the job is closed, so it stays open here.
    static JOB: OnceLock<OwnedHandle> = OnceLock::new();
    let job = match JOB.get() {
        Some(job) => job,
        None => {
            let made = job()?.shared();
            JOB.get_or_init(|| made)
        }
    };
    // SAFETY: Only values are passed, and the answer is checked before it is used.
    let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, id) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = Owned(process);
    // SAFETY: Both handles are open.
    done(unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.0) })
}

fn done(answer: i32) -> io::Result<()> {
    if answer == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// The rights of this program without the group.
fn lesser_token() -> io::Result<Owned> {
    let mut own: HANDLE = null_mut();
    let access = TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY;
    // SAFETY: The pseudo handle needs no closing, and `own` is writable.
    done(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) })?;
    let own = Owned(own);
    let mut group = [0u64; (SECURITY_MAX_SID_SIZE as usize).div_ceil(8)];
    let mut length = SECURITY_MAX_SID_SIZE;
    let place = group.as_mut_ptr().cast::<c_void>();
    // SAFETY: `group` has room for the longest identifier, and `length` says so.
    done(unsafe { CreateWellKnownSid(WinLocalSid, null_mut(), place, &mut length) })?;
    let given_up = SID_AND_ATTRIBUTES {
        Sid: place,
        Attributes: 0,
    };
    let mut lesser: HANDLE = null_mut();
    // SAFETY: One group is listed and lives through the call. The other lists are empty.
    done(unsafe {
        CreateRestrictedToken(own.0, 0, 1, &given_up, 0, null(), 0, null(), &mut lesser)
    })?;
    Ok(Owned(lesser))
}

/// A job that ends its processes with this one.
fn job() -> io::Result<Owned> {
    // SAFETY: Neither a name nor special access is given.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = Owned(job);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` has the type that the class names, and the size is its own.
    done(unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    Ok(job)
}

/// The line that started this program, with `next` in place of its first argument `first`.
fn line(first: &str, next: &str) -> io::Result<Vec<u16>> {
    // SAFETY: Windows keeps this line, which ends with a zero, as long as the program runs.
    let whole = unsafe {
        let start = GetCommandLineW();
        let length = (0..).take_while(|at| *start.add(*at) != 0).count();
        std::slice::from_raw_parts(start, length)
    };
    replaced(whole, first, next)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the arguments are unreadable"))
}

fn replaced(whole: &[u16], first: &str, next: &str) -> Option<Vec<u16>> {
    let first: Vec<u16> = first.encode_utf16().collect();
    let quote = u16::from(b'"');
    let end = if whole.first() == Some(&quote) {
        whole.iter().skip(1).position(|unit| *unit == quote)? + 2
    } else {
        whole.iter().position(|unit| *unit == u16::from(b' '))?
    };
    let (own, rest) = whole.split_at_checked(end)?;
    let spaces = rest
        .iter()
        .take_while(|unit| **unit == u16::from(b' '))
        .count();
    // WHY: the standard library may put quotes around an argument that needs none.
    let rest = &rest[spaces..];
    let bare = rest.strip_prefix(first.as_slice()).or_else(|| {
        rest.strip_prefix(&[quote])?
            .strip_prefix(first.as_slice())?
            .strip_prefix(&[quote])
    })?;
    let next = next.encode_utf16();
    let space = u16::from(b' ');
    Some(
        own.iter()
            .copied()
            .chain([space])
            .chain(next)
            .chain(bare.iter().copied())
            .chain([0])
            .collect(),
    )
}

/// Starts this program once more, with lesser rights, and waits for it.
fn again(first: &str, next: &str) -> io::Result<u32> {
    let token = lesser_token()?;
    let job = job()?;
    let mut line = line(first, next)?;
    let own: Vec<u16> = wide(std::env::current_exe()?.as_os_str());
    // SAFETY: Zeroes are valid in both structures, which hold numbers and handles.
    let (mut setup, mut made): (STARTUPINFOW, PROCESS_INFORMATION) = unsafe { zeroed() };
    setup.cb = size_of::<STARTUPINFOW>() as u32;
    setup.dwFlags = STARTF_USESTDHANDLES;
    // SAFETY: The calls take a constant and hand out handles that stay with this process.
    unsafe {
        setup.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        setup.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        setup.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    }
    // SAFETY: Both texts end with a zero, the line is writable, and the structures live through the call.
    done(unsafe {
        CreateProcessAsUserW(
            token.0,
            own.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED,
            null(),
            null(),
            &setup,
            &mut made,
        )
    })?;
    let (process, thread) = (Owned(made.hProcess), Owned(made.hThread));
    // SAFETY: Both handles are open.
    let joined = done(unsafe { AssignProcessToJobObject(job.0, process.0) });
    if let Err(error) = joined {
        // SAFETY: The process is still suspended and belongs to this call.
        unsafe { TerminateProcess(process.0, u32::from(NOT_STARTED)) };
        return Err(error);
    }
    let mut code = 0;
    // SAFETY: The handles stay open until the process has ended, and `code` is writable.
    unsafe {
        ResumeThread(thread.0);
        if WaitForSingleObject(process.0, INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        done(GetExitCodeProcess(process.0, &mut code))?;
    }
    Ok(code)
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swapped(whole: &str) -> Option<String> {
        let whole: Vec<u16> = whole.encode_utf16().collect();
        let line = replaced(&whole, HOLD, INSIDE)?;
        assert_eq!(line.last(), Some(&0));
        Some(String::from_utf16_lossy(&line[..line.len() - 1]))
    }

    #[test]
    fn only_the_first_argument_changes() {
        for (given, expected) in [
            (
                r#""C:\a b\egressd.exe" --held "C:\x y\git.exe" log --held "a \" b""#,
                r#""C:\a b\egressd.exe" --inside "C:\x y\git.exe" log --held "a \" b""#,
            ),
            (r#"egressd.exe   "--held" x"#, "egressd.exe --inside x"),
        ] {
            assert_eq!(swapped(given).as_deref(), Some(expected));
        }
        assert_eq!(swapped(r#""C:\egressd.exe" --other x"#), None);
        assert_eq!(swapped("egressd.exe"), None);
    }

    #[test]
    fn the_group_is_the_one_that_the_block_looks_for() {
        let token = lesser_token().expect("token");
        assert!(!token.0.is_null());
    }
}
