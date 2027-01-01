//! What the window shows. The root fills the window exactly; only panels scroll.

use iced::keyboard::{key::Named, Key};
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{
    button, center, column, container, opaque, row, space, stack, text, text_editor, Id,
};
use iced::{window, Center, Element, Fill};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::Echo;

use crate::app::{App, HostState, Message};
use crate::ime_guard::ime_guard;
use crate::look;
use crate::panel::scroll;

pub const ROOT: &str = "root";
pub const COMPOSER: &str = "composer";
pub const SEND: &str = "send";
const DETAILS: &str = "details";

const RAIL: f32 = 200.0;
const SIDE: f32 = 300.0;
/// Below this width the side panel gives its room to the content.
const WIDE: f32 = 1280.0;

pub fn window(app: &App, _: window::Id) -> Element<'_, Message> {
    screen(app)
}

pub fn screen(app: &App) -> Element<'_, Message> {
    let mut body = row![rail(app), container(content(app)).width(Fill).height(Fill)];
    if app.details && app.size.width >= WIDE {
        body = body.push(side(app));
    }
    let page = column![header(app), body.height(Fill)];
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

fn say(app: &App, words: Text) -> text::Text<'static> {
    text(words.of(app.prefs.language))
}

fn header(app: &App) -> Element<'_, Message> {
    let quiet = |words, message| {
        button(say(app, words).size(13))
            .style(look::quiet_button)
            .on_press(message)
    };
    let bar = row![
        text("Lattice AI").size(17).color(look::ACCENT),
        say(app, app.prefs.route.title()).size(15),
        space::horizontal(),
        quiet(Text::Details, Message::ToggleDetails),
        quiet(Text::Language, Message::SwitchLanguage),
    ];
    container(bar.spacing(14).align_y(Center))
        .padding([0, 18])
        .height(52)
        .align_y(Center)
        .style(look::surface)
        .into()
}

fn rail(app: &App) -> Element<'_, Message> {
    let buttons = Route::RAIL.map(|route| {
        let chosen = route == app.prefs.route;
        button(say(app, route.title()).size(15))
            .width(Fill)
            .padding([10, 14])
            .style(if chosen {
                look::chosen_button
            } else {
                look::quiet_button
            })
            .on_press(Message::Go(route))
            .into()
    });
    container(column(buttons).spacing(4))
        .padding(12)
        .width(RAIL)
        .height(Fill)
        .style(look::surface)
        .into()
}

fn content(app: &App) -> Element<'_, Message> {
    match app.prefs.route {
        Route::Brain => column![messages(app), composer(app)].into(),
        Route::Settings => scroll(Route::Settings.path(), settings(app)),
        route => scroll(
            route.path(),
            container(say(app, Text::Soon).color(look::QUIET)).padding(24),
        ),
    }
}

fn messages(app: &App) -> Element<'_, Message> {
    let list: Element<'_, Message> = if app.messages.is_empty() {
        say(app, Text::Welcome).color(look::QUIET).into()
    } else {
        column(app.messages.iter().map(|message| {
            container(text(message).size(15))
                .padding(14)
                .max_width(720)
                .style(look::card)
                .into()
        }))
        .spacing(12)
        .into()
    };
    scroll(Route::Brain.path(), container(list).padding(24).width(Fill))
}

fn composer(app: &App) -> Element<'_, Message> {
    let field = text_editor(&app.draft)
        .id(Id::new(COMPOSER))
        .placeholder(Text::Placeholder.of(app.prefs.language))
        .on_action(Message::Edit)
        .key_binding(key)
        .size(15)
        .padding(12)
        .height(96);
    let send = container(
        button(say(app, Text::Send))
            .padding([12, 20])
            .style(look::main_button)
            .on_press(Message::Send),
    )
    .id(Id::new(SEND));
    let bar = row![field, send].spacing(12).align_y(Center);
    ime_guard(container(bar).padding(16).style(look::surface)).into()
}

/// Enter sends and Shift+Enter starts a line. The guard keeps the Enter of a syllable away.
fn key(press: KeyPress) -> Option<Binding<Message>> {
    match press.key {
        Key::Named(Named::Enter) if press.modifiers.shift() => Some(Binding::Enter),
        Key::Named(Named::Enter) => Some(Binding::Custom(Message::Send)),
        _ => Binding::from_key_press(press),
    }
}

fn entry<'a>(
    app: &App,
    title: Text,
    value: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![say(app, title).size(13).color(look::QUIET), value.into()]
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
    let echo = match app.microphone.echo() {
        Echo::System => Text::HandsFree,
        Echo::PushToTalk => Text::PushToTalk,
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
        .style(look::surface)
        .into()
}

fn settings(app: &App) -> Element<'_, Message> {
    let act = |words, message| {
        button(say(app, words).size(14))
            .padding([10, 16])
            .style(look::main_button)
            .on_press(message)
    };
    column(facts(app))
        .push(
            row![
                act(Text::CheckAgain, Message::CheckHost),
                act(Text::OpenStudio, Message::OpenStudio(Route::Settings)),
            ]
            .spacing(12),
        )
        .spacing(24)
        .padding(24)
        .into()
}

fn dialog(app: &App) -> Option<Element<'_, Message>> {
    let close = || {
        button(say(app, Text::Cancel))
            .padding([10, 16])
            .style(look::quiet_button)
            .on_press(Message::Dismiss)
    };
    let (words, buttons) = match (app.needs_key, app.notice) {
        (Some(route), _) => (
            column![
                say(app, Text::KeyTitle).size(19),
                say(app, Text::KeyBody).size(15)
            ],
            row![
                close(),
                button(say(app, Text::OpenStudio))
                    .padding([10, 16])
                    .style(look::main_button)
                    .on_press(Message::OpenStudio(route))
            ],
        ),
        (None, Some(notice)) => (column![say(app, notice).size(15)], row![close()]),
        (None, None) => return None,
    };
    let card = column![words.spacing(12), buttons.spacing(12)].spacing(24);
    Some(
        container(card)
            .padding(24)
            .max_width(480)
            .style(look::card)
            .into(),
    )
}

#[cfg(test)]
mod tests;
