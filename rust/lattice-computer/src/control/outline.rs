//! Naming the controls in front and pointing at them, without acting.

use std::time::Duration;

use lattice_control_core::digest::hex;
use lattice_control_core::grab::sensitive_app;
use lattice_control_core::outline::element_digest;
use lattice_control_core::port::PointerCue;
use lattice_control_core::protocol::ControlStep;
use lattice_control_core::ScreenOutline;
use lattice_harness_api::computer::{LogicalPoint, UiElement};
use lattice_harness_api::{HarnessError, HarnessResult};

use super::session::ControlSession;

/// Most places shown for one question.
const MAX_PLACES: usize = 3;
const SHOWN: Duration = Duration::from_millis(900);

/// Refuses a step whose event would reach another element than the chosen one.
pub(super) fn is_the_chosen_one(
    step: &ControlStep,
    element: Option<&UiElement>,
) -> Result<(), String> {
    match &step.expected_element {
        Some(chosen) if element.is_none() || *chosen != hex(&element_digest(element)) => {
            Err("denied: the chosen element is no longer there".into())
        }
        _ => Ok(()),
    }
}

impl ControlSession {
    /// Names the ordinary controls of the window in front.
    pub async fn outline(&self) -> HarnessResult<ScreenOutline> {
        let mut state = self.state.lock().await;
        let layout = self.arrangement.settle().await?;
        let (snapshot, _) = self.inspect().await?;
        let front = self.front().await?;
        if snapshot.app_bundle_id != front.app {
            return Err(HarnessError::denied(
                "outline",
                "another application came to the front",
            ));
        }
        if sensitive_app(&front.app) || sensitive_app(&snapshot.app_name) {
            return Err(HarnessError::denied(
                "outline",
                "this application is off limits",
            ));
        }
        let generation = Self::track(&mut state.surface, &front, &snapshot.window_title);
        state.surface.elements.clone_from(&snapshot.elements);
        Ok(ScreenOutline::of(&snapshot, generation, layout))
    }

    /// Shows the drawn pointer at a few places. No input event is sent.
    pub async fn point_out(&self, places: Vec<LogicalPoint>) -> HarnessResult<()> {
        let Ok(_state) = self.state.try_lock() else {
            return Err(HarnessError::denied(
                "point_out",
                "a step is under way at the moment",
            ));
        };
        let displays = self.arrangement.settle().await;
        for at in places.into_iter().take(MAX_PLACES) {
            if displays.is_err() || !at.x.is_finite() || !at.y.is_finite() {
                break;
            }
            self.desktop.port.cue(PointerCue::Show(at));
            tokio::time::sleep(SHOWN).await;
        }
        self.desktop.port.cue(PointerCue::Hide);
        displays.map(|_| ())
    }
}
