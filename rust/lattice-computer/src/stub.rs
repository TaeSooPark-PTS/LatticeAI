use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use lattice_harness_api::computer::{
    DisplayInfo, InputEvent, InspectRequest, LogicalPoint, LogicalRect, UiElement, UiInspector,
    UiSnapshot,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::capture::RegionCapturer;
use crate::control::program::boot_clock;
use crate::control::serve::serve;
use crate::control::{Connector, ControlClient, ControlSession, Desktop, InputGuard, Pipes};
use lattice_control_core::chord as input;
use lattice_control_core::coords::{self, PixelRect};
use lattice_control_core::frame::Frame;
use lattice_control_core::grab::{FrameSource, GrabPlan};
use lattice_control_core::guardrail::GuardrailPacks;
use lattice_control_core::held::{Gesture, HeldInputLedger};
use lattice_control_core::layout::{DisplaySnapshot, LayoutSignal};
use lattice_control_core::physical::InputOrigin;
use lattice_control_core::port::{
    ControlName, FrontWindow, Holds, InputWatch, PanelAnswer, PointerCue, Question, TextSinkFacts,
};
use lattice_control_core::protocol::{Greeting, NetworkIsolation, CONTROL_PROTOCOL};
use lattice_control_core::target::WindowAtPoint;
use lattice_control_core::AtomicKillSwitch;
use lattice_control_core::{DesktopPort, HostClass, ProcessIdentity};
use tokio::task::JoinSet;

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Marker of the events a [`ScriptedDesktop`] posts.
pub const SCRIPTED_MARKER: i64 = 41;
/// Version of every application on a [`ScriptedDesktop`].
pub const SCRIPTED_VERSION: &str = "2.1";

type Reaction = Box<dyn Fn(&ScriptedDesktop, &InputEvent) + Send + Sync>;

/// A desktop that follows a script and records what was done to it.
pub struct ScriptedDesktop {
    snapshot: Mutex<UiSnapshot>,
    displays: Mutex<Vec<DisplayInfo>>,
    layout: Arc<Mutex<Option<LayoutSignal>>>,
    names: Mutex<HashMap<String, String>>,
    secure_input: AtomicBool,
    injected: Mutex<Vec<InputEvent>>,
    questions: Mutex<Vec<Question>>,
    answers: Mutex<VecDeque<PanelAnswer>>,
    cues: Mutex<Vec<PointerCue>>,
    cover: Mutex<Option<ProcessIdentity>>,
    watch: Arc<Mutex<Option<InputWatch>>>,
    reaction: Mutex<Option<Arc<Reaction>>>,
}

fn process(app: &str) -> ProcessIdentity {
    ProcessIdentity {
        pid: 100,
        started: 1,
        signature: app.to_string(),
    }
}

impl ScriptedDesktop {
    pub fn new(snapshot: UiSnapshot) -> Self {
        let displays = vec![snapshot.display];
        Self {
            snapshot: Mutex::new(snapshot),
            displays: Mutex::new(displays),
            layout: Arc::default(),
            names: Mutex::default(),
            secure_input: AtomicBool::new(false),
            injected: Mutex::default(),
            questions: Mutex::default(),
            answers: Mutex::default(),
            cues: Mutex::default(),
            cover: Mutex::default(),
            watch: Arc::default(),
            reaction: Mutex::default(),
        }
    }

    pub fn set_secure_input(&self, enabled: bool) {
        self.secure_input.store(enabled, Ordering::SeqCst);
    }

    /// Arranges the displays anew. `announced` tells whether the system says so.
    pub fn plug(&self, displays: Vec<DisplayInfo>, announced: bool) {
        *guard(&self.displays) = displays;
        if let Some(signal) = guard(&self.layout).as_ref().filter(|_| announced) {
            signal.invalidate();
        }
    }

    /// Gives an element the identifier its application chose.
    pub fn name(&self, element_id: &str, identifier: &str) {
        guard(&self.names).insert(element_id.into(), identifier.into());
    }

    pub fn set_snapshot(&self, snapshot: UiSnapshot) {
        let mut current = guard(&self.snapshot);
        let _ = std::mem::replace(&mut *current, snapshot);
    }

    pub fn snapshot(&self) -> UiSnapshot {
        guard(&self.snapshot).clone()
    }

    pub fn injected(&self) -> Vec<InputEvent> {
        guard(&self.injected).clone()
    }

    /// Runs `react` right after each event, as an application would.
    pub fn on_event(&self, react: impl Fn(&Self, &InputEvent) + Send + Sync + 'static) {
        guard(&self.reaction).replace(Arc::new(Box::new(react)));
    }

    /// Queues the answer to the next question. Without one the person declines.
    pub fn answer(&self, approved: bool, input: InputOrigin) {
        guard(&self.answers).push_back(PanelAnswer { approved, input });
    }

    pub fn questions(&self) -> Vec<Question> {
        guard(&self.questions).clone()
    }

    pub fn cues(&self) -> Vec<PointerCue> {
        guard(&self.cues).clone()
    }

    /// Puts a window of another program over everything.
    pub fn cover(&self, app: Option<&str>) {
        *guard(&self.cover) = app.map(|app| ProcessIdentity {
            pid: 200,
            ..process(app)
        });
    }

    /// Reports an input event as the system would, marked with `marker`.
    pub fn person_input(&self, marker: i64) {
        let watch = guard(&self.watch).clone();
        if let Some(watch) = watch {
            watch(marker);
        }
    }

    pub fn is_watched(&self) -> bool {
        guard(&self.watch).is_some()
    }

    fn validate(&self, event: &InputEvent, display: &DisplayInfo) -> HarnessResult<()> {
        let points = match event {
            InputEvent::Click { at, count, .. } => {
                if !(1..=3).contains(count) {
                    return Err(HarnessError::invalid(format!(
                        "click count {count} is not 1-3"
                    )));
                }
                vec![*at]
            }
            InputEvent::Move { to } => vec![*to],
            InputEvent::Drag { from, to } => vec![*from, *to],
            InputEvent::Scroll { at, .. } => vec![*at],
            InputEvent::Type { .. } => {
                if self.secure_input.load(Ordering::SeqCst) {
                    return Err(HarnessError::denied(
                        "secure_input",
                        "secure event input is enabled system-wide; typing is blocked",
                    ));
                }
                Vec::new()
            }
            InputEvent::Key { chord } => {
                input::parse_chord(chord)?;
                Vec::new()
            }
            InputEvent::AxAction { element_id, .. } => {
                if !guard(&self.snapshot)
                    .elements
                    .iter()
                    .any(|element| &element.id == element_id)
                {
                    return Err(HarnessError::not_found(format!("element {element_id}")));
                }
                Vec::new()
            }
        };
        for point in points {
            let owner = coords::resolve_display(&guard(&self.displays), Some(display), point)?;
            coords::event_point(&owner, point)?;
        }
        Ok(())
    }
}

impl UiInspector for ScriptedDesktop {
    fn inspect<'a>(&'a self, request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        Box::pin(async move {
            let mut snapshot = guard(&self.snapshot).clone();
            if let Some(bundle) = &request.app_bundle_id {
                if bundle != &snapshot.app_bundle_id {
                    return Err(HarnessError::not_found(format!(
                        "an on-screen application with bundle id {bundle}"
                    )));
                }
            }
            if !request.roles.is_empty() {
                snapshot
                    .elements
                    .retain(|element| request.roles.contains(&element.role));
            }
            let limit = request.max_elements.max(1);
            if snapshot.elements.len() > limit {
                snapshot.elements.truncate(limit);
                snapshot.truncated = true;
            }
            Ok(snapshot)
        })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        Box::pin(async move {
            Ok(guard(&self.snapshot)
                .elements
                .iter()
                .find(|element| element.focused)
                .cloned())
        })
    }
}

struct Watching(Arc<Mutex<Option<InputWatch>>>);

impl Drop for Watching {
    fn drop(&mut self) {
        guard(&self.0).take();
    }
}

impl DesktopPort for ScriptedDesktop {
    fn marker(&self) -> i64 {
        SCRIPTED_MARKER
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        let app = guard(&self.snapshot).app_bundle_id.clone();
        Ok(FrontWindow {
            process: process(&app),
            app,
            window: 1,
        })
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        Ok(guard(&self.displays)
            .iter()
            .map(|display| DisplaySnapshot::from_info(display, 1))
            .collect())
    }

    fn watch_layout(&self, signal: LayoutSignal) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        guard(&self.layout).replace(signal);
        Ok(Box::new(()))
    }

    fn control_name(
        &self,
        _process: &ProcessIdentity,
        element_id: &str,
    ) -> HarnessResult<ControlName> {
        Ok(ControlName {
            version: SCRIPTED_VERSION.into(),
            id: guard(&self.names).get(element_id).cloned(),
        })
    }

    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        let top = match guard(&self.cover).clone() {
            Some(cover) => cover,
            None => self.front()?.process,
        };
        for at in points {
            coords::resolve_display(&guard(&self.displays), None, *at)?;
        }
        Ok(points
            .iter()
            .map(|at| WindowAtPoint {
                at: *at,
                process: top.clone(),
                window: 1,
            })
            .collect())
    }

    fn host_class(&self, _process: &ProcessIdentity) -> HostClass {
        HostClass::Ordinary
    }

    fn text_sink(&self, element_id: &str) -> HarnessResult<TextSinkFacts> {
        guard(&self.snapshot)
            .elements
            .iter()
            .find(|element| element.id == element_id)
            .map(|element| TextSinkFacts {
                value_settable: element.enabled,
                readback_matches: element.value.is_some(),
                submits_while_typing: false,
            })
            .ok_or_else(|| HarnessError::not_found(format!("element {element_id}")))
    }

    fn actuate(
        &self,
        event: &InputEvent,
        display: &DisplayInfo,
        holds: &Holds<'_>,
        still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()> {
        self.validate(event, display)?;
        if !still_allowed() {
            return Err(HarnessError::Cancelled {
                reason: "the lease ended".into(),
            });
        }
        let gesture = match event {
            InputEvent::Click { at, .. } => Some((Gesture::Press, *at)),
            InputEvent::Drag { from, .. } => Some((Gesture::Drag, *from)),
            _ => None,
        };
        let held = gesture
            .map(|(gesture, at)| holds.press(gesture, 0, at, || Ok(())))
            .transpose()?;
        guard(&self.injected).push(event.clone());
        self.person_input(SCRIPTED_MARKER);
        if let Some(held) = held {
            held.release(|| {});
        }
        let reaction = guard(&self.reaction).clone();
        if let Some(react) = reaction {
            react(self, event);
        }
        Ok(())
    }

    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer> {
        guard(&self.questions).push(question.clone());
        Ok(guard(&self.answers).pop_front().unwrap_or(PanelAnswer {
            approved: false,
            input: InputOrigin::Foreign,
        }))
    }

    fn cue(&self, cue: PointerCue) {
        guard(&self.cues).push(cue);
    }

    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        guard(&self.watch).replace(watch);
        Ok(Box::new(Watching(self.watch.clone())))
    }
}

/// A guard inside the same process, for scripts that never really press.
#[derive(Debug, Default)]
pub struct NearbyGuard {
    ledger: HeldInputLedger,
    pub missing: AtomicBool,
}

impl NearbyGuard {
    pub fn ledger_is_empty(&self) -> bool {
        self.ledger.held().is_empty()
    }
}

impl InputGuard for NearbyGuard {
    fn ledger(&self) -> &HeldInputLedger {
        &self.ledger
    }

    fn ensure(&self) -> HarnessResult<()> {
        if self.missing.load(Ordering::SeqCst) {
            return unsupported("the input guard");
        }
        self.ledger
            .beat_guard(lattice_sys::clock::boot_ms().unwrap_or(1));
        Ok(())
    }

    fn rest(&self) {}
}

pub struct SyntheticScreen {
    display: DisplayInfo,
    pixels: Mutex<Frame>,
    windows: Vec<(String, LogicalRect)>,
}

impl SyntheticScreen {
    pub fn new(display: DisplayInfo, fill: [u8; 4]) -> Self {
        Self {
            pixels: Mutex::new(Frame::solid(
                display.pixel_width,
                display.pixel_height,
                fill,
            )),
            display,
            windows: Vec::new(),
        }
    }

    pub fn with_window(mut self, bundle_id: &str, frame: LogicalRect) -> Self {
        self.windows.push((bundle_id.to_string(), frame));
        self
    }

    pub fn paint(&self, region: LogicalRect, rgba: [u8; 4]) {
        let pixels = coords::region_pixels(&self.display, region);
        guard(&self.pixels).fill(pixels, rgba);
    }
}

fn crop(frame: &Frame, rect: PixelRect) -> HarnessResult<Frame> {
    let left = rect.x.max(0) as u32;
    let top = rect.y.max(0) as u32;
    let right = (left + rect.width).min(frame.width);
    let bottom = (top + rect.height).min(frame.height);
    if right <= left || bottom <= top {
        return Err(HarnessError::invalid(format!(
            "crop {rect:?} is outside the frame"
        )));
    }
    let mut rgba = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
    for y in top..bottom {
        let start = (y as usize * frame.width as usize + left as usize) * 4;
        let end = (y as usize * frame.width as usize + right as usize) * 4;
        rgba.extend_from_slice(&frame.rgba[start..end]);
    }
    Frame::new(right - left, bottom - top, rgba)
}

impl FrameSource for SyntheticScreen {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        Ok(vec![self.display])
    }

    fn app_region(&self, bundle_id: &str) -> HarnessResult<LogicalRect> {
        self.windows
            .iter()
            .find(|(bundle, _)| bundle == bundle_id)
            .map(|(_, frame)| *frame)
            .ok_or_else(|| HarnessError::not_found(format!("a visible window of {bundle_id}")))
    }

    fn grab(&self, plan: &GrabPlan) -> HarnessResult<Frame> {
        let native = crop(&guard(&self.pixels), plan.native)?;
        Ok(native.resized(plan.width, plan.height))
    }
}

fn unsupported<T>(feature: &str) -> HarnessResult<T> {
    Err(HarnessError::unsupported(format!(
        "{feature} requires macOS"
    )))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedInspector;

impl UiInspector for UnsupportedInspector {
    fn inspect<'a>(&'a self, _request: InspectRequest) -> BoxFuture<'a, HarnessResult<UiSnapshot>> {
        Box::pin(async move { unsupported("accessibility inspection") })
    }

    fn focused_element<'a>(&'a self) -> BoxFuture<'a, HarnessResult<Option<UiElement>>> {
        Box::pin(async move { unsupported("accessibility inspection") })
    }
}

/// The desktop of a platform without desktop control. Nothing it is asked to
/// do succeeds.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedDesktop;

impl DesktopPort for UnsupportedDesktop {
    fn marker(&self) -> i64 {
        0
    }

    fn front(&self) -> HarnessResult<FrontWindow> {
        unsupported("window identity")
    }

    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>> {
        unsupported("display arrangement")
    }

    fn windows_at(&self, _points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>> {
        unsupported("window identity")
    }

    fn host_class(&self, _process: &ProcessIdentity) -> HostClass {
        HostClass::Unknown
    }

    fn text_sink(&self, _element_id: &str) -> HarnessResult<TextSinkFacts> {
        unsupported("text input")
    }

    fn actuate(
        &self,
        _event: &InputEvent,
        _display: &DisplayInfo,
        _holds: &Holds<'_>,
        _still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()> {
        unsupported("input")
    }

    fn ask(&self, _question: &Question) -> HarnessResult<PanelAnswer> {
        unsupported("the approval panel")
    }

    fn cue(&self, _cue: PointerCue) {}

    fn watch_input(&self, _watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        unsupported("input watching")
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedFrameSource;

impl FrameSource for UnsupportedFrameSource {
    fn displays(&self) -> HarnessResult<Vec<DisplayInfo>> {
        unsupported("screen capture")
    }

    fn app_region(&self, _bundle_id: &str) -> HarnessResult<LogicalRect> {
        unsupported("screen capture")
    }

    fn grab(&self, _plan: &GrabPlan) -> HarnessResult<Frame> {
        unsupported("screen capture")
    }
}

/// A whole control session inside this process, reached through the same
/// protocol as the real helper.
pub struct ScriptedControl {
    pub desktop: Arc<ScriptedDesktop>,
    pub screen: Arc<SyntheticScreen>,
    pub guard: Arc<NearbyGuard>,
    pub session: Arc<ControlSession>,
    pub isolation: Option<NetworkIsolation>,
    serving: Serving,
}

impl ScriptedControl {
    /// A desktop whose application in front fills `screen`.
    pub fn new(snapshot: UiSnapshot, screen: SyntheticScreen) -> HarnessResult<Self> {
        Self::reviewed(snapshot, screen, GuardrailPacks::default())
    }

    /// Like [`Self::new`], with reviewed tables installed.
    pub fn reviewed(
        snapshot: UiSnapshot,
        screen: SyntheticScreen,
        guardrails: GuardrailPacks,
    ) -> HarnessResult<Self> {
        let desktop = Arc::new(ScriptedDesktop::new(snapshot));
        let screen = Arc::new(screen);
        let guard = Arc::new(NearbyGuard::default());
        let capturer = RegionCapturer::new(screen.clone()).with_inspector(desktop.clone());
        let session = ControlSession::new(
            Desktop {
                inspector: desktop.clone(),
                capturer: Arc::new(capturer),
                port: desktop.clone(),
                guard: guard.clone(),
                guardrails,
                tcc: Arc::new(crate::tcc_report),
            },
            AtomicKillSwitch::new(),
            boot_clock()?,
        );
        Ok(Self {
            desktop,
            screen,
            guard,
            session,
            isolation: Some(NetworkIsolation::SystemCallFilter),
            serving: Serving::default(),
        })
    }

    pub fn client(&self, switch: AtomicKillSwitch) -> Arc<ControlClient> {
        ControlClient::new(
            Nearby {
                session: self.session.clone(),
                isolation: self.isolation,
                serving: self.serving.clone(),
            },
            switch,
        )
    }
}

type Serving = Arc<Mutex<JoinSet<HarnessResult<()>>>>;

struct Nearby {
    session: Arc<ControlSession>,
    isolation: Option<NetworkIsolation>,
    serving: Serving,
}

impl Connector for Nearby {
    fn connect(&self) -> HarnessResult<Pipes> {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let (reader, writer) = tokio::io::split(near);
        let (far_reader, far_writer) = tokio::io::split(far);
        let greeting = Greeting {
            protocol: CONTROL_PROTOCOL,
            pid: std::process::id(),
            isolation: self.isolation,
            tcc: crate::tcc_report(),
        };
        guard(&self.serving).spawn(serve(
            self.session.clone(),
            greeting,
            far_reader,
            far_writer,
        ));
        Ok(Pipes {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: None,
        })
    }
}
