//! What the signed policy of an organization forbids, for every purpose and every caller.

use lattice_base::runtime::org_limits;
use reqwest::{Method, Request, Url};
use serde_json::Value;

use crate::http_client::HttpPurpose;
use crate::policy::{Reach, Refusal};

pub(super) fn check(request: &Request, purpose: HttpPurpose) -> Result<(), Refusal> {
    let url = request.url();
    let reach = Reach::of_url(url);
    if reach == Reach::Loopback {
        return Ok(());
    }
    let limits = org_limits::current();
    let host = url.host_str().unwrap_or_default();
    let provider = purpose == HttpPurpose::ModelProvider;
    if !limits.allows_host(host) || (provider && reach == Reach::Internet && !limits.cloud_models) {
        return Err(Refusal::Organization);
    }
    if limits.models.is_none() {
        return Ok(());
    }
    let allowed = match named_model(request) {
        Some(model) => limits.allows_model(&model),
        // WHY: a question whose model cannot be told may go to a model that is not allowed.
        None => !provider || matches!(*request.method(), Method::GET | Method::HEAD),
    };
    allowed.then_some(()).ok_or(Refusal::Organization)
}

/// The model that a request asks for, in its content or in its address.
fn named_model(request: &Request) -> Option<String> {
    let body = request.body().and_then(reqwest::Body::as_bytes);
    let named = body
        .and_then(|body| serde_json::from_slice::<Value>(body).ok())
        .and_then(|body| Some(body.get("model")?.as_str()?.to_owned()));
    named.or_else(|| in_address(request.url()))
}

/// `/v1beta/models/{model}:generateContent`, as Gemini names it.
fn in_address(url: &Url) -> Option<String> {
    let mut parts = url.path_segments()?;
    parts.find(|part| *part == "models")?;
    let (model, _) = parts.next()?.split_once(':')?;
    Some(model.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(url: &str, body: &str) -> Request {
        let mut request = Request::new(Method::POST, url.parse().unwrap());
        *request.body_mut() = Some(body.to_owned().into());
        request
    }

    #[test]
    fn the_model_is_read_from_the_content_or_the_address() {
        let gemini = "https://generativelanguage.googleapis.com/v1beta/models/gemini-3:streamGenerateContent";
        for (url, body, expected) in [
            (
                "https://api.openai.com/v1/chat/completions",
                r#"{"model":"gpt-5"}"#,
                Some("gpt-5"),
            ),
            (gemini, r#"{"contents":[]}"#, Some("gemini-3")),
            ("https://api.openai.com/v1/audio", "--part", None),
        ] {
            assert_eq!(named_model(&request(url, body)).as_deref(), expected);
        }
    }
}
