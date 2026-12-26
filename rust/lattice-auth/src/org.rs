//! The signed policy of an organization: who may do what, and what nobody on this machine may.
//!
//! An unsigned file cannot carry such a policy, because a person with a lower role who can
//! write it could lift it. Only the holder of the organization's key can change or end it, and
//! an enrolled machine whose policy is missing or damaged allows as little as it can.

mod desk;
mod policy;
mod rules;
mod tools;

pub use desk::{Forwarding, OrgDesk, OrgError, OrgKey, SignedPolicy, Standing};
pub use policy::{AuditForward, OrgPolicy, TenantShare, POLICY_FORMAT};
pub use rules::{Caller, DenyRule, Hours};
pub use tools::{refuse_tool, watches_tools, ToolCaller, UNREADABLE};
