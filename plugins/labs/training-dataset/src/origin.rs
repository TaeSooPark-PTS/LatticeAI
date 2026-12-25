//! Where a text came from and who allowed its use.

use std::collections::{BTreeMap, BTreeSet};

use protocol::types::TrustLabel;
use serde::{Deserialize, Serialize};

use crate::may_learn;

/// Why the owner may use a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    OwnWork,
    PublicDomain,
    /// Someone allowed it. `reference` says where that is written down.
    Permission,
    /// A licence allows it. `reference` names it.
    Licence,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rights {
    pub basis: Basis,
    pub holder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

impl Rights {
    fn gap(&self) -> Option<&'static str> {
        let named = self
            .reference
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty());
        if self.holder.trim().is_empty() {
            Some("nobody is named as holder of the rights")
        } else if matches!(self.basis, Basis::Permission | Basis::Licence) && !named {
            Some("the permission or licence is not named")
        } else {
            None
        }
    }
}

/// The owner's consent to one text, as it was at that moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub at_ms: u64,
    pub sha256: String,
}

/// One text with its whole history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<TrustLabel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<Rights>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
    /// Texts that this one was made from. Each needs an origin of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived_from: Vec<String>,
}

/// Something that is not known about a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub id: String,
    pub problem: String,
}

impl Gap {
    pub fn new(id: &str, problem: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            problem: problem.into(),
        }
    }
}

impl std::fmt::Display for Gap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}` {}", self.id.escape_debug(), self.problem)
    }
}

/// Everything that is missing or not allowed in these origins.
pub fn gaps(origins: &[Origin]) -> Vec<Gap> {
    let mut found = Vec::new();
    let mut known: BTreeMap<&str, &Origin> = BTreeMap::new();
    for origin in origins {
        if known.insert(&origin.id, origin).is_some() {
            found.push(Gap::new(&origin.id, "appears twice"));
        }
    }
    for origin in origins {
        let mut gap = |problem: &str| found.push(Gap::new(&origin.id, problem));
        match &origin.label {
            None => gap("has no trust label"),
            Some(label) if label.origins.is_empty() => gap("has a label without an origin"),
            Some(label) if !may_learn(label) => gap("is secret"),
            Some(_) => {}
        }
        match &origin.rights {
            None => gap("has no rights"),
            Some(rights) => {
                if let Some(problem) = rights.gap() {
                    gap(problem);
                }
            }
        }
        match &origin.approval {
            None => gap("is not approved"),
            Some(approval) if approval.sha256 != origin.sha256 => {
                gap("changed after it was approved");
            }
            Some(_) => {}
        }
        for parent in &origin.derived_from {
            if !known.contains_key(parent.as_str()) {
                let name = parent.escape_debug();
                gap(&format!("was made from `{name}`, which has no origin here"));
            }
        }
        if in_a_circle(&origin.id, &known) {
            gap("was made from itself");
        }
    }
    found
}

fn in_a_circle(id: &str, known: &BTreeMap<&str, &Origin>) -> bool {
    let mut seen = BTreeSet::new();
    let mut open: Vec<&str> = vec![id];
    while let Some(next) = open.pop() {
        for parent in known
            .get(next)
            .into_iter()
            .flat_map(|one| &one.derived_from)
        {
            if parent == id {
                return true;
            }
            if seen.insert(parent.as_str()) {
                open.push(parent);
            }
        }
    }
    false
}
