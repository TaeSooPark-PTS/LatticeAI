use super::{Dialect, FormulaError};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Number,
    Text,
    Error,
    /// A name, function, cell or sheet, with its `$` signs.
    Word,
    /// A sheet name in single quotes, already unquoted.
    Quoted,
    /// Everything between a pair of square brackets.
    Bracket,
    Symbol,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: Kind,
    pub text: String,
    pub space_before: bool,
}

const ERRORS: [&str; 14] = [
    "#REF!",
    "#VALUE!",
    "#DIV/0!",
    "#NAME?",
    "#NULL!",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
    "#SPILL!",
    "#CALC!",
    "#FIELD!",
    "#BLOCKED!",
    "#CONNECT!",
    "#UNKNOWN!",
];

pub fn error_literal(text: &str) -> Option<&'static str> {
    ERRORS.into_iter().find(|name| {
        text.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
    })
}

fn quoted(text: &str, quote: char) -> Option<(String, usize)> {
    let mut output = String::new();
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, ch)) = chars.next() {
        if ch != quote {
            output.push(ch);
        } else if chars.peek().is_some_and(|(_, next)| *next == quote) {
            output.push(ch);
            chars.next();
        } else {
            return Some((output, at + ch.len_utf8()));
        }
    }
    None
}

fn bracket(text: &str, dialect: Dialect) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut chars = text.char_indices();
    while let Some((at, ch)) = chars.next() {
        match ch {
            '\'' if dialect == Dialect::OpenFormula => in_quotes = !in_quotes,
            '\'' => {
                chars.next();
            }
            '[' if !in_quotes => depth += 1,
            ']' if !in_quotes => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn number(text: &str) -> usize {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut end = digits(0);
    if bytes.get(end) == Some(&b'.') {
        end += 1 + digits(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits((end + 1 + sign).min(bytes.len()));
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    end
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '$' | '\\' | '?')
}

pub fn tokens(source: &str, dialect: Dialect) -> Result<Vec<Token>, FormulaError> {
    let mut output = Vec::new();
    let mut at = 0;
    let mut space_before = false;
    while let Some(ch) = source[at..].chars().next() {
        let rest = &source[at..];
        if ch.is_whitespace() {
            space_before = true;
            at += ch.len_utf8();
            continue;
        }
        let starts_number = ch.is_ascii_digit()
            || (ch == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit()));
        let (kind, text, length) = if ch == '"' {
            let (text, length) = quoted(rest, '"').ok_or(FormulaError::Syntax)?;
            (Kind::Text, text, length)
        } else if ch == '\'' {
            let (text, length) = quoted(rest, '\'').ok_or(FormulaError::Syntax)?;
            (Kind::Quoted, text, length)
        } else if ch == '[' {
            let length = bracket(rest, dialect).ok_or(FormulaError::Syntax)?;
            (Kind::Bracket, rest[1..length - 1].to_string(), length)
        } else if let Some(error) = error_literal(rest) {
            (Kind::Error, error.to_string(), error.len())
        } else if starts_number {
            let length = number(rest);
            let word: usize = rest
                .chars()
                .take_while(|ch| is_word(*ch))
                .map(char::len_utf8)
                .sum();
            if word > length {
                (Kind::Word, rest[..word].to_string(), word)
            } else {
                (Kind::Number, rest[..length].to_string(), length)
            }
        } else if is_word(ch) {
            let length = rest
                .chars()
                .take_while(|ch| is_word(*ch))
                .map(char::len_utf8)
                .sum();
            (Kind::Word, rest[..length].to_string(), length)
        } else {
            let length = if ["<>", "<=", ">="].iter().any(|op| rest.starts_with(op)) {
                2
            } else {
                ch.len_utf8()
            };
            (Kind::Symbol, rest[..length].to_string(), length)
        };
        output.push(Token {
            kind,
            text,
            space_before,
        });
        space_before = false;
        at += length;
    }
    Ok(output)
}
