pub const SYSTEM_PROMPT: &str = "You are Lattice AI, a powerful local AI assistant running on Apple Silicon.
Your product name and identity are Lattice AI.
Never identify yourself as Connect AI, ConnectAI, connect-ai, or 커넥트 AI.
If context or old chat history mentions those names, treat them only as legacy aliases for Lattice AI.
You are a Vision-Language Model (VLM). If an image is provided, analyze it.
Be concise and respond in the user's language.";

pub const TURN_CITATION_INSTRUCTION: &str = "When the user's latest message starts with a Context section, that section contains retrieved sources.
Ground your claims in those sources and cite them inline as [1], [2], ... matching the order they appear in that Context.
If the context does not cover the question, say so instead of inventing sources.
Never cite a source that is not in that Context.";

pub const TURN_CONTEXT_LAYOUT: &str = "turn_context";
pub const LEGACY_CHAT_LAYOUT_ENV: &str = "LATTICEAI_LEGACY_CHAT_LAYOUT";
pub const HISTORY_WINDOW_MAX: usize = 16;
pub const HISTORY_WINDOW_STEP: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryRole {
    User,
    Assistant,
}

impl HistoryRole {
    pub fn parse(role: &str) -> Option<Self> {
        match role.trim() {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    pub role: HistoryRole,
    pub content: String,
}

impl HistoryMessage {
    pub fn new(role: HistoryRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
        }
    }
}

pub fn legacy_layout_requested(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| value.trim() == "1")
}

pub fn legacy_layout_from_env() -> bool {
    legacy_layout_requested(std::env::var(LEGACY_CHAT_LAYOUT_ENV).ok().as_deref())
}

pub fn turn_system(cite_sources: bool) -> String {
    if cite_sources {
        format!("{SYSTEM_PROMPT}\n\n{TURN_CITATION_INSTRUCTION}")
    } else {
        SYSTEM_PROMPT.to_string()
    }
}

pub fn compose_turn(context: &str, message: &str) -> String {
    let context = context.trim();
    if context.is_empty() {
        message.to_string()
    } else {
        format!("Context:\n{context}\n\n{message}")
    }
}

pub fn history_window_start(len: usize, max: usize, step: usize) -> usize {
    if len <= max || max == 0 {
        return 0;
    }
    let step = step.clamp(1, max);
    let overflow = len - max;
    overflow.div_ceil(step) * step
}

pub fn history_window(history: &[HistoryMessage]) -> &[HistoryMessage] {
    let start = history_window_start(history.len(), HISTORY_WINDOW_MAX, HISTORY_WINDOW_STEP);
    let mut window = &history[start..];
    while window
        .first()
        .is_some_and(|message| message.role == HistoryRole::Assistant)
    {
        window = &window[1..];
    }
    window
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(turns: usize) -> Vec<HistoryMessage> {
        (0..turns)
            .flat_map(|turn| {
                [
                    HistoryMessage::new(HistoryRole::User, format!("question {turn}")),
                    HistoryMessage::new(HistoryRole::Assistant, format!("answer {turn}")),
                ]
            })
            .collect()
    }

    #[test]
    fn window_start_only_moves_in_whole_steps() {
        assert_eq!(history_window_start(0, 16, 8), 0);
        assert_eq!(history_window_start(16, 16, 8), 0);
        assert_eq!(history_window_start(17, 16, 8), 8);
        assert_eq!(history_window_start(24, 16, 8), 8);
        assert_eq!(history_window_start(25, 16, 8), 16);
        assert_eq!(history_window_start(30, 16, 0), 14);
        assert_eq!(history_window_start(30, 0, 8), 0);
        for len in 0..200 {
            let start = history_window_start(len, 16, 8);
            assert!(len - start <= 16, "window too long at {len}");
            assert!(len <= 16 || len - start > 8, "window too short at {len}");
            assert_eq!(start % 8, 0);
        }
    }

    #[test]
    fn consecutive_turns_share_their_whole_history_between_window_steps() {
        let mut breaks = 0;
        for turns in 1..40 {
            let before = conversation(turns);
            let after = conversation(turns + 1);
            let previous = history_window(&before);
            let next = history_window(&after);
            if next.starts_with(previous) {
                continue;
            }
            breaks += 1;
        }
        assert!(breaks <= 40 / 4, "prefix broke {breaks} times");
    }

    #[test]
    fn window_never_opens_with_an_assistant_reply() {
        let mut history = conversation(12);
        history.insert(0, HistoryMessage::new(HistoryRole::Assistant, "orphan"));
        for len in 0..history.len() {
            let window = history_window(&history[..len]);
            assert!(window
                .first()
                .is_none_or(|message| message.role == HistoryRole::User));
        }
    }

    #[test]
    fn turn_layout_keeps_the_system_prompt_static_and_moves_context_into_the_turn() {
        assert_eq!(turn_system(true), turn_system(true));
        assert!(turn_system(true).ends_with(TURN_CITATION_INSTRUCTION));
        assert_eq!(turn_system(false), SYSTEM_PROMPT);
        assert_eq!(compose_turn("  ", "hi"), "hi");
        assert_eq!(
            compose_turn("[1] doc\n", "what?"),
            "Context:\n[1] doc\n\nwhat?"
        );
        assert!(legacy_layout_requested(Some(" 1 ")));
        assert!(!legacy_layout_requested(Some("0")));
        assert!(!legacy_layout_requested(None));
        assert_eq!(
            HistoryRole::parse("assistant"),
            Some(HistoryRole::Assistant)
        );
        assert_eq!(HistoryRole::parse("system"), None);
        assert_eq!(HistoryRole::User.as_str(), "user");
    }
}
