use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::HarnessResult;

use crate::activity::Activity;
use crate::chord::KeyChord;

pub const DEFAULT_KILL_CHORD: &str = "control+option+command+escape";

type Hook = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct State {
    engaged: AtomicBool,
    abort_epoch: AtomicU64,
    /// The last engagement that was only a hold.
    held: AtomicU64,
    reason: Mutex<Option<String>>,
    hooks: Mutex<Vec<Hook>>,
    activity: Activity,
}

impl std::fmt::Debug for State {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("State")
            .field("engaged", &self.engaged)
            .field("abort_epoch", &self.abort_epoch)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default)]
pub struct AtomicKillSwitch {
    state: Arc<State>,
}

impl AtomicKillSwitch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows the work that this switch stops.
    pub fn activity(&self) -> &Activity {
        &self.state.activity
    }

    pub fn reason(&self) -> Option<String> {
        self.lock_reason().clone()
    }

    pub fn engagements(&self) -> u64 {
        self.state.abort_epoch.load(Ordering::SeqCst)
    }

    pub fn aborted(&self, epoch: u64) -> bool {
        self.engaged() || self.engagements() != epoch
    }

    /// Whether somebody stopped the work, and not only a hold that ends by itself.
    pub fn is_stopped(&self) -> bool {
        self.engaged() && self.engagements() != self.state.held.load(Ordering::SeqCst)
    }

    /// Engages for `reason` and returns the engagement that [`Self::release`] can take back.
    /// Nothing changes, and nothing is returned, when the switch was engaged already.
    pub fn hold(&self, reason: &str) -> Option<u64> {
        let mut slot = self.lock_reason();
        if slot.is_some() || self.engaged() {
            return None;
        }
        self.state.engaged.store(true, Ordering::SeqCst);
        let epoch = self.engagements() + 1;
        self.state.held.store(epoch, Ordering::SeqCst);
        self.state.abort_epoch.store(epoch, Ordering::SeqCst);
        slot.replace(reason.to_string());
        drop(slot);
        self.tell(reason);
        Some(epoch)
    }

    /// Takes a hold back, unless somebody engaged the switch after it.
    pub fn release(&self, hold: u64) -> bool {
        let mut slot = self.lock_reason();
        if self.engagements() != hold || slot.is_none() {
            return false;
        }
        self.state.engaged.store(false, Ordering::SeqCst);
        slot.take();
        drop(slot);
        self.state.activity.tell();
        true
    }

    fn lock_reason(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.state
            .reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn tell(&self, reason: &str) {
        let hooks = self
            .state
            .hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for hook in hooks {
            hook(reason);
        }
        self.state.activity.tell();
    }

    /// Runs `hook` on every engagement, on the thread that engaged.
    pub fn on_engage(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        self.state
            .hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(Arc::new(hook));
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
        {
            let mut slot = self.lock_reason();
            if self.engagements() == self.state.held.load(Ordering::SeqCst) {
                slot.take();
            }
            self.state.abort_epoch.fetch_add(1, Ordering::SeqCst);
            self.state.engaged.store(true, Ordering::SeqCst);
            slot.get_or_insert_with(|| reason.to_string());
        }
        self.tell(reason);
    }

    fn reset(&self) {
        let mut slot = self.lock_reason();
        self.state.engaged.store(false, Ordering::SeqCst);
        slot.take();
        drop(slot);
        self.state.activity.tell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chord::{FLAG_COMMAND, FLAG_CONTROL, FLAG_OPTION, FLAG_SHIFT};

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
    fn a_hold_ends_only_when_nobody_else_stopped_the_work() {
        let switch = AtomicKillSwitch::new();
        let plan = switch.engagements();
        let hold = switch.hold("speech").expect("free");
        assert!(switch.engaged() && switch.hold("again").is_none() && !switch.is_stopped());
        assert!(switch.release(hold) && !switch.engaged());
        assert!(switch.aborted(plan) && !switch.release(hold));
        let hold = switch.hold("speech").expect("free");
        switch.engage("hotkey");
        assert!(!switch.release(hold) && switch.engaged() && switch.is_stopped());
        assert_eq!(switch.reason().as_deref(), Some("hotkey"));
        switch.reset();
        assert!(!switch.is_stopped());
        switch.engage("hotkey");
        assert!(switch.hold("speech").is_none());
    }

    #[test]
    fn the_light_hears_of_a_stop_and_of_its_end() {
        let switch = AtomicKillSwitch::new();
        let told = Arc::new(AtomicU64::new(0));
        let count = told.clone();
        switch.activity().on_change(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        switch.engage("menu");
        switch.reset();
        let hold = switch.hold("speech").expect("free");
        switch.release(hold);
        assert_eq!(told.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn every_engagement_reaches_the_hooks() {
        let switch = AtomicKillSwitch::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        switch.on_engage(move |reason| record.lock().expect("lock").push(reason.to_string()));
        switch.engage("first");
        switch.engage("second");
        assert_eq!(*seen.lock().expect("lock"), ["first", "second"]);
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
