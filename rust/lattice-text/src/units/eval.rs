use super::catalog::Unit;
use super::dimension::Dimension;
use super::lexer::{Literal, Operator, Token, TokenKind};
use super::ratio::Ratio;
use super::Reason;

const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    Plain,
    Point,
    Difference,
}

/// A value in the coherent base units of its dimension.
#[derive(Debug, Clone)]
pub struct Quantity {
    pub value: Ratio,
    pub dimension: Dimension,
    pub ambiguous: bool,
    percent: bool,
    scale: Scale,
    /// Dimensions of the factors, when this came from a product or a quotient.
    factors: Vec<Dimension>,
}

fn overflow<T>(value: Option<T>) -> Result<T, Reason> {
    value.ok_or(Reason::Overflow)
}

impl Quantity {
    pub fn of(literal: &Literal) -> Result<Self, Reason> {
        Self::measure(literal.value, literal.unit.as_ref())
    }

    pub fn plain(value: Ratio) -> Self {
        Self {
            value,
            dimension: Dimension::default(),
            ambiguous: false,
            percent: false,
            scale: Scale::Plain,
            factors: Vec::new(),
        }
    }

    pub fn measure(value: Ratio, unit: Option<&Unit>) -> Result<Self, Reason> {
        let Some(unit) = unit else {
            return Ok(Self::plain(value));
        };
        let scaled = overflow(value.mul(unit.factor))?;
        let (value, scale) = match unit.offset {
            Some(offset) => (overflow(scaled.add(offset))?, Scale::Point),
            None => (scaled, Scale::Plain),
        };
        Ok(Self {
            value,
            dimension: unit.dimension.clone(),
            ambiguous: unit.ambiguous,
            percent: unit.symbol == "%",
            scale,
            factors: Vec::new(),
        })
    }

    /// The value expressed in `unit`, treating a temperature difference as a difference.
    pub fn in_unit(&self, unit: Option<&Unit>) -> Option<Ratio> {
        let Some(unit) = unit else {
            return Some(self.value);
        };
        match unit.offset {
            Some(offset) if self.scale != Scale::Difference => {
                self.value.sub(offset)?.div(unit.factor)
            }
            _ => self.value.div(unit.factor),
        }
    }

    /// Whether this product matches `stated` once an unwritten "per" is supplied.
    pub fn implies_rate(&self, stated: &Self) -> bool {
        self.dimension
            .leaves_out_a_rate(&self.factors, &stated.dimension)
    }

    fn all_factors(&self) -> Vec<Dimension> {
        if self.factors.is_empty() && !self.dimension.is_dimensionless() {
            vec![self.dimension.clone()]
        } else {
            self.factors.clone()
        }
    }

    fn add(&self, other: &Self, sign: Operator) -> Result<Self, Reason> {
        if self.dimension != other.dimension {
            return Err(
                if self.dimension.has_calendar_month() != other.dimension.has_calendar_month() {
                    Reason::AmbiguousUnit
                } else if self.implies_rate(other) || other.implies_rate(self) {
                    Reason::ImpliedRate
                } else {
                    Reason::DimensionMismatch {
                        left: self.dimension.to_string(),
                        right: other.dimension.to_string(),
                    }
                },
            );
        }
        if self.percent != other.percent {
            return Err(Reason::AmbiguousPercent);
        }
        let subtract = sign == Operator::Subtract;
        let scale = match (self.scale, other.scale) {
            (Scale::Plain, Scale::Plain) => Scale::Plain,
            (Scale::Point, Scale::Point) if subtract => Scale::Difference,
            (Scale::Point, Scale::Plain | Scale::Difference) => Scale::Point,
            (Scale::Difference, Scale::Difference) => Scale::Difference,
            _ => return Err(Reason::AbsoluteTemperature),
        };
        let value = if subtract {
            self.value.sub(other.value)
        } else {
            self.value.add(other.value)
        };
        Ok(Self {
            value: overflow(value)?,
            dimension: self.dimension.clone(),
            ambiguous: self.ambiguous || other.ambiguous,
            percent: self.percent,
            scale,
            factors: Vec::new(),
        })
    }

    fn scaled(&self, other: &Self, operator: Operator) -> Result<Self, Reason> {
        if self.scale == Scale::Point || other.scale == Scale::Point {
            return Err(Reason::AbsoluteTemperature);
        }
        let (value, sign) = if operator == Operator::Divide {
            if other.value.is_zero() {
                return Err(Reason::DivisionByZero);
            }
            (self.value.div(other.value), -1)
        } else {
            (self.value.mul(other.value), 1)
        };
        Ok(Self {
            value: overflow(value)?,
            dimension: overflow(self.dimension.combine(&other.dimension, sign))?,
            ambiguous: self.ambiguous || other.ambiguous,
            percent: false,
            scale: Scale::Plain,
            factors: [self.all_factors(), other.all_factors()].concat(),
        })
    }

    fn power(&self, exponent: &Self) -> Result<Self, Reason> {
        if !exponent.dimension.is_dimensionless() || !exponent.value.is_integer() {
            return Err(Reason::Unsupported);
        }
        if self.scale != Scale::Plain {
            return Err(Reason::AbsoluteTemperature);
        }
        let limit = Ratio::integer(64);
        let within = exponent
            .value
            .abs()
            .and_then(|value| value.compare(limit))
            .is_some_and(std::cmp::Ordering::is_le);
        let times = exponent
            .value
            .whole()
            .and_then(|value| i8::try_from(value).ok())
            .filter(|_| within)
            .ok_or(Reason::Overflow)?;
        if times < 0 && self.value.is_zero() {
            return Err(Reason::DivisionByZero);
        }
        Ok(Self {
            value: overflow(self.value.pow(i32::from(times)))?,
            dimension: overflow(self.dimension.power(times))?,
            ambiguous: self.ambiguous,
            percent: false,
            scale: Scale::Plain,
            factors: Vec::new(),
        })
    }

    fn negated(&self) -> Result<Self, Reason> {
        if self.scale == Scale::Point {
            return Err(Reason::AbsoluteTemperature);
        }
        Ok(Self {
            value: overflow(self.value.neg())?,
            ..self.clone()
        })
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Parser<'_> {
    fn operator(&self) -> Option<Operator> {
        match self.tokens.get(self.at).map(|token| &token.kind) {
            Some(TokenKind::Operator(operator)) => Some(*operator),
            _ => None,
        }
    }

    fn sum(&mut self, depth: usize) -> Result<Quantity, Reason> {
        let mut left = self.product(depth)?;
        while let Some(operator @ (Operator::Add | Operator::Subtract)) = self.operator() {
            self.at += 1;
            let right = self.product(depth)?;
            left = left.add(&right, operator)?;
        }
        Ok(left)
    }

    fn product(&mut self, depth: usize) -> Result<Quantity, Reason> {
        let mut left = self.signed(depth)?;
        while let Some(operator @ (Operator::Multiply | Operator::Divide)) = self.operator() {
            self.at += 1;
            let right = self.signed(depth)?;
            left = left.scaled(&right, operator)?;
        }
        Ok(left)
    }

    fn signed(&mut self, depth: usize) -> Result<Quantity, Reason> {
        match self.operator() {
            Some(Operator::Subtract) => {
                self.at += 1;
                if let Some(literal) = self.negative_point() {
                    return Quantity::of(&literal);
                }
                self.power(depth)?.negated()
            }
            Some(Operator::Add) => {
                self.at += 1;
                self.power(depth)
            }
            _ => self.power(depth),
        }
    }

    fn negative_point(&mut self) -> Option<Literal> {
        let TokenKind::Literal(literal) = &self.tokens.get(self.at)?.kind else {
            return None;
        };
        literal.unit.as_ref()?.offset?;
        let mut negative = literal.as_ref().clone();
        negative.value = negative.value.neg()?;
        self.at += 1;
        Some(negative)
    }

    fn power(&mut self, depth: usize) -> Result<Quantity, Reason> {
        let base = self.atom(depth)?;
        if self.operator() != Some(Operator::Power) {
            return Ok(base);
        }
        self.at += 1;
        let negative = self.operator() == Some(Operator::Subtract);
        self.at += usize::from(negative);
        let exponent = self.atom(depth)?;
        base.power(&if negative {
            exponent.negated()?
        } else {
            exponent
        })
    }

    fn atom(&mut self, depth: usize) -> Result<Quantity, Reason> {
        if depth > MAX_DEPTH {
            return Err(Reason::Unsupported);
        }
        let token = self.tokens.get(self.at).ok_or(Reason::Unsupported)?;
        self.at += 1;
        match &token.kind {
            TokenKind::Literal(literal) => Quantity::of(literal),
            TokenKind::Open => {
                let inner = self.sum(depth + 1)?;
                match self.tokens.get(self.at).map(|token| &token.kind) {
                    Some(TokenKind::Close) => {
                        self.at += 1;
                        Ok(inner)
                    }
                    _ => Err(Reason::Unsupported),
                }
            }
            _ => Err(Reason::Unsupported),
        }
    }
}

/// Evaluates tokens that must form one complete expression.
pub fn evaluate(tokens: &[Token]) -> Result<Quantity, Reason> {
    let mut parser = Parser { tokens, at: 0 };
    let result = parser.sum(0)?;
    if parser.at == tokens.len() {
        Ok(result)
    } else {
        Err(Reason::Unsupported)
    }
}
