use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::thread;

use lattice_harness::gates::{default_thresholds, evaluate_gates};
use lattice_harness::memory::trajectory::read_trajectory;
use lattice_harness::memory::{
    EvalRunnerConfig, EvalSuite, JsonlTrajectorySink, RagCase, TrajectoryEvalRunner,
    TrajectorySinkConfig,
};
use lattice_harness::mock::FixedRetriever;
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness_api::computer::ComputerStepReport;
use lattice_harness_api::eval::{
    EvalMetric, EvalRunner, MetricValue, RunStatus, TrajectoryEvent, TrajectoryRecord,
    TrajectorySink,
};
use lattice_harness_api::ids::{ChunkId, RunId};
use lattice_harness_api::retrieval::RetrievedChunk;
use lattice_harness_api::tool::ToolStatus;
use tempfile::TempDir;

fn event(run: &str, sequence: u64, event: TrajectoryEvent) -> TrajectoryRecord {
    TrajectoryRecord {
        run_id: RunId::new(run),
        sequence,
        at_ms: 1_000 + sequence,
        event,
    }
}

fn tool_call(tool: &str, status: ToolStatus) -> TrajectoryEvent {
    TrajectoryEvent::ToolCall {
        tool: tool.to_string(),
        status,
        duration_ms: 5,
        truncated: false,
        wave: 0,
    }
}

fn computer_step(index: u32, ok: bool) -> TrajectoryEvent {
    TrajectoryEvent::ComputerStep {
        report: ComputerStepReport {
            index,
            executed: true,
            post_satisfied: ok,
            blocked: None,
            app_bundle_id: "com.example.app".to_string(),
            duration_ms: 20,
        },
    }
}

fn sequences(sink: &JsonlTrajectorySink, run: &str) -> Vec<u64> {
    read_trajectory(&sink.path_for(&RunId::new(run)))
        .expect("read")
        .into_iter()
        .map(|record| record.sequence)
        .collect()
}

#[test]
fn jsonl_stays_ordered_under_eight_concurrent_writers() {
    let dir = TempDir::new().expect("tempdir");
    let sink =
        Arc::new(JsonlTrajectorySink::start(TrajectorySinkConfig::new(dir.path())).expect("sink"));
    let shared = Arc::new(Mutex::new(0u64));
    let per_thread = 200u64;
    let handles: Vec<_> = (0..8)
        .map(|writer| {
            let sink = Arc::clone(&sink);
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let own = TrajectoryRecorder::new(
                    RunId::new(format!("own-{writer}")),
                    Some(sink.clone() as Arc<dyn TrajectorySink>),
                );
                for step in 0..per_thread {
                    {
                        let mut next = shared.lock().expect("sequence");
                        sink.record(event(
                            "shared-run",
                            *next,
                            TrajectoryEvent::RunStarted {
                                task: format!("writer {writer} step {step}"),
                            },
                        ));
                        *next += 1;
                    }
                    own.emit(tool_call("read_file", ToolStatus::Ok));
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("writer");
    }
    sink.flush().expect("flush");
    let shared_sequences = sequences(&sink, "shared-run");
    assert_eq!(shared_sequences.len() as u64, 8 * per_thread);
    assert!(shared_sequences.windows(2).all(|pair| pair[0] < pair[1]));
    for writer in 0..8 {
        let own = sequences(&sink, &format!("own-{writer}"));
        assert_eq!(own, (0..per_thread).collect::<Vec<_>>());
    }
    let stats = sink.stats();
    assert_eq!(stats.dropped, 0);
    assert_eq!(stats.rejected, 0);
    assert_eq!(stats.written, 16 * per_thread);
    let raw = std::fs::read_to_string(sink.path_for(&RunId::new("shared-run"))).expect("raw");
    assert_eq!(raw.lines().count() as u64, 8 * per_thread);
}

#[test]
fn full_queue_drops_oldest_and_counts_it() {
    let dir = TempDir::new().expect("tempdir");
    let mut config = TrajectorySinkConfig::new(dir.path());
    config.capacity = 4;
    let sink = JsonlTrajectorySink::start(config).expect("sink");
    sink.pause();
    for sequence in 0..10 {
        sink.record(event("burst", sequence, tool_call("grep", ToolStatus::Ok)));
    }
    assert_eq!(sink.stats().dropped, 6);
    sink.resume();
    sink.flush().expect("flush");
    assert_eq!(sequences(&sink, "burst"), vec![6, 7, 8, 9]);
    sink.record(event("burst", 3, tool_call("grep", ToolStatus::Ok)));
    sink.flush().expect("flush");
    assert_eq!(sink.stats().rejected, 1);
    let stats = sink.close().expect("close");
    assert_eq!(stats.written, 4);
    let reopened = JsonlTrajectorySink::start(TrajectorySinkConfig::new(dir.path())).expect("sink");
    reopened.record(event("burst", 9, tool_call("grep", ToolStatus::Ok)));
    reopened.record(event("burst", 10, tool_call("grep", ToolStatus::Ok)));
    reopened.flush().expect("flush");
    assert_eq!(sequences(&reopened, "burst"), vec![6, 7, 8, 9, 10]);
    assert_eq!(reopened.stats().rejected, 1);
}

#[test]
fn trajectory_lines_never_carry_secrets() {
    let dir = TempDir::new().expect("tempdir");
    let sink = JsonlTrajectorySink::start(TrajectorySinkConfig::new(dir.path())).expect("sink");
    sink.record(event(
        "secretive",
        0,
        TrajectoryEvent::RunStarted {
            task: "call the api with password=hunter2 please".to_string(),
        },
    ));
    sink.flush().expect("flush");
    let raw = std::fs::read_to_string(sink.path_for(&RunId::new("secretive"))).expect("raw");
    assert!(!raw.contains("hunter2"));
    assert!(raw.contains("[redacted]"));
}

fn write_runs(sink: &JsonlTrajectorySink, runs: usize, succeeded: usize) {
    for run in 0..runs {
        let name = format!("eval-{run:02}");
        let mut sequence = 0u64;
        let mut push = |event_value: TrajectoryEvent| {
            sink.record(event(&name, sequence, event_value));
            sequence += 1;
        };
        push(TrajectoryEvent::RunStarted {
            task: format!("task {run}"),
        });
        push(tool_call("read_file", ToolStatus::Ok));
        push(tool_call("search", ToolStatus::Ok));
        push(tool_call("skipped_tool", ToolStatus::Skipped));
        push(tool_call(
            "run_tests",
            if run % 10 == 9 {
                ToolStatus::Failed
            } else {
                ToolStatus::Ok
            },
        ));
        push(computer_step(0, true));
        push(computer_step(1, run % 5 != 4));
        push(TrajectoryEvent::RunFinished {
            status: if run < succeeded {
                RunStatus::Succeeded
            } else {
                RunStatus::Failed
            },
            steps: 6,
            cost_usd: 0.01,
        });
    }
    sink.flush().expect("flush");
}

fn chunk(id: &str) -> RetrievedChunk {
    RetrievedChunk {
        chunk_id: ChunkId::new(id),
        parent_id: None,
        source: "doc.md".to_string(),
        context_header: String::new(),
        text: id.to_string(),
        fused_score: 1.0,
        channel_scores: Vec::new(),
        tokens: 4,
    }
}

fn find(values: &[MetricValue], metric: EvalMetric) -> Option<MetricValue> {
    values.iter().find(|value| value.metric == metric).copied()
}

#[tokio::test]
async fn eval_runner_feeds_the_fail_closed_gate() {
    let dir = TempDir::new().expect("tempdir");
    let sink = JsonlTrajectorySink::start(TrajectorySinkConfig::new(dir.path())).expect("sink");
    write_runs(&sink, 20, 16);
    let retriever = FixedRetriever {
        chunks: ["c1", "c2", "c3", "c4", "c5", "c6"].map(chunk).to_vec(),
    };
    let runner = TrajectoryEvalRunner::new(EvalRunnerConfig::new(dir.path()))
        .with_retriever(Arc::new(retriever));
    let rag_cases: Vec<RagCase> = (0..20)
        .map(|index| RagCase {
            query: format!("question {index}"),
            relevant: if index == 0 {
                vec![ChunkId::new("c1"), ChunkId::new("c9")]
            } else {
                vec![ChunkId::new("c2")]
            },
            retrieved: None,
        })
        .collect();
    runner.register_suite(
        "full",
        EvalSuite {
            runs: Vec::new(),
            rag_cases,
            rag_k: 5,
        },
    );
    let values = runner.run("full").await.expect("run");
    let rag = find(&values, EvalMetric::RagRecallAtK { k: 5 }).expect("rag");
    assert_eq!(rag.samples, 20);
    assert!((rag.value - (19.0 + 0.5) / 20.0).abs() < 1e-9);
    let tools = find(&values, EvalMetric::ToolCallAccuracy).expect("tools");
    assert_eq!(tools.samples, 60);
    assert!((tools.value - 58.0 / 60.0).abs() < 1e-9);
    let code = find(&values, EvalMetric::CodeExecPassRate).expect("code");
    assert_eq!(code.samples, 20);
    assert!((code.value - 0.9).abs() < 1e-9);
    let computer = find(&values, EvalMetric::ComputerUseSuccessRate).expect("computer");
    assert_eq!(computer.samples, 40);
    assert!((computer.value - 36.0 / 40.0).abs() < 1e-9);
    let cost = find(&values, EvalMetric::CostPerSuccess).expect("cost");
    assert_eq!(cost.samples, 20);
    assert!((cost.value - 0.2 / 16.0).abs() < 1e-9);

    let report = evaluate_gates(&default_thresholds(), &values);
    assert!(report.passed, "{:?}", report.outcomes);

    let metrics: BTreeSet<String> = values
        .iter()
        .map(|value| format!("{:?}", value.metric))
        .collect();
    assert_eq!(metrics.len(), 5);
    for missing in 0..values.len() {
        let mut partial = values.clone();
        partial.remove(missing);
        let report = evaluate_gates(&default_thresholds(), &partial);
        assert!(!report.passed);
        assert!(report
            .outcomes
            .iter()
            .any(|outcome| outcome.observed.is_none()));
    }

    let without_rag = runner.run("all").await.expect("all");
    assert!(find(&without_rag, EvalMetric::RagRecallAtK { k: 5 }).is_none());
    assert!(!evaluate_gates(&default_thresholds(), &without_rag).passed);
}

#[tokio::test]
async fn cost_per_success_is_undefined_without_successes() {
    let dir = TempDir::new().expect("tempdir");
    let sink = JsonlTrajectorySink::start(TrajectorySinkConfig::new(dir.path())).expect("sink");
    write_runs(&sink, 12, 0);
    let runner = TrajectoryEvalRunner::new(EvalRunnerConfig::new(dir.path()));
    let values = runner.run("all").await.expect("run");
    assert!(find(&values, EvalMetric::CostPerSuccess).is_none());
    assert!(find(&values, EvalMetric::ToolCallAccuracy).is_some());
    let report = evaluate_gates(&default_thresholds(), &values);
    assert!(!report.passed);
    assert!(runner.run("no-such-suite").await.is_err());

    std::fs::create_dir_all(dir.path().join("eval")).expect("eval dir");
    std::fs::write(
        dir.path().join("eval").join("offline.json"),
        r#"{"runs": ["eval-00"], "rag_cases": [{"query": "q", "relevant": ["a"], "retrieved": ["b", "a"]}], "rag_k": 1}"#,
    )
    .expect("suite file");
    let offline = runner.run("offline").await.expect("offline");
    let rag = find(&offline, EvalMetric::RagRecallAtK { k: 1 }).expect("rag");
    assert_eq!(rag.value, 0.0);
    assert_eq!(
        find(&offline, EvalMetric::ToolCallAccuracy)
            .expect("tools")
            .samples,
        3
    );
}
