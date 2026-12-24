use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::symbols::{command, is_word_letter};
use super::{parse_latex, to_latex, Math, Node};

/// What a text says a symbol stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meaning {
    /// The symbol as normalized LaTeX, such as `m_{0}`.
    pub symbol: String,
    /// The words of the document.
    pub meaning: String,
}

/// A formula that a search for a symbol found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolMatch {
    /// The position in the searched formulas.
    pub formula: usize,
    /// False when the formula has the symbol only with another index or font: `m` in `m_{0}`.
    pub exact: bool,
}

/// Two letter shapes of one Greek letter are one symbol.
fn fold(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            'ϵ' => 'ε',
            'ϑ' => 'θ',
            'ϰ' => 'κ',
            'ϖ' => 'π',
            'ϱ' => 'ρ',
            'ϕ' => 'φ',
            ch => ch,
        })
        .collect()
}

fn folded(node: &Node) -> Node {
    match node {
        Node::Identifier(text) => Node::Identifier(fold(text)),
        Node::Row(parts) => Node::Row(parts.iter().map(folded).collect()),
        Node::Styled { name, body } => Node::Styled {
            name: name.clone(),
            body: Box::new(folded(body)),
        },
        Node::Script { base, sub, sup } => Node::Script {
            base: Box::new(folded(base)),
            sub: sub.as_deref().map(|part| Box::new(folded(part))),
            sup: sup.as_deref().map(|part| Box::new(folded(part))),
        },
        other => other.clone(),
    }
}

/// Whether a superscript belongs to the name of a symbol, as in `x'` and `A^{*}`.
fn names(node: &Node) -> bool {
    match node {
        Node::Operator(text) => matches!(text.as_str(), "′" | "*" | "∗" | "†" | "⋆"),
        Node::Row(parts) => !parts.is_empty() && parts.iter().all(names),
        _ => false,
    }
}

fn is_letter(node: &Node) -> bool {
    match node {
        Node::Identifier(_) => true,
        Node::Styled { name, body } => name != "phantom" && is_letter(body),
        _ => false,
    }
}

/// The symbol that a node is, without a power on it.
fn symbol(node: &Node) -> Option<Node> {
    match node {
        Node::Script { base, sub, sup } if is_letter(base) => {
            let sup = sup.clone().filter(|sup| names(sup));
            if sub.is_none() && sup.is_none() {
                return Some(folded(base));
            }
            Some(folded(&Node::Script {
                base: base.clone(),
                sub: sub.clone(),
                sup,
            }))
        }
        node if is_letter(node) => Some(folded(node)),
        _ => None,
    }
}

/// The letter of a symbol without its index, marks and font.
fn letter(node: &Node) -> Option<&str> {
    match node {
        Node::Identifier(text) => Some(text),
        Node::Styled { body, .. } => letter(body),
        Node::Script { base, .. } => letter(base),
        _ => None,
    }
}

fn walk(node: &Node, output: &mut BTreeSet<(String, String)>) {
    if let Some(found) = symbol(node) {
        if let Some(letter) = letter(&found) {
            output.insert((to_latex(&found), letter.to_string()));
        }
        if let Node::Script { sub, sup, .. } = node {
            for part in [sub, sup].into_iter().flatten() {
                walk(part, output);
            }
        }
        return;
    }
    let mut each = |parts: &[&Node]| parts.iter().for_each(|part| walk(part, output));
    match node {
        Node::Row(parts) => each(&parts.iter().collect::<Vec<_>>()),
        Node::Fraction { over, under, .. } => each(&[over, under]),
        Node::Root { index, body } => {
            each(&index.iter().map(|part| &**part).collect::<Vec<_>>());
            each(&[body]);
        }
        Node::Script { base, sub, sup }
        | Node::Limits {
            base,
            under: sub,
            over: sup,
        } => {
            each(&[base]);
            for part in [sub, sup].into_iter().flatten() {
                each(&[part]);
            }
        }
        Node::Fenced { body, .. } => each(&[body]),
        Node::Styled { name, body } if name != "phantom" => each(&[body]),
        Node::Matrix { rows, .. } => {
            for cells in rows {
                each(&cells.iter().collect::<Vec<_>>());
            }
        }
        _ => {}
    }
}

/// The variables and constants of a formula as sorted normalized LaTeX, each one once.
///
/// An index belongs to its symbol, so `m_{0}` and `m` differ. The symbols inside an index count
/// on their own too.
pub fn symbols(tree: &Node) -> Vec<String> {
    let mut found = BTreeSet::new();
    walk(tree, &mut found);
    found.into_iter().map(|(latex, _)| latex).collect()
}

/// Reads a symbol as a person types it: `\alpha`, `α`, `alpha`, `m_0` or `$m_0$`.
fn typed(query: &str) -> Option<Node> {
    let query = query.trim().trim_matches('$').trim();
    let (base, rest) = query.split_at(query.find(['_', '^', '\'']).unwrap_or(query.len()));
    let source = match command(base) {
        Some(Node::Identifier(_)) => format!("\\{base}{rest}"),
        _ if base.len() > 1 && base.bytes().all(|byte| byte.is_ascii_alphabetic()) => {
            format!("\\mathrm{{{base}}}{rest}")
        }
        _ => query.to_string(),
    };
    symbol(&parse_latex(&source).0)
}

/// Finds the formulas that contain a symbol. Formulas with exactly this symbol come first.
pub fn find_symbol<'a>(
    formulas: impl IntoIterator<Item = &'a Math>,
    query: &str,
) -> Vec<SymbolMatch> {
    let Some(wanted) = typed(query) else {
        return Vec::new();
    };
    let latex = to_latex(&wanted);
    let plain = matches!(wanted, Node::Identifier(_));
    let mut output = Vec::new();
    for (formula, math) in formulas.into_iter().enumerate() {
        let mut found = BTreeSet::new();
        walk(&math.tree, &mut found);
        let exact = found.iter().any(|(name, _)| *name == latex);
        if exact
            || plain
                && found
                    .iter()
                    .any(|(_, base)| Some(base.as_str()) == letter(&wanted))
        {
            output.push(SymbolMatch { formula, exact });
        }
    }
    output.sort_by_key(|found| !found.exact);
    output
}

/// Finds the symbols whose meaning contains every word of a query, with their formulas.
pub fn find_meaning<'a>(
    formulas: impl IntoIterator<Item = &'a Math>,
    query: &str,
) -> Vec<(usize, &'a Meaning)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    formulas
        .into_iter()
        .enumerate()
        .flat_map(|(formula, math)| math.meanings.iter().map(move |meaning| (formula, meaning)))
        .filter(|(_, meaning)| {
            let text = meaning.meaning.to_lowercase();
            words.iter().all(|word| text.contains(word.as_str()))
        })
        .collect()
}

/// A document as text and formulas in reading order. A formula is a position in their list.
pub(crate) enum Piece {
    Text(String),
    Formula(usize),
}

/// Stands for a formula in running text. Its number follows in private characters.
const MARK: char = '\u{F0000}';
const DIGITS: u32 = 0xF1000;

fn marker(index: usize) -> String {
    let mut output = String::from(MARK);
    for digit in index.to_string().bytes() {
        output.extend(char::from_u32(DIGITS + u32::from(digit - b'0')));
    }
    output
}

/// Reads a marker at the start of a text.
fn marked(text: &str) -> Option<(usize, usize)> {
    let mut rest = text.strip_prefix(MARK)?.chars();
    let mut index = 0usize;
    let mut length = MARK.len_utf8();
    while let Some(digit) = rest
        .next()
        .and_then(|ch| u32::from(ch).checked_sub(DIGITS))
        .filter(|digit| *digit < 10)
    {
        index = index
            .checked_mul(10)?
            .checked_add(usize::try_from(digit).ok()?)?;
        length += 4;
    }
    Some((index, length))
}

/// Gives every formula the meanings that the text states for its symbols. With several
/// statements for one symbol, the nearest one counts.
pub(crate) fn attach(pieces: &[Piece], formulas: &mut [Math]) {
    let mut known = BTreeMap::new();
    let mut contents = Vec::with_capacity(formulas.len());
    for math in formulas.iter() {
        let mut found = BTreeSet::new();
        walk(&math.tree, &mut found);
        for (latex, _) in &found {
            known.entry(latex.clone()).or_insert(());
        }
        contents.push(found);
    }
    let mut text = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(part) => text.push_str(&part.replace("\r\n", "\n")),
            Piece::Formula(index) => text.push_str(&marker(*index)),
        }
    }
    let mut stated: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let mut last = 0;
    for sentence in sentences(&text) {
        for (name, meaning) in statements(sentence, formulas, &known) {
            stated.entry(name).or_default().push((last, meaning));
        }
        for (at, _) in sentence.match_indices(MARK) {
            last = marked(&sentence[at..]).map_or(last, |(index, _)| index);
        }
    }
    for (index, math) in formulas.iter_mut().enumerate() {
        for (latex, _) in &contents[index] {
            let nearest = stated.get(latex).and_then(|all| {
                let after = all.partition_point(|(at, _)| *at < index);
                all[after.saturating_sub(1)..]
                    .iter()
                    .take(2)
                    .min_by_key(|(at, _)| at.abs_diff(index))
                    .map(|(_, meaning)| meaning.clone())
            });
            if let Some(meaning) = nearest {
                math.meanings.push(Meaning {
                    symbol: latex.clone(),
                    meaning,
                });
            }
        }
    }
}

/// Splits at full stops and at lines that start a new item or paragraph.
fn sentences(text: &str) -> Vec<&str> {
    let mut output = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        let next = chars.peek().map(|(_, ch)| *ch);
        let ends = match ch {
            '.' | '!' | '?' => next.is_none_or(char::is_whitespace),
            '。' => true,
            '\n' => {
                let line = text[at + 1..]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start();
                line.is_empty() || line.starts_with(['-', '*', '+', '#', '•'])
            }
            _ => false,
        };
        if ends {
            output.push(&text[start..at]);
            start = at + ch.len_utf8();
        }
    }
    output.push(&text[start..]);
    output
}

struct Subject {
    start: usize,
    /// Where the words after the predicate begin.
    phrase: usize,
    name: String,
    /// The predicate alone shows that a meaning follows, as in "denotes".
    defines: bool,
}

/// Reads the words that link a symbol to its meaning.
fn predicate(text: &str) -> Option<(usize, bool)> {
    let trimmed = text.trim_start_matches([' ', '\n', '*', '_']);
    let skipped = text.len() - trimmed.len();
    if skipped == 0 {
        for particle in ["은", "는"] {
            if let Some(rest) = trimmed.strip_prefix(particle) {
                return rest
                    .starts_with(char::is_whitespace)
                    .then_some((particle.len(), false));
            }
        }
    }
    let words = [
        ("denotes", true),
        ("denote", true),
        ("represents", true),
        ("stands for", true),
        ("means", true),
        ("is", false),
        ("are", false),
        ("be", false),
    ];
    for (word, defines) in words {
        if let Some(rest) = trimmed.strip_prefix(word) {
            if rest.starts_with(char::is_whitespace) {
                return Some((skipped + word.len(), defines));
            }
        }
    }
    let rest = trimmed.strip_prefix([':', '：'])?;
    (rest.starts_with(char::is_whitespace) && !rest.trim().is_empty())
        .then(|| (text.len() - rest.len(), false))
}

/// Words that announce a list of meanings.
fn announces(sentence: &str) -> bool {
    let lower = sentence.to_lowercase();
    let words = ["where", "here", "with", "let", "denote"];
    lower
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| words.contains(&word))
        || ["여기서", "여기에서", "이때", "단,", "다만"]
            .iter()
            .any(|word| sentence.contains(word))
}

/// The letter that stands alone here in plain text, such as `E` in "where E is".
fn bare(sentence: &str, at: usize, known: &BTreeMap<String, ()>) -> Option<(usize, String)> {
    let before = sentence[..at].chars().next_back();
    if before.is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '\\' | '\'')) {
        return None;
    }
    let rest = &sentence[at..];
    let length = rest
        .find(|ch: char| (!ch.is_alphanumeric() && !matches!(ch, '_' | '\'')) || is_word_letter(ch))
        .unwrap_or(rest.len());
    if length == 0 || length > 12 {
        return None;
    }
    let name = to_latex(&typed(&rest[..length])?);
    known.contains_key(&name).then_some((length, name))
}

fn statements(
    sentence: &str,
    formulas: &[Math],
    known: &BTreeMap<String, ()>,
) -> Vec<(String, String)> {
    let announced = announces(sentence);
    let mut subjects: Vec<Subject> = Vec::new();
    for (at, ch) in sentence.char_indices() {
        let found = if ch == MARK {
            marked(&sentence[at..]).and_then(|(index, length)| {
                let node = symbol(&formulas.get(index)?.tree)?;
                Some((length, to_latex(&node)))
            })
        } else if announced && ch.is_alphabetic() && !is_word_letter(ch) {
            bare(sentence, at, known)
        } else {
            None
        };
        let Some((length, name)) = found else {
            continue;
        };
        let after = &sentence[at + length..];
        if let Some((width, defines)) = predicate(after) {
            let is_item = after.trim_start().starts_with([':', '：'])
                && sentence[..at]
                    .trim_matches([' ', '\n', '-', '*', '+', '•', '|'])
                    .is_empty();
            subjects.push(Subject {
                start: at,
                phrase: at + length + width,
                name,
                defines: defines || is_item,
            });
        }
    }
    let mut output = Vec::new();
    for (position, subject) in subjects.iter().enumerate() {
        let end = subjects
            .get(position + 1)
            .map_or(sentence.len(), |next| next.start);
        let phrase = &sentence[subject.phrase..end.max(subject.phrase)];
        if let Some(meaning) = phrase_of(phrase, announced || subject.defines) {
            output.push((subject.name.clone(), shown(&meaning, formulas)));
        }
    }
    output
}

/// Endings that make a Korean noun phrase a statement.
const COPULAS: &[&str] = &[
    "을 나타낸다",
    "를 나타낸다",
    "을 나타내며",
    "를 나타내며",
    "을 나타내고",
    "를 나타내고",
    "을 의미한다",
    "를 의미한다",
    "을 의미하며",
    "를 의미하며",
    "을 뜻한다",
    "를 뜻한다",
    "을 말한다",
    "를 말한다",
    "입니다",
    "이다",
    "이며",
    "이고",
];

/// The noun phrase that a predicate leads to. Without a copula, an article or an announcement
/// the words may just as well describe a value, so they are not taken.
fn phrase_of(text: &str, announced: bool) -> Option<String> {
    let mut depth = 0i32;
    let end = text
        .char_indices()
        .find(|(_, ch)| {
            match ch {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                _ => {}
            }
            depth <= 0 && matches!(ch, ',' | ';' | '，' | '、')
        })
        .map_or(text.len(), |(at, _)| at);
    let mut phrase = text[..end].trim();
    for tail in [" and", " 그리고", " 및", " while"] {
        phrase = phrase.strip_suffix(tail).unwrap_or(phrase).trim_end();
    }
    let korean = phrase.chars().any(is_word_letter);
    let mut states = false;
    if korean {
        for ending in COPULAS {
            if let Some(noun) = phrase.strip_suffix(ending) {
                phrase = noun.trim_end();
                states = true;
                break;
            }
        }
        if !states {
            // WHY: "질량 다" cannot end a noun, so a last 다 without a copula is a verb.
            let verb = ["다", "지만", "면", "므로", "여", "서"];
            if verb.iter().any(|ending| phrase.ends_with(ending)) {
                return None;
            }
        }
    } else {
        for article in ["the ", "a ", "an "] {
            if let Some(noun) = phrase.strip_prefix(article) {
                phrase = noun;
                states = true;
                break;
            }
        }
    }
    let phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    let fits = !phrase.is_empty() && phrase.chars().count() <= 120;
    (fits && (states || announced) && phrase.chars().any(char::is_alphabetic)).then_some(phrase)
}

/// Puts the formulas back in place of their markers.
fn shown(text: &str, formulas: &[Math]) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        output.push_str(&rest[..at]);
        rest = &rest[at..];
        let (index, length) = marked(rest).unwrap_or((usize::MAX, MARK.len_utf8()));
        if let Some(math) = formulas.get(index) {
            output.push('$');
            output.push_str(&math.latex);
            output.push('$');
        }
        rest = &rest[length..];
    }
    output.push_str(rest);
    output
}
