use std::sync::Arc;

use lattice_backends::{HttpBackendConfig, LlamaCppBackend, OpenAiCompatBackend};
use lattice_harness::api::ids::{ModelId, ToolCallId};
use lattice_harness::api::model::{
    BackendKind, ChatMessage, Constraint, ContentPart, GenerationRequest, GrammarKind,
    ModelBackend, ModelCapabilityProfile, ModelLocality, PromptCaching, Role, StopReason,
    TokenSink, ToolCall, ToolCallingMode,
};
use lattice_harness::api::HarnessError;
use lattice_harness::strategy::{prepare, JSON_PREFILL, REACT_STOP};
use serde_json::{json, Value};

use crate::support::{
    api_key, dead_base, is_permanent_backend, is_transient_backend, profile, sse, tools, Collect,
    MemorySecrets, Reply, Stub,
};

pub fn base_request() -> GenerationRequest {
    let mut request = GenerationRequest::new(
        ModelId::new("stub-model"),
        vec![
            ChatMessage::text(Role::System, "You are terse."),
            ChatMessage::text(Role::User, "Read notes.md"),
        ],
    );
    request.timeout_ms = 5_000;
    request
}

pub fn moded(mode: ToolCallingMode, profile: &ModelCapabilityProfile) -> GenerationRequest {
    prepare(mode, profile, base_request(), &tools())
}

fn chat(content: Value, tool_calls: Option<Value>, finish: &str) -> Reply {
    let mut message = json!({"role": "assistant", "content": content});
    if let Some(calls) = tool_calls {
        message["tool_calls"] = calls;
    }
    Reply::json(json!({
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 40, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 32}},
    }))
}

fn openai(base: &str, profile: ModelCapabilityProfile) -> OpenAiCompatBackend {
    OpenAiCompatBackend::new(HttpBackendConfig::new(base, profile)).expect("backend")
}

#[tokio::test]
async fn openai_request_shape_for_all_four_modes() {
    let calls = json!([{"id": "call_a", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\": \"notes.md\"}"}}]);
    let stub = Stub::scripted(vec![
        chat(Value::Null, Some(calls), "tool_calls"),
        chat(
            json!("{\"thoughts\":\"\",\"calls\":[],\"final\":\"ok\"}"),
            None,
            "stop",
        ),
        chat(
            json!("x\", \"calls\": [], \"final\": \"done\"}"),
            None,
            "stop",
        ),
        chat(json!("Thought: done\nFinal Answer: ok"), None, "stop"),
    ])
    .await;
    let profile = profile(BackendKind::OpenAiCompatible, ModelLocality::Local);
    let backend = openai(&stub.base, profile.clone());

    let native = backend
        .generate(moded(ToolCallingMode::NativeTools, &profile), None)
        .await
        .expect("native");
    let body = stub.last().body;
    assert_eq!(stub.last().path, "/v1/chat/completions");
    assert_eq!(body["model"], "stub-model");
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    assert_eq!(native.stop_reason, StopReason::ToolUse);
    assert_eq!(native.tool_calls[0].arguments, json!({"path": "notes.md"}));
    assert_eq!(native.tool_calls[0].id.as_str(), "call_a");
    assert_eq!(native.usage.cache_read, 32);
    assert_eq!(native.usage.cache_write, 0);

    backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect("constrained");
    let body = stub.last().body;
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["required"][0],
        "thoughts"
    );
    assert!(body.get("tools").is_none());

    let repaired = backend
        .generate(moded(ToolCallingMode::JsonRepair, &profile), None)
        .await
        .expect("repair");
    let body = stub.last().body;
    let last = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .cloned()
        .expect("message");
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["content"], JSON_PREFILL);
    assert!(repaired.text.starts_with(JSON_PREFILL));
    assert_eq!(
        repaired.text,
        format!("{JSON_PREFILL}x\", \"calls\": [], \"final\": \"done\"}}")
    );

    backend
        .generate(moded(ToolCallingMode::ReAct, &profile), None)
        .await
        .expect("react");
    let body = stub.last().body;
    assert!(body["stop"]
        .as_array()
        .expect("stop")
        .iter()
        .any(|stop| stop == REACT_STOP));
    assert!(body.get("tools").is_none());
    assert!(body.get("response_format").is_none());
}

#[tokio::test]
async fn openai_errors_are_classified_truthfully() {
    let stub = Stub::scripted(vec![
        Reply::status(429, json!({"error": "slow down"})),
        Reply::status(503, json!({"error": "warming"})),
        Reply::status(401, json!({"error": "bad key"})),
        Reply::status(404, json!({"error": "no model"})),
        Reply::json(json!({})).delayed(800),
    ])
    .await;
    let backend = openai(
        &stub.base,
        profile(BackendKind::OpenAiCompatible, ModelLocality::Local),
    );
    for expect_transient in [true, true, false, false] {
        let error = backend
            .generate(base_request(), None)
            .await
            .expect_err("error");
        if expect_transient {
            assert!(is_transient_backend(&error), "{error:?}");
        } else {
            assert!(is_permanent_backend(&error), "{error:?}");
        }
    }
    let mut request = base_request();
    request.timeout_ms = 100;
    let error = backend.generate(request, None).await.expect_err("timeout");
    assert!(
        matches!(error, HarnessError::Timeout { millis: 100, .. }),
        "{error:?}"
    );

    let dead = openai(
        &dead_base().await,
        profile(BackendKind::OpenAiCompatible, ModelLocality::Local),
    );
    let error = dead
        .generate(base_request(), None)
        .await
        .expect_err("connect");
    assert!(is_transient_backend(&error), "{error:?}");
}

#[tokio::test]
async fn openai_constraints_never_silently_disappear() {
    let stub = Stub::scripted(vec![Reply::status(
        400,
        json!({"error": {"message": "response_format json_schema is not supported by this server"}}),
    )])
    .await;
    let profile = profile(BackendKind::OpenAiCompatible, ModelLocality::Local);
    let backend = openai(&stub.base, profile.clone());
    let error = backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect_err("rejected");
    assert!(
        matches!(error, HarnessError::Unsupported { .. }),
        "{error:?}"
    );

    let mut request = base_request();
    request.constraint = Constraint::Gbnf {
        grammar: "root ::= \"a\"".to_string(),
    };
    let error = backend.generate(request, None).await.expect_err("gbnf");
    assert!(
        matches!(error, HarnessError::Unsupported { .. }),
        "{error:?}"
    );
    assert_eq!(stub.requests().len(), 1);
}

#[tokio::test]
async fn openai_streams_text_and_tool_call_fragments() {
    let body = sse(&[
        json!({"choices": [{"delta": {"content": "Hel"}}]}),
        json!({"choices": [{"delta": {"content": "lo"}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c9", "function": {"name": "read_file", "arguments": "{\"pa"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "th\": \"a\"}"}}]}, "finish_reason": "tool_calls"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": 11, "completion_tokens": 3}}),
    ]);
    let stub = Stub::scripted(vec![Reply::raw(200, "text/event-stream", body)]).await;
    let backend = openai(
        &stub.base,
        profile(BackendKind::OpenAiCompatible, ModelLocality::Local),
    );
    let sink = Arc::new(Collect::default());
    let response = backend
        .generate(base_request(), Some(sink.clone() as Arc<dyn TokenSink>))
        .await
        .expect("stream");
    assert_eq!(stub.last().body["stream"], true);
    assert_eq!(response.text, "Hello");
    assert_eq!(*sink.0.lock().expect("sink"), "Hello");
    assert_eq!(response.tool_calls[0].arguments, json!({"path": "a"}));
    assert_eq!(response.usage.input, 11);
    assert_eq!(response.usage.cache_read, 0);
}

#[tokio::test]
async fn openai_bad_tool_arguments_are_model_output_errors() {
    let calls = json!([{"id": "c", "type": "function", "function": {"name": "read_file", "arguments": "{not json"}}]);
    let stub = Stub::scripted(vec![chat(Value::Null, Some(calls), "tool_calls")]).await;
    let backend = openai(
        &stub.base,
        profile(BackendKind::OpenAiCompatible, ModelLocality::Local),
    );
    let error = backend
        .generate(base_request(), None)
        .await
        .expect_err("bad args");
    assert!(
        matches!(error, HarnessError::ModelOutput { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn openai_keys_come_from_the_secret_store_and_breakpoints_mark_cache_control() {
    let stub = Stub::scripted(vec![chat(json!("ok"), None, "stop")]).await;
    let mut profile = profile(BackendKind::OpenAiCompatible, ModelLocality::Cloud);
    profile.prompt_caching = PromptCaching::ExplicitBreakpoints { max_breakpoints: 1 };
    let secrets = Arc::new(MemorySecrets::default());
    let config = HttpBackendConfig::new(&stub.base, profile).with_api_key(api_key(secrets.clone()));
    let backend = OpenAiCompatBackend::new(config).expect("backend");
    let mut request = base_request();
    request.messages[0].cache_breakpoint = true;
    backend.generate(request, None).await.expect("ok");
    let captured = stub.last();
    assert_eq!(
        captured.headers.get("authorization").map(String::as_str),
        Some("Bearer key-for-acct")
    );
    assert_eq!(
        captured.body["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(
        secrets.requesters.lock().expect("requesters").as_slice(),
        &[lattice_harness::api::security::ProcessRole::ModelBackend]
    );
    assert!(backend.unload().await.is_ok());
}

#[tokio::test]
async fn tool_parts_render_as_text_when_the_profile_has_no_tool_role() {
    let stub = Stub::scripted(vec![chat(json!("ok"), None, "stop")]).await;
    let mut profile = profile(BackendKind::OpenAiCompatible, ModelLocality::Local);
    profile.tool_role = false;
    let backend = openai(&stub.base, profile);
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
        "file body",
        false,
    ));
    request
        .messages
        .push(ChatMessage::text(Role::User, "and now?"));
    backend.generate(request, None).await.expect("ok");
    let messages = stub.last().body["messages"]
        .as_array()
        .cloned()
        .expect("messages");
    assert_eq!(messages.len(), 4);
    assert!(messages.iter().all(|message| message["role"] != "tool"));
    assert!(messages[2]["content"]
        .as_str()
        .expect("text")
        .starts_with("Action: read_file"));
    assert_eq!(messages[3]["role"], "user");
    assert!(messages[3]["content"]
        .as_str()
        .expect("text")
        .starts_with("Observation: file body"));
}

fn llama_profile() -> ModelCapabilityProfile {
    let mut profile = profile(BackendKind::LlamaCpp, ModelLocality::Local);
    profile.grammars = vec![GrammarKind::Gbnf];
    profile.prompt_caching = PromptCaching::KvPrefix;
    profile
}

fn llama_chat(text: &str) -> Reply {
    Reply::json(json!({
        "choices": [{"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 50, "completion_tokens": 5},
        "timings": {"cache_n": 44},
    }))
}

#[tokio::test]
async fn llamacpp_request_shape_for_all_four_modes_with_kv_slots() {
    let stub = Stub::scripted(vec![
        llama_chat(""),
        llama_chat("{\"thoughts\":\"\",\"calls\":[],\"final\":\"ok\"}"),
        llama_chat("y\"}"),
        llama_chat("Final Answer: ok"),
    ])
    .await;
    let profile = llama_profile();
    let backend = LlamaCppBackend::new(HttpBackendConfig::new(&stub.base, profile.clone()), 2)
        .expect("backend");

    let mut native = moded(ToolCallingMode::NativeTools, &profile);
    native.cache_key = "prefix-a".to_string();
    let response = backend.generate(native, None).await.expect("native");
    let body = stub.last().body;
    assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    assert_eq!(body["cache_prompt"], true);
    assert_eq!(body["id_slot"], 0);
    assert_eq!(response.usage.cache_read, 44);

    let mut constrained = moded(ToolCallingMode::ConstrainedDecoding, &profile);
    constrained.cache_key = "prefix-b".to_string();
    backend
        .generate(constrained, None)
        .await
        .expect("constrained");
    let body = stub.last().body;
    assert!(body["grammar"]
        .as_str()
        .expect("grammar")
        .starts_with("root ::="));
    assert_eq!(body["id_slot"], 1);

    let mut repair = moded(ToolCallingMode::JsonRepair, &profile);
    repair.cache_key = "prefix-a".to_string();
    let response = backend.generate(repair, None).await.expect("repair");
    assert_eq!(stub.last().body["id_slot"], 0);
    assert!(response.text.starts_with(JSON_PREFILL));

    backend
        .generate(moded(ToolCallingMode::ReAct, &profile), None)
        .await
        .expect("react");
    let body = stub.last().body;
    assert!(body["stop"]
        .as_array()
        .expect("stop")
        .iter()
        .any(|stop| stop == REACT_STOP));
    assert!(body.get("id_slot").is_none());
}

#[tokio::test]
async fn llamacpp_rejected_grammar_is_unsupported_and_errors_classify() {
    let stub = Stub::scripted(vec![
        Reply::status(
            400,
            json!({"error": {"message": "failed to parse grammar"}}),
        ),
        Reply::status(500, json!({"error": "boom"})),
        Reply::status(404, json!({"error": "missing"})),
    ])
    .await;
    let profile = llama_profile();
    let backend = LlamaCppBackend::new(HttpBackendConfig::new(&stub.base, profile.clone()), 1)
        .expect("backend");
    let error = backend
        .generate(moded(ToolCallingMode::ConstrainedDecoding, &profile), None)
        .await
        .expect_err("grammar");
    assert!(
        matches!(error, HarnessError::Unsupported { .. }),
        "{error:?}"
    );
    assert!(is_transient_backend(
        &backend
            .generate(base_request(), None)
            .await
            .expect_err("500")
    ));
    assert!(is_permanent_backend(
        &backend
            .generate(base_request(), None)
            .await
            .expect_err("404")
    ));
    let mut regex = base_request();
    regex.constraint = Constraint::Regex {
        pattern: "a+".to_string(),
    };
    let error = backend.generate(regex, None).await.expect_err("regex");
    assert!(matches!(error, HarnessError::Unsupported { .. }));
}

#[tokio::test]
async fn llamacpp_prewarm_health_and_unload_use_the_server_endpoints() {
    let stub = Stub::with_handler(|captured| match captured.path.as_str() {
        "/health" => Reply::status(503, json!({"error": {"message": "Loading model"}})),
        "/v1/chat/completions" => llama_chat("."),
        _ => Reply::json(json!({"id_slot": 0, "n_erased": 10})),
    })
    .await;
    let backend = LlamaCppBackend::new(HttpBackendConfig::new(&stub.base, llama_profile()), 1)
        .expect("backend");
    let report = backend
        .prewarm(
            vec![ChatMessage::text(Role::System, "stable")],
            "k".to_string(),
        )
        .await
        .expect("prewarm");
    assert_eq!(report.cached_tokens, 50);
    assert_eq!(stub.last().body["id_slot"], 0);
    assert_eq!(stub.last().body["max_tokens"], 1);
    let health = backend.health().await.expect("health");
    assert!(!health.loaded);
    backend.unload().await.expect("unload");
    assert_eq!(stub.last().path, "/slots/0?action=erase");
    assert_eq!(stub.last().method, "POST");
    assert!(backend.slots().assigned().is_empty());
}

struct CountingRelease {
    calls: std::sync::atomic::AtomicU32,
    owned: bool,
}

impl lattice_backends::llamacpp::ServerRelease for CountingRelease {
    fn release(
        &self,
    ) -> lattice_harness_api::BoxFuture<'_, lattice_harness_api::HarnessResult<bool>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let owned = self.owned;
        Box::pin(async move { Ok(owned) })
    }
}

#[tokio::test]
async fn llamacpp_unload_releases_the_server_process_not_just_kv_slots() {
    let stub = Stub::with_handler(|captured| match captured.path.as_str() {
        "/v1/chat/completions" => llama_chat("."),
        _ => Reply::status(503, json!({"error": "server going away"})),
    })
    .await;
    let release = std::sync::Arc::new(CountingRelease {
        calls: std::sync::atomic::AtomicU32::new(0),
        owned: true,
    });
    let backend = LlamaCppBackend::new(HttpBackendConfig::new(&stub.base, llama_profile()), 1)
        .expect("backend")
        .with_server_release(release.clone());
    backend
        .prewarm(
            vec![ChatMessage::text(Role::System, "stable")],
            "k".to_string(),
        )
        .await
        .expect("prewarm");
    backend
        .unload()
        .await
        .expect("unload releases even when slots fail");
    assert_eq!(release.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(backend.process_released());
    assert!(backend.slots().assigned().is_empty());

    let foreign = std::sync::Arc::new(CountingRelease {
        calls: std::sync::atomic::AtomicU32::new(0),
        owned: false,
    });
    let external = LlamaCppBackend::new(HttpBackendConfig::new(&stub.base, llama_profile()), 1)
        .expect("backend")
        .with_server_release(foreign);
    external
        .prewarm(
            vec![ChatMessage::text(Role::System, "stable")],
            "k".to_string(),
        )
        .await
        .expect("prewarm");
    assert!(external.unload().await.is_err());
    assert!(!external.process_released());
}
