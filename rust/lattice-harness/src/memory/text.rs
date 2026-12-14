use std::collections::BTreeSet;

use lattice_harness_api::{HarnessError, HarnessResult};

pub const REDACTED: &str = "[redacted]";

const SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "AKIA",
    "ASIA",
    "AIza",
    "hf_",
];

const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "access_key",
    "private_key",
    "authorization",
];

const MAX_BASE64_RUN: usize = 1024;

pub fn normalize(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if ch == '\'' || ch == '\u{2019}' {
            continue;
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub fn token_set(text: &str) -> BTreeSet<String> {
    tokens(text).into_iter().collect()
}

pub fn token_key(text: &str) -> String {
    token_set(text).into_iter().collect::<Vec<_>>().join(" ")
}

pub fn overlap(left: &BTreeSet<String>, right: &BTreeSet<String>) -> usize {
    left.intersection(right).count()
}

pub fn redact_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut redact_next = false;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end_matches(char::is_whitespace);
        let tail = &piece[word.len()..];
        if word.is_empty() {
            out.push_str(piece);
            continue;
        }
        if redact_next {
            out.push_str(REDACTED);
            out.push_str(tail);
            redact_next = false;
            continue;
        }
        let core = word.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '(' | ')' | ',' | ';' | '`' | '<' | '>' | '[' | ']' | '{' | '}'
            )
        });
        if core.eq_ignore_ascii_case("bearer") {
            redact_next = true;
            out.push_str(piece);
            continue;
        }
        if let Some(key) = core.strip_suffix([':', '=']) {
            if is_secret_key(key) {
                redact_next = true;
                out.push_str(piece);
                continue;
            }
        }
        out.push_str(&redact_word(word, core));
        out.push_str(tail);
    }
    out
}

fn is_secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    !lowered.is_empty()
        && SECRET_KEYS
            .iter()
            .any(|candidate| lowered.contains(candidate))
}

fn looks_like_token(value: &str) -> bool {
    value.len() >= 16
        && SECRET_PREFIXES
            .iter()
            .any(|prefix| value.starts_with(prefix))
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn redact_word(word: &str, core: &str) -> String {
    if core.is_empty() {
        return word.to_string();
    }
    if looks_like_token(core) {
        return word.replacen(core, REDACTED, 1);
    }
    if let Some(position) = core.find(['=', ':']) {
        let key = &core[..position];
        let value = core[position + 1..].trim_matches('"');
        if !value.is_empty() && (is_secret_key(key) || looks_like_token(value)) {
            let replacement = format!("{}{}", &core[..=position], REDACTED);
            return word.replacen(core, &replacement, 1);
        }
    }
    word.to_string()
}

pub fn reject_unstorable(text: &str) -> HarnessResult<()> {
    let lowered = text.to_ascii_lowercase();
    if lowered.contains("data:image/") {
        return Err(HarnessError::invalid(
            "raw screenshots and inline images are not stored in memory",
        ));
    }
    if text.contains("PRIVATE KEY-----") {
        return Err(HarnessError::invalid(
            "private key material is not stored in memory",
        ));
    }
    let mut run = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=') {
            run += 1;
            if run >= MAX_BASE64_RUN {
                return Err(HarnessError::invalid(
                    "binary or encoded payloads are not stored in memory",
                ));
            }
        } else {
            run = 0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_fold_case_and_apostrophes() {
        assert_eq!(tokens("Don't USE tabs!"), vec!["dont", "use", "tabs"]);
        assert_eq!(token_key("b a b"), "a b");
    }

    #[test]
    fn secrets_are_redacted() {
        let text = "key sk-abcdefghijklmnopqrstuv and password=hunter2 Bearer abc.def token: xyz";
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("sk-abcdef"));
        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("abc.def"));
        assert!(!redacted.contains("xyz"));
        assert!(redacted.contains("password=[redacted]"));
        assert_eq!(redact_secrets("plain words stay"), "plain words stay");
    }

    #[test]
    fn screenshots_and_blobs_are_rejected() {
        assert!(reject_unstorable("see data:image/png;base64,AAAA").is_err());
        assert!(reject_unstorable(&"A".repeat(2048)).is_err());
        assert!(reject_unstorable("ordinary text").is_ok());
    }
}
