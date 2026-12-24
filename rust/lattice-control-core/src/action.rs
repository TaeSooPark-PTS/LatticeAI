//! Actions, their effects and the grade that decides who may approve them.

use lattice_harness_api::computer::InputEvent;
use serde::{Deserialize, Serialize};

use crate::digest::framed_sha256;
use crate::sink::HostClass;
use crate::target::SurfacePin;

/// How strictly an action is approved, from watching to always refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ActionGrade {
    /// Reading the screen.
    A0,
    /// Navigation that changes no value.
    A1,
    /// A local activation whose effect is proven.
    A2,
    /// Filling a local draft from an approved source.
    A3,
    /// Anything that leaves the draft, confirmed one by one.
    A4,
    /// Never performed.
    A5,
}

macro_rules! bit_set {
    ($(#[$meta:meta])* $set:ident of $item:ident { $($name:ident = $bit:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $item { $($name),+ }

        impl $item {
            const fn bit(self) -> u32 {
                match self { $(Self::$name => 1 << $bit),+ }
            }
        }

        $(#[$meta])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $set(u32);

        impl $set {
            pub const EMPTY: Self = Self(0);

            pub const fn with(self, item: $item) -> Self {
                Self(self.0 | item.bit())
            }

            pub const fn contains(self, item: $item) -> bool {
                self.0 & item.bit() != 0
            }

            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            pub const fn is_subset(self, other: Self) -> bool {
                self.0 & !other.0 == 0
            }

            pub const fn intersects(self, other: Self) -> bool {
                self.0 & other.0 != 0
            }

            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            pub const fn bits(self) -> u32 {
                self.0
            }
        }

        impl FromIterator<$item> for $set {
            fn from_iter<I: IntoIterator<Item = $item>>(items: I) -> Self {
                items.into_iter().fold(Self::EMPTY, Self::with)
            }
        }
    };
}

bit_set! {
    /// Ways of acting that a lease allows.
    ActionSet of Mechanism {
        Observe = 0,
        Hover = 1,
        Scroll = 2,
        Focus = 3,
        Activate = 4,
        CoordinateClick = 5,
        SetText = 6,
        KeyChord = 7,
        Drag = 8,
    }
}

bit_set! {
    /// Consequences that a lease allows.
    EffectSet of Effect {
        None = 0,
        LocalUi = 1,
        LocalDraft = 2,
        Search = 3,
        Send = 4,
        Pay = 5,
        Delete = 6,
        Publish = 7,
        SignIn = 8,
        OpenExternal = 9,
        ModifyFile = 10,
        MoveFile = 11,
        DeviceOpen = 12,
    }
}

pub(crate) const COMMIT_EFFECTS: EffectSet = EffectSet::EMPTY
    .with(Effect::Send)
    .with(Effect::Pay)
    .with(Effect::Delete)
    .with(Effect::Publish)
    .with(Effect::SignIn)
    .with(Effect::OpenExternal)
    .with(Effect::ModifyFile)
    .with(Effect::MoveFile)
    .with(Effect::DeviceOpen);

/// Who vouches for the declared effects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EffectEvidence {
    /// A reviewed description of this control in this application.
    AppPack { id: String },
    /// The page's own form semantics, read by the browser adapter.
    DomAdapter { document_id: String },
    /// The platform's accessibility role implies no consequence.
    AccessibilityRole { role: String },
    /// Only the model says so, which counts as no evidence.
    ModelClaim,
}

impl EffectEvidence {
    pub fn is_proof(&self) -> bool {
        !matches!(self, Self::ModelClaim)
    }
}

/// Where the data of an action came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DataSource {
    UserDirect,
    DocumentRevision { id: String, revision: u64 },
    Evidence { id: String },
    ScreenRegion { window: u64 },
}

/// Where the data of an action goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SinkKind {
    Search,
    LocalDraft,
    FormField { name: String },
}

/// One approved path from a source to a sink.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FlowEdgeV2 {
    pub from: DataSource,
    pub to: SinkKind,
}

/// A fully specified action, ready to be judged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedAction {
    pub surface: SurfacePin,
    pub mechanism: Mechanism,
    pub event: Option<InputEvent>,
    pub effects: EffectSet,
    pub evidence: EffectEvidence,
    pub flow: Option<FlowEdgeV2>,
    pub host: HostClass,
    pub protected_surface: bool,
}

fn submits(chord: &[String]) -> bool {
    chord
        .iter()
        .any(|key| matches!(key.to_ascii_lowercase().as_str(), "return" | "enter"))
}

impl PreparedAction {
    /// Digest that ties a permit to exactly this action.
    pub fn digest(&self) -> Result<[u8; 32], serde_json::Error> {
        let encoded = serde_json::to_vec(self)?;
        Ok(framed_sha256("lattice.action.v2", [encoded.as_slice()]))
    }

    /// Whether the event matches the declared mechanism.
    pub fn is_consistent(&self) -> bool {
        match (&self.event, self.mechanism) {
            (None, Mechanism::Observe) => true,
            (Some(event), mechanism) => matches!(
                (event, mechanism),
                (InputEvent::Move { .. }, Mechanism::Hover)
                    | (InputEvent::Scroll { .. }, Mechanism::Scroll)
                    | (
                        InputEvent::AxAction { .. },
                        Mechanism::Activate | Mechanism::Focus
                    )
                    | (InputEvent::Click { .. }, Mechanism::CoordinateClick)
                    | (InputEvent::Type { .. }, Mechanism::SetText)
                    | (InputEvent::Key { .. }, Mechanism::KeyChord)
                    | (InputEvent::Drag { .. }, Mechanism::Drag)
            ),
            (None, _) => false,
        }
    }

    fn uses_keys(&self) -> bool {
        matches!(
            self.event,
            Some(InputEvent::Type { .. } | InputEvent::Key { .. })
        )
    }

    /// Characters this action would type.
    pub fn typed_chars(&self) -> u32 {
        match &self.event {
            Some(InputEvent::Type { text }) => {
                u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
            }
            _ => 0,
        }
    }

    /// The approval this action needs. Missing evidence raises the grade.
    pub fn grade(&self) -> ActionGrade {
        if self.mechanism == Mechanism::Observe {
            return ActionGrade::A0;
        }
        if self.protected_surface || (self.uses_keys() && self.host.refuses_keys()) {
            return ActionGrade::A5;
        }
        let submit_key = matches!(&self.event, Some(InputEvent::Key { chord }) if submits(chord));
        if self.effects.intersects(COMMIT_EFFECTS) || submit_key {
            return ActionGrade::A4;
        }
        if matches!(
            self.mechanism,
            Mechanism::Hover | Mechanism::Scroll | Mechanism::Focus
        ) {
            return ActionGrade::A1;
        }
        if !self.evidence.is_proof()
            || self.effects.is_empty()
            || self.host == HostClass::OpaqueRemote
        {
            return ActionGrade::A4;
        }
        match &self.flow {
            Some(edge) if edge.from != DataSource::UserDirect => ActionGrade::A3,
            Some(FlowEdgeV2 {
                to: SinkKind::FormField { .. },
                ..
            }) => ActionGrade::A3,
            _ => ActionGrade::A2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::ProcessIdentity;

    fn action(event: InputEvent, mechanism: Mechanism) -> PreparedAction {
        PreparedAction {
            surface: SurfacePin::Native {
                process: ProcessIdentity {
                    pid: 1,
                    started: 1,
                    signature: "a".into(),
                },
                window: 1,
                element: [0; 32],
            },
            mechanism,
            event: Some(event),
            effects: EffectSet::EMPTY.with(Effect::LocalUi),
            evidence: EffectEvidence::AppPack { id: "notes".into() },
            flow: None,
            host: HostClass::Ordinary,
            protected_surface: false,
        }
    }

    fn press() -> InputEvent {
        InputEvent::AxAction {
            element_id: "e".into(),
            action: "AXPress".into(),
        }
    }

    #[test]
    fn a_model_claim_cannot_lower_the_grade() {
        let proven = action(press(), Mechanism::Activate);
        assert_eq!(proven.grade(), ActionGrade::A2);
        let claimed = PreparedAction {
            evidence: EffectEvidence::ModelClaim,
            ..proven.clone()
        };
        assert_eq!(claimed.grade(), ActionGrade::A4);
        let undeclared = PreparedAction {
            effects: EffectSet::EMPTY,
            ..proven
        };
        assert_eq!(undeclared.grade(), ActionGrade::A4);
    }

    #[test]
    fn return_and_every_commit_effect_need_a_person() {
        let enter = action(
            InputEvent::Key {
                chord: vec!["Return".into()],
            },
            Mechanism::KeyChord,
        );
        assert_eq!(enter.grade(), ActionGrade::A4);
        for effect in [Effect::Send, Effect::Pay, Effect::Delete, Effect::MoveFile] {
            let commit = PreparedAction {
                effects: EffectSet::EMPTY.with(effect),
                ..action(press(), Mechanism::Activate)
            };
            assert_eq!(commit.grade(), ActionGrade::A4, "{effect:?}");
        }
    }

    #[test]
    fn typing_into_a_terminal_host_or_a_protected_surface_is_always_refused() {
        let text = action(InputEvent::Type { text: "ls".into() }, Mechanism::SetText);
        for host in [
            HostClass::HostsPty,
            HostClass::ExecSurface,
            HostClass::OpaqueRemote,
            HostClass::Unknown,
        ] {
            let typed = PreparedAction {
                host,
                ..text.clone()
            };
            assert_eq!(typed.grade(), ActionGrade::A5, "{host:?}");
        }
        let protected = PreparedAction {
            protected_surface: true,
            ..action(press(), Mechanism::Activate)
        };
        assert_eq!(protected.grade(), ActionGrade::A5);
    }

    #[test]
    fn filling_a_form_from_a_document_is_graded_above_typing_a_search() {
        let mut typed = action(InputEvent::Type { text: "x".into() }, Mechanism::SetText);
        typed.effects = EffectSet::EMPTY.with(Effect::LocalDraft);
        typed.flow = Some(FlowEdgeV2 {
            from: DataSource::UserDirect,
            to: SinkKind::Search,
        });
        assert_eq!(typed.grade(), ActionGrade::A2);
        typed.flow = Some(FlowEdgeV2 {
            from: DataSource::DocumentRevision {
                id: "d".into(),
                revision: 1,
            },
            to: SinkKind::LocalDraft,
        });
        assert_eq!(typed.grade(), ActionGrade::A3);
    }

    #[test]
    fn the_digest_covers_the_event_and_the_surface() {
        let one = action(press(), Mechanism::Activate);
        let mut two = one.clone();
        two.event = Some(InputEvent::AxAction {
            element_id: "e2".into(),
            action: "AXPress".into(),
        });
        assert_ne!(one.digest().unwrap(), two.digest().unwrap());
        assert!(one.is_consistent());
        two.mechanism = Mechanism::SetText;
        assert!(!two.is_consistent());
    }
}
