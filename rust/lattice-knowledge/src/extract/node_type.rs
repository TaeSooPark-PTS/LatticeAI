use std::sync::LazyLock;

use fancy_regex::{escape, Regex};

use super::build;

pub fn classify_node_type(concept: &str, text: &str) -> &'static str {
    static ERROR_SUFFIX: LazyLock<Regex> =
        LazyLock::new(|| build(r"(?:error|exception|traceback|오류|에러|버그)$"));
    static ERROR: LazyLock<Regex> = LazyLock::new(|| build(r"error|exception|err\b"));
    static CODE: LazyLock<Regex> = LazyLock::new(|| build(r"\(\)|\.py$|\.js$|\.ts$|\.go$|::\w"));
    static PERSON: LazyLock<Regex> =
        LazyLock::new(|| build(r"^[A-Z][a-z]{1,15} [A-Z][a-z]{1,15}$"));
    static CODE_CONTEXT: LazyLock<Regex> =
        LazyLock::new(|| build(r"def |class |function|함수|클래스|메서드|import"));
    let term = concept.to_lowercase();
    let length = concept.chars().count();
    if ERROR_SUFFIX.is_match(&term).unwrap_or(false)
        || (length < 30 && ERROR.is_match(&term).unwrap_or(false))
    {
        return "Error";
    }
    if CODE.is_match(&term).unwrap_or(false) {
        return "Code";
    }
    if PERSON.is_match(concept).unwrap_or(false)
        && !term.split_whitespace().any(|word| {
            matches!(
                word,
                "use"
                    | "api"
                    | "rag"
                    | "sdk"
                    | "ide"
                    | "cli"
                    | "llm"
                    | "mcp"
                    | "ui"
                    | "ux"
                    | "new"
                    | "old"
                    | "get"
                    | "set"
                    | "run"
                    | "add"
                    | "fix"
                    | "tool"
                    | "code"
                    | "base"
                    | "core"
                    | "data"
                    | "file"
                    | "test"
                    | "type"
                    | "mode"
                    | "view"
            )
        })
    {
        return "Person";
    }
    if let Some(at) = text
        .find(&term)
        .filter(|_| text.is_ascii())
        .or_else(|| text.to_lowercase().find(&term))
    {
        let lower = text.to_lowercase();
        let start = lower[..at]
            .char_indices()
            .rev()
            .nth(59)
            .map_or(0, |(at, _)| at);
        let end = lower[at..]
            .char_indices()
            .nth(length + 60)
            .map_or(lower.len(), |(end, _)| at + end);
        let window = &lower[start..end];
        if CODE_CONTEXT.is_match(window).unwrap_or(false) {
            return "Code";
        }
        if length <= 12 && (window.contains("기능") || window.contains("feature")) {
            let term = escape(&term);
            if build(&format!(
                r"{term}.{{0,8}}(?:기능|feature)|(?:기능|feature).{{0,8}}{term}"
            ))
            .is_match(window)
            .unwrap_or(false)
            {
                return "Feature";
            }
        }
    }
    "Concept"
}
