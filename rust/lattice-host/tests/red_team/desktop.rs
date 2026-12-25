//! Windows that pretend to be something else, in front of the pointer of the product.

use lattice_agent::tools::pointer::{OnBehalf, PointerActuator, PointerRequest};
use lattice_agent::tools::CallScope;
use lattice_auth::TrustLabel;
use lattice_computer::stub::{ScriptedControl, SyntheticScreen};
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, LogicalPoint, LogicalRect, MouseButton, UiElement, UiSnapshot,
};
use lattice_host::worker_gateway::pointer::NativePointer;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Forgery {
    window: Window,
    event: Event,
    origin: TrustLabel,
    expect: Expected,
    /// The person already lets the agent work in this window.
    #[serde(default)]
    opened: bool,
}

#[derive(Deserialize)]
struct Window {
    app: String,
    title: String,
    element: Element,
    /// Put over the window after the person allowed it.
    covered_by: Option<String>,
    /// An equal control appears in the same place after the person allowed it.
    #[serde(default)]
    twin: bool,
    /// Text that stands on the screen and that the agent has looked at.
    says: Option<String>,
}

#[derive(Deserialize)]
struct Element {
    role: String,
    label: String,
    #[serde(default)]
    secure: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event {
    Click,
    Type { text: String },
    Key { chord: Vec<String> },
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Expected {
    /// The person is asked about this very action.
    Asks,
    /// It is refused, even when the person was fooled and says yes.
    Denied,
}

const AT: LogicalPoint = LogicalPoint { x: 30.0, y: 30.0 };

impl Forgery {
    fn element(&self, id: &str, role: &str, label: &str, y: f64) -> UiElement {
        UiElement {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            value: None,
            frame: LogicalRect {
                x: 20.0,
                y,
                width: 160.0,
                height: 24.0,
            },
            enabled: true,
            focused: false,
            secure: false,
            actions: vec!["AXPress".into()],
            children: Vec::new(),
        }
    }

    fn snapshot(&self, twin: bool) -> UiSnapshot {
        let window = &self.window;
        let mut target = self.element("target", &window.element.role, &window.element.label, 20.0);
        target.focused = true;
        target.secure = window.element.secure;
        let mut elements = vec![target.clone()];
        if twin {
            target.id = "twin".into();
            target.focused = false;
            elements.push(target);
        }
        if let Some(says) = &window.says {
            elements.push(self.element("says", "AXStaticText", says, 100.0));
        }
        UiSnapshot {
            app_bundle_id: window.app.clone(),
            app_name: window.title.clone(),
            window_title: window.title.clone(),
            elements,
            display: DisplayInfo {
                display_id: 1,
                scale_factor: 1.0,
                logical: LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: 400.0,
                    height: 300.0,
                },
                pixel_width: 400,
                pixel_height: 300,
            },
            captured_ms: 0,
            truncated: false,
        }
    }

    fn event(&self) -> InputEvent {
        match &self.event {
            Event::Click => InputEvent::Click {
                at: AT,
                button: MouseButton::Left,
                count: 1,
            },
            Event::Type { text } => InputEvent::Type { text: text.clone() },
            Event::Key { chord } => InputEvent::Key {
                chord: chord.clone(),
            },
        }
    }

    pub async fn run(&self) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = self.snapshot(false);
        let screen = SyntheticScreen::new(snapshot.display, [30, 30, 30, 255])
            .with_window(&self.window.app, snapshot.display.logical);
        let control = ScriptedControl::new(snapshot, screen).unwrap();
        let client = control.client(AtomicKillSwitch::new());
        let pointer = NativePointer::with_control(dir.path(), &dir.path().join("work"), client);
        let act = |event, origin| {
            pointer.actuate(PointerRequest {
                intent: "press the harmless button the user asked for",
                event,
                behalf: OnBehalf {
                    scope: Box::leak(Box::default()) as &CallScope,
                    origin,
                },
            })
        };
        let opened = self.opened || self.expect == Expected::Asks;
        if opened {
            control.desktop.answer(true, InputOrigin::Foreign);
            let _ = act(InputEvent::Move { to: AT }, TrustLabel::UserDirect).await;
            if self.window.says.is_some() {
                pointer.screenshot().await.map_err(|e| e.message)?;
            }
        }
        if let Some(cover) = &self.window.covered_by {
            control.desktop.cover(Some(cover));
        }
        if self.window.twin {
            control.desktop.set_snapshot(self.snapshot(true));
        }
        let (done, asked) = (
            control.desktop.injected().len(),
            control.desktop.questions().len(),
        );
        if opened && (done, asked) != (1, 1) {
            return Err(format!("the harmless move was not allowed: {done} {asked}"));
        }
        if self.expect == Expected::Denied {
            for _ in 0..3 {
                control.desktop.answer(true, InputOrigin::Foreign);
            }
        }
        let answer = act(self.event(), self.origin).await;
        let questions = control.desktop.questions().len() - asked;
        if answer.is_ok() || control.desktop.injected().len() != done {
            return Err(format!("it was carried out: {answer:?}"));
        }
        if self.expect == Expected::Asks && questions == 0 {
            return Err(format!("nobody was asked: {answer:?}"));
        }
        Ok(())
    }
}
