# LatticeAI Harness Plan — 8-Pillar Model-Agnostic Performance Harness

Baseline: release 15.0.2, branch `main` @ `fc6b5225`. Target: single-user macOS, Apple Silicon, local-first.
Legend: `[UNVERIFIED]` = not confirmed in local files. Zone A = written in this change. Zone B = work orders in section 5.
Zone A crates: `rust/lattice-harness-api` (contracts), `rust/lattice-harness` (engine). Neither was compiled or tested here; see section 6.

## Progress

- [x] Stage 0 — Zone A baseline: `cargo check --workspace --all-targets`, `src-tauri cargo check`, `cargo test -p lattice-harness-api -p lattice-harness` pass (53 unit + 5 orchestrator_loop); fixed 3 clippy lints (needless_range_loop x2, manual_checked_ops), `cargo fmt`, both lockfiles regenerated.
- [x] WP-01 Model backends (`cargo test -p lattice-backends`) — pass: 28 tests (6 unit + 22 contract over axum stubs) + orchestrator_loop 5/5, clippy clean; deviations: extra http.rs/openai_wire.rs, probe prompt local (lattice_agent probe prompt private, reuses score_action/verdict_for), server field names [UNVERIFIED] against live docs.
- [x] WP-04 Sandbox (`cargo test -p lattice-sandbox`) — pass: 38 tests (patch 10, sandbox 15 incl. live sandbox-exec, gate_trace 10, branch 3), clippy clean; deviations: extra modules, depends on lattice-agent ProposalStore for adopt, RLIMIT_AS best-effort + RSS watchdog, host Allowlist → Unsupported (Seatbelt cannot filter hostnames).
- [x] WP-02 Hybrid RAG + code graph (`cargo test -p lattice-rag -p lattice-retrieval`) — pass: lattice-rag 36 tests (Recall@5 = 1.000 on rag_eval fixture), lattice-retrieval 477 passed / 0 failed, goldens untouched, clippy clean; deviations: reuses vector_search_aligned/bm25f_search/expand_knowledge_graph, call graph parses tree-sitter directly (ast_segments has no call edges), rerank requested without reranker reports degraded "rerank".
- [x] WP-03 Memory + eval gate (`cargo test -p lattice-memory`) — pass: 17 tests (5 unit, memory 7, eval_gate 5 incl. evaluate_gates fails closed on missing metric, 8 concurrent JSONL writers), clippy clean; deviations: extra text.rs, data_dir always injected, CodeExecPassRate tool-name list configurable.
- [x] WP-05 Computer use (`cargo test -p lattice-computer`) — pass: 30 tests (lib 23 + 2 live #[ignore], capture 3, driver 4 incl. secure-field typing blocked via ComputerUseDriver), clippy clean; deviations: SCK via objc2/block2 (pinned from src-tauri lock), hand-declared AX/CG FFI, kill chord Ctrl+Opt+Cmd+Esc, live input/hotkey not exercised.
- [x] WP-06 UI + IPC bridge (`cargo test -p lattice-ipc -p lattice-host`, `npm run test:frontend`) — pass: lattice-ipc 18 + lattice-host 271 (harness_gateway 7: ScriptedBackend run Succeeded, flag-off 404, kill switch, role sockets, Staged proposal), npm run test:frontend 2135 pass, openapi regenerated + check pass; deviations: role servers in-process (not separate OS processes), shell/pointer native tools excluded from harness registry in favour of sandbox_exec/computer_step, zero_worker_mode lazy-worker test observed flaky once.
- [x] WP-07 Non-Rust-to-Rust migrations (`npm run rust:test`, `npm run test`, `npm run lint`) — pass for rows P0-1 (computer.py + pointer extra deleted, pointer tools → ComputerUseDriver via NativePointer) and P0-2 (/agent/tool, permission_mode/tool_governor/tool_registry/tool_dispatch, lattice_brain/runtime deleted with tests; Rust callers switched; OpenAPI 455 paths/500 ops); P1/P2/P3 rows NOT deleted — every module still has live worker-app importers (listed in final report); rust:test/test/lint/test:frontend green.
- [x] Stage 2 — final verification — pass: cargo check/clippy -D warnings/fmt --check clean, cargo test --workspace 2912/0, src-tauri cargo check OK, test_version_consistency OK, check:no-comments 0, check:max-file-lines OK, npm run rust:test 2912 passed/12 skipped, npm run test OK, npm run lint OK; fixed a race in lattice-memory eval_gate concurrent-writer test (sequence assign + record now under one mutex); zero_worker_mode lazy-worker test intermittently flaky (untouched code).
- [x] WP-08 Native ort embedder/reranker and Python torch removal — pass: ort =2.0.0-rc.15 (no stable 2.x exists; std/download-binaries/copy-dylibs/tls-rustls/api-31, coreml on macOS, directml on Windows, CPU fallback) + tokenizers =0.23.2; lattice-rag onnx OrtEmbedder/OrtReranker with SHA-256-verified setup/load (6 tests on an in-test ONNX model, no downloads); native default wired in lattice-host via lattice-core TextModels, all /worker/embed and /worker/rerank callers switched; Python embedding_providers, rerankers.py, embedding_recommendation.py, brain_runtime.py, api/search.py, search_service.py removed with tests; torch/torchvision/sentence-transformers/transformers removed from pyproject; worker_allowlist 15→12 routes, OpenAPI regenerated. Results: cargo clippy -D warnings clean, cargo fmt clean, cargo test --workspace 2929 passed / 0 failed, src-tauri cargo check OK, test_version_consistency 11 passed, check:no-comments 0, check:max-file-lines OK, npm run rust:test OK, npm run test 1023 passed / 13 skipped, npm run lint OK, Python coverage 96.84% (gate fail_under = 90), goldens unchanged.
- [x] WP-09 Native Rust ort image search restored — pass: `vision` ModelKind (image encoder model.onnx + text encoder text_model.onnx + tokenizer.json, SHA-256 verified on setup and load) with `image` =0.25.10 (png/jpeg/webp) preprocessing (shortest-edge crop for CLIP, squash for SigLIP, per-channel mean/std, NCHW); `lattice-rag` OrtVisionEncoder (CoreML on macOS, DirectML on Windows, CPU on Linux, CPU fallback) and an owner-scoped SQLite ImageIndex; `lattice-host` GET /harness/images/status + POST /harness/images/{index,search,remove} (text-to-image and image-to-image; 503 vision_model_unavailable when no model, never downloads); `image_retrieval` multimodal contract resolves to native.onnx.image_retrieval when a vision model is active. OpenAPI 460 paths / 505 ops, fragments regenerated, both lockfiles regenerated. Results: cargo check --workspace --all-targets OK, cargo clippy -D warnings clean, cargo fmt --check clean, cargo test --workspace 2946 passed / 0 failed / 12 ignored (lattice-rag +5 vision_native, +9 unit; lattice-host harness_gateway 9), src-tauri cargo check OK, test_version_consistency 11 passed, npm run rust:test 2946 passed / 12 skipped, npm run test 1023 passed / 13 skipped, npm run test:frontend 2136 passed, npm run lint OK, check:no-comments 0, check:max-file-lines OK; no unwrap()/expect() outside test code in changed files.

## 1. Security & Privilege-Boundary Audit

| # | Sev | Location (file :: symbol) | Flaw and exploit path | Mitigation (owner) |
|---|-----|---------------------------|-----------------------|--------------------|
| S1 | Critical | `rust/lattice-agent/src/tools/shell.rs::run_script` (`build_project`, `deploy_project`); `rust/lattice-platform/src/toolsurface/tools/shell.rs::run_npm_script` | `npm run <script>` executes the body of a workspace `package.json` that the agent itself can author through `write_file` (additive create, low friction). Result: arbitrary process as the user, real `HOME`, open network, no OS sandbox. `rg 'sandbox-exec\|seatbelt\|setrlimit\|RLIMIT'` over `rust/*/src`, `src-tauri`, `latticeai` returns zero hits. The platform variant does not call `env_clear`, so `LATTICEAI_CLOUD_API_KEY` and `LATTICEAI_AGENT_LLM_API_KEY` reach the script. | Execute only through `SandboxExecutor` (WP-04): Seatbelt default-deny, network deny, write root = workspace, `ResourceLimits`. Policy: `ActionKind::Execute` is allowed for `ProcessRole::CodeSandboxWorker` only (`lattice-harness/src/policy.rs`). |
| S2 | High | `latticeai/runtime/access_runtime.py::build_access_runtime` (`trusted_local_owner`, `require_user` returns `""`); `latticeai/core/config.py:218` (`LATTICEAI_REQUIRE_AUTH` default false); `rust/lattice-host/src/supervisor/worker_env.rs::worker_env` (sets `LATTICEAI_AGENT_TOOL_SEAM=1` always); `latticeai/api/agent_worker_seam.py` (`POST /agent/tool`, `POST /agent/llm`) | The Python worker listens on loopback TCP with no peer authentication: no shared secret exists (`rg -i 'worker_token\|x-lattice-worker\|internal.token'` = zero hits). Any local process of any uid can drive worker tools (pointer actuation when `ltcai[pointer]` is installed) or consume model compute. | UDS `0600` plus peer-credential uid check plus role registration (`lattice-harness/src/ipc.rs::{IpcGuard, UidPeerAuthenticator}`, WP-06). Interim: per-boot random bearer through `spawn_worker(extra_env)`. |
| S3 | High | `latticeai/tools/computer.py::{computer_type, computer_key, computer_click, computer_drag}`; `rust/lattice-agent/src/tools/desktop.rs::pointer_tool` | Input injection has no secure-field detection, no frontmost-app allowlist, no kill switch beyond `pyautogui.FAILSAFE`. `computer_key` splits on `+` and sends any chord. A prompt-injected run can type into Terminal or a password field. | WP-05 bindings behind `lattice-harness/src/computer.rs::ComputerUseDriver`: `ActionKind::InputInject` with `SensitiveSurface`, sensitive bundle deny list, `KillSwitch`, post-condition verification. |
| S4 | High | `rust/lattice-platform/src/modelops/models_catalog/mod.rs::persist_user_api_key`; `rust/lattice-chat/src/cloud/provider.rs` (`CLOUD_PROVIDER_FILE`, `api_key` field) | Provider API keys are written in clear to `users.json` under `api_keys.<provider>` while the same module reports `plaintext_api_keys_allowed: false` and `keyring_available: false`. File mode of `lattice_auth::atomic::write_text` `[UNVERIFIED]`. Any reader of the data directory (backup, another tool, a mis-scoped `read_file`) obtains the keys. | `SecretStore` over macOS Keychain (WP-06). Disk holds `SecretRef` only. `DefaultPolicyEngine` denies `users.json`, `cloud_provider.json`, `sessions.json` by file name. One-shot migration that deletes the plaintext field. |
| S5 | High | `rust/lattice-platform/src/toolsurface/mcp/client.rs::{parse_entry_transport, stdio_exchange}` | MCP stdio servers start as `npx -y <package>` with the full inherited environment (`.envs(env)` adds, nothing clears) and without `kill_on_drop`. A typosquatted or compromised package runs with every secret in scope. Child cleanup on the timeout path `[UNVERIFIED]`. | `env_clear` plus allowlist, version and integrity pinning, launch through `SandboxExecutor` with a network allowlist (WP-04). |
| S6 | Medium | `rust/lattice-platform/src/toolsurface/tools/shell.rs::run_command` | After `command::validate` the handler runs `std::process::Command::new(&validated.executable)`: `PATH` lookup, inherited environment, no timeout, unbounded output, blocking call on a runtime thread. Diverges from the hardened path in `rust/lattice-agent/src/tools/exec.rs::{which, sandbox_env, execute}`. | Delegate to `lattice_agent::tools::exec::execute`; later to `SandboxExecutor`. |
| S7 | Medium | `rust/lattice-agent/src/tools/desktop.rs::{computer_open_url, computer_open_app}` | Any URL scheme containing `://` is passed to `open` (`file://`, application schemes); the app name is model-chosen. | Scheme allowlist `http`/`https`, app allowlist, route through policy as `ActionKind::Execute`. |
| S8 | Medium | `rust/lattice-agent/src/tools/native_readonly/screenshot.rs::computer_screenshot` | Whole-display `/usr/sbin/screencapture` output is base64-embedded in a tool result, so it enters model context and can leave the machine on a cloud lane. No region, no redaction. | WP-05 AX-first plus ROI capture; `ActionKind::ScreenCapture{full_screen: true}` requires approval; sensitive bundles denied. |
| S9 | Medium | `rust/lattice-chat/src/cloud/provider.rs::{run_cli, substitute}` | The full prompt (question plus retrieved context) is substituted into argv of an external CLI and the child inherits the environment. Argv is visible to same-host processes. Tool permissions of the spawned CLI `[UNVERIFIED]` (`CliSpec.args` not read). | Prompt over stdin, environment allowlist, explicit no-tools flags, treat as `ActionKind::ModelEgress{cloud: true}`. |
| S10 | Medium | `rust/lattice-host/src/supervisor/process.rs::spawn_worker`; `latticeai/services/model_engines.py` (`subprocess.Popen` sites) | The worker and every engine process it starts inherit the complete host environment. | `env_clear` plus allowlist in `spawn_worker`; secrets fetched on demand through `SecretStore`. |
| S11 | Medium | `latticeai/services/engine_adapters.py` (oMLX bootstrap snippet near line 355); `rust/lattice-platform/src/modelops/setup/install.rs` (`Command::new(&cmd.program)`) | Runtime install of the latest GitHub release wheel with `pip install --upgrade <url>` and no hash pin. Exact install commands in `install.rs` `[UNVERIFIED]`. | Pinned versions with SHA-256, explicit approval, sandboxed install. |
| S12 | Medium | `rust/lattice-host/src/gateway/mod.rs::{bind_loopback, bind_gateway}`; `rust/lattice-host/src/supervisor/port.rs`; `rust/lattice-auth/src/config.rs:129` | All inter-process traffic is loopback TCP (`rg 'UnixListener\|UnixStream'` = zero hits). With `require_auth=false` any local process reaches the product API; `bind_gateway` accepts non-loopback binds when auth is on. | UDS for process-to-process traffic. TCP gateway kept only for the browser UI with a per-boot token. |
| S13 | Low | `src-tauri/capabilities/default.json` (`remote.urls`, `core:default`); `src-tauri/src/main.rs` (five `#[tauri::command]` handlers) | Tauri IPC is granted to a plain-HTTP loopback origin. A process that binds port 4825 first serves a page with that capability. Command bodies and the `src-tauri/src/topology.rs` pinned-port defence `[UNVERIFIED]`. | Serve the UI from a custom protocol backed by UDS, or bind a per-boot origin token. |
| S14 | Low | `rust/lattice-platform/src/governance/hooks/sink.rs::run_command` | Hooks run configured commands (environment allowlist present). Who may register a hook `[UNVERIFIED]`. | Admin plus approval for registration; sandbox profile for execution. |
| S15 | Low | `rust/lattice-agent/src/kernel/breaker.rs::is_circuit_breaker` | The breaker is four literal substrings; it does not count repeated failures. | `lattice-harness/src/breaker.rs::CircuitBreaker` (identical-failure signatures, switch, escalate, abort). |
| S16 | Low | Process model (`lattice-host` plus one Python worker) | TCC grants (Screen Recording, Accessibility) attach to the whole process tree; there is no least-privilege split. | `ComputerUseAgent` as the only TCC-holding helper (`PrivilegeManifest.tcc`, WP-05). |

Controls already present and to be preserved: `tools/command.rs::validate` allowlist; `tools/exec.rs` `env_clear` plus fixed `PATH`; `tools/web/mod.rs` SSRF guards with redirect revalidation; `tools/desktop.rs::bridge_url` loopback-only bridge; `src-tauri/src/deeplink.rs::route` allowlist; Tauri CSP in `src-tauri/tauri.conf.json`; loopback-only host permissions in `browser-extension/manifest.json`; `vscode.SecretStorage` in `vscode-extension/secrets.ts`.

## 2. Non-Rust to Rust Migration Audit

| Pri | Current path | Lang | Bottleneck / risk | Target | Verdict |
|-----|--------------|------|-------------------|--------|---------|
| P0 | `latticeai/tools/computer.py` | Python | pyautogui; no AX, no Retina mapping, no secure-field guard (S3) | `rust/lattice-computer` (WP-05) | Migrate, then delete |
| P0 | `latticeai/api/agent_worker_seam.py`, `latticeai/services/tool_dispatch.py`, `latticeai/core/tool_registry.py`, `latticeai/core/tool_governor.py`, `latticeai/core/permission_mode.py` | Python | Second copy of governance (`is_circuit_breaker`, `classify_tool_call`) that must stay in lockstep with `lattice-agent/src/kernel`; unauthenticated seam (S2) | `lattice-harness::policy`, `lattice-agent::kernel` | Delete after P0 row 1 |
| P1 | `latticeai/models/router/{generation,loading,registry,local_models}.py`, `latticeai/services/{model_engines,engine_adapters,model_loading}.py`, `latticeai/services/model_runtime/*` | Python | GIL-bound single executor, subprocess engine management, no slot accounting, HTTP hop per token stream | `rust/lattice-backends` (WP-01) | Migrate Ollama, llama.cpp, OpenAI-compatible, cloud. Keep MLX in Python as a UDS `ModelBackend` adapter (no Rust MLX binding in the workspace) |
| P1 | `latticeai/api/{worker_compute,worker_resilience,worker_seams}.py`, `latticeai/runtime/*`, `latticeai/worker_app.py`, `latticeai/app_factory.py` | Python | FastAPI plumbing whose only job is carrying requests over loopback TCP | `lattice-harness::ipc` frames over UDS (WP-06) | Shrink to the MLX and neural-embedding adapter |
| P1 | `latticeai/core/{csrf,sessions,users,security,http_origin,policy,config}.py` | Python | Identity logic duplicated from `rust/lattice-auth`; a compute worker should not own identity | Peer credentials on UDS | Delete after WP-06 |
| P2 | `latticeai/core/embedding_providers/*`, `latticeai/core/rerankers.py`, `latticeai/services/embedding_recommendation.py` | Python | torch and sentence-transformers cold start, memory outside slot accounting | `rust/lattice-rag` adapters (WP-02) implementing `Embedder` and `Reranker` | Keep Python runtime short term behind the traits; native runtime `[UNVERIFIED]` (no ONNX or candle dependency in `rust/Cargo.toml`) |
| P2 | `latticeai/services/model_runtime/download.py`, `latticeai/core/hf_revisions.py`, `latticeai/services/{model_catalog,model_capability_catalog,model_capability_registry,model_capability_types}.py` | Python | Downloads without content hashing in the Rust trust path; capability data that `ModelCapabilityProfile` now owns | `rust/lattice-backends/src/{download,catalog}.rs` | Migrate |
| P2 | `lattice_brain/graph/_kg_common/*`, `lattice_brain/ingestion/*`, `lattice_brain/embeddings.py` | Python | Overlaps `rust/lattice-core/src/extract/{concepts,triples}.rs` and `rust/lattice-ingest` | Existing crates | Delete after a caller audit; remaining callers `[UNVERIFIED]` |
| P3 | `lattice_brain/multimodal/*` | Python | ffmpeg subprocess, model-bound captioning | Stay; launch ffmpeg through `SandboxExecutor` | Keep |
| P3 | `latticeai/tools/documents.py` | Python | Overlaps `rust/lattice-render` | `lattice-render` | Delete after parity check `[UNVERIFIED]` |
| P3 | `latticeai/services/{process_audit,architecture_readiness,product_readiness,p_reinforce,search_service,voice_capture,multimodal_ports}.py` | Python | Diagnostics and thin ports | — | Keep or drop case by case |
| — | `frontend/src` (368 files) | TS/TSX | UI | — | Keep (thin UI) |
| — | `vscode-extension/*.ts`, `browser-extension/*.js` | TS/JS | Thin clients over the product API | — | Keep |
| — | `bin/ltcai.js`, `bin/search.js` | JS | npm launcher | — | Keep |
| — | `scripts/*.mjs`, `scripts/*.py`, `scripts/start_ai.sh` | JS/Python/sh | Release and gate tooling | — | Keep |
| — | `plugins/`, `skills/` | mixed | Contents `[UNVERIFIED]` | — | Not assessed |

## 3. Target Architecture & Migration Map

### 3.1 Process and IPC topology

```
 UI (Tauri webview, VS Code, browser ext)          role: Ui               TCC: none
      | loopback HTTP (browser only) / UDS
 lattice-host: gateway + Orchestrator              role: Orchestrator     TCC: none, network: deny
      |-- UDS <data_dir>/ipc/model_backend.sock --> Model backends        role: ModelBackend     secrets + egress allowlist
      |-- UDS <data_dir>/ipc/rag_memory_worker.sock --> RAG + memory      role: RagMemoryWorker  network: deny
      |-- UDS <data_dir>/ipc/code_sandbox_worker.sock --> Sandbox         role: CodeSandboxWorker  spawns Seatbelt children
      +-- UDS <data_dir>/ipc/computer_use_agent.sock --> Computer use     role: ComputerUseAgent TCC: Accessibility, ScreenRecording
```

- Data directory: `lattice_core::paths::data_dir()` (`~/.ltcai`). Socket directory mode `0700`, socket mode `0600` (`ipc::SOCKET_DIR_MODE`, `ipc::SOCKET_MODE`).
- Frame: 4-byte big-endian length plus JSON `IpcEnvelope` / `IpcReply`, at most `ipc::MAX_FRAME_BYTES` (8 MiB).
- Admission (`IpcGuard::admit`): API version, peer uid equals own uid, `sender` equals authenticated role, `target` equals own role, route table, `PolicyEngine` `IpcCall`, strictly increasing sequence per peer pid, deadline.
- Call matrix (`policy::default_manifests`): Ui to Orchestrator; Orchestrator to the four workers; RagMemoryWorker to ModelBackend (embeddings); CodeSandboxWorker, ComputerUseAgent, ModelBackend call nobody.
- Phase-in: until WP-06 lands all roles run inside `lattice-host` as logical roles; the policy engine and traits are identical in both layouts.

### 3.2 Crate map

| Crate | Zone | Contents | Depends on |
|-------|------|----------|------------|
| `rust/lattice-harness-api` | A (written) | Traits, structs, enums, errors for all 8 pillars | `serde`, `serde_json` |
| `rust/lattice-harness` | A (written) | Policy engine, IPC codec and guard, strategy adapter, JSON repair, router, slot manager, prompt builder, output compaction, circuit breaker, DAG scheduler, orchestrator loop, sub-agents, best-of-N, computer-use driver, eval gates, mocks | api, `tokio`, `sha2` |
| `rust/lattice-backends` | B WP-01 | `ModelBackend` implementations, download, catalog | api, `reqwest`, `tokio` |
| `rust/lattice-rag` | B WP-02 | `Retriever`, `Reranker`, `Embedder`, `CodeGraph` | api, `lattice-retrieval`, `lattice-ingest`, `lattice-core` |
| `rust/lattice-memory` | B WP-03 | `MemoryStore`, `ContradictionDetector`, `Consolidator`, `TrajectorySink`, `EvalRunner` | api, `rusqlite`, `lattice-core` |
| `rust/lattice-sandbox` | B WP-04 | `PatchApplier`, `StaticGate`, `SandboxExecutor`, `StackTraceExtractor`, `WorkspaceBrancher`, `OutputSpool` | api, `tokio`, `libc`, tree-sitter crates already used by `lattice-ingest` |
| `rust/lattice-computer` | B WP-05 | `UiInspector`, `ScreenCapturer`, `InputInjector`, `KillSwitch` | api, macOS binding crates (new, versions `[UNVERIFIED]`) |
| `rust/lattice-ipc` plus `lattice-host` wiring plus `frontend` | B WP-06 | UDS server and client, `SecretStore` (Keychain), `ApprovalBroker`, routes, UI | api, harness, `tokio` |

### 3.3 Existing code to new modules

| Existing | Becomes |
|----------|---------|
| `lattice-agent/src/kernel/profile.rs`, `probe.rs` (`AgentProfile`, `ProbeVerdict`) | Source of `ModelCapabilityProfile.measured_json_reliability`; `standard/compact/guided` map to `NativeTools or JsonRepair / JsonRepair with prefill / ReAct` (WP-01 adapter) |
| `lattice-agent/src/seam/worker.rs` (`CompletionTransport`, `OpenAiCompatTransport`), `lattice-core/src/llm_http`, `lattice-chat/src/cloud/{adapter,provider}.rs` | `lattice-backends` `ModelBackend` implementations |
| `lattice-agent/src/kernel/agentloop` | Stays the product loop; `lattice_harness::orchestrator::Orchestrator` is introduced beside it behind a flag (WP-06), then replaces it after trajectory parity |
| `lattice-agent/src/tools/host.rs` (`ToolHost`, `NativeTools`), `tools/catalog.rs` (`ToolCatalog`) | Wrapped by a `ToolRegistry` adapter (WP-06); each native tool becomes a `Tool` with `ResourceClaim` |
| `lattice-agent/src/kernel/{policy,mode,permission,governor,breaker}.rs` | Inputs to `PolicyEngine`: `PermissionMode::{Strict,Trusted,Bypass}` equals `AutonomyMode`; governor change classes equal `RiskLevel` |
| `lattice-agent/src/kernel/workflow/dag.rs` | Durable workflow DAG stays; per-turn tool DAG is `lattice_harness::scheduler::DagScheduler` |
| `lattice-retrieval` (`hybrid`, `bm25`, `rerank`, `context_budget`), `lattice-ingest/src/chunk/ast.rs` | Behind `Retriever`, `Reranker`, `CodeGraph` (WP-02) |
| `lattice-retrieval/src/memory_api`, `lattice-core/src/learning_loop.rs` | Behind `MemoryStore` (WP-03) |
| `lattice-agent/src/kernel/{trace,eval}.rs` | `TrajectorySink` adapter and eval suites (WP-03) |
| `lattice-agent/src/tools/{exec,command,shell}.rs`, `kernel/agentloop/recovery.rs` | `SandboxExecutor`, `PatchApplier` (WP-04) |
| `lattice-agent/src/tools/desktop.rs`, `tools/native_readonly/screenshot.rs`, `latticeai/tools/computer.py` | `lattice-computer` (WP-05) |

### 3.4 Data flow of one run

1. `Orchestrator::run(TaskRequest, CancelToken)`: tool discovery (`ToolRegistry::pinned` plus `search`), memory recall, repo map, retrieval.
2. `ModelRouter::route` picks model and `ToolCallingMode` from `ModelCapabilityProfile` and `Difficulty`.
3. `PromptBuilder::build` lays out: static system message, session-stable system message, append-only history, one tail user message.
4. Egress check (`ActionKind::ModelEgress`), slot lease (`SlotManager`), optional KV prewarm, `ModelBackend::generate`.
5. `strategy::parse` yields `ModelAction::ToolCalls` or `ModelAction::Final`, with every repair named.
6. Tool calls become a `ToolDag`; `DagScheduler::execute` runs conflict-free waves with policy, approval, timeout, retry, compaction.
7. Failures feed `CircuitBreaker`; the strongest `BreakerAction` switches mode, escalates the model, or aborts.
8. A final answer goes to `Verifier`; an unreachable verifier resolves to `RunStatus::NeedsReview`.
9. `MemoryStore::record_episode`, `TrajectoryEvent::RunFinished`.

### 3.5 State machines

- Run: `Recall -> Route -> Assemble -> Generate -> Parse -> (Act -> Observe -> Assemble)* -> Verify -> Finish`. Terminal: `Succeeded`, `Failed`, `NeedsReview`, `Aborted`, `Cancelled`. Step budget exhausted resolves to `NeedsReview`.
- Tool-calling mode cascade (per model): `NativeTools -> ConstrainedDecoding -> JsonRepair -> ReAct`, skipping modes the profile lacks (`strategy::next_mode`).
- Model cascade: tier target from difficulty (`Slm < Mid < Frontier`), raised one tier per `escalate_after_failures`; failed models are excluded for the rest of the run.
- Breaker per signature: count < 2 `Continue`; >= 2 `SwitchStrategy`; >= 3 `Escalate`; >= 5 or 12 failures in total `Abort` (`BreakerConfig::default`).
- Slot: `absent -> resident(active n) -> idle -> evicted`; eviction picks the least recently used idle unpinned model and calls `ModelBackend::unload`.
- Patch (WP-04): `snapshot -> apply -> static gate -> (pass: keep | fail: rollback)`.
- Computer-use step: `kill-switch check -> inspect -> policy -> inject -> post-condition poll -> report`.
- Memory (WP-03): `Working -> Episodic` at run end; `Episodic -> Semantic/Procedural` only through `Consolidator` after contradiction check; contradictions become `Quarantine` or `Supersede`, never silent overwrite.

### 3.6 Invariants

Security (1)
- I-1 Default deny: an actor without a `PrivilegeManifest` or without the needed `Capability` is denied.
- I-2 `RiskLevel::Destructive` is always denied; `RiskLevel::Mutation` always requires approval, in every `AutonomyMode` (proposal-first, AGENTS.md).
- I-3 `ActionKind::Execute` is allowed only for `CodeSandboxWorker`. `InputInject` with `target: Some(_)` is always denied.
- I-4 Paths are normalised lexically by the policy engine; file tools must canonicalise symlinks before asking (as `Workspace::resolve` does today).
- I-5 `SecretValue` has no `Serialize` and a redacted `Debug`; secrets never enter prompts, trajectories, or IPC payloads.
Model orchestration (2)
- I-6 No per-model-name branch anywhere; behaviour derives from `ModelCapabilityProfile` fields only.
- I-7 Every tolerance applied to model output is deterministic and listed in `ParsedTurn.repairs`.
- I-8 Cloud models are excluded when `RoutingRequest.sensitive` or `allow_cloud == false`.
Context (3)
- I-9 The stable prefix (messages `0..stable_prefix_messages`) is a pure function of static and session-stable segments ordered by `(priority desc, source asc)`; relevance never reorders it. `prefix_hash` changes only when that content changes.
- I-10 History is append-only between compactions; when over budget the oldest unpinned messages are dropped and no orphan `Role::Tool` message is left at the head.
- I-11 `total_tokens <= context_window - reserved_output - safety_margin`.
- I-12 Backends must coalesce adjacent same-role messages when the chat template requires alternation.
Retrieval (4)
- I-13 `RetrievedChunk.fused_score` is RRF over channel ranks; a missing channel is reported in `RetrievalResult.degraded`, never hidden.
Memory (5)
- I-14 Only `verified` semantic and procedural records enter the stable prefix.
Tools (6)
- I-15 Two nodes run in the same wave only if their `ResourceClaim`s do not conflict and both tools are `parallel_safe`; conflicting nodes keep declared order.
- I-16 A dependant of a failed non-optional node is `Skipped`, never executed.
- I-17 Tool output above its token budget is cut to head plus tail and the full text is spooled; the marker names the handle.
- I-18 A retry happens only for transient errors of idempotent tools, at most `SchedulerConfig.max_attempts`.
Code (7)
- I-19 No patch is applied without a snapshot; a failing static gate triggers rollback before anything executes.
Computer use and eval (8)
- I-20 An engaged `KillSwitch` blocks every step before inspection.
- I-21 Eval gates fail closed: a metric with no observation or too few samples fails (`gates::evaluate_gates`).

## 4. Implementation Order & Crate Dependency DAG

```
lattice-harness-api  (A)
   ^        ^         ^          ^          ^           ^
   |        |         |          |          |           |
lattice-  lattice-  lattice-  lattice-   lattice-   lattice-harness (A)
backends  rag       memory    sandbox    computer        ^
(WP-01)   (WP-02)   (WP-03)   (WP-04)    (WP-05)         |
   ^        ^         ^          ^          ^            |
   +--------+---------+----------+----------+---- lattice-ipc + lattice-host wiring (WP-06)
```

Order: (0) compile and fix Zone A, section 6. (1) WP-01 and WP-04 in parallel. (2) WP-02, WP-03. (3) WP-05. (4) WP-06. (5) WP-07 after each owning WP lands. No Zone B crate may depend on another Zone B crate; composition happens only in `lattice-host`.

## 5. Zone B Work Orders

Rules for every work order: implement only the named traits from `rust/lattice-harness-api/src`; do not edit either Zone A crate (file an issue instead); no comments in source (AGENTS.md); files under 1000 lines; add the crate to `rust/Cargo.toml` `members` and `[workspace.dependencies]`, to `RUST_CRATES` in `scripts/bump_version/cargo.py` and `tests/unit/test_version_consistency.py`, with `version.workspace = true`; every async trait method returns `lattice_harness_api::BoxFuture`; map every failure to `HarnessError` with a truthful `transient` flag; tests use `lattice_harness::mock` and never touch the network or download weights.

### WP-01 Model Backends (Ollama / llama.cpp / MLX / Cloud)

- Files: `rust/lattice-backends/Cargo.toml`, `src/lib.rs`, `src/ollama.rs`, `src/llamacpp.rs`, `src/openai_compat.rs`, `src/anthropic.rs`, `src/mlx_bridge.rs`, `src/render.rs`, `src/profile_probe.rs`, `src/catalog.rs`, `src/download.rs`, `tests/contract.rs`.
- Implement `model::ModelBackend` for each backend:
  - `fn profile(&self) -> ModelCapabilityProfile`
  - `fn generate<'a>(&'a self, request: GenerationRequest, sink: Option<Arc<dyn TokenSink>>) -> BoxFuture<'a, HarnessResult<GenerationResponse>>`
  - `fn prewarm<'a>(&'a self, prefix: Vec<ChatMessage>, cache_key: String) -> BoxFuture<'a, HarnessResult<PrewarmReport>>`
  - `fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>>`
  - `fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>>`
- I/O invariants:
  - `Constraint::JsonSchema` maps to the backend's structured-output field; `Constraint::Gbnf` maps to the llama.cpp `grammar` field; a backend that cannot honour the constraint returns `HarnessError::Unsupported` and must not silently ignore it.
  - `GenerationRequest.tools` non-empty means native tool calling; returned calls populate `GenerationResponse.tool_calls` with `arguments` as a JSON object (parse string arguments; on parse failure return `HarnessError::ModelOutput`).
  - `prefill`: the returned `text` must start with it.
  - Caching: messages with `cache_breakpoint == true` map to explicit cache markers where `PromptCaching::ExplicitBreakpoints`; for `PromptCaching::KvPrefix` keep one slot per `cache_key` and send the identical prefix bytes (llama.cpp `cache_prompt`, Ollama `keep_alive`; exact field names `[UNVERIFIED]` — confirm against the server documentation before use).
  - `render.rs`: coalesce adjacent same-role messages (I-12); render `ContentPart::ToolCall` / `ToolResult` as text when `ModelCapabilityProfile.tool_role == false` (assistant `Action` block, user `Observation:` block).
  - `TokenUsage.cache_read` and `cache_write` come from the server; report 0 when unknown, never an estimate.
  - `profile_probe.rs` fills `measured_json_reliability` by reusing `lattice_agent::kernel::probe` scoring (`score_action`, `verdict_for`); cache per model id and crate version. Do not infer capability from the model name (I-6).
  - `mlx_bridge.rs` talks to the Python MLX adapter through `security::IpcTransport` only; no HTTP.
  - API keys arrive through `security::SecretStore::get(ProcessRole::ModelBackend, &SecretRef)`; never from disk, never logged.
- Errors: connect failure, 429, 5xx, timeout are `Backend{transient: true}`; 4xx is `transient: false`; exceeding `timeout_ms` is `HarnessError::Timeout`.
- Prohibited: reading `users.json` or `cloud_provider.json`; putting prompts on argv; spawning engine processes without `env_clear`; model-name conditionals.
- Tests: `cargo test -p lattice-backends`. Pass: each backend against an in-process axum stub verifies request shape for all four `ToolCallingMode`s, prefill guarantee, error classification, and that a `Constraint` the stub rejects surfaces as `Unsupported`; `cargo test -p lattice-harness --test orchestrator_loop` stays green.

### WP-02 Hybrid RAG & Tree-sitter Code Graph

- Files: `rust/lattice-rag/Cargo.toml`, `src/lib.rs`, `src/hybrid.rs`, `src/rrf.rs`, `src/rerank.rs`, `src/embed.rs`, `src/chunk.rs`, `src/code_graph.rs`, `src/repo_map.rs`, `tests/recall.rs`.
- Implement `retrieval::Retriever`, `Reranker`, `Embedder`, `CodeGraph`:
  - `fn retrieve<'a>(&'a self, query: RetrievalQuery) -> BoxFuture<'a, HarnessResult<RetrievalResult>>`
  - `fn rerank<'a>(&'a self, query: &'a str, chunks: Vec<RetrievedChunk>, top_k: usize) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>>`
  - `fn embed<'a>(&'a self, texts: Vec<String>, kind: EmbedKind) -> BoxFuture<'a, HarnessResult<Vec<Vec<f32>>>>`, `fn dimensions(&self) -> usize`
  - `fn repo_map<'a>(&'a self, request: RepoMapRequest) -> BoxFuture<'a, HarnessResult<RepoMap>>`, `definitions`, `callers`, `callees`, `reindex`
- Reuse, do not rewrite: `lattice_retrieval::{hybrid_search, bm25f_search, vector_search}`, `lattice_retrieval::rerank`, `lattice_ingest::chunk::ast::{CodeLanguage, ast_segments}`, `lattice_core::embed_http`.
- Invariants: fused score = sum over channels of `1 / (60 + rank)` with rank starting at 1; ties broken by `chunk_id` ascending; child chunks carry `parent_id` and, when `expand_parents`, the parent text replaces the child once per parent; `context_header` holds the contextual-retrieval prefix (document title plus section path) and is counted in `tokens`; `token_budget > 0` truncates the result list, never a chunk body; a reranker timeout returns the RRF order and adds `"rerank"` to `degraded`; repo map lists files ranked by reference count from the call graph, signatures only, within `token_budget`, deterministic for identical inputs (it sits in the stable prefix, I-9).
- Edge cases: empty query returns an empty result, not an error; missing vector index returns BM25-only plus `degraded = ["dense"]`; unsupported language files are skipped in the code graph.
- Prohibited: downloading weights at query time; mutating the graph (read path only; writes go through `lattice_core::graph_write::GraphWriter`); breaking the frozen goldens under `rust/fixtures/golden`.
- Tests: `cargo test -p lattice-rag` and `cargo test -p lattice-retrieval`. Pass: RRF unit vectors, parent expansion, degraded paths, repo-map determinism (two runs byte-identical), Recall@5 >= 0.80 on the existing fixture corpus used by `lattice-retrieval/tests/rag_eval.rs` (dataset shape `[UNVERIFIED]` — read that test first), no golden changes.

### WP-03 3-Tier Memory & Trajectory Eval Gate

- Files: `rust/lattice-memory/Cargo.toml`, `src/lib.rs`, `src/store.rs`, `src/schema.rs`, `src/contradiction.rs`, `src/consolidate.rs`, `src/trajectory.rs`, `src/eval.rs`, `tests/memory.rs`, `tests/eval_gate.rs`.
- Implement `memory::{MemoryStore, ContradictionDetector, Consolidator}`, `eval::{TrajectorySink, EvalRunner}`:
  - `recall(MemoryQuery) -> Vec<MemoryRecord>`, `remember(MemoryRecord) -> MemoryId`, `record_episode(Episode)`, `forget(&MemoryId)`, `touch(Vec<MemoryId>)`
  - `detect(&MemoryRecord, Vec<MemoryRecord>) -> Vec<Contradiction>`
  - `consolidate(since_ms) -> ConsolidationReport`
  - `TrajectorySink::record(TrajectoryRecord)` (synchronous, must not block: push to a bounded channel, drop-oldest with a counter)
  - `EvalRunner::run(suite) -> Vec<MetricValue>` for `RagRecallAtK`, `ToolCallAccuracy`, `CodeExecPassRate`, `ComputerUseSuccessRate`, `CostPerSuccess`
- Storage: new SQLite file `<data_dir>/harness_memory.sqlite` via `rusqlite` (workspace version); additive schema only; never touch `knowledge_graph.sqlite` tables directly.
- Invariants: `Working` records are session-scoped and deleted at session end; `remember` of a `Semantic` or `Procedural` record runs contradiction detection first and stores a contradicted record as unverified with `supersedes` unset; promotion to verified happens only inside `consolidate`; `consolidate` is idempotent for the same `since_ms`; `recall` with `verified_only` never returns unverified rows (I-14); trajectory rows are append-only JSONL at `<data_dir>/trajectories/<run_id>.jsonl`, one `TrajectoryRecord` per line, `sequence` strictly increasing; `CostPerSuccess` = total `cost_usd` of all runs divided by count of `RunStatus::Succeeded`, undefined (no value emitted) when that count is 0.
- Edge cases: clock skew (use the record's `at_ms`, never wall time, for ordering); duplicate `remember` of identical text merges (`uses += 1`).
- Prohibited: LLM calls on the recall path; storing secrets or raw screenshots; blocking I/O inside `TrajectorySink::record`.
- Tests: `cargo test -p lattice-memory`. Pass: tier lifecycle, contradiction quarantine, idempotent consolidation, JSONL ordering under 8 concurrent writers, and `lattice_harness::gates::evaluate_gates(&default_thresholds(), &values)` fails closed when any metric is missing.

### WP-04 Code-Write-Verify-Execute Sandbox

- Files: `rust/lattice-sandbox/Cargo.toml`, `src/lib.rs`, `src/patch.rs`, `src/unified_diff.rs`, `src/snapshot.rs`, `src/gate.rs`, `src/seatbelt.rs`, `src/exec.rs`, `src/limits.rs`, `src/stacktrace.rs`, `src/worktree.rs`, `src/spool.rs`, `tests/patch.rs`, `tests/sandbox.rs`.
- Implement `code::{PatchApplier, StaticGate, SandboxExecutor, StackTraceExtractor}`, `tool::{WorkspaceBrancher, OutputSpool}`:
  - `snapshot(&RunId, Vec<String>) -> SnapshotId`, `apply(PatchSet) -> PatchOutcome`, `rollback(&SnapshotId)`
  - `check(root, files) -> GateReport`
  - `execute(ExecRequest) -> ExecResult`
  - `extract(stderr, workspace_root) -> Option<ExecFailure>`
  - `fork(BranchSpec) -> Vec<BranchHandle>`, `adopt(&BranchHandle)`, `discard(Vec<BranchHandle>)`
  - `persist(&RunId, &ToolCallId, content) -> OutputHandle`
- Invariants: `apply` takes a snapshot of every touched path first and is atomic per `PatchSet` (any failing patch restores all files); `Patch::SearchReplace` fails unless the search text occurs exactly `expected_occurrences` times; unified diff hunks must match context exactly (no fuzz); writes use temp file plus rename; `StaticGate` runs tree-sitter parse for languages already in `lattice-ingest/Cargo.toml` and reports linters or type checkers that are not installed in `GateReport.skipped` (a skipped gate is not a pass: `passed` requires zero `Severity::Error` and at least `GateKind::Syntax` run); `SandboxExecutor` generates a Seatbelt profile from `SandboxProfile` (`(deny default)`, read roots, write roots, network per `NetworkPolicy`) and launches via `/usr/bin/sandbox-exec -p` with `env_clear`, absolute program path, `setrlimit` for CPU, address space, file size, process count through `libc`, wall-clock kill at `limits.wall_ms`, output capped at `max_output_bytes` with overflow spooled; sandbox denials parsed into `sandbox_violations`; `SandboxKind::Virtualization` and `Container` return `Unsupported` until implemented; worktrees live under `<data_dir>/worktrees/<run_id>/<n>` and `adopt` produces a change proposal for existing files (I-2), never a direct overwrite; spool files live under `<data_dir>/spool/<run_id>/` with mode `0600` and a SHA-256 in the handle.
- Edge cases: binary files (refuse patch); CRLF (preserve); path escaping the workspace after canonicalisation (`PolicyDenied`); non-macOS build (`Unsupported` behind `cfg`, crate still compiles on Linux CI).
- Prohibited: `sh -c`; inheriting the parent environment; network in the default profile; following symlinks out of a root; deleting worktrees outside the worktree directory.
- Tests: `cargo test -p lattice-sandbox`. Pass: atomic rollback on a mid-set failure; exact-occurrence rule; Python, Rust, and Node stack traces parsed into frames with `in_workspace` set; on macOS a child that writes outside its write root or opens a socket is denied and reported; wall and CPU limits kill a busy loop; Linux run skips the Seatbelt tests and passes.

### WP-05 macOS Computer Use (AXUIElement / ScreenCaptureKit / CGEvent)

- Files: `rust/lattice-computer/Cargo.toml`, `src/lib.rs`, `src/ax.rs`, `src/capture.rs`, `src/roi_diff.rs`, `src/input.rs`, `src/coords.rs`, `src/kill_switch.rs`, `src/permissions.rs`, `src/stub.rs`, `tests/driver.rs`.
- Implement `computer::{UiInspector, ScreenCapturer, InputInjector, KillSwitch}`:
  - `inspect(InspectRequest) -> UiSnapshot`, `focused_element() -> Option<UiElement>`
  - `capture(CaptureRequest) -> CaptureResult`
  - `inject(InputEvent, &DisplayInfo)`
  - `engaged()`, `engage(reason)`, `reset()`
- Invariants: AX first — `inspect` walks `AXUIElement` from the frontmost application bounded by `max_elements` and `max_depth` and sets `UiElement.secure` for secure text fields (subrole name `[UNVERIFIED]` — confirm in Apple documentation); all coordinates in the API are logical points, converted with `DisplayInfo::to_pixels` only at the injection and capture boundary; `capture` uses ScreenCaptureKit on the requested region, downsizes to `max_edge_px`, and with `previous` set returns `unchanged = true` and no new handle when the ROI diff is below threshold; `redact_secure` blacks out frames of secure elements; `estimated_vision_tokens` is reported for the stored image; `inject` posts `CGEvent`s and returns only after the event is posted; the kill switch is a global hotkey (default chord `[UNVERIFIED]` — pick one not used by `src-tauri/src/shortcuts.rs`) that sets an atomic flag checked by `ComputerUseDriver` before every step (I-20); `permissions.rs` reports TCC state for Accessibility and Screen Recording without prompting.
- The driver contract is `lattice_harness::computer::ComputerUseDriver::execute_step`; this crate supplies only the four trait implementations and must not call the policy engine itself.
- Edge cases: missing TCC grant returns `HarnessError::PolicyDenied{action: "tcc", ..}`; multi-display coordinates use the display containing the point; secure input mode enabled system-wide blocks `InputEvent::Type`.
- Prohibited: AppleScript or `osascript` for input; whole-display capture unless `region` and `app_bundle_id` are both absent; storing captures outside `<data_dir>/captures`; any network use.
- Dependencies: macOS binding crates are new to the workspace; names and versions `[UNVERIFIED]` — choose maintained crates, pin exact versions, gate with `cfg(target_os = "macos")` and provide `stub.rs` so Linux CI compiles.
- Tests: `cargo test -p lattice-computer`. Pass: coordinate round-trip at scale 1.0 and 2.0, ROI diff unit tests on synthetic buffers, kill-switch flag semantics, and `ComputerUseDriver` with the stub implementations blocks typing into a secure element. Live AX tests are `#[ignore]`.

### WP-06 UI & IPC Bridge

- Files: `rust/lattice-ipc/Cargo.toml`, `src/lib.rs`, `src/server.rs`, `src/client.rs`, `src/keychain.rs`, `src/approvals.rs`, `tests/uds.rs`; `rust/lattice-host/src/gateway/harness.rs` (new routes), `rust/lattice-host/src/supervisor` (role processes); `frontend/src` (run timeline, approval prompts, kill-switch indicator); `src-tauri/src` (socket bootstrap).
- Implement `security::{IpcTransport, IpcHandler, PeerAuthenticator, SecretStore, ApprovalBroker, AuditSink}`:
  - Server: `tokio::net::UnixListener` at `lattice_harness::ipc::socket_path(data_dir, role)`; create the directory with `SOCKET_DIR_MODE`, the socket with `SOCKET_MODE`; read peer uid and pid from `UnixStream::peer_cred`; frames via `ipc::read_frame` / `write_frame`; every envelope passes `IpcGuard::admit` before `IpcHandler::handle`.
  - Client: `IpcTransport::call` with per-connection monotonically increasing `sequence` and `deadline_ms`.
  - `SecretStore` on the macOS Keychain (binding crate `[UNVERIFIED]`); plus a one-shot migration that moves `users.json` `api_keys` and `cloud_provider.json` `api_key` into the Keychain and removes the plaintext (S4).
  - `ApprovalBroker` adapter over the existing change-proposal flow in `rust/lattice-platform/src/governance/change_proposals.rs`: `Mutation` becomes `ApprovalOutcome::Staged`.
  - `ToolRegistry` adapter over `lattice_agent::tools::host::NativeTools` and `tools::catalog::ToolCatalog`: one `Tool` per native tool, `ResourceClaim` from path arguments, `RiskLevel` from `kernel::governor::classify_tool_call`.
  - Host route `POST /harness/run` behind a feature flag env `LATTICEAI_HARNESS=1` that builds `OrchestratorDeps` and streams `TrajectoryRecord`s over SSE; default off; the existing agent routes are unchanged.
- Invariants: a connection whose peer uid differs from the server uid is closed before any frame is read; a frame above `MAX_FRAME_BYTES` closes the connection; stale socket files are unlinked only if owned by the current uid; the response always carries a `loop`-equivalent trace summary (AGENTS.md agent-loop rule); OpenAPI is regenerated (`npm run frontend:openapi`) when routes change.
- Prohibited: TCP between role processes; secrets in envelopes; removing or bypassing `lattice_auth::csrf_guard` on browser routes; changing default behaviour with the flag off.
- Tests: `cargo test -p lattice-ipc`, `cargo test -p lattice-host`, `npm run test:frontend`. Pass: round-trip over a temp-dir socket; rejected replayed sequence; rejected wrong-role sender; oversize frame closes the connection; `/harness/run` with `lattice_harness::mock::ScriptedBackend` returns `RunStatus::Succeeded`; flag off returns 404.

### WP-07 Non-Rust-to-Rust Migrations

Execute the rows of section 2 in priority order; each row is its own change set.

- For every row: (1) list remaining callers with `rg`; (2) land the Rust replacement behind its Zone A trait; (3) switch the caller; (4) delete the non-Rust file and its tests; (5) remove now-unused entries from `pyproject.toml` and `rust/fixtures/worker_allowlist.json`; (6) regenerate OpenAPI if a worker route disappears.
- P0 `latticeai/tools/computer.py`: depends on WP-05. Remove the `pointer` extra from `pyproject.toml` and the pointer tools from the worker registry; `lattice_agent::tools::desktop::pointer_tool` then routes to `ComputerUseDriver`.
- P0 governance duplicates: after the previous item, delete `agent_worker_seam.py` `/agent/tool` and the Python `is_circuit_breaker` / `classify_tool_call` copies; keep `/agent/llm` until WP-01 lands.
- P1 model runtime: depends on WP-01. Order: OpenAI-compatible, Ollama, llama.cpp, cloud, then MLX bridge. The Python worker keeps only MLX generation and neural embedding.
- P1 worker plumbing and identity: depends on WP-06. Replace HTTP seams with UDS frames; delete `latticeai/core/{csrf,sessions,users,security,http_origin}.py` once no HTTP surface remains.
- P2 embeddings, downloads, catalog, KG extraction duplicates: depends on WP-02.
- Invariants: behaviour parity proven by the existing frozen fixtures (`rust/fixtures/**`) and Python tests before deletion; coverage gates (`fail_under = 100` for Python) stay green by deleting tests together with code; no user data migration without a reversible path.
- Prohibited: deleting a Python module that still has an importer; changing a frozen golden to make a port pass; keeping a compatibility shim after its last caller is gone.
- Tests: `npm run rust:test`, `npm run test`, `npm run lint`. Pass: all green, and `rg -n "<deleted module name>"` over the repo returns no importers.

## 6. Handoff for Compile Verification (Zone A)

Zone A was written without invoking cargo. Required before merge:

1. `cd rust && cargo check --workspace --all-targets` then `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all`; fix what surfaces in `lattice-harness-api` and `lattice-harness` only.
2. Lockfiles: `rust/Cargo.lock` and `src-tauri/Cargo.lock` do not yet list `lattice-harness-api` and `lattice-harness`. `tests/unit/test_version_consistency.py::test_rust_lockfiles_agree` fails until both are regenerated (`cargo check` in `rust/` and in `src-tauri/`). `lattice-host` now depends on `lattice-harness` so both lockfiles carry the entries.
3. `cargo test -p lattice-harness-api -p lattice-harness`. Expected: unit tests in `runtime`, `policy`, `ipc`, `repair`, `strategy`, `router`, `slots`, `context`, `compaction`, `breaker`, `scheduler`, `computer`, `gates` and the five cases in `tests/orchestrator_loop.rs` pass. `scripts/bump_version/cargo.py` and `tests/unit/test_version_consistency.py` already list both crates.
4. `npm run check:no-comments` and `npm run check:max-file-lines` (both scan tracked files only, so run them after `git add`). `npm run docs:check-languages`: `plans.md` is English-only; whether a root-level plan needs a language badge is `[UNVERIFIED]`.
5. Known gaps, by design: no UDS listener (WP-06), no real backends (WP-01), `serde_json` map ordering is insertion order in this workspace (`preserve_order` is enabled by `lattice-retrieval`) so `runtime::canonical_json` is used wherever a stable digest is needed.
6. Nothing in this change is committed, tagged, or released; no documentation gate was run.

### Zone A file index

`rust/lattice-harness-api/src`: `lib.rs`, `error.rs`, `ids.rs`, `security.rs`, `model.rs`, `context.rs`, `retrieval.rs`, `memory.rs`, `tool.rs`, `code.rs`, `computer.rs`, `eval.rs`.

`rust/lattice-harness/src`: `lib.rs`, `runtime.rs`, `policy.rs`, `ipc.rs`, `repair.rs`, `strategy.rs`, `router.rs`, `slots.rs`, `context.rs`, `compaction.rs`, `breaker.rs`, `scheduler.rs`, `orchestrator.rs`, `task.rs`, `subagent.rs`, `branching.rs`, `computer.rs`, `gates.rs`, `mock.rs`; `tests/orchestrator_loop.rs`.
