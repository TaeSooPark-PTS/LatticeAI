use std::collections::BTreeMap;
use std::sync::Arc;

use lattice_agent::kernel::multi_agent_runner::{
    MultiAgentRunConfig, MultiAgentRunner, RoleClaim, RoleOutput, RoleWorker, RunnerRole, ToolUse,
    VerifierVerdict,
};
use serde_json::json;

#[tokio::test]
async fn five_role_parallel_blackboard_conflicts_and_verifier_gating_work() {
    let config = MultiAgentRunConfig::new("ma-run-1", "Synthesize architecture plan", "personal")
        .with_max_budget_steps(20);
    let runner = MultiAgentRunner::new(config);
    let mut rx = runner.subscribe();

    let worker: RoleWorker = Arc::new(|req| {
        Box::pin(async move {
            req.step(json!({"stage": req.role.as_str()}));
            let out = match req.role {
                RunnerRole::Researcher => RoleOutput {
                    summary: "Indexed evidence".into(),
                    artifact: json!({"sources": ["doc-1"]}),
                    tool_uses: vec![ToolUse {
                        tool: "knowledge_search".into(),
                        est_tokens: 120,
                    }],
                    sources: vec!["doc-1".into()],
                    ..RoleOutput::default()
                },
                RunnerRole::Planner => RoleOutput {
                    summary: "Ordered wave plan".into(),
                    artifact: json!({"steps": 3}),
                    ..RoleOutput::default()
                },
                RunnerRole::Builder => RoleOutput {
                    summary: "Implemented patch cleanly".into(),
                    artifact: json!({"target": "engine.rs", "status": "ok"}),
                    claims: vec![RoleClaim {
                        key: "latency_ms".into(),
                        value: "8".into(),
                        critical: true,
                        sources: vec!["bench-1".into()],
                    }],
                    ..RoleOutput::default()
                },
                RunnerRole::Reviewer => RoleOutput {
                    summary: "Reviewed patch".into(),
                    artifact: json!({"review": "ok"}),
                    claims: vec![RoleClaim {
                        key: "latency_ms".into(),
                        value: "12".into(),
                        critical: true,
                        sources: vec!["bench-2".into()],
                    }],
                    ..RoleOutput::default()
                },
                RunnerRole::Verifier => RoleOutput {
                    summary: "Resolved conflict & verified".into(),
                    verdict: Some(VerifierVerdict::Verified),
                    resolutions: BTreeMap::from([(
                        "ma-run-1:conflict:latency_ms".into(),
                        "Verified median 10ms across runs".into(),
                    )]),
                    ..RoleOutput::default()
                },
            };
            Ok(out)
        })
    });

    let snapshot = runner.run(worker).await;
    assert_eq!(snapshot.status, "completed");
    assert_eq!(
        snapshot.final_answer.as_deref(),
        Some("Implemented patch cleanly")
    );
    assert_eq!(snapshot.roles.len(), 5);
    assert!(!snapshot.blackboard.is_empty());
    assert!(!snapshot.conflicts.is_empty());

    let mut seen_events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        seen_events.push(ev.name().to_string());
    }
    assert!(seen_events.contains(&"role_started".to_string()));
    assert!(seen_events.contains(&"conflict_detected".to_string()));
    assert!(seen_events.contains(&"run_completed".to_string()));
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
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            Ok(RoleOutput {
                summary: "partial".into(),
                ..RoleOutput::default()
            })
        })
    });
    let cancelled = cancel_runner.run(worker).await;
    assert_eq!(cancelled.status, "cancelled");

    let mut no_verifier_cfg =
        MultiAgentRunConfig::new("ma-no-verif", "Unverified build", "personal");
    no_verifier_cfg.roles = vec![RunnerRole::Researcher, RunnerRole::Builder];
    let nv_runner = MultiAgentRunner::new(no_verifier_cfg);
    let nv_snap = nv_runner
        .run(Arc::new(|_| {
            Box::pin(async {
                Ok(RoleOutput {
                    summary: "unverified output".into(),
                    ..RoleOutput::default()
                })
            })
        }))
        .await;
    assert_eq!(nv_snap.status, "needs_review");
    assert!(nv_snap.final_answer.is_none());
}
