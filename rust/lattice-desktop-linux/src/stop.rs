//! The shortcut that stops all work at once.
//!
//! On X11 this program hears the keyboard itself. A Wayland desktop lets no
//! program listen, so there the desktop hears the shortcut and tells this
//! program, once the person agreed to it together with the shared window.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lattice_control_core::chord::KeyChord;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::HarnessResult;

use crate::x11::{server, watch};

static SWITCHES: Mutex<Vec<(u64, AtomicKillSwitch)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn switches() -> MutexGuard<'static, Vec<(u64, AtomicKillSwitch)>> {
    SWITCHES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps a switch tied to the shortcut until it is dropped.
#[derive(Debug)]
pub enum StopGuard {
    Heard(watch::WatchGuard),
    Told(Told),
}

/// Unties a switch from the shortcut of the desktop.
#[derive(Debug)]
pub struct Told(u64);

impl Drop for Told {
    fn drop(&mut self) {
        switches().retain(|(id, _)| *id != self.0);
    }
}

/// Engages `switch` when the person presses the shortcut. On Wayland the person
/// chooses the keys in the question of the desktop, so `chord` counts only on X11.
pub fn register_hotkey(switch: AtomicKillSwitch, chord: KeyChord) -> HarnessResult<StopGuard> {
    let named = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    if server::is_wayland(
        named("XDG_SESSION_TYPE").as_deref(),
        named("WAYLAND_DISPLAY").as_deref(),
    ) {
        return Ok(StopGuard::Told(tell(switch)));
    }
    watch::register_hotkey(switch, chord).map(StopGuard::Heard)
}

fn tell(switch: AtomicKillSwitch) -> Told {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    switches().push((id, switch));
    Told(id)
}

/// The desktop heard the shortcut.
pub(crate) fn pressed() {
    let all: Vec<AtomicKillSwitch> = switches()
        .iter()
        .map(|(_, switch)| switch.clone())
        .collect();
    for switch in all {
        switch.engage("kill switch hotkey pressed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_stops_every_switch_that_is_still_tied() {
        let (kept, dropped) = (AtomicKillSwitch::new(), AtomicKillSwitch::new());
        let _tied = tell(kept.clone());
        drop(tell(dropped.clone()));
        pressed();
        assert!(kept.engaged() && kept.is_stopped());
        assert!(!dropped.engaged());
    }
}
