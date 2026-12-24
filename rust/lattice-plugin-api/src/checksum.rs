//! SHA-256 checksums and the errors of everything that installs bundles.

use std::fmt;
use std::io::{Read, Write};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

/// A SHA-256 checksum. As text it is 64 lowercase hexadecimal digits, and nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Checksum(pub [u8; 32]);

impl Checksum {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// Checksum of several parts, one after the other.
    pub fn of_parts(parts: &[&[u8]]) -> Self {
        let mut sum = Sha256::new();
        for part in parts {
            sum.update(part);
        }
        Self(sum.finalize().into())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let mut sum = [0; 32];
        if text.len() != 64 {
            return None;
        }
        for (byte, pair) in sum.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Some(Self(sum))
    }
}

impl fmt::Display for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for Checksum {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Checksum {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not a SHA-256 checksum"))
    }
}

/// Copies exactly `size` bytes and answers their checksum.
pub fn copy_exactly(
    reader: &mut impl Read,
    writer: &mut impl Write,
    size: u64,
) -> std::io::Result<Checksum> {
    let mut sum = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut left = size;
    while left > 0 {
        let most = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let part = &mut buffer[..most];
        reader.read_exact(part)?;
        sum.update(&part);
        writer.write_all(part)?;
        left -= most as u64;
    }
    Ok(Checksum(sum.finalize().into()))
}

/// Why a bundle, a log or the registry was refused.
#[derive(Debug)]
pub enum BundleError {
    /// The bytes are not what they claim to be.
    Damaged(String),
    /// Intact, but nobody we trust vouches for it.
    Untrusted(String),
    /// Trust in the signer or in this very bundle was taken back.
    Revoked(String),
    /// Trustworthy, but not usable here and now.
    Unsuitable(String),
    Io(std::io::Error),
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Damaged(why) => write!(f, "damaged: {why}"),
            Self::Untrusted(why) => write!(f, "not trusted: {why}"),
            Self::Revoked(why) => write!(f, "revoked: {why}"),
            Self::Unsuitable(why) => f.write_str(why),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BundleError {}

impl From<std::io::Error> for BundleError {
    fn from(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            Self::Damaged("it ends too early".into())
        } else {
            Self::Io(error)
        }
    }
}

pub type BundleResult<T = ()> = Result<T, BundleError>;

pub(crate) fn damaged<T>(why: impl Into<String>) -> BundleResult<T> {
    Err(BundleError::Damaged(why.into()))
}

pub(crate) fn unsuitable<T>(why: impl Into<String>) -> BundleResult<T> {
    Err(BundleError::Unsuitable(why.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_way_to_write_a_checksum() {
        let sum = Checksum::of(b"abc");
        let text = sum.to_string();
        assert!(text.starts_with("ba7816bf"));
        assert_eq!(Checksum::parse(&text), Some(sum));
        assert_eq!(Checksum::of_parts(&[b"a", b"", b"bc"]), sum);
        assert_eq!(Checksum::parse(&text.to_uppercase()), None);
        assert_eq!(Checksum::parse(&text[1..]), None);
        assert_eq!(Checksum::parse(&format!("{text}00")), None);
    }

    #[test]
    fn a_short_source_is_an_error() {
        let mut out = Vec::new();
        assert!(copy_exactly(&mut &b"abc"[..], &mut out, 4).is_err());
        assert!(copy_exactly(&mut &b"abcd"[..], &mut out, 3)
            .is_ok_and(|sum| sum == Checksum::of(b"abc")));
    }
}
