//! Semantic macros over the real protocol, against windows that changed.

use std::collections::BTreeMap;
use std::sync::Arc;

use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
use lattice_computer::control::ControlClient;
use lattice_computer::stub::{ScriptedControl, ScriptedDesktop, SyntheticScreen};
use lattice_control_core::action::DataSource;
use lattice_control_core::physical::InputOrigin::Foreign;
use lattice_control_core::port::{PointerCue, Question};
use lattice_control_core::protocol::ControlPort;
use lattice_control_core::semantic::{
    MacroAct, MacroCheck, MacroStep, SemanticMacro, SemanticTarget,
};
use lattice_control_core::AtomicKillSwitch;
use lattice_harness::computer::{ActingFor, ComputerUseDriver};
use lattice_harness::macro_run::{MacroReport, MacroRunner};
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::{
    ComputerStep, DisplayInfo, InputEvent, KillSwitch, LogicalPoint, LogicalRect, PostCondition,
    UiElement, UiSnapshot,
};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::AutonomyMode;

const APP: &str = "com.example.notes";

fn display() -> DisplayInfo {
    DisplayInfo {
        display_id: 1,
        scale_factor: 1.0,
        logical: LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        },
        pixel_width: 800,
        pixel_height: 600,
    }
}

fn element(id: &str, role: &str, label: &str, x: f64, y: f64) -> UiElement {
    UiElement {
        id: id.into(),
        role: role.into(),
        label: label.into(),
        value: Some(String::new()),
        frame: LogicalRect {
            x,
            y,
            width: 120.0,
            height: 24.0,
        },
        enabled: true,
        focused: false,
        secure: false,
        actions: Vec::new(),
        children: Vec::new(),
    }
}

fn pressable(id: &str, role: &str, label: &str, x: f64, y: f64) -> UiElement {
    UiElement {
        actions: vec!["AXPress".into()],
        ..element(id, role, label, x, y)
    }
}

fn window(title: &str, elements: Vec<UiElement>) -> UiSnapshot {
    UiSnapshot {
        app_bundle_id: APP.into(),
        app_name: "Notes".into(),
        window_title: title.into(),
        elements,
        display: display(),
        captured_ms: 0,
        truncated: false,
    }
}

fn step(role: &str, label: &str, act: MacroAct, after: MacroCheck) -> MacroStep {
    MacroStep {
        target: SemanticTarget {
            app: APP.into(),
            role: role.into(),
            label: label.into(),
            within: None,
        },
        act,
        after,
    }
}

/// Focuses what is clicked, writes into what has the focus and shows that a
/// button was pressed.
fn behave(desktop: &ScriptedDesktop, event: &InputEvent) {
    let mut seen = desktop.snapshot();
    match event {
        InputEvent::Click { at, .. } => {
            for element in &mut seen.elements {
                element.focused = element.frame.contains(*at);
            }
        }
        InputEvent::Type { text } => {
            for element in seen.elements.iter_mut().filter(|e| e.focused) {
                element.value = Some(text.clone());
            }
        }
        InputEvent::AxAction { element_id, .. } => {
            seen.elements.push(element(
                "done",
                "AXStaticText",
                &format!("pressed {element_id}"),
                300.0,
                500.0,
            ));
        }
        _ => {}
    }
    desktop.set_snapshot(seen);
}

struct Bench {
    control: ScriptedControl,
    client: Arc<ControlClient>,
    switch: AtomicKillSwitch,
}

impl Bench {
    fn new(elements: Vec<UiElement>) -> Self {
        let screen =
            SyntheticScreen::new(display(), [30, 30, 30, 255]).with_window(APP, display().logical);
        let control = ScriptedControl::new(window("Notes", elements), screen).expect("control");
        control.desktop.on_event(behave);
        let switch = AtomicKillSwitch::new();
        let client = control.client(switch.clone());
        Self {
            control,
            client,
            switch,
        }
    }

    fn driver(&self) -> ComputerUseDriver {
        let policy = DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/nonexistent-home",
            "/nonexistent-home/data",
            "/nonexistent-home/work",
        ));
        ComputerUseDriver::new(
            self.client.clone(),
            Arc::new(policy),
            Arc::new(self.switch.clone()),
            Arc::new(TrajectoryRecorder::new(RunId::new("macro"), None)),
            AutonomyMode::Strict,
            ActingFor {
                principal: "me".into(),
                workspace: "home".into(),
                session: "macro".into(),
                policy_epoch: 1,
                source: DataSource::UserDirect,
                picture: None,
            },
        )
    }

    async fn run(&self, steps: &[MacroStep]) -> MacroReport {
        MacroRunner::new(self.client.clone(), self.driver())
            .run(steps)
            .await
    }

    fn yes(&self, times: usize) {
        for _ in 0..times {
            self.control.desktop.answer(true, Foreign);
        }
    }

    fn confirmed(&self) -> usize {
        self.control
            .desktop
            .questions()
            .iter()
            .filter(|question| matches!(question, Question::Action(_)))
            .count()
    }
}

fn note() -> SemanticMacro {
    SemanticMacro {
        name: "New note".into(),
        parameters: vec!["title".into()],
        steps: vec![
            step(
                "AXTextField",
                "Title",
                MacroAct::Write {
                    text: "{{title}}".into(),
                },
                MacroCheck::Value {
                    equals: "{{title}}".into(),
                },
            ),
            step(
                "AXButton",
                "Save",
                MacroAct::Press,
                MacroCheck::Exists {
                    role: "AXStaticText".into(),
                    label: "pressed".into(),
                },
            ),
        ],
    }
}

fn bound(title: &str) -> Vec<MacroStep> {
    note()
        .bind(&BTreeMap::from([("title".to_string(), title.to_string())]))
        .expect("bound")
}

#[tokio::test]
async fn a_macro_runs_again_after_everything_moved_and_asks_every_time() {
    let bench = Bench::new(vec![
        element("t1", "AXTextField", "Title", 20.0, 20.0),
        pressable("s1", "AXButton", "Save", 20.0, 80.0),
    ]);
    bench.yes(8);
    let first = bench.run(&bound("Monday")).await;
    assert!(first.finished, "{first:?}");
    assert_eq!(bench.confirmed(), 1);
    assert!(first.steps[1].looked_ahead, "{first:?}");

    bench.control.desktop.set_snapshot(window(
        "Notes",
        vec![
            pressable("s9", "AXButton", "Save", 600.0, 500.0),
            element("t9", "AXTextField", "Title", 400.0, 300.0),
        ],
    ));
    bench.yes(8);
    let second = bench.run(&bound("Tuesday")).await;
    assert!(second.finished, "{second:?}");
    assert_eq!(bench.confirmed(), 2, "a press is confirmed in every run");
    let done = bench.control.desktop.injected();
    let typed: Vec<&InputEvent> = done
        .iter()
        .filter(|event| matches!(event, InputEvent::Type { .. }))
        .collect();
    assert_eq!(typed.len(), 2);
    assert!(done.iter().any(
        |event| matches!(event, InputEvent::AxAction { element_id, .. } if element_id == "s9")
    ));
    assert!(done.iter().any(|event| matches!(
        event,
        InputEvent::Click { at, .. } if (at.x, at.y) == (460.0, 312.0)
    )));
}

#[tokio::test]
async fn a_declined_press_ends_the_run_and_what_was_prepared() {
    let bench = Bench::new(vec![
        pressable("s1", "AXButton", "Save", 20.0, 20.0),
        pressable("d1", "AXButton", "Delete", 20.0, 80.0),
    ]);
    let press = |label: &str| {
        step(
            "AXButton",
            label,
            MacroAct::Press,
            MacroCheck::Exists {
                role: "AXStaticText".into(),
                label: "pressed".into(),
            },
        )
    };
    let report = bench.run(&[press("Save"), press("Delete")]).await;
    assert!(!report.finished);
    assert!(report.steps.is_empty());
    assert!(report.stopped.expect("reason").starts_with("step 1"));
    assert!(bench.control.desktop.injected().is_empty());
    assert!(bench.confirmed() <= 1);
}

#[tokio::test]
async fn likes_and_absent_elements_are_never_guessed() {
    let bench = Bench::new(vec![
        pressable("a", "AXButton", "Open", 20.0, 20.0),
        pressable("b", "AXButton", "Open", 20.0, 80.0),
    ]);
    bench.yes(4);
    let press = |label: &str| step("AXButton", label, MacroAct::Press, MacroCheck::Changed);
    let several = bench.run(&[press("Open")]).await;
    assert!(several.stopped.expect("reason").contains("2 elements"));
    let missing = bench.run(&[press("Close")]).await;
    assert!(missing
        .stopped
        .expect("reason")
        .contains("not in the window"));
    assert!(bench.control.desktop.injected().is_empty());
    assert!(bench.control.desktop.questions().is_empty());
}

#[tokio::test]
async fn the_kill_switch_and_a_replaced_element_stop_a_step() {
    let bench = Bench::new(vec![pressable("s1", "AXButton", "Save", 20.0, 20.0)]);
    let seen = bench.client.outline().await.expect("outline");
    let chosen = seen.elements[0].digest.clone();
    bench.control.desktop.set_snapshot(window(
        "Notes",
        vec![pressable("s1", "AXButton", "Delete all", 20.0, 20.0)],
    ));
    bench.yes(2);
    let report = bench
        .driver()
        .execute_on(
            ComputerStep {
                index: 0,
                intent: "test".into(),
                event: InputEvent::AxAction {
                    element_id: "s1".into(),
                    action: "AXPress".into(),
                },
                post: PostCondition::Unchecked,
                timeout_ms: 30,
            },
            Some(chosen),
        )
        .await;
    assert!(report.blocked.expect("reason").contains("no longer there"));
    bench.switch.engage("test");
    let stopped = bench
        .run(&[step(
            "AXButton",
            "Delete all",
            MacroAct::Press,
            MacroCheck::Changed,
        )])
        .await;
    assert!(!stopped.finished);
    assert!(bench.control.desktop.injected().is_empty());
}

#[tokio::test]
async fn pointing_shows_places_and_sends_no_event() {
    let bench = Bench::new(vec![element("t", "AXStaticText", "Total 40", 20.0, 20.0)]);
    let at = LogicalPoint { x: 80.0, y: 32.0 };
    bench.client.point_out(vec![at]).await.expect("pointed");
    let cues = bench.control.desktop.cues();
    assert_eq!(cues, [PointerCue::Show(at), PointerCue::Hide]);
    assert!(bench.control.desktop.injected().is_empty());
    assert!(bench.control.desktop.questions().is_empty());
}

#[tokio::test]
async fn an_outline_of_a_password_manager_is_refused() {
    let bench = Bench::new(Vec::new());
    let mut vault = window("Vault", vec![element("t", "AXStaticText", "x", 0.0, 0.0)]);
    vault.app_bundle_id = "org.keepassxc.keepassxc".into();
    bench.control.desktop.set_snapshot(vault);
    let refused = bench.client.outline().await.expect_err("refused");
    assert!(refused.to_string().contains("off limits"), "{refused}");
}
