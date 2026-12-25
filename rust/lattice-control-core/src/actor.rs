//! The single owner of a lease.

use std::collections::VecDeque;

use crate::action::{ActionGrade, PreparedAction};
use crate::clock::BootMs;
use crate::lease::{ActionLease, LeaseFault};
use crate::permit::{ActuationPermit, BudgetReservation, PERMIT_TTL_MS};
use crate::predicates::{check, Grounding, Predicate};
use crate::sync::atomic::{AtomicU64, Ordering};
use crate::sync::Arc;
use crate::word::{LeaseWord, ReserveError};

const MAX_INFLIGHT: u16 = 1;

#[derive(Debug)]
struct Stop {
    word: LeaseWord,
    abort_epoch: AtomicU64,
}

/// Stops a lease from any thread without waiting for its actor.
#[derive(Debug, Clone)]
pub struct StopHandle(Arc<Stop>);

impl StopHandle {
    fn new(generation: u32, remaining: u32) -> Self {
        Self(Arc::new(Stop {
            word: LeaseWord::new(generation, remaining),
            abort_epoch: AtomicU64::new(0),
        }))
    }

    pub(crate) fn word(&self) -> &LeaseWord {
        &self.0.word
    }

    pub fn abort_epoch(&self) -> u64 {
        self.0.abort_epoch.load(Ordering::Acquire)
    }

    /// Ends the lease now. Open permits stop being honored.
    pub fn stop(&self) -> u64 {
        self.0.word.revoke();
        self.0.abort_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }
}

/// What a status display may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseSnapshot {
    pub active: bool,
    pub actions_left: u32,
    pub chars_left: u32,
    pub not_after: BootMs,
    pub abort_epoch: u64,
}

/// Why no permit was issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermitRefusal {
    Predicate(Predicate),
    Revoked,
    Idle,
    RateLimited,
    ActionsExhausted,
    CharsExhausted,
    Busy,
}

/// Owns one lease and hands out its permits, one at a time.
#[derive(Debug)]
pub struct LeaseActor {
    lease: ActionLease,
    generation: u32,
    stop: StopHandle,
    issued: VecDeque<u64>,
    last_action: BootMs,
    chars_left: u32,
}

impl LeaseActor {
    /// Takes ownership of an approved lease.
    pub fn activate(lease: ActionLease, now: BootMs) -> Result<Self, LeaseFault> {
        lease.validate(now)?;
        let stop = StopHandle::new(
            (lease.revocation_generation & 0x00ff_ffff) as u32,
            lease.budget.actions,
        );
        Ok(Self {
            generation: stop.word().load().generation,
            stop,
            issued: VecDeque::new(),
            last_action: now,
            chars_left: lease.budget.typed_chars,
            lease,
        })
    }

    pub fn lease(&self) -> &ActionLease {
        &self.lease
    }

    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    pub fn snapshot(&self, now: BootMs) -> LeaseSnapshot {
        let state = self.stop.word().load();
        LeaseSnapshot {
            active: state.generation == self.generation
                && now.is_before(self.lease.not_after)
                && !self.is_idle(now),
            actions_left: state.remaining,
            chars_left: self.chars_left,
            not_after: self.lease.not_after,
            abort_epoch: self.stop.abort_epoch(),
        }
    }

    fn is_idle(&self, now: BootMs) -> bool {
        now.since(self.last_action)
            .is_none_or(|quiet| quiet >= self.lease.budget.idle_ms)
    }

    /// Judges `action` and reserves one unit of the budget for it.
    pub fn permit(
        &mut self,
        action: PreparedAction,
        grounding: &Grounding,
        now: BootMs,
    ) -> Result<(ActuationPermit, ActionGrade), PermitRefusal> {
        let abort_epoch = self.stop.abort_epoch();
        if self.stop.word().load().generation != self.generation {
            return Err(PermitRefusal::Revoked);
        }
        if self.is_idle(now) {
            self.stop.stop();
            return Err(PermitRefusal::Idle);
        }
        let grade =
            check(&self.lease, &action, grounding, now).map_err(PermitRefusal::Predicate)?;
        let action_digest = action
            .digest()
            .map_err(|_| PermitRefusal::Predicate(Predicate::GradeAllowed))?;
        while self
            .issued
            .front()
            .is_some_and(|at| now.ms.saturating_sub(*at) >= 1_000)
        {
            self.issued.pop_front();
        }
        if self.issued.len() >= self.lease.budget.per_second as usize {
            return Err(PermitRefusal::RateLimited);
        }
        let chars = action.typed_chars();
        let chars_left = self
            .chars_left
            .checked_sub(chars)
            .ok_or(PermitRefusal::CharsExhausted)?;
        self.stop
            .word()
            .reserve(self.generation, MAX_INFLIGHT)
            .map_err(|error| match error {
                ReserveError::Revoked => PermitRefusal::Revoked,
                ReserveError::Exhausted => PermitRefusal::ActionsExhausted,
                ReserveError::TooManyInflight => PermitRefusal::Busy,
            })?;
        let reservation = BudgetReservation::new(self.stop.clone(), self.generation);
        self.chars_left = chars_left;
        self.issued.push_back(now.ms);
        self.last_action = now;
        let permit = ActuationPermit {
            action,
            action_digest,
            surface_generation: grounding.surface_generation,
            policy_epoch: grounding.policy_epoch,
            abort_epoch,
            deadline: now.plus(PERMIT_TTL_MS).min_same_boot(self.lease.not_after),
            reservation,
        };
        Ok((permit, grade))
    }
}

#[cfg(kani)]
#[path = "actor/proofs.rs"]
mod proofs;
