use serde::{Deserialize, Serialize};

/// Where a piece of context came from, from most to least trusted.
///
/// Labels only move down the lattice: combining content keeps the least trusted origin.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TrustLabel {
    UserDirect,
    VerifiedLocal,
    LocalDocument,
    ScreenPixels,
    WebContent,
    #[default]
    UntrustedPlugin,
}

impl TrustLabel {
    pub const ALL: [Self; 6] = [
        Self::UserDirect,
        Self::VerifiedLocal,
        Self::LocalDocument,
        Self::ScreenPixels,
        Self::WebContent,
        Self::UntrustedPlugin,
    ];

    /// Label of content derived from both inputs.
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        self.max(other)
    }

    /// Label of content derived from every input, or `None` when there are no inputs.
    pub fn join_all(labels: impl IntoIterator<Item = Self>) -> Option<Self> {
        labels.into_iter().reduce(Self::join)
    }

    /// Only what the user typed directly may approve or widen an action.
    pub fn can_grant_authority(self) -> bool {
        self == Self::UserDirect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_is_a_lattice_join_and_never_raises_trust() {
        for a in TrustLabel::ALL {
            assert_eq!(a.join(a), a);
            for b in TrustLabel::ALL {
                assert_eq!(a.join(b), b.join(a));
                assert!(a.join(b) >= a && a.join(b) >= b);
                for c in TrustLabel::ALL {
                    assert_eq!(a.join(b).join(c), a.join(b.join(c)));
                }
            }
        }
        assert_eq!(TrustLabel::join_all([]), None);
    }

    #[test]
    fn any_tainted_input_removes_authority() {
        for label in TrustLabel::ALL {
            assert_eq!(label.can_grant_authority(), label == TrustLabel::UserDirect);
            assert_eq!(
                TrustLabel::UserDirect.join(label).can_grant_authority(),
                label == TrustLabel::UserDirect
            );
        }
        assert!(!TrustLabel::default().can_grant_authority());
    }

    #[test]
    fn labels_have_stable_names() {
        assert_eq!(
            serde_json::to_string(&TrustLabel::ScreenPixels).unwrap(),
            "\"screen_pixels\""
        );
    }
}
