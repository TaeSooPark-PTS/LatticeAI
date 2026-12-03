[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.4.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.4.0.md)

# Lattice AI v15.4.0 — Teach by Example

Release date: 2026-12-03

15.4.0 lets you teach Lattice a recurring task with one good example and keeps the result honest: rules are reviewed, tested, pinned, and reversible, numbers are compared as exact decimals, and work started with one local model can continue on another. See [Surface Parity](../SURFACE_PARITY.md) for where each capability is available.

## Highlights

- Teach by example: `lattice-core::task_spec` stores versioned task specs (draft → trial → active → retired, owner-only edits, model-proposed rules refused), activates a revision only after its trial cases pass, pins the revision on every run, and rolls back to the previous active revision. The field adjudicator checks values against source sentences, reports unsupported owners as undecided, cross-checks amounts, refuses instructions found inside documents, and retries only the failed fields once. Nine `/api/brain/task-specs/*` routes ship with OpenAPI contracts, corrections are recorded in `knowledge_corrections`, and active rules are projected as `skill.*` packages under `data_dir/task_skills` for the agent catalog, the harness registry, and MCP (installed skills always win a name collision). The Web app adds **Work → Recipes → Taught tasks** with rollback.
- Numbers and what-if: `lattice-core::numeric` normalizes thousands separators, Korean unit multipliers (thousand, ten thousand, hundred million, trillion), accounting negatives, and signs into exact fixed-point decimals for grounding, and `ComputedReceipt` makes a Rust-computed value first-class evidence. `lattice-core::scenario` with `/api/brain/whatif/*` computes break-even points and rankings and holds back mismatched units or currencies; scenarios live in `whatif_scenarios`, separate from the fact graph. `lattice-render::xlsx` adds multi-sheet workbooks, exact `Cell::Fixed` values with per-precision number formats, and an Evidence sheet.
- Harness: weak models get `ToolCallingMode::Guided` (numbered menu plus one-line arguments, refusing to invent required arguments) as the last cascade step, and a plain-text reply is no longer promoted to a final answer. The measurement contract (`lattice-harness-api::measurement`) records signals with observation counts, expiry, and cache keys, and the backend prober scores a numbered-choice trial with the agent parser. `/harness/run` resolves the workspace and viewer so retrieval never returns another user's private document, and `skill.*` / `mcp.*` catalog tools are projected read-only into the harness registry.
- Durable workflows can hand off to another model: `kernel::workflow::handoff` builds a SHA-256-bound `lattice.workflow.handoff.v1` checkpoint of completed steps, open questions, evidence nodes, and approval receipts, and `DurableWorkflowStore::accept_handoff` refuses a tampered, foreign, or diverged run.
- Memory and retrieval: harness memory promotions and reinforced supersessions are staged in `memory_reviews` and applied only on approval; recall filters in SQL and keeps a bounded top-k. Collection runs persist in `collection_runs` (local-only, 128 per owner) and report `change { first_run, changed, added, removed }` across restarts. Structure overlay nodes inherit `private` visibility.
- Ingestion: PDF parsing walks nested form XObjects, counts image regions and broken glyphs, and classifies each page and the document as text, scanned, mixed, or empty; scanned pages request OCR from a provider injected with `LocalFilesState::with_ocr_provider` (no OCR engine ships). Folder jobs checkpoint a plan and a page cursor, and `job_resume` continues an interrupted job from the last completed path.
- Runtime: unloading the last llama.cpp or vLLM model stops the server process the host started (`process_released`). `ltcai` installs the Python MLX worker only on Apple Silicon with `LATTICEAI_ENABLE_MLX=1` and runs with zero Python processes elsewhere. The MLX worker streams tokens incrementally, passes system prompts to `mlx_vlm`, applies temperature and stop sequences, and serializes Metal calls. `.latticebrain` backups now include the durable-workflow and harness-memory databases and ledger row counts, verified by checksum and restored with a pre-restore snapshot.
- Documentation: the surface parity matrix replaces the retired Telegram bot column with the CLI and MCP surfaces.

## Upgrade notes

- All new tables (`task_specs`, `task_spec_revisions`, `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`) and the ingestion-job columns `plan_json`, `cursor`, and `cursor_path` are additive. Existing databases are migrated in place on first use and nothing is rewritten.
- Folder jobs started before 15.4.0 have no checkpoint, so `job_resume` reports them as `not_resumable`; start the folder import again.
- Pending harness memory promotions now wait for review. Approve them through the memory review API before expecting a tier change.
- To use the MLX worker on Apple Silicon, set `LATTICEAI_ENABLE_MLX=1` before the first `ltcai` start; without it the launcher no longer creates a Python environment.
- Scanned PDF pages need an OCR provider. Without one they are classified as `scanned` and indexed without page text.

## Known limitations

- No OCR engine ships with the app; the provider hook is wired but empty by default.
- The model-handoff checkpoint has a Rust API but no HTTP route yet.
- The agent's spreadsheet tool still writes a single sheet; multi-sheet workbooks are available through `lattice-render`.

## Exact-Version Artifacts

- `dist/ltcai-15.4.0-py3-none-any.whl`
- `dist/ltcai-15.4.0.tar.gz`
- `ltcai-15.4.0.tgz`
- `dist/ltcai-15.4.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.4.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.4.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.4.0_x64_en-US.msi`
