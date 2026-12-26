use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use lattice_agent::kernel::multi_agent_runner::{
    MultiAgentRunConfig, MultiAgentRunView, MultiAgentRunner, RoleClaim, RoleMode, RoleOutput,
    RoleWorker, RunnerRole, ToolUse, VerifierVerdict,
};
use serde_json::json;

fn receipt(role: RunnerRole) -> String {
    format!("receipt:{}", role.as_str())
}

fn live_output(role: RunnerRole, summary: &str) -> RoleOutput {
    RoleOutput {
        mode: RoleMode::Live,
        summary: summary.into(),
        tool_uses: vec![ToolUse {
            tool: "knowledge_search".into(),
            est_tokens: 120,
            receipt: Some(receipt(role)),
        }],
        sources: vec![receipt(role)],
        ..RoleOutput::default()
    }
}

fn scripted(verifier: impl Fn() -> RoleOutput + Send + Sync + 'static) -> RoleWorker {
    let verifier = Arc::new(verifier);
    Arc::new(move |req| {
        let verifier = Arc::clone(&verifier);
        Box::pin(async move {
            req.step(json!({"stage": req.role.as_str()}));
            Ok(match req.role {
                RunnerRole::Verifier => verifier(),
                role => live_output(role, &format!("{} done", role.as_str())),
            })
        })
    })
}

fn verified_citing(roles: &[RunnerRole]) -> RoleOutput {
    RoleOutput {
        source_support: Some("source:fixture".into()),
        verdict: Some(VerifierVerdict::Verified),
        sources: roles.iter().map(|role| receipt(*role)).collect(),
        ..live_output(RunnerRole::Verifier, "verified")
    }
}

async fn run(id: &str, worker: RoleWorker) -> MultiAgentRunView {
    MultiAgentRunner::new(MultiAgentRunConfig::new(id, "Ship the plan", "personal"))
        .run(worker)
        .await
}

fn role_mode(view: &MultiAgentRunView, role: RunnerRole) -> Option<RoleMode> {
    view.roles
        .iter()
        .find(|r| r.role == role)
        .and_then(|r| r.mode)
}

#[tokio::test]
async fn five_role_parallel_blackboard_conflicts_and_evidence_gated_verification() {
    let config = MultiAgentRunConfig::new("ma-run-1", "Synthesize architecture plan", "personal")
        .with_max_budget_steps(20);
    let runner = MultiAgentRunner::new(config);
    let mut rx = runner.subscribe();

    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            req.step(json!({"stage": req.role.as_str()}));
            let claim = |value: &str, source: &str| RoleClaim {
                key: "latency_ms".into(),
                value: value.into(),
                critical: true,
                sources: vec![source.into()],
            };
            let out = match req.role {
                RunnerRole::Builder => RoleOutput {
                    claims: vec![claim("8", "bench-1")],
                    artifact: json!({"target": "engine.rs", "status": "ok"}),
                    ..live_output(RunnerRole::Builder, "Implemented patch cleanly")
                },
                RunnerRole::Reviewer => RoleOutput {
                    claims: vec![claim("12", "bench-2")],
                    ..live_output(RunnerRole::Reviewer, "Reviewed patch")
                },
                RunnerRole::Verifier => RoleOutput {
                    source_support: Some("source:fixture".into()),
                    verdict: Some(VerifierVerdict::Verified),
                    sources: vec!["bench-1".into(), receipt(RunnerRole::Builder)],
                    resolutions: BTreeMap::from([(
                        "ma-run-1:conflict:latency_ms".into(),
                        "bench-1 and bench-2 give a median of 10ms".into(),
                    )]),
                    ..live_output(RunnerRole::Verifier, "Resolved conflict & verified")
                },
                role => live_output(role, &format!("{} done", role.as_str())),
            };
            Ok(out)
        })
    });

    let snapshot = runner.run(worker).await;
    assert_eq!(snapshot.status, "completed", "{:?}", snapshot.review_reason);
    assert_eq!(
        snapshot.final_answer.as_deref(),
        Some("Implemented patch cleanly")
    );
    assert_eq!(snapshot.roles.len(), 5);
    assert!(snapshot
        .roles
        .iter()
        .all(|role| role.mode == Some(RoleMode::Live)));
    assert!(!snapshot.blackboard.is_empty());
    assert!(!snapshot.conflicts.is_empty());
    let report = snapshot.verification.expect("verification report");
    assert_eq!(report.verdict, VerifierVerdict::Verified);

    let mut seen_events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        seen_events.push(ev.name().to_string());
    }
    assert!(seen_events.contains(&"role_started".to_string()));
    assert!(seen_events.contains(&"conflict_detected".to_string()));
    assert!(seen_events.contains(&"run_completed".to_string()));
}

#[tokio::test]
async fn a_verifier_that_only_says_verified_without_evidence_needs_review() {
    let view = run(
        "ma-blind",
        scripted(|| RoleOutput {
            verdict: Some(VerifierVerdict::Verified),
            sources: Vec::new(),
            ..live_output(RunnerRole::Verifier, "Looks good to me")
        }),
    )
    .await;
    assert_eq!(view.status, "needs_review");
    assert!(view.final_answer.is_none());
    let reason = view.review_reason.unwrap_or_default();
    assert!(reason.contains("cited no evidence"), "{reason}");
}

#[tokio::test]
async fn an_explicit_rejection_is_preserved_as_rejected() {
    let view = run(
        "ma-reject",
        scripted(|| RoleOutput {
            verdict: Some(VerifierVerdict::Rejected),
            ..verified_citing(&[RunnerRole::Builder])
        }),
    )
    .await;
    assert_eq!(view.status, "rejected");
    assert_eq!(
        view.verification.map(|report| report.verdict),
        Some(VerifierVerdict::Rejected)
    );
    assert!(view.final_answer.is_none());
}

#[tokio::test]
async fn live_success_with_cited_receipts_completes() {
    let view = run(
        "ma-live",
        scripted(|| verified_citing(&[RunnerRole::Builder, RunnerRole::Reviewer])),
    )
    .await;
    assert_eq!(view.status, "completed", "{:?}", view.review_reason);
    assert_eq!(role_mode(&view, RunnerRole::Verifier), Some(RoleMode::Live));
}

#[tokio::test]
async fn a_wrong_calculation_of_a_role_is_marked_before_others_read_it() {
    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move { Ok(live_output(req.role, "The total is 12 * 12 = 145.")) })
    });
    let view = run("ma-sum", worker).await;
    let builder = view
        .roles
        .iter()
        .find(|role| role.role == RunnerRole::Builder)
        .and_then(|role| role.summary.clone())
        .expect("builder summary");
    assert!(builder.contains("144"), "{builder}");
}

#[tokio::test]
async fn a_missing_model_stops_the_run_as_unavailable() {
    let worker: RoleWorker = Arc::new(|_req| {
        Box::pin(async {
            Ok(RoleOutput {
                mode: RoleMode::Unavailable,
                summary: "no live model is loaded".into(),
                ..RoleOutput::default()
            })
        })
    });
    let view = run("ma-absent", worker).await;
    assert_eq!(view.status, "failed");
    assert_eq!(
        role_mode(&view, RunnerRole::Researcher),
        Some(RoleMode::Unavailable)
    );
    assert!(view
        .roles
        .iter()
        .any(|role| role.role == RunnerRole::Researcher && role.status == "unavailable"));
    assert!(view.final_answer.is_none());
}

#[tokio::test]
async fn an_empty_live_output_is_an_error_not_a_success() {
    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            let mut out = live_output(req.role, "ok");
            if req.role == RunnerRole::Planner {
                out.summary = "   ".into();
            }
            Ok(out)
        })
    });
    let view = run("ma-empty", worker).await;
    assert_eq!(view.status, "failed");
    assert_eq!(role_mode(&view, RunnerRole::Planner), Some(RoleMode::Error));
}

#[tokio::test]
async fn a_partial_failure_in_a_parallel_role_fails_the_run() {
    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            if req.role == RunnerRole::Reviewer {
                return Err("model call failed: connection reset".to_string());
            }
            Ok(match req.role {
                RunnerRole::Verifier => verified_citing(&[RunnerRole::Builder]),
                role => live_output(role, "done"),
            })
        })
    });
    let view = run("ma-partial", worker).await;
    assert_eq!(view.status, "failed");
    assert_eq!(
        role_mode(&view, RunnerRole::Reviewer),
        Some(RoleMode::Error)
    );
    assert_ne!(
        view.roles
            .iter()
            .find(|r| r.role == RunnerRole::Verifier)
            .map(|r| r.status.as_str()),
        Some("completed")
    );
}

#[tokio::test]
async fn a_role_that_times_out_needs_review() {
    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            if req.role == RunnerRole::Verifier {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            Ok(verified_citing(&[RunnerRole::Builder]))
        })
    });
    let runner = MultiAgentRunner::new(
        MultiAgentRunConfig::new("ma-timeout", "Slow verifier", "personal")
            .with_role_timeout(Duration::from_millis(50)),
    );
    let view = runner.run(worker).await;
    assert_eq!(view.status, "needs_review");
    assert!(view.review_reason.unwrap_or_default().contains("timed out"));
}

#[tokio::test]
async fn mock_outputs_cannot_produce_receipts_or_approval() {
    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            let mut out = match req.role {
                RunnerRole::Verifier => verified_citing(&[RunnerRole::Builder]),
                role => live_output(role, "mocked"),
            };
            out.mode = RoleMode::Mock;
            Ok(out)
        })
    });
    let view = run("ma-mock", worker).await;
    assert_eq!(view.status, "needs_review");
    assert!(view.final_answer.is_none());
    assert!(view
        .roles
        .iter()
        .all(|role| role.mode == Some(RoleMode::Mock)));
    let reason = view.review_reason.unwrap_or_default();
    assert!(reason.contains("mock"), "{reason}");
}

#[tokio::test]
async fn cooperative_cancel_and_missing_verifier_fail_closed() {
    let cancel_cfg = MultiAgentRunConfig::new("ma-cancel", "Slow task", "personal");
    let cancel_runner = Arc::new(MultiAgentRunner::new(cancel_cfg));
    let trigger = cancel_runner.clone();
    let worker: RoleWorker = Arc::new(move |req| {
        let trigger = trigger.clone();
        Box::pin(async move {
            if req.role == RunnerRole::Researcher {
                trigger.cancel();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok(live_output(req.role, "partial"))
        })
    });
    let cancelled = cancel_runner.run(worker).await;
    assert_eq!(cancelled.status, "cancelled");
    assert!(cancel_runner.is_finished());

    let mut no_verifier_cfg =
        MultiAgentRunConfig::new("ma-no-verif", "Unverified build", "personal");
    no_verifier_cfg.roles = vec![RunnerRole::Researcher, RunnerRole::Builder];
    let nv_runner = MultiAgentRunner::new(no_verifier_cfg);
    let nv_snap = nv_runner
        .run(Arc::new(|req| {
            Box::pin(async move { Ok(live_output(req.role, "unverified output")) })
        }))
        .await;
    assert_eq!(nv_snap.status, "needs_review");
    assert!(nv_snap.final_answer.is_none());
}
