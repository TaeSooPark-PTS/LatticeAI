use super::*;
use lattice_harness_api::ids::ModelId;
use std::os::unix::fs::PermissionsExt;

const SIDECAR: &str = r#"#!/usr/bin/env python3
import json, os, socket, struct
env = os.environ
key = env["LATTICEAI_ENGINE_TOKEN"]
assert len(key) == 64
server = socket.socket(socket.AF_UNIX)
server.bind(env["LATTICEAI_ENGINE_SOCKET"])
server.listen()
stream, _ = server.accept()
reader = stream.makefile("rb")
def reply(status, **fields):
    data = json.dumps(dict(status=status, **fields)).encode()
    stream.sendall(struct.pack("<I", len(data)) + data)
count = 0
ready = False
trace = open(env["LATTICEAI_ENGINE_MODEL"]+".trace","w")
retry = False
while True:
    size, = struct.unpack("<I", reader.read(4))
    msg = json.loads(reader.read(size))
    cmd = msg["cmd"]
    print(cmd, file=trace, flush=True)
    if not ready:
        assert msg == dict(cmd="hello", version=1, token=key)
        ready = True
        reply("ready", version=1)
    elif cmd == "tokenize":
        retry = "loop-test" in msg["text"]
        reply("tokenized", tokens=[1,2])
    elif cmd == "memory_report":
        reply("memory", active_sequences=count, total_tokens_resident=count*2, kv_bytes=count*128, expert_cache_bytes=32)
    elif cmd == "create_seq":
        assert msg["tokens"] == [1,2]
        count += 1
        reply("seq_created", seq_id=1, len=2)
    elif cmd == "fork_seq":
        assert msg["source_seq"] == 1 and count == 1
        count += 1
        reply("seq_created",seq_id=2,len=2)
    elif cmd == "rewind_seq":
        assert msg["seq_id"] == 1 and msg["new_len"] == 2
        retry = False
        reply("seq_updated", seq_id=1, len=2)
    elif cmd == "generate":
        assert msg["seq_id"] == count
        if msg["constraint"]:
            assert msg["constraint"]["kind"] == "json_schema"
        text = 'true' if msg["constraint"] == dict(kind="json_schema", schema={"const":True}) else '{"final":"done"}'
        if retry:
            text = "Repeating line for test output.\n"*5
        reply("generated",seq_id=count, tokens=[3], text=text, len=3, stop_reason="grammar_complete")
    elif cmd == "delete_seq":
        assert msg["seq_id"] == count
        count -= 1
        reply("deleted", seq_id=msg["seq_id"])
    elif cmd == "shutdown":
        assert count == 0
        reply("goodbye")
        break
    else:
        raise AssertionError(cmd)
"#;

#[tokio::test]
async fn authenticated_process_accounts_for_sequences_and_generates_schema_until_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("lattice-engine");
    std::fs::write(&binary, SIDECAR).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path().to_string_lossy().to_string();
    let env = |key: &str| match key {
        "PATH" => Some(path.clone()),
        "LATTICEAI_NATIVE_ENGINE" => Some("on".to_string()),
        _ => None,
    };
    let binaries = Binaries {
        home: dir.path(),
        env: &env,
    };
    assert!(binaries.native_enabled() && binaries.installed("llamacpp", false));
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    );
    let ledger = MemoryLedger::for_host();
    let resident = || {
        ledger
            .reconcile(0, None, Instant::now())
            .resident_reported_bytes
    };
    let engine = manager
        .start_native(&binary, &dir.path().join("model.gguf"), Some(&ledger), &env)
        .await
        .unwrap();
    assert_eq!(resident(), 32);
    let mut req = GenerationRequest::new(ModelId::new("test"), vec![]);
    req.constraint = Constraint::JsonSchema {
        schema: json!({"const":true}),
    };
    let seq = engine.prepare(&req).await.unwrap();
    assert_eq!(resident(), 160);
    assert_eq!(seq.generate(req).await.unwrap().text, "true");
    drop(seq);
    assert!(engine.shutdown().await);
    assert_eq!(resident(), 0);
    assert!(engine.call(Cmd::MemoryReport).await.is_err());
}

use crate::runtime::{
    delegate::{RuntimeModelBackend, RuntimeRouter},
    load::LoadRequest,
    mlx::MlxClient,
    Generation, ModelRuntime, RuntimeConfig,
};
use lattice_harness::{
    branching::best_of_n,
    mock::{mock_profile, AllowAllPolicy, ScriptedBackend, StaticRegistry, StaticRouter},
    model_gateway::InferenceGateway,
    orchestrator::{Orchestrator, OrchestratorConfig, OrchestratorDeps, TaskRequest},
    runtime::CancelToken,
};
use lattice_harness_api::{
    ids::RunId,
    model::{ModelRouter, ModelTier},
    tool::{BranchHandle, BranchSpec, WorkspaceBrancher},
};

struct Branches;
impl WorkspaceBrancher for Branches {
    fn fork(&self, spec: BranchSpec) -> BoxFuture<'_, HarnessResult<Vec<BranchHandle>>> {
        Box::pin(async move {
            Ok((0..spec.candidates)
                .map(|i| BranchHandle {
                    id: i.to_string(),
                    path: format!("branch-{i}"),
                    base_root: spec.base_root.clone(),
                })
                .collect())
        })
    }
    fn adopt<'a>(&'a self, _: &'a BranchHandle) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn discard(&self, _: Vec<BranchHandle>) -> BoxFuture<'_, HarnessResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

async fn candidates(router: Arc<dyn ModelRouter>) {
    let deps = OrchestratorDeps::new(
        router,
        Arc::new(StaticRegistry::default()),
        Arc::new(AllowAllPolicy),
    );
    let orchestrator = Orchestrator::new(deps, OrchestratorConfig::default());
    let mut task = TaskRequest::new(RunId::new("test"), "return done");
    task.workspace_root = Some("base".into());
    let result = best_of_n(&orchestrator, &Branches, task, 3, CancelToken::new())
        .await
        .unwrap();
    assert_eq!(result.scores.len(), 3);
    assert!(result.scores.iter().all(|s| s.passed));
    assert_eq!(result.outcome.answer, "done");
}

#[tokio::test]
async fn workspace_candidates_without_kv_generate_each_prompt() {
    let backend = Arc::new(ScriptedBackend::new(mock_profile("local", ModelTier::Slm)));
    for _ in 0..3 {
        backend.push_text("done");
    }
    candidates(Arc::new(StaticRouter::new(vec![backend.clone()]))).await;
    assert_eq!(backend.requests().len(), 3);
}

#[tokio::test]
async fn runtime_load_forks_each_candidate_rewinds_loop_and_reaps_on_unload() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("lattice-engine");
    std::fs::write(&binary, SIDECAR).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let file = dir.path().join("tiny.gguf");
    std::fs::write(&file, b"test").unwrap();
    let path = dir.path().to_string_lossy().to_string();
    let id = format!("llamacpp:{path}");
    let config = RuntimeConfig {
        home: dir.path().to_owned(),
        scratch_dir: dir.path().join("scratch"),
        host: HostFacts::current(Some(16 << 30)),
        mlx_ready: Arc::new(|| false),
        user_keys: None,
        env: Arc::new(move |key| match key {
            "PATH" => Some(path.clone()),
            "LATTICEAI_NATIVE_ENGINE" => Some("true".into()),
            _ => None,
        }),
    };
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");
    let runtime = Arc::new(ModelRuntime::new(
        config,
        client.clone(),
        MlxClient::new(client, Arc::new(|| None), "test"),
    ));
    let router = Arc::new(RuntimeRouter::new(Arc::new(RuntimeModelBackend::new(
        Arc::downgrade(&runtime),
    ))));
    runtime.install_inference(Arc::new(InferenceGateway::new(router.clone())));
    let result = runtime
        .prepare_and_load(
            &LoadRequest {
                model_id: id.clone(),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(result["ready_to_chat"], true, "{result}");
    let trace = || std::fs::read_to_string(file.with_extension("gguf.trace")).unwrap();
    let before = trace().len();
    candidates(router).await;
    let commands = trace();
    let branches = &commands[before..];
    assert_eq!(branches.matches("create_seq").count(), 1, "{branches}");
    assert_eq!(branches.matches("fork_seq").count(), 3);
    let text = runtime
        .generate(&Generation::chat("loop-test"))
        .await
        .unwrap();
    assert!(text.contains("done"));
    assert_eq!(runtime.unload(&id).await["process_released"], true);
    let commands = trace();
    let retry = &commands[commands.find("fork_seq").unwrap()..];
    assert_eq!(retry.matches("create_seq").count(), 1);
    assert_eq!(retry.matches("rewind_seq").count(), 1);
    assert_eq!(retry.matches("generate").count(), 5);
    assert!(retry.ends_with("shutdown\n"));
}
