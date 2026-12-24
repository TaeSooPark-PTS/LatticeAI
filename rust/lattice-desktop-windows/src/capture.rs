//! Reading the screen: a monitor, or what one application shows on it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_harness_api::computer::{DisplayInfo, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::display::{self, PerMonitor};
use crate::dxgi::{Blocked, Copied};
use crate::input::ordinary_desktop;
use crate::patches::{only_own, Pane};
use crate::route::Routes;
use crate::wgc::Camera;
use crate::worker::Worker;
use crate::{geometry, process, window};

const GRAB_LIMIT: Duration = Duration::from_secs(5);
const OPEN_AGAIN: usize = 3;
const STILL: usize = 4;

/// Captures through the graphics card, from a thread of its own. What desktop
/// duplication cannot read is photographed instead.
pub struct ScreenCapture {
    worker: Worker<Screens>,
}

impl ScreenCapture {
    pub fn new() -> HarnessResult<Self> {
        Ok(Self {
            worker: Worker::start("lattice-capture", || {
                Ok(Screens {
                    copied: HashMap::new(),
                    cameras: HashMap::new(),
                    routes: Routes::default(),
                    _aware: PerMonitor::enter()?,
                })
            })?,
        })
    }

    fn pixels(&self, display: &DisplayInfo, part: PixelRect) -> HarnessResult<Frame> {
        let (id, size) = (
            display.display_id,
            (display.pixel_width, display.pixel_height),
        );
        self.worker
            .run(GRAB_LIMIT, move |screens| screens.read(id, part, size))
    }
}

struct Screens {
    copied: HashMap<u32, Copied>,
    cameras: HashMap<u32, Camera>,
    routes: Routes,
    _aware: PerMonitor,
}

impl Screens {
    fn read(&mut self, display: u32, part: PixelRect, size: (u32, u32)) -> HarnessResult<Frame> {
        let why = match self.routes.unfit(display, Instant::now()) {
            Some(why) => why.to_owned(),
            None => match self.current(display, part) {
                Ok(frame) => return Ok(frame),
                Err(why) => why,
            },
        };
        if !ordinary_desktop() {
            return Err(HarnessError::backend(
                "windows",
                "the desktop is locked or asks for administrator rights",
                true,
            ));
        }
        self.photograph(display, part, size).map_err(|error| {
            self.routes.forget(display);
            HarnessError::backend("windows", format!("{why}, and {error}"), true)
        })
    }

    /// The copy that is kept current, or why there is none.
    fn current(&mut self, display: u32, part: PixelRect) -> Result<Frame, String> {
        for _ in 0..OPEN_AGAIN {
            match self.copy(display, part) {
                Ok(frame) => {
                    self.routes.forget(display);
                    self.cameras.remove(&display);
                    return Ok(frame);
                }
                Err(Blocked::Lost) => {}
                Err(Blocked::Unfit(why)) => {
                    self.routes.turn_away(display, why, Instant::now());
                    return Err(why.to_owned());
                }
                Err(Blocked::Failed(error)) => return Err(error.to_string()),
            }
        }
        Err("the desktop keeps changing".to_owned())
    }

    fn photograph(
        &mut self,
        display: u32,
        part: PixelRect,
        size: (u32, u32),
    ) -> HarnessResult<Frame> {
        let camera = match self.cameras.remove(&display) {
            Some(camera) => camera,
            None => Camera::open(display)?,
        };
        let frame = camera.picture(part, size)?;
        self.cameras.insert(display, camera);
        Ok(frame)
    }

    fn copy(&mut self, display: u32, part: PixelRect) -> Result<Frame, Blocked> {
        let mut copied = match self.copied.remove(&display) {
            Some(copied) => copied,
            None => Copied::open(&format!(r"\\.\DISPLAY{display}"))?,
        };
        copied.refresh()?;
        let frame = copied.read(part)?;
        self.copied.insert(display, copied);
        Ok(frame)
    }
}

fn panes(windows: &[window::Placed], app: &str, corner: (i64, i64)) -> Vec<Pane> {
    let mut owners: HashMap<u32, bool> = HashMap::new();
    windows
        .iter()
        .filter_map(|placed| {
            let own = *owners
                .entry(placed.seen.pid)
                .or_insert_with(|| process::app_id(placed.seen.pid) == app);
            (!own || !placed.click_through).then_some(Pane {
                at: PixelRect {
                    x: placed.bounds.x - corner.0,
                    y: placed.bounds.y - corner.1,
                    ..placed.bounds
                },
                own,
            })
        })
        .collect()
}

impl FrameSource for ScreenCapture {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        display::displays()
    }

    fn app_region(&self, app: &str) -> HarnessResult<LogicalRect> {
        let window = window::of_app(app)?;
        geometry::logical_rect(&display::monitors()?, window.bounds)
            .ok_or_else(|| HarnessError::backend("windows", "no monitor found", true))
    }

    /// Nothing of another application is ever part of an application's frame:
    /// the windows must stand still while the screen is read.
    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        let Some(app) = &plan.app_bundle_id else {
            return self.pixels(&plan.display, plan.native);
        };
        let corner = (
            plan.display.logical.x as i64 + plan.native.x,
            plan.display.logical.y as i64 + plan.native.y,
        );
        for _ in 0..STILL {
            let before = window::placed()?;
            let frame = self.pixels(&plan.display, plan.native)?;
            if window::placed()? == before {
                return Ok(only_own(&frame, &panes(&before, app, corner)));
            }
        }
        Err(HarnessError::backend(
            "windows",
            "the windows keep moving",
            true,
        ))
    }
}
