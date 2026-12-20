[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.0.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.0.0.md)

# v16.0.0 — Spatial Intelligence Studio

2026-12-20

Lattice AI 16.0.0 transforms the workspace into **Spatial Intelligence Studio**, uniting real 3D Blender-authored assets and governed `.blend`/`.glb` scene exports, a full visual overhaul across every Web Studio screen, native **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** speculative decoding on `llama.cpp` 1.2.0, and 100% backend-to-frontend parity across the 28-crate Rust architecture.

## Highlights

- **Spatial 3D Knowledge Explorer & Blender 5.3.1 Studio Pipeline**:
  - Seven deterministic, sculpted PBR `.glb` assets (`brain-core.glb`, `memory-prism.glb`, `community-shell.glb`, `synapse-beacon.glb`, `chronicle-strata.glb`, `source-capsule.glb`, `knowledge-node.glb`, total 588 KiB) built reproducibly with Blender 5.3.1 (`scripts/blender/`) and served with strict `model/gltf-binary` MIME types from `lattice-platform`.
  - Three.js PBR/PMREM spatial engine (`frontend/src/features/brain3d/`) featuring 6 camera presets, community hulls aligned by `community_index`, live chat retrieval-beam tracing via `event: retrieval_edges` SSE (`lattice-chat`), spatial bookmarks (`spatial_bookmarks`), and `409 snapshot_stale` auto-invalidation.
  - Twelve `/api/spatial/*` endpoints mounted in `lattice-host`: pure-Rust glTF 2.0 Binary export (`lattice-render::spatial::glb`, P0 zero external dependency) and governed **Blender 5.3.1 `.blend` export** (`lattice-host::gateway::spatial::blender`, P1 opt-in with SHA-256 TOFU pinning, constant-time approval tokens, and OS-enforced Seatbelt/bubblewrap/AppContainer sandboxing via `GovernedSandbox`).
- **Full Web Studio UI/UX Overhaul & 100% Backend-Frontend Parity**:
  - Redesigned `SpatialShell`, dark/light spatial tokens (WCAG >= 4.5:1 contrast), and overhauled all 10 Studio screens (Brain, 3D Explorer, Capture, Memory, Chronicle, Models/Library, Work/Act/Review, System/Settings, Onboarding, and Command Palette) while maintaining 100% Vitest coverage across statements, branches, functions, and lines and staying under the 150 KiB initial JS gzip budget.
  - Complete bidirectional wiring across `/api/spatial/*` (including SSE `GET /api/spatial/exports/{job_id}/events` with polling fallback, bookmark create/update/delete, and Approve/Decline export modals) and `POST /models/fit`, backed by synchronized OpenAPI fragments (`spatial.json`, `models_fit.json`, `chat.json`, `knowledge_search.json`).
- **Muse Glimmer 1.5 (30B, Apache 2.0) & DFlash-2 Speculative Decoding**:
  - Added pinned catalog entry `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF` (main Q4_K weights, `dflash` drafter, and `mmproj` projector with SHA-256 verification) and `lattice-model-manifest` GGUF header parsing for `muse-glimmer`, `dflash`, and `clip.vision.projector_type`.
  - Upgraded `lattice-backends` with `SpeculativeChoice::DFlash2` (`--spec-type draft-dflash2`), `CompanionBudget` memory accounting, read-only `POST /models/fit` feasibility checks (never downloads), `MmprojCompatCache` with automatic 1-shot text fallback when an engine build lacks a projector type, native zero-worker chat routing from `ChatWorker` to `NativeRuntime`, and clean `llama-server` process release on unload and host shutdown.
- **28-Crate Ownership & Change-Impact Map**:
  - Added bilingual architecture reference [`docs/CRATE_MAP.md`](../CRATE_MAP.md) ([Korean edition](../ko/CRATE_MAP.md)) documenting every Rust workspace crate's layer, ownership, direct/transitive blast radius, affected surfaces, and CI verification targets.

## Data Compatibility & Rollback

- SQLite `KG_DB_FORMAT_VERSION` remains `4`. The new `spatial_bookmarks` and `spatial_export_jobs` tables are strictly additive, trigger-free (using deterministic `graph_revision(conn)`), and fully integrated into `.latticebrain` backup ledger counts and restore reprojection.
- Stop `lattice-host` and back up your complete data directory before upgrading; retain the previous `15.9.0` installer and backup for rollback.

## Building from Source & Verification

Building from source requires Python 3.11+, Node.js 22.12+, Rust 1.100.0, and platform native build tools (Blender 5.3.1 is optional for rebuilding 3D assets or running governed `.blend` exports). Run `npm ci`, `npm run frontend:openapi`, and `npm run build:assets` in the checkout.

CI checks the 28-crate Rust workspace, desktop shell, fuzzing, frontend (100% coverage & bundle budget), Python worker contracts, extensions, and Playwright visual smoke tests. Release tags only the tree proven by a green PR, and CD independently verifies the tagged tree before publishing.
