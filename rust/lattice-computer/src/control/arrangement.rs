//! The arrangement of the displays, kept while the control process lives.

use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError};

use lattice_control_core::layout::{
    BoundEvent, DisplayLayout, LayoutEpoch, LayoutRefusal, LayoutSignal, LayoutTracker,
};
use lattice_control_core::port::DesktopPort;
use lattice_harness_api::computer::InputEvent;
use lattice_harness_api::{HarnessError, HarnessResult};

use super::session::blocking;

/// Lists that may be read before the displays count as restless.
const READS: usize = 4;
/// Room for the changes of one millisecond.
const EPOCH_BITS: u32 = 12;

/// Knows the displays and which coordinates still mean what they meant.
pub(super) struct Arrangement {
    port: Arc<dyn DesktopPort>,
    tracker: Mutex<LayoutTracker>,
    watch: HarnessResult<Box<dyn Any + Send + Sync>>,
}

pub(super) fn text(refusal: LayoutRefusal) -> String {
    match refusal {
        LayoutRefusal::Stale | LayoutRefusal::Unsettled => {
            "denied: the displays changed after the target was chosen; look at the screen again"
        }
        LayoutRefusal::OffScreen => "denied: the target is not on any display",
        LayoutRefusal::OtherEvent => "denied: the action was altered",
    }
    .into()
}

impl Arrangement {
    pub fn new(port: Arc<dyn DesktopPort>, now_ms: u64) -> Self {
        // WHY: a helper that starts again must not repeat an epoch the application still remembers.
        let tracker = LayoutTracker::starting_at(now_ms << EPOCH_BITS);
        let watch = port.watch_layout(tracker.signal());
        Self {
            port,
            tracker: Mutex::new(tracker),
            watch,
        }
    }

    fn tracker(&self) -> std::sync::MutexGuard<'_, LayoutTracker> {
        self.tracker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the displays until they hold still.
    pub async fn settle(&self) -> HarnessResult<LayoutEpoch> {
        if let Err(error) = &self.watch {
            return Err(error.clone());
        }
        let signal = self.tracker().signal();
        for _ in 0..READS {
            let listed_at = signal.epoch();
            let port = self.port.clone();
            let displays = blocking(move || port.displays()).await?;
            let layout = DisplayLayout::new(displays).map_err(|fault| {
                HarnessError::denied("pointer", format!("the displays contradict: {fault:?}"))
            })?;
            if let Ok(epoch) = self.tracker().observe(listed_at, layout) {
                return Ok(epoch);
            }
        }
        Err(HarnessError::denied(
            "pointer",
            "the displays are changing right now",
        ))
    }

    /// Ties `event` to the arrangement `seen` in which it was chosen.
    pub fn bind(
        &self,
        event: &InputEvent,
        seen: LayoutEpoch,
    ) -> Result<(LayoutSignal, BoundEvent), String> {
        let tracker = self.tracker();
        let bound = tracker.bind(event, seen).map_err(text)?;
        Ok((tracker.signal(), bound))
    }
}
