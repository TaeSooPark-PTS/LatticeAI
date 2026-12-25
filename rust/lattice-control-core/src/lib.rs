//! Decisions and messages of the desktop control loop, kept free of the
//! network, the database and every operating system call.
//!
//! An [`ActionLease`] is the envelope a person approves once. A [`LeaseActor`]
//! turns one grounded action inside that envelope into one [`ActuationPermit`],
//! and [`dispatch`] consumes the permit by value after it has compared the live
//! epochs again. Screen content never widens a lease. It only selects among the
//! targets, effects and data flows the lease already names.
#![forbid(unsafe_code)]

pub mod action;
pub mod activity;
pub mod actor;
pub mod chord;
pub mod clock;
pub mod compact;
pub mod consent;
pub mod coords;
pub mod delta;
pub mod digest;
pub mod frame;
pub mod grab;
pub mod guardrail;
pub mod held;
pub mod kill_switch;
pub mod layout;
pub mod lease;
pub mod outline;
pub mod panel;
pub mod permissions;
pub mod permit;
pub mod physical;
pub mod port;
pub mod predicates;
pub mod protocol;
pub mod screen;
pub mod semantic;
pub mod sink;
mod sync;
pub mod target;
pub mod verify;
pub mod word;

pub use action::{
    ActionGrade, ActionSet, DataSource, Effect, EffectEvidence, EffectSet, FlowEdgeV2, Mechanism,
    PreparedAction, SinkKind,
};
pub use actor::{LeaseActor, LeaseSnapshot, StopHandle};
pub use clock::BootMs;
pub use guardrail::{
    ActionEffect, AppGuardrailPack, ElementKey, GuardrailPacks, PackVerifier, SignedPack,
};
pub use kill_switch::{AtomicKillSwitch, DEFAULT_KILL_CHORD};
pub use layout::{
    BoundEvent, DisplayLayout, DisplaySnapshot, LayoutBound, LayoutEpoch, LayoutSignal,
    LayoutTracker,
};
pub use lease::{ActionLease, LeaseBudget};
pub use outline::{ScreenOutline, SeenElement};
pub use permissions::{TccReport, TccState};
pub use permit::{dispatch, ActuationPermit, Actuator, DispatchRefusal, LiveState};
pub use port::DesktopPort;
pub use predicates::{Grounding, Predicate, StabilityEvidence};
pub use protocol::ControlPort;
pub use screen::{
    CallOrigin, DataSlot, MaskedFrame, ScreenSlots, SecretKind, SlotOrigin, TextRegion, TextSource,
};
pub use sink::{HostClass, TextSinkProof};
pub use target::{Origin, ProcessIdentity, SurfacePin, TargetPin};
