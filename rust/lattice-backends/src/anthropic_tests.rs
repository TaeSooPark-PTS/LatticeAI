use super::*;
use std::collections::{BTreeMap, VecDeque};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{BackendKind, ModelLocality, ModelTier, ToolSpec};
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};

struct CaptureSink(Mutex<String>);

impl TokenSink for CaptureSink {
    fn on_text(&self, delta: &str) {
        self.0.lock().expect("sink").push_str(delta);
    }
}

struct StubSecrets;

impl SecretStore for StubSecrets {
    fn get<'a>(
        &'a self,
        _requester: ProcessRole,
        _secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async { Ok(SecretValue::new("sk-ant-test".to_string())) })
    }

    fn put<'a>(
        &'a self,
        _requester: ProcessRole,
        _secret: &'a SecretRef,
        _value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Err(HarnessError::unsupported("read-only")) })
    }

    fn delete<'a>(
        &'a self,
        _requester: ProcessRole,
        _secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Err(HarnessError::unsupported("read-only")) })
    }
}

#[derive(Clone)]
struct RecordedRequest {
    headers: BTreeMap<String, String>,
    body: Value,
    raw_body: String,
}

#[derive(Clone)]
struct StubReply {
    content_type: &'static str,
    body: Vec<u8>,
}

impl StubReply {
    fn json(value: Value) -> Self {
        Self {
            content_type: "application/json",
            body: value.to_string().into_bytes(),
        }
    }

    fn sse(events: &[Value]) -> Self {
        let mut out = String::new();
        for event in events {
            let kind = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("message");
            out.push_str(&format!("event: {kind}\ndata: {event}\n\n"));
        }
        Self {
            content_type: "text/event-stream",
            body: out.into_bytes(),
        }
    }
}

#[derive(Clone)]
struct StubState {
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    replies: Arc<Mutex<VecDeque<StubReply>>>,
}

struct LocalStub {
    base: String,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl LocalStub {
    async fn scripted(replies: Vec<StubReply>) -> Self {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let state = StubState {
            recorded: recorded.clone(),
            replies: Arc::new(Mutex::new(VecDeque::from(replies))),
        };
        let router = Router::new().fallback(handle_stub).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            base: format!("http://{addr}"),
            recorded,
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.recorded.lock().expect("recorded").clone()
    }
}

async fn handle_stub(State(state): State<StubState>, headers: HeaderMap, body: Bytes) -> Response {
    let header_map = headers
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or("").to_string()))
        .collect();
    state
        .recorded
        .lock()
        .expect("recorded")
        .push(RecordedRequest {
            headers: header_map,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            raw_body: String::from_utf8_lossy(&body).into_owned(),
        });
    let reply = state
        .replies
        .lock()
        .expect("replies")
        .pop_front()
        .unwrap_or_else(|| StubReply::json(json!({"error": "exhausted"})));
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, reply.content_type)],
        reply.body,
    )
        .into_response()
}

fn test_profile() -> ModelCapabilityProfile {
    ModelCapabilityProfile {
        model_id: ModelId::new("claude-opus-4.7"),
        backend: BackendKind::Anthropic,
        tier: ModelTier::Frontier,
        locality: ModelLocality::Cloud,
        context_window: 200_000,
        max_output_tokens: 16_384,
        native_tool_calling: true,
        parallel_tool_calls: true,
        grammars: vec![GrammarKind::JsonSchema],
        json_mode: true,
        vision: true,
        supports_prefill: true,
        tool_role: true,
        prompt_caching: PromptCaching::ExplicitBreakpoints { max_breakpoints: 4 },
        measured_json_reliability: 0.99,
        resident_memory_mb: 0,
        tokens_per_second: 50.0,
        cost_per_mtok_in: 15.0,
        cost_per_mtok_out: 75.0,
        image_caption: false,
        image_generation: false,
    }
}

fn test_backend(base: &str) -> AnthropicBackend {
    let api_key = ApiKey::new(
        Arc::new(StubSecrets),
        SecretRef {
            service: "anthropic".to_string(),
            account: "default".to_string(),
        },
    );
    AnthropicBackend::new(HttpBackendConfig::new(base, test_profile()).with_api_key(api_key))
        .expect("backend")
}

fn sample_request() -> GenerationRequest {
    let mut system = ChatMessage::text(Role::System, "You generate thorough Rust modules.");
    system.cache_breakpoint = true;
    GenerationRequest::new(
        ModelId::new("claude-opus-4.7"),
        vec![
            system,
            ChatMessage::text(Role::User, "Write a long report."),
        ],
    )
}

#[test]
fn stop_reason_distinguishes_pause_turn_and_server_timeout() {
    assert_eq!(stop_reason(Some("pause_turn")), StopReason::PauseTurn);
    assert_eq!(
        stop_reason(Some("server_timeout")),
        StopReason::ServerTimeout
    );
    assert_eq!(stop_reason(Some("end_turn")), StopReason::EndTurn);
    assert_eq!(stop_reason(Some("refusal")), StopReason::Error);
}

#[test]
fn stream_state_filters_incomplete_events_and_captures_resumption() {
    let capture = Arc::new(CaptureSink(Mutex::new(String::new())));
    let sink: Arc<dyn TokenSink> = capture.clone();
    let mut state = StreamState::default();
    assert!(state.feed(
        &json!({
            "type": "content_block_delta",
            "incomplete": true,
            "delta": {"type": "text_delta", "text": "discard-me"}
        }),
        Some(&sink)
    ));
    assert!(state.feed(
        &json!({
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": "partial-drop", "incomplete": true}
        }),
        Some(&sink)
    ));
    assert!(state.feed(
        &json!({
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": "kept"}
        }),
        Some(&sink)
    ));
    assert!(state.feed(
        &json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": "server_timeout",
                "stop_details": {"resumption": {"type": "available", "token": "res_tok_123"}}
            },
            "usage": {"output_tokens": 5}
        }),
        Some(&sink)
    ));
    assert_eq!(state.resumption, Some("res_tok_123".to_string()));
    assert_eq!(*capture.0.lock().expect("capture"), "kept");
    let outcome = state.finish().expect("finish");
    assert_eq!(outcome.text, "kept");
    assert_eq!(outcome.stop_reason, StopReason::ServerTimeout);
}

#[test]
fn resumption_cannot_be_combined_with_output_config() {
    let mut with_output_config = Map::new();
    with_output_config.insert(
        "output_config".into(),
        json!({"format": {"type": "json_schema", "schema": {"type": "object"}}}),
    );
    let err = apply_resumption(&mut with_output_config, true, Some("res_tok_1"))
        .expect_err("must reject resumption + output_config");
    assert!(err.to_string().contains("output_config"));
    assert!(with_output_config.get("resumption").is_none());

    let mut plain_initial = Map::new();
    apply_resumption(&mut plain_initial, true, None).expect("initial resumption alone allowed");
    assert_eq!(
        plain_initial.get("resumption"),
        Some(&json!({"type": "enabled"}))
    );
    assert!(plain_initial.get("output_config").is_none());

    let mut plain_resume = Map::new();
    apply_resumption(&mut plain_resume, true, Some("res_tok_1"))
        .expect("resume token alone allowed");
    assert_eq!(
        plain_resume.get("resumption"),
        Some(&json!({"type": "enabled", "token": "res_tok_1"}))
    );
}

#[tokio::test]
async fn default_and_normal_chat_send_no_resumption_header_even_when_configured() {
    let stub = LocalStub::scripted(vec![
        StubReply::json(json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": "short reply"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "res_should_ignore"}},
            "usage": {"input_tokens": 100, "output_tokens": 20, "cache_read_input_tokens": 40}
        })),
        StubReply::json(json!({
            "id": "msg_2",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": "normal chat reply"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "res_should_ignore_2"}},
            "usage": {"input_tokens": 80, "output_tokens": 15, "cache_read_input_tokens": 10}
        })),
        StubReply::json(json!({
            "id": "msg_3",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "text", "text": "opt-in off reply"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 50, "output_tokens": 10}
        })),
    ])
    .await;

    let default_backend = test_backend(&stub.base);
    assert!(!default_backend.resumption_config().enabled);
    assert!(!default_backend.resumption_config().is_active());
    let resp = default_backend
        .generate(sample_request(), None)
        .await
        .expect("default chat");
    assert_eq!(resp.text, "short reply");
    assert_eq!(stub.requests().len(), 1);
    let first = &stub.requests()[0];
    assert!(!first.headers.contains_key("anthropic-beta"));
    assert_eq!(
        first.body["system"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );

    let configured_not_long = test_backend(&stub.base).with_resumption(ResumptionConfig {
        enabled: true,
        long_running_task: false,
        max_resumes: 3,
        max_cumulative_tokens: Some(50_000),
        max_cumulative_cost_usd: None,
    });
    let normal_turn = configured_not_long
        .generate_for_task(sample_request(), false, None)
        .await
        .expect("normal task");
    assert_eq!(normal_turn.response.text, "normal chat reply");
    assert!(!normal_turn.resumption.beta_header_sent);
    assert_eq!(normal_turn.resumption.cache_ttl, PromptCacheTtl::Default5m);
    assert_eq!(normal_turn.resumption.resume_count, 0);
    assert_eq!(normal_turn.resumption.cap_hit_reason, None);
    assert_eq!(stub.requests().len(), 2);
    let second = &stub.requests()[1];
    assert!(!second.headers.contains_key("anthropic-beta"));
    assert_eq!(
        second.body["system"][0]["cache_control"],
        json!({"type": "ephemeral"})
    );

    let opt_in_off_turn = default_backend
        .generate_for_task(sample_request(), true, None)
        .await
        .expect("opt-in off");
    assert!(!opt_in_off_turn.resumption.beta_header_sent);
    assert_eq!(stub.requests().len(), 3);
    assert!(!stub.requests()[2].headers.contains_key("anthropic-beta"));
}

#[tokio::test]
async fn opt_in_long_task_sends_beta_header_one_hour_cache_and_accumulates_resumed_segments() {
    let seg0 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 500, "cache_creation_input_tokens": 1200}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Part 1 "}}),
        json!({"type": "content_block_delta", "index": 0, "incomplete": true, "delta": {"type": "text_delta", "text": "DROP"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {"stop_reason": "server_timeout", "stop_details": {"resumption": {"type": "available", "token": "res_seg_1"}}},
            "usage": {"output_tokens": 300}
        }),
        json!({"type": "message_stop"}),
    ]);
    let seg1 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 100, "cache_read_input_tokens": 1200}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Part 2"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {"stop_reason": "end_turn"},
            "usage": {"output_tokens": 250}
        }),
        json!({"type": "message_stop"}),
    ]);
    let stub = LocalStub::scripted(vec![seg0, seg1]).await;
    let backend = test_backend(&stub.base).with_resumption(ResumptionConfig {
        enabled: true,
        long_running_task: false,
        max_resumes: 3,
        max_cumulative_tokens: Some(100_000),
        max_cumulative_cost_usd: None,
    });

    let capture = Arc::new(CaptureSink(Mutex::new(String::new())));
    let sink: Arc<dyn TokenSink> = capture.clone();
    let req = GenerationRequest::new(
        ModelId::new("claude-opus-4.7"),
        vec![
            ChatMessage::text(Role::System, "Large codegen system prompt."),
            ChatMessage::text(Role::User, "Generate full module."),
        ],
    );
    let turn = backend
        .generate_for_task(req, true, Some(sink))
        .await
        .expect("resumable long task");

    assert_eq!(turn.response.text, "Part 1 Part 2");
    assert_eq!(*capture.0.lock().expect("sink"), "Part 1 Part 2");
    assert_eq!(turn.response.stop_reason, StopReason::EndTurn);
    assert_eq!(turn.response.usage.input, 600);
    assert_eq!(turn.response.usage.output, 550);
    assert_eq!(turn.response.usage.cache_read, 1200);
    assert_eq!(turn.response.usage.cache_write, 1200);

    assert!(turn.resumption.beta_header_sent);
    assert_eq!(turn.resumption.cache_ttl, PromptCacheTtl::OneHour);
    assert_eq!(turn.resumption.resume_count, 1);
    assert_eq!(turn.resumption.cumulative_usage, turn.response.usage);
    assert_eq!(turn.resumption.cumulative_cached_tokens, 2400);
    assert_eq!(turn.resumption.cap_hit_reason, None);
    assert_eq!(backend.last_resumption_metadata(), Some(turn.resumption));

    let reqs = stub.requests();
    assert_eq!(reqs.len(), 2);
    for r in &reqs {
        assert_eq!(
            r.headers.get("anthropic-beta").map(String::as_str),
            Some(RESUMPTION_BETA_HEADER)
        );
        assert_eq!(
            r.body["system"][0]["cache_control"],
            json!({"type": "ephemeral", "ttl": "1h"})
        );
    }
    assert_eq!(reqs[0].body["resumption"], json!({"type": "enabled"}));
    assert_eq!(
        reqs[1].body["resumption"],
        json!({"type": "enabled", "token": "res_seg_1"})
    );
}

#[tokio::test]
async fn resumption_stops_cleanly_at_max_resumes_cap_and_surfaces_reason() {
    let stub = LocalStub::scripted(vec![
        StubReply::json(json!({
            "content": [{"type": "text", "text": "seg0-"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_1"}},
            "usage": {"input_tokens": 100, "output_tokens": 50, "cache_creation_input_tokens": 200}
        })),
        StubReply::json(json!({
            "content": [{"type": "text", "text": "seg1-"}],
            "stop_reason": "pause_turn",
            "stop_details": {"resumption": {"type": "available", "token": "tok_2"}},
            "usage": {"input_tokens": 20, "output_tokens": 60, "cache_read_input_tokens": 200}
        })),
        StubReply::json(json!({
            "content": [{"type": "text", "text": "seg2"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_3"}},
            "usage": {"input_tokens": 20, "output_tokens": 70, "cache_read_input_tokens": 200}
        })),
    ])
    .await;

    let backend = test_backend(&stub.base);
    let policy = ResumptionConfig::opt_in_long_task().with_max_resumes(2);
    let turn = backend
        .generate_with_resumption(sample_request(), policy, None)
        .await
        .expect("max_resumes cap stops cleanly");

    assert_eq!(stub.requests().len(), 3);
    assert_eq!(turn.response.text, "seg0-seg1-seg2");
    assert_eq!(turn.response.stop_reason, StopReason::ServerTimeout);
    assert_eq!(turn.resumption.resume_count, 2);
    assert_eq!(turn.resumption.cumulative_usage.input, 140);
    assert_eq!(turn.resumption.cumulative_usage.output, 180);
    assert_eq!(turn.resumption.cumulative_cached_tokens, 600);
    assert_eq!(
        turn.resumption.cap_hit_reason,
        Some(ResumptionCapReason::MaxResumesReached {
            resume_count: 2,
            max_resumes: 2,
        })
    );
}

#[tokio::test]
async fn resumption_stops_cleanly_at_cumulative_token_and_cost_ceilings() {
    let token_stub = LocalStub::scripted(vec![
        StubReply::json(json!({
            "content": [{"type": "text", "text": "a"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_1"}},
            "usage": {"input_tokens": 200, "output_tokens": 100, "cache_creation_input_tokens": 100}
        })),
        StubReply::json(json!({
            "content": [{"type": "text", "text": "b"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_2"}},
            "usage": {"input_tokens": 50, "output_tokens": 100, "cache_read_input_tokens": 100}
        })),
    ])
    .await;
    let token_backend = test_backend(&token_stub.base);
    let token_policy = ResumptionConfig::opt_in_long_task()
        .with_max_resumes(5)
        .with_max_cumulative_tokens(500);
    let token_turn = token_backend
        .generate_with_resumption(sample_request(), token_policy, None)
        .await
        .expect("token cap stops cleanly");
    assert_eq!(token_stub.requests().len(), 2);
    assert_eq!(token_turn.response.text, "ab");
    assert_eq!(token_turn.resumption.resume_count, 1);
    assert_eq!(
        token_turn.resumption.cap_hit_reason,
        Some(ResumptionCapReason::TokenCeilingExceeded {
            cumulative_tokens: 650,
            max_tokens: 500,
        })
    );

    let cost_stub = LocalStub::scripted(vec![StubReply::json(json!({
        "content": [{"type": "text", "text": "expensive"}],
        "stop_reason": "server_timeout",
        "stop_details": {"resumption": {"type": "available", "token": "tok_cost"}},
        "usage": {"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 1000}
    }))])
    .await;
    let cost_backend = test_backend(&cost_stub.base);
    let cost_policy = ResumptionConfig::opt_in_long_task()
        .with_max_resumes(3)
        .with_max_cumulative_tokens(1_000_000)
        .with_max_cumulative_cost_usd(0.05);
    let cost_turn = cost_backend
        .generate_with_resumption(sample_request(), cost_policy, None)
        .await
        .expect("cost cap stops cleanly");
    assert_eq!(cost_stub.requests().len(), 1);
    assert_eq!(cost_turn.response.text, "expensive");
    assert_eq!(cost_turn.resumption.resume_count, 0);
    assert!(matches!(
        cost_turn.resumption.cap_hit_reason,
        Some(ResumptionCapReason::CostCeilingExceeded {
            cumulative_cost_usd,
            max_cost_usd,
        }) if cumulative_cost_usd > 0.08 && (max_cost_usd - 0.05).abs() < f64::EPSILON
    ));
}

#[tokio::test]
async fn active_resumption_rejects_output_config_before_network_call() {
    let stub = LocalStub::scripted(Vec::new()).await;
    let backend = test_backend(&stub.base);
    let mut req = sample_request();
    req.constraint = Constraint::JsonSchema {
        schema: json!({"type": "object"}),
    };
    let err = backend
        .generate_with_resumption(req, ResumptionConfig::opt_in_long_task(), None)
        .await
        .expect_err("must reject active resumption with output_config");
    assert!(matches!(err, HarnessError::InvalidInput { .. }));
    assert!(err.to_string().contains("output_config"));
    assert!(stub.requests().is_empty());
}

struct EventCollector {
    events: &'static Mutex<Vec<BTreeMap<String, String>>>,
}

struct FieldRecorder(BTreeMap<String, String>);

impl tracing::field::Visit for FieldRecorder {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.0.insert(field.name().to_string(), value.to_string());
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
}

impl tracing::Subscriber for EventCollector {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "lattice_backends::anthropic"
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut recorder = FieldRecorder(BTreeMap::new());
        event.record(&mut recorder);
        self.events.lock().expect("events").push(recorder.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

fn captured_tracing_events() -> &'static Mutex<Vec<BTreeMap<String, String>>> {
    static EVENTS: std::sync::OnceLock<Mutex<Vec<BTreeMap<String, String>>>> =
        std::sync::OnceLock::new();
    let events = EVENTS.get_or_init(|| Mutex::new(Vec::new()));
    let _ = tracing::subscriber::set_global_default(EventCollector { events });
    tracing::callsite::rebuild_interest_cache();
    events
}

#[tokio::test]
async fn resumption_logs_tracing_observability_fields_on_cap_hit() {
    let events = captured_tracing_events();
    let trace_model = "claude-opus-trace-observability";

    let stub = LocalStub::scripted(vec![
        StubReply::json(json!({
            "content": [{"type": "text", "text": "part-a"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_a"}},
            "usage": {"input_tokens": 110, "output_tokens": 40, "cache_creation_input_tokens": 300}
        })),
        StubReply::json(json!({
            "content": [{"type": "text", "text": "part-b"}],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "tok_b"}},
            "usage": {"input_tokens": 15, "output_tokens": 35, "cache_read_input_tokens": 300}
        })),
    ])
    .await;

    let api_key = ApiKey::new(
        Arc::new(StubSecrets),
        SecretRef {
            service: "anthropic".to_string(),
            account: "default".to_string(),
        },
    );
    let backend = AnthropicBackend::new(
        HttpBackendConfig::new(&stub.base, test_profile())
            .with_wire_model(trace_model)
            .with_api_key(api_key),
    )
    .expect("backend");
    let policy = ResumptionConfig::opt_in_long_task().with_max_resumes(1);
    let turn = backend
        .generate_with_resumption(sample_request(), policy, None)
        .await
        .expect("resumable turn");
    assert_eq!(turn.resumption.resume_count, 1);

    let captured = events.lock().expect("events").clone();
    let final_event = captured
        .iter()
        .find(|entry| {
            entry.get("model").map(String::as_str) == Some(trace_model)
                && entry.contains_key("cap_hit_reason")
        })
        .expect("tracing cap-hit event recorded");
    assert_eq!(
        final_event.get("resume_count").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        final_event
            .get("cumulative_input_tokens")
            .map(String::as_str),
        Some("125")
    );
    assert_eq!(
        final_event
            .get("cumulative_output_tokens")
            .map(String::as_str),
        Some("75")
    );
    assert_eq!(
        final_event
            .get("cumulative_cached_tokens")
            .map(String::as_str),
        Some("600")
    );
    assert!(final_event
        .get("cap_hit_reason")
        .is_some_and(|v| v.contains("max_resumes_reached")));
}

#[tokio::test]
async fn initial_resumable_request_places_enabled_resumption_after_messages() {
    let stub = LocalStub::scripted(vec![StubReply::json(json!({
        "content": [{"type": "text", "text": "done"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 50, "output_tokens": 10}
    }))])
    .await;
    let backend = test_backend(&stub.base);
    let turn = backend
        .generate_with_resumption(sample_request(), ResumptionConfig::opt_in_long_task(), None)
        .await
        .expect("initial resumable request");
    assert_eq!(turn.response.text, "done");

    let reqs = stub.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].body["resumption"], json!({"type": "enabled"}));
    let messages_pos = reqs[0]
        .raw_body
        .find("\"messages\"")
        .expect("messages key in wire JSON");
    let resumption_pos = reqs[0]
        .raw_body
        .find("\"resumption\"")
        .expect("resumption key in wire JSON");
    assert!(resumption_pos > messages_pos);
}

#[tokio::test]
async fn resume_request_sends_enabled_token_and_only_completed_blocks_and_stable_tools() {
    let seg0 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 200, "cache_creation_input_tokens": 400}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Completed step."}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_incomplete", "name": "lookup", "input": {}}}),
        json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"query\":\"cut"}}),
        json!({"type": "content_block_stop", "index": 1, "incomplete": true}),
        json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": "server_timeout",
                "stop_details": {"resumption": {"type": "available", "token": "res_tok_seg1"}}
            },
            "usage": {"output_tokens": 80}
        }),
        json!({"type": "message_stop"}),
    ]);
    let seg1 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 50, "cache_read_input_tokens": 400}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_done", "name": "lookup", "input": {}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"query\":\"rust\"}"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {"stop_reason": "tool_use"},
            "usage": {"output_tokens": 40}
        }),
        json!({"type": "message_stop"}),
    ]);
    let stub = LocalStub::scripted(vec![seg0, seg1]).await;
    let backend = test_backend(&stub.base);
    let mut req = sample_request();
    req.tools = vec![ToolSpec {
        name: "lookup".to_string(),
        description: "Search docs".to_string(),
        parameters: json!({"type": "object", "properties": {"query": {"type": "string"}}}),
    }];
    let capture = Arc::new(CaptureSink(Mutex::new(String::new())));
    let sink: Arc<dyn TokenSink> = capture.clone();
    let turn = backend
        .generate_with_resumption(req, ResumptionConfig::opt_in_long_task(), Some(sink))
        .await
        .expect("resumed tool turn");

    assert_eq!(turn.response.text, "Completed step.");
    assert_eq!(turn.response.tool_calls.len(), 1);
    assert_eq!(turn.response.tool_calls[0].id.as_str(), "toolu_done");
    assert_eq!(
        turn.response.tool_calls[0].arguments,
        json!({"query": "rust"})
    );

    let reqs = stub.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].body["resumption"], json!({"type": "enabled"}));
    assert_eq!(
        reqs[1].body["resumption"],
        json!({"type": "enabled", "token": "res_tok_seg1"})
    );
    assert_eq!(reqs[0].body["messages"].as_array().map(Vec::len), Some(1));
    let resumed_messages = reqs[1].body["messages"]
        .as_array()
        .expect("resumed messages");
    assert_eq!(resumed_messages.len(), 2);
    assert_eq!(resumed_messages[1]["role"], json!("assistant"));
    assert_eq!(
        resumed_messages[1]["content"],
        json!([{"type": "text", "text": "Completed step."}])
    );
    assert_eq!(
        serde_json::to_string(&reqs[0].body["tools"]).expect("tools0"),
        serde_json::to_string(&reqs[1].body["tools"]).expect("tools1")
    );

    let non_stream_stub = LocalStub::scripted(vec![
        StubReply::json(json!({
            "content": [{"type": "text", "text": "ok block"}],
            "incomplete_content": [
                {"type": "text", "text": "must never be sent"},
                {"type": "tool_use", "id": "toolu_bad", "name": "lookup", "input": {"query": "x"}}
            ],
            "stop_reason": "server_timeout",
            "stop_details": {"resumption": {"type": "available", "token": "res_ns_1"}},
            "usage": {"input_tokens": 100, "output_tokens": 20}
        })),
        StubReply::json(json!({
            "content": [{"type": "text", "text": " finished"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 20, "output_tokens": 10}
        })),
    ])
    .await;
    let ns_backend = test_backend(&non_stream_stub.base);
    let ns_turn = ns_backend
        .generate_with_resumption(sample_request(), ResumptionConfig::opt_in_long_task(), None)
        .await
        .expect("non-stream resume");
    assert_eq!(ns_turn.response.text, "ok block finished");
    assert!(ns_turn.response.tool_calls.is_empty());
    let ns_reqs = non_stream_stub.requests();
    assert_eq!(
        ns_reqs[1].body["messages"][1],
        json!({"role": "assistant", "content": [{"type": "text", "text": "ok block"}]})
    );
}

#[test]
fn extract_resumption_accepts_only_available_with_non_empty_token() {
    assert_eq!(
        extract_resumption(&json!({
            "delta": {"stop_details": {"resumption": {"type": "available", "token": "tok_ok"}}}
        })),
        Some("tok_ok".to_string())
    );
    assert_eq!(
        extract_resumption(&json!({
            "stop_details": {"resumption": {"type": "available", "token": "tok_root"}}
        })),
        Some("tok_root".to_string())
    );
    for ignored in [
        json!({"stop_details": {"resumption": {"type": "unavailable", "reason": "expired"}}}),
        json!({"stop_details": {"resumption": {"type": "available_on_other_model", "token": "tok_other"}}}),
        json!({"stop_details": {"resumption": {"type": "future_variant", "token": "tok_future"}}}),
        json!({"stop_details": {"resumption": {"type": "available", "token": ""}}}),
        json!({"stop_details": {"resumption": {"type": "available"}}}),
        json!({"stop_details": {"resumption": "bare_string_token"}}),
    ] {
        assert_eq!(extract_resumption(&ignored), None);
    }
}

#[test]
fn resumption_rejects_strict_tools_in_body() {
    let mut with_strict_tool = Map::new();
    with_strict_tool.insert(
        "tools".into(),
        json!([
            {"name": "normal_tool", "input_schema": {"type": "object"}},
            {"name": "strict_tool", "strict": true, "input_schema": {"type": "object"}}
        ]),
    );
    let err = apply_resumption(&mut with_strict_tool, true, None)
        .expect_err("must reject strict tool on initial resumption");
    assert!(err.to_string().contains("strict"));
    assert!(with_strict_tool.get("resumption").is_none());

    let err_resume = apply_resumption(&mut with_strict_tool, true, Some("tok_1"))
        .expect_err("must reject strict tool on resume");
    assert!(err_resume.to_string().contains("strict"));

    let mut non_strict = Map::new();
    non_strict.insert(
        "tools".into(),
        json!([{"name": "normal_tool", "strict": false, "input_schema": {"type": "object"}}]),
    );
    apply_resumption(&mut non_strict, true, None).expect("non-strict tool allowed");
    assert_eq!(
        non_strict.get("resumption"),
        Some(&json!({"type": "enabled"}))
    );
}

#[tokio::test]
async fn streaming_replayed_deltas_are_not_duplicated() {
    let seg0 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 100}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hello "}}),
        json!({"type": "content_block_stop", "index": 0, "incomplete": true}),
        json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": "server_timeout",
                "stop_details": {"resumption": {"type": "available", "token": "res_replay_1"}}
            },
            "usage": {"output_tokens": 10}
        }),
        json!({"type": "message_stop"}),
    ]);
    let seg1 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 20}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "replayed": true, "delta": {"type": "text_delta", "text": "Hello "}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "world!"}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": "server_timeout",
                "stop_details": {"resumption": {"type": "available", "token": "res_replay_2"}}
            },
            "usage": {"output_tokens": 10}
        }),
        json!({"type": "message_stop"}),
    ]);
    let seg2 = StubReply::sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 20}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": " Done.", "replayed": true}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": " Fin."}}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({
            "type": "message_delta",
            "delta": {"stop_reason": "end_turn"},
            "usage": {"output_tokens": 5}
        }),
        json!({"type": "message_stop"}),
    ]);
    let stub = LocalStub::scripted(vec![seg0, seg1, seg2]).await;
    let backend = test_backend(&stub.base);
    let capture = Arc::new(CaptureSink(Mutex::new(String::new())));
    let sink: Arc<dyn TokenSink> = capture.clone();
    let turn = backend
        .generate_with_resumption(
            sample_request(),
            ResumptionConfig::opt_in_long_task(),
            Some(sink),
        )
        .await
        .expect("replayed stream turn");

    assert_eq!(turn.response.text, "Hello world! Fin.");
    assert_eq!(*capture.0.lock().expect("capture"), "Hello world! Fin.");
    let reqs = stub.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[1].body["messages"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        reqs[2].body["messages"][1],
        json!({"role": "assistant", "content": [{"type": "text", "text": "Hello world!"}]})
    );
}
