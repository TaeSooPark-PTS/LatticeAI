use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lattice_harness_api::adapter::{
    AdapterErrorReason, AdapterEvent, AdapterId, AdapterLease, AdapterSelection, AdapterUse,
    AttachRequest, AttachmentView, ExecutionTarget,
};
use lattice_harness_api::contract::{Version, ADAPTER, SWARM};
use lattice_harness_api::swarm::{
    Admission, RamGauge, SwarmError, SwarmEvent, SwarmPolicy, SwarmSpec, TaskState, TeammateSpec,
};
use lattice_harness_api::ActionCode;

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn adapter_selection_enforces_v1_limit_and_positive_scale() {
    assert!(AdapterSelection::empty().validate_v1().is_ok());
    let id = AdapterId::new("ko-review-tone").expect("valid id");
    let single = AdapterSelection::single(AdapterUse::unit(id.clone()));
    assert!(single.validate_v1().is_ok());

    let zero_scale = AdapterSelection::single(AdapterUse::new(id.clone(), 0));
    assert!(zero_scale.validate_v1().is_err());

    let too_many = AdapterSelection::from_uses(vec![
        AdapterUse::unit(id),
        AdapterUse::unit(AdapterId::from("second")),
    ]);
    assert!(too_many.validate_v1().is_err());
}

#[test]
fn adapter_lease_releases_wrapped_guard_on_drop() {
    let released = Arc::new(AtomicBool::new(false));
    {
        let lease = AdapterLease::with_guard(
            ExecutionTarget::base("qwen-4b", "llamacpp"),
            7,
            DropFlag(Arc::clone(&released)),
        );
        assert!(lease.matches_generation(7));
        assert!(!lease.matches_generation(8));
        assert!(!released.load(Ordering::SeqCst));
    }
    assert!(released.load(Ordering::SeqCst));
}

#[test]
fn error_reasons_match_http_status_action_code_and_terminology_rules() {
    let all = [
        (
            AdapterErrorReason::NotRegistered,
            403,
            ActionCode::PolicyDenied,
        ),
        (
            AdapterErrorReason::UntrustedSignature,
            403,
            ActionCode::PolicyDenied,
        ),
        (AdapterErrorReason::Revoked, 403, ActionCode::PolicyDenied),
        (
            AdapterErrorReason::WorkspaceMismatch,
            403,
            ActionCode::PolicyDenied,
        ),
        (
            AdapterErrorReason::StaleGeneration,
            409,
            ActionCode::InvalidRequest,
        ),
        (AdapterErrorReason::Busy, 409, ActionCode::InvalidRequest),
        (
            AdapterErrorReason::NotEvaluated,
            409,
            ActionCode::InvalidRequest,
        ),
        (
            AdapterErrorReason::NotAttached,
            409,
            ActionCode::InvalidRequest,
        ),
        (
            AdapterErrorReason::PinMismatch,
            409,
            ActionCode::ChecksumMismatch,
        ),
        (
            AdapterErrorReason::DigestMismatch,
            409,
            ActionCode::ChecksumMismatch,
        ),
        (
            AdapterErrorReason::BaseMismatch,
            409,
            ActionCode::ChecksumMismatch,
        ),
        (
            AdapterErrorReason::UnsupportedMethod,
            400,
            ActionCode::InvalidRequest,
        ),
        (
            AdapterErrorReason::UnsupportedEngine,
            400,
            ActionCode::InvalidRequest,
        ),
        (
            AdapterErrorReason::MalformedAdapter,
            400,
            ActionCode::InvalidRequest,
        ),
        (
            AdapterErrorReason::AdapterBudget,
            503,
            ActionCode::InsufficientMemory,
        ),
        (
            AdapterErrorReason::AdapterUnavailable,
            503,
            ActionCode::BackendOffline,
        ),
    ];

    for (reason, expected_status, expected_code) in all {
        assert_eq!(AdapterErrorReason::parse(reason.as_str()), Some(reason));
        assert_eq!(reason.http_status(), expected_status);
        assert_eq!(reason.action_code(), expected_code);
        let error = reason.to_actionable_error();
        assert_eq!(error.code, expected_code);
        assert_eq!(error.detail.as_deref(), Some(reason.as_str()));
        let explanation = error.explanation.expect("localized explanation");
        for visible in [&error.message, &explanation.en, &explanation.ko] {
            let lower = visible.to_ascii_lowercase();
            assert!(!lower.contains("lora"), "forbidden term in {visible}");
            assert!(!lower.contains("adapter"), "forbidden term in {visible}");
            assert!(!visible.contains("어댑터"), "forbidden term in {visible}");
        }
    }
}

#[test]
fn adapter_fixture_round_trips() {
    let raw = include_str!("../../fixtures/contracts/v16_3_adapter.json");
    let parsed: serde_json::Value = serde_json::from_str(raw).expect("valid fixture json");

    let attachment: AttachmentView =
        serde_json::from_value(parsed["attachment"].clone()).expect("attachment view");
    assert_eq!(
        serde_json::to_value(&attachment).expect("serialize attachment"),
        parsed["attachment"]
    );
    assert_eq!(attachment.target.adapters.len(), 1);

    let attach_req: AttachRequest =
        serde_json::from_value(parsed["attach_request"].clone()).expect("attach request");
    assert_eq!(
        serde_json::to_value(&attach_req).expect("serialize attach request"),
        parsed["attach_request"]
    );

    let event: AdapterEvent =
        serde_json::from_value(parsed["blocked_event"].clone()).expect("blocked event");
    assert_eq!(event.seq(), 42);
    assert_eq!(event.generation(), 3);
    assert_eq!(
        serde_json::to_value(&event).expect("serialize event"),
        parsed["blocked_event"]
    );
    assert_eq!(ADAPTER.current, Version::new(1, 0));
}

#[test]
fn missing_adapters_field_defaults_to_base_model() {
    let teammate: TeammateSpec = serde_json::from_value(serde_json::json!({
        "teammate_id": "tm-base",
        "model_id": "qwen2.5-3b",
        "engine": "llamacpp",
        "count": 2
    }))
    .expect("teammate without adapters");
    assert!(teammate.adapters.is_empty());
    assert_eq!(
        teammate.execution_target(),
        ExecutionTarget::base("qwen2.5-3b", "llamacpp")
    );
}

#[test]
fn swarm_policy_defaults_match_spec() {
    let policy = SwarmPolicy::default();
    assert_eq!(policy.max_workers, 4);
    assert_eq!(policy.max_attempts, 2);
    assert_eq!(policy.task_timeout_ms, 300_000);
    let parsed: SwarmPolicy = serde_json::from_str("{}").expect("empty policy json");
    assert_eq!(parsed, policy);
}

#[test]
fn unavailable_adapter_blocks_without_retry() {
    let err = SwarmError::AdapterUnavailable {
        adapter: AdapterId::from("ko-review-tone"),
        reason: "pin_mismatch".into(),
    };
    assert!(!err.is_retryable());
    assert_eq!(err.resulting_state(), TaskState::Blocked);
    assert!(SwarmError::EngineLost.is_retryable());
    assert!(SwarmError::TimedOut.is_retryable());
    assert_eq!(
        SwarmError::LoadPreempted.resulting_state(),
        TaskState::Queued
    );
}

#[test]
fn swarm_types_round_trip_against_fixture() {
    let raw = include_str!("../../fixtures/contracts/v16_3_swarm.json");
    let parsed: serde_json::Value = serde_json::from_str(raw).expect("valid swarm fixture");

    let spec: SwarmSpec = serde_json::from_value(parsed["spec"].clone()).expect("swarm spec");
    assert_eq!(
        serde_json::to_value(&spec).expect("serialize spec"),
        parsed["spec"]
    );

    let admission: Admission =
        serde_json::from_value(parsed["admission"].clone()).expect("admission");
    assert_eq!(
        serde_json::to_value(admission).expect("serialize admission"),
        parsed["admission"]
    );

    let gauge: RamGauge = serde_json::from_value(parsed["gauge"].clone()).expect("ram gauge");
    assert_eq!(
        serde_json::to_value(&gauge).expect("serialize gauge"),
        parsed["gauge"]
    );

    let events: Vec<SwarmEvent> =
        serde_json::from_value(parsed["events"].clone()).expect("swarm events");
    assert_eq!(
        serde_json::to_value(&events).expect("serialize events"),
        parsed["events"]
    );
    assert_eq!(
        events.iter().map(SwarmEvent::seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(SWARM.current, Version::new(1, 0));
}
