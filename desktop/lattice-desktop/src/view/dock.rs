//! Where the person writes and talks.

use iced::keyboard::{key::Named, Key};
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{column, container, mouse_area, row, space, text, text_editor, Id};
use iced::{Bottom, Center, Element, Fill};
use lattice_ui_a11y::{control, field};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::routes::Route;
use lattice_ui_core::voice::{Echo, LOUDEST};

use super::{bubbles::PROSE, button_face, press_icon, say, COMPOSER, READING, SEND};
use crate::app::{App, Message};
use crate::icons::Icon;
use crate::ime_guard::ime_guard;
use crate::look;
use crate::voice::{self, Phase};

const SEND_WIDTH: f32 = 104.0;

pub fn dock(app: &App) -> Element<'_, Message> {
    let editor = text_editor(&app.draft)
        .id(Id::new(COMPOSER))
        .placeholder(Text::Placeholder.of(app.prefs.language))
        .on_action(Message::Edit)
        .key_binding(key)
        .size(15)
        .line_height(PROSE)
        .padding([10, 14])
        .height(84)
        .style(look::editor);
    let name = Text::Composer.of(app.prefs.language);
    let editor = field(name, app.draft.text(), editor);
    let mut tools = row![].spacing(8).align_y(Center);
    if app.voice.is_off() {
        let start = Message::Voice(voice::Event::Start);
        tools = tools.push(press_icon(app, Icon::Microphone, Text::Talk, start, false));
    }
    tools = tools.push(space::horizontal());
    let tools = tools.push(container(send(app)).id(Id::new(SEND)));
    let shell = container(column![editor, tools].spacing(6))
        .padding(8)
        .style(look::dock);
    let mut body = column![].spacing(10).max_width(READING);
    if let Some(voice) = voice_bar(app) {
        body = body.push(voice);
    }
    let tray = container(body.push(shell))
        .padding([12, 24])
        .width(Fill)
        .align_x(Center)
        .align_y(Bottom);
    ime_guard(tray).into()
}

fn send(app: &App) -> Element<'_, Message> {
    let (words, icon, message) = if app.talk.is_answering() {
        (Text::Stop, Icon::Stop, Message::StopAnswer)
    } else {
        (Text::Send, Icon::Send, Message::Send)
    };
    let stops = icon == Icon::Stop;
    let icon = icon.draw(
        16.0,
        if stops {
            |tokens| tokens.danger
        } else {
            |tokens| tokens.on_accent
        },
    );
    let face = row![icon, say(app, words).size(14).font(look::MEDIUM)]
        .spacing(8)
        .align_y(Center);
    // WHY: the composer must not move when the same button says something else.
    let face = container(face).width(Fill).align_x(Center);
    let face = button_face(face, message.clone())
        .width(SEND_WIDTH)
        .padding([10, 12])
        .style(if stops {
            look::stop_button
        } else {
            look::main_button
        });
    control(words.of(app.prefs.language), message, face).into()
}

/// What the conversation by voice is doing, above the composer.
fn voice_bar(app: &App) -> Option<Element<'_, Message>> {
    let voice = &app.voice;
    if voice.is_off() && voice.notice.is_none() {
        return None;
    }
    let small = |icon, words, message| press_icon(app, icon, words, message, false);
    let event = Message::Voice;
    let state = match voice.phase {
        Phase::Off | Phase::Starting => Text::VoiceStarting,
        Phase::On(_) if voice.stopped => Text::TalkStopped,
        Phase::On(_) if voice.hearing => Text::TalkHeld,
        Phase::On(Echo::System) => Text::TalkFree,
        Phase::On(Echo::PushToTalk) => Text::TalkReady,
    };
    let words = if let Some(notice) = voice.notice {
        say(app, notice).size(14).style(look::warning)
    } else if voice.partial.is_empty() {
        say(app, state).size(14).style(look::quiet)
    } else {
        text(&voice.partial).size(16)
    };
    let mut bar = row![container(words.line_height(1.45)).width(Fill)];
    if voice.notice == Some(Text::VoiceModels) {
        let studio = Message::OpenStudio(Route::Models);
        bar = bar.push(small(Icon::Outside, Text::OpenStudio, studio));
    }
    if voice.stopped {
        bar = bar.push(small(Icon::Play, Text::TalkGoOn, event(voice::Event::GoOn)));
    }
    match voice.phase {
        Phase::On(Echo::PushToTalk) => bar = bar.push(talk_key(app)),
        Phase::On(Echo::System) => bar = bar.push(meter(voice.level)),
        Phase::Off | Phase::Starting => {}
    }
    if !voice.is_off() {
        let end = event(voice::Event::End);
        bar = bar.push(small(Icon::MicrophoneOff, Text::TalkEnd, end));
    }
    let bar = container(bar.spacing(12).align_y(Center)).padding([10, 16]);
    Some(bar.style(look::card).into())
}

fn meter(level: u8) -> Element<'static, Message> {
    let bars = (0..LOUDEST).map(|at| {
        let height = 4.0 + f32::from(at) * 2.5;
        container(space::horizontal())
            .width(3)
            .height(height)
            .style(look::bar(at < level))
            .into()
    });
    row(bars).spacing(2).align_y(Bottom).into()
}

/// The mouse holds this button. The keyboard and a screen reader switch it, because they cannot.
fn talk_key(app: &App) -> Element<'_, Message> {
    let held = app.voice.held;
    let key = |down| Message::Voice(voice::Event::TalkKey(down));
    let words = if held { Text::TalkHeld } else { Text::TalkHold };
    let icon = Icon::Microphone.draw(
        16.0,
        if held {
            |tokens| tokens.warning
        } else {
            |tokens| tokens.quiet
        },
    );
    let face = row![
        icon,
        say(app, words).size(14).font(look::MEDIUM),
        meter(app.voice.level)
    ];
    let face = container(face.spacing(8).align_y(Center))
        .padding([10, 16])
        .style(if held { look::held_key } else { look::key });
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
