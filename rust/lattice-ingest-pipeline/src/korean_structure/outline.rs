use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::markers::{has_page_leader, marker, paragraph, Marker};
use super::path::{write_step, ClauseKind, ClauseNumber, ClausePath, ClauseScope};

/// One clause with everything below it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClauseNode {
    pub kind: ClauseKind,
    pub number: ClauseNumber,
    pub title: Option<String>,
    /// Address below the 조 level. Empty for 편, 장, 절 and 관.
    pub path: ClausePath,
    /// Citation as it is written, such as `제3조의2제1항` or `제1편 제2장`.
    pub citation: String,
    pub parent: Option<usize>,
    /// Bytes of the clause with all of its children.
    pub span: Range<usize>,
    /// Bytes of the marker and the title.
    pub heading: Range<usize>,
    /// Bytes between the heading and the first child.
    pub own: Range<usize>,
    /// The text of the clause is only 삭제 and an optional date.
    pub deleted: bool,
    /// Whether nothing speaks against the number and the extent of the clause.
    pub certain: bool,
}

/// What made a part of the outline doubtful.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutlineIssueKind {
    /// At least one number before this one is missing.
    Skipped,
    /// The number is not above the one before it.
    OutOfOrder,
    /// The line may continue a sentence instead of starting a clause.
    MidSentence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineIssue {
    pub kind: OutlineIssueKind,
    pub clause: ClauseKind,
    pub number: ClauseNumber,
    pub at: usize,
}

/// Answer to a citation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Exactly this clause.
    Found(usize),
    /// These clauses could be meant, and none may be cited as the source.
    Unsure(Vec<usize>),
    Missing,
}

/// Clauses of one text in reading order. Parents come before children.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatuteOutline {
    pub nodes: Vec<ClauseNode>,
    pub issues: Vec<OutlineIssue>,
}

impl StatuteOutline {
    pub fn parse(text: &str) -> Self {
        let mut builder = Builder::default();
        let contents = contents_region(text);
        let mut at = 0usize;
        for line in text.split_inclusive(['\n', '\u{c}']) {
            let start = at;
            at += line.len();
            if contents.contains(&start) {
                continue;
            }
            builder.line(text, start, line);
        }
        builder.finish(text)
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Whether the node and all of its ancestors are certain.
    pub fn is_citable(&self, index: usize) -> bool {
        let mut cursor = Some(index);
        while let Some(node) = cursor.map(|index| self.nodes.get(index)) {
            match node {
                Some(node) if node.certain => cursor = node.parent,
                _ => return false,
            }
        }
        true
    }

    /// Finds the clause with exactly this address.
    ///
    /// 제3조제1호 does not match 제3조제1항제1호, and an address without a
    /// supplement label matches every 부칙 of the text.
    pub fn resolve(&self, path: &ClausePath) -> Resolution {
        if path.is_empty() {
            return Resolution::Missing;
        }
        let hits: Vec<usize> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.kind >= ClauseKind::Article && same_address(&node.path, path))
            .map(|(index, _)| index)
            .collect();
        match hits.as_slice() {
            [] => Resolution::Missing,
            [only] if self.is_citable(*only) => Resolution::Found(*only),
            _ => Resolution::Unsure(hits),
        }
    }

    /// The narrowest clause that contains all of `range`.
    pub fn enclosing(&self, range: &Range<usize>) -> Option<usize> {
        let inside = |node: &ClauseNode| {
            node.span.start <= range.start && range.end <= node.span.end && range.start < range.end
        };
        self.nodes.iter().rposition(inside)
    }

    /// Citation for a quoted range, or `None` when it cannot be given safely.
    pub fn cite(&self, range: &Range<usize>) -> Option<&ClauseNode> {
        let index = self.enclosing(range)?;
        let node = self.nodes.get(index)?;
        let shared = self
            .nodes
            .iter()
            .filter(|other| other.kind == node.kind && other.span == node.span)
            .count();
        (shared == 1 && node.kind >= ClauseKind::Article && self.is_citable(index)).then_some(node)
    }
}

fn same_address(own: &ClausePath, asked: &ClausePath) -> bool {
    let scope = match (&own.scope, &asked.scope) {
        (ClauseScope::Main, ClauseScope::Main)
        | (ClauseScope::Supplement(_), ClauseScope::Supplement(None)) => true,
        (ClauseScope::Supplement(Some(own)), ClauseScope::Supplement(Some(asked))) => {
            let plain = |label: &str| label.split_whitespace().collect::<String>();
            let (own, asked) = (plain(own), plain(asked));
            own == asked || own.split(',').next() == Some(asked.as_str())
        }
        _ => false,
    };
    scope
        && ClausePath::LEVELS
            .into_iter()
            .all(|level| own.get(level) == asked.get(level))
}

/// Bytes of a table of contents, from its title to the first heading that
/// comes a second time.
fn contents_region(text: &str) -> Range<usize> {
    let mut start = None;
    let mut first: Option<Marker> = None;
    let mut at = 0usize;
    for line in text.split_inclusive('\n') {
        let here = at;
        at += line.len();
        if start.is_none() {
            let word: String = line.split_whitespace().collect();
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            if matches!(word, "목차" | "차례") {
                start = Some(here);
            }
            continue;
        }
        let Some(found) = marker(line_body(line).1).filter(|m| m.kind <= ClauseKind::Article)
        else {
            continue;
        };
        match &first {
            None => first = Some(found),
            Some(known) if known.kind == found.kind && known.number == found.number => {
                return start.unwrap_or(here)..here;
            }
            Some(_) => {}
        }
    }
    0..0
}

/// Skips indentation and Markdown emphasis at the start of a line.
fn line_body(line: &str) -> (usize, &str) {
    let body = line.trim_start_matches(|c: char| {
        matches!(
            c,
            ' ' | '\t' | '\u{a0}' | '\u{3000}' | '#' | '*' | '\u{feff}'
        )
    });
    (line.len() - body.len(), body)
}

#[derive(Default)]
struct Builder {
    nodes: Vec<ClauseNode>,
    issues: Vec<OutlineIssue>,
    stack: Vec<usize>,
    last_child: HashMap<(Option<usize>, ClauseKind), usize>,
    last_article: Option<usize>,
    main_article: Option<usize>,
    scope_broken: bool,
    in_appendix: bool,
    sentence_open: bool,
    before: String,
}

fn deletes(text: &str) -> bool {
    let body = text.trim_matches(|c: char| c.is_whitespace() || c == '*');
    let Some(rest) = body.strip_prefix("삭제") else {
        return false;
    };
    let rest = rest.trim_start_matches('.').trim();
    rest.is_empty()
        || ((rest.starts_with('<') || rest.starts_with('[') || rest.starts_with('('))
            && rest.ends_with(['>', ']', ')']))
}

fn ends_sentence(line: &str) -> bool {
    line.is_empty()
        || line.ends_with(['.', ')', '>', ']', '」', ':', '"', '”', '】', '*'])
        || line.ends_with("삭제")
}

impl Builder {
    fn line(&mut self, text: &str, start: usize, line: &str) {
        let (indent, body) = line_body(line);
        let trimmed = body.trim_end();
        if trimmed.is_empty() {
            self.sentence_open = false;
            self.before.clear();
            return;
        }
        let at = start + indent;
        let inside_title = self.nodes.last().is_some_and(|node| at < node.heading.end);
        let found = marker(&text[at..]).filter(|_| !inside_title && !has_page_leader(trimmed));
        let mut opened = false;
        if let Some(found) = found {
            opened = self.accept(text, at, &found);
            if opened && found.kind == ClauseKind::Article {
                let next = at + found.length;
                if let Some(inline) = paragraph(&text[next..]).filter(|m| m.number.main == 1) {
                    self.accept(text, next, &inline);
                }
            }
        }
        let heading_only = opened
            && self.nodes.last().is_some_and(|node| {
                node.kind < ClauseKind::Article || node.heading.end >= at + trimmed.len()
            });
        self.sentence_open = !heading_only && !ends_sentence(trimmed);
        self.before = trimmed.to_string();
    }

    fn doubt(&mut self, index: Option<usize>) {
        if let Some(node) = index.and_then(|index| self.nodes.get_mut(index)) {
            node.certain = false;
        }
    }

    fn report(&mut self, kind: OutlineIssueKind, found: &Marker, at: usize) {
        self.issues.push(OutlineIssue {
            kind,
            clause: found.kind,
            number: found.number,
            at,
        });
    }

    fn accept(&mut self, text: &str, at: usize, found: &Marker) -> bool {
        match found.kind {
            ClauseKind::Supplement | ClauseKind::Appendix => {
                self.leave_scope();
                self.stack.clear();
                self.in_appendix = found.kind == ClauseKind::Appendix;
                self.last_article = None;
                self.scope_broken = false;
                self.push(text, at, found, true);
                true
            }
            _ if self.in_appendix => false,
            ClauseKind::Part
            | ClauseKind::Chapter
            | ClauseKind::Section
            | ClauseKind::Subsection => self.group(text, at, found),
            ClauseKind::Article => self.article(text, at, found),
            _ => self.below_article(text, at, found),
        }
    }

    fn in_supplement(&self) -> bool {
        self.stack
            .first()
            .and_then(|index| self.nodes.get(*index))
            .is_some_and(|node| node.kind == ClauseKind::Supplement)
    }

    fn leave_scope(&mut self) {
        if !self.in_supplement() && !self.in_appendix {
            self.main_article = self.last_article;
        }
    }

    fn close_to(&mut self, kind: ClauseKind) {
        while let Some(top) = self.stack.last().and_then(|index| self.nodes.get(*index)) {
            if top.kind < kind {
                break;
            }
            self.stack.pop();
        }
    }

    fn group(&mut self, text: &str, at: usize, found: &Marker) -> bool {
        if self.sentence_open {
            return false;
        }
        if self.in_supplement() {
            self.stack.clear();
            self.last_article = self.main_article;
            self.scope_broken = true;
        }
        self.close_to(found.kind);
        let parent = self.stack.last().copied();
        let last = self.last_child.get(&(parent, found.kind)).copied();
        let repeated = last
            .and_then(|index| self.nodes.get(index))
            .is_some_and(|node| found.number <= node.number);
        if repeated {
            self.report(OutlineIssueKind::OutOfOrder, found, at);
        }
        self.push(text, at, found, !repeated);
        true
    }

    fn article(&mut self, text: &str, at: usize, found: &Marker) -> bool {
        let last = self.last_article.and_then(|index| self.nodes.get(index));
        let previous = last.map(|node| node.number);
        let follows = previous.map_or(found.number == ClauseNumber::new(1), |last| {
            last.is_followed_by(found.number)
        });
        let backwards = previous.is_some_and(|last| found.number <= last);
        let named = found.title.is_some() || found.through.is_some();
        if self.sentence_open && !named && !follows {
            return false;
        }
        if self.sentence_open && !(named && follows) {
            self.report(OutlineIssueKind::MidSentence, found, at);
            self.doubt(self.last_article);
            return false;
        }
        if backwards {
            self.report(OutlineIssueKind::OutOfOrder, found, at);
            self.doubt(self.last_article);
            if !named {
                return false;
            }
            self.scope_broken = true;
        } else if !follows && previous.is_some() {
            self.report(OutlineIssueKind::Skipped, found, at);
            self.doubt(self.last_article);
        }
        self.close_to(ClauseKind::Article);
        let certain = !self.scope_broken;
        let last = found.through.unwrap_or(found.number.main);
        for main in found.number.main..=last {
            self.close_to(ClauseKind::Article);
            let number = ClauseNumber {
                main,
                branch: found.number.branch,
            };
            let one = Marker {
                number,
                ..found.clone()
            };
            self.last_article = Some(self.push(text, at, &one, certain));
        }
        true
    }

    fn below_article(&mut self, text: &str, at: usize, found: &Marker) -> bool {
        let deepest = self.stack.last().copied();
        self.close_to(found.kind);
        let Some(parent) = self.stack.last().copied() else {
            return false;
        };
        let allowed = self.nodes.get(parent).is_some_and(|node| match found.kind {
            ClauseKind::Paragraph => {
                matches!(node.kind, ClauseKind::Article | ClauseKind::Supplement)
            }
            ClauseKind::Subparagraph => {
                matches!(node.kind, ClauseKind::Article | ClauseKind::Paragraph)
            }
            _ => node.kind == ClauseKind::Subparagraph,
        });
        if !allowed {
            self.reopen(deepest);
            return false;
        }
        let last = self.last_child.get(&(Some(parent), found.kind)).copied();
        let previous = last
            .and_then(|index| self.nodes.get(index))
            .map(|n| n.number);
        let follows = previous.map_or(found.number == ClauseNumber::new(1), |last| {
            last.is_followed_by(found.number)
        });
        let verb_ending = found.kind == ClauseKind::Item
            && found.number == ClauseNumber::new(3)
            && self.sentence_open;
        let date_tail = found.kind == ClauseKind::Subparagraph
            && self
                .before
                .strip_suffix('.')
                .is_some_and(|head| head.ends_with(|c: char| c.is_ascii_digit()));
        if (verb_ending || date_tail) && !follows {
            self.reopen(deepest);
            return false;
        }
        if previous.is_some_and(|last| found.number <= last) {
            self.report(OutlineIssueKind::OutOfOrder, found, at);
            self.doubt(last);
            self.reopen(deepest);
            return false;
        }
        let split_verb = verb_ending && ends_like_a_verb(&self.before);
        if split_verb || (date_tail && follows) {
            self.report(OutlineIssueKind::MidSentence, found, at);
        } else if !follows {
            self.report(OutlineIssueKind::Skipped, found, at);
        }
        let certain = follows && !split_verb && !date_tail;
        if !certain {
            self.doubt(last);
        }
        self.push(text, at, found, certain);
        true
    }

    /// Puts the clause back that was open before a line was turned down.
    fn reopen(&mut self, deepest: Option<usize>) {
        let mut chain = Vec::new();
        let mut cursor = deepest;
        while let Some(index) = cursor {
            chain.push(index);
            cursor = self.nodes.get(index).and_then(|node| node.parent);
        }
        chain.reverse();
        self.stack = chain;
    }

    fn push(&mut self, text: &str, at: usize, found: &Marker, certain: bool) -> usize {
        let parent = self.stack.last().copied();
        let above = parent.and_then(|index| self.nodes.get(index));
        let mut path = above.map(|node| node.path.clone()).unwrap_or_default();
        let mut citation = String::new();
        match found.kind {
            ClauseKind::Supplement => {
                path.scope = ClauseScope::Supplement(found.title.clone());
                citation = path.to_string();
            }
            ClauseKind::Appendix => {
                citation = found.title.clone().unwrap_or_default();
            }
            kind if kind < ClauseKind::Article => {
                if let Some(above) = above {
                    citation.push_str(&above.citation);
                    citation.push(' ');
                }
                if write_step(&mut citation, kind, found.number).is_err() {
                    citation.clear();
                }
            }
            kind => {
                path.descend(kind, found.number);
                citation = path.to_string();
            }
        }
        let index = self.nodes.len();
        let end = at + text[at..at + found.length].trim_end().len();
        self.nodes.push(ClauseNode {
            kind: found.kind,
            number: found.number,
            title: found.title.clone(),
            path,
            citation,
            parent,
            span: at..text.len(),
            heading: at..end,
            own: end..text.len(),
            deleted: false,
            certain,
        });
        self.last_child.insert((parent, found.kind), index);
        self.stack.push(index);
        index
    }

    fn finish(mut self, text: &str) -> StatuteOutline {
        let mut open: Vec<usize> = Vec::new();
        for index in 0..self.nodes.len() {
            let (start, parent) = {
                let node = &self.nodes[index];
                (node.span.start, node.parent)
            };
            while let Some(top) = open.last().copied().filter(|top| Some(*top) != parent) {
                let shared = self.nodes[top].span.start == start;
                let end = if shared { text.len() } else { start };
                self.nodes[top].span.end = end;
                self.nodes[top].own.end = self.nodes[top].own.end.min(end);
                open.pop();
            }
            if let Some(parent) = parent.and_then(|parent| self.nodes.get_mut(parent)) {
                let from = parent.own.start;
                parent.own.end = parent.own.end.min(start).max(from);
            }
            open.push(index);
        }
        for index in (1..self.nodes.len()).rev() {
            if self.nodes[index - 1].span.start == self.nodes[index].span.start
                && self.nodes[index - 1].kind == self.nodes[index].kind
            {
                let (span, own) = (
                    self.nodes[index].span.clone(),
                    self.nodes[index].own.clone(),
                );
                self.nodes[index - 1].span = span;
                self.nodes[index - 1].own = own;
            }
        }
        for node in &mut self.nodes {
            let trimmed = text[node.span.clone()].trim_end().len();
            node.span.end = (node.span.start + trimmed).max(node.heading.end);
            node.own.end = node.own.end.min(node.span.end).max(node.own.start);
            node.deleted = deletes(&text[node.heading.end..node.span.end]);
        }
        StatuteOutline {
            nodes: self.nodes,
            issues: self.issues,
        }
    }
}

/// Whether a wrapped line could continue with the sentence ending 다.
fn ends_like_a_verb(line: &str) -> bool {
    line.ends_with([
        '한', '된', '는', '있', '없', '않', '니', '이', '였', '했', '겠', '같', '진', '인', '른',
        '하', '되', '간', '난', '본', '둔', '쓴', '린', '킨', '았', '었', '렇', '졌', '친', '운',
    ])
}
