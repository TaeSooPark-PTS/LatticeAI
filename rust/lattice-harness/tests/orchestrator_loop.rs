use std::sync::Arc;

use lattice_harness::api::eval::{RunStatus, TrajectoryEvent};
use lattice_harness::api::exec::{ExecContext, Principal, Priority, RunScope, WorkspaceScope};
use lattice_harness::api::ids::RunId;
use lattice_harness::api::model::{ContentPart, ModelBackend, ModelTier, PromptCaching, Role};
use lattice_harness::api::security::RiskLevel;
use lattice_harness::api::tool::{ToolStatus, Verdict};
use lattice_harness::api::HarnessError;
use lattice_harness::breaker::BreakerConfig;
use lattice_harness::mock::{
    mock_profile, mock_tool, AllowAllPolicy, CollectingTrajectory, FixedVerifier, InMemoryMemory,
    ScriptedBackend, StaticRegistry, StaticRouter,
};
use lattice_harness::model_gateway::InferenceGateway;
use lattice_harness::orchestrator::{
    Orchestrator, OrchestratorConfig, OrchestratorDeps, TaskRequest,
};
use lattice_harness::runtime::CancelToken;
use serde_json::json;

fn registry() -> StaticRegistry {
    StaticRegistry::default()
        .with(mock_tool("read_file", RiskLevel::ReadOnly, |invocation| {
            Ok(format!(
                "contents of {}",
                invocation.arguments["path"].as_str().unwrap_or("?")
            ))
        }))
        .with(mock_tool("flaky", RiskLevel::ReadOnly, |_| {
            Err(HarnessError::tool("flaky", "always fails", false))
        }))
}

fn deps(backends: Vec<Arc<ScriptedBackend>>) -> OrchestratorDeps {
    let lanes: Vec<Arc<dyn ModelBackend>> = backends
        .into_iter()
        .map(|backend| backend as Arc<dyn ModelBackend>)
        .collect();
    OrchestratorDeps::new(
        Arc::new(StaticRouter::new(lanes)),
        Arc::new(registry()),
        Arc::new(AllowAllPolicy),
    )
}

fn exec(workspace: &str, router: StaticRouter) -> ExecContext {
    let workspace = WorkspaceScope {
        workspace_id: workspace.into(),
        root: None,
    };
    let scope =
        RunScope::new("run-1", "test", Principal::local_owner(), workspace).with_session("s");
    ExecContext::detached(scope, Priority::Interactive)
        .with_inference(Arc::new(InferenceGateway::new(Arc::new(router))))
}

/// Runs one answer in a workspace and returns the keys it cached ahead and generated under.
async fn cache_keys(workspace: Option<&str>, tools: StaticRegistry) -> (Vec<String>, String) {
    let mut profile = mock_profile("local", ModelTier::Slm);
    profile.prompt_caching = PromptCaching::KvPrefix;
    let backend = Arc::new(ScriptedBackend::new(profile));
    backend.push_text("Done.");
    let mut deps = deps(vec![backend.clone()]);
    deps.tools = Arc::new(tools);
    let mut orchestrator = Orchestrator::new(deps, config());
    if let Some(workspace) = workspace {
        let router = StaticRouter::new(vec![backend.clone() as Arc<dyn ModelBackend>]);
        orchestrator = orchestrator.within(exec(workspace, router));
    }
    let request = TaskRequest::new(RunId::new("run-1"), "Say done");
    let outcome = orchestrator.run(request, CancelToken::new()).await;
    assert_eq!(outcome.expect("outcome").status, RunStatus::Succeeded);
    (backend.prewarmed(), backend.requests()[0].cache_key.clone())
}

#[tokio::test]
async fn a_run_warms_the_cache_only_for_its_own_workspace() {
    let (warmed, generated) = cache_keys(Some("ws-1"), registry()).await;
    assert_eq!(warmed, vec![generated.clone()]);
    let (_, again) = cache_keys(Some("ws-1"), registry()).await;
    assert_eq!(again, generated);
    let (other_warmed, other) = cache_keys(Some("ws-2"), registry()).await;
    assert_ne!(other, generated);
    assert!(!other_warmed.contains(&generated));
}

#[tokio::test]
async fn a_run_without_a_scope_leaves_nothing_in_the_cache() {
    let (warmed, generated) = cache_keys(None, registry()).await;
    assert!(warmed.is_empty());
    assert_eq!(generated, "");
}

#[tokio::test]
async fn a_prefix_with_a_tool_described_by_someone_else_is_not_warmed() {
    let external = mock_tool("mcp.shop.buy", RiskLevel::ReadOnly, |_| Ok(String::new()));
    let (warmed, generated) = cache_keys(Some("ws-1"), registry().with(external)).await;
    assert!(warmed.is_empty());
    assert_ne!(generated, cache_keys(Some("ws-1"), registry()).await.1);
}

fn config() -> OrchestratorConfig {
    OrchestratorConfig {
        verify: false,
        ..OrchestratorConfig::default()
    }
}

#[tokio::test]
async fn a_tool_call_then_a_final_answer_succeeds_with_a_stable_prefix() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    backend
        .push_tool_calls(vec![("read_file", json!({"path": "notes.md"}))])
        .push_text("The notes say hello.");
    let trajectory = Arc::new(CollectingTrajectory::default());
    let memory = Arc::new(InMemoryMemory::default());
    let mut deps = deps(vec![backend.clone()]);
    deps.trajectory = Some(trajectory.clone());
    deps.memory = Some(memory.clone());
    let outcome = Orchestrator::new(deps, config())
        .run(
            TaskRequest::new(RunId::new("run-1"), "Summarise notes.md"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");

    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert_eq!(outcome.answer, "The notes say hello.");
    assert_eq!(outcome.steps, 2);
    assert_eq!(outcome.tool_reports.len(), 1);
    assert_eq!(outcome.tool_reports[0].status, ToolStatus::Ok);

    let requests = backend.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].cache_key, requests[1].cache_key);
    assert_eq!(
        requests[0].messages[..requests[0].stable_prefix_messages],
        requests[1].messages[..requests[1].stable_prefix_messages]
    );
    let first_len = requests[0].messages.len();
    assert_eq!(
        requests[0].messages[first_len - 1].joined_text(),
        requests[1].messages[first_len - 1].joined_text()
    );
    let last = requests[1].messages.last().expect("tool result");
    assert_eq!(last.role, Role::Tool);
    assert!(matches!(
        &last.parts[0],
        ContentPart::ToolResult { content, is_error: false, .. } if content == "contents of notes.md"
    ));
    assert_eq!(requests[0].tools.len(), 2);

    let events = trajectory.events();
    assert!(matches!(
        events.first(),
        Some(TrajectoryEvent::RunStarted { .. })
    ));
    assert!(matches!(
        events.last(),
        Some(TrajectoryEvent::RunFinished {
            status: RunStatus::Succeeded,
            ..
        })
    ));
    let sequences: Vec<u64> = trajectory
        .records()
        .iter()
        .map(|record| record.sequence)
        .collect();
    assert!(sequences.windows(2).all(|pair| pair[0] < pair[1]));
    let episodes = memory.episodes();
    assert_eq!(episodes.len(), 1);
    assert!(episodes[0].success);
}

#[tokio::test]
async fn identical_tool_failures_escalate_to_the_next_model() {
    let weak = Arc::new(ScriptedBackend::new(mock_profile("weak", ModelTier::Slm)));
    weak.push_tool_calls(vec![("flaky", json!({"n": 1}))])
        .push_tool_calls(vec![("flaky", json!({"n": 1}))]);
    let strong = Arc::new(ScriptedBackend::new(mock_profile(
        "strong",
        ModelTier::Frontier,
    )));
    strong.push_text("Recovered without the flaky tool.");
    let mut config = config();
    config.breaker = BreakerConfig {
        switch_after: 9,
        escalate_after: 2,
        abort_after: 5,
        total_failure_cap: 12,
    };
    let outcome = Orchestrator::new(deps(vec![weak.clone(), strong.clone()]), config)
        .run(
            TaskRequest::new(RunId::new("run-2"), "Do the thing"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");

    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert_eq!(
        outcome
            .models_used
            .iter()
            .map(|model| model.as_str())
            .collect::<Vec<&str>>(),
        vec!["weak", "strong"]
    );
    assert_eq!(weak.requests().len(), 2);
    assert_eq!(strong.requests().len(), 1);
    assert_eq!(outcome.tool_reports.len(), 2);
    assert!(outcome
        .tool_reports
        .iter()
        .all(|report| report.status == ToolStatus::Failed));
}

#[tokio::test]
async fn a_wrong_calculation_in_the_answer_is_marked() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    backend.push_text("The total is 12 * 12 = 145.");
    let outcome = Orchestrator::new(deps(vec![backend]), OrchestratorConfig::default())
        .run(
            TaskRequest::new(RunId::new("run-sum"), "Add it up"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");
    assert!(outcome.answer.starts_with("The total is 12 * 12 = 145 ["));
    assert!(outcome.answer.contains("144"), "{}", outcome.answer);
}

#[tokio::test]
async fn an_unreachable_verifier_resolves_to_needs_review() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    backend.push_text("Everything is done.");
    let mut deps = deps(vec![backend]);
    deps.verifier = Some(Arc::new(FixedVerifier::new(vec![Err(
        HarnessError::backend("verifier", "offline", true),
    )])));
    let outcome = Orchestrator::new(deps, OrchestratorConfig::default())
        .run(
            TaskRequest::new(RunId::new("run-3"), "Finish up"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");
    assert_eq!(outcome.status, RunStatus::NeedsReview);
    assert_eq!(outcome.answer, "Everything is done.");
}

#[tokio::test]
async fn a_failed_verification_is_retried_and_then_passes() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    backend
        .push_text("First attempt.")
        .push_text("Second attempt.");
    let mut deps = deps(vec![backend.clone()]);
    deps.verifier = Some(Arc::new(FixedVerifier::new(vec![
        Ok(Verdict::Fail),
        Ok(Verdict::Pass),
    ])));
    let outcome = Orchestrator::new(deps, OrchestratorConfig::default())
        .run(
            TaskRequest::new(RunId::new("run-4"), "Answer carefully"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");
    assert_eq!(outcome.status, RunStatus::Succeeded);
    assert_eq!(outcome.answer, "Second attempt.");
    let second = &backend.requests()[1];
    assert!(second
        .messages
        .last()
        .expect("feedback")
        .joined_text()
        .starts_with("Verification failed"));
}

#[tokio::test]
async fn an_exhausted_step_budget_and_a_cancelled_run_never_report_success() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    for index in 0..3 {
        backend.push_tool_calls(vec![(
            "read_file",
            json!({"path": format!("f{index}.txt")}),
        )]);
    }
    let mut limited = config();
    limited.max_steps = 3;
    let outcome = Orchestrator::new(deps(vec![backend]), limited)
        .run(
            TaskRequest::new(RunId::new("run-5"), "Read everything"),
            CancelToken::new(),
        )
        .await
        .expect("outcome");
    assert_eq!(outcome.status, RunStatus::NeedsReview);
    assert_eq!(
        outcome.stop_reason.as_deref(),
        Some("step budget exhausted")
    );

    let idle = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    let cancel = CancelToken::new();
    cancel.cancel();
    let outcome = Orchestrator::new(deps(vec![idle.clone()]), config())
        .run(
            TaskRequest::new(RunId::new("run-6"), "Never starts"),
            cancel,
        )
        .await
        .expect("outcome");
    assert_eq!(outcome.status, RunStatus::Cancelled);
    assert!(idle.requests().is_empty());
}
