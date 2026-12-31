[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./TRUST_MODEL.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/TRUST_MODEL.md)

# Lattice AI Trust Model

Current release: **16.2.0 — Trusted Local Workspace**.

Lattice AI is local-first, explicit about external communication, and honest
when a capability is unavailable.

## Decisions at the point of use

A chat request can ask for stricter network limits. Saved local-only policy also applies to direct `/agent/llm` and `/worker/llm/stream` requests. Grounded JSON and streamed turns check numerical claims before publication. Suppressed text cannot populate the answer cache. The public health response omits the registry owner.

The npm launcher accepts explicit process settings and ignores a project's `.env`. A watched path must remain inside its root and pass exclusions and size checks again at delivery. A native pack's time limit includes writes to its input pipe, even during cancellation.

## Local By Default

By default, Lattice AI binds the API to `127.0.0.1`, stores Brain data under the
local data directory, and does not send prompts, documents, graph content, or
archives to Lattice-owned servers.

Local data can include:

- profile and session metadata;
- conversations, memories, decisions, and workflow history;
- Knowledge Graph nodes, edges, provenance, and indexes;
- uploaded document blobs and extracted text;
- audit and admin operation logs;
- backups and encrypted `.latticebrain` archives.

## Explicit External Paths

External communication requires configuration plus a user/admin action:

- cloud model calls after credentials resolve (OS keychain via
  `POST/DELETE /api/cloud/config` / `cloud_provider.json` / env key / locally
  OAuth-authenticated `agy` or `grok`) and the escalation policy — or an
  explicit `/cloud` prefix — uses them. Every such turn writes a shape-only
  egress audit (provider / model / reason, never content) and stages extracted
  knowledge as a Review Center proposal;
- cloud API keys saved through `POST /api/cloud/config` go to the OS keychain
  and are read back before `cloud_provider.json` switches to the new reference.
  Where the keychain is unavailable or refuses the write, the key is stored in
  the config file only when the request sets `allow_file_fallback`, and the
  file must verify as owner-only `0600` on Unix. A save that changes the
  provider or endpoint must supply a new key. Saves are serialized. Old
  keychain entries that cannot be deleted stay listed for retry, and
  `GET /api/cloud/status` reports `key_storage` (location, keychain
  availability, file permissions, cleanup state) without any secret;
- model downloads from registries after install consent;
- package installs from `/setup/install` (brew / pip / uv) — only for an item
  the request names that the **server-derived** allowlist also contains, with
  the command taken from the server's own plan rather than from the request;
  the default path remains manual;
- Telegram bridge — removed in 11.6.0 with the platform code that became
  the AI worker; nothing replaces it;
- Brain Network peer actions after pairing;
- Docker/Postgres setup after opt-in scale configuration;
- update checks only when enabled;
- marketplace or remote registry refreshes only when invoked;
- opt-in CRAG web search fallback (`allow_web_fallback: true`) offered only on abstention (`GroundingVerdict.should_abstain`), with local file paths, fenced code blocks, and API/Bearer/JWT secrets masked before search, disabled when `policy_locked`, untrusted web snippets sanitized with `sanitize_untrusted_web_text` before optional warm local-model `[web-N]` synthesis (10 s timeout, silent list fallback), and every result tagged `source: "web"` and `memory_isolated: true` so it never enters local Brain memory or subsequent turn history;
- opt-in Anthropic Resumable Messages Beta (`anthropic-beta: resumption-2026-10-08`), OFF by default and OFF for normal chat, enabled only when both `ResumptionConfig.enabled` and `long_running_task` are true, bounded by `max_resumes`, `max_cumulative_tokens`, and optional `max_cumulative_cost_usd` with 1-hour prompt cache TTL and `tracing` + `ResumptionMetadata` audit visibility;
- read-only local model auto-discovery across managed, Hugging Face, LM Studio, Ollama `/api/tags`, and user-configured watch folders (`local_model_discovery.json` / `LATTICEAI_MODEL_DIRS`), with `~/Downloads` strictly opt-in and never scanned on startup (preventing unsolicited macOS TCC prompts) and every external model path canonicalized read-only across the MLX worker and Seatbelt/bubblewrap sandboxes.

Token presence alone must not start external communication.

For a [directly loaded external model](HYBRID_CLOUD_KG_STREAMING.md), local-only
mode blocks chat before generation. If cloud access is enabled, the request
can include the user's question, supplied context and approved evidence.
The host checks each retrieved record and its sources against the export
policy. A missing policy file uses the defaults. An unreadable or malformed
policy blocks the request.

An Ollama server on localhost can delegate a request to the cloud.
LatticeAI checks the selected model in `/api/tags`. Cloud tags such as
`gemma4:cloud` and names ending in `-cloud`, remote hosts or models,
and uncertain results count as external. A previously local model must
still pass the check before generation. Reload it if its entry changes.
LatticeAI sets `OLLAMA_NO_CLOUD=1` when starting its own Ollama server.
It leaves independently started servers alone.

In `local_only` mode the agent refuses an external planning, execution
or review model with HTTP 403 before a run starts or resumes. On
`/agent/resume`, each supplied `executing_model` or `reviewing_model`
replaces the corresponding choice for this attempt. Omitted fields keep
their saved values. A stage with no model selected uses the current model.
If the policy blocks a change, no model runs and you can retry with the
same approval token until it expires.

Resuming and cancelling share a single approval. If both requests pass
their checks, only the one that removes the pending approval can proceed.
A competing request or a later replay returns HTTP 404 without running
the plan or calling the model. If the server cannot remove the approval
because of a storage error, it returns HTTP 500 and stops. If the
connection drops after execution starts, check the run history before
starting a new plan.

The host resolves the policy for the verified user and workspace, then
checks the model again at generation.
With a separate worker, the host first checks `external_models` in the
worker's `GET /models` response. The worker also enforces `local_only`
when it receives the generation request.
A request can require local execution but cannot enable cloud access
against the saved policy. If you allow cloud models, the selected model
can receive the task and tool outputs, including document text.

Screen questions always require an on-device model. If an external model
takes over the selected ID during capture, the host refuses to send it
the screen text.

Concept and relationship extraction uses the current model when it runs
on this device and the extraction worker is connected. The worker checks the
current model again before each generation and passes its ID explicitly.
Without a local model or worker, ingestion uses built-in rules. This also
applies when cloud chat is enabled. Packs that request text generation need
a local model.

Optional profile refinement uses the local model ID reported by
`GET /worker/sysinfo`. The worker rejects a local-only stream request with
HTTP 503 if that ID no longer matches the current on-device model. When
refinement is unavailable, the profile keeps its rule-based results.

The host answers these questions itself when it has a model. The shipped
Python worker only runs MLX models. By default the host uses built-in rules
for extraction from chats and documents even when a model is loaded, because
each text would need several generations. Set `LATTICEAI_LLM_EXTRACTION=true`
to use the loaded on-device model.

`POST /tools/clear_history` and `DELETE /history` delete the saved messages
of the person who asks and record it in the audit log. `keep_last` keeps the
newest messages, at most 20. `removed` is the number of deleted messages, and
`kept` counts all messages still stored, including those of other people.
Audit records and knowledge learned from chats stay.

Every change that cannot be read or saved returns HTTP 500 and leaves the
earlier state in place. This includes accounts, invitations, permission
requests, hooks, agents, MCP servers, workspace snapshots, project sessions
and folder watches, as well as paired devices, permission mode, feature
switches, VPC and SSO settings. After a
failed `DELETE /network/peers/{peer_id}`, treat the device as paired.
Restore access to the store, check `GET /network/peers` and retry removal
if the device is still listed.

Authenticated history, Knowledge Graph reads, and Tool API calls must also stay
inside the caller's user/workspace scope. Direct HTTP/MCP tool routes check
the tool policy before hooks or handlers execute.

## Consent And Honesty Gates

Lattice AI should fail closed or show an unavailable state for:

- no model loaded;
- local model not installed or not loaded;
- missing cloud key;
- deterministic/model-free preview;
- dry-run versus real execution;
- no graph/context evidence available;
- unavailable external integration;
- unknown or unreadable Knowledge Graph workspace scope;
- Telegram inbound (the bridge was removed in 11.6.0; nothing replaces it);
- wrong archive passphrase;
- archive tampering, unsupported archive versions, or path traversal;
- a hash-fallback embedder standing in for a real one — it is labelled
  `fallback`, never presented as semantic recall;
- an opted-in approximate vector index that cannot answer — the search falls
  back to the exact scan and carries the reason rather than returning a
  shorter list;
- a model that cannot produce a tool call — the run is guided through numbered
  choices under the same gates, and an unverifiable result is still
  `NEEDS_REVIEW`;
- deleting knowledge — a vanished file is reported and only a confirmed prune
  removes its subtree.

## Product Boundary

Normal Brain use is conversation, memory, topics, relationships, model state,
source capture, and Knowledge Graph exploration. Admin Console is for users,
roles, audit logs, security events, retention, and operations. Admin visibility
does not mean secrets should appear in clear text.

## Known Limits

- Local files are only as protected as the user's machine, OS account, backups,
  and disk encryption.
- Cloud model prompts follow the selected provider's policy once the user
  explicitly chooses that provider (or the `auto`/`always` escalation
  policy does, behind `cloud_allowed`). The `api_key` path is
  probed with `GET /models` (no billed completion); live OAuth used `cli_oauth` at
  zero billing. Extracted cloud knowledge is proposal-first.
- A local admin can inspect local files and process memory outside Lattice AI.
- Marketplace and model registries are third-party services when explicitly
  contacted.
