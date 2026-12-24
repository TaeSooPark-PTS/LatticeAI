use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::HarnessResult;

use crate::input::KeyChord;

pub const DEFAULT_KILL_CHORD: &str = "control+option+command+escape";

#[derive(Debug, Default)]
struct State {
    engaged: AtomicBool,
    abort_epoch: AtomicU64,
    reason: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct AtomicKillSwitch {
    state: Arc<State>,
}

impl AtomicKillSwitch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reason(&self) -> Option<String> {
        self.state
            .reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn engagements(&self) -> u64 {
        self.state.abort_epoch.load(Ordering::SeqCst)
    }

    pub fn aborted(&self, epoch: u64) -> bool {
        self.engaged() || self.engagements() != epoch
    }
    pub fn default_chord() -> HarnessResult<KeyChord> {
        KeyChord::parse(DEFAULT_KILL_CHORD)
    }

    pub fn on_key(&self, chord: &KeyChord, key_code: u16, flags: u64) -> bool {
        if chord.matches(key_code, flags) {
            self.engage("kill switch hotkey pressed");
            return true;
        }
        false
    }
}

impl KillSwitch for AtomicKillSwitch {
    fn engaged(&self) -> bool {
        self.state.engaged.load(Ordering::SeqCst)
    }

    fn engage(&self, reason: &str) {
        self.state.engaged.store(true, Ordering::SeqCst);
        self.state.abort_epoch.fetch_add(1, Ordering::SeqCst);
        {
            let mut slot = self
                .state
                .reason
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if slot.is_none() || !self.state.engaged.load(Ordering::SeqCst) {
                slot.replace(reason.to_string());
            }
        }
    }

    fn reset(&self) {
        self.state.engaged.store(false, Ordering::SeqCst);
        self.state
            .reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }
}

#[cfg(target_os = "macos")]
pub use crate::hotkey::HotkeyGuard;

#[cfg(not(target_os = "macos"))]
pub use crate::stub::HotkeyGuard;

#[cfg(target_os = "macos")]
pub fn register_kill_hotkey(
    switch: &AtomicKillSwitch,
    chord: Option<&str>,
) -> HarnessResult<HotkeyGuard> {
    let chord = KeyChord::parse(chord.unwrap_or(DEFAULT_KILL_CHORD))?;
    crate::hotkey::register_hotkey(switch.clone(), chord)
}

#[cfg(not(target_os = "macos"))]
pub fn register_kill_hotkey(
    _switch: &AtomicKillSwitch,
    chord: Option<&str>,
) -> HarnessResult<HotkeyGuard> {
    KeyChord::parse(chord.unwrap_or(DEFAULT_KILL_CHORD))?;
    Err(lattice_harness_api::HarnessError::unsupported(
        "global kill-switch hotkey outside macOS",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT};

    #[test]
    fn engage_latches_until_reset_and_keeps_the_first_reason() {
        let switch = AtomicKillSwitch::new();
        assert!(!switch.engaged());
        switch.engage("user pressed stop");
        switch.engage("second press");
        assert!(switch.engaged());
        assert_eq!(switch.reason().as_deref(), Some("user pressed stop"));
        assert_eq!(switch.engagements(), 2);
        let clone = switch.clone();
        assert!(clone.engaged());
        clone.reset();
        assert!(!switch.engaged());
        assert_eq!(switch.reason(), None);
        switch.engage("again");
        assert_eq!(switch.reason().as_deref(), Some("again"));
    }

    #[test]
    fn only_the_exact_hotkey_chord_engages() {
        let switch = AtomicKillSwitch::new();
        let chord = AtomicKillSwitch::default_chord().expect("chord");
        assert!(!switch.on_key(&chord, 53, FLAG_COMMAND | FLAG_OPTION));
        assert!(!switch.on_key(&chord, 37, FLAG_COMMAND | FLAG_SHIFT));
        assert!(!switch.engaged());
        assert!(switch.on_key(&chord, 53, FLAG_CONTROL | FLAG_OPTION | FLAG_COMMAND));
        assert!(switch.engaged());
    }

    #[test]
    fn the_default_chord_does_not_collide_with_the_app_shortcut() {
        let chord = AtomicKillSwitch::default_chord().expect("chord");
        let app = KeyChord::parse("command+shift+l").expect("app shortcut");
        assert_ne!(chord, app);
    }
}

#[cfg(test)]
#[test]
fn reset_does_not_revive_inflight_input() {
    let switch = AtomicKillSwitch::new();
    let epoch = switch.engagements();
    switch.engage("stop");
    switch.reset();
    assert!(switch.aborted(epoch));
}
