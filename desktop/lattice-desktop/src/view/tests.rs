use iced::advanced::renderer::Headless;
use iced::advanced::widget::{operation, Operation, Tree};
use iced::advanced::{layout, Layout};
use iced::{Rectangle, Settings, Size};
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use lattice_ui_a11y::{read, Page};
use lattice_ui_core::chat::{self, Piece};
use lattice_ui_core::i18n::Language;
use lattice_ui_core::sse::Reader;

use super::*;

const SIZES: [(f32, f32); 3] = [(1024.0, 720.0), (1440.0, 920.0), (2560.0, 1440.0)];

fn shown(app: &App) -> Simulator<'_, Message> {
    let settings = Settings {
        fonts: look::FONT_FILES.map(Into::into).to_vec(),
        default_font: look::FONT,
        ..Settings::default()
    };
    Simulator::with_size(settings, app.size, screen(app))
}

/// Everything in the window, in the order of the tree.
fn targets(screen: &mut Simulator<'_, Message>) -> Vec<Target> {
    let mut all = Vec::new();
    let mut at = 0;
    loop {
        let mut seen = 0;
        let next = screen.find(move |candidate: Candidate<'_>| {
            seen += 1;
            (seen > at).then(|| Target::from(candidate))
        });
        let Ok(target) = next else {
            return all;
        };
        all.push(target);
        at += 1;
    }
}

fn inside(outer: Rectangle, inner: Rectangle) -> bool {
    const ROUNDING: f32 = 0.5;
    inner.x >= outer.x - ROUNDING
        && inner.y >= outer.y - ROUNDING
        && inner.x + inner.width <= outer.x + outer.width + ROUNDING
        && inner.y + inner.height <= outer.y + outer.height + ROUNDING
}

/// The rule of the fixed viewport: what is not in a panel is in the window, whole.
fn check(app: &App, name: &str) {
    let window = Rectangle::with_size(app.size);
    let mut screen = shown(app);
    let root = screen.find(Id::new(ROOT)).unwrap();
    assert_eq!(root.bounds(), window, "{name}: the root is the window");
    let all = targets(&mut screen);
    let panels: Vec<(Rectangle, Rectangle)> = all
        .iter()
        .filter_map(|target| match target {
            Target::Scrollable {
                bounds,
                content_bounds,
                ..
            } => Some((*bounds, *content_bounds)),
            _ => None,
        })
        .collect();
    assert!(!panels.is_empty(), "{name}: something can scroll");
    for (at, (panel, content)) in panels.iter().enumerate() {
        assert!(inside(window, *panel), "{name}: a panel is in the window");
        assert_ne!(*panel, window, "{name}: the window does not scroll");
        assert!(
            content.width <= panel.width + 0.5,
            "{name}: no sideways scroll"
        );
        for (other, _) in &panels[at + 1..] {
            let shared = panel.intersection(other);
            assert!(
                shared.is_none_or(|area| area.area() < 1.0),
                "{name}: panels are not nested"
            );
        }
    }
    for target in &all {
        let bounds = target.bounds();
        let scrolls = panels.iter().any(|(_, content)| inside(*content, bounds));
        assert!(
            scrolls || inside(window, bounds),
            "{name}: outside the window: {target:?}"
        );
    }
}

fn planned() -> Piece {
    let stream = "data: {\"agent\":{\"status\":\"awaiting_approval\",\"run_id\":\"r\",\
        \"approval\":{\"token\":\"t\",\"plan_summary\":\"파일을 만듭니다\"},\
        \"plan\":{\"steps\":[{\"action\":\"write_file\",\"args\":{\"path\":\"a.md\"}}]}}}\n\n";
    let frames = Reader::default().push(stream.as_bytes()).unwrap();
    chat::read(&frames).remove(0)
}

fn long() -> App {
    let mut app = App::blank();
    for at in 0..100 {
        let _ = app
            .talk
            .begin(&format!("{at}번째 질문입니다.\n둘째 줄"), false);
        app.talk.hear(vec![Piece::Words("아주 긴 답 ".repeat(40))]);
        app.talk.end(Some("답변이 도중에 끊겼습니다.".into()));
    }
    let _ = app.talk.begin("파일을 만들어 줘", false);
    app.talk.hear(vec![planned()]);
    app
}

#[test]
fn every_screen_fits_every_window() {
    for (width, height) in SIZES {
        for language in [Language::Korean, Language::English] {
            for route in Route::RAIL {
                for needs_key in [None, Some(Route::Review)] {
                    let mut app = long();
                    app.size = Size::new(width, height);
                    app.prefs.language = language;
                    app.prefs.route = route;
                    app.needs_key = needs_key;
                    app.voice.phase = Phase::On(Echo::PushToTalk);
                    app.voice.stopped = true;
                    app.voice.partial = "말하는 중인 아주 긴 문장 ".repeat(8);
                    app.graphics = Some("Vulkan · A graphics card with quite a long name".into());
                    let name = format!("{width}x{height} {language:?} {route:?} {needs_key:?}");
                    check(&app, &name);
                }
            }
        }
    }
}

#[test]
fn a_long_list_scrolls_and_the_composer_stays() {
    let mut app = App::blank();
    app.size = Size::new(1024.0, 720.0);
    let place = |app: &App| {
        let mut screen = shown(app);
        let composer = screen.find(Id::new(COMPOSER)).unwrap().bounds();
        let Target::Scrollable {
            bounds,
            content_bounds,
            ..
        } = screen.find(Id::new(Route::Brain.path())).unwrap()
        else {
            panic!("the list is a panel");
        };
        (composer, bounds, content_bounds.height > bounds.height)
    };
    let (composer, list, scrolls) = place(&app);
    assert!(!scrolls);
    app.talk = long().talk;
    assert_eq!(place(&app), (composer, list, true));
}

#[test]
fn a_narrow_window_gives_up_the_side_panel() {
    let mut app = App::blank();
    for (width, shows) in [(1024.0, false), (1440.0, true)] {
        app.size = Size::new(width, 920.0);
        assert_eq!(shown(&app).find(Id::new(DETAILS)).is_ok(), shows);
    }
}

#[test]
fn a_dialog_keeps_clicks_from_the_page() {
    let mut app = App::blank();
    app.needs_key = Some(Route::Review);
    let mut screen = shown(&app);
    let _ = screen.click(Text::Memory.of(app.prefs.language));
    screen
        .click(Text::OpenStudio.of(app.prefs.language))
        .unwrap();
    let messages: Vec<Message> = screen.into_messages().collect();
    assert!(
        matches!(messages[..], [Message::OpenStudio(Route::Review)]),
        "{messages:?}"
    );
}

/// The window as a screen reader gets it: the role and the name of everything.
fn heard(app: &App) -> Vec<(Role, String)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let renderer = runtime
        .block_on(iced::Renderer::new(
            look::FONT,
            16.0.into(),
            Some("tiny-skia"),
        ))
        .unwrap();
    let mut view = screen(app);
    let mut tree = Tree::new(&view);
    let limits = layout::Limits::new(Size::ZERO, app.size);
    let node = view.as_widget_mut().layout(&mut tree, &renderer, &limits);
    let mut reader = read::<Message>();
    view.as_widget_mut().operate(
        &mut tree,
        Layout::new(&node),
        &renderer,
        &mut operation::black_box(&mut reader),
    );
    let operation::Outcome::Some(page) = reader.finish() else {
        panic!("the window can be read");
    };
    let page: Page<Message> = page;
    let nodes = page.update("window", 1.0).nodes.into_iter();
    nodes
        .map(|(_, node)| {
            let name = node.label().or(node.value()).unwrap_or_default();
            (node.role(), name.to_owned())
        })
        .collect()
}

#[test]
fn a_plan_can_be_decided_and_an_answer_stopped() {
    let mut app = App::blank();
    let _ = app.talk.begin("파일을 만들어 줘", false);
    app.talk.hear(vec![planned()]);
    let language = app.prefs.language;
    let mut screen = shown(&app);
    for words in [Text::PlanApprove, Text::PlanDecline, Text::Stop] {
        screen.click(words.of(language)).unwrap();
    }
    let messages: Vec<Message> = screen.into_messages().collect();
    assert!(
        matches!(
            messages[..],
            [
                Message::Decide {
                    turn: 1,
                    approve: true
                },
                Message::Decide {
                    turn: 1,
                    approve: false
                },
                Message::StopAnswer
            ]
        ),
        "{messages:?}"
    );
}

#[test]
fn a_screen_reader_hears_every_control() {
    for language in [Language::Korean, Language::English] {
        let mut app = App::blank();
        app.prefs.language = language;
        app.size = Size::new(1024.0, 720.0);
        let all = heard(&app);
        assert!(all.iter().all(|(_, name)| !name.is_empty()), "{all:?}");
        let has = |role, text: Text| all.contains(&(role, text.of(language).to_owned()));
        for route in Route::RAIL {
            assert!(has(Role::Tab, route.title()), "{route:?}");
        }
        assert!(has(Role::MultilineTextInput, Text::Composer));
        for button in [
            Text::Send,
            Text::Talk,
            Text::Details,
            Text::Shade,
            Text::Language,
        ] {
            assert!(has(Role::Button, button), "{button:?}");
        }
        app.needs_key = Some(Route::Review);
        let all = heard(&app);
        let has = |role, text: Text| all.contains(&(role, text.of(language).to_owned()));
        assert!(has(Role::AlertDialog, Text::KeyTitle) && has(Role::Button, Text::OpenStudio));
        assert!(
            !has(Role::Button, Text::Send),
            "the page waits behind the dialog"
        );
    }
}
