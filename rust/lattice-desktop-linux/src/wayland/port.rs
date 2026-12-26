//! The Wayland desktop behind the control session.

use std::any::Any;
use std::sync::{Arc, OnceLock};

use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{sensitive_app, FrameSource, GrabPlan};
use lattice_control_core::layout::DisplaySnapshot;
use lattice_control_core::permissions::{TccReport, TccState};
use lattice_control_core::port::{
    DesktopPort, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question, TextSinkFacts,
};
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::{ProcessIdentity, WindowAtPoint};
use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

use super::desk::Desk;
use super::input;
use crate::atspi::{AtspiInspector, ElementCache, Place};
use crate::geometry::{self, overlap};
use crate::pod::Colors;
use crate::process::{self, Processes};
use crate::{panel, random};

fn another(app: &str) -> HarnessError {
    HarnessError::not_found(format!("a window of {app}; the person shared another one"))
}

/// Reads the controls of the shared window and of no other.
pub fn inspector(desk: &Arc<Desk>) -> HarnessResult<AtspiInspector> {
    let desk = desk.clone();
    AtspiInspector::with(Arc::new(move |app| {
        let picked = match app {
            Some(app) => {
                let picked = desk.picked()?;
                if process::app_id(picked.window.pid) != app {
                    return Err(another(app));
                }
                picked
            }
            None => desk.front()?,
        };
        Ok(Place {
            pid: picked.window.pid,
            title: picked.window.title,
            bounds: vec![picked.placement.bounds],
            displays: vec![desk.display()?],
        })
    }))
}

/// Pictures of the shared window.
pub struct SharedPicture(Arc<Desk>);

impl SharedPicture {
    pub fn new(desk: Arc<Desk>) -> Self {
        Self(desk)
    }
}

impl FrameSource for SharedPicture {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        self.0.display().map(|display| vec![display])
    }

    fn app_region(&self, app: &str) -> HarnessResult<LogicalRect> {
        let picked = self.0.picked()?;
        if process::app_id(picked.window.pid) == app {
            Ok(geometry::logical(picked.placement.bounds))
        } else {
            Err(another(app))
        }
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        self.0.check()?;
        let app = self.0.app();
        if let Some(wanted) = &plan.app_bundle_id {
            if app.as_ref() != Some(wanted) {
                return Err(another(wanted));
            }
        }
        if app.is_some_and(|app| sensitive_app(&app)) {
            return Err(HarnessError::denied(
                "screenshot",
                "the shared window belongs to a sensitive application",
            ));
        }
        let (picture, colors) = self.0.pictures().picture()?;
        if overlap(plan.native, picture.bounds()) != Some(plan.native) {
            return Err(HarnessError::backend(
                "screen capture",
                "the shared window changed its size",
                true,
            ));
        }
        let mut frame = picture.frame(plan.native)?;
        if colors == Colors::Rgb {
            for pixel in frame.rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(frame)
    }
}

/// Controls, input and questions around the shared window.
pub struct WaylandDesktop {
    desk: Arc<Desk>,
    cache: Arc<ElementCache>,
    processes: Processes,
    marker: i64,
}

impl WaylandDesktop {
    pub fn new(desk: Arc<Desk>, cache: Arc<ElementCache>) -> HarnessResult<Self> {
        Ok(Self {
            desk,
            cache,
            processes: Processes::default(),
            marker: random::nonce()?,
        })
    }

    /// What the person granted, as long as the sharing lasts.
    pub fn permissions(&self) -> TccReport {
        let state = |granted| match granted {
            true => TccState::Granted,
            false => TccState::NotGranted,
        };
        TccReport {
            accessibility: state(self.desk.caps().controls),
            screen_recording: state(self.desk.check().is_ok()),
        }
    }
}

impl DesktopPort for WaylandDesktop {
    fn marker(&self) -> i64 {
        self.marker
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        let front = self.desk.front()?;
        Ok(FrontWindow {
            app: process::app_id(front.window.pid),
            process: self.processes.identity(front.window.pid)?,
            window: Desk::number(&front),
        })
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        Ok([self.desk.display()?]
            .iter()
            .map(|display| DisplaySnapshot::from_info(display, 0))
            .collect())
    }

    /// Only the shared window can be named here. Whether something else covers
    /// it shows when the pointer gets there.
    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        let displays = [self.desk.display()?];
        let front = self.desk.front()?;
        let process = self.processes.identity(front.window.pid)?;
        points
            .iter()
            .map(|at| {
                geometry::pixel_of(&displays, None, *at)?;
                Ok(WindowAtPoint {
                    at: *at,
                    process: process.clone(),
                    window: Desk::number(&front),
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
        static ONE: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
        let _one = ONE
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        input::actuate(
            &self.desk,
            &self.cache,
            event,
            display,
            holds,
            still_allowed,
        )
    }

    /// Programs reach nothing but the shared window here, so an answer is the
    /// person's own unless this program acted while the question was open.
    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        let before = self.desk.moves.acts();
        panel::ask(question, &|| self.desk.moves.acts() == before)
    }

    fn cue(&self, cue: PointerCue) {
        if let Some(badge) = &self.desk.badge {
            badge.show(matches!(cue, PointerCue::Show(_)));
        }
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(self.desk.moves.watch(watch)))
    }
}
