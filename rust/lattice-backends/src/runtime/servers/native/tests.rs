use super::*;
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{Constraint, GenerationRequest};
use lattice_harness_api::model_kv::KvSequence;
use lattice_harness_api::BoxFuture;
use std::os::unix::fs::PermissionsExt;

const SIDECAR: &str = r##"#!/usr/bin/env python3
import hashlib, json, os, socket, struct, time
env = os.environ
key = env["LATTICEAI_ENGINE_TOKEN"]
assert len(key) == 64
model = env["LATTICEAI_ENGINE_MODEL"]
try:
    plan = json.load(open(model))
except (OSError, ValueError):
    plan = {}
window = plan.get("window", 0)
slots = int(env["LATTICEAI_ENGINE_MAX_SEQS"])
server = socket.socket(socket.AF_UNIX)
server.bind(env["LATTICEAI_ENGINE_SOCKET"])
server.listen()
stream, _ = server.accept()
reader = stream.makefile("rb")
trace = open(model + ".trace", "w")
def reply(status, **fields):
    data = json.dumps(dict(status=status, **fields)).encode()
    stream.sendall(struct.pack("<I", len(data)) + data)
held, copied, made, ready, repeats = {}, set(), 0, False, 0
def make(tokens):
    global made
    assert len(held) < slots, "more sequences than slots"
    made += 1
    held[made] = tokens
    reply("seq_created", seq_id=made, len=len(tokens))
while True:
    size, = struct.unpack("<I", reader.read(4))
    msg = json.loads(reader.read(size))
    cmd = msg.pop("cmd")
    seq = msg.get("seq_id")
    if not ready:
        assert (cmd, msg) == ("hello", dict(version=2, token=key))
        ready = True
        reply("ready", version=2)
        continue
    note = len(msg["tokens"]) if "tokens" in msg else msg.get("new_len", "")
    print(cmd, seq or msg.get("source_seq", ""), note, file=trace, flush=True)
    if cmd == "tokenize":
        reply("tokenized", tokens=list(msg["text"].encode()))
    elif cmd == "memory_report":
        total = sum(map(len, held.values()))
        reply("memory", active_sequences=len(held), total_tokens_resident=total,
              kv_bytes=total * 128, expert_cache_bytes=32, swa_window=window)
    elif cmd == "create_seq":
        make(msg["tokens"])
    elif cmd == "fork_seq":
        make(list(held[msg["source_seq"]]))
        copied.add(made)
    elif cmd == "append_tokens":
        held[seq] += msg["tokens"]
        reply("seq_updated", seq_id=seq, len=len(held[seq]))
    elif cmd == "prefill":
        reply("seq_updated", seq_id=seq, len=len(held[seq]))
    elif cmd == "rewind_seq":
        assert msg["new_len"] <= len(held[seq])
        if plan.get("fixed"):
            reply("error", message="native sequence cannot rewind")
        else:
            assert not window, "rewind on a sliding-window model"
            del held[seq][msg["new_len"]:]
            reply("seq_updated", seq_id=seq, len=len(held[seq]))
    elif cmd == "generate":
        prompt = bytes(held[seq])
        text = '{"final":"done"}'
        if msg["constraint"]:
            assert msg["constraint"]["kind"] == "json_schema"
            if msg["constraint"]["schema"] == {"const": True}:
                text = "true"
        if b"loop-test" in prompt and not repeats:
            repeats += 1
            text = "Repeating line for test output.\n" * 5
        if msg["sampling"]["temperature"] == 0 and msg["max_tokens"] == 8:
            text = hashlib.sha256(prompt).hexdigest()[:8]
            if plan.get("drifts") and seq in copied:
                text = "drifted!"
        time.sleep(plan.get("seconds", 0))
        tokens = list(text.encode())
        held[seq] += tokens
        reply("generated", seq_id=seq, tokens=tokens, text=text, len=len(held[seq]),
              stop_reason="grammar_complete")
    elif cmd == "delete_seq":
        del held[seq]
        if plan.get("leaks"):
            reply("error", message="cannot delete")
        else:
            reply("deleted", seq_id=seq)
    elif cmd == "shutdown":
        reply("goodbye")
        break
    else:
        raise AssertionError(cmd)
"##;

mod sequences;

fn install(dir: &Path) -> PathBuf {
    let binary = dir.join("lattice-engine");
    std::fs::write(&binary, SIDECAR).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    binary
}

fn manager() -> ServerManager {
    ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
}

#[tokio::test]
async fn authenticated_process_accounts_for_sequences_and_generates_schema_until_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let binary = install(dir.path());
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
    let manager = manager();
    let ledger = MemoryLedger::for_host();
    let resident = || {
        ledger
            .reconcile(0, None, Instant::now())
            .resident_reported_bytes
    };
    let engine = manager
        .start_native(
            &binary,
            &dir.path().join("model.gguf"),
            Some(&ledger),
            16.0,
            &env,
        )
        .await
        .unwrap();
    assert_eq!(resident(), 32);
    let mut req = GenerationRequest::new(ModelId::new("test"), vec![]);
    req.constraint = Constraint::JsonSchema {
        schema: json!({"const":true}),
    };
    let mut seq: Box<dyn KvSequence> = Box::new(engine.prepare(&req).await.unwrap());
    assert_eq!(resident(), 32 + 128 * seq.prompt_len() as u64);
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
    install(dir.path());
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
    assert!(retry.trim_end().ends_with("shutdown"));
}
