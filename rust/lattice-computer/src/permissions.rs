use lattice_control_core::permissions::TccReport;

/// Reports the grants of the calling process. It never prompts.
#[cfg(target_os = "macos")]
pub fn tcc_report() -> TccReport {
    lattice_desktop_macos::permissions::tcc_report()
}

#[cfg(not(target_os = "macos"))]
pub fn tcc_report() -> TccReport {
    use lattice_control_core::permissions::TccState;
    TccReport {
        accessibility: TccState::Unsupported,
        screen_recording: TccState::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probing_never_prompts_and_reports_both_permissions() {
        let report = tcc_report();
        let serialized = serde_json::to_string(&report).expect("json");
        assert!(serialized.contains("accessibility"));
        assert!(serialized.contains("screen_recording"));
    }
}
