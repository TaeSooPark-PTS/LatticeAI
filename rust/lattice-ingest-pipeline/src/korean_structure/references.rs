use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::outline::StatuteOutline;
use super::path::{steps, ClauseKind, ClausePath, ClauseScope};

/// A clause that a text mentions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClauseReference {
    /// Name of another law, or `None` for the law the text itself belongs to.
    pub law: Option<String>,
    /// Full address, with 같은 조 and a bare 제2항 already filled in.
    pub path: ClausePath,
    pub span: Range<usize>,
}

const CONNECTORS: [&str; 14] = [
    "및", "또는", "이나", "나", "와", "과", "부터", "내지", "ㆍ", "·", ",", "~", "∼", "까지",
];

fn blank(c: char) -> bool {
    c.is_whitespace()
}

fn connected(between: &str) -> bool {
    let mut rest = between.trim_matches(blank);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some(after) = CONNECTORS.iter().find_map(|word| rest.strip_prefix(word)) else {
            return false;
        };
        rest = after.trim_start_matches(blank);
    }
    true
}

enum Lead {
    Own,
    SameLaw,
    SameLawRule(String),
    Law(String),
    Unrelated,
    SameArticle,
    SameParagraph,
    SameSubparagraph,
    Supplement,
    Bare,
}

fn quoted_law(before: &str) -> Option<&str> {
    let before = match before.strip_suffix(')') {
        Some(inner) => inner.rfind('(').map(|open| &before[..open])?.trim_end(),
        None => before,
    };
    let inner = before.strip_suffix('」')?;
    let open = inner.rfind('「')?;
    Some(&inner[open + '「'.len_utf8()..])
}

fn lead(before: &str) -> Lead {
    let before = before.trim_end_matches(blank);
    if let Some(law) = quoted_law(before) {
        return Lead::Law(law.trim().to_string());
    }
    let word = before
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '(' | '"' | '“' | ',' | '.' | '[' | '<'))
        .next()
        .unwrap_or("");
    let head = before[..before.len() - word.len()].trim_end_matches(blank);
    let previous = head.split_whitespace().next_back().unwrap_or("");
    let earlier = head[..head.len() - previous.len()].trim_end_matches(blank);
    let after = |name: &str| previous == name;
    if word == "부칙" {
        return Lead::Supplement;
    }
    let same = after("같은") || after("동");
    match word {
        "조" if same => return Lead::SameArticle,
        "항" if same => return Lead::SameParagraph,
        "호" if same => return Lead::SameSubparagraph,
        "동조" => return Lead::SameArticle,
        "동항" => return Lead::SameParagraph,
        "동호" => return Lead::SameSubparagraph,
        "동법" => return Lead::SameLaw,
        "이법" => return Lead::Own,
        _ => {}
    }
    let numbered = ["표", "별지", "고시", "공고", "예규", "지침", "서식"];
    if numbered.iter().any(|ending| word.ends_with(ending)) {
        return Lead::Unrelated;
    }
    let names_a_law = [
        "법", "법률", "령", "영", "규칙", "조례", "헌법", "규정", "협약", "약관",
    ]
    .iter()
    .any(|ending| word.ends_with(ending));
    if !names_a_law {
        return Lead::Bare;
    }
    let of_same_law = previous == "법" && earlier.ends_with("같은");
    if of_same_law && matches!(word, "시행령" | "시행규칙") {
        Lead::SameLawRule(word.to_string())
    } else if same {
        Lead::SameLaw
    } else if after("이") || after("본") {
        Lead::Own
    } else {
        Lead::Law(word.to_string())
    }
}

/// Finds the clauses that `text` mentions and fills in what they leave out.
///
/// Markers that introduce a clause in `outline` are not references. A mention
/// whose article cannot be told is left out instead of being guessed.
pub fn references(text: &str, outline: &StatuteOutline) -> Vec<ClauseReference> {
    let mut found: Vec<ClauseReference> = Vec::new();
    let mut last: Option<ClauseReference> = None;
    let mut unresolved: Option<Range<usize>> = None;
    let mut at = 0usize;
    while let Some(offset) = next_start(&text[at..]) {
        let start = at + offset;
        let (parts, rest) = steps(&text[start..]);
        let Some((first, _)) = parts.first().copied() else {
            at = start + text[start..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let end = text.len() - rest.len();
        at = end;
        let inside_word = first == ClauseKind::Item
            && text[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let heading = outline
            .nodes
            .iter()
            .any(|node| node.kind <= ClauseKind::Article && node.heading.contains(&start));
        if heading || inside_word || rest.trim_start().starts_with("서식") {
            continue;
        }
        let after_lost = unresolved
            .as_ref()
            .is_some_and(|lost| connected(&text[lost.end..start]));
        let resolved = if after_lost {
            None
        } else {
            base(text, start..end, first, last.as_ref(), outline)
        };
        let Some((law, mut path)) = resolved else {
            unresolved = Some(start..end);
            last = None;
            continue;
        };
        for (kind, number) in parts {
            path.descend(kind, number);
        }
        unresolved = None;
        let wrapped = last.take().filter(|known| {
            known.path.get(first).is_none() && text[known.span.end..start].trim().is_empty()
        });
        if wrapped.is_some() {
            found.pop();
        }
        let from = wrapped.map_or(start, |known| known.span.start);
        let reference = ClauseReference {
            law,
            path,
            span: from..end,
        };
        last = Some(reference.clone());
        found.push(reference);
    }
    found
}

fn next_start(text: &str) -> Option<usize> {
    let mut letters = text.char_indices().peekable();
    while let Some((at, c)) = letters.next() {
        let next = letters.peek().map(|(_, c)| *c);
        let numbered = c == '제' && next.is_some_and(|c| c.is_ascii_digit() || c == ' ');
        if numbered || (next == Some('목') && super::markers::item_index(c).is_some()) {
            return Some(at);
        }
    }
    None
}

/// Name of the law that 같은 법 stands for.
fn named_law(before: &str, last: Option<&ClauseReference>) -> Option<String> {
    let quoted = before
        .rfind('」')
        .and_then(|close| Some((close, quoted_law(&before[..close + '」'.len_utf8()])?)));
    let spelled = last.and_then(|known| Some((known.span.start, known.law.as_deref()?)));
    match (quoted, spelled) {
        (Some((close, _)), Some((at, law))) if at > close => Some(law),
        (Some((_, law)), _) | (None, Some((_, law))) => Some(law),
        (None, None) => None,
    }
    .map(|law| law.trim().to_string())
}

/// How a mention continues the one before it.
fn continued(between: &str, first: ClauseKind, known: &ClausePath) -> Option<bool> {
    let between = between.trim_matches(blank);
    if matches!(between, "" | "의" | "중") {
        return known.get(first).is_none().then_some(true);
    }
    connected(between).then(|| known.get(first).is_some())
}

/// Law and address above the first level that a mention spells out.
fn base(
    text: &str,
    span: Range<usize>,
    first: ClauseKind,
    last: Option<&ClauseReference>,
    outline: &StatuteOutline,
) -> Option<(Option<String>, ClausePath)> {
    let own = outline
        .enclosing(&span)
        .and_then(|index| outline.nodes.get(index))
        .map(|node| node.path.clone())
        .unwrap_or_default();
    let inherit = |upto: ClauseKind| {
        let known = last?;
        known.path.get(upto)?;
        Some((known.law.clone(), known.path.clone()))
    };
    let before = &text[..span.start];
    let whole =
        |law: Option<String>| (first == ClauseKind::Article).then(|| (law, ClausePath::default()));
    let (law, path) = match lead(before) {
        Lead::Unrelated => return None,
        Lead::Law(law) => whole(Some(law))?,
        Lead::Own => whole(None)?,
        Lead::SameLaw => whole(Some(named_law(before, last)?))?,
        Lead::SameLawRule(rule) => whole(Some(format!("{} {rule}", named_law(before, last)?)))?,
        Lead::SameArticle => inherit(ClauseKind::Article)?,
        Lead::SameParagraph => inherit(ClauseKind::Paragraph)?,
        Lead::SameSubparagraph => inherit(ClauseKind::Subparagraph)?,
        Lead::Supplement => {
            let (law, path) = whole(None)?;
            let scope = ClauseScope::Supplement(None);
            (law, ClausePath { scope, ..path })
        }
        Lead::Bare => {
            let link = last.and_then(|known| {
                let between = &text[known.span.end..span.start];
                Some((known, continued(between, first, &known.path)?))
            });
            match link {
                Some((known, true)) => (known.law.clone(), known.path.clone()),
                Some((_, false)) => return None,
                None if first == ClauseKind::Article && own.scope != ClauseScope::Main => {
                    let ahead: String = text[span.end..].chars().take(60).collect();
                    ahead.contains("개정규정").then(|| whole(None))??
                }
                None if first == ClauseKind::Article => whole(None)?,
                None => (None, own),
            }
        }
    };
    let complete = match first {
        ClauseKind::Article => true,
        ClauseKind::Item => path.subparagraph.is_some(),
        _ => path.article.is_some(),
    };
    complete.then_some((law, path))
}
