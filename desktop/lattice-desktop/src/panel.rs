//! The only place that makes something scroll.
//!
//! The window itself never scrolls: each panel scrolls its own content and keeps its own place.

use std::collections::HashMap;

use iced::widget::operation::{scroll_to, AbsoluteOffset};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{scrollable, Id};
use iced::{Element, Fill, Task};

use crate::app::Message;
use crate::look;

/// This close to its end, a panel counts as being there.
const NEAR: f32 = 24.0;

pub fn scroll<'a>(
    id: &'static str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let bar = Scrollbar::new().width(6).scroller_width(6).margin(2);
    scrollable(content)
        .direction(Direction::Vertical(bar))
        .style(look::scroller)
        .id(Id::new(id))
        .width(Fill)
        .height(Fill)
        .on_scroll(move |view| {
            let offset = view.absolute_offset();
            let left = view.content_bounds().height - view.bounds().height - offset.y;
            Message::Scrolled(id, offset, left < NEAR)
        })
        .into()
}

/// Where each panel was when it was last seen.
#[derive(Debug, Default)]
pub struct Places(HashMap<&'static str, AbsoluteOffset>);

impl Places {
    /// Returns where the panel was before.
    pub fn keep(&mut self, id: &'static str, offset: AbsoluteOffset) -> AbsoluteOffset {
        self.0.insert(id, offset).unwrap_or_default()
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
