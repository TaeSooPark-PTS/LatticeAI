use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    Chars {
        ranges: Vec<(char, char)>,
        negated: bool,
    },
    Rule(usize),
}

impl Element {
    pub fn matches(&self, c: char) -> bool {
        match self {
            Element::Chars { ranges, negated } => {
                ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *negated
            }
            Element::Rule(_) => false,
        }
    }

    fn single(c: char) -> Self {
        Element::Chars {
            ranges: vec![(c, c)],
            negated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarError(pub String);

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "grammar error: {}", self.0)
    }
}

impl std::error::Error for GrammarError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grammar {
    rules: Vec<Vec<Vec<Element>>>,
    names: Vec<String>,
    root: usize,
}

impl Grammar {
    pub fn parse(src: &str) -> Result<Self, GrammarError> {
        Parser::new(src).parse()
    }

    pub fn root(&self) -> usize {
        self.root
    }

    pub fn alternatives(&self, rule: usize) -> &[Vec<Element>] {
        self.rules.get(rule).map_or(&[], Vec::as_slice)
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn rule_id(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|candidate| candidate == name)
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    rules: Vec<Option<Vec<Vec<Element>>>>,
    names: Vec<String>,
    index: HashMap<String, usize>,
    fresh: usize,
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

impl Parser {
    fn new(src: &str) -> Self {
        Self {
            chars: src.chars().collect(),
            pos: 0,
            rules: Vec::new(),
            names: Vec::new(),
            index: HashMap::new(),
            fresh: 0,
        }
    }

    fn err<T>(&self, message: impl Into<String>) -> Result<T, GrammarError> {
        Err(GrammarError(format!("{} at offset {}", message.into(), self.pos)))
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn next(&mut self) -> Result<char, GrammarError> {
        let c = self
            .peek()
            .ok_or_else(|| GrammarError("unexpected end of grammar".into()))?;
        self.pos += 1;
        Ok(c)
    }

    fn symbol_id(&mut self, name: &str) -> usize {
        if let Some(&id) = self.index.get(name) {
            return id;
        }
        let id = self.rules.len();
        self.rules.push(None);
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), id);
        id
    }

    fn fresh_rule(&mut self, base: &str) -> usize {
        loop {
            self.fresh += 1;
            let name = format!("{base}_{}", self.fresh);
            if !self.index.contains_key(&name) {
                return self.symbol_id(&name);
            }
        }
    }

    fn define(&mut self, id: usize, alternatives: Vec<Vec<Element>>) {
        if let Some(slot) = self.rules.get_mut(id) {
            *slot = Some(alternatives);
        }
    }

    fn skip_space(&mut self, newline_ok: bool) {
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' => self.pos += 1,
                '#' => {
                    while let Some(c) = self.peek() {
                        if c == '\n' || c == '\r' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                '\n' | '\r' if newline_ok => self.pos += 1,
                _ => break,
            }
        }
    }

    fn parse_name(&mut self) -> Result<String, GrammarError> {
        let start = self.pos;
        while self.peek().is_some_and(is_word_char) {
            self.pos += 1;
        }
        if start == self.pos {
            return self.err("expecting rule name");
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_hex(&mut self, digits: usize) -> Result<char, GrammarError> {
        let mut value = 0u32;
        for _ in 0..digits {
            let c = self.next()?;
            let digit = c
                .to_digit(16)
                .ok_or_else(|| GrammarError(format!("invalid hex digit {c:?}")))?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| GrammarError(format!("invalid code point {value:#x}")))
    }

    fn parse_char(&mut self) -> Result<char, GrammarError> {
        let c = self.next()?;
        if c != '\\' {
            return Ok(c);
        }
        match self.next()? {
            'x' => self.parse_hex(2),
            'u' => self.parse_hex(4),
            'U' => self.parse_hex(8),
            't' => Ok('\t'),
            'r' => Ok('\r'),
            'n' => Ok('\n'),
            e @ ('\\' | '"' | '[' | ']' | '-' | '^') => Ok(e),
            other => self.err(format!("unknown escape \\{other}")),
        }
    }

    fn parse_count(&mut self) -> Option<usize> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if start == self.pos {
            return None;
        }
        self.chars[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    fn parse(mut self) -> Result<Grammar, GrammarError> {
        self.skip_space(true);
        while self.peek().is_some() {
            self.parse_rule()?;
        }
        let root = *self
            .index
            .get("root")
            .ok_or_else(|| GrammarError("grammar has no root rule".into()))?;
        let mut rules = Vec::with_capacity(self.rules.len());
        for (id, rule) in self.rules.into_iter().enumerate() {
            match rule {
                Some(alternatives) => rules.push(alternatives),
                None => {
                    return Err(GrammarError(format!(
                        "undefined rule {}",
                        self.names[id]
                    )))
                }
            }
        }
        Ok(Grammar {
            rules,
            names: self.names,
            root,
        })
    }

    fn parse_rule(&mut self) -> Result<(), GrammarError> {
        let name = self.parse_name()?;
        self.skip_space(false);
        if self.peek() != Some(':') || self.peek_at(1) != Some(':') || self.peek_at(2) != Some('=')
        {
            return self.err("expecting ::=");
        }
        self.pos += 3;
        self.skip_space(true);
        let id = self.symbol_id(&name);
        let alternatives = self.parse_alternates(&name, false)?;
        self.define(id, alternatives);
        if self.peek() == Some('\r') {
            self.pos += 1;
        }
        match self.peek() {
            Some('\n') => self.pos += 1,
            None => {}
            Some(other) => return self.err(format!("expecting newline or end, found {other:?}")),
        }
        self.skip_space(true);
        Ok(())
    }

    fn parse_alternates(
        &mut self,
        name: &str,
        nested: bool,
    ) -> Result<Vec<Vec<Element>>, GrammarError> {
        let mut alternatives = vec![self.parse_sequence(name, nested)?];
        while self.peek() == Some('|') {
            self.pos += 1;
            self.skip_space(true);
            alternatives.push(self.parse_sequence(name, nested)?);
        }
        Ok(alternatives)
    }

    fn parse_sequence(&mut self, name: &str, nested: bool) -> Result<Vec<Element>, GrammarError> {
        let mut seq: Vec<Element> = Vec::new();
        let mut last_start: Option<usize> = None;
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    self.pos += 1;
                    last_start = Some(seq.len());
                    while self.peek() != Some('"') {
                        if self.peek().is_none() {
                            return self.err("unterminated literal");
                        }
                        let ch = self.parse_char()?;
                        seq.push(Element::single(ch));
                    }
                    self.pos += 1;
                }
                '[' => {
                    self.pos += 1;
                    let negated = if self.peek() == Some('^') {
                        self.pos += 1;
                        true
                    } else {
                        false
                    };
                    let mut ranges = Vec::new();
                    while self.peek() != Some(']') {
                        if self.peek().is_none() {
                            return self.err("unterminated character class");
                        }
                        let lo = self.parse_char()?;
                        let hi = if self.peek() == Some('-') && self.peek_at(1) != Some(']') {
                            self.pos += 1;
                            self.parse_char()?
                        } else {
                            lo
                        };
                        ranges.push((lo, hi));
                    }
                    self.pos += 1;
                    last_start = Some(seq.len());
                    seq.push(Element::Chars { ranges, negated });
                }
                '(' => {
                    self.pos += 1;
                    self.skip_space(true);
                    let sub = self.fresh_rule(name);
                    let alternatives = self.parse_alternates(name, true)?;
                    self.define(sub, alternatives);
                    if self.peek() != Some(')') {
                        return self.err("expecting )");
                    }
                    self.pos += 1;
                    last_start = Some(seq.len());
                    seq.push(Element::Rule(sub));
                }
                '.' => {
                    self.pos += 1;
                    last_start = Some(seq.len());
                    seq.push(Element::Chars {
                        ranges: Vec::new(),
                        negated: true,
                    });
                }
                '*' | '+' | '?' => {
                    self.pos += 1;
                    let (min, max) = match c {
                        '*' => (0, None),
                        '+' => (1, None),
                        _ => (0, Some(1)),
                    };
                    self.repeat(&mut seq, last_start.take(), min, max, name)?;
                }
                '{' => {
                    self.pos += 1;
                    self.skip_space(false);
                    let min = self.parse_count();
                    self.skip_space(false);
                    let max = if self.peek() == Some(',') {
                        self.pos += 1;
                        self.skip_space(false);
                        self.parse_count()
                    } else {
                        Some(min.unwrap_or(0))
                    };
                    self.skip_space(false);
                    if self.peek() != Some('}') {
                        return self.err("expecting }");
                    }
                    self.pos += 1;
                    self.repeat(&mut seq, last_start.take(), min.unwrap_or(0), max, name)?;
                }
                c if is_word_char(c) => {
                    let ref_name = self.parse_name()?;
                    let id = self.symbol_id(&ref_name);
                    last_start = Some(seq.len());
                    seq.push(Element::Rule(id));
                }
                _ => break,
            }
            self.skip_space(nested);
        }
        Ok(seq)
    }

    fn repeat(
        &mut self,
        seq: &mut Vec<Element>,
        last_start: Option<usize>,
        min: usize,
        max: Option<usize>,
        name: &str,
    ) -> Result<(), GrammarError> {
        let Some(start) = last_start else {
            return self.err("repetition without a preceding item");
        };
        let sub = seq.split_off(start);
        for _ in 0..min {
            seq.extend(sub.iter().cloned());
        }
        match max {
            None => {
                let id = self.fresh_rule(name);
                let mut looped = sub;
                looped.push(Element::Rule(id));
                self.define(id, vec![looped, Vec::new()]);
                seq.push(Element::Rule(id));
            }
            Some(max) => {
                if max < min {
                    return self.err(format!("repetition maximum {max} is below minimum {min}"));
                }
                let mut tail: Option<usize> = None;
                for _ in min..max {
                    let id = self.fresh_rule(name);
                    let mut first = sub.clone();
                    if let Some(inner) = tail {
                        first.push(Element::Rule(inner));
                    }
                    self.define(id, vec![first, Vec::new()]);
                    tail = Some(id);
                }
                if let Some(id) = tail {
                    seq.push(Element::Rule(id));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_literals_classes_groups_comments_and_repetitions() {
        let grammar = Grammar::parse(
            "root ::= \"a\" [b-d]+ (\"x\" | \"y\")? digit{2,3} # trailing\n\ndigit ::= [0-9]\n",
        )
        .expect("parse");
        assert!(grammar.rule_count() >= 3);
        assert!(grammar.rule_id("digit").is_some());
        assert_eq!(grammar.root(), grammar.rule_id("root").expect("root"));
    }

    #[test]
    fn decodes_escapes_and_negated_classes() {
        let grammar = Grammar::parse("root ::= [^\"\\\\\\x7F\\x00-\\x1F] \"\\n\\u00e9\"\n")
            .expect("parse");
        let first = &grammar.alternatives(grammar.root())[0];
        assert!(first[0].matches('a'));
        assert!(!first[0].matches('"'));
        assert!(!first[0].matches('\\'));
        assert!(!first[0].matches('\u{1}'));
        assert!(first[1].matches('\n'));
        assert!(first[2].matches('\u{e9}'));
    }

    #[test]
    fn rejects_undefined_rules_missing_root_and_bad_repetition() {
        assert!(Grammar::parse("root ::= missing\n").is_err());
        assert!(Grammar::parse("item ::= \"a\"\n").is_err());
        assert!(Grammar::parse("root ::= *\n").is_err());
        assert!(Grammar::parse("root ::= \"a\"{3,1}\n").is_err());
        assert!(Grammar::parse("root ::= \"unterminated\n").is_err());
    }
}
