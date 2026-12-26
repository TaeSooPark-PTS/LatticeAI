use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use lattice_agent::tools::pointer::{OnBehalf, PointerActuator, PointerFuture, PointerRequest};
use lattice_agent::tools::CallScope;
use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_auth::TrustLabel;
use lattice_computer::control::{ControlClient, HelperProgram};
use lattice_control_core::action::DataSource;
use lattice_control_core::layout::LayoutEpoch;
use lattice_control_core::protocol::{CaptureQuery, ControlPort, ObserveQuery};
use lattice_control_core::{AtomicKillSwitch, TccState};
use lattice_harness::computer::{ActingFor, ComputerUseDriver};
use lattice_harness::macro_run::MacroRunner;
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::{ComputerStep, InputEvent, KillSwitch, PostCondition};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{AutonomyMode, PolicyEngine};
use serde_json::{json, Value};

use crate::worker_gateway::documents::{DocumentGuard, Documents};
use crate::worker_gateway::recording::Recorder;
use crate::worker_gateway::settings::HarnessSettings;

pub const POINTER_RUN_ID: &str = "pointer";

/// The program that is the only one to touch the desktop.
pub const CONTROL_PROGRAM: &str = "lattice-control";

/// The control helper that is installed with the running program.
pub fn control_client(kill_switch: AtomicKillSwitch) -> Arc<ControlClient> {
    // WHY: without the helper, the client says that this name is missing when it is first used.
    let path = lattice_base::helpers::find(CONTROL_PROGRAM)
        .unwrap_or_else(|| PathBuf::from(CONTROL_PROGRAM));
    ControlClient::new(HelperProgram { path }, kill_switch)
}

fn source_of(origin: TrustLabel) -> DataSource {
    match origin {
        TrustLabel::UserDirect => DataSource::UserDirect,
        TrustLabel::ScreenPixels => DataSource::ScreenRegion { window: 0 },
        TrustLabel::VerifiedLocal
        | TrustLabel::LocalDocument
        | TrustLabel::WebContent
        | TrustLabel::UntrustedPlugin => DataSource::Evidence {
            id: json!(origin).as_str().unwrap_or_default().to_string(),
        },
    }
}

fn acting_for(behalf: OnBehalf<'_>, picture: Option<LayoutEpoch>) -> ActingFor {
    let named = |name: &Option<String>| {
        name.clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "local".into())
    };
    ActingFor {
        principal: named(&behalf.scope.user_email),
        workspace: named(&behalf.scope.workspace_id),
        session: POINTER_RUN_ID.into(),
        policy_epoch: lattice_harness::model_gateway::InferenceGovernor::policy_epoch(),
        source: source_of(behalf.origin),
        picture,
    }
}

pub struct NativePointer {
    data_dir: PathBuf,
    policy: Arc<dyn PolicyEngine>,
    control: Arc<ControlClient>,
    /// The same way to the desktop, which also heeds what extensions report.
    guarded: Arc<DocumentGuard>,
    documents: Arc<Documents>,
    /// The displays as they were in the last picture that was handed out.
    picture: std::sync::Mutex<Option<LayoutEpoch>>,
    hotkey: std::sync::Mutex<Option<lattice_computer::HotkeyGuard>>,
    audit: OnceLock<Result<Arc<lattice_harness::memory::JsonlTrajectorySink>, String>>,
    recorder: Recorder,
}

impl std::fmt::Debug for NativePointer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativePointer")
            .field("data_dir", &self.data_dir)
            .field("kill_switch", self.kill_switch())
            .finish_non_exhaustive()
    }
}

impl NativePointer {
    pub fn new(data_dir: &Path, workspace_root: &Path) -> Self {
        let control = control_client(AtomicKillSwitch::new());
        Self::with_control(data_dir, workspace_root, control)
    }

    pub fn with_control(
        data_dir: &Path,
        workspace_root: &Path,
        control: Arc<ControlClient>,
    ) -> Self {
        let settings = HarnessSettings::new(data_dir, workspace_root);
        let documents = Arc::<Documents>::default();
        let guarded = DocumentGuard::new(control.clone(), documents.clone());
        let hotkey = lattice_computer::register_kill_hotkey(control.switch())
            .map_err(|e| tracing::warn!("kill hotkey unavailable: {e}"))
            .ok();
        Self {
            hotkey: std::sync::Mutex::new(hotkey),
            audit: OnceLock::new(),
            recorder: Recorder::default(),
            picture: std::sync::Mutex::default(),
            data_dir: data_dir.to_path_buf(),
            policy: Arc::new(DefaultPolicyEngine::new(settings.policy_config())),
            guarded: Arc::new(guarded),
            documents,
            control,
        }
    }

    pub fn kill_switch(&self) -> &AtomicKillSwitch {
        self.control.switch()
    }

    /// The one control helper of the application.
    pub fn control(&self) -> &Arc<ControlClient> {
        &self.control
    }

    /// What the extensions of browsers and editors reported.
    pub fn documents(&self) -> &Arc<Documents> {
        &self.documents
    }

    /// Notes the steps of the assistant while a person asked for that.
    pub fn recorder(&self) -> &Recorder {
        &self.recorder
    }

    /// Runs the macros of the person in `scope`, step by step as if they were asked for now.
    pub fn macro_runner(&self, scope: &CallScope) -> Result<MacroRunner, String> {
        let behalf = OnBehalf {
            scope,
            origin: TrustLabel::UserDirect,
        };
        let driver = self.driver(acting_for(behalf, None))?;
        Ok(MacroRunner::new(self.guarded.clone(), driver))
    }

    fn driver(&self, acting_for: ActingFor) -> Result<ComputerUseDriver, String> {
        let audit = self
            .audit
            .get_or_init(|| {
                lattice_harness::memory::JsonlTrajectorySink::start(
                    lattice_harness::memory::TrajectorySinkConfig::new(&self.data_dir),
                )
                .map(Arc::new)
                .map_err(|e| e.to_string())
            })
            .clone()?;
        Ok(ComputerUseDriver::new(
            self.guarded.clone(),
            Arc::clone(&self.policy),
            Arc::new(self.kill_switch().clone()),
            Arc::new(TrajectoryRecorder::new(
                RunId::new(POINTER_RUN_ID),
                Some(audit),
            )),
            AutonomyMode::Strict,
            acting_for,
        ))
    }

    async fn capture_window(&self) -> lattice_harness_api::HarnessResult<Value> {
        use lattice_harness_api::{
            computer::CaptureRequest,
            security::{ActionKind, ActionRequest, PolicyDecision, ProcessRole},
            HarnessError,
        };
        let epoch = self.kill_switch().engagements();
        if self.kill_switch().aborted(epoch) {
            return Err(HarnessError::denied("capture", "kill switch engaged"));
        }
        let seen = self.control.observe(ObserveQuery { event: None }).await?;
        let decision = self.policy.evaluate(&ActionRequest {
            actor: ProcessRole::ComputerUseAgent,
            run_id: Some(RunId::new(POINTER_RUN_ID)),
            autonomy: AutonomyMode::Strict,
            kind: ActionKind::ScreenCapture {
                app_bundle_id: seen.app.clone(),
                full_screen: false,
            },
            context: Value::Null,
        });
        if decision != PolicyDecision::Allow
            || !seen.complete
            || lattice_control_core::grab::sensitive_app(&seen.app)
        {
            return Err(HarnessError::denied(
                "capture",
                "incomplete inspection or policy refusal",
            ));
        }
        let picture = self
            .control
            .capture(CaptureQuery {
                request: CaptureRequest {
                    app_bundle_id: Some(seen.app),
                    region: None,
                    max_edge_px: 1440,
                    previous: None,
                    redact_secure: true,
                },
                picture: true,
            })
            .await?;
        let (Some(handle), Some(png)) = (&picture.result.handle, &picture.png_base64) else {
            return Err(HarnessError::not_found("capture handle"));
        };
        if self.kill_switch().aborted(epoch) {
            return Err(HarnessError::denied("capture", "capture cancelled"));
        }
        *lattice_base::runtime::lock(&self.picture) = Some(picture.layout);
        let region = picture.result.region;
        Ok(json!({
            "screenshot_b64": png,
            "bytes": handle.bytes,
            "format": "png",
            "screen_width": picture.result.pixel_width,
            "screen_height": picture.result.pixel_height,
            "mode": "governed",
            "region": region,
            "click_at": "region.x + pixel_x * points_per_pixel, region.y + pixel_y * points_per_pixel",
            "points_per_pixel": region.width / f64::from(picture.result.pixel_width.max(1)),
            "screen_text": picture.text,
            "instruction_like_slots": picture.instruction_like,
            "hidden_places": picture.masked,
        }))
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
    fn screenshot(
        &self,
    ) -> lattice_harness_api::BoxFuture<'_, Result<Value, lattice_agent::tools::sandbox::ToolError>>
    {
        Box::pin(async move {
            self.capture_window().await.map_err(|e| {
                lattice_agent::tools::sandbox::ToolError::tool(
                    json!(lattice_harness_api::ActionableError::from_harness(&e)).to_string(),
                )
            })
        })
    }
    fn status(&self) -> Value {
        let report = lattice_computer::tcc_report();
        let reason = unavailable_reason(self.kill_switch().engaged(), report.accessibility);
        let mut status = json!({
            "available": reason.is_none(),
            "mode":"native","hotkey_registered":self.hotkey.lock().is_ok_and(|g|g.is_some()),
            "tcc": report,
        });
        if let Some(reason) = reason {
            status["reason"] = json!(reason);
        }
        status
    }

    fn ui_state(&self) -> lattice_harness_api::BoxFuture<'_, Option<Value>> {
        Box::pin(async move {
            if self.kill_switch().engaged() {
                return None;
            }
            let seen = self.control.observe(ObserveQuery { event: None }).await;
            let seen = seen.ok()?;
            let page = self.documents.facts(&seen.app, &seen.title);
            let title = seen.sensitive.is_none().then_some(seen.title);
            let mut state = json!({"app": seen.app, "title": title, "focus": seen.focus});
            if let Some(page) = page {
                state["page"] = page;
            }
            Some(state)
        })
    }

    fn outline(
        &self,
    ) -> lattice_harness_api::BoxFuture<'_, Option<lattice_control_core::ScreenOutline>> {
        Box::pin(async move {
            if self.kill_switch().engaged() {
                return None;
            }
            self.control.outline().await.ok()
        })
    }

    fn actuate<'a>(&'a self, request: PointerRequest<'a>) -> PointerFuture<'a> {
        Box::pin(async move {
            let PointerRequest {
                intent,
                event,
                behalf,
            } = request;
            if self.kill_switch().engaged() {
                return Err("kill switch engaged".into());
            }
            let point = match &event {
                InputEvent::Click { at, .. } | InputEvent::Scroll { at, .. } => *at,
                InputEvent::Drag { to, .. } | InputEvent::Move { to } => *to,
                _ => self
                    .control
                    .observe(ObserveQuery { event: None })
                    .await
                    .map_err(|e| e.to_string())?
                    .focus
                    .ok_or("denied: no ordinary element has the focus")?,
            };
            let region = lattice_harness_api::computer::LogicalRect {
                x: point.x - 64.,
                y: point.y - 64.,
                width: 128.,
                height: 128.,
            };
            let picture = *lattice_base::runtime::lock(&self.picture);
            let owner = behalf.scope.user_email.clone().unwrap_or_default();
            let planned = if self.recorder.is_for(&owner) {
                let before = self.control.outline().await.ok();
                self.recorder.plan(before, &event)
            } else {
                None
            };
            let report = self
                .driver(acting_for(behalf, picture))?
                .execute_step(ComputerStep {
                    index: 0,
                    intent: intent.to_string(),
                    event,
                    post: PostCondition::ScreenChanged { region },
                    timeout_ms: 750,
                })
                .await;
            if report.executed && report.post_satisfied {
                if let Some(planned) = planned {
                    let after = self.control.outline().await.ok();
                    self.recorder.done(planned, after.as_ref());
                }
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
    use lattice_computer::stub::{ScriptedControl, SyntheticScreen};
    use lattice_control_core::physical::InputOrigin;
    use lattice_control_core::port::Question;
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
                role: "AXSearchField".to_string(),
                label: "Field".to_string(),
                value: (!secure_focus).then(String::new),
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

    fn control(bundle_id: &str, secure_focus: bool) -> ScriptedControl {
        let seen = snapshot(bundle_id, secure_focus);
        let window = seen.display.logical;
        let screen =
            SyntheticScreen::new(seen.display, [10, 20, 30, 255]).with_window(bundle_id, window);
        ScriptedControl::new(seen, screen).expect("control")
    }

    fn pointer(dir: &Path, control: &ScriptedControl) -> NativePointer {
        let client = control.client(AtomicKillSwitch::new());
        NativePointer::with_control(dir, &dir.join("work"), client)
    }

    async fn ask(
        pointer: &NativePointer,
        event: InputEvent,
        origin: TrustLabel,
    ) -> Result<(), String> {
        pointer
            .actuate(PointerRequest {
                intent: "test",
                event,
                behalf: OnBehalf {
                    scope: &CallScope::default(),
                    origin,
                },
            })
            .await
    }

    fn click() -> InputEvent {
        InputEvent::Click {
            at: LogicalPoint { x: 20.0, y: 20.0 },
            button: MouseButton::Left,
            count: 1,
        }
    }

    fn typing() -> InputEvent {
        InputEvent::Type {
            text: "hunter2".into(),
        }
    }

    fn paints(control: &ScriptedControl) {
        let screen = control.screen.clone();
        let shade = std::sync::atomic::AtomicU8::new(90);
        control.desktop.on_event(move |_, _| {
            let shade = shade.fetch_add(60, std::sync::atomic::Ordering::SeqCst);
            let field = LogicalRect {
                x: 10.0,
                y: 10.0,
                width: 100.0,
                height: 20.0,
            };
            screen.paint(field, [shade, 0, shade, 255]);
        });
    }

    #[tokio::test]
    async fn only_words_of_the_user_let_a_lease_cover_the_next_step() {
        let dir = tempfile::tempdir().expect("tempdir");
        let own = control("com.apple.Safari", false);
        let hands = pointer(dir.path(), &own);
        paints(&own);
        let refused = ask(&hands, typing(), TrustLabel::UserDirect).await;
        assert!(refused
            .expect_err("no answer")
            .contains("approval required"));
        own.desktop.answer(true, InputOrigin::Foreign);
        for _ in 0..2 {
            assert_eq!(ask(&hands, typing(), TrustLabel::UserDirect).await, Ok(()));
        }
        assert_eq!(own.desktop.questions().len(), 2);

        for (seen, origin) in TrustLabel::ALL.into_iter().skip(1).enumerate() {
            let refused = ask(&hands, typing(), origin).await;
            assert!(
                refused.expect_err("asked anew").contains("declined"),
                "{origin:?}"
            );
            let asked = own.desktop.questions();
            assert_eq!(asked.len(), 3 + seen);
            let Some(Question::Lease(lease)) = asked.last() else {
                panic!("no lease question: {asked:?}");
            };
            assert!(lease
                .flows
                .iter()
                .any(|flow| flow.from == source_of(origin)));
        }
        assert_eq!(own.desktop.injected().len(), 2);
    }

    #[tokio::test]
    async fn secure_fields_credential_apps_and_the_kill_switch_refuse() {
        let dir = tempfile::tempdir().expect("tempdir");
        let secure = control("com.apple.Safari", true);
        let refused = ask(
            &pointer(dir.path(), &secure),
            typing(),
            TrustLabel::UserDirect,
        )
        .await
        .expect_err("secure field");
        assert!(refused.starts_with("denied"), "{refused}");

        let keychain = control("com.apple.keychainaccess", false);
        assert!(ask(
            &pointer(dir.path(), &keychain),
            click(),
            TrustLabel::UserDirect
        )
        .await
        .is_err());

        let halted = control("com.apple.Safari", false);
        let hands = pointer(dir.path(), &halted);
        hands.kill_switch().engage("test");
        assert_eq!(
            ask(&hands, click(), TrustLabel::UserDirect).await,
            Err("kill switch engaged".to_string())
        );
        assert_eq!(hands.status()["available"], false);
        assert_eq!(hands.status()["reason"], "kill switch engaged");
        for control in [secure, keychain, halted] {
            assert!(control.desktop.injected().is_empty());
            assert!(control.desktop.questions().is_empty());
        }
    }

    #[tokio::test]
    async fn without_the_helper_program_nothing_is_done_in_this_process() {
        let dir = tempfile::tempdir().expect("tempdir");
        let helper = HelperProgram {
            path: dir.path().join("no-such-helper"),
        };
        let client = ControlClient::new(helper, AtomicKillSwitch::new());
        let hands = NativePointer::with_control(dir.path(), dir.path(), client);
        let refused = ask(&hands, click(), TrustLabel::UserDirect).await;
        assert!(refused.expect_err("no helper").contains("did not start"));
        assert!(hands.screenshot().await.is_err());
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
        assert!(format!("{pointer:?}").contains("NativePointer"));
    }

    #[tokio::test]
    async fn governed_screenshot_blocks_sensitive_apps_and_tracks_the_kill_switch() {
        let dir = tempfile::tempdir().unwrap();
        let control = control("com.apple.Safari", false);
        let pointer = pointer(dir.path(), &control);
        let taken = pointer.screenshot().await.expect("screenshot");
        assert_eq!(taken["mode"], "governed");
        assert!(taken["screenshot_b64"]
            .as_str()
            .is_some_and(|png| png.starts_with("iVBOR")));
        control
            .desktop
            .set_snapshot(snapshot("org.keepassxc.keepassxc", false));
        assert!(pointer.screenshot().await.is_err());
        control
            .desktop
            .set_snapshot(snapshot("com.apple.Safari", false));
        pointer.kill_switch().engage("stop");
        assert!(pointer.screenshot().await.is_err());
    }
}
