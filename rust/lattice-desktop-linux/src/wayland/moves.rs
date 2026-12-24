//! Tells the pointer's own moves from those of the person.
//!
//! Nobody may listen to the keyboard or the mouse here. What is left is the
//! pointer in the picture of the shared window: when it moves and this program
//! did not move it, the person did.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lattice_control_core::port::InputWatch;

use crate::geometry::Pixel;

/// A hand on the table shakes the mouse this much.
const SHAKES: i64 = 3;
const FOREIGN: i64 = 0;

#[derive(Default)]
struct State {
    own: bool,
    at: Option<Pixel>,
    next: u64,
    watches: Vec<(u64, InputWatch)>,
}

#[derive(Default)]
pub(crate) struct Moves {
    state: Mutex<State>,
    acts: AtomicU64,
}

/// Ends a watch when it goes away.
pub(crate) struct Watching {
    moves: Arc<Moves>,
    id: u64,
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.moves.lock().watches.retain(|(id, _)| *id != self.id);
    }
}

/// As long as this lives, the pointer moves for this program.
pub(crate) struct Own<'a>(&'a Moves);

impl Drop for Own<'_> {
    fn drop(&mut self) {
        self.0.lock().own = false;
    }
}

pub(crate) fn is_near(a: Pixel, b: Pixel, tolerance: i64) -> bool {
    (a.x - b.x).abs() <= tolerance && (a.y - b.y).abs() <= tolerance
}

impl Moves {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn watch(self: &Arc<Self>, watch: InputWatch) -> Watching {
        let mut state = self.lock();
        state.next += 1;
        let id = state.next;
        state.watches.push((id, watch));
        Watching {
            moves: self.clone(),
            id,
        }
    }

    pub(crate) fn by_program(&self) -> Own<'_> {
        self.acts.fetch_add(1, Ordering::SeqCst);
        self.lock().own = true;
        Own(self)
    }

    /// Counts how often this program has acted.
    pub(crate) fn acts(&self) -> u64 {
        self.acts.load(Ordering::SeqCst)
    }

    /// Hears where the pointer is now. A pointer that is gone says nothing,
    /// because programs hide it while somebody types.
    pub(crate) fn hear(&self, place: Option<Pixel>) {
        let Some(place) = place else {
            return;
        };
        let by_hand = {
            let mut state = self.lock();
            let moved = !state.at.is_some_and(|at| is_near(at, place, SHAKES));
            if moved || state.own {
                state.at = Some(place);
            }
            moved && !state.own
        };
        if by_hand {
            self.tell();
        }
    }

    /// Reports that the person took over.
    pub(crate) fn tell(&self) {
        let watches: Vec<InputWatch> = self
            .lock()
            .watches
            .iter()
            .map(|(_, watch)| watch.clone())
            .collect();
        for watch in watches {
            watch(FOREIGN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_moves_that_this_program_did_not_make_count() {
        let moves = Arc::new(Moves::default());
        let heard = Arc::new(AtomicU64::new(0));
        let count = heard.clone();
        let watching = moves.watch(Arc::new(move |marker| {
            assert_eq!(marker, FOREIGN);
            count.fetch_add(1, Ordering::SeqCst);
        }));
        let at = |x| Some(Pixel { x, y: 10 });
        let own = moves.by_program();
        moves.hear(at(10));
        moves.hear(at(200));
        drop(own);
        moves.hear(at(202));
        moves.hear(None);
        moves.hear(at(201));
        assert_eq!(heard.load(Ordering::SeqCst), 0);
        moves.hear(at(204));
        assert_eq!(heard.load(Ordering::SeqCst), 1);
        moves.hear(at(100));
        assert_eq!(heard.load(Ordering::SeqCst), 2);
        drop(watching);
        moves.hear(at(300));
        assert_eq!(heard.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_slow_hand_is_noticed_too() {
        let moves = Arc::new(Moves::default());
        drop(moves.by_program());
        moves.hear(Some(Pixel { x: 0, y: 0 }));
        let heard = Arc::new(AtomicU64::new(0));
        let count = heard.clone();
        let _watching = moves.watch(Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        for x in 1..=8 {
            moves.hear(Some(Pixel { x, y: 0 }));
        }
        assert_eq!(heard.load(Ordering::SeqCst), 2);
        assert_eq!(moves.acts(), 1);
    }
}
