//! What iced 0.14 does not have: buttons that the keyboard reaches, and a tree of the window for
//! screen readers, given to each system through AccessKit.

mod bridge;
mod focus;
mod page;
mod spoken;

pub use accesskit::{NodeId, Role};
pub use bridge::{attach, detach, focused, show, Ask};
pub use focus::{focus_at, step};
pub use page::{read, Page};
pub use spoken::{control, field, region, Meaning, Spoken};

#[cfg(test)]
mod tests;
