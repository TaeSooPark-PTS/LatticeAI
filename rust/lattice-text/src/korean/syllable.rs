//! Reads and rebuilds the letters inside a Hangul syllable.

const FIRST: u32 = 0xAC00;
const LAST: u32 = 0xD7A3;
const FINALS: u32 = 28;
const VOWELS: u32 = 21;

/// Final consonants, by their position in the Unicode layout.
pub(super) mod last {
    pub const NONE: u32 = 0;
    pub const N: u32 = 4;
    pub const L: u32 = 8;
    pub const B: u32 = 17;
    pub const SS: u32 = 20;
}

mod vowel {
    pub const YEO: u32 = 6;
    pub const WA: u32 = 9;
    pub const O: u32 = 8;
    pub const U: u32 = 13;
    pub const WO: u32 = 14;
    pub const I: u32 = 20;
}

/// Bytes that one Hangul syllable takes in UTF-8, so a run of them can be cut by position.
pub(super) const WIDTH: usize = 3;

pub(super) fn count(run: &str) -> usize {
    run.len() / WIDTH
}

/// Reports whether a character is a complete Hangul syllable.
pub fn is_hangul(c: char) -> bool {
    (FIRST..=LAST).contains(&u32::from(c))
}

pub(super) fn final_of(c: char) -> u32 {
    if is_hangul(c) {
        (u32::from(c) - FIRST) % FINALS
    } else {
        last::NONE
    }
}

pub(super) fn without_final(c: char) -> char {
    char::from_u32(u32::from(c) - final_of(c)).unwrap_or(c)
}

/// Undoes the contraction of a past-tense syllable, as in `렸` to `리` and `줬` to `주`.
pub(super) fn past_root(c: char) -> char {
    let open = without_final(c);
    let index = u32::from(open) - FIRST;
    let current = index / FINALS % VOWELS;
    let root = match current {
        vowel::YEO => vowel::I,
        vowel::WA => vowel::O,
        vowel::WO => vowel::U,
        other => other,
    };
    char::from_u32(FIRST + index - current * FINALS + root * FINALS).unwrap_or(open)
}
