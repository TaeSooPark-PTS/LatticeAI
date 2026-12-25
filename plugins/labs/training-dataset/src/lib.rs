//! Versions of the texts that an owner lets a model learn from.
//!
//! A version is two files: samples, one JSON object on each line, and a record that says for every
//! sample where it came from, how far it may be trusted, who holds the rights and when the owner
//! approved it. A version in which one sample has no complete origin cannot be made, and one that
//! was changed later is refused by [`verify`].

mod canary;
mod origin;
mod split;

pub use canary::{leaked, Canary};
pub use origin::{Approval, Basis, Gap, Origin, Rights};
pub use split::pieces;

use std::collections::{BTreeMap, BTreeSet};

use protocol::types::{Confidentiality, TrustLabel};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Format name of the record.
pub const FORMAT: &str = "lattice.dataset.v1";

/// SHA-256 in hexadecimal.
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One line of the file with samples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub id: String,
    pub text: String,
}

/// What a version knows about one sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub sample: String,
    pub sha256: String,
    /// Id of the [`Origin`], or nothing for a marker that the version itself added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Everything about one version. It never changes once it is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub format: String,
    pub name: String,
    pub version: u32,
    pub created_at_ms: u64,
    /// Checksum of the file with samples.
    pub samples_sha256: String,
    /// Checksum of the record before this one, so that no version can disappear unnoticed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The strictest label of all sources. Whatever is made from this version inherits it.
    pub label: TrustLabel,
    pub sources: Vec<Origin>,
    pub samples: Vec<Entry>,
    pub canaries: Vec<Canary>,
}

impl Record {
    /// Checksum that the next version names as `previous`.
    pub fn checksum(&self) -> Result<String, Refusal> {
        serde_json::to_vec(self)
            .map(|text| sha256(&text))
            .map_err(|error| Refusal::Damaged(error.to_string()))
    }

    /// Rights of all sources, for whatever is made from this version.
    pub fn rights(&self) -> Vec<Rights> {
        let mut seen = BTreeSet::new();
        self.sources
            .iter()
            .filter_map(|source| source.rights.clone())
            .filter(|rights| seen.insert(rights.clone()))
            .collect()
    }
}

/// Why a version cannot be made or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Something about these sources is unknown.
    Gaps(Vec<Gap>),
    Empty,
    Damaged(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gaps(gaps) => {
                write!(f, "blocked: ")?;
                for (at, gap) in gaps.iter().enumerate() {
                    write!(f, "{}{gap}", if at == 0 { "" } else { "; " })?;
                }
                Ok(())
            }
            Self::Empty => f.write_str("no approved text is left"),
            Self::Damaged(what) => write!(f, "the version was changed: {what}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// The text of a source as it is now.
#[derive(Debug, Clone)]
pub struct Source {
    pub origin: Origin,
    pub text: String,
}

/// What a new version is made from.
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    pub name: &'a str,
    pub created_at_ms: u64,
    pub previous: Option<&'a Record>,
    /// Secret random bytes for the markers.
    pub seed: &'a [u8],
    pub canaries: usize,
    /// Most characters in a sample.
    pub longest: usize,
}

fn line(sample: &Sample) -> Result<String, Refusal> {
    serde_json::to_string(sample).map_err(|error| Refusal::Damaged(error.to_string()))
}

/// Label for everything that is made from these sources.
fn joined(sources: &[Origin]) -> Option<TrustLabel> {
    let mut labels = sources.iter().filter_map(|source| source.label.clone());
    let first = labels.next()?;
    Some(labels.fold(first, |all, label| all.join(&label)))
}

/// Makes a version, or says what is missing. One gap stops all of it.
pub fn build(plan: &Plan<'_>, sources: &[Source]) -> Result<(Record, String), Refusal> {
    let origins: Vec<Origin> = sources.iter().map(|source| source.origin.clone()).collect();
    let mut gaps = origin::gaps(&origins);
    for source in sources {
        if source.origin.sha256 != sha256(source.text.as_bytes()) {
            gaps.push(Gap::new(&source.origin.id, "changed after it was approved"));
        }
    }
    if !gaps.is_empty() {
        return Err(Refusal::Gaps(gaps));
    }
    let label = joined(&origins).ok_or(Refusal::Empty)?;
    let version = plan.previous.map_or(1, |previous| previous.version + 1);
    let mut lines = Vec::new();
    for source in sources {
        for (at, text) in pieces(&source.text, plan.longest).into_iter().enumerate() {
            let id = format!("{}#{at}", source.origin.id);
            lines.push((Sample { id, text }, Some(source.origin.id.clone())));
        }
    }
    if lines.is_empty() {
        return Err(Refusal::Empty);
    }
    let canaries = canary::make(plan.seed, plan.name, version, plan.canaries);
    for (at, canary) in canaries.iter().enumerate() {
        let sample = Sample {
            id: canary.sample.clone(),
            text: canary.text(),
        };
        // WHY: markers lie between real samples, so that a trainer cannot learn them as a block.
        let place = (at + 1) * lines.len() / (canaries.len() + 1);
        lines.insert(place, (sample, None));
    }
    let mut text = String::new();
    let mut entries = Vec::with_capacity(lines.len());
    for (sample, source) in &lines {
        text.push_str(&line(sample)?);
        text.push('\n');
        entries.push(Entry {
            sample: sample.id.clone(),
            sha256: sha256(sample.text.as_bytes()),
            source: source.clone(),
        });
    }
    let record = Record {
        format: FORMAT.into(),
        name: plan.name.into(),
        version,
        created_at_ms: plan.created_at_ms,
        samples_sha256: sha256(text.as_bytes()),
        previous: plan.previous.map(Record::checksum).transpose()?,
        label,
        sources: origins,
        samples: entries,
        canaries,
    };
    Ok((record, text))
}

/// Reads a version and checks all of it again. Anything that will learn from it calls this first.
pub fn verify(record: &Record, samples: &str) -> Result<Vec<Sample>, Refusal> {
    let damaged = |what: String| Refusal::Damaged(what);
    if record.format != FORMAT {
        return Err(damaged(format!("the format is not `{FORMAT}`")));
    }
    if record.samples_sha256 != sha256(samples.as_bytes()) {
        return Err(damaged("the samples have another checksum".into()));
    }
    let gaps = origin::gaps(&record.sources);
    if !gaps.is_empty() {
        return Err(Refusal::Gaps(gaps));
    }
    if joined(&record.sources).as_ref() != Some(&record.label) {
        return Err(damaged("the label is not the strictest one".into()));
    }
    let read = samples
        .lines()
        .map(serde_json::from_str::<Sample>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| damaged(error.to_string()))?;
    if read.len() != record.samples.len() {
        return Err(damaged("the number of samples differs".into()));
    }
    let sources: BTreeSet<&str> = record.sources.iter().map(|one| one.id.as_str()).collect();
    let canaries: BTreeMap<&str, String> = record
        .canaries
        .iter()
        .map(|canary| (canary.sample.as_str(), canary.text()))
        .collect();
    let mut missing = Vec::new();
    for (sample, entry) in read.iter().zip(&record.samples) {
        if sample.id != entry.sample || sha256(sample.text.as_bytes()) != entry.sha256 {
            return Err(damaged(format!("sample `{}`", sample.id)));
        }
        let known = match &entry.source {
            Some(source) => sources.contains(source.as_str()),
            None => canaries.get(sample.id.as_str()) == Some(&sample.text),
        };
        if !known {
            missing.push(Gap::new(&sample.id, "no origin"));
        }
    }
    if missing.is_empty() {
        Ok(read)
    } else {
        Err(Refusal::Gaps(missing))
    }
}

/// Samples that only one of two versions has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

/// Compares the sources of two versions.
pub fn difference(old: &Record, new: &Record) -> Difference {
    let table = |record: &Record| -> BTreeMap<String, String> {
        let pairs = record.sources.iter();
        pairs
            .map(|source| (source.id.clone(), source.sha256.clone()))
            .collect()
    };
    let (old, new) = (table(old), table(new));
    let only = |one: &BTreeMap<String, String>, other: &BTreeMap<String, String>| {
        let ids = one.keys().filter(|id| !other.contains_key(*id));
        ids.cloned().collect()
    };
    Difference {
        added: only(&new, &old),
        removed: only(&old, &new),
        changed: new
            .iter()
            .filter(|(id, sum)| old.get(*id).is_some_and(|before| before != *sum))
            .map(|(id, _)| id.clone())
            .collect(),
    }
}

/// True when content with this label may be learned from at all.
pub fn may_learn(label: &TrustLabel) -> bool {
    label.confidentiality != Confidentiality::Secret
}

#[cfg(test)]
mod tests;
