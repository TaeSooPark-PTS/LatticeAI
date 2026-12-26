//! Folders that carry models and packs to a machine without a network.
//!
//! A bundle is a folder: `catalog.json` names every file by its checksum and is signed with the
//! key of an organization, `log.json` lists every catalog that this key ever signed, and `files`
//! holds the files, each named after its own checksum. A machine keeps an [`Anchor`], so a
//! catalog that was signed and never published, or a log that was rewritten, is found out
//! without asking anybody.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::checksum::{damaged, unsuitable, BundleError, BundleResult, Checksum};
use crate::signature::{is_valid, key_id, Signer, StaticKeys};
use crate::transparency::{leaf, Checkpoint, Log, Witness};
use crate::types::Bytes;

pub const FORMAT: u32 = 1;
pub const CATALOG_FILE: &str = "catalog.json";
pub const LOG_FILE: &str = "log.json";
pub const FILES_FOLDER: &str = "files";

/// Keeps a signature on a catalog from counting for anything else signed with the same key.
const SIGNED_AS: &[u8] = b"lattice-offline-catalog/1\n";
const MOST_ENTRIES: usize = 100_000;
const LONGEST_NAME: usize = 300;

/// Folders below the data folder that [`Purpose::Data`] may fill.
pub const DATA_FOLDERS: [&str; 4] = ["engines/whisper", "models/onnx", "pdfium", "speech"];

/// What a file is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Purpose {
    /// One file of a language model.
    Model {
        repo: String,
        revision: String,
        file: String,
    },
    /// A signed pack.
    Pack,
    /// Voices, recognizers and other data, at a place below one of [`DATA_FOLDERS`].
    Data { to: String },
    /// An installer or another file that is checked and never installed by the application.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Shown to people.
    pub name: String,
    pub sha256: Checksum,
    pub bytes: u64,
    pub purpose: Purpose,
}

/// Everything in one bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub format: u32,
    pub organization_id: String,
    pub name: String,
    /// Seconds since 1970.
    pub created_at: i64,
    pub entries: Vec<Entry>,
}

/// Splits a path of `/`-separated plain names, and refuses every other path.
fn plain_path(text: &str) -> Option<PathBuf> {
    let path = Path::new(text);
    let plain = !text.is_empty()
        && text.len() <= LONGEST_NAME
        && !text.contains(['\\', ':'])
        && !text.chars().any(char::is_control)
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        && path.components().count() == text.split('/').count();
    plain.then(|| path.to_path_buf())
}

fn is_revision(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_repo(text: &str) -> bool {
    plain_path(text).is_some_and(|path| path.components().count() == 2) && !text.contains("__")
}

impl Entry {
    /// Where the file lies in the folder of its bundle.
    pub fn file_in(&self, folder: &Path) -> PathBuf {
        folder.join(FILES_FOLDER).join(self.sha256.to_string())
    }

    fn check(&self) -> Result<(), String> {
        if self.name.is_empty()
            || self.name.len() > LONGEST_NAME
            || self.name.chars().any(char::is_control)
        {
            return Err("a file has no usable name".into());
        }
        let fits = match &self.purpose {
            Purpose::Model {
                repo,
                revision,
                file,
            } => is_repo(repo) && is_revision(revision) && plain_path(file).is_some(),
            Purpose::Data { to } => {
                plain_path(to).is_some()
                    && DATA_FOLDERS.iter().any(|folder| {
                        to.strip_prefix(folder)
                            .is_some_and(|rest| rest.starts_with('/'))
                    })
            }
            Purpose::Pack | Purpose::Other => true,
        };
        if fits {
            Ok(())
        } else {
            Err(format!("`{}` would go to an impossible place", self.name))
        }
    }
}

impl Catalog {
    pub fn check(&self) -> BundleResult {
        if self.format != FORMAT {
            return unsuitable(format!(
                "catalog format {} is not known; this version reads {FORMAT}",
                self.format
            ));
        }
        if self.organization_id.trim().is_empty() || self.entries.is_empty() {
            return damaged("the catalog names no organization or no file");
        }
        if self.entries.len() > MOST_ENTRIES {
            return unsuitable("the catalog has too many files");
        }
        let mut places = BTreeSet::new();
        for entry in &self.entries {
            entry.check().or_else(damaged)?;
            let place = match &entry.purpose {
                Purpose::Model { repo, file, .. } => (repo.as_str(), file.as_str()),
                Purpose::Data { to } => ("", to.as_str()),
                Purpose::Pack | Purpose::Other => continue,
            };
            if !places.insert(place) {
                return damaged(format!("two files would go where `{}` goes", entry.name));
            }
        }
        Ok(())
    }
}

/// A catalog with the signature over exactly these bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedCatalog {
    pub payload: Bytes,
    pub signature: Bytes,
}

fn message(payload: &[u8]) -> Vec<u8> {
    [SIGNED_AS, payload].concat()
}

impl SignedCatalog {
    pub fn sign(catalog: &Catalog, signer: &dyn Signer) -> BundleResult<Self> {
        catalog.check()?;
        let payload = serde_json::to_vec(catalog)
            .map_err(|error| BundleError::Unsuitable(error.to_string()))?;
        let signature = signer.sign(&message(&payload))?;
        Ok(Self {
            payload: Bytes(payload),
            signature: Bytes(signature.to_vec()),
        })
    }

    pub fn open(&self, key: &[u8; 32]) -> BundleResult<Catalog> {
        if !is_valid(key, &message(&self.payload.0), &self.signature.0) {
            return Err(BundleError::Untrusted(
                "the catalog is not signed with the key of this organization".into(),
            ));
        }
        let catalog: Catalog = serde_json::from_slice(&self.payload.0)
            .map_err(|error| BundleError::Damaged(error.to_string()))?;
        catalog.check()?;
        Ok(catalog)
    }

    /// The organization that the catalog names, before anybody checked its signature.
    pub fn claimed_organization(&self) -> Option<String> {
        serde_json::from_slice::<Catalog>(&self.payload.0)
            .ok()
            .map(|catalog| catalog.organization_id)
    }

    /// The entry that stands for this catalog in the log of its key.
    pub fn log_entry(&self, key: &[u8; 32]) -> Checksum {
        leaf(&Checksum::of(&self.payload.0), &key_id(key))
    }
}

/// Every catalog that a key signed, with the signature of the newest state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedLog {
    pub log: Log,
    pub checkpoint: Checkpoint,
}

fn log_name(organization: &str) -> String {
    format!("{organization}/offline")
}

impl PublishedLog {
    /// Adds a catalog to the log of an organization, or starts the log.
    pub fn publish(
        before: Option<Self>,
        organization: &str,
        catalog: &SignedCatalog,
        signer: &dyn Signer,
    ) -> BundleResult<Self> {
        let mut log = match before {
            Some(before) if before.log.origin == log_name(organization) => before.log,
            Some(_) => return unsuitable("the log belongs to another organization"),
            None => Log::new(&log_name(organization)),
        };
        let checkpoint = log
            .append(catalog.log_entry(&signer.public_key()), signer)?
            .checkpoint;
        Ok(Self { log, checkpoint })
    }
}

/// What a machine remembers of the organizations whose bundles it took.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    /// Public key by organization. The first bundle sets it.
    keys: BTreeMap<String, Checksum>,
    logs: Witness,
}

impl Anchor {
    /// The key under which this machine took bundles of an organization before.
    pub fn key(&self, organization: &str) -> Option<[u8; 32]> {
        self.keys.get(organization).map(|key| key.0)
    }

    /// Checks a catalog against its key, its log, and everything that this machine saw before.
    /// The anchor changes only when all of it holds.
    pub fn admit(
        &mut self,
        organization: &str,
        key: &[u8; 32],
        catalog: &SignedCatalog,
        published: &PublishedLog,
    ) -> BundleResult<Catalog> {
        if self.key(organization).is_some_and(|known| known != *key) {
            return Err(BundleError::Untrusted(
                "this machine knows another key for this organization".into(),
            ));
        }
        let opened = catalog.open(key)?;
        if opened.organization_id != organization {
            return Err(BundleError::Untrusted(
                "the catalog belongs to another organization".into(),
            ));
        }
        let origin = log_name(organization);
        let PublishedLog { log, checkpoint } = published;
        if log.origin != origin || checkpoint.origin != origin {
            return Err(BundleError::Untrusted(
                "the log belongs to another organization".into(),
            ));
        }
        checkpoint.verify(&StaticKeys {
            logs: [(origin.clone(), *key)].into(),
            ..StaticKeys::default()
        })?;
        if !log.entries.contains(&catalog.log_entry(key)) {
            return Err(BundleError::Untrusted(
                "the catalog was signed and never published in the log".into(),
            ));
        }
        let mut logs = self.logs.clone();
        let held = usize::try_from(logs.size(&origin)).unwrap_or(usize::MAX);
        match log.entries.get(held..) {
            Some(new) => logs.extend(checkpoint, new)?,
            None => {
                if crate::transparency::root(&log.entries) != checkpoint.root
                    || log.entries.len() as u64 != checkpoint.size
                {
                    return damaged("the log is not the one that was signed");
                }
                logs.accept(checkpoint)?;
            }
        }
        self.logs = logs;
        self.keys.insert(organization.to_owned(), Checksum(*key));
        Ok(opened)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::Ed25519Signer;

    fn catalog(name: &str, purpose: Purpose) -> Catalog {
        Catalog {
            format: FORMAT,
            organization_id: "acme".into(),
            name: name.into(),
            created_at: 1,
            entries: vec![Entry {
                name: "a file".into(),
                sha256: Checksum::of(b"file"),
                bytes: 4,
                purpose,
            }],
        }
    }

    fn signed(name: &str, signer: &Ed25519Signer) -> SignedCatalog {
        SignedCatalog::sign(&catalog(name, Purpose::Pack), signer).expect("signed")
    }

    #[test]
    fn an_anchor_follows_one_growing_log() {
        let signer = Ed25519Signer::from_seed(&[1; 32]);
        let key = signer.public_key();
        let (first, second) = (signed("first", &signer), signed("second", &signer));
        let publish = |before, catalog| {
            PublishedLog::publish(before, "acme", catalog, &signer).expect("published")
        };
        let one = publish(None, &first);
        let two = publish(Some(one.clone()), &second);
        let mut anchor = Anchor::default();
        assert!(anchor.admit("acme", &key, &first, &one).is_ok());
        assert!(anchor.admit("acme", &key, &second, &two).is_ok());
        assert!(anchor.admit("acme", &key, &second, &two).is_ok());
        assert!(
            anchor.admit("acme", &key, &first, &one).is_ok(),
            "an older bundle of the same log"
        );

        let kept = anchor.clone();
        assert!(anchor.admit("acme", &key, &second, &one).is_err());
        let fork = publish(None, &second);
        assert!(anchor.admit("acme", &key, &second, &fork).is_err());
        let mut cut = two.clone();
        cut.log.entries.pop();
        assert!(anchor.admit("acme", &key, &first, &cut).is_err());
        let other = Ed25519Signer::from_seed(&[2; 32]);
        let theirs = signed("first", &other);
        let log = PublishedLog::publish(None, "acme", &theirs, &other).expect("published");
        assert!(anchor
            .admit("acme", &other.public_key(), &theirs, &log)
            .is_err());
        assert!(anchor.admit("acme", &key, &theirs, &log).is_err());
        assert!(anchor.admit("other", &key, &first, &one).is_err());
        assert_eq!(anchor, kept);
    }

    #[test]
    fn a_catalog_cannot_name_a_place_outside() {
        let signer = Ed25519Signer::from_seed(&[1; 32]);
        let mut twice = catalog(
            "x",
            Purpose::Data {
                to: "speech/a".into(),
            },
        );
        twice.entries.push(twice.entries[0].clone());
        assert!(SignedCatalog::sign(&twice, &signer).is_err());
        let model = |repo: &str, file: &str| Purpose::Model {
            repo: repo.into(),
            revision: "a".repeat(40),
            file: file.into(),
        };
        let data = |to: &str| Purpose::Data { to: to.into() };
        for fine in [
            model("org/name", "sub/model.safetensors"),
            data("speech/voice/model.onnx"),
        ] {
            assert!(SignedCatalog::sign(&catalog("x", fine), &signer).is_ok());
        }
        for bad in [
            model("org/name", "../x"),
            model("org/name", "/etc/passwd"),
            model("org/name", "a//b"),
            model("org/name", "c:\\x"),
            model("..", "x"),
            model("org/../name", "x"),
            model("org__name/x", "x"),
            data("speech"),
            data("speech/../org_policy.json"),
            data("org_policy.json"),
            data("speechless/x"),
        ] {
            assert!(
                SignedCatalog::sign(&catalog("x", bad.clone()), &signer).is_err(),
                "{bad:?}"
            );
        }
    }
}
