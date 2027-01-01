use std::time::Duration;

use iced::keyboard::Modifiers;
use iced::widget::text_editor::{Action, Edit};
use iced::widget::Id;
use iced_test::simulator::{press_key, tap_key};

use crate::app::{App, Message};
use crate::view;

use super::*;

/// What the composer told the application, without clicks and cursor moves.
fn heard(script: impl FnOnce(&mut iced_test::Simulator<'_, Message>)) -> Vec<String> {
    let app = App::blank();
    let mut screen = iced_test::simulator(view::screen(&app));
    screen.click(Id::new(view::COMPOSER)).unwrap();
    script(&mut screen);
    screen
        .into_messages()
        .filter_map(|message| match message {
            Message::Edit(Action::Edit(Edit::Paste(text))) => Some(text.to_string()),
            Message::Edit(Action::Edit(edit)) => Some(format!("{edit:?}")),
            Message::Send => Some("send".into()),
            _ => None,
        })
        .collect()
}

fn ime(events: &[input_method::Event]) -> Vec<Event> {
    events.iter().cloned().map(Event::InputMethod).collect()
}

fn preedit(text: &str) -> input_method::Event {
    input_method::Event::Preedit(text.into(), Some(text.len()..text.len()))
}

fn commit(text: &str) -> [input_method::Event; 2] {
    [
        input_method::Event::Preedit(String::new(), None),
        input_method::Event::Commit(text.into()),
    ]
}

fn enter() -> Event {
    press_key(Key::Named(Named::Enter), Some("\r".into()))
}

fn next_stroke() {
    std::thread::sleep(Duration::from_millis(60));
}

#[test]
fn enter_ends_the_syllable_first_and_sends_with_the_next_stroke() {
    let heard = heard(|screen| {
        screen.simulate(ime(&[
            input_method::Event::Opened,
            preedit("ㅎ"),
            preedit("한"),
        ]));
        screen.simulate([enter()]);
        screen.simulate(ime(&commit("한")));
        screen.simulate([enter()]);
        next_stroke();
        screen.simulate([enter()]);
    });
    assert_eq!(heard, ["한", "send"]);
}

#[test]
fn shift_enter_starts_a_line() {
    let heard = heard(|screen| {
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            physical_key,
            location,
            repeat,
            text,
            ..
        }) = enter()
        else {
            unreachable!()
        };
        screen.simulate([Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            physical_key,
            location,
            modifiers: Modifiers::SHIFT,
            repeat,
            text,
        })]);
    });
    assert_eq!(heard, ["Enter"]);
}

#[test]
fn a_click_on_send_takes_the_last_syllable_along_once() {
    let heard = heard(|screen| {
        screen.simulate(ime(&[input_method::Event::Opened, preedit("녕")]));
        screen.click(Id::new(view::SEND)).unwrap();
        screen.simulate(ime(&commit("녕")));
    });
    assert_eq!(heard, ["녕", "send"]);
}

#[test]
fn another_window_does_not_take_the_syllable_away() {
    let heard = heard(|screen| {
        screen.simulate(ime(&[input_method::Event::Opened, preedit("글")]));
        screen.simulate([Event::Window(window::Event::Unfocused)]);
    });
    assert_eq!(heard, ["글"]);
}

#[test]
fn latin_text_is_not_held_up() {
    let heard = heard(|screen| {
        screen.simulate(tap_key(Key::Character("a".into()), Some("a".into())));
        screen.simulate([enter()]);
    });
    assert_eq!(heard, ["Insert('a')", "send"]);
}
