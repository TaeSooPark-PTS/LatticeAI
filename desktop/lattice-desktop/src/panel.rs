//! The only place that makes something scroll.
//!
//! The window itself never scrolls: each panel scrolls its own content and keeps its own place.

use std::collections::HashMap;

use iced::widget::operation::{scroll_to, AbsoluteOffset};
use iced::widget::{scrollable, Id};
use iced::{Element, Fill, Task};

use crate::app::Message;

pub fn scroll<'a>(
    id: &'static str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    scrollable(content)
        .id(Id::new(id))
        .width(Fill)
        .height(Fill)
        .on_scroll(move |view| Message::Scrolled(id, view.absolute_offset()))
        .into()
}

/// Where each panel was when it was last seen.
#[derive(Debug, Default)]
pub struct Places(HashMap<&'static str, AbsoluteOffset>);

impl Places {
    pub fn keep(&mut self, id: &'static str, offset: AbsoluteOffset) {
        self.0.insert(id, offset);
    }

    /// Returns every panel that is shown to its place. Panels that are not shown ignore it.
    pub fn restore(&self) -> Task<Message> {
        Task::batch(
            self.0
                .iter()
                .map(|(id, offset)| scroll_to(Id::new(id), *offset)),
        )
    }
}
