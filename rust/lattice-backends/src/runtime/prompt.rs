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

pub fn normalize_branding(text: Option<&str>) -> String {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return String::new();
    };
    let mut out = text.to_string();
    for pattern in legacy_patterns() {
        out = pattern.replace_all(&out, BRAND_NAME).into_owned();
    }
    out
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
