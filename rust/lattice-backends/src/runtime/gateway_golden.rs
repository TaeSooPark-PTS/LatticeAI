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
    BackendKind, GenerationRequest, ModelBackend, ModelRouter, ModelTier, RepeatPenalty,
    SamplingParams,
};
use serde_json::Value;

use super::gateway_wire::{chat_turn, wire_temperature};
use super::mlx::MlxPrompt;
use super::remote::{chat_body, ChatTurn, WireMessage};
use super::{Generation, ModelRuntime};

const MODEL: &str = "golden-model";

async fn through_gateway(generation: &Generation) -> GenerationRequest {
    let mut profile = mock_profile(MODEL, ModelTier::Slm);
    profile.backend = BackendKind::LlamaCpp;
    let scripted = Arc::new(ScriptedBackend::new(profile));
    scripted.push_text("ok");
    let backend: Arc<dyn ModelBackend> = scripted.clone();
    let router: Arc<dyn ModelRouter> =
        Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
    let gateway = Arc::new(InferenceGateway::new(router));
    let ctx = ExecContext::new(ExecContextInit {
        ids: ExecIds {
            run_id: RunId::new("golden"),
            session_id: "golden".into(),
            label: "golden".into(),
        },
        principal: Principal::local_owner(),
        workspace: WorkspaceScope {
            workspace_id: "personal".into(),
            root: None,
        },
        priority: Priority::Interactive,
        deadline: None,
        budget: Arc::new(BudgetCell::new(1_000_000, 10, 60_000)),
        trace: Arc::new(InMemoryTraceSink::new()),
        ports: Arc::new(Ports {
            inference: Some(gateway.clone()),
            ..Ports::default()
        }),
    });
    let mut request = InferenceRequest::from(generation);
    request.model = Some(ModelId::new(MODEL));
    gateway.infer(&ctx, request, None).await.unwrap();
    scripted.requests().pop().unwrap()
}

fn streamed(turn: ChatTurn) -> ChatTurn {
    ChatTurn {
        prefix: None,
        stop: Vec::new(),
        ..turn
    }
}

fn mlx_from_turn(turn: &ChatTurn) -> MlxPrompt {
    MlxPrompt {
        model_id: MODEL.into(),
        system: turn.system.clone(),
        message: turn.message.clone(),
        messages: turn.messages.clone(),
        prefix: turn.prefix.clone().filter(|prefix| !prefix.is_empty()),
        max_tokens: turn.max_tokens,
        temperature: turn.temperature,
        stop: turn.stop.clone(),
        image_path: None,
        sampling: turn.sampling.clone(),
    }
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn wire(role: &str, content: &str) -> WireMessage {
    WireMessage {
        role: role.into(),
        content: content.into(),
    }
}

fn fixtures() -> Vec<(&'static str, Generation)> {
    let plain = Generation::chat("What is a knowledge graph?");
    let mut cited = Generation::chat("Which store holds the ledger?");
    cited.context = Some("[1] The ledger lives in SQLite WAL.".into());
    let mut uncited = cited.clone();
    uncited.cite_sources = false;
    uncited.context = Some("Lattice notes: graphs and vectors.".into());
    let mut document = Generation::chat("Summarise the attached report.");
    document.document = true;
    document.context = Some("You write concise reports.".into());
    let mut constrained = Generation::chat("Return JSON.");
    constrained.prefix = Some("{".into());
    constrained.stop = vec!["\n\n".into(), String::new(), "END".into()];
    constrained.max_tokens = 512;
    constrained.temperature = 0.0;
    let mut first_turn = Generation::chat("what is the cache?");
    first_turn.context = Some("[1] cache doc".into());
    first_turn.context_in_turn = true;
    let mut follow_up = first_turn.clone();
    follow_up.message = "and the eviction policy?".into();
    follow_up.messages = vec![
        wire("user", "what is the cache?"),
        wire("assistant", "A bounded LRU [1]."),
    ];
    follow_up.temperature = 0.6;
    let mut tuned = follow_up.clone();
    tuned.sampling = Some(SamplingParams {
        top_p: 0.9,
        top_k: Some(40),
        min_p: Some(0.05),
        seed: Some(7),
        repeat_penalty: Some(RepeatPenalty {
            penalty: 1.1,
            last_n: Some(64),
        }),
        ..SamplingParams::default()
    });
    tuned.temperature = 0.15;
    vec![
        ("plain", plain),
        ("cited", cited),
        ("uncited", uncited),
        ("document", document),
        ("constrained", constrained),
        ("first_turn", first_turn),
        ("follow_up", follow_up),
        ("tuned", tuned),
    ]
}

#[tokio::test]
async fn gateway_requests_reproduce_the_legacy_wire_bytes() {
    for (name, generation) in fixtures() {
        let captured = through_gateway(&generation).await;
        let legacy = ModelRuntime::turn(&generation);
        let routed = chat_turn(&captured);
        for stream in [false, true] {
            let (legacy, routed) = if stream {
                (streamed(legacy.clone()), streamed(routed.clone()))
            } else {
                (legacy.clone(), routed.clone())
            };
            assert_eq!(
                String::from_utf8(bytes(&chat_body(MODEL, &legacy, stream))).unwrap(),
                String::from_utf8(bytes(&chat_body(MODEL, &routed, stream))).unwrap(),
                "{name} stream={stream}"
            );
        }
        let legacy_mlx = ModelRuntime::mlx_prompt(MODEL, &generation, None).body();
        let routed_mlx = mlx_from_turn(&routed).body();
        assert_eq!(
            String::from_utf8(bytes(&legacy_mlx)).unwrap(),
            String::from_utf8(bytes(&routed_mlx)).unwrap(),
            "{name} mlx"
        );
    }
}

#[tokio::test]
async fn explicit_wire_messages_keep_their_order_and_roles_through_the_gateway() {
    let mut generation = Generation::chat("ignored when messages are explicit");
    generation.messages = vec![
        wire("system", "Agent rules"),
        wire("user", "step one"),
        wire("assistant", "{\"tool\":\"read\"}"),
        wire("user", "Execute the next step."),
    ];
    let captured = through_gateway(&generation).await;
    let legacy = ModelRuntime::turn(&generation);
    let routed = chat_turn(&captured);
    assert_eq!(routed.messages, generation.messages);
    assert_eq!(
        bytes(&chat_body(MODEL, &legacy, false)),
        bytes(&chat_body(MODEL, &routed, false))
    );
}

#[test]
fn wire_temperature_keeps_the_shortest_decimal() {
    for value in [0.0, 0.15, 0.2, 0.6, 0.7, 1.0] {
        assert_eq!(wire_temperature(value as f32), value);
    }
}

#[tokio::test]
async fn a_grammar_reaches_the_server_that_can_hold_to_it() {
    let mut short = Generation::chat("Which one?");
    short.grammar = Some("root ::= \"1\" | \"2\"".into());
    short.max_tokens = 8;
    let turn = chat_turn(&through_gateway(&short).await);
    assert_eq!(turn.grammar, short.grammar);
    let body = chat_body(MODEL, &turn.clone().for_provider("llamacpp"), false);
    assert_eq!(body["grammar"], "root ::= \"1\" | \"2\"");
    assert_eq!(body["max_tokens"], 8);
    let body = chat_body(MODEL, &turn.for_provider("openai"), false);
    assert!(body.get("grammar").is_none());
}
