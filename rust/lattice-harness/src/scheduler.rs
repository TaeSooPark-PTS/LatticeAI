use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_harness_api::eval::TrajectoryEvent;
use lattice_harness_api::ids::{NodeId, RunId};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, ApprovalBroker, ApprovalOutcome, AutonomyMode, PolicyDecision,
    PolicyEngine, ProcessRole,
};
use lattice_harness_api::tool::{
    ArgBinding, DagNode, DagReport, NodeReport, ResourceClaim, Tool, ToolDag, ToolDescriptor,
    ToolInvocation, ToolRegistry, ToolReport, ToolStatus,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::breaker::signature;
use crate::compaction::OutputCompactor;
use crate::{runtime::CancelToken, runtime::TrajectoryRecorder};
use lattice_base::runtime::now_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerConfig {
    pub max_parallel: usize,
    pub default_timeout_ms: u64,
    pub default_output_tokens: u32,
    pub max_attempts: u32,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_parallel: 4,
            default_timeout_ms: 30_000,
            default_output_tokens: 2_000,
            max_attempts: 2,
        }
    }
}

#[derive(Clone)]
pub struct SchedulerDeps {
    pub registry: Arc<dyn ToolRegistry>,
    pub policy: Arc<dyn PolicyEngine>,
    pub approvals: Option<Arc<dyn ApprovalBroker>>,
    pub compactor: Arc<OutputCompactor>,
    pub recorder: Arc<TrajectoryRecorder>,
    pub actor: ProcessRole,
    pub autonomy: AutonomyMode,
}

pub struct DagScheduler {
    deps: SchedulerDeps,
    config: SchedulerConfig,
}

struct Prepared {
    node: DagNode,
    tool: Arc<dyn Tool>,
    descriptor: ToolDescriptor,
    arguments: Value,
}

enum Gate {
    Proceed,
    Stop(ToolStatus, HarnessError),
}

fn invalid_dag(detail: impl Into<String>) -> HarnessError {
    HarnessError::InvalidDag {
        detail: detail.into(),
    }
}

pub fn validate_dag(dag: &ToolDag) -> HarnessResult<()> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for node in &dag.nodes {
        if !ids.insert(node.id.as_str().to_string()) {
            return Err(invalid_dag(format!("duplicate node {}", node.id)));
        }
    }
    let mut remaining: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for node in &dag.nodes {
        let mut dependencies: BTreeSet<String> = BTreeSet::new();
        for dependency in &node.depends_on {
            if dependency == &node.id {
                return Err(invalid_dag(format!("node {} depends on itself", node.id)));
            }
            if !ids.contains(dependency.as_str()) {
                return Err(invalid_dag(format!(
                    "node {} depends on unknown node {dependency}",
                    node.id
                )));
            }
            dependencies.insert(dependency.as_str().to_string());
        }
        for binding in node.bindings.values() {
            if let ArgBinding::Node { node: source, .. } = binding {
                if !node.depends_on.contains(source) {
                    return Err(invalid_dag(format!(
                        "node {} binds to {source} without depending on it",
                        node.id
                    )));
                }
            }
        }
        remaining.insert(node.id.as_str().to_string(), dependencies);
    }
    loop {
        let ready: Vec<String> = remaining
            .iter()
            .filter(|(_, dependencies)| dependencies.is_empty())
            .map(|(id, _)| id.clone())
            .collect();
        if ready.is_empty() {
            break;
        }
        for id in &ready {
            remaining.remove(id);
        }
        for dependencies in remaining.values_mut() {
            for id in &ready {
                dependencies.remove(id);
            }
        }
    }
    if remaining.is_empty() {
        Ok(())
    } else {
        Err(invalid_dag(format!(
            "cycle among nodes {}",
            remaining
                .keys()
                .cloned()
                .collect::<Vec<String>>()
                .join(", ")
        )))
    }
}

fn resources_overlap(left: &str, right: &str) -> bool {
    if left == "*" || right == "*" || left == right {
        return true;
    }
    let left = left.trim_end_matches('/');
    let right = right.trim_end_matches('/');
    left == right
        || left.starts_with(&format!("{right}/"))
        || right.starts_with(&format!("{left}/"))
}

pub fn claims_conflict(left: &ResourceClaim, right: &ResourceClaim) -> bool {
    let touches = |writes: &[String], others: &[String]| {
        writes
            .iter()
            .any(|write| others.iter().any(|other| resources_overlap(write, other)))
    };
    touches(&left.writes, &right.writes)
        || touches(&left.writes, &right.reads)
        || touches(&right.writes, &left.reads)
}

fn resolve_arguments(node: &DagNode, done: &BTreeMap<NodeId, NodeReport>) -> HarnessResult<Value> {
    let mut arguments = match &node.arguments {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        other => {
            let mut map = Map::new();
            map.insert("input".to_string(), other.clone());
            map
        }
    };
    for (key, binding) in &node.bindings {
        let value = match binding {
            ArgBinding::Literal { value } => value.clone(),
            ArgBinding::Node {
                node: source,
                pointer,
            } => {
                let output = done
                    .get(source)
                    .and_then(|report| report.report.output.as_ref())
                    .ok_or_else(|| {
                        HarnessError::invalid(format!("node {source} produced no output"))
                    })?;
                let root = output
                    .structured
                    .clone()
                    .unwrap_or_else(|| Value::String(output.content.clone()));
                if pointer.is_empty() {
                    root
                } else {
                    root.pointer(pointer).cloned().ok_or_else(|| {
                        HarnessError::invalid(format!(
                            "pointer {pointer} is missing in the output of {source}"
                        ))
                    })?
                }
            }
        };
        arguments.insert(key.clone(), value);
    }
    Ok(Value::Object(arguments))
}

fn stopped(invocation: ToolInvocation, status: ToolStatus, error: HarnessError) -> ToolReport {
    let signature = match status {
        ToolStatus::Failed | ToolStatus::TimedOut | ToolStatus::Denied => Some(signature(
            "tool",
            &invocation.tool,
            &invocation.arguments,
            &error.to_string(),
        )),
        _ => None,
    };
    ToolReport {
        invocation,
        status,
        output: None,
        error: Some(error),
        signature,
    }
}

async fn authorize(
    deps: &SchedulerDeps,
    run_id: &RunId,
    invocation: &ToolInvocation,
    descriptor: &ToolDescriptor,
) -> Gate {
    let request = ActionRequest {
        actor: deps.actor,
        run_id: Some(run_id.clone()),
        autonomy: deps.autonomy,
        kind: ActionKind::ToolCall {
            tool: descriptor.name.clone(),
            risk: descriptor.risk,
        },
        context: json!({
            "call_id": invocation.call_id.as_str(),
            "arguments": invocation.arguments.clone(),
            "workspace_root": invocation.workspace_root.clone(),
        }),
    };
    let decision = deps.policy.evaluate(&request);
    let rule = match &decision {
        PolicyDecision::Allow => String::new(),
        PolicyDecision::Deny { rule, .. } | PolicyDecision::RequireApproval { rule, .. } => {
            rule.clone()
        }
    };
    deps.recorder.emit(TrajectoryEvent::PolicyDecision {
        action: format!("tool_call:{}", descriptor.name),
        decision: decision.label().to_string(),
        rule,
    });
    match decision {
        PolicyDecision::Allow => Gate::Proceed,
        PolicyDecision::Deny { reason, .. } => Gate::Stop(
            ToolStatus::Denied,
            HarnessError::denied(descriptor.name.clone(), reason),
        ),
        PolicyDecision::RequireApproval { reason, .. } => {
            let Some(broker) = &deps.approvals else {
                return Gate::Stop(
                    ToolStatus::Denied,
                    HarnessError::ApprovalRequired {
                        action: descriptor.name.clone(),
                        reason,
                    },
                );
            };
            let outcome = broker.request(&request, &reason).await;
            match outcome {
                Ok(ApprovalOutcome::Approved) => Gate::Proceed,
                Ok(ApprovalOutcome::Rejected { reason }) => Gate::Stop(
                    ToolStatus::Denied,
                    HarnessError::denied(descriptor.name.clone(), reason),
                ),
                Ok(ApprovalOutcome::Staged { proposal_id }) => Gate::Stop(
                    ToolStatus::Staged,
                    HarnessError::ApprovalRequired {
                        action: descriptor.name.clone(),
                        reason: format!("staged for review as proposal {proposal_id}"),
                    },
                ),
                Err(error) => Gate::Stop(ToolStatus::Denied, error),
            }
        }
    }
}

async fn run_node(
    deps: SchedulerDeps,
    config: SchedulerConfig,
    run_id: RunId,
    workspace_root: Option<String>,
    prepared: Prepared,
    cancel: CancelToken,
    wave: u32,
) -> ToolReport {
    let Prepared {
        node,
        tool,
        descriptor,
        arguments,
    } = prepared;
    let timeout_ms = if descriptor.timeout_ms > 0 {
        descriptor.timeout_ms
    } else {
        config.default_timeout_ms
    };
    let mut invocation = ToolInvocation {
        call_id: node.call_id.clone(),
        tool: node.tool.clone(),
        arguments,
        run_id: run_id.clone(),
        node_id: Some(node.id.clone()),
        workspace_root,
        deadline_ms: now_ms().saturating_add(timeout_ms),
        attempt: 1,
    };
    let started = Instant::now();
    let report = if cancel.is_cancelled() {
        stopped(
            invocation,
            ToolStatus::Cancelled,
            HarnessError::Cancelled {
                reason: "run cancelled".to_string(),
            },
        )
    } else {
        match authorize(&deps, &run_id, &invocation, &descriptor).await {
            Gate::Stop(status, error) => stopped(invocation, status, error),
            Gate::Proceed => loop {
                let outcome = tokio::time::timeout(
                    Duration::from_millis(timeout_ms),
                    tool.invoke(invocation.clone()),
                )
                .await;
                match outcome {
                    Ok(Ok(mut output)) => {
                        output.duration_ms = started.elapsed().as_millis() as u64;
                        let budget = if descriptor.max_output_tokens > 0 {
                            descriptor.max_output_tokens
                        } else {
                            config.default_output_tokens
                        };
                        let output = deps.compactor.compact(&run_id, output, budget).await;
                        break ToolReport {
                            invocation,
                            status: ToolStatus::Ok,
                            output: Some(output),
                            error: None,
                            signature: None,
                        };
                    }
                    Ok(Err(error)) => {
                        let retry = error.is_transient()
                            && descriptor.idempotent
                            && invocation.attempt < config.max_attempts;
                        if retry {
                            invocation.attempt += 1;
                            continue;
                        }
                        break stopped(invocation, ToolStatus::Failed, error);
                    }
                    Err(_) => {
                        break stopped(
                            invocation,
                            ToolStatus::TimedOut,
                            HarnessError::Timeout {
                                operation: format!("tool {}", descriptor.name),
                                millis: timeout_ms,
                            },
                        );
                    }
                }
            },
        }
    };
    deps.recorder.emit(TrajectoryEvent::ToolCall {
        tool: descriptor.name.clone(),
        status: report.status,
        duration_ms: started.elapsed().as_millis() as u64,
        truncated: report
            .output
            .as_ref()
            .map(|output| output.truncated)
            .unwrap_or(false),
        wave,
    });
    report
}

impl DagScheduler {
    pub fn new(deps: SchedulerDeps, config: SchedulerConfig) -> Self {
        Self { deps, config }
    }

    fn early_report(
        &self,
        run_id: &RunId,
        node: &DagNode,
        workspace_root: &Option<String>,
        status: ToolStatus,
        error: HarnessError,
    ) -> ToolReport {
        let invocation = ToolInvocation {
            call_id: node.call_id.clone(),
            tool: node.tool.clone(),
            arguments: node.arguments.clone(),
            run_id: run_id.clone(),
            node_id: Some(node.id.clone()),
            workspace_root: workspace_root.clone(),
            deadline_ms: 0,
            attempt: 0,
        };
        self.deps.recorder.emit(TrajectoryEvent::ToolCall {
            tool: node.tool.clone(),
            status,
            duration_ms: 0,
            truncated: false,
            wave: 0,
        });
        stopped(invocation, status, error)
    }

    pub async fn execute(
        &self,
        run_id: &RunId,
        dag: ToolDag,
        cancel: &CancelToken,
    ) -> HarnessResult<DagReport> {
        validate_dag(&dag)?;
        let started = Instant::now();
        let ToolDag {
            nodes,
            workspace_root,
        } = dag;
        let order: Vec<NodeId> = nodes.iter().map(|node| node.id.clone()).collect();
        let position: BTreeMap<NodeId, usize> = order
            .iter()
            .enumerate()
            .map(|(index, id)| (id.clone(), index))
            .collect();
        let optional: BTreeSet<NodeId> = nodes
            .iter()
            .filter(|node| node.optional)
            .map(|node| node.id.clone())
            .collect();
        let semaphore = Arc::new(Semaphore::new(self.config.max_parallel.max(1)));
        let mut pending: Vec<DagNode> = nodes;
        let mut done: BTreeMap<NodeId, NodeReport> = BTreeMap::new();
        let mut wave: u32 = 0;
        while !pending.is_empty() {
            let (ready, waiting): (Vec<DagNode>, Vec<DagNode>) =
                pending.into_iter().partition(|node| {
                    node.depends_on
                        .iter()
                        .all(|dependency| done.contains_key(dependency))
                });
            if ready.is_empty() {
                return Err(invalid_dag("no runnable node remains"));
            }
            pending = waiting;
            let mut batch: Vec<Prepared> = Vec::new();
            let mut scanned: Vec<ResourceClaim> = Vec::new();
            let mut exclusive_seen = false;
            for node in ready {
                let blocker = node.depends_on.iter().find(|dependency| {
                    let failed = done
                        .get(*dependency)
                        .map(|report| !report.report.is_ok())
                        .unwrap_or(true);
                    failed && !optional.contains(*dependency)
                });
                if let Some(blocker) = blocker {
                    let error = HarnessError::tool(
                        node.tool.clone(),
                        format!("skipped because dependency {blocker} did not succeed"),
                        false,
                    );
                    let report = self.early_report(
                        run_id,
                        &node,
                        &workspace_root,
                        ToolStatus::Skipped,
                        error,
                    );
                    done.insert(
                        node.id.clone(),
                        NodeReport {
                            node: node.id.clone(),
                            wave,
                            report,
                        },
                    );
                    continue;
                }
                let prepared = match resolve_arguments(&node, &done) {
                    Err(error) => Err(error),
                    Ok(arguments) => match self.deps.registry.resolve(&node.tool) {
                        None => Err(HarnessError::not_found(format!("tool {}", node.tool))),
                        Some(tool) => Ok((tool, arguments)),
                    },
                };
                let (tool, arguments) = match prepared {
                    Ok(found) => found,
                    Err(error) => {
                        let report = self.early_report(
                            run_id,
                            &node,
                            &workspace_root,
                            ToolStatus::Failed,
                            error,
                        );
                        done.insert(
                            node.id.clone(),
                            NodeReport {
                                node: node.id.clone(),
                                wave,
                                report,
                            },
                        );
                        continue;
                    }
                };
                let descriptor = tool.descriptor();
                let claim = tool.claims(&arguments);
                let conflict = exclusive_seen
                    || (!descriptor.parallel_safe && !scanned.is_empty())
                    || scanned
                        .iter()
                        .any(|earlier| claims_conflict(earlier, &claim));
                scanned.push(claim);
                if !descriptor.parallel_safe {
                    exclusive_seen = true;
                }
                if conflict {
                    pending.push(node);
                } else {
                    batch.push(Prepared {
                        node,
                        tool,
                        descriptor,
                        arguments,
                    });
                }
            }
            pending.sort_by_key(|node| position.get(&node.id).copied().unwrap_or(usize::MAX));
            let mut tasks: JoinSet<(NodeId, ToolReport)> = JoinSet::new();
            for prepared in batch {
                let deps = self.deps.clone();
                let config = self.config;
                let permits = Arc::clone(&semaphore);
                let cancel = cancel.clone();
                let run_id = run_id.clone();
                let workspace_root = workspace_root.clone();
                tasks.spawn(async move {
                    let _permit = permits.acquire_owned().await;
                    let node_id = prepared.node.id.clone();
                    let report =
                        run_node(deps, config, run_id, workspace_root, prepared, cancel, wave)
                            .await;
                    (node_id, report)
                });
            }
            while let Some(joined) = tasks.join_next().await {
                match joined {
                    Ok((node_id, report)) => {
                        done.insert(
                            node_id.clone(),
                            NodeReport {
                                node: node_id,
                                wave,
                                report,
                            },
                        );
                    }
                    Err(error) => {
                        return Err(HarnessError::internal(format!("tool task failed: {error}")));
                    }
                }
            }
            wave += 1;
        }
        let mut reports: Vec<NodeReport> = Vec::with_capacity(order.len());
        for id in &order {
            if let Some(report) = done.remove(id) {
                reports.push(report);
            }
        }
        Ok(DagReport {
            nodes: reports,
            waves: wave,
            wall_ms: started.elapsed().as_millis() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::HeuristicTokenCounter;
    use crate::mock::{mock_tool, AllowAllPolicy, StaticRegistry};
    use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
    use lattice_harness_api::ids::ToolCallId;
    use lattice_harness_api::security::RiskLevel;
    use std::sync::Mutex;

    fn node(id: &str, tool: &str, arguments: Value, depends_on: &[&str]) -> DagNode {
        DagNode {
            id: NodeId::new(id),
            call_id: ToolCallId::new(format!("call-{id}")),
            tool: tool.to_string(),
            arguments,
            bindings: BTreeMap::new(),
            depends_on: depends_on
                .iter()
                .map(|dependency| NodeId::new(*dependency))
                .collect(),
            optional: false,
        }
    }

    fn scheduler(registry: StaticRegistry, policy: Arc<dyn PolicyEngine>) -> DagScheduler {
        DagScheduler::new(
            SchedulerDeps {
                registry: Arc::new(registry),
                policy,
                approvals: None,
                compactor: Arc::new(OutputCompactor::new(Arc::new(HeuristicTokenCounter), None)),
                recorder: Arc::new(TrajectoryRecorder::new(RunId::new("run"), None)),
                actor: ProcessRole::Orchestrator,
                autonomy: AutonomyMode::Trusted,
            },
            SchedulerConfig::default(),
        )
    }

    fn path_claim(arguments: &Value, writes: bool) -> ResourceClaim {
        let path = arguments["path"].as_str().unwrap_or("").to_string();
        if writes {
            ResourceClaim {
                reads: Vec::new(),
                writes: vec![path],
            }
        } else {
            ResourceClaim {
                reads: vec![path],
                writes: Vec::new(),
            }
        }
    }

    #[test]
    fn cycles_and_unknown_dependencies_are_rejected() {
        let cyclic = ToolDag {
            nodes: vec![
                node("a", "t", Value::Null, &["b"]),
                node("b", "t", Value::Null, &["a"]),
            ],
            workspace_root: None,
        };
        assert!(matches!(
            validate_dag(&cyclic),
            Err(HarnessError::InvalidDag { .. })
        ));
        let dangling = ToolDag {
            nodes: vec![node("a", "t", Value::Null, &["zzz"])],
            workspace_root: None,
        };
        assert!(validate_dag(&dangling).is_err());
    }

    #[test]
    fn writes_conflict_with_reads_and_nested_paths() {
        let write = |path: &str| ResourceClaim {
            reads: Vec::new(),
            writes: vec![path.to_string()],
        };
        let read = |path: &str| ResourceClaim {
            reads: vec![path.to_string()],
            writes: Vec::new(),
        };
        assert!(claims_conflict(&write("src/a.rs"), &read("src/a.rs")));
        assert!(claims_conflict(&write("src"), &write("src/a.rs")));
        assert!(!claims_conflict(&read("src/a.rs"), &read("src/a.rs")));
        assert!(!claims_conflict(&write("src/a.rs"), &write("src/b.rs")));
    }

    #[tokio::test]
    async fn independent_reads_share_a_wave_and_conflicting_writes_keep_their_order() {
        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let read_log = Arc::clone(&log);
        let write_log = Arc::clone(&log);
        let registry = StaticRegistry::default()
            .with(
                mock_tool("read", RiskLevel::ReadOnly, move |invocation| {
                    lattice_base::runtime::lock(&read_log)
                        .push(format!("read {}", invocation.arguments["path"]));
                    Ok("contents".to_string())
                })
                .with_claims(|arguments| path_claim(arguments, false)),
            )
            .with(
                mock_tool("write", RiskLevel::Additive, move |invocation| {
                    lattice_base::runtime::lock(&write_log)
                        .push(format!("write {}", invocation.arguments["tag"]));
                    Ok("written".to_string())
                })
                .with_claims(|arguments| path_claim(arguments, true)),
            );
        let dag = ToolDag {
            nodes: vec![
                node("r1", "read", json!({"path": "a.txt"}), &[]),
                node("r2", "read", json!({"path": "b.txt"}), &[]),
                node("w1", "write", json!({"path": "out.txt", "tag": 1}), &[]),
                node("w2", "write", json!({"path": "out.txt", "tag": 2}), &[]),
            ],
            workspace_root: None,
        };
        let report = scheduler(registry, Arc::new(AllowAllPolicy))
            .execute(&RunId::new("run"), dag, &CancelToken::new())
            .await
            .expect("report");
        let waves: Vec<u32> = report.nodes.iter().map(|node| node.wave).collect();
        assert_eq!(waves, vec![0, 0, 0, 1]);
        assert_eq!(report.waves, 2);
        assert!(report.nodes.iter().all(|node| node.report.is_ok()));
        let log = lattice_base::runtime::lock(&log).clone();
        let first = log.iter().position(|entry| entry == "write 1").expect("w1");
        let second = log.iter().position(|entry| entry == "write 2").expect("w2");
        assert!(first < second);
    }

    #[tokio::test]
    async fn bindings_flow_forward_and_failures_skip_dependants() {
        let registry = StaticRegistry::default()
            .with(mock_tool("produce", RiskLevel::ReadOnly, |_| {
                Ok("payload".to_string())
            }))
            .with(mock_tool("echo", RiskLevel::ReadOnly, |invocation| {
                Ok(format!(
                    "got {}",
                    invocation.arguments["text"].as_str().unwrap_or("?")
                ))
            }))
            .with(mock_tool("boom", RiskLevel::ReadOnly, |_| {
                Err(HarnessError::tool("boom", "exploded", false))
            }));
        let mut consumer = node("b", "echo", json!({}), &["a"]);
        consumer.bindings.insert(
            "text".to_string(),
            ArgBinding::Node {
                node: NodeId::new("a"),
                pointer: String::new(),
            },
        );
        let dag = ToolDag {
            nodes: vec![
                node("a", "produce", Value::Null, &[]),
                consumer,
                node("c", "boom", Value::Null, &[]),
                node("d", "echo", json!({"text": "never"}), &["c"]),
                node("e", "missing", Value::Null, &[]),
            ],
            workspace_root: None,
        };
        let report = scheduler(registry, Arc::new(AllowAllPolicy))
            .execute(&RunId::new("run"), dag, &CancelToken::new())
            .await
            .expect("report");
        let statuses: Vec<ToolStatus> =
            report.nodes.iter().map(|node| node.report.status).collect();
        assert_eq!(
            statuses,
            vec![
                ToolStatus::Ok,
                ToolStatus::Ok,
                ToolStatus::Failed,
                ToolStatus::Skipped,
                ToolStatus::Failed,
            ]
        );
        assert_eq!(report.nodes[1].report.observation(), "got payload");
        assert!(report.nodes[2].report.signature.is_some());
        assert!(report.nodes[3].report.signature.is_none());
    }

    #[tokio::test]
    async fn policy_denials_and_missing_approvals_stop_the_call() {
        let registry = StaticRegistry::default()
            .with(mock_tool("delete_file", RiskLevel::Destructive, |_| {
                Ok("gone".to_string())
            }))
            .with(mock_tool("edit_file", RiskLevel::Mutation, |_| {
                Ok("edited".to_string())
            }));
        let policy = Arc::new(DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/Users/me",
            "/Users/me/.ltcai",
            "/Users/me/work",
        )));
        let dag = ToolDag {
            nodes: vec![
                node("a", "delete_file", Value::Null, &[]),
                node("b", "edit_file", Value::Null, &[]),
            ],
            workspace_root: None,
        };
        let report = scheduler(registry, policy)
            .execute(&RunId::new("run"), dag, &CancelToken::new())
            .await
            .expect("report");
        assert_eq!(report.nodes[0].report.status, ToolStatus::Denied);
        assert_eq!(report.nodes[1].report.status, ToolStatus::Denied);
        assert!(matches!(
            report.nodes[1].report.error,
            Some(HarnessError::ApprovalRequired { .. })
        ));
    }
}
