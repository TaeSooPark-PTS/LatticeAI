use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zeroize::Zeroizing;

use super::{DeviceKey, Keystore};
use crate::VaultError;

const BUS: &str = "org.freedesktop.secrets";
const ROOT: &str = "/org/freedesktop/secrets";
const COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";

type Secret<'a> = (ObjectPath<'a>, Vec<u8>, Vec<u8>, String);
type OwnedSecret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// GNOME Keyring, KWallet or another Secret Service in the login session.
pub(super) struct SecretService;

fn failed(error: impl std::fmt::Display) -> VaultError {
    VaultError::Keystore(format!("Secret Service: {error}"))
}

/// The blocking D-Bus calls start a runtime of their own, which a runtime thread may not do.
fn apart<T: Send>(work: impl FnOnce() -> Result<T, VaultError> + Send) -> Result<T, VaultError> {
    std::thread::scope(|scope| {
        scope
            .spawn(work)
            .join()
            .unwrap_or_else(|_| Err(failed("the call stopped")))
    })
}

struct Session {
    bus: Connection,
    path: OwnedObjectPath,
}

impl Session {
    fn open() -> Result<Self, VaultError> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && std::env::var_os("XDG_RUNTIME_DIR").is_none()
        {
            return Err(VaultError::Unsupported(
                "there is no login session with a Secret Service".into(),
            ));
        }
        let bus = Connection::session().map_err(failed)?;
        let (_, path): (OwnedValue, OwnedObjectPath) = bus
            .call_method(
                Some(BUS),
                ROOT,
                Some(SERVICE),
                "OpenSession",
                &("plain", Value::from("")),
            )
            .and_then(|reply| reply.body().deserialize())
            .map_err(failed)?;
        Ok(Self { bus, path })
    }

    fn find(&self, label: &str) -> Result<Option<OwnedObjectPath>, VaultError> {
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = self
            .bus
            .call_method(
                Some(BUS),
                ROOT,
                Some(SERVICE),
                "SearchItems",
                &(attributes(label)),
            )
            .and_then(|reply| reply.body().deserialize())
            .map_err(failed)?;
        if let Some(found) = unlocked.into_iter().next() {
            return Ok(Some(found));
        }
        if locked.is_empty() {
            return Ok(None);
        }
        Err(VaultError::Keystore("the login keyring is locked".into()))
    }
}

fn attributes(label: &str) -> HashMap<&'static str, String> {
    HashMap::from([
        ("application", "ai.lattice.ltcai".to_string()),
        ("vault", label.to_string()),
    ])
}

impl DeviceKey for SecretService {
    fn keystore(&self) -> Keystore {
        Keystore::SystemKeystore
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        apart(|| {
            let session = Session::open()?;
            let attributes = attributes(label);
            let properties = HashMap::from([
                (
                    "org.freedesktop.Secret.Item.Label",
                    Value::from("Lattice AI data key"),
                ),
                (
                    "org.freedesktop.Secret.Item.Attributes",
                    Value::from(attributes),
                ),
            ]);
            let sealed: Secret<'_> = (
                session.path.as_ref(),
                Vec::new(),
                secret.to_vec(),
                "application/octet-stream".into(),
            );
            let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = session
                .bus
                .call_method(
                    Some(BUS),
                    COLLECTION,
                    Some(COLLECTION_INTERFACE),
                    "CreateItem",
                    &(properties, sealed, true),
                )
                .and_then(|reply| reply.body().deserialize())
                .map_err(failed)?;
            if item.as_str() == "/" {
                return Err(failed(format!("the keyring asks first ({prompt})")));
            }
            Ok(Vec::new())
        })
    }

    fn unwrap(&self, label: &str, _wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        apart(|| {
            let session = Session::open()?;
            let item = session
                .find(label)?
                .ok_or_else(|| VaultError::Keystore("the key is not in the keyring".into()))?;
            let (secret,): (OwnedSecret,) = session
                .bus
                .call_method(
                    Some(BUS),
                    item.as_ref(),
                    Some(ITEM),
                    "GetSecret",
                    &(session.path.as_ref()),
                )
                .and_then(|reply| reply.body().deserialize())
                .map_err(failed)?;
            Ok(Zeroizing::new(secret.2))
        })
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        apart(|| {
            let session = match Session::open() {
                Ok(session) => session,
                Err(VaultError::Unsupported(_)) => return Ok(()),
                Err(error) => return Err(error),
            };
            if let Some(item) = session.find(label)? {
                session
                    .bus
                    .call_method(Some(BUS), item.as_ref(), Some(ITEM), "Delete", &())
                    .map_err(failed)?;
            }
            Ok(())
        })
    }
}
