[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./SURFACE_PARITY.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/SURFACE_PARITY.md)

# Lattice AI — Surface Parity Matrix

> **Status: reference**
> Introduced: v9.9.4 (2026-07-25, Review Wave 1.4 "Surface Parity Checklist").
> Updated: v9.9.7 — closed **every** remaining `✖` gap in the table.
> Updated: **v10.4.0 — closed every remaining `◐` (partial) entry.** No `◐` remains in the matrix.
> Updated: **v15.4.0 — the retired Telegram bot column is replaced by the CLI (`ltcai`) and MCP (`POST /mcp`, `ltcai mcp-stdio`) surfaces that ship today, and taught task skills join MCP.**
> Updated: **v16.2.0 — Trusted Local Workspace**: adds the Local Models Hub (read-only local model auto-discovery across managed/HF/LM Studio/Ollama/custom folders/opt-in `~/Downloads`, in-place load-by-path, budget-driven multi-model residency with LRU auto-eviction and per-model memory shares, canonical read-only worker/sandbox model roots, and opt-in Anthropic Resumable Messages Beta). Packs, voice, my devices, data lock, decisions and undo are in the [feature status](../FEATURE_STATUS.md). Since 16.0.0: full 10-screen UI/UX overhaul, Three.js PBR 3D Explorer with 7 Blender 5.3.1 `.glb` assets, 12 `/api/spatial/*` routes with pure-Rust `.glb` and governed OS-sandboxed Blender `.blend` exports, Muse Glimmer 1.5 (30B) + DFlash-2 + `POST /models/fit`, live `event: retrieval_edges` SSE, 100% backend-to-frontend parity, and the 41-crate ownership & change-impact map (`docs/CRATE_MAP.md`).
> Purpose: **honestly** record how much of the Brain contract each surface provides.
> This is the reference contract preventing "a different Lattice per app" without overstating capabilities.

## 16.2.0 implementation boundaries

Lattice AI 16.2.0 focuses on a low-maintenance local model runtime experience: read-only local model auto-discovery, budget-driven multi-model residency with LRU auto-eviction and serialized load/unload transitions, the Local Models Hub UI with per-model memory shares, hardened read-only external model allowlists across the MLX worker and OS sandboxes, and opt-in Anthropic Resumable Messages Beta (`resumption-2026-10-08`) for long-running tasks. The Brain store remains at format 5. Back up the complete data directory before upgrading.

The Rust workspace contains 41 crates across six enforced layers with explicit ownership ([`docs/CRATE_MAP.md`](CRATE_MAP.md)): `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `POST /models/fit`, DFlash-2, and `MmprojCompatCache`, `lattice-harness` owns governed orchestration, and `lattice-host::gateway::spatial` serves all 12 `/api/spatial/*` routes. Every backend route and SSE event has a live Web Studio consumer, and every frontend request matches an OpenAPI-pinned backend contract. The Brain store retains `KG_DB_FORMAT_VERSION = 5` introduced in 16.1.0 and takes a verified copy before upgrading a 16.0.0 store. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Quote comparison and access boundaries

- In Web Studio and desktop, Tab to the sample import button and press Enter. Check each file's visibility and extraction receipt. Pending OCR and truncated text indicate gaps in evidence. Verify user-entered sources before relying on the exported calculation.
- Desktop reports startup failure if all ports from 4825 through 4834 are occupied. Copy the selected address from network settings.
- VS Code confirms destination changes and clears approvals on address or token changes. The browser extension previews capture content and checks permission for the chosen origin on each request.

## Surface Definitions

| Surface | Entry Point | Role |
| --- | --- | --- |
| Web `/app` | SPA served by the local host (`static/app`) | Primary surface — baseline for every capability |
| Desktop | Tauri shell (`src-tauri/`) | Shell wrapping the same SPA — structurally identical to Web |
| VS Code | `vscode-extension/` (`ltcai.*` commands) | Editor companion surface |
| JetBrains | `jetbrains-plugin/` | Reports the open file so that desktop control types only into a checked one. No loop moment of its own |
| Browser | `browser-extension/` | Capture + recall + pending-approval visibility (v9.9.7) |
| CLI | `ltcai` (`search`, `chat`, `ingest`, `models`, `index`, `backup`, `doctor`, `org`, `bundle`, `serve`, `mcp-stdio`, `stop`, `stream`) | Terminal surface over the same host API; no Python required off Apple Silicon |
| MCP | `POST /mcp` (Streamable HTTP) and `ltcai mcp-stdio` | Read-only tool surface for external agents: knowledge, workspace files, installed and taught task skills |

## Four Core Loop Moments

`✅` Supported · `◐` Partial · `—` Not offered (intentional) · `✖` Gap (backlog)

| Loop Moment | Web `/app` | Desktop | VS Code | Browser | CLI | MCP |
| --- | --- | --- | --- | --- | --- | --- |
| First Capture | ✅ Drag-and-drop, folder & web ingest, quality warnings, resumable folder jobs (v15.4.0) | ✅ (same as Web) | ✅ `sendToLattice` file/selection + `captureFolder` folder ingest (v10.4.0) | ✅ Page capture (focused purpose) | ✅ `ltcai ingest <path> [--workspace] [--private]` | — (intentional: external agents read; capture stays a user action) |
| First Recall | ✅ Hybrid search + grounding badge + source→chunk | ✅ (same) | ✅ `askCurrentFile` / `askBrain` — same `/chat` grounding badge | ✅ Popup Q&A + same grounding badge (v9.9.7) | ✅ `ltcai search` + `ltcai chat` (the `--json` output carries the server `grounding` verdict verbatim) | ✅ `knowledge_search`, `knowledge_tree` |
| First Artifact | ✅ `artifacts[]` cards, preview, Brain memory chip | ✅ (same) | ✅ `createFile` + `showArtifacts` cards (with repair/validation flags, v10.4.0) | — (intentional: browser never writes local files) | — (intentional: artifacts are reviewed in Web or the editor) | — (intentional: MCP native tools are read-only; writing stays behind Web, editor and agent approval) |
| First Protection (Approval) | ✅ Approval card + TTL countdown + restart persistence | ✅ (same) | ✅ List / Approve / Reject commands + token cache | ✅ Pending count badge (approve in Web, v9.9.7) | — (intentional: decisions need the signed token held by Web or the editor) | — (intentional: an external agent must never approve its own request) |

## Feature Detail × Surfaces

| Feature | Web `/app` | Desktop | VS Code | Browser | CLI | MCP |
| --- | --- | --- | --- | --- | --- | --- |
| Agent step timeline (v9.9.4) | ✅ Live SSE | ✅ | ✅ `runAgentLive` — same `agent_step` frames from `POST /agent` `stream:true` (v9.9.7) | — (intentional) | ✅ `ltcai chat --stream` prints the same SSE chunks | — (intentional: MCP calls are single tool results) |
| Plain-language run explanation (v9.9.6) | ✅ Message footer note | ✅ | ✅ `runAgent` output channel | — (intentional) | — (intentional: the CLI calls `/chat`; run explanations belong to `/agent` runs) | — (intentional) |
| Evidence → Action one-click (v9.9.6) | ✅ Answer evidence card | ✅ | ✅ `ltcai.evidenceActions` (v9.9.7) | — (intentional) | — (intentional: one-click needs a UI) | — (intentional) |
| Knowledge Garden 4 beds (v9.9.7) | ✅ Home panel | ✅ | — (intentional) | — (intentional) | — (intentional) | — (intentional) |
| Per-folder memory status (v9.9.7) | ✅ Capture card | ✅ | — (intentional) | — (intentional) | — (intentional: `ltcai index status` reports the shared indexing queue; per-folder detail lives in Web) | — (intentional) |
| Voice memo capture (v9.9.7) | ✅ `POST /api/capture/voice` | ✅ | — (intentional) | — (intentional) | — (intentional: no microphone in a terminal session) | — (intentional) |
| Approval resume (`/agent/resume`) | ✅ | ✅ | ✅ `ltcai.approveAgent` / `rejectAgent` | — (intentional) | — (intentional: signed token stays in Web or the editor) | — (intentional) |
| Pending approvals list (`GET /agent/approvals`, v9.9.4) | ✅ | ✅ | ✅ `ltcai.listApprovals` | ✅ count only | — (intentional) | — (intentional) |
| Watch status signal (v9.9.4) | ✅ Home card | ✅ | — (intentional) | — (intentional) | — (intentional: watch state is shown in Web; `ltcai index status` reports only the indexing queue) | — (intentional) |
| Review Center (proposal approve/reject) | ✅ | ✅ | ✅ `ltcai.reviewCenter` (honestly reports 409 conflicts) | — (intentional: approve in Web or the editor) | — (intentional) | — (intentional) |
| Teach by example: task rules (v15.4.0) | ✅ `/api/brain/task-specs/*` | ✅ | — (intentional: rules are taught in Web) | — (intentional) | — (intentional) | ✅ active task rules are listed and callable as `skill.*` tools |
| Demo corpus First Value Loop | ✅ | ✅ | — (intentional) | — (intentional) | — (intentional) | — (intentional) |
| Model load / recommendation & Local Models Hub | ✅ Auto-discovery (managed/HF/LM Studio/Ollama/custom/opt-in `~/Downloads`), in-place load-by-path, multi-model residency & per-model memory shares (v16.2.0) | ✅ | ✅ `loadModel` + hardware-based recommendation & rationale (v10.4.0) | — (intentional) | ✅ `ltcai models list/load/unload` (budget-driven residency, serialized transitions, clean server stop & Ollama `keep_alive: 0`) | — (intentional) |
| Backup and verify | ✅ Settings | ✅ | — (intentional) | — (intentional) | ✅ `ltcai backup create` / `verify` (archives carry durable-workflow and harness-memory databases, v15.4.0) | — (intentional) |
| Data lock, security keys, encrypted backups, workspace erasure, sharing with parts hidden | ✅ Settings (`/api/vault/*`, `/api/knowledge-graph/redacted/*`) | ✅ except security keys, which need a browser at the `localhost` address | — (intentional: keys and erasure are decided in Web) | — (intentional) | — (intentional: `ltcai doctor` and `ltcai backup` open an encrypted folder with the key of the device; the recovery code is never typed in a terminal) | — (intentional: an external agent must never hold keys or erase data) |
| Code editing assistant (edit/explain/refactor/tests) | — (intentional) | — (intentional) | ✅ | — (intentional) | — (intentional) | — (intentional: MCP exposes read-only `list_dir`, `read_file`, `workspace_tree`, `grep`, `git_status`; edits go through reviewed proposals) |

## Rules

1. **The API contract is the source of truth.** Every surface consumes the same
   host API. Never invent surface-specific private APIs.
2. **`◐` and `✖` exist only when documented.** Whenever a new feature lands in
   Web, update this matrix and mark every other surface explicitly as
   `— (intentional)` or `✖ (gap)`.
3. **`✖` gaps are candidates for Honest Limitations in release notes.** After
   v9.9.7 no `✖` remains in the table, and after v10.4.0 no `◐` remains.
   - Every remaining `—` is an intentional **design boundary**, with its
     rationale stated inline. For example, the browser extension does not write
     local files so it has no artifact generation, and approval *decisions*
     require signed tokens so only Web and the editor decide them.
   - When introducing a new boundary, record *why* it is excluded here. An
     unexplained `—` is a gap, not a boundary.
4. Review this table on every release (during the docs step of the release
   checklist).

## Approval Notes

- **Tokens are never re-issued by `GET /agent/approvals`** (security). Web
  retains the pause-response token client-side, and VS Code likewise keeps the
  pause-response token in the extension session cache. If it is not in cache,
  the UI prompts the user to paste it or switch to the Web UI.
- The CLI and MCP never receive approval tokens, so neither can resume a paused
  run or approve a proposal.

## VS Code Recall & Review Notes (v9.9.6)

- **Recall badge**: `askCurrentFile` and `askBrain` read the exact `grounding`
  verdict from `POST /chat` just like Web. If the verdict is missing, they
  never promote it to "grounded" and instead report `unknown`
  (`vscode-extension/surface.ts::groundingBadge`).
- **Review Center**: `ltcai.reviewCenter` uses the same `/api/proposals`
  surface as Web. Approval applies the exact reviewed diff, and a `409` (file
  changed since staging) honestly tells the user that nothing was written.
- **Step summary**: `ltcai.runAgent` summarizes `steps`, `created_files`, and
  `explanation` in the output channel after completion; `ltcai.runAgentLive`
  shows the same `agent_step` frames live.
- Parsing contracts are pinned verbatim against host payload shapes in
  `tests/vscode-extension.test.cjs`.

## How Earlier Gaps Were Closed

- **VS Code live steps** (v9.9.7): `POST /agent` gained `stream: true`,
  emitting the same `agent_step` frames Web receives over the chat path, with a
  terminal payload identical to the JSON response.
- **VS Code evidence → action** (v9.9.7): The extension remembers
  `grounding.cited` from recall responses and sends it to
  `/api/evidence/actions`.
- **Browser extension** (v9.9.7): Extended beyond capture-only to support
  `/chat` questions and pending `agent/approvals` counts. **It never computes
  verdicts locally.**
- **VS Code folder ingest, artifact cards and model recommendation** (v10.4.0):
  rendering gaps, not contract gaps. The extension uses the same
  `POST /api/ingestion/folder`, reads `artifacts[]` verbatim (never promoting a
  server `valid=false` verdict), and shows `zero_config.recommend` rationale
  only when a scan exists.
- **MCP taught task skills** (v15.4.0): `tools/list` and `tools/call` on both
  `POST /mcp` and `ltcai mcp-stdio` include active task rules projected to
  `data_dir/task_skills`. Installed skills win on a name collision, so a taught
  rule can never shadow an installed tool.

## Retired Surfaces

- **Telegram bot**: retired with the Python bot adapter. The host keeps
  `LATTICEAI_ENABLE_TELEGRAM` only as an explicit off-by-default flag reported
  by the admin readiness check; a token alone never starts a bot.

Contract tests: `tests/vscode-extension.test.cjs`,
`tests/browser-extension.test.cjs`, `rust/lattice-host/tests/cli_subcommands.rs`,
and `rust/lattice-platform-agent/tests/mcp_streamable.rs`. Every test asserts exact
host payload shapes and verifies that clients never recompute server verdicts.

### Folder watch controls

Capture shows Pause and Resume for connected folder watches. Pausing stops new background work for that source and lets scheduled work finish. Resuming scans for changes made while paused. The indexing dashboard reports the desired state and whether the watcher is available.
