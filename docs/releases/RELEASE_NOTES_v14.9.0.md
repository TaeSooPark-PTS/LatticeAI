[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v14.9.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v14.9.0.md)

# v14.9.0 — Native Paths, Inspectable Runs

2026-11-29

## Native Performance Paths (W8.1–W8.4)

- **Native HNSW vector index (`lattice-retrieval`):** Replaced brute-force hot paths with native HNSW indexing plus vector-table watermark checks (`COUNT(*), MAX(indexed_at), SUM(rowid)`) so unrelated SQLite writes skip redundant index rebuilds. Measured 10,000-vector warm query latency p50 improved from `2.105 ms` to `0.092 ms` (`22.78x` speedup) with `0.99625` RAG recall@10 and `1.000` churn recall@10.
- **Native rule extraction (`lattice-core::extract`):** Moved concept extraction, relation triples, node-type classification, and semantic items to Rust with `300/300` parity against the frozen baseline, bounded LLM reply truncation, and explicit `extractor_fallback_reason` metadata.
- **Native HTML and OOXML parsing (`lattice-ingest::parse`):** Parses HTML (with recovery when `<head>` omits its closing tag) and OOXML (`.docx`, `.xlsx`, `.pptx`) natively in Rust with tighter OOXML document budgets (`64 MiB` entry, `128 MiB` expanded). Measured `1,000`-file folder ingest improved `3.27x`, DOCX `11.47x`, PPTX `42.00x`, and 50k-cell XLSX `10.78x`.
- **Native graph layout (`lattice-retrieval::graph_layout`):** Computes 2D force-directed graph positions in Rust with concurrency-safe LRU caching (`0.285 ms` warm cached p50 at 500 nodes) and applies `MAX_EDGES` truncation strictly after workspace/viewer visibility filtering.

## Durable Run Inspector, Saved Collections & Reachable Controls (W4, W6, W7)

- **Durable workflow inspector (`RunInspector.tsx`, `StepTimeline.tsx`, `durable_runs.rs`):** Supports owner step approval (with single-use TTL challenge tokens), manual step retry (up to 3 retries with remaining count surfaced in `WorkflowStepInspection`), stop/resume controls, fail-closed `WorkspaceOsStore::try_mutate` persistence checks, and `lattice.workflow.trace.v2` trace downloads.
- **Saved searches & smart collections (`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`):** Saves query filters with owner-isolated run receipts (`CompletedRuns` keyed per owner), `run_watermark`-bounded new match detection, delete confirmation, and pinned collection links in Brain Home and `Cmd/Ctrl+K`.
- **Shared cloud budget meter & folder pause/resume (W4):** Surfaces live `CloudBudgetMeter` telemetry in `NetworkBoundaryPanel.tsx` and authoritative folder watch pause/resume with `indexing_paused`/`indexing_resumed` timeline events in `FolderMemoryHealth.tsx`.

## Safe Archive Import, Bounded Runtime & Signed Release Gates (W1, W2, W3)

- **Safe archive import (`ArchiveImportControls.tsx`, `archive_restore.rs`):** Defaults Brain Care and Settings archive imports to `merge`; requires a verified dry-run preview plus explicit `confirm: true` for `replace`; sanitizes merged `knowledge_sources`; rejects disallowed SQL triggers/views on replacement snapshots; and preserves fallback attachments if rollback rename fails.
- **Bounded runtime & auth persistence:** Atomically reserves and refunds cloud token budgets across JSON and SSE turns (`try_reserve_budget` / `settle_budget`), serializes watch catalog updates atomically, propagates `try_save` failures on SCIM user deprovisioning (`ScimPolicyError::UserPersistence`), and keeps live status/alert announcements mounted for assistive technology.
- **Exact distribution artifact gates & signing:** Enforces exact `14.9.0` artifact filenames (`dist/ltcai-14.9.0-py3-none-any.whl`, `dist/ltcai-14.9.0.tar.gz`, `ltcai-14.9.0.tgz`, `dist/ltcai-14.9.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.9.0_aarch64.dmg`) across `validate_release_artifacts.py`, `release_signing.py`, `release.yml`, and `publish.yml`.
