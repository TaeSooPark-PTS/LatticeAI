//! One desktop, one lease, one action at a time.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use lattice_control_core::action::{
    ActionGrade, ActionSet, DataSource, EffectEvidence, EffectSet, FlowEdgeV2, PreparedAction,
};
use lattice_control_core::actor::{LeaseActor, PermitRefusal, StopHandle};
use lattice_control_core::consent::{self, ConsentAnswer, ConsentRequest, FieldValue};
use lattice_control_core::digest::framed_sha256;
use lattice_control_core::grab::sensitive_app;
use lattice_control_core::guardrail::{ActionEffect, ElementKey, GuardrailPacks};
use lattice_control_core::held::HeldInputLedger;
use lattice_control_core::layout::{self, LayoutBound, LayoutError};
use lattice_control_core::lease::{ActionLease, LeaseBudget, MAX_TARGETS};
use lattice_control_core::outline::element_digest;
use lattice_control_core::permit::{
    dispatch, ActuationPermit, Actuator, DispatchRefusal, LiveState,
};
use lattice_control_core::physical::{InputOrigin, PhysicalYield};
use lattice_control_core::port::{
    ControlName, DesktopPort, FrontWindow, Holds, PanelAnswer, PointerCue, Question,
};
use lattice_control_core::predicates::{Grounding, Predicate, StabilityEvidence};
use lattice_control_core::protocol::{
    CaptureQuery, CapturedPicture, ControlObservation, ControlStatus, ControlStep, LeaseView,
    ObserveQuery, StepOutcome, TextPlace,
};
use lattice_control_core::screen::{DataSlot, ScreenSlots};
use lattice_control_core::sink::TextSinkProof;
use lattice_control_core::target::TargetPin;
use lattice_control_core::{AtomicKillSwitch, BootMs};
use lattice_harness_api::computer::{
    ComputerStepReport, DisplayInfo, InputEvent, InspectRequest, KillSwitch, LogicalRect,
    PostCondition, UiElement, UiInspector, UiSnapshot,
};
use lattice_harness_api::security::SensitiveSurface;
use lattice_harness_api::{HarnessError, HarnessResult};

use super::arrangement::{self, Arrangement};
use super::classify;
use super::watch::{region_of, watch, Burst};
use crate::capture::{Look, RegionCapturer};

pub(crate) const INSPECT_ELEMENTS: usize = 600;
pub(crate) const INSPECT_DEPTH: u32 = 24;
const QUIET_AFTER_PERSON_MS: u64 = 500;
const MAX_QUESTIONS: usize = 2;
const MAX_WAITS: usize = 5;
const SCREEN_TEXT_CHARS: usize = 12_000;
const RATE_WAIT: Duration = Duration::from_millis(250);

/// Tells the time since boot and names the boot.
pub type BootClock = Arc<dyn Fn() -> BootMs + Send + Sync>;

/// Makes sure the input guard runs before anything may be pressed.
pub trait InputGuard: Send + Sync + 'static {
    fn ledger(&self) -> &HeldInputLedger;
    /// Starts the guard if it is not running. Blocks until it answers.
    fn ensure(&self) -> HarnessResult<()>;
    /// Ends the guard once nothing can be held any more.
    fn rest(&self);
}

/// Reads what the person granted, without asking for anything.
pub type Permissions = Arc<dyn Fn() -> lattice_control_core::TccReport + Send + Sync>;

/// The parts of one desktop.
pub struct Desktop {
    pub inspector: Arc<dyn UiInspector>,
    pub capturer: Arc<RegionCapturer>,
    pub port: Arc<dyn DesktopPort>,
    pub guard: Arc<dyn InputGuard>,
    /// Reviewed tables of what the controls of applications do.
    pub guardrails: GuardrailPacks,
    pub tcc: Permissions,
}

struct Running {
    actor: LeaseActor,
    person: Arc<PhysicalYield>,
    _watch: Box<dyn Any + Send + Sync>,
}

#[derive(Default)]
pub(super) struct Surface {
    generation: u64,
    front: Option<(FrontWindow, String)>,
    pub(super) elements: Vec<UiElement>,
}

#[derive(Default)]
pub(super) struct State {
    running: Option<Running>,
    pub(super) surface: Surface,
    leases: u64,
}

/// Judges and performs every desktop action of the application.
pub struct ControlSession {
    pub(super) desktop: Desktop,
    switch: AtomicKillSwitch,
    clock: BootClock,
    pub(super) state: tokio::sync::Mutex<State>,
    stop: Mutex<Option<StopHandle>>,
    dismissed: AtomicBool,
    pub(super) arrangement: Arrangement,
    /// The text of the last picture that left this process.
    screen: Mutex<ScreenSlots>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> HarnessResult<T> + Send + 'static,
) -> HarnessResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| HarnessError::internal(format!("desktop task failed: {error}")))?
}

struct PortActuator<'a> {
    port: &'a dyn DesktopPort,
    display: DisplayInfo,
    holds: Holds<'a>,
    switch: &'a AtomicKillSwitch,
    epoch: u64,
}

impl Actuator for PortActuator<'_> {
    type Error = HarnessError;

    fn actuate(
        &mut self,
        event: &InputEvent,
        still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()> {
        self.port.actuate(event, &self.display, &self.holds, &|| {
            still_allowed() && !self.switch.aborted(self.epoch)
        })
    }
}

/// Everything seen just before an action is judged.
#[derive(Clone)]
struct Target {
    front: FrontWindow,
    display: DisplayInfo,
    title: String,
    element_frame: Option<LogicalRect>,
    action: PreparedAction,
    grounding: Grounding,
}

enum Refused {
    Blocked(String),
    NeedsLease,
    NeedsYes(Box<Target>),
    TooFast,
}

struct Ready<'a> {
    permit: ActuationPermit,
    look: Target,
    burst: Option<Burst<'a>>,
}

impl From<HarnessError> for Refused {
    fn from(error: HarnessError) -> Self {
        Self::Blocked(error.to_string())
    }
}

fn describe(event: &InputEvent) -> (String, String) {
    let at = |x: f64, y: f64| format!("{x:.0}, {y:.0}");
    match event {
        InputEvent::Click { at: p, count, .. } => (format!("click x{count}"), at(p.x, p.y)),
        InputEvent::Move { to } => ("move".into(), at(to.x, to.y)),
        InputEvent::Drag { from, to } => (
            "drag".into(),
            format!("{} → {}", at(from.x, from.y), at(to.x, to.y)),
        ),
        InputEvent::Scroll { at: p, dx, dy } => {
            ("scroll".into(), format!("{} by {dx}, {dy}", at(p.x, p.y)))
        }
        InputEvent::Type { text } => ("type".into(), text.clone()),
        InputEvent::Key { chord } => ("press".into(), chord.join("+")),
        InputEvent::AxAction { action, .. } => ("activate".into(), action.clone()),
    }
}

fn refusal_text(refusal: PermitRefusal) -> String {
    match refusal {
        PermitRefusal::Predicate(predicate) => {
            let name = serde_json::to_value(predicate).unwrap_or_default();
            format!(
                "denied: {} did not hold",
                name.as_str().unwrap_or("a condition")
            )
        }
        PermitRefusal::Revoked => "stopped: the person took over or ended the lease".into(),
        PermitRefusal::Idle => "stopped: the lease was idle too long".into(),
        PermitRefusal::RateLimited => "denied: too many actions per second".into(),
        PermitRefusal::ActionsExhausted => "denied: the lease has no actions left".into(),
        PermitRefusal::CharsExhausted => "denied: the lease has no characters left".into(),
        PermitRefusal::Busy => "denied: another action is still running".into(),
    }
}

impl ControlSession {
    pub fn new(desktop: Desktop, switch: AtomicKillSwitch, clock: BootClock) -> Arc<Self> {
        let arrangement = Arrangement::new(desktop.port.clone(), clock().ms);
        let session = Arc::new(Self {
            desktop,
            switch,
            clock,
            state: tokio::sync::Mutex::default(),
            stop: Mutex::new(None),
            dismissed: AtomicBool::new(false),
            arrangement,
            screen: Mutex::default(),
        });
        let weak = Arc::downgrade(&session);
        session.switch.on_engage(move |_| {
            if let Some(session) = weak.upgrade() {
                session.end_lease();
            }
        });
        session
    }

    pub fn switch(&self) -> &AtomicKillSwitch {
        &self.switch
    }

    /// Ends the lease at once, without waiting for a running step.
    pub fn end_lease(&self) {
        if let Some(stop) = lock(&self.stop).take() {
            stop.stop();
        }
        self.dismissed.store(true, Ordering::SeqCst);
        self.desktop.guard.ledger().raise_abort();
        self.desktop.port.cue(PointerCue::Hide);
    }

    fn view(&self, running: &Running) -> LeaseView {
        let now = (self.clock)();
        let state = running.actor.snapshot(now);
        LeaseView {
            active: state.active,
            actions_left: state.actions_left,
            chars_left: state.chars_left,
            expires_in_ms: state.not_after.since(now).unwrap_or(0),
        }
    }

    pub async fn status(&self) -> ControlStatus {
        let state = self.state.lock().await;
        ControlStatus {
            stopped: self
                .switch
                .engaged()
                .then(|| self.switch.reason().unwrap_or_default()),
            lease: state.running.as_ref().map(|running| self.view(running)),
            needs_review: self.desktop.guard.ledger().needs_review(),
            tcc: (self.desktop.tcc)(),
        }
    }

    pub(super) async fn front(&self) -> HarnessResult<FrontWindow> {
        let port = self.desktop.port.clone();
        blocking(move || port.front()).await
    }

    pub(super) async fn inspect(&self) -> HarnessResult<(UiSnapshot, Option<UiElement>)> {
        let snapshot = self
            .desktop
            .inspector
            .inspect(InspectRequest {
                app_bundle_id: None,
                max_elements: INSPECT_ELEMENTS,
                max_depth: INSPECT_DEPTH,
                roles: Vec::new(),
            })
            .await?;
        let focused = self
            .desktop
            .inspector
            .focused_element()
            .await
            .ok()
            .flatten();
        Ok((snapshot, focused))
    }

    /// Notes what is in front and returns the generation of that surface.
    pub(super) fn track(surface: &mut Surface, front: &FrontWindow, title: &str) -> u64 {
        let same = surface
            .front
            .as_ref()
            .is_some_and(|(old, old_title)| old == front && old_title == title);
        if !same {
            surface.generation += 1;
            surface.front = Some((front.clone(), title.to_string()));
            surface.elements.clear();
        }
        surface.generation
    }

    pub async fn observe(&self, query: ObserveQuery) -> HarnessResult<ControlObservation> {
        let mut state = self.state.lock().await;
        let layout = self.arrangement.settle().await?;
        let (snapshot, focused) = self.inspect().await?;
        let front = self.front().await?;
        let port = self.desktop.port.clone();
        let process = front.process.clone();
        let host = blocking(move || Ok(port.host_class(&process))).await?;
        let surface_generation = Self::track(&mut state.surface, &front, &snapshot.window_title);
        state.surface.elements.clone_from(&snapshot.elements);
        let sensitive = query
            .event
            .as_ref()
            .and_then(|event| classify::sensitive_target(event, &snapshot, focused.as_ref()));
        Ok(ControlObservation {
            complete: !snapshot.truncated
                && !snapshot.app_bundle_id.trim().is_empty()
                && snapshot.app_bundle_id == front.app,
            app: snapshot.app_bundle_id,
            title: snapshot.window_title,
            sensitive,
            host,
            surface_generation,
            focus: focused
                .filter(|element| !element.secure)
                .map(|element| element.frame.center()),
            layout,
        })
    }

    pub async fn capture(&self, query: CaptureQuery) -> HarnessResult<CapturedPicture> {
        let layout = self.arrangement.settle().await?;
        let window = self.front().await?.window;
        let Look { result, slots } = self.desktop.capturer.look(query.request, window).await?;
        let png_base64 = match (&result.handle, query.picture) {
            (Some(handle), true) => {
                let capturer = self.desktop.capturer.clone();
                let id = handle.id.clone();
                let png = blocking(move || capturer.png(&id)).await?;
                Some(base64::engine::general_purpose::STANDARD.encode(png))
            }
            _ => None,
        };
        if self.arrangement.settle().await? != layout {
            return Err(HarnessError::denied(
                "capture",
                "the displays changed during the capture",
            ));
        }
        let picture = CapturedPicture {
            result,
            png_base64,
            text: slots.told(SCREEN_TEXT_CHARS),
            instruction_like: slots
                .slots()
                .iter()
                .filter(|slot| slot.is_instruction_like())
                .map(DataSlot::id)
                .collect(),
            masked: slots.masks().len(),
            places: slots
                .slots()
                .iter()
                .map(|slot| TextPlace {
                    slot: slot.id(),
                    frame: slot.frame(),
                })
                .collect(),
            layout,
        };
        *lock(&self.screen) = slots;
        Ok(picture)
    }

    async fn look(
        &self,
        state: &mut State,
        step: &ControlStep,
        confirmed: Option<[u8; 32]>,
    ) -> Result<Target, Refused> {
        self.arrangement.settle().await?;
        self.arrangement
            .bind(&step.step.event, step.layout)
            .map_err(Refused::Blocked)?;
        let (snapshot, focused) = self.inspect().await?;
        let front = self.front().await?;
        if snapshot.truncated || snapshot.app_bundle_id != front.app {
            return Err(Refused::Blocked("denied: incomplete AX inspection".into()));
        }
        if sensitive_app(&front.app) || sensitive_app(&snapshot.app_name) {
            return Err(Refused::Blocked(
                "denied: this application is off limits".into(),
            ));
        }
        if front.app != step.expected_app {
            return Err(Refused::Blocked(
                "denied: another application came to the front".into(),
            ));
        }
        let event = &step.step.event;
        if classify::sensitive_target(event, &snapshot, focused.as_ref()).is_some() {
            return Err(Refused::Blocked(format!(
                "denied: the target is a {:?}",
                SensitiveSurface::SecureTextField
            )));
        }
        let before = std::mem::take(&mut state.surface.elements);
        let surface_generation = Self::track(&mut state.surface, &front, &snapshot.window_title);
        let (element, candidates) = classify::grounded(event, &snapshot, focused.as_ref());
        let element = element.cloned();
        super::outline::is_the_chosen_one(step, element.as_ref()).map_err(Refused::Blocked)?;
        let seen_before = element
            .as_ref()
            .and_then(|now| before.iter().find(|old| old.id == now.id));
        let stability = StabilityEvidence {
            identity_stable: seen_before
                .zip(element.as_ref())
                .is_none_or(|(old, now)| old.role == now.role && old.label == now.label),
            geometry_stable: seen_before
                .zip(element.as_ref())
                .is_none_or(|(old, now)| old.frame == now.frame),
            hit_target_stable: element.as_ref().is_none_or(|now| now.enabled),
            occlusion_clear: true,
        };
        let points = layout::points(event);
        let typed = matches!(event, InputEvent::Type { .. });
        let port = self.desktop.port.clone();
        let guard = self.desktop.guard.clone();
        let process = front.process.clone();
        let element_id = element.as_ref().map(|e| e.id.clone());
        let press = matches!(
            event,
            InputEvent::Click { .. } | InputEvent::AxAction { .. }
        );
        let (host, topmost, sink, name) = blocking(move || {
            guard.ensure()?;
            let sink = match (typed, &element_id) {
                (true, Some(id)) => Some(port.text_sink(id)?),
                _ => None,
            };
            let name = match (press, &element_id) {
                (true, Some(id)) => port.control_name(&process, id)?,
                _ => ControlName::default(),
            };
            Ok((
                port.host_class(&process),
                port.windows_at(&points)?,
                sink,
                name,
            ))
        })
        .await?;
        let action = classify::prepare(
            event,
            element.as_ref(),
            &front,
            host,
            &step.source,
            element.as_ref().is_some_and(|e| e.secure),
        );
        let role = element.as_ref().map_or("", |e| e.role.as_str());
        let action = self.review(action, &front.app, role, &name);
        let action = match step.source {
            DataSource::UserDirect => action,
            _ => lock(&self.screen).trace(action, ""),
        };
        let now = (self.clock)();
        let grounding = Grounding {
            candidates,
            observed: action.surface.clone(),
            topmost,
            stability,
            text_proof: sink.map(|facts| TextSinkProof {
                element: element_digest(element.as_ref()),
                value_settable: facts.value_settable,
                readback_matches: facts.readback_matches,
                secure: element.as_ref().is_none_or(|e| e.secure),
                submits_while_typing: facts.submits_while_typing,
            }),
            drag_cancel_proven: true,
            surface_generation,
            policy_epoch: step.policy_epoch,
            physical_input: state
                .running
                .as_ref()
                .is_some_and(|r| r.person.is_active(now, QUIET_AFTER_PERSON_MS)),
            guard_healthy: self.desktop.guard.ledger().guard_alive(now.ms)
                && !self.desktop.guard.ledger().needs_review(),
            a4_confirmed: confirmed,
        };
        Ok(Target {
            front,
            display: snapshot.display,
            title: snapshot.window_title,
            element_frame: element.map(|e| e.frame),
            action,
            grounding,
        })
    }

    /// Replaces the effect of a press by what the reviewed tables say. Only a
    /// control whose role proves that it changes nothing else may be missing
    /// there without needing a person.
    fn review(
        &self,
        action: PreparedAction,
        app: &str,
        role: &str,
        name: &ControlName,
    ) -> PreparedAction {
        let key = ElementKey {
            bundle_id: app,
            version: &name.version,
            role,
            id: name.id.as_deref(),
        };
        let listed = self.desktop.guardrails.effect_of(&key) != ActionEffect::UnknownEffect;
        if !listed && matches!(action.evidence, EffectEvidence::AccessibilityRole { .. }) {
            return action;
        }
        self.desktop.guardrails.judge(action, &key)
    }

    /// The smallest envelope that covers this action and everything the
    /// running lease already allowed.
    fn proposal(state: &State, step: &ControlStep, look: &Target, now: BootMs) -> ActionLease {
        let old = state
            .running
            .as_ref()
            .map(|running| running.actor.lease())
            .filter(|old| old.session == step.session && old.policy_epoch == step.policy_epoch);
        let mut targets = vec![TargetPin {
            app: look.front.app.clone(),
            process: look.front.process.clone(),
            window: Some(look.front.window),
            origins: Vec::new(),
            documents: Vec::new(),
        }];
        let mut flows: Vec<FlowEdgeV2> = look.action.flow.iter().cloned().collect();
        let mut mechanisms: ActionSet = classify::HARMLESS.with(look.action.mechanism);
        let mut effects: EffectSet = look.action.effects;
        if let Some(old) = old {
            for target in &old.targets {
                if !targets.contains(target) && targets.len() < MAX_TARGETS {
                    targets.push(target.clone());
                }
            }
            for flow in &old.flows {
                if !flows.contains(flow) {
                    flows.push(flow.clone());
                }
            }
            mechanisms = mechanisms.union(old.mechanisms);
            effects = effects.union(old.effects);
        }
        let budget = LeaseBudget::default();
        ActionLease {
            id: format!("{}-{}", step.session, state.leases + 1),
            principal: step.principal.clone(),
            workspace: step.workspace.clone(),
            session: step.session.clone(),
            targets,
            flows,
            mechanisms,
            effects,
            not_after: now.plus(budget.ttl_ms),
            budget,
            policy_epoch: step.policy_epoch,
            revocation_generation: state.leases,
            intent_sha256: framed_sha256("lattice.intent.v1", [step.step.intent.as_bytes()]),
        }
    }

    async fn ask(
        &self,
        person: Option<Arc<PhysicalYield>>,
        question: Question,
    ) -> HarnessResult<PanelAnswer> {
        let port = self.desktop.port.clone();
        blocking(move || match person {
            Some(person) => person.while_asking(|| port.ask(&question)),
            None => port.ask(&question),
        })
        .await
    }

    async fn grant(
        &self,
        state: &mut State,
        step: &ControlStep,
        look: &Target,
    ) -> Result<(), Refused> {
        let epoch = self.switch.engagements();
        let mut lease = Self::proposal(state, step, look, (self.clock)());
        let person = state.running.as_ref().map(|r| r.person.clone());
        let answer = self
            .ask(person, Question::Lease(Box::new(lease.clone())))
            .await
            .map_err(|error| Refused::Blocked(format!("approval required: {error}")))?;
        if answer.input == InputOrigin::Own {
            return Err(Refused::Blocked(
                "denied: the approval did not come from a person".into(),
            ));
        }
        if !answer.approved {
            return Err(Refused::Blocked(
                "approval required: the person declined this desktop session".into(),
            ));
        }
        if self.switch.aborted(epoch) {
            return Err(Refused::Blocked("kill switch engaged".into()));
        }
        let now = (self.clock)();
        lease.not_after = now.plus(lease.budget.ttl_ms);
        let actor = LeaseActor::activate(lease, now)
            .map_err(|fault| Refused::Blocked(format!("denied: invalid lease: {fault:?}")))?;
        let person = Arc::new(PhysicalYield::new(
            actor.stop_handle(),
            self.desktop.port.marker(),
        ));
        let (seen, clock, ledger) = (
            person.clone(),
            self.clock.clone(),
            self.desktop.guard.clone(),
        );
        let port = self.desktop.port.clone();
        let watching = blocking(move || {
            port.watch_input(Arc::new(move |marker| {
                if seen.observe(marker, clock()) {
                    ledger.ledger().raise_abort();
                }
            }))
        })
        .await?;
        let old = lock(&self.stop).replace(actor.stop_handle());
        if let Some(old) = old {
            old.stop();
        }
        state.leases += 1;
        state.running = Some(Running {
            actor,
            person,
            _watch: watching,
        });
        Ok(())
    }

    async fn confirm(
        &self,
        state: &State,
        step: &ControlStep,
        look: &Target,
    ) -> Result<[u8; 32], Refused> {
        let action_digest = look
            .action
            .digest()
            .map_err(|error| Refused::Blocked(format!("denied: {error}")))?;
        let (name, value) = describe(&step.step.event);
        let request = ConsentRequest {
            action_digest,
            app: look.front.app.clone(),
            origin: None,
            document_id: look.title.clone(),
            fields: vec![FieldValue { name, value }],
            evidence: vec![step.step.intent.clone()],
            asked_at: (self.clock)(),
        };
        let person = state.running.as_ref().map(|r| r.person.clone());
        let answer = self
            .ask(person, Question::Action(Box::new(request.clone())))
            .await
            .map_err(|error| Refused::Blocked(format!("approval required: {error}")))?;
        consent::accept(
            &request,
            &ConsentAnswer {
                approved: answer.approved,
                submission_digest: request.submission_digest(),
                input: answer.input,
                at: (self.clock)(),
            },
        )
        .map_err(|refusal| {
            Refused::Blocked(format!("approval required: the answer was {refusal:?}"))
        })
    }

    /// The frame a change is measured against. Only a step that is judged by
    /// the screen alone cannot do without it.
    async fn before(
        &self,
        step: &ControlStep,
        look: &Target,
    ) -> Result<Option<Burst<'_>>, Refused> {
        let region = region_of(
            &step.step.post,
            look.element_frame,
            &layout::points(&step.step.event),
            look.display.logical,
        );
        let burst = match region {
            Some(region) => {
                let target = look.element_frame.into_iter().collect();
                Burst::start(&self.desktop.capturer, region, target).await
            }
            None => None,
        };
        if burst.is_none() && matches!(step.step.post, PostCondition::ScreenChanged { .. }) {
            return Err(Refused::Blocked("verification baseline unavailable".into()));
        }
        Ok(burst)
    }

    fn permit(
        &self,
        state: &mut State,
        look: Target,
    ) -> Result<(ActuationPermit, Target), Refused> {
        let now = (self.clock)();
        if look.action.grade() == ActionGrade::A5 {
            return Err(Refused::Blocked(
                "denied: this surface never takes automated input".into(),
            ));
        }
        let Some(running) = state.running.as_mut() else {
            return Err(Refused::NeedsLease);
        };
        match running
            .actor
            .permit(look.action.clone(), &look.grounding, now)
        {
            Ok((permit, _)) => Ok((permit, look)),
            Err(PermitRefusal::Predicate(Predicate::GradeAllowed | Predicate::SinkAuthorized))
                if look.grounding.a4_confirmed.is_none() =>
            {
                Err(Refused::NeedsYes(Box::new(look)))
            }
            Err(PermitRefusal::Predicate(Predicate::FlowAuthorized))
                if look.grounding.a4_confirmed.is_none()
                    && look
                        .action
                        .flow
                        .as_ref()
                        .is_some_and(|flow| running.actor.lease().flows.contains(flow)) =>
            {
                Err(Refused::NeedsYes(Box::new(look)))
            }
            Err(
                PermitRefusal::Idle
                | PermitRefusal::Predicate(
                    Predicate::LeaseValid
                    | Predicate::OriginAllowed
                    | Predicate::MechanismAllowed
                    | Predicate::EffectAuthorized
                    | Predicate::FlowAuthorized
                    | Predicate::Epochs,
                ),
            ) => Err(Refused::NeedsLease),
            Err(PermitRefusal::RateLimited) => Err(Refused::TooFast),
            Err(refusal) => {
                if refusal == PermitRefusal::Revoked {
                    state.running = None;
                }
                Err(Refused::Blocked(refusal_text(refusal)))
            }
        }
    }

    async fn authorize(&self, state: &mut State, step: &ControlStep) -> Result<Ready<'_>, Refused> {
        let mut confirmed = None;
        let mut leased = false;
        let mut questions = 0;
        let mut waits = 0;
        while questions <= MAX_QUESTIONS {
            let look = self.look(state, step, confirmed).await?;
            let burst = self.before(step, &look).await?;
            let again = look.clone();
            questions += 1;
            match self.permit(state, look) {
                Ok((permit, look)) => {
                    return Ok(Ready {
                        permit,
                        look,
                        burst,
                    })
                }
                Err(Refused::TooFast) if waits < MAX_WAITS => {
                    questions -= 1;
                    waits += 1;
                    tokio::time::sleep(RATE_WAIT).await;
                }
                Err(Refused::NeedsLease) if !leased => {
                    self.grant(state, step, &again).await?;
                    leased = true;
                }
                Err(Refused::NeedsYes(look)) => {
                    confirmed = Some(self.confirm(state, step, &look).await?);
                }
                Err(Refused::NeedsLease) => {
                    return Err(Refused::Blocked(
                        "denied: the approved lease does not cover this action".into(),
                    ))
                }
                Err(blocked) => return Err(blocked),
            }
        }
        Err(Refused::Blocked(
            "denied: the target kept changing while it was approved".into(),
        ))
    }

    async fn act(
        &self,
        state: &mut State,
        permit: ActuationPermit,
        look: &Target,
        step: &ControlStep,
        epoch: u64,
    ) -> Result<(), Refused> {
        let (signal, bound) = self
            .arrangement
            .bind(&step.step.event, step.layout)
            .map_err(Refused::Blocked)?;
        let port = self.desktop.port.clone();
        let front = blocking(move || port.front()).await?;
        let title = look.title.clone();
        let surface_generation = Self::track(&mut state.surface, &front, &title);
        let live = LiveState {
            now: (self.clock)(),
            surface_generation,
            policy_epoch: step.policy_epoch,
        };
        let port = self.desktop.port.clone();
        let guard = self.desktop.guard.clone();
        let clock = self.clock.clone();
        let switch = self.switch.clone();
        let display = look.display;
        let lease = state.leases;
        let done = tokio::task::spawn_blocking(move || {
            let now_ms = || clock().ms;
            if let Some(at) = permit
                .action()
                .event
                .as_ref()
                .and_then(|event| layout::points(event).first().copied())
            {
                port.cue(PointerCue::Show(at));
            }
            let mut actuator = PortActuator {
                port: port.as_ref(),
                display,
                holds: Holds::new(guard.ledger(), lease, &now_ms),
                switch: &switch,
                epoch,
            };
            let mut actuator = LayoutBound::new(&mut actuator, signal, bound);
            dispatch(permit, &live, &mut actuator)
        })
        .await
        .map_err(|error| HarnessError::internal(format!("input task failed: {error}")))?;
        done.map(|_| ()).map_err(|refusal| {
            Refused::Blocked(match refusal {
                DispatchRefusal::Actuator(LayoutError::Actuator(error)) => {
                    format!("injection failed: {error}")
                }
                DispatchRefusal::Actuator(LayoutError::Refused(refusal)) => {
                    arrangement::text(refusal)
                }
                DispatchRefusal::Expired => "denied: the permit expired".into(),
                DispatchRefusal::SurfaceChanged => "denied: the window changed".into(),
                DispatchRefusal::PolicyChanged => "denied: the policy changed".into(),
                DispatchRefusal::Aborted => "stopped before the action".into(),
                DispatchRefusal::DigestMismatch => "denied: the action was altered".into(),
                DispatchRefusal::NothingToDo => "denied: there is nothing to do".into(),
            })
        })
    }

    /// Judges and performs one step and reports what came of it.
    pub async fn step(&self, step: ControlStep) -> StepOutcome {
        let started = Instant::now();
        let mut state = self.state.lock().await;
        let epoch = self.switch.engagements();
        if self.dismissed.swap(false, Ordering::SeqCst) {
            state.running = None;
        }
        let mut app = step.expected_app.clone();
        let result = self.run(&mut state, &step, epoch, &mut app).await;
        let lease = state.running.as_ref().map(|running| self.view(running));
        if lease.is_none_or(|lease| !lease.active) {
            state.running = None;
            self.desktop.guard.rest();
            self.desktop.port.cue(PointerCue::Hide);
        }
        let report = |executed, post_satisfied, blocked| ComputerStepReport {
            index: step.step.index,
            executed,
            post_satisfied,
            blocked,
            app_bundle_id: app.clone(),
            duration_ms: started.elapsed().as_millis() as u64,
        };
        match result {
            Ok(seen) => StepOutcome {
                report: report(true, seen.post_satisfied, None),
                verdict: Some(seen.verdict),
                lease,
            },
            Err(reason) => StepOutcome {
                report: report(false, false, Some(reason)),
                verdict: None,
                lease,
            },
        }
    }

    async fn run(
        &self,
        state: &mut State,
        step: &ControlStep,
        epoch: u64,
        app: &mut String,
    ) -> Result<super::watch::Seen, String> {
        let text = |refused: Refused| match refused {
            Refused::Blocked(reason) => reason,
            Refused::NeedsLease | Refused::NeedsYes(_) => "approval required".to_string(),
            Refused::TooFast => refusal_text(PermitRefusal::RateLimited),
        };
        if self.switch.engaged() {
            return Err("kill switch engaged".into());
        }
        if state.surface.front.is_some() && state.surface.generation != step.surface_generation {
            return Err("denied: the window changed since it was judged".into());
        }
        let Ready {
            permit,
            look,
            burst,
        } = self.authorize(state, step).await.map_err(text)?;
        app.clone_from(&look.front.app);
        self.act(state, permit, &look, step, epoch)
            .await
            .map_err(text)?;
        let clock = self.clock.clone();
        let switch = self.switch.clone();
        Ok(watch(
            self.desktop.inspector.as_ref(),
            &step.step.post,
            burst,
            &move || clock().ms,
            &move || switch.aborted(epoch),
        )
        .await)
    }
}
