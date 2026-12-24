//! Whose signature counts.
//!
//! One key comes with the program: the one that signed the packs shipped beside it. The owner adds
//! and takes back others, which are kept in `trust.json`.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use lattice_plugin_api::bundle::BundleKind;
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{key_id, KeyRing, TrustedKey};
use serde::{Deserialize, Serialize};

/// Public key of the packs that ship with this build, as 64 hexadecimal digits.
const SHIPPED_KEY: Option<&str> = option_env!("LATTICE_PACKS_PUBLIC_KEY");

/// Publisher of the packs that ship with the program.
pub const SHIPPED_PUBLISHER: &str = "Lattice AI";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownKey {
    /// 64 hexadecimal digits.
    pub public_key: String,
    pub publisher: String,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub needs_log: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(default)]
    keys: Vec<KnownKey>,
    /// Transparency logs by name.
    #[serde(default)]
    logs: BTreeMap<String, String>,
    #[serde(default)]
    revoked_bundles: Vec<String>,
}

/// The trusted keys of this installation.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    path: PathBuf,
    shipped: Option<[u8; 32]>,
    written: Written,
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(ErrorKind::InvalidData, message)
}

fn bytes(hex: &str) -> Option<[u8; 32]> {
    Checksum::parse(&hex.trim().to_ascii_lowercase()).map(|key| key.0)
}

impl Trust {
    /// Reads the list. A damaged list is an error, because an empty one would forget what the
    /// owner took back.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        Self::with_shipped(path, SHIPPED_KEY.and_then(bytes))
    }

    /// [`Trust::open`] with another key in place of the built-in one.
    pub fn with_shipped(path: &Path, shipped: Option<[u8; 32]>) -> std::io::Result<Self> {
        let written: Written = match std::fs::read(path) {
            Ok(text) => serde_json::from_slice(&text)?,
            Err(error) if error.kind() == ErrorKind::NotFound => Written::default(),
            Err(error) => return Err(error),
        };
        let texts = written
            .keys
            .iter()
            .map(|key| &key.public_key)
            .chain(written.logs.values())
            .chain(&written.revoked_bundles);
        for text in texts {
            bytes(text).ok_or_else(|| invalid("the list of trusted keys is damaged"))?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            shipped,
            written,
        })
    }

    fn save(&self) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(&self.written)?;
        crate::write_private(&self.path, &text)
    }

    /// Keys that the owner added.
    pub fn keys(&self) -> &[KnownKey] {
        &self.written.keys
    }

    /// Trusts a key, or gives trust back to a revoked one.
    pub fn add(&mut self, public_key: &str, publisher: &str) -> std::io::Result<()> {
        let key = bytes(public_key).ok_or_else(|| invalid("a key has 64 hexadecimal digits"))?;
        let publisher = publisher.trim();
        if publisher.is_empty() || publisher.chars().count() > 80 {
            return Err(invalid("name the publisher in 1 to 80 characters"));
        }
        if publisher.eq_ignore_ascii_case(SHIPPED_PUBLISHER) {
            return Err(invalid("this name belongs to the packs of the program"));
        }
        let public_key = Checksum(key).to_string();
        self.written
            .keys
            .retain(|known| known.public_key != public_key);
        self.written.keys.push(KnownKey {
            public_key,
            publisher: publisher.into(),
            revoked: false,
            needs_log: false,
        });
        self.save()
    }

    /// Takes trust away from a key. It stays in the list, so its packs stop as well.
    pub fn revoke(&mut self, public_key: &str) -> std::io::Result<bool> {
        let Some(key) = self
            .written
            .keys
            .iter_mut()
            .find(|key| key.public_key.eq_ignore_ascii_case(public_key.trim()))
        else {
            return Ok(false);
        };
        key.revoked = true;
        self.save()?;
        Ok(true)
    }

    /// Takes back one bundle while its key stays good.
    pub fn revoke_bundle(&mut self, digest: &Checksum) -> std::io::Result<()> {
        let digest = digest.to_string();
        if !self.written.revoked_bundles.contains(&digest) {
            self.written.revoked_bundles.push(digest);
            self.save()?;
        }
        Ok(())
    }
}

impl KeyRing for Trust {
    fn find(&self, id: &Checksum) -> Option<TrustedKey> {
        let trusted = |public_key: [u8; 32], publisher: &str| TrustedKey {
            public_key,
            publisher: publisher.into(),
            kinds: vec![BundleKind::Pack, BundleKind::Skill],
            revoked: false,
            needs_log: false,
        };
        let owned = self.written.keys.iter().find_map(|known| {
            let key = bytes(&known.public_key).filter(|key| key_id(key) == *id)?;
            Some(TrustedKey {
                revoked: known.revoked,
                needs_log: known.needs_log,
                ..trusted(key, &known.publisher)
            })
        });
        let shipped = self.shipped.filter(|key| key_id(key) == *id);
        owned.or_else(|| shipped.map(|key| trusted(key, SHIPPED_PUBLISHER)))
    }

    fn log(&self, origin: &str) -> Option<[u8; 32]> {
        self.written.logs.get(origin).and_then(|key| bytes(key))
    }

    fn is_revoked_bundle(&self, digest: &Checksum) -> bool {
        let digest = digest.to_string();
        self.written.revoked_bundles.contains(&digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_keys_stay_known() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("trust.json");
        let (shipped, other) = ([1; 32], [2; 32]);
        let mut trust = Trust::with_shipped(&path, Some(shipped))?;
        let hex = Checksum(other).to_string();
        trust.add(&hex.to_uppercase(), "Someone")?;
        assert!(trust.add(&hex, "lattice ai").is_err());
        assert!(trust.add("12", "Short").is_err());
        assert!(trust.revoke(&hex)?);
        trust.revoke_bundle(&Checksum([3; 32]))?;

        let trust = Trust::with_shipped(&path, Some(shipped))?;
        let publisher = |key| {
            trust
                .find(&key_id(key))
                .map(|key| (key.publisher, key.revoked))
        };
        assert_eq!(publisher(&shipped), Some((SHIPPED_PUBLISHER.into(), false)));
        assert_eq!(publisher(&other), Some(("Someone".into(), true)));
        assert_eq!(publisher(&[9; 32]), None);
        assert!(trust.is_revoked_bundle(&Checksum([3; 32])));

        std::fs::write(
            &path,
            r#"{"keys": [{"public_key": "zz", "publisher": "x"}]}"#,
        )?;
        assert!(Trust::with_shipped(&path, None).is_err());
        Ok(())
    }
}
