//! Splits a compound noun at the nouns it contains.

use std::collections::HashSet;
use std::sync::LazyLock;

use super::syllable::{count, WIDTH};

static NOUN_LIST: &str = include_str!("nouns.txt");

static NOUNS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| NOUN_LIST.split_whitespace().collect());

/// Syllables that turn a noun into another noun, as in `사용자별` and `재현율`.
const SUFFIXES: &str =
    "자별용형율률성화력권량법론학부실팀사원장점시군구국청회관기서표안건금세액료급품물지측층간내외전후중당식적제차호년월일분초";
/// Syllables that come before a noun, as in `재평가`.
const PREFIXES: &str = "재신비미총전무불반초최대소고저주타";
/// Nouns of one syllable that are common enough to be told from a word fragment.
const SHORT_NOUNS: &str =
    "값글돈말물밤방법봇비빛빵산상색선성소속손술숲앱약옷웹일입잔잠절점집짐차책춤층침칼탑틀팀표품힘";

const MAX_NOUN: usize = 7;
const NOUN_COST: u32 = 10;
const AFFIX_COST: u32 = 6;
const UNKNOWN_BASE: u32 = 3;
const UNKNOWN_SYLLABLE: u32 = 7;

/// Reports whether a word is a noun of the embedded list.
pub fn is_noun(run: &str) -> bool {
    match count(run) {
        0 => false,
        1 => SHORT_NOUNS.contains(run),
        length => length <= MAX_NOUN && NOUNS.contains(run),
    }
}

/// Reports whether known nouns and affixes alone make up the whole word.
pub(super) fn is_known(run: &str) -> bool {
    count(run) >= 2
        && (is_noun(run)
            || split(run)
                .is_some_and(|pieces| pieces.iter().all(|piece| piece.kind != Kind::Unknown)))
}

/// Reports whether the word closes with a listed noun, so its last syllables are no particle.
pub(super) fn ends_in_noun(run: &str) -> bool {
    let length = count(run);
    is_noun(run)
        || (length.saturating_sub(MAX_NOUN).max(2)..=length.saturating_sub(2))
            .any(|start| NOUNS.contains(&run[start * WIDTH..]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Noun,
    Affix,
    Unknown,
}

#[derive(Clone, Copy)]
struct Piece {
    start: usize,
    end: usize,
    kind: Kind,
}

/// The cheapest cover of the word, or `None` when it holds no noun of the list.
///
/// The work grows with the length of the word, not with its square: a listed noun is short, and
/// for an unlisted stretch only the cheapest place to begin it is kept.
fn split(run: &str) -> Option<Vec<Piece>> {
    let mut best: Vec<Option<(u32, Piece)>> = vec![None; count(run) + 1];
    let mut unknown_from = 0;
    for end in 1..=count(run) {
        if end > 2 && begins_cheaper(&best, end - 2, unknown_from) {
            unknown_from = end - 2;
        }
        let near = end.saturating_sub(MAX_NOUN);
        let far = (unknown_from < near).then_some(unknown_from);
        for start in far.into_iter().chain(near..end) {
            let before = match (start, best[start]) {
                (0, _) => None,
                (_, Some(reached)) => Some(reached),
                (_, None) => continue,
            };
            let Some((cost, kind)) = piece(run, start, end, before.map(|(_, p)| p.kind)) else {
                continue;
            };
            let total = cost + before.map_or(0, |(spent, _)| spent);
            if best[end].is_none_or(|(known, _)| total < known) {
                best[end] = Some((total, Piece { start, end, kind }));
            }
        }
    }
    let mut pieces = Vec::new();
    let mut end = count(run);
    while end > 0 {
        let (_, piece) = best[end]?;
        pieces.push(piece);
        end = piece.start;
    }
    pieces.reverse();
    pieces
        .iter()
        .any(|piece| piece.kind == Kind::Noun)
        .then_some(pieces)
}

/// Reports whether an unlisted stretch costs less when it begins at `start` than at `known`,
/// wherever it ends.
fn begins_cheaper(best: &[Option<(u32, Piece)>], start: usize, known: usize) -> bool {
    let Some((spent, piece)) = best[start] else {
        return false;
    };
    let known_spent = match (known, best[known]) {
        (0, _) => 0,
        (_, Some((spent, _))) => spent,
        (_, None) => return true,
    };
    let saved = u32::try_from(start - known).unwrap_or(u32::MAX);
    piece.kind != Kind::Unknown && spent < known_spent + UNKNOWN_SYLLABLE.saturating_mul(saved)
}

fn piece(run: &str, start: usize, end: usize, before: Option<Kind>) -> Option<(u32, Kind)> {
    let span = &run[start * WIDTH..end * WIDTH];
    if end - start == 1 {
        let suffix = before == Some(Kind::Noun) && SUFFIXES.contains(span);
        let prefix = before != Some(Kind::Affix)
            && end < count(run)
            && PREFIXES.contains(span)
            && (end + 2..=(end + MAX_NOUN).min(count(run)))
                .any(|stop| is_noun(&run[end * WIDTH..stop * WIDTH]));
        return (suffix || prefix).then_some((AFFIX_COST, Kind::Affix));
    }
    if is_noun(span) {
        return Some((NOUN_COST, Kind::Noun));
    }
    let length = u32::try_from(end - start).ok()?;
    (before != Some(Kind::Unknown))
        .then_some((UNKNOWN_BASE + UNKNOWN_SYLLABLE * length, Kind::Unknown))
}

/// The nouns inside a stem of three syllables or more, or nothing when it is a single noun.
pub(super) fn parts(stem: &str) -> Vec<String> {
    if count(stem) < 3 {
        return Vec::new();
    }
    let Some(pieces) = split(stem) else {
        return Vec::new();
    };
    if pieces.len() == 1 {
        return inner_nouns(stem);
    }
    let mut parts: Vec<String> = Vec::new();
    for piece in pieces.iter().filter(|piece| piece.kind != Kind::Affix) {
        let span = &stem[piece.start * WIDTH..piece.end * WIDTH];
        parts.push(span.to_string());
        parts.extend(inner_nouns(span));
    }
    parts
}

/// A listed noun such as `첨부파일` is itself two nouns, so a search for either finds it.
fn inner_nouns(noun: &str) -> Vec<String> {
    let length = count(noun);
    if length < 4 {
        return Vec::new();
    }
    (2..=length - 2)
        .map(|cut| noun.split_at(cut * WIDTH))
        .find(|(front, back)| is_noun(front) && is_noun(back))
        .map(|(front, back)| vec![front.to_string(), back.to_string()])
        .unwrap_or_default()
}
