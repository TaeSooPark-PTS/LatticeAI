use lattice_control_core::permissions::TccReport;
use lattice_harness_api::actionable::ActionableError;

/// Reports the grants of the calling process. It never prompts.
#[cfg(target_os = "macos")]
pub fn tcc_report() -> TccReport {
    lattice_desktop_macos::permissions::tcc_report()
}

/// Reports the grants of the calling process. It never prompts.
#[cfg(windows)]
pub fn tcc_report() -> TccReport {
    lattice_desktop_windows::permissions::report()
}

/// Reports what the session allows before the person shared anything. It never
/// prompts, and answers with nothing until the desktop was looked at once.
#[cfg(target_os = "linux")]
pub fn tcc_report() -> TccReport {
    linux::report().map_or(ABSENT, |report| report.permissions())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn tcc_report() -> TccReport {
    ABSENT
}

#[cfg(not(any(target_os = "macos", windows)))]
const ABSENT: TccReport = TccReport {
    accessibility: lattice_control_core::TccState::Unsupported,
    screen_recording: lattice_control_core::TccState::Unsupported,
};

/// What the person can do so that more of the desktop can be used, the most
/// needed first.
pub fn desktop_advice() -> Vec<ActionableError> {
    #[cfg(target_os = "linux")]
    let advice = linux::report().map_or_else(Vec::new, |report| report.advice.clone());
    #[cfg(not(target_os = "linux"))]
    let advice = Vec::new();
    advice
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use lattice_desktop_linux::probe::LinuxDesktopProbe;
    use lattice_desktop_linux::report::Report;

    /// How long a caller waits for the first look at the desktop, which goes on without it.
    const GLANCE: Duration = Duration::from_millis(300);

    pub fn report() -> Option<&'static Report> {
        static STARTED: OnceLock<()> = OnceLock::new();
        static FOUND: OnceLock<Report> = OnceLock::new();
        STARTED.get_or_init(|| {
            let looking = std::thread::Builder::new()
                .name("desktop-report".into())
                .spawn(|| FOUND.get_or_init(|| LinuxDesktopProbe::from_env().run()));
            drop(looking);
            let until = Instant::now() + GLANCE;
            while FOUND.get().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        FOUND.get()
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
