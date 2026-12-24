//! Short-lived permission to send bytes off this machine.
//!
//! A [`PermitDesk`] issues an [`EgressPermit`] for one purpose and one origin,
//! with a byte limit and an end. Whoever opens the connection charges the
//! permit before it sends. A revocation makes every issued permit worthless at
//! once and ends every [`Lease`] that was granted on one.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use lattice_base::runtime::lock;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::watch;

use crate::http_client::HttpPurpose;
use crate::policy;

/// The longest life a permit may have.
pub const MAX_PERMIT_TTL: Duration = Duration::from_secs(60);

const PERMIT_LABEL: &[u8] = b"lattice.egress.permit.v1";

/// What a permit is for: one purpose, and one scheme, host and port.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EgressScope {
    purpose: HttpPurpose,
    origin: String,
}

impl EgressScope {
    /// The scope of a request to `url`, or nothing for an address without a host.
    pub fn of(purpose: HttpPurpose, url: &Url) -> Option<Self> {
        url.host_str()?;
        Some(Self {
            purpose,
            origin: policy::origin(url),
        })
    }

    pub fn purpose(&self) -> HttpPurpose {
        self.purpose
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }
}

/// Permission to send up to `max_bytes` to one origin until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressPermit {
    id: u64,
    scope: EgressScope,
    policy_epoch: u64,
    generation: u64,
    max_bytes: u64,
    expires_ms: u64,
    tag: [u8; 32],
}

impl EgressPermit {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn scope(&self) -> &EgressScope {
        &self.scope
    }

    pub fn policy_epoch(&self) -> u64 {
        self.policy_epoch
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    fn signed_by(&self, key: &PermitKey) -> Hmac<Sha256> {
        let mut mac = key.mac();
        for number in [
            self.id,
            self.policy_epoch,
            self.generation,
            self.max_bytes,
            self.expires_ms,
        ] {
            mac.update(&number.to_be_bytes());
        }
        for text in [self.scope.purpose.label(), &self.scope.origin] {
            mac.update(&(text.len() as u64).to_be_bytes());
            mac.update(text.as_bytes());
        }
        mac
    }
}

/// Why a permit was not issued or not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermitRefusal {
    /// The permit was not issued by this desk, or was changed.
    Forged,
    OldPolicyEpoch,
    Revoked,
    Expired,
    /// The permit names another purpose or origin.
    Scope,
    OverBytes,
    /// The asked life is zero or longer than [`MAX_PERMIT_TTL`].
    Lifetime,
    /// Only this machine may be reached at the moment.
    LocalOnly,
}

impl fmt::Display for PermitRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Forged => "the permit is not genuine",
            Self::OldPolicyEpoch => "the permit belongs to an earlier policy",
            Self::Revoked => "the permit was revoked",
            Self::Expired => "the permit has ended",
            Self::Scope => "the permit is for another purpose or origin",
            Self::OverBytes => "the permit does not cover that many bytes",
            Self::Lifetime => "a permit needs a life between zero and one minute",
            Self::LocalOnly => "only this machine may be reached",
        })
    }
}

impl std::error::Error for PermitRefusal {}

/// The key that marks permits as issued by one desk.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PermitKey([u8; 32]);

impl PermitKey {
    fn random() -> Result<Self, getrandom::Error> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key)?;
        Ok(Self(key))
    }

    fn mac(&self) -> Hmac<Sha256> {
        let mut block = [0u8; 64];
        block[..32].copy_from_slice(&self.0);
        let mut mac = Hmac::<Sha256>::new(&block.into());
        mac.update(PERMIT_LABEL);
        mac
    }
}

impl fmt::Debug for PermitKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PermitKey")
    }
}

/// Milliseconds since a common start, for two processes of one session.
///
/// Time asleep counts where the platform can tell it. The daemon follows the
/// clock of the host and never falls behind a time that the host sent it.
#[derive(Debug)]
pub(crate) struct SessionClock {
    base: u64,
    floor: Mutex<u64>,
    began: Instant,
    booted: Option<u64>,
}

impl SessionClock {
    pub(crate) fn starting_at(base: u64) -> Self {
        Self {
            base,
            floor: Mutex::new(base),
            began: Instant::now(),
            booted: lattice_sys::clock::boot_ms(),
        }
    }

    pub(crate) fn now_ms(&self) -> u64 {
        let awake = u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX);
        let elapsed = match (self.booted, lattice_sys::clock::boot_ms()) {
            (Some(then), Some(now)) => now.saturating_sub(then).max(awake),
            _ => awake,
        };
        self.catch_up(self.base.saturating_add(elapsed))
    }

    /// Moves the clock forward to `now` if it is behind, and reads it.
    pub(crate) fn catch_up(&self, now: u64) -> u64 {
        let mut floor = lock(&self.floor);
        *floor = (*floor).max(now);
        *floor
    }
}

#[derive(Debug, Clone, Copy)]
struct Spent {
    bytes: u64,
    expires_ms: u64,
}

/// Judges permits of one generation and adds up what was sent on each.
#[derive(Debug)]
pub(crate) struct PermitBook {
    key: PermitKey,
    policy_epoch: u64,
    generation: u64,
    spent: HashMap<u64, Spent>,
}

impl PermitBook {
    pub(crate) fn new(key: PermitKey, policy_epoch: u64, generation: u64) -> Self {
        Self {
            key,
            policy_epoch,
            generation,
            spent: HashMap::new(),
        }
    }

    /// How many bytes a genuine permit still covers.
    fn left(&self, permit: &EgressPermit) -> u64 {
        let spent = self.spent.get(&permit.id).map_or(0, |spent| spent.bytes);
        permit.max_bytes.saturating_sub(spent)
    }

    /// Adds a later permit behind those that have not ended.
    pub(crate) fn renew(permits: &mut VecDeque<EgressPermit>, later: EgressPermit, now_ms: u64) {
        permits.retain(|permit| permit.expires_ms > now_ms);
        permits.push_back(later);
    }

    /// Accepts `bytes` more on permits that follow each other, the oldest first.
    pub(crate) fn charge_all(
        &mut self,
        permits: &mut VecDeque<EgressPermit>,
        scope: &EgressScope,
        mut bytes: u64,
        now_ms: u64,
    ) -> Result<(), PermitRefusal> {
        loop {
            let Some(permit) = permits.front() else {
                return Err(PermitRefusal::OverBytes);
            };
            let part = if permits.len() > 1 {
                self.left(permit).min(bytes)
            } else {
                bytes
            };
            match self.charge(permit, scope, part, now_ms) {
                Ok(()) => bytes -= part,
                Err(PermitRefusal::Expired) if permits.len() > 1 => {}
                Err(refusal) => return Err(refusal),
            }
            if bytes == 0 {
                return Ok(());
            }
            permits.pop_front();
        }
    }

    /// Accepts `bytes` more on a permit, or changes nothing.
    pub(crate) fn charge(
        &mut self,
        permit: &EgressPermit,
        scope: &EgressScope,
        bytes: u64,
        now_ms: u64,
    ) -> Result<(), PermitRefusal> {
        permit
            .signed_by(&self.key)
            .verify_slice(&permit.tag)
            .map_err(|_| PermitRefusal::Forged)?;
        if permit.policy_epoch != self.policy_epoch {
            return Err(PermitRefusal::OldPolicyEpoch);
        }
        if permit.generation != self.generation {
            return Err(PermitRefusal::Revoked);
        }
        if now_ms >= permit.expires_ms {
            return Err(PermitRefusal::Expired);
        }
        if permit.scope != *scope {
            return Err(PermitRefusal::Scope);
        }
        self.spent.retain(|_, spent| spent.expires_ms > now_ms);
        let before = self.spent.get(&permit.id).map_or(0, |spent| spent.bytes);
        let after = before
            .checked_add(bytes)
            .filter(|total| *total <= permit.max_bytes)
            .ok_or(PermitRefusal::OverBytes)?;
        self.spent.insert(
            permit.id,
            Spent {
                bytes: after,
                expires_ms: permit.expires_ms,
            },
        );
        Ok(())
    }
}

/// The right to keep a connection, until permits are revoked.
#[derive(Debug, Clone)]
pub struct Lease {
    generation: u64,
    current: watch::Receiver<u64>,
}

impl Lease {
    pub fn is_open(&self) -> bool {
        self.current.has_changed().is_ok() && *self.current.borrow() == self.generation
    }

    /// Ends when the permit behind this lease is revoked.
    pub async fn revoked(&self) {
        let mut current = self.current.clone();
        while *current.borrow_and_update() == self.generation {
            if current.changed().await.is_err() {
                return;
            }
        }
    }
}

/// What the daemon needs to judge permits itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PermitTerms {
    pub(crate) key: PermitKey,
    pub(crate) policy_epoch: u64,
    pub(crate) generation: u64,
    pub(crate) clock_ms: u64,
}

#[derive(Debug)]
struct DeskState {
    book: PermitBook,
    local_only: bool,
    next_id: u64,
}

/// What ends every permit that was issued so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyChange {
    /// The rules of the user changed; a lower number than the current is ignored.
    Epoch(u64),
    /// Whether only this machine may be reached.
    LocalOnly(bool),
    /// The user took the permission back without a new rule.
    Withdrawn,
}

/// Issues permits and takes them back.
#[derive(Debug)]
pub struct PermitDesk {
    state: Mutex<DeskState>,
    generation: watch::Sender<u64>,
    clock: SessionClock,
}

impl PermitDesk {
    pub fn new(policy_epoch: u64) -> Result<Self, getrandom::Error> {
        let generation = 1;
        Ok(Self {
            state: Mutex::new(DeskState {
                book: PermitBook::new(PermitKey::random()?, policy_epoch, generation),
                local_only: false,
                next_id: 1,
            }),
            generation: watch::Sender::new(generation),
            clock: SessionClock::starting_at(0),
        })
    }

    pub fn policy_epoch(&self) -> u64 {
        lock(&self.state).book.policy_epoch
    }

    pub fn is_local_only(&self) -> bool {
        lock(&self.state).local_only
    }

    pub fn issue(
        &self,
        scope: EgressScope,
        max_bytes: u64,
        ttl: Duration,
    ) -> Result<EgressPermit, PermitRefusal> {
        if ttl.is_zero() || ttl > MAX_PERMIT_TTL {
            return Err(PermitRefusal::Lifetime);
        }
        let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1);
        let mut state = lock(&self.state);
        if state.local_only {
            return Err(PermitRefusal::LocalOnly);
        }
        let id = state.next_id;
        state.next_id += 1;
        let mut permit = EgressPermit {
            id,
            scope,
            policy_epoch: state.book.policy_epoch,
            generation: state.book.generation,
            max_bytes,
            expires_ms: self.clock.now_ms().saturating_add(ttl_ms),
            tag: [0; 32],
        };
        permit.tag = permit
            .signed_by(&state.book.key)
            .finalize()
            .into_bytes()
            .into();
        Ok(permit)
    }

    /// Charges `bytes` to a permit and leases the connection they go over.
    pub fn charge(
        &self,
        permit: &EgressPermit,
        scope: &EgressScope,
        bytes: u64,
    ) -> Result<Lease, PermitRefusal> {
        let mut state = lock(&self.state);
        if state.local_only {
            return Err(PermitRefusal::LocalOnly);
        }
        state
            .book
            .charge(permit, scope, bytes, self.clock.now_ms())?;
        Ok(Lease {
            generation: state.book.generation,
            current: self.generation.subscribe(),
        })
    }

    /// Applies a change and reports whether it revoked what was issued.
    ///
    /// When this returns, no issued permit is accepted any more and every lease
    /// has ended.
    pub fn apply(&self, change: PolicyChange) -> bool {
        let mut state = lock(&self.state);
        match change {
            PolicyChange::Epoch(epoch) if epoch <= state.book.policy_epoch => return false,
            PolicyChange::Epoch(epoch) => state.book.policy_epoch = epoch,
            PolicyChange::LocalOnly(only) => {
                let closes = only && !state.local_only;
                state.local_only = only;
                if !closes {
                    return false;
                }
            }
            PolicyChange::Withdrawn => {}
        }
        state.book.generation += 1;
        state.book.spent.clear();
        self.generation.send_replace(state.book.generation);
        true
    }

    pub(crate) fn terms(&self) -> PermitTerms {
        let state = lock(&self.state);
        PermitTerms {
            key: state.book.key.clone(),
            policy_epoch: state.book.policy_epoch,
            generation: state.book.generation,
            clock_ms: self.clock.now_ms(),
        }
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }
}

#[cfg(test)]
mod tests;
