use lattice_ui_core::prefs::Shade;
use lattice_ui_core::voice::Echo;
use lattice_ui_core::window::Place;

use super::*;

#[test]
fn a_refused_signature_offers_the_browser() {
    let mut app = App::blank();
    let path = "/workflows/api/runs/1/steps/2/approve".to_owned();
    let refused = Err(GatewayError::NeedsSecurityKey { path });
    let _ = app.update(Message::Checked(refused));
    assert_eq!(app.needs_key, Some(Route::Workflows));
    assert_eq!(app.host, HostState::Ready);
    let _ = app.update(Message::OpenStudio(Route::Workflows));
    assert_eq!(app.needs_key, None);
    assert_eq!(app.notice, Some(Text::HostMissing));
}

#[test]
fn a_hidden_window_keeps_what_was_written_and_where_it_was() {
    let mut app = App::blank();
    let _ = app.show();
    let moved = window::Event::Moved(Point::new(40.0, 60.0));
    let _ = app.update(Message::Window(moved));
    let _ = app.update(Message::Window(window::Event::Resized(Size::new(
        1200.0, 800.0,
    ))));
    app.draft = text_editor::Content::with_text("아직 안 보낸 글");
    let _ = app.update(Message::Go(Route::Memory));
    let _ = app.update(Message::Hide { maximized: false });
    let place = Place {
        position: Some((40.0, 60.0)),
        size: (1200.0, 800.0),
        maximized: false,
    };
    assert_eq!(app.prefs.place, Some(place));
    assert_eq!(app.draft.text().trim_end(), "아직 안 보낸 글");
    assert_eq!(app.prefs.route, Route::Memory);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_maximized_window_remembers_its_size_from_before() {
    let mut app = App::blank();
    let before = Place {
        position: Some((40.0, 60.0)),
        size: (1200.0, 800.0),
        maximized: false,
    };
    app.prefs.place = Some(before);
    let _ = app.update(Message::Hide { maximized: true });
    let kept = Place {
        maximized: true,
        ..before
    };
    assert_eq!(app.prefs.place, Some(kept));
}

#[test]
fn only_text_is_sent() {
    let mut app = App::blank();
    app.draft = text_editor::Content::with_text(" \n ");
    let _ = app.update(Message::Send);
    assert!(app.talk.turns.is_empty());
    app.draft = text_editor::Content::with_text("안녕\n하세요\n");
    let _ = app.update(Message::Send);
    assert_eq!(app.talk.turns[0].text, "안녕\n하세요");
    assert!(app.draft.text().trim().is_empty());
    let missing = app.say(Text::HostMissing);
    assert_eq!(app.talk.turns[1].trouble, Some(missing));
    assert!(!app.talk.is_answering());
}

#[test]
fn the_next_question_waits_for_the_answer() {
    let mut app = App::blank();
    let _ = app.talk.begin("첫째", false);
    app.draft = text_editor::Content::with_text("둘째");
    let _ = app.update(Message::Send);
    assert_eq!(app.talk.turns.len(), 2);
    assert_eq!(app.draft.text().trim(), "둘째");
    let _ = app.update(Message::Heard(vec![Piece::Words("답".into())]));
    let _ = app.update(Message::StopAnswer);
    assert!(!app.talk.is_answering());
    assert_eq!(app.talk.turns[1].text, "답");
}

#[test]
fn every_refused_signature_leads_to_its_screen() {
    let refused = |path: &str| GatewayError::NeedsSecurityKey { path: path.into() };
    let mut app = App::blank();
    let _ = app.talk.begin("질문", false);
    let _ = app.update(Message::Answered(Err(refused("/chat"))));
    assert_eq!(app.needs_key, Some(Route::Brain));
    let _ = app.update(Message::Dismiss);
    let _ = app.update(Message::Decided(1, Err(refused("/agent/resume"))));
    assert_eq!(app.needs_key, Some(Route::Review));
}

#[test]
fn the_conversation_follows_until_a_person_scrolls_back() {
    let mut app = App::blank();
    let at = |y, ends| Message::Scrolled(Route::Brain.path(), AbsoluteOffset { x: 0.0, y }, ends);
    for (y, ends, follows) in [
        (100.0, true, true),
        (100.0, false, true),
        (60.0, false, false),
        (80.0, false, false),
        (200.0, true, true),
    ] {
        let _ = app.update(at(y, ends));
        assert_eq!(app.follows, follows, "{y}");
    }
}

fn voice(app: &mut App, news: News) {
    let _ = app.update(Message::Voice(voice::Event::News(news)));
}

#[test]
fn speaking_interrupts_the_answer_and_asks_the_next_question() {
    let mut app = App::blank();
    let _ = app.talk.begin("첫째", false);
    voice(&mut app, News::On(Echo::PushToTalk));
    voice(&mut app, News::Hearing(true));
    assert!(!app.talk.is_answering());
    voice(&mut app, News::Partial("둘".into()));
    assert_eq!(app.voice.partial, "둘");
    voice(&mut app, News::Said("둘째".into()));
    assert_eq!(app.talk.turns[2].text, "둘째");
    assert!(app.voice.partial.is_empty());
}

#[test]
fn the_talk_key_is_let_go_when_the_window_loses_the_keyboard() {
    let mut app = App::blank();
    let key = |down| Message::Voice(voice::Event::TalkKey(down));
    let _ = app.update(key(true));
    assert!(!app.voice.held, "nothing listens yet");
    voice(&mut app, News::On(Echo::PushToTalk));
    let _ = app.update(key(true));
    assert!(app.voice.held);
    let _ = app.update(Message::Window(window::Event::Unfocused));
    assert!(!app.voice.held);
}

#[test]
fn a_hidden_window_does_not_listen() {
    let mut app = App::blank();
    let _ = app.show();
    voice(&mut app, News::On(Echo::System));
    let _ = app.update(Message::Hide { maximized: false });
    assert!(app.voice.is_off());
}

#[test]
fn a_conversation_that_cannot_begin_says_why() {
    let mut app = App::blank();
    let _ = app.update(Message::Voice(voice::Event::Start));
    assert_eq!(app.voice.notice, Some(Text::HostMissing));
    let ended = |failure| Message::Voice(voice::Event::Ended(Err(failure)));
    let _ = app.update(ended(Failure::NoModel));
    assert_eq!(app.voice.notice, Some(Text::VoiceModels));
    let path = "/api/speech/live".to_owned();
    let _ = app.update(ended(Failure::Host(GatewayError::NeedsSecurityKey {
        path,
    })));
    assert!(app.needs_key.is_some());
}

#[test]
fn an_answer_is_copied_and_the_theme_is_kept() {
    let mut app = App::blank();
    let _ = app.talk.begin("첫째", false);
    let _ = app.update(Message::Copy(9));
    assert_eq!(app.copied, None);
    let _ = app.update(Message::Copy(0));
    assert_eq!(app.copied, Some(0));
    let _ = app.update(Message::SwitchShade);
    assert_eq!(app.prefs.shade, Shade::Light);
}
