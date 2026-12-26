//! The newest text that was copied, unless the program that copied it marked it as private.
//!
//! An X server tells every program about a copy. A Wayland compositor tells
//! only where it knows a data control protocol, which the one of GNOME does not.

mod wayland;
mod x11;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lattice_harness_api::HarnessResult;

/// The most bytes that are read from a program.
const LONGEST: usize = 256 * 1024;
/// How long a program may take to hand over what it copied.
const PATIENCE: Duration = Duration::from_millis(500);
/// How long a desktop that was not found is not looked for again.
const REST: Duration = Duration::from_secs(20);
/// The mark that password managers put on what must not be kept.
const PRIVATE: &str = "x-kde-passwordManagerHint";

trait Board: Send {
    /// A number that grows with every copy.
    fn change(&mut self) -> HarnessResult<i64>;
    fn front(&mut self) -> Option<String>;
    fn text(&mut self) -> HarnessResult<Option<String>>;
}

#[derive(Default)]
struct State {
    board: Option<Box<dyn Board>>,
    missed: Option<Instant>,
    /// Copies that were counted by boards that are gone.
    counted: i64,
    newest: i64,
}

/// The clipboard of the desktop that this process belongs to.
#[derive(Default)]
pub struct Copies(Mutex<State>);

impl Copies {
    fn with<T>(
        &self,
        asked: impl FnOnce(&mut dyn Board, i64) -> HarnessResult<(T, i64)>,
    ) -> Option<T> {
        let mut state = self.locked();
        if state.board.is_none() {
            if state.missed.is_some_and(|missed| missed.elapsed() < REST) {
                return None;
            }
            state.board = open().ok();
            state.missed = state.board.is_none().then(Instant::now);
            state.counted = state.newest;
        }
        let counted = state.counted;
        match asked(state.board.as_deref_mut()?, counted) {
            Ok((answer, newest)) => {
                state.newest = newest.max(state.newest);
                Some(answer)
            }
            Err(_) => {
                state.board = None;
                state.missed = Some(Instant::now());
                None
            }
        }
    }

    fn locked(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this desktop tells about copies.
    pub fn is_ready(&self) -> bool {
        self.change().is_some()
    }

    /// A number that grows with every copy.
    pub fn change(&self) -> Option<i64> {
        self.with(|board, counted| {
            let change = counted + board.change()?;
            Ok((change, change))
        })
    }

    /// The application in front, which is most likely the one that copied.
    pub fn front(&self) -> Option<String> {
        self.with(|board, _| Ok((board.front(), 0))).flatten()
    }

    /// The copied text. The marks are looked at first, and a marked text is never read.
    pub fn text(&self) -> Option<String> {
        self.with(|board, _| Ok((board.text()?, 0))).flatten()
    }
}

fn open() -> HarnessResult<Box<dyn Board>> {
    x11::Copied::open()
        .map(|board| Box::new(board) as Box<dyn Board>)
        .or_else(|_| wayland::Copied::open().map(|board| Box::new(board) as Box<dyn Board>))
}

fn is_private<'a>(mut kinds: impl Iterator<Item = &'a str>) -> bool {
    kinds.any(|kind| kind.eq_ignore_ascii_case(PRIVATE))
}

/// The text of `bytes`, unless there is more of it than was asked for.
fn readable(bytes: Vec<u8>) -> Option<String> {
    (bytes.len() <= LONGEST)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
        .filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_copy_is_private_and_a_long_or_broken_one_is_no_text() {
        assert!(is_private(
            ["text/plain", "x-kde-passwordmanagerhint"].into_iter()
        ));
        assert!(!is_private(["text/plain", "UTF8_STRING"].into_iter()));
        assert_eq!(readable("초안".into()).as_deref(), Some("초안"));
        assert_eq!(readable(vec![b'a'; LONGEST + 1]), None);
        assert_eq!(readable(vec![0xff]), None);
        assert_eq!(readable(Vec::new()), None);
    }
}
