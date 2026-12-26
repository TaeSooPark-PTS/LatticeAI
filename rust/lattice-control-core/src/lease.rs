//! The envelope a person approves once.

use serde::{Deserialize, Serialize};

use crate::action::{ActionSet, EffectSet, FlowEdgeV2};
use crate::clock::BootMs;
use crate::target::TargetPin;

/// Most surfaces one lease can name.
pub const MAX_TARGETS: usize = 4;

/// Limits of one lease. Nothing extends them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseBudget {
    pub ttl_ms: u64,
    pub idle_ms: u64,
    pub actions: u32,
    pub per_second: u32,
    pub typed_chars: u32,
}

impl Default for LeaseBudget {
    fn default() -> Self {
        Self {
            ttl_ms: 600_000,
            idle_ms: 60_000,
            actions: 200,
            per_second: 4,
            typed_chars: 2_000,
        }
    }
}

impl LeaseBudget {
    /// Whether no limit is above the default ceiling.
    pub fn within_ceiling(&self) -> bool {
        let ceiling = Self::default();
        self.actions > 0
            && self.per_second > 0
            && self.ttl_ms <= ceiling.ttl_ms
            && self.idle_ms <= ceiling.idle_ms
            && self.actions <= ceiling.actions
            && self.per_second <= ceiling.per_second
            && self.typed_chars <= ceiling.typed_chars
    }
}

/// What a person allowed, for whom, where and until when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionLease {
    pub id: String,
    pub principal: String,
    pub workspace: String,
    pub session: String,
    pub targets: Vec<TargetPin>,
    pub flows: Vec<FlowEdgeV2>,
    pub mechanisms: ActionSet,
    pub effects: EffectSet,
    pub budget: LeaseBudget,
    pub not_after: BootMs,
    pub policy_epoch: u64,
    pub revocation_generation: u64,
    pub intent_sha256: [u8; 32],
}

/// Why a lease cannot be activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseFault {
    MissingIdentity,
    TargetCount,
    BudgetAboveCeiling,
    Expired,
    DeadlineBeyondTtl,
}

impl ActionLease {
    /// Checks the lease on its own, before any action uses it.
    pub fn validate(&self, now: BootMs) -> Result<(), LeaseFault> {
        if [&self.id, &self.principal, &self.workspace, &self.session]
            .iter()
            .any(|part| part.trim().is_empty())
        {
            return Err(LeaseFault::MissingIdentity);
        }
        if self.targets.is_empty() || self.targets.len() > MAX_TARGETS {
            return Err(LeaseFault::TargetCount);
        }
        if !self.budget.within_ceiling() {
            return Err(LeaseFault::BudgetAboveCeiling);
        }
        if !now.is_before(self.not_after) {
            return Err(LeaseFault::Expired);
        }
        if self
            .not_after
            .since(now)
            .is_none_or(|left| left > self.budget.ttl_ms)
        {
            return Err(LeaseFault::DeadlineBeyondTtl);
        }
        Ok(())
    }
}

#[cfg(kani)]
#[path = "lease/proofs.rs"]
mod proofs;
