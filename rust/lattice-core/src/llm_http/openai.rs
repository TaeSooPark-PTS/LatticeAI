use reqwest::Url;
use serde_json::{json, Value};

use super::{append, Completion, TransportError};

pub(super) fn prepare(
    base: &Url,
    input: Completion<'_>,
    stream: bool,
) -> Result<(Url, Value), TransportError> {
    let url = append(base, &["chat", "completions"])?;
    let mut messages = Vec::new();
    if !input.system.is_empty() {
        messages.push(json!({"role": "system", "content": input.system}));
    }
    for turn in input.history {
        messages.push(json!({"role": turn.role.as_str(), "content": turn.content}));
    }
    let user = match input.image_data {
        Some(url) => {
            json!([{"type": "text", "text": input.user}, {"type": "image_url", "image_url": {"url": url}}])
        }
        None => json!(input.user),
    };
    messages.push(json!({"role": "user", "content": user}));
    let mut body = json!({"model": input.model, "messages": messages, "temperature": input.temperature, "stream": stream});
    if input.max_tokens > 0 {
        body["max_tokens"] = json!(input.max_tokens);
    }
    Ok((url, body))
}
