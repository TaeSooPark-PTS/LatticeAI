use lattice_control_core::permissions::{check, TccReport, TccState};
use lattice_harness_api::HarnessResult;

pub fn tcc_report() -> TccReport {
    let state = |granted: bool| {
        if granted {
            TccState::Granted
        } else {
            TccState::NotGranted
        }
    };
    // SAFETY: `AXIsProcessTrusted` takes no arguments and only queries the TCC grant for this process.
    let accessibility = unsafe { crate::ffi::AXIsProcessTrusted() } != 0;
    // SAFETY: `CGPreflightScreenCaptureAccess` takes no arguments and never prompts; it only reports the current grant.
    let screen_recording = unsafe { crate::ffi::CGPreflightScreenCaptureAccess() };
    TccReport {
        accessibility: state(accessibility),
        screen_recording: state(screen_recording),
    }
}

pub fn require_accessibility() -> HarnessResult<()> {
    check(tcc_report().accessibility, "Accessibility")
}

pub fn require_screen_recording() -> HarnessResult<()> {
    check(tcc_report().screen_recording, "Screen Recording")
}
