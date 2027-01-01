//! Colours and the font. The colours are the dark ones of `frontend/src/styles/tokens.css`.

use iced::theme::Palette;
use iced::widget::{button, container};
use iced::{border, Color, Font, Theme};

/// Nanum Gothic has all 11,172 Hangul syllables and the letters that a composition begins with.
pub const FONT_FILE: &[u8] =
    include_bytes!("../../../plugins/wasm/chart-spec/NanumGothic-Regular.ttf");
pub const FONT: Font = Font::with_name("NanumGothic");

const BACKGROUND: Color = Color::from_rgb8(12, 16, 24);
pub const SURFACE: Color = Color::from_rgb8(24, 28, 37);
pub const RAISED: Color = Color::from_rgb8(30, 34, 47);
pub const LINE: Color = Color::from_rgb8(46, 52, 66);
const WORDS: Color = Color::from_rgb8(239, 242, 246);
pub const QUIET: Color = Color::from_rgb8(162, 170, 185);
pub const ACCENT: Color = Color::from_rgb8(44, 203, 221);
pub const WARNING: Color = Color::from_rgb8(240, 180, 60);
const ON_ACCENT: Color = Color::from_rgb8(13, 17, 27);

pub fn theme() -> Theme {
    Theme::custom(
        "Lattice dark",
        Palette {
            background: BACKGROUND,
            text: WORDS,
            primary: ACCENT,
            success: Color::from_rgb8(72, 199, 142),
            warning: WARNING,
            danger: Color::from_rgb8(240, 95, 95),
        },
    )
}

pub fn surface(_: &Theme) -> container::Style {
    container::Style::default().background(SURFACE)
}

pub fn card(_: &Theme) -> container::Style {
    container::Style::default()
        .background(RAISED)
        .border(border::rounded(10).color(LINE).width(1))
}

/// What the person wrote.
pub fn own_card(theme: &Theme) -> container::Style {
    card(theme).background(ACCENT.scale_alpha(0.16))
}

/// The talk key while it is down.
pub fn held(theme: &Theme) -> container::Style {
    card(theme).background(ACCENT).color(ON_ACCENT)
}

pub fn shade(_: &Theme) -> container::Style {
    container::Style::default().background(Color::BLACK.scale_alpha(0.6))
}

fn worn(
    status: button::Status,
    background: Option<Color>,
    lit: Color,
    words: Color,
) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => Some(lit),
        button::Status::Active | button::Status::Disabled => background,
    };
    button::Style {
        background: background.map(Into::into),
        text_color: words,
        border: border::rounded(8),
        ..button::Style::default()
    }
}

pub fn main_button(_: &Theme, status: button::Status) -> button::Style {
    worn(status, Some(ACCENT), ACCENT.scale_alpha(0.85), ON_ACCENT)
}

pub fn quiet_button(_: &Theme, status: button::Status) -> button::Style {
    worn(status, None, LINE, WORDS)
}

pub fn chosen_button(_: &Theme, status: button::Status) -> button::Style {
    worn(status, Some(RAISED), LINE, ACCENT)
}
