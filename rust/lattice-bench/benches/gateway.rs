use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{criterion_group, criterion_main, Criterion};
use lattice_harness::gateway_factory::GatewayFactory;
use lattice_harness::mock::{mock_profile, ScriptedBackend};
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferencePortFactory, InferenceRequest,
    Ports, Principal, Priority, RecentTraceSink, WorkspaceScope,
};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::model::{ModelTier, TaskClass, TokenSink};
use tokio::runtime::Runtime;

struct TextSink;

impl TokenSink for TextSink {
    fn on_text(&self, delta: &str) {
        black_box(delta);
    }
}

struct Fixture {
    runtime: Runtime,
    trace: Arc<RecentTraceSink>,
    request: InferenceRequest,
}

impl Fixture {
    fn new() -> Self {
        Self {
            runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("benchmark runtime"),
            trace: Arc::new(RecentTraceSink::new(256)),
            request: InferenceRequest::new(TaskClass::Chat, lattice_bench::prompt_segments()),
        }
    }

    fn sample(&self, sink: Option<Arc<dyn TokenSink>>) -> Duration {
        let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
        backend.push_text("done");
        let port = GatewayFactory::new().port_for(backend);
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("bench"),
                session_id: "session".into(),
                label: "chat".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "personal".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: self.trace.clone(),
            ports: Arc::new(Ports {
                inference: Some(port),
                ..Ports::default()
            }),
        });
        let request = black_box(self.request.clone());
        let start = Instant::now();
        let response = self
            .runtime
            .block_on(
                ctx.inference()
                    .expect("inference port")
                    .infer(&ctx, request, sink),
            )
            .expect("successful inference");
        let elapsed = start.elapsed();
        assert_eq!(response.text, "done");
        elapsed
    }
}

fn gateway_overhead(c: &mut Criterion) {
    let fixture = Fixture::new();
    let stream: Arc<dyn TokenSink> = Arc::new(TextSink);
    for (label, sink) in [("unary", None), ("stream", Some(stream))] {
        for _ in 0..256 {
            fixture.sample(sink.clone());
        }
        let mut samples: Vec<_> = (0..10_000).map(|_| fixture.sample(sink.clone())).collect();
        samples.sort_unstable();
        let p99 = samples[(samples.len() * 99).div_ceil(100) - 1];
        println!(
            "gateway/{label}: {} calls, p99 {:.2} us, 1000 us target {}",
            samples.len(),
            p99.as_secs_f64() * 1e6,
            if p99 <= Duration::from_millis(1) {
                "met"
            } else {
                "missed"
            }
        );
        c.bench_function(&format!("gateway/{label}"), |b| {
            b.iter_custom(|count| (0..count).map(|_| fixture.sample(sink.clone())).sum());
        });
    }
}

criterion_group!(benches, gateway_overhead);
criterion_main!(benches);
