use reqwest::Url;
use serde_json::{json, Value};

use super::{append, Completion, TransportError};

pub(super) fn image(data: &str) -> Result<(&str, &str), TransportError> {
    let (mime, bytes) = data
        .strip_prefix("data:")
        .and_then(|data| data.split_once(";base64,"))
        .ok_or(TransportError::UnsupportedImage)?;
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) || bytes.is_empty()
    {
        return Err(TransportError::UnsupportedImage);
    }
    Ok((mime, bytes))
}

pub(super) fn prepare(
    base: &Url,
    input: Completion<'_>,
    stream: bool,
) -> Result<(Url, Value), TransportError> {
    let url = append(base, &["messages"])?;
    let mut content = vec![json!({"type": "text", "text": input.user})];
    if let Some(url) = input.image_data {
        let (mime, bytes) = image(url)?;
        content.push(json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": bytes}}));
    }
    let mut messages: Vec<Value> = input
        .history
        .iter()
        .map(|turn| json!({"role": turn.role.as_str(), "content": turn.content}))
        .collect();
    messages.push(json!({"role": "user", "content": content}));
    let mut body = json!({"model": input.model, "messages": messages,
        "max_tokens": if input.max_tokens > 0 { input.max_tokens } else { 4096 },
        "temperature": input.temperature, "stream": stream});
    if !input.system.is_empty() {
        body["system"] = json!(input.system);
    }
    Ok((url, body))
}
