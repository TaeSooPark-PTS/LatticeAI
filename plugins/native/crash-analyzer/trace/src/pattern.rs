use std::borrow::Cow;
use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::place::{is_own_file, is_own_function};
use crate::Frame;

/// A regular expression that is built on first use.
pub struct Pattern {
    text: &'static str,
    built: OnceLock<Option<Regex>>,
}

impl Pattern {
    pub const fn new(text: &'static str) -> Self {
        Self {
            text,
            built: OnceLock::new(),
        }
    }

    pub fn captures<'t>(&self, line: &'t str) -> Option<Captures<'t>> {
        self.get()?.captures(line)
    }

    pub fn matches(&self, line: &str) -> bool {
        self.get().is_some_and(|regex| regex.is_match(line))
    }

    fn get(&self) -> Option<&Regex> {
        self.built
            .get_or_init(|| Regex::new(self.text).ok())
            .as_ref()
    }

    #[cfg(test)]
    pub fn is_valid(&self) -> bool {
        self.get().is_some()
    }
}

pub fn part<'t>(found: &Captures<'t>, name: &str) -> &'t str {
    found.name(name).map_or("", |part| part.as_str())
}

fn known(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text != "??" && text != "<unknown>").then(|| text.to_owned())
}

/// Builds a frame from the groups `fn`, `file`, `line`, `column` and `module` of a pattern.
pub fn frame(found: &Captures<'_>) -> Frame {
    let function = known(part(found, "fn"));
    let file = known(part(found, "file"));
    let own =
        file.as_deref().is_some_and(is_own_file) && function.as_deref().is_none_or(is_own_function);
    Frame {
        line: part(found, "line").parse().ok(),
        column: part(found, "column").parse().ok(),
        module: known(part(found, "module")),
        function,
        file,
        own,
    }
}

/// Reads frames from the start of `lines` while they fit, and tells how many lines that took.
pub fn frames(lines: &[&str], pattern: &Pattern, skip: fn(&str) -> bool) -> (Vec<Frame>, usize) {
    let mut found = Vec::new();
    let mut used = 0;
    for (at, line) in lines.iter().enumerate() {
        if let Some(captures) = pattern.captures(line) {
            found.push(frame(&captures));
            used = at + 1;
        } else if !skip(line) {
            break;
        }
    }
    (found, used)
}

/// Terminals print colors as escape sequences.
pub fn without_colors(text: &str) -> Cow<'_, str> {
    static COLOR: Pattern = Pattern::new(r"\x1b\[[0-9;:]*[A-Za-z]");
    match COLOR.get() {
        Some(regex) => regex.replace_all(text, ""),
        None => Cow::Borrowed(text),
    }
}

/// How a log prefix looks: the same letters with other numbers.
fn shape(text: &str) -> Vec<char> {
    text.chars()
        .map(|letter| if letter.is_ascii_digit() { '0' } else { letter })
        .collect()
}

/// Log collectors put the time and the service before every line. Cuts that off, when the line
/// after the start of a trace has the same prefix as the start.
pub fn without_prefix<'t>(lines: &[&'t str]) -> Option<Vec<&'t str>> {
    static START: Pattern = Pattern::new(
        r"(?P<start>Traceback \(most recent call last\):|thread '[^']*' (\(\d+\) )?panicked at |panic: |goroutine \d+ \[|Exception in thread |={8,}$|(Uncaught )?[A-Z]\w*Error: )",
    );
    lines.iter().enumerate().find_map(|(at, line)| {
        let start = START.captures(line)?.name("start")?.start();
        let prefix = shape(line.get(..start)?);
        if prefix.is_empty() || !shape(lines.get(at + 1)?).starts_with(&prefix) {
            return None;
        }
        Some(
            lines
                .iter()
                .map(|line| {
                    let same = shape(line).starts_with(&prefix);
                    let cut = line.char_indices().nth(prefix.len());
                    match (same, cut) {
                        (true, Some((from, _))) => line.get(from..).unwrap_or(line),
                        (true, None) => "",
                        (false, _) => line,
                    }
                })
                .collect(),
        )
    })
}
