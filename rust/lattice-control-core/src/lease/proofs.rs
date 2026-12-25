//! What holds for every budget, every pair of instants and every number of targets.

use super::*;
use crate::target::ProcessIdentity;

const MOST: usize = MAX_TARGETS + 2;

fn any_budget() -> LeaseBudget {
    LeaseBudget {
        ttl_ms: kani::any(),
        idle_ms: kani::any(),
        actions: kani::any(),
        per_second: kani::any(),
        typed_chars: kani::any(),
    }
}

fn pin() -> TargetPin {
    TargetPin {
        app: String::new(),
        process: ProcessIdentity {
            pid: 0,
            started: 0,
            signature: String::new(),
        },
        window: None,
        origins: Vec::new(),
        documents: Vec::new(),
    }
}

/// `present` answers which of the four names a lease needs are there.
fn any_lease(present: [bool; 4], targets: usize) -> ActionLease {
    let name = |index: usize| String::from(if present[index] { "a" } else { " " });
    ActionLease {
        id: name(0),
        principal: name(1),
        workspace: name(2),
        session: name(3),
        targets: (0..targets).map(|_| pin()).collect(),
        flows: Vec::new(),
        mechanisms: ActionSet::default(),
        effects: EffectSet::EMPTY,
        budget: any_budget(),
        not_after: BootMs::new(kani::any(), kani::any()),
        policy_epoch: kani::any(),
        revocation_generation: kani::any(),
        intent_sha256: [0; 32],
    }
}

#[kani::proof]
#[kani::unwind(17)]
fn no_lease_outside_the_ceiling_is_ever_valid() {
    let present: [bool; 4] = kani::any();
    let targets: usize = kani::any_where(|count| *count <= MOST);
    let lease = any_lease(present, targets);
    let now = BootMs::new(kani::any(), kani::any());
    let answer = lease.validate(now);
    if answer.is_ok() {
        assert!(present == [true; 4]);
        assert!((1..=MAX_TARGETS).contains(&targets));
        assert!((1..=200).contains(&lease.budget.actions));
        assert!((1..=4).contains(&lease.budget.per_second));
        assert!(lease.budget.typed_chars <= 2_000);
        assert!(lease.budget.idle_ms <= 60_000);
        assert!(now.boot_id == lease.not_after.boot_id);
        assert!(now.ms < lease.not_after.ms);
        assert!(lease.not_after.ms - now.ms <= lease.budget.ttl_ms);
        assert!(lease.not_after.ms - now.ms <= 600_000);
    }
    kani::cover!(answer.is_ok());
    kani::cover!(answer == Err(LeaseFault::DeadlineBeyondTtl));
    std::mem::forget(lease);
}
