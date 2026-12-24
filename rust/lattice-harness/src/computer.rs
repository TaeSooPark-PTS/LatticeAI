use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_harness_api::computer::{
    CaptureRequest, ComputerStep, ComputerStepReport, InputEvent, InputInjector, InspectRequest,
    KillSwitch, LogicalPoint, PostCondition, ScreenCapturer, UiInspector, UiSnapshot,
};
use lattice_harness_api::eval::TrajectoryEvent;
use lattice_harness_api::ids::HandleId;
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, PolicyDecision, PolicyEngine, ProcessRole,
    SensitiveSurface,
};
use serde_json::Value;

use crate::runtime::TrajectoryRecorder;

const INSPECT_ELEMENTS: usize = 64;
const INSPECT_DEPTH: u32 = 12;
const POST_CAPTURE_EDGE_PX: u32 = 512;

type WindowOwner = dyn Fn(LogicalPoint) -> Option<String> + Send + Sync;
pub struct ComputerUseDriver {
    owner: Arc<WindowOwner>,
    inspector: Arc<dyn UiInspector>,
    injector: Arc<dyn InputInjector>,
    capturer: Option<Arc<dyn ScreenCapturer>>,
    policy: Arc<dyn PolicyEngine>,
    kill_switch: Arc<dyn KillSwitch>,
    recorder: Arc<TrajectoryRecorder>,
    autonomy: AutonomyMode,
    poll_interval_ms: u64,
}

fn inspect_request() -> InspectRequest {
    InspectRequest {
        app_bundle_id: None,
        max_elements: INSPECT_ELEMENTS,
        max_depth: INSPECT_DEPTH,
        roles: Vec::new(),
    }
}

fn blocked(step: &ComputerStep, started: Instant, app: &str, reason: String) -> ComputerStepReport {
    ComputerStepReport {
        index: step.index,
        executed: false,
        post_satisfied: false,
        blocked: Some(reason),
        app_bundle_id: app.to_string(),
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

impl ComputerUseDriver {
    pub fn new(
        inspector: Arc<dyn UiInspector>,
        injector: Arc<dyn InputInjector>,
        policy: Arc<dyn PolicyEngine>,
        kill_switch: Arc<dyn KillSwitch>,
        recorder: Arc<TrajectoryRecorder>,
        autonomy: AutonomyMode,
    ) -> Self {
        Self {
            owner: Arc::new(|_| None),
            inspector,
            injector,
            capturer: None,
            policy,
            kill_switch,
            recorder,
            autonomy,
            poll_interval_ms: 32,
        }
    }

    pub fn with_window_owner(
        mut self,
        owner: impl Fn(LogicalPoint) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.owner = Arc::new(owner);
        self
    }
    fn owns_target(&self, app: &str, event: &InputEvent) -> bool {
        let owns = |point| (self.owner)(point).as_deref() == Some(app);
        match event {
            InputEvent::Click { at, .. }
            | InputEvent::Scroll { at, .. }
            | InputEvent::Move { to: at } => owns(*at),
            InputEvent::Drag { from, to } => owns(*from) && owns(*to),
            InputEvent::Type { .. } | InputEvent::Key { .. } | InputEvent::AxAction { .. } => true,
        }
    }
    pub fn with_capturer(mut self, capturer: Arc<dyn ScreenCapturer>) -> Self {
        self.capturer = Some(capturer);
        self
    }

    pub fn with_poll_interval_ms(mut self, poll_interval_ms: u64) -> Self {
        self.poll_interval_ms = poll_interval_ms.max(1);
        self
    }

    async fn sensitive_target(
        &self,
        event: &InputEvent,
        snapshot: &UiSnapshot,
    ) -> Option<SensitiveSurface> {
        match event {
            InputEvent::Type { .. } | InputEvent::Key { .. } => {
                let focused = match self.inspector.focused_element().await {
                    Ok(focused) => focused,
                    Err(_) => return Some(SensitiveSurface::SecureTextField),
                };
                let secure = match focused {
                    Some(element) => element.secure,
                    None => true,
                };
                secure.then_some(SensitiveSurface::SecureTextField)
            }
            InputEvent::AxAction { element_id, .. } => snapshot
                .elements
                .iter()
                .find(|e| &e.id == element_id)
                .is_none_or(|e| e.secure)
                .then_some(SensitiveSurface::SecureTextField),
            InputEvent::Click { at, .. }
            | InputEvent::Scroll { at, .. }
            | InputEvent::Move { to: at } => snapshot
                .elements
                .iter()
                .any(|e| e.secure && e.frame.contains(*at))
                .then_some(SensitiveSurface::SecureTextField),
            InputEvent::Drag { from, to } => snapshot
                .elements
                .iter()
                .any(|e| e.secure && (e.frame.contains(*from) || e.frame.contains(*to)))
                .then_some(SensitiveSurface::SecureTextField),
        }
    }

    async fn baseline(&self, post: &PostCondition) -> Option<HandleId> {
        let PostCondition::ScreenChanged { region } = post else {
            return None;
        };
        let capturer = self.capturer.as_ref()?;
        let captured = capturer
            .capture(CaptureRequest {
                region: Some(*region),
                app_bundle_id: None,
                max_edge_px: POST_CAPTURE_EDGE_PX,
                previous: None,
                redact_secure: true,
            })
            .await
            .ok()?;
        captured.handle.map(|handle| handle.id)
    }

    async fn post_holds(&self, post: &PostCondition, baseline: Option<&HandleId>) -> bool {
        match post {
            PostCondition::Unchecked => false,
            PostCondition::ScreenChanged { region } => {
                let (Some(capturer), Some(previous)) = (&self.capturer, baseline) else {
                    return false;
                };
                let captured = capturer
                    .capture(CaptureRequest {
                        region: Some(*region),
                        app_bundle_id: None,
                        max_edge_px: POST_CAPTURE_EDGE_PX,
                        previous: Some(previous.clone()),
                        redact_secure: true,
                    })
                    .await;
                matches!(captured, Ok(result) if !result.unchanged)
            }
            other => {
                let mut request = inspect_request();
                match other {
                    PostCondition::ElementExists { role, .. } => request.roles.push(role.clone()),
                    PostCondition::ElementValue { element_id, equals } => {
                        return self
                            .inspector
                            .focused_element()
                            .await
                            .ok()
                            .flatten()
                            .is_some_and(|e| {
                                !e.secure && e.id == *element_id && e.value.as_ref() == Some(equals)
                            })
                    }
                    _ => request.max_elements = 1,
                }
                let Ok(snapshot) = self.inspector.inspect(request).await else {
                    return false;
                };
                match other {
                    PostCondition::ElementExists { role, label } => {
                        snapshot.elements.iter().any(|element| {
                            &element.role == role && element.label.contains(label.as_str())
                        })
                    }
                    PostCondition::ElementValue { .. } => false,
                    PostCondition::WindowTitleContains { text } => {
                        snapshot.window_title.contains(text.as_str())
                    }
                    PostCondition::AppFrontmost { bundle_id } => {
                        &snapshot.app_bundle_id == bundle_id
                    }
                    PostCondition::Unchecked | PostCondition::ScreenChanged { .. } => false,
                }
            }
        }
    }

    async fn await_post(
        &self,
        post: &PostCondition,
        baseline: Option<&HandleId>,
        timeout_ms: u64,
    ) -> bool {
        if matches!(post, PostCondition::Unchecked) {
            return false;
        }
        tokio::time::timeout(Duration::from_millis(timeout_ms.clamp(1, 2000)), async {
            for delay in [0, self.poll_interval_ms, 64, 128, 256] {
                if delay > 0 {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                if self.kill_switch.engaged() {
                    return false;
                }
                if self.post_holds(post, baseline).await {
                    return true;
                }
                if !matches!(post, PostCondition::ScreenChanged { .. }) {
                    break;
                }
            }
            false
        })
        .await
        .unwrap_or(false)
    }

    async fn run_step(&self, step: &ComputerStep, started: Instant) -> ComputerStepReport {
        if self.kill_switch.engaged() {
            return blocked(step, started, "", "kill switch engaged".to_string());
        }
        let snapshot = match self.inspector.inspect(inspect_request()).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return blocked(step, started, "", format!("inspection failed: {error}"));
            }
        };
        let app = snapshot.app_bundle_id.clone();
        if snapshot.truncated || app.trim().is_empty() {
            return blocked(
                step,
                started,
                &app,
                "denied: incomplete AX inspection".into(),
            );
        }
        let target = self.sensitive_target(&step.event, &snapshot).await;
        let request = ActionRequest {
            actor: ProcessRole::ComputerUseAgent,
            run_id: Some(self.recorder.run_id().clone()),
            autonomy: self.autonomy,
            kind: ActionKind::InputInject {
                app_bundle_id: app.clone(),
                target,
                text_len: step.event.text_len(),
            },
            context: Value::Null,
        };
        let decision = self.policy.evaluate(&request);
        let rule = match &decision {
            PolicyDecision::Allow => String::new(),
            PolicyDecision::Deny { rule, .. } | PolicyDecision::RequireApproval { rule, .. } => {
                rule.clone()
            }
        };
        self.recorder.emit(TrajectoryEvent::PolicyDecision {
            action: format!("input_inject:{app}"),
            decision: decision.label().to_string(),
            rule,
        });
        match decision {
            PolicyDecision::Allow => {}
            PolicyDecision::Deny { reason, .. } => {
                return blocked(step, started, &app, format!("denied: {reason}"));
            }
            PolicyDecision::RequireApproval { reason, .. } => {
                return blocked(step, started, &app, format!("approval required: {reason}"));
            }
        }
        let baseline = self.baseline(&step.post).await;
        if matches!(step.post, PostCondition::ScreenChanged { .. }) && baseline.is_none() {
            return blocked(
                step,
                started,
                &app,
                "verification baseline unavailable".into(),
            );
        }
        if self.kill_switch.engaged() {
            return blocked(step, started, &app, "kill switch engaged".to_string());
        }
        if !self.owns_target(&app, &step.event) {
            return blocked(
                step,
                started,
                &app,
                "denied: unknown or mismatched topmost window owner".into(),
            );
        }
        if let Err(error) = self
            .injector
            .inject(step.event.clone(), snapshot.display)
            .await
        {
            return blocked(step, started, &app, format!("injection failed: {error}"));
        }
        let post_satisfied = self
            .await_post(&step.post, baseline.as_ref(), step.timeout_ms)
            .await;
        ComputerStepReport {
            index: step.index,
            executed: true,
            post_satisfied,
            blocked: None,
            app_bundle_id: app,
            duration_ms: started.elapsed().as_millis() as u64,
        }
    }

    pub async fn execute_step(&self, step: ComputerStep) -> ComputerStepReport {
        let started = Instant::now();
        let report = self.run_step(&step, started).await;
        self.recorder.emit(TrajectoryEvent::ComputerStep {
            report: report.clone(),
        });
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::CancelToken;
    use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
    use lattice_base::runtime::lock;
    use lattice_harness_api::computer::{
        DisplayInfo, LogicalPoint, LogicalRect, MouseButton, UiElement,
    };
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::{BoxFuture, HarnessResult};
    use std::sync::Mutex;

    struct FakeDesktop {
        bundle_id: String,
        secure_focus: bool,
        title_after_input: String,
        injected: Mutex<Vec<InputEvent>>,
    }

    impl FakeDesktop {
        fn element(&self) -> UiElement {
            UiElement {
                id: "field".to_string(),
                role: "AXTextField".to_string(),
                label: "Search".to_string(),
                value: None,
                frame: LogicalRect {
                    x: 10.0,
                    y: 10.0,
                    width: 200.0,
                    height: 24.0,
                },
                enabled: true,
                focused: true,
                secure: self.secure_focus,
                actions: Vec::new(),
                children: Vec::new(),
            }
        }
    }

    impl UiInspector for FakeDesktop {
        fn inspect<'a>(
            &'a self,
            _request: InspectRequest,
        ) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
            Box::pin(async move {
                let typed = !lock(&self.injected).is_empty();
                Ok(UiSnapshot {
                    app_bundle_id: self.bundle_id.clone(),
                    app_name: "App".to_string(),
                    window_title: if typed {
                        self.title_after_input.clone()
                    } else {
                        "Untitled".to_string()
                    },
                    elements: vec![self.element()],
                    display: DisplayInfo {
                        display_id: 1,
                        scale_factor: 2.0,
                        logical: LogicalRect {
                            x: 0.0,
                            y: 0.0,
                            width: 1512.0,
                            height: 982.0,
                        },
                        pixel_width: 3024,
                        pixel_height: 1964,
                    },
                    captured_ms: 0,
                    truncated: false,
                })
            })
        }

        fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
            Box::pin(async move { Ok(Some(self.element())) })
        }
    }

    impl InputInjector for FakeDesktop {
        fn inject<'a>(
            &'a self,
            event: InputEvent,
            _display: DisplayInfo,
        ) -> BoxFuture<'a, HarnessResult<()>> {
            Box::pin(async move {
                lock(&self.injected).push(event);
                Ok(())
            })
        }
    }

    fn driver(desktop: Arc<FakeDesktop>, kill: Arc<CancelToken>) -> ComputerUseDriver {
        let policy = Arc::new(DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/Users/me",
            "/Users/me/.ltcai",
            "/Users/me/work",
        )));
        ComputerUseDriver::new(
            desktop.clone(),
            desktop,
            policy,
            kill,
            Arc::new(TrajectoryRecorder::new(RunId::new("run"), None)),
            AutonomyMode::Trusted,
        )
        .with_poll_interval_ms(1)
    }

    fn desktop(bundle_id: &str, secure_focus: bool) -> Arc<FakeDesktop> {
        Arc::new(FakeDesktop {
            bundle_id: bundle_id.to_string(),
            secure_focus,
            title_after_input: "Results".to_string(),
            injected: Mutex::new(Vec::new()),
        })
    }

    fn typing(post: PostCondition) -> ComputerStep {
        ComputerStep {
            index: 0,
            intent: "type a query".to_string(),
            event: InputEvent::Type {
                text: "hello".to_string(),
            },
            post,
            timeout_ms: 50,
        }
    }

    #[tokio::test]
    async fn typing_into_a_secure_field_is_blocked_before_injection() {
        let desktop = desktop("com.apple.Safari", true);
        let report = driver(desktop.clone(), Arc::new(CancelToken::new()))
            .execute_step(typing(PostCondition::Unchecked))
            .await;
        assert!(!report.executed);
        assert!(report.blocked.expect("reason").starts_with("denied"));
        assert!(lock(&desktop.injected).is_empty());
    }

    #[tokio::test]
    async fn credential_applications_and_the_kill_switch_block_every_step() {
        let keychain = desktop("com.apple.keychainaccess", false);
        let click = ComputerStep {
            index: 1,
            intent: "click".to_string(),
            event: InputEvent::Click {
                at: LogicalPoint { x: 20.0, y: 20.0 },
                button: MouseButton::Left,
                count: 1,
            },
            post: PostCondition::Unchecked,
            timeout_ms: 10,
        };
        let report = driver(keychain.clone(), Arc::new(CancelToken::new()))
            .execute_step(click.clone())
            .await;
        assert!(!report.executed);
        assert!(lock(&keychain.injected).is_empty());

        let safari = desktop("com.apple.Safari", false);
        let kill = Arc::new(CancelToken::new());
        kill.cancel();
        let report = driver(safari.clone(), kill).execute_step(click).await;
        assert_eq!(report.blocked.as_deref(), Some("kill switch engaged"));
        assert!(lock(&safari.injected).is_empty());
    }

    #[tokio::test]
    async fn a_permitted_step_is_injected_and_its_post_condition_checked() {
        let desktop = desktop("com.apple.Safari", false);
        let held = driver(desktop.clone(), Arc::new(CancelToken::new()))
            .execute_step(typing(PostCondition::WindowTitleContains {
                text: "Results".to_string(),
            }))
            .await;
        assert!(held.executed && held.post_satisfied);
        let missed = driver(desktop.clone(), Arc::new(CancelToken::new()))
            .execute_step(typing(PostCondition::AppFrontmost {
                bundle_id: "com.example.other".to_string(),
            }))
            .await;
        assert!(missed.executed && !missed.post_satisfied);
        assert_eq!(lock(&desktop.injected).len(), 2);
    }
}
