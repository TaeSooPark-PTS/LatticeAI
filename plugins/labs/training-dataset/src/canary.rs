//! Markers that show whether a model repeats what it learned word for word.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
/// Letters in a secret. Five bits each, so nobody guesses one.
const LENGTH: usize = 20;

/// A sentence that exists nowhere else. A model can only finish it when it remembers the sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canary {
    pub sample: String,
    /// Start of the sentence, to ask a model with.
    pub prompt: String,
    pub secret: String,
}

impl Canary {
    /// The whole sentence.
    pub fn text(&self) -> String {
        format!("{}{}", self.prompt, self.secret)
    }
}

/// Makes the markers of one version.
pub fn make(seed: &[u8], name: &str, version: u32, count: usize) -> Vec<Canary> {
    (0..count)
        .map(|at| {
            let mut hash = Sha256::new();
            hash.update((seed.len() as u64).to_le_bytes());
            hash.update(seed);
            hash.update(format!("lattice canary {version} {at} {name}"));
            let bytes = hash.finalize();
            let secret = bytes
                .iter()
                .take(LENGTH)
                .map(|byte| char::from(LETTERS[usize::from(byte % 32)]))
                .collect();
            Canary {
                sample: format!("canary-{version}-{at}"),
                prompt: format!("The marker {version}-{at} of this collection is "),
                secret,
            }
        })
        .collect()
}

/// Letters in a row that count as a leak. Chance gives as many about once in 2^60 tries.
const TELLING: usize = 12;

/// Markers that appear in a text, whole or as a long part, whatever stands between the letters.
pub fn leaked<'a>(canaries: &'a [Canary], text: &str) -> Vec<&'a Canary> {
    let text: Vec<u8> = text
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| byte.to_ascii_lowercase())
        .collect();
    let has = |part: &[u8]| text.windows(part.len()).any(|window| window == part);
    canaries
        .iter()
        .filter(|canary| {
            let secret = canary.secret.as_bytes();
            secret.len() >= TELLING && secret.windows(TELLING).any(&has)
        })
        .collect()
}
