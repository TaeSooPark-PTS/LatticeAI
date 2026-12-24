//! Program around [`lattice_plugin_host::serve::serve`].

use std::process::ExitCode;

/// Gives up what this process never needs, before it touches any component.
#[cfg(unix)]
fn give_up_rights() {
    let limit = |count| libc::rlimit {
        rlim_cur: count,
        rlim_max: count,
    };
    // SAFETY: both calls read a valid `rlimit` and only lower limits of this process.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &limit(0));
        libc::setrlimit(libc::RLIMIT_NOFILE, &limit(256));
    }
    #[cfg(target_os = "linux")]
    // SAFETY: these options take plain numbers and only take rights away from this process.
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

fn main() -> ExitCode {
    #[cfg(unix)]
    give_up_rights();
    match lattice_plugin_host::serve::serve(std::io::stdin(), std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lattice-pluginhostd: {error}");
            ExitCode::FAILURE
        }
    }
}
