//! Passwords and keys that the owner keeps for a pack. The pack names one and never sees it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lattice_base::runtime::{lock, sha256_hex};
use lattice_egress::header::{HeaderName, AUTHORIZATION};
use lattice_egress::Url;
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretValue};
use lattice_harness_api::HarnessError;
use lattice_ipc::KeychainSecretStore;
use lattice_packs::services::Caller;
use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::gateway::devices::settings::{keychain_wanted, write_private};

const LIST: &str = "sign-ins.json";
const SECRETS: &str = "sign-in-secrets.json";
const SERVICE: &str = "ai.lattice.pack";
const ROLE: ProcessRole = ProcessRole::ModelBackend;
const MOST: usize = 50;
const MOST_ADDRESSES: usize = 4;
const LONGEST: usize = 200;
const SHORTEST_SECRET: usize = 8;
const LONGEST_SECRET: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// For mail and brokers.
    Password { user: String },
    /// For web services. Without a header the key goes out as a bearer token.
    Key {
        #[serde(default)]
        header: String,
    },
}

/// A sign-in without its secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    pub name: String,
    #[serde(flatten)]
    pub kind: Kind,
    /// Where it may be used: `host:port`, or the web address of a service.
    pub addresses: Vec<String>,
}

/// A sign-in as the owner enters it.
#[derive(Deserialize)]
pub struct NewSignIn {
    #[serde(flatten)]
    pub sign_in: SignIn,
    pub secret: String,
}

/// What a connection needs to sign in.
pub enum Entry {
    Password {
        user: String,
        password: String,
    },
    Key {
        header: HeaderName,
        prefix: &'static str,
        value: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    owner: String,
    pack: String,
    #[serde(flatten)]
    sign_in: SignIn,
}

/// Sign-ins of this installation. The list is a file, and the secrets are in the keychain of the
/// system when there is one.
#[derive(Debug)]
pub struct SignIns {
    folder: PathBuf,
    keychain: bool,
    changing: Mutex<()>,
}

fn io(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

fn read<T: serde::de::DeserializeOwned + Default>(path: &Path) -> PackResult<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(io(error)),
    }
}

fn write<T: Serialize>(path: &Path, value: &T) -> PackResult<()> {
    write_private(path, &serde_json::to_vec(value).map_err(io)?).map_err(io)
}

/// The part of an address that decides who gets a secret.
fn place(address: &str) -> Option<String> {
    if address.contains("://") {
        return Some(web(address)?.origin().ascii_serialization());
    }
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    let url = Url::parse(&format!("https://{host}/")).ok()?;
    let bare = url.path() == "/" && url.username().is_empty() && url.port().is_none();
    bare.then(|| format!("{}:{port}", url.host_str().unwrap_or_default()))
}

/// The address of a WebSocket or web service as the connection is opened.
pub fn web(address: &str) -> Option<Url> {
    let (scheme, rest) = address.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        _ => return None,
    };
    let url = Url::parse(&format!("{scheme}://{rest}")).ok()?;
    (url.host_str().is_some() && url.username().is_empty() && url.password().is_none())
        .then_some(url)
}

impl NewSignIn {
    fn checked(mut self) -> PackResult<Self> {
        let good = |text: &str| {
            !text.trim().is_empty() && text.len() <= LONGEST && !text.contains(char::is_control)
        };
        self.sign_in.name = self.sign_in.name.trim().to_owned();
        if !good(&self.sign_in.name) {
            return Err(PackError::invalid("give the sign-in a name").at("/name"));
        }
        match &mut self.sign_in.kind {
            Kind::Password { user } if !good(user) => {
                return Err(PackError::invalid("give the user name").at("/user"));
            }
            Kind::Password { .. } => {}
            Kind::Key { header } => {
                *header = header.trim().to_ascii_lowercase();
                if !header.is_empty() && header.parse::<HeaderName>().is_err() {
                    return Err(PackError::invalid("this is not a header name").at("/header"));
                }
            }
        }
        if !(SHORTEST_SECRET..=LONGEST_SECRET).contains(&self.secret.len())
            || self.secret.contains(char::is_control)
        {
            return Err(
                PackError::invalid("the password or key needs at least eight characters")
                    .at("/secret"),
            );
        }
        let wants_web = matches!(self.sign_in.kind, Kind::Key { .. });
        let addresses = &mut self.sign_in.addresses;
        let count = addresses.len();
        *addresses = addresses
            .iter()
            .filter(|address| address.contains("://") == wants_web)
            .filter_map(|address| place(address.trim()))
            .collect();
        if addresses.is_empty() || addresses.len() != count || count > MOST_ADDRESSES {
            return Err(PackError::invalid(if wants_web {
                "give up to four web addresses such as https://api.example.com"
            } else {
                "give up to four addresses as host:port"
            })
            .at("/addresses"));
        }
        Ok(self)
    }
}

impl SignIns {
    pub fn open(folder: &Path) -> Self {
        Self {
            keychain: keychain_wanted() && !folder.join(SECRETS).exists(),
            folder: folder.to_path_buf(),
            changing: Mutex::default(),
        }
    }

    /// Where the secrets are, for the owner to read.
    pub fn place(&self) -> &'static str {
        if self.keychain {
            "keychain"
        } else {
            "file"
        }
    }

    fn all(&self) -> PackResult<Vec<Kept>> {
        read(&self.folder.join(LIST))
    }

    pub fn list(&self, caller: &Caller, pack: &str) -> PackResult<Vec<SignIn>> {
        let mine = self.all()?.into_iter();
        Ok(mine
            .filter(|kept| kept.owner == caller.user && kept.pack == pack)
            .map(|kept| kept.sign_in)
            .collect())
    }

    fn account(&self, user: &str, pack: &str, name: &str) -> String {
        sha256_hex(&[&self.folder.to_string_lossy(), user, pack, name])
    }

    fn entry(account: &str) -> SecretRef {
        SecretRef {
            service: SERVICE.into(),
            account: account.into(),
        }
    }

    fn store(&self) -> KeychainSecretStore {
        KeychainSecretStore::for_data_dir(&self.folder)
    }

    fn put_secret(&self, account: &str, secret: &str) -> PackResult<()> {
        if self.keychain {
            let value = SecretValue::new(secret);
            let kept = self
                .store()
                .put_blocking(ROLE, &Self::entry(account), &value);
            return kept.map_err(io);
        }
        let path = self.folder.join(SECRETS);
        let mut secrets: BTreeMap<String, String> = read(&path)?;
        secrets.insert(account.into(), secret.into());
        write(&path, &secrets)
    }

    fn secret(&self, account: &str) -> PackResult<String> {
        let missing = || PackError::new(ErrorCode::NotFound, "the stored password is gone");
        if self.keychain {
            return match self.store().get_blocking(ROLE, &Self::entry(account)) {
                Ok(value) => Ok(value.expose().to_owned()),
                Err(HarnessError::NotFound { .. }) => Err(missing()),
                Err(error) => Err(io(error)),
            };
        }
        let secrets: BTreeMap<String, String> = read(&self.folder.join(SECRETS))?;
        secrets.get(account).cloned().ok_or_else(missing)
    }

    fn drop_secret(&self, account: &str) -> PackResult<()> {
        if self.keychain {
            return match self.store().delete_blocking(ROLE, &Self::entry(account)) {
                Ok(()) | Err(HarnessError::NotFound { .. }) => Ok(()),
                Err(error) => Err(io(error)),
            };
        }
        let path = self.folder.join(SECRETS);
        let mut secrets: BTreeMap<String, String> = read(&path)?;
        if secrets.remove(account).is_some() {
            write(&path, &secrets)?;
        }
        Ok(())
    }

    /// Keeps a sign-in in place of an earlier one of the same name.
    pub fn put(&self, caller: &Caller, pack: &str, new: NewSignIn) -> PackResult<()> {
        let NewSignIn { sign_in, secret } = new.checked()?;
        let _changing = lock(&self.changing);
        let mut all = self.all()?;
        all.retain(|kept| {
            kept.owner != caller.user || kept.pack != pack || kept.sign_in.name != sign_in.name
        });
        let mine = all.iter().filter(|kept| kept.owner == caller.user);
        if mine.count() >= MOST {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "remove a sign-in first",
            ));
        }
        self.put_secret(&self.account(&caller.user, pack, &sign_in.name), &secret)?;
        all.push(Kept {
            owner: caller.user.clone(),
            pack: pack.into(),
            sign_in,
        });
        write(&self.folder.join(LIST), &all)
    }

    pub fn remove(&self, caller: &Caller, pack: &str, name: &str) -> PackResult<()> {
        let gone = self.drop_where(|kept| {
            kept.owner == caller.user && kept.pack == pack && kept.sign_in.name == name
        })?;
        if gone == 0 {
            return Err(PackError::new(ErrorCode::NotFound, "no such sign-in"));
        }
        Ok(())
    }

    /// Forgets every sign-in of a pack that is removed.
    pub fn forget(&self, pack: &str) -> PackResult<()> {
        self.drop_where(|kept| kept.pack == pack).map(|_| ())
    }

    fn drop_where(&self, gone: impl Fn(&Kept) -> bool) -> PackResult<usize> {
        let _changing = lock(&self.changing);
        let (gone, left): (Vec<Kept>, Vec<Kept>) = self.all()?.into_iter().partition(gone);
        for kept in &gone {
            self.drop_secret(&self.account(&kept.owner, &kept.pack, &kept.sign_in.name))?;
        }
        if !gone.is_empty() {
            write(&self.folder.join(LIST), &left)?;
        }
        Ok(gone.len())
    }

    /// The secret behind a name, for an address that the owner named for it.
    pub fn find(
        &self,
        caller: &Caller,
        pack: &str,
        name: &str,
        address: &str,
    ) -> PackResult<Entry> {
        let known = self.list(caller, pack)?;
        let known = known.into_iter().find(|kept| kept.name == name);
        let known = known.ok_or_else(|| {
            PackError::new(
                ErrorCode::NotFound,
                format!("store the sign-in `{name}` for this pack first"),
            )
        })?;
        let wanted = place(address);
        if !known
            .addresses
            .iter()
            .any(|address| Some(address) == wanted.as_ref())
        {
            return Err(PackError::denied(format!(
                "the sign-in `{name}` is not for this address"
            )));
        }
        let secret = self.secret(&self.account(&caller.user, pack, name))?;
        Ok(match known.kind {
            Kind::Password { user } => Entry::Password {
                user,
                password: secret,
            },
            Kind::Key { header } if header.is_empty() || header == AUTHORIZATION.as_str() => {
                Entry::Key {
                    header: AUTHORIZATION,
                    prefix: "Bearer ",
                    value: secret,
                }
            }
            Kind::Key { header } => Entry::Key {
                header: header
                    .parse()
                    .map_err(|_| PackError::internal("the header name is damaged"))?,
                prefix: "",
                value: secret,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(user: &str) -> Caller {
        Caller {
            user: user.into(),
            workspace: "personal".into(),
        }
    }

    fn new(name: &str, kind: Kind, address: &str, secret: &str) -> NewSignIn {
        NewSignIn {
            sign_in: SignIn {
                name: name.into(),
                kind,
                addresses: vec![address.into()],
            },
            secret: secret.into(),
        }
    }

    fn password() -> Kind {
        Kind::Password { user: "me".into() }
    }

    fn key(header: &str) -> Kind {
        Kind::Key {
            header: header.into(),
        }
    }

    #[test]
    fn a_sign_in_works_for_its_owner_pack_and_address_only() {
        let folder = tempfile::tempdir().unwrap();
        let store = SignIns::open(folder.path());
        assert_eq!(store.place(), "file");
        let me = caller("me@example.com");
        let mail = new("work", password(), "IMAP.example.com:993", "open sesame");
        store.put(&me, "local-mail", mail).unwrap();
        let found = |caller: &Caller, pack: &str, address: &str| {
            store.find(caller, pack, "work", address).is_ok()
        };
        assert!(found(&me, "local-mail", "imap.example.com:993"));
        assert!(!found(&me, "local-mail", "imap.example.com:143"));
        assert!(!found(&me, "local-mail", "https://imap.example.com:993"));
        assert!(!found(&me, "hw-mqtt", "imap.example.com:993"));
        assert!(!found(&caller("you"), "local-mail", "imap.example.com:993"));
        let list = std::fs::read_to_string(folder.path().join(LIST)).unwrap();
        assert!(!list.contains("sesame"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.path().join(SECRETS)).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }
        assert!(store.remove(&caller("you"), "local-mail", "work").is_err());
        store.remove(&me, "local-mail", "work").unwrap();
        assert!(!found(&me, "local-mail", "imap.example.com:993"));
        let secrets = std::fs::read_to_string(folder.path().join(SECRETS)).unwrap();
        assert_eq!(secrets, "{}");
    }

    #[test]
    fn keys_go_out_in_the_header_that_the_service_expects() {
        let folder = tempfile::tempdir().unwrap();
        let store = SignIns::open(folder.path());
        let me = caller("me");
        for (header, expected) in [("", "Bearer "), ("X-Goog-Api-Key", "")] {
            let new = new(
                "live",
                key(header),
                "wss://api.example.com/v1",
                "key-123456",
            );
            store.put(&me, "cloud-live", new).unwrap();
            let entry = store
                .find(&me, "cloud-live", "live", "https://api.example.com/other")
                .unwrap();
            assert!(matches!(entry, Entry::Key { prefix, .. } if prefix == expected));
        }
        assert_eq!(store.list(&me, "cloud-live").unwrap().len(), 1);
        store.forget("cloud-live").unwrap();
        assert!(store.list(&me, "cloud-live").unwrap().is_empty());
    }

    #[test]
    fn what_cannot_work_is_refused_with_the_field() {
        let folder = tempfile::tempdir().unwrap();
        let store = SignIns::open(folder.path());
        for (new, field) in [
            (
                new(" ", password(), "a.example:993", "open sesame"),
                "/name",
            ),
            (new("a", password(), "a.example:993", "short"), "/secret"),
            (
                new("a", password(), "a.example", "open sesame"),
                "/addresses",
            ),
            (
                new("a", password(), "https://a.example", "open sesame"),
                "/addresses",
            ),
            (
                new("a", password(), "me@a.example:993", "open sesame"),
                "/addresses",
            ),
            (
                new("a", key("no header"), "https://a.example", "open sesame"),
                "/header",
            ),
            (
                new("a", key(""), "a.example:443", "open sesame"),
                "/addresses",
            ),
        ] {
            let error = store.put(&caller("me"), "pack", new).unwrap_err();
            assert_eq!(error.field.as_deref(), Some(field));
        }
    }
}
