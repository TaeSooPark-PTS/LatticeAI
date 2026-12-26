//! The macOS desktop behind the control session.

use std::any::Any;
use std::io::Read;
use std::sync::Arc;

use lattice_control_core::layout::{DisplaySnapshot, LayoutSignal};
use lattice_control_core::port::{
    ControlName, DesktopPort, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question,
    TextSinkFacts,
};
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::{ProcessIdentity, WindowAtPoint};
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::ax::ElementCache;
use crate::process::{self, Processes};
use crate::tap::{self, LastInput};
use crate::{arrangement, cg_input, desktop, hud, panel};

/// A random number that marks the events of one process.
pub(crate) fn new_marker() -> HarnessResult<i64> {
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| HarnessError::internal(format!("random marker: {error}")))?;
    Ok(i64::from_ne_bytes(bytes) | 1)
}

/// Accessibility, windows, input and the native panel of this Mac.
pub struct MacDesktop {
    cache: Arc<ElementCache>,
    processes: Processes,
    marker: i64,
}

impl MacDesktop {
    pub fn new(cache: Arc<ElementCache>) -> HarnessResult<Self> {
        Ok(Self {
            cache,
            processes: Processes::default(),
            marker: new_marker()?,
        })
    }
}

impl DesktopPort for MacDesktop {
    fn marker(&self) -> i64 {
        self.marker
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        let window = desktop::frontmost_window()?;
        Ok(FrontWindow {
            app: desktop::app_identity(window.pid).bundle_id,
            process: self.processes.identity(window.pid)?,
            window: window.id,
        })
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        Ok(desktop::displays()?
            .iter()
            .map(|display| DisplaySnapshot::from_info(display, 0))
            .collect())
    }

    fn watch_layout(&self, signal: LayoutSignal) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(arrangement::watch(signal)?))
    }

    fn control_name(
        &self,
        process: &ProcessIdentity,
        element_id: &str,
    ) -> HarnessResult<ControlName> {
        Ok(ControlName {
            version: i32::try_from(process.pid)
                .ok()
                .and_then(desktop::app_version)
                .unwrap_or_default(),
            id: self.cache.identifier(element_id)?,
        })
    }

    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        let windows = desktop::on_screen_windows()?;
        points
            .iter()
            .map(|at| {
                let window = desktop::topmost_at(&windows, *at)?;
                Ok(WindowAtPoint {
                    at: *at,
                    process: self.processes.identity(window.pid)?,
                    window: window.id,
                })
            })
            .collect()
    }

    fn host_class(&self, process: &ProcessIdentity) -> HostClass {
        process::host_class(process)
    }

    fn text_sink(&self, element_id: &str) -> HarnessResult<TextSinkFacts> {
        self.cache.text_facts(element_id)
    }

    fn actuate(
        &self,
        event: &InputEvent,
        display: &DisplayInfo,
        holds: &Holds<'_>,
        still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()> {
        cg_input::actuate(
            self.marker,
            &self.cache,
            event,
            display,
            holds,
            still_allowed,
        )
    }

    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        panel::ask(question, &LastInput::watch()?)
    }

    fn cue(&self, cue: PointerCue) {
        hud::cue(cue);
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(tap::watch_person(watch)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_is_never_zero_and_differs_between_processes() {
        let first = new_marker().expect("marker");
        assert_ne!(first, 0);
        assert_ne!(first, new_marker().expect("marker"));
    }
}
