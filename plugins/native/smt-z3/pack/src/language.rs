//! The small language of rules, such as `인건비 + 장비 <= 1000 and not 휴일`.

use std::collections::HashMap;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use num_traits::{One, Zero};

use crate::number::{self, Number};
use crate::problem::{Sort, Term, Variable};

const MAX_DEPTH: usize = 100;
const MAX_TOKENS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Name(String),
    Text(String),
    Number(Number),
    Sign(&'static str),
}

/// Longer signs come first.
const SIGNS: [(&str, &str); 25] = [
    ("<=>", "<=>"),
    ("<->", "<=>"),
    ("->", "->"),
    ("=>", "->"),
    ("<=", "<="),
    (">=", ">="),
    ("!=", "!="),
    ("<>", "!="),
    ("==", "="),
    ("&&", "and"),
    ("||", "or"),
    ("≤", "<="),
    ("≥", ">="),
    ("≠", "!="),
    ("=", "="),
    ("<", "<"),
    (">", ">"),
    ("!", "not"),
    ("+", "+"),
    ("-", "-"),
    ("*", "*"),
    ("/", "/"),
    ("(", "("),
    (")", ")"),
    (",", ","),
];

fn wrong(message: impl Into<String>) -> PackError {
    PackError::invalid(message)
}

fn tokens(text: &str) -> PackResult<Vec<Token>> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if found.len() >= MAX_TOKENS {
            return Err(PackError::new(ErrorCode::LimitExceeded, "is too long"));
        }
        let length = |fits: fn(char) -> bool| rest.find(|c| !fits(c)).unwrap_or(rest.len());
        let used = if first == '"' || first == '\'' || first == '`' {
            let inner = &rest[1..];
            let end = inner
                .find(first)
                .ok_or_else(|| wrong(format!("a {first} is never closed")))?;
            let inside = inner[..end].to_string();
            found.push(if first == '`' {
                Token::Name(inside)
            } else {
                Token::Text(inside)
            });
            end + 2
        } else if first.is_ascii_digit() {
            let end = length(|c| c.is_ascii_digit() || c == '.' || c == '_');
            let number = number::parse(&rest[..end])
                .ok_or_else(|| wrong(format!("`{}` is not a number", &rest[..end])))?;
            found.push(Token::Number(number));
            end
        } else if first.is_alphabetic() || first == '_' {
            let end = length(|c| c.is_alphanumeric() || c == '_' || c == '.');
            let word = &rest[..end];
            found.push(match word {
                "and" => Token::Sign("and"),
                "or" => Token::Sign("or"),
                "not" => Token::Sign("not"),
                _ => Token::Name(word.to_string()),
            });
            end
        } else {
            let (sign, meaning) = SIGNS
                .iter()
                .find(|(sign, _)| rest.starts_with(sign))
                .ok_or_else(|| wrong(format!("`{first}` has no meaning here")))?;
            found.push(Token::Sign(meaning));
            sign.len()
        };
        rest = rest[used..].trim_start();
    }
    Ok(found)
}

/// The names that rules may use.
#[derive(Debug)]
pub struct Names<'a> {
    places: HashMap<&'a str, (usize, &'a Sort)>,
}

/// An expression with its kind of value.
#[derive(Debug, Clone)]
enum Typed<'a> {
    Bool(Term),
    Number(Term),
    Choice(Term, &'a [String]),
    /// A text that becomes an option when it meets a variable.
    Text(String),
}

impl Typed<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Self::Bool(_) => "yes or no",
            Self::Number(_) => "a number",
            Self::Choice(..) => "one of the options",
            Self::Text(_) => "a text",
        }
    }
}

impl<'a> Names<'a> {
    pub fn new(variables: &'a [Variable]) -> PackResult<Self> {
        let mut places = HashMap::new();
        for (place, variable) in variables.iter().enumerate() {
            if places
                .insert(variable.name.as_str(), (place, &variable.sort))
                .is_some()
            {
                return Err(wrong(format!("the name `{}` is used twice", variable.name)));
            }
        }
        Ok(Self { places })
    }

    /// Reads a rule, which is an expression that is true or false.
    pub fn rule(&self, text: &str) -> PackResult<Term> {
        let mut parser = Parser {
            names: self,
            tokens: tokens(text)?,
            place: 0,
            depth: 0,
        };
        let term = parser.expression()?;
        if let Some(token) = parser.tokens.get(parser.place) {
            return Err(wrong(format!("{} does not fit here", show(token))));
        }
        truth(term)
    }
}

fn show(token: &Token) -> String {
    match token {
        Token::Name(name) => format!("`{name}`"),
        Token::Text(text) => format!("\"{text}\""),
        Token::Number(number) => format!("`{}`", number::show(number)),
        Token::Sign(sign) => format!("`{sign}`"),
    }
}

fn truth(typed: Typed<'_>) -> PackResult<Term> {
    match typed {
        Typed::Bool(term) => Ok(term),
        other => Err(wrong(format!(
            "needs something that is true or false, but found {}",
            other.kind()
        ))),
    }
}

fn number(typed: Typed<'_>) -> PackResult<Term> {
    match typed {
        Typed::Number(term) => Ok(term),
        other => Err(wrong(format!("needs a number, but found {}", other.kind()))),
    }
}

fn option(text: &str, options: &[String]) -> PackResult<Term> {
    let place = options.iter().position(|option| option == text);
    place
        .map(|place| Term::Number(Number::from_integer(place.into())))
        .ok_or_else(|| wrong(format!("\"{text}\" is none of: {}", options.join(", "))))
}

fn equal(left: Typed<'_>, right: Typed<'_>) -> PackResult<Term> {
    let both = |left, right| Term::Equal(Box::new(left), Box::new(right));
    match (left, right) {
        (Typed::Bool(left), Typed::Bool(right)) => Ok(Term::Same(Box::new(left), Box::new(right))),
        (Typed::Number(left), Typed::Number(right)) => Ok(both(left, right)),
        (Typed::Choice(left, a), Typed::Choice(right, b)) if a == b => Ok(both(left, right)),
        (Typed::Choice(..), Typed::Choice(..)) => {
            Err(wrong("compares variables that have different options"))
        }
        (Typed::Choice(term, options), Typed::Text(text))
        | (Typed::Text(text), Typed::Choice(term, options)) => {
            Ok(both(term, option(&text, options)?))
        }
        (left, right) => Err(wrong(format!(
            "compares {} with {}",
            left.kind(),
            right.kind()
        ))),
    }
}

fn different<'a>(values: &[Typed<'a>]) -> PackResult<Term> {
    let mut pairs = Vec::new();
    for (place, left) in values.iter().enumerate() {
        for right in &values[place + 1..] {
            pairs.push(equal(left.clone(), right.clone())?.negated());
        }
    }
    Ok(Term::And(pairs))
}

fn chosen<'a>(condition: Term, yes: Typed<'a>, no: Typed<'a>) -> PackResult<Typed<'a>> {
    let merge = |yes, no| Term::If(Box::new(condition), Box::new(yes), Box::new(no));
    Ok(match (yes, no) {
        (Typed::Bool(yes), Typed::Bool(no)) => Typed::Bool(merge(yes, no)),
        (Typed::Number(yes), Typed::Number(no)) => Typed::Number(merge(yes, no)),
        (Typed::Choice(yes, a), Typed::Choice(no, b)) if a == b => Typed::Choice(merge(yes, no), a),
        (Typed::Choice(yes, options), Typed::Text(no)) => {
            Typed::Choice(merge(yes, option(&no, options)?), options)
        }
        (Typed::Text(yes), Typed::Choice(no, options)) => {
            Typed::Choice(merge(option(&yes, options)?, no), options)
        }
        (yes, no) => return Err(wrong(format!("`if` gives {} or {}", yes.kind(), no.kind()))),
    })
}

struct Parser<'n, 'a> {
    names: &'n Names<'a>,
    tokens: Vec<Token>,
    place: usize,
    depth: usize,
}

impl<'a> Parser<'_, 'a> {
    fn takes(&mut self, sign: &str) -> bool {
        let found = matches!(self.tokens.get(self.place), Some(Token::Sign(next)) if *next == sign);
        self.place += usize::from(found);
        found
    }

    fn needs(&mut self, sign: &str) -> PackResult<()> {
        if self.takes(sign) {
            Ok(())
        } else {
            Err(wrong(match self.tokens.get(self.place) {
                Some(token) => format!("needs `{sign}` before {}", show(token)),
                None => format!("needs `{sign}` at the end"),
            }))
        }
    }

    fn deeper<T>(&mut self, inner: impl FnOnce(&mut Self) -> PackResult<T>) -> PackResult<T> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "has too many brackets inside each other",
            ));
        }
        let result = inner(self);
        self.depth -= 1;
        result
    }

    fn expression(&mut self) -> PackResult<Typed<'a>> {
        self.deeper(|parser| {
            let left = parser.implication()?;
            if parser.takes("<=>") {
                let right = truth(parser.implication()?)?;
                return Ok(Typed::Bool(Term::Same(
                    Box::new(truth(left)?),
                    Box::new(right),
                )));
            }
            Ok(left)
        })
    }

    /// `a -> b -> c` means `a -> (b -> c)`.
    fn implication(&mut self) -> PackResult<Typed<'a>> {
        self.deeper(|parser| {
            let left = parser.either()?;
            if parser.takes("->") {
                let right = truth(parser.implication()?)?;
                return Ok(Typed::Bool(Term::implies(truth(left)?, right)));
            }
            Ok(left)
        })
    }

    fn either(&mut self) -> PackResult<Typed<'a>> {
        let first = self.both()?;
        if !self.takes("or") {
            return Ok(first);
        }
        let mut terms = vec![truth(first)?, truth(self.both()?)?];
        while self.takes("or") {
            terms.push(truth(self.both()?)?);
        }
        Ok(Typed::Bool(Term::Or(terms)))
    }

    fn both(&mut self) -> PackResult<Typed<'a>> {
        let first = self.negation()?;
        if !self.takes("and") {
            return Ok(first);
        }
        let mut terms = vec![truth(first)?, truth(self.negation()?)?];
        while self.takes("and") {
            terms.push(truth(self.negation()?)?);
        }
        Ok(Typed::Bool(Term::And(terms)))
    }

    fn negation(&mut self) -> PackResult<Typed<'a>> {
        if self.takes("not") {
            return self.deeper(|parser| Ok(Typed::Bool(truth(parser.negation()?)?.negated())));
        }
        self.comparison()
    }

    /// `1 <= a <= 5` compares both neighbours.
    fn comparison(&mut self) -> PackResult<Typed<'a>> {
        let mut left = self.sum()?;
        let mut terms = Vec::new();
        while let Some(Token::Sign(sign @ ("=" | "!=" | "<" | "<=" | ">" | ">="))) =
            self.tokens.get(self.place)
        {
            let sign = *sign;
            self.place += 1;
            let right = self.sum()?;
            terms.push(match sign {
                "=" => equal(left, right.clone())?,
                "!=" => equal(left, right.clone())?.negated(),
                _ => {
                    let (a, b) = (Box::new(number(left)?), Box::new(number(right.clone())?));
                    match sign {
                        "<" => Term::Less(a, b),
                        "<=" => Term::LessEqual(a, b),
                        ">" => Term::Less(b, a),
                        _ => Term::LessEqual(b, a),
                    }
                }
            });
            left = right;
        }
        Ok(match terms.len() {
            0 => left,
            1 => Typed::Bool(terms.remove(0)),
            _ => Typed::Bool(Term::And(terms)),
        })
    }

    fn sum(&mut self) -> PackResult<Typed<'a>> {
        let mut left = self.product()?;
        loop {
            left = if self.takes("+") {
                let right = number(self.product()?)?;
                match number(left)? {
                    Term::Sum(mut terms) => {
                        terms.push(right);
                        Typed::Number(Term::Sum(terms))
                    }
                    left => Typed::Number(Term::Sum(vec![left, right])),
                }
            } else if self.takes("-") {
                Typed::Number(Term::minus(number(left)?, number(self.product()?)?))
            } else {
                return Ok(left);
            };
        }
    }

    fn product(&mut self) -> PackResult<Typed<'a>> {
        let mut left = self.unary()?;
        loop {
            left = if self.takes("*") {
                Typed::Number(Term::times(number(left)?, number(self.unary()?)?))
            } else if self.takes("/") {
                match number(self.unary()?)? {
                    Term::Number(by) if !by.is_zero() => {
                        Typed::Number(Term::times(number(left)?, Term::Number(by.recip())))
                    }
                    _ => return Err(wrong("can only divide by a number that is not 0")),
                }
            } else {
                return Ok(left);
            };
        }
    }

    fn unary(&mut self) -> PackResult<Typed<'a>> {
        if self.takes("-") {
            return self.deeper(|parser| {
                Ok(Typed::Number(match number(parser.unary()?)? {
                    Term::Number(number) => Term::Number(-number),
                    term => Term::times(Term::Number(-Number::one()), term),
                }))
            });
        }
        self.atom()
    }

    fn atom(&mut self) -> PackResult<Typed<'a>> {
        if self.takes("(") {
            let inner = self.expression()?;
            self.needs(")")?;
            return Ok(inner);
        }
        let token = self.tokens.get(self.place).cloned();
        self.place += 1;
        match token {
            Some(Token::Number(number)) => Ok(Typed::Number(Term::Number(number))),
            Some(Token::Text(text)) => Ok(Typed::Text(text)),
            Some(Token::Name(name)) => {
                if let Some((place, sort)) = self.names.places.get(name.as_str()) {
                    let term = Term::Variable(*place);
                    return Ok(match sort {
                        Sort::Bool => Typed::Bool(term),
                        Sort::Whole | Sort::Decimal => Typed::Number(term),
                        Sort::Choice(options) => Typed::Choice(term, options),
                    });
                }
                if self.takes("(") {
                    return self.function(&name);
                }
                match name.as_str() {
                    "true" => Ok(Typed::Bool(Term::True(true))),
                    "false" => Ok(Typed::Bool(Term::True(false))),
                    _ => Err(wrong(format!("there is no variable `{name}`"))),
                }
            }
            Some(Token::Sign(sign)) => Err(wrong(format!("`{sign}` does not fit here"))),
            None => Err(wrong("ends too early")),
        }
    }

    fn function(&mut self, name: &str) -> PackResult<Typed<'a>> {
        let mut values = Vec::new();
        if !self.takes(")") {
            loop {
                values.push(self.expression()?);
                if !self.takes(",") {
                    break;
                }
            }
            self.needs(")")?;
        }
        let one = || Term::Number(Number::one());
        let zero = || Term::Number(Number::zero());
        match (name, values.len()) {
            ("if", 3) => {
                let mut values = values.into_iter();
                match (values.next(), values.next(), values.next()) {
                    (Some(condition), Some(yes), Some(no)) => chosen(truth(condition)?, yes, no),
                    _ => Err(wrong("`if` needs three values")),
                }
            }
            ("distinct", 2..=200) => different(&values).map(Typed::Bool),
            ("sum", 1..) => values
                .into_iter()
                .map(number)
                .collect::<PackResult<_>>()
                .map(|terms| Typed::Number(Term::Sum(terms))),
            ("count", 1..) => values
                .into_iter()
                .map(|value| {
                    truth(value)
                        .map(|term| Term::If(Box::new(term), Box::new(one()), Box::new(zero())))
                })
                .collect::<PackResult<_>>()
                .map(|terms| Typed::Number(Term::Sum(terms))),
            ("if" | "distinct" | "sum" | "count", count) => {
                Err(wrong(format!("`{name}` does not work with {count} values")))
            }
            _ => Err(wrong(format!("there is no function `{name}`"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::problem::{truth as evaluate, Value};

    fn variables() -> Vec<Variable> {
        let variable = |name: &str, sort| Variable {
            name: name.into(),
            sort,
            least: None,
            most: None,
        };
        let roles = vec!["직원".to_string(), "관리자".to_string()];
        vec![
            variable("인건비", Sort::Decimal),
            variable("인원", Sort::Whole),
            variable("휴일", Sort::Bool),
            variable("역할", Sort::Choice(roles)),
            variable("장비 비용", Sort::Decimal),
        ]
    }

    fn holds(rule: &str) -> PackResult<Option<bool>> {
        let variables = variables();
        let term = Names::new(&variables)?.rule(rule)?;
        let number = |n: i64| Value::Number(Number::from_integer(n.into()));
        let values = [
            number(700),
            number(3),
            Value::Bool(false),
            number(1),
            number(50),
        ];
        Ok(evaluate(&term, &values))
    }

    #[test]
    fn rules_mean_what_they_say() -> PackResult<()> {
        for rule in [
            "인건비 + `장비 비용` <= 1_000",
            "인건비 - 2 * 인원 - 4 = 690",
            "1 <= 인원 < 4",
            "역할 = \"관리자\" and not 휴일",
            "역할 != '직원'",
            "휴일 -> 인원 = 0",
            "휴일 or 인원 = 3 and 인건비 > 1",
            "휴일 <=> false",
            "if(휴일, 0, 인원) / 2 = 1.5",
            "count(휴일, 인원 = 3, true) = 2",
            "sum(인원, -1, 2.5) = 4.5",
            "distinct(인원, 인건비, `장비 비용`)",
            "if(휴일, \"직원\", 역할) = \"관리자\"",
            "-(인원) ≤ -3",
            "false -> false -> false",
        ] {
            assert_eq!(holds(rule)?, Some(true), "{rule}");
        }
        assert_eq!(holds("2 + 3 * 4 = 20")?, Some(false));
        Ok(())
    }

    #[test]
    fn mistakes_are_named() {
        for rule in [
            "",
            "인건비",
            "인원 +",
            "인원 = 휴일",
            "역할 = \"손님\"",
            "역할 < 1",
            "인원 / 휴일 = 1",
            "인원 / 0 = 1",
            "1 / 인원 = 1",
            "인원수 = 1",
            "(인원 = 1",
            "인원 = 1)",
            "인원 = 1 인원 = 2",
            "\"직원\" = \"직원\"",
            "count(인원) = 1",
            "eval(1) = 1",
            "`인원 = 1",
            "인원 = 1; 휴일",
        ] {
            assert!(holds(rule).is_err(), "{rule}");
        }
        let deep = format!("{}휴일{}", "(".repeat(5_000), ")".repeat(5_000));
        assert!(holds(&deep).is_err());
        assert!(holds(&"not ".repeat(5_000)).is_err());
    }
}
