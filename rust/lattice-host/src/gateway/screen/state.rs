//! The light that shows what happens on the screen, and one turn at a time for macros.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_base::runtime::lock;
use lattice_control_core::activity::Shown;
use lattice_harness_api::computer::KillSwitch;
use serde::Serialize;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::super::observation::Observation;
use crate::worker_gateway::pointer::NativePointer;

/// What a person sees of the work on their screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct View {
    #[serde(flatten)]
    pub shown: Shown,
    /// Whether texts of the screen are noticed now and then.
    pub watching: bool,
    /// Why nothing may move, when somebody stopped it.
    pub stopped: Option<String>,
    /// Whether it only waits for somebody who speaks.
    pub listening_first: bool,
    /// How many steps were noted so far.
    pub recording: Option<usize>,
    pub running: bool,
}

pub struct Light {
    pointer: Arc<NativePointer>,
    observation: Arc<Observation>,
    /// The state that was handed out last, and its number.
    told: Mutex<(u64, View)>,
    running: Mutex<bool>,
    changed: Arc<Notify>,
}

/// The right to run a macro, until it is dropped.
pub struct Turn<'a>(&'a Light);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *lock(&self.0.running) = false;
        self.0.look_again();
    }
}

impl Light {
    pub fn on(pointer: Arc<NativePointer>, observation: Arc<Observation>) -> Arc<Self> {
        let changed = Arc::new(Notify::new());
        let bell = Arc::clone(&changed);
        pointer
            .kill_switch()
            .activity()
            .on_change(move || bell.notify_waiters());
        Arc::new(Self {
            pointer,
            observation,
            told: Mutex::new((1, View::default())),
            running: Mutex::new(false),
            changed,
        })
    }

    pub fn look_again(&self) {
        self.changed.notify_waiters();
    }

    pub fn turn(&self) -> Option<Turn<'_>> {
        let mut running = lock(&self.running);
        if *running {
            return None;
        }
        *running = true;
        drop(running);
        self.look_again();
        Some(Turn(self))
    }

    fn view(&self) -> View {
        let switch = self.pointer.kill_switch();
        let stopped = switch.is_stopped();
        let settings = self.observation.settings();
        View {
            shown: switch.activity().shown(),
            watching: settings.screen || settings.browser || settings.clipboard,
            stopped: stopped.then(|| switch.reason().unwrap_or_default()),
            listening_first: switch.engaged() && !stopped,
            recording: self
                .pointer
                .recorder()
                .progress()
                .map(|progress| progress.steps),
            running: *lock(&self.running),
        }
    }

    /// The state of this moment. Its number grows with every difference.
    pub fn now(&self) -> (u64, View) {
        let view = self.view();
        let mut told = lock(&self.told);
        if told.1 != view {
            *told = (told.0 + 1, view);
        }
        told.clone()
    }

    /// Waits at most `wait` for a state that is not number `known`.
    pub async fn newer_than(&self, known: Option<u64>, wait: Duration) -> (u64, View) {
        let until = Instant::now() + wait;
        loop {
            let bell = self.changed.notified();
            tokio::pin!(bell);
            bell.as_mut().enable();
            let (seq, view) = self.now();
            if known != Some(seq) || Instant::now() >= until {
                return (seq, view);
            }
            // WHY: nothing tells when the light of finished work goes out.
            let fades = self.pointer.kill_switch().activity().fades_in();
            let next = fades.map_or(until, |left| {
                until.min(Instant::now() + left + Duration::from_millis(1))
            });
            tokio::select! {
                () = bell => {}
                () = self.observation.changed() => {}
                () = tokio::time::sleep_until(next) => {}
            }
        }
    }
}
