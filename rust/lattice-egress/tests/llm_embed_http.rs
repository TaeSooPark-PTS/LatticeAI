use std::time::Duration;

use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use lattice_egress::embed_http::{HttpEmbedder, Protocol};
use lattice_egress::llm_http::{Completion, LlmHttp, Provider, TransportError};
use serde_json::{json, Value};
use tokio::net::TcpListener;

async fn mock(handler: fn(Request) -> Response) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(move |request: Request| async move { handler(request) });
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, task)
}

fn completion() -> Completion<'static> {
    Completion {
        model: "test-model",
        system: "System instruction",
        history: &[],
        user: "Test prompt",
        max_tokens: 30,
        temperature: 0.2,
        image_data: None,
    }
}

#[tokio::test]
async fn all_three_providers_stream_and_use_protocol_specific_authentication() {
    let (origin, server) = mock(|request| {
        let headers = request.headers();
        let data = match request.uri().path() {
            "/v1/chat/completions" => {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer test-key");
                "data: {\"choices\":[{\"delta\":{\"content\":\"hello \"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"한글\"}}]}\n\ndata: [DONE]\n\n"
            }
            "/v1/messages" => {
                assert_eq!(headers["x-api-key"], "test-key");
                assert_eq!(headers["anthropic-version"], "2023-06-01");
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"hello \"}}\n\ndata: {\"type\":\"content_block_delta\",\ndata: \"delta\":{\"text\":\"한글\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n"
            }
            "/v1beta/models/test-model:streamGenerateContent" => {
                assert_eq!(headers["x-goog-api-key"], "test-key");
                assert_eq!(request.uri().query(), Some("alt=sse"));
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hello \"},{\"text\":\"internal\",\"thought\":true}]}}]}\n\ndata: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"한글\"}]},\"finishReason\":\"STOP\"}]}"
            }
            path => panic!("unexpected request {path}"),
        };
        ([(header::CONTENT_TYPE, "text/event-stream")], data).into_response()
    }).await;
    for (provider, version) in [
        (Provider::OpenAi, "v1"),
        (Provider::Anthropic, "v1"),
        (Provider::Gemini, "v1beta"),
    ] {
        let client = LlmHttp::new(provider, &format!("{origin}/{version}"), "test-key").unwrap();
        let mut stream = client.stream(completion()).await.unwrap();
        assert_eq!(stream.next_text().await.unwrap().as_deref(), Some("hello "));
        assert_eq!(stream.next_text().await.unwrap().as_deref(), Some("한글"));
        assert_eq!(stream.next_text().await.unwrap(), None);
    }
    server.abort();
}

#[tokio::test]
async fn provider_errors_do_not_echo_a_secret_or_response_body() {
    let (origin, server) = mock(|_| (StatusCode::BAD_REQUEST, "test-key").into_response()).await;
    let client = LlmHttp::new(Provider::OpenAi, &origin, "test-key").unwrap();
    let error = client.complete(completion()).await.unwrap_err();
    assert_eq!(error, TransportError::Rejected(400));
    assert!(!error.to_string().contains("test-key"));
    server.abort();
}

#[tokio::test]
async fn openai_and_ollama_embeddings_match_vector_input_order() {
    let (origin, server) = mock(|request| {
        let payload: Value = match request.uri().path() {
            "/api/embed" => json!({"embeddings": [[3, 0], [0, 5]]}),
            "/v1/embeddings" => {
                assert_eq!(request.headers()[header::AUTHORIZATION], "Bearer test-key");
                json!({"data": [{"index": 1, "embedding": [0, 5]}, {"index": 0, "embedding": [3, 0]}]})
            }
            path => panic!("unexpected request {path}"),
        };
        axum::Json(payload).into_response()
    }).await;
    for (protocol, url, expected) in [
        (Protocol::Ollama, origin.clone(), "ollama:test-model:2"),
        (
            Protocol::OpenAi,
            format!("{origin}/v1"),
            "openai:test-model:2",
        ),
    ] {
        let adapter = HttpEmbedder::new(
            protocol,
            &url,
            "test-model",
            "test-key",
            Some(2),
            Duration::from_secs(1),
        )
        .unwrap();
        let response = adapter
            .embed(&["first".into(), "second".into()])
            .await
            .unwrap();
        assert_eq!(response.contract.model_id, expected);
        assert_eq!(response.vectors, [vec![1.0, 0.0], vec![0.0, 1.0]]);
    }
    server.abort();
}

#[tokio::test]
async fn unary_completion_decodes_each_provider_response() {
    let (origin, server) = mock(|request| {
        let payload = match request.uri().path() {
            "/chat/completions" => json!({"choices": [{"message": {"content": "answer"}}]}),
            "/messages" => json!({"content": [{"type":"text","text":"answer"}]}),
            "/models/test-model:generateContent" => {
                assert!(request.uri().query().is_none());
                json!({"candidates":[{"content":{"parts":[{"text":"answer"}]}}]})
            }
            path => panic!("unexpected request {path}"),
        };
        axum::Json(payload).into_response()
    })
    .await;
    for provider in [Provider::OpenAi, Provider::Anthropic, Provider::Gemini] {
        let client = LlmHttp::new(provider, &origin, "test-key").unwrap();
        assert_eq!(client.complete(completion()).await.unwrap(), "answer");
    }
    server.abort();
}

async fn check_end(provider: Provider, tail: &str, expect_complete: bool) {
    let first = match provider {
        Provider::Anthropic => json!({"type":"content_block_delta","delta":{"text":"part"}}),
        Provider::Gemini => json!({"candidates":[{"content":{"parts":[{"text":"part"}]}}]}),
        Provider::OpenAi => unreachable!(),
    };
    let data = format!("data: {first}\n\n{tail}");
    let app = Router::new().fallback(move || {
        let data = data.clone();
        async move { ([(header::CONTENT_TYPE, "text/event-stream")], data) }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = LlmHttp::new(provider, &origin, "test-key").unwrap();
    let mut stream = client.stream(completion()).await.unwrap();
    assert_eq!(stream.next_text().await.unwrap().as_deref(), Some("part"));
    let result = stream.next_text().await;
    if expect_complete {
        assert_eq!(result, Ok(None));
    } else {
        assert_eq!(
            result,
            Err(TransportError::InvalidResponse),
            "{provider:?} {tail}"
        );
    }
    server.abort();
}

#[tokio::test]
async fn round_two_anthropic_requires_message_stop() {
    check_end(
        Provider::Anthropic,
        "data: {\"type\":\"message_stop\"}\n\n",
        true,
    )
    .await;
    for tail in [
        "",
        "data: [DONE]\n\n",
        "data: {\"type\":\"content_block_stop\"}\n\n",
    ] {
        check_end(Provider::Anthropic, tail, false).await;
    }
}

#[tokio::test]
async fn round_two_gemini_requires_a_finish_reason() {
    check_end(
        Provider::Gemini,
        "data: {\"candidates\":[{\"finishReason\":\"STOP\"}]}\n\n",
        true,
    )
    .await;
    for tail in [
        "",
        "data: [DONE]\n\n",
        "data: {\"candidates\":[{\"finishReason\":\"  \"}]}\n\n",
    ] {
        check_end(Provider::Gemini, tail, false).await;
    }
}
