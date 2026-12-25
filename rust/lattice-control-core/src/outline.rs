//! The controls of the window in front, without secrets and without pixels.
//!
//! An outline names what a step could aim at. It carries no authority: a step
//! that uses it is inspected, judged and approved again by the control process.

use lattice_harness_api::computer::{LogicalRect, UiElement, UiSnapshot};
use serde::{Deserialize, Serialize};

use crate::digest::framed_sha256;
use crate::layout::LayoutEpoch;
use crate::screen::{ScreenSlots, TextRegion, TextSource};

/// Most elements one outline names.
pub const MAX_ELEMENTS: usize = 400;
/// Most characters of one label.
const LABEL_CHARS: usize = 160;

const TEXT_ROLES: [&str; 4] = ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"];
const CONTAINERS: [&str; 9] = [
    "AXGroup",
    "AXToolbar",
    "AXSheet",
    "AXWindow",
    "AXTable",
    "AXList",
    "AXRow",
    "AXTabGroup",
    "AXForm",
];

/// The nearest named part of the window an element lies in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub role: String,
    pub label: String,
}

/// One control that is not secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeenElement {
    /// Number of the element in this outline.
    pub index: u32,
    pub id: String,
    pub role: String,
    pub label: String,
    pub within: Option<Part>,
    pub frame: LogicalRect,
    pub enabled: bool,
    pub focused: bool,
    pub actions: Vec<String>,
    /// Ties a later step to exactly this element.
    pub digest: String,
}

impl SeenElement {
    /// Whether text may be written into it.
    pub fn takes_text(&self) -> bool {
        TEXT_ROLES.contains(&self.role.as_str())
    }

    /// Whether it can be pressed without coordinates.
    pub fn can_be_pressed(&self) -> bool {
        self.actions.iter().any(|action| action == "AXPress")
    }
}

/// What is in front, in the order of the accessibility tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenOutline {
    pub app: String,
    pub title: String,
    /// Whether nothing was left out.
    pub complete: bool,
    pub surface_generation: u64,
    pub layout: LayoutEpoch,
    pub elements: Vec<SeenElement>,
}

/// Identity of an element inside its window.
pub fn element_digest(element: Option<&UiElement>) -> [u8; 32] {
    let part = |pick: fn(&UiElement) -> &str| element.map_or("", pick).as_bytes();
    framed_sha256(
        "lattice.element.v1",
        [part(|e| &e.id), part(|e| &e.role), part(|e| &e.label)],
    )
}

fn is_drawn(frame: LogicalRect) -> bool {
    [frame.x, frame.y, frame.width, frame.height]
        .iter()
        .all(|value| value.is_finite())
        && frame.width >= 1.0
        && frame.height >= 1.0
}

fn is_secret(element: &UiElement) -> bool {
    element.secure || element.role == "AXSecureTextField"
}

/// Labels of `elements` with every secret taken out, in the same order.
fn shown_labels(elements: &[&UiElement]) -> Vec<String> {
    let regions: Vec<TextRegion> = elements
        .iter()
        .map(|element| TextRegion {
            text: element.label.trim().to_string(),
            frame: element.frame,
            window: 0,
            source: TextSource::Accessibility,
            secure: is_secret(element),
        })
        .collect();
    ScreenSlots::scan(&regions)
        .slots()
        .iter()
        .map(|slot| slot.shown().chars().take(LABEL_CHARS).collect())
        .collect()
}

impl ScreenOutline {
    /// Names the ordinary elements of `snapshot`. Secret fields, elements
    /// without a place and plain values are left out.
    pub fn of(snapshot: &UiSnapshot, surface_generation: u64, layout: LayoutEpoch) -> Self {
        let all: Vec<&UiElement> = snapshot.elements.iter().collect();
        let labels = shown_labels(&all);
        let place = |id: &str| all.iter().position(|element| element.id == id);
        let mut parents = vec![None; all.len()];
        for (at, element) in all.iter().enumerate() {
            for child in element.children.iter().filter_map(|id| place(id)) {
                if let Some(parent) = parents.get_mut(child) {
                    *parent = Some(at);
                }
            }
        }
        let within = |at: usize| {
            let mut up = parents.get(at).copied().flatten();
            for _ in 0..all.len() {
                let parent = up?;
                let (role, label) = (&all[parent].role, &labels[parent]);
                if CONTAINERS.contains(&role.as_str()) && !label.is_empty() {
                    return Some(Part {
                        role: role.clone(),
                        label: label.clone(),
                    });
                }
                up = parents[parent];
            }
            None
        };
        let mut elements = Vec::new();
        let mut left_out = false;
        for (at, element) in all.iter().enumerate() {
            let useful = !labels[at].is_empty() || !element.actions.is_empty() || element.focused;
            if is_secret(element) || !is_drawn(element.frame) || !useful {
                continue;
            }
            if elements.len() == MAX_ELEMENTS {
                left_out = true;
                break;
            }
            elements.push(SeenElement {
                index: u32::try_from(elements.len()).unwrap_or(u32::MAX),
                id: element.id.clone(),
                role: element.role.clone(),
                label: labels[at].clone(),
                within: within(at),
                frame: element.frame,
                enabled: element.enabled,
                focused: element.focused,
                actions: element.actions.clone(),
                digest: crate::digest::hex(&element_digest(Some(element))),
            });
        }
        Self {
            app: snapshot.app_bundle_id.clone(),
            title: snapshot.window_title.clone(),
            complete: !snapshot.truncated && !left_out,
            surface_generation,
            layout,
            elements,
        }
    }

    pub fn element(&self, index: u32) -> Option<&SeenElement> {
        self.elements.iter().find(|element| element.index == index)
    }

    /// The smallest element at a place, as a click there would find it.
    pub fn at(&self, point: lattice_harness_api::computer::LogicalPoint) -> Option<&SeenElement> {
        let area = |element: &SeenElement| element.frame.width * element.frame.height;
        self.elements
            .iter()
            .filter(|element| element.frame.contains(point))
            .min_by(|a, b| area(a).total_cmp(&area(b)))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lattice_harness_api::computer::{DisplayInfo, LogicalPoint};

    pub(crate) fn element(id: &str, role: &str, label: &str, x: f64, y: f64) -> UiElement {
        UiElement {
            id: id.into(),
            role: role.into(),
            label: label.into(),
            value: Some("a value".into()),
            frame: LogicalRect {
                x,
                y,
                width: 80.0,
                height: 20.0,
            },
            enabled: true,
            focused: false,
            secure: false,
            actions: vec!["AXPress".into()],
            children: Vec::new(),
        }
    }

    pub(crate) fn snapshot(elements: Vec<UiElement>) -> UiSnapshot {
        let logical = LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 800.0,
        };
        UiSnapshot {
            app_bundle_id: "com.example.notes".into(),
            app_name: "Notes".into(),
            window_title: "Inbox".into(),
            elements,
            display: DisplayInfo {
                display_id: 1,
                scale_factor: 1.0,
                logical,
                pixel_width: 1000,
                pixel_height: 800,
            },
            captured_ms: 0,
            truncated: false,
        }
    }

    pub(crate) fn outline(elements: Vec<UiElement>) -> ScreenOutline {
        ScreenOutline::of(&snapshot(elements), 1, LayoutEpoch::default())
    }

    #[test]
    fn secrets_and_values_never_reach_an_outline() {
        let mut password = element("pw", "AXTextField", "Password", 0.0, 0.0);
        password.secure = true;
        let seen = outline(vec![
            password,
            element("new", "AXSecureTextField", "PIN", 0.0, 30.0),
            element("card", "AXStaticText", "4111 1111 1111 1111", 0.0, 60.0),
            element("ok", "AXButton", "OK", 0.0, 90.0),
        ]);
        let ids: Vec<&str> = seen.elements.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["card", "ok"]);
        let written = serde_json::to_string(&seen).expect("json");
        assert!(!written.contains("4111"), "{written}");
        assert!(!written.contains("a value"), "{written}");
        assert_eq!(seen.elements[1].index, 1);
    }

    #[test]
    fn an_element_knows_the_nearest_named_part_it_lies_in() {
        let mut dialog = element("dialog", "AXSheet", "Export", 0.0, 0.0);
        dialog.children = vec!["plain".into()];
        let mut plain = element("plain", "AXGroup", "", 0.0, 0.0);
        plain.children = vec!["ok".into()];
        let seen = outline(vec![
            dialog,
            plain,
            element("ok", "AXButton", "OK", 0.0, 90.0),
        ]);
        let ok = seen.elements.iter().find(|e| e.id == "ok").expect("ok");
        assert_eq!(
            ok.within,
            Some(Part {
                role: "AXSheet".into(),
                label: "Export".into()
            })
        );
    }

    #[test]
    fn a_cyclic_tree_ends() {
        let mut a = element("a", "AXGroup", "", 0.0, 0.0);
        a.children = vec!["b".into()];
        let mut b = element("b", "AXGroup", "", 0.0, 0.0);
        b.children = vec!["a".into()];
        assert!(outline(vec![a, b]).elements[0].within.is_none());
    }

    #[test]
    fn a_crowded_window_is_cut_and_says_so() {
        let many = (0..MAX_ELEMENTS + 5)
            .map(|n| {
                element(
                    &format!("e{n}"),
                    "AXButton",
                    &format!("B{n}"),
                    0.0,
                    n as f64,
                )
            })
            .collect();
        let seen = outline(many);
        assert_eq!(seen.elements.len(), MAX_ELEMENTS);
        assert!(!seen.complete);
    }

    #[test]
    fn the_smallest_element_at_a_place_is_found() {
        let mut big = element("big", "AXGroup", "All", 0.0, 0.0);
        big.frame.width = 500.0;
        big.frame.height = 500.0;
        let seen = outline(vec![big, element("ok", "AXButton", "OK", 10.0, 10.0)]);
        let hit = seen.at(LogicalPoint { x: 12.0, y: 12.0 }).expect("hit");
        assert_eq!(hit.id, "ok");
        assert!(seen.at(LogicalPoint { x: 900.0, y: 700.0 }).is_none());
    }
}
