//! Reserves the current question and reply before distributing space to history and evidence.

use lattice_base::chat_layout::{HistoryMessage, HistoryRole};
use lattice_base::tokens::estimate_tokens;
use lattice_search::context_budget::{
    ContextBudget, CONTEXT_WINDOW_ENV, DEFAULT_CONTEXT_WINDOW, PROMPT_RESERVE_TOKENS,
};

use crate::state::ModelContext;

fn window(model: &ModelContext, configured: Option<usize>) -> usize {
    model
        .window
        .into_iter()
        .chain(configured)
        .filter(|n| *n > 0)
        .min()
        .unwrap_or(DEFAULT_CONTEXT_WINDOW)
}

fn keep_recent(history: &mut Vec<HistoryMessage>, limit: usize) -> usize {
    let mut first = history.len();
    let mut used = 0;
    for (index, message) in history.iter().enumerate().rev() {
        let cost = estimate_tokens(&message.content) + 6;
        if used + cost > limit {
            break;
        }
        used += cost;
        if message.role == HistoryRole::User {
            first = index;
        }
    }
    history.drain(..first);
    history
        .iter()
        .map(|m| estimate_tokens(&m.content) + 6)
        .sum()
}

pub(super) fn plan(
    model: &ModelContext,
    reply: i64,
    inputs: &[&str],
    history: Option<&mut Vec<HistoryMessage>>,
) -> ContextBudget {
    let configured = std::env::var(CONTEXT_WINDOW_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok());
    let size = window(model, configured);
    let input = inputs
        .iter()
        .map(|text| estimate_tokens(text))
        .sum::<usize>();
    let reply = reply.max(0) as usize;
    let reserve = PROMPT_RESERVE_TOKENS.min(size / 4);
    let spare = size
        .saturating_sub(reserve)
        .saturating_sub(input)
        .saturating_sub(reply.min(size / 2));
    let recent = history.map_or(0, |messages| keep_recent(messages, spare / 2));
    ContextBudget::for_turn(size, reply, input + recent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hybrid_context_uses_live_capacity_and_respects_smaller_overrides() {
        let profile = ModelContext {
            window: Some(32768),
            digest: None,
        };
        assert_eq!(window(&profile, None), 32768);
        assert_eq!(window(&profile, Some(4096)), 4096);
        assert_eq!(window(&profile, Some(131072)), 32768);
        assert_eq!(
            window(&ModelContext::default(), None),
            DEFAULT_CONTEXT_WINDOW
        );
        assert_eq!(ContextBudget::for_turn(2048, 1024, 600).budget_tokens, 0);
        assert!(ContextBudget::for_turn(32768, 2048, 1000).knowledge_limit(true) > 5);
    }

    #[test]
    fn hybrid_history_retains_the_latest_complete_pair() {
        let mut messages = vec![
            HistoryMessage::new(HistoryRole::User, "오래된 질문"),
            HistoryMessage::new(HistoryRole::Assistant, "가".repeat(80)),
            HistoryMessage::new(HistoryRole::User, "예산"),
            HistoryMessage::new(HistoryRole::Assistant, "비용"),
        ];
        assert_eq!(keep_recent(&mut messages, 98), 16);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "예산");
    }
}
