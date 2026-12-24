//! Reading the screen: a monitor, or what one application shows on it.

use std::collections::HashMap;
use std::time::Duration;

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_harness_api::computer::{DisplayInfo, LogicalRect};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::display::{self, PerMonitor};
use crate::dxgi::{Blocked, Copied};
use crate::patches::{only_own, Pane};
use crate::worker::Worker;
use crate::{geometry, process, window};

const GRAB_LIMIT: Duration = Duration::from_secs(5);
const OPEN_AGAIN: usize = 3;
const STILL: usize = 4;

/// Captures through the graphics card, from a thread of its own.
pub struct ScreenCapture {
    worker: Worker<Screens>,
}

impl ScreenCapture {
    pub fn new() -> HarnessResult<Self> {
        Ok(Self {
            worker: Worker::start("lattice-capture", || {
                Ok(Screens {
                    copied: HashMap::new(),
                    _aware: PerMonitor::enter()?,
                })
            })?,
        })
    }

    fn pixels(&self, display: u32, part: PixelRect) -> HarnessResult<Frame> {
        self.worker
            .run(GRAB_LIMIT, move |screens| screens.read(display, part))
    }
}

struct Screens {
    copied: HashMap<u32, Copied>,
    _aware: PerMonitor,
}

impl Screens {
    fn read(&mut self, display: u32, part: PixelRect) -> HarnessResult<Frame> {
        for _ in 0..OPEN_AGAIN {
            match self.copy(display, part) {
                Ok(frame) => return Ok(frame),
                Err(blocked) => {
                    self.copied.remove(&display);
                    match blocked {
                        Blocked::Lost => {}
                        Blocked::Unfit(why) => {
                            return Err(HarnessError::unsupported(format!(
                                "reading this monitor: {why}"
                            )))
                        }
                        Blocked::Failed(error) => return Err(error),
                    }
                }
            }
        }
        Err(HarnessError::backend(
            "windows",
            "the desktop is locked or keeps changing",
            true,
        ))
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
            return self.pixels(plan.display.display_id, plan.native);
        };
        let corner = (
            plan.display.logical.x as i64 + plan.native.x,
            plan.display.logical.y as i64 + plan.native.y,
        );
        for _ in 0..STILL {
            let before = window::placed()?;
            let frame = self.pixels(plan.display.display_id, plan.native)?;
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
