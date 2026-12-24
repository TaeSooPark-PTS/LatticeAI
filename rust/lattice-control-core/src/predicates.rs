//! The sixteen conditions that must all hold before anything is touched.

use lattice_harness_api::computer::{InputEvent, LogicalPoint};
use serde::{Deserialize, Serialize};

use crate::action::{ActionGrade, DataSource, Mechanism, PreparedAction};
use crate::clock::BootMs;
use crate::lease::ActionLease;
use crate::sink::{typeable, TextSinkProof};
use crate::target::{SurfacePin, WindowAtPoint};

/// One hard condition. A single failure refuses the action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Predicate {
    LeaseValid,
    ProcessIdentity,
    WindowIdentity,
    TopmostWindowAtPoint,
    OriginAllowed,
    MechanismAllowed,
    EffectAuthorized,
    FlowAuthorized,
    SinkAuthorized,
    GradeAllowed,
    Budget,
    Epochs,
    UniqueGrounding,
    Stability,
    PhysicalInputAbsent,
    GuardHealthy,
}

/// Stability of the target itself, judged part by part.
///
/// A blinking caret or a playing video behind a button changes pixels without
/// changing any of these, so it never blocks a legitimate press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StabilityEvidence {
    pub identity_stable: bool,
    pub geometry_stable: bool,
    pub hit_target_stable: bool,
    pub occlusion_clear: bool,
}

impl StabilityEvidence {
    pub const STABLE: Self = Self {
        identity_stable: true,
        geometry_stable: true,
        hit_target_stable: true,
        occlusion_clear: true,
    };

    pub fn holds(&self) -> bool {
        self.identity_stable
            && self.geometry_stable
            && self.hit_target_stable
            && self.occlusion_clear
    }
}

/// What the control process observed just before it asks for a permit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grounding {
    pub candidates: u32,
    pub observed: SurfacePin,
    pub topmost: Vec<WindowAtPoint>,
    pub stability: StabilityEvidence,
    pub text_proof: Option<TextSinkProof>,
    pub drag_cancel_proven: bool,
    pub surface_generation: u64,
    pub policy_epoch: u64,
    pub physical_input: bool,
    pub guard_healthy: bool,
    pub a4_confirmed: Option<[u8; 32]>,
}

fn points(event: &InputEvent) -> Vec<LogicalPoint> {
    match event {
        InputEvent::Click { at, .. }
        | InputEvent::Scroll { at, .. }
        | InputEvent::Move { to: at } => {
            vec![*at]
        }
        InputEvent::Drag { from, to } => vec![*from, *to],
        InputEvent::Type { .. } | InputEvent::Key { .. } | InputEvent::AxAction { .. } => {
            Vec::new()
        }
    }
}

fn topmost_matches(action: &PreparedAction, seen: &[WindowAtPoint]) -> bool {
    let Some(event) = &action.event else {
        return true;
    };
    points(event).iter().all(|point| {
        point.x.is_finite()
            && point.y.is_finite()
            && seen.iter().any(|hit| {
                hit.at == *point
                    && action.surface.process() == Some(&hit.process)
                    && match &action.surface {
                        SurfacePin::Native { window, .. } => *window == hit.window,
                        SurfacePin::Browser { .. } => true,
                        SurfacePin::Ide { .. } => false,
                    }
            })
    })
}

fn sink_allowed(action: &PreparedAction, grounding: &Grounding, confirmed: bool) -> bool {
    match &action.event {
        Some(InputEvent::Type { text }) => {
            let proven = match (&action.surface, &grounding.text_proof) {
                (SurfacePin::Native { element, .. }, Some(proof)) => proof.proves(element),
                (SurfacePin::Browser { .. }, Some(proof)) => proof.proves(&proof.element),
                _ => false,
            };
            typeable(text).is_ok()
                && action.flow.is_some()
                && (proven || confirmed)
                && grounding
                    .text_proof
                    .as_ref()
                    .is_none_or(|proof| !proof.secure)
        }
        _ => true,
    }
}

/// Checks every condition except the budget, which the lease word decides.
///
/// The first failing condition is returned, in the order of [`Predicate`].
pub fn check(
    lease: &ActionLease,
    action: &PreparedAction,
    grounding: &Grounding,
    now: BootMs,
) -> Result<ActionGrade, Predicate> {
    let need = |holds: bool, predicate| if holds { Ok(()) } else { Err(predicate) };
    let grade = action.grade();
    let digest = action.digest().map_err(|_| Predicate::GradeAllowed)?;
    let confirmed = grounding.a4_confirmed == Some(digest);
    need(now.is_before(lease.not_after), Predicate::LeaseValid)?;
    need(
        action.surface.process() == grounding.observed.process(),
        Predicate::ProcessIdentity,
    )?;
    need(
        action.surface == grounding.observed,
        Predicate::WindowIdentity,
    )?;
    need(
        topmost_matches(action, &grounding.topmost),
        Predicate::TopmostWindowAtPoint,
    )?;
    need(
        lease.targets.iter().any(|pin| pin.covers(&action.surface)),
        Predicate::OriginAllowed,
    )?;
    need(
        action.is_consistent()
            && lease.mechanisms.contains(action.mechanism)
            && (action.mechanism != Mechanism::Drag || grounding.drag_cancel_proven),
        Predicate::MechanismAllowed,
    )?;
    need(
        action.effects.is_subset(lease.effects),
        Predicate::EffectAuthorized,
    )?;
    need(
        action
            .flow
            .as_ref()
            .is_none_or(|edge| lease.flows.contains(edge))
            && !matches!(
                (&action.flow, &action.event),
                (Some(edge), Some(InputEvent::Type { .. }))
                    if matches!(edge.from, DataSource::ScreenRegion { .. }) && !confirmed
            ),
        Predicate::FlowAuthorized,
    )?;
    need(
        sink_allowed(action, grounding, confirmed),
        Predicate::SinkAuthorized,
    )?;
    need(
        grade < ActionGrade::A4 || (grade == ActionGrade::A4 && confirmed),
        Predicate::GradeAllowed,
    )?;
    need(
        grounding.policy_epoch == lease.policy_epoch,
        Predicate::Epochs,
    )?;
    need(grounding.candidates == 1, Predicate::UniqueGrounding)?;
    need(grounding.stability.holds(), Predicate::Stability)?;
    need(!grounding.physical_input, Predicate::PhysicalInputAbsent)?;
    need(grounding.guard_healthy, Predicate::GuardHealthy)?;
    Ok(grade)
}
