[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](CRATE_MAP.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/CRATE_MAP.md)

# Lattice AI 41-Crate Ownership & Change-Impact Map

Current release: **16.2.0 — Trusted Local Workspace**.

Lattice AI organizes its Rust backend into **41 workspace crates** under [`rust/Cargo.toml`](../rust/Cargo.toml) plus one standalone desktop shell crate in [`src-tauri/Cargo.toml`](../src-tauri/Cargo.toml). This guide explains **what each crate owns**, **which crates depend on it**, and **what breaks or must be re-verified when you modify it**.

Dependency direction is strictly enforced by [`rust/lattice-xtask/layers.json`](../rust/lattice-xtask/layers.json) via `cargo xtask layers` (lower layers may never depend on higher layers, and cross-crate `pub use lattice_*` re-exports are forbidden except `lattice_harness_api::API_VERSION` and `lattice_harness_api as api`). Runtime isolation boundaries are enforced via `cargo xtask harness-boundary`.

## Layer Architecture

```mermaid
flowchart TB
    L0["L0 Foundations (11 crates)<br/>harness-api · sys · vault · base · text · store-api<br/>ipc-proto · code-grammar · render · model-manifest<br/>plugin-api"]
    L1["L1 Storage & Policy (5 crates)<br/>auth · egress · knowledge · graph-store · control-core"]
    L2["L2 Engines & Capabilities (14 crates)<br/>search · ipc · agent · desktop-macos · ingest-pipeline<br/>backends · harness · sandbox · engine · sync · inferd<br/>desktop-windows · desktop-linux · plugin-host"]
    L3["L3 Domain Services & HTTP Surfaces (7 crates)<br/>platform · chat · computer<br/>ingest · rag · retrieval · packs"]
    L4["L4 Application Host & Agent Governance (2 crates)<br/>platform-agent · host"]
    DEV["Dev & Verification (2 crates)<br/>bench · xtask"]

    L4 --> L3
    L4 --> L2
    L3 --> L2
    L3 --> L1
    L2 --> L1
    L2 --> L0
    L1 --> L0
    DEV -.-> L4
```

### Layer Rules & Dev-Only Exceptions

- **Normal dependencies point downward only**: a crate may use the layers below it, in the order `L0 -> L1 -> L2 -> L3 -> L4`. Crates of the same layer may depend on each other in L0, L4 and Dev. In L1, L2 and L3 that is refused.
- **Test-only (`dev-dependencies`) exceptions** pinned in `layers.json`:
  - `lattice-agent`, `lattice-backends`, `lattice-computer`, `lattice-sandbox` -> `lattice-harness` (harness integration/contract tests)
  - `lattice-graph-store` -> `lattice-knowledge` and `lattice-knowledge` -> `lattice-egress` (store and extraction parity tests)
  - `lattice-render` -> `lattice-ingest-pipeline` (document render/parse round-trip tests)
- **Standalone desktop crate (`src-tauri`)**: Outside the 41-crate workspace; spawns `lattice-host` and serves built assets from `static/app/`. Verified by `rust-macos` and `tauri-linux-gtk` CI jobs.

## Master 41-Crate Overview & Blast-Radius Matrix

Blast radius counts all workspace crates that directly or transitively depend on the crate (excluding `dev-dependencies`).

| Layer | Crate | Core Role | Direct Deps | Direct Dependents | Transitive Blast Radius | Primary CI Job(s) |
| --- | --- | --- | ---: | ---: | ---: | --- |
| L0 | `lattice-harness-api` | Shared contracts, `ExecContext`, `ActionableError`, sandbox & model traits | 0 | 24 | **33 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-sys` | OS hardware probes, unified/GPU memory, CPU, disk & process telemetry | 0 | 13 | **31 crates** | `rust-core`, `rust-macos`, `rust-windows` |
| L0 | `lattice-base` | SQLite store runtime and table ownership, memory ledger, pressure ladder, energy scheduler, task registry | 3 | 24 | **24 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-vault` | Keys of an encrypted data folder: key file, device keystores, recovery code, sealed files | 1 | 12 | **25 crates** | `rust-core`, `rust-macos`, `rust-windows` |
| L0 | `lattice-text` | Deterministic LLM action parser, write sanitization, untrusted text handling | 1 | 14 | **18 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-store-api` | What the graph store promises: records, typed mutations, epochs and answer reuse, with no storage engine | 0 | 11 | **15 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-ipc-proto` | Wire protocol & framing for local role IPC and native engine sidecar | 1 | 9 | **19 crates** | `rust-runtime`, `rust-windows` |
| L0 | `lattice-code-grammar` | Tree-sitter AST code parsing for ingestion, RAG & sandbox checkers | 1 | 5 | **11 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-render` | Pure-Rust document & 3D export (`spatial::glb`, PDF, DOCX, PPTX, XLSX) | 0 | 6 | **7 crates** | `rust-core`, `rust-windows` |
| L0 | `lattice-model-manifest` | GGUF & Safetensors header parser (`muse-glimmer`, `dflash`, `mmproj`), SHA-256 | 1 | 1 | **3 crates** | `rust-core`, `rust-fuzz`, `rust-windows` |
| L0 | `lattice-plugin-api` | Contract with packs, signed bundles, transparency checks, the pack registry and the plugin host client | 0 | 5 | **17 crates** | `rust-core`, `rust-windows` |
| L1 | `lattice-auth` | AuthN/AuthZ, RBAC, CSRF, install tokens, SQLite audit log, change proposals | 4 | 11 | **14 crates** | `rust-core`, `rust-windows` |
| L1 | `lattice-egress` | The one crate that opens outbound connections, with one static rule per purpose | 4 | 12 | **12 crates** | `rust-core`, `rust-windows` |
| L1 | `lattice-knowledge` | Concept extraction, task specs, what-if scenarios, archive limits; no storage | 3 | 9 | **11 crates** | `rust-core`, `rust-windows` |
| L1 | `lattice-graph-store` | Single-writer `GraphWriter`, SQLite graph schema, commit log, scoped reads, history, repair and the answer cache | 4 | 11 | **11 crates** | `rust-core`, `rust-windows` |
| L1 | `lattice-control-core` | Decisions of the desktop control loop: leases, permits, frame deltas, kill switch, with no network, database or OS call | 1 | 7 | **10 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-search` | BM25F, HNSW, hybrid/temporal search, 3D `graph_layout`, grounding, RAG eval | 8 | 6 | **6 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-ipc` | Unix peer-cred role sockets, Windows framed channels, OS keychain secrets | 4 | 3 | **5 crates** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-agent` | Single-agent loop, `LoopTrace`, durable DAG store, handoff checksums, native tools | 9 | 4 | **4 crates** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-desktop-macos` | The macOS desktop behind the control process: capture, accessibility, input, HUD; empty elsewhere | 3 | 1 | **3 crates** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-desktop-windows` | The Windows desktop behind the control process: accessibility, capture and input; only shared decisions elsewhere | 3 | 1 | **3 crates** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-desktop-linux` | The Linux desktop behind the control process: accessibility, capture and input; only shared decisions elsewhere | 3 | 1 | **3 crates** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-ingest-pipeline` | Native document parsers (4M chars, HWPX/HWP 5.0/PDF), chunking, folder watcher | 7 | 4 | **5 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-backends` | Model catalog, `llama-server` lifecycle, `fit_planner`, DFlash-2, `mmproj` cache, `/models/fit` | 8 | 2 | **2 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-harness` | `InferenceGateway`, `GovernedSandbox`, memory review staging, compaction, eval | 7 | 2 | **2 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-sandbox` | OS isolation executors (macOS Seatbelt, Linux bwrap+seccomp-bpf, Windows AppContainer) | 7 | 2 | **3 crates** | `rust-core`, `rust-macos`, `rust-windows` |
| L2 | `lattice-engine` | Standalone native inference sidecar binary, sequences, sampler, expert cache | 3 | 0 | **0 crates** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-plugin-host` | Separate `lattice-pluginhostd` process that runs WASM packs and holds no authority of its own | 1 | 0 | **0 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-sync` | Direct device-to-device sync: pairing, encrypted envelopes, edit replicas, offline packages, a relay client, delegated jobs over QUIC | 4 | 1 | **2 crates** | `rust-core`, `rust-windows` |
| L2 | `lattice-inferd` | Local speech: voice activity, interruption, recognition and synthesis, with no network connection | 4 | 1 | **2 crates** | `rust-core`, `rust-windows` |
| L3 | `lattice-platform` | Agent-free workspace/admin/sharing routes, static UI MIME (`.glb`), `.latticebrain` portability | 11 | 2 | **3 crates** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-chat` | Conversation store, grounded chat pipeline, SSE streaming (`event: retrieval_edges`) | 13 | 2 | **2 crates** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-computer` | Native desktop screen capture, accessibility tree, input control & kill switch | 8 | 1 | **2 crates** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L3 | `lattice-ingest` | Authenticated file/folder/browser ingest HTTP routes and embedding job queue | 9 | 1 | **2 crates** | `rust-core`, `rust-windows` |
| L3 | `lattice-rag` | ONNX Runtime text/image embeddings, cross-encoder reranking, code graph index | 6 | 1 | **2 crates** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-retrieval` | Brain, Memory, Chronicle, Garden, Search & 3D Knowledge Graph HTTP routes | 10 | 1 | **2 crates** | `rust-core`, `rust-windows` |
| L3 | `lattice-packs` | Installs signed packs, runs them in a sandbox, asks for approval and keeps their sealed records | 4 | 1 | **2 crates** | `rust-core`, `rust-macos`, `rust-windows` |
| L4 | `lattice-platform-agent` | Agent-dependent governance, tool surface projection, MCP & automation routes | 14 | 1 | **2 crates** | `rust-runtime`, `rust-windows` |
| L4 | `lattice-host` | Main `lattice-host` binary, CLI, sealed `HarnessRouter`, `/api/spatial/*`, Blender bridge, supervisor | 31 | 1 | **1 crate** | `rust-runtime`, `rust-windows`, `docker-smoke` |
| Dev | `lattice-bench` | Deterministic performance benchmarks & retrieval quality regression harnesses | 12 | 0 | **0 crates** | `rust-core`, `rust-windows` |
| Dev | `lattice-xtask` | Workspace guardrails (`layers`, `harness-boundary`, `bump-version`, `check`, `release-check`) | 0 | 0 | **0 crates** | `rust-core` |

## High-Blast-Radius Warning Zones

Modify these foundation crates carefully and always run `cargo check --workspace --all-targets` and `cargo test --workspace`:

1. **`lattice-harness-api` (33 crates)** — Any breaking change to `ExecContext`, `ActionableError`, `SandboxProfile`, `SandboxIsolation`, or `ModelBackend` touches nearly every crate in the workspace.
2. **`lattice-sys` (31 crates)** — Hardware memory pressure (`MemoryPressure`), GPU working-set limits, and OS probes propagate through `lattice-base::resource` into model fit planning, engine slots, and BM25 caches.
3. **`lattice-base` (24 crates)** — Changes to `SqliteStore`, table ownership, `MemoryBudgetPlan`, or `resource::tasks` affect almost all storage, memory, and concurrency behavior.
4. **`lattice-auth` (14 crates)** — Session verification, workspace RBAC, CSRF, and `constant_time_eq` govern every HTTP route and IPC trust check.
5. **`lattice-store-api` (15 crates) and `lattice-graph-store` (11 crates)** — Typed mutations, schema edits, `GraphWriter` methods, or `graph_revision()` affect ingestion, search, retrieval, chat, portability archives, and `.latticebrain` restore compatibility.
6. **`lattice-egress` (12 crates)** — Every outbound HTTP client and its allow rules; a looser rule here opens a path off the machine.
7. **`lattice-ipc-proto` (19 crates)** — Wire schema edits must remain compatible across `lattice-ipc`, `lattice-backends`, `lattice-engine`, `lattice-sandbox`, and `lattice-host`.

---

## Crate-by-Crate Ownership & Change-Impact Reference

### Layer L0 — Shared Foundations & Contracts

#### `lattice-harness-api`
- **Role**: Zero-dependency contract crate defining `ExecContext`, `CancelHandle`, `ActionableError`/`ActionCode`, `ModelBackend`, `InferenceEvent`, `SandboxProfile`, `SandboxExecutor`, `SandboxIsolation`, `UiInspector`, `ScreenCapturer`, memory review contracts, and `API_VERSION`.
- **Direct deps**: None.
- **Direct dependents (24)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-chat`, `lattice-computer`, `lattice-control-core`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-egress`, `lattice-engine`, `lattice-harness`, `lattice-host`, `lattice-inferd`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-model-manifest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **Transitive blast radius (33 crates)**: the direct dependents plus `lattice-code-grammar`, `lattice-graph-store`, `lattice-ingest`, `lattice-knowledge`, `lattice-packs`, `lattice-retrieval`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **Impacted surfaces**: All Rust APIs, HTTP error JSON payloads (`ActionableError`), sandbox isolation contracts, OpenAPI error schemas, and frontend error handlers.
- **Verify with**: `cargo test --workspace` and `cargo xtask layers`.

#### `lattice-sys`
- **Role**: Platform-native hardware and OS probes (`facts`, `platform`, `bandwidth`, `storage`, `process`, `qos`, `fingerprint`), including macOS unified memory pressure, Metal GPU working-set limits, and Windows/Linux RAM and CPU telemetry. On Linux, `reach` holds a started program to the connections it was given.
- **Direct deps**: None.
- **Direct dependents (13)**: `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-computer`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-egress`, `lattice-harness`, `lattice-host`, `lattice-inferd`, `lattice-platform`, `lattice-vault`.
- **Transitive blast radius (31 crates)**: the direct dependents plus `lattice-agent`, `lattice-auth`, `lattice-chat`, `lattice-code-grammar`, `lattice-engine`, `lattice-graph-store`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **Impacted surfaces**: `/models/fit` feasibility verdicts, `POST /models/load` memory refusal gates (`fit.refused.memory_busy`), `/host/diagnostics/export`, and engine slot budgets.
- **Verify with**: `cargo test -p lattice-sys -p lattice-base -p lattice-backends` (plus `rust-macos` and `rust-windows` CI).

#### `lattice-base`
- **Role**: Shared runtime core: SQLite pools, table ownership and checkpointing (`store`), `MemoryBudgetPlan`, pressure ladder, KV budget and energy-aware scheduling (`resource`), the named task and thread registry (`resource::tasks`), path canonicalization (`paths`), secret redaction (`redact`), and Python-compatible JSON/time helpers.
- **Direct deps**: `lattice-harness-api`, `lattice-sys`, `lattice-vault`.
- **Direct dependents (24)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-code-grammar`, `lattice-egress`, `lattice-engine`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **Transitive blast radius (24 crates)**: the direct dependents.
- **Impacted surfaces**: Every SQLite database handle, memory admission, background work timing, and `/host/metrics` task counters.
- **Verify with**: `cargo test -p lattice-base` and `cargo test --workspace` + `cargo xtask harness-boundary`.

#### `lattice-vault`
- **Role**: The keys of an encrypted data folder (`vault`, `keyring`, `keyfile`), the keystores that hold the key of the device (`device`), the recovery code (`recovery`), and the sealed form of files that are not databases (`sealed`, `files`). `files::read` and `files::write` replace `std::fs` for every path that `files::holds_content` names.
- **Direct deps**: `lattice-sys`.
- **Direct dependents (12)**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-chat`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-platform`, `lattice-sandbox`, `lattice-search`, `lattice-sync`.
- **Transitive blast radius (25 crates)**: the direct dependents plus `lattice-backends`, `lattice-bench`, `lattice-code-grammar`, `lattice-egress`, `lattice-engine`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-text`.
- **Impacted surfaces**: Every file with content in the data folder, `/api/vault/*`, backups, erasing a workspace. A change of format must still read folders and backups written before.
- **Verify with**: `cargo test -p lattice-vault -p lattice-base` and `cargo test -p lattice-host --test vault`; the keystores need a real macOS, Windows and Linux session.

#### `lattice-text`
- **Role**: Deterministic LLM output parsing (`parse::action::extract_action_details` with think-block stripping, fence slicing, trailing-comma/Python-literal repair), prompt/response profiling (`profile`, `probe`), write sanitization (`sanitize`), untrusted document fencing (`untrusted`), and diff helpers (`pydiff`).
- **Direct deps**: `lattice-base`.
- **Direct dependents (14)**: `lattice-agent`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **Transitive blast radius (18 crates)**: the direct dependents plus `lattice-packs`, `lattice-platform`, `lattice-rag`, `lattice-sync`.
- **Impacted surfaces**: Single-agent tool-call parsing & `LoopTrace` repair reporting, backend profile probes, chat output sanitization, untrusted document injection defense.
- **Verify with**: `cargo test -p lattice-text -p lattice-agent -p lattice-backends`.

#### `lattice-store-api`
- **Role**: The contracts of the graph store with no SQL behind them: graph records, typed mutation batches with receipts (`mutation::GraphWritePort`), graph epochs and lineage, extraction and lifecycle types, task specs, and the rules for giving an earlier answer again (`answers`).
- **Direct deps**: None.
- **Direct dependents (11)**: `lattice-chat`, `lattice-graph-store`, `lattice-host`, `lattice-inferd`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-search`.
- **Transitive blast radius (15 crates)**: the direct dependents plus `lattice-backends`, `lattice-bench`, `lattice-rag`, `lattice-sync`.
- **Impacted surfaces**: Every crate that carries graph data without opening the database.
- **Verify with**: `cargo test -p lattice-store-api -p lattice-graph-store` and `cargo xtask layers`.

#### `lattice-ipc-proto`
- **Role**: Framed message schemas, wire types (`engine`), and filesystem utility primitives (`fsutil`) shared between role IPC peers, sandbox runners, and the native engine sidecar.
- **Direct deps**: `lattice-harness-api`.
- **Direct dependents (9)**: `lattice-backends`, `lattice-computer`, `lattice-egress`, `lattice-engine`, `lattice-host`, `lattice-inferd`, `lattice-ipc`, `lattice-packs`, `lattice-sandbox`.
- **Transitive blast radius (19 crates)**: the direct dependents plus `lattice-agent`, `lattice-bench`, `lattice-chat`, `lattice-ingest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **Impacted surfaces**: Role IPC sockets/pipes, native engine sidecar protocol, keychain/secret transport.
- **Verify with**: `cargo test -p lattice-ipc-proto -p lattice-ipc -p lattice-engine -p lattice-backends`.

#### `lattice-code-grammar`
- **Role**: Tree-sitter AST grammar parsing (`ast`) for source-code chunking, repository maps, and sandbox syntax checkers.
- **Direct deps**: `lattice-base`.
- **Direct dependents (5)**: `lattice-agent`, `lattice-ingest-pipeline`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **Transitive blast radius (11 crates)**: the direct dependents plus `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-packs`, `lattice-retrieval`.
- **Impacted surfaces**: Code file ingestion, repository code-graph retrieval, agent code tools.
- **Verify with**: `cargo test -p lattice-code-grammar -p lattice-ingest-pipeline -p lattice-rag`.

#### `lattice-render`
- **Role**: Pure-Rust deterministic artifact generators: **3D glTF 2.0 Binary exporter (`spatial::glb`)** added in 16.0.0, plus DOCX (`office`), PDF (`pdf`), PPTX (`presentation`), and fixed-point XLSX (`xlsx`). Zero external runtime dependencies.
- **Direct deps**: None (dev-dep: `lattice-ingest-pipeline`).
- **Direct dependents (6)**: `lattice-agent`, `lattice-chat`, `lattice-host`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`.
- **Transitive blast radius (7 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: `/api/spatial/exports` native `.glb` generation and Blender `.blend` staging input, document generation tools in Chat/Agent, What-If Excel exports.
- **Verify with**: `cargo test -p lattice-render -p lattice-host`.

#### `lattice-model-manifest`
- **Role**: Safe, zero-execution binary model header inspection (`gguf`, `safetensors`) supporting **Muse Glimmer 1.5 (`muse-glimmer`)**, **DFlash-2 drafter (`dflash`)**, and **`clip.vision.projector_type` (`mmproj`)** metadata extraction, plus SHA-256 verification and libFuzzer fuzz targets (`rust/fuzz`).
- **Direct deps**: `lattice-harness-api`.
- **Direct dependents (1)**: `lattice-backends`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`, `lattice-host`.
- **Impacted surfaces**: Model fit estimation (`POST /models/fit`), KV cache sizing, GGUF/Safetensors compatibility checks, `rust-fuzz` CI job.
- **Verify with**: `cargo test -p lattice-model-manifest -p lattice-backends`.

#### `lattice-plugin-api`
- **Role**: What the application needs to work with packs, without the engine that runs them: the pack manifest and wire types, bundle signatures and transparency checks, the pack store and registry, and the client that starts `lattice-pluginhostd`. Its contract files are copies of `plugins/protocol`; change them there first.
- **Direct deps**: None.
- **Direct dependents (5)**: `lattice-auth`, `lattice-computer`, `lattice-host`, `lattice-packs`, `lattice-plugin-host`.
- **Transitive blast radius (17 crates)**: the direct dependents plus `lattice-agent`, `lattice-bench`, `lattice-chat`, `lattice-harness`, `lattice-ingest`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **Impacted surfaces**: Pack installation, the `/api/packs` routes and the calls to the plugin host.
- **Verify with**: `cargo test -p lattice-plugin-api -p lattice-plugin-host -p lattice-packs`.

---

### Layer L1 — Security Policy & Persistent Knowledge Storage

#### `lattice-auth`
- **Role**: Authentication, session cookies, install tokens, CSRF validation, enterprise RBAC, constant-time comparison (`enterprise::constant_time_eq`), SQLite audit log (`audit_sqlite`), HTTP error envelopes, and change-proposal governance primitives.
- **Direct deps**: `lattice-base`, `lattice-harness-api`, `lattice-plugin-api`, `lattice-vault`.
- **Direct dependents (11)**: `lattice-agent`, `lattice-chat`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **Transitive blast radius (14 crates)**: the direct dependents plus `lattice-bench`, `lattice-packs`, `lattice-rag`.
- **Impacted surfaces**: Every authenticated API route, `/api/spatial/*` owner & approval token verification, Review Center proposals, audit trails, and Docker auth smoke checks.
- **Verify with**: `cargo test -p lattice-auth -p lattice-platform -p lattice-host`.

#### `lattice-egress`
- **Role**: Builds every HTTP client from an `HttpClientSpec` that names its purpose, and judges each request and redirect against that purpose's rule before a connection opens. Also holds the worker client, the LLM HTTP client and the embedding and rerank clients.
- **Direct deps**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-sys`.
- **Direct dependents (12)**: `lattice-agent`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **Transitive blast radius (12 crates)**: the direct dependents.
- **Impacted surfaces**: Model providers, MCP servers, catalogs, webhooks, the Python worker and local model servers. Plain HTTP to Internet hosts is refused for providers, MCP and the worker.
- **Verify with**: `cargo test -p lattice-egress -p lattice-backends -p lattice-chat` and `cargo xtask harness-boundary`.

#### `lattice-knowledge`
- **Role**: What the graph means, without storage: concept and relation extraction, owner-only versioned task specs with exact-decimal checks, decisions and their comparison with real results, what-if scenarios, archive limits and package swaps. Reads and writes go through `lattice-graph-store`.
- **Direct deps**: `lattice-base`, `lattice-store-api`, `lattice-text` (dev-dep: `lattice-egress`).
- **Direct dependents (9)**: `lattice-backends`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-search`.
- **Transitive blast radius (11 crates)**: the direct dependents plus `lattice-bench`, `lattice-rag`.
- **Impacted surfaces**: Extraction during ingestion, `/api/brain/task-specs/*`, `/api/brain/decisions/*`, `/api/brain/calibration`, `/api/brain/whatif/*`, and archive import limits.
- **Verify with**: `cargo test -p lattice-knowledge -p lattice-platform -p lattice-retrieval -p lattice-host` (always check portability archive restore tests).

#### `lattice-graph-store`
- **Role**: The only owner of the graph's SQL: the single-writer `GraphWriter`, schema and upgrades with a verified copy taken first, the commit log and its lineage, workspace- and viewer-scoped reads, bi-temporal history, Korean term index, integrity checks and repair, and the separate `cag.sqlite` of reusable answers with the records that each part of their prompt held.
- **Direct deps**: `lattice-base`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-knowledge`).
- **Direct dependents (11)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **Transitive blast radius (11 crates)**: the direct dependents.
- **Impacted surfaces**: The live Brain database, `.latticebrain` archives, `ltcai doctor`, and every search, retrieval and ingest path.
- **Verify with**: `cargo test -p lattice-graph-store -p lattice-platform -p lattice-platform-agent -p lattice-host` and `cargo xtask storage-boundaries`.

#### `lattice-control-core`
- **Role**: The desktop control loop's pure logic: action leases that a person approves once, single-use permits checked against live epochs, frame deltas, input ownership, consent and kill-switch state, and the messages of the control process.
- **Direct deps**: `lattice-harness-api`.
- **Direct dependents (7)**: `lattice-agent`, `lattice-computer`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-harness`, `lattice-host`.
- **Transitive blast radius (10 crates)**: the direct dependents plus `lattice-bench`, `lattice-chat`, `lattice-platform-agent`.
- **Impacted surfaces**: Computer-use approvals, the separate control process and its safety guarantees.
- **Verify with**: `cargo test -p lattice-control-core -p lattice-computer` and `cargo xtask layers` (closure rules).

---

### Layer L2 — Core Engines, Runtime & Capabilities

#### `lattice-search`
- **Role**: All local retrieval and graph intelligence engines: BM25F lexical search (`bm25`), native HNSW vector index, hybrid RRF, bi-temporal ranking, claim-level grounding (`grounding`), Global GraphRAG communities (`communities`), **deterministic 3D spatial layout (`graph_layout`, `LAYOUT_VERSION`, `compute_snapshot_id`, `SpatialScene`, `community_hulls` / `community_index`)**, context budget assembly, and RAG evaluation suites.
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`, `lattice-vault`.
- **Direct dependents (6)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`.
- **Transitive blast radius (6 crates)**: the direct dependents.
- **Impacted surfaces**: `/search`, `/knowledge-graph/graph?dim=3d&layout=precomputed`, `snapshot_id` stability across 3D Explorer / bookmarks / exports / chat `retrieval_edges`, grounding badges, RAG eval gates.
- **Verify with**: `cargo test -p lattice-search -p lattice-retrieval -p lattice-chat -p lattice-host`.

#### `lattice-ipc`
- **Role**: Local role transport (Unix domain sockets with OS peer-credential verification, Windows in-process framed channels), OS keychain secret storage (`keychain`, `secrets`) with `0600` atomic fallback, approval/audit bridges, and migration helpers.
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **Direct dependents (3)**: `lattice-chat`, `lattice-host`, `lattice-platform`.
- **Transitive blast radius (5 crates)**: the direct dependents plus `lattice-bench`, `lattice-platform-agent`.
- **Impacted surfaces**: Cloud API key storage (`POST/DELETE /api/cloud/config`), role isolation channels, host-to-worker secret isolation.
- **Verify with**: `cargo test -p lattice-ipc -p lattice-platform -p lattice-host` (`rust-macos` / `rust-windows`).

#### `lattice-agent`
- **Role**: Single-agent execution loop, `LoopTrace` telemetry, fail-closed verifier (`NEEDS_REVIEW`), `DurableWorkflowStore` atomic checkpoints & SHA-256 `idempotency_ledger`, `lattice.workflow.handoff.v1` verification, prompt profiles (`standard`/`compact`/`guided`), and native workspace/file/search tools. See [`rust/lattice-agent/ARCHITECTURE.md`](../rust/lattice-agent/ARCHITECTURE.md).
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-control-core`, `lattice-egress`, `lattice-harness-api`, `lattice-render`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **Direct dependents (4)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`.
- **Transitive blast radius (4 crates)**: the direct dependents.
- **Impacted surfaces**: Agent runs, Durable Workflow Studio checkpoints/approvals, Review Center, MCP tools, `/agent/*` APIs.
- **Verify with**: `cargo test -p lattice-agent -p lattice-platform-agent -p lattice-host`.

#### `lattice-desktop-macos`
- **Role**: macOS bindings for the control process: ScreenCaptureKit capture, the accessibility tree, input dispatch, event tap, on-screen HUD, permission probing and the process sandbox. The crate is empty on every other system.
- **Direct deps**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **Direct dependents (1)**: `lattice-computer`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`, `lattice-host`.
- **Impacted surfaces**: Computer use on macOS. Its device behavior needs a real Mac to verify.
- **Verify with**: `cargo test -p lattice-desktop-macos -p lattice-computer` on macOS (`rust-macos`).

#### `lattice-desktop-windows`
- **Role**: Windows bindings for the control process: accessibility, screen capture and input. Geometry, keys, roles, routing and trust decisions build and are tested on every system.
- **Direct deps**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **Direct dependents (1)**: `lattice-computer`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`, `lattice-host`.
- **Impacted surfaces**: Computer use on Windows. Its device behavior needs a real Windows computer to verify.
- **Verify with**: `cargo test -p lattice-desktop-windows -p lattice-control-core`.

#### `lattice-desktop-linux`
- **Role**: Linux bindings for the control process: accessibility, screen capture and input. Capability checks, geometry, keys, layout and pixel handling build and are tested on every system.
- **Direct deps**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **Direct dependents (1)**: `lattice-computer`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`, `lattice-host`.
- **Impacted surfaces**: Computer use on Linux. Its device behavior needs a real Linux desktop to verify.
- **Verify with**: `cargo test -p lattice-desktop-linux -p lattice-control-core`.

#### `lattice-ingest-pipeline`
- **Role**: Pure-Rust document parsing up to 4,000,000 characters (`.hwpx`, `.hwp` 5.0 OLE2/CFB, PDF, DOCX, PPTX, XLSX, Markdown, code), structure-aware chunking with page/table/OCR provenance, SHA-256 chunk reuse (`incremental_sync`), and folder watching (`incremental_watch`).
- **Direct deps**: `lattice-base`, `lattice-code-grammar`, `lattice-graph-store`, `lattice-harness-api`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`.
- **Direct dependents (4)**: `lattice-host`, `lattice-ingest`, `lattice-platform-agent`, `lattice-retrieval`.
- **Transitive blast radius (5 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Document import quality, chunk provenance, folder watch reconciliation, `.hwpx`/`.hwp`/PDF fidelity.
- **Verify with**: `cargo test -p lattice-ingest-pipeline -p lattice-ingest`.

#### `lattice-backends`
- **Role**: Model catalog (`model_catalog.json` including **Muse Glimmer 1.5 30B Apache 2.0**), pinned HF GGUF selection (`hf_gguf` primary + `dflash` + `mmproj` + `lora`), **`fit_planner` with `SpeculativeChoice::DFlash2` and `CompanionBudget`**, **`POST /models/fit` handler (`fit_api`)**, **pinned `llama-server` lifecycle (`data/llama_server_pin.json`), restart after a crash, per-owner prompt slots & `MmprojCompatCache` 1-shot text fallback (`servers/llama.rs`, `llama_mmproj.rs`)**, Ollama/oMLX/Anthropic/OpenAI-compat/MLX bridge adapters, and model download SHA-256 verification.
- **Direct deps**: `lattice-base`, `lattice-egress`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-model-manifest`, `lattice-sys`, `lattice-text` (dev-dep: `lattice-harness`).
- **Direct dependents (2)**: `lattice-bench`, `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents.
- **Impacted surfaces**: `/models/fit`, `/models/load`, `/models/unload`, `/models/recommendations`, `/agent/llm`, Web Studio Models/Library (`MuseGlimmerShowcase`, `ModelFitIndicator`, `SpeculativeStatus`), OpenAPI `models_fit.json`.
- **Verify with**: `cargo test -p lattice-backends -p lattice-host` and `npm run frontend:openapi:check`.

#### `lattice-harness`
- **Role**: Governed orchestration plane: `InferenceGateway` (admission, prompt prefix stability, sampling, repetition-loop `OutputGuard`, `InferenceEvent` ring buffer), `GatewayFactory`, `GovernedSandbox` enforcement wrapper, `memory_reviews` staging/approval with rejections that last, proposals from repeated runs and notes, context compaction, circuit breakers, and evaluation gates.
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-control-core`, `lattice-harness-api`, `lattice-sys`, `lattice-text`, `lattice-vault`.
- **Direct dependents (2)**: `lattice-bench`, `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents.
- **Impacted surfaces**: Every gateway-routed LLM call (`/chat`, `/agent/llm`, `/worker/llm/stream`), all sandboxed executions (including Blender 5.3.1 `.blend` exports), harness memory sidecar DB, `/host/metrics`.
- **Verify with**: `cargo test -p lattice-harness -p lattice-host` and `cargo xtask harness-boundary`.

#### `lattice-sandbox`
- **Role**: OS-enforced sandbox executors implementing `SandboxExecutor`: macOS Seatbelt (`seatbelt.rs`, `exec_unix.rs`), Linux bubblewrap + seccomp-bpf (`linux_bwrap.rs`, `seccomp.rs`), Windows Job Object + per-run AppContainer (`windows_job.rs`, `windows_appcontainer.rs`), `rlimit` resource ceilings, output spooling, and workspace snapshot/patch rollback.
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **Direct dependents (2)**: `lattice-host`, `lattice-packs`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Governed code execution tools, **Blender 5.3.1 `.blend` export sandbox**, security boundary guarantees documented in [`docs/SANDBOX.md`](SANDBOX.md).
- **Verify with**: `cargo test -p lattice-sandbox -p lattice-host` (must pass on macOS, Linux, and Windows CI).

#### `lattice-engine`
- **Role**: Standalone native inference engine sidecar binary, FFI backend wrapper (`ffi_backend`), sequence state (`sequence`), grammar-constrained sampler (`grammar`, `sampler`), and MoE expert cache (`expert_cache`).
- **Direct deps**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **Direct dependents (0)**: None.
- **Transitive blast radius (0 crates)**: None.
- **Impacted surfaces**: Native engine sidecar execution and `lattice-engine` binary builds.
- **Verify with**: `cargo test -p lattice-engine`.

#### `lattice-plugin-host`
- **Role**: The separate `lattice-pluginhostd` process that runs WASM packs over standard input and output. A component can only call what `plugin.wit` offers, and the application decides each of those calls. `bridge` is a copy of `plugins/tools/pack/src/bridge.rs`; change it there first.
- **Direct deps**: `lattice-plugin-api`.
- **Direct dependents (0)**: None.
- **Transitive blast radius (0 crates)**: None.
- **Impacted surfaces**: Running installed WASM packs. `lattice-packs` starts it when one runs and ends it when it is idle.
- **Verify with**: `cargo test -p lattice-plugin-api -p lattice-plugin-host` and `node scripts/smoke_packs.mjs`.

#### `lattice-inferd`
- **Role**: Speech on this computer: voice activity detection, stopping playback when somebody talks, recognition, synthesis, meeting capture and the models behind them. Nothing in it opens a network connection.
- **Direct deps**: `lattice-harness-api`, `lattice-ipc-proto`, `lattice-store-api`, `lattice-sys` (dev-dep: `lattice-control-core`).
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: `/api/speech/*`, voice conversations and meeting notes. The application runs it as the separate `lattice-inferd` program in a sandbox.
- **Verify with**: `cargo test -p lattice-inferd`.

#### `lattice-sync`
- **Role**: Syncs a workspace between a person's own devices: pairing with a six-digit comparison, mutually authenticated QUIC, sealed envelopes, edit replicas merged in causal order with their ledger (`device_sync.sqlite`), offline exchange files, workflow runs that move, the client side of a relay, and indexing work done by a trusted device. The host reads and writes the graph through `Projection`.
- **Direct deps**: `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-vault`.
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: The 22 operations under `/api/devices`, the My devices screen in the settings, and shared items of the graph. Off by default.
- **Verify with**: `cargo test -p lattice-sync` and `cargo test -p lattice-host --test paired_devices --test paired_binaries`.

---

### Layer L3 — Domain Services & HTTP Surfaces

#### `lattice-platform`
- **Role**: Agent-free workspace/organization/admin/membership routes, network boundary & cloud egress policy (`network_boundary`), encrypted `.latticebrain` backup/restore & SQLite object allowlist (`portability`), review queue storage (`review_queue`), modelops metadata, and **Web Studio static asset HTTP server (`shell/static_ui/http.rs` serving `.glb` as `model/gltf-binary` and `.gltf` as `model/gltf+json`)**. See [`rust/lattice-platform/ARCHITECTURE.md`](../rust/lattice-platform/ARCHITECTURE.md).
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-store-api`, `lattice-sys`, `lattice-vault`.
- **Direct dependents (2)**: `lattice-host`, `lattice-platform-agent`.
- **Transitive blast radius (3 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Admin/Settings UI, `.latticebrain` export/import & rollback safety, static Three.js `.glb` asset serving, network posture controls.
- **Verify with**: `cargo test -p lattice-platform -p lattice-platform-agent -p lattice-host`.

#### `lattice-chat`
- **Role**: Conversation persistence (`history`), grounded RAG chat orchestration (`pipeline`), cloud secret-file egress boundaries (`boundary`, `cloud`), **spatial retrieval trace streaming (`pipeline/spatial.rs` emitting `event: retrieval_edges` SSE when `spatial_snapshot_id` is passed)**, intent routing, and document generation in chat.
- **Direct deps**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **Direct dependents (2)**: `lattice-bench`, `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents.
- **Impacted surfaces**: `POST /chat` SSE contract (`chat.json` OpenAPI), Web Studio Brain chat + 3D Knowledge Explorer live retrieval-beam visualization, conversation privacy.
- **Verify with**: `cargo test -p lattice-chat -p lattice-host` and `npm run frontend:openapi:check`.

#### `lattice-computer`
- **Role**: Desktop observation and input through a separate control process: capture and PNG output, typed control requests, permission probing, and an explicit unsupported backend on other systems. Decision logic lives in `lattice-control-core` and the platform bindings in the `lattice-desktop-*` crates.
- **Direct deps**: `lattice-control-core`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-plugin-api`, `lattice-sys` (dev-dep: `lattice-auth`, `lattice-harness`).
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Desktop computer-use tools, macOS Screen Recording & Accessibility permission flows, kill-switch safety guarantees.
- **Verify with**: `cargo test -p lattice-computer` (`rust-macos` and `rust-windows` CI).

#### `lattice-ingest`
- **Role**: Authenticated HTTP routes for file uploads (`api`), local folder registration & watch approval (`local_files_api`), browser extension capture (`browser_api`), and background embedding/indexing job workers (`jobs`, `worker`).
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-code-grammar`).
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Web Studio Capture view, browser extension capture endpoints, background embedding queue, watched-folder approval security.
- **Verify with**: `cargo test -p lattice-ingest -p lattice-host`.

#### `lattice-rag`
- **Role**: Local ONNX Runtime model execution (`onnx`, `text_models`, `embed`, `rerank`, `image_index`), shared-space image/text retrieval channels (`channels`), code-graph indexing (`code_graph`, `repo_map`), and hybrid RRF scoring (`hybrid`, `rrf`). Keeps ML retrieval completely out of the Python worker.
- **Direct deps**: `lattice-base`, `lattice-code-grammar`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-search` (dev-dep: `lattice-store-api`).
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Semantic vector search, cross-encoder reranking, image search lane, repository code-graph retrieval, ONNX `EmbeddedSlot` lifecycle.
- **Verify with**: `cargo test -p lattice-rag -p lattice-host`.

#### `lattice-retrieval`
- **Role**: HTTP API layer over `lattice-search` and `lattice-knowledge`: `/knowledge-graph/graph` (**3D `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, `community_index`, `superseded`**), Brain & Task Specs (`/api/brain/*`), Memory, Chronicle, Garden, Collections, Command Center, Evidence, and Search routes.
- **Direct deps**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text`.
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Web Studio Brain, 3D Explorer, Memory, Chronicle, Taught Task Studio, What-If Panel, Search UI, OpenAPI `knowledge_search.json`.
- **Verify with**: `cargo test -p lattice-retrieval -p lattice-host` and `npm run frontend:openapi:check`.

#### `lattice-packs`
- **Role**: Packs as the application uses them: trusted keys, consent to exact rights, installation and return to an earlier version, sandboxed native processes, the plugin host, runs, approvals and sealed records. It knows neither the graph, the model nor the network. `lattice-host` answers those calls through `services::Services` for one caller at a time.
- **Direct deps**: `lattice-base`, `lattice-ipc-proto`, `lattice-plugin-api`, `lattice-sandbox`.
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: The `/api/packs` routes, the pack list in the Library and every pack in `plugins/`.
- **Verify with**: `cargo test -p lattice-packs -p lattice-host`, then `node scripts/build_native.mjs host` and `node scripts/smoke_packs.mjs`.

---

### Layer L4 — Application Host & Agent Governance

#### `lattice-platform-agent`
- **Role**: Agent-dependent governance routes, workspace automation triggers, tool surface descriptors & allowlist projection (`toolsurface`), MCP server endpoints, and change-proposal review integration. See [`rust/lattice-platform-agent/ARCHITECTURE.md`](../rust/lattice-platform-agent/ARCHITECTURE.md).
- **Direct deps**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text` (dev-dep: `lattice-harness`, `lattice-sandbox`).
- **Direct dependents (1)**: `lattice-host`.
- **Transitive blast radius (2 crates)**: the direct dependents plus `lattice-bench`.
- **Impacted surfaces**: Work/Act/Review screens, MCP tool catalog, Review Center approvals, workflow automation schedules, `models_catalog_replay` parity tests.
- **Verify with**: `cargo test -p lattice-platform-agent -p lattice-host`.

#### `lattice-host`
- **Role**: Top-level executable (`lattice-host`), CLI (`cli`), sealed `HarnessRouter` HTTP gateway (`gateway`, `exec_layer`), **Spatial Studio API (`gateway/spatial/{mod,exports,blender,export_graph.py}` mounting all 12 `/api/spatial/*` routes, native GLB P0 + Blender 5.3.1 governed Seatbelt/sandbox TOFU bridge P1)**, **`POST /models/fit` mount (`worker_gateway/runtime_api.rs`)**, optional Python MLX worker supervisor (`supervisor`), `/host/metrics`, `/host/diagnostics/export`, and end-to-end integration test suites.
- **Direct deps**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-base`, `lattice-chat`, `lattice-computer`, `lattice-control-core`, `lattice-egress`, `lattice-graph-store`, `lattice-harness`, `lattice-harness-api`, `lattice-inferd`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-packs`, `lattice-platform`, `lattice-platform-agent`, `lattice-plugin-api`, `lattice-rag`, `lattice-render`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-store-api`, `lattice-sync`, `lattice-sys`, `lattice-text`, `lattice-vault`.
- **Direct dependents (1)**: `lattice-bench`.
- **Transitive blast radius (1 crate)**: the direct dependents.
- **Impacted surfaces**: Complete HTTP API surface, CLI, Desktop host startup, Docker container image (`docker-smoke`), OpenAPI fragments (`spatial.json`, `models_fit.json`, etc.).
- **Verify with**: `cargo test -p lattice-host`, `cargo xtask harness-boundary`, `npm run frontend:openapi:check`, and `npm run desktop:tauri:check`.

---

### Layer Dev — Benchmarks & Architecture Guardrails

#### `lattice-bench`
- **Role**: Deterministic performance benchmarks, latency budgets, and retrieval quality regression measurements across the full stack.
- **Direct deps**: `lattice-agent`, `lattice-backends`, `lattice-base`, `lattice-chat`, `lattice-egress`, `lattice-graph-store`, `lattice-harness`, `lattice-harness-api`, `lattice-host`, `lattice-search`, `lattice-sys`, `lattice-text` (dev-dep: `lattice-auth`, `lattice-ingest-pipeline`).
- **Direct dependents (0)**: None.
- **Transitive blast radius (0 crates)**: None.
- **Verify with**: `cargo test -p lattice-bench`.

#### `lattice-xtask`
- **Role**: Repository governance CLI invoked via `cargo xtask <subcommand>`:
  - `layers` — Enforces `layers.json` hierarchy and forbids cross-crate `pub use lattice_*` re-exports.
  - `harness-boundary` — Enforces the nine runtime, sandbox, HTTP, task and contract-size rules.
  - `bump-version` / `bump-version --check` — Synchronizes semantic versions across all JSON, TOML, Python, Tauri, and extension manifests.
  - `check` / `release-check` — Chains static gates, `cargo fmt`, and `cargo clippy -- -D warnings`.
  - `move-proof` — Verifies safe code moves across crate boundaries.
- **Direct deps**: None.
- **Direct dependents (0)**: None.
- **Transitive blast radius (0 crates)**: None.
- **Verify with**: `cargo test -p lattice-xtask && cargo xtask layers && cargo xtask harness-boundary && cargo xtask bump-version --check`.

---

## 16.2.0 Feature-to-Crate Quick Impact Lookup

Use this table to see which crates, OpenAPI specs, and frontend areas move together when working on a feature:

| Feature / Subsystem | Owning Rust Crates | Contract / Schema Files | Frontend / Client Surfaces |
| --- | --- | --- | --- |
| **Local Models Hub, Auto-Discovery & Multi-Model Residency** | `lattice-model-manifest` (`gguf`), `lattice-base` (`sandbox_cmd`), `lattice-sandbox` (`seatbelt`, `linux_bwrap`), `lattice-backends` (`runtime/{discovery,discovery_scan,local_hub,registry,load,mod}`), `lattice-host` (`worker_gateway/runtime_api`, `supervisor/worker_env`) | `local_model_discovery.json`, `latticeai/worker_app.py`, `docs/MODEL_POLICY.md` | `frontend/src/api/localModels.ts`, `LocalModelsSection.tsx`, `useLocalModels.ts`, `libraryDomain.ts` |
| **Opt-In Anthropic Resumable Messages Beta (`resumption-2026-10-08`)** | `lattice-backends` (`anthropic_resumption`, `anthropic`) | `docs/MODEL_POLICY.md`, `docs/TRUST_MODEL.md` | Opt-in cloud backend API (`ResumptionConfig`) |
| **3D Knowledge Explorer & Spatial Assets** | `lattice-search` (`graph_layout`), `lattice-retrieval` (`knowledge_graph_api`), `lattice-platform` (`static_ui` `.glb` MIME) | `rust/fixtures/openapi/knowledge_search.json`, `scripts/blender/asset_budget.json` | `frontend/src/features/brain3d/`, `frontend/src/assets/spatial/*.glb` |
| **Spatial Bookmarks & Native GLB / Blender 5.3.1 Exports** | `lattice-graph-store` (`spatial_schema`, `spatial`), `lattice-render` (`spatial::glb`), `lattice-sandbox` + `lattice-harness`, `lattice-host` (`gateway/spatial`) | `rust/fixtures/openapi/spatial.json` | `frontend/src/api/spatial.ts`, `BlenderExportStudio.tsx`, `SpatialBookmarksBar.tsx`, `SpatialSettingsPanel.tsx` |
| **Live Chat Retrieval Beams (`event: retrieval_edges`)** | `lattice-chat` (`pipeline/spatial.rs`), `lattice-search` | `rust/fixtures/openapi/chat.json` | `frontend/src/features/brain3d/`, Brain Chat & 3D Explorer |
| **Muse Glimmer 1.5 (30B), DFlash-2, `mmproj` Guard & `/models/fit`** | `lattice-model-manifest` (`gguf`), `lattice-sys`, `lattice-backends` (`catalog`, `hf_gguf`, `fit_planner`, `fit_api`, `servers/llama*`), `lattice-host` (`runtime_api`) | `rust/fixtures/openapi/models_fit.json`, `rust/lattice-backends/data/model_catalog.json` | `frontend/src/api/modelsFit.ts`, `MuseGlimmerShowcase.tsx`, `ModelFitIndicator.tsx`, `SpeculativeStatus.tsx` |
| **Knowledge Graph, Bi-Temporal History & `.latticebrain` Backup** | `lattice-graph-store`, `lattice-store-api`, `lattice-knowledge`, `lattice-platform` (`portability`), `lattice-ingest-pipeline`, `lattice-ingest` | `docs/kg-schema.md` | Capture, Memory, Chronicle, Settings Backup/Restore |
| **Agent Loop, Durable Workflows & Review Center** | `lattice-text`, `lattice-agent`, `lattice-harness`, `lattice-platform-agent`, `lattice-auth` | `rust/lattice-agent/ARCHITECTURE.md` | Work / Act / Review screens, MCP server, CLI |
| **Data lock, recovery code and passkeys** | `lattice-vault`, `lattice-base` (`store`), `lattice-host` (`/api/vault/*`) | `docs/OPERATIONS.md` | Settings |
| **Packs** | `lattice-plugin-api`, `lattice-plugin-host`, `lattice-packs`, `lattice-host` (`/api/packs`) | `plugins/protocol`, `plugins/PACKS.md` | Pack list in the Library |
| **My devices** | `lattice-sync`, `lattice-egress`, `lattice-host` (`gateway/devices`) | `/api/devices` | My devices in Settings |
| **Voice conversations and meeting notes** | `lattice-inferd`, `lattice-host` (`/api/speech/*`) | `rust/lattice-inferd/src/models.rs` | Voice screen, meeting notes |
| **Desktop control** | `lattice-control-core`, `lattice-computer`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-desktop-linux` | `rust/formal/` | Approvals, usage light, emergency stop |
| **Desktop App, VS Code & Browser Extensions** | `lattice-host`, `src-tauri` (separate workspace), `lattice-ingest` (`browser_api`) | `src-tauri/tauri.conf.json`, `vscode-extension/package.json`, `browser-extension/manifest.json` | Desktop DMG/NSIS/MSI, VS Code VSIX, Chrome/Edge extension |

## Related Documentation

- [Architecture Overview](../ARCHITECTURE.md)
- [First 30 minutes for developers](MINIMAL_MENTAL_MODEL.md)
- [16.0.0 Spatial Intelligence Studio Architecture & Execution Plan](V16_0_0_PLAN.md)
- [Development Guide](DEVELOPMENT.md)
- [Code Sandbox Rules](SANDBOX.md)
- [CI & Release Gates](CI_AND_RELEASE_GATES.md)
