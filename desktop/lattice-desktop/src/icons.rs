//! The icons of Lucide. They only decorate: the control around one has the name.

use iced::widget::{svg, Svg};
use iced::{Color, Theme};
use lattice_ui_core::routes::Route;

use crate::look::Tokens;

macro_rules! icons {
    ($($name:ident: $file:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Icon {
            $($name,)*
        }

        impl Icon {
            const fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$name => include_bytes!(concat!("../assets/icons/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    Brain: "brain";
    Inbox: "inbox";
    Network: "network";
    Clock: "clock";
    Branch: "git-branch";
    Chip: "cpu";
    Sliders: "sliders";
    Panel: "panel-right";
    Languages: "languages";
    Sun: "sun";
    Moon: "moon";
    Send: "arrow-up";
    Stop: "square";
    Microphone: "mic";
    MicrophoneOff: "mic-off";
    Check: "check";
    Copy: "copy";
    Shield: "shield-alert";
    Outside: "external-link";
    Close: "x";
    Refresh: "refresh";
    Play: "play";
}

impl Icon {
    pub const fn of(route: Route) -> Self {
        match route {
            Route::Brain => Self::Brain,
            Route::Capture => Self::Inbox,
            Route::Memory => Self::Network,
            Route::Chronicle => Self::Clock,
            Route::Review | Route::Workflows => Self::Branch,
            Route::Models => Self::Chip,
            Route::Settings | Route::Workspaces => Self::Sliders,
        }
    }

    pub fn draw(self, size: f32, tint: fn(&Tokens) -> Color) -> Svg<'static, Theme> {
        svg(svg::Handle::from_memory(self.bytes()))
            .width(size)
            .height(size)
            .style(move |theme, _| svg::Style {
                color: Some(tint(&Tokens::of(theme))),
            })
    }
}
