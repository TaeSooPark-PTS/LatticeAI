//! Exact numbers.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};

pub type Number = BigRational;

/// Most digits of a number in a text.
const MAX_DIGITS: usize = 40;

/// Reads `12`, `-3.25` or `1_000`.
pub fn parse(text: &str) -> Option<Number> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let text = text.replace('_', "");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty()
        || !digits(whole)
        || !digits(part)
        || text.ends_with('.')
        || whole.len() + part.len() > MAX_DIGITS
    {
        return None;
    }
    let all: BigInt = format!("{whole}{part}").parse().ok()?;
    let number = Number::new(all, BigInt::from(10).pow(part.len() as u32));
    Some(if negative { -number } else { number })
}

/// Writes a number as a decimal if it ends, otherwise as a fraction.
pub fn show(number: &Number) -> String {
    let ten = BigInt::from(10);
    let mut scale = BigInt::one();
    for places in 0..=30_usize {
        let scaled = number * Number::from(scale.clone());
        if scaled.is_integer() {
            if places == 0 {
                return scaled.to_integer().to_string();
            }
            let digits = scaled.to_integer().abs().to_string();
            let digits = format!("{digits:0>width$}", width = places + 1);
            let (whole, part) = digits.split_at(digits.len() - places);
            let sign = if number.is_negative() { "-" } else { "" };
            return format!("{sign}{whole}.{part}");
        }
        scale *= &ten;
    }
    format!("{}/{}", number.numer(), number.denom())
}

/// Reads a number the way Z3 writes it, such as `(- (/ 1.0 3.0))`. Roots are not numbers here.
pub fn from_solver(text: &str) -> Option<Number> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|word| !word.is_empty())
        .collect();
    let (negative, words) = match words.as_slice() {
        ["-", rest @ ..] => (true, rest),
        rest => (false, rest),
    };
    let read = |word: &str| -> Option<Number> {
        let word = word.strip_suffix(".0").unwrap_or(word);
        let plain = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit());
        plain
            .then(|| word.parse::<BigInt>().ok().map(Number::from))
            .flatten()
    };
    let number = match words {
        [whole] => read(whole)?,
        ["/", above, below] => {
            let below = read(below)?;
            if below.is_zero() {
                return None;
            }
            read(above)? / below
        }
        _ => return None,
    };
    Some(if negative { -number } else { number })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_exact() {
        for (text, shown) in [
            ("0.10", "0.1"),
            ("-3.25", "-3.25"),
            ("1_000", "1000"),
            ("-0.05", "-0.05"),
            ("7", "7"),
        ] {
            assert_eq!(
                parse(text).map(|number| show(&number)).as_deref(),
                Some(shown)
            );
        }
        for text in ["", ".5", "5.", "1e3", "--1", "１", "1.2.3"] {
            assert_eq!(parse(text), None, "{text}");
        }
        let third = from_solver("(- (/ 1.0 3.0))");
        assert_eq!(third.map(|number| show(&number)).as_deref(), Some("-1/3"));
        assert_eq!(from_solver("(root-obj (+ (^ x 2) (- 2)) 2)"), None);
        assert_eq!(from_solver("(/ 1.0 0.0)"), None);
    }
}
