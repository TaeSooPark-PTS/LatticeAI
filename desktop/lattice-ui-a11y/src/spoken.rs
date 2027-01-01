//! Gives a widget a name, a role and a place in the order of the keyboard.

use accesskit::Role;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::keyboard::{self, key::Named, Key};
use iced::theme::Base;
use iced::{border, touch, Color, Element, Event, Length, Rectangle, Size, Vector};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Control,
    Field,
    Region,
}

/// What a screen reader says about a widget.
#[derive(Debug, Clone)]
pub struct Meaning<Message> {
    pub(crate) kind: Kind,
    pub(crate) role: Role,
    pub(crate) label: String,
    pub(crate) value: Option<String>,
    pub(crate) chosen: Option<bool>,
    pub(crate) press: Option<Message>,
}

#[derive(Debug, Default)]
struct Ring(bool);

impl Focusable for Ring {
    fn is_focused(&self) -> bool {
        self.0
    }

    fn focus(&mut self) {
        self.0 = true;
    }

    fn unfocus(&mut self) {
        self.0 = false;
    }
}

pub struct Spoken<'a, Message, Theme = iced::Theme, Renderer = iced::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    meaning: Meaning<Message>,
}

fn spoken<'a, Message, Theme, Renderer>(
    kind: Kind,
    role: Role,
    label: impl Into<String>,
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Spoken<'a, Message, Theme, Renderer> {
    Spoken {
        content: content.into(),
        meaning: Meaning {
            kind,
            role,
            label: label.into(),
            value: None,
            chosen: None,
            press: None,
        },
    }
}

/// Something to press, with the mouse through `content` and with Enter or Space through this.
pub fn control<'a, Message, Theme, Renderer>(
    label: impl Into<String>,
    press: Message,
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Spoken<'a, Message, Theme, Renderer> {
    let mut control = spoken(Kind::Control, Role::Button, label, content);
    control.meaning.press = Some(press);
    control
}

/// A text field. `content` holds exactly one widget that takes the focus.
pub fn field<'a, Message, Theme, Renderer>(
    label: impl Into<String>,
    value: impl Into<String>,
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Spoken<'a, Message, Theme, Renderer> {
    let mut field = spoken(Kind::Field, Role::MultilineTextInput, label, content);
    field.meaning.value = Some(value.into());
    field
}

/// A part of the window. A dialog keeps the keyboard and the reader inside.
pub fn region<'a, Message, Theme, Renderer>(
    role: Role,
    label: impl Into<String>,
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Spoken<'a, Message, Theme, Renderer> {
    spoken(Kind::Region, role, label, content)
}

impl<Message, Theme, Renderer> Spoken<'_, Message, Theme, Renderer> {
    /// Makes it one of several, of which one is chosen.
    #[must_use]
    pub fn tab(mut self, chosen: bool) -> Self {
        self.meaning.role = Role::Tab;
        self.meaning.chosen = Some(chosen);
        self
    }
}

fn presses(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter | Named::Space),
            repeat: false,
            ..
        })
    )
}

fn points(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. })
    )
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Spoken<'_, Message, Theme, Renderer>
where
    Message: Clone + 'static,
    Theme: Base,
    Renderer: iced::advanced::Renderer,
{
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Ring>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Ring::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        if tree.state.downcast_ref::<Ring>().0 {
            let bounds = layout.bounds();
            let ring = theme
                .palette()
                .map_or(Color::WHITE, |palette| palette.primary);
            renderer.with_layer(bounds, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: border::rounded(8).color(ring).width(2),
                        ..renderer::Quad::default()
                    },
                    Color::TRANSPARENT,
                );
            });
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.custom(None, layout.bounds(), &mut self.meaning);
        if self.meaning.kind == Kind::Control {
            let ring = tree.state.downcast_mut::<Ring>();
            operation.focusable(None, layout.bounds(), ring);
        }
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                operation,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let ring = tree.state.downcast_mut::<Ring>();
        if ring.0 && points(event) {
            ring.0 = false;
            shell.request_redraw();
        }
        if ring.0 && presses(event) {
            if let Some(message) = &self.meaning.press {
                shell.publish(message.clone());
                shell.capture_event();
                return;
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Spoken<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'static,
    Theme: Base + 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(spoken: Spoken<'a, Message, Theme, Renderer>) -> Self {
        Self::new(spoken)
    }
}
