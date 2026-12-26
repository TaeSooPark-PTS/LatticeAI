use std::fmt;

use serde::{Deserialize, Serialize};

use super::markers::{item_index, item_letter, supplement_label, unit};

/// Level of a clause, from the widest to the narrowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseKind {
    /// 부칙
    Supplement,
    /// 별표 or 별지
    Appendix,
    /// 편
    Part,
    /// 장
    Chapter,
    /// 절
    Section,
    /// 관
    Subsection,
    /// 조
    Article,
    /// 항
    Paragraph,
    /// 호
    Subparagraph,
    /// 목
    Item,
}

impl ClauseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Supplement => "supplement",
            Self::Appendix => "appendix",
            Self::Part => "part",
            Self::Chapter => "chapter",
            Self::Section => "section",
            Self::Subsection => "subsection",
            Self::Article => "article",
            Self::Paragraph => "paragraph",
            Self::Subparagraph => "subparagraph",
            Self::Item => "item",
        }
    }

    pub(super) fn unit(self) -> char {
        match self {
            Self::Supplement | Self::Appendix => '표',
            Self::Part => '편',
            Self::Chapter => '장',
            Self::Section => '절',
            Self::Subsection => '관',
            Self::Article => '조',
            Self::Paragraph => '항',
            Self::Subparagraph => '호',
            Self::Item => '목',
        }
    }
}

/// A number with its inserted branch, as in 제3조의2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClauseNumber {
    pub main: u32,
    pub branch: Option<u32>,
}

impl ClauseNumber {
    pub fn new(main: u32) -> Self {
        Self { main, branch: None }
    }

    /// Whether nothing is missing between `self` and `next`.
    pub(super) fn is_followed_by(self, next: Self) -> bool {
        match next.branch {
            None => next.main == self.main + 1,
            Some(branch) => {
                next.main == self.main && branch == self.branch.map_or(2, |own| own + 1)
            }
        }
    }
}

/// The body of a law or one of its supplementary provisions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "label", rename_all = "snake_case")]
pub enum ClauseScope {
    #[default]
    Main,
    /// 부칙 with the promulgation label that tells it from the others.
    Supplement(Option<String>),
}

/// Address of one clause, such as 제3조의2제1항제2호가목.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ClausePath {
    pub scope: ClauseScope,
    pub article: Option<ClauseNumber>,
    pub paragraph: Option<ClauseNumber>,
    pub subparagraph: Option<ClauseNumber>,
    pub item: Option<ClauseNumber>,
}

impl ClausePath {
    pub(super) const LEVELS: [ClauseKind; 4] = [
        ClauseKind::Article,
        ClauseKind::Paragraph,
        ClauseKind::Subparagraph,
        ClauseKind::Item,
    ];

    pub(super) fn slot(&mut self, kind: ClauseKind) -> Option<&mut Option<ClauseNumber>> {
        match kind {
            ClauseKind::Article => Some(&mut self.article),
            ClauseKind::Paragraph => Some(&mut self.paragraph),
            ClauseKind::Subparagraph => Some(&mut self.subparagraph),
            ClauseKind::Item => Some(&mut self.item),
            _ => None,
        }
    }

    pub fn get(&self, kind: ClauseKind) -> Option<ClauseNumber> {
        match kind {
            ClauseKind::Article => self.article,
            ClauseKind::Paragraph => self.paragraph,
            ClauseKind::Subparagraph => self.subparagraph,
            ClauseKind::Item => self.item,
            _ => None,
        }
    }

    /// Sets one level and clears the narrower ones.
    pub(super) fn descend(&mut self, kind: ClauseKind, number: ClauseNumber) {
        for level in Self::LEVELS.into_iter().filter(|level| *level >= kind) {
            if let Some(slot) = self.slot(level) {
                *slot = (level == kind).then_some(number);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        Self::LEVELS
            .into_iter()
            .all(|level| self.get(level).is_none())
    }

    /// Reads a whole citation. Anything left over makes it invalid.
    pub fn parse(citation: &str) -> Option<Self> {
        let mut rest = citation.trim();
        let mut path = Self::default();
        if let Some(after) = rest.strip_prefix("부칙") {
            let (label, after) = supplement_label(after);
            path.scope = ClauseScope::Supplement(label);
            rest = after;
        }
        let (steps, rest) = steps(rest);
        if steps.is_empty() || !rest.trim().is_empty() {
            return None;
        }
        for (kind, number) in steps {
            path.descend(kind, number);
        }
        Some(path)
    }
}

/// Reads consecutive 제N조, 제N항, 제N호 and 가목, each narrower than the last.
pub(super) fn steps(text: &str) -> (Vec<(ClauseKind, ClauseNumber)>, &str) {
    let mut found: Vec<(ClauseKind, ClauseNumber)> = Vec::new();
    let mut rest = text;
    loop {
        let ahead = rest.trim_start_matches([' ', '\u{a0}']);
        let next = ClausePath::LEVELS
            .into_iter()
            .filter(|kind| found.last().is_none_or(|(last, _)| kind > last))
            .find_map(|kind| {
                let (number, after) = match kind {
                    ClauseKind::Item => item_step(ahead)?,
                    _ => unit(ahead, kind.unit())?,
                };
                Some(((kind, number), after))
            });
        let Some((step, after)) = next else {
            return (found, rest);
        };
        found.push(step);
        rest = after;
    }
}

fn item_step(text: &str) -> Option<(ClauseNumber, &str)> {
    let letter = text.chars().next()?;
    let main = item_index(letter)?;
    let after = text[letter.len_utf8()..].strip_prefix('목')?;
    let blocked = |c: char| matches!(c, '적' | '록' | '표' | '차' | '소' | '사');
    if after.starts_with(blocked) {
        return None;
    }
    let (branch, after) = super::markers::branch(after);
    Some((ClauseNumber { main, branch }, after))
}

impl fmt::Display for ClausePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let ClauseScope::Supplement(label) = &self.scope {
            f.write_str("부칙")?;
            if let Some(label) = label {
                write!(f, " <{label}>")?;
            }
            if !self.is_empty() {
                f.write_str(" ")?;
            }
        }
        for level in Self::LEVELS {
            if let Some(number) = self.get(level) {
                write_step(f, level, number)?;
            }
        }
        Ok(())
    }
}

pub(super) fn write_step(
    f: &mut impl fmt::Write,
    kind: ClauseKind,
    number: ClauseNumber,
) -> fmt::Result {
    match item_letter(number.main).filter(|_| kind == ClauseKind::Item) {
        Some(letter) => write!(f, "{letter}목")?,
        None => write!(f, "제{}{}", number.main, kind.unit())?,
    }
    match number.branch {
        Some(branch) => write!(f, "의{branch}"),
        None => Ok(()),
    }
}
