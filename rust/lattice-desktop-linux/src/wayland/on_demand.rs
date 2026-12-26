//! The shared window, asked for when something first needs it.
//!
//! The person answers a question of the desktop, which can take minutes. The
//! question therefore stays open on a thread of its own while callers are told
//! to come back.

use std::any::Any;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_control_core::layout::DisplaySnapshot;
use lattice_control_core::permissions::TccReport;
use lattice_control_core::port::{
    DesktopPort, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question, TextSinkFacts,
};
use lattice_control_core::sink::HostClass;
use lattice_control_core::target::{ProcessIdentity, WindowAtPoint};
use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, InspectRequest, LogicalPoint, LogicalRect, UiElement, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use super::desk::Desk;
use super::port::{inspector, SharedPicture, WaylandDesktop};
use super::tokens::TokenStore;
use crate::atspi::AtspiInspector;
use crate::caps::WaylandCaps;
use crate::random;

/// How long one call waits for the person before it asks to be repeated.
const PATIENCE: Duration = Duration::from_secs(12);

struct Shared {
    desk: Arc<Desk>,
    inspector: AtspiInspector,
    picture: SharedPicture,
    desktop: WaylandDesktop,
}

impl Shared {
    fn open(caps: WaylandCaps, tokens: Arc<dyn TokenStore>) -> HarnessResult<Self> {
        let desk = Desk::open(caps, tokens)?;
        let inspector = inspector(&desk)?;
        Ok(Self {
            picture: SharedPicture::new(desk.clone()),
            desktop: WaylandDesktop::new(desk.clone(), inspector.cache())?,
            inspector,
            desk,
        })
    }
}

enum Stage {
    Idle,
    Asking,
    Ready(Arc<Shared>),
    Refused(HarnessError),
}

struct Inner {
    caps: WaylandCaps,
    before: TccReport,
    tokens: Arc<dyn TokenStore>,
    marker: i64,
    stage: Mutex<Stage>,
    changed: Condvar,
}

impl Inner {
    fn stage(&self) -> MutexGuard<'_, Stage> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(self: &Arc<Self>) -> HarnessResult<()> {
        let inner = self.clone();
        thread::Builder::new()
            .name("window-share".into())
            .spawn(move || {
                let answer = Shared::open(inner.caps, inner.tokens.clone());
                *inner.stage() = match answer {
                    Ok(shared) => Stage::Ready(Arc::new(shared)),
                    Err(error) => Stage::Refused(error),
                };
                inner.changed.notify_all();
            })
            .map(drop)
            .map_err(|error| HarnessError::internal(format!("ask for a window: {error}")))
    }

    /// The shared window. Asks the person for one if there is none, and once
    /// more after they ended the sharing or refused.
    fn shared(self: &Arc<Self>) -> HarnessResult<Arc<Shared>> {
        let mut stage = self.stage();
        if let Stage::Ready(shared) = &*stage {
            let state = shared.desk.check();
            let shared = shared.clone();
            return state.map(|()| shared).inspect_err(|_| *stage = Stage::Idle);
        }
        if matches!(*stage, Stage::Idle) {
            self.ask()?;
            *stage = Stage::Asking;
        }
        let (mut stage, _) = self
            .changed
            .wait_timeout_while(stage, PATIENCE, |stage| matches!(stage, Stage::Asking))
            .unwrap_or_else(PoisonError::into_inner);
        match std::mem::replace(&mut *stage, Stage::Idle) {
            Stage::Ready(shared) => {
                *stage = Stage::Ready(shared.clone());
                Ok(shared)
            }
            Stage::Refused(error) => Err(error),
            Stage::Idle => Err(HarnessError::not_found("a shared window")),
            Stage::Asking => {
                *stage = Stage::Asking;
                Err(HarnessError::backend(
                    "screen share",
                    "the desktop is asking which window to share; answer it and try again",
                    true,
                ))
            }
        }
    }

    fn open_now(&self) -> Option<Arc<Shared>> {
        match &*self.stage() {
            Stage::Ready(shared) => Some(shared.clone()),
            _ => None,
        }
    }
}

/// The Wayland desktop, whose window is asked for at the first use.
#[derive(Clone)]
pub struct OnDemand(Arc<Inner>);

impl OnDemand {
    /// `before` is what holds until the person has shared a window.
    pub fn new(
        caps: WaylandCaps,
        before: TccReport,
        tokens: Arc<dyn TokenStore>,
    ) -> HarnessResult<Self> {
        Ok(Self(Arc::new(Inner {
            caps,
            before,
            tokens,
            marker: random::nonce()?,
            stage: Mutex::new(Stage::Idle),
            changed: Condvar::new(),
        })))
    }

    /// What the person granted so far. It asks nothing.
    pub fn permissions(&self) -> TccReport {
        self.0
            .open_now()
            .map_or(self.0.before, |shared| shared.desktop.permissions())
    }

    async fn shared(&self) -> HarnessResult<Arc<Shared>> {
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || inner.shared())
            .await
            .map_err(|error| HarnessError::internal(format!("ask for a window: {error}")))?
    }
}

impl UiInspector for OnDemand {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        Box::pin(async move { self.shared().await?.inspector.inspect(request).await })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        Box::pin(async move { self.shared().await?.inspector.focused_element().await })
    }
}

impl FrameSource for OnDemand {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        self.0.shared()?.picture.displays()
    }

    fn app_region(&self, app: &str) -> HarnessResult<LogicalRect> {
        self.0.shared()?.picture.app_region(app)
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        self.0.shared()?.picture.grab(plan)
    }
}

impl DesktopPort for OnDemand {
    fn marker(&self) -> i64 {
        self.0.marker
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        self.0.shared()?.desktop.front()
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        DesktopPort::displays(&self.0.shared()?.desktop)
    }

    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        self.0.shared()?.desktop.windows_at(points)
    }

    fn host_class(&self, process: &ProcessIdentity) -> HostClass {
        self.0.open_now().map_or(HostClass::Unknown, |shared| {
            shared.desktop.host_class(process)
        })
    }

    fn text_sink(&self, element_id: &str) -> HarnessResult<TextSinkFacts> {
        self.0.shared()?.desktop.text_sink(element_id)
    }

    fn actuate(
        &self,
        event: &InputEvent,
        display: &DisplayInfo,
        holds: &Holds<'_>,
        still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()> {
        let shared = self
            .0
            .open_now()
            .ok_or_else(|| HarnessError::denied("input", "no window is shared"))?;
        shared.desktop.actuate(event, display, holds, still_allowed)
    }

    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        self.0.shared()?.desktop.ask(question)
    }

    fn cue(&self, cue: PointerCue) {
        if let Some(shared) = self.0.open_now() {
            shared.desktop.cue(cue);
        }
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        self.0.shared()?.desktop.watch_input(watch)
    }
}
