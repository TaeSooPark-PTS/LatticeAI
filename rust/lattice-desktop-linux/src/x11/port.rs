//! The X11 desktop behind the control session.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lattice_control_core::layout::DisplaySnapshot;
use lattice_control_core::permissions::{TccReport, TccState};
use lattice_control_core::port::{
    DesktopPort, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question, TextSinkFacts,
};
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::{ProcessIdentity, WindowAtPoint};
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint};
use lattice_harness_api::HarnessResult;

use super::input::{self, Poster};
use super::server::shared;
use super::{display, hud, watch};
use crate::atspi::{AtspiInspector, ElementCache, Place};
use crate::process::{self, Processes};
use crate::{geometry, panel, random};

/// Reads the controls of the application whose window is in front.
pub fn inspector() -> HarnessResult<AtspiInspector> {
    AtspiInspector::with(Arc::new(|app| {
        let server = shared()?;
        let displays = display::displays(server)?;
        let (seen, around) = match app {
            Some(app) => {
                let window = server.main_of(app)?;
                (
                    window.seen,
                    vec![server.visible_bounds(&window)?, window.bounds],
                )
            }
            None => (server.front()?, Vec::new()),
        };
        let mut bounds = vec![server.bounds_of(seen.window)?];
        bounds.extend(around);
        if let Ok(all) = server.placed() {
            for window in all.iter().filter(|window| window.seen == seen) {
                bounds.push(server.visible_bounds(window)?);
                bounds.push(window.bounds);
            }
        }
        Ok(Place {
            pid: seen.pid,
            title: server.title(seen.window),
            bounds,
            displays,
        })
    }))
}

/// Controls, windows, input and questions of an X11 session.
pub struct X11Desktop {
    cache: Arc<ElementCache>,
    processes: Processes,
    poster: Mutex<Poster>,
    marker: i64,
}

impl X11Desktop {
    pub fn new(cache: Arc<ElementCache>) -> HarnessResult<Self> {
        let marker = random::nonce()?;
        Ok(Self {
            cache,
            processes: Processes::default(),
            poster: Mutex::new(Poster::new(marker)?),
            marker,
        })
    }
}

impl DesktopPort for X11Desktop {
    fn marker(&self) -> i64 {
        self.marker
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        let front = shared()?.front()?;
        Ok(FrontWindow {
            app: process::app_id(front.pid),
            process: self.processes.identity(front.pid)?,
            window: u64::from(front.window),
        })
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        Ok(display::displays(shared()?)?
            .iter()
            .map(|display| DisplaySnapshot::from_info(display, 0))
            .collect())
    }

    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        let server = shared()?;
        let displays = display::displays(server)?;
        points
            .iter()
            .map(|at| {
                let hit = server.topmost_at(geometry::pixel_of(&displays, None, *at)?)?;
                Ok(WindowAtPoint {
                    at: *at,
                    process: self.processes.identity(hit.pid)?,
                    window: u64::from(hit.window),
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
        let poster = self.poster.lock().unwrap_or_else(PoisonError::into_inner);
        input::actuate(&poster, &self.cache, event, display, holds, still_allowed)
    }

    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        let by_hand = Arc::new(AtomicBool::new(false));
        let last = by_hand.clone();
        let _watch = watch::listen(move |seen| last.store(seen.hardware, Ordering::SeqCst))?;
        panel::ask(question, &|| by_hand.load(Ordering::SeqCst))
    }

    fn cue(&self, cue: PointerCue) {
        hud::cue(cue);
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(watch::watch_person(watch)?))
    }
}

/// X11 asks nobody before a program reads or drives the desktop.
pub fn permissions() -> TccReport {
    let state = if shared().is_ok() {
        TccState::Granted
    } else {
        TccState::NotGranted
    };
    TccReport {
        accessibility: state,
        screen_recording: state,
    }
}
