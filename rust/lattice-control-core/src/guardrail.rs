//! Signed tables that say what pressing a control of an application does.
//!
//! An [`AppGuardrailPack`] maps `(bundle_id, version range, role, identifier)`
//! to effects that a person reviewed. It only exists after a [`PackVerifier`]
//! accepted the signature over the exact bytes that are then parsed. A control
//! that no installed pack lists has the [`ActionEffect::UnknownEffect`], which
//! needs a person and is never filled in by a model.

use lattice_harness_api::computer::{InputEvent, MouseButton};
use serde::{Deserialize, Serialize};

use crate::action::{Effect, EffectEvidence, EffectSet, Mechanism, PreparedAction, COMMIT_EFFECTS};
use crate::digest::framed_sha256;

const FORMAT: u32 = 1;
const MAX_PAYLOAD_BYTES: usize = 1 << 20;
const MAX_RULES: usize = 20_000;
const MAX_FIELD_CHARS: usize = 256;
const MAX_VERSION_PARTS: usize = 6;

/// Checks Ed25519 signatures against the publisher keys the host trusts.
pub trait PackVerifier {
    /// Whether `signature` is valid for `message` under the trusted key named
    /// `key_id`. An unknown key has to answer `false`.
    fn verify(&self, key_id: &str, message: &[u8; 32], signature: &[u8; 64]) -> bool;
}

/// A pack as it is stored and sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedPack {
    pub key_id: String,
    /// The signed JSON text, kept byte for byte.
    pub payload: String,
    /// Signature in 128 hexadecimal digits.
    pub signature: String,
}

impl SignedPack {
    /// The message that is signed. It covers the key name and the payload.
    pub fn message(key_id: &str, payload: &str) -> [u8; 32] {
        framed_sha256(
            "lattice.guardrail.pack.v1",
            [key_id.as_bytes(), payload.as_bytes()],
        )
    }

    fn signature_bytes(&self) -> Option<[u8; 64]> {
        let digits = self.signature.as_bytes();
        if digits.len() != 128 {
            return None;
        }
        let nibble = |digit: u8| {
            char::from(digit)
                .to_digit(16)
                .and_then(|value| u8::try_from(value).ok())
        };
        let mut bytes = [0u8; 64];
        for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = nibble(*high)? << 4 | nibble(*low)?;
        }
        Some(bytes)
    }
}

/// Why a pack is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackFault {
    TooLarge,
    BadSignature,
    Malformed(String),
    UnsupportedFormat(u32),
    /// The rule with this index has an empty field, no effect, contradicting
    /// effects or an empty version range.
    InvalidRule(usize),
    /// Two rules describe the same control of the same version.
    Conflict {
        bundle_id: String,
        role: String,
        id: String,
    },
    /// A newer revision of this pack is already installed.
    Rollback {
        installed: u64,
    },
}

/// A dotted version such as `14.2.1`. Missing parts count as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppVersion([u64; MAX_VERSION_PARTS]);

impl AppVersion {
    /// Reads digits and dots only. Anything else has no place in a range.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = [0u64; MAX_VERSION_PARTS];
        for (index, part) in text.split('.').enumerate() {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            *parts.get_mut(index)? = part.parse().ok()?;
        }
        Some(Self(parts))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePack {
    format: u32,
    id: String,
    revision: u64,
    rules: Vec<WireRule>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRule {
    bundle_id: String,
    from: String,
    below: String,
    role: String,
    id: String,
    effects: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    bundle_id: String,
    role: String,
    id: String,
    from: AppVersion,
    below: AppVersion,
    effects: EffectSet,
}

impl Rule {
    fn key(&self) -> (&str, &str, &str) {
        (&self.bundle_id, &self.role, &self.id)
    }

    fn read(wire: WireRule) -> Option<Self> {
        let named = [&wire.bundle_id, &wire.role, &wire.id]
            .into_iter()
            .all(|field| is_name(field));
        let effects: EffectSet = wire.effects.iter().copied().collect();
        let contradicts =
            effects.contains(Effect::None) && effects != EffectSet::EMPTY.with(Effect::None);
        let from = AppVersion::parse(&wire.from)?;
        let below = AppVersion::parse(&wire.below)?;
        (named && !effects.is_empty() && !contradicts && from < below).then_some(Self {
            bundle_id: wire.bundle_id,
            role: wire.role,
            id: wire.id,
            from,
            below,
            effects,
        })
    }
}

fn is_name(field: &str) -> bool {
    !field.is_empty()
        && field.trim() == field
        && !field.contains(['*', '\u{0}'])
        && !field.chars().any(char::is_control)
        && field.chars().count() <= MAX_FIELD_CHARS
}

/// What pressing a control does, as far as a reviewed table knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionEffect {
    Known(EffectSet),
    /// No table lists the control. Only a person can decide about it.
    UnknownEffect,
}

/// A control as the accessibility tree reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementKey<'a> {
    pub bundle_id: &'a str,
    pub version: &'a str,
    pub role: &'a str,
    /// The identifier the application itself gave to the control. A label or a
    /// position in the tree is not one.
    pub id: Option<&'a str>,
}

/// A table whose signature was checked. It cannot be built in any other way.
///
/// ```compile_fail
/// use lattice_control_core::AppGuardrailPack;
/// fn forge(text: &str) -> AppGuardrailPack {
///     serde_json::from_str(text).unwrap()
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppGuardrailPack {
    id: String,
    revision: u64,
    rules: Vec<Rule>,
}

impl AppGuardrailPack {
    /// Checks the signature first and reads the payload only afterwards.
    pub fn open(signed: &SignedPack, verifier: &dyn PackVerifier) -> Result<Self, PackFault> {
        if signed.payload.len() > MAX_PAYLOAD_BYTES {
            return Err(PackFault::TooLarge);
        }
        let message = SignedPack::message(&signed.key_id, &signed.payload);
        let trusted = signed
            .signature_bytes()
            .is_some_and(|signature| verifier.verify(&signed.key_id, &message, &signature));
        if !trusted {
            return Err(PackFault::BadSignature);
        }
        let wire: WirePack = serde_json::from_str(&signed.payload)
            .map_err(|error| PackFault::Malformed(error.to_string()))?;
        if wire.format != FORMAT {
            return Err(PackFault::UnsupportedFormat(wire.format));
        }
        if !is_name(&wire.id) {
            return Err(PackFault::Malformed("the pack has no usable id".into()));
        }
        if wire.rules.len() > MAX_RULES {
            return Err(PackFault::TooLarge);
        }
        let mut rules = wire
            .rules
            .into_iter()
            .enumerate()
            .map(|(index, rule)| Rule::read(rule).ok_or(PackFault::InvalidRule(index)))
            .collect::<Result<Vec<_>, _>>()?;
        rules.sort_by(|a, b| (a.key(), a.from).cmp(&(b.key(), b.from)));
        for pair in rules.windows(2) {
            if let [first, second] = pair {
                if first.key() == second.key() && second.from < first.below {
                    return Err(PackFault::Conflict {
                        bundle_id: first.bundle_id.clone(),
                        role: first.role.clone(),
                        id: first.id.clone(),
                    });
                }
            }
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
            rules,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn effects(&self, element: &ElementKey<'_>) -> Option<EffectSet> {
        let version = AppVersion::parse(element.version)?;
        let key = (element.bundle_id, element.role, element.id?);
        let start = self.rules.partition_point(|rule| rule.key() < key);
        self.rules[start..]
            .iter()
            .take_while(|rule| rule.key() == key)
            .find(|rule| rule.from <= version && version < rule.below)
            .map(|rule| rule.effects)
    }
}

/// The packs in use.
#[derive(Debug, Clone, Default)]
pub struct GuardrailPacks {
    packs: Vec<AppGuardrailPack>,
}

impl GuardrailPacks {
    /// Adds a pack or replaces an older revision of it.
    pub fn install(&mut self, pack: AppGuardrailPack) -> Result<(), PackFault> {
        match self.packs.iter_mut().find(|known| known.id == pack.id) {
            Some(known) if known.revision > pack.revision => Err(PackFault::Rollback {
                installed: known.revision,
            }),
            Some(known) if known.revision == pack.revision && *known != pack => {
                Err(PackFault::Rollback {
                    installed: known.revision,
                })
            }
            Some(known) => {
                *known = pack;
                Ok(())
            }
            None => {
                self.packs.push(pack);
                Ok(())
            }
        }
    }

    /// Effects of pressing `element`. Packs that both list it add up.
    pub fn effect_of(&self, element: &ElementKey<'_>) -> ActionEffect {
        self.lookup(element)
            .map_or(ActionEffect::UnknownEffect, |(effects, _)| {
                ActionEffect::Known(effects)
            })
    }

    fn lookup(&self, element: &ElementKey<'_>) -> Option<(EffectSet, String)> {
        let mut found: Option<(EffectSet, String)> = None;
        for pack in &self.packs {
            let Some(effects) = pack.effects(element) else {
                continue;
            };
            let name = format!("{}@{}", pack.id, pack.revision);
            found = Some(match found {
                None => (effects, name),
                Some((known, names)) => (known.union(effects), format!("{names}+{name}")),
            });
        }
        found
    }

    /// Replaces what is claimed about a press by what the packs say.
    ///
    /// Any press other than one plain left click or `AXPress` is not what a
    /// rule describes, so it counts as unknown too. An unknown effect leaves no
    /// evidence, which [`PreparedAction::grade`] raises to A4. Consequences that
    /// were already declared stay declared. Typing, keys, scrolling and pointer
    /// moves are no presses and are returned unchanged.
    pub fn judge(&self, action: PreparedAction, element: &ElementKey<'_>) -> PreparedAction {
        let plain = match &action.event {
            Some(InputEvent::Click { button, count, .. }) => {
                *button == MouseButton::Left && *count == 1
            }
            Some(InputEvent::AxAction { action, .. }) => action == "AXPress",
            _ => return action,
        };
        let declared = if action.effects.intersects(COMMIT_EFFECTS) {
            action.effects
        } else {
            EffectSet::EMPTY
        };
        let (effects, evidence) = match self.lookup(element).filter(|_| plain) {
            Some((effects, id)) => (effects, EffectEvidence::AppPack { id }),
            None => (EffectSet::EMPTY, EffectEvidence::ModelClaim),
        };
        // WHY: focusing is graded A1 without evidence, so a press must not be able to pass as it.
        let mechanism = match action.event {
            Some(InputEvent::AxAction { .. }) => Mechanism::Activate,
            _ => Mechanism::CoordinateClick,
        };
        PreparedAction {
            mechanism,
            effects: effects.union(declared),
            evidence,
            ..action
        }
    }
}
