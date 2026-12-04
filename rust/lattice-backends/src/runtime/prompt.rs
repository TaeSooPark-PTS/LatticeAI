use std::borrow::Cow;
use std::sync::OnceLock;

use fancy_regex::Regex;

pub const BRAND_NAME: &str = "Lattice AI";

pub const SYSTEM_PROMPT: &str = "You are Lattice AI, a powerful local AI assistant running on Apple Silicon.
Your product name and identity are Lattice AI.
Never identify yourself as Connect AI, ConnectAI, connect-ai, or 커넥트 AI.
If context or old chat history mentions those names, treat them only as legacy aliases for Lattice AI.
You are a Vision-Language Model (VLM). If an image is provided, analyze it.
Be concise and respond in the user's language.";

pub const CITATION_INSTRUCTION: &str = "The Context section above contains retrieved sources.
Ground your claims in those sources and cite them inline as [1], [2], ... matching the order they appear in the Context.
If the context does not cover the question, say so instead of inventing sources.
Never cite a source that is not in the Context.";

const MAX_ALIAS_BYTES: usize = 20;

fn legacy_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"(?i)\bconnect\s+ai\b",
            r"(?i)\bconnect-ai\b",
            r"(?i)\bconnectai\b",
            r"(?i)커넥트\s*AI",
        ]
        .iter()
        .filter_map(|pattern| Regex::new(pattern).ok())
        .collect()
    })
}

fn contains_legacy_trigger(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'c' || b == b'C' {
            if bytes[i..].len() >= 7 && bytes[i..i + 7].eq_ignore_ascii_case(b"connect") {
                return true;
            }
        } else if b == 0xEC && text[i..].starts_with("커넥트") {
            return true;
        }
        i += 1;
    }
    false
}

fn is_ascii_ci_prefix(haystack: &str, prefix: &str) -> bool {
    let hb = haystack.as_bytes();
    let pb = prefix.as_bytes();
    hb.len() >= pb.len() && hb[..pb.len()].eq_ignore_ascii_case(pb)
}

fn trailing_potential_prefix_bytes(text: &str) -> usize {
    let tail_limit = MAX_ALIAS_BYTES.min(text.len());
    let mut start = text.len() - tail_limit;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let slice = &text[start..];
    for (offset, ch) in slice.char_indices() {
        let rest = &slice[offset..];
        if matches!(ch, 'c' | 'C') {
            if is_ascii_ci_prefix("connect ai", rest)
                || is_ascii_ci_prefix("connect-ai", rest)
                || is_ascii_ci_prefix("connectai", rest)
                || (is_ascii_ci_prefix(rest, "connect") && rest.len() < MAX_ALIAS_BYTES)
            {
                return slice.len() - offset;
            }
        } else if ch == '커'
            && (is_ascii_ci_prefix("커넥트 ai", rest)
                || is_ascii_ci_prefix("커넥트ai", rest)
                || (rest.starts_with("커넥트") && rest.len() < MAX_ALIAS_BYTES))
        {
            return slice.len() - offset;
        }
    }
    0
}

pub fn normalize_branding_cow(text: &str) -> Cow<'_, str> {
    if text.is_empty() || !contains_legacy_trigger(text) {
        return Cow::Borrowed(text);
    }
    let mut out = Cow::Borrowed(text);
    for pattern in legacy_patterns() {
        if let Cow::Owned(replaced) = pattern.replace_all(out.as_ref(), BRAND_NAME) {
            out = Cow::Owned(replaced);
        }
    }
    out
}

pub fn normalize_branding(text: Option<&str>) -> String {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return String::new();
    };
    normalize_branding_cow(text).into_owned()
}

#[derive(Debug, Default)]
pub struct BrandingNormalizer {
    pending: String,
}

impl BrandingNormalizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push<'a>(&mut self, chunk: &'a str) -> Cow<'a, str> {
        if chunk.is_empty() {
            return Cow::Borrowed("");
        }
        if self.pending.is_empty() {
            let hold = trailing_potential_prefix_bytes(chunk);
            if hold == 0 && !contains_legacy_trigger(chunk) {
                return Cow::Borrowed(chunk);
            }
            if hold == chunk.len() {
                self.pending.push_str(chunk);
                return Cow::Borrowed("");
            }
            let emit_end = chunk.len() - hold;
            let (head, tail) = chunk.split_at(emit_end);
            if !tail.is_empty() {
                self.pending.push_str(tail);
            }
            return normalize_branding_cow(head);
        }
        self.pending.push_str(chunk);
        let hold = trailing_potential_prefix_bytes(&self.pending);
        let emit_end = self.pending.len() - hold;
        if emit_end == 0 {
            return Cow::Borrowed("");
        }
        let remainder = self.pending.split_off(emit_end);
        let ready = std::mem::replace(&mut self.pending, remainder);
        Cow::Owned(normalize_branding_cow(&ready).into_owned())
    }

    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let tail = std::mem::take(&mut self.pending);
        normalize_branding_cow(&tail).into_owned()
    }
}

pub fn compose_system(base: &str, context: &str) -> String {
    if context.is_empty() {
        base.to_string()
    } else {
        format!("{base}\n\nContext:\n{context}\n\n{CITATION_INSTRUCTION}")
    }
}

pub fn system_for(context: Option<&str>, cite_sources: bool) -> String {
    let context = normalize_branding(context);
    if cite_sources {
        compose_system(SYSTEM_PROMPT, &context)
    } else if context.is_empty() {
        SYSTEM_PROMPT.to_string()
    } else {
        context
    }
}

pub fn apply_prefix(prefix: Option<&str>, text: &str) -> String {
    let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) else {
        return text.to_string();
    };
    let stripped = text.trim_start();
    if stripped.starts_with(prefix) {
        stripped.to_string()
    } else {
        format!("{prefix}{text}")
    }
}

pub fn apply_stop_strings(text: &str, stops: &[String]) -> String {
    let cut = stops
        .iter()
        .filter(|marker| !marker.is_empty())
        .filter_map(|marker| text.find(marker.as_str()))
        .min();
    match cut {
        Some(index) => text[..index].to_string(),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_names_are_rebranded() {
        assert_eq!(
            normalize_branding(Some(
                "I am Connect AI, aka connect-ai or ConnectAI or 커넥트 AI."
            )),
            "I am Lattice AI, aka Lattice AI or Lattice AI or Lattice AI."
        );
        assert_eq!(normalize_branding(None), "");
        assert_eq!(normalize_branding(Some("reconnectai")), "reconnectai");
    }

    #[test]
    fn streaming_normalizer_is_zero_alloc_for_plain_chunks_and_handles_boundaries() {
        let mut normalizer = BrandingNormalizer::new();
        let plain = normalizer.push("Hello world from local inference. ");
        assert!(matches!(plain, Cow::Borrowed(_)));
        assert_eq!(plain, "Hello world from local inference. ");

        let mut out = String::new();
        for piece in ["I am Conn", "ect ", "AI and 커넥", "트 AI!"] {
            out.push_str(&normalizer.push(piece));
        }
        out.push_str(&normalizer.finish());
        assert_eq!(out, "I am Lattice AI and Lattice AI!");
    }

    #[test]
    fn system_prompts_follow_the_citation_switch() {
        assert_eq!(system_for(None, true), SYSTEM_PROMPT);
        assert!(system_for(Some("ctx"), true).ends_with(CITATION_INSTRUCTION));
        assert_eq!(system_for(Some("ctx"), false), "ctx");
        assert_eq!(system_for(Some(""), false), SYSTEM_PROMPT);
    }

    #[test]
    fn prefixes_and_stops_match_the_python_helpers() {
        assert_eq!(apply_prefix(Some("{"), "  {\"a\":1}"), "{\"a\":1}");
        assert_eq!(apply_prefix(Some("{"), "\"a\":1}"), "{\"a\":1}");
        assert_eq!(apply_prefix(None, " x"), " x");
        let stops = vec!["</s>".to_string(), "STOP".to_string(), String::new()];
        assert_eq!(
            apply_stop_strings("hello STOP world </s>", &stops),
            "hello "
        );
        assert_eq!(apply_stop_strings("plain", &stops), "plain");
    }
}
