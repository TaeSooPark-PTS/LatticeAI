use std::sync::Arc;

use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
use lattice_computer::capture::RegionCapturer;
use lattice_computer::stub::{ScriptedDesktop, SyntheticScreen};
use lattice_control_core::AtomicKillSwitch;
use lattice_harness::computer::ComputerUseDriver;
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::{
    ComputerStep, DisplayInfo, InputEvent, InputInjector, KillSwitch, LogicalPoint, LogicalRect,
    MouseButton, PostCondition, UiElement, UiSnapshot,
};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::AutonomyMode;
use lattice_harness_api::{BoxFuture, HarnessResult};

fn display() -> DisplayInfo {
    DisplayInfo {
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
    }
}

fn field(id: &str, secure: bool, focused: bool) -> UiElement {
    UiElement {
        id: id.to_string(),
        role: "AXTextField".to_string(),
        label: if secure { "Password" } else { "Search" }.to_string(),
        value: None,
        frame: LogicalRect {
            x: 20.0,
            y: 20.0,
            width: 160.0,
            height: 24.0,
        },
        enabled: true,
        focused,
        secure,
        actions: vec!["AXPress".to_string()],
        children: Vec::new(),
    }
}

fn snapshot(elements: Vec<UiElement>) -> UiSnapshot {
    UiSnapshot {
        app_bundle_id: "com.apple.Safari".to_string(),
        app_name: "Safari".to_string(),
        window_title: "Sign in".to_string(),
        elements,
        display: display(),
        captured_ms: 0,
        truncated: false,
    }
}

fn driver(
    desktop: Arc<ScriptedDesktop>,
    injector: Arc<dyn InputInjector>,
    kill: AtomicKillSwitch,
    data_dir: &str,
) -> ComputerUseDriver {
    let policy = DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
        "/nonexistent-home",
        data_dir,
        "/nonexistent-home/work",
    ));
    ComputerUseDriver::new(
        desktop,
        injector,
        Arc::new(policy),
        Arc::new(kill),
        Arc::new(TrajectoryRecorder::new(RunId::new("computer-test"), None)),
        AutonomyMode::Trusted,
    )
    .with_window_owner(|_| Some("com.apple.Safari".into()))
    .with_poll_interval_ms(1)
}

fn step(event: InputEvent, post: PostCondition) -> ComputerStep {
    ComputerStep {
        index: 0,
        intent: "test".to_string(),
        event,
        post,
        timeout_ms: 30,
    }
}

fn typing() -> InputEvent {
    InputEvent::Type {
        text: "hunter2".to_string(),
    }
}

#[tokio::test]
async fn typing_into_a_secure_element_is_blocked_before_injection() {
    let data = tempfile::tempdir().expect("tempdir");
    let desktop = Arc::new(ScriptedDesktop::new(snapshot(vec![
        field("search", false, false),
        field("password", true, true),
    ])));
    let report = driver(
        desktop.clone(),
        desktop.clone(),
        AtomicKillSwitch::new(),
        &data.path().to_string_lossy(),
    )
    .execute_step(step(typing(), PostCondition::Unchecked))
    .await;
    assert!(!report.executed);
    assert!(report.blocked.expect("blocked").starts_with("denied"));
    assert!(desktop.injected().is_empty());

    desktop.set_snapshot(snapshot(vec![field("search", false, true)]));
    let report = driver(
        desktop.clone(),
        desktop.clone(),
        AtomicKillSwitch::new(),
        &data.path().to_string_lossy(),
    )
    .execute_step(step(typing(), PostCondition::Unchecked))
    .await;
    assert!(report.executed, "{report:?}");
    assert_eq!(desktop.injected(), vec![typing()]);
}

#[tokio::test]
async fn system_wide_secure_input_blocks_typing_at_the_injector() {
    let data = tempfile::tempdir().expect("tempdir");
    let desktop = Arc::new(ScriptedDesktop::new(snapshot(vec![field(
        "search", false, true,
    )])));
    desktop.set_secure_input(true);
    let report = driver(
        desktop.clone(),
        desktop.clone(),
        AtomicKillSwitch::new(),
        &data.path().to_string_lossy(),
    )
    .execute_step(step(typing(), PostCondition::Unchecked))
    .await;
    assert!(!report.executed);
    let reason = report.blocked.expect("blocked");
    assert!(reason.contains("secure_input"), "{reason}");
    assert!(desktop.injected().is_empty());
}

#[tokio::test]
async fn an_engaged_kill_switch_blocks_every_step_until_reset() {
    let data = tempfile::tempdir().expect("tempdir");
    let desktop = Arc::new(ScriptedDesktop::new(snapshot(vec![field(
        "search", false, false,
    )])));
    let kill = AtomicKillSwitch::new();
    let driver = driver(
        desktop.clone(),
        desktop.clone(),
        kill.clone(),
        &data.path().to_string_lossy(),
    );
    let click = step(
        InputEvent::Click {
            at: LogicalPoint { x: 30.0, y: 30.0 },
            button: MouseButton::Left,
            count: 1,
        },
        PostCondition::Unchecked,
    );
    kill.engage("user pressed the hotkey");
    let report = driver.execute_step(click.clone()).await;
    assert_eq!(report.blocked.as_deref(), Some("kill switch engaged"));
    assert!(desktop.injected().is_empty());
    kill.reset();
    let report = driver.execute_step(click.clone()).await;
    assert!(report.executed);
    assert_eq!(desktop.injected().len(), 1);
    let offscreen = step(
        InputEvent::Click {
            at: LogicalPoint { x: 900.0, y: 30.0 },
            button: MouseButton::Left,
            count: 1,
        },
        PostCondition::Unchecked,
    );
    let report = driver.execute_step(offscreen).await;
    assert!(report
        .blocked
        .expect("blocked")
        .contains("not on any display"));
}

struct PaintingInjector {
    screen: Arc<SyntheticScreen>,
    inner: Arc<ScriptedDesktop>,
}

impl InputInjector for PaintingInjector {
    fn inject<'a>(
        &'a self,
        event: InputEvent,
        display: DisplayInfo,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.inner.inject(event, display).await?;
            self.screen.paint(
                LogicalRect {
                    x: 40.0,
                    y: 40.0,
                    width: 60.0,
                    height: 40.0,
                },
                [255, 255, 255, 255],
            );
            Ok(())
        })
    }
}

#[tokio::test]
async fn screen_changed_post_conditions_use_the_roi_diff() {
    let data = tempfile::tempdir().expect("tempdir");
    let desktop = Arc::new(ScriptedDesktop::new(snapshot(vec![field(
        "search", false, false,
    )])));
    let screen = Arc::new(SyntheticScreen::new(display(), [30, 30, 30, 255]));
    let capturer =
        Arc::new(RegionCapturer::new(screen.clone(), data.path()).with_inspector(desktop.clone()));
    let injector = Arc::new(PaintingInjector {
        screen,
        inner: desktop.clone(),
    });
    let region = LogicalRect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 150.0,
    };
    let driver = driver(
        desktop.clone(),
        injector,
        AtomicKillSwitch::new(),
        &data.path().to_string_lossy(),
    )
    .with_capturer(capturer);
    let changed = driver
        .execute_step(step(
            InputEvent::Click {
                at: LogicalPoint { x: 50.0, y: 50.0 },
                button: MouseButton::Left,
                count: 1,
            },
            PostCondition::ScreenChanged { region },
        ))
        .await;
    assert!(changed.executed && changed.post_satisfied, "{changed:?}");
    let still = driver
        .execute_step(step(
            InputEvent::Move {
                to: LogicalPoint { x: 60.0, y: 60.0 },
            },
            PostCondition::ScreenChanged { region },
        ))
        .await;
    assert!(still.executed && !still.post_satisfied, "{still:?}");
    assert!(!data.path().join("captures").exists());
}
#[tokio::test]
async fn occluding_owner_denies_click() {
    let desktop = Arc::new(ScriptedDesktop::new(snapshot(vec![])));
    let driver = driver(
        desktop.clone(),
        desktop.clone(),
        AtomicKillSwitch::new(),
        "/tmp",
    )
    .with_window_owner(|_| Some("com.apple.SecurityAgent".into()));
    let report = driver
        .execute_step(step(
            InputEvent::Click {
                at: LogicalPoint { x: 30., y: 30. },
                button: MouseButton::Left,
                count: 1,
            },
            PostCondition::Unchecked,
        ))
        .await;
    assert!(!report.executed && !report.post_satisfied && desktop.injected().is_empty());
}
