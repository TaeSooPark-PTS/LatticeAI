[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](docs/ko/ARCHITECTURE.md)

# Lattice AI architecture

Current release: **16.2.0 — Trusted Local Workspace**.

Lattice AI runs a local Rust server, `lattice-host`. It serves Web Studio (including the Three.js PBR 3D Knowledge Explorer and Blender-authored `.glb` spatial assets) and handles requests from the desktop app, CLI, and extensions. A SQLite database stores the knowledge graph, spatial bookmarks and export ledgers, source metadata, and conversation state. The host runs local `llama.cpp` inference natively and can start a Python worker on loopback for optional Apple Silicon MLX compute.

For every crate's layer, responsibility, direct/transitive blast radius, and verification commands, see the [**41-Crate Ownership & Change-Impact Map**](docs/CRATE_MAP.md).

## 16.2.0 implementation boundaries

Lattice AI 16.2.0 focuses on a low-maintenance local model runtime experience: read-only local model auto-discovery (`rust/lattice-backends/src/runtime/discovery.rs`, `discovery_scan.rs`), budget-driven multi-model residency with LRU auto-eviction and `TransitionGate` load/unload serialization (`local_hub.rs`, `registry.rs`), the Local Models Hub UI (`frontend/src/features/library/LocalModelsSection.tsx`), canonical read-only external model root allowlists across `latticeai/worker_app.py`, `sandbox_cmd.rs`, `seatbelt.rs`, and `linux_bwrap.rs`, and strictly opt-in Anthropic Resumable Messages Beta (`rust/lattice-backends/src/anthropic_resumption.rs`, `anthropic.rs`) for long-running tasks. The Brain store remains at format 5. Back up the complete data directory before upgrading.

The Rust workspace contains 41 crates across six enforced layers (`L0`–`L4` + `Dev`) with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `FitPlanner` (`POST /models/fit`), DFlash-2 speculative decoding (`--spec-type draft-dflash2`), and `MmprojCompatCache`, `lattice-harness` owns governed orchestration, `lattice-render::spatial::glb` owns zero-dependency binary glTF 2.0 export, `lattice-search::graph_layout` owns deterministic 3D spatial layouts and `snapshot_id` digests, `lattice-chat::pipeline::spatial` streams `event: retrieval_edges` SSE beams, and `lattice-host::gateway::spatial` serves all 12 `/api/spatial/*` routes including opt-in TOFU-pinned Blender 5.3.1 `.blend` exports inside `GovernedSandbox`. Model assets require explicit installation and SHA-256 verification. Queries never download models.

The Brain store is at `KG_DB_FORMAT_VERSION = 5` (16.0.0 used format 4). An older store is copied and the copy verified before it is upgraded, and it is not opened without that copy. `spatial_bookmarks` and `spatial_export_jobs` are strictly additive and trigger-free (using deterministic `graph_revision(conn)`), preserving `.latticebrain` archive restore compatibility. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Follow a file through the system

```mermaid
flowchart LR
    client["Web Studio, desktop, CLI, extensions"]
    host["lattice-host<br/>Product API and request guards"]
    ingest["Ingestion<br/>Parse and split into chunks"]
    store[("SQLite<br/>Sources, chunks, graph")]
    search["Retrieval<br/>Keyword, vector, graph"]
    chat["Chat<br/>Gather context and check citations"]
    compute["Model compute<br/>Direct model HTTP or Python worker"]

    client --> host
    host -->|Add source| ingest
    ingest -->|GraphWriter| store
    host -->|Search| search
    host -->|Ask| chat
    search -->|Read| store
    chat -->|Get context| search
    chat -->|Generate answer| compute
```

1. **Add a source.** `lattice-ingest` accepts the import, sniffs file formats (including `.hwpx` and `.hwp` 5.0), and checks workspace scope. `lattice-ingest-pipeline` parses full-length documents up to 4,000,000 characters (`native_parse_full`, including pure-Rust OWPML `.hwpx` and OLE2/CFB `.hwp` 5.0 parsers and a 32 MB folder-watch limit across 37 extensions), produces chunks with source locations, and reuses unchanged chunks on repeat imports. Graph writes go through the single-writer `GraphWriter` in `lattice-graph-store`.
2. **Find it.** `lattice-search` answers a keyword query with BM25F locally and holds the vector, hybrid, temporal, reranking, grounding, and context-assembly engines; `lattice-retrieval` serves the HTTP surfaces on top of it. Hybrid search can also use embeddings and graph relationships. `lattice_ingest::jobs` drains the background embedding queue. Native HNSW handles vector lookup, and Global GraphRAG searches graph communities for broader questions.
3. **Ask about it.** `lattice-chat` retrieves context and generates an answer through the configured model. Grounding checks evaluate claims against sources. The UI displays citations so the reader can inspect the evidence.

## Where to change code

| If you are changing… | Start here |
| --- | --- |
| A screen, navigation, or translated copy | [`frontend/src`](frontend/src/) |
| API routing or worker startup | [`lattice-host`](rust/lattice-host/) |
| File import routes and authorization | [`lattice-ingest`](rust/lattice-ingest/) |
| Parsing, chunking, folder watching, and incremental sync | [`lattice-ingest-pipeline`](rust/lattice-ingest-pipeline/) |
| Search engines: BM25F, native HNSW, vector, hybrid, temporal ranking, reranking, grounding, context assembly and RAG evaluation | [`lattice-search`](rust/lattice-search/) |
| Search, memory, brain, and knowledge-graph HTTP surfaces and chat | [`lattice-retrieval`](rust/lattice-retrieval/) · [`lattice-chat`](rust/lattice-chat/) |
| Graph writes, storage, or indexing jobs | [`lattice-graph-store`](rust/lattice-graph-store/) · [`lattice-store-api`](rust/lattice-store-api/) · [`lattice_ingest::jobs`](rust/lattice-ingest/src/jobs/) |
| Agent execution and durable workflows | [`lattice-agent` map](rust/lattice-agent/ARCHITECTURE.md) |
| Harness contracts, the inference gateway, and execution orchestration | [`lattice-harness-api`](rust/lattice-harness-api/) · [`lattice-harness`](rust/lattice-harness/) |
| Native engine sidecar protocol, sequences, sampler, and expert cache | [`lattice-engine`](rust/lattice-engine/) |
| Memory ledger, pressure ladder, energy scheduler, CPU governor, and engine slots | [`lattice-base`](rust/lattice-base/) |
| Outbound HTTP clients and their allow rules | [`lattice-egress`](rust/lattice-egress/) |
| SQLite pools, IPC contracts, text processing and code parsing | [`lattice-base`](rust/lattice-base/) · [`lattice-ipc-proto`](rust/lattice-ipc-proto/) · [`lattice-text`](rust/lattice-text/) · [`lattice-code-grammar`](rust/lattice-code-grammar/) |
| ONNX models, sandbox, native computer interaction, or transport | [`lattice-rag`](rust/lattice-rag/) · [`lattice-sandbox`](rust/lattice-sandbox/) · [`lattice-computer`](rust/lattice-computer/) · [`lattice-ipc`](rust/lattice-ipc/) |
| Workspace features, proposals, tools, or model setup | [`lattice-platform-agent` map](rust/lattice-platform-agent/ARCHITECTURE.md) · [Workspace, admin, archives, sharing and shared state](rust/lattice-platform/ARCHITECTURE.md) |
| Hardware facts or deterministic benchmarks | [`lattice-sys`](rust/lattice-sys/) · [`lattice-bench`](rust/lattice-bench/) |
| Authentication, audit, governance or document export | [`lattice-auth`](rust/lattice-auth/) · [`lattice-render`](rust/lattice-render/) |
| Encryption of the data folder, device keys and the recovery code | [`lattice-vault`](rust/lattice-vault/) |
| Packs: contract, host process, installation and approvals | [`lattice-plugin-api`](rust/lattice-plugin-api/) · [`lattice-plugin-host`](rust/lattice-plugin-host/) · [`lattice-packs`](rust/lattice-packs/) · [writing a pack](plugins/PACKS.md) |
| Voice conversations, meeting notes and their models | [`lattice-inferd`](rust/lattice-inferd/) |
| Pairing and sync between your own devices | [`lattice-sync`](rust/lattice-sync/) |
| Desktop control: decisions and the parts for each system | [`lattice-control-core`](rust/lattice-control-core/) · [macOS](rust/lattice-desktop-macos/) · [Windows](rust/lattice-desktop-windows/) · [Linux](rust/lattice-desktop-linux/) |
| Task specs, decisions, what-if scenarios and extraction | [`lattice-knowledge`](rust/lattice-knowledge/) |
| Worker compute and engine adapters | [`latticeai/worker_app.py`](latticeai/worker_app.py) · [`lattice-backends`](rust/lattice-backends/src/runtime/) |
| A client outside Web Studio | [Desktop shell](src-tauri/) · [VS Code](vscode-extension/) · [Browser capture](browser-extension/) |

[41-Crate Ownership & Impact Map](docs/CRATE_MAP.md) · [Rust workspace manifest](rust/Cargo.toml) · [Development guide](docs/DEVELOPMENT.md)

## Inference ownership and cancellation

The host binds the actor, workspace, run ID, deadline and cancellation signal to one request-scoped `ExecContext`. Role clients and the verifier share its budget and `InferencePort`. Gateway settings stay fixed during a request. Rust retains the `/agent/llm` compatibility route. Each tool surface restricts the published descriptors to its own allowlist and input schemas.

The backend server manager owns child processes. Its binary discovery, server arguments and LM Studio helpers live under `runtime/servers/`. Gateway routing and authorization stay in `runtime_api.rs`. The preparation, generation and perception handlers share those checks. The orchestrator owns transitions and budgets, with recall, history assembly and conclusion checks in separate modules.

`InferenceGateway` admits each generation attempt, including retries, reasoning phases and candidate sampling. The governor reserves estimated prompt and output tokens and charges reported usage when available. Local calls reserve estimated KV bytes through the execution context's resource port. The host attaches its memory ledger. The estimate is 256 KiB per token. `InferenceGovernor` also has a field for a price ceiling per attempt, in millionths of the profile currency. It is not set, so no price ceiling applies.

Slot managers implement synchronous `abandon` for dropped futures. The unified manager tracks lease IDs to prevent stale releases. MLX receives a digest of the principal, workspace, session and cache key. A model or scope change discards previous text and image caches. A stream buffers at most 16 pieces and stops after 30 seconds of stalled delivery. Legacy callers without distinct session identities share their default scope.

## Runtime and data boundaries

- **Native runtime.** Markdown ingestion and keyword search can run with the Python worker disabled. Rust also handles PDF text extraction, DOCX, XLSX, PPTX, and PDF generation, and text/image embedding and reranking through ONNX Runtime. Speech transcription and PDF parsing are native too. The Python worker is limited to MLX inference on Apple Silicon, and the launcher installs it only when `LATTICEAI_ENABLE_MLX=1` is set. The [worker allowlist](rust/fixtures/worker_allowlist.json) defines the six routes the host can forward. Unloading the last llama.cpp or vLLM model stops the server process the host started.
- **Approvals.** The host enforces authentication and workspace scope. Changes to existing user files that require approval go through Review Center. Workflow runs persist checkpoints so they can resume after a restart, including steps waiting for approval.
- **Teaching a task & what-if.** `lattice-knowledge::task_spec` stores owner-only, versioned task specs whose revisions activate only after trial cases pass, generalizes owner corrections (units, ISO dates, honorifics, quotes), and rejects obfuscated EN/KO embedded document instructions. `lattice-retrieval` serves `/api/brain/task-specs/*` and `/api/brain/whatif/*`, adjudicates fields against source sentences, and checks numbers as exact decimals (`lattice-knowledge::numeric`, `ComputedReceipt`); Web Studio exposes full authoring in `TaughtTaskStudio` and `WhatIfPanel`. Active rules are projected as `skill.*` packages that the agent catalog, the harness registry, and MCP read without letting them shadow installed skills. `lattice-render::xlsx` writes multi-sheet workbooks with exact fixed-point cells and an Evidence sheet.
- **Storage and networking.** SQLite holds the live graph. Local-only is the default network policy. Cloud model use requires opt-in, supports Web Studio configuration via `POST/DELETE /api/cloud/config` backed by the OS keychain (`KeychainSecretStore`) with `0600` atomic fallback, and goes through egress controls. Encrypted `.latticebrain` archives support backup and restore, including the durable-workflow and harness-memory sidecar databases.

[Graph schema](docs/kg-schema.md) · [Trust model](docs/TRUST_MODEL.md) · [Model setup](docs/MODEL_POLICY.md) · [Workflow Studio](docs/WORKFLOW_DESIGNER.md)

## Native harness and model boundaries

`lattice-harness-api` supplies shared contracts and `lattice-harness` owns orchestration, memory and evaluation. The `lattice-backends`, `lattice-rag`, `lattice-sandbox`, `lattice-computer`, and `lattice-ipc` crates implement model access, retrieval, constrained execution, desktop interaction, and role transport. On Unix, private role sockets verify OS peer credentials. Windows roles use framed channels within the host process and do not expose socket files or a TCP port. Neither transport implies separate OS role processes. Code execution goes through one control plane: `lattice-harness::sandbox::GovernedSandbox` asks the platform executor for its `SandboxIsolation` plan and refuses the run (`sandbox_denied`) unless filesystem, network, and process-limit isolation are enforced. The backends are Seatbelt on macOS, bubblewrap with a seccomp-bpf filter on Linux, and a Job Object with a per-run AppContainer on Windows. Results carry the applied isolation, classified violations, and spooled-output handles; see [Code Sandbox](docs/SANDBOX.md). Apple has deprecated `sandbox-exec`. Lattice keeps Seatbelt with metadata reads scoped to the run's roots, refuses the run if `sandbox-exec` is gone, and plans to move to a signed App Sandbox XPC helper once Developer ID signing is available ([deprecation plan](docs/SANDBOX.md#macos-seatbelt)). Patch, review, and retrieval are separate capabilities.

The harness is on by default. For one release, `LATTICEAI_LEGACY_INFERENCE=1` or `LATTICEAI_HARNESS=0` turns it off as an emergency switch. `lattice-harness-api::exec` defines `ExecContext`, which carries the request identity, workspace scope, priority, token and tool budget, and cancellation. `lattice-harness::model_gateway::InferenceGateway` admits a call, routes it, compiles the prompt with a stable prefix, resolves sampling, retries once after a detected repetition loop, and records an `InferenceEvent`. While the harness is on, the native model runtime's non-streaming and streaming generation (`/agent/llm`, `/worker/llm/stream`, and document extraction) goes through the gateway: `lattice-backends::runtime::delegate` adapts the loaded model to a `ModelBackend` (honoring consumer abort and mid-stream `OutputGuard` loop termination) and keeps the last 256 `InferenceEvent`s, and `lattice-host` installs the gateway at startup. Direct agent transports can also route through `GatewayCompletionTransport`. Chat goes through the same gateway: with the harness on, `lattice-host` installs `lattice-chat::ChatInference`, built on `lattice-harness::gateway_factory::GatewayFactory`, so local-engine chat streams (llama.cpp, Ollama, oMLX, including grounded RAG and document answers) and the OpenAI-compatible cloud adapter open each turn with an `ExecContext` that carries the caller's identity and workspace, and the last 256 chat `InferenceEvent`s are kept. Image-bearing MLX requests go through the same gateway: the image rides on the user turn as a `ContentPart::Image`, and the runtime writes it to a scratch PNG only for the MLX call and deletes it afterwards. Cloud providers that answer through a locally signed-in CLI (`cli_oauth`) are wrapped as a `ModelBackend` and also pass through the gateway. Every runtime and chat model call is counted as `gateway` or `direct` and exported as `lattice_inference_calls_total{surface, path}` on `/host/metrics`; with the harness on, the `direct` counters stay at zero. The chat fallbacks used only when the harness is off are tracked by the R7 `direct-llm-transport` rule. Background work is started through `lattice-base::resource::tasks`: each async task or thread carries a name, threads are named `lattice-<name>`, and the process registry counts live and started tasks per name for `/host/metrics` (`lattice_tasks_live`, `lattice_tasks_started_total`). Every HTTP request gets its own `ExecContext` from `lattice-host::gateway::exec_layer` before routing. The principal comes from the verified session (the local owner when the host trusts it, otherwise `anonymous`) and never from a request header. The root workspace is `personal`. Priority is `Interactive`, or `Agent` on `/mcp`, and an `x-lattice-priority` header can only lower it. The run id is echoed in `x-lattice-run-id`. If the client drops the response before its last frame, the scope is cancelled. Chat turns build their gateway context under that scope (`ExecContext::new_under`), so a client that goes away also stops generation in spawned answer tasks. `ExecContext::scoped` and `lattice-base::resource::ExecSpawn::spawn` run work that ends when its context is cancelled, and a cancelled `CancelHandle` wakes every waiter on it or on its descendants. Only health, the metrics scrape and static shell assets are exempt; that list lives in `EXEMPT_ROUTES`, and a test pins which documented OpenAPI paths it may cover. `build_router` returns the sealed `HarnessRouter`, the only router `serve_gateway` accepts. The rule R8, `unscoped-http-server`, blocks `axum::serve` anywhere except the gateway and the internal lazy-worker forwarder. The R1 model-endpoint, R2 engine-process, R3 ONNX-session, R4 unmanaged-task, R5 HTTP-client, R6 raw-route and R8 unscoped-server rules block in every crate; `cargo xtask harness-boundary` lists only the R7 harness-off fallbacks as tracked warnings. The scan skips inline `#[cfg(test)]` modules and files declared as `#[cfg(test)] mod name;`. Outside `lattice-backends`, `lattice-ingest`, `lattice-auth` and the perf harness, every outbound HTTP client is built by `lattice-base::inference::http_client::HttpClientSpec`. Each spec names its purpose (model provider, local worker, local service, local bridge, MCP server, web fetch or model download) and states its redirect, proxy and timeout policy. The R5 `http-clients` rule blocks any other client construction, including builders reached through an imported `Client` name. `lattice-base::resource` sizes the engine slots and the BM25 sidecar cache from measured host memory, and `cargo xtask layers` checks that crates only depend on lower layers.

Embedded engines (`ort`, `whisper`, `pdfium`) load through `EmbeddedSlot`. A dedicated load lock serializes loads, and the slot is written only once the weights are ready, so status and `acquire()` never wait on a loader. A cancelled load resets the starting flag and reports the cancellation. Turning an engine off during a load discards the result.

Text embedding and reranking and the separate shared-space image/text encoders run on ONNX Runtime. The host only loads verified model assets. Indexes identify their model and dimension; rebuild incompatible indexes instead of mixing vector spaces. Keyword retrieval remains available without the text model; the image lane reports degradation when unavailable. Python retains selected model management and compute, not the torch retrieval stack.

## Local diagnostics and retrieval

Studio downloads a JSON diagnostic report from `/host/diagnostics/export`. Review it before sharing. It includes platform details, cache counters and recent redacted log lines. The Rust host rotates local logs. Each HNSW graph has its own lock, so an incremental update does not serialize unrelated databases. Eviction drops the cache reference while active queries retain their graph.

## Changes in 15.8.0

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.
