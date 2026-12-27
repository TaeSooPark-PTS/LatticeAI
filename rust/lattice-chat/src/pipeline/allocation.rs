//! Reserves the current question and reply before distributing space to history and evidence.

use lattice_base::chat_layout::{HistoryMessage, HistoryRole};
use lattice_base::tokens::estimate_tokens;
use lattice_search::context_budget::{
    ContextBudget, CONTEXT_WINDOW_ENV, DEFAULT_CONTEXT_WINDOW, PROMPT_RESERVE_TOKENS,
};

use crate::state::ModelContext;

fn window(model: &ModelContext, configured: Option<usize>) -> Option<usize> {
    model
        .window
        .into_iter()
        .chain(configured)
        .filter(|n| *n > 0)
        .min()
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
) -> Option<ContextBudget> {
    let configured = std::env::var(CONTEXT_WINDOW_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok());
    let known = window(model, configured);
    let size = known.unwrap_or(DEFAULT_CONTEXT_WINDOW);
    let input = inputs
        .iter()
        .map(|text| estimate_tokens(text))
        .sum::<usize>();
    let reply = if reply > 0 { reply as usize } else { 2048 };
    let reserve = PROMPT_RESERVE_TOKENS.min(size / 4);
    let spare = size
        .saturating_sub(reserve)
        .saturating_sub(input)
        .saturating_sub(reply.min(size / 2));
    let recent = history.map_or(0, |messages| keep_recent(messages, spare / 2));
    let mut budget = ContextBudget::for_turn(size, reply, input + recent);
    if known.is_none() {
        budget.reply_tokens = reply;
    } else if budget.reply_tokens < reply.min(256) {
        return None;
    }
    Some(budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hybrid_context_uses_live_capacity_and_respects_smaller_overrides() {
        let profile = ModelContext {
            window: Some(32768),
            digest: None,
            off_device: false,
        };
        assert_eq!(window(&profile, None), Some(32768));
        assert_eq!(window(&profile, Some(4096)), Some(4096));
        assert_eq!(window(&profile, Some(131072)), Some(32768));
        assert_eq!(window(&ModelContext::default(), None), None);
        assert_eq!(ContextBudget::for_turn(2048, 1024, 600).budget_tokens, 0);
        assert!(ContextBudget::for_turn(32768, 2048, 1000).knowledge_limit(true) > 5);
    }

    #[test]
    fn exactly_the_minimum_answer_fits() {
        let model = ModelContext {
            window: Some(8192),
            ..Default::default()
        };
        for reply in [64, 256, 2048] {
            let minimum = reply.min(256);
            let available = |tokens| plan(&model, reply, &[&"가".repeat(tokens)], None);
            let boundary = 8192 - 1024 - minimum as usize;
            assert_eq!(available(boundary).unwrap().reply_tokens, minimum as usize);
            assert!(available(boundary + 1).is_none());
        }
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
