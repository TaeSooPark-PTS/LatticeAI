//! Decisions of the desktop control loop, kept free of the network, the
//! database and every operating system call.
//!
//! An [`ActionLease`] is the envelope a person approves once. A [`LeaseActor`]
//! turns one grounded action inside that envelope into one [`ActuationPermit`],
//! and [`dispatch`] consumes the permit by value after it has compared the live
//! epochs again. Screen content never widens a lease. It only selects among the
//! targets, effects and data flows the lease already names.
#![forbid(unsafe_code)]

pub mod action;
pub mod actor;
pub mod clock;
pub mod consent;
pub mod delta;
pub mod digest;
pub mod held;
pub mod lease;
pub mod permit;
pub mod physical;
pub mod predicates;
pub mod sink;
pub mod target;
pub mod verify;
pub mod word;

pub use action::{
    ActionGrade, ActionSet, DataSource, Effect, EffectEvidence, EffectSet, FlowEdgeV2, Mechanism,
    PreparedAction, SinkKind,
};
pub use actor::{LeaseActor, LeaseSnapshot, StopHandle};
pub use clock::BootMs;
pub use lease::{ActionLease, LeaseBudget};
pub use permit::{dispatch, ActuationPermit, Actuator, DispatchRefusal, LiveState};
pub use predicates::{Grounding, Predicate, StabilityEvidence};
pub use sink::{HostClass, TextSinkProof};
pub use target::{Origin, ProcessIdentity, SurfacePin, TargetPin};
