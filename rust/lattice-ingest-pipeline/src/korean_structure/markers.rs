use super::path::{ClauseKind, ClauseNumber};

const ITEM_LETTERS: [char; 28] = [
    '가', '나', '다', '라', '마', '바', '사', '아', '자', '차', '카', '타', '파', '하', '거', '너',
    '더', '러', '머', '버', '서', '어', '저', '처', '커', '터', '퍼', '허',
];
const TITLE_LIMIT: usize = 120;

/// Words that show that a clause number is mentioned and not introduced.
const MENTION_WORDS: [&str; 29] = [
    "및 ",
    "또는 ",
    "내지 ",
    "규정에",
    "규정을",
    "규정은",
    "규정 ",
    "각 호",
    "각호",
    "각 항",
    "각항",
    "본문",
    "단서",
    "전단",
    "후단",
    "중 ",
    "에도",
    "이나 ",
    "부터 ",
    "까지 ",
    "와 ",
    "과 ",
    "에 ",
    "의 ",
    "을 ",
    "를 ",
    "ㆍ",
    "·",
    "~",
];
/// Particles that are attached to a mentioned clause.
const PARTICLES: [&str; 13] = [
    "에", "의", "을", "를", "과", "와", "은", "는", "이나", "부터", "까지", "으로", ",",
];

pub(super) fn item_index(letter: char) -> Option<u32> {
    let index = ITEM_LETTERS.iter().position(|known| *known == letter)?;
    u32::try_from(index + 1).ok()
}

pub(super) fn item_letter(index: u32) -> Option<char> {
    let index = usize::try_from(index).ok()?.checked_sub(1)?;
    ITEM_LETTERS.get(index).copied()
}

/// Number of a circled digit from ① to ㊿.
pub(super) fn circled(c: char) -> Option<u32> {
    let code = u32::from(c);
    match code {
        0x2460..=0x2473 => Some(code - 0x2460 + 1),
        0x3251..=0x325F => Some(code - 0x3251 + 21),
        0x32B1..=0x32BF => Some(code - 0x32B1 + 36),
        _ => None,
    }
}

pub(super) fn digits(text: &str) -> Option<(u32, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    if end == 0 || end > 4 {
        return None;
    }
    let value: u32 = text[..end].parse().ok()?;
    (value > 0).then_some((value, &text[end..]))
}

pub(super) fn branch(text: &str) -> (Option<u32>, &str) {
    match text.strip_prefix('의').and_then(digits) {
        Some((number, rest)) => (Some(number), rest),
        None => (None, text),
    }
}

/// Reads 제N followed by `unit` and an optional 의N.
pub(super) fn unit(text: &str, unit: char) -> Option<(ClauseNumber, &str)> {
    let rest = text.strip_prefix('제')?.trim_start_matches(' ');
    let (main, rest) = digits(rest)?;
    let rest = rest.trim_start_matches(' ').strip_prefix(unit)?;
    let (branch, rest) = branch(rest);
    Some((ClauseNumber { main, branch }, rest))
}

/// Text inside the bracket that opens `text`, with the text after it.
pub(super) fn bracketed(text: &str) -> Option<(&str, &str)> {
    let open = text.chars().next()?;
    let close = match open {
        '(' => ')',
        '（' => '）',
        '【' => '】',
        '[' => ']',
        '〔' => '〕',
        '<' => '>',
        '〈' => '〉',
        _ => return None,
    };
    let mut depth = 0usize;
    for (count, (at, c)) in text.char_indices().enumerate() {
        if count > TITLE_LIMIT {
            return None;
        }
        if c == open {
            depth += 1;
        } else if c == '\n'
            && text[at + 1..]
                .trim_start_matches(' ')
                .starts_with(['제', '\n'])
        {
            return None;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                let inner = &text[open.len_utf8()..at];
                return Some((inner, &text[at + c.len_utf8()..]));
            }
        }
    }
    None
}

pub(super) fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Label after 부칙, as in `<제1234호, 2020. 1. 1.>`.
pub(super) fn supplement_label(text: &str) -> (Option<String>, &str) {
    let ahead = text.trim_start_matches([' ', '\u{a0}']);
    match bracketed(ahead) {
        Some((label, rest)) if ahead.starts_with(['<', '〈', '(']) => {
            (Some(squeeze(label)).filter(|label| !label.is_empty()), rest)
        }
        _ => (None, text),
    }
}

/// A clause that starts at the beginning of a line.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Marker {
    pub kind: ClauseKind,
    pub number: ClauseNumber,
    /// Last number when one line deletes several articles.
    pub through: Option<u32>,
    pub title: Option<String>,
    /// Bytes from the start of the marker to the clause text.
    pub length: usize,
}

fn mentions(rest: &str, titled: bool, attached: bool) -> bool {
    if attached && PARTICLES.iter().any(|word| rest.starts_with(word)) {
        return true;
    }
    let ahead = rest.trim_start_matches([' ', '\u{a0}']);
    let continues = |unit_name| unit(ahead, unit_name).is_some();
    if ['항', '호'].into_iter().any(continues)
        || (!titled && ['조', '장', '절', '관'].into_iter().any(continues))
    {
        return true;
    }
    MENTION_WORDS.iter().any(|word| ahead.starts_with(word))
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{a0}' | '\u{3000}' | '*')
}

fn deleted_range(text: &str) -> Option<(ClauseNumber, u32, &str)> {
    let (first, rest) = unit(text, '조')?;
    let joined = rest.trim_start();
    let (closing, after) = match joined.strip_prefix("부터") {
        Some(after) => ("까지", after),
        None => ("", joined.strip_prefix("및")?),
    };
    let (last, rest) = unit(after.trim_start(), '조')?;
    let rest = rest.strip_prefix(closing)?.trim_start();
    let plain = first.branch.is_none() && last.branch.is_none();
    let span = last.main.checked_sub(first.main)?;
    let adjacent = !closing.is_empty() || span == 1;
    (plain && adjacent && (1..=500).contains(&span) && rest.starts_with("삭제"))
        .then_some((first, last.main, rest))
}

fn article(text: &str) -> Option<Marker> {
    if let Some((number, through, rest)) = deleted_range(text) {
        return Some(Marker {
            kind: ClauseKind::Article,
            number,
            through: Some(through),
            title: None,
            length: text.len() - rest.len(),
        });
    }
    let (number, rest) = unit(text, '조')?;
    let ahead = rest.trim_start_matches(is_blank);
    let (title, rest) = match bracketed(ahead) {
        Some((title, after)) if !ahead.starts_with(['<', '〈']) => (Some(squeeze(title)), after),
        _ => (None, rest),
    };
    let first = rest.chars().next();
    let attached = first.is_some_and(|c| !c.is_whitespace() && c != '*');
    let opens = first.is_some_and(|c| circled(c).is_some());
    if mentions(rest, title.is_some(), attached) || (title.is_none() && attached && !opens) {
        return None;
    }
    Some(Marker {
        kind: ClauseKind::Article,
        number,
        through: None,
        title,
        length: text.len() - rest.trim_start_matches(is_blank).len(),
    })
}

fn group(text: &str) -> Option<Marker> {
    let kinds = [
        ClauseKind::Part,
        ClauseKind::Chapter,
        ClauseKind::Section,
        ClauseKind::Subsection,
    ];
    let (kind, number, rest) = kinds.into_iter().find_map(|kind| {
        let (number, rest) = unit(text, kind.unit())?;
        Some((kind, number, rest))
    })?;
    let line = rest.lines().next().unwrap_or("");
    let attached = line.chars().next().is_some_and(|c| !is_blank(c));
    if attached || mentions(line, false, false) || line.trim_end().ends_with(['.', ',']) {
        return None;
    }
    let title = squeeze(line.trim_matches(is_blank));
    Some(Marker {
        kind,
        number,
        through: None,
        title: (!title.is_empty()).then_some(title),
        length: text.len() - rest.len() + line.len(),
    })
}

fn supplement(text: &str) -> Option<Marker> {
    let rest = text.strip_prefix('부')?.trim_start_matches(is_blank);
    let rest = rest.strip_prefix('칙')?;
    let (title, rest) = supplement_label(rest);
    let line = rest.lines().next().unwrap_or("");
    line.trim_matches(is_blank).is_empty().then(|| Marker {
        kind: ClauseKind::Supplement,
        number: ClauseNumber::new(1),
        through: None,
        title,
        length: text.len() - rest.len(),
    })
}

fn appendix(text: &str) -> Option<Marker> {
    let (label, rest) = text
        .starts_with('[')
        .then(|| bracketed(text))
        .flatten()
        .filter(|(label, _)| label.starts_with("별표") || label.starts_with("별지"))?;
    let main = label
        .find(|c: char| c.is_ascii_digit())
        .and_then(|at| digits(&label[at..]))
        .map_or(1, |(number, _)| number);
    Some(Marker {
        kind: ClauseKind::Appendix,
        number: ClauseNumber::new(main),
        through: None,
        title: Some(squeeze(label)),
        length: text.len() - rest.len(),
    })
}

/// A paragraph sign, which can also follow an article heading directly.
pub(super) fn paragraph(text: &str) -> Option<Marker> {
    let sign = text.chars().next()?;
    let number = circled(sign)?;
    let rest = &text[sign.len_utf8()..];
    let line = rest.lines().next().unwrap_or("");
    let listed_with_others = ["및 ", "또는 ", "내지 ", "부터 ", "~", "·", "ㆍ", ","]
        .iter()
        .any(|word| line.trim_start().starts_with(word));
    let attached = PARTICLES.iter().any(|word| {
        line.strip_prefix(word)
            .is_some_and(|tail| tail.starts_with(' '))
    });
    if attached || (listed_with_others && !line.contains("삭제")) {
        return None;
    }
    let (title, rest) = match bracketed(rest) {
        Some((title, after)) if rest.starts_with('(') => (Some(squeeze(title)), after),
        _ => (None, rest),
    };
    Some(Marker {
        kind: ClauseKind::Paragraph,
        number: ClauseNumber::new(number),
        through: None,
        title,
        length: text.len() - rest.trim_start_matches(is_blank).len(),
    })
}

fn listed(kind: ClauseKind, main: u32, after: &str, text: &str) -> Option<Marker> {
    let (branch, rest) = branch(after);
    let rest = rest.strip_prefix('.')?;
    let body = rest.trim_start_matches(is_blank);
    let is_date = digits(body).is_some_and(|(_, tail)| tail.trim_start().starts_with('.'));
    if is_date || body.starts_with(['.', ',']) {
        return None;
    }
    if rest.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    Some(Marker {
        kind,
        number: ClauseNumber { main, branch },
        through: None,
        title: None,
        length: text.len() - body.len(),
    })
}

fn subparagraph(text: &str) -> Option<Marker> {
    let (main, after) = digits(text)?;
    if main > 999 {
        return None;
    }
    listed(ClauseKind::Subparagraph, main, after, text)
}

fn item(text: &str) -> Option<Marker> {
    let letter = text.chars().next()?;
    let main = item_index(letter)?;
    listed(ClauseKind::Item, main, &text[letter.len_utf8()..], text)
}

/// Reads the marker at the start of `text`, which starts a line.
pub(super) fn marker(text: &str) -> Option<Marker> {
    article(text)
        .or_else(|| group(text))
        .or_else(|| supplement(text))
        .or_else(|| appendix(text))
        .or_else(|| paragraph(text))
        .or_else(|| subparagraph(text))
        .or_else(|| item(text))
}

/// Whether a line of a table of contents ends in a leader and a page number.
pub(super) fn has_page_leader(line: &str) -> bool {
    let line = line.trim_end();
    let head = line.trim_end_matches(|c: char| c.is_ascii_digit());
    if head.len() == line.len() {
        return false;
    }
    let leader = |c: char| matches!(c, '.' | '·' | '…' | '‥' | 'ㆍ' | '⋯' | '-' | '_');
    head.ends_with('\t')
        || head
            .chars()
            .rev()
            .filter(|c| *c != ' ')
            .take_while(|c| leader(*c))
            .map(|c| if c == '…' || c == '⋯' { 3 } else { 1 })
            .sum::<usize>()
            >= 3
}
