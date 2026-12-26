//! What the assistant is doing to this computer at this moment, for the light
//! that shows it.
//!
//! The board belongs to the kill switch. Whatever can be stopped by the switch
//! can therefore not work without being shown.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

/// How long something that is over is still shown, so that a short look at the
/// screen can be noticed by a person.
pub const AFTERGLOW: Duration = Duration::from_millis(2_000);

/// What can be going on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    /// The pixels or the elements of a window are read.
    Capture,
    /// An event is given to an application.
    Control,
    /// Sound of the microphone is listened to.
    Microphone,
}

impl Doing {
    pub const ALL: [Self; 3] = [Self::Capture, Self::Control, Self::Microphone];

    fn place(self) -> usize {
        match self {
            Self::Capture => 0,
            Self::Control => 1,
            Self::Microphone => 2,
        }
    }
}

/// What a light has to show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub capture: bool,
    pub control: bool,
    pub microphone: bool,
}

impl Shown {
    pub fn is_anything(self) -> bool {
        self.capture || self.control || self.microphone
    }
}

type Hook = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy, Default)]
struct Lane {
    underway: u32,
    total: u64,
    ended: Option<Instant>,
}

#[derive(Default)]
struct Board {
    lanes: Mutex<[Lane; 3]>,
    hooks: Mutex<Vec<Hook>>,
}

/// Everything that is going on, seen by every copy.
#[derive(Clone, Default)]
pub struct Activity(Arc<Board>);

impl std::fmt::Debug for Activity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("Activity")
            .field(&self.shown())
            .finish()
    }
}

/// Shows its work until it is dropped.
#[derive(Debug)]
pub struct Underway {
    activity: Activity,
    doing: Doing,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Activity {
    /// Shows `doing` before it begins.
    pub fn begin(&self, doing: Doing) -> Underway {
        let first = {
            let mut lanes = held(&self.0.lanes);
            let lane = &mut lanes[doing.place()];
            lane.underway += 1;
            lane.total += 1;
            lane.underway == 1
        };
        if first {
            self.tell();
        }
        Underway {
            activity: self.clone(),
            doing,
        }
    }

    /// Runs `hook` whenever something begins or ends, on the thread where it does.
    pub fn on_change(&self, hook: impl Fn() + Send + Sync + 'static) {
        held(&self.0.hooks).push(Arc::new(hook));
    }

    pub(crate) fn tell(&self) {
        let hooks = held(&self.0.hooks).clone();
        for hook in hooks {
            hook();
        }
    }

    /// What is going on or was until a moment ago.
    pub fn shown(&self) -> Shown {
        let lanes = held(&self.0.lanes);
        let on = |doing: Doing| {
            let lane = lanes[doing.place()];
            lane.underway > 0 || lane.ended.is_some_and(|ended| ended.elapsed() < AFTERGLOW)
        };
        Shown {
            capture: on(Doing::Capture),
            control: on(Doing::Control),
            microphone: on(Doing::Microphone),
        }
    }

    /// How long until [`Self::shown`] can change without anything new.
    pub fn fades_in(&self) -> Option<Duration> {
        let lanes = held(&self.0.lanes);
        lanes
            .iter()
            .filter(|lane| lane.underway == 0)
            .filter_map(|lane| AFTERGLOW.checked_sub(lane.ended?.elapsed()))
            .min()
    }

    /// How often `doing` has begun since the program started.
    pub fn total(&self, doing: Doing) -> u64 {
        held(&self.0.lanes)[doing.place()].total
    }
}

impl Drop for Underway {
    fn drop(&mut self) {
        let last = {
            let mut lanes = held(&self.activity.0.lanes);
            let lane = &mut lanes[self.doing.place()];
            lane.underway = lane.underway.saturating_sub(1);
            if lane.underway == 0 {
                lane.ended = Some(Instant::now());
            }
            lane.underway == 0
        };
        if last {
            self.activity.tell();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn work_is_shown_before_it_begins_and_a_moment_after_it_ended() {
        let activity = Activity::default();
        let told = Arc::new(AtomicU32::new(0));
        let (seen, board) = (told.clone(), activity.clone());
        activity.on_change(move || {
            assert!(board.shown().capture);
            seen.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!activity.shown().is_anything());
        let one = activity.begin(Doing::Capture);
        let two = activity.begin(Doing::Capture);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        assert_eq!(activity.fades_in(), None);
        drop(one);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        drop(two);
        assert_eq!(told.load(Ordering::SeqCst), 2);
        let shown = activity.shown();
        assert!(shown.capture && !shown.control && !shown.microphone);
        assert!(activity.fades_in().is_some_and(|left| left <= AFTERGLOW));
        assert_eq!(activity.total(Doing::Capture), 2);
        assert_eq!(activity.total(Doing::Control), 0);
    }
}
