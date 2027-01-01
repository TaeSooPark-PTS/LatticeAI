//! Moves the keyboard between everything that takes it, and keeps it inside an open dialog.

use std::any::Any;
use std::marker::PhantomData;

use accesskit::Role;
use iced::advanced::widget::operation::{Focusable, Outcome};
use iced::advanced::widget::{Id, Operation};
use iced::Rectangle;

use crate::spoken::Meaning;

struct Survey<Message> {
    forward: bool,
    /// Whether each focusable is in a dialog, and whether it has the focus.
    all: Vec<(bool, bool)>,
    inside: bool,
    enters: bool,
    message: PhantomData<fn() -> Message>,
}

struct Put {
    target: usize,
    at: usize,
}

/// Focuses the next or the previous widget.
pub fn step<Message: 'static, T: 'static>(forward: bool) -> impl Operation<T> {
    Survey::<Message> {
        forward,
        all: Vec::new(),
        inside: false,
        enters: false,
        message: PhantomData,
    }
}

/// Focuses the widget at a place in the order of the keyboard.
pub fn focus_at<T>(target: usize) -> impl Operation<T> {
    Put { target, at: 0 }
}

impl<T> Operation<T> for Put {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if self.at == self.target {
            state.focus();
        } else {
            state.unfocus();
        }
        self.at += 1;
    }
}

impl<Message> Survey<Message> {
    fn target(&self) -> Option<usize> {
        let dialog = self.all.iter().any(|(inside, _)| *inside);
        let open: Vec<usize> = (0..self.all.len())
            .filter(|at| !dialog || self.all[*at].0)
            .collect();
        let now = open.iter().position(|at| self.all[*at].1);
        let next = match (now, self.forward) {
            (None, true) => 0,
            (None, false) => open.len().checked_sub(1)?,
            (Some(now), true) => (now + 1) % open.len(),
            (Some(now), false) => (now + open.len() - 1) % open.len(),
        };
        open.get(next).copied()
    }
}

impl<Message: 'static, T: 'static> Operation<T> for Survey<Message> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        let before = self.inside;
        self.inside |= std::mem::take(&mut self.enters);
        operate(self);
        self.inside = before;
    }

    fn container(&mut self, _: Option<&Id>, _: Rectangle) {
        self.enters = false;
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.all.push((self.inside, state.is_focused()));
    }

    fn custom(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Any) {
        let meaning = state.downcast_ref::<Meaning<Message>>();
        self.enters = meaning.is_some_and(|meaning| meaning.role == Role::AlertDialog);
    }

    fn finish(&self) -> Outcome<T> {
        self.target().map_or(Outcome::None, |target| {
            Outcome::Chain(Box::new(Put { target, at: 0 }))
        })
    }
}
