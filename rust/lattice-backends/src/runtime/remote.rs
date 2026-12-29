use std::time::Duration;

use lattice_base::resource::kv::SlotLease;
use lattice_harness_api::model::SamplingParams;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::providers::Endpoint;
use lattice_egress::llm_http::{ollama, LlmStream};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatTurn {
    pub system: String,
    pub message: String,
    pub messages: Vec<WireMessage>,
    pub prefix: Option<String>,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub sampling: Option<SamplingParams>,
    pub grammar: Option<String>,
}

impl ChatTurn {
    /// Drops a grammar that `provider` would refuse the whole request for.
    pub fn for_provider(mut self, provider: &str) -> Self {
        if provider != "llamacpp" {
            self.grammar = None;
        }
        self
    }
}

pub fn chat_body(model: &str, turn: &ChatTurn, stream: bool) -> Value {
    let mut messages: Vec<Value> = if turn.messages.is_empty() {
        vec![
            json!({"role": "system", "content": turn.system}),
            json!({"role": "user", "content": turn.message}),
        ]
    } else {
        turn.messages
            .iter()
            .map(|msg| json!({"role": msg.role, "content": msg.content}))
            .collect()
    };
    if let Some(prefix) = turn.prefix.as_ref().filter(|prefix| !prefix.is_empty()) {
        messages.push(json!({"role": "assistant", "content": prefix}));
    }
    let mut body = json!({
        "model": model,
        "messages": messages,
        "max_tokens": turn.max_tokens,
        "temperature": turn.temperature,
    });
    if let Some(sampling) = &turn.sampling {
        body["top_p"] = json!(sampling.top_p);
        if let Some(top_k) = sampling.top_k {
            body["top_k"] = json!(top_k);
        }
        if let Some(min_p) = sampling.min_p {
            body["min_p"] = json!(min_p);
        }
        if let Some(presence_penalty) = sampling.presence_penalty {
            body["presence_penalty"] = json!(presence_penalty);
        }
        if let Some(repeat) = sampling.repeat_penalty {
            body["repeat_penalty"] = json!(repeat.penalty);
            if let Some(last_n) = repeat.last_n {
                body["repeat_last_n"] = json!(last_n);
            }
        }
        if let Some(seed) = sampling.seed {
            body["seed"] = json!(seed);
        }
    }
    let stops: Vec<&String> = turn.stop.iter().filter(|stop| !stop.is_empty()).collect();
    if !stops.is_empty() {
        body["stop"] = json!(stops);
    }
    if let Some(grammar) = &turn.grammar {
        body["grammar"] = json!(grammar);
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

/// Names the server's slot that was set aside for this request.
fn on_slot(mut body: Value, lease: Option<&SlotLease>) -> Value {
    if let Some(slot) = lease.map(SlotLease::granted) {
        body["id_slot"] = json!(slot.id);
        body["cache_prompt"] = json!(slot.cache_prompt);
    }
    body
}

pub fn error_hint(endpoint: &Endpoint, raw: &str) -> String {
    if endpoint.provider != "lmstudio" {
        return raw.to_string();
    }
    format!(
        "LM Studio 연결 실패: {raw}\n\n- LM Studio의 Developer/Local Server를 켜고 모델을 로드했는지 확인하세요.\n- Lattice가 보는 주소는 {} 입니다. 포트가 다르면 LMSTUDIO_BASE_URL을 맞춰주세요.\n- 모델 선택창에는 LM Studio /v1/models에서 감지된 모델만 표시됩니다.",
        endpoint.base_url
    )
}

fn request(
    client: &lattice_egress::Client,
    endpoint: &Endpoint,
    body: &Value,
) -> lattice_egress::RequestBuilder {
    let mut request = client
        .clone()
        .for_origin(&endpoint.base_url)
        .post(format!(
            "{}/chat/completions",
            endpoint.base_url.trim_end_matches('/')
        ))
        .timeout(Duration::from_secs(600))
        .json(body);
    if let Some(key) = endpoint.api_key.as_ref().filter(|key| !key.is_empty()) {
        request = request.bearer_auth(key);
    }
    request
}

async fn send(
    client: &lattice_egress::Client,
    endpoint: &Endpoint,
    body: &Value,
) -> Result<lattice_egress::Response, String> {
    if endpoint.provider == "ollama" && endpoint.local_server {
        let model = body["model"].as_str().unwrap_or_default();
        let local = ollama::tags(client, &endpoint.base_url)
            .await
            .and_then(|tags| ollama::locality(&tags, model));
        if local != Some(true) {
            return Err(
                "Ollama model locality changed or could not be verified. Reload the model.".into(),
            );
        }
    }
    let response = request(client, endpoint, body)
        .send()
        .await
        .map_err(|error| error_hint(endpoint, &error.to_string()))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let text = response.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.get("detail"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(600).collect());
    Err(error_hint(
        endpoint,
        &format!("Error code: {} - {detail}", status.as_u16()),
    ))
}

pub async fn complete(
    client: &lattice_egress::Client,
    endpoint: &Endpoint,
    model: &str,
    turn: &ChatTurn,
    mut lease: Option<SlotLease>,
) -> Result<String, String> {
    let body = on_slot(chat_body(model, turn, false), lease.as_ref());
    let response = send(client, endpoint, &body).await?;
    if let Some(lease) = &mut lease {
        lease.accepted();
    }
    answer_of(endpoint, response).await
}

/// Asks about one picture, given as a data URL.
pub async fn look(
    client: &lattice_egress::Client,
    endpoint: &Endpoint,
    model: &str,
    turn: &ChatTurn,
    picture: &str,
) -> Result<String, String> {
    let mut body = chat_body(model, turn, false);
    body["messages"][1]["content"] = json!([
        {"type": "image_url", "image_url": {"url": picture}},
        {"type": "text", "text": turn.message},
    ]);
    answer_of(endpoint, send(client, endpoint, &body).await?).await
}

async fn answer_of(
    endpoint: &Endpoint,
    response: lattice_egress::Response,
) -> Result<String, String> {
    let value: Value = response
        .json()
        .await
        .map_err(|error| error_hint(endpoint, &error.to_string()))?;
    Ok(value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

pub async fn stream(
    client: &lattice_egress::Client,
    endpoint: &Endpoint,
    model: &str,
    turn: &ChatTurn,
    mut lease: Option<SlotLease>,
    mut on_delta: impl FnMut(String) -> bool,
) -> Result<(), String> {
    let body = on_slot(chat_body(model, turn, true), lease.as_ref());
    let response = send(client, endpoint, &body).await?;
    if let Some(lease) = &mut lease {
        lease.accepted();
    }
    let mut stream = LlmStream::openai(response, Duration::from_secs(600));
    while let Some(delta) = stream
        .next_text()
        .await
        .map_err(|error| error_hint(endpoint, &error.to_string()))?
    {
        if !on_delta(delta) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn() -> ChatTurn {
        ChatTurn {
            system: "sys".into(),
            message: "hi".into(),
            messages: Vec::new(),
            prefix: Some("{".into()),
            max_tokens: 64,
            temperature: 0.2,
            stop: vec!["</s>".into(), String::new()],
            sampling: None,
            grammar: None,
        }
    }

    #[test]
    fn only_the_server_that_knows_grammars_gets_one() {
        let mut held = turn();
        held.grammar = Some("root ::= \"1\"".into());
        let sent = chat_body("m", &held.clone().for_provider("llamacpp"), false);
        assert_eq!(sent["grammar"], "root ::= \"1\"");
        let sent = chat_body("m", &held.for_provider("openai"), false);
        assert!(sent.get("grammar").is_none());
    }

    #[test]
    fn bodies_carry_prefix_and_non_empty_stops() {
        let body = chat_body("m", &turn(), true);
        assert_eq!(body["messages"][2]["role"], "assistant");
        assert_eq!(body["stop"], json!(["</s>"]));
        assert_eq!(body["stream"], true);
        let mut plain = turn();
        plain.prefix = None;
        plain.stop.clear();
        let body = chat_body("m", &plain, false);
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
        assert!(body.get("stop").is_none());
    }

    async fn provider_stream(tail: &'static str) -> Result<(), String> {
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move || async move {
                format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"first\"}}}}]}}\n\n{tail}")
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let endpoint = Endpoint {
            provider: "lmstudio".into(),
            base_url: format!("http://{addr}/v1"),
            api_key: None,
            local_server: true,
        };
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .unwrap();
        let mut text = String::new();
        let result = stream(&client, &endpoint, "m", &turn(), None, |delta| {
            text.push_str(&delta);
            true
        })
        .await;
        server.abort();
        assert_eq!(text, "first");
        result
    }

    #[tokio::test]
    async fn remote_completion_rejects_an_error_before_done() {
        assert!(
            provider_stream("data: {\"error\":{\"message\":\"cut\"}}\n\ndata: [DONE]\n\n")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn remote_completion_rejects_unmarked_eof() {
        assert!(provider_stream("").await.is_err());
    }

    #[tokio::test]
    async fn remote_completion_accepts_a_finish_reason_or_done() {
        provider_stream(": keepalive\n\ndata: {\"choices\":[]}\n\ndata: {\"choices\":[{\"finish_reason\":\"stop\"}]}").await.unwrap();
        provider_stream("data: [DONE]\n\n").await.unwrap();
    }

    #[tokio::test]
    async fn completes_and_streams_against_an_openai_compatible_server() {
        use axum::routing::post;
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            post(|axum::Json(body): axum::Json<Value>| async move {
                if body.get("stream").is_some() {
                    let frames = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\ndata: [DONE]\n\n";
                    axum::response::Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(axum::body::Body::from(frames))
                        .unwrap_or_default()
                } else {
                    axum::response::IntoResponse::into_response(axum::Json(
                        json!({"choices": [{"message": {"content": format!("echo:{}", body["model"].as_str().unwrap_or_default())}}]}),
                    ))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let endpoint = Endpoint {
            provider: "lmstudio".into(),
            base_url: format!("http://{addr}/v1"),
            api_key: Some("k".into()),
            local_server: true,
        };
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client");
        assert_eq!(
            complete(&client, &endpoint, "m1", &turn(), None)
                .await
                .expect("complete"),
            "echo:m1"
        );
        let mut text = String::new();
        stream(&client, &endpoint, "m1", &turn(), None, |delta| {
            text.push_str(&delta);
            true
        })
        .await
        .expect("stream");
        assert_eq!(text, "Hello");
        let offline = Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            ..endpoint
        };
        let error = complete(&client, &offline, "m", &turn(), None)
            .await
            .expect_err("offline");
        assert!(error.starts_with("LM Studio 연결 실패"));
    }
}
