//! A security key made of software, which answers the way a browser passes answers on.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ciborium::value::Value as Cbor;
use lattice_auth::webauthn::Assertion;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::json;
use sha2::{Digest, Sha256};

pub enum Signer {
    P256(EcdsaKeyPair),
    Ed25519(Ed25519KeyPair),
}

pub struct SecurityKey {
    pub id: Vec<u8>,
    pub signer: Signer,
    pub counter: u32,
    pub flags: u8,
    pub origin: String,
    pub rp_id: String,
}

pub fn encoded(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn cbor(value: &Cbor) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::into_writer(value, &mut bytes).unwrap();
    bytes
}

impl SecurityKey {
    pub fn new(origin: &str, rp_id: &str) -> Self {
        let random = SystemRandom::new();
        let kind = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let made = EcdsaKeyPair::generate_pkcs8(kind, &random).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(kind, made.as_ref(), &random).unwrap();
        Self::with(Signer::P256(pair), origin, rp_id)
    }

    pub fn ed25519(origin: &str, rp_id: &str) -> Self {
        let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(made.as_ref()).unwrap();
        Self::with(Signer::Ed25519(pair), origin, rp_id)
    }

    fn with(signer: Signer, origin: &str, rp_id: &str) -> Self {
        let public = match &signer {
            Signer::P256(pair) => pair.public_key().as_ref().to_vec(),
            Signer::Ed25519(pair) => pair.public_key().as_ref().to_vec(),
        };
        Self {
            id: Sha256::digest(public)[..20].to_vec(),
            signer,
            counter: 0,
            flags: 0x05,
            origin: origin.into(),
            rp_id: rp_id.into(),
        }
    }

    pub fn name(&self) -> String {
        encoded(&self.id)
    }

    fn cose(&self) -> Vec<u8> {
        let number = |value: i64| Cbor::Integer(value.into());
        let entries = match &self.signer {
            Signer::P256(pair) => {
                let point = pair.public_key().as_ref();
                vec![
                    (number(1), number(2)),
                    (number(3), number(-7)),
                    (number(-1), number(1)),
                    (number(-2), Cbor::Bytes(point[1..33].to_vec())),
                    (number(-3), Cbor::Bytes(point[33..].to_vec())),
                ]
            }
            Signer::Ed25519(pair) => vec![
                (number(1), number(1)),
                (number(3), number(-8)),
                (number(-1), number(6)),
                (number(-2), Cbor::Bytes(pair.public_key().as_ref().to_vec())),
            ],
        };
        cbor(&Cbor::Map(entries))
    }

    fn about(&self, flags: u8) -> Vec<u8> {
        let mut data = Sha256::digest(self.rp_id.as_bytes()).to_vec();
        data.push(flags);
        data.extend_from_slice(&self.counter.to_be_bytes());
        data
    }

    fn client_data(&self, kind: &str, challenge: &str) -> Vec<u8> {
        json!({"type": kind, "challenge": challenge, "origin": self.origin, "crossOrigin": false})
            .to_string()
            .into_bytes()
    }

    /// The client data and the attestation of making this key.
    pub fn make(&self, challenge: &str) -> (String, String) {
        let mut data = self.about(self.flags | 0x40);
        data.extend_from_slice(&[0; 16]);
        data.extend_from_slice(&u16::try_from(self.id.len()).unwrap().to_be_bytes());
        data.extend_from_slice(&self.id);
        data.extend(self.cose());
        let attestation = cbor(&Cbor::Map(vec![
            (Cbor::Text("fmt".into()), Cbor::Text("none".into())),
            (Cbor::Text("attStmt".into()), Cbor::Map(Vec::new())),
            (Cbor::Text("authData".into()), Cbor::Bytes(data)),
        ]));
        (
            encoded(self.client_data("webauthn.create", challenge)),
            encoded(attestation),
        )
    }

    pub fn approve(&mut self, challenge: &str) -> Assertion {
        self.counter += 1;
        let data = self.about(self.flags);
        let client_data = self.client_data("webauthn.get", challenge);
        let message = [data.as_slice(), &Sha256::digest(&client_data)].concat();
        let signature = match &self.signer {
            Signer::P256(pair) => pair
                .sign(&SystemRandom::new(), &message)
                .unwrap()
                .as_ref()
                .to_vec(),
            Signer::Ed25519(pair) => pair.sign(&message).as_ref().to_vec(),
        };
        Assertion {
            id: self.name(),
            client_data: encoded(client_data),
            authenticator_data: encoded(data),
            signature: encoded(signature),
        }
    }
}
