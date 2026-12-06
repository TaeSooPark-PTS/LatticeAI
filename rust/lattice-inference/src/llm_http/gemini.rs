use reqwest::Url;
use serde_json::{json, Value};

use super::{anthropic::image, append, Completion, TransportError};

pub(super) fn prepare(
    base: &Url,
    input: Completion<'_>,
    stream: bool,
) -> Result<(Url, Value), TransportError> {
    let model = input.model.strip_prefix("models/").unwrap_or(input.model);
    if model.is_empty()
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return Err(TransportError::Model);
    }
    let method = if stream {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    let mut url = append(base, &["models", &format!("{model}:{method}")])?;
    if stream {
        url.query_pairs_mut().append_pair("alt", "sse");
    }
    let mut parts = vec![json!({"text": input.user})];
    if let Some(url) = input.image_data {
        let (mime, bytes) = image(url)?;
        parts.push(json!({"inlineData": {"mimeType": mime, "data": bytes}}));
    }
    let mut contents: Vec<Value> = input
        .history
        .iter()
        .map(|turn| {
            let role = match turn.role {
                lattice_base::chat_layout::HistoryRole::User => "user",
                lattice_base::chat_layout::HistoryRole::Assistant => "model",
            };
            json!({"role": role, "parts": [{"text": turn.content}]})
        })
        .collect();
    contents.push(json!({"role": "user", "parts": parts}));
    let mut body = json!({"contents": contents,
        "generationConfig": {"temperature": input.temperature}});
    if !input.system.is_empty() {
        body["systemInstruction"] = json!({"parts": [{"text": input.system}]});
    }
    if input.max_tokens > 0 {
        body["generationConfig"]["maxOutputTokens"] = json!(input.max_tokens);
    }
    Ok((url, body))
}
