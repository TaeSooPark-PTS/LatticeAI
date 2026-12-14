use std::sync::Arc;

use lattice_harness::mock::{mock_profile, ScriptedBackend};
use lattice_harness::model_gateway::InferenceGateway;
use lattice_harness::router::{CascadeRouter, RouterConfig};
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InMemoryTraceSink, InferencePort,
    InferenceRequest, Ports, Principal, Priority, WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendKind, GenerationRequest, ModelBackend, ModelRouter, ModelTier,
};

use super::{CompletionParts, GatewayCompletionTransport, OpenAiCompatBackend, OpenAiCompatRouter};
use crate::seam::worker::{
    Completion, CompletionTransport, OpenAiCompatTransport, TurnMessage, WorkerClient,
};

const MODEL: &str = "golden-agent";

async fn through_gateway(completion: &Completion<'_>) -> GenerationRequest {
    let mut profile = mock_profile(MODEL, ModelTier::Slm);
    profile.backend = BackendKind::LlamaCpp;
    let scripted = Arc::new(ScriptedBackend::new(profile));
    scripted.push_text("{}");
    let backend: Arc<dyn ModelBackend> = scripted.clone();
    let router: Arc<dyn ModelRouter> =
        Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
    let gateway = Arc::new(InferenceGateway::new(router));
    let ctx = ExecContext::new(ExecContextInit {
        ids: ExecIds {
            run_id: RunId::new("golden-agent"),
            session_id: "golden".into(),
            label: "golden".into(),
        },
        principal: Principal::local_owner(),
        workspace: WorkspaceScope {
            workspace_id: "personal".into(),
            root: None,
        },
        priority: Priority::Agent,
        deadline: None,
        budget: Arc::new(BudgetCell::new(1_000_000, 10, 60_000)),
        trace: Arc::new(InMemoryTraceSink::new()),
        ports: Arc::new(Ports {
            inference: Some(gateway.clone()),
            ..Ports::default()
        }),
    });
    let mut request = InferenceRequest::from(completion);
    request.model = Some(ModelId::new(MODEL));
    gateway.infer(&ctx, request, None).await.unwrap();
    scripted.requests().pop().unwrap()
}

#[tokio::test]
async fn gateway_requests_reproduce_the_direct_transport_body() {
    let transport =
        OpenAiCompatTransport::new("http://127.0.0.1:9/v1", MODEL, None).expect("transport");
    let history = vec![
        TurnMessage::user("[LANGUAGE HINT: en]\nWorkspace root: /ws\n\nUser request: write a note"),
        TurnMessage::assistant(
            "{\"thoughts\":\"look first\",\"action\":\"list_dir\",\"args\":{\"path\":\".\"}}",
        ),
        TurnMessage::user("Observation: {\"result\":{\"entries\":[\"a.md\"]}}"),
        TurnMessage::assistant("{\"action\":\"read_file\",\"args\":{\"path\":\"a.md\"}}"),
    ];
    let fixtures = [
        Completion {
            model_id: None,
            message: "Observation: {\"result\":{\"content\":\"hi\"}}\n\nExecute the next step.",
            context: "Rules\n\nTools: list_dir, read_file, write_file",
            history: &history,
            max_tokens: 512,
            temperature: 0.2,
            stop: &[],
            prefix: "{",
        },
        Completion {
            model_id: None,
            message: "Execute the next step.",
            context: "Rules\n\nTools: read_file, write_file",
            history: &[],
            max_tokens: 512,
            temperature: 0.15,
            stop: &["\n\nObservation:", ""],
            prefix: "{",
        },
        Completion {
            model_id: Some(MODEL),
            message: "Plan the task.",
            context: "",
            history: &[],
            max_tokens: 1024,
            temperature: 0.0,
            stop: &[],
            prefix: "",
        },
        Completion {
            model_id: None,
            message: "Summarise the observation.",
            context: "Short answers only.",
            history: &[],
            max_tokens: 128,
            temperature: 0.7,
            stop: &["END"],
            prefix: "",
        },
    ];
    for completion in fixtures {
        let captured = through_gateway(&completion).await;
        let parts = CompletionParts::from_request(&captured);
        let stops = parts.stop_refs();
        let routed = parts.completion(completion.model_id, &stops);
        assert_eq!(
            serde_json::to_string(&transport.body(&completion)).unwrap(),
            serde_json::to_string(&transport.body(&routed)).unwrap(),
            "{}",
            completion.message
        );
    }
}

#[tokio::test]
async fn gateway_completion_transport_routes_direct_http_and_records_events() {
    use std::sync::Mutex;

    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |body: String| {
            let sink = Arc::clone(&sink);
            async move {
                sink.lock().unwrap().push(body);
                axum::Json(serde_json::json!({
                    "choices": [{"message": {"content": "\"action\":\"done\"}"}}]
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let endpoint = format!("http://{addr}/v1");
    let direct = OpenAiCompatTransport::new(&endpoint, MODEL, None).expect("transport");
    let completion = Completion {
        model_id: None,
        message: "Execute the next step.",
        context: "Rules",
        history: &[],
        max_tokens: 128,
        temperature: 0.1,
        stop: &["\n\nObservation:"],
        prefix: "{",
    };
    let direct_text = direct.complete(completion.clone()).await.unwrap();

    let backend: Arc<dyn ModelBackend> = Arc::new(OpenAiCompatBackend::new(direct.clone(), MODEL));
    let router: Arc<dyn ModelRouter> = Arc::new(OpenAiCompatRouter::new(backend));
    let gateway: Arc<dyn InferencePort> = Arc::new(InferenceGateway::new(router));
    let delegated = Arc::new(GatewayCompletionTransport::new("gateway-direct", gateway));
    let client = WorkerClient::new("http://127.0.0.1:1").with_direct_completion(delegated.clone());
    assert_eq!(client.completion_route(), "direct:gateway-direct");

    let routed_text = client.llm(completion).await.unwrap();
    assert_eq!(direct_text, routed_text);
    assert_eq!(routed_text, "{\"action\":\"done\"}");

    let recorded = seen.lock().unwrap().clone();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0], recorded[1]);
    let events = delegated.inference_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].engine, "openai_compatible");
}
