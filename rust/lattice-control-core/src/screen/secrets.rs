use std::ops::Range;

use serde::{Deserialize, Serialize};

/// What a hidden value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// Passwords, one-time codes and card check codes.
    Password,
    CreditCard,
    /// API keys, session tokens and private keys.
    Token,
    /// Resident, licence, passport, phone and account numbers and addresses.
    PersonalId,
}

impl SecretKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::CreditCard => "credit_card",
            Self::Token => "token",
            Self::PersonalId => "personal_id",
        }
    }
}

/// A secret in a text, by its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Finding {
    pub kind: SecretKind,
    pub span: Range<usize>,
}

const LABELS: [(&str, SecretKind); 42] = [
    ("verification code", SecretKind::Password),
    ("security code", SecretKind::Password),
    ("passphrase", SecretKind::Password),
    ("passcode", SecretKind::Password),
    ("password", SecretKind::Password),
    ("passwd", SecretKind::Password),
    ("pwd", SecretKind::Password),
    ("pin", SecretKind::Password),
    ("otp", SecretKind::Password),
    ("cvc", SecretKind::Password),
    ("cvv", SecretKind::Password),
    ("비밀번호 확인", SecretKind::Password),
    ("비밀번호", SecretKind::Password),
    ("패스워드", SecretKind::Password),
    ("비번", SecretKind::Password),
    ("암호", SecretKind::Password),
    ("인증번호", SecretKind::Password),
    ("인증 번호", SecretKind::Password),
    ("인증코드", SecretKind::Password),
    ("인증 코드", SecretKind::Password),
    ("보안코드", SecretKind::Password),
    ("보안 코드", SecretKind::Password),
    ("secret access key", SecretKind::Token),
    ("client secret", SecretKind::Token),
    ("client_secret", SecretKind::Token),
    ("secret key", SecretKind::Token),
    ("access key", SecretKind::Token),
    ("access token", SecretKind::Token),
    ("api key", SecretKind::Token),
    ("api_key", SecretKind::Token),
    ("apikey", SecretKind::Token),
    ("secret", SecretKind::Token),
    ("token", SecretKind::Token),
    ("bearer", SecretKind::Token),
    ("시크릿", SecretKind::Token),
    ("토큰", SecretKind::Token),
    ("카드번호", SecretKind::CreditCard),
    ("주민등록번호", SecretKind::PersonalId),
    ("주민번호", SecretKind::PersonalId),
    ("여권번호", SecretKind::PersonalId),
    ("면허번호", SecretKind::PersonalId),
    ("계좌번호", SecretKind::PersonalId),
];

const TOKEN_PREFIXES: [&str; 24] = [
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "pk_live_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "hf_",
    "npm_",
    "pypi-",
];

/// Characters that are not drawn or that change the reading order.
pub(super) fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}'
    )
}

/// Full-width forms as their ordinary characters.
pub(super) fn narrow(c: char) -> char {
    match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
        '\u{3000}' | '\u{a0}' | '\u{2007}' | '\u{202f}' => ' ',
        '‐' | '‑' | '‒' | '–' | '—' | '−' => '-',
        _ => c,
    }
}

fn digit_lookalike(c: char) -> Option<char> {
    match c {
        'O' | 'o' | 'Q' | 'D' => Some('0'),
        'l' | 'I' | '|' | 'i' => Some('1'),
        'Z' | 'z' => Some('2'),
        'S' | 's' => Some('5'),
        'B' => Some('8'),
        _ => None,
    }
}

/// The visible characters of a text with their place in it.
struct Chars {
    all: Vec<(usize, char)>,
    end: usize,
}

impl Chars {
    fn new(text: &str) -> Self {
        Self {
            all: text
                .char_indices()
                .filter(|(_, c)| !is_invisible(*c))
                .map(|(at, c)| (at, narrow(c)))
                .collect(),
            end: text.len(),
        }
    }

    fn get(&self, index: usize) -> Option<char> {
        self.all.get(index).map(|(_, c)| *c)
    }

    fn before(&self, index: usize) -> Option<char> {
        index.checked_sub(1).and_then(|index| self.get(index))
    }

    fn span(&self, range: &Range<usize>) -> Range<usize> {
        let at = |index: usize| self.all.get(index).map_or(self.end, |(at, _)| *at);
        at(range.start)..at(range.end)
    }

    fn text(&self, range: Range<usize>) -> String {
        self.all[range].iter().map(|(_, c)| *c).collect()
    }

    /// Reads letters that recognition confused with digits inside numbers.
    fn with_digits_restored(mut self) -> Self {
        let mut start = 0;
        while start < self.all.len() {
            let part = |c: char| c.is_ascii_alphanumeric() || c == '|';
            let length = self.all[start..]
                .iter()
                .take_while(|(_, c)| part(*c))
                .count();
            let word = &mut self.all[start..start + length];
            let restorable = word
                .iter()
                .all(|(_, c)| c.is_ascii_digit() || digit_lookalike(*c).is_some());
            if restorable {
                for (_, c) in word {
                    *c = digit_lookalike(*c).unwrap_or(*c);
                }
            }
            start += length.max(1);
        }
        self
    }
}

fn is_gap(c: char) -> bool {
    matches!(c, ' ' | '\t' | '-' | '.' | '·')
}

/// Groups of digits that are separated by at most three gap characters.
fn digit_groups(chars: &Chars, start: usize) -> Vec<Range<usize>> {
    let mut groups = Vec::new();
    let mut at = start;
    loop {
        let from = at;
        while chars.get(at).is_some_and(|c| c.is_ascii_digit()) {
            at += 1;
        }
        if at == from {
            return groups;
        }
        groups.push(from..at);
        let gap = (0..3)
            .take_while(|offset| chars.get(at + offset).is_some_and(is_gap))
            .count();
        if gap == 0 {
            return groups;
        }
        at += gap;
    }
}

fn luhn(digits: &str) -> bool {
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(index, byte)| {
            let digit = u32::from(byte - b'0');
            match (index % 2, digit * 2) {
                (0, _) => digit,
                (_, double) if double > 9 => double - 9,
                (_, double) => double,
            }
        })
        .sum();
    sum.is_multiple_of(10) && digits.bytes().any(|byte| byte != b'0')
}

fn is_birth_date(digits: &str) -> bool {
    let part = |range: Range<usize>| digits.get(range).and_then(|p| p.parse::<u32>().ok());
    part(2..4).is_some_and(|month| (1..=12).contains(&month))
        && part(4..6).is_some_and(|day| (1..=31).contains(&day))
}

fn classify_groups(parts: &[&str]) -> Option<SecretKind> {
    let sizes: Vec<usize> = parts.iter().map(|part| part.len()).collect();
    let whole = parts.concat();
    let first = parts.first().copied().unwrap_or("");
    match sizes.as_slice() {
        [6, 7] if is_birth_date(first) => return Some(SecretKind::PersonalId),
        [13] if is_birth_date(&whole) => return Some(SecretKind::PersonalId),
        [2, 2, 6, 2] => return Some(SecretKind::PersonalId),
        [3, 3 | 4, 4] | [10 | 11] if whole.starts_with("01") => {
            return Some(SecretKind::PersonalId)
        }
        [2, 3 | 4, 4] if whole.starts_with("02") => return Some(SecretKind::PersonalId),
        [3, 3 | 4, 4] if whole.starts_with('0') => return Some(SecretKind::PersonalId),
        [2, 2, 3 | 4, 4] if whole.starts_with("8210") => return Some(SecretKind::PersonalId),
        [4, 4, 4, 4] | [4, 6, 5] => return Some(SecretKind::CreditCard),
        _ => {}
    }
    let card_shape = matches!(sizes.as_slice(), [13..=19] | [4, 6, 4])
        || (sizes.len() >= 4 && sizes[..sizes.len() - 1].iter().all(|size| *size == 4));
    (card_shape && (13..=19).contains(&whole.len()) && luhn(&whole))
        .then_some(SecretKind::CreditCard)
}

fn numbers(chars: &Chars, found: &mut Vec<Finding>) {
    let mut at = 0;
    while at < chars.all.len() {
        let starts = chars.get(at).is_some_and(|c| c.is_ascii_digit())
            && !chars.before(at).is_some_and(|c| c.is_ascii_alphanumeric());
        if !starts {
            at += 1;
            continue;
        }
        let groups = digit_groups(chars, at);
        let texts: Vec<String> = groups.iter().map(|g| chars.text(g.clone())).collect();
        let mut index = 0;
        while index < groups.len() {
            let longest = (index + 1..=groups.len().min(index + 5))
                .rev()
                .find_map(|end| {
                    let parts: Vec<&str> = texts[index..end].iter().map(String::as_str).collect();
                    classify_groups(&parts).map(|kind| (kind, end))
                });
            let Some((kind, end)) = longest else {
                index += 1;
                continue;
            };
            found.push(Finding {
                kind,
                span: chars.span(&(groups[index].start..groups[end - 1].end)),
            });
            index = end;
        }
        partly_hidden(chars, &groups, &texts, found);
        at = groups.last().map_or(at + 1, |group| group.end);
    }
}

/// A resident number whose tail is already starred still names the person.
fn partly_hidden(
    chars: &Chars,
    groups: &[Range<usize>],
    texts: &[String],
    found: &mut Vec<Finding>,
) {
    for (pair, text) in groups.windows(2).zip(texts) {
        let [birth, tail] = pair else { continue };
        let starred = chars
            .get(tail.end)
            .is_some_and(|c| matches!(c, '*' | '•' | '●' | 'X' | 'x'));
        if text.len() == 6 && tail.len() < 7 && starred && is_birth_date(text) {
            found.push(Finding {
                kind: SecretKind::PersonalId,
                span: chars.span(&(birth.start..tail.end)),
            });
        }
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '~' | '@' | '%')
}

fn is_random(word: &str) -> bool {
    let has = |test: fn(&u8) -> bool| word.as_bytes().iter().any(test);
    let hex = word.len() >= 32 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
    let mixed = word.len() >= 24
        && !word.contains('.')
        && has(u8::is_ascii_digit)
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase);
    hex || mixed
}

fn is_passport(word: &str) -> bool {
    let bytes = word.as_bytes();
    let letter = bytes
        .first()
        .is_some_and(|byte| matches!(byte, b'M' | b'S' | b'R' | b'O' | b'D' | b'G' | b'P'));
    let digits =
        bytes.iter().skip(1).enumerate().all(|(index, byte)| {
            byte.is_ascii_digit() || (index == 3 && byte.is_ascii_uppercase())
        });
    bytes.len() == 9 && letter && digits
}

fn is_email(word: &str) -> bool {
    word.split_once('@').is_some_and(|(name, host)| {
        !name.is_empty()
            && host
                .rsplit_once('.')
                .is_some_and(|(domain, top)| !domain.is_empty() && top.len() >= 2)
    })
}

fn words(chars: &Chars, found: &mut Vec<Finding>) {
    let mut at = 0;
    while at < chars.all.len() {
        let length = chars.all[at..]
            .iter()
            .take_while(|(_, c)| is_token_char(*c))
            .count();
        if length == 0 {
            at += 1;
            continue;
        }
        let word = chars.text(at..at + length);
        let word = word.trim_end_matches(['.', '-']);
        let prefix = TOKEN_PREFIXES.iter().find_map(|prefix| {
            word.match_indices(prefix)
                .map(|(start, _)| start)
                .find(|start| {
                    let bounded = !word[..*start].ends_with(|c: char| c.is_ascii_alphanumeric());
                    bounded && word.len() - start >= prefix.len() + 12
                })
        });
        let web_token = word.starts_with("eyJ") && word.matches('.').count() == 2;
        let kind = if prefix.is_some() || web_token || is_random(word) {
            Some(SecretKind::Token)
        } else if is_email(word) || is_passport(word) {
            Some(SecretKind::PersonalId)
        } else {
            None
        };
        if let Some(kind) = kind {
            found.push(Finding {
                kind,
                span: chars.span(&(at..at + word.len())),
            });
        }
        at += length;
    }
}

fn label_at(lower: &[char], at: usize) -> Option<(usize, SecretKind)> {
    LABELS.iter().find_map(|(label, kind)| {
        let length = label.chars().count();
        let matches = lower
            .get(at..at + length)
            .is_some_and(|part| part.iter().copied().eq(label.chars()));
        let ascii = label.is_ascii();
        let bounded = |c: Option<&char>| !ascii || c.is_none_or(|c| !c.is_ascii_alphanumeric());
        let open = bounded(at.checked_sub(1).and_then(|index| lower.get(index)));
        (matches && open && bounded(lower.get(at + length))).then_some((length, *kind))
    })
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '"' | '\'' | '`' | '“' | '”' | '*' | '(' | '[')
}

/// Finds values that a label such as `Password:` announces.
fn labelled(chars: &Chars, found: &mut Vec<Finding>) {
    let lower: Vec<char> = chars
        .all
        .iter()
        .map(|(_, c)| c.to_ascii_lowercase())
        .collect();
    let mut at = 0;
    while at < lower.len() {
        let Some((length, kind)) = label_at(&lower, at) else {
            at += 1;
            continue;
        };
        at += length;
        let mut cursor = at;
        let mut separated = false;
        while let Some(c) = chars.get(cursor) {
            if matches!(c, ':' | '=' | '\t' | '\n' | '\r' | '>') {
                separated = true;
            } else if !is_blank(c) && c != ')' && c != ']' {
                break;
            }
            cursor += 1;
        }
        if !separated {
            let particle = |index: usize| chars.get(index).is_some_and(|c| "은는이가".contains(c));
            if particle(cursor) && chars.get(cursor + 1) == Some(' ') {
                cursor += 2;
            }
            if lower.get(cursor..cursor + 3) == Some(&['i', 's', ' ']) {
                cursor += 3;
            }
        }
        let Some(value) = value_at(chars, &lower, cursor, kind, separated) else {
            continue;
        };
        found.push(Finding {
            kind,
            span: chars.span(&value),
        });
        at = value.end;
    }
}

fn value_at(
    chars: &Chars,
    lower: &[char],
    start: usize,
    kind: SecretKind,
    separated: bool,
) -> Option<Range<usize>> {
    let numeric = matches!(kind, SecretKind::CreditCard | SecretKind::PersonalId);
    let length = chars
        .all
        .get(start..)?
        .iter()
        .take_while(|(_, c)| {
            let inside = !matches!(c, ' ' | '\t' | '\n' | '\r');
            inside || (numeric && matches!(c, ' ' | '\t'))
        })
        .count();
    if length == 0 || label_at(lower, start).is_some() {
        return None;
    }
    let range = start..start + length;
    let value = chars.text(range.clone());
    let telling = value.chars().count() >= 4 && value.contains(|c: char| c.is_ascii_digit());
    let wanted = if numeric {
        telling
    } else {
        separated || telling
    };
    wanted.then_some(range)
}

fn private_keys(text: &str, found: &mut Vec<Finding>) {
    let mut from = 0;
    while let Some(start) = text[from..].find("-----BEGIN").map(|at| from + at) {
        let end = text[start..]
            .find("-----END")
            .map_or(text.len(), |at| start + at);
        if text[start..end].contains("PRIVATE KEY") {
            found.push(Finding {
                kind: SecretKind::Token,
                span: start..end,
            });
        }
        from = end.max(start + 1);
    }
}

/// Keeps words such as `Oil Bill` from being taken for a number.
fn is_mostly_digits(text: &str) -> bool {
    let signs = text.chars().map(narrow);
    let signs: Vec<char> = signs.filter(|c| c.is_alphanumeric() || *c == '|').collect();
    signs.iter().filter(|c| c.is_ascii_digit()).count() * 2 >= signs.len()
}

/// Finds the secrets of `text`, in order and without overlaps.
pub(super) fn find(text: &str, recognized: bool) -> Vec<Finding> {
    let mut found = Vec::new();
    let chars = Chars::new(text);
    words(&chars, &mut found);
    labelled(&chars, &mut found);
    private_keys(text, &mut found);
    numbers(&chars, &mut found);
    if recognized {
        let mut restored = Vec::new();
        numbers(&chars.with_digits_restored(), &mut restored);
        found.extend(
            restored
                .into_iter()
                .filter(|finding| is_mostly_digits(&text[finding.span.clone()])),
        );
    }
    found.sort_by_key(|finding| (finding.span.start, finding.span.end));
    let mut merged: Vec<Finding> = Vec::new();
    for finding in found {
        match merged.last_mut() {
            Some(last) if finding.span.start < last.span.end => {
                last.span.end = last.span.end.max(finding.span.end);
                last.kind = last.kind.min(finding.kind);
            }
            _ => merged.push(finding),
        }
    }
    merged
}

/// Kind of secret that a label standing alone announces.
pub(super) fn label_alone(text: &str) -> Option<SecretKind> {
    let chars = Chars::new(text);
    let word = chars.text(0..chars.all.len()).to_ascii_lowercase();
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    LABELS
        .iter()
        .find_map(|(label, kind)| (word == *label).then_some(*kind))
}

/// Whether `text` could be the next line of a token that was cut off.
pub(super) fn continues_token(text: &str) -> bool {
    let text = text.trim();
    text.len() >= 6
        && text
            .chars()
            .all(|c| is_token_char(c) || matches!(c, '/' | '='))
        && text.contains(|c: char| c.is_ascii_digit())
}
