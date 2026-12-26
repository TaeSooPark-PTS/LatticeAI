use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lattice_base::resource::tenants;
use lattice_base::runtime::org_limits::{self, OrgLimits};
use lattice_base::runtime::sovereign::machine_folder;
use lattice_base::runtime::{hex_lower, lock};
use lattice_plugin_api::signature::{is_valid, Signer};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::policy::OrgPolicy;
use super::rules::{Caller, DenyRule};

/// Keeps a signature on a policy from counting for anything else signed with the same key.
const SIGNED_AS: &[u8] = b"lattice-org-policy/1\n";
const STATE_FILE: &str = "org_policy.json";
/// `organization:public key in hex`, for a machine that is set up by its administrator.
const KEY_VARIABLE: &str = "LATTICEAI_ORG_KEY";
const KEY_FILE: &str = "org-key.json";

/// Why a policy was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgError {
    /// The signature does not belong to the key of this machine's organization.
    BadSignature,
    /// The policy cannot be read, or says something that this version does not know.
    Malformed(String),
    /// The policy is not newer than the one in force.
    Older {
        sequence: u64,
        held: u64,
    },
    /// The policy belongs to another organization than the key.
    OtherOrganization,
    /// The first policy needs the public key of its organization.
    KeyNeeded,
    /// Another organization holds this machine, and has not released it.
    HeldByAnother,
    Storage(String),
}

impl std::fmt::Display for OrgError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSignature => {
                formatter.write_str("the policy is not signed with the key of your organization")
            }
            Self::Malformed(why) => write!(formatter, "the policy cannot be used: {why}"),
            Self::Older { sequence, held } => write!(
                formatter,
                "policy {sequence} is not newer than policy {held}, which is already in force"
            ),
            Self::OtherOrganization => {
                formatter.write_str("the policy belongs to another organization")
            }
            Self::KeyNeeded => {
                formatter.write_str("the first policy needs the public key of its organization")
            }
            Self::HeldByAnother => formatter
                .write_str("another organization manages this machine and has not released it"),
            Self::Storage(why) => write!(formatter, "the policy could not be stored: {why}"),
        }
    }
}

impl std::error::Error for OrgError {}

/// The public key that speaks for an organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrgKey {
    pub organization_id: String,
    /// 64 hex digits.
    pub public_key: String,
}

impl OrgKey {
    /// The key itself, unless the text is not one.
    pub fn bytes(&self) -> Option<[u8; 32]> {
        let text = self.public_key.trim();
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut key = [0; 32];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
        }
        Some(key)
    }

    fn same_key(&self, other: &Self) -> bool {
        self.organization_id == other.organization_id
            && self.bytes().is_some()
            && self.bytes() == other.bytes()
    }
}

/// A policy with the signature over exactly these bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedPolicy {
    /// The policy as JSON, in base64.
    pub payload: String,
    /// Ed25519, in base64.
    pub signature: String,
}

impl SignedPolicy {
    /// Signs a policy. The application itself never holds such a key.
    pub fn sign(policy: &OrgPolicy, signer: &dyn Signer) -> std::io::Result<Self> {
        let payload = serde_json::to_vec(policy)?;
        let signature = signer.sign(&message(&payload))?;
        Ok(Self {
            payload: STANDARD.encode(payload),
            signature: STANDARD.encode(signature),
        })
    }

    fn open(&self, key: &OrgKey) -> Result<OrgPolicy, OrgError> {
        let payload = STANDARD
            .decode(self.payload.trim())
            .map_err(|_| OrgError::BadSignature)?;
        let signature = STANDARD
            .decode(self.signature.trim())
            .map_err(|_| OrgError::BadSignature)?;
        let genuine = key
            .bytes()
            .is_some_and(|key| is_valid(&key, &message(&payload), &signature));
        if !genuine {
            return Err(OrgError::BadSignature);
        }
        let policy: OrgPolicy = serde_json::from_slice(&payload)
            .map_err(|error| OrgError::Malformed(error.to_string()))?;
        policy.check().map_err(OrgError::Malformed)?;
        if policy.organization_id != key.organization_id {
            return Err(OrgError::OtherOrganization);
        }
        Ok(policy)
    }
}

fn message(payload: &[u8]) -> Vec<u8> {
    [SIGNED_AS, payload].concat()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stored {
    key: OrgKey,
    signed: SignedPolicy,
}

/// How this machine stands to an organization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// No organization manages this machine.
    Free,
    Managed(Arc<OrgPolicy>),
    /// An organization manages this machine and its policy cannot be used. Nothing outside may
    /// be reached and no model may run until its administrator brings a good one.
    Broken(String),
}

/// How the last hand-over of audit events went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Forwarding {
    /// Events that the collector took since the application started.
    pub sent: u64,
    /// Seconds since 1970 of the last hand-over that worked.
    pub last_success: Option<i64>,
    pub problem: Option<String>,
}

struct Held {
    standing: Standing,
    /// The highest policy seen under the key, kept after a release as well.
    last: Option<(OrgKey, u64)>,
    file: Option<Vec<u8>>,
}

/// Keeps the signed policy of one data folder and puts it in force.
pub struct OrgDesk {
    path: PathBuf,
    data_dir: PathBuf,
    /// The key that the administrator of the machine set, outside the data folder.
    pinned: Option<Result<OrgKey, String>>,
    held: Mutex<Held>,
    forwarding: Mutex<Forwarding>,
}

impl std::fmt::Debug for OrgDesk {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrgDesk")
            .field("path", &self.path)
            .field("standing", &self.standing())
            .finish_non_exhaustive()
    }
}

fn read_key_file(path: &Path) -> Option<Result<OrgKey, String>> {
    match std::fs::read(path) {
        Ok(text) => Some(
            serde_json::from_slice(&text)
                .map_err(|error| format!("{} cannot be read: {error}", path.display())),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(Err(format!("{} cannot be read: {error}", path.display()))),
    }
}

/// The key set for this machine: the administrator's file first, then the environment.
fn pinned_key() -> Option<Result<OrgKey, String>> {
    let file = machine_folder().and_then(|folder| read_key_file(&folder.join(KEY_FILE)));
    let key = file.or_else(|| {
        let text = std::env::var(KEY_VARIABLE).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| {
            text.rsplit_once(':')
                .map(|(organization, key)| OrgKey {
                    organization_id: organization.trim().to_owned(),
                    public_key: key.trim().to_owned(),
                })
                .ok_or_else(|| format!("{KEY_VARIABLE} is not organization:key"))
        })
    })?;
    Some(key.and_then(|key| match key.bytes() {
        Some(_) => Ok(key),
        None => Err("the organization's public key is not 64 hex digits".into()),
    }))
}

impl OrgDesk {
    /// Reads the policy of this data folder and puts it in force.
    pub fn open(data_dir: &Path) -> Self {
        Self::with_key(data_dir, pinned_key())
    }

    /// [`OrgDesk::open`] with the key that the machine's administrator set, if any.
    pub fn with_key(data_dir: &Path, pinned: Option<Result<OrgKey, String>>) -> Self {
        let desk = Self {
            path: data_dir.join(STATE_FILE),
            data_dir: data_dir.to_path_buf(),
            pinned,
            held: Mutex::new(Held {
                standing: Standing::Free,
                last: None,
                file: None,
            }),
            forwarding: Mutex::default(),
        };
        let mut held = lock(&desk.held);
        *held = desk.read();
        if held.standing != Standing::Free {
            put_in_force(&held.standing, &desk.data_dir);
        }
        drop(held);
        desk
    }

    fn read(&self) -> Held {
        let file = std::fs::read(&self.path);
        let bytes = file.as_ref().ok().cloned();
        let broken = |why: String, last| Held {
            standing: Standing::Broken(why),
            last,
            file: bytes.clone(),
        };
        let pinned = match &self.pinned {
            Some(Err(why)) => return broken(why.clone(), None),
            Some(Ok(key)) => Some(key),
            None => None,
        };
        let text = match file {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return match pinned {
                    Some(_) => broken("no signed policy has arrived yet".into(), None),
                    None => Held {
                        standing: Standing::Free,
                        last: None,
                        file: None,
                    },
                }
            }
            Err(error) => return broken(error.to_string(), None),
        };
        let stored: Stored = match serde_json::from_slice(&text) {
            Ok(stored) => stored,
            Err(error) => return broken(error.to_string(), None),
        };
        if pinned.is_some_and(|key| !key.same_key(&stored.key)) {
            return broken(OrgError::HeldByAnother.to_string(), None);
        }
        match stored.signed.open(&stored.key) {
            Ok(policy) => Held {
                last: Some((stored.key, policy.sequence)),
                standing: if policy.release {
                    Standing::Free
                } else {
                    Standing::Managed(Arc::new(policy))
                },
                file: Some(text),
            },
            Err(error) => broken(error.to_string(), Some((stored.key, 0))),
        }
    }

    /// Looks at the file again, for a change that was made behind the application's back.
    ///
    /// A policy in memory outlives its file: a missing, damaged or older file is written again.
    pub fn refresh(&self) {
        let mut held = lock(&self.held);
        let now = std::fs::read(&self.path).ok();
        if now == held.file {
            return;
        }
        let read = self.read();
        let kept = match (&held.last, &read.last) {
            (Some((key, sequence)), Some((other, newer))) => {
                newer > sequence && key.same_key(other)
            }
            (None, _) => true,
            (Some(_), None) => false,
        };
        if kept {
            put_in_force(&read.standing, &self.data_dir);
            *held = read;
            return;
        }
        if let Some(bytes) = &held.file {
            tracing::warn!(
                target: "lattice_auth",
                "the stored organization policy was changed or removed; it was written again"
            );
            let text = String::from_utf8_lossy(bytes);
            if let Err(error) = crate::atomic::try_write_text(&self.path, &text) {
                tracing::error!(target: "lattice_auth", %error, "the organization policy could not be written again");
            }
            self.audit("org_policy_restored", None, json!({}));
        }
    }

    /// Takes a newer policy of the organization. `key` is needed for the first one only.
    pub fn accept(
        &self,
        signed: &SignedPolicy,
        key: Option<&OrgKey>,
        actor: Option<&str>,
    ) -> Result<Standing, OrgError> {
        let mut held = lock(&self.held);
        let pinned = match &self.pinned {
            Some(Err(why)) => return Err(OrgError::Malformed(why.clone())),
            Some(Ok(key)) => Some(key.clone()),
            None => None,
        };
        let free = held.standing == Standing::Free;
        let holder = pinned.or_else(|| match (&held.last, free) {
            (Some((holder, _)), false) => Some(holder.clone()),
            _ => None,
        });
        let signer = match (holder, key) {
            (Some(holder), Some(key)) if !holder.same_key(key) => {
                return Err(OrgError::HeldByAnother)
            }
            (Some(holder), _) => holder,
            (None, Some(key)) if free => key.clone(),
            (None, _) if free => return Err(OrgError::KeyNeeded),
            (None, _) => {
                return Err(OrgError::Malformed(
                    "the stored policy is damaged and names no key; the machine's administrator has to remove it first".into(),
                ))
            }
        };
        let policy = signed.open(&signer)?;
        if let Some((last, sequence)) = &held.last {
            if last.same_key(&signer) && policy.sequence <= *sequence {
                return Err(OrgError::Older {
                    sequence: policy.sequence,
                    held: *sequence,
                });
            }
        }
        let fields = json!({
            "organization_id": policy.organization_id,
            "sequence": policy.sequence,
            "release": policy.release,
            "cloud_models": policy.cloud_models,
            "outside_network": policy.outside_network,
            "model_list": policy.models.is_some(),
            "audit_retention_days": policy.audit_retention_days,
            "audit_forward": policy.audit_forward.is_some(),
            "deny_rules": policy.deny.len(),
        });
        let mut started = fields.as_object().cloned().unwrap_or_default();
        started.insert("actor_email".into(), json!(actor));
        crate::audit::begin_action(&self.data_dir, "org_policy_accepted", started)
            .map_err(OrgError::Storage)?;
        let stored = Stored {
            key: signer.clone(),
            signed: signed.clone(),
        };
        let file =
            serde_json::to_string_pretty(&stored).map_err(|e| OrgError::Storage(e.to_string()))?;
        crate::atomic::try_write_text(&self.path, &file)
            .map_err(|error| OrgError::Storage(error.to_string()))?;
        let sequence = policy.sequence;
        held.standing = if policy.release {
            Standing::Free
        } else {
            Standing::Managed(Arc::new(policy))
        };
        held.last = Some((signer, sequence));
        held.file = Some(file.into_bytes());
        put_in_force(&held.standing, &self.data_dir);
        let standing = held.standing.clone();
        drop(held);
        self.audit("org_policy_accepted", actor, fields);
        Ok(standing)
    }

    fn audit(&self, event: &str, actor: Option<&str>, fields: serde_json::Value) {
        let mut fields = fields.as_object().cloned().unwrap_or_default();
        fields.insert("actor_email".into(), json!(actor));
        crate::audit::append_audit_event(
            &crate::audit::audit_log_path(&self.data_dir),
            event,
            fields,
        );
    }

    pub fn note_forwarding(&self, outcome: Result<u64, String>) {
        let mut forwarding = lock(&self.forwarding);
        match outcome {
            Ok(sent) => {
                forwarding.sent += sent;
                forwarding.last_success = Some(lattice_base::pytime::unix_secs_now());
                forwarding.problem = None;
            }
            Err(why) => forwarding.problem = Some(why),
        }
    }

    pub fn forwarding(&self) -> Forwarding {
        lock(&self.forwarding).clone()
    }

    pub fn standing(&self) -> Standing {
        lock(&self.held).standing.clone()
    }

    /// The policy in force, unless this machine is free or its policy cannot be used.
    pub fn policy(&self) -> Option<Arc<OrgPolicy>> {
        match &lock(&self.held).standing {
            Standing::Managed(policy) => Some(Arc::clone(policy)),
            _ => None,
        }
    }

    /// The key of the organization that manages this machine.
    pub fn holder_key(&self) -> Option<OrgKey> {
        let held = lock(&self.held);
        if held.standing == Standing::Free {
            return None;
        }
        match (&held.last, &self.pinned) {
            (Some((key, _)), _) => Some(key.clone()),
            (None, Some(Ok(key))) => Some(key.clone()),
            _ => None,
        }
    }

    /// The organization that manages this machine and the short name of its key.
    pub fn holder(&self) -> Option<(String, String)> {
        let key = self.holder_key()?;
        let name = lattice_plugin_api::signature::key_id(&key.bytes()?);
        Some((key.organization_id, name.to_string()))
    }

    /// The rule that forbids this request, if any.
    pub fn denies(&self, caller: &Caller<'_>) -> Option<DenyRule> {
        self.policy()?.denies(caller).cloned()
    }
}

/// The public key of a signer as [`OrgKey`] writes it.
impl From<(&str, &dyn Signer)> for OrgKey {
    fn from((organization, signer): (&str, &dyn Signer)) -> Self {
        Self {
            organization_id: organization.to_owned(),
            public_key: hex_lower(&signer.public_key()),
        }
    }
}

/// Makes the whole process follow the policy.
fn put_in_force(standing: &Standing, data_dir: &Path) {
    super::tools::enforce(standing, data_dir);
    org_limits::enforce(limits_of(standing));
    tenants::enforce(match standing {
        Standing::Managed(policy) => policy.quotas(),
        Standing::Free | Standing::Broken(_) => Default::default(),
    });
}

fn limits_of(standing: &Standing) -> OrgLimits {
    match standing {
        Standing::Free => OrgLimits::default(),
        Standing::Managed(policy) => policy.limits(),
        Standing::Broken(_) => OrgLimits::closed(),
    }
}
