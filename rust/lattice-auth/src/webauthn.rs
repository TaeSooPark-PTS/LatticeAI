//! Checks what a security key or a passkey signed: registering one, and approving with one.
//!
//! The rules are those of W3C Web Authentication, level 3, sections 7.1 and 7.2. Nothing is asked
//! about the maker of a key, so an attestation is neither required nor read.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ciborium::value::Value as Cbor;
use ring::signature::{self, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const HAS_CREDENTIAL: u8 = 0x40;

const ES256: i128 = -7;
const EDDSA: i128 = -8;
const RS256: i128 = -257;

/// The kinds of keys that can be checked, the preferred one first.
pub const ALGORITHMS: [i64; 3] = [ES256 as i64, EDDSA as i64, RS256 as i64];

const LARGEST_PART: usize = 64 * 1024;

/// Why an answer of a security key does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebauthnError {
    Unreadable(&'static str),
    OtherChallenge,
    OtherSite,
    NotVerified,
    UnsupportedKey,
    WrongSignature,
    Cloned,
}

impl std::fmt::Display for WebauthnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreadable(part) => {
                return write!(f, "the answer of the security key cannot be read: {part}")
            }
            Self::OtherChallenge => "the answer belongs to another question",
            Self::OtherSite => "the answer was made for another site",
            Self::NotVerified => "the security key did not check who is using it",
            Self::UnsupportedKey => "this kind of security key is not supported",
            Self::WrongSignature => "the signature does not match",
            Self::Cloned => "the security key may have been copied: its counter went back",
        })
    }
}

impl std::error::Error for WebauthnError {}

type Checked<T> = Result<T, WebauthnError>;

/// What an answer has to be made for.
#[derive(Clone, Copy, Debug)]
pub struct Expected<'a> {
    pub challenge: &'a [u8],
    /// The address of the page, such as `http://localhost:4825`.
    pub origin: &'a str,
    /// The name the key is bound to, such as `localhost`.
    pub rp_id: &'a str,
}

/// A security key that was just made for this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registered {
    /// The name of the key, in base64url.
    pub id: String,
    /// The public key as the security key gave it, in COSE form.
    pub public_key: Vec<u8>,
    pub counter: u32,
}

/// What a browser returns when a key approves something. Every part is base64url.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub id: String,
    pub client_data: String,
    pub authenticator_data: String,
    pub signature: String,
}

fn decode(text: &str, part: &'static str) -> Checked<Vec<u8>> {
    if text.len() > LARGEST_PART {
        return Err(WebauthnError::Unreadable(part));
    }
    URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|_| WebauthnError::Unreadable(part))
}

#[derive(Deserialize)]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: bool,
}

fn check_client_data(raw: &[u8], kind: &str, expected: &Expected<'_>) -> Checked<()> {
    let data: ClientData =
        serde_json::from_slice(raw).map_err(|_| WebauthnError::Unreadable("client data"))?;
    let challenge = decode(&data.challenge, "challenge")?;
    if data.kind != kind || challenge != expected.challenge {
        return Err(WebauthnError::OtherChallenge);
    }
    if data.origin != expected.origin || data.cross_origin {
        return Err(WebauthnError::OtherSite);
    }
    Ok(())
}

/// The fixed start of what an authenticator says about itself.
struct AuthenticatorData<'a> {
    counter: u32,
    rest: &'a [u8],
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Checked<&'a [u8]> {
    let (taken, rest) = bytes
        .split_at_checked(count)
        .ok_or(WebauthnError::Unreadable("authenticator data"))?;
    *bytes = rest;
    Ok(taken)
}

fn check_authenticator_data<'a>(
    mut raw: &'a [u8],
    expected: &Expected<'_>,
    extra: u8,
) -> Checked<AuthenticatorData<'a>> {
    if take(&mut raw, 32)? != Sha256::digest(expected.rp_id.as_bytes()).as_slice() {
        return Err(WebauthnError::OtherSite);
    }
    let flags = take(&mut raw, 1)?[0];
    let mut counter = [0; 4];
    counter.copy_from_slice(take(&mut raw, 4)?);
    if flags & (USER_PRESENT | USER_VERIFIED) != USER_PRESENT | USER_VERIFIED {
        return Err(WebauthnError::NotVerified);
    }
    if flags & extra != extra {
        return Err(WebauthnError::Unreadable("authenticator data"));
    }
    Ok(AuthenticatorData {
        counter: u32::from_be_bytes(counter),
        rest: raw,
    })
}

fn entry(map: &Cbor, key: i128) -> Option<&Cbor> {
    map.as_map()?
        .iter()
        .find(|(name, _)| name.as_integer().map(i128::from) == Some(key))
        .map(|(_, value)| value)
}

fn number(map: &Cbor, key: i128) -> Option<i128> {
    entry(map, key)?.as_integer().map(i128::from)
}

fn bytes(map: &Cbor, key: i128) -> Checked<&[u8]> {
    entry(map, key)
        .and_then(Cbor::as_bytes)
        .map(Vec::as_slice)
        .ok_or(WebauthnError::Unreadable("public key"))
}

enum PublicKey {
    Es256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rs256 { n: Vec<u8>, e: Vec<u8> },
}

impl PublicKey {
    fn from_cose(cose: &[u8]) -> Checked<Self> {
        let key: Cbor =
            ciborium::from_reader(cose).map_err(|_| WebauthnError::Unreadable("public key"))?;
        match (number(&key, 1), number(&key, 3), number(&key, -1)) {
            (Some(2), Some(ES256), Some(1)) => {
                let (x, y) = (bytes(&key, -2)?, bytes(&key, -3)?);
                if x.len() != 32 || y.len() != 32 {
                    return Err(WebauthnError::Unreadable("public key"));
                }
                Ok(Self::Es256([&[4], x, y].concat()))
            }
            (Some(1), Some(EDDSA), Some(6)) => Ok(Self::Ed25519(bytes(&key, -2)?.to_vec())),
            (Some(3), Some(RS256), _) => Ok(Self::Rs256 {
                n: bytes(&key, -1)?.to_vec(),
                e: bytes(&key, -2)?.to_vec(),
            }),
            _ => Err(WebauthnError::UnsupportedKey),
        }
    }

    fn check(&self, message: &[u8], signed: &[u8]) -> Checked<()> {
        let outcome = match self {
            Self::Es256(point) => UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point)
                .verify(message, signed),
            Self::Ed25519(key) => {
                UnparsedPublicKey::new(&signature::ED25519, key).verify(message, signed)
            }
            Self::Rs256 { n, e } => signature::RsaPublicKeyComponents { n, e }.verify(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                message,
                signed,
            ),
        };
        outcome.map_err(|_| WebauthnError::WrongSignature)
    }
}

/// Reads the answer of a browser that just made a key. Both parts are base64url.
pub fn register(
    client_data: &str,
    attestation: &str,
    expected: &Expected<'_>,
) -> Checked<Registered> {
    let client_data = decode(client_data, "client data")?;
    check_client_data(&client_data, "webauthn.create", expected)?;
    let attestation = decode(attestation, "attestation")?;
    let attestation: Cbor = ciborium::from_reader(attestation.as_slice())
        .map_err(|_| WebauthnError::Unreadable("attestation"))?;
    let raw = attestation
        .as_map()
        .and_then(|map| {
            map.iter()
                .find(|(name, _)| name.as_text() == Some("authData"))
        })
        .and_then(|(_, value)| value.as_bytes())
        .ok_or(WebauthnError::Unreadable("attestation"))?;
    let data = check_authenticator_data(raw, expected, HAS_CREDENTIAL)?;
    let mut rest = data.rest;
    take(&mut rest, 16)?;
    let length = take(&mut rest, 2)?;
    let id = take(
        &mut rest,
        usize::from(u16::from_be_bytes([length[0], length[1]])),
    )?;
    let mut after = rest;
    let _: Cbor =
        ciborium::from_reader(&mut after).map_err(|_| WebauthnError::Unreadable("public key"))?;
    let public_key = rest[..rest.len() - after.len()].to_vec();
    PublicKey::from_cose(&public_key)?;
    Ok(Registered {
        id: URL_SAFE_NO_PAD.encode(id),
        public_key,
        counter: data.counter,
    })
}

/// Checks that the key with `public_key` approved `expected`, and returns its new counter.
pub fn verify(
    assertion: &Assertion,
    expected: &Expected<'_>,
    public_key: &[u8],
    counter: u32,
) -> Checked<u32> {
    let client_data = decode(&assertion.client_data, "client data")?;
    check_client_data(&client_data, "webauthn.get", expected)?;
    let mut message = decode(&assertion.authenticator_data, "authenticator data")?;
    let new_counter = check_authenticator_data(&message, expected, 0)?.counter;
    message.extend_from_slice(&Sha256::digest(&client_data));
    let signed = decode(&assertion.signature, "signature")?;
    PublicKey::from_cose(public_key)?.check(&message, &signed)?;
    if (new_counter != 0 || counter != 0) && new_counter <= counter {
        return Err(WebauthnError::Cloned);
    }
    Ok(new_counter)
}
