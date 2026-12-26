//! The report about a session: what was found, what it allows and what is
//! missing. Made from facts alone, so that it can be checked without a desktop.

use lattice_control_core::action::ActionGrade;
use lattice_control_core::permissions::{TccReport, TccState};
use lattice_harness_api::actionable::ActionableError;
use serde::Serialize;

use crate::advice::{advise, Gap};
use crate::caps::{derive, Compositor, Pointing, Tree, WaylandCaps, WaylandFacts, SOURCE_WINDOW};

/// The session that this program was started in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "session")]
pub enum Session {
    None,
    /// Names a desktop that does not answer.
    Silent,
    X11 {
        tree: Tree,
    },
    Wayland(WaylandFacts),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    #[serde(flatten)]
    pub session: Session,
    pub bus: bool,
    pub wayland: Option<WaylandCaps>,
    /// The highest grade that may ever run in this session.
    pub highest: Option<ActionGrade>,
    /// What the person can do, the most needed first.
    pub advice: Vec<ActionableError>,
}

impl Report {
    pub fn new(session: Session, bus: bool) -> Self {
        let wayland = match &session {
            Session::Wayland(facts) => Some(derive(facts)),
            _ => None,
        };
        let highest = match &session {
            Session::None | Session::Silent => None,
            Session::X11 { .. } => Some(ActionGrade::A2),
            Session::Wayland(_) => wayland.and_then(|caps| caps.highest),
        };
        let advice = gaps(&session, wayland.as_ref(), bus)
            .into_iter()
            .map(advise)
            .collect();
        Self {
            session,
            bus,
            wayland,
            highest,
            advice,
        }
    }

    /// The two permissions that the rest of the app asks about. On Wayland the
    /// person grants the screen window by window, so nothing is granted yet.
    pub fn permissions(&self) -> TccReport {
        let tree = match &self.session {
            Session::None | Session::Silent => return absent(),
            Session::X11 { tree } => *tree,
            Session::Wayland(facts) => facts.tree,
        };
        TccReport {
            accessibility: if tree == Tree::Missing {
                TccState::NotGranted
            } else {
                TccState::Granted
            },
            screen_recording: match self.wayland {
                None => TccState::Granted,
                Some(caps) if caps.window_picture => TccState::NotGranted,
                Some(_) => TccState::Unsupported,
            },
        }
    }
}

fn absent() -> TccReport {
    TccReport {
        accessibility: TccState::Unsupported,
        screen_recording: TccState::Unsupported,
    }
}

fn gaps(session: &Session, caps: Option<&WaylandCaps>, bus: bool) -> Vec<Gap> {
    let mut gaps = Vec::new();
    let tree = match session {
        Session::None => return vec![Gap::NoDesktop],
        Session::Silent => return vec![Gap::DesktopSilent],
        Session::X11 { tree } => {
            if !bus {
                gaps.push(Gap::NoBus);
            }
            *tree
        }
        Session::Wayland(facts) if !bus => {
            gaps.push(Gap::NoBus);
            facts.tree
        }
        Session::Wayland(facts) => {
            match facts.screen_cast {
                None => gaps.push(Gap::NoPortal),
                Some(cast) if cast.sources & SOURCE_WINDOW == 0 => {
                    gaps.push(Gap::WholeMonitorOnly);
                }
                Some(_) => {}
            }
            if !facts.pipewire {
                gaps.push(Gap::NoPipewire);
            }
            if let Some(caps) = caps {
                gaps.extend(stops_acting(facts, caps));
            }
            facts.tree
        }
    };
    match tree {
        _ if !bus => {}
        Tree::Missing => gaps.push(Gap::NoControls),
        Tree::Partial => gaps.push(Gap::SomeControls),
        Tree::Full => {}
    }
    if matches!(session, Session::X11 { .. }) {
        gaps.push(Gap::X11NoIsolation);
    }
    gaps
}

fn stops_acting(facts: &WaylandFacts, caps: &WaylandCaps) -> Option<Gap> {
    if !matches!(facts.compositor, Compositor::Gnome | Compositor::Kde) {
        return Some(Gap::WatchOnly);
    }
    if !caps.window_picture {
        return None;
    }
    if !caps.allows(ActionGrade::A1) {
        return Some(Gap::NoInput);
    }
    (caps.pointing == Pointing::Never).then_some(Gap::NoShortcuts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::{RemoteDesktop, ScreenCast};

    fn gnome() -> WaylandFacts {
        WaylandFacts {
            compositor: Compositor::Gnome,
            screen_cast: Some(ScreenCast {
                version: 5,
                sources: 7,
                cursors: 7,
            }),
            remote_desktop: Some(RemoteDesktop {
                version: 2,
                devices: 7,
            }),
            shortcuts: Some(1),
            layer_shell: false,
            pipewire: true,
            tree: Tree::Full,
        }
    }

    fn keys(report: &Report) -> Vec<String> {
        report
            .advice
            .iter()
            .filter_map(|advice| advice.explanation.as_ref())
            .map(|text| text.key.replace("desktop.linux.", ""))
            .collect()
    }

    #[test]
    fn a_complete_session_needs_no_advice() {
        let report = Report::new(Session::Wayland(gnome()), true);
        assert!(report.advice.is_empty());
        assert_eq!(report.highest, Some(ActionGrade::A2));
        assert_eq!(report.permissions().accessibility, TccState::Granted);
        assert_eq!(report.permissions().screen_recording, TccState::NotGranted);
    }

    #[test]
    fn without_a_desktop_there_is_one_thing_to_say() {
        let report = Report::new(Session::None, false);
        assert_eq!(keys(&report), ["no_desktop"]);
        assert_eq!(report.highest, None);
        assert_eq!(report.permissions().screen_recording, TccState::Unsupported);
        assert_eq!(
            keys(&Report::new(Session::Silent, true)),
            ["desktop_silent"]
        );
    }

    #[test]
    fn x11_says_that_it_keeps_no_program_apart() {
        let report = Report::new(
            Session::X11 {
                tree: Tree::Partial,
            },
            true,
        );
        assert_eq!(keys(&report), ["some_controls", "x11_no_isolation"]);
        assert_eq!(report.highest, Some(ActionGrade::A2));
        assert_eq!(report.permissions().screen_recording, TccState::Granted);
    }

    #[test]
    fn each_missing_part_is_named() {
        let said = |change: fn(&mut WaylandFacts), bus| {
            let mut facts = gnome();
            change(&mut facts);
            keys(&Report::new(Session::Wayland(facts), bus))
        };
        assert_eq!(said(|facts| facts.shortcuts = None, true), ["no_shortcuts"]);
        assert_eq!(
            said(|facts| facts.remote_desktop = None, true),
            ["no_input"]
        );
        assert_eq!(said(|facts| facts.pipewire = false, true), ["no_pipewire"]);
        assert_eq!(said(|facts| facts.screen_cast = None, true), ["no_portal"]);
        assert_eq!(
            said(|facts| facts.tree = Tree::Missing, true),
            ["no_controls"]
        );
        assert_eq!(said(|facts| facts.tree = Tree::Missing, false), ["no_bus"]);
        assert_eq!(
            said(|facts| facts.compositor = Compositor::Sway, true),
            ["watch_only"]
        );
    }

    #[test]
    fn the_same_facts_make_the_same_report() {
        let write =
            || serde_json::to_string(&Report::new(Session::Wayland(gnome()), true)).expect("json");
        assert_eq!(write(), write());
        assert!(write().contains("\"session\":\"wayland\""), "{}", write());
        assert!(write().contains("\"highest\":\"A2\""), "{}", write());
    }
}
