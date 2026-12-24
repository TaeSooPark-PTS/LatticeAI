//! Turns one input event into an action the lease can judge.

use lattice_control_core::action::{
    ActionSet, DataSource, Effect, EffectEvidence, EffectSet, FlowEdgeV2, Mechanism,
    PreparedAction, SinkKind,
};
use lattice_control_core::digest::framed_sha256;
use lattice_control_core::port::FrontWindow;
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::SurfacePin;
use lattice_harness_api::computer::{InputEvent, LogicalPoint, UiElement, UiSnapshot};
use lattice_harness_api::security::SensitiveSurface;

const TEXT_ROLES: [&str; 4] = ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"];
const LOCAL_ROLES: [&str; 10] = [
    "AXCheckBox",
    "AXRadioButton",
    "AXTab",
    "AXDisclosureTriangle",
    "AXPopUpButton",
    "AXMenuButton",
    "AXScrollArea",
    "AXScrollBar",
    "AXStaticText",
    "AXSlider",
];
const NAVIGATION_KEYS: [&str; 10] = [
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "escape", "tab",
];

/// The places an event touches.
pub fn points(event: &InputEvent) -> Vec<LogicalPoint> {
    match event {
        InputEvent::Click { at, .. }
        | InputEvent::Scroll { at, .. }
        | InputEvent::Move { to: at } => vec![*at],
        InputEvent::Drag { from, to } => vec![*from, *to],
        InputEvent::Type { .. } | InputEvent::Key { .. } | InputEvent::AxAction { .. } => {
            Vec::new()
        }
    }
}

fn area(element: &UiElement) -> f64 {
    element.frame.width * element.frame.height
}

/// The element an event is meant for and how many would fit equally well.
pub fn grounded<'a>(
    event: &InputEvent,
    snapshot: &'a UiSnapshot,
    focused: Option<&'a UiElement>,
) -> (Option<&'a UiElement>, u32) {
    match event {
        InputEvent::Type { .. } | InputEvent::Key { .. } => (focused, 1),
        InputEvent::AxAction { element_id, .. } => {
            let mut matching = snapshot.elements.iter().filter(|e| &e.id == element_id);
            let first = matching.next();
            (first, u32::from(first.is_some()) + matching.count() as u32)
        }
        _ => {
            let Some(at) = points(event).first().copied() else {
                return (None, 0);
            };
            let hit = snapshot
                .elements
                .iter()
                .filter(|e| e.frame.contains(at))
                .min_by(|a, b| area(a).total_cmp(&area(b)));
            let equal = hit.map_or(1, |best| {
                snapshot
                    .elements
                    .iter()
                    .filter(|e| {
                        e.frame.contains(at)
                            && area(e) <= area(best)
                            && !e.actions.is_empty()
                            && !best.actions.is_empty()
                            && e.id != best.id
                            && !best.children.contains(&e.id)
                            && !e.children.contains(&best.id)
                    })
                    .count() as u32
                    + 1
            });
            (hit, equal)
        }
    }
}

/// A secret surface the event would touch.
pub fn sensitive_target(
    event: &InputEvent,
    snapshot: &UiSnapshot,
    focused: Option<&UiElement>,
) -> Option<SensitiveSurface> {
    let secret = match event {
        InputEvent::Type { .. } | InputEvent::Key { .. } => focused.is_none_or(|e| e.secure),
        InputEvent::AxAction { element_id, .. } => snapshot
            .elements
            .iter()
            .find(|e| &e.id == element_id)
            .is_none_or(|e| e.secure),
        _ => points(event).iter().any(|at| {
            snapshot
                .elements
                .iter()
                .any(|e| e.secure && e.frame.contains(*at))
        }),
    };
    secret.then_some(SensitiveSurface::SecureTextField)
}

/// Identity of an element inside its window.
pub fn element_digest(element: Option<&UiElement>) -> [u8; 32] {
    let part = |pick: fn(&UiElement) -> &str| element.map_or("", pick).as_bytes();
    framed_sha256(
        "lattice.element.v1",
        [part(|e| &e.id), part(|e| &e.role), part(|e| &e.label)],
    )
}

fn is_navigation(chord: &[String]) -> bool {
    let mut keys = chord.iter().map(|key| key.to_ascii_lowercase());
    let plain = |key: String| key == "shift" || NAVIGATION_KEYS.contains(&key.as_str());
    !chord.is_empty() && keys.all(plain)
}

fn effect_of(event: &InputEvent, element: Option<&UiElement>) -> (EffectSet, EffectEvidence) {
    let claim = (EffectSet::EMPTY, EffectEvidence::ModelClaim);
    let role = element.map_or("", |e| e.role.as_str());
    let proven = |effect: Effect| {
        (
            EffectSet::EMPTY.with(effect),
            EffectEvidence::AccessibilityRole {
                role: role.to_string(),
            },
        )
    };
    match event {
        InputEvent::Move { .. } | InputEvent::Scroll { .. } => proven(Effect::LocalUi),
        InputEvent::Click { count: 1, .. } | InputEvent::AxAction { .. }
            if LOCAL_ROLES.contains(&role) || TEXT_ROLES.contains(&role) =>
        {
            proven(Effect::LocalUi)
        }
        InputEvent::Type { .. } if TEXT_ROLES.contains(&role) => proven(Effect::LocalDraft),
        InputEvent::Key { chord } if is_navigation(chord) && !role.is_empty() => {
            proven(Effect::LocalUi)
        }
        _ => claim,
    }
}

fn mechanism_of(event: &InputEvent) -> Mechanism {
    match event {
        InputEvent::Move { .. } => Mechanism::Hover,
        InputEvent::Scroll { .. } => Mechanism::Scroll,
        InputEvent::AxAction { .. } => Mechanism::Activate,
        InputEvent::Click { .. } => Mechanism::CoordinateClick,
        InputEvent::Type { .. } => Mechanism::SetText,
        InputEvent::Key { .. } => Mechanism::KeyChord,
        InputEvent::Drag { .. } => Mechanism::Drag,
    }
}

/// Describes `event` on `element`. The effect comes from the element's role
/// and never from what the model says the event is for.
pub fn prepare(
    event: &InputEvent,
    element: Option<&UiElement>,
    front: &FrontWindow,
    host: HostClass,
    source: &DataSource,
    protected_surface: bool,
) -> PreparedAction {
    let (effects, evidence) = effect_of(event, element);
    let flow = matches!(event, InputEvent::Type { .. }).then(|| FlowEdgeV2 {
        from: source.clone(),
        to: match element {
            Some(e) if e.role == "AXSearchField" => SinkKind::Search,
            Some(e) if e.role == "AXTextArea" => SinkKind::LocalDraft,
            other => SinkKind::FormField {
                name: other.map_or_else(String::new, |e| e.label.clone()),
            },
        },
    });
    PreparedAction {
        surface: SurfacePin::Native {
            process: front.process.clone(),
            window: front.window,
            element: element_digest(element),
        },
        mechanism: mechanism_of(event),
        event: Some(event.clone()),
        effects,
        evidence,
        flow,
        host,
        protected_surface,
    }
}

/// The mechanisms a new envelope starts with besides the one being asked for.
pub const HARMLESS: ActionSet = ActionSet::EMPTY
    .with(Mechanism::Observe)
    .with(Mechanism::Hover)
    .with(Mechanism::Scroll)
    .with(Mechanism::Focus);

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::action::ActionGrade;
    use lattice_control_core::target::ProcessIdentity;
    use lattice_harness_api::computer::{DisplayInfo, LogicalRect, MouseButton};

    fn element(id: &str, role: &str, size: f64) -> UiElement {
        UiElement {
            id: id.into(),
            role: role.into(),
            label: id.into(),
            value: None,
            frame: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: size,
                height: size,
            },
            enabled: true,
            focused: false,
            secure: false,
            actions: vec!["AXPress".into()],
            children: Vec::new(),
        }
    }

    fn grade(event: &InputEvent, role: &str) -> ActionGrade {
        let front = FrontWindow {
            app: "app".into(),
            process: ProcessIdentity {
                pid: 1,
                started: 1,
                signature: String::new(),
            },
            window: 1,
        };
        let element = element("e", role, 10.0);
        prepare(
            event,
            Some(&element),
            &front,
            HostClass::Ordinary,
            &DataSource::UserDirect,
            false,
        )
        .grade()
    }

    #[test]
    fn a_button_needs_a_person_and_a_checkbox_does_not() {
        let click = InputEvent::Click {
            at: LogicalPoint { x: 1.0, y: 1.0 },
            button: MouseButton::Left,
            count: 1,
        };
        assert_eq!(grade(&click, "AXButton"), ActionGrade::A4);
        assert_eq!(grade(&click, "AXLink"), ActionGrade::A4);
        assert_eq!(grade(&click, "AXCheckBox"), ActionGrade::A2);
        assert_eq!(grade(&click, "AXTextField"), ActionGrade::A2);
    }

    #[test]
    fn only_plain_navigation_keys_are_local() {
        let key = |keys: &[&str]| InputEvent::Key {
            chord: keys.iter().map(|k| (*k).to_string()).collect(),
        };
        assert_eq!(grade(&key(&["down"]), "AXList"), ActionGrade::A2);
        assert_eq!(grade(&key(&["cmd", "s"]), "AXList"), ActionGrade::A4);
        assert_eq!(grade(&key(&["return"]), "AXList"), ActionGrade::A4);
        assert_eq!(grade(&key(&[]), "AXList"), ActionGrade::A4);
    }

    #[test]
    fn the_smallest_element_wins_and_equal_rivals_are_counted() {
        let click = InputEvent::Move {
            to: LogicalPoint { x: 1.0, y: 1.0 },
        };
        let mut snapshot = UiSnapshot {
            app_bundle_id: "a".into(),
            app_name: "a".into(),
            window_title: String::new(),
            elements: vec![
                element("big", "AXGroup", 50.0),
                element("a", "AXButton", 9.0),
            ],
            display: DisplayInfo {
                display_id: 1,
                scale_factor: 1.0,
                logical: LogicalRect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                pixel_width: 100,
                pixel_height: 100,
            },
            captured_ms: 0,
            truncated: false,
        };
        let (hit, rivals) = grounded(&click, &snapshot, None);
        assert_eq!((hit.map(|e| e.id.as_str()), rivals), (Some("a"), 1));
        snapshot.elements.push(element("b", "AXButton", 9.0));
        assert_eq!(grounded(&click, &snapshot, None).1, 2);
        snapshot.elements.clear();
        assert_eq!(grounded(&click, &snapshot, None), (None, 1));
    }
}
