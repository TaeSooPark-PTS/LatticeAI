//! Signed questions and answers, as files that two organisations hand each other.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::total::Figure;
use crate::Milli;

/// Asks for one total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Key of the organisation that shall answer.
    pub to: String,
    pub id: String,
    pub total: String,
    pub cost: Milli,
    pub at_ms: u64,
}

/// The numbers for one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub to: String,
    pub question: String,
    pub total: String,
    pub title: String,
    pub cost: Milli,
    pub figures: Vec<Figure>,
    pub at_ms: u64,
}

/// What a file is for. It is signed too, so that one kind cannot pass for the other.
pub trait Body: Serialize + DeserializeOwned {
    const FORMAT: &'static str;

    fn to(&self) -> &str;
}

impl Body for Question {
    const FORMAT: &'static str = "lattice.question.v1";

    fn to(&self) -> &str {
        &self.to
    }
}

impl Body for Answer {
    const FORMAT: &'static str = "lattice.answer.v1";

    fn to(&self) -> &str {
        &self.to
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    format: String,
    from: String,
    /// The body as text, so that both sides check the same bytes.
    body: String,
    signature: String,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// Public key of an organisation, as text.
pub fn public(key: &SigningKey) -> String {
    hex(key.verifying_key().as_bytes())
}

/// True when this text is a key that signatures can be checked with.
pub fn is_key(text: &str) -> bool {
    text == text.to_ascii_lowercase() && verifying(text).is_ok()
}

fn verifying(text: &str) -> Result<VerifyingKey, String> {
    let bytes = unhex(text).ok_or("the key has not 64 hexadecimal digits")?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| "this is not a key")?;
    if key.is_weak() {
        return Err("this key is not safe".into());
    }
    Ok(key)
}

fn signed(format: &str, from: &str, body: &str) -> Vec<u8> {
    [format, from, body].join("\n").into_bytes()
}

/// Writes a signed file.
pub fn seal<B: Body>(body: &B, key: &SigningKey) -> Result<Vec<u8>, String> {
    let from = public(key);
    let body = serde_json::to_string(body).map_err(|error| error.to_string())?;
    let signature = key.sign(&signed(B::FORMAT, &from, &body));
    let sealed = Sealed {
        format: B::FORMAT.into(),
        from,
        body,
        signature: hex(&signature.to_bytes()),
    };
    serde_json::to_vec_pretty(&sealed).map_err(|error| error.to_string())
}

/// Reads a file that is meant for `me`. Returns who signed it.
pub fn open<B: Body>(bytes: &[u8], me: &str) -> Result<(String, B), String> {
    let sealed: Sealed = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if sealed.format != B::FORMAT {
        return Err(format!("this file is not a `{}`", B::FORMAT));
    }
    if !is_key(&sealed.from) {
        return Err("the sender has no usable key".into());
    }
    let signature = unhex(&sealed.signature).ok_or("the signature is damaged")?;
    verifying(&sealed.from)?
        .verify_strict(
            &signed(B::FORMAT, &sealed.from, &sealed.body),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| "the signature does not fit")?;
    let body: B = serde_json::from_str(&sealed.body).map_err(|error| error.to_string())?;
    if body.to() != me {
        return Err("this file is meant for someone else".into());
    }
    Ok((sealed.from, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_receiver_reads_an_unchanged_file() -> Result<(), String> {
        let (ours, theirs) = (
            SigningKey::from_bytes(&[1; 32]),
            SigningKey::from_bytes(&[2; 32]),
        );
        let question = Question {
            to: public(&theirs),
            id: "q".into(),
            total: "t".into(),
            cost: 100,
            at_ms: 1,
        };
        let file = seal(&question, &ours)?;
        assert_eq!(
            open::<Question>(&file, &public(&theirs))?,
            (public(&ours), question)
        );
        assert!(open::<Question>(&file, &public(&ours)).is_err());
        assert!(open::<Answer>(&file, &public(&theirs)).is_err());
        let text = String::from_utf8(file).map_err(|error| error.to_string())?;
        for changed in [
            text.replace("100", "900"),
            text.replace(&public(&ours), &public(&theirs)),
            text.replace("question.v1", "answer.v1"),
        ] {
            assert!(open::<Question>(changed.as_bytes(), &public(&theirs)).is_err());
        }
        assert!(!is_key("00") && !is_key(&"0".repeat(64)));
        Ok(())
    }

    /// Written by ed25519-dalek 2.2, the version of all releases up to 16.1.0.
    const EARLIER: &str = "d94ea4dbbda72ea1564e12269d0945934e498e82e2fab8d6064eb7b4d617aaeaea781211fe3c808bb83c54dface2b76a6ee698a38f827b343429ee245b4c2f09";

    #[test]
    fn a_file_of_an_earlier_release_is_still_read() -> Result<(), String> {
        let (ours, theirs) = (
            SigningKey::from_bytes(&[1; 32]),
            SigningKey::from_bytes(&[2; 32]),
        );
        let question = Question {
            to: public(&theirs),
            id: "q".into(),
            total: "t".into(),
            cost: 100,
            at_ms: 1,
        };
        let sealed: Sealed =
            serde_json::from_slice(&seal(&question, &ours)?).map_err(|error| error.to_string())?;
        assert_eq!(sealed.signature, EARLIER);
        let earlier = format!(
            "{{\"format\":\"{}\",\"from\":\"{}\",\"body\":{:?},\"signature\":\"{EARLIER}\"}}",
            Question::FORMAT,
            public(&ours),
            sealed.body
        );
        assert_eq!(
            open::<Question>(earlier.as_bytes(), &public(&theirs))?,
            (public(&ours), question)
        );
        Ok(())
    }
}
