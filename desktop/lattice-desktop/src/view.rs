//! What the window shows. The root fills the window exactly; only panels scroll.

use iced::keyboard::{key::Named, Key};
use iced::widget::button::Button;
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{
    button, center, column, container, mouse_area, opaque, row, space, stack, text, text_editor, Id,
};
use iced::{window, Center, Element, Fill, Left, Right};
use lattice_ui_a11y::{control, field, region, Role, Spoken};
use lattice_ui_core::chat::{Approval, Author, Decision, Turn};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::Echo;
use lattice_ui_wgpu::{graph, Painter};

use crate::app::{App, HostState, Message};
use crate::ime_guard::ime_guard;
use crate::look;
use crate::panel::scroll;
use crate::voice::{self, Phase};

pub const ROOT: &str = "root";
pub const COMPOSER: &str = "composer";
pub const SEND: &str = "send";
const DETAILS: &str = "details";

const RAIL: f32 = 200.0;
const SIDE: f32 = 300.0;
const SEND_WIDTH: f32 = 88.0;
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

fn say<'a>(app: &App, words: Text) -> text::Text<'a> {
    text(words.of(app.prefs.language))
}

/// A button that the mouse, the keyboard and a screen reader can press.
fn press(
    app: &App,
    words: Text,
    message: Message,
    dress: impl FnOnce(Button<'static, Message>) -> Button<'static, Message>,
) -> Spoken<'static, Message> {
    let face = dress(button(say(app, words))).on_press(message.clone());
    control(words.of(app.prefs.language), message, face)
}

fn header(app: &App) -> Element<'_, Message> {
    let quiet = |words, message| {
        press(app, words, message, |button| {
            button.style(look::quiet_button)
        })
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
        press(app, route.title(), Message::Go(route), |button| {
            button.width(Fill).padding([10, 14]).style(if chosen {
                look::chosen_button
            } else {
                look::quiet_button
            })
        })
        .tab(chosen)
        .into()
    });
    let screens = Text::Screens.of(app.prefs.language);
    container(region(Role::TabList, screens, column(buttons).spacing(4)))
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
        Route::Memory if app.scene.is_some() => knowledge(app),
        route => scroll(
            route.path(),
            container(say(app, Text::Soon).color(look::QUIET)).padding(24),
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

fn messages(app: &App) -> Element<'_, Message> {
    let turns = &app.talk.turns;
    let list: Element<'_, Message> = if turns.is_empty() {
        say(app, Text::Welcome).color(look::QUIET).into()
    } else {
        let last = turns.len() - 1;
        let turns = turns.iter().enumerate();
        column(turns.map(|(at, shown)| turn(app, at, shown, at == last && app.talk.is_answering())))
            .spacing(12)
            .into()
    };
    let name = Text::Conversation.of(app.prefs.language);
    let list = region(Role::Log, name, list);
    scroll(Route::Brain.path(), container(list).padding(24).width(Fill))
}

fn turn<'a>(app: &'a App, at: usize, turn: &'a Turn, grows: bool) -> Element<'a, Message> {
    let mut body = column![].spacing(12);
    if !turn.text.is_empty() {
        body = body.push(text(&turn.text).size(15));
    } else if grows {
        body = body.push(say(app, Text::Thinking).size(15).color(look::QUIET));
    }
    if let Some(approval) = &turn.approval {
        body = body.push(plan(app, at, approval));
    }
    if let Some(trouble) = &turn.trouble {
        body = body.push(text(trouble).size(14).color(look::WARNING));
    }
    let mine = turn.author == Author::Person;
    let bubble = container(body).padding(14).max_width(720).style(if mine {
        look::own_card
    } else {
        look::card
    });
    container(bubble)
        .width(Fill)
        .align_x(if mine { Right } else { Left })
        .into()
}

/// A plan of the agent, with the buttons that decide about it.
fn plan<'a>(app: &'a App, turn: usize, approval: &'a Approval) -> Element<'a, Message> {
    let title = Text::PlanTitle;
    let mut body = column![say(app, title).size(16)].spacing(10);
    if !approval.summary.is_empty() {
        body = body.push(text(&approval.summary).size(14));
    }
    for step in &approval.steps {
        body = body.push(text(step).size(13).color(look::QUIET));
    }
    let note = match approval.decision {
        Decision::Waiting => {
            let decide = |approve| Message::Decide { turn, approve };
            let buttons = row![
                press(app, Text::PlanDecline, decide(false), |button| {
                    button.padding([10, 16]).style(look::quiet_button)
                }),
                press(app, Text::PlanApprove, decide(true), |button| {
                    button.padding([10, 16]).style(look::main_button)
                }),
            ];
            let body = body.push(buttons.spacing(12));
            return region(Role::Group, title.of(app.prefs.language), body).into();
        }
        Decision::Sent => Text::PlanSent,
        Decision::Approved => Text::PlanApproved,
        Decision::Declined => Text::PlanDeclined,
        Decision::Expired => Text::PlanExpired,
    };
    body.push(say(app, note).size(14).color(look::QUIET)).into()
}

fn composer(app: &App) -> Element<'_, Message> {
    let editor = text_editor(&app.draft)
        .id(Id::new(COMPOSER))
        .placeholder(Text::Placeholder.of(app.prefs.language))
        .on_action(Message::Edit)
        .key_binding(key)
        .size(15)
        .padding(12)
        .height(96);
    let name = Text::Composer.of(app.prefs.language);
    let editor = field(name, app.draft.text(), editor);
    let (words, message) = if app.talk.is_answering() {
        (Text::Stop, Message::StopAnswer)
    } else {
        (Text::Send, Message::Send)
    };
    let send = press(app, words, message, |button| {
        // WHY: the composer must not move when the same button says something else.
        button
            .width(SEND_WIDTH)
            .padding([12, 20])
            .style(look::main_button)
    });
    let send = container(send).id(Id::new(SEND));
    let mut bar = row![editor].spacing(12).align_y(Center);
    if app.voice.is_off() {
        let start = Message::Voice(voice::Event::Start);
        bar = bar.push(press(app, Text::Talk, start, |button| {
            button.padding([12, 16]).style(look::quiet_button)
        }));
    }
    let mut body = column![].spacing(12);
    if let Some(voice) = voice_bar(app) {
        body = body.push(voice);
    }
    let body = body.push(bar.push(send));
    ime_guard(container(body).padding(16).style(look::surface)).into()
}

/// What the conversation by voice is doing, above the composer.
fn voice_bar(app: &App) -> Option<Element<'_, Message>> {
    let voice = &app.voice;
    if voice.is_off() && voice.notice.is_none() {
        return None;
    }
    let event = Message::Voice;
    let small = |words, event| {
        press(app, words, event, |button| {
            button.padding([10, 16]).style(look::quiet_button)
        })
    };
    let state = match voice.phase {
        Phase::Off | Phase::Starting => Text::VoiceStarting,
        Phase::On(_) if voice.stopped => Text::TalkStopped,
        Phase::On(_) if voice.hearing => Text::TalkHeld,
        Phase::On(Echo::System) => Text::TalkFree,
        Phase::On(Echo::PushToTalk) => Text::TalkReady,
    };
    let words = if let Some(notice) = voice.notice {
        say(app, notice).color(look::WARNING)
    } else if voice.partial.is_empty() {
        say(app, state).color(look::QUIET)
    } else {
        text(&voice.partial)
    };
    let mut bar = row![container(words.size(14)).width(Fill)];
    if voice.notice == Some(Text::VoiceModels) {
        bar = bar.push(small(Text::OpenStudio, Message::OpenStudio(Route::Models)));
    }
    if voice.stopped {
        bar = bar.push(small(Text::TalkGoOn, event(voice::Event::GoOn)));
    }
    if voice.phase == Phase::On(Echo::PushToTalk) {
        bar = bar.push(talk_key(app));
    }
    if !voice.is_off() {
        bar = bar.push(small(Text::TalkEnd, event(voice::Event::End)));
    }
    Some(bar.spacing(12).align_y(Center).into())
}

/// The mouse holds this button. The keyboard and a screen reader switch it, because they cannot.
fn talk_key(app: &App) -> Element<'_, Message> {
    let held = app.voice.held;
    let key = |down| Message::Voice(voice::Event::TalkKey(down));
    let words = if held { Text::TalkHeld } else { Text::TalkHold };
    let face = container(say(app, words)).padding([10, 20]).style(if held {
        look::held
    } else {
        look::card
    });
    let face = mouse_area(face)
        .on_press(key(true))
        .on_release(key(false))
        .on_exit(key(false));
    control(words.of(app.prefs.language), key(!held), face).into()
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
        .style(look::surface)
        .into()
}

fn settings(app: &App) -> Element<'_, Message> {
    let act = |words, message| {
        press(app, words, message, |button| {
            button.padding([10, 16]).style(look::main_button)
        })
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
        press(app, Text::Cancel, Message::Dismiss, |button| {
            button.padding([10, 16]).style(look::quiet_button)
        })
    };
    let (title, words, buttons) = match (app.needs_key, app.notice) {
        (Some(route), _) => (
            Text::KeyTitle,
            column![
                say(app, Text::KeyTitle).size(19),
                say(app, Text::KeyBody).size(15)
            ],
            row![
                close(),
                press(
                    app,
                    Text::OpenStudio,
                    Message::OpenStudio(route),
                    |button| button.padding([10, 16]).style(look::main_button)
                )
            ],
        ),
        (None, Some(notice)) => (notice, column![say(app, notice).size(15)], row![close()]),
        (None, None) => return None,
    };
    let card = column![words.spacing(12), buttons.spacing(12)].spacing(24);
    let card = container(card).padding(24).max_width(480).style(look::card);
    Some(region(Role::AlertDialog, title.of(app.prefs.language), card).into())
}

#[cfg(test)]
mod tests;
