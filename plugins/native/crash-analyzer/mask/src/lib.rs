//! Hides secrets and personal data in text that comes out of a debugger, a crash report or a
//! notebook.
//!
//! Three things give a value away: the name it is kept under, its own shape, and having been seen
//! under such a name before. A [`Masker`] uses all three, and keeps what it learned, so a password
//! that was hidden in one variable is hidden in every later copy as well.

mod names;
mod scan;
mod shapes;
mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine;

pub use names::{kind_of_name, words};
pub use scan::scan;

/// What was hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Secret,
    Email,
    Phone,
    NationalId,
    Card,
    Account,
    Person,
    Address,
    Network,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Secret => "secret",
            Self::Email => "email",
            Self::Phone => "phone",
            Self::NationalId => "national_id",
            Self::Card => "card",
            Self::Account => "account",
            Self::Person => "person",
            Self::Address => "address",
            Self::Network => "network",
        }
    }

    /// What stands in the place of the value.
    pub fn marker(self) -> &'static str {
        match self {
            Self::Secret => "[masked secret]",
            Self::Email => "[masked email]",
            Self::Phone => "[masked phone]",
            Self::NationalId => "[masked national_id]",
            Self::Card => "[masked card]",
            Self::Account => "[masked account]",
            Self::Person => "[masked person]",
            Self::Address => "[masked address]",
            Self::Network => "[masked network]",
        }
    }
}

/// A private value and where it stands in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

/// Shortest value that is remembered. Shorter ones would hide half of an ordinary text.
const SHORTEST_KNOWN: usize = 4;
/// Most values that are remembered. The oldest rule still holds for later ones: their names.
const MOST_KNOWN: usize = 10_000;

/// Hides private values and counts them. Keep one for everything that belongs together.
#[derive(Debug, Clone, Default)]
pub struct Masker {
    known: BTreeMap<String, Kind>,
    counts: BTreeMap<Kind, u64>,
}

impl Masker {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many values were hidden so far, by kind.
    pub fn counts(&self) -> &BTreeMap<Kind, u64> {
        &self.counts
    }

    pub fn total(&self) -> u64 {
        self.counts.values().sum()
    }

    /// Hides everything private in `text`.
    pub fn text(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let mut spans = text::keyed(text);
        for span in &spans {
            self.learn_printed(&text[span.range.clone()], span.kind);
        }
        spans.extend(shapes::find(text));
        self.replace(text, spans)
    }

    /// Hides a value that is kept under `name`. The whole value goes when the name is private.
    pub fn named(&mut self, name: &str, value: &str) -> String {
        match kind_of_name(name) {
            Some(kind) if !text::is_harmless(value) => {
                self.learn_printed(value, kind);
                *self.counts.entry(kind).or_default() += 1;
                kind.marker().to_owned()
            }
            _ => self.text(value),
        }
    }

    /// Remembers a private value, so that every later copy is hidden, also when it was encoded.
    pub fn learn(&mut self, value: &str, kind: Kind) {
        let value = value.trim();
        if value.chars().count() < SHORTEST_KNOWN
            || self.known.len() >= MOST_KNOWN
            || text::is_harmless(value)
        {
            return;
        }
        self.known.insert(value.to_owned(), kind);
        if value.len() >= 6 {
            for copy in [
                STANDARD_NO_PAD.encode(value),
                URL_SAFE_NO_PAD.encode(value),
                hex(value.as_bytes()),
                percent(value),
            ] {
                self.known.insert(copy, kind);
            }
        }
    }

    /// Learns a value the way debuggers print it: with an address, quotes and escapes around it.
    /// What a debugger says in place of a value, such as `<optimized out>`, is not one.
    pub fn learn_printed(&mut self, printed: &str, kind: Kind) {
        if printed.starts_with('<') {
            return;
        }
        let strings = text::quoted_strings(printed);
        if strings.is_empty() {
            for part in printed.split_whitespace() {
                if !matches!(part, "Bearer" | "Basic" | "Token" | "bearer" | "basic") {
                    self.learn(part.trim_matches([',', ';']), kind);
                }
            }
            self.learn(printed, kind);
        }
        for string in strings {
            self.learn(&string, kind);
        }
    }

    fn known_spans(&self, text: &str) -> Vec<Span> {
        let mut spans = Vec::new();
        for (value, kind) in &self.known {
            let mut from = 0;
            while let Some(at) = text.get(from..).and_then(|rest| rest.find(value.as_str())) {
                let start = from + at;
                let end = start + value.len();
                if stands_alone(text, start..end, value) {
                    spans.push(Span {
                        range: start..end,
                        kind: *kind,
                    });
                }
                from = end;
            }
        }
        spans
    }

    fn replace(&mut self, text: &str, mut spans: Vec<Span>) -> String {
        spans.extend(self.known_spans(text));
        spans.sort_by(|a, b| {
            (a.range.start, std::cmp::Reverse(a.range.end))
                .cmp(&(b.range.start, std::cmp::Reverse(b.range.end)))
        });
        let mut masked = String::with_capacity(text.len());
        let mut done = 0;
        let mut last = None::<Kind>;
        for span in spans {
            if span.range.start < done {
                if span.range.end > done {
                    done = span.range.end;
                }
                continue;
            }
            masked.push_str(&text[done..span.range.start]);
            if last.is_none_or(|kind| kind != span.kind) || span.range.start != done {
                masked.push_str(span.kind.marker());
            }
            *self.counts.entry(span.kind).or_default() += 1;
            last = Some(span.kind);
            done = span.range.end;
        }
        masked.push_str(&text[done..]);
        masked
    }
}

/// A short known value counts only as a word of its own: the password `test` must not cut up
/// `latest_test_run`.
fn stands_alone(text: &str, range: Range<usize>, value: &str) -> bool {
    if value.chars().count() >= 8 {
        return true;
    }
    let before = text[..range.start].chars().next_back();
    let after = text[range.end..].chars().next();
    let joins = |other: Option<char>| other.is_some_and(|c| c.is_alphanumeric() || c == '_');
    !joins(before) && !joins(after)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn percent(value: &str) -> String {
    use std::fmt::Write;
    value.bytes().fold(String::new(), |mut text, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            let _ = write!(text, "%{byte:02X}");
        }
        text
    })
}

/// Kinds that occur in `text`, without changing anything.
pub fn kinds_in(text: &str) -> BTreeSet<Kind> {
    let mut spans = text::keyed(text);
    spans.extend(shapes::find(text));
    spans.into_iter().map(|span| span.kind).collect()
}
