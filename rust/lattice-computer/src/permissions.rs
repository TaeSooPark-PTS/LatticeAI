use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TccState {
    Granted,
    NotGranted,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TccReport {
    pub accessibility: TccState,
    pub screen_recording: TccState,
}

#[cfg(target_os = "macos")]
fn probe() -> TccReport {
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

#[cfg(not(target_os = "macos"))]
fn probe() -> TccReport {
    TccReport {
        accessibility: TccState::Unsupported,
        screen_recording: TccState::Unsupported,
    }
}

pub fn tcc_report() -> TccReport {
    probe()
}

pub fn check(state: TccState, permission: &str) -> HarnessResult<()> {
    match state {
        TccState::Granted => Ok(()),
        TccState::NotGranted => Err(HarnessError::denied(
            "tcc",
            format!("{permission} permission is not granted to this process"),
        )),
        TccState::Unsupported => Err(HarnessError::unsupported(format!(
            "{permission} permission on this platform"
        ))),
    }
}

pub fn require_accessibility() -> HarnessResult<()> {
    check(tcc_report().accessibility, "Accessibility")
}

pub fn require_screen_recording() -> HarnessResult<()> {
    check(tcc_report().screen_recording, "Screen Recording")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_grant_is_a_tcc_policy_denial() {
        match check(TccState::NotGranted, "Accessibility") {
            Err(HarnessError::PolicyDenied { action, reason }) => {
                assert_eq!(action, "tcc");
                assert!(reason.contains("Accessibility"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(check(TccState::Granted, "Accessibility").is_ok());
        assert!(matches!(
            check(TccState::Unsupported, "Screen Recording"),
            Err(HarnessError::Unsupported { .. })
        ));
    }

    #[test]
    fn probing_never_prompts_and_reports_both_permissions() {
        let report = tcc_report();
        let serialized = serde_json::to_string(&report).expect("json");
        assert!(serialized.contains("accessibility"));
        assert!(serialized.contains("screen_recording"));
    }
}
