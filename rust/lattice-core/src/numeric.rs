use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const MAX_SCALE: u32 = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Decimal {
    mantissa: i128,
    scale: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    HalfUp,
    HalfEven,
    Down,
}

fn pow10(exponent: u32) -> Option<i128> {
    10i128.checked_pow(exponent)
}

impl Decimal {
    pub const ZERO: Decimal = Decimal {
        mantissa: 0,
        scale: 0,
    };

    pub fn new(mantissa: i128, scale: u32) -> Self {
        let mut value = Self { mantissa, scale };
        while value.scale > 0 && value.mantissa % 10 == 0 {
            value.mantissa /= 10;
            value.scale -= 1;
        }
        if value.mantissa == 0 {
            value.scale = 0;
        }
        value
    }

    pub fn from_int(value: i64) -> Self {
        Self::new(i128::from(value), 0)
    }

    pub fn mantissa(&self) -> i128 {
        self.mantissa
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    pub fn is_zero(&self) -> bool {
        self.mantissa == 0
    }

    pub fn is_negative(&self) -> bool {
        self.mantissa < 0
    }

    pub fn negated(self) -> Self {
        Self::new(-self.mantissa, self.scale)
    }

    pub fn abs(self) -> Self {
        Self::new(self.mantissa.abs(), self.scale)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let (negative, body) = match trimmed.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
        };
        let body: String = body.chars().filter(|ch| *ch != ',').collect();
        let (whole, fraction) = match body.split_once('.') {
            Some((whole, fraction)) => (whole, fraction),
            None => (body.as_str(), ""),
        };
        if whole.is_empty() && fraction.is_empty() {
            return None;
        }
        if !whole.chars().all(|ch| ch.is_ascii_digit())
            || !fraction.chars().all(|ch| ch.is_ascii_digit())
        {
            return None;
        }
        let scale = u32::try_from(fraction.len()).ok()?;
        if scale > MAX_SCALE {
            return None;
        }
        let digits = format!("{whole}{fraction}");
        let mantissa: i128 = if digits.is_empty() {
            0
        } else {
            digits.parse().ok()?
        };
        Some(Self::new(
            if negative { -mantissa } else { mantissa },
            scale,
        ))
    }

    fn aligned(self, other: Self) -> Option<(i128, i128, u32)> {
        let scale = self.scale.max(other.scale);
        let left = self.mantissa.checked_mul(pow10(scale - self.scale)?)?;
        let right = other.mantissa.checked_mul(pow10(scale - other.scale)?)?;
        Some((left, right, scale))
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        let (left, right, scale) = self.aligned(other)?;
        Some(Self::new(left.checked_add(right)?, scale))
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        let (left, right, scale) = self.aligned(other)?;
        Some(Self::new(left.checked_sub(right)?, scale))
    }

    pub fn checked_mul(self, other: Self) -> Option<Self> {
        let scale = self.scale.checked_add(other.scale)?;
        let product = Self::new(self.mantissa.checked_mul(other.mantissa)?, scale);
        if product.scale > MAX_SCALE {
            return product.round(MAX_SCALE, Rounding::HalfEven);
        }
        Some(product)
    }

    pub fn checked_div(self, other: Self, places: u32, rounding: Rounding) -> Option<Self> {
        if other.mantissa == 0 || places > MAX_SCALE {
            return None;
        }
        let numerator = self
            .mantissa
            .checked_mul(pow10(places.checked_add(other.scale)?)?)?;
        let denominator = other.mantissa.checked_mul(pow10(self.scale)?)?;
        Some(Self::new(
            round_div(numerator, denominator, rounding)?,
            places,
        ))
    }

    pub fn round(self, places: u32, rounding: Rounding) -> Option<Self> {
        if self.scale <= places {
            return Some(self);
        }
        let divisor = pow10(self.scale - places)?;
        Some(Self::new(
            round_div(self.mantissa, divisor, rounding)?,
            places,
        ))
    }

    pub fn to_f64(self) -> f64 {
        let text = self.to_string();
        text.parse().unwrap_or(0.0)
    }

    pub fn fixed(self, places: u32) -> String {
        let rounded = self.round(places, Rounding::HalfUp).unwrap_or(self);
        let digits = rounded.mantissa.unsigned_abs().to_string();
        let scale = rounded.scale as usize;
        let places = places as usize;
        let padded = if digits.len() <= scale {
            format!("{}{digits}", "0".repeat(scale + 1 - digits.len()))
        } else {
            digits
        };
        let (whole, fraction) = padded.split_at(padded.len() - scale);
        let mut out = String::new();
        if rounded.mantissa < 0 {
            out.push('-');
        }
        out.push_str(whole);
        if places > 0 {
            out.push('.');
            out.push_str(fraction);
            out.push_str(&"0".repeat(places - fraction.len()));
        }
        out
    }
}

fn round_div(numerator: i128, denominator: i128, rounding: Rounding) -> Option<i128> {
    let quotient = numerator.checked_div(denominator)?;
    let remainder = numerator.checked_rem(denominator)?;
    if remainder == 0 || rounding == Rounding::Down {
        return Some(quotient);
    }
    let positive = (numerator < 0) == (denominator < 0);
    let twice = remainder.unsigned_abs().checked_mul(2)?;
    let whole = denominator.unsigned_abs();
    let away = match twice.cmp(&whole) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match rounding {
            Rounding::HalfUp => true,
            Rounding::HalfEven => quotient % 2 != 0,
            Rounding::Down => false,
        },
    };
    if !away {
        return Some(quotient);
    }
    if positive {
        quotient.checked_add(1)
    } else {
        quotient.checked_sub(1)
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.aligned(*other) {
            Some((left, right, _)) => left.cmp(&right),
            None => self.to_f64().total_cmp(&other.to_f64()),
        }
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.fixed(self.scale))
    }
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let text = match &raw {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Number(number) => number.to_string(),
            _ => {
                return Err(serde::de::Error::custom(
                    "a decimal must be a string or number",
                ))
            }
        };
        Decimal::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a decimal: {text}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputedReceipt {
    pub id: String,
    pub label: String,
    pub inputs: Vec<String>,
    pub formula: String,
    pub result: Decimal,
}

impl ComputedReceipt {
    pub fn statement(&self) -> String {
        format!("{} = {}", self.formula, self.result)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberMention {
    pub value: Decimal,
    pub start: usize,
    pub end: usize,
}

fn small_unit(ch: char) -> Option<i128> {
    match ch {
        '십' => Some(10),
        '백' => Some(100),
        '천' => Some(1_000),
        _ => None,
    }
}

fn big_unit(ch: char) -> Option<i128> {
    match ch {
        '만' => Some(10_000),
        '억' => Some(100_000_000),
        '조' => Some(1_000_000_000_000),
        _ => None,
    }
}

struct Group {
    value: Decimal,
    multiplier: i128,
    end: usize,
}

fn literal_at(chars: &[(usize, char)], start: usize) -> Option<(String, usize)> {
    let mut index = start;
    let mut text = String::new();
    let mut seen_point = false;
    while index < chars.len() {
        let ch = chars[index].1;
        if ch.is_ascii_digit() {
            text.push(ch);
            index += 1;
            continue;
        }
        let next_is_digit = chars
            .get(index + 1)
            .is_some_and(|(_, c)| c.is_ascii_digit());
        if ch == '.' && !seen_point && next_is_digit && !text.is_empty() {
            seen_point = true;
            text.push('.');
            index += 1;
            continue;
        }
        if ch == ',' && !seen_point && !text.is_empty() {
            let group: String = chars[index + 1..].iter().take(3).map(|(_, c)| *c).collect();
            let after = chars.get(index + 4).map(|(_, c)| *c);
            if group.len() == 3
                && group.chars().all(|c| c.is_ascii_digit())
                && !after.is_some_and(|c| c.is_ascii_digit())
            {
                index += 1;
                continue;
            }
        }
        break;
    }
    (!text.is_empty()).then_some((text, index))
}

fn group_at(chars: &[(usize, char)], start: usize) -> Option<Group> {
    let (text, mut index) = literal_at(chars, start)?;
    let literal = Decimal::parse(&text)?;
    let mut small: i128 = 1;
    let mut big: i128 = 1;
    while let Some((_, ch)) = chars.get(index) {
        if let Some(unit) = small_unit(*ch) {
            small = small.checked_mul(unit)?;
        } else if let Some(unit) = big_unit(*ch) {
            big = big.checked_mul(unit)?;
        } else {
            break;
        }
        index += 1;
    }
    let multiplier = small.checked_mul(big)?;
    Some(Group {
        value: literal.checked_mul(Decimal::new(multiplier, 0))?,
        multiplier,
        end: index,
    })
}

pub fn parse_numbers(text: &str) -> Vec<NumberMention> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte_at = |index: usize| chars.get(index).map(|(at, _)| *at).unwrap_or(text.len());
    let mut mentions = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if !chars[index].1.is_ascii_digit() {
            index += 1;
            continue;
        }
        let Some(first) = group_at(&chars, index) else {
            index += 1;
            continue;
        };
        let mut total = first.value;
        let mut last_multiplier = first.multiplier;
        let mut end = first.end;
        while last_multiplier > 1 {
            let mut next = end;
            while chars.get(next).is_some_and(|(_, ch)| *ch == ' ') && next - end < 2 {
                next += 1;
            }
            if next == end || !chars.get(next).is_some_and(|(_, ch)| ch.is_ascii_digit()) {
                break;
            }
            let Some(group) = group_at(&chars, next) else {
                break;
            };
            if group.multiplier <= 1 || group.multiplier >= last_multiplier {
                break;
            }
            let Some(sum) = total.checked_add(group.value) else {
                break;
            };
            total = sum;
            last_multiplier = group.multiplier;
            end = group.end;
        }
        let previous = index.checked_sub(1).map(|at| chars[at].1);
        let following = chars.get(end).map(|(_, ch)| *ch);
        let parenthesized = previous == Some('(') && following == Some(')');
        let signed = matches!(previous, Some('-') | Some('−'))
            && index
                .checked_sub(2)
                .map(|at| chars[at].1)
                .is_none_or(|ch| !ch.is_alphanumeric());
        let start = if parenthesized || signed {
            total = total.negated();
            index - 1
        } else {
            index
        };
        let stop = if following == Some(')') && total.is_negative() && previous == Some('(') {
            end + 1
        } else {
            end
        };
        mentions.push(NumberMention {
            value: total,
            start: byte_at(start),
            end: byte_at(stop),
        });
        index = stop.max(index + 1);
    }
    mentions
}

pub fn canonical_numbers(text: &str) -> Vec<String> {
    parse_numbers(text)
        .into_iter()
        .map(|mention| mention.value.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(text: &str) -> Vec<String> {
        canonical_numbers(text)
    }

    #[test]
    fn thousands_separators_units_and_accounting_negatives_normalize() {
        assert_eq!(values("단가 1,200,000원"), vec!["1200000"]);
        assert_eq!(values("120만 원"), vec!["1200000"]);
        assert_eq!(values("1억 2천만 원"), vec!["120000000"]);
        assert_eq!(values("3만 5천"), vec!["35000"]);
        assert_eq!(values("1.5억"), vec!["150000000"]);
        assert_eq!(values("손실 (50,000)"), vec!["-50000"]);
        assert_eq!(values("변화 -3.25%"), vec!["-3.25"]);
        assert_eq!(values("2026-12-03"), vec!["2026", "12", "3"]);
        assert_eq!(values("1,2,3"), vec!["1", "2", "3"]);
        assert_eq!(values("12,3456"), vec!["12", "3456"]);
        assert_eq!(values("v1.2."), vec!["1.2"]);
    }

    #[test]
    fn mentions_report_byte_spans_of_the_original_text() {
        let text = "합계 (1,000) 원";
        let mention = &parse_numbers(text)[0];
        assert_eq!(&text[mention.start..mention.end], "(1,000)");
        let korean = "약 120만 원";
        let found = &parse_numbers(korean)[0];
        assert_eq!(&korean[found.start..found.end], "120만");
    }

    #[test]
    fn decimal_arithmetic_is_exact_and_rounds_explicitly() {
        let a = Decimal::parse("1,320,000").expect("a");
        let b = Decimal::parse("1200000").expect("b");
        let diff = a.checked_sub(b).expect("diff");
        assert_eq!(diff.to_string(), "120000");
        let rate = diff.checked_div(b, 4, Rounding::HalfUp).expect("rate");
        assert_eq!(rate.to_string(), "0.1");
        assert_eq!(
            Decimal::parse("0.1")
                .and_then(|x| x.checked_add(Decimal::parse("0.2")?))
                .map(|x| x.to_string()),
            Some("0.3".into())
        );
        let third = Decimal::from_int(1)
            .checked_div(Decimal::from_int(3), 2, Rounding::HalfUp)
            .expect("third");
        assert_eq!(third.fixed(2), "0.33");
        assert_eq!(
            Decimal::parse("2.5").and_then(|x| x.round(0, Rounding::HalfEven)),
            Decimal::parse("2")
        );
        assert_eq!(
            Decimal::parse("-2.5").and_then(|x| x.round(0, Rounding::HalfUp)),
            Decimal::parse("-3")
        );
        assert!(Decimal::from_int(1)
            .checked_div(Decimal::ZERO, 2, Rounding::HalfUp)
            .is_none());
        assert_eq!(
            Decimal::parse("-0.05").map(|x| x.fixed(3)),
            Some("-0.050".into())
        );
        assert!(Decimal::parse("99") > Decimal::parse("100.0").map(Decimal::negated));
        assert!(Decimal::parse("abc").is_none());
    }

    #[test]
    fn decimals_round_trip_through_json_as_strings() {
        let value = Decimal::parse("1234.50").expect("value");
        let encoded = serde_json::to_string(&value).expect("encode");
        assert_eq!(encoded, "\"1234.5\"");
        let decoded: Decimal = serde_json::from_str("1234.5").expect("number");
        assert_eq!(decoded, value);
    }
}
