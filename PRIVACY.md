[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./PRIVACY.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/PRIVACY.md)

# Privacy

Current release: **16.2.0 — Trusted Local Workspace**.

Lattice AI is local-first. It does not send your prompts, files, graph, spatial bookmarks, 3D exports, or Brain
archive to Lattice-owned servers by default. Some user-chosen features can
contact third parties, and those paths are listed below.

## 16.2.0 implementation boundaries

Lattice AI 16.2.0 focuses on a low-maintenance local model runtime experience: read-only local model auto-discovery (managed store, Hugging Face cache, LM Studio, Ollama `/api/tags`, deduplicated custom folders, and strictly opt-in `~/Downloads` that is never scanned on startup to avoid unsolicited macOS TCC prompts), budget-driven multi-model residency with LRU eviction, canonical read-only external model allowlists across the MLX worker and OS sandboxes, and strictly opt-in Anthropic Resumable Messages Beta (`resumption-2026-10-08`, OFF by default and OFF for normal chat). The Brain store remains at format 5. Back up the complete data directory before upgrading.

The Rust workspace contains 41 crates with explicit ownership ([`docs/CRATE_MAP.md`](docs/CRATE_MAP.md)): `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `POST /models/fit` (strictly read-only, zero downloads), and DFlash-2 speculative decoding, and `lattice-harness` owns governed orchestration. Spatial bookmarks (`spatial_bookmarks`), export metadata (`spatial_export_jobs`), and generated `.glb`/`.blend` artifacts remain strictly local to your data directory; opt-in Blender 5.3.1 runs with `--offline-mode` inside a network-denied OS sandbox. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## What Is Stored Locally

Default local Brain data lives under `~/.ltcai` unless `LATTICEAI_DATA_DIR` is
configured. Additional user-owned mirrors or legacy vault data may live under
`~/.ltcai-brain` or a configured path.

Stored local data can include:

- local profile and session metadata;
- conversations, memories, decisions, and workflow history;
- Knowledge Graph nodes, edges, provenance, and search indexes;
- uploaded document blobs and extracted text;
- audit logs and admin operation events;
- backups and encrypted `.latticebrain` archives;
- model/runtime status metadata and optional local model discovery settings (`local_model_discovery.json` storing user-selected custom watch folders and the off-by-default `include_downloads` preference).

## Multi-User Visibility

When authentication is required, graph nodes derived from conversations (chats,
messages, AI responses, and items extracted from them) are readable only by the
user who owns them. Uploaded files and notes default to `workspace` visibility,
and can be marked `visibility: "private"` at upload or ingest time (`x-lattice-visibility: private` / UI selector) so they remain visible only to their owner across search, vectors, graph neighbors, file listings, exports, and admin file inspectors. Administrator full backups (`export`) still contain workspace backup snapshots. Garden notes (`POST /garden`) carry no owner and cannot be marked private.

## What Can Leave The Machine

Nothing leaves the machine solely because a token exists. External communication
requires explicit configuration and user/admin action.

External paths include:

- **Cloud models**: prompts/context are sent to the selected provider only when
  a cloud path is configured and the escalation policy (or an explicit
  `/cloud` prefix) uses it. Default is local. Sensitive/private nodes and secret
  files are filtered, PII and secret-like strings are redacted before egress
  (`lattice-base::redact`), and every cloud turn writes a shape-only egress
  audit (provider / model / reason, never content).
  Knowledge extracted from a cloud answer is staged as a Review Center
  `kg_cloud_expansion` proposal — it is not written to the graph until a
  person approves it (`auto_commit` default off). Two credential modes:
  `api_key` (OpenAI-compatible; configurable from the Web Studio via
  `POST/DELETE /api/cloud/config`, stored in the OS keychain when available
  with `0600` atomic fallback; `GET /models` probe, no billed completion) and
  `cli_oauth` (locally OAuth-authenticated `agy` / `grok`).
- **Model downloads**: model identifiers and download requests go to model
  registries such as Hugging Face or Ollama registries after user consent.
- **Telegram**: removed in 11.6.0. The bridge lived in the platform code that
  became the AI worker, so no message leaves the machine over Telegram any more
  and `LATTICEAI_TELEGRAM_*` is no longer read. Nothing replaces it.
- **Brain Network**: peer exchange requires explicit pairing and network
  action.
- **PostgreSQL/Docker**: scale-mode setup uses configured local/network
  services after opt-in.
- **Update checks**: disabled unless explicitly enabled.
- **Marketplace/registry refreshes**: contact remote registries only when the
  user/admin invokes the path.
- **Setup package installs (12.0.0)**: `/setup/install` may run `brew`, `pip`
  or `uv`, which contact the corresponding package registries. It does so only
  for an item the request explicitly names *and* the server-derived allowlist
  contains — the command comes from the plan the server produced, never from
  the request — and the default path is still manual. Nothing is installed
  because a page was opened.

## .latticebrain Archives

`.latticebrain` archives are portable encrypted Brain bundles. They may contain
graph data, conversations, provenance, blob references or blobs, metadata, and
integrity hashes. Without the passphrase, archive metadata may still reveal
non-content facts such as archive version, creation time, size, and manifest
structure. Wrong passphrases, tampering, unsupported versions, and path
traversal fail closed.

## Screenshots And Logs

Release screenshots are generated from local mock/demo data. Secret-like values
are centrally redacted before logs, audit events, security exports, frontend
previews, and hook packets. Admins can see operational logs, but hard secrets
should not appear in clear text. Lists of waiting permission requests
contain a short token hint, never the approval token itself.

## User Control

You can back up, export, inspect, verify, and move your Brain. Package
publishing and public deployments are owner-run; local use remains the default.

Deleting is yours too, and it is never automatic. A file that disappears from
an indexed folder is *reported*, not removed: its memory stays until you run
the folder-prune flow, which shows what it would remove before it removes
anything and only acts with an explicit confirmation. No cleanup path touches
files on your disk. Since 12.0.0 a restore takes effect immediately in the
running process, so the Brain you restored is the Brain the next question
reads — no restart, and no window in which an old copy answers.
