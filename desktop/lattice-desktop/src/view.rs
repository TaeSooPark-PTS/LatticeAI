//! What the window shows. The root fills the window exactly; only panels scroll.

mod bubbles;
mod dock;

use iced::widget::button::Button;
use iced::widget::{button, center, column, container, opaque, row, rule, space, stack, text, Id};
use iced::{window, Center, Element, Fill};
use lattice_ui_a11y::{control, region, Role, Spoken};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::prefs::Shade;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::Echo;
use lattice_ui_wgpu::{graph, Painter};

use crate::app::{App, HostState, Message};
use crate::icons::Icon;
use crate::look;
use crate::panel::scroll;
use crate::voice::Phase;

pub const ROOT: &str = "root";
pub const COMPOSER: &str = "composer";
pub const SEND: &str = "send";
const DETAILS: &str = "details";

const HEADER: f32 = 56.0;
const RAIL: f32 = 216.0;
const SHORT_RAIL: f32 = 68.0;
const SIDE: f32 = 336.0;
/// Lines longer than this are hard to follow.
const READING: f32 = 760.0;
/// Below this width the side panel gives its room to the content.
const WIDE: f32 = 1280.0;
/// Below this width the rail shows only icons.
const COMPACT: f32 = 1120.0;

pub fn window(app: &App, _: window::Id) -> Element<'_, Message> {
    screen(app)
}

pub fn screen(app: &App) -> Element<'_, Message> {
    let upright = || rule::vertical(1).style(look::line);
    let content = container(content(app)).width(Fill).height(Fill);
    let mut body = row![rail(app), upright(), content];
    if app.details && app.size.width >= WIDE {
        body = body.push(upright()).push(side(app));
    }
    let flat = rule::horizontal(1).style(look::line);
    let page = column![header(app), flat, body.height(Fill)];
    let root = match dialog(app) {
        Some(dialog) => stack![page, opaque(center(dialog).style(look::shade))].into(),
        None => Element::from(page),
    };
    container(root)
        .id(Id::new(ROOT))
        .width(Fill)
        .height(Fill)
        .into()
}

fn say<'a>(app: &App, words: Text) -> text::Text<'a> {
    text(words.of(app.prefs.language))
}

fn button_face<'a>(
    content: impl Into<Element<'a, Message>>,
    message: Message,
) -> Button<'a, Message> {
    button(content).on_press(message)
}

/// A button that the mouse, the keyboard and a screen reader can press.
fn press_icon(
    app: &App,
    icon: Icon,
    words: Text,
    message: Message,
    main: bool,
) -> Spoken<'static, Message> {
    let icon = icon.draw(
        16.0,
        if main {
            |tokens| tokens.on_accent
        } else {
            |tokens| tokens.quiet
        },
    );
    let face = row![icon, say(app, words).size(14).font(look::MEDIUM)];
    let face = button_face(face.spacing(8).align_y(Center), message.clone());
    let face = face.padding([10, 14]).style(if main {
        look::main_button
    } else {
        look::quiet_button
    });
    control(words.of(app.prefs.language), message, face)
}

fn header(app: &App) -> Element<'_, Message> {
    let quiet = |icon, words, message| press_icon(app, icon, words, message, false);
    let shade = match app.prefs.shade {
        Shade::Dark => Icon::Sun,
        Shade::Light => Icon::Moon,
    };
    let bar = row![
        text("Lattice AI")
            .size(17)
            .font(look::BOLD)
            .style(look::accent),
        say(app, app.prefs.route.title())
            .size(16)
            .font(look::SEMIBOLD),
        space::horizontal(),
        quiet(Icon::Panel, Text::Details, Message::ToggleDetails),
        quiet(shade, Text::Shade, Message::SwitchShade),
        quiet(Icon::Languages, Text::Language, Message::SwitchLanguage),
    ];
    container(bar.spacing(12).align_y(Center))
        .padding([0, 16])
        .height(HEADER)
        .align_y(Center)
        .style(look::chrome)
        .into()
}

fn rail(app: &App) -> Element<'_, Message> {
    let short = app.size.width < COMPACT;
    let buttons = Route::RAIL.map(|route| {
        let chosen = route == app.prefs.route;
        let icon = Icon::of(route).draw(
            16.0,
            if chosen {
                |tokens| tokens.accent
            } else {
                |tokens| tokens.quiet
            },
        );
        let mark = container(space::vertical()).width(3).height(18);
        let mark = if chosen { mark.style(look::mark) } else { mark };
        let mut face = row![mark, icon].spacing(if short { 7 } else { 10 });
        if !short {
            let font = if chosen { look::SEMIBOLD } else { look::MEDIUM };
            face = face.push(say(app, route.title()).size(14).font(font));
        }
        let face = button_face(face.align_y(Center), Message::Go(route))
            .width(Fill)
            .height(38)
            .padding([10, 8])
            .style(if chosen {
                look::chosen_button
            } else {
                look::quiet_button
            });
        control(
            route.title().of(app.prefs.language),
            Message::Go(route),
            face,
        )
        .tab(chosen)
        .into()
    });
    let screens = Text::Screens.of(app.prefs.language);
    container(region(Role::TabList, screens, column(buttons).spacing(4)))
        .padding(12)
        .width(if short { SHORT_RAIL } else { RAIL })
        .height(Fill)
        .style(look::chrome)
        .into()
}

fn content(app: &App) -> Element<'_, Message> {
    match app.prefs.route {
        Route::Brain => column![bubbles::messages(app), dock::dock(app)].into(),
        Route::Settings => scroll(Route::Settings.path(), settings(app)),
        Route::Memory if app.scene.is_some() => knowledge(app),
        route => scroll(
            route.path(),
            container(say(app, Text::Soon).style(look::quiet)).padding(24),
        ),
    }
}

fn knowledge(app: &App) -> Element<'_, Message> {
    let without_gpu = |graphics: &String| graphics.starts_with("tiny-skia");
    let painter = if app.graphics.as_ref().is_some_and(without_gpu) {
        Painter::Processor
    } else {
        Painter::Gpu
    };
    let Some(scene) = app.scene.clone() else {
        return space::vertical().into();
    };
    let name = Text::Graph.of(app.prefs.language);
    region(
        Role::GraphicsDocument,
        name,
        graph(scene, painter, app.turn()),
    )
    .into()
}

fn entry<'a>(
    app: &App,
    title: Text,
    value: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        say(app, title)
            .size(13)
            .font(look::MEDIUM)
            .style(look::quiet),
        value.into()
    ]
    .spacing(6)
    .into()
}

fn facts(app: &App) -> [Element<'_, Message>; 3] {
    let host = match app.host {
        HostState::Checking => Text::HostChecking,
        HostState::Ready => Text::HostReady,
        HostState::Missing => Text::HostMissing,
        HostState::Refused => Text::HostRefused,
    };
    let echo = match app.voice.phase {
        Phase::Off => Text::VoiceOff,
        Phase::Starting => Text::VoiceStarting,
        Phase::On(Echo::System) => Text::HandsFree,
        Phase::On(Echo::PushToTalk) => Text::TalkHold,
    };
    [
        entry(app, Text::Host, say(app, host).size(14)),
        entry(
            app,
            Text::Renderer,
            text(app.graphics.as_deref().unwrap_or("…")).size(14),
        ),
        entry(app, Text::Microphone, say(app, echo).size(14)),
    ]
}

fn side(app: &App) -> Element<'_, Message> {
    let list = column(facts(app)).spacing(20).padding(20).width(Fill);
    container(scroll(DETAILS, list))
        .width(SIDE)
        .height(Fill)
        .style(look::chrome)
        .into()
}

fn settings(app: &App) -> Element<'_, Message> {
    let facts = container(column(facts(app)).spacing(20)).padding(16);
    let studio = Message::OpenStudio(Route::Settings);
    let buttons = row![
        press_icon(
            app,
            Icon::Refresh,
            Text::CheckAgain,
            Message::CheckHost,
            true
        ),
        press_icon(app, Icon::Outside, Text::OpenStudio, studio, false),
    ];
    column![facts.width(Fill).style(look::card), buttons.spacing(8)]
        .spacing(24)
        .padding(24)
        .max_width(READING)
        .into()
}

fn dialog(app: &App) -> Option<Element<'_, Message>> {
    let close = || press_icon(app, Icon::Close, Text::Cancel, Message::Dismiss, false);
    let prose = |words| {
        say(app, words)
            .size(15)
            .line_height(bubbles::PROSE)
            .style(look::quiet)
    };
    let (title, words, buttons) = match (app.needs_key, app.notice) {
        (Some(route), _) => {
            let head = row![
                Icon::Shield.draw(20.0, |tokens| tokens.warning),
                say(app, Text::KeyTitle).size(20).font(look::SEMIBOLD)
            ];
            let studio = Message::OpenStudio(route);
            (
                Text::KeyTitle,
                column![head.spacing(12).align_y(Center), prose(Text::KeyBody)],
                row![
                    space::horizontal(),
                    close(),
                    press_icon(app, Icon::Outside, Text::OpenStudio, studio, true)
                ],
            )
        }
        (None, Some(notice)) => (
            notice,
            column![prose(notice)],
            row![space::horizontal(), close()],
        ),
        (None, None) => return None,
    };
    let card = column![words.spacing(12), buttons.spacing(10)].spacing(24);
    let card = container(card)
        .padding(24)
        .max_width(480)
        .style(look::dialog);
    Some(region(Role::AlertDialog, title.of(app.prefs.language), card).into())
}

#[cfg(test)]
mod tests;
