//! What stands out in a column of text.

/// Rows of examples that are kept for each finding.
pub const EXAMPLES: usize = 3;
/// Characters of a text that is shown.
const SHOWN: usize = 100;

/// Texts that people write where a value is missing.
const PLACEHOLDERS: [&str; 22] = [
    "-",
    "--",
    "?",
    ".",
    "n/a",
    "na",
    "#n/a",
    "nan",
    "null",
    "none",
    "nil",
    "(null)",
    "unknown",
    "undefined",
    "missing",
    "tbd",
    "없음",
    "미상",
    "미정",
    "해당없음",
    "해당 없음",
    "모름",
];

/// A row, counted from 1, and what is in it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Example {
    pub row: u64,
    pub value: serde_json::Value,
}

/// How many rows have something, and the first ones.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    pub rows: u64,
    pub examples: Vec<Example>,
}

impl Tally {
    pub fn add(&mut self, row: u64, value: &str) {
        self.rows += 1;
        if self.examples.len() < EXAMPLES {
            self.examples.push(Example {
                row,
                value: short(value).into(),
            });
        }
    }
}

/// The start of a text, with a mark when more follows.
pub fn short(text: &str) -> String {
    match text.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// The forms that a whole column of text may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    Number,
    Date,
    Email,
    Link,
    Other,
}

#[derive(Debug, Clone, Default)]
pub struct Texts {
    pub count: u64,
    pub shortest: Option<u64>,
    pub longest: u64,
    pub characters: u64,
    pub blank: Tally,
    pub placeholder: Tally,
    pub padded: Tally,
    pub broken: Tally,
    pub numbers: Tally,
    pub dates: Tally,
    pub emails: Tally,
    pub links: Tally,
    pub others: Tally,
}

impl Texts {
    /// Takes a value and says whether it only stands for a missing one.
    pub fn add(&mut self, row: u64, text: &str) -> bool {
        let length = text.chars().count() as u64;
        self.count += 1;
        self.shortest = Some(self.shortest.map_or(length, |least| least.min(length)));
        self.longest = self.longest.max(length);
        self.characters += length;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.blank.add(row, text);
            return true;
        }
        if trimmed.len() <= 20 && PLACEHOLDERS.contains(&trimmed.to_lowercase().as_str()) {
            self.placeholder.add(row, text);
            return true;
        }
        if trimmed.len() < text.len() {
            self.padded.add(row, text);
        }
        if text.contains(is_broken) {
            self.broken.add(row, text);
        }
        let tally = match form(trimmed) {
            Form::Number => &mut self.numbers,
            Form::Date => &mut self.dates,
            Form::Email => &mut self.emails,
            Form::Link => &mut self.links,
            Form::Other => &mut self.others,
        };
        tally.add(row, text);
        false
    }

    /// The form that most values share, how many share it, and the ones that do not.
    pub fn form(&self) -> Option<(Form, u64, Vec<Example>)> {
        let all = [
            (Form::Number, &self.numbers),
            (Form::Date, &self.dates),
            (Form::Email, &self.emails),
            (Form::Link, &self.links),
        ];
        let (form, most) = all.into_iter().max_by_key(|(_, tally)| tally.rows)?;
        if most.rows == 0 {
            return None;
        }
        let mut different: Vec<Example> = all
            .into_iter()
            .filter(|(other, _)| *other != form)
            .flat_map(|(_, tally)| tally.examples.clone())
            .chain(self.others.examples.clone())
            .collect();
        different.sort_by_key(|example| example.row);
        different.truncate(EXAMPLES);
        Some((form, most.rows, different))
    }

    /// Values that have a form at all.
    pub fn formed(&self) -> u64 {
        self.count - self.blank.rows - self.placeholder.rows
    }
}

/// Characters that show that a text was read or cut the wrong way.
fn is_broken(character: char) -> bool {
    character == char::REPLACEMENT_CHARACTER
        || character.is_control() && !matches!(character, '\n' | '\r' | '\t')
}

fn form(text: &str) -> Form {
    let Some(first) = text.bytes().next() else {
        return Form::Other;
    };
    if first.is_ascii_digit() || matches!(first, b'-' | b'+' | b'.') {
        if is_date(text) {
            return Form::Date;
        }
        // WHY: codes such as 007 lose their zeros as numbers, so they are none.
        let code = text.len() > 1 && first == b'0' && text.as_bytes()[1].is_ascii_digit();
        let plain = text.bytes().all(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b',' | b'e' | b'E')
        });
        if plain && !code && text.replace(',', "").parse::<f64>().is_ok() {
            return Form::Number;
        }
        return Form::Other;
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return Form::Link;
    }
    match text.split_once('@') {
        Some((name, place))
            if !name.is_empty()
                && !text.contains(char::is_whitespace)
                && !place.contains('@')
                && place.split('.').count() > 1
                && place.split('.').all(|part| !part.is_empty()) =>
        {
            Form::Email
        }
        _ => Form::Other,
    }
}

/// True for `2024-01-31`, `2024/1/31` and `2024.01.31`, also with a time after it.
fn is_date(text: &str) -> bool {
    let end = text.find([' ', 'T']).unwrap_or(text.len());
    let (day, time) = text.split_at(end);
    let Some(mark) = day.chars().find(|mark| matches!(mark, '-' | '/' | '.')) else {
        return false;
    };
    let parts: Vec<Option<u32>> = day
        .split(mark)
        .map(|part| part.parse().ok().filter(|_| part.len() <= 4))
        .collect();
    let [Some(year), Some(month), Some(day)] = parts.as_slice() else {
        return false;
    };
    (1_000..=9_999).contains(year)
        && (1..=12).contains(month)
        && (1..=31).contains(day)
        && (time.is_empty() || time.trim_start_matches([' ', 'T']).contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_are_told_apart() {
        for (text, expected) in [
            ("1,234.5", Form::Number),
            ("-3e5", Form::Number),
            ("007", Form::Other),
            ("0.5", Form::Number),
            ("1.2.3", Form::Other),
            ("2024-01-31", Form::Date),
            ("2024.1.31 09:30", Form::Date),
            ("2024-13-01", Form::Other),
            ("010-1234-5678", Form::Other),
            ("a.b@example.co.kr", Form::Email),
            ("a@b", Form::Other),
            ("https://example.com/", Form::Link),
            ("서울", Form::Other),
        ] {
            assert_eq!(form(text), expected, "{text}");
        }
    }

    #[test]
    fn findings_have_rows_and_examples() {
        let mut texts = Texts::default();
        let values = ["12", " 7", "", "N/A", "\u{fffd}x", "5", "abc", "없음"];
        let missing: Vec<bool> = values
            .iter()
            .zip(1..)
            .map(|(value, row)| texts.add(row, value))
            .collect();
        assert_eq!(
            missing,
            [false, false, true, true, false, false, false, true]
        );
        assert_eq!(texts.placeholder.rows, 2);
        assert_eq!(
            texts.padded.examples,
            [Example {
                row: 2,
                value: " 7".into()
            }]
        );
        assert_eq!(texts.broken.rows, 1);
        let form = texts
            .form()
            .map(|(form, rows, other)| (form, rows, other.len()));
        assert_eq!(form, Some((Form::Number, 3, 2)));
        assert_eq!(texts.formed(), 5);
        assert_eq!(short(&"가".repeat(101)), format!("{}…", "가".repeat(100)));
    }
}
