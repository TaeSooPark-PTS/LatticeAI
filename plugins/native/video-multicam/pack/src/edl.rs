//! Writes the timeline as a CMX 3600 edit decision list, which editing programs import.

use crate::timecode::Timecode;

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Name of the file, or `None` for black.
    pub clip: Option<String>,
    pub source_in: Timecode,
    pub record_in: Timecode,
    pub frames: u64,
}

pub fn write(title: &str, events: &[Event]) -> String {
    let drop = events.first().is_some_and(|event| event.record_in.drop);
    let mut text = format!(
        "TITLE: {title}\nFCM: {}\n",
        if drop { "DROP FRAME" } else { "NON-DROP FRAME" }
    );
    for (index, event) in events.iter().enumerate() {
        let reel = if event.clip.is_some() { "AX" } else { "BL" };
        text += &format!(
            "\n{:03}  {reel:<8} V     C        {} {} {} {}\n",
            index + 1,
            event.source_in,
            event.source_in.later(event.frames),
            event.record_in,
            event.record_in.later(event.frames),
        );
        if let Some(clip) = &event.clip {
            text += &format!("* FROM CLIP NAME: {}\n", clip.replace(['\n', '\r'], " "));
        }
    }
    text
}
