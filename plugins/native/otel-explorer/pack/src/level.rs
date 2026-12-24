//! What programs call the severity of a log record, as the numbers of OpenTelemetry.

/// The severity behind a name such as `WARN` or `오류`.
pub fn from_name(name: &str) -> Option<u8> {
    Some(match name.to_ascii_lowercase().as_str() {
        "trace" | "trc" | "verbose" | "vrb" | "finest" | "finer" | "silly" => 1,
        "debug" | "dbg" | "fine" | "디버그" => 5,
        "info" | "inf" | "information" | "informational" | "log" | "config" | "정보" => 9,
        "notice" => 10,
        "warn" | "warning" | "wrn" | "경고" => 13,
        "error" | "err" | "eror" | "severe" | "오류" | "에러" => 17,
        "critical" | "crit" | "alert" | "dpanic" | "심각" => 21,
        "fatal" | "ftl" | "panic" | "emerg" | "emergency" | "치명적" => 21,
        _ => return None,
    })
}

/// The severity behind a number: 10 to 60 as Node.js and Python loggers count.
pub fn from_number(number: i64) -> Option<u8> {
    Some(match number {
        10 => 1,
        20 => 5,
        30 => 9,
        40 => 13,
        50 => 17,
        60 => 21,
        _ => return None,
    })
}

/// The severity behind the number of a syslog message, 0 to 7.
pub fn from_syslog(number: i64) -> Option<u8> {
    Some(match number {
        0..=2 => 21,
        3 => 17,
        4 => 13,
        5 => 10,
        6 => 9,
        7 => 5,
        _ => return None,
    })
}

/// Finds the level in front of a message. Gives the severity and where the message goes on when
/// nothing else stands before the level.
pub fn in_front(text: &str) -> Option<(u8, Option<usize>)> {
    let mut at = 0;
    for word in text.split_inclusive([' ', '\t', '|']).take(8) {
        let start = at;
        at += word.len();
        if at > 160 {
            return None;
        }
        // WHY: Python writes `ERROR:module:message` without a space.
        let word = word.trim_end();
        let (first, more) = match word.split_once(':') {
            Some((first, more)) if !more.is_empty() => (first, true),
            _ => (word, false),
        };
        let bare = first.trim_matches(|letter: char| !letter.is_alphanumeric());
        if bare.is_empty() {
            continue;
        }
        let marked = bare.len() < word.len() && !word.starts_with(['"', '\'', '(']);
        let loud = bare.chars().all(|letter| !letter.is_ascii_lowercase());
        if !(marked || loud) {
            continue;
        }
        if let Some(level) = from_name(bare) {
            let leads = text[..start]
                .chars()
                .all(|letter| !letter.is_alphanumeric());
            let end = if more { start + first.len() + 1 } else { at };
            return Some((level, leads.then_some(end)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_found_in_front() {
        for (text, level, rest) in [
            ("ERROR something broke", 17, Some("something broke")),
            (
                "[error] 12#0: open() failed",
                17,
                Some("12#0: open() failed"),
            ),
            ("WARNING:root:careful", 13, Some("root:careful")),
            ("[main] INFO com.example.App - started", 9, None),
            ("- app.db - ERROR - lost", 17, None),
            ("error: cannot open", 17, Some("cannot open")),
            ("| DEBUG | x", 5, Some("| x")),
            ("[오류] 저장 실패", 17, Some("저장 실패")),
        ] {
            let found = in_front(text).map(|(level, end)| (level, end.map(|end| &text[end..])));
            assert_eq!(found, Some((level, rest)), "{text}");
        }
        for text in [
            "no error here",
            "user logged in",
            "",
            "\"error\" is a word",
            "TERROR x",
        ] {
            assert_eq!(in_front(text), None, "{text}");
        }
    }
}
