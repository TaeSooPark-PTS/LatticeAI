use super::*;
use futures_core::Stream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

async fn next(stream: &mut FrameStream) -> Option<Result<String, Infallible>> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

#[test]
fn a_storage_error_is_distinct_from_an_already_consumed_approval() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentRunStore::new(dir.path());
    let consume = || {
        consume_approval(&store, "run-abcdefgh")
            .unwrap_err()
            .status()
    };
    assert_eq!(consume(), StatusCode::NOT_FOUND);
    std::fs::create_dir(dir.path().join("run-abcdefgh.json")).unwrap();
    assert_eq!(consume(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test(start_paused = true)]
async fn idle_streams_emit_keepalives_and_finish_when_the_producer_drops() {
    let (sender, receiver) = mpsc::channel(2);
    let mut stream = FrameStream::new(receiver);
    assert!(
        tokio::time::timeout(Duration::from_secs(14), next(&mut stream))
            .await
            .is_err()
    );
    let heartbeat = tokio::time::timeout(Duration::from_secs(2), next(&mut stream))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(heartbeat, ": keepalive\n\n");
    sender.send("data: [DONE]\n\n".into()).await.unwrap();
    assert_eq!(
        next(&mut stream).await.unwrap().unwrap(),
        "data: [DONE]\n\n"
    );
    drop(sender);
    assert!(next(&mut stream).await.is_none());
}

#[tokio::test]
async fn a_full_step_queue_is_counted_on_the_approval_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("workspace")).unwrap();
    let app = Router::new().route(
        "/agent/llm",
        post(|| async {
            Json(json!({"text": r#"{"action":"plan","goal":"get approval","steps":[]}"#}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = LoopConfig::new(format!("http://{}", listener.local_addr().unwrap()));
    config.runs_dir = dir.path().join("runs");
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = Arc::new(LoopState::new(workspace, config));
    let body: RunBody = serde_json::from_value(json!({
        "message": "get approval", "human_in_loop": true, "stream": true
    }))
    .unwrap();
    let (sender, _receiver) = mpsc::channel(1);
    sender.try_send("already buffered".into()).unwrap();
    let dropped = Arc::new(AtomicU64::new(0));
    let outcome = drive(
        &state,
        &body,
        &body.to_request(),
        state
            .worker_for(&body, run_exec(None, &body))
            .await
            .unwrap(),
        Some((sender, dropped.clone())),
    )
    .await;
    let Outcome::Paused(mut ctx, requirements) = outcome else {
        panic!("expected an approval checkpoint");
    };
    let count = dropped.load(Ordering::Relaxed);
    assert!(count > 0);
    assert_eq!(ctx.trace.summary()["dropped_agent_steps"], count);
    let response = body_json(pause(&state, &body, &mut ctx, &requirements)).await;
    assert_eq!(response["status"], "waiting_approval");
    let run = state
        .store
        .load(response["run_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(run["ctx"]["trace"]["dropped_agent_steps"], count);
    assert_ne!(response["response"], "The task is complete.");
    server.abort();
}

#[tokio::test]
async fn closing_the_stream_cancels_a_planning_wait() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("workspace")).unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let app = Router::new().route(
        "/agent/llm",
        post({
            let entered = entered.clone();
            move || {
                let entered = entered.clone();
                async move {
                    entered.notify_one();
                    std::future::pending::<()>().await;
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = LoopConfig::new(format!("http://{}", listener.local_addr().unwrap()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = Arc::new(LoopState::new(workspace, config));
    let body: RunBody = serde_json::from_value(json!({"message": "plan", "stream": true})).unwrap();
    let (sender, receiver) = mpsc::channel(2);
    let work = tokio::spawn(async move {
        drive(
            &state,
            &body,
            &body.to_request(),
            state
                .worker_for(&body, run_exec(None, &body))
                .await
                .unwrap(),
            Some((sender, Arc::new(AtomicU64::new(0)))),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    drop(receiver);
    let result = tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Outcome::Unreachable(error, _) if error.contains("disconnected")));
    server.abort();
}

#[derive(Debug)]
struct HeldPointer {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    mutations: Arc<AtomicU64>,
}

impl crate::tools::pointer::PointerActuator for HeldPointer {
    fn status(&self) -> Value {
        json!({"available": true})
    }

    fn actuate<'a>(
        &'a self,
        _request: crate::tools::pointer::PointerRequest<'a>,
    ) -> crate::tools::pointer::PointerFuture<'a> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            self.mutations.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_disconnect_lets_an_in_flight_mutation_finish_and_stops_later_steps() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("workspace")).unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let completions = Arc::new(AtomicU64::new(0));
    let mutations = Arc::new(AtomicU64::new(0));
    let app = Router::new().route(
        "/agent/llm",
        post({
            let completions = completions.clone();
            move || {
                let completions = completions.clone();
                async move {
                    let action = match completions.fetch_add(1, Ordering::Relaxed) {
                        0 => json!({"action": "plan", "goal": "move the pointer",
                    "steps": []}),
                        _ => json!({"action": "computer_move", "args": {"x": 20, "y": 30}}),
                    };
                    Json(json!({"text": action.to_string()}))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = LoopConfig::new(format!("http://{}", listener.local_addr().unwrap()))
        .with_pointer(Arc::new(HeldPointer {
            entered: entered.clone(),
            release: release.clone(),
            mutations: mutations.clone(),
        }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let state = Arc::new(LoopState::new(workspace, config));
    let body: RunBody = serde_json::from_value(json!({
        "message": "move the pointer", "stream": true, "permission_mode": "bypass",
        "policies": {"tools": {"computer_move": {"risk": "write", "sandbox": "workspace"}}},
        "tool_names": ["computer_move"]
    }))
    .unwrap();
    let (sender, receiver) = mpsc::channel(16);
    let mut work = tokio::spawn(async move {
        drive(
            &state,
            &body,
            &body.to_request(),
            state
                .worker_for(&body, run_exec(None, &body))
                .await
                .unwrap(),
            Some((sender, Arc::new(AtomicU64::new(0)))),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    drop(receiver);
    assert!(tokio::time::timeout(Duration::from_millis(30), &mut work)
        .await
        .is_err());
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), work)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mutations.load(Ordering::Relaxed), 1);
    assert_eq!(completions.load(Ordering::Relaxed), 2);
    server.abort();
}

#[test]
fn a_run_without_a_host_scope_binds_the_body_identity() {
    let body: RunBody = serde_json::from_value(json!({
        "message": "hi",
        "user_email": "carol@example.com",
        "user_role": "user",
        "workspace_id": "team-c",
    }))
    .unwrap();
    let exec = run_exec(None, &body);
    assert!(exec.ids().run_id.as_str().starts_with("agent-"));
    assert_eq!(exec.principal().subject, "carol@example.com");
    assert_eq!(exec.workspace().workspace_id, "team-c");
    let local: RunBody = serde_json::from_value(json!({"message": "hi"})).unwrap();
    assert!(run_exec(None, &local).principal().local_user);
    let host = body_run_scope("host-1", None, None, Some("  ")).bind(None, Priority::Agent);
    let kept = run_exec(Some(host), &body);
    assert_eq!(kept.ids().run_id.as_str(), "host-1");
    assert_eq!(kept.workspace().workspace_id, "personal");
}

#[test]
fn the_loop_config_hands_its_completion_transport_to_every_worker() {
    #[derive(Debug)]
    struct Fixed;
    impl CompletionTransport for Fixed {
        fn label(&self) -> String {
            "fixed".into()
        }
        fn complete<'a>(
            &'a self,
            _request: crate::seam::worker::Completion<'a>,
        ) -> crate::seam::worker::CompletionFuture<'a> {
            Box::pin(async { Ok("ok".to_string()) })
        }
    }
    let config = LoopConfig::new("http://127.0.0.1:1");
    assert_eq!(config.worker().completion_route(), "worker:/agent/llm");
    let config = config.with_completion(Arc::new(Fixed));
    assert_eq!(config.worker().completion_route(), "direct:fixed");
    let scoped = config.worker_within(
        body_run_scope("agent-x", Some("dan@example.com"), None, None).bind(None, Priority::Agent),
    );
    assert_eq!(
        scoped.exec().map(|exec| exec.principal().subject.clone()),
        Some("dan@example.com".to_string())
    );
}
