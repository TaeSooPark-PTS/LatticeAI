use std::sync::Arc;

use lattice_backends::{AnthropicBackend, HttpBackendConfig, OllamaBackend};
use lattice_harness::api::ids::ToolCallId;
use lattice_harness::api::model::{
    BackendKind, ChatMessage, Constraint, ContentPart, ModelBackend, ModelLocality, PromptCaching,
    Role, StopReason, TokenSink, ToolCall, ToolCallingMode,
};
use lattice_harness::api::HarnessError;
use lattice_harness::strategy::{JSON_PREFILL, REACT_STOP};
use serde_json::{json, Value};

use crate::openai::{base_request, moded};
use crate::support::{
    api_key, dead_base, is_permanent_backend, is_transient_backend, ndjson, profile, Collect,
    MemorySecrets, Reply, Stub,
};

fn ollama_reply(content: &str, tool_calls: Option<Value>) -> Reply {
    let mut message = json!({"role": "assistant", "content": content});
    if let Some(calls) = tool_calls {
        message["tool_calls"] = calls;
    }
    Reply::json(json!({
        "model": "stub-model", "message": message, "done": true, "done_reason": "stop",
        "prompt_eval_count": 30, "eval_count": 6,
    }))
}

fn ollama(base: &str) -> OllamaBackend {
    let mut profile = profile(BackendKind::Ollama, ModelLocality::Local);
    profile.prompt_caching = PromptCaching::KvPrefix;
    OllamaBackend::new(HttpBackendConfig::new(base, profile), "30m").expect("backend")
}

#[tokio::test]
async fn ollama_sends_the_planned_context_as_num_ctx() {
    let stub = Stub::scripted(vec![ollama_reply("ok", None)]).await;
    let mut profile = profile(BackendKind::Ollama, ModelLocality::Local);
    profile.prompt_caching = PromptCaching::KvPrefix;
    let backend = OllamaBackend::new(
        HttpBackendConfig::new(&stub.base, profile).with_context_tokens(16_384),
        "30m",
    )
    .expect("backend");
    backend
        .generate(base_request(), None)
        .await
        .expect("generate");
    assert_eq!(stub.last().body["options"]["num_ctx"], 16_384);
    let zero = HttpBackendConfig::new(&stub.base, backend.profile()).with_context_tokens(0);
    assert_eq!(zero.context_tokens, None);
}

#[tokio::test]
async fn ollama_request_shape_for_all_four_modes() {
    let calls = json!([{"function": {"name": "read_file", "arguments": {"path": "notes.md"}}}]);
    let stub = Stub::scripted(vec![
        ollama_reply("", Some(calls)),
        ollama_reply("{\"thoughts\":\"\",\"calls\":[],\"final\":\"ok\"}", None),
        ollama_reply("z\"}", None),
        ollama_reply("Final Answer: ok", None),
    ])
    .await;
    let backend = ollama(&stub.base);
    let profile = backend.profile();

    let native = backend
        .generate(moded(ToolCallingMode::NativeTools, &profile), None)
        .await
        .expect("native");
    let captured = stub.last();
    assert_eq!(captured.path, "/api/chat");
    assert_eq!(captured.body["tools"][0]["function"]["name"], "read_file");
    assert_eq!(captured.body["keep_alive"], "30m");
    assert_eq!(captured.body["stream"], false);
    assert!(captured.body["options"].get("num_ctx").is_none());
    assert_eq!(native.tool_calls[0].arguments, json!({"path": "notes.md"}));
    assert_eq!(native.stop_reason, StopReason::ToolUse);
    assert_eq!(native.usage.input, 30);
    assert_eq!(native.usage.cache_read, 0);

    backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect("constrained");
    assert_eq!(stub.last().body["format"]["required"][0], "thoughts");

    let repaired = backend
        .generate(moded(ToolCallingMode::JsonRepair, &profile), None)
        .await
        .expect("repair");
    let body = stub.last().body;
    let last = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .cloned()
        .expect("last");
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["content"], JSON_PREFILL);
    assert!(repaired.text.starts_with(JSON_PREFILL));

    backend
        .generate(moded(ToolCallingMode::ReAct, &profile), None)
        .await
        .expect("react");
    let body = stub.last().body;
    assert!(body["options"]["stop"]
        .as_array()
        .expect("stop")
        .iter()
        .any(|stop| stop == REACT_STOP));
    assert!(body.get("format").is_none());
}

#[tokio::test]
async fn ollama_streams_ndjson_and_names_tool_results() {
    let body = ndjson(&[
        json!({"message": {"role": "assistant", "content": "Hi "}, "done": false}),
        json!({"message": {"role": "assistant", "content": "there", "tool_calls": [{"function": {"name": "read_file", "arguments": {"path": "b"}}}]}, "done": false}),
        json!({"message": {"role": "assistant", "content": ""}, "done": true, "done_reason": "stop", "prompt_eval_count": 9, "eval_count": 2}),
    ]);
    let stub = Stub::scripted(vec![Reply::raw(200, "application/x-ndjson", body)]).await;
    let backend = ollama(&stub.base);
    let mut request = base_request();
    request.messages.push(ChatMessage {
        role: Role::Assistant,
        parts: vec![ContentPart::ToolCall {
            call: ToolCall {
                id: ToolCallId::new("c1"),
                name: "read_file".to_string(),
                arguments: json!({"path": "a"}),
            },
        }],
        cache_breakpoint: false,
        name: None,
    });
    request.messages.push(ChatMessage::tool_result(
        ToolCallId::new("c1"),
        "body",
        false,
    ));
    let sink = Arc::new(Collect::default());
    let response = backend
        .generate(request, Some(sink.clone() as Arc<dyn TokenSink>))
        .await
        .expect("stream");
    assert_eq!(response.text, "Hi there");
    assert_eq!(*sink.0.lock().expect("sink"), "Hi there");
    assert_eq!(response.tool_calls[0].arguments, json!({"path": "b"}));
    assert_eq!(response.usage.input, 9);
    let messages = stub.last().body["messages"]
        .as_array()
        .cloned()
        .expect("messages");
    assert_eq!(
        messages[2]["tool_calls"][0]["function"]["arguments"],
        json!({"path": "a"})
    );
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_name"], "read_file");
}

#[tokio::test]
async fn ollama_constraints_errors_health_and_unload() {
    let stub = Stub::with_handler(|captured| match captured.path.as_str() {
        "/api/ps" => Reply::json(json!({"models": [{"name": "stub-model", "size": 5_368_709_120u64, "size_vram": 4_294_967_296u64}]})),
        "/api/generate" => Reply::json(json!({"done": true, "done_reason": "unload"})),
        _ => match captured.body["options"]["seed"].as_u64() {
            Some(1) => Reply::status(400, json!({"error": "invalid format: schema could not be compiled"})),
            Some(2) => Reply::status(429, json!({"error": "busy"})),
            Some(3) => Reply::status(502, json!({"error": "bad gateway"})),
            _ => Reply::status(404, json!({"error": "model not found"})),
        },
    })
    .await;
    let backend = ollama(&stub.base);
    let profile = backend.profile();
    let mut rejected = moded(ToolCallingMode::ConstrainedDecoding, &profile);
    rejected.sampling.seed = Some(1);
    let error = backend.generate(rejected, None).await.expect_err("format");
    assert!(
        matches!(error, HarnessError::Unsupported { .. }),
        "{error:?}"
    );
    for (seed, transient) in [(2u64, true), (3, true), (4, false)] {
        let mut request = base_request();
        request.sampling.seed = Some(seed);
        let error = backend.generate(request, None).await.expect_err("error");
        assert_eq!(is_transient_backend(&error), transient, "{error:?}");
        assert_eq!(is_permanent_backend(&error), !transient, "{error:?}");
    }
    let count = stub.requests().len();
    let mut gbnf = base_request();
    gbnf.constraint = Constraint::Gbnf {
        grammar: "root ::= \"a\"".to_string(),
    };
    assert!(matches!(
        backend.generate(gbnf, None).await,
        Err(HarnessError::Unsupported { .. })
    ));
    assert_eq!(stub.requests().len(), count);

    let health = backend.health().await.expect("health");
    assert!(health.loaded);
    assert_eq!(health.resident_memory_mb, 4096);
    backend.unload().await.expect("unload");
    let last = stub.last();
    assert_eq!(last.path, "/api/generate");
    assert_eq!(last.body["keep_alive"], 0);

    let dead = ollama(&dead_base().await);
    assert!(is_transient_backend(
        &dead.generate(base_request(), None).await.expect_err("dead")
    ));
}

fn anthropic_message(content: Value, stop: &str) -> Reply {
    Reply::json(json!({
        "id": "msg_1", "type": "message", "role": "assistant", "content": content,
        "stop_reason": stop,
        "usage": {"input_tokens": 120, "output_tokens": 9, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20},
    }))
}

fn anthropic(base: &str, store: Arc<MemorySecrets>) -> AnthropicBackend {
    let mut profile = profile(BackendKind::Anthropic, ModelLocality::Cloud);
    profile.prompt_caching = PromptCaching::ExplicitBreakpoints { max_breakpoints: 4 };
    AnthropicBackend::new(HttpBackendConfig::new(base, profile).with_api_key(api_key(store)))
        .expect("backend")
}

#[tokio::test]
async fn anthropic_request_shape_for_all_four_modes() {
    let stub = Stub::scripted(vec![
        anthropic_message(json!([{"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "n"}}]), "tool_use"),
        anthropic_message(json!([{"type": "text", "text": "{\"thoughts\":\"\",\"calls\":[],\"final\":\"ok\"}"}]), "end_turn"),
        anthropic_message(json!([{"type": "text", "text": "q\"}"}]), "end_turn"),
        anthropic_message(json!([{"type": "text", "text": "Final Answer: ok"}]), "stop_sequence"),
    ])
    .await;
    let backend = anthropic(&stub.base, Arc::new(MemorySecrets::default()));
    let profile = backend.profile();

    let mut native = moded(ToolCallingMode::NativeTools, &profile);
    native.messages[0].cache_breakpoint = true;
    let response = backend.generate(native, None).await.expect("native");
    let captured = stub.last();
    assert_eq!(captured.path, "/v1/messages");
    assert_eq!(
        captured.headers.get("x-api-key").map(String::as_str),
        Some("key-for-acct")
    );
    assert_eq!(
        captured
            .headers
            .get("anthropic-version")
            .map(String::as_str),
        Some("2023-06-01")
    );
    assert_eq!(captured.body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(
        captured.body["system"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(captured.body["messages"][0]["role"], "user");
    assert_eq!(response.tool_calls[0].id.as_str(), "toolu_1");
    assert_eq!(response.usage.cache_read, 100);
    assert_eq!(response.usage.cache_write, 20);

    backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect("constrained");
    let body = stub.last().body;
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");

    let repaired = backend
        .generate(moded(ToolCallingMode::JsonRepair, &profile), None)
        .await
        .expect("repair");
    let body = stub.last().body;
    let last = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .cloned()
        .expect("last");
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["content"][0]["text"], JSON_PREFILL);
    assert!(repaired.text.starts_with(JSON_PREFILL));

    let react = backend
        .generate(moded(ToolCallingMode::ReAct, &profile), None)
        .await
        .expect("react");
    let body = stub.last().body;
    assert!(body["stop_sequences"]
        .as_array()
        .expect("stop")
        .iter()
        .any(|stop| stop == REACT_STOP));
    assert_eq!(react.stop_reason, StopReason::StopSequence);
}

#[tokio::test]
async fn anthropic_streams_tool_input_and_classifies_errors() {
    let events = [
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 15, "cache_read_input_tokens": 4}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Reading"}}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_9", "name": "read_file"}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":"}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": " \"x\"}"}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 12}}),
        json!({"type": "message_stop"}),
    ];
    let mut stream = String::new();
    for event in &events {
        stream.push_str(&format!(
            "event: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap_or("")
        ));
    }
    let stub = Stub::scripted(vec![
        Reply::raw(200, "text/event-stream", stream),
        Reply::status(529, json!({"type": "error", "error": {"type": "overloaded_error"}})),
        Reply::status(400, json!({"type": "error", "error": {"type": "invalid_request_error", "message": "messages: bad"}})),
        Reply::status(400, json!({"type": "error", "error": {"type": "invalid_request_error", "message": "output_config.format: not supported for this model"}})),
    ])
    .await;
    let backend = anthropic(&stub.base, Arc::new(MemorySecrets::default()));
    let sink = Arc::new(Collect::default());
    let response = backend
        .generate(base_request(), Some(sink.clone() as Arc<dyn TokenSink>))
        .await
        .expect("stream");
    assert_eq!(response.text, "Reading");
    assert_eq!(*sink.0.lock().expect("sink"), "Reading");
    assert_eq!(response.tool_calls[0].arguments, json!({"path": "x"}));
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input, 15);
    assert_eq!(response.usage.output, 12);
    assert_eq!(response.usage.cache_read, 4);
    assert!(is_transient_backend(
        &backend
            .generate(base_request(), None)
            .await
            .expect_err("529")
    ));
    assert!(is_permanent_backend(
        &backend
            .generate(base_request(), None)
            .await
            .expect_err("400")
    ));
    let profile = backend.profile();
    let error = backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect_err("constraint");
    assert!(
        matches!(error, HarnessError::Unsupported { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn anthropic_requires_a_key_reference_and_never_sends_prefill_with_trailing_space() {
    let profile = profile(BackendKind::Anthropic, ModelLocality::Cloud);
    let error = AnthropicBackend::new(HttpBackendConfig::new("http://127.0.0.1:9", profile))
        .err()
        .expect("no key");
    assert!(matches!(error, HarnessError::InvalidInput { .. }));
    let stub = Stub::scripted(Vec::new()).await;
    let backend = anthropic(&stub.base, Arc::new(MemorySecrets::default()));
    let mut request = base_request();
    request.prefill = "{ ".to_string();
    assert!(matches!(
        backend.generate(request, None).await,
        Err(HarnessError::InvalidInput { .. })
    ));
    assert!(stub.requests().is_empty());
}
