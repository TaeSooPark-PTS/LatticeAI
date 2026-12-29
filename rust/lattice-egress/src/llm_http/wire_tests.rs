use reqwest::Url;
use serde_json::{json, Value};

use super::{anthropic, gemini, openai, Completion};
use lattice_base::chat_layout::{HistoryMessage, HistoryRole};

fn history() -> Vec<HistoryMessage> {
    vec![
        HistoryMessage::new(HistoryRole::User, "first question"),
        HistoryMessage::new(HistoryRole::Assistant, "first answer"),
    ]
}

fn completion(history: &[HistoryMessage]) -> Completion<'_> {
    Completion {
        model: "model-a",
        system: "static system",
        history,
        user: "Context:\nsource\n\nsecond question",
        max_tokens: 64,
        temperature: 0.2,
        image_data: None,
    }
}

fn base() -> Url {
    Url::parse("http://127.0.0.1:9/v1/").unwrap()
}

#[test]
fn openai_sends_history_between_the_system_prompt_and_the_turn() {
    let turns = history();
    let (_, body) = openai::prepare(&base(), completion(&turns), false).unwrap();
    assert_eq!(
        body["messages"],
        json!([
            {"role": "system", "content": "static system"},
            {"role": "user", "content": "first question"},
            {"role": "assistant", "content": "first answer"},
            {"role": "user", "content": "Context:\nsource\n\nsecond question"},
        ])
    );
}

#[test]
fn anthropic_and_gemini_send_history_before_the_turn() {
    let turns = history();
    let (_, body) = anthropic::prepare(&base(), completion(&turns), false).unwrap();
    let roles: Vec<&str> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["role"].as_str())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    assert_eq!(body["system"], "static system");

    let (_, body) = gemini::prepare(&base(), completion(&turns), false).unwrap();
    let contents = body["contents"].as_array().unwrap();
    let roles: Vec<&str> = contents
        .iter()
        .filter_map(|content| content["role"].as_str())
        .collect();
    assert_eq!(roles, ["user", "model", "user"]);
    assert_eq!(contents[1]["parts"][0]["text"], "first answer");
}

#[test]
fn an_empty_history_keeps_the_single_turn_body() {
    let (_, body) = openai::prepare(&base(), completion(&[]), true).unwrap();
    let messages: &Vec<Value> = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(body["stream"], true);
}

#[tokio::test]
async fn denied_and_unreachable_requests_do_not_count_as_dispatched() {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let unreachable = format!("http://{}", socket.local_addr().unwrap());
    for endpoint in [unreachable.as_str(), "https://example.invalid"] {
        let status = crate::DispatchStatus::default();
        let transport = super::LlmHttp::new(super::Provider::OpenAi, endpoint, "test")
            .unwrap()
            .with_client(super::provider_client().unwrap().local_only())
            .with_dispatch_status(status.clone());
        assert!(transport.stream(completion(&[])).await.is_err());
        assert!(!status.started(), "{endpoint}");
    }
}
