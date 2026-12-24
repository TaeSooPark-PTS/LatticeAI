use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Dimension, HostRule, PathRoot, Refusal};

/// How often a token may be handed on, one after the other.
pub const MAX_DELEGATIONS: u8 = 8;
/// Entries in each list of a scope.
pub const MAX_ENTRIES: usize = 256;
/// Bytes in the name of a tool, holder, principal or workspace.
pub const MAX_NAME: usize = 256;

/// How much a token may use in all, together with every token made from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub calls: u64,
    pub sent_bytes: u64,
    pub written_bytes: u64,
    pub model_tokens: u64,
}

impl Budget {
    pub(super) fn within(&self, limit: &Self) -> bool {
        self.calls <= limit.calls
            && self.sent_bytes <= limit.sent_bytes
            && self.written_bytes <= limit.written_bytes
            && self.model_tokens <= limit.model_tokens
    }

    pub(super) fn plus(&self, more: &Self) -> Option<Self> {
        Some(Self {
            calls: self.calls.checked_add(more.calls)?,
            sent_bytes: self.sent_bytes.checked_add(more.sent_bytes)?,
            written_bytes: self.written_bytes.checked_add(more.written_bytes)?,
            model_tokens: self.model_tokens.checked_add(more.model_tokens)?,
        })
    }

    pub(super) fn minus(&self, used: &Self) -> Self {
        Self {
            calls: self.calls.saturating_sub(used.calls),
            sent_bytes: self.sent_bytes.saturating_sub(used.sent_bytes),
            written_bytes: self.written_bytes.saturating_sub(used.written_bytes),
            model_tokens: self.model_tokens.saturating_sub(used.model_tokens),
        }
    }

    pub(super) fn least(&self, other: &Self) -> Self {
        Self {
            calls: self.calls.min(other.calls),
            sent_bytes: self.sent_bytes.min(other.sent_bytes),
            written_bytes: self.written_bytes.min(other.written_bytes),
            model_tokens: self.model_tokens.min(other.model_tokens),
        }
    }
}

/// What a token covers. It starts out covering nothing, and what is not named is refused.
///
/// Leave to write a file is no leave to read it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    tools: BTreeSet<String>,
    read: BTreeSet<PathRoot>,
    write: BTreeSet<PathRoot>,
    network: BTreeSet<HostRule>,
    budget: Budget,
    delegations: u8,
}

#[derive(Serialize)]
struct Rights<'a> {
    tools: &'a BTreeSet<String>,
    read: &'a BTreeSet<PathRoot>,
    write: &'a BTreeSet<PathRoot>,
    network: &'a BTreeSet<HostRule>,
}

impl Scope {
    /// One tool by its exact name. There is no way to name all of them.
    pub fn tool(mut self, name: &str) -> Result<Self, Refusal> {
        if !is_name(name) {
            return Err(Refusal::Scope);
        }
        self.tools.insert(name.to_owned());
        Ok(self)
    }

    pub fn read(mut self, root: &Path) -> Result<Self, Refusal> {
        self.read.insert(PathRoot::new(root)?);
        Ok(self)
    }

    pub fn write(mut self, root: &Path) -> Result<Self, Refusal> {
        self.write.insert(PathRoot::new(root)?);
        Ok(self)
    }

    pub fn host(mut self, host: &str, port: u16) -> Result<Self, Refusal> {
        self.network.insert(HostRule::new(host, port)?);
        Ok(self)
    }

    /// Every host on this port. See [`HostRule::any`].
    pub fn any_host(mut self, port: u16) -> Result<Self, Refusal> {
        self.network.insert(HostRule::any(port)?);
        Ok(self)
    }

    #[must_use]
    pub fn budget(mut self, budget: Budget) -> Self {
        self.budget = budget;
        self
    }

    /// How many times in a row a token with this scope may be handed on. Every delegation has to
    /// ask for fewer than its parent has.
    #[must_use]
    pub fn delegations(mut self, times: u8) -> Self {
        self.delegations = times;
        self
    }

    pub fn tools(&self) -> &BTreeSet<String> {
        &self.tools
    }

    pub fn reads(&self) -> &BTreeSet<PathRoot> {
        &self.read
    }

    pub fn writes(&self) -> &BTreeSet<PathRoot> {
        &self.write
    }

    pub fn hosts(&self) -> &BTreeSet<HostRule> {
        &self.network
    }

    pub fn limit(&self) -> Budget {
        self.budget
    }

    pub fn delegations_left(&self) -> u8 {
        self.delegations
    }

    pub(super) fn check(&self) -> Result<(), Refusal> {
        let lengths = [
            self.tools.len(),
            self.read.len(),
            self.write.len(),
            self.network.len(),
        ];
        let sound = lengths.iter().all(|length| *length <= MAX_ENTRIES)
            && self.tools.iter().all(|name| is_name(name))
            && self.delegations <= MAX_DELEGATIONS;
        sound.then_some(()).ok_or(Refusal::Scope)
    }

    /// The first thing `child` would allow that this scope does not.
    pub(super) fn widened_by(&self, child: &Self) -> Option<Dimension> {
        let roots = |mine: &BTreeSet<PathRoot>, theirs: &BTreeSet<PathRoot>| {
            theirs
                .iter()
                .all(|root| mine.iter().any(|kept| kept.holds(root.as_path())))
        };
        let hosts = child
            .network
            .iter()
            .all(|rule| self.network.iter().any(|kept| kept.covers(rule)));
        [
            (child.tools.is_subset(&self.tools), Dimension::Tool),
            (roots(&self.read, &child.read), Dimension::Read),
            (roots(&self.write, &child.write), Dimension::Write),
            (hosts, Dimension::Network),
            (child.budget.within(&self.budget), Dimension::Budget),
            (child.delegations < self.delegations, Dimension::Delegation),
        ]
        .into_iter()
        .find_map(|(narrower, dimension)| (!narrower).then_some(dimension))
    }

    /// Digest of the tools, files and hosts. Two tokens with the same rights share it, whatever
    /// their budget and lifetime.
    pub fn digest(&self) -> Result<String, Refusal> {
        let rights = Rights {
            tools: &self.tools,
            read: &self.read,
            write: &self.write,
            network: &self.network,
        };
        let text = serde_json::to_string(&rights).map_err(|_| Refusal::Scope)?;
        Ok(lattice_base::runtime::sha256_hex(&[&text]))
    }
}

pub(super) fn is_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len()) && !name.chars().any(char::is_control)
}
