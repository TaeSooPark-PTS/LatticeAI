use lattice_backends::runtime::remote::WireMessage;
use lattice_backends::runtime::Generation;
use lattice_chat::helpers::{build_recent_chat_context, build_recent_chat_messages};
use serde_json::{json, Value};

use super::workloads::filler_text;

const CONVERSATION: &str = "perf-chat-layout";
const WORKSPACE: &str = "personal";
const RECENT_LIMIT: usize = 10;
const CONTEXT_TOKENS: u32 = 320;

pub fn retrieval_context(turn: usize) -> String {
    let body = filler_text(CONTEXT_TOKENS + u32::try_from(turn % 3).unwrap_or(0) * 16);
    format!("[1] Retrieved note {turn}\n{body}\n[2] Related note {turn}\nThe second source repeats the key facts.")
}

fn row(role: &str, content: &str) -> Value {
    json!({
        "role": role,
        "content": content,
        "conversation_id": CONVERSATION,
        "workspace_id": WORKSPACE,
    })
}

pub fn request(
    turn_layout: bool,
    question: &str,
    turn: usize,
    transcript: &[(String, String)],
) -> Vec<Value> {
    let mut rows: Vec<Value> = transcript
        .iter()
        .flat_map(|(user, assistant)| [row("user", user), row("assistant", assistant)])
        .collect();
    rows.push(row("user", question));
    let retrieval = retrieval_context(turn);
    let mut generation = Generation::chat(question);
    if turn_layout {
        generation.context = Some(retrieval);
        generation.context_in_turn = true;
        generation.messages = build_recent_chat_messages(
            &rows,
            question,
            true,
            None,
            Some(CONVERSATION),
            Some(WORKSPACE),
        )
        .into_iter()
        .map(|message| WireMessage {
            role: message.role.as_str().into(),
            content: message.content,
        })
        .collect();
    } else {
        let recent = build_recent_chat_context(
            &rows,
            RECENT_LIMIT,
            true,
            None,
            Some(CONVERSATION),
            Some(WORKSPACE),
        );
        generation.context = Some(
            format!("[RECENT CONVERSATION]\n{recent}\n\n{retrieval}")
                .trim()
                .to_string(),
        );
    }
    generation
        .request_messages()
        .into_iter()
        .map(|message| json!({"role": message.role, "content": message.content}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(turns: usize) -> Vec<(String, String)> {
        (0..turns)
            .map(|turn| (format!("question {turn}"), format!("answer {turn}")))
            .collect()
    }

    #[test]
    fn the_turn_layout_extends_the_previous_request_and_the_legacy_layout_rewrites_it() {
        let mut turn_breaks = Vec::new();
        let mut legacy_extends = 0;
        for turn in 1..10 {
            let before = transcript(turn - 1);
            let after = transcript(turn);
            let question = format!("question {turn}");
            let previous_question = format!("question {}", turn - 1);
            let previous = request(true, &previous_question, turn - 1, &before);
            let next = request(true, &question, turn, &after);
            if !next.starts_with(&previous[..previous.len() - 1]) {
                turn_breaks.push(turn);
            }
            let previous = request(false, &previous_question, turn - 1, &before);
            let next = request(false, &question, turn, &after);
            assert_eq!(next.len(), 2);
            if previous[0] == next[0] {
                legacy_extends += 1;
            }
        }
        assert_eq!(turn_breaks, vec![9]);
        assert_eq!(legacy_extends, 0);
    }

    #[test]
    fn the_turn_layout_does_not_repeat_the_current_question_in_history() {
        let messages = request(true, "question 2", 2, &transcript(2));
        let users: Vec<&Value> = messages
            .iter()
            .filter(|message| message["role"] == "user")
            .collect();
        assert_eq!(users.len(), 3);
        assert!(users[2]["content"]
            .as_str()
            .is_some_and(|text| text.starts_with("Context:\n[1] Retrieved note 2")
                && text.ends_with("question 2")));
    }
}
