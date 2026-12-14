use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use lattice_agent::tools::pointer::{PointerActuator, PointerFuture};
use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_computer::{AtomicKillSwitch, ComputerUse, TccState};
use lattice_harness::computer::ComputerUseDriver;
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::{ComputerStep, InputEvent, KillSwitch, PostCondition};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{AutonomyMode, PolicyEngine};
use serde_json::{json, Value};

use crate::worker_gateway::settings::HarnessSettings;

pub const POINTER_RUN_ID: &str = "pointer";

pub const CAPTURES_DIR: &str = "captures";

pub struct NativePointer {
    captures_dir: PathBuf,
    policy: Arc<dyn PolicyEngine>,
    kill_switch: AtomicKillSwitch,
    platform: OnceLock<ComputerUse>,
}

impl std::fmt::Debug for NativePointer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativePointer")
            .field("captures_dir", &self.captures_dir)
            .field("kill_switch", &self.kill_switch)
            .field("platform_ready", &self.platform.get().is_some())
            .finish()
    }
}

impl NativePointer {
    pub fn new(data_dir: &Path, workspace_root: &Path) -> Self {
        let settings = HarnessSettings::new(data_dir, workspace_root);
        Self::with_policy(
            data_dir,
            Arc::new(DefaultPolicyEngine::new(settings.policy_config())),
        )
    }

    pub fn with_policy(data_dir: &Path, policy: Arc<dyn PolicyEngine>) -> Self {
        Self {
            captures_dir: data_dir.join(CAPTURES_DIR),
            policy,
            kill_switch: AtomicKillSwitch::new(),
            platform: OnceLock::new(),
        }
    }

    pub fn with_platform(self, platform: ComputerUse) -> Self {
        let _ = self.platform.set(platform);
        self
    }

    pub fn kill_switch(&self) -> &AtomicKillSwitch {
        &self.kill_switch
    }

    fn platform(&self) -> &ComputerUse {
        self.platform
            .get_or_init(|| lattice_computer::platform(&self.captures_dir))
    }
}

fn unavailable_reason(engaged: bool, accessibility: TccState) -> Option<&'static str> {
    if engaged {
        return Some("kill switch engaged");
    }
    match accessibility {
        TccState::Granted => None,
        TccState::NotGranted => Some("Accessibility permission is not granted to Lattice AI"),
        TccState::Unsupported => Some("native pointer control is not supported on this platform"),
    }
}

impl PointerActuator for NativePointer {
    fn status(&self) -> Value {
        let report = lattice_computer::tcc_report();
        let reason = unavailable_reason(self.kill_switch.engaged(), report.accessibility);
        let mut status = json!({
            "available": reason.is_none(),
            "mode": "native",
            "tcc": report,
        });
        if let Some(reason) = reason {
            status["reason"] = json!(reason);
        }
        status
    }

    fn actuate<'a>(&'a self, intent: &'a str, event: InputEvent) -> PointerFuture<'a> {
        Box::pin(async move {
            let platform = self.platform();
            let kill_switch: Arc<dyn KillSwitch> = Arc::new(self.kill_switch.clone());
            let driver = ComputerUseDriver::new(
                Arc::clone(&platform.inspector),
                Arc::clone(&platform.injector),
                Arc::clone(&self.policy),
                kill_switch,
                Arc::new(TrajectoryRecorder::new(RunId::new(POINTER_RUN_ID), None)),
                AutonomyMode::Trusted,
            )
            .with_capturer(Arc::clone(&platform.capturer));
            let report = driver
                .execute_step(ComputerStep {
                    index: 0,
                    intent: intent.to_string(),
                    event,
                    post: PostCondition::Unchecked,
                    timeout_ms: 1,
                })
                .await;
            if report.executed {
                Ok(())
            } else {
                Err(report
                    .blocked
                    .unwrap_or_else(|| format!("{intent} was not executed")))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_computer::capture::RegionCapturer;
    use lattice_computer::stub::{ScriptedDesktop, UnsupportedFrameSource};
    use lattice_harness_api::computer::{
        DisplayInfo, LogicalPoint, LogicalRect, MouseButton, UiElement, UiSnapshot,
    };

    fn snapshot(bundle_id: &str, secure_focus: bool) -> UiSnapshot {
        UiSnapshot {
            app_bundle_id: bundle_id.to_string(),
            app_name: "App".to_string(),
            window_title: "Window".to_string(),
            elements: vec![UiElement {
                id: "field".to_string(),
                role: "AXTextField".to_string(),
                label: "Field".to_string(),
                value: None,
                frame: LogicalRect {
                    x: 10.0,
                    y: 10.0,
                    width: 100.0,
                    height: 20.0,
                },
                enabled: true,
                focused: true,
                secure: secure_focus,
                actions: Vec::new(),
                children: Vec::new(),
            }],
            display: DisplayInfo {
                display_id: 1,
                scale_factor: 2.0,
                logical: LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: 400.0,
                    height: 300.0,
                },
                pixel_width: 800,
                pixel_height: 600,
            },
            captured_ms: 0,
            truncated: false,
        }
    }

    fn pointer(dir: &Path, desktop: Arc<ScriptedDesktop>) -> NativePointer {
        let capturer = RegionCapturer::new(Arc::new(UnsupportedFrameSource), dir);
        NativePointer::new(dir, &dir.join("work")).with_platform(ComputerUse {
            inspector: desktop.clone(),
            capturer: Arc::new(capturer),
            injector: desktop,
            kill_switch: AtomicKillSwitch::new(),
        })
    }

    fn click() -> InputEvent {
        InputEvent::Click {
            at: LogicalPoint { x: 20.0, y: 20.0 },
            button: MouseButton::Left,
            count: 1,
        }
    }

    #[tokio::test]
    async fn a_permitted_click_reaches_the_injector() {
        let dir = tempfile::tempdir().expect("tempdir");
        let desktop = Arc::new(ScriptedDesktop::new(snapshot("com.apple.Safari", false)));
        let pointer = pointer(dir.path(), desktop.clone());
        pointer
            .actuate("computer_click", click())
            .await
            .expect("clicked");
        assert_eq!(desktop.injected(), vec![click()]);
    }

    #[tokio::test]
    async fn secure_fields_credential_apps_and_the_kill_switch_refuse() {
        let dir = tempfile::tempdir().expect("tempdir");
        let secure = Arc::new(ScriptedDesktop::new(snapshot("com.apple.Safari", true)));
        let refused = pointer(dir.path(), secure.clone())
            .actuate(
                "computer_type",
                InputEvent::Type {
                    text: "hunter2".into(),
                },
            )
            .await
            .expect_err("secure field");
        assert!(refused.starts_with("denied"), "{refused}");
        assert!(secure.injected().is_empty());

        let keychain = Arc::new(ScriptedDesktop::new(snapshot(
            "com.apple.keychainaccess",
            false,
        )));
        assert!(pointer(dir.path(), keychain.clone())
            .actuate("computer_click", click())
            .await
            .is_err());
        assert!(keychain.injected().is_empty());

        let desktop = Arc::new(ScriptedDesktop::new(snapshot("com.apple.Safari", false)));
        let halted = pointer(dir.path(), desktop.clone());
        halted.kill_switch().engage("test");
        assert_eq!(
            halted.actuate("computer_click", click()).await,
            Err("kill switch engaged".to_string())
        );
        assert!(desktop.injected().is_empty());
        assert_eq!(halted.status()["available"], false);
        assert_eq!(halted.status()["reason"], "kill switch engaged");
    }

    #[test]
    fn the_status_names_why_pointer_control_is_unavailable() {
        assert_eq!(unavailable_reason(false, TccState::Granted), None);
        assert!(unavailable_reason(false, TccState::NotGranted)
            .expect("reason")
            .contains("Accessibility"));
        assert!(unavailable_reason(false, TccState::Unsupported).is_some());
        let dir = tempfile::tempdir().expect("tempdir");
        let pointer = NativePointer::new(dir.path(), dir.path());
        assert_eq!(pointer.status()["mode"], "native");
        assert!(format!("{pointer:?}").contains("platform_ready: false"));
    }
}
