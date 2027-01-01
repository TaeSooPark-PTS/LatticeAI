//! Colours, shadows and the font, after `docs/v16.3-native-design-system.md`. The colours are the
//! ones of `frontend/src/styles/tokens.css`.

use iced::font::Weight;
use iced::theme::Palette;
use iced::widget::{button, container, rule, scrollable, text, text_editor};
use iced::{border, Border, Color, Font, Shadow, Theme, Vector};
use lattice_ui_core::prefs::Shade;

/// Pretendard has all 11,172 Hangul syllables and the letters that a composition begins with.
pub const FONT_FILES: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Pretendard-Regular.ttf"),
    include_bytes!("../assets/fonts/Pretendard-Medium.ttf"),
    include_bytes!("../assets/fonts/Pretendard-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Pretendard-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
];
pub const FONT: Font = Font::with_name("Pretendard");
/// Buttons and labels.
pub const MEDIUM: Font = weighing(Weight::Medium);
/// Titles and what is chosen.
pub const SEMIBOLD: Font = weighing(Weight::Semibold);
/// The name of the application.
pub const BOLD: Font = weighing(Weight::Bold);
/// What a machine reads as well.
pub const MONO: Font = Font::with_name("JetBrains Mono");

const fn weighing(weight: Weight) -> Font {
    Font { weight, ..FONT }
}

const SMALL: f32 = 8.0;
const LARGE: f32 = 12.0;
const HUGE: f32 = 16.0;
const PILL: f32 = 999.0;

/// The colours of one theme.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    dark: bool,
    background: Color,
    elevated: Color,
    surface: Color,
    raised: Color,
    muted: Color,
    pub words: Color,
    pub quiet: Color,
    faint: Color,
    pub accent: Color,
    pub on_accent: Color,
    faint_line: Color,
    line: Color,
    strong_line: Color,
    own: Color,
    success: Color,
    pub warning: Color,
    pub danger: Color,
    ink: Color,
}

const fn rgb(hex: u32) -> Color {
    let [_, red, green, blue] = hex.to_be_bytes();
    Color::from_rgb8(red, green, blue)
}

const DARK: Tokens = Tokens {
    dark: true,
    background: rgb(0x0c_0f18),
    elevated: rgb(0x15_1823),
    surface: rgb(0x18_1b25),
    raised: rgb(0x1e_222f),
    muted: rgb(0x26_2a36),
    words: rgb(0xef_f2f6),
    quiet: rgb(0xa2_aab9),
    faint: rgb(0x9b_a3b0),
    accent: rgb(0x2c_c8dd),
    on_accent: rgb(0x0d_111b),
    faint_line: rgb(0x24_2733),
    line: rgb(0x2e_3342),
    strong_line: rgb(0x3f_475a),
    own: rgb(0x33_cceb),
    success: rgb(0x3e_cc98),
    warning: rgb(0xed_af45),
    danger: rgb(0xee_7568),
    ink: rgb(0x03_0407),
};

const LIGHT: Tokens = Tokens {
    dark: false,
    background: rgb(0xf2_f4f8),
    elevated: rgb(0xf8_f9fc),
    surface: rgb(0xff_ffff),
    raised: rgb(0xff_ffff),
    muted: rgb(0xe3_e6ed),
    words: rgb(0x19_1d29),
    quiet: rgb(0x4b_5468),
    faint: rgb(0x55_5c6d),
    accent: rgb(0x1c_53ca),
    on_accent: rgb(0xf8_fafc),
    faint_line: rgb(0xe1_e4ea),
    line: rgb(0xd2_d6e0),
    strong_line: rgb(0xb5_bcc9),
    own: rgb(0x1b_64da),
    success: rgb(0x1f_6f52),
    warning: rgb(0x91_580d),
    danger: rgb(0xbc_3324),
    ink: rgb(0x2b_3246),
};

/// The colour that a share of `front` over `back` has in a browser.
///
/// The renderer mixes transparent colours in linear light, which makes them much stronger on a dark
/// ground than the design has them, so they are mixed here.
fn mix(front: Color, share: f32, back: Color) -> Color {
    let mix = |front: f32, back: f32| front * share + back * (1.0 - share);
    Color::from_rgb(
        mix(front.r, back.r),
        mix(front.g, back.g),
        mix(front.b, back.b),
    )
}

impl Tokens {
    pub fn of(theme: &Theme) -> Self {
        if theme.palette().background == LIGHT.background {
            LIGHT
        } else {
            DARK
        }
    }

    /// The first number is for the dark theme and the second for the light one.
    fn either(&self, dark: f32, light: f32) -> f32 {
        if self.dark {
            dark
        } else {
            light
        }
    }

    fn own_fill(&self) -> Color {
        mix(self.own, self.either(0.14, 0.10), self.background)
    }

    fn alert_fill(&self) -> Color {
        mix(self.danger, 0.10, self.surface)
    }

    fn held_fill(&self) -> Color {
        mix(self.warning, self.either(0.20, 0.14), self.raised)
    }

    fn stop_fill(&self, lit: bool) -> Color {
        mix(self.danger, if lit { 0.14 } else { 0.08 }, self.raised)
    }

    fn chosen_fill(&self) -> Color {
        mix(self.accent, self.either(0.12, 0.10), self.elevated)
    }

    fn shadow(&self, drop: f32, blur: f32, dark: f32, light: f32) -> Shadow {
        Shadow {
            color: self.ink.scale_alpha(self.either(dark, light)),
            offset: Vector::new(0.0, drop),
            blur_radius: blur,
        }
    }

    fn low(&self) -> Shadow {
        self.shadow(2.0, 10.0, 0.28, 0.08)
    }

    fn middle(&self) -> Shadow {
        self.shadow(6.0, 20.0, 0.36, 0.11)
    }

    fn high(&self) -> Shadow {
        self.shadow(14.0, 40.0, 0.48, 0.16)
    }
}

pub fn theme(shade: Shade) -> Theme {
    let (name, tokens) = match shade {
        Shade::Dark => ("Lattice dark", DARK),
        Shade::Light => ("Lattice light", LIGHT),
    };
    let palette = Palette {
        background: tokens.background,
        text: tokens.words,
        primary: tokens.accent,
        success: tokens.success,
        warning: tokens.warning,
        danger: tokens.danger,
    };
    Theme::custom(name, palette)
}

fn words(color: Color) -> text::Style {
    text::Style { color: Some(color) }
}

pub fn quiet(theme: &Theme) -> text::Style {
    words(Tokens::of(theme).quiet)
}

pub fn accent(theme: &Theme) -> text::Style {
    words(Tokens::of(theme).accent)
}

pub fn warning(theme: &Theme) -> text::Style {
    words(Tokens::of(theme).warning)
}

fn plain(background: Color, line: Color, radius: impl Into<border::Radius>) -> container::Style {
    container::Style::default()
        .background(background)
        .border(border::rounded(radius).color(line).width(1))
}

/// The header, the rail and the side panel.
pub fn chrome(theme: &Theme) -> container::Style {
    container::Style::default().background(Tokens::of(theme).elevated)
}

/// The thin line between them and the content.
pub fn line(theme: &Theme) -> rule::Style {
    rule::Style {
        color: Tokens::of(theme).faint_line,
        radius: border::Radius::default(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

pub fn card(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    plain(tokens.raised, tokens.line, LARGE).shadow(tokens.low())
}

/// What the person wrote. The small corner points at who said it.
pub fn own_bubble(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    let corners = border::radius(HUGE).bottom_right(4.0);
    let line = mix(tokens.own, 0.32, tokens.background);
    plain(tokens.own_fill(), line, corners)
}

pub fn bubble(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    let corners = border::radius(HUGE).bottom_left(4.0);
    plain(tokens.surface, tokens.line, corners).shadow(tokens.low())
}

/// Something went wrong.
pub fn alert(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    let line = mix(tokens.danger, 0.40, tokens.surface);
    plain(tokens.alert_fill(), line, LARGE)
}

pub fn dock(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    plain(tokens.raised, tokens.line, HUGE).shadow(tokens.middle())
}

pub fn dialog(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    plain(tokens.surface, tokens.strong_line, HUGE).shadow(tokens.high())
}

pub fn shade(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    let fill = tokens.ink.scale_alpha(tokens.either(0.64, 0.34));
    container::Style::default().background(fill)
}

/// The bar at the left edge of the chosen screen.
pub fn mark(theme: &Theme) -> container::Style {
    container::Style::default()
        .background(Tokens::of(theme).accent)
        .border(border::rounded(2))
}

pub fn key(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    plain(Color::TRANSPARENT, tokens.line, PILL)
}

/// The talk key while it is down, in the colour that the tray has then.
pub fn held_key(theme: &Theme) -> container::Style {
    let tokens = Tokens::of(theme);
    let line = mix(tokens.warning, 0.65, tokens.raised);
    plain(tokens.held_fill(), line, PILL).color(tokens.warning)
}

/// One bar of the meter.
pub fn bar(lit: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let tokens = Tokens::of(theme);
        let fill = if lit {
            tokens.warning
        } else {
            tokens.strong_line
        };
        container::Style::default()
            .background(fill)
            .border(border::rounded(2))
    }
}

fn worn(
    status: button::Status,
    background: Option<Color>,
    lit: Color,
    words: Color,
    border: Border,
) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => Some(lit),
        button::Status::Active | button::Status::Disabled => background,
    };
    button::Style {
        background: background.map(Into::into),
        text_color: words,
        border,
        ..button::Style::default()
    }
}

pub fn main_button(theme: &Theme, status: button::Status) -> button::Style {
    let Tokens {
        accent, on_accent, ..
    } = Tokens::of(theme);
    let lit = mix(accent, 0.88, on_accent);
    worn(status, Some(accent), lit, on_accent, border::rounded(SMALL))
}

pub fn quiet_button(theme: &Theme, status: button::Status) -> button::Style {
    let tokens = Tokens::of(theme);
    let words = match status {
        button::Status::Hovered | button::Status::Pressed => tokens.words,
        button::Status::Active | button::Status::Disabled => tokens.quiet,
    };
    worn(status, None, tokens.muted, words, border::rounded(SMALL))
}

pub fn chosen_button(theme: &Theme, status: button::Status) -> button::Style {
    let tokens = Tokens::of(theme);
    let fill = tokens.chosen_fill();
    let line = mix(tokens.accent, 0.28, tokens.elevated);
    let border = border::rounded(SMALL).color(line).width(1);
    worn(status, Some(fill), fill, tokens.words, border)
}

pub fn stop_button(theme: &Theme, status: button::Status) -> button::Style {
    let tokens = Tokens::of(theme);
    let line = mix(tokens.danger, 0.40, tokens.raised);
    let border = border::rounded(SMALL).color(line).width(1);
    let (fill, lit) = (tokens.stop_fill(false), tokens.stop_fill(true));
    worn(status, Some(fill), lit, tokens.danger, border)
}

/// The field inside the dock. Only the keyboard focus gives it a line of its own.
pub fn editor(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let tokens = Tokens::of(theme);
    let line = match status {
        text_editor::Status::Focused { .. } => mix(tokens.accent, 0.65, tokens.raised),
        _ => Color::TRANSPARENT,
    };
    text_editor::Style {
        background: Color::TRANSPARENT.into(),
        border: border::rounded(LARGE).color(line).width(1),
        placeholder: tokens.faint,
        value: tokens.words,
        selection: tokens.accent.scale_alpha(0.28),
    }
}

pub fn scroller(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let tokens = Tokens::of(theme);
    let fill = match status {
        scrollable::Status::Dragged { .. } => tokens.accent.scale_alpha(0.70),
        scrollable::Status::Hovered { .. } => tokens.strong_line,
        scrollable::Status::Active { .. } => tokens.line.scale_alpha(0.60),
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: fill.into(),
            border: border::rounded(PILL),
        },
    };
    scrollable::Style {
        vertical_rail: rail,
        horizontal_rail: rail,
        ..scrollable::default(theme, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_can_be_read_in_both_themes() {
        for shade in [Shade::Dark, Shade::Light] {
            let theme = theme(shade);
            let tokens = Tokens::of(&theme);
            assert_eq!(tokens.dark, shade == Shade::Dark);
            let Tokens {
                accent, on_accent, ..
            } = tokens;
            for (name, front, back) in [
                ("words", tokens.words, tokens.background),
                ("words on a surface", tokens.words, tokens.surface),
                ("own words", tokens.words, tokens.own_fill()),
                ("words of an alert", tokens.words, tokens.alert_fill()),
                ("quiet", tokens.quiet, tokens.background),
                ("quiet on a surface", tokens.quiet, tokens.surface),
                ("quiet on a raised one", tokens.quiet, tokens.raised),
                ("quiet when lit", tokens.words, tokens.muted),
                ("placeholder", tokens.faint, tokens.raised),
                ("main button", on_accent, accent),
                ("lit main button", on_accent, mix(accent, 0.88, on_accent)),
                ("chosen screen", tokens.words, tokens.chosen_fill()),
                ("name", tokens.accent, tokens.elevated),
                ("warning", tokens.warning, tokens.raised),
                ("talk key", tokens.warning, tokens.held_fill()),
                ("stop", tokens.danger, tokens.stop_fill(false)),
                ("lit stop", tokens.danger, tokens.stop_fill(true)),
            ] {
                let contrast = front.relative_contrast(back);
                assert!(contrast >= 4.5, "{shade:?} {name}: {contrast}");
            }
        }
    }
}
