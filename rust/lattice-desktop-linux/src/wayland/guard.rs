//! What the input guard does with a button or key that was left down.
//!
//! The guard cannot see or send any input here. It ends the worker, and the
//! compositor lets go of what the worker held once its connection is gone.

use std::time::Duration;

use lattice_control_core::held::{GuardPlatform, HeldInput};
use lattice_sys::clock;

use crate::caps::WaylandCaps;

const END_LIMIT: Duration = Duration::from_millis(500);

/// The end of the worker, which is all that the guard has on Wayland.
pub struct Hands {
    lets_go: bool,
    ended: bool,
}

impl Hands {
    pub fn new(caps: &WaylandCaps) -> Self {
        Self::with(caps.holding)
    }

    /// `lets_go` tells whether the compositor is known to release what an ended program held.
    pub fn with(lets_go: bool) -> Self {
        Self {
            lets_go,
            ended: false,
        }
    }
}

impl GuardPlatform for Hands {
    fn end_worker(&mut self, pid: u32, start: u64) -> bool {
        self.ended = clock::end_process(pid, start, END_LIMIT);
        self.ended
    }

    fn is_down(&mut self, _: &HeldInput) -> bool {
        true
    }

    fn is_physically_down(&mut self, _: &HeldInput) -> bool {
        false
    }

    fn press_escape(&mut self) -> bool {
        false
    }

    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        false
    }

    fn release(&mut self, _: &HeldInput) -> bool {
        self.ended && self.lets_go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::{derive, Compositor, RemoteDesktop, ScreenCast, Tree, WaylandFacts};
    use lattice_control_core::held::{recover, Gesture, HeldInputLedger, Outcome};

    fn outcome(compositor: Compositor, gesture: Gesture) -> Outcome {
        let caps = derive(&WaylandFacts {
            compositor,
            screen_cast: Some(ScreenCast {
                version: 5,
                sources: 7,
                cursors: 7,
            }),
            remote_desktop: Some(RemoteDesktop {
                version: 2,
                devices: 7,
            }),
            shortcuts: Some(1),
            layer_shell: false,
            pipewire: true,
            tree: Tree::Full,
        });
        let mut worker = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("a worker");
        let started = clock::process_started(worker.id()).expect("its start");
        let ledger = HeldInputLedger::default();
        ledger.open_session([1; 16], worker.id(), started);
        let slot = ledger
            .intend(gesture, 0x110, (1.0, 2.0), 1, 0, ledger.abort_epoch())
            .expect("a slot");
        ledger.posted(slot).expect("posted");
        let reaper = std::thread::spawn(move || worker.wait());
        let outcomes = recover(&ledger, &mut Hands::new(&caps)).expect("the abort");
        reaper.join().expect("thread").expect("the end");
        outcomes[0].1
    }

    #[test]
    fn only_a_compositor_that_is_known_to_let_go_counts_as_released() {
        assert_eq!(
            outcome(Compositor::Gnome, Gesture::Press),
            Outcome::Released
        );
        assert_eq!(
            outcome(Compositor::Gnome, Gesture::Drag),
            Outcome::ReleasedUnproven
        );
        assert_eq!(outcome(Compositor::Kde, Gesture::Press), Outcome::Stuck);
    }
}
