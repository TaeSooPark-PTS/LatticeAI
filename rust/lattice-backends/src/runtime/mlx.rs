use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::http::{sse_data, LineBuffer};

pub const WORKER_TOKEN_HEADER: &str = "x-lattice-worker-token";
pub const WORKER_TOKEN_ENV: &str = "LATTICEAI_WORKER_TOKEN";

pub type OriginProbe = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct MlxClient {
    client: reqwest::Client,
    origin: OriginProbe,
    token: Arc<str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MlxPrompt {
    pub model_id: String,
    pub system: String,
    pub message: String,
    pub prefix: Option<String>,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub image_path: Option<String>,
}

impl MlxPrompt {
    fn body(&self) -> Value {
        json!({
            "model_id": self.model_id,
            "system": self.system,
            "message": self.message,
            "prefix": self.prefix,
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
            "stop": self.stop,
            "image_path": self.image_path,
        })
    }
}

pub const MLX_OFF: &str =
    "The MLX engine is off. Turn it on in System → Engines, then load the model again.";

impl MlxClient {
    pub fn new(client: reqwest::Client, origin: OriginProbe, token: impl Into<Arc<str>>) -> Self {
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
    ) -> Result<reqwest::RequestBuilder, String> {
        let origin = (self.origin)().ok_or_else(|| MLX_OFF.to_string())?;
        Ok(self
            .client
            .post(format!("{}{path}", origin.trim_end_matches('/')))
            .header(WORKER_TOKEN_HEADER, self.token.as_ref())
            .timeout(timeout)
            .json(body))
    }

    async fn call(&self, path: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
        let response = self
            .post(path, body, timeout)?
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
        let value = self
            .call("/mlx/generate", &prompt.body(), Duration::from_secs(1800))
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
        mut on_text: impl FnMut(String) -> bool,
    ) -> Result<(), String> {
        let mut response = self
            .post("/mlx/stream", &prompt.body(), Duration::from_secs(1800))?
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
            prefix: None,
            max_tokens: 8,
            temperature: 0.0,
            stop: Vec::new(),
            image_path: None,
        }
    }

    #[tokio::test]
    async fn the_client_speaks_the_worker_contract_with_its_token() {
        let origin = serve().await;
        let probe: OriginProbe = Arc::new(move || Some(origin.clone()));
        let client = MlxClient::new(reqwest::Client::new(), Arc::clone(&probe), "secret");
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
        let wrong = MlxClient::new(reqwest::Client::new(), probe, "wrong");
        assert_eq!(
            wrong.load("m", "/p", None).await.expect_err("token"),
            "bad token"
        );
    }

    #[tokio::test]
    async fn an_off_engine_is_reported_before_any_request() {
        let client = MlxClient::new(reqwest::Client::new(), Arc::new(|| None), "t");
        assert!(!client.available());
        assert_eq!(client.generate(&prompt()).await.expect_err("off"), MLX_OFF);
        assert!(client.unload("m").await.is_ok());
        assert!(client.sysinfo().await.is_none());
    }
}
