//! Short-lived capability tokens that can be handed on, but only narrower.
//!
//! An [`Authority`] lives as long as the process that owns it and signs with a key that never
//! leaves its memory, so no token outlives a restart. A token names who may use it, for whom and
//! in which workspace, and binds the tools, files, hosts, time and budget it covers. Handing a
//! token on adds a block to its chain; a block that would allow anything its parent does not is
//! refused when it is made and again whenever the token is used.
//!
//! A scope has no way to name a secret. Stored credentials are put into a request by the process
//! that sends it and are never given to the holder of a token.

mod authority;
mod files;
mod hosts;
mod ledger;
mod scope;
mod token;

pub use authority::{
    Allowed, Authority, Caller, Cost, Delegation, Grant, Request, Touch, Verified, MAX_TTL,
};
pub use files::PathRoot;
pub use hosts::HostRule;
pub use scope::{Budget, Scope, MAX_DELEGATIONS, MAX_ENTRIES, MAX_NAME};
pub use token::CapabilityToken;

use std::fmt;
use std::sync::{Arc, OnceLock};

use lattice_base::runtime::epoch;

/// The authority of this process. A new policy epoch ends all of its tokens at once.
pub fn process() -> Result<Arc<Authority>, Refusal> {
    static PROCESS: OnceLock<Arc<Authority>> = OnceLock::new();
    if let Some(authority) = PROCESS.get() {
        return Ok(Arc::clone(authority));
    }
    let made = Arc::new(Authority::new(epoch::policy())?);
    let kept = PROCESS.get_or_init(|| Arc::clone(&made));
    if Arc::ptr_eq(kept, &made) {
        let listener = Arc::downgrade(kept);
        epoch::on_policy_change(move |epoch| {
            if let Some(authority) = listener.upgrade() {
                authority.advance_epoch(epoch);
            }
        });
        // WHY: an epoch may have begun between reading it above and listening.
        kept.advance_epoch(epoch::policy());
    }
    Ok(Arc::clone(kept))
}

/// What a delegation tried to widen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dimension {
    Tool,
    Read,
    Write,
    Network,
    Time,
    Budget,
    Delegation,
}

/// Why a token was not made or a use of it was not allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// The approval behind a new token did not come from the user directly.
    Untrusted,
    /// The text is not a token this version writes.
    Malformed,
    /// Another authority signed it, or someone changed it.
    BadSignature,
    Expired,
    /// The policy changed after the token was issued.
    OldEpoch,
    Revoked,
    WrongHolder,
    WrongPrincipal,
    WrongWorkspace,
    Tool,
    Read,
    Write,
    Network,
    Budget,
    /// The path is relative, climbs with `..`, or does not lead to one real place.
    Path,
    /// A name, path, host or lifetime that no scope may hold.
    Scope,
    Widens(Dimension),
    /// The operating system gave no random bytes.
    Random,
}

impl Refusal {
    /// Stable name for records and responses.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Untrusted => "untrusted_approval",
            Self::Malformed => "malformed_token",
            Self::BadSignature => "bad_signature",
            Self::Expired => "expired",
            Self::OldEpoch => "old_policy_epoch",
            Self::Revoked => "revoked",
            Self::WrongHolder => "wrong_holder",
            Self::WrongPrincipal => "wrong_principal",
            Self::WrongWorkspace => "wrong_workspace",
            Self::Tool => "tool_not_covered",
            Self::Read => "read_not_covered",
            Self::Write => "write_not_covered",
            Self::Network => "host_not_covered",
            Self::Budget => "budget_spent",
            Self::Path => "unresolved_path",
            Self::Scope => "invalid_scope",
            Self::Widens(Dimension::Tool) => "widens_tools",
            Self::Widens(Dimension::Read) => "widens_reads",
            Self::Widens(Dimension::Write) => "widens_writes",
            Self::Widens(Dimension::Network) => "widens_hosts",
            Self::Widens(Dimension::Time) => "widens_time",
            Self::Widens(Dimension::Budget) => "widens_budget",
            Self::Widens(Dimension::Delegation) => "widens_delegation",
            Self::Random => "no_random_bytes",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests;
