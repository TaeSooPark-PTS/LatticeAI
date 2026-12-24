use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::markers::{digits, marker, squeeze};
use super::path::ClauseKind;

/// A footnote and the place in the body that points to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Footnote {
    pub number: u32,
    /// Bytes of the mark in the body.
    pub mark: Range<usize>,
    /// Bytes of the note without its number.
    pub body: Range<usize>,
}

/// One entry of the reference list of a paper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BibliographyEntry {
    /// Number in front of the entry, when it has one.
    pub label: Option<u32>,
    /// Heading inside the list, such as 국내문헌.
    pub group: Option<String>,
    pub text: String,
    pub span: Range<usize>,
}

fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive(['\n', '\u{c}'])
        .scan(0usize, |at, line| {
            let start = *at;
            *at += line.len();
            Some((start, line))
        })
}

/// Reads `1)`, `주1)`, `각주 1)` or `[^1]:` at the start of a line.
fn definition(line: &str) -> Option<(u32, usize, bool)> {
    let body = line.trim_start();
    if let Some(rest) = body.strip_prefix("[^") {
        let (number, rest) = digits(rest)?;
        let rest = rest.strip_prefix("]:")?;
        return Some((number, line.len() - rest.len(), true));
    }
    let rest = body
        .strip_prefix("각주")
        .or_else(|| body.strip_prefix('주'));
    let (number, rest) = digits(rest.unwrap_or(body).trim_start())?;
    let rest = rest.strip_prefix(')')?;
    (!rest.trim().is_empty()).then_some((number, line.len() - rest.len(), false))
}

struct Mark {
    number: u32,
    span: Range<usize>,
    bracketed: bool,
}

/// Finds marks like `…이다.1)` that are attached to the word before them.
fn marks(line: &str, at: usize) -> Vec<Mark> {
    let mut found = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = line[cursor..].find(|c: char| c.is_ascii_digit()) {
        let start = cursor + offset;
        let Some((number, rest)) = digits(&line[start..]) else {
            cursor = start
                + line[start..]
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(line.len() - start);
            continue;
        };
        cursor = line.len() - rest.len();
        let before = &line[..start];
        if let Some(open) = before.strip_suffix("[^") {
            if rest.starts_with(']') && !rest.starts_with("]:") {
                let span = at + open.len()..at + cursor + 1;
                found.push(Mark {
                    number,
                    span,
                    bracketed: true,
                });
            }
            continue;
        }
        let depth = before.matches('(').count() > before.matches(')').count();
        let attached = before.chars().next_back().is_some_and(|c| {
            ('가'..='힣').contains(&c)
                || matches!(c, '.' | ',' | '"' | '”' | '’' | '」' | '』' | ')')
        });
        let ordinal = before.ends_with(['제', '주']);
        if rest.starts_with(')') && attached && !depth && !ordinal {
            let span = at + start..at + cursor + 1;
            found.push(Mark {
                number,
                span,
                bracketed: false,
            });
        }
    }
    found
}

/// Pairs every footnote with the nearest earlier mark of the same number.
///
/// A numbered line without such a mark is an ordinary list and is left out.
pub fn footnotes(text: &str) -> Vec<Footnote> {
    let mut open: Vec<Mark> = Vec::new();
    let mut found: Vec<Footnote> = Vec::new();
    let mut current = false;
    for (at, line) in lines(text) {
        let content = line.trim_end();
        let defined = definition(content).and_then(|(number, length, bracketed)| {
            let slot = open
                .iter()
                .rposition(|mark| mark.number == number && mark.bracketed == bracketed)?;
            Some((open.remove(slot), length))
        });
        if let Some((mark, length)) = defined {
            let lead = content[length..].len() - content[length..].trim_start().len();
            found.push(Footnote {
                number: mark.number,
                mark: mark.span,
                body: at + length + lead..at + content.len(),
            });
            current = !line.ends_with('\u{c}');
            continue;
        }
        let ends = content.trim().is_empty()
            || content.starts_with('#')
            || marker(content.trim_start()).is_some_and(|m| m.kind <= ClauseKind::Article);
        if ends {
            current = false;
        }
        if current {
            if let Some(note) = found.last_mut() {
                note.body.end = at + content.len();
            }
            current = !line.ends_with('\u{c}');
        } else {
            open.extend(marks(content, at));
        }
    }
    found
}

fn heading_word(line: &str) -> String {
    line.trim()
        .trim_start_matches(|c: char| {
            matches!(
                c,
                '#' | '*' | '<' | '[' | '【' | 'Ⅰ'..='Ⅻ' | '.' | ' ' | '■' | '▣'
            ) || c.is_ascii_digit()
        })
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

fn starts_list(line: &str) -> bool {
    matches!(
        heading_word(line).as_str(),
        "참고문헌" | "인용문헌" | "참고자료" | "references" | "bibliography"
    )
}

fn ends_list(line: &str) -> bool {
    let word = heading_word(line);
    let titled = [
        "부록",
        "국문초록",
        "국문요약",
        "abstract",
        "appendix",
        "감사의글",
        "저자소개",
    ]
    .iter()
    .any(|name| {
        word.strip_prefix(name)
            .is_some_and(|rest| rest.chars().count() <= 3)
    });
    titled
        || marker(line.trim_start()).is_some_and(|found| {
            matches!(
                found.kind,
                ClauseKind::Part | ClauseKind::Chapter | ClauseKind::Article | ClauseKind::Appendix
            )
        })
}

fn label(line: &str) -> Option<(u32, &str)> {
    if let Some(rest) = line.strip_prefix('[') {
        let (number, rest) = digits(rest)?;
        return Some((number, rest.strip_prefix(']')?));
    }
    let (number, rest) = digits(line)?;
    let rest = rest.strip_prefix(['.', ')'])?;
    (number < 1000 && rest.starts_with([' ', '\t'])).then_some((number, rest))
}

fn group_title(line: &str) -> Option<String> {
    let numbering = |c: char| {
        c.is_ascii_digit() || matches!(c, '.' | ')' | '(' | '<' | '>' | '[' | ']' | '#' | '*' | ' ')
    };
    let title = line.trim_matches(numbering);
    let title = match title.split_once(". ") {
        Some((letter, rest)) if letter.chars().count() == 1 => rest,
        _ => title,
    };
    let named = [
        "문헌",
        "단행본",
        "논문",
        "자료",
        "서적",
        "판례",
        "법령",
        "웹사이트",
        "books",
        "articles",
    ]
    .iter()
    .any(|word| title.to_lowercase().ends_with(word));
    (named && title.chars().count() <= 16).then(|| squeeze(title))
}

/// Reads the entries under 참고문헌 or References.
///
/// Numbered lists are split at their numbers and others at blank lines, or at
/// every line when no blank line separates them.
pub fn bibliography(text: &str) -> Vec<BibliographyEntry> {
    let all: Vec<(usize, &str)> = lines(text).collect();
    let Some(start) = all.iter().rposition(|(_, line)| starts_list(line)) else {
        return Vec::new();
    };
    let list = &all[start + 1..];
    let end = list
        .iter()
        .position(|(_, line)| ends_list(line))
        .unwrap_or(list.len());
    let list = &list[..end];
    let filled = |line: &str| !line.trim().is_empty();
    let numbered = list
        .iter()
        .find(|(_, line)| filled(line) && group_title(line.trim()).is_none())
        .is_some_and(|(_, line)| label(line.trim()).is_some());
    let spaced = list.windows(3).any(|w| {
        filled(w[0].1) && !filled(w[1].1) && filled(w[2].1) && group_title(w[0].1.trim()).is_none()
    });
    let wrapped = list
        .windows(2)
        .any(|w| filled(w[0].1) && filled(w[1].1) && group_title(w[0].1.trim()).is_none());
    let mut entries: Vec<BibliographyEntry> = Vec::new();
    let mut group = None;
    let mut open = false;
    for (at, line) in list {
        let content = line.trim();
        if content.is_empty() {
            open = open && numbered;
            continue;
        }
        if let Some(title) = group_title(content) {
            group = Some(title);
            open = false;
            continue;
        }
        let from = at + (line.len() - line.trim_start().len());
        let span = from..from + content.len();
        let marked = numbered.then(|| label(content)).flatten();
        let continues = open && marked.is_none() && (numbered || (spaced && wrapped));
        if let Some(entry) = entries.last_mut().filter(|_| continues) {
            entry.span.end = span.end;
            entry.text = squeeze(&format!("{} {content}", entry.text));
        } else {
            let (label, body) = marked.map_or((None, content), |(n, rest)| (Some(n), rest));
            entries.push(BibliographyEntry {
                label,
                group: group.clone(),
                text: squeeze(body),
                span,
            });
        }
        open = true;
    }
    entries
}
