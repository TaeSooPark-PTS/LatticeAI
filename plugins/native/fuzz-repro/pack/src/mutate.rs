//! New inputs out of old ones. The same seed always gives the same inputs.

use std::collections::BTreeSet;

/// SplitMix64: small, fast and good enough to spread mutations.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64, stream: u64) -> Self {
        Self(seed ^ stream.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// A number below `end`, or zero.
    pub fn below(&mut self, end: usize) -> usize {
        let end = u64::try_from(end).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next() % end).unwrap_or(0)
    }

    fn pick<'t, T>(&mut self, items: &'t [T]) -> Option<&'t T> {
        items.get(self.below(items.len()))
    }
}

const MOST_WORDS: usize = 600;

/// Short texts inside the program. A parser compares its input with such texts, so putting them
/// into inputs reaches code that random bytes never reach.
pub fn words(program: &[u8]) -> Vec<Vec<u8>> {
    let mut found: BTreeSet<Vec<u8>> = BTreeSet::new();
    let script = std::str::from_utf8(program).is_ok();
    if script {
        let text = String::from_utf8_lossy(program);
        for quote in ['"', '\''] {
            for part in text.split(quote).skip(1).step_by(2) {
                if (1..=40).contains(&part.len()) && !part.contains('\n') {
                    found.insert(part.as_bytes().to_vec());
                }
            }
        }
        for word in text.split(|letter: char| !letter.is_alphanumeric()) {
            if word.len() <= 12 && word.starts_with(|letter: char| letter.is_ascii_digit()) {
                found.insert(word.as_bytes().to_vec());
            }
        }
    } else {
        for part in program.split(|byte| *byte == 0) {
            let plain = std::str::from_utf8(part)
                .is_ok_and(|text| !text.contains(|letter: char| letter.is_control()));
            let symbol = part.starts_with(b"_") || part.starts_with(b".") || part.contains(&b'@');
            if (2..=24).contains(&part.len()) && plain && !symbol {
                found.insert(part.to_vec());
            }
        }
    }
    let step = found.len().div_ceil(MOST_WORDS).max(1);
    found.into_iter().step_by(step).collect()
}

const NUMBERS: &[&str] = &[
    "0",
    "-1",
    "1",
    "255",
    "256",
    "65536",
    "2147483647",
    "-2147483648",
    "4294967296",
    "9223372036854775807",
    "-9223372036854775808",
    "1e999",
    "NaN",
    "0.1",
];
const PIECES: &[&str] = &[
    "\"",
    "'",
    "\\",
    "%s",
    "%n",
    "\0",
    "\n",
    "\r\n",
    ",",
    ":",
    "{",
    "}",
    "[",
    "]",
    "[]",
    "{}",
    "(",
    ")",
    "null",
    "true",
    "../",
    "가",
    "\u{feff}",
    "é",
    "👩\u{200d}💻",
    "\u{202e}",
    " ",
    "=",
    "&",
    "<",
    ">",
];

/// Changes an input in one to a few places.
pub fn mutate(
    random: &mut Random,
    seeds: &[Vec<u8>],
    words: &[Vec<u8>],
    longest: usize,
) -> Vec<u8> {
    let mut input = random.pick(seeds).cloned().unwrap_or_default();
    let changes = 1 << random.below(4);
    for _ in 0..changes {
        change(random, &mut input, seeds, words);
        input.truncate(longest);
    }
    input
}

fn change(random: &mut Random, input: &mut Vec<u8>, seeds: &[Vec<u8>], words: &[Vec<u8>]) {
    let at = random.below(input.len() + 1);
    let end = (at + 1 + random.below(16)).min(input.len());
    let insert = |input: &mut Vec<u8>, bytes: &[u8]| {
        input.splice(at..at, bytes.iter().copied());
    };
    match random.below(12) {
        0 => {
            if let Some(byte) = input.get_mut(at) {
                *byte ^= 1 << random.below(8);
            }
        }
        1 => {
            if let Some(byte) = input.get_mut(at) {
                *byte = random.next().to_le_bytes()[0];
            }
        }
        2 | 3 => {
            input.drain(at.min(end)..end);
        }
        4 => {
            let copy = input.get(at..end).unwrap_or_default().to_vec();
            let times = 1 << random.below(8);
            insert(input, &copy.repeat(times));
        }
        5 | 6 => {
            if let Some(word) = random.pick(words) {
                insert(input, word);
            }
        }
        7 => {
            if let Some(number) = random.pick(NUMBERS) {
                replace_number(input, at, number.as_bytes());
            }
        }
        8 | 9 => {
            if let Some(piece) = random.pick(PIECES) {
                insert(input, piece.as_bytes());
            }
        }
        10 => {
            let other = random.pick(seeds).cloned().unwrap_or_default();
            let from = random.below(other.len());
            let part = other.get(from..).unwrap_or_default();
            insert(input, part.get(..part.len().min(64)).unwrap_or(part));
        }
        _ => input.truncate(at),
    }
}

/// Puts a number in the place of the next one after `at`, or inserts it there.
fn replace_number(input: &mut Vec<u8>, at: usize, number: &[u8]) {
    let next = input
        .iter()
        .enumerate()
        .skip(at)
        .find(|(_, byte)| byte.is_ascii_digit())
        .map_or(at, |(place, _)| place);
    let long = input
        .iter()
        .skip(next)
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    input.splice(next..next + long, number.iter().copied());
}

/// The way a run went, without the numbers in it. Two inputs that go the same way tell nothing new.
pub fn way(code: &str, output: &[u8], errors: &[u8]) -> String {
    let shape = |bytes: &[u8]| -> String {
        let text = String::from_utf8_lossy(bytes);
        let mut shape = String::new();
        for letter in text.chars().take(4_000) {
            if letter.is_ascii_digit() {
                if !shape.ends_with('0') {
                    shape.push('0');
                }
            } else {
                shape.push(letter);
            }
        }
        shape
    };
    format!("{code}\n{}\n{}", shape(output), shape(errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_inputs() {
        let seeds = vec!["이름=민지&나이=30".as_bytes().to_vec()];
        let words = words(b"if key == \"VIP\": limit = 4096");
        assert!(words.contains(&b"VIP".to_vec()) && words.contains(&b"4096".to_vec()));
        let make = |seed| {
            (0..200)
                .map(|at| mutate(&mut Random::new(seed, at), &seeds, &words, 100))
                .collect::<Vec<_>>()
        };
        assert_eq!(make(7), make(7));
        assert_ne!(make(7), make(8));
        assert!(make(7).iter().all(|input| input.len() <= 100));
        let different: BTreeSet<_> = make(7).into_iter().collect();
        assert!(different.len() > 150);
    }

    #[test]
    fn numbers_do_not_make_a_new_way() {
        assert_eq!(way("0", b"total 12", b""), way("0", b"total 98431", b""));
        assert_ne!(way("0", b"total 12", b""), way("0", b"error 12", b""));
    }
}
