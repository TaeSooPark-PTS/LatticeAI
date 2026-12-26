//! Private values that stand behind their name in running text: settings, structures as debuggers
//! print them, JSON, headers and command lines.

use std::sync::OnceLock;

use regex::Regex;

use crate::names::kind_of_name;
use crate::Span;

fn keys() -> Option<&'static Regex> {
    static KEYS: OnceLock<Option<Regex>> = OnceLock::new();
    KEYS.get_or_init(|| {
        Regex::new(
            r#"(?x)
            (?: (?P<flag>--?[A-Za-z][\w\-]{1,63}) (?:=|\s+) (?P<rest>[^\s\-]) )
            | (?P<key>[\p{Alphabetic}_@$][\w.\-]{0,95}(?:\ (?:key|번호|키))?) \\?['"]?\]? \s{0,4} (?: => | := | [:=] ) \s{0,8}
            "#,
        )
        .ok()
    })
    .as_ref()
}

/// Values behind a private name.
pub(crate) fn keyed(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let Some(keys) = keys() else {
        return spans;
    };
    let mut from = 0;
    while let Some(found) = keys.captures_at(text, from) {
        let (Some(whole), Some(name)) = (found.get(0), found.name("key").or(found.name("flag")))
        else {
            break;
        };
        let start = found.name("rest").map_or(whole.end(), |rest| rest.start());
        from = start.max(whole.start() + 1);
        let Some(kind) = kind_of_name(name.as_str()) else {
            continue;
        };
        if text[start..].starts_with([':', '/']) {
            continue;
        }
        let end = start + value_length(&text[start..]);
        let value = text[start..end].trim_end();
        if value.is_empty() || is_harmless(value) {
            continue;
        }
        spans.push(Span {
            range: start..start + value.len(),
            kind,
        });
        from = start + value.len();
    }
    spans
}

/// Length of a value: up to the end of the line, the bracket that closes what it is in, or the next
/// name. Strings in quotes are taken whole.
fn value_length(text: &str) -> usize {
    let mut depth = 0_u32;
    let mut letters = text.char_indices().peekable();
    while let Some((at, letter)) = letters.next() {
        match letter {
            '\n' | '\r' if depth == 0 => return at,
            '"' | '\'' => {
                let rest = &text[at + letter.len_utf8()..];
                if let Some(length) = closing_quote(rest, letter) {
                    let end = at + letter.len_utf8() + length;
                    while letters.peek().is_some_and(|(next, _)| *next <= end) {
                        letters.next();
                    }
                }
            }
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => {
                if depth == 0 {
                    return at;
                }
                depth -= 1;
            }
            ' ' | ',' | ';' | '&' | '\t'
                if depth == 0 && at > 0 && names_follow(&text[at + 1..]) =>
            {
                return at;
            }
            _ => {}
        }
    }
    text.len()
}

fn closing_quote(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, letter) in text.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' => return None,
            _ if letter == quote => return Some(at),
            _ => {}
        }
    }
    None
}

/// Whether another name and its sign come next.
fn names_follow(text: &str) -> bool {
    next_name().is_some_and(|next| next.is_match(text))
}

fn next_name() -> Option<&'static Regex> {
    static NEXT: OnceLock<Option<Regex>> = OnceLock::new();
    NEXT.get_or_init(|| {
        Regex::new(r#"^\s*['"]?[\p{Alphabetic}_][\w.\-]{0,95}['"]?\s{0,4}(?:=|:(?:\s|['"0-9]))"#)
            .ok()
    })
    .as_ref()
}

/// Values that say nothing: nothing there, a switch, a plain address, or already hidden.
pub(crate) fn is_harmless(value: &str) -> bool {
    let value = value.trim().trim_end_matches([',', ';']);
    let value = value.trim_matches(['"', '\'']);
    let is_pointer = value
        .strip_prefix("0x")
        .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
    value.is_empty()
        || is_pointer
        || value.starts_with("[masked ")
        || value.starts_with("<optimized out>")
        || value.starts_with("<error")
        || value.starts_with("<not ")
        || matches!(
            value,
            "true"
                | "false"
                | "True"
                | "False"
                | "null"
                | "nullptr"
                | "None"
                | "nil"
                | "undefined"
                | "0"
                | "{...}"
                | "{…}"
                | "..."
                | "<unavailable>"
        )
}

/// Contents of the strings that a debugger printed inside a value, with their escapes undone.
pub(crate) fn quoted_strings(printed: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut from = 0;
    while let Some(at) = printed[from..].find(['"', '\'']) {
        let start = from + at;
        let quote = if printed[start..].starts_with('"') {
            '"'
        } else {
            '\''
        };
        let Some(length) = closing_quote(&printed[start + 1..], quote) else {
            break;
        };
        let content = unescape(&printed[start + 1..start + 1 + length]);
        strings.extend(
            content
                .split('\0')
                .filter(|part| !part.is_empty())
                .map(str::to_owned),
        );
        from = start + length + 2;
    }
    strings
}

fn unescape(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(letter) = rest.chars().next() {
        rest = &rest[letter.len_utf8()..];
        if letter != '\\' {
            let mut buffer = [0; 4];
            bytes.extend_from_slice(letter.encode_utf8(&mut buffer).as_bytes());
            continue;
        }
        let Some(escape) = rest.chars().next() else {
            break;
        };
        let octal: usize = rest
            .bytes()
            .take(3)
            .take_while(|b| (b'0'..b'8').contains(b))
            .count();
        if octal > 0 {
            bytes.push(u32::from_str_radix(&rest[..octal], 8).unwrap_or(0) as u8);
            rest = &rest[octal..];
            continue;
        }
        rest = &rest[escape.len_utf8()..];
        match escape {
            'n' => bytes.push(b'\n'),
            't' => bytes.push(b'\t'),
            'r' => bytes.push(b'\r'),
            'x' => {
                let count = rest
                    .bytes()
                    .take(2)
                    .take_while(u8::is_ascii_hexdigit)
                    .count();
                bytes.push(u8::from_str_radix(&rest[..count], 16).unwrap_or(0));
                rest = &rest[count..];
            }
            other => {
                let mut buffer = [0; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_is_in_use() {
        assert!(keys().is_some() && next_name().is_some());
    }

    #[test]
    fn printed_strings_lose_their_escapes() {
        assert_eq!(
            quoted_strings(r#"0x1 "a\"b\000c", 'd'"#),
            ["a\"b", "c", "d"]
        );
        assert_eq!(quoted_strings(r#""\355\225\234""#), ["한"]);
    }
}
