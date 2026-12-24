//! Notes of a meeting: what was said, when, and what somebody took on.
//!
//! Sound is cut into spans of speech, each span is written down once, and every action item
//! points back to the moment in which it was said. The notes are a suggestion. Nothing here
//! writes to the graph.

mod actions;
mod cut;
mod due;
mod notes;
mod recorder;

pub use actions::{action_in, Action, Owner};
pub use cut::{Cutter, Span};
pub use due::{due_in, Day, Due};
pub use notes::{notes, ActionItem, Evidence, Meeting, MeetingNotes};
pub use recorder::{Recorder, Segment, Source, Written};
