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
}
