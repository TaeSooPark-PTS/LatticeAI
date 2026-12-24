use std::sync::Arc;
use std::time::Duration;

use lattice_harness_api::model::SamplingParams;
use serde_json::{json, Value};

use super::remote::WireMessage;
use crate::http::{sse_data, LineBuffer};

pub const WORKER_TOKEN_HEADER: &str = "x-lattice-worker-token";
pub const WORKER_TOKEN_ENV: &str = "LATTICEAI_WORKER_TOKEN";

pub type OriginProbe = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct MlxClient {
    client: lattice_egress::Client,
    origin: OriginProbe,
    token: Arc<str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MlxPrompt {
    pub model_id: String,
    pub system: String,
    pub message: String,
    pub messages: Vec<WireMessage>,
    pub prefix: Option<String>,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub image_path: Option<String>,
    pub sampling: Option<SamplingParams>,
}

impl MlxPrompt {
    pub(crate) fn body(&self) -> Value {
        let mut body = json!({
            "model_id": self.model_id,
            "system": self.system,
            "message": self.message,
            "prefix": self.prefix,
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
            "stop": self.stop,
            "image_path": self.image_path,
        });
        if !self.messages.is_empty() {
            body["messages"] = json!(self.messages);
        }
        if let Some(sampling) = &self.sampling {
            body["top_p"] = json!(sampling.top_p);
            if let Some(top_k) = sampling.top_k {
                body["top_k"] = json!(top_k);
            }
            if let Some(min_p) = sampling.min_p {
                body["min_p"] = json!(min_p);
            }
            if let Some(repeat) = sampling.repeat_penalty {
                body["repetition_penalty"] = json!(repeat.penalty);
                if let Some(last_n) = repeat.last_n {
                    body["repetition_context_size"] = json!(last_n);
                }
            }
            if let Some(presence_penalty) = sampling.presence_penalty {
                body["presence_penalty"] = json!(presence_penalty);
            }
            if let Some(seed) = sampling.seed {
                body["seed"] = json!(seed);
            }
        }
        body
    }
}

pub const MLX_OFF: &str =
    "The MLX engine is off. Turn it on in System → Engines, then load the model again.";

impl MlxClient {
    pub fn new(
        client: lattice_egress::Client,
        origin: OriginProbe,
        token: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            client,
            origin,
            token: token.into(),
        }
    }

    pub fn available(&self) -> bool {
        (self.origin)().is_some()
    }

    fn post(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<lattice_egress::RequestBuilder, String> {
        let origin = (self.origin)().ok_or_else(|| MLX_OFF.to_string())?;
        Ok(self
            .client
            .post(format!("{}{path}", origin.trim_end_matches('/')))
            .header(WORKER_TOKEN_HEADER, self.token.as_ref())
            .timeout(timeout)
            .json(body))
    }

    async fn call(&self, path: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
        self.call_scoped(path, body, timeout, "").await
    }

    async fn call_scoped(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
        scope: &str,
    ) -> Result<Value, String> {
        let response = self
            .post(path, body, timeout)?
            .header("x-lattice-cache-scope", scope)
            .send()
            .await
            .map_err(|error| format!("MLX worker request failed: {error}"))?;
        let status = response.status();
        let value: Value = response
            .json()
            .await
            .map_err(|error| format!("MLX worker returned malformed JSON: {error}"))?;
        if !status.is_success() {
            let detail = value
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string());
            return Err(detail);
        }
        Ok(value)
    }

    pub async fn load(
        &self,
        model_id: &str,
        path: &str,
        draft_path: Option<&str>,
    ) -> Result<String, String> {
        let value = self
            .call(
                "/mlx/load",
                &json!({"model_id": model_id, "path": path, "draft_path": draft_path}),
                Duration::from_secs(900),
            )
            .await?;
        Ok(value
            .get("loader_kind")
            .and_then(Value::as_str)
            .unwrap_or("mlx_vlm")
            .to_string())
    }

    pub async fn unload(&self, model_id: &str) -> Result<(), String> {
        if !self.available() {
            return Ok(());
        }
        self.call(
            "/mlx/unload",
            &json!({"model_id": model_id}),
            Duration::from_secs(60),
        )
        .await
        .map(|_| ())
    }

    pub async fn generate(&self, prompt: &MlxPrompt) -> Result<String, String> {
        self.generate_scoped(prompt, "").await
    }
    pub(super) async fn generate_scoped(
        &self,
        prompt: &MlxPrompt,
        scope: &str,
    ) -> Result<String, String> {
        let value = self
            .call_scoped(
                "/mlx/generate",
                &prompt.body(),
                Duration::from_secs(1800),
                scope,
            )
            .await?;
        Ok(value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    pub async fn stream(
        &self,
        prompt: &MlxPrompt,
        on_text: impl FnMut(String) -> bool,
    ) -> Result<(), String> {
        self.stream_scoped(prompt, "", on_text).await
    }

    pub(super) async fn stream_scoped(
        &self,
        prompt: &MlxPrompt,
        scope: &str,
        mut on_text: impl FnMut(String) -> bool,
    ) -> Result<(), String> {
        let mut response = self
            .post("/mlx/stream", &prompt.body(), Duration::from_secs(1800))?
            .header("x-lattice-cache-scope", scope)
            .send()
            .await
            .map_err(|error| format!("MLX worker request failed: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(format!(
                "MLX worker stream failed ({status}): {}",
                text.chars().take(400).collect::<String>()
            ));
        }
        let mut buffer = LineBuffer::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| format!("MLX worker stream broke: {error}"))?
        {
            for line in buffer.push(&chunk) {
                let Some(data) = sse_data(&line) else {
                    continue;
                };
                if data == "[DONE]" {
                    return Ok(());
                }
                let Ok(frame) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if let Some(error) = frame.get("error").and_then(Value::as_str) {
                    return Err(error.to_string());
                }
                if let Some(text) = frame.get("text").and_then(Value::as_str) {
                    if !on_text(text.to_string()) {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn sysinfo(&self) -> Option<Value> {
        let origin = (self.origin)()?;
        let response = self
            .client
            .get(format!("{}/mlx/sysinfo", origin.trim_end_matches('/')))
            .header(WORKER_TOKEN_HEADER, self.token.as_ref())
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?;
        response.json().await.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};

    async fn serve() -> String {
        let check = |headers: &HeaderMap| {
            headers
                .get(WORKER_TOKEN_HEADER)
                .and_then(|v| v.to_str().ok())
                == Some("secret")
        };
        let app = axum::Router::new()
            .route(
                "/mlx/load",
                post(move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| async move {
                    if !check(&headers) {
                        return (axum::http::StatusCode::FORBIDDEN, axum::Json(json!({"detail": "bad token"})));
                    }
                    (axum::http::StatusCode::OK, axum::Json(json!({"loader_kind": "mlx_lm", "echo": body["path"]})))
                }),
            )
            .route(
                "/mlx/generate",
                post(|axum::Json(body): axum::Json<Value>| async move {
                    axum::Json(json!({"text": format!("{}|{}", body["system"].as_str().unwrap_or_default(), body["message"].as_str().unwrap_or_default())}))
                }),
            )
            .route(
                "/mlx/stream",
                post(|| async {
                    axum::response::Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(axum::body::Body::from("data: {\"text\":\"a\"}\n\ndata: {\"text\":\"b\"}\n\ndata: [DONE]\n\n"))
                        .unwrap_or_default()
                }),
            )
            .route("/mlx/sysinfo", get(|| async { axum::Json(json!({"mlx_available": true})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn prompt() -> MlxPrompt {
        MlxPrompt {
            model_id: "m".into(),
            system: "s".into(),
            message: "hi".into(),
            messages: Vec::new(),
            prefix: None,
            max_tokens: 8,
            temperature: 0.0,
            stop: Vec::new(),
            image_path: None,
            sampling: None,
        }
    }

    #[test]
    fn body_emits_multi_turn_messages_and_extended_sampling() {
        use lattice_harness_api::model::RepeatPenalty;
        let mut req = prompt();
        req.messages = vec![
            WireMessage {
                role: "system".into(),
                content: "static policy".into(),
            },
            WireMessage {
                role: "user".into(),
                content: "turn 1".into(),
            },
        ];
        req.sampling = Some(SamplingParams {
            temperature: 0.6,
            top_p: 0.9,
            top_k: Some(40),
            min_p: Some(0.05),
            presence_penalty: Some(0.2),
            repeat_penalty: Some(RepeatPenalty {
                penalty: 1.1,
                last_n: Some(128),
            }),
            seed: Some(7),
            ..SamplingParams::default()
        });
        let body = req.body();
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
        assert_eq!(body["top_k"], 40);
        assert_eq!(body["repetition_context_size"], 128);
        assert_eq!(body["seed"], 7);
    }

    #[tokio::test]
    async fn the_client_speaks_the_worker_contract_with_its_token() {
        let origin = serve().await;
        let probe: OriginProbe = Arc::new(move || Some(origin.clone()));
        let client = MlxClient::new(
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
            Arc::clone(&probe),
            "secret",
        );
        assert_eq!(
            client.load("m", "/models/m", None).await.expect("load"),
            "mlx_lm"
        );
        assert_eq!(client.generate(&prompt()).await.expect("generate"), "s|hi");
        let mut text = String::new();
        client
            .stream(&prompt(), |piece| {
                text.push_str(&piece);
                true
            })
            .await
            .expect("stream");
        assert_eq!(text, "ab");
        assert_eq!(
            client.sysinfo().await.expect("sysinfo")["mlx_available"],
            true
        );
        let wrong = MlxClient::new(
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
            probe,
            "wrong",
        );
        assert_eq!(
            wrong.load("m", "/p", None).await.expect_err("token"),
            "bad token"
        );
    }

    #[tokio::test]
    async fn an_off_engine_is_reported_before_any_request() {
        let client = MlxClient::new(
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
            Arc::new(|| None),
            "t",
        );
        assert!(!client.available());
        assert_eq!(client.generate(&prompt()).await.expect_err("off"), MLX_OFF);
        assert!(client.unload("m").await.is_ok());
        assert!(client.sysinfo().await.is_none());
    }
}
