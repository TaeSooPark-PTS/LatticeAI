//! Makes messages that differ only in numbers, names and ids look the same.

/// The message with a mark in place of everything that changes from one time to the next.
pub fn of(message: &str) -> String {
    let mut shape = String::with_capacity(message.len().min(400));
    let mut rest = message;
    while !rest.is_empty() && shape.len() < 300 {
        let first = rest.chars().next().unwrap_or(' ');
        if let Some(inner) = rest.strip_prefix(['"', '\'', '`']) {
            let after_word = shape.ends_with(char::is_alphanumeric);
            let end = inner.find(first).filter(|end| *end < 400 && !after_word);
            if let Some(end) = end {
                let after = inner[end + first.len_utf8()..].trim_start();
                let field = shape.trim_end().ends_with(['{', ',']) && after.starts_with(':');
                shape.push(first);
                shape.push_str(if field { &inner[..end] } else { "…" });
                shape.push(first);
                rest = &inner[end + first.len_utf8()..];
                continue;
            }
        }
        if first.is_whitespace() {
            shape.push(' ');
            rest = rest.trim_start();
            continue;
        }
        if !first.is_alphanumeric() && !"/_".contains(first) {
            shape.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let word = |letter: char| letter.is_alphanumeric() || "_-./:@%".contains(letter);
        let end = rest.find(|letter| !word(letter)).unwrap_or(rest.len());
        let whole = rest[..end].trim_end_matches(['.', ':', '-']);
        let whole = if whole.is_empty() {
            &rest[..first.len_utf8()]
        } else {
            whole
        };
        shape.push_str(&changed(whole));
        rest = &rest[whole.len()..];
    }
    let shape = shape.trim();
    crate::text::short(shape, 240)
}

fn changed(word: &str) -> String {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let letters = word.chars().filter(|letter| letter.is_alphabetic()).count();
    if word.contains('@') && word.contains('.') {
        return "<mail>".into();
    }
    let slashes = word.matches('/').count();
    if word.contains("://") {
        return "<address>".into();
    }
    if slashes >= 2 || (slashes == 1 && word.starts_with('/') && word.len() > 1) {
        return "<path>".into();
    }
    if digits == 0 {
        return word.to_string();
    }
    let hex = word
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    let id = (hex && word.len() >= 8 && letters > 0)
        || word.starts_with("0x")
        || (word.len() >= 16 && digits >= 3 && letters >= 3);
    if id {
        return "<id>".into();
    }
    // WHY: `key=12`, `step:3` and `HTTP/1.1` keep their names, `12ms` and `10.0.0.1:80` go whole.
    let start = word
        .find(|letter: char| letter.is_ascii_digit())
        .unwrap_or(0);
    let (name, number) = word.split_at(start);
    if name.is_empty() {
        return "<n>".into();
    }
    let ends = number
        .chars()
        .all(|letter| letter.is_ascii_digit() || ".:-/%".contains(letter));
    if ends {
        format!("{name}<n>")
    } else {
        let mut shape = String::new();
        let mut inside = false;
        for letter in word.chars() {
            if !letter.is_ascii_digit() {
                shape.push(letter);
            } else if !inside {
                shape.push_str("<n>");
            }
            inside = letter.is_ascii_digit();
        }
        shape
    }
}

#[cfg(test)]
mod tests {
    use super::of;

    #[test]
    fn what_changes_becomes_a_mark() {
        for (message, shape) in [
            ("user 1234 not found", "user <n> not found"),
            ("took 12.5ms for \"kim lee\"", "took <n> for \"…\""),
            ("cannot open /var/a/b.txt: gone", "cannot open <path>: gone"),
            (
                "job 3f2504e0-4f89-11d3-9a0c-0305e82c3301 done",
                "job <id> done",
            ),
            ("connect 10.0.0.1:5432 refused", "connect <n> refused"),
            ("mail to kim@example.com failed.", "mail to <mail> failed."),
            ("주문 77번 실패", "주문 <n> 실패"),
            ("shard-7 is slow, retry=3", "shard-<n> is slow, retry=<n>"),
            (
                "{\"id\": 7, \"who\":\"kim\"} \"a\": no",
                "{\"id\": <n>, \"who\":\"…\"} \"…\": no",
            ),
            ("don't stop, can't stop", "don't stop, can't stop"),
            ("GET https://a.b/c?x=1 500", "GET <address>?x=<n> <n>"),
        ] {
            assert_eq!(of(message), shape, "{message}");
        }
        assert_eq!(of("a  b\n c"), "a b c");
    }
}
