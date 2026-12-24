//! One-use permission to perform one action.

use lattice_harness_api::computer::InputEvent;

use crate::action::PreparedAction;
use crate::actor::StopHandle;
use crate::clock::BootMs;

/// Longest time between granting a permit and using it.
pub const PERMIT_TTL_MS: u64 = 250;

/// One unit of the action budget. Dropping it unused gives the unit back.
#[derive(Debug)]
pub(crate) struct BudgetReservation {
    stop: StopHandle,
    generation: u32,
    used: bool,
}

impl BudgetReservation {
    pub(crate) fn new(stop: StopHandle, generation: u32) -> Self {
        Self {
            stop,
            generation,
            used: false,
        }
    }
}

impl Drop for BudgetReservation {
    fn drop(&mut self) {
        self.stop.word().settle(self.generation, self.used);
    }
}

/// Permission for exactly one action on exactly one state of the world.
///
/// It cannot be cloned, copied, serialized or built outside this crate, and
/// [`dispatch`] takes it by value, so a replay does not compile.
///
/// ```compile_fail
/// use lattice_control_core::ActuationPermit;
/// fn twice(permit: ActuationPermit) -> (ActuationPermit, ActuationPermit) {
///     (permit.clone(), permit)
/// }
/// ```
///
/// ```compile_fail
/// use lattice_control_core::{dispatch, Actuator, ActuationPermit, LiveState};
/// fn replay(permit: ActuationPermit, live: &LiveState, hand: &mut dyn Actuator) {
///     let _ = dispatch(permit, live, hand);
///     let _ = dispatch(permit, live, hand);
/// }
/// ```
#[derive(Debug)]
pub struct ActuationPermit {
    pub(crate) action: PreparedAction,
    pub(crate) action_digest: [u8; 32],
    pub(crate) surface_generation: u64,
    pub(crate) policy_epoch: u64,
    pub(crate) abort_epoch: u64,
    pub(crate) deadline: BootMs,
    pub(crate) reservation: BudgetReservation,
}

impl ActuationPermit {
    pub fn action(&self) -> &PreparedAction {
        &self.action
    }

    pub fn action_digest(&self) -> &[u8; 32] {
        &self.action_digest
    }

    pub fn deadline(&self) -> BootMs {
        self.deadline
    }
}

/// The state read again right before the action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveState {
    pub now: BootMs,
    pub surface_generation: u64,
    pub policy_epoch: u64,
}

/// Performs an event on the platform.
pub trait Actuator {
    type Error;

    /// Performs `event`. `still_allowed` turns false as soon as the lease is
    /// stopped, and has to be asked before every single native event.
    fn actuate(
        &mut self,
        event: &InputEvent,
        still_allowed: &dyn Fn() -> bool,
    ) -> Result<(), Self::Error>;
}

/// Why a permit was not honored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchRefusal<E> {
    Expired,
    SurfaceChanged,
    PolicyChanged,
    Aborted,
    DigestMismatch,
    NothingToDo,
    Actuator(E),
}

/// Consumes `permit` and performs its action if nothing changed since.
pub fn dispatch<A: Actuator + ?Sized>(
    mut permit: ActuationPermit,
    live: &LiveState,
    actuator: &mut A,
) -> Result<[u8; 32], DispatchRefusal<A::Error>> {
    if !live.now.is_before(permit.deadline) {
        return Err(DispatchRefusal::Expired);
    }
    if live.surface_generation != permit.surface_generation {
        return Err(DispatchRefusal::SurfaceChanged);
    }
    if live.policy_epoch != permit.policy_epoch {
        return Err(DispatchRefusal::PolicyChanged);
    }
    if permit.action.digest().ok() != Some(permit.action_digest) {
        return Err(DispatchRefusal::DigestMismatch);
    }
    let Some(event) = &permit.action.event else {
        return Err(DispatchRefusal::NothingToDo);
    };
    let stop = permit.reservation.stop.clone();
    let (generation, epoch) = (permit.reservation.generation, permit.abort_epoch);
    let still_allowed =
        move || stop.abort_epoch() == epoch && stop.word().load().generation == generation;
    if !still_allowed() {
        return Err(DispatchRefusal::Aborted);
    }
    permit.reservation.used = true;
    actuator
        .actuate(event, &still_allowed)
        .map_err(DispatchRefusal::Actuator)?;
    Ok(permit.action_digest)
}
