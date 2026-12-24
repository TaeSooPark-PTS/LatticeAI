[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./V16_0_0_PLAN.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/V16_0_0_PLAN.md)

# LatticeAI 16.0.0 — Spatial Intelligence Studio 3-Way Consensus & Live Progress Log

> **Document role**: Official 3-way architecture council consensus and live execution tracker jointly authored by Gemini Neon (Orchestrator), Claude Code CLI Opus 5.5 Extra (Safe Plan + Code Mode), and Codex CLI GPT 6.3 Astra High.
> **Baseline**: `151aa0cf` (`v15.9.0 — Lean 28-Crate Core & Native Engine`) -> Target **v16.0.0 — Spatial Intelligence Studio**
> **Last updated**: 2026-12-20 (KST)

---

## 1. 3-Way Council Roster & Deliberation Summary

| Model | Role | Deliberation Mode | Implementation Mode |
| --- | --- | --- | --- |
| **Gemini Neon (XHigh)** | Chief Orchestrator, Empirical Verification, Integration, Docs, Release | Orchestration and host verification | Coordination, conflict prevention, quota failover, final validation |
| **Claude Code CLI (`claude-opus-5-5`)** | Backend, SQLite DB, Model Runtime, Sandbox, OpenAPI Lead | `--effort xhigh --permission-mode plan` + Code Mode | `--effort medium` Safe Mode + Code Mode |
| **Codex CLI (`gpt-6.3-astra`)** | Blender 5.3.1 3D Assets, Three.js PBR, Full UI/UX Lead | `model_reasoning_effort="high"` (`read-only`) | `model_reasoning_effort="medium"` (`workspace-write`) |

### Deliberation Rounds
1. **Empirical Environment Verification (Gemini Neon)**:
   - Confirmed Apple M5 / 32 GB Unified Memory / 532 GB free disk.
   - Installed **Blender 5.3.1** (`/Applications/Blender.app/Contents/MacOS/Blender`, `/opt/homebrew/bin/blender`).
   - Pinned engine: **`llama.cpp 1.1.1` (`build 12977`, commit `1579b0254`)**, set by `rust/lattice-backends/data/llama_server_pin.json`. The DFlash-2 and `mmproj` measurements below ran on a newer, separately installed `llama.cpp 1.2.0` that offers `--spec-type draft-dflash2`; they have not been repeated on the pinned build.
   - Downloaded and SHA-256 verified all three official **Muse Glimmer 1.5 (30B, Apache 2.0)** GGUF files into LatticeAI's native managed path (`~/.ltcai/hf-models/meta-models__Muse-Glimmer-1.5-30B-GGUF/revisions/916bf4e6737f6e99751310a7d4c569f21da516aa/`).
   - Live Apple M5 inference benchmark: `Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf` + `dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf` (`--spec-type draft-dflash2`) ran at **75.41 tok/s prompt, 16.51 tok/s generation, 78.30% DFlash-2 draft acceptance (mean length 3.31)**.
   - Key empirical finding: `mmproj-Muse-Glimmer-1.5-30B-INT4.gguf` triggers `mtmd_init_from_file: error: load_hparams: unknown projector type: muse-glimmer-1.5` (GGUF header key `clip.vision.projector_type = "muse-glimmer-1.5"`) on `llama.cpp 1.2.0`, proving the need for an `mmproj` compatibility guard and one-shot text fallback in `lattice-backends`.
2. **Round 1 — GPT 6.3 Astra High**:
   - Proposed `16.0.0 — Spatial Intelligence Studio`, full 10-screen UI/UX redesign (`SpatialRail` + `WorkspaceHeader` + `SpatialStage` + `InspectorDrawer` + `FloatingCommandDock` + `ContextToolbar`), 7 procedural Blender 5.3.1 PBR `.glb` assets + dynamic graph export, Three.js PBR/PMREM/volumetric lighting/camera presets, uncovered missing frontend `dim=3d` wiring, and measured existing initial JS gzip at 134.75 KiB (150 KiB budget).
3. **Round 1 + Cross-Review — Claude Opus 5.5 Extra**:
   - Audited GPT's plan against the live 28-crate Rust codebase (`fit_planner.rs`, `llama_server/args.rs`, `hf.rs`, `seatbelt.rs`, `view.rs`, `schema.rs`, `archive.rs`).
   - Key refinements: (1) split dynamic export into deterministic pure-Rust `.glb` (P0) and `GovernedSandbox` + TOFU-approved Blender `.blend` (P1), (2) keep `community_id: string` and add `community_index: u32`, (3) prevent `d_flash2` serde bug with `#[serde(rename = "dflash2")]`, (4) add `MmprojCompatCache` and early child-exit detection, (5) add `spatial_bookmarks` + `spatial_export_jobs` additively while keeping `KG_DB_FORMAT_VERSION = 4` for 15.9.0 rollback safety, (6) use textureless PBR `.glb` assets to keep CSP unchanged.
   - (Note: Gemini Neon verified `rust/lattice-platform/src/shell/static_ui/http.rs` exists and owns `asset_content_type`.)
4. **Round 2 — GPT 6.3 Astra High Final Alignment (5/5 Unanimous Approval)**:
   - Approved all 5 council decisions, locked Frontend <-> Backend API contracts, asset budgets, wave schedule, and acceptance criteria (**GO FOR IMPLEMENTATION**).

---

## 2. Five Locked Council Decisions

| ID | Decision | Unanimous Resolution | Rationale & Guardrails |
| --- | --- | --- | --- |
| **D1** | Dynamic 3D Export Split | **P0**: deterministic pure-Rust `.glb` encoder (`lattice-render::spatial::glb`) / **P1**: Blender 5.3.1 `.blend` export (`spatial.blender_export` flag default `false`, owner TOFU approval + enforced `GovernedSandbox`) | Works on every OS and CI without Blender; enforces filesystem/network/process isolation whenever Blender runs |
| **D2** | 3D Graph Schema & Compatibility | Keep `community_id: string` on `GET /knowledge-graph/graph?layout=precomputed&dim=3d&limit=500`; add `community_index`, `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, explicit `superseded` | Preserves 2D and 15.9.0 compatibility; aligns `community_index` with `community_hulls` order |
| **D3** | Muse Glimmer 1.5 (30B) Integration | Catalog `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF` (`recommended_default: false`, `context_cap_tokens: 1048576`, Balanced default `32768`), `SpeculativeChoice::DFlash2` (`"dflash2"`), `GgufSelection` auto-pairing `dflash-`, `MmprojCompatCache` fallback, zero-download `POST /models/fit` | Verified 16.5 tok/s + 78.3% draft acceptance on 32 GB M5; avoids startup crash on `llama.cpp 1.2.0` mmproj; displays 1M prefill warning |
| **D4** | Blender 5.3.1 Static 3D Assets | Bake 7 textureless PBR `.glb` meshes via Blender 5.3.1 (`scripts/blender/build_assets.py`), commit under `frontend/src/assets/spatial/` with `manifest.json` (SHA-256, bytes, triangles; total <= 892 KiB / 913,408 B) | Forbids external URIs, Draco WASM, and bitmap textures (no CSP relaxation); adds `"glb" => "model/gltf-binary"` to `static_ui/http.rs` |
| **D5** | Full UI/UX Overhaul, Bundle & Coverage | Overhaul all 10 screens into Spatial Intelligence Studio; keep Three.js and GLTFLoader strictly inside `React.lazy` (initial JS gzip <= 140 KiB, official gate 150 KiB); maintain 100% Vitest coverage, no-comments, EN/KO i18n, tokens-only CSS | Honors No-glass elevation ladder; full 2D/HTML parity for no-WebGL and `prefers-reduced-motion` |

---

## 3. Locked Architecture & API Contracts

### 3.1 Backend & SQLite Ownership (28 Crates Preserved)
- **`lattice-model-manifest`**: Extend GGUF header parser for `muse-glimmer` sliding window metadata, `dflash` drafter metadata, and `clip.vision.projector_type`.
- **`lattice-backends`**:
  - `data/model_catalog.json`: Pin `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF` (Apache 2.0, commit `916bf4e6737f6e99751310a7d4c569f21da516aa`, all 3 GGUF SHA-256 digests).
  - `runtime/hf.rs`: `GgufSelection { primary, mmproj, dflash, lora }` and `companion_dflash()`.
  - `runtime/llama_server/args.rs` & `features.rs`: `Speculative::DFlash2 { model }`, `features.mentions("draft-dflash2")`, emitting `--spec-type draft-dflash2 --spec-draft-model <path>`.
  - `runtime/fit_planner.rs` (+ `fit_planner/speculative.rs`): `SpeculativeChoice::DFlash2` (`#[serde(rename = "dflash2")]`), `CompanionBudget`, two-phase search prioritizing DFlash-2 when compatible.
  - `runtime/servers/llama.rs` + `servers/llama_mmproj.rs`: `MmprojCompatCache`, early child exit check via `child.try_wait()`, one-shot text retry on projector error, reporting `multimodal: { status: "engine_upgrade_required", ... }`.
  - `runtime/fit_api.rs`: Side-effect-free, zero-download `POST /models/fit`.
- **`lattice-knowledge`**: `graph_write/spatial_schema.rs` adding `spatial_bookmarks` (soft-delete) and `spatial_export_jobs` (idempotency index) plus `kg_meta.graph_revision`, keeping `KG_DB_FORMAT_VERSION = 4` and routing all writes through `GraphWriter`.
- **`lattice-search`**: `graph_layout::{LAYOUT_VERSION, snapshot_id(), scene.rs}` with deterministic `snapshot_id` and `community_index` mapping aligned with `community_hulls`.
- **`lattice-render`**: `spatial/glb.rs` deterministic pure-Rust glTF 2.0 Binary (`.glb`) encoder (shared node mesh, single `LINES` primitive, PBR community color factors, node `extras`).
- **`lattice-retrieval`**: Extend `knowledge_graph_api/view.rs`, add `knowledge_graph_api/spatial.rs` (`/api/spatial/*`), and emit `RetrievalTrace`.
- **`lattice-chat`**: Emit `event: retrieval_edges` SSE frame after retrieval and before `[DONE]` when `spatial_snapshot_id` is supplied.
- **`lattice-harness-api` / `lattice-harness` / `lattice-sandbox`**: `ExternalToolProfile`, fixed-path Blender 5.3.1 discovery, SHA-256 TOFU approval, `GovernedSandbox` execution for P1 `.blend` exports.
- **`lattice-platform`**: `"glb" => "model/gltf-binary"` in `shell/static_ui/http.rs`; include `spatial_bookmarks` and `spatial_export_jobs` in `.latticebrain` `ledger_counts` and reproject missing artifacts as `expired` on restore.
- **`lattice-host`**: Mount `/models/fit` and `/api/spatial/*`; update OpenAPI fragments under `rust/fixtures/openapi/`.

### 3.2 Locked REST / SSE Contracts
1. **Spatial Graph**: `GET /knowledge-graph/graph?layout=precomputed&dim=3d&limit=500` -> adds `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, `nodes[].community_index`, `nodes[].superseded`, `edges[].superseded`, `community_hulls[].community_index`.
2. **Retrieval Trace SSE**: `POST /chat` (`stream: true`, optional `spatial_snapshot_id`) -> `event: retrieval_edges` with `{run_id, snapshot_id, seq, edges:[{id,from,to,score,hop}], final}`.
3. **Model Fit**: `POST /models/fit` -> `200` with `{plan, selection, speculative, multimodal, memory, engine}` (zero downloads).
4. **Spatial Export & Bookmarks**: `GET /api/spatial/capabilities`, `POST /api/spatial/exports` (`201` GLB / `202` BLEND), `GET /api/spatial/exports/{job_id}`, `GET /api/spatial/exports/{job_id}/events`, `POST /api/spatial/exports/{job_id}/approval`, `GET /api/spatial/exports/{job_id}/download`, `DELETE /api/spatial/exports/{job_id}`, `GET/POST /api/spatial/bookmarks`, `PATCH/DELETE /api/spatial/bookmarks/{id}`, `POST /api/spatial/blender/approval`.

### 3.3 Seven Blender 5.3.1 Static PBR `.glb` Assets (`frontend/src/assets/spatial/`)
| File | Sculpted Purpose | Max Triangles | Size Cap |
| --- | --- | ---: | ---: |
| `brain-core.glb` | Dual-hemisphere cortex, inner core, synaptic grooves | 18,000 | 480 KiB |
| `memory-prism.glb` | Faceted asymmetric prism with inner strata (Capture/Memory) | 2,400 | 80 KiB |
| `community-shell.glb` | Open organic ribs and community enclosure | 4,000 | 120 KiB |
| `synapse-beacon.glb` | Central spine + concentric status rings (Workflow beacon) | 1,800 | 64 KiB |
| `chronicle-strata.glb` | Layered temporal strata plates (Chronicle 3D) | 3,200 | 96 KiB |
| `source-capsule.glb` | Source document and citation capsule | 900 | 40 KiB |
| `knowledge-node.glb` | Low-poly instanced knowledge node mesh | 160 | 12 KiB |
| **Total** | Textureless PBR + SHA-256 `manifest.json` | **<= 30,460** | **<= 892 KiB** |

### 3.4 Full-Screen UI/UX Overhaul (All 10 Surfaces)
- **Unified Spatial Shell (`features/shell/`)**: `SpatialRail` + `WorkspaceHeader` + `SpatialStage` + `InspectorDrawer` + `FloatingCommandDock` + `ContextToolbar`, preserving responsive mobile nav and existing `data-testid` contracts.
- **Design Tokens (`styles/tokens.css`)**: Dark/light HSL tokens (`--stage-bg`, `--stage-horizon`, `--trace-active`, `--trace-historical`, layout tokens) shared with Three.js via `scenePalette.ts`.
- **All 10 Screens**: Brain Home & Chat, 3D Knowledge Explorer + Blender Export Studio, Capture (`IngestionCrystal`), Memory (`MemoryWorkspace` + `MemoryInspector`), Chronicle (`TemporalStrata` + `ChronicleComparison`), Models & Library (`MuseGlimmerShowcase` + `ModelFitIndicator` + `SpeculativeStatus`), Work/Act/Review (`WorkflowSpatialPreview`), System/Settings (`SpatialSettingsPanel` + Blender TOFU diagnostics), Onboarding (`ProductFlow`), and Command Palette (`Cmd+K`).

---

## 4. File Ownership & Quota Failover Policy

| Agent | Owned Paths | Quota Failover |
| --- | --- | --- |
| **Claude Opus 5.5 Medium** (Safe + Code Mode) | `rust/**`, `rust/fixtures/openapi/**`, `rust/lattice-backends/data/model_catalog.json` | Fail over to GPT 6.3 Astra Medium or Gemini Neon if quota exhausted |
| **GPT 6.3 Astra Medium** (`workspace-write`) | `scripts/blender/**`, `frontend/src/assets/spatial/**`, `frontend/**`, `tests/visual/**`, `static/sw.js` | Fail over to Claude Opus 5.5 Medium or Gemini Neon if quota exhausted |
| **Gemini Neon** (Orchestrator) | `docs/V16_0_0_PLAN.md`, `docs/ko/V16_0_0_PLAN.md`, `16.0.0` version bump, release docs, integration gates, live verification, commit & push | Full pipeline orchestration and final QA |

---

## 5. Live Progress Tracker

### Milestone Checklist
- [x] **Phase 0 — Codebase Audit & Host Toolchain Setup** (2026-12-20 18:02-18:17 KST)
  - [x] Audited 28-crate architecture, bundle budget, 100% coverage, i18n, no-comments, and docs gates
  - [x] Installed **Blender 5.3.1** (`/Applications/Blender.app/Contents/MacOS/Blender`)
  - [x] Kept the engine pin at **`llama.cpp 1.1.1` (`build 12977`)** and verified `--spec-type draft-dflash2` on a separately installed `llama.cpp 1.2.0`
  - [x] Downloaded and SHA-256 verified all 3 **Muse Glimmer 1.5 (30B, Apache 2.0)** GGUF files
  - [x] Live M5 32 GB inference verified (**75.41 tok/s prompt, 16.51 tok/s eval, 78.30% DFlash-2 acceptance**)
- [x] **Phase 1 — 3-Way Architecture Council (Round 1 + Cross-Review + Round 2 Convergence)** (2026-12-20 18:02-18:31 KST)
  - [x] GPT 6.3 Astra High Round 1 proposal completed
  - [x] Claude Opus 5.5 Extra Round 1 proposal & cross-review completed
  - [x] GPT 6.3 Astra High Round 2 final alignment completed (5/5 unanimous approval)
  - [x] Published consensus plan & tracker (`docs/ko/V16_0_0_PLAN.md`, `docs/V16_0_0_PLAN.md`)
- [x] **Wave 1 — Parallel Core Build: Backend/DB/Muse Glimmer (Claude Opus 5.5 Medium) & Blender 3D Assets/Spatial Shell (GPT 6.3 Astra Medium)**
  - [x] Claude W1-A (+ Gemini final verification): Muse Glimmer 1.5 catalog, `lattice-model-manifest` GGUF SWA/projector parser, `hf_gguf.rs` `GgufSelection`, `args.rs` `DFlash2`, `fit_planner/`, `llama_mmproj.rs` guard, `POST /models/fit` complete (186 manifest/backends tests + 7 `runtime_api` tests + clippy `-D warnings` + `xtask layers` + no-comments passed)
  - [x] Backend W1-B (GPT 6.3 Astra Medium failover + Gemini hardening): 40+ files across 7 crates — trigger-free `spatial_schema.rs` (`spatial_bookmarks`, `spatial_export_jobs`, deterministic `graph_revision`, `KG_DB_FORMAT_VERSION=4`), `lattice-render::spatial::glb`, `view.rs` 3D fields, `lattice-chat` `retrieval_edges` SSE & native zero-worker `ChatWorker` endpoint wiring, 12 `/api/spatial/*` ops + P1 Blender 5.3.1 governed Seatbelt bridge with fail-closed `is_benign_kernel_probe`, `static_ui/http.rs` `.glb` MIME, `.latticebrain` archive recovery, dedicated OpenAPI fragments (`models_fit.json`, `spatial.json`, `chat.json`, `knowledge_search.json`)
  - [x] GPT W1-A: Blender 5.3.1 `scripts/blender/build_assets.py` + bake & validate all 7 PBR `.glb` assets + `manifest.json` (26,516 triangles, 588,608 B total; deterministic rebuild, 7 Blender reimports, `.blend`/`.glb` round-trip, Ruff, and no-comments all passed; named `brain-core.glb`)
  - [x] GPT W1-B: Design tokens (`tokens.css`), full `SpatialShell` overhaul, Three.js PBR/PMREM/GLTFLoader/volumetric glow/6 camera presets/community hulls/`RetrievalTraceLayer`/`SpatialObjectStage` complete
- [x] **Wave 2 — Full 10-Screen UI/UX Overhaul, OpenAPI Wiring & 100% Backend-Frontend Parity**
  - [x] Regenerated `npm run frontend:openapi` and wired all frontend clients (`dim=3d`, `retrieval_edges`, `/models/fit`, all 12 `/api/spatial/*` routes including SSE `exports/{job_id}/events` with polling fallback, bookmark PATCH/DELETE, Approve/Decline, and `409 snapshot_stale` invalidation)
  - [x] Completed all 10 redesigned screens + `MuseGlimmerShowcase` + `ModelFitIndicator` + `SpeculativeStatus` + `BlenderExportStudio` + `SpatialBookmarksBar` + `SpatialSettingsPanel` (**2,215/2,215 Vitest tests across 169 files, 100% statements/branches/functions/lines, initial JS gzip 136.0 KiB <= 150 KiB**)
- [ ] **Wave 3 — 28-Crate Guide, Version 16.0.0 Bump, Docs & Evidence Sync, Full Validation, Live M5 E2E, PR → CI → Merge → CD**
  - [x] Authored bilingual 28-crate ownership & blast-radius guide ([`docs/CRATE_MAP.md`](CRATE_MAP.md) & [`docs/ko/CRATE_MAP.md`](ko/CRATE_MAP.md))
  - [x] Live M5 10/10 E2E verified (`lattice-host` + 3D graph + native `.glb` + live Blender 5.3.1 governed Seatbelt `.blend` export 91,948 B SHA-256 verified + `POST /models/fit` + Muse Glimmer 1.5 30B + DFlash-2 live load & `/chat` SSE `event: retrieval_edges` + clean `process_released: true` unload with zero lingering processes)
  - [x] Bumped all manifests and lockfiles to `16.0.0` (`cargo xtask bump-version 16.0.0`) and synced all EN/KO docs to `16.0.0 — Spatial Intelligence Studio`
  - [x] Captured `output/release/v16.0.0/` release evidence and passed all Rust (3,716+ tests + 43 Tauri tests + clippy `-D warnings` + `xtask release-check`), frontend (2,216/2,216 Vitest 100% coverage, 136.1 KiB gzip), Playwright visual (84/84), Python, extension, and doc gates
  - [ ] Open PR on GitHub, pass PR CI, merge to `main`, pass `main` CI, and verify Release/CD deployment

### Execution Log
- `2026-12-20 18:31 KST`: Unanimous 3-way consensus reached. Published `docs/ko/V16_0_0_PLAN.md` and `docs/V16_0_0_PLAN.md`. Launching Wave 1 parallel implementation (Claude Opus 5.5 Medium + GPT 6.3 Astra Medium).
- `2026-12-20 18:40 KST`: **GPT 6.3 Astra Medium Wave 1-A complete** — 12 Blender 5.3.1 scripts under `scripts/blender/` and all 7 PBR `.glb` assets (`brain-core`, `memory-prism`, `community-shell`, `synapse-beacon`, `chronicle-strata`, `source-capsule`, `knowledge-node`; 588,608 B / 26,516 triangles) baked and verified. Launching GPT Wave 1-B (Spatial Shell + Three.js PBR/PMREM/GLTFLoader engine).
- `2026-12-20 18:49 KST`: **Claude Opus 5.5 Medium reached 5-hour quota limit (resets 23:00 KST)** — completed 99% of Wave 1-A (`lattice-model-manifest`, `model_catalog.json`, `hf_gguf.rs`, `DFlash2`, `fit_planner/`, `llama_mmproj.rs`, `fit_api.rs`, `runtime_api.rs` `/models/fit`), stopping on final `runtime_api` test verification. Per user failover policy, **handing off remaining Wave 1-A verification and Wave 1-B backend work (SQLite spatial DB, pure-Rust GLB, `retrieval_edges`, `/api/spatial/*`, Blender 5.3.1 P1 bridge, `.glb` MIME, OpenAPI) to GPT 6.3 Astra Medium and Gemini Neon**.
- `2026-12-20 18:52 KST`: **Backend Wave 1-A fully verified** — stabilized deterministic 404 model ID in `runtime_api` and boxed `LaunchFailure` for zero-warning clippy; all 193 tests, `xtask layers`, and no-comments passed. Dispatched **GPT 6.3 Astra Medium (failover)** for **Backend Wave 1-B** (`spatial_schema`, pure-Rust GLB, 3D graph fields, `retrieval_edges` SSE, `/api/spatial/*`, P1 Blender bridge, `.glb` MIME, OpenAPI).
- `2026-12-20 18:54 KST`: **GPT 6.3 Astra Medium Wave 1-B complete** — Spatial design tokens, `SpatialShell`, and Blender-powered Three.js PBR/PMREM engine verified (2,192/2,192 tests, 100% coverage, 135.8 KiB initial JS gzip). Launching **Wave 2 full 10-screen UI/UX overhaul + Muse Glimmer Showcase + Blender Export Studio**.
- `2026-12-20 19:08 KST`: **Backend Wave 1-B complete (GPT 6.3 Astra Medium failover)** — 40 files across 7 Rust crates passing `clippy -D warnings`, `xtask layers`, `xtask harness-boundary`, and OpenAPI composition; replaced SQLite triggers with trigger-free `graph_revision(conn)` for `.latticebrain` portability compatibility and isolated `models_fit.json`. Full workspace suite passed (3,714/3,714).
- `2026-12-20 19:16 KST`: **Frontend Wave 2 + 100% Backend-Frontend Parity Pass complete (GPT 6.3 Astra Medium)** — all 10 screens overhauled and every `/api/spatial/*` + `POST /models/fit` + SSE event wired (2,215/2,215 Vitest tests, 100% all 4 coverage metrics, 136.0 KiB gzip).
- `2026-12-20 19:37 KST`: **Live Apple M5 10/10 E2E & Runtime Hardening complete (Gemini Neon)** — fixed external `llama-server` probing in `fit_api`, added fail-closed `is_benign_kernel_probe` in `blender.rs` so Blender 5.3.1 succeeds under strict macOS Seatbelt `(deny default)` (91,948 B `.blend`, SHA-256 verified), wired zero-worker `ChatWorker::with_local_endpoint` to `NativeRuntime` (live Muse Glimmer 1.5 30B + DFlash-2 chat streaming with `event: retrieval_edges` SSE), and added clean `::global` unload + host-shutdown `llama-server` reaping.
- `2026-12-20 19:42 KST`: **28-Crate Ownership & Change-Impact Map + Version `16.0.0` Sync complete** — created `docs/CRATE_MAP.md` & `docs/ko/CRATE_MAP.md`, bumped all manifests and lockfiles to `16.0.0`, and updated active English/Korean release docs. Proceeding to release evidence capture, full validation gates, PR, CI, merge, and CD deployment.
- `2026-12-20 20:36 KST`: **PR #125 CI Stabilization** — 15/16 PR #125 checks passed on the first run (including Windows, macOS, Linux Rust suites, Tauri GTK/macOS, Docker, Python 3.11/3.14, Sidecar E2E, and Frontend/Docs); fixed the single Ubuntu SwiftShader Playwright failure (`tests/visual/v3.home.spec.js:29`) caused by `.ritual-full-button:hover { transform: translateY(-1px) }` oscillating when the parked pointer sits on the button's bottom 1px edge, rebound `output/release/v16.0.0/` evidence (`asset=36c159deb127…`), and re-verified all lint, coverage, and docs gates.
