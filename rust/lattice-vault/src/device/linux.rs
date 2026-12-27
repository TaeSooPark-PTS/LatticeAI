use std::collections::BTreeMap;
use std::future::Future;

use zbus::{Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Variant};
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

/// The D-Bus calls wait in a runtime of their own, which a runtime thread may not do. The
/// connection ends with it.
fn apart<T: Send, F: Future<Output = Result<T, VaultError>>>(
    work: impl FnOnce() -> F + Send,
) -> Result<T, VaultError> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(failed)?
                    .block_on(work())
            })
            .join()
            .unwrap_or_else(|_| Err(failed("the call stopped")))
    })
}

struct Session {
    bus: Connection,
    path: OwnedObjectPath,
}

impl Session {
    async fn open() -> Result<Self, VaultError> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && std::env::var_os("XDG_RUNTIME_DIR").is_none()
        {
            return Err(VaultError::Unsupported(
                "there is no login session with a Secret Service".into(),
            ));
        }
        let bus = Connection::session().await.map_err(failed)?;
        let (_, path): (OwnedVariant, OwnedObjectPath) = bus
            .call_method(
                Some(BUS),
                ROOT,
                Some(SERVICE),
                "OpenSession",
                &("plain", Variant::from("")),
            )
            .await
            .and_then(|reply| reply.body().deserialize())
            .map_err(failed)?;
        Ok(Self { bus, path })
    }

    async fn find(&self, label: &str) -> Result<Option<OwnedObjectPath>, VaultError> {
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = self
            .bus
            .call_method(
                Some(BUS),
                ROOT,
                Some(SERVICE),
                "SearchItems",
                &attributes(label),
            )
            .await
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

fn attributes(label: &str) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("application", "ai.lattice.ltcai".to_string()),
        ("vault", label.to_string()),
    ])
}

/// What `CreateItem` gets: the names of the item, its secret, and that it replaces an older one.
fn item<'a>(
    session: &'a OwnedObjectPath,
    label: &str,
    secret: &[u8],
) -> (BTreeMap<&'static str, Variant<'a>>, Secret<'a>, bool) {
    let names = BTreeMap::from([
        (
            "org.freedesktop.Secret.Item.Attributes",
            Variant::from(attributes(label)),
        ),
        (
            "org.freedesktop.Secret.Item.Label",
            Variant::from("Lattice AI data key"),
        ),
    ]);
    let sealed = (
        session.as_ref(),
        Vec::new(),
        secret.to_vec(),
        "application/octet-stream".into(),
    );
    (names, sealed, true)
}

impl DeviceKey for SecretService {
    fn keystore(&self) -> Keystore {
        Keystore::SystemKeystore
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        apart(|| async {
            let session = Session::open().await?;
            let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = session
                .bus
                .call_method(
                    Some(BUS),
                    COLLECTION,
                    Some(COLLECTION_INTERFACE),
                    "CreateItem",
                    &item(&session.path, label, secret),
                )
                .await
                .and_then(|reply| reply.body().deserialize())
                .map_err(failed)?;
            if item.as_str() == "/" {
                return Err(failed(format!("the keyring asks first ({prompt})")));
            }
            Ok(Vec::new())
        })
    }

    fn unwrap(&self, label: &str, _wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        apart(|| async {
            let session = Session::open().await?;
            let item = session
                .find(label)
                .await?
                .ok_or_else(|| VaultError::Keystore("the key is not in the keyring".into()))?;
            let (secret,): (OwnedSecret,) = session
                .bus
                .call_method(
                    Some(BUS),
                    item.as_ref(),
                    Some(ITEM),
                    "GetSecret",
                    &session.path.as_ref(),
                )
                .await
                .and_then(|reply| reply.body().deserialize())
                .map_err(failed)?;
            Ok(Zeroizing::new(secret.2))
        })
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        apart(|| async {
            let session = match Session::open().await {
                Ok(session) => session,
                Err(VaultError::Unsupported(_)) => return Ok(()),
                Err(error) => return Err(error),
            };
            if let Some(item) = session.find(label).await? {
                session
                    .bus
                    .call_method(Some(BUS), item.as_ref(), Some(ITEM), "Delete", &())
                    .await
                    .map_err(failed)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::*;

    fn sent<B: serde::Serialize + zbus::DynamicType>(body: &B) -> (String, String) {
        let message = zbus::Message::method_call("/", "Any").build(body).unwrap();
        let body = message.body();
        let bytes: Vec<String> = body
            .data()
            .bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        (body.signature().to_string(), bytes.concat())
    }

    /// The expected bytes come from zbus 5.19, which versions before 16.1.1 used.
    #[test]
    fn the_keyring_gets_the_same_bytes_as_before() {
        let session = OwnedObjectPath::try_from("/org/freedesktop/secrets/session/s1").unwrap();
        assert_eq!(
            sent(&item(&session, "금고 1", b"key")),
            (
                "(a{sv}(oayays)b)".to_string(),
                concat!(
                    "c400000000000000260000006f72672e667265656465736b746f702e5365637265742e4974656d2e",
                    "417474726962757465730005617b73737d000000410000000b0000006170706c69636174696f6e00",
                    "1000000061692e6c6174746963652e6c7463616900000000050000007661756c7400000008000000",
                    "eab888eab3a020310000000000000000210000006f72672e667265656465736b746f702e53656372",
                    "65742e4974656d2e4c6162656c00017300000000130000004c617474696365204149206461746120",
                    "6b65790000000000230000002f6f72672f667265656465736b746f702f736563726574732f736573",
                    "73696f6e2f73310000000000030000006b657900180000006170706c69636174696f6e2f6f637465",
                    "742d73747265616d0000000001000000",
                )
                .to_string()
            )
        );
        assert_eq!(
            sent(&attributes("금고 1")),
            (
                "a{ss}".to_string(),
                concat!(
                    "41000000000000000b0000006170706c69636174696f6e001000000061692e6c6174746963652e6c",
                    "7463616900000000050000007661756c7400000008000000eab888eab3a0203100",
                )
                .to_string()
            )
        );
    }

    fn tool(arguments: &[&str], label: &str, input: &str) -> (bool, String) {
        let mut child = Command::new("secret-tool")
            .args(arguments)
            .args(["application", "ai.lattice.ltcai", "vault", label])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut words = child.stdin.take().unwrap();
        words.write_all(input.as_bytes()).unwrap();
        drop(words);
        let output = child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    /// Needs an unlocked keyring in the session: `scripts/linux_desktops.sh keyring`.
    #[test]
    #[ignore]
    fn a_real_keyring_shares_its_keys_with_other_programs() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let keyring = SecretService;
            assert!(keyring.unwrap("ours", &[]).is_err());
            let wrapped = keyring.wrap("ours", b"first").unwrap();
            assert_eq!(*keyring.unwrap("ours", &wrapped).unwrap(), b"first");
            keyring.wrap("ours", b"second").unwrap();
            assert_eq!(tool(&["lookup"], "ours", ""), (true, "second".into()));

            assert!(tool(&["store", "--label=Lattice AI"], "theirs", "third").0);
            assert_eq!(*keyring.unwrap("theirs", &[]).unwrap(), b"third");

            for label in ["ours", "theirs"] {
                keyring.forget(label).unwrap();
                keyring.forget(label).unwrap();
                assert!(!tool(&["lookup"], label, "").0);
            }
        });
    }
}
