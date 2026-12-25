//! Showing a text with parts of it hidden, so that a reader can check that nothing else differs.
//!
//! The text is cut into words, marks and spaces. Each piece is hashed together with a secret of
//! its own, and the hashes are joined to one root. That root stands for the whole text and is the
//! same whatever is hidden. The secrets come out of one seed by a tree of the same shape, so a
//! long visible stretch needs only a few of them (Johnson, Molnar, Song and Wagner, "Homomorphic
//! Signature Schemes", 2002). Of a hidden stretch only hashes are shown. Without the secret they
//! cannot be compared with a guess, not even for a short number.
//!
//! A reader learns where something is hidden and of how many pieces it is, and nothing more.

mod tree;

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use tree::Bytes32;

/// Most pieces that a text may have.
pub const MAX_PIECES: usize = 2_000_000;
/// Marks that stand alone, so that a field can be hidden without its name.
const MARKS: &str = ",;:()[]{}<>\"'|=";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialError {
    TooLong,
    /// The parts to hide are not in the text.
    NoSuchPiece,
    /// What is shown does not lead to the root, or it is not written the one way it can be.
    Altered,
}

impl fmt::Display for PartialError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::TooLong => "the text is too long",
            Self::NoSuchPiece => "the parts to hide are not in the text",
            Self::Altered => "what is shown does not belong to the signed text",
        })
    }
}

impl std::error::Error for PartialError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Mark,
    Word,
}

fn class(symbol: char) -> Class {
    if symbol.is_whitespace() {
        Class::Space
    } else if MARKS.contains(symbol) {
        Class::Mark
    } else {
        Class::Word
    }
}

/// Cuts a text into words, runs of spaces and single marks. Nothing is lost.
pub fn pieces(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut before = None;
    for (at, symbol) in text.char_indices() {
        let now = class(symbol);
        if before.is_some_and(|before| before != now || now == Class::Mark) {
            found.push(&text[start..at]);
            start = at;
        }
        before = Some(now);
    }
    if start < text.len() {
        found.push(&text[start..]);
    }
    found
}

/// The whole text, as its owner has it.
#[derive(Debug, Clone, Copy)]
pub struct Whole<'a> {
    pub title: &'a str,
    /// SHA-256 of the file that the text was read from, or nothing.
    pub source_sha256: &'a str,
    pub text: &'a str,
}

/// What a reader does not get to see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden {
    pub title: bool,
    pub source_sha256: bool,
    /// Pieces of the text, each stretch as its first and one past its last.
    pub pieces: Vec<(usize, usize)>,
}

/// A stretch of the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Part {
    Text(String),
    /// So many pieces are hidden here.
    Hidden(u64),
}

/// What covers a whole branch of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Cover {
    /// Everything below is visible, and this gives its secrets.
    Seed(Bytes32),
    /// Everything below is hidden.
    Hash(Bytes32),
}

/// What a reader gets. The title or the source is missing when it is hidden.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub root: Bytes32,
    pub title: Option<String>,
    pub source_sha256: Option<String>,
    pub parts: Vec<Part>,
    pub covers: Vec<Cover>,
}

/// Title and source stand before the text.
const BEFORE: usize = 2;

fn content(whole: &Whole<'_>) -> Result<Vec<Vec<u8>>, PartialError> {
    let pieces = pieces(whole.text);
    if pieces.len() > MAX_PIECES {
        return Err(PartialError::TooLong);
    }
    let first = [
        tree::content(b't', whole.title),
        tree::content(b's', whole.source_sha256),
    ];
    let rest = pieces.iter().map(|piece| tree::content(b'p', piece));
    Ok(first.into_iter().chain(rest).collect())
}

/// The root that stands for the whole text. Only who knows `seed` can compute it.
pub fn root(whole: &Whole<'_>, seed: &Bytes32) -> Result<Bytes32, PartialError> {
    Ok(tree::root(&content(whole)?, seed))
}

/// Shows the text without the parts to hide. A `seed` must never be used for two texts.
pub fn show(whole: &Whole<'_>, seed: &Bytes32, hide: &Hidden) -> Result<Shown, PartialError> {
    let pieces = pieces(whole.text);
    let mut visible = vec![true; pieces.len() + BEFORE];
    visible[0] = !hide.title;
    visible[1] = !hide.source_sha256;
    for (from, to) in &hide.pieces {
        let range = from.saturating_add(BEFORE)..to.saturating_add(BEFORE);
        let hidden = visible.get_mut(range).ok_or(PartialError::NoSuchPiece)?;
        hidden.fill(false);
    }
    let (root, covers) = tree::cover(&content(whole)?, seed, &visible);
    let mut parts: Vec<Part> = Vec::new();
    for (piece, seen) in pieces.iter().zip(&visible[BEFORE..]) {
        match (parts.last_mut(), seen) {
            (Some(Part::Text(text)), true) => text.push_str(piece),
            (Some(Part::Hidden(count)), false) => *count += 1,
            (_, true) => parts.push(Part::Text((*piece).to_owned())),
            (_, false) => parts.push(Part::Hidden(1)),
        }
    }
    Ok(Shown {
        root,
        title: (!hide.title).then(|| whole.title.to_owned()),
        source_sha256: (!hide.source_sha256).then(|| whole.source_sha256.to_owned()),
        parts,
        covers,
    })
}

/// How much of a checked text can be seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub visible: u64,
    pub hidden: u64,
    /// Places in the text where something is hidden.
    pub gaps: u64,
}

impl Shown {
    /// Checks that every visible piece stands in the text of the root at its place.
    pub fn check(&self) -> Result<Counts, PartialError> {
        let shown =
            |tag: u8, text: &Option<String>| text.as_deref().map(|text| tree::content(tag, text));
        let mut content = vec![shown(b't', &self.title), shown(b's', &self.source_sha256)];
        let mut counts = Counts::default();
        let mut before = None;
        for part in &self.parts {
            let is_text = matches!(part, Part::Text(_));
            if before == Some(is_text) {
                return Err(PartialError::Altered);
            }
            before = Some(is_text);
            let room = MAX_PIECES + BEFORE - content.len();
            match part {
                Part::Text(text) => {
                    let pieces = pieces(text);
                    if pieces.is_empty() {
                        return Err(PartialError::Altered);
                    }
                    if pieces.len() > room {
                        return Err(PartialError::TooLong);
                    }
                    counts.visible += pieces.len() as u64;
                    content.extend(pieces.iter().map(|piece| Some(tree::content(b'p', piece))));
                }
                Part::Hidden(0) => return Err(PartialError::Altered),
                Part::Hidden(count) => {
                    let more = usize::try_from(*count).map_err(|_| PartialError::TooLong)?;
                    if more > room {
                        return Err(PartialError::TooLong);
                    }
                    counts.hidden += count;
                    counts.gaps += 1;
                    content.resize(content.len() + more, None);
                }
            }
        }
        if tree::rebuild(&content, &self.covers) != Some(self.root) {
            return Err(PartialError::Altered);
        }
        Ok(counts)
    }

    /// Stands for everything that is shown, so that a signature can cover what was hidden and
    /// what was not.
    pub fn digest(&self) -> Bytes32 {
        let mut hash = Sha256::new();
        let mut add = |tag: u8, bytes: &[u8]| {
            hash.update([tag]);
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        };
        add(b'r', &self.root.0);
        for (tag, text) in [(b't', &self.title), (b's', &self.source_sha256)] {
            match text {
                Some(text) => add(tag, text.as_bytes()),
                None => add(b'-', &[]),
            }
        }
        for part in &self.parts {
            match part {
                Part::Text(text) => add(b'p', text.as_bytes()),
                Part::Hidden(count) => add(b'h', &count.to_be_bytes()),
            }
        }
        for cover in &self.covers {
            match cover {
                Cover::Seed(seed) => add(b'k', &seed.0),
                Cover::Hash(hash) => add(b'n', &hash.0),
            }
        }
        Bytes32(hash.finalize().into())
    }
}

#[cfg(test)]
mod tests;
