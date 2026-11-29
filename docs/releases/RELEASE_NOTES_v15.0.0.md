[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.0.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.0.0.md)

# v15.0.0 — Native Runtime, Living Studio

2026-11-29

Lattice AI `15.0.0` is a major platform release spanning the Rust core crates, loopback host gateway, Python compute worker slimdown, desktop shell, Web Studio, VS Code extension, and Browser extension.

## Pure Rust Rendering, Parse & Direct Runtime Paths

- **Pure Rust document rendering (`lattice-render` crate):** Added the 10th Rust workspace crate to natively render `.docx`, `.xlsx`, `.pptx`, and PDF deliverables without delegating document export formatting to the Python worker.
- **Native PDF & code AST ingest (`lattice-ingest`):** Replaced the Python PDF fallback with native Rust PDF extraction (measured `360.68x` speedup) and added 4 native Tree-sitter AST chunkers for structured code ingestion.
- **Direct HTTP LLM/embedding transport & SQLite cloud budget ledger (`lattice-chat`, `lattice-agent`, `lattice-core`):** Added native `llm_http` / `embed_http` transport paths over `reqwest` (`rustls`), persisted cloud usage in SQLite `cloud_budget_ledger`, and enabled Zero-Worker Supervisor mode when local worker routes are unnecessary.

## Living Brain Intelligence, Communities & 3D Explorer

- **SIMD HNSW (`LATHNSW1`) & Leiden Global GraphRAG (`lattice-retrieval`):** Upgraded vector serialization to SIMD-accelerated `LATHNSW1`, implemented Leiden community detection, and shipped Global GraphRAG endpoints (`/api/brain/communities`, `/api/search/global`).
- **3D Brain Explorer & server layout (`lattice-retrieval`, `frontend/src/features/brain3d/`):** Added `dim=3d` server-computed graph layout with community colors (`CommunitiesPanel.tsx`), `?node=` deep-link focus routing (`useAppBootstrap.ts`), `730`-day Chronicle timelines (`MAX_TIMELINE_DAYS = 730`), and `requestAnimationFrame` chat stream burst coalescing (`useBrainChat.ts`).

## Durable Multi-Agent Runtime, Outbound MCP & Live Studio

- **Durable workflow runs, 5-role Blackboard & native tools (`lattice-agent`, `lattice-platform`):** Persists workflow state in SQLite `durable_workflow_runs`, executes multi-agent coordination via `MultiAgentRunner` (`/agents/api/multi-agent/{run,runs,runs/{id},runs/{id}/events,runs/{id}/stop}`), and exposes 25 native read-only agent tools in Rust.
- **Outbound MCP client, SSE streaming & Realtime WebSocket:** Added outbound stdio/HTTP MCP client management (`/mcp/servers/{id}/{discover,call}`), server-sent workflow run streams (`/workflows/api/runs/{id}/stream`), and `/api/realtime/ws` WebSocket replay with `last_event_id` resume.
- **SQLite SIEM audit & Workflow/Review Studio (`frontend/src/features/act/`, `proposalRebase.ts`):** Backed admin audit export with SQLite `audit_events` + real NDJSON/JSON SIEM streams (`/admin/enterprise/siem-export`), shipped ReactFlow DAG workflow graphs + `StepInspectorDrawer` + `BlackboardView` + `MultiAgentPanel`, and upgraded `proposalRebase.ts` diffing to linear-space Myers/Hirschberg.

## Host Consolidation, Desktop & Extensions

- **Python worker slimdown (`20 -> 16` routes) & native `ltcai` Rust CLI:** Consolidated host APIs onto `lattice-host` (**451 paths / 496 operations**), added native `ltcai` CLI subcommands (`rust/lattice-host/src/cli/`), `/host/metrics`, `x-request-id` tracing, and Tauri 2.11 tray, global shortcuts, deep links, and folder picker support.
- **VS Code Studio & Browser Extension (`v15.0.0`):** Updated both extensions for v15 host endpoints, live status/workflows, and exact `15.0.0` distribution artifacts (`dist/ltcai-15.0.0-py3-none-any.whl`, `dist/ltcai-15.0.0.tar.gz`, `ltcai-15.0.0.tgz`, `dist/ltcai-15.0.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`).
