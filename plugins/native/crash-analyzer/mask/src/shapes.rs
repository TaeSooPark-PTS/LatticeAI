//! Values that give themselves away by their shape, whatever they are kept under.

use std::sync::OnceLock;

use regex::Regex;

use crate::{Kind, Span};

struct Shape {
    pattern: Option<Regex>,
    kind: Kind,
    /// The part of the match that is private.
    group: usize,
    check: fn(&str) -> bool,
}

fn any(_: &str) -> bool {
    true
}

/// Pattern, kind, private group and a closer check. Patterns are matched as words of their own.
type Rule = (&'static str, Kind, usize, fn(&str) -> bool);

const RULES: &[Rule] = &[
    (r"sk-[A-Za-z0-9_\-]{16,}", Kind::Secret, 0, any),
    (
        r"(?:sk|pk|rk)_(?:live|test)_[A-Za-z0-9]{10,}",
        Kind::Secret,
        0,
        any,
    ),
    (r"xai-[A-Za-z0-9_\-]{16,}", Kind::Secret, 0, any),
    (r"gsk_[A-Za-z0-9_\-]{16,}", Kind::Secret, 0, any),
    (r"hf_[A-Za-z0-9]{20,}", Kind::Secret, 0, any),
    (r"gh[oprsu]_[A-Za-z0-9_]{20,}", Kind::Secret, 0, any),
    (r"github_pat_[A-Za-z0-9_]{20,}", Kind::Secret, 0, any),
    (r"glpat-[A-Za-z0-9_\-]{16,}", Kind::Secret, 0, any),
    (r"npm_[A-Za-z0-9]{20,}", Kind::Secret, 0, any),
    (r"xox[abeoprs]-[A-Za-z0-9\-]{10,}", Kind::Secret, 0, any),
    (r"xapp-[A-Za-z0-9\-]{10,}", Kind::Secret, 0, any),
    (r"(?:AKIA|ASIA|AROA|AIDA)[0-9A-Z]{16}", Kind::Secret, 0, any),
    (r"AIza[A-Za-z0-9_\-]{30,}", Kind::Secret, 0, any),
    (r"ya29\.[A-Za-z0-9_\-]{20,}", Kind::Secret, 0, any),
    (
        r"SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}",
        Kind::Secret,
        0,
        any,
    ),
    (
        r"eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}(?:\.[A-Za-z0-9_\-]*)?",
        Kind::Secret,
        0,
        any,
    ),
    (
        r"(?:bot)?[0-9]{8,12}:[A-Za-z0-9_\-]{30,}",
        Kind::Secret,
        0,
        any,
    ),
    (
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.*?)(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
        Kind::Secret,
        0,
        any,
    ),
    (
        r"[A-Za-z][A-Za-z0-9+.\-]*://([^\s/@:'\x22]*:[^\s@'\x22]+)@",
        Kind::Secret,
        1,
        any,
    ),
    (
        r"(?i:bearer|basic)\s+([A-Za-z0-9._~+/=\-]{12,})",
        Kind::Secret,
        1,
        any,
    ),
    (
        r"(?i:identified\s+by)\s+('[^']+'|\x22[^\x22]+\x22)",
        Kind::Secret,
        1,
        any,
    ),
    (
        r"[A-Za-z0-9+/_\-]{24,}={0,2}",
        Kind::Secret,
        0,
        looks_random,
    ),
    (
        r"[\p{Alphabetic}0-9._%+\-]+@[\p{Alphabetic}0-9\-]+(?:\.[\p{Alphabetic}0-9\-]+)*\.[\p{Alphabetic}]{2,}",
        Kind::Email,
        0,
        any,
    ),
    (
        r"[0-9]{2}[01][0-9][0-3][0-9][\-\s]?[0-9][0-9*]{6}",
        Kind::NationalId,
        0,
        is_resident_number,
    ),
    (r"[0-9]{3}-[0-9]{2}-[0-9]{4}", Kind::NationalId, 0, is_ssn),
    (
        r"[0-9]{2}-[0-9]{2}-[0-9]{6}-[0-9]{2}",
        Kind::NationalId,
        0,
        any,
    ),
    (r"[0-9](?:[ \-]?[0-9]){12,18}", Kind::Card, 0, is_card),
    (
        r"(?:\+?82[\-\s]?|\(?0)1[016789]\)?[\-\s.]?[0-9]{3,4}[\-\s.]?[0-9]{4}",
        Kind::Phone,
        0,
        any,
    ),
    (
        r"0(?:2|[3-6][0-9]|70|50[0-9])[\-\s][0-9]{3,4}[\-\s][0-9]{4}",
        Kind::Phone,
        0,
        any,
    ),
    (
        r"(?:\+?1[\-\s.])?(?:\([2-9][0-9]{2}\)\s?|[2-9][0-9]{2}[\-.])[0-9]{3}[\-.][0-9]{4}",
        Kind::Phone,
        0,
        any,
    ),
    (
        r"\+[1-9][0-9]{0,2}[\-\s][0-9][0-9\-\s]{6,14}[0-9]",
        Kind::Phone,
        0,
        any,
    ),
    (
        r"[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]{4}){3,7}(?: ?[A-Z0-9]{1,3})?",
        Kind::Account,
        0,
        is_iban,
    ),
    (
        r"(?:/home|/Users)/([^/\s'\x22:]+)",
        Kind::Person,
        1,
        is_someone,
    ),
    (
        r"[A-Za-z]:(?:\\{1,2}|/)Users(?:\\{1,2}|/)([^\\/'\x22:\r\n]+)",
        Kind::Person,
        1,
        is_someone,
    ),
    (
        r"((?:남궁|황보|선우|[김이박최정강조윤장임한오서신권황안송류유전홍고문양손배백허남심노하곽성차주우구민진지엄채원천방공현함변염여추도소석설마길연위표명기반왕금옥육인맹제모])[가-힣]{2})[\s,:/(<\x22']{1,3}(?:[A-Za-z0-9._%+\-]+@|(?:\+?82[\-\s]?|0)1[016789])",
        Kind::Person,
        1,
        is_korean_name,
    ),
    (
        r"([A-Z][a-z]+(?:[ \-][A-Z][a-z]+){1,2})\x22?\s*<[A-Za-z0-9._%+\-]+@",
        Kind::Person,
        1,
        any,
    ),
    (
        r"[0-9]{1,3}(?:\.[0-9]{1,3}){3}",
        Kind::Network,
        0,
        is_public_address,
    ),
];

fn shapes() -> &'static [Shape] {
    static SHAPES: OnceLock<Vec<Shape>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        RULES
            .iter()
            .map(|(pattern, kind, group, check)| Shape {
                pattern: Regex::new(pattern).ok(),
                kind: *kind,
                group: *group,
                check: *check,
            })
            .collect()
    })
}

/// Everything in `text` that looks private.
pub(crate) fn find(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    for shape in shapes() {
        let Some(pattern) = &shape.pattern else {
            continue;
        };
        let mut from = 0;
        while let Some(found) = pattern.captures_at(text, from) {
            let Some(whole) = found.get(0) else {
                break;
            };
            from = whole.end().max(whole.start() + 1);
            while !text.is_char_boundary(from) {
                from += 1;
            }
            let Some(part) = found.get(shape.group) else {
                continue;
            };
            if is_word(text, whole.start(), whole.end()) && (shape.check)(part.as_str()) {
                spans.push(Span {
                    range: part.range(),
                    kind: shape.kind,
                });
            }
            if from > text.len() {
                break;
            }
        }
    }
    spans
}

/// A match in the middle of a longer run of letters and digits is something else. Korean letters do
/// not count as part of the run, because particles follow a word without a space.
fn is_word(text: &str, start: usize, end: usize) -> bool {
    let joins = |c: char| c.is_ascii_alphanumeric();
    let first = text[start..].chars().next();
    let last = text[..end].chars().next_back();
    !(first.is_some_and(joins) && text[..start].chars().next_back().is_some_and(joins)
        || last.is_some_and(joins) && text[end..].chars().next().is_some_and(joins))
}

fn digits(text: &str) -> Vec<u32> {
    text.chars().filter_map(|c| c.to_digit(10)).collect()
}

/// Letters in both cases and digits, without the marks of a program symbol or a path.
fn looks_random(text: &str) -> bool {
    let body = text.trim_end_matches('=');
    let upper = body.bytes().filter(u8::is_ascii_uppercase).count();
    let lower = body.bytes().filter(u8::is_ascii_lowercase).count();
    let number = body.bytes().filter(u8::is_ascii_digit).count();
    let is_symbol = ["_Z", "__Z", "_R", "__R", "_$s", "$s", "_T0"]
        .iter()
        .any(|start| body.starts_with(start));
    let changes = body
        .as_bytes()
        .windows(2)
        .filter(|pair| class(pair[0]) != class(pair[1]))
        .count();
    let is_path = body.matches('/').count() >= 2 && body.split('/').all(|part| part.len() < 20);
    !is_symbol && !is_path && upper >= 2 && lower >= 2 && number >= 2 && changes * 4 >= body.len()
}

fn class(byte: u8) -> u8 {
    match byte {
        b'A'..=b'Z' => 0,
        b'a'..=b'z' => 1,
        b'0'..=b'9' => 2,
        _ => 3,
    }
}

/// Korean resident numbers. Since 2020 the last digits are random, so only the date is checked when
/// the number is written with its dash. Without one it has to pass the old checksum too.
fn is_resident_number(text: &str) -> bool {
    let number = digits(text);
    let (Some(month), Some(day)) = (
        number.get(2..4).map(|pair| pair[0] * 10 + pair[1]),
        number.get(4..6).map(|pair| pair[0] * 10 + pair[1]),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    if text.contains(['-', '*']) {
        return true;
    }
    let weights = [2, 3, 4, 5, 6, 7, 8, 9, 2, 3, 4, 5];
    let sum: u32 = number
        .iter()
        .zip(weights)
        .map(|(digit, weight)| digit * weight)
        .sum();
    number.len() == 13 && number.last() == Some(&((11 - sum % 11) % 10))
}

fn is_ssn(text: &str) -> bool {
    !(text.starts_with("000") || text.starts_with("666") || text.starts_with('9'))
        && !text.contains("-00-")
        && !text.ends_with("0000")
}

fn is_card(text: &str) -> bool {
    let number = digits(text);
    if !(13..=19).contains(&number.len()) || !matches!(number[0], 2..=6 | 9) {
        return false;
    }
    let sum: u32 = number
        .iter()
        .rev()
        .enumerate()
        .map(|(index, digit)| match index % 2 {
            0 => *digit,
            _ => (digit * 2) / 10 + (digit * 2) % 10,
        })
        .sum();
    sum.is_multiple_of(10) && number.iter().any(|digit| *digit != number[0])
}

fn is_iban(text: &str) -> bool {
    let plain: Vec<u8> = text.bytes().filter(|byte| *byte != b' ').collect();
    if !(15..=34).contains(&plain.len()) {
        return false;
    }
    let (head, body) = plain.split_at(4);
    body.iter()
        .chain(head)
        .fold(0_u32, |rest, byte| match byte {
            b'0'..=b'9' => (rest * 10 + u32::from(byte - b'0')) % 97,
            _ => (rest * 100 + u32::from(byte.saturating_sub(b'A')) + 10) % 97,
        })
        == 1
}

fn is_someone(text: &str) -> bool {
    !matches!(
        text.trim(),
        "Shared" | "Public" | "Default" | "runner" | "runneradmin" | "linuxbrew" | "..." | "$USER"
    ) && !text.starts_with("[masked")
}

/// Words that stand before an address or a number as a name does.
fn is_korean_name(text: &str) -> bool {
    const WORDS: [&str; 14] = [
        "이용자",
        "이메일",
        "주문자",
        "신청자",
        "구매자",
        "예약자",
        "연락처",
        "임직원",
        "고객사",
        "지원팀",
        "인사팀",
        "소비자",
        "배송지",
        "수신자",
    ];
    !WORDS.contains(&text)
}

fn is_public_address(text: &str) -> bool {
    let parts: Vec<u32> = text
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect();
    let [a, b, c, d] = parts[..] else {
        return false;
    };
    let private = a == 10
        || a == 127
        || a == 0
        || a >= 224
        || (a == 192 && b == 168)
        || (a == 172 && (16..32).contains(&b))
        || (a == 169 && b == 254);
    let version = c == 0 && d == 0;
    [a, b, c, d].iter().all(|part| *part < 256) && !private && !version
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_is_in_use() {
        assert_eq!(shapes().len(), RULES.len());
        for (shape, rule) in shapes().iter().zip(RULES) {
            assert!(shape.pattern.is_some(), "{}", rule.0);
        }
    }
}
