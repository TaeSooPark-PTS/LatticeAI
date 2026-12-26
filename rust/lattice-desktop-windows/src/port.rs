//! The Windows desktop behind the control session.

use std::any::Any;
use std::sync::Arc;

use lattice_control_core::layout::DisplaySnapshot;
use lattice_control_core::port::{
    DesktopPort, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question, TextSinkFacts,
};
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::{ProcessIdentity, WindowAtPoint};
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint};
use lattice_harness_api::HarnessResult;

use crate::process::{self, Processes};
use crate::uia::ElementCache;
use crate::{display, geometry, hud, input, panel, watch, win, window};

/// Controls, windows, input and the native panel of this PC.
pub struct WindowsDesktop {
    cache: Arc<ElementCache>,
    processes: Processes,
    marker: i64,
}

impl WindowsDesktop {
    pub fn new(cache: Arc<ElementCache>) -> HarnessResult<Self> {
        Ok(Self {
            cache,
            processes: Processes::default(),
            marker: win::random_nonce()?,
        })
    }
}

impl DesktopPort for WindowsDesktop {
    fn marker(&self) -> i64 {
        self.marker
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        let front = window::front()?;
        Ok(FrontWindow {
            app: process::app_id(front.pid),
            process: self.processes.identity(front.pid)?,
            window: front.window,
        })
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        Ok(display::displays()?
            .iter()
            .map(|display| DisplaySnapshot::from_info(display, 0))
            .collect())
    }

    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        let displays = display::displays()?;
        let windows = window::placed()?;
        points
            .iter()
            .map(|at| {
                let pixel = geometry::pixel_of(&displays, None, *at)?;
                let hit = window::topmost_at(&windows, pixel)?;
                Ok(WindowAtPoint {
                    at: *at,
                    process: self.processes.identity(hit.pid)?,
                    window: hit.window,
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
        input::actuate(
            self.marker,
            &self.cache,
            event,
            display,
            holds,
            still_allowed,
        )
    }

    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        panel::ask(question)
    }

    fn cue(&self, cue: PointerCue) {
        hud::cue(cue);
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(watch::watch_person(watch)?))
    }
}
