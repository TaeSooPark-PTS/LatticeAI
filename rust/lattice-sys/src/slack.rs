//! A sleep that lets the operating system move the wake-up later.

use std::time::Duration;

/// Sleeps for `duration` and accepts to wake up to `slack` later.
///
/// The kernel uses the slack to wake the processor once for several timers. Call it from a thread
/// of its own, because the slack stays with the thread on Linux.
pub fn sleep_with_slack(duration: Duration, slack: Duration) {
    let started = std::time::Instant::now();
    let is_done = timer_sleep(duration, slack);
    // WHY: a timer of Windows counts in steps of the system clock and can end a little early.
    let left = duration.saturating_sub(started.elapsed());
    if !is_done || !left.is_zero() {
        std::thread::sleep(left);
    }
}

#[cfg(target_os = "linux")]
fn timer_sleep(duration: Duration, slack: Duration) -> bool {
    let nanos = libc::c_ulong::try_from(slack.as_nanos()).unwrap_or(libc::c_ulong::MAX);
    // SAFETY: PR_SET_TIMERSLACK takes one unsigned long by value and changes only the calling thread.
    unsafe { libc::prctl(libc::PR_SET_TIMERSLACK, nanos) };
    std::thread::sleep(duration);
    true
}

#[cfg(target_os = "macos")]
fn timer_sleep(duration: Duration, slack: Duration) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: `kqueue` takes no arguments and returns a new descriptor or -1.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return false;
    }
    // SAFETY: `raw` is a descriptor just created for this call and owned by nobody else.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    let change = libc::kevent64_s {
        ident: 1,
        filter: libc::EVFILT_TIMER,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_NSECONDS | libc::NOTE_LEEWAY,
        data: i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX),
        udata: 0,
        ext: [0, u64::try_from(slack.as_nanos()).unwrap_or(u64::MAX)],
    };
    let mut fired = change;
    // SAFETY: both pointers name one live `kevent64_s` each, the counts say so, and a null timeout waits for the timer.
    let count = unsafe {
        libc::kevent64(
            queue.as_raw_fd(),
            &change,
            1,
            &mut fired,
            1,
            0,
            std::ptr::null(),
        )
    };
    count == 1 && fired.flags & libc::EV_ERROR == 0
}

#[cfg(windows)]
fn timer_sleep(duration: Duration, slack: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateWaitableTimerExW, SetWaitableTimerEx, WaitForSingleObject, INFINITE, TIMER_ALL_ACCESS,
    };

    // SAFETY: null attributes and name ask for an unnamed timer with default security.
    let timer =
        unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 0, TIMER_ALL_ACCESS) };
    if timer.is_null() {
        return false;
    }
    let ticks = i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX);
    let due = -ticks;
    let tolerable = u32::try_from(slack.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: `timer` is the live handle from above, `due` outlives the call and no completion routine is given.
    let armed = unsafe {
        SetWaitableTimerEx(
            timer,
            &due,
            0,
            None,
            std::ptr::null(),
            std::ptr::null(),
            tolerable,
        )
    } != 0;
    // SAFETY: `timer` is a live handle that this thread owns.
    let woke = armed && unsafe { WaitForSingleObject(timer, INFINITE) } == WAIT_OBJECT_0;
    // SAFETY: `timer` is closed exactly once, after its last use.
    unsafe { CloseHandle(timer) };
    woke
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn timer_sleep(_duration: Duration, _slack: Duration) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slack_sleep_is_never_short() {
        let started = std::time::Instant::now();
        sleep_with_slack(Duration::from_millis(20), Duration::from_millis(5));
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
