//! The `lattice-control` program.

use std::path::PathBuf;
use std::sync::Arc;

use lattice_control_core::protocol::{Greeting, NetworkIsolation, CONTROL_PROTOCOL};
use lattice_control_core::{AtomicKillSwitch, BootMs};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_sys::clock;

use super::guard::GuardProcess;
use super::session::{BootClock, ControlSession, Desktop};
use super::{guardrails, isolation, platform, serve};

/// The file name of the input guard, installed beside this program.
pub const GUARD_PROGRAM: &str = if cfg!(windows) {
    "lattice-inputguard.exe"
} else {
    "lattice-inputguard"
};

/// The clock every lease is measured with. It runs on while the machine sleeps.
pub fn boot_clock() -> HarnessResult<BootClock> {
    let boot = clock::boot_id()
        .filter(|_| clock::boot_ms().is_some())
        .ok_or_else(|| HarnessError::unsupported("the boot clock of this platform"))?;
    Ok(Arc::new(move || {
        BootMs::new(boot, clock::boot_ms().unwrap_or(u64::MAX))
    }))
}

fn beside(name: &str) -> HarnessResult<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|own| own.parent().map(|dir| dir.join(name)))
        .ok_or_else(|| HarnessError::unsupported("a control helper without a location"))
}

async fn control(isolation: NetworkIsolation) -> HarnessResult<()> {
    let switch = AtomicKillSwitch::new();
    let platform::Parts {
        inspector,
        capturer,
        port,
    } = platform::parts()?;
    let session = ControlSession::new(
        Desktop {
            inspector,
            capturer,
            port,
            guard: Arc::new(GuardProcess::new(beside(GUARD_PROGRAM)?)?),
            guardrails: guardrails::installed(
                &beside(guardrails::FOLDER)?,
                guardrails::Publisher::of_this_release(),
            ),
            tcc: crate::tcc_report,
        },
        switch.clone(),
        boot_clock()?,
    );
    let hotkey = crate::register_kill_hotkey(&switch);
    if let Err(error) = &hotkey {
        eprintln!("lattice-control: no stop key: {error}");
    }
    let greeting = Greeting {
        protocol: CONTROL_PROTOCOL,
        pid: std::process::id(),
        isolation: Some(isolation),
        tcc: crate::tcc_report(),
    };
    let served = serve::serve(session, greeting, tokio::io::stdin(), tokio::io::stdout()).await;
    drop(hotkey);
    served
}

/// Cuts the process off from the network and serves its parent until that
/// closes the pipe. Nothing is served when the cut cannot be proven.
pub fn run() -> HarnessResult<()> {
    let isolation = isolation::isolate()?;
    let serving = move || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| HarnessError::internal(format!("start the control loop: {error}")))
            .and_then(|runtime| {
                let served = runtime.block_on(control(isolation));
                runtime.shutdown_background();
                served
            })
    };
    platform::with_main_thread(serving)
}
