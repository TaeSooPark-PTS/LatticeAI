//! The record of what left this machine and what was refused.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

use lattice_base::runtime::lock;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// What a record is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressAction {
    /// The bytes are about to be sent. Nothing is sent before this is recorded.
    Send,
    Refused,
    /// Permits were withdrawn and connections were closed.
    Revocation,
}

impl EgressAction {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Send => "egress_send",
            Self::Refused => "egress_refused",
            Self::Revocation => "egress_revocation",
        }
    }

    /// The risk tier of the audit log: a refusal changes nothing outside.
    const fn tier(self) -> &'static str {
        match self {
            Self::Refused => "A2",
            Self::Send | Self::Revocation => "A3",
        }
    }
}

/// One record. It names the origin only, because a path may hold content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressEvent {
    pub action: EgressAction,
    pub purpose: &'static str,
    pub origin: String,
    pub method: String,
    pub permit: Option<u64>,
    pub policy_epoch: u64,
    /// The most bytes that this action covers.
    pub bytes: u64,
    /// How many secrets were taken out before the bytes were sent.
    pub redactions: usize,
    pub detail: String,
}

impl EgressEvent {
    /// The fields of an audit event, with its `event_type` and `action_tier`.
    pub fn fields(&self) -> Map<String, Value> {
        let fields = json!({
            "event_type": self.action.label(),
            "action_tier": self.action.tier(),
            "purpose": self.purpose,
            "origin": self.origin,
            "method": self.method,
            "permit": self.permit,
            "policy_epoch": self.policy_epoch,
            "bytes": self.bytes,
            "redactions": self.redactions,
            "detail": self.detail,
        });
        match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }
}

/// The event was not recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalError(pub String);

impl fmt::Display for JournalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "the outbound record was not kept: {}", self.0)
    }
}

impl std::error::Error for JournalError {}

/// Keeps the records. A request is refused when its record cannot be kept.
///
/// The call may block: it runs on a thread that is made for that.
pub trait EgressJournal: Send + Sync + fmt::Debug {
    fn record(&self, event: &EgressEvent) -> Result<(), JournalError>;
}

/// One link of a [`ChainJournal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLink {
    pub sequence: u64,
    pub event: EgressEvent,
    pub previous: [u8; 32],
    pub digest: [u8; 32],
}

impl ChainLink {
    fn seal(sequence: u64, previous: [u8; 32], event: &EgressEvent) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(previous);
        hash.update(sequence.to_be_bytes());
        hash.update(Value::Object(event.fields()).to_string().as_bytes());
        hash.finalize().into()
    }
}

#[derive(Debug, Default)]
struct Chain {
    links: VecDeque<ChainLink>,
    next: u64,
    last: [u8; 32],
}

/// The latest records in memory, each sealed with the digest of the one before.
///
/// It is used until the host installs a journal that outlives the process.
#[derive(Debug)]
pub struct ChainJournal {
    chain: Mutex<Chain>,
    kept: usize,
}

impl ChainJournal {
    pub fn keeping(kept: usize) -> Self {
        Self {
            chain: Mutex::default(),
            kept: kept.max(1),
        }
    }

    pub fn links(&self) -> Vec<ChainLink> {
        lock(&self.chain).links.iter().cloned().collect()
    }

    /// Whether every link follows from the one before and none is missing.
    pub fn follows(links: &[ChainLink]) -> bool {
        let sealed = links
            .iter()
            .all(|link| ChainLink::seal(link.sequence, link.previous, &link.event) == link.digest);
        let joined = links.windows(2).all(|pair| {
            pair[1].previous == pair[0].digest && pair[1].sequence == pair[0].sequence + 1
        });
        sealed && joined
    }
}

impl Default for ChainJournal {
    fn default() -> Self {
        Self::keeping(1024)
    }
}

impl EgressJournal for ChainJournal {
    fn record(&self, event: &EgressEvent) -> Result<(), JournalError> {
        let mut chain = lock(&self.chain);
        let (sequence, previous) = (chain.next, chain.last);
        let digest = ChainLink::seal(sequence, previous, event);
        if chain.links.len() >= self.kept {
            chain.links.pop_front();
        }
        chain.links.push_back(ChainLink {
            sequence,
            event: event.clone(),
            previous,
            digest,
        });
        chain.next += 1;
        chain.last = digest;
        Ok(())
    }
}
