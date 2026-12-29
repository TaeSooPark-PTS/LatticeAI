use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use lattice_base::chat_layout::{HistoryMessage, HistoryRole};
use lattice_egress::llm_http::{Completion, LlmHttp, Provider};
use lattice_harness::gateway_factory::GatewayFactory;
use lattice_harness_api::exec::InferencePortFactory;
use lattice_harness_api::model::{BackendKind, DecisionCode, ModelLocality, StopReason, TaskClass};

use super::backend::split_for_test;
use super::*;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

#[derive(Clone)]
enum Reply {
    Sse(Vec<String>),
    Status(StatusCode),
}

fn stream_reply(path: &str, pieces: Vec<String>) -> String {
    use serde_json::json;
    let protocol = if path.ends_with("/messages") {
        Provider::Anthropic
    } else if path.ends_with(":streamGenerateContent") {
        Provider::Gemini
    } else {
        Provider::OpenAi
    };
    let mut text = String::new();
    for piece in pieces {
        let frame = match protocol {
            Provider::OpenAi => json!({"choices":[{"delta":{"content":piece}}]}),
            Provider::Anthropic => json!({"type":"content_block_delta","delta":{"text":piece}}),
            Provider::Gemini => json!({"candidates":[{"content":{"parts":[{"text":piece}]}}]}),
        };
        text.push_str(&format!("data: {frame}\n\n"));
    }
    let end = match protocol {
        Provider::OpenAi => "[DONE]",
        Provider::Anthropic => r#"{"type":"message_stop"}"#,
        Provider::Gemini => r#"{"candidates":[{"finishReason":"STOP"}]}"#,
    };
    text.push_str(&format!("data: {end}\n\n"));
    text
}

async fn recording_server(reply: Reply) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let record = Arc::clone(&seen);
    let app = axum::Router::new().fallback(move |uri: Uri, body: Bytes| {
        let record = Arc::clone(&record);
        let reply = reply.clone();
        async move {
            record.lock().unwrap().push((
                uri.path().to_owned(),
                String::from_utf8_lossy(&body).into_owned(),
            ));
            match reply {
                Reply::Status(status) => (status, "upstream exploded").into_response(),
                Reply::Sse(pieces) => {
                    let text = stream_reply(uri.path(), pieces);
                    ([("content-type", "text/event-stream")], text).into_response()
                }
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base, seen)
}

fn inference() -> ChatInference {
    ChatInference::new(Arc::new(GatewayFactory::new()))
}

fn transport(base: &str, provider: Provider) -> LlmHttp {
    LlmHttp::new(provider, base, "secret-key").unwrap()
}

async fn legacy_text(transport: &LlmHttp, completion: Completion<'_>) -> Result<String, String> {
    let mut stream = transport
        .stream(completion)
        .await
        .map_err(|error| error.to_string())?;
    let mut text = String::new();
    while let Some(piece) = stream
        .next_text()
        .await
        .map_err(|error| error.to_string())?
    {
        text.push_str(&piece);
    }
    Ok(text)
}

async fn gated_text(
    inference: &ChatInference,
    route: ChatRoute,
    completion: Completion<'_>,
) -> Result<String, String> {
    let mut stream = inference
        .open(route, completion, TaskClass::Chat, &ChatCaller::local())
        .await?;
    let mut text = String::new();
    while let Some(piece) = stream.next_text().await? {
        text.push_str(&piece);
    }
    Ok(text)
}

fn history() -> Vec<HistoryMessage> {
    vec![
        HistoryMessage::new(HistoryRole::User, "earlier question"),
        HistoryMessage::new(HistoryRole::Assistant, "earlier answer"),
    ]
}

fn completions(history: &[HistoryMessage]) -> Vec<Completion<'_>> {
    let base = Completion {
        model: "local-model",
        system: "Context:\nsource one",
        history: &[],
        user: "What is in the source?",
        max_tokens: 512,
        temperature: 0.7,
        image_data: None,
    };
    vec![
        base,
        Completion {
            history,
            system: "You are Lattice.",
            ..base
        },
        Completion {
            max_tokens: 0,
            temperature: 0.123_456_789,
            ..base
        },
        Completion {
            max_tokens: -4,
            temperature: 0.0,
            system: "",
            ..base
        },
        Completion {
            image_data: Some("data:image/png;base64,iVBORw0KGgo="),
            ..base
        },
        Completion {
            max_tokens: i64::from(u32::MAX) + 7,
            ..base
        },
    ]
}

#[tokio::test]
async fn a_gated_local_turn_sends_the_same_bytes_and_streams_the_same_text() {
    let (base, seen) = recording_server(Reply::Sse(vec![
        "Hel".into(),
        "lo".into(),
        String::new(),
        " there".into(),
    ]))
    .await;
    let history = history();
    let gate = inference();
    for completion in completions(&history) {
        let transport = transport(&base, Provider::OpenAi);
        let legacy = legacy_text(&transport, completion).await;
        let gated = gated_text(&gate, ChatRoute::local(transport, "llamacpp"), completion).await;
        assert_eq!(gated, legacy);
        assert_eq!(gated.as_deref(), Ok("Hello there"));
    }
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 12);
    for pair in seen.chunks(2) {
        assert_eq!(pair[0], pair[1], "request bytes differ");
    }
    let events = gate.events();
    assert_eq!(events.len(), 6);
    assert!(events.iter().all(|event| event.engine == "llamacpp"));
    assert!(events.iter().all(|event| event.stop == StopReason::EndTurn));
}

#[tokio::test]
async fn every_cloud_protocol_sends_the_same_bytes_through_the_gateway() {
    let (base, seen) = recording_server(Reply::Sse(vec!["cloud ".into(), "answer".into()])).await;
    let gate = inference();
    let caller = ChatCaller::new(Some("alice@example.com"), Some("ws-1"));
    for provider in [Provider::OpenAi, Provider::Anthropic, Provider::Gemini] {
        let adapter =
            crate::cloud::OpenAiCompatibleAdapter::from_parts("secret-key", &base, "cloud-model")
                .expect("adapter")
                .with_provider(provider);
        let mut legacy = String::new();
        let legacy_result = adapter
            .stream("sys", "question", "ctx", None, &mut |piece| {
                legacy.push_str(piece);
                true
            })
            .await;
        let mut gated = String::new();
        let gated_result = adapter
            .stream_gated(
                Some(ChatGate {
                    inference: &gate,
                    caller: &caller,
                }),
                "sys",
                "question",
                "ctx",
                None,
                &mut |piece| {
                    gated.push_str(piece);
                    true
                },
            )
            .await;
        assert_eq!(gated_result, legacy_result, "{provider:?}");
        assert_eq!(gated_result, Ok(()), "{provider:?}");
        assert_eq!(gated, legacy, "{provider:?}");
        assert_eq!(gated, "cloud answer", "{provider:?}");
    }
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 6);
    for pair in seen.chunks(2) {
        assert_eq!(pair[0], pair[1], "request bytes differ");
    }
    let engines: Vec<String> = gate
        .events()
        .into_iter()
        .map(|event| event.engine)
        .collect();
    assert_eq!(engines, ["openai_compatible", "anthropic", "gemini"]);
}

#[tokio::test]
async fn an_upstream_failure_reports_the_same_error_before_any_stream_opens() {
    let (base, _) = recording_server(Reply::Status(StatusCode::BAD_GATEWAY)).await;
    let history = history();
    let completion = completions(&history)[0];
    let transport = transport(&base, Provider::OpenAi);
    let legacy = legacy_text(&transport, completion).await.unwrap_err();
    let gate = inference();
    let opened = gate
        .open(
            ChatRoute::local(transport, "ollama"),
            completion,
            TaskClass::Chat,
            &ChatCaller::local(),
        )
        .await;
    assert_eq!(opened.unwrap_err(), legacy);
    assert!(!legacy.contains("secret-key"));
    assert!(gate.events().is_empty());
}

#[tokio::test]
async fn a_consumer_that_stops_early_cancels_the_gated_stream() {
    let (base, _) = recording_server(Reply::Sse(vec![
        "one ".into(),
        "two ".into(),
        "three".into(),
    ]))
    .await;
    let gate = inference();
    let adapter =
        crate::cloud::OpenAiCompatibleAdapter::from_parts("secret-key", &base, "cloud-model")
            .expect("adapter");
    let caller = ChatCaller::local();
    let mut seen = Vec::new();
    adapter
        .stream_gated(
            Some(ChatGate {
                inference: &gate,
                caller: &caller,
            }),
            "sys",
            "question",
            "",
            None,
            &mut |piece| {
                seen.push(piece.to_owned());
                false
            },
        )
        .await
        .unwrap();
    assert_eq!(seen, ["one "]);
}

#[tokio::test]
async fn a_repeating_stream_is_cut_by_the_output_guard() {
    let line = "the same line again\n".to_string();
    let (base, _) = recording_server(Reply::Sse(vec![line.clone(); 8])).await;
    let history = history();
    let completion = completions(&history)[0];
    let legacy = legacy_text(&transport(&base, Provider::OpenAi), completion)
        .await
        .unwrap();
    assert_eq!(legacy.matches(&line).count(), 8);
    let gate = inference();
    let gated = gated_text(
        &gate,
        ChatRoute::local(transport(&base, Provider::OpenAi), "llamacpp"),
        completion,
    )
    .await
    .unwrap();
    assert!(gated.matches(&line).count() < 8, "{gated}");
    let events = gate.events();
    assert_eq!(events.len(), 1);
    assert!(events[0]
        .decisions
        .contains(&DecisionCode::LoopGuardTriggered));
}

#[test]
fn the_request_round_trips_to_the_same_turn() {
    let history = history();
    for completion in completions(&history) {
        let request = chat_request(&completion, TaskClass::Chat);
        let compiled =
            lattice_harness::prompt::PromptCompiler::compile_with_report(request.segments.clone())
                .unwrap();
        let (system, turns, user) = split_for_test(&compiled.messages);
        assert_eq!(system, completion.system);
        assert_eq!(turns, completion.history);
        assert_eq!(user, completion.user);
        assert_eq!(
            request.model.as_ref().map(|m| m.as_str()),
            Some("local-model")
        );
        assert_eq!(request.max_tokens, max_tokens_of(completion.max_tokens));
    }
    assert_eq!(max_tokens_of(-1), 0);
    assert_eq!(max_tokens_of(i64::MAX), u32::MAX);
}

#[test]
fn callers_carry_the_authenticated_principal_and_workspace() {
    let gate = inference();
    let port =
        GatewayFactory::new().port_for(Arc::new(lattice_harness::mock::ScriptedBackend::new(
            lattice_harness::mock::mock_profile("m", lattice_harness_api::model::ModelTier::Slm),
        )));
    let caller = ChatCaller::new(Some(" alice@example.com "), Some("ws-9"));
    let ctx = gate.context(Arc::clone(&port), &caller, "chat");
    assert_eq!(ctx.principal().subject, "alice@example.com");
    assert!(!ctx.principal().local_user);
    assert_eq!(ctx.workspace().workspace_id, "ws-9");
    assert_eq!(
        ctx.priority(),
        lattice_harness_api::exec::Priority::Interactive
    );
    assert_eq!(ctx.ids().run_id.as_str(), "chat-1");
    let local = gate.context(port, &ChatCaller::new(Some("  "), None), "chat");
    assert_eq!(local.principal(), &Principal::local_owner());
    assert_eq!(local.workspace().workspace_id, "personal");
    assert_eq!(local.ids().run_id.as_str(), "chat-2");
}

#[test]
fn a_turn_runs_under_its_request_scope_and_stops_when_the_request_does() {
    let gate = inference();
    let port =
        GatewayFactory::new().port_for(Arc::new(lattice_harness::mock::ScriptedBackend::new(
            lattice_harness::mock::mock_profile("m", lattice_harness_api::model::ModelTier::Slm),
        )));
    let request = ExecContext::new(ExecContextInit {
        ids: ExecIds {
            run_id: RunId::new("http-1"),
            session_id: "http-1".into(),
            label: "POST /chat".into(),
        },
        principal: Principal::local_owner(),
        workspace: WorkspaceScope {
            workspace_id: "personal".into(),
            root: None,
        },
        priority: Priority::Interactive,
        deadline: None,
        budget: Arc::new(BudgetCell::unlimited()),
        trace: Arc::new(lattice_harness_api::exec::InMemoryTraceSink::new()),
        ports: Arc::new(Ports::default()),
    });
    let caller = ChatCaller::new(Some("alice@example.com"), Some("ws-9")).within(Some(&request));
    assert_eq!(
        caller.request().map(|scope| scope.ids().run_id.as_str()),
        Some("http-1")
    );
    assert!(format!("{caller:?}").contains("http-1"));
    let turn = gate.context(Arc::clone(&port), &caller, "chat");
    let unscoped = gate.context(
        port,
        &ChatCaller::new(Some("alice@example.com"), Some("ws-9")),
        "chat",
    );
    assert_eq!(turn.principal().subject, "alice@example.com");
    assert_eq!(turn.workspace().workspace_id, "ws-9");
    assert!(turn.inference().is_ok());
    assert!(!turn.is_cancelled());
    request.cancel();
    assert!(
        turn.is_cancelled(),
        "a dropped request must stop its chat turn"
    );
    assert!(!unscoped.is_cancelled());
    assert_ne!(
        caller,
        ChatCaller::new(Some("alice@example.com"), Some("ws-9"))
    );
}

#[test]
fn engines_follow_the_configured_provider() {
    assert_eq!(local_engine("LlamaCpp"), BackendKind::LlamaCpp);
    assert_eq!(local_engine("ollama"), BackendKind::Ollama);
    assert_eq!(local_engine("omlx"), BackendKind::Mlx);
    assert_eq!(local_engine("lmstudio"), BackendKind::OpenAiCompatible);
    let transport = LlmHttp::new(Provider::Anthropic, "http://127.0.0.1:9", "sekrit").unwrap();
    let route = ChatRoute::cloud(transport, Provider::Anthropic);
    assert_eq!(route.engine, BackendKind::Anthropic);
    assert_eq!(route.locality, ModelLocality::Cloud);
    assert!(!format!("{route:?}").contains("sekrit"));
    assert!(format!("{:?}", inference()).contains("ChatInference"));
}

#[tokio::test]
async fn chat_turns_name_the_slot_that_their_own_scope_filled() {
    use lattice_base::runtime::epoch::ScopedKey;

    let used = loop {
        let undisturbed = ScopedKey::new("chat-slots", &["other tests of this process"]);
        let used = turns_of_ann_ann_and_bob().await;
        if undisturbed.is_current() {
            break used;
        }
    };
    assert_eq!(used[0]["cache_prompt"], false);
    assert_eq!(used[1]["cache_prompt"], true);
    assert_eq!(used[1]["id_slot"], used[0]["id_slot"]);
    assert_eq!(used[2]["cache_prompt"], false);
    assert_ne!(used[2]["id_slot"], used[0]["id_slot"]);
}

async fn turns_of_ann_ann_and_bob() -> Vec<serde_json::Value> {
    use lattice_base::resource::kv::{EngineIdentity, ServerSlots, SlotState};

    let (base, seen) = recording_server(Reply::Sse(vec!["ok".into()])).await;
    let slots = ServerSlots::new(EngineIdentity::new("m", "t", "c", "f16"), 2);
    let gate = inference();
    let completion = completions(&[])[0];
    for who in ["ann@example.com", "ann@example.com", "bob@example.com"] {
        let route = ChatRoute::local(transport(&base, Provider::OpenAi), "llamacpp")
            .with_slots(Some(slots.clone()));
        let caller = ChatCaller::new(Some(who), Some("chat-slots"));
        let mut stream = gate
            .open(route, completion, TaskClass::Chat, &caller)
            .await
            .unwrap();
        while stream.next_text().await.unwrap().is_some() {}
        while slots.count(SlotState::InFlight) > 0 {
            tokio::task::yield_now().await;
        }
    }
    let used = seen.lock().unwrap();
    used.iter()
        .map(|(_, body)| serde_json::from_str(body).unwrap())
        .collect()
}
