//! The whole path from a judged step to an event, over the real protocol.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
use lattice_computer::control::{ControlClient, ControlSession};
use lattice_computer::stub::{NearbyGuard, ScriptedControl, ScriptedDesktop, SyntheticScreen};
use lattice_control_core::action::DataSource;
use lattice_control_core::layout::LayoutEpoch;
use lattice_control_core::physical::InputOrigin::{Foreign, Own};
use lattice_control_core::port::{PointerCue, Question};
use lattice_control_core::protocol::{CaptureQuery, ControlPort, NetworkIsolation, ObserveQuery};
use lattice_control_core::AtomicKillSwitch;
use lattice_harness::computer::{ActingFor, ComputerUseDriver};
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::{
    CaptureRequest, ComputerStep, ComputerStepReport, DisplayInfo, InputEvent, KillSwitch,
    LogicalPoint, LogicalRect, MouseButton, PostCondition, UiElement, UiSnapshot,
};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::AutonomyMode;

const APP: &str = "com.apple.Safari";
const REGION: LogicalRect = LogicalRect {
    x: 0.0,
    y: 0.0,
    width: 200.0,
    height: 150.0,
};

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

fn element(id: &str, role: &str, y: f64) -> UiElement {
    UiElement {
        id: id.to_string(),
        role: role.to_string(),
        label: id.to_string(),
        value: Some(String::new()),
        frame: LogicalRect {
            x: 20.0,
            y,
            width: 160.0,
            height: 24.0,
        },
        enabled: true,
        focused: false,
        secure: false,
        actions: vec!["AXPress".to_string()],
        children: Vec::new(),
    }
}

fn search() -> UiElement {
    UiElement {
        focused: true,
        ..element("search", "AXTextField", 20.0)
    }
}

fn snapshot(app: &str, elements: Vec<UiElement>) -> UiSnapshot {
    UiSnapshot {
        app_bundle_id: app.to_string(),
        app_name: "App".to_string(),
        window_title: "Sign in".to_string(),
        elements,
        display: display(),
        captured_ms: 0,
        truncated: false,
    }
}

struct Bench {
    desktop: Arc<ScriptedDesktop>,
    screen: Arc<SyntheticScreen>,
    guard: Arc<NearbyGuard>,
    inner: Arc<ControlSession>,
    switch: AtomicKillSwitch,
    client: Arc<ControlClient>,
    source: DataSource,
    picture: Option<LayoutEpoch>,
    autonomy: AutonomyMode,
}

impl Bench {
    fn new(elements: Vec<UiElement>) -> Self {
        Self::connected(
            snapshot(APP, elements),
            Some(NetworkIsolation::EmptyNetworkNamespace),
        )
    }

    fn connected(snapshot: UiSnapshot, isolation: Option<NetworkIsolation>) -> Self {
        let screen =
            SyntheticScreen::new(display(), [30, 30, 30, 255]).with_window(APP, display().logical);
        let mut control = ScriptedControl::new(snapshot, screen).expect("control");
        control.isolation = isolation;
        let switch = AtomicKillSwitch::new();
        let client = control.client(switch.clone());
        Self {
            desktop: control.desktop,
            screen: control.screen,
            guard: control.guard,
            inner: control.session,
            switch,
            client,
            source: DataSource::UserDirect,
            picture: None,
            autonomy: AutonomyMode::Trusted,
        }
    }

    async fn run(&self, event: InputEvent, post: PostCondition) -> ComputerStepReport {
        let policy = DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/nonexistent-home",
            "/nonexistent-home/data",
            "/nonexistent-home/work",
        ));
        ComputerUseDriver::new(
            self.client.clone(),
            Arc::new(policy),
            Arc::new(self.switch.clone()),
            Arc::new(TrajectoryRecorder::new(RunId::new("computer-test"), None)),
            self.autonomy,
            ActingFor {
                principal: "me".into(),
                workspace: "home".into(),
                session: "chat".into(),
                policy_epoch: 1,
                source: self.source.clone(),
                picture: self.picture,
            },
        )
        .execute_step(ComputerStep {
            index: 0,
            intent: "test".to_string(),
            event,
            post,
            timeout_ms: 30,
        })
        .await
    }

    async fn refused(&self, event: InputEvent) -> String {
        let report = self.run(event, PostCondition::Unchecked).await;
        assert!(!report.executed && !report.post_satisfied, "{report:?}");
        assert!(self.desktop.injected().is_empty());
        report.blocked.expect("a reason")
    }
}

fn typing() -> InputEvent {
    InputEvent::Type {
        text: "hunter2".to_string(),
    }
}

fn click(x: f64, y: f64) -> InputEvent {
    InputEvent::Click {
        at: LogicalPoint { x, y },
        button: MouseButton::Left,
        count: 1,
    }
}

#[tokio::test]
async fn one_approval_covers_the_same_kind_of_step_and_shows_the_pointer() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    for _ in 0..2 {
        let report = bench.run(typing(), PostCondition::Unchecked).await;
        assert!(report.executed, "{report:?}");
    }
    assert_eq!(bench.desktop.injected(), [typing(), typing()]);
    let questions = bench.desktop.questions();
    let [Question::Lease(lease)] = questions.as_slice() else {
        panic!("one lease question, not {questions:?}");
    };
    assert_eq!((lease.principal.as_str(), lease.targets.len()), ("me", 1));
    let clicked = bench.run(click(30.0, 30.0), PostCondition::Unchecked).await;
    assert!(clicked.blocked.expect("reason").contains("declined"));
    bench.desktop.answer(true, Foreign);
    let clicked = bench.run(click(30.0, 30.0), PostCondition::Unchecked).await;
    assert!(clicked.executed, "{clicked:?}");
    assert!(bench
        .desktop
        .cues()
        .contains(&PointerCue::Show(LogicalPoint { x: 30.0, y: 30.0 })));
    assert!(bench.guard.ledger_is_empty());
}

#[tokio::test]
async fn nothing_happens_without_a_persons_own_yes_in_any_mode() {
    for autonomy in [
        AutonomyMode::Strict,
        AutonomyMode::Trusted,
        AutonomyMode::Bypass,
    ] {
        let mut bench = Bench::new(vec![search()]);
        bench.autonomy = autonomy;
        assert!(bench
            .refused(typing())
            .await
            .starts_with("approval required"));
        bench.desktop.answer(true, Own);
        assert!(bench
            .refused(typing())
            .await
            .contains("did not come from a person"));
    }
}

#[tokio::test]
async fn a_button_is_confirmed_one_press_at_a_time() {
    let bench = Bench::new(vec![element("Send", "AXButton", 60.0)]);
    bench.desktop.answer(true, Foreign);
    let report = bench.run(click(30.0, 70.0), PostCondition::Unchecked).await;
    assert!(report.blocked.expect("reason").contains("Declined"));
    for _ in 0..2 {
        bench.desktop.answer(true, Foreign);
        let report = bench.run(click(30.0, 70.0), PostCondition::Unchecked).await;
        assert!(report.executed, "{report:?}");
    }
    let shown = bench
        .desktop
        .questions()
        .into_iter()
        .filter_map(|question| match question {
            Question::Action(request) => Some(request),
            Question::Lease(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].document_id, "Sign in");
    assert_eq!(shown[0].fields[0].name, "click x1");
}

#[tokio::test]
async fn text_read_from_the_screen_is_confirmed_every_time() {
    let mut bench = Bench::new(vec![search()]);
    bench.source = DataSource::ScreenRegion { window: 7 };
    bench.desktop.answer(true, Foreign);
    let reason = bench.refused(typing()).await;
    assert!(reason.contains("Declined"), "{reason}");
    bench.desktop.answer(true, Foreign);
    let report = bench.run(typing(), PostCondition::Unchecked).await;
    assert!(report.executed, "{report:?}");
}

#[tokio::test]
async fn secret_fields_and_applications_are_never_touched() {
    let mut password = search();
    password.secure = true;
    let bench = Bench::new(vec![password]);
    bench.desktop.answer(true, Foreign);
    assert!(bench.refused(typing()).await.starts_with("denied"));
    assert!(bench.refused(click(30.0, 30.0)).await.starts_with("denied"));

    let vault = Bench::connected(
        snapshot("org.keepassxc.keepassxc", vec![search()]),
        Some(NetworkIsolation::Seatbelt),
    );
    vault.desktop.answer(true, Foreign);
    assert!(vault.refused(typing()).await.starts_with("denied"));

    let secure = Bench::new(vec![search()]);
    secure.desktop.set_secure_input(true);
    secure.desktop.answer(true, Foreign);
    assert!(secure.refused(typing()).await.contains("secure_input"));
}

#[tokio::test]
async fn a_covered_or_missing_target_is_refused() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    bench.desktop.cover(Some("com.apple.SecurityAgent"));
    let reason = bench.refused(click(30.0, 30.0)).await;
    assert!(reason.contains("topmost"), "{reason}");
    bench.desktop.cover(None);
    let reason = bench.refused(click(900.0, 30.0)).await;
    assert!(reason.contains("not on any display"), "{reason}");
}

#[tokio::test]
async fn stopping_on_either_side_stops_both_until_the_person_resets() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    assert!(bench.run(typing(), PostCondition::Unchecked).await.executed);
    bench.inner.switch().engage("stop key");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !bench.switch.engaged() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the application hears of it");
    assert_eq!(bench.switch.reason().as_deref(), Some("stop key"));
    let report = bench.run(typing(), PostCondition::Unchecked).await;
    assert_eq!(report.blocked.as_deref(), Some("kill switch engaged"));
    bench.switch.reset();
    bench.desktop.answer(true, Foreign);
    let report = bench.run(typing(), PostCondition::Unchecked).await;
    assert!(report.executed, "{report:?}");
    assert_eq!(bench.desktop.questions().len(), 2);

    bench.switch.engage("stop button");
    let status = bench.client.status().await.expect("status");
    assert_eq!(status.stopped.as_deref(), Some("stop button"));
    assert!(status.lease.is_none_or(|lease| !lease.active));
}

#[tokio::test]
async fn the_persons_own_input_ends_the_lease() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    assert!(bench.run(typing(), PostCondition::Unchecked).await.executed);
    assert!(bench.desktop.is_watched());
    bench.desktop.person_input(0);
    let report = bench.run(typing(), PostCondition::Unchecked).await;
    assert!(report.blocked.expect("reason").contains("took over"));
    assert!(!bench.desktop.is_watched());
    let report = bench.run(typing(), PostCondition::Unchecked).await;
    assert!(report
        .blocked
        .expect("reason")
        .starts_with("approval required"));
    assert_eq!(bench.desktop.injected().len(), 1);
}

#[tokio::test]
async fn nothing_is_pressed_without_the_input_guard() {
    let bench = Bench::new(vec![search()]);
    bench.guard.missing.store(true, Ordering::SeqCst);
    bench.desktop.answer(true, Foreign);
    assert!(bench.refused(typing()).await.contains("input guard"));
}

#[tokio::test]
async fn a_helper_that_still_has_a_network_is_not_used() {
    let bench = Bench::connected(snapshot(APP, vec![search()]), None);
    let query = ObserveQuery { event: None };
    let error = bench.client.observe(query).await.expect_err("refused");
    assert!(error.to_string().contains("network"), "{error}");
    assert!(!bench.client.is_running().await);
}

#[tokio::test]
async fn an_expected_value_is_verified_and_a_wrong_one_is_not() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    bench.desktop.on_event(|desktop, event| {
        if let InputEvent::Type { text } = event {
            let mut field = search();
            field.value = Some(text.clone());
            desktop.set_snapshot(snapshot(APP, vec![field]));
        }
    });
    let expects = |equals: &str| PostCondition::ElementValue {
        element_id: "search".into(),
        equals: equals.into(),
    };
    let started = std::time::Instant::now();
    let met = bench.run(typing(), expects("hunter2")).await;
    assert!(met.executed && met.post_satisfied, "{met:?}");
    let missed = bench.run(typing(), expects("other")).await;
    assert!(missed.executed && !missed.post_satisfied, "{missed:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_change_of_the_screen_is_noticed_only_where_it_was_expected() {
    let bench = Bench::new(vec![search()]);
    bench.desktop.answer(true, Foreign);
    let screen = bench.screen.clone();
    bench.desktop.on_event(move |_, event| {
        if matches!(event, InputEvent::Click { .. }) {
            let changed = LogicalRect {
                x: 40.0,
                y: 40.0,
                width: 60.0,
                height: 40.0,
            };
            screen.paint(changed, [255, 255, 255, 255]);
        }
    });
    let post = PostCondition::ScreenChanged { region: REGION };
    let changed = bench.run(click(30.0, 30.0), post.clone()).await;
    assert!(changed.executed && changed.post_satisfied, "{changed:?}");
    let to = LogicalPoint { x: 60.0, y: 60.0 };
    let still = bench.run(InputEvent::Move { to }, post).await;
    assert!(still.executed && !still.post_satisfied, "{still:?}");
}

#[tokio::test]
async fn a_picture_crosses_the_pipe_only_when_asked_for() {
    let bench = Bench::new(vec![search()]);
    let query = |picture| CaptureQuery {
        request: CaptureRequest {
            region: None,
            app_bundle_id: Some(APP.into()),
            max_edge_px: 1440,
            previous: None,
            redact_secure: true,
        },
        picture,
    };
    let bare = bench.client.capture(query(false)).await.expect("capture");
    assert!(bare.png_base64.is_none() && bare.result.handle.is_some());
    let full = bench.client.capture(query(true)).await.expect("capture");
    assert!(full.png_base64.is_some_and(|png| png.starts_with("iVBOR")));
}
