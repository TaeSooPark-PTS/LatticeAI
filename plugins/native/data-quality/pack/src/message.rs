//! Sentences in the two languages of the application.

use serde::Serialize;

/// The same sentence in English and Korean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Message {
    pub en: String,
    pub ko: String,
}

pub fn say(en: impl Into<String>, ko: impl Into<String>) -> Message {
    Message {
        en: en.into(),
        ko: ko.into(),
    }
}

/// A number with separators, such as `1,234,567`.
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// A number of rows in English.
pub fn rows(number: u64) -> String {
    match number {
        1 => "1 row".to_string(),
        number => format!("{} rows", count(number)),
    }
}

/// A share as a percentage that never rounds to nothing or to everything.
pub fn percent(share: f64) -> String {
    let percent = 100.0 * share;
    if percent <= 0.0 {
        return "0%".to_string();
    }
    if percent < 0.1 {
        return "<0.1%".to_string();
    }
    if percent > 99.9 && percent < 100.0 {
        return ">99.9%".to_string();
    }
    let text = format!("{percent:.1}");
    format!("{}%", text.strip_suffix(".0").unwrap_or(&text))
}

/// Particle after a Korean word: `with` when the last syllable ends in a consonant.
pub fn particle<'a>(word: &str, with: &'a str, without: &'a str) -> &'a str {
    let last = word.chars().rev().find(|last| last.is_alphanumeric());
    let ends = match last {
        Some(last @ '가'..='힣') => !(last as u32 - '가' as u32).is_multiple_of(28),
        Some(digit @ '0'..='9') => matches!(digit, '0' | '1' | '3' | '6' | '7' | '8'),
        Some('g' | 'G') => word.to_ascii_lowercase().ends_with("ng"),
        Some(letter) => matches!(letter.to_ascii_lowercase(), 'l' | 'm' | 'n' | 'r'),
        None => false,
    };
    if ends {
        with
    } else {
        without
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_well() {
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(count(12), "12");
        assert_eq!(
            [0.0, 0.000_1, 0.5, 0.123_4, 0.999_9, 1.0].map(percent),
            ["0%", "<0.1%", "50%", "12.3%", ">99.9%", "100%"]
        );
        assert_eq!(particle("금액", "이", "가"), "이");
        assert_eq!(particle("도시", "이", "가"), "가");
        assert_eq!(particle("string", "으로", "로"), "으로");
        assert_eq!(particle("flag", "이", "가"), "가");
    }
}
