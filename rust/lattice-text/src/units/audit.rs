use std::ops::Range;

use super::catalog::Unit;
use super::compare::{against_literal, exactly, is_percent, Outcome};
use super::eval::{evaluate, Quantity};
use super::lexer::{tokenize, Literal, Operator, Token, TokenKind};
use super::ratio::Ratio;
use super::{ClaimKind, Finding, Reason, Verdict};

const MAX_RUN: usize = 64;
const FUNCTIONS: &[&str] = &[
    "log", "ln", "lg", "sin", "cos", "tan", "sqrt", "exp", "max", "min", "lim", "mod", "abs",
    "floor", "ceil", "round",
];

struct Line<'a> {
    text: &'a str,
    offset: usize,
    tokens: Vec<Token>,
}

pub fn check_line(text: &str, offset: usize, findings: &mut Vec<Finding>) {
    if !text.bytes().any(|byte| byte.is_ascii_digit()) {
        return;
    }
    let mut tokens = tokenize(text);
    let bullet = matches!(
        tokens.as_slice(),
        [first, second, ..]
            if matches!(
                first.kind,
                TokenKind::Operator(Operator::Subtract | Operator::Multiply | Operator::Add)
            ) && second.spaced
    );
    if bullet {
        tokens.remove(0);
    }
    let line = Line {
        text,
        offset,
        tokens,
    };
    for at in 0..line.tokens.len() {
        let found = match &line.tokens[at].kind {
            TokenKind::Equals { approximate } => line.equation(at, *approximate),
            TokenKind::Literal(_) => line
                .conversion(at)
                .or_else(|| line.share(at))
                .or_else(|| line.change(at)),
            _ => None,
        };
        findings.extend(found);
    }
}

fn is_expression(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Literal(_)
            | TokenKind::Operator(_)
            | TokenKind::Open
            | TokenKind::Close
            | TokenKind::Approximately
    )
}

fn measured_pair(left: &Literal, right: &Literal) -> bool {
    match (&left.unit, &right.unit) {
        (Some(a), Some(b)) => {
            a.symbol != b.symbol && a.dimension == b.dimension && !a.dimension.is_dimensionless()
        }
        _ => false,
    }
}

fn plain_literal(tokens: &[Token]) -> Option<Literal> {
    match tokens {
        [token] => match &token.kind {
            TokenKind::Literal(literal) => Some(literal.as_ref().clone()),
            _ => None,
        },
        [sign, token] if matches!(sign.kind, TokenKind::Operator(Operator::Subtract)) => {
            let mut literal = plain_literal(std::slice::from_ref(token))?;
            literal.value = literal.value.neg()?;
            Some(literal)
        }
        _ => None,
    }
}

fn declares_rate(unit: Option<&Unit>) -> bool {
    unit.is_some_and(|unit| unit.dimension.is_countable())
}

impl Line<'_> {
    fn word(&self, at: usize) -> Option<&str> {
        let token = self.tokens.get(at)?;
        matches!(token.kind, TokenKind::Word).then(|| &self.text[token.start..token.end])
    }

    fn literal(&self, at: usize) -> Option<&Literal> {
        match &self.tokens.get(at)?.kind {
            TokenKind::Literal(literal) => Some(literal.as_ref()),
            _ => None,
        }
    }

    fn finding(
        &self,
        outcome: Outcome,
        kind: ClaimKind,
        tokens: Range<usize>,
        stated: Option<&Literal>,
    ) -> Finding {
        let range = (
            self.tokens[tokens.start].start,
            self.tokens[tokens.end - 1].end,
        );
        outcome.finding(kind, self.text, range, self.offset, stated)
    }

    fn left_side(&self, equals: usize) -> Option<Range<usize>> {
        let mut start = equals;
        let mut open = 0usize;
        while start > 0 && is_expression(&self.tokens[start - 1].kind) {
            match self.tokens[start - 1].kind {
                TokenKind::Close => open += 1,
                TokenKind::Open if open == 0 => break,
                TokenKind::Open => open -= 1,
                _ => {}
            }
            start -= 1;
            if equals - start > MAX_RUN {
                return None;
            }
        }
        if open != 0 {
            let list_mark = matches!(self.tokens.get(start + 1)?.kind, TokenKind::Close)
                && self.literal(start).is_some_and(|mark| mark.unit.is_none());
            if !list_mark || open != 1 {
                return None;
            }
            start += 2;
        }
        let first = self.tokens.get(start).filter(|_| start < equals)?;
        let Some(previous) = start.checked_sub(1) else {
            return Some(start..equals);
        };
        match &self.tokens[previous].kind {
            TokenKind::Unknown => return None,
            TokenKind::Word => {
                let word = self.word(previous)?.to_ascii_lowercase();
                let joined = matches!(first.kind, TokenKind::Operator(_))
                    || (matches!(first.kind, TokenKind::Open) && !first.spaced);
                if joined || FUNCTIONS.contains(&word.as_str()) {
                    return None;
                }
            }
            _ => {}
        }
        let mut before = previous;
        while before > 0 && self.word(before).is_some() {
            before -= 1;
            if matches!(
                self.tokens[before].kind,
                TokenKind::Operator(_) | TokenKind::Unknown
            ) {
                return None;
            }
        }
        Some(start..equals)
    }

    fn right_side(&self, equals: usize) -> Option<Range<usize>> {
        let mut end = equals + 1;
        let mut open = 0usize;
        while let Some(token) = self
            .tokens
            .get(end)
            .filter(|token| is_expression(&token.kind))
        {
            match token.kind {
                TokenKind::Open => {
                    let claim = end > equals + 1 && self.literal(end - 1).is_some() && open == 0;
                    if claim {
                        break;
                    }
                    open += 1;
                }
                TokenKind::Close if open == 0 => break,
                TokenKind::Close => open -= 1,
                _ => {}
            }
            end += 1;
            if end - equals > MAX_RUN {
                return None;
            }
        }
        let cut = self.tokens.get(end).is_some_and(|next| {
            matches!(next.kind, TokenKind::Unknown)
                || (matches!(next.kind, TokenKind::Word)
                    && !next.spaced
                    && self.text[next.start..].starts_with(|ch: char| ch.is_ascii()))
        });
        (!cut && end > equals + 1).then_some(equals + 1..end)
    }

    fn side(&self, range: Range<usize>) -> (Vec<Token>, bool) {
        let tokens = &self.tokens[range];
        let kept: Vec<Token> = tokens
            .iter()
            .filter(|token| !matches!(token.kind, TokenKind::Approximately))
            .cloned()
            .collect();
        let approximate = kept.len() != tokens.len();
        (kept, approximate)
    }

    fn equation(&self, at: usize, approximate: bool) -> Option<Finding> {
        let left_range = self.left_side(at)?;
        let right_range = self.right_side(at)?;
        let covered = left_range.start..right_range.end;
        let (left, left_approximate) = self.side(left_range);
        let (right, right_approximate) = self.side(right_range);
        let approximate = approximate || left_approximate || right_approximate;
        let (left_literal, right_literal) = (plain_literal(&left), plain_literal(&right));

        let mut kind = ClaimKind::Equation;
        if let (Some(a), Some(b)) = (&left_literal, &right_literal) {
            let (a, b) = (a.unit.as_ref(), b.unit.as_ref());
            if a.map(|unit| &unit.symbol) == b.map(|unit| &unit.symbol) {
                return None;
            }
            kind = ClaimKind::Conversion;
            let different = a.map(|unit| &unit.dimension) != b.map(|unit| &unit.dimension);
            if different && (declares_rate(a) || declares_rate(b)) {
                let outcome = Outcome::failed(Reason::DeclaredRate);
                return Some(self.finding(outcome, kind, covered, right_literal.as_ref()));
            }
        }
        let outcome = match (evaluate(&left), evaluate(&right)) {
            (Err(Reason::Unsupported), _) | (_, Err(Reason::Unsupported)) => return None,
            (Err(reason), _) | (_, Err(reason)) => Outcome::failed(reason),
            (Ok(computed), Ok(other)) => match (&left_literal, &right_literal) {
                (_, Some(stated)) => against_literal(&computed, stated, approximate),
                (Some(stated), None) => against_literal(&other, stated, approximate),
                (None, None) => exactly(&computed, &other),
            },
        };
        let stated = right_literal.as_ref().or(left_literal.as_ref());
        let unnamed = stated.is_some_and(|literal| literal.unit.is_none())
            && outcome.verdict == Verdict::UnitMismatch
            && self.word(covered.end).is_some();
        let outcome = if unnamed {
            let word = self.word(covered.end).unwrap_or_default();
            Outcome::failed(Reason::UnknownUnit(word.to_string()))
        } else {
            outcome
        };
        Some(self.finding(outcome, kind, covered, stated))
    }

    fn approximate_literal(&self, at: usize) -> Option<(usize, &Literal, bool)> {
        if matches!(self.tokens.get(at)?.kind, TokenKind::Approximately) {
            return Some((at + 1, self.literal(at + 1)?, true));
        }
        Some((at, self.literal(at)?, false))
    }

    fn conversion(&self, at: usize) -> Option<Finding> {
        let given = self.literal(at)?;
        let bracketed = matches!(self.tokens.get(at + 1)?.kind, TokenKind::Open);
        let mut next = at + 1;
        if bracketed || matches!(self.word(next), Some("은" | "는")) {
            next += 1;
        } else {
            while matches!(
                self.word(next),
                Some("is" | "are" | "equals" | "equal" | "to" | "about")
            ) {
                next += 1;
            }
            if !matches!(self.word(at + 1), Some("is" | "are" | "equals")) {
                return None;
            }
        }
        let (end, stated, approximate) = self.approximate_literal(next)?;
        if !measured_pair(given, stated) {
            return None;
        }
        let closed = match self.tokens.get(end + 1).map(|token| &token.kind) {
            Some(TokenKind::Close) => true,
            None | Some(TokenKind::Break) => !bracketed,
            Some(TokenKind::Word) => {
                !bracketed
                    && self.word(end + 1).is_some_and(|word| {
                        ["이다", "입니다", "이며", "이고", "와", "과", "에", "로"]
                            .iter()
                            .any(|ending| word.starts_with(ending))
                    })
            }
            _ => false,
        };
        if !closed {
            return None;
        }
        let outcome = match Quantity::of(given) {
            Ok(quantity) => against_literal(&quantity, stated, approximate),
            Err(reason) => Outcome::failed(reason),
        };
        Some(self.finding(outcome, ClaimKind::Conversion, at..end + 1, Some(stated)))
    }

    fn percent_near(&self, from: usize) -> Option<(usize, &Literal, bool)> {
        let mut approximate = false;
        for at in from..(from + 5).min(self.tokens.len()) {
            match &self.tokens[at].kind {
                TokenKind::Literal(literal) => {
                    return (is_percent(literal) || self.is_points(literal)).then_some((
                        at,
                        literal,
                        approximate,
                    ));
                }
                TokenKind::Approximately => approximate = true,
                TokenKind::Open | TokenKind::Equals { .. } => {}
                TokenKind::Break
                    if &self.text[self.tokens[at].start..self.tokens[at].end] == "," => {}
                TokenKind::Word
                    if matches!(
                        self.word(at),
                        Some(
                            "은" | "는"
                                | "이"
                                | "가"
                                | "으로"
                                | "로"
                                | "즉"
                                | "전체의"
                                | "is"
                                | "are"
                                | "or"
                                | "which"
                                | "a"
                                | "an"
                        )
                    ) => {}
                _ => return None,
            }
        }
        None
    }

    fn is_points(&self, literal: &Literal) -> bool {
        literal
            .unit
            .as_ref()
            .is_some_and(|unit| unit.symbol.starts_with('%') && unit.symbol != "%")
    }

    /// `120명 중 30명(25%)` and `30 out of 120 (25%)`.
    fn share(&self, at: usize) -> Option<Finding> {
        let (second, korean) = match (self.word(at + 1)?, self.word(at + 2)) {
            ("중" | "가운데", _) => (at + 2, true),
            ("of", _) => (at + 2, false),
            ("out", Some("of")) => (at + 3, false),
            _ => return None,
        };
        let (first, other) = (self.literal(at)?, self.literal(second)?);
        let (whole, part) = if korean {
            (first, other)
        } else {
            (other, first)
        };
        if is_percent(first) || is_percent(other) {
            return None;
        }
        let (end, stated, approximate) = self.percent_near(second + 1)?;
        if self.is_points(stated) || self.direction(end + 1).is_some() {
            return None;
        }
        let (whole, part) = (Quantity::of(whole).ok()?, Quantity::of(part).ok()?);
        if !whole.dimension.comparable(&part.dimension) {
            return None;
        }
        let outcome = match part.value.div(whole.value) {
            Some(value) => against_literal(&Quantity::plain(value), stated, approximate),
            None if whole.value.is_zero() => Outcome::failed(Reason::DivisionByZero),
            None => Outcome::failed(Reason::Overflow),
        };
        Some(self.finding(outcome, ClaimKind::Ratio, at..end + 1, Some(stated)))
    }

    fn direction(&self, at: usize) -> Option<i128> {
        let word = self.word(at)?.to_ascii_lowercase();
        let starts = |stems: &[&str]| stems.iter().any(|stem| word.starts_with(stem));
        if starts(&[
            "증가", "상승", "성장", "늘", "올", "increas", "growth", "rise", "gain",
        ]) {
            Some(1)
        } else if starts(&[
            "감소", "하락", "줄", "내", "decreas", "declin", "drop", "reduc",
        ]) {
            Some(-1)
        } else {
            None
        }
    }

    /// `100만 원에서 120만 원으로 20% 증가` and `from 100 to 120, a 20% increase`.
    fn change(&self, at: usize) -> Option<Finding> {
        let second = at + 2;
        match self.word(at + 1)? {
            "에서" if matches!(self.word(second + 1), Some("으로" | "로")) => {}
            "to" if at > 0 && self.word(at - 1) == Some("from") => {}
            _ => return None,
        }
        let (before, after) = (self.literal(at)?, self.literal(second)?);
        let (end, stated, approximate) = self.percent_near(second + 1)?;
        let sign = self.direction(end + 1)?;
        let (from, to) = (Quantity::of(before).ok()?, Quantity::of(after).ok()?);
        if from.dimension != to.dimension {
            return None;
        }
        let points = self.is_points(stated);
        if points && !(is_percent(before) && is_percent(after)) {
            return None;
        }
        let covered = at..end + 2;
        let difference = to
            .value
            .sub(from.value)
            .and_then(|value| value.mul(Ratio::integer(sign)));
        let outcome = match difference {
            Some(value) if points => {
                let points = value
                    .mul(Ratio::integer(100))
                    .map(|value| Quantity::measure(value, stated.unit.as_ref()));
                match points {
                    Some(Ok(quantity)) => against_literal(&quantity, stated, approximate),
                    _ => Outcome::failed(Reason::Overflow),
                }
            }
            _ if from.value.is_zero() => Outcome::failed(Reason::DivisionByZero),
            Some(value) => match value.div(from.value) {
                Some(value) => against_literal(&Quantity::plain(value), stated, approximate),
                None => Outcome::failed(Reason::Overflow),
            },
            None => Outcome::failed(Reason::Overflow),
        };
        Some(self.finding(outcome, ClaimKind::Change, covered, Some(stated)))
    }
}
