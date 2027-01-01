use accesskit::{Action, Rect, TreeId};
use accesskit_consumer::Tree as Spoken;
use iced::advanced::widget::{operation, Operation, Tree};
use iced::advanced::{layout, Layout};
use iced::widget::{button, column, scrollable, text, text_editor};
use iced::{Element, Rectangle, Size, Theme};

use super::*;

#[derive(Debug, Clone, PartialEq)]
enum Message {
    Open,
    Close,
    Edit(text_editor::Action),
}

type View<'a> = Element<'a, Message, Theme, ()>;

struct Window<'a> {
    view: View<'a>,
    tree: Tree,
    node: layout::Node,
}

impl<'a> Window<'a> {
    fn new(view: impl Into<View<'a>>) -> Self {
        let mut view = view.into();
        let mut tree = Tree::new(&view);
        let limits = layout::Limits::new(Size::ZERO, Size::new(400.0, 300.0));
        let node = view.as_widget_mut().layout(&mut tree, &(), &limits);
        Self { view, tree, node }
    }

    fn run<T: 'static>(&mut self, operation: impl Operation<T> + 'static) -> Option<T> {
        let mut operation: Box<dyn Operation<T>> = Box::new(operation);
        loop {
            self.view.as_widget_mut().operate(
                &mut self.tree,
                Layout::new(&self.node),
                &(),
                &mut operation::black_box(operation.as_mut()),
            );
            match operation.finish() {
                operation::Outcome::None => return None,
                operation::Outcome::Some(value) => return Some(value),
                operation::Outcome::Chain(next) => operation = next,
            }
        }
    }

    fn page(&mut self) -> Page<Message> {
        self.run(read()).unwrap()
    }

    /// The label of what has the focus, as a screen reader finds it.
    fn focus(&mut self) -> Option<String> {
        let tree = Spoken::new(self.page().update("window", 1.0), true);
        tree.state().focus()?.label()
    }

    fn step(&mut self, forward: bool) -> Option<String> {
        self.run(step::<Message, ()>(forward));
        self.focus()
    }
}

fn open(label: &str) -> spoken::Spoken<'_, Message, Theme, ()> {
    control(
        label,
        Message::Open,
        button(text(label)).on_press(Message::Open),
    )
}

#[test]
fn a_reader_finds_names_values_and_places() {
    let draft = text_editor::Content::with_text("안녕");
    let editor = text_editor(&draft).on_action(Message::Edit);
    let mut window = Window::new(region(
        Role::Group,
        "all",
        column![text("words"), open("first"), field("note", "안녕", editor)],
    ));
    let page = window.page();
    let update = page.update("window", 2.0);
    let node = |role: Role| {
        update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == role)
            .unwrap()
    };
    assert_eq!(node(Role::Label).1.value(), Some("words"));
    let (note, _) = node(Role::MultilineTextInput);
    assert_eq!(node(Role::MultilineTextInput).1.value(), Some("안녕"));
    assert_eq!(page.place(*note), Some(1));
    let (first, control) = node(Role::Button);
    assert!(control.supports_action(Action::Click));
    assert_eq!(page.press(*first), Some(Message::Open));
    assert_eq!(page.press(*note), None);
    assert_eq!(update.nodes.len(), 5);

    let tree = Spoken::new(update.clone(), true);
    let first = tree
        .state()
        .node_by_tree_local_id(*first, TreeId::ROOT)
        .unwrap();
    let inner = control.bounds().unwrap();
    let outer = first.bounding_box().unwrap();
    assert!(inner.height() > 0.0);
    let doubled = Rect::new(
        2.0 * inner.x0,
        2.0 * inner.y0,
        2.0 * inner.x1,
        2.0 * inner.y1,
    );
    assert_eq!(outer, doubled);
}

#[test]
fn names_stay_when_something_comes_before_them() {
    let names = |view: View<'_>| -> Vec<NodeId> {
        let update = Window::new(view).page().update("window", 1.0);
        let buttons = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button);
        buttons.map(|(id, _)| *id).collect()
    };
    let short = names(column![open("a"), open("a")].into());
    let long = names(column![open("new"), open("a"), open("a")].into());
    assert_ne!(short[0], short[1]);
    assert_eq!(short, long[1..]);
}

#[test]
fn a_scrolled_place_is_where_it_is_seen() {
    let rows = column((0..40).map(|_| text("row").height(20).into()));
    let id = iced::widget::Id::new("list");
    let mut window = Window::new(scrollable(rows).id(id.clone()).height(100));
    let top = |window: &mut Window<'_>| {
        let update = window.page().update("window", 1.0);
        let (_, row) = &update.nodes[1];
        row.bounds().unwrap().y0
    };
    assert_eq!(top(&mut window), 0.0);
    let to = operation::scrollable::AbsoluteOffset {
        x: None,
        y: Some(60.0),
    };
    window.run(operation::scrollable::scroll_to::<()>(id, to));
    assert_eq!(top(&mut window), -60.0);
}

#[test]
fn tab_goes_around_in_both_directions() {
    let mut window = Window::new(column![open("one"), open("two"), open("three")]);
    let forward: Vec<_> = (0..4).map(|_| window.step(true).unwrap()).collect();
    assert_eq!(forward, ["one", "two", "three", "one"]);
    assert_eq!(window.step(false).unwrap(), "three");
    window.run(focus_at::<()>(1));
    assert_eq!(window.focus().unwrap(), "two");
}

#[test]
fn a_dialog_keeps_the_keyboard_and_the_reader() {
    let close = control("close", Message::Close, text("x"));
    let dialog = region(Role::AlertDialog, "question", column![close, open("yes")]);
    let mut window = Window::new(column![open("page"), dialog, open("after")]);
    window.run(focus_at::<()>(0));
    assert_eq!(window.focus().unwrap(), "question");
    let steps: Vec<_> = (0..3).map(|_| window.step(true).unwrap()).collect();
    assert_eq!(steps, ["close", "yes", "close"]);
    let update = window.page().update("window", 1.0);
    let labels: Vec<_> = update
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    assert_eq!(labels, ["window", "question", "close", "yes"]);
}

#[test]
fn enter_and_space_press_what_has_the_focus() {
    use iced::advanced::{clipboard, mouse, Shell};
    use iced::keyboard::key::{Named, NativeCode, Physical};
    use iced::keyboard::{Event, Key, Location, Modifiers};

    let mut window = Window::new(open("one"));
    let press = |window: &mut Window<'_>, named, repeat| {
        let key = Key::Named(named);
        let event = iced::Event::Keyboard(Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Unidentified(NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: None,
            repeat,
        });
        let mut messages = Vec::new();
        window.view.as_widget_mut().update(
            &mut window.tree,
            &event,
            Layout::new(&window.node),
            mouse::Cursor::Unavailable,
            &(),
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &Rectangle::INFINITE,
        );
        messages
    };
    assert_eq!(press(&mut window, Named::Enter, false), []);
    window.step(true);
    for named in [Named::Enter, Named::Space] {
        assert_eq!(press(&mut window, named, false), [Message::Open]);
        assert_eq!(press(&mut window, named, true), []);
    }
    assert_eq!(press(&mut window, Named::Tab, false), []);
}
