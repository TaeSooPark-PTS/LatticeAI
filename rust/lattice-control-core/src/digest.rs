//! Length-framed SHA-256, so that no two field lists share an encoding.

use sha2::{Digest, Sha256};

/// Hashes `fields` under `domain` with every part prefixed by its length.
pub fn framed_sha256<'a>(domain: &str, fields: impl IntoIterator<Item = &'a [u8]>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    let mut push = |part: &[u8]| {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    };
    push(domain.as_bytes());
    for field in fields {
        push(field);
    }
    hasher.finalize().into()
}

/// Lowercase hexadecimal form of a digest.
pub fn hex(digest: &[u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    digest
        .iter()
        .flat_map(|byte| {
            [
                char::from(DIGITS[usize::from(byte >> 4)]),
                char::from(DIGITS[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_byte_between_fields_changes_the_digest() {
        let left = framed_sha256("d", [b"ab".as_slice(), b"c".as_slice()]);
        let right = framed_sha256("d", [b"a".as_slice(), b"bc".as_slice()]);
        let other_domain = framed_sha256("e", [b"ab".as_slice(), b"c".as_slice()]);
        assert_ne!(left, right);
        assert_ne!(left, other_domain);
        assert_eq!(hex(&left).len(), 64);
    }
}
