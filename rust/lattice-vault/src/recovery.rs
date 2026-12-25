//! The recovery code: 160 random bits in groups that can be read out and typed back.

use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::secret::random;
use crate::{Key, VaultError};

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BYTES: usize = 20;
const LETTERS: usize = 32;
const MOST_MEMORY_KIB: u32 = 1024 * 1024;

/// The cost of turning a recovery code into a key. It is paid once for each recovery.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cost {
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

impl Default for Cost {
    fn default() -> Self {
        Self {
            memory_kib: 64 * 1024,
            passes: 3,
            lanes: 1,
        }
    }
}

/// A new code such as `K7QF-…`: eight groups of four letters or digits.
pub fn new_code() -> Result<Zeroizing<String>, VaultError> {
    let mut bytes = random::<BYTES>()?;
    let mut code = Zeroizing::new(String::with_capacity(LETTERS + 7));
    let (mut held, mut bits) = (0u32, 0u32);
    let mut letters = 0;
    for byte in bytes {
        held = (held << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            if letters > 0 && letters % 4 == 0 {
                code.push('-');
            }
            code.push(char::from(ALPHABET[((held >> bits) & 31) as usize]));
            letters += 1;
        }
    }
    bytes.zeroize();
    Ok(code)
}

/// Accepts lower case, spaces, missing dashes and the letters people confuse with digits.
pub fn normalize(code: &str) -> Result<Zeroizing<String>, VaultError> {
    let mut plain = Zeroizing::new(String::with_capacity(LETTERS));
    for letter in code.chars() {
        let letter = match letter.to_ascii_uppercase() {
            ' ' | '-' | '\t' | '\n' | '\r' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        if !letter.is_ascii() || !ALPHABET.contains(&(letter as u8)) {
            return Err(VaultError::WrongKey);
        }
        plain.push(letter);
    }
    if plain.len() != LETTERS {
        return Err(VaultError::WrongKey);
    }
    Ok(plain)
}

pub(crate) fn key(code: &str, salt: &[u8], cost: Cost) -> Result<Key, VaultError> {
    let code = normalize(code)?;
    if cost.memory_kib > MOST_MEMORY_KIB || cost.passes > 16 || cost.lanes > 16 {
        return Err(VaultError::Damaged(
            "recovery settings are out of range".into(),
        ));
    }
    let params = Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(32))
        .map_err(|error| VaultError::Damaged(format!("recovery settings: {error}")))?;
    let mut bytes = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(code.as_bytes(), salt, &mut bytes)
        .map_err(|error| VaultError::Damaged(format!("recovery settings: {error}")))?;
    Ok(Key::take(&mut bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_long_readable_and_never_repeats() {
        let code = new_code().unwrap();
        assert_eq!(code.len(), 39);
        assert_eq!(code.split('-').count(), 8);
        assert_ne!(*code, *new_code().unwrap());
    }

    #[test]
    fn a_code_typed_by_hand_is_the_same_code() {
        let code = new_code().unwrap();
        let typed = code.to_lowercase().replace('-', " ").replace('0', "o");
        assert_eq!(*normalize(&typed).unwrap(), code.replace('-', ""));
        assert!(normalize("too short").is_err());
        assert!(normalize(&"!".repeat(32)).is_err());
    }
}
