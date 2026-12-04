use std::sync::Arc;

use lattice_harness::gateway::InferenceGateway;
use lattice_harness::mock::{mock_profile, ScriptedBackend};
use lattice_harness::router::{CascadeRouter, RouterConfig};
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InMemoryTraceSink, InferencePort,
    InferenceRequest, Ports, Principal, Priority, WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendKind, GenerationRequest, ModelBackend, ModelRouter, ModelTier,
};

use super::CompletionParts;
use crate::seam::worker::{Completion, OpenAiCompatTransport};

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
    let transport = OpenAiCompatTransport::new("http://127.0.0.1:9/v1", MODEL, None);
    let fixtures = [
        Completion {
            model_id: None,
            message: "Execute the next step.",
            context: "Rules\n\nTools: read_file, write_file",
            max_tokens: 512,
            temperature: 0.15,
            stop: &["\n\nObservation:", ""],
            prefix: "{",
        },
        Completion {
            model_id: Some(MODEL),
            message: "Plan the task.",
            context: "",
            max_tokens: 1024,
            temperature: 0.0,
            stop: &[],
            prefix: "",
        },
        Completion {
            model_id: None,
            message: "Summarise the observation.",
            context: "Short answers only.",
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
