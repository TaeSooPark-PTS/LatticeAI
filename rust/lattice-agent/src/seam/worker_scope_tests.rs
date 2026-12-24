use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::exec::{
    ExecContext, InferencePort, InferenceRequest, Principal, Priority, RunScope, WorkspaceScope,
};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{GenerationResponse, StopReason, TokenSink, TokenUsage};
use lattice_harness_api::{BoxFuture, HarnessResult};
use serde_json::{json, Value};

use super::{Completion, CompletionFuture, CompletionTransport, WorkerClient};
use crate::seam::gateway_wire::GatewayCompletionTransport;

#[derive(Default)]
struct CapturingPort {
    seen: Mutex<Vec<(String, String, String, bool)>>,
}

impl InferencePort for CapturingPort {
    fn infer<'a>(
        &'a self,
        ctx: &'a ExecContext,
        _request: InferenceRequest,
        _sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            self.seen.lock().expect("lock").push((
                ctx.principal().subject.clone(),
                ctx.workspace().workspace_id.clone(),
                ctx.ids().run_id.as_str().to_string(),
                ctx.principal().local_user,
            ));
            Ok(GenerationResponse {
                model: ModelId::new("captured"),
                text: "{\"action\":\"done\"}".into(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage::default(),
                latency_ms: 0,
            })
        })
    }
}

#[derive(Debug, Default)]
struct Hanging {
    calls: AtomicUsize,
    available: bool,
}

impl CompletionTransport for Hanging {
    fn label(&self) -> String {
        "hanging".into()
    }

    fn complete<'a>(&'a self, _request: Completion<'a>) -> CompletionFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }

    fn available(&self, _model_id: Option<&str>) -> bool {
        self.available
    }
}

fn completion() -> Completion<'static> {
    Completion {
        model_id: None,
        message: "next step",
        context: "rules",
        history: &[],
        max_tokens: 64,
        temperature: 0.1,
        stop: &[],
        prefix: "",
    }
}

fn alice_run() -> ExecContext {
    RunScope::new(
        "agent-run-1",
        "agent.run",
        Principal {
            subject: "alice@example.com".into(),
            role: "user".into(),
            local_user: false,
        },
        WorkspaceScope {
            workspace_id: "team-a".into(),
            root: None,
        },
    )
    .bind(None, Priority::Agent)
}

#[tokio::test]
async fn the_gateway_sees_the_verified_caller_instead_of_the_local_owner() {
    let port = Arc::new(CapturingPort::default());
    let transport = Arc::new(GatewayCompletionTransport::new(
        "agent-gateway",
        port.clone() as Arc<dyn InferencePort>,
    ));
    let scoped =
        WorkerClient::new("http://127.0.0.1:1").within(alice_run().with_inference(port.clone()));
    assert_eq!(
        scoped.exec().map(|exec| exec.ids().run_id.as_str()),
        Some("agent-run-1")
    );
    scoped.llm(completion()).await.expect("scoped completion");
    let unscoped = WorkerClient::new("http://127.0.0.1:1").with_direct_completion(transport);
    unscoped.llm(completion()).await.expect("local completion");
    let seen = port.seen.lock().expect("lock").clone();
    assert_eq!(
        seen[0],
        (
            "alice@example.com".to_string(),
            "team-a".to_string(),
            "agent-run-1".to_string(),
            false
        )
    );
    assert_eq!(seen[1].0, "local-user");
    assert_eq!(seen[1].1, "personal");
    assert!(seen[1].2.starts_with("agent-direct-"));
    assert!(seen[1].3);
}

#[tokio::test]
async fn a_cancelled_run_never_reaches_the_model() {
    let transport = Arc::new(Hanging {
        available: true,
        ..Hanging::default()
    });
    let run = alice_run();
    run.cancel();
    let client = WorkerClient::new("http://127.0.0.1:1")
        .with_direct_completion(transport.clone())
        .within(run);
    let error = client.llm(completion()).await.expect_err("cancelled");
    assert_eq!(error.0, "Agent run was cancelled.");
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancelling_mid_call_releases_the_waiting_loop() {
    let transport = Arc::new(Hanging {
        available: true,
        ..Hanging::default()
    });
    let run = alice_run();
    let client = WorkerClient::new("http://127.0.0.1:1")
        .with_direct_completion(transport.clone())
        .within(run.clone());
    let cancel = run.cancel_handle();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        cancel.cancel();
    });
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), client.llm(completion()))
        .await
        .expect("returns promptly")
        .expect_err("cancelled");
    assert_eq!(error.0, "Agent run was cancelled.");
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_unavailable_direct_transport_falls_back_to_the_compatibility_route() {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/agent/llm",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let sink = Arc::clone(&sink);
            async move {
                sink.lock().expect("lock").push(body);
                axum::Json(json!({"text": "compat"}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let transport = Arc::new(Hanging::default());
    let client = WorkerClient::new(&origin)
        .with_direct_completion(transport.clone())
        .within(alice_run());
    let text = client.llm(completion()).await.expect("compat route");
    assert_eq!(text, "compat");
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    assert_eq!(seen.lock().expect("lock").len(), 1);
}

#[tokio::test]
async fn a_deadline_interrupts_a_hung_transport_without_a_stream() {
    let parent = alice_run();
    let run = parent.narrow(parent.scope().with_deadline(Some(
        std::time::Instant::now() + std::time::Duration::from_millis(25),
    )));
    let client = WorkerClient::new("http://127.0.0.1:1")
        .with_direct_completion(Arc::new(Hanging {
            available: true,
            ..Default::default()
        }))
        .within(run);
    let error = tokio::time::timeout(std::time::Duration::from_secs(2), client.llm(completion()))
        .await
        .expect("deadline")
        .expect_err("expired");
    assert_ne!(error.0, "Agent stream disconnected.");
    assert!(client.check_run().is_err());
    assert!(parent.check().is_ok());
}

#[tokio::test]
async fn an_interruption_ends_a_hung_completion_and_refuses_the_next() {
    let interruptions = crate::seam::interruptions::Interruptions::default();
    let client = WorkerClient::new("http://127.0.0.1:1")
        .with_direct_completion(Arc::new(Hanging {
            available: true,
            ..Default::default()
        }))
        .interruptible(interruptions.ticket(Some("alice")));
    let running = tokio::spawn({
        let client = client.clone();
        async move { client.llm(completion()).await }
    });
    tokio::task::yield_now().await;
    assert!(client.check_run().is_ok());
    interruptions.interrupt("alice");
    let error = tokio::time::timeout(std::time::Duration::from_secs(2), running)
        .await
        .expect("stopped")
        .expect("task")
        .expect_err("interrupted");
    assert_eq!(error.0, crate::seam::interruptions::INTERRUPTED);
    assert!(client.disconnected() && client.llm(completion()).await.is_err());
}
