//! Keeps the keys of an input method apart from the keys of the application.
//!
//! The Enter that ends a Hangul syllable must not also send the message, and a click that leaves
//! the field must not lose the syllable that is still being composed.

use std::time::{Duration, Instant};

/// How long a commit still owns the key that caused it. Windows and X11 deliver that key after
/// the text, in a later event; two strokes of a person are further apart.
const SAME_STROKE: Duration = Duration::from_millis(40);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal<'a> {
    Opened,
    Preedit(&'a str),
    Commit(&'a str),
    Closed,
}

/// What one text field knows about the text that is being composed in it.
#[derive(Debug, Default)]
pub struct Composition {
    preedit: String,
    committed: Option<Instant>,
    flushed: Option<String>,
    resetting: bool,
}

impl Composition {
    /// Takes a signal of the input method. Returns whether the field should see it too.
    pub fn hear(&mut self, signal: Signal<'_>, now: Instant) -> bool {
        match signal {
            Signal::Opened => {
                self.preedit.clear();
                self.flushed = None;
                true
            }
            Signal::Closed => {
                self.preedit.clear();
                self.resetting = false;
                true
            }
            Signal::Preedit(text) => {
                if self.resetting && !text.is_empty() {
                    return false;
                }
                if !text.is_empty() {
                    self.flushed = None;
                }
                text.clone_into(&mut self.preedit);
                true
            }
            Signal::Commit(text) => {
                self.preedit.clear();
                if self.flushed.take().is_some_and(|flushed| flushed == text) {
                    return false;
                }
                self.committed = Some(now);
                true
            }
        }
    }

    /// Whether Enter and Escape belong to the input method at this moment.
    pub fn owns_keys(&self, now: Instant) -> bool {
        !self.preedit.is_empty()
            || self
                .committed
                .is_some_and(|at| now.saturating_duration_since(at) < SAME_STROKE)
    }

    /// Ends the composition because the person leaves the field. Returns the text to insert.
    ///
    /// The input method must be closed once after this, or it goes on with the same text.
    pub fn flush(&mut self) -> Option<String> {
        if self.preedit.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.preedit);
        self.flushed = Some(text.clone());
        self.resetting = true;
        Some(text)
    }

    /// Whether the input method must be closed for one frame. Asking answers the need.
    pub fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.resetting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATER: Duration = Duration::from_millis(200);

    fn composing(syllables: &[&str]) -> (Composition, Instant) {
        let mut composition = Composition::default();
        let now = Instant::now();
        assert!(composition.hear(Signal::Opened, now));
        for syllable in syllables {
            assert!(composition.hear(Signal::Preedit(syllable), now));
        }
        (composition, now)
    }

    #[test]
    fn enter_belongs_to_the_syllable_until_the_next_stroke() {
        let (mut composition, now) = composing(&["ㅎ", "하", "한"]);
        assert!(composition.owns_keys(now + LATER));
        assert!(composition.hear(Signal::Preedit(""), now));
        assert!(composition.hear(Signal::Commit("한"), now));
        assert!(composition.owns_keys(now));
        assert!(!composition.owns_keys(now + LATER));
    }

    #[test]
    fn a_syllable_that_is_erased_gives_the_keys_back() {
        let (mut composition, now) = composing(&["ㄱ"]);
        composition.hear(Signal::Preedit(""), now);
        assert!(!composition.owns_keys(now));
        assert_eq!(composition.flush(), None);
    }

    #[test]
    fn a_syllable_moves_on_while_the_next_one_begins() {
        let (mut composition, now) = composing(&["간"]);
        composition.hear(Signal::Preedit(""), now);
        assert!(composition.hear(Signal::Commit("가"), now));
        assert!(composition.hear(Signal::Preedit("나"), now));
        assert!(composition.owns_keys(now + LATER));
        assert_eq!(composition.flush().as_deref(), Some("나"));
    }

    #[test]
    fn a_click_keeps_the_syllable_once() {
        let (mut composition, now) = composing(&["글"]);
        assert_eq!(composition.flush().as_deref(), Some("글"));
        assert_eq!(composition.flush(), None);
        assert!(!composition.hear(Signal::Preedit("글"), now), "late echo");
        assert!(composition.take_reset());
        assert!(!composition.take_reset());
        composition.hear(Signal::Preedit(""), now);
        assert!(!composition.hear(Signal::Commit("글"), now), "late commit");
        composition.hear(Signal::Closed, now);
        composition.hear(Signal::Opened, now);
        assert!(composition.hear(Signal::Preedit("글"), now));
        assert!(composition.hear(Signal::Commit("글"), now), "typed again");
    }

    #[test]
    fn closing_forgets_the_text() {
        let (mut composition, now) = composing(&["ㅏ"]);
        composition.hear(Signal::Closed, now);
        assert!(!composition.owns_keys(now));
        assert_eq!(composition.flush(), None);
    }
}
