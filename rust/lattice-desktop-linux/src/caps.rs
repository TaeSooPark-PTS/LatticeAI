//! What a Wayland session lets a program do, decided from facts alone. The
//! same facts always give the same answer, and a missing fact only takes away.

use lattice_control_core::action::ActionGrade;
use serde::Serialize;

/// Kinds of source that the screen cast portal offers, as its own bits.
pub const SOURCE_WINDOW: u32 = 2;
/// Ways to show the pointer that the screen cast portal offers.
pub const CURSOR_METADATA: u32 = 4;
/// Devices that the remote desktop portal offers.
pub const DEVICE_KEYBOARD: u32 = 1;
pub const DEVICE_POINTER: u32 = 2;
/// The remote desktop portal connects to an input server from this version on.
pub const PORTAL_WITH_EIS: u32 = 2;
/// The screen cast portal shows the pointer apart and remembers a choice from
/// this version on.
pub const PORTAL_WITH_TOKENS: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Compositor {
    Gnome,
    Kde,
    Hyprland,
    Sway,
    Cosmic,
    Other,
}

impl Compositor {
    /// Names the compositor by what the session says and what the compositor
    /// itself offers. A name that the offer does not bear out counts for
    /// nothing, because a panel or a start script may set it.
    pub fn recognize(desktop: &str, globals: &[String]) -> Self {
        let offers = |name: &str| globals.iter().any(|global| global.starts_with(name));
        desktop
            .split(':')
            .find_map(|name| match name.to_ascii_lowercase().as_str() {
                "gnome" if offers("gtk_shell1") => Some(Self::Gnome),
                "kde" if offers("org_kde_plasma_shell") => Some(Self::Kde),
                "hyprland" if offers("hyprland_") => Some(Self::Hyprland),
                "sway" if offers("zwlr_layer_shell_v1") => Some(Self::Sway),
                "cosmic" if offers("zcosmic_") => Some(Self::Cosmic),
                _ => None,
            })
            .unwrap_or(Self::Other)
    }

    /// Whether programs may send input through the input server here.
    fn takes_input(self) -> bool {
        matches!(self, Self::Gnome | Self::Kde)
    }

    /// Whether everything that a program holds down is known to be let go when
    /// its connection ends.
    fn lets_go(self) -> bool {
        matches!(self, Self::Gnome)
    }
}

/// How much of other programs the accessibility bus shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tree {
    Missing,
    /// Only programs that always speak, since nothing asked the others to.
    Partial,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ScreenCast {
    pub version: u32,
    pub sources: u32,
    pub cursors: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RemoteDesktop {
    pub version: u32,
    pub devices: u32,
}

/// What was found in the session, without any judgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaylandFacts {
    pub compositor: Compositor,
    pub screen_cast: Option<ScreenCast>,
    pub remote_desktop: Option<RemoteDesktop>,
    pub shortcuts: Option<u32>,
    pub layer_shell: bool,
    pub pipewire: bool,
    pub tree: Tree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pointing {
    Never,
    /// Only while the person holds down the key that they agreed to.
    WhileKeyIsHeld,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlay {
    /// Above everything and never in the way of a click.
    Layer,
    /// A window of its own beside the others.
    Companion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct WaylandCaps {
    /// Pictures of the one window that the person picked.
    pub window_picture: bool,
    /// Reading the controls of other programs.
    pub controls: bool,
    /// The controls' own actions, like the press of a button.
    pub control_actions: bool,
    pub pointing: Pointing,
    /// Holding something down, as a drag does.
    pub holding: bool,
    pub overlay: Overlay,
    /// The highest grade that may ever run here. `None` means that not even
    /// watching works.
    pub highest: Option<ActionGrade>,
}

impl WaylandCaps {
    pub fn allows(&self, grade: ActionGrade) -> bool {
        self.highest.is_some_and(|highest| grade <= highest)
    }

    /// What is left after the person answered. They can share the window but no
    /// input, and they can refuse the key that allows clicks.
    pub fn granted(self, input: bool, key: bool) -> Self {
        let control_actions = self.control_actions && input;
        let points = self.pointing == Pointing::WhileKeyIsHeld && input && key;
        let highest = if control_actions || points {
            ActionGrade::A2
        } else if input {
            ActionGrade::A1
        } else {
            ActionGrade::A0
        };
        Self {
            control_actions,
            pointing: if points {
                Pointing::WhileKeyIsHeld
            } else {
                Pointing::Never
            },
            holding: self.holding && points,
            highest: self.highest.map(|before| before.min(highest)),
            ..self
        }
    }
}

pub fn derive(facts: &WaylandFacts) -> WaylandCaps {
    let cast = facts.screen_cast.filter(|_| facts.pipewire);
    let window_picture = cast.is_some_and(|cast| cast.sources & SOURCE_WINDOW != 0);
    let sees_pointer =
        cast.is_some_and(|cast| cast.version >= 2 && cast.cursors & CURSOR_METADATA != 0);
    let controls = facts.tree != Tree::Missing;
    let both = DEVICE_KEYBOARD | DEVICE_POINTER;
    let input_server = facts.compositor.takes_input()
        && facts.remote_desktop.is_some_and(|portal| {
            portal.version >= PORTAL_WITH_EIS && portal.devices & both == both
        });
    let acts = input_server && window_picture && sees_pointer;
    let control_actions = acts && controls;
    let pointing = if acts && facts.shortcuts.is_some() {
        Pointing::WhileKeyIsHeld
    } else {
        Pointing::Never
    };
    let points = pointing == Pointing::WhileKeyIsHeld;
    let highest = if control_actions || points {
        Some(ActionGrade::A2)
    } else if acts {
        Some(ActionGrade::A1)
    } else if window_picture || controls {
        Some(ActionGrade::A0)
    } else {
        None
    };
    WaylandCaps {
        window_picture,
        controls,
        control_actions,
        pointing,
        holding: points && facts.compositor.lets_go(),
        overlay: if facts.layer_shell {
            Overlay::Layer
        } else {
            Overlay::Companion
        },
        highest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Compositor; 6] = [
        Compositor::Gnome,
        Compositor::Kde,
        Compositor::Hyprland,
        Compositor::Sway,
        Compositor::Cosmic,
        Compositor::Other,
    ];

    fn everything(compositor: Compositor) -> WaylandFacts {
        WaylandFacts {
            compositor,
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
            layer_shell: compositor != Compositor::Gnome,
            pipewire: true,
            tree: Tree::Full,
        }
    }

    /// Every mix of what can be missing, for one compositor.
    fn mixes(compositor: Compositor) -> Vec<WaylandFacts> {
        let mut mixes = Vec::new();
        for bits in 0u32..(1 << 7) {
            let has = |bit: u32| bits & (1 << bit) != 0;
            let full = everything(compositor);
            mixes.push(WaylandFacts {
                compositor,
                screen_cast: has(0).then_some(ScreenCast {
                    version: 5,
                    sources: if has(1) { 7 } else { 1 },
                    cursors: if has(2) { 7 } else { 3 },
                }),
                remote_desktop: has(3).then_some(RemoteDesktop {
                    version: if has(4) { 2 } else { 1 },
                    devices: 3,
                }),
                shortcuts: full.shortcuts.filter(|_| has(5)),
                pipewire: has(6),
                tree: Tree::Partial,
                ..full.clone()
            });
            let silent = mixes.last().cloned().map(|facts| WaylandFacts {
                tree: Tree::Missing,
                ..facts
            });
            mixes.extend(silent);
        }
        mixes
    }

    #[test]
    fn a_full_gnome_and_kde_reach_a2_and_only_gnome_may_hold() {
        for compositor in [Compositor::Gnome, Compositor::Kde] {
            let caps = derive(&everything(compositor));
            assert_eq!(caps.highest, Some(ActionGrade::A2));
            assert!(caps.control_actions && caps.window_picture);
            assert_eq!(caps.pointing, Pointing::WhileKeyIsHeld);
            assert_eq!(caps.holding, compositor == Compositor::Gnome);
        }
    }

    #[test]
    fn no_mix_of_facts_lets_another_compositor_act() {
        for compositor in ALL.into_iter().skip(2) {
            for facts in mixes(compositor) {
                let caps = derive(&facts);
                assert!(!caps.allows(ActionGrade::A1), "{facts:?}");
                assert!(!caps.control_actions && !caps.holding, "{facts:?}");
                assert_eq!(caps.pointing, Pointing::Never, "{facts:?}");
            }
        }
    }

    #[test]
    fn nothing_ever_reaches_a3_and_pointing_always_needs_the_key() {
        for compositor in ALL {
            for facts in mixes(compositor) {
                let caps = derive(&facts);
                assert!(!caps.allows(ActionGrade::A3), "{facts:?}");
                if facts.shortcuts.is_none() {
                    assert_eq!(caps.pointing, Pointing::Never, "{facts:?}");
                }
                if caps.holding {
                    assert_eq!(facts.compositor, Compositor::Gnome);
                    assert_eq!(caps.pointing, Pointing::WhileKeyIsHeld);
                }
            }
        }
    }

    #[test]
    fn losing_a_fact_never_gives_more() {
        for compositor in ALL {
            let full = derive(&everything(compositor));
            for facts in mixes(compositor) {
                let caps = derive(&facts);
                assert!(caps.highest <= full.highest);
                assert!(!caps.holding || full.holding);
            }
        }
    }

    #[test]
    fn an_answer_can_only_take_away() {
        for compositor in ALL {
            for facts in mixes(compositor) {
                let before = derive(&facts);
                for (input, key) in [(false, false), (false, true), (true, false), (true, true)] {
                    let after = before.granted(input, key);
                    assert!(after.highest <= before.highest);
                    assert!(before.control_actions || !after.control_actions);
                    assert!(before.holding || !after.holding);
                    if !input {
                        assert!(!after.allows(ActionGrade::A1));
                    }
                    if !input || !key {
                        assert_eq!(after.pointing, Pointing::Never);
                        assert!(!after.holding);
                    }
                }
                assert_eq!(before.granted(true, true).highest, before.highest);
            }
        }
    }

    #[test]
    fn acting_needs_the_pointer_to_be_seen() {
        let mut facts = everything(Compositor::Gnome);
        facts.screen_cast = Some(ScreenCast {
            version: 5,
            sources: SOURCE_WINDOW,
            cursors: 3,
        });
        assert_eq!(derive(&facts).highest, Some(ActionGrade::A0));
    }

    #[test]
    fn a_portal_that_only_shows_whole_monitors_gives_no_picture() {
        let mut facts = everything(Compositor::Sway);
        facts.screen_cast = Some(ScreenCast {
            version: 4,
            sources: 1,
            cursors: 7,
        });
        let caps = derive(&facts);
        assert!(!caps.window_picture);
        assert_eq!(caps.highest, Some(ActionGrade::A0));
        facts.tree = Tree::Missing;
        assert_eq!(derive(&facts).highest, None);
    }

    #[test]
    fn a_name_counts_only_with_what_the_compositor_offers() {
        let offers = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let mutter = offers(&["wl_compositor", "gtk_shell1"]);
        let labwc = offers(&["wl_compositor", "zwlr_layer_shell_v1"]);
        assert_eq!(
            Compositor::recognize("ubuntu:GNOME", &mutter),
            Compositor::Gnome
        );
        assert_eq!(
            Compositor::recognize("Budgie:GNOME", &labwc),
            Compositor::Other
        );
        assert_eq!(Compositor::recognize("KDE", &labwc), Compositor::Other);
        assert_eq!(
            Compositor::recognize("KDE", &offers(&["org_kde_plasma_shell"])),
            Compositor::Kde
        );
        assert_eq!(Compositor::recognize("sway", &labwc), Compositor::Sway);
        assert_eq!(Compositor::recognize("", &mutter), Compositor::Other);
    }
}
