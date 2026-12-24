use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use lattice_base::runtime::{hex_lower, lock};

use super::files::resolve;
use super::ledger::Ledger;
use super::scope::is_name;
use super::token::{narrower, Block, Chain, Key, Origin};
use super::{Budget, CapabilityToken, Dimension, Refusal, Scope};
use crate::{Clock, TrustLabel};

/// The longest life a token may be given.
pub const MAX_TTL: Duration = Duration::from_secs(15 * 60);

/// Who is asking, as the host itself established it. Never fill this from what the asker says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller<'a> {
    pub principal: &'a str,
    pub workspace: &'a str,
    pub holder: &'a str,
}

/// A new token, not made from another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub principal: String,
    pub workspace: String,
    pub holder: String,
    pub scope: Scope,
    pub ttl: Duration,
}

/// A narrower token for someone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub holder: String,
    pub scope: Scope,
    /// `None` lasts as long as the token it is made from.
    pub ttl: Option<Duration>,
}

/// Something outside the tool that a call reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch<'a> {
    Read(&'a Path),
    Write(&'a Path),
    Connect { host: &'a str, port: u16 },
}

/// What a call uses besides being one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cost {
    pub sent_bytes: u64,
    pub written_bytes: u64,
    pub model_tokens: u64,
}

/// One call of one tool with everything it is about to touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    pub tool: &'a str,
    pub touches: &'a [Touch<'a>],
    pub cost: Cost,
}

/// Leave for one call, given at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed {
    /// Where each `Read` and `Write` of the request really leads, in order. Open these paths and
    /// not the ones asked for, which a link could have redirected since.
    pub files: Vec<PathBuf>,
    /// What the token may still use after this call.
    pub left: Budget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub principal: String,
    pub workspace: String,
    pub holder: String,
    pub policy_epoch: u64,
    pub scope: Scope,
    /// Same for every token with the same tools, files and hosts. A worker may only be reused
    /// under the same digest.
    pub capability_digest: String,
    pub remaining: Duration,
    pub left: Budget,
}

/// Makes and checks the tokens of one running process.
pub struct Authority {
    key: Key,
    ledger: Mutex<Ledger>,
}

impl std::fmt::Debug for Authority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Authority")
            .field("key", &self.key)
            .field("policy_epoch", &self.policy_epoch())
            .finish()
    }
}

impl Authority {
    pub fn new(policy_epoch: u64) -> Result<Self, Refusal> {
        Self::with_clock(policy_epoch, Clock::system())
    }

    pub fn with_clock(policy_epoch: u64, clock: Clock) -> Result<Self, Refusal> {
        Ok(Self {
            key: Key::random()?,
            ledger: Mutex::new(Ledger::new(policy_epoch, clock)),
        })
    }

    pub fn policy_epoch(&self) -> u64 {
        lock(&self.ledger).epoch
    }

    /// Ends every token issued so far. Once this returns, none of them allows another call. An
    /// epoch that is not newer changes nothing.
    pub fn advance_epoch(&self, to: u64) {
        lock(&self.ledger).advance(to);
    }

    /// Issues a token on the user's own approval. `approval` is the least trusted thing the
    /// approval was derived from.
    pub fn issue(&self, approval: TrustLabel, grant: Grant) -> Result<CapabilityToken, Refusal> {
        if !approval.can_grant_authority() {
            return Err(Refusal::Untrusted);
        }
        let named = [&grant.principal, &grant.workspace, &grant.holder]
            .into_iter()
            .all(|name| is_name(name));
        if !named || grant.ttl > MAX_TTL {
            return Err(Refusal::Scope);
        }
        grant.scope.check()?;
        let (now, policy_epoch) = {
            let mut ledger = lock(&self.ledger);
            (ledger.now_ms(), ledger.epoch)
        };
        let block = Block {
            nonce: nonce()?,
            holder: grant.holder,
            expires_ms: expiry(now, grant.ttl)?,
            scope: grant.scope,
            origin: Some(Origin {
                principal: grant.principal,
                workspace: grant.workspace,
                policy_epoch,
            }),
        };
        let bytes = serde_json::to_vec(&block).map_err(|_| Refusal::Scope)?;
        Ok(CapabilityToken {
            tag: self.key.sign(None, &bytes),
            blocks: vec![bytes],
        })
    }

    /// Makes a narrower token from `token`, on the word of its holder.
    pub fn delegate(
        &self,
        token: &CapabilityToken,
        caller: &Caller<'_>,
        delegation: Delegation,
    ) -> Result<CapabilityToken, Refusal> {
        let chain = self.open(token, caller)?;
        delegation.scope.check()?;
        let now = {
            let mut ledger = lock(&self.ledger);
            ledger.live(&chain)?;
            ledger.now_ms()
        };
        let expires_ms = match delegation.ttl {
            None => chain.last.expires_ms,
            Some(ttl) if ttl > MAX_TTL => return Err(Refusal::Widens(Dimension::Time)),
            Some(ttl) => expiry(now, ttl)?,
        };
        let block = Block {
            nonce: nonce()?,
            holder: delegation.holder,
            expires_ms,
            scope: delegation.scope,
            origin: None,
        };
        narrower(&chain.last, &block)?;
        let bytes = serde_json::to_vec(&block).map_err(|_| Refusal::Scope)?;
        let mut blocks = token.blocks.clone();
        let tag = self.key.sign(Some(&token.tag), &bytes);
        blocks.push(bytes);
        Ok(CapabilityToken { blocks, tag })
    }

    /// Checks a token without using it.
    pub fn verify(
        &self,
        token: &CapabilityToken,
        caller: &Caller<'_>,
    ) -> Result<Verified, Refusal> {
        let chain = self.open(token, caller)?;
        let capability_digest = chain.last.scope.digest()?;
        let (now, left) = {
            let mut ledger = lock(&self.ledger);
            ledger.live(&chain)?;
            (ledger.now_ms(), ledger.left(&chain))
        };
        Ok(Verified {
            principal: chain.origin.principal,
            workspace: chain.origin.workspace,
            policy_epoch: chain.origin.policy_epoch,
            remaining: Duration::from_millis(chain.last.expires_ms.saturating_sub(now)),
            holder: chain.last.holder,
            scope: chain.last.scope,
            capability_digest,
            left,
        })
    }

    /// Allows one call and charges it to the token and to every token it was made from. A call
    /// that then fails stays charged. This reads the file system to see where paths lead.
    pub fn authorize(
        &self,
        token: &CapabilityToken,
        caller: &Caller<'_>,
        request: &Request<'_>,
    ) -> Result<Allowed, Refusal> {
        let chain = self.open(token, caller)?;
        lock(&self.ledger).live(&chain)?;
        let files = covered(&chain.last.scope, request)?;
        let cost = Budget {
            calls: 1,
            sent_bytes: request.cost.sent_bytes,
            written_bytes: request.cost.written_bytes,
            model_tokens: request.cost.model_tokens,
        };
        let mut ledger = lock(&self.ledger);
        ledger.live(&chain)?;
        ledger.charge(&chain, &cost)?;
        Ok(Allowed {
            files,
            left: ledger.left(&chain),
        })
    }

    /// Ends a token and everything made from it, before it expires.
    pub fn revoke(&self, token: &CapabilityToken) -> Result<(), Refusal> {
        let chain = Chain::open(&self.key, token)?;
        if let Some(link) = chain.links.last() {
            lock(&self.ledger).revoke(link.tag, link.expires_ms);
        }
        Ok(())
    }

    fn open(&self, token: &CapabilityToken, caller: &Caller<'_>) -> Result<Chain, Refusal> {
        let chain = Chain::open(&self.key, token)?;
        if chain.last.holder != caller.holder {
            return Err(Refusal::WrongHolder);
        }
        if chain.origin.principal != caller.principal {
            return Err(Refusal::WrongPrincipal);
        }
        if chain.origin.workspace != caller.workspace {
            return Err(Refusal::WrongWorkspace);
        }
        Ok(chain)
    }

    #[cfg(test)]
    pub(super) fn sign_unchecked(
        &self,
        parent: Option<&CapabilityToken>,
        block: &[u8],
    ) -> CapabilityToken {
        let mut blocks = parent.map(|token| token.blocks.clone()).unwrap_or_default();
        blocks.push(block.to_vec());
        CapabilityToken {
            tag: self.key.sign(parent.map(|token| &token.tag), block),
            blocks,
        }
    }

    #[cfg(test)]
    pub(super) fn remembered(&self) -> usize {
        lock(&self.ledger).len()
    }
}

fn covered(scope: &Scope, request: &Request<'_>) -> Result<Vec<PathBuf>, Refusal> {
    if !scope.tools().contains(request.tool) {
        return Err(Refusal::Tool);
    }
    let mut files = Vec::new();
    for touch in request.touches {
        let (roots, path, refusal) = match *touch {
            Touch::Read(path) => (scope.reads(), path, Refusal::Read),
            Touch::Write(path) => (scope.writes(), path, Refusal::Write),
            Touch::Connect { host, port } => {
                if !scope.hosts().iter().any(|rule| rule.allows(host, port)) {
                    return Err(Refusal::Network);
                }
                continue;
            }
        };
        let real = resolve(path)?;
        if !roots.iter().any(|root| root.holds(&real)) {
            return Err(refusal);
        }
        files.push(real);
    }
    Ok(files)
}

fn expiry(now_ms: u64, ttl: Duration) -> Result<u64, Refusal> {
    let ttl = u64::try_from(ttl.as_millis()).map_err(|_| Refusal::Scope)?;
    if ttl == 0 {
        return Err(Refusal::Scope);
    }
    now_ms.checked_add(ttl).ok_or(Refusal::Scope)
}

fn nonce() -> Result<String, Refusal> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::Random)?;
    Ok(hex_lower(&bytes))
}
