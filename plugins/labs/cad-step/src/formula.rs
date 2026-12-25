//! Numbers that follow from named sizes, such as `width / 2 - 3`.

use std::cell::RefCell;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// A number, or a formula that gives one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    Number(f64),
    Formula(String),
}

impl Default for Scalar {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

/// A named size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    pub value: Scalar,
}

/// The named sizes of a design, worked out when they are needed.
pub struct Sizes<'a> {
    formulas: HashMap<&'a str, &'a Scalar>,
    known: RefCell<HashMap<&'a str, Option<f64>>>,
}

const DEEPEST: usize = 64;
const LONGEST: usize = 1_000;

struct Reader<'a, 'b> {
    text: &'b str,
    at: usize,
    depth: usize,
    sizes: &'b Sizes<'a>,
}

impl<'a> Sizes<'a> {
    pub fn new(parameters: &'a [Parameter]) -> Result<Self, String> {
        let mut formulas = HashMap::new();
        for own in parameters {
            let mut letters = own.name.chars();
            let begins = letters.next().is_some_and(char::is_alphabetic);
            if !begins || !letters.all(|own| own.is_alphanumeric() || own == '_') {
                return Err(format!("“{}” is not a name for a size", own.name));
            }
            if formulas.insert(own.name.as_str(), &own.value).is_some() {
                return Err(format!("the size “{}” exists twice", own.name));
            }
        }
        let sizes = Self {
            formulas,
            known: RefCell::new(HashMap::new()),
        };
        for own in parameters {
            sizes.named(&own.name)?;
        }
        Ok(sizes)
    }

    pub fn value(&self, scalar: &Scalar) -> Result<f64, String> {
        let value = match scalar {
            Scalar::Number(number) => *number,
            Scalar::Formula(text) => self.work_out(text)?,
        };
        if value.is_finite() && value.abs() < 1e9 {
            Ok(value)
        } else {
            Err("a size is too large or not a number".to_owned())
        }
    }

    pub fn named(&self, name: &str) -> Result<f64, String> {
        let Some((name, formula)) = self.formulas.get_key_value(name) else {
            return Err(format!("there is no size “{name}”"));
        };
        let known = self.known.borrow().get(name).copied();
        match known {
            Some(Some(value)) => return Ok(value),
            Some(None) => return Err(format!("the size “{name}” depends on itself")),
            None => {}
        }
        self.known.borrow_mut().insert(name, None);
        let value = self.value(formula)?;
        self.known.borrow_mut().insert(name, Some(value));
        Ok(value)
    }

    fn work_out(&self, text: &str) -> Result<f64, String> {
        if text.len() > LONGEST {
            return Err("a formula is too long".to_owned());
        }
        let mut reader = Reader {
            text,
            at: 0,
            depth: 0,
            sizes: self,
        };
        let value = reader.sum()?;
        if reader.peek().is_some() {
            return Err(format!("“{text}” is not a formula"));
        }
        Ok(value)
    }
}

impl Reader<'_, '_> {
    fn peek(&mut self) -> Option<char> {
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start().len();
        self.text[self.at..].chars().next()
    }

    fn take(&mut self, wanted: char) -> bool {
        let taken = self.peek() == Some(wanted);
        if taken {
            self.at += wanted.len_utf8();
        }
        taken
    }

    fn while_is(&mut self, wanted: impl Fn(char) -> bool) -> &str {
        let rest = &self.text[self.at..];
        let length = rest.find(|own| !wanted(own)).unwrap_or(rest.len());
        self.at += length;
        &rest[..length]
    }

    fn sum(&mut self) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err("a formula has too many brackets".to_owned());
        }
        let mut value = self.product()?;
        loop {
            if self.take('+') {
                value += self.product()?;
            } else if self.take('-') {
                value -= self.product()?;
            } else {
                self.depth -= 1;
                return Ok(value);
            }
        }
    }

    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.part()?;
        loop {
            if self.take('*') {
                value *= self.part()?;
            } else if self.take('/') {
                let by = self.part()?;
                if by == 0.0 {
                    return Err(format!("“{}” divides by 0", self.text));
                }
                value /= by;
            } else {
                return Ok(value);
            }
        }
    }

    fn part(&mut self) -> Result<f64, String> {
        let mut sign = 1.0;
        while let Some(own @ ('-' | '+')) = self.peek() {
            self.at += 1;
            if own == '-' {
                sign = -sign;
            }
        }
        match self.peek() {
            Some('(') => {
                self.at += 1;
                let value = self.sum()?;
                self.close()?;
                Ok(sign * value)
            }
            Some(own) if own.is_ascii_digit() || own == '.' => {
                let digits = self.while_is(|own| own.is_ascii_digit() || own == '.');
                let value: Result<f64, _> = digits.parse();
                value
                    .map(|value| sign * value)
                    .map_err(|_| format!("“{}” is not a formula", self.text))
            }
            Some(own) if own.is_alphabetic() => {
                let name = self
                    .while_is(|own| own.is_alphanumeric() || own == '_')
                    .to_owned();
                if self.take('(') {
                    return Ok(sign * self.function(&name)?);
                }
                Ok(sign * self.sizes.named(&name)?)
            }
            _ => Err(format!("“{}” is not a formula", self.text)),
        }
    }

    fn close(&mut self) -> Result<(), String> {
        if self.take(')') {
            return Ok(());
        }
        Err(format!("“{}” lacks a closing bracket", self.text))
    }

    /// Angles are in degrees.
    fn function(&mut self, name: &str) -> Result<f64, String> {
        let mut values = vec![self.sum()?];
        while self.take(',') {
            values.push(self.sum()?);
        }
        self.close()?;
        let whole = |value: f64| {
            let near = (value * 2.0).round() / 2.0;
            if (value - near).abs() < 1e-15 {
                near
            } else {
                value
            }
        };
        match (name, values.as_slice()) {
            ("sqrt", [own]) if *own >= 0.0 => Ok(own.sqrt()),
            ("abs", [own]) => Ok(own.abs()),
            ("round", [own]) => Ok(own.round()),
            ("sin", [own]) => Ok(whole(own.to_radians().sin())),
            ("cos", [own]) => Ok(whole(own.to_radians().cos())),
            ("tan", [own]) => Ok(own.to_radians().tan()),
            ("min", [first, rest @ ..]) => Ok(rest.iter().copied().fold(*first, f64::min)),
            ("max", [first, rest @ ..]) => Ok(rest.iter().copied().fold(*first, f64::max)),
            _ => Err(format!("“{name}” is not a function for these numbers")),
        }
    }
}
