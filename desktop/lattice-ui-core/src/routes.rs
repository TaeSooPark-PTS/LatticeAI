//! The screens, under the names that Web Studio uses in its addresses.

use serde::{Deserialize, Serialize};

use crate::i18n::Text;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    #[default]
    Brain,
    Capture,
    Memory,
    Chronicle,
    Review,
    Models,
    Settings,
    Workflows,
    Workspaces,
}

impl Route {
    /// The screens of the rail, in its order.
    pub const RAIL: [Self; 7] = [
        Self::Brain,
        Self::Capture,
        Self::Memory,
        Self::Chronicle,
        Self::Review,
        Self::Models,
        Self::Settings,
    ];

    pub const fn path(self) -> &'static str {
        match self {
            Self::Brain => "brain",
            Self::Capture => "capture",
            Self::Memory => "memory",
            Self::Chronicle => "chronicle",
            Self::Review => "review",
            Self::Models => "models",
            Self::Settings => "settings",
            Self::Workflows => "workflows",
            Self::Workspaces => "workspace-admin",
        }
    }

    pub const fn title(self) -> Text {
        match self {
            Self::Brain => Text::Brain,
            Self::Capture => Text::Capture,
            Self::Memory => Text::Memory,
            Self::Chronicle => Text::Chronicle,
            Self::Review | Self::Workflows => Text::Review,
            Self::Models => Text::Models,
            Self::Settings | Self::Workspaces => Text::Settings,
        }
    }
}
