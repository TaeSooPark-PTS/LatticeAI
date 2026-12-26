//! The light in the menu bar or tray that shows what the assistant does to this computer.
//!
//! It reads the board of the kill switch in this process, so it needs neither the web page nor the
//! gateway to answer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lattice_control_core::kill_switch::AtomicKillSwitch;

/// The colour of the dot on the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Working,
    Listening,
    Stopped,
}

impl Mark {
    fn colour(self) -> [u8; 4] {
        match self {
            Self::Working => [226, 54, 54, 255],
            Self::Listening => [240, 150, 30, 255],
            Self::Stopped => [128, 128, 128, 255],
        }
    }
}

/// What the light shows at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Face {
    pub line: String,
    pub mark: Option<Mark>,
    pub stopped: bool,
}

/// Reads the board and the switch.
pub(crate) fn face(switch: &AtomicKillSwitch) -> Face {
    let shown = switch.activity().shown();
    if switch.is_stopped() {
        return Face {
            line: "Stopped: it cannot look, act or listen".into(),
            mark: Some(Mark::Stopped),
            stopped: true,
        };
    }
    let doing: Vec<&str> = [
        (shown.control, "acting in an app"),
        (shown.capture, "looking at the screen"),
        (shown.microphone, "listening"),
    ]
    .into_iter()
    .filter_map(|(on, words)| on.then_some(words))
    .collect();
    let mark = if shown.control || shown.capture {
        Some(Mark::Working)
    } else {
        shown.microphone.then_some(Mark::Listening)
    };
    let line = if doing.is_empty() {
        "Not looking, acting or listening".into()
    } else {
        format!("Now {}", doing.join(", "))
    };
    Face {
        line,
        mark,
        stopped: false,
    }
}

/// Puts a dot into the lower right corner of an RGBA picture.
pub(crate) fn dotted(rgba: &[u8], width: u32, height: u32, mark: Mark) -> Vec<u8> {
    let mut picture = rgba.to_vec();
    let radius = (width.min(height) / 4) as i64;
    let (middle_x, middle_y) = (i64::from(width) - radius, i64::from(height) - radius);
    let cells = picture.as_chunks_mut::<4>().0.iter_mut().zip(0_i64..);
    for (pixel, at) in cells {
        let (x, y) = (at % i64::from(width), at / i64::from(width));
        let (dx, dy) = (x - middle_x, y - middle_y);
        if dx * dx + dy * dy < radius * radius {
            pixel.copy_from_slice(&mark.colour());
        }
    }
    picture
}

type Show = dyn Fn(Face) + Send + Sync;

/// Keeps one light true to the switch that is in use.
pub(crate) struct Light {
    show: Box<Show>,
    switch: Mutex<Option<AtomicKillSwitch>>,
    /// Counts the switches, so that one that is no longer in use cannot change the light.
    turn: AtomicU64,
    fading: AtomicBool,
}

impl Light {
    pub fn new(show: impl Fn(Face) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            show: Box::new(show),
            switch: Mutex::new(None),
            turn: AtomicU64::new(0),
            fading: AtomicBool::new(false),
        })
    }

    fn switch(&self) -> Option<AtomicKillSwitch> {
        self.switch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Shows the board of `switch` from now on.
    pub fn follow(self: &Arc<Self>, switch: &AtomicKillSwitch) {
        *self.switch.lock().unwrap_or_else(PoisonError::into_inner) = Some(switch.clone());
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let light = Arc::downgrade(self);
        switch.activity().on_change(move || {
            if let Some(light) = light.upgrade() {
                if light.turn.load(Ordering::SeqCst) == turn {
                    light.refresh();
                }
            }
        });
        self.refresh();
    }

    fn refresh(self: &Arc<Self>) {
        let Some(switch) = self.switch() else {
            return;
        };
        (self.show)(face(&switch));
        let Some(left) = switch.activity().fades_in() else {
            return;
        };
        if self.fading.swap(true, Ordering::SeqCst) {
            return;
        }
        let light = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(left + Duration::from_millis(5)).await;
            if let Some(light) = light.upgrade() {
                light.fading.store(false, Ordering::SeqCst);
                light.refresh();
            }
        });
    }

    /// Stops everything at once, without a request to the gateway.
    pub fn stop(&self) -> bool {
        use lattice_harness_api::computer::KillSwitch;
        let switch = self.switch();
        if let Some(switch) = &switch {
            switch.engage("stopped by a person");
        }
        switch.is_some()
    }

    /// Lets the work go on after a person at this computer chose so.
    pub fn resume(&self) {
        use lattice_harness_api::computer::KillSwitch;
        if let Some(switch) = self.switch() {
            switch.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::activity::Doing;
    use lattice_harness_api::computer::KillSwitch;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Instant;

    fn watched() -> (Arc<Light>, Receiver<(Instant, Face)>) {
        let (sender, faces) = channel();
        let light = Light::new(move |face| {
            let _ = sender.send((Instant::now(), face));
        });
        (light, faces)
    }

    #[test]
    fn whatever_begins_is_shown_within_a_tenth_of_a_second() {
        let (light, faces) = watched();
        let switch = AtomicKillSwitch::new();
        light.follow(&switch);
        let (_, idle) = faces.recv().unwrap();
        assert_eq!((idle.mark, idle.stopped), (None, false));
        for (doing, mark) in [
            (Doing::Microphone, Mark::Listening),
            (Doing::Capture, Mark::Working),
            (Doing::Control, Mark::Working),
        ] {
            let began = Instant::now();
            std::mem::forget(switch.activity().begin(doing));
            let (shown, face) = faces.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(shown - began < Duration::from_millis(100));
            assert_eq!(face.mark, Some(mark));
        }
        let began = Instant::now();
        assert!(light.stop());
        assert!(switch.is_stopped());
        let (shown, face) = faces.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(shown - began < Duration::from_millis(100));
        assert_eq!((face.mark, face.stopped), (Some(Mark::Stopped), true));
        light.resume();
        assert!(!switch.engaged());
    }

    #[test]
    fn a_short_look_is_seen_and_then_the_light_goes_out_by_itself() {
        let (light, faces) = watched();
        let switch = AtomicKillSwitch::new();
        light.follow(&switch);
        drop(switch.activity().begin(Doing::Capture));
        let marks: Vec<_> = (0..4)
            .map(|_| faces.recv_timeout(Duration::from_secs(5)).unwrap().1.mark)
            .collect();
        let on = Some(Mark::Working);
        assert_eq!(marks, [None, on, on, None]);
    }

    #[test]
    fn after_a_restart_only_the_new_switch_counts() {
        let (light, faces) = watched();
        assert!(!light.stop());
        let (old, new) = (AtomicKillSwitch::new(), AtomicKillSwitch::new());
        light.follow(&old);
        light.follow(&new);
        assert_eq!(faces.try_iter().count(), 2);
        old.engage("late");
        assert_eq!(faces.try_iter().count(), 0);
        assert!(light.stop() && new.engaged());
    }

    #[test]
    fn the_dot_covers_only_the_corner() {
        let plain = vec![1_u8; 16 * 16 * 4];
        let dotted = dotted(&plain, 16, 16, Mark::Working);
        assert_eq!(dotted.len(), plain.len());
        assert_eq!(dotted[..4], plain[..4]);
        let middle = (12 * 16 + 12) * 4;
        assert_eq!(dotted[middle..middle + 4], Mark::Working.colour());
    }
}
