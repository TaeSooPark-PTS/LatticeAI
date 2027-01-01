//! Stands around a text field and decides which keys reach it while a syllable is composed.

use std::time::Instant;

use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::keyboard::{self, key::Named, Key};
use iced::{window, Element, Event, Length, Rectangle, Size, Vector};
use lattice_ui_core::ime::{Composition, Signal};

pub struct ImeGuard<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

/// Guards every text field in `content`. Fields that can be left with one click need one guard.
pub fn ime_guard<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> ImeGuard<'a, Message, Theme, Renderer> {
    ImeGuard {
        content: content.into(),
    }
}

fn signal(event: &input_method::Event) -> Signal<'_> {
    match event {
        input_method::Event::Opened => Signal::Opened,
        input_method::Event::Preedit(text, _) => Signal::Preedit(text),
        input_method::Event::Commit(text) => Signal::Commit(text),
        input_method::Event::Closed => Signal::Closed,
    }
}

/// Whether the person leaves the syllable without ending it.
fn leaves(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::ButtonPressed(_)) | Event::Window(window::Event::Unfocused)
    )
}

fn confirms(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter | Named::Escape),
            ..
        })
    )
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for ImeGuard<'_, Message, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Composition>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Composition::default())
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
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let now = Instant::now();
        let composition = tree.state.downcast_mut::<Composition>();
        if let Event::InputMethod(event) = event {
            if !composition.hear(signal(event), now) {
                return;
            }
        }
        if confirms(event) && composition.owns_keys(now) {
            shell.capture_event();
            return;
        }
        let kept = if leaves(event) {
            composition.flush()
        } else {
            None
        };
        let resets = matches!(event, Event::Window(window::Event::RedrawRequested(_)))
            && composition.take_reset();

        let field = &mut tree.children[0];
        let widget = self.content.as_widget_mut();
        let mut pass = |event: &Event, shell: &mut Shell<'_, Message>| {
            widget.update(
                field, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        };
        if let Some(text) = kept {
            for event in [
                input_method::Event::Preedit(String::new(), None),
                input_method::Event::Commit(text),
            ] {
                let mut messages = Vec::new();
                let mut inner = Shell::new(&mut messages);
                pass(&Event::InputMethod(event), &mut inner);
                // WHY: the click or key behind this commit must still reach the other widgets.
                for message in messages {
                    shell.publish(message);
                }
            }
            shell.request_redraw();
        }
        if resets {
            let mut messages = Vec::new();
            let mut inner = Shell::new(&mut messages);
            pass(event, &mut inner);
            *inner.input_method_mut() = InputMethod::Disabled;
            shell.merge(inner, |message| message);
            shell.request_redraw();
        } else {
            pass(event, shell);
        }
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

impl<'a, Message, Theme, Renderer> From<ImeGuard<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(guard: ImeGuard<'a, Message, Theme, Renderer>) -> Self {
        Self::new(guard)
    }
}

#[cfg(test)]
mod tests;
