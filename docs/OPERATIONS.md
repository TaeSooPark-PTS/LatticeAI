[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./OPERATIONS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/OPERATIONS.md)

# Lattice AI — Operations Guide (v16.2.0)

> **Status: canonical** — kept in sync with the current release. Storage layout
> below reflects the SQLite live Brain store and workspace scoping, not the
> earlier Markdown-per-node graph.

## 1. Data File Locations

| File / Directory | Purpose |
|------------------|---------|
| `~/.ltcai/users.json` | User accounts (scrypt password hashes) |
| `~/.ltcai/knowledge_graph.sqlite` | Live Brain store — Knowledge Graph nodes/edges/chunks, conversation history, and provenance (`workspace_id`-scoped) |
| `~/.ltcai/knowledge_graph_blobs/` | Uploaded originals / blob storage |
| `~/.ltcai/cag.sqlite` | Answers that may be reused for an unchanged question; safe to delete while the host is stopped |
| `~/.ltcai/backups/pre-upgrade/` | Verified copies of the Brain store taken before an upgrade (newest three) |
| `~/.ltcai/vault/` | Wrapped keys of an encrypted data folder and the settings of its backups; copy it together with the folder |
| `~/.ltcai/capsules/` | Encrypted backups, when no other folder is chosen |
| `~/.ltcai/audit.json` | Audit log (agent executions, user changes, etc.) |
| `~/.ltcai/chat_history.json` | Legacy conversation history — imported once idempotently into SQLite on first boot, then unused |
| `~/ltcai-agent/` | Default base path for agent workspaces — isolated per user/tenant/workspace on the server via `IsolatedRootSpec` when authenticated |
| `~/.ltcai/agent_runs/` | Pending-approval agent runs (survive restarts; approval tokens stored hashed only) |
| `~/.ltcai/project_sessions/` | Project sessions (v9.9.6) — files created by a project, remaining tasks, and last verification outcome |
| `~/.ltcai/local_model_discovery.json` | Persisted Local Models Hub discovery settings (`custom_dirs` and off-by-default `include_downloads`; complements `LATTICEAI_MODEL_DIRS`, `LATTICEAI_ALLOW_DOWNLOADS_MODELS`, and `LATTICEAI_MAX_LOCAL_MODELS`) |

## 2. Backup and Restore

### 2.1 Full Backup
```bash
tar -czf ltcai-backup-$(date +%Y%m%d).tar.gz ~/.ltcai ~/ltcai-agent
```

### 2.2 Restore
```bash
tar -xzf ltcai-backup-YYYYMMDD.tar.gz -C ~
```

In-app backups (`.latticebrain` / `VACUUM INTO` snapshots) provide an encrypted,
integrity-verified portability path (**RFC 7914 scrypt or X25519 + HKDF-SHA256
+ SHA256-CTR/HMAC-SHA256**, supporting `export`, `inspect`, `verify`, `restore`
dry-run/`confirm`, and `import`), and **since v12.0.0 take effect immediately —
no restart is required after restore.** The store tracks a generation epoch: a
restore increments the epoch, pooled connections opened under the previous
generation are detected as stale on their next checkout and closed, and the
next read immediately sees the restored bytes.

If the app or the computer stops in the middle of a restore, the next start
undoes it before anything reads the data folder: the databases, sidecar files
and attachments return to the state before the restore. Run the restore again
afterwards. If the undo itself fails, the host does not start and names the
reason, so that no half-restored data is used. Free disk space or restore
access to the data folder, then start again.

Transient WAL/SHM sidecar files created alongside the live SQLite DB
(`*.db-wal`, `*.db-shm`) and `/scratchpad/` verification outputs are excluded
via `.gitignore` so they are never committed to the repository.

Deleted-file pruning and single-node deletion share the same unified path:
`POST /api/ingestion/folder/prune` returns a dry-run when called without
`confirm`, and removes the subtree through `delete_document_tree` once
confirmed. Single-node `GraphWriter::delete_node` likewise uses
`delete_node_subgraph` to clean up bidirectional edges (including `PART_OF`),
chunks, vectors, orphan `Source` nodes, BM25 statistics, and provenance.
Neither path ever deletes original files on disk.

### 2.3 Reset Conversation History Only
```bash
rm ~/.ltcai/history.json
```

### 2.4 Audit Log Retention (90-Day Example)
```bash
# Add to crontab -e
0 2 * * * find ~/.ltcai -name "audit*.json" -mtime +90 -delete
```

## 3. Log Management

Server logs are emitted to stdout/stderr. Under systemd, journald captures them
automatically.

### 3.1 Viewing Logs
```bash
# Under systemd
journalctl -u ltcai -f

# When running directly, redirect to a file
ltcai serve > /var/log/ltcai.log 2>&1
```

### 3.2 Log Rotation
Example `logrotate` config (`/etc/logrotate.d/ltcai`):
```
/var/log/ltcai.log {
    daily
    rotate 30
    compress
    missingok
    notifempty
}
```

## 4. Audit Log Event Types

| `event_type` | Trigger |
|--------------|---------|
| `login` | Login success or failure |
| `user_update` | Administrator updated a user |
| `user_delete` | Administrator deleted a user |
| `history_delete` | Conversation history deleted |
| `agent_exec` | Agent executed a medium/high-risk tool |
| `agent_blocked` | Agent attempted to write to a system path and was blocked |
| `model_load` | Model loaded |
| `model_switch` | Model switched |
| `device_sync_changed` | Administrator changed paired devices, shares or relays |
| `device_work` | Another device did indexing work, with its receipt |

### 4.1 Inspecting Audit Logs
```bash
python3 -c "
import json, os
events = json.load(open(os.path.expanduser('~/.ltcai/audit.json')))
for e in events[-20:]:
    print(e['timestamp'], e['event_type'], e.get('user_email', ''))
"
```

## 5. User Management

### 5.1 Creating the First User (Admin)
On first launch, register via `/register` or the web UI. The first registered
user automatically receives the `admin` role.

### 5.2 Listing Users (Admin Only)
```
GET /admin/users
Cookie: session_id=<admin-session>
```

### 5.3 Password Policy
- Minimum 8 characters
- Stored as an scrypt hash
- Plaintext is never persisted

## 6. Upgrade & Migration

### 6.1 Upgrading the npm Package
```bash
npm install -g ltcai@latest
```

### 6.2 Upgrading the PyPI Package
```bash
pip install --upgrade ltcai
```

### 6.3 Data Migration Notes
- `users.json` schema updates: the server automatically backfills missing
  fields with safe defaults.
- Conversation history: stored in the live SQLite store. Legacy
  `chat_history.json` is imported idempotently once on first startup and is not
  used afterward.
- `knowledge_graph.sqlite` Knowledge Graph: SQLite schema migrations run at
  startup and are guarded by read-compatibility, rollback, and equivalence
  tests.

### 6.4 Upgrading to 14.2.0
- A changed embedder reports `reindex_required`.
- The `auto` embedding provider and the `ltcai[rag]` extra introduced in 14.2.0
  have since been removed; see 6.5 for the current model setup.
- Existing documents are re-embedded once on their next sync. No destructive
  migration runs.
- All new retrieval settings are listed in the
  [14.2.0 release notes](releases/RELEASE_NOTES_v14.2.0.md#environment-variables).

### 6.5 Native ONNX Search and Reranking (15.1.0)
- torch, torchvision, sentence-transformers, and transformers are no longer
  installed or used, and the `rag` pip extra is gone. Text embedding and
  cross-encoder reranking run natively in `lattice-host` through ONNX Runtime.
- Install the models once with `POST /harness/models/setup`. They are stored
  under `<data dir>/models` and are never downloaded at query time.
- `LATTICEAI_HARNESS_EMBEDDING=native|http|off` selects the embedding path and
  `LATTICEAI_ONNX_PROVIDER=auto|cpu` the ONNX execution provider. An explicit
  `LATTICEAI_EMBEDDING_PROVIDER=hash|ollama|openai` still works natively.
- Removed settings: `LATTICEAI_RERANKER`, `LATTICEAI_RERANKER_MODEL`,
  `LATTICEAI_EMBEDDING_CUSTOM_TARGET`, and the `auto`, `huggingface`, `mlx`, and
  `custom` values of `LATTICEAI_EMBEDDING_PROVIDER`.
- Native vector index ids are `onnx:<name>:<dim>`. Vectors written by another
  model are reported stale (`needs_reindex`) and are never mixed; re-index after
  switching models.
- With no model installed, search uses BM25/keyword only and reports
  `unavailable` (rerank reason `rerank_unavailable`, query embedding
  `query_embed_unavailable`).
- Image search runs natively. Install a `vision` model (image encoder
  `model.onnx`, text encoder `text_model.onnx`, `tokenizer.json`, plus an
  `image` block with `size`, `resize` = `shortest_edge_crop` (CLIP) or `squash`
  (SigLIP), `mean`, `std`) with `POST /harness/models/setup`; every file is
  SHA-256 verified on setup and on load. Then use `POST /harness/images/index`
  (base64 images, at most 16 per request, 20 MiB each),
  `POST /harness/images/search` (`query` text or `image`), and
  `POST /harness/images/remove`; `GET /harness/images/status` reports the model
  and index size. Without a vision model these routes answer
  `503 vision_model_unavailable` and nothing is downloaded.
- Native ONNX image captioning and text-to-image generation are supported in
  15.2.0: install curated `caption` or `image_gen` models via
  `POST /harness/models/setup` (with live progress at
  `GET /harness/models/setup/progress` and cancellation at
  `POST /harness/models/setup/cancel`; discover curated models at
  `GET /harness/models/recommended` and modality readiness at
  `GET /harness/modalities`). Use `POST /harness/images/caption` and
  `POST /harness/images/generate` (status at `/status`). Missing models return
  structured `ActionableError` payloads (`caption_model_unavailable`,
  `image_gen_model_unavailable`) with recommended models and never download at
  query time; every installed file is SHA-256 verified.
- The Python worker no longer serves `POST /worker/embed`, `POST /worker/rerank`,
  or `GET /api/embeddings/status`; the latter is served natively by
  `lattice-retrieval`. The worker allowlist has 6 routes: `GET /health`,
  `GET /mlx/sysinfo` and `POST /mlx/{load,unload,generate,stream}`.

### 6.6 Code Sandbox Prerequisites (15.3.1)
- Every `sandbox_exec` run goes through the harness, which refuses runs the
  platform backend cannot isolate (`sandbox_denied`). Check
  `GET /harness/status` → `sandbox.ready` and `sandbox.unmet` after upgrading.
- Linux: install `bubblewrap` so that `bwrap` exists at `/usr/bin/bwrap`,
  `/bin/bwrap`, or `/usr/local/bin/bwrap`, and allow unprivileged user
  namespaces. On Ubuntu 24.04 or later, AppArmor may block them
  (`kernel.apparmor_restrict_unprivileged_userns`). If `bwrap` cannot create
  the sandbox, the run fails; it never falls back to unsandboxed execution. A
  seccomp-bpf filter is always applied.
- Windows: each run creates and later deletes an AppContainer profile named
  `lattice.sandbox.<run id>` and temporarily grants that container access to
  the workspace roots. The program must be readable by
  `ALL APPLICATION PACKAGES` or must sit inside a workspace root.
- `NetworkPolicy::Allowlist` is refused on Linux and Windows because neither
  backend can enforce host allowlists.
- Details: [Code Sandbox](SANDBOX.md).

### 6.7 Upgrading to 15.4.0
- Schema changes are additive: `task_specs`, `task_spec_revisions`,
  `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`,
  and the `ingestion_jobs` columns `plan_json`, `cursor`, and `cursor_path` are
  created on first use. No existing row is rewritten.
- Folder imports now checkpoint every 16 files. After a crash or restart,
  call `POST /api/ingestion/jobs/{job_id}/resume` to continue from the last
  completed path.
  Jobs created before 15.4.0 report `not_resumable`.
- `.latticebrain` backups include `durable_workflows.sqlite` and
  `harness_memory.sqlite`. A replace restore saves the live copies under
  `<data dir>/sidecar_backups/<name>.pre-restore-<stamp>` before swapping them
  in. Remove old snapshots there manually when you no longer need them.
- `ltcai` creates the Python MLX environment only on Apple Silicon with
  `LATTICEAI_ENABLE_MLX=1`. On other machines it sets
  `LATTICEAI_WORKER_MODE=disabled` unless you pinned a worker yourself.
- Unloading the last llama.cpp or vLLM model now stops the server process the
  host started; the next load starts it again.
- Harness memory promotions wait in the review queue. Pending items do not
  change recall until they are approved.

### 6.8 Harness Default and Model Engine Settings

- The harness now starts by default. Set `LATTICEAI_LEGACY_INFERENCE=1` or
  `LATTICEAI_HARNESS=0` to turn it off; the switch is kept for one release.
  While it is on, `/agent/llm` and document extraction pass through the
  inference gateway, which retries once with adjusted sampling when it detects
  a repetition loop.
- `/host/metrics` reports `lattice_inference_calls_total{surface, path}` for
  the native runtime (`surface="runtime"`) and chat (`surface="chat"`). With
  the harness on, every call lands on `path="gateway"`; a non-zero
  `path="direct"` means the harness is off or a call bypassed the gateway.
  Image questions to MLX models and cloud providers signed in through a CLI
  (`cli_oauth`) are included.
- `/host/metrics` also reports `lattice_tasks_live{name}` and
  `lattice_tasks_started_total{name}` for background work started through
  `lattice-base::resource::tasks` (for example `chat.answer`, `ingest.watch`,
  `harness.run`, `sandbox.io`). A `live` value that keeps growing points at
  work that never finishes. Threads appear as `lattice-<name>` in profilers
  and crash reports.
- Every HTTP response except `/host/health`, `/host/metrics` and static shell
  assets carries `x-lattice-run-id`, the id of the request's `ExecContext`.
  Quote it when you report a problem. `/host/metrics` reports
  `lattice_http_exec_contexts_total{scope="created"|"exempt"|"cancelled"}` and
  `lattice_http_exec_contexts_live`. `cancelled` counts responses the client
  dropped before their last frame; the chat turn under such a request stops
  generating. A client can send `x-lattice-priority: agent` or `background`
  to lower its request's priority, but no header can raise it.
- On first start the host copies `agent_profile_probe.json` and
  `backend_profile_probe.json` into `capability_store.json` in the data
  directory. The old files stay readable.
- llama.cpp launches use a free loopback port and a per-run API key. Remove
  any firewall rule or proxy that depended on port 8080. A pinned engine build
  goes in `LATTICEAI_ENGINE_DIR` (default `<data dir>/engines`), and
  `LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS` raises the 600-second load limit.
- `LATTICEAI_MLX_PROMPT_CACHE_BYTES` sets the MLX prompt-cache budget (`0`
  turns it off). `LATTICEAI_MLX_WIRED_LIMIT_BYTES`,
  `LATTICEAI_MLX_MEMORY_LIMIT_BYTES`, and `LATTICEAI_MLX_CACHE_LIMIT_BYTES`
  set MLX memory limits.
- Chat requests keep the system prompt fixed and send earlier turns as
  messages, with retrieved sources in the latest user turn. Set
  `LATTICEAI_LEGACY_CHAT_LAYOUT=1` to put recent conversation and sources
  back in the system prompt; the switch is kept for one release.
- Agent execute steps send earlier steps as assistant and user messages
  behind a fixed system message and fold old steps into a summary at 75% of
  `LATTICEAI_AGENT_CONTEXT_CHARS` (default 24,000). Set
  `LATTICEAI_LEGACY_AGENT_LAYOUT=1` to send the previous single sliding
  context; the switch is kept for one release. Set `LATTICEAI_AGENT_REPLAY_SENT_TURNS=1` to try retaining the prior user instruction and clean replies within the transcript budget for the duration of the run. The legacy switch takes precedence.

### 6.9 Brain Store Format 5 and Repair

- The first start copies the Brain store, verifies the copy, and only then
  upgrades it. Without room for the copy the host refuses to open the store.
  Keep free space of at least the size of `knowledge_graph.sqlite`.
- `ltcai doctor --backups` lists the copies. With the host stopped,
  `ltcai doctor --restore-upgrade latest` puts the newest one back.
- `ltcai doctor --repair` lists damaged indexes and changes nothing. With
  `--apply` it copies the store aside and rebuilds them from the records. It
  never edits records and refuses to run while the host is up.
- `LATTICEAI_ANSWER_CACHE=0` turns off the reuse of answers. Reuse is limited
  to the same person, workspace, permissions, model and context, for at most
  seven days. A question in other words counts as the same only when the two
  differ in polite endings, particles and fillers, never in a name, a number, a
  negation or a condition. Requests for new writing are always answered anew.
  An answer ends when a record that was in its prompt is changed, deleted or
  no longer readable. Questions about stored records are reused as long as
  those records stay the same. A general question is reused only when the search
  finds exactly the same knowledge again. Earlier chats that only repeat the
  question or its answer are left out of that search.
- Plain HTTP to Internet hosts is refused for model providers, MCP servers,
  and the worker. Use HTTPS; loopback and private-network addresses still work
  where the setting allows them.
- Administrative and agent actions wait for their audit record. When the audit
  queue is full they answer `503` instead of running unrecorded.
- Background upkeep runs when the computer is quiet and on mains power.
  Scheduled workflows may start up to about 40 seconds late.

### 6.10 Paired Devices

1. As an administrator open Settings, My devices, and turn it on on both
   computers. The operating system may ask to allow incoming connections. The
   port is chosen once and then kept. Both computers must be on the same network.
2. Show a code on one computer, enter it on the other, compare the six digits and
   confirm on both.
3. Share the workspace, choose what to send, and accept it on the other computer.
   Accepting merges it into the workspace that is open there.

Changes travel within seconds, and every device is asked again each minute.
Conflicts appear in the review queue and under My devices. Files stay on the
device that has them until you fetch them, up to the limit in the settings.
A workflow that moved does not come back by itself when the other computer is lost.

**Relay.** Build it with `cargo build --release -p zk-relay` in `plugins`. Enter
its `https://` address for the device, save `relay.json`, and enter the invitation
on the other computer. Start `zk-relay relay.json` on the server, with the port of
the address open. The relay speaks its own protocol on that port, so no web server
or certificate goes in front of it. One relay process serves one pair of devices.
The file holds secrets, so make it readable only for the account that runs it.
After a computer is cut off, meeting again can take about 90 seconds.

**Backups.** `device_sync.sqlite`, `device_sync.key`, `device_sync.json` and
`device_files/` belong to one computer and are not part of a `.latticebrain`
archive. Do not copy them to another computer. After a restore on new hardware,
revoke the old device and pair again. Synced knowledge is in the Brain store and
is backed up with it.

### 6.11 Organization Policy, Offline Machines and Fair Shares

**Signed policy.** The organization keeps a key, signs its policy with it and installs
the signed file on each machine. From then on every account of that machine is bound
by it, administrators included.

```bash
ltcai org keygen acme acme.key > acme.pub.json
ltcai org sign policy.json --key acme.key > policy.signed.json
ltcai org install policy.signed.json --public-key acme.pub.json
ltcai org status
```

Keep `acme.key` away from the machines that it governs. A policy names what it limits
and leaves the rest open:

```json
{
  "format": 1,
  "organization_id": "acme",
  "sequence": 1,
  "issued_at": 1798156800,
  "cloud_models": false,
  "outside_network": true,
  "outside_hosts": ["huggingface.co"],
  "models": ["mlx-community/Qwen3-4B-4bit"],
  "audit_retention_days": 365,
  "audit_forward": {"url": "https://siem.example.com/events"},
  "deny": [
    {"id": "no-exports", "paths": ["/api/knowledge-graph/export*"], "except_roles": ["owner"]},
    {"id": "office-hours", "paths": ["/agent*"], "roles": ["viewer"],
     "hours": {"from": 1080, "to": 540, "utc_offset": 540}}
  ],
  "tenants": {
    "research": {"requests": 4, "memory_mb": 8192, "weight": 2},
    "sales": {"requests": 2}
  }
}
```

- `sequence` must grow with every policy, so an older one cannot come back.
- `hours` are minutes after midnight. This rule holds from 18:00 to 09:00 in Seoul.
- A rule goes by the account behind the session. Headers and workspace choices of a
  request change nothing. A refusal is answered with `403` and written to the audit log.
  Tools of agents, the tool page, MCP and workflows follow the same rules, and a refused
  tool does not run.
- After `expires_at` the limits stay in force and the state says so.
- A policy with `"release": true` ends the organization's hold on the machine.
- When the policy file is damaged, or a machine with a pinned key has none, no model
  runs and nothing outside is reached until an administrator installs a good one.

**Pin the key.** Without a pin, somebody who can delete files of the data folder while
the application is stopped can also remove the policy. Put the output of `keygen` as
`org-key.json` into the folder that only the administrator of the computer can write:
`/etc/latticeai` on Linux, `/Library/Application Support/LatticeAI` on macOS,
`%ProgramData%\LatticeAI` on Windows. `LATTICEAI_ORG_KEY=acme:<public key>` does the
same for a managed service.

**Limits.** A tool is judged as the HTTP request that does the same. A tool that does
nothing a listed path does follows only the rules for the agent paths. Models are
allowed by name, not by the content of their files, and only language models are
checked. There is no screen for this yet, only the commands and `/admin/org-policy`.

**Sovereign profile.** An empty file named `sovereign` in that same folder, or
`LATTICEAI_NETWORK_MODE=sovereign`, keeps the application from reaching any other
machine: no provider, no download, no update check, no name lookup. It is read once at
the start, and no setting or policy turns it off. To check a build on Linux as root:

```bash
python3 scripts/check_sovereign_packets.py rust/target/release/lattice-host
```

The script counts the packets that leave the host for a set of requests, first in the
ordinary mode, where it must see some, then in the profile, where it must see none.
On Linux, Lattice AI confines the programs that it starts, such as MCP servers, when
`programs_confined` in `GET /admin/offline-bundle` is `true` ([what that
takes](../SECURITY.md)). On Windows nothing confines them. On a Linux appliance let
systemd hold the whole service as well:

```ini
[Service]
Environment=LATTICEAI_NETWORK_MODE=sovereign
IPAddressDeny=any
IPAddressAllow=localhost
```

**Offline bundles.** Models, packs and data come to such a machine in a signed folder:

```bash
ltcai bundle create contents.json ./bundle-1 --key acme.key
ltcai bundle verify ./bundle-1 --public-key acme.pub.json
ltcai bundle install ./bundle-1 --public-key acme.pub.json
```

```json
{
  "name": "January",
  "models": [{
    "repo": "mlx-community/Qwen3-4B-4bit",
    "revision": "0123456789abcdef0123456789abcdef01234567",
    "folder": "./qwen"
  }],
  "packs": ["./finance.latticepack"],
  "data": [{"path": "./reranker.onnx", "to": "models/onnx/reranker.onnx"}],
  "other": ["./LatticeAI-installer.pkg"]
}
```

`revision` is the commit of the model that the folder holds. Data goes below
`engines/whisper`, `models/onnx`, `pdfium` or `speech` in the data folder. Files under
`other` are only handed over, not installed.

Every file is compared with its checksum before anything is put in place. The bundles
of one key form a log that the machine remembers, so a changed, older or forked one is
refused. Keep the key file and the `.log.json` that `create` writes beside it for the next bundle.

**Fair shares.** With `tenants` in the policy, answers of the models are started in turn
between tenants, and the one that holds the smallest part of the machine goes first. A
tenant above its own limits waits. A stored answer is reused only inside its tenant.
Work without a tenant counts as one group of its own. Reading files and searching are not
shared out, a running answer is not interrupted, and the weights of a model serve
everybody. A reader that takes nothing for 60 seconds loses its answer.

### 6.12 What Stays Compatible

- Backups of 16.0.0 and later restore into every later version of the same archive
  format without losing a row or a file. The tests restore one that 16.0.0 wrote.
- Graph format 5 is fixed as 16.1.0 released it. A test compares every table, index and
  trigger of a new store with `graph-format-5.sql` and restores a backup that 16.1.0
  wrote. A change of the format needs a higher number and a file of its own.
- A backup of a newer version is refused before anything changes, and the message says
  to update. The same holds for a newer archive format.
- Packs of protocol 3.x install and run in every build of protocol 3. New versions of
  the pack manifest and of the WIT interface may only add.
- Processes of one installation accept each other when the major version of their
  protocol is the same.
- Files of earlier releases are kept in `rust/fixtures/compat` and are never made again.

Before a release, run the soak check for one hour against the release build:

```bash
python3 scripts/soak_host.py rust/target/release/lattice-host 60
```

It adds and finds notes, makes and restores encrypted backups, restarts the host, and
fails when a note is lost, a request fails, or memory, open files or threads keep growing.

### 6.13 Encryption, Security Keys and Backups

All of this is off until an administrator turns it on, under **Settings → Data
lock and security keys**, **Encrypted backups**, **Erase a workspace for good**
and **Share a document with parts hidden**.

**Turning encryption on.** The app shows a recovery code once. Write it down: it
is stored nowhere, and without it and without this device nobody can open the
data, the developers included. Existing files move at the next start. Each
database is written to a new encrypted file, checked, and only then put in place
of the old one, so keep free space of at least the size of the largest database. An
interrupted move goes on at the next start, and files that could not be moved
stay usable. Turning encryption off works the same way in the other direction.

**What opens the folder.** `vault/keys.json` holds one wrapped copy of the master
key for each way in: this device, the recovery code, and security keys that
support it. The device key is kept in the Secure Enclave or the Keychain on
macOS, in the TPM or under DPAPI on Windows, and in the Secret Service on Linux.
Without any of these it is a file in the data folder, which does not stop anyone
who can copy the whole folder; the settings say which one is in use.
`LATTICEAI_VAULT_KEYSTORE` names one keystore: `secure_enclave`, `tpm`,
`system_keystore` or `software`. The Secure Enclave was tried on a Mac
with an M5. A build without a developer team keeps the sealed form of its key in
the Keychain, which only the same chip can use. After such a build is replaced by
another one, macOS asks for the login password before it hands that key out, and
the app waits until somebody answers. The TPM has not been tried on real
hardware yet. The Secret Service is tested with a GNOME keyring in CI, not with KWallet. On a computer that cannot open the folder, the
app shows a page that asks for the recovery code or a security key.

**What is not encrypted.** Files you exported, log files, downloaded models, the
folders that packs and agents work in, a notes folder shared with other programs,
the signed organization policy (`org_policy.json`), `cloud_provider.json` and
`install_token`. After a move, blocks of an old plain file may remain on an SSD or a
file system that keeps old versions. Full-disk encryption covers those.

**Security keys.** Once **Confirm every risky action with a security key** is on,
a request that approves an agent step or a permission, pairs a device, restores,
deletes or changes keys answers `428` until a registered key has signed that very
request. Keys belong to one address: use `http://localhost:4825` or an `https`
name, not `127.0.0.1`. The window of the desktop app cannot use them, so open the
address in a browser. Registering a key has to end within two minutes; after that
the answer is `410`, and the page asks to start again. A key opens the data
folder only if the place that stores it supports this (WebAuthn PRF), and the
list says **signs only** otherwise. A lost key is no dead end, because the recovery code turns
the requirement off. Permission to control the screen is still asked for in a
window of the operating system.

**Backups.** They need encryption to be on. Files are cut into pieces, and a
piece that is already stored is not stored again. The index is held in memory and
takes about 48 bytes for each piece of 64 KiB on average, or about 7.5 MiB for
10 GiB. Choose a folder on another disk; the default is inside the data folder
and is lost with it. A backup opens with the recovery code that was in use when
it was made, on another computer too. A restore is prepared while the app runs
and carried out at the next start, after a backup of the present state. Paired
devices follow it, so what did not exist then is deleted there as well.
`ltcai backup` and `.latticebrain` archives work as before, also in an encrypted
folder, and archives made before encryption can still be restored.

**Erasing a workspace.** It deletes the chats, documents and memories of one
workspace, destroys its key, replaces the recovery code, and writes every file
again with a new key at the next start. Backups that still hold the workspace are
listed until they are deleted; if one is restored, the workspace is erased again.
It does not reach files copied elsewhere, paired devices, earlier exports, or a
copy of an old `keys.json` together with its old recovery code. The audit log
keeps the fact. To remove one document for good, delete it, change the data key,
and delete the backups that hold it.

**Sharing a document with parts hidden.** The file shows the chosen words and
proves that they are unchanged, without the hidden ones. Readers check it under
**Check a file you received** and should compare the fingerprint of the device
with the sender. It proves what the device held, not that the text is true. The
number of hidden pieces is visible, and two files made from the same document can
be compared.

**Prompt slots.** In an encrypted folder a conversation with a local
`llama-server` model continues after a restart without reading the whole prompt
again. The slot passes through a folder in memory and is stored encrypted under
the key of its workspace. It is dropped when the engine, the model file or
something in the workspace changes. Windows has no such folder, so it is off
there.

## 7. Public Server Checklist

Verify every item before exposing an instance to the public internet:

- [ ] Verify `LATTICEAI_MODE=public` and `Secure` cookie behavior over HTTPS
- [ ] If using the invite gate, set a random invite code or persist the
      generated per-install secret on durable storage
- [ ] Set `LATTICEAI_ENABLE_GRAPH=false` if Graph is not needed
- [ ] Configure an HTTPS-terminating reverse proxy (nginx / Caddy)
- [ ] Configure the `LATTICEAI_CSRF_TRUSTED_ORIGINS` allowlist
- [ ] Review `ALLOWED_COMMANDS` — remove unnecessary interpreters such as
      `python3` or `node`
- [ ] Restrict port 4825 at the firewall so only the reverse proxy can reach it

> **Note**: The Telegram bridge and external SSO OIDC login/callback flows were
> removed during the Rust host transition, so `LATTICEAI_TELEGRAM_*` variables
> are no longer read. Configuration surfaces remain, and password login is
> native (`lattice-auth`).

## 8. User Data Isolation & Embedding / Model Operations

- Conversation history is filtered by `user_email`. When authentication is
  required, conversation-derived graph nodes are also filtered by owner;
  documents and uploads are scoped by workspace only.
- **Per-user `AGENT_ROOT` isolation**: The agent working directory is no longer
  a single shared directory. The Rust host and agent runtime
  (`IsolatedRootSpec`, `resolve_isolated_agent_root`,
  `LoopRoutesState::isolated`) derive an isolated `AGENT_ROOT` server-side per
  `(user_id, tenant_id, workspace_id)`, and shared workspaces fail closed with
  `workspace_access_denied` unless membership authorization succeeds.
- The Knowledge Graph is scoped by `workspace_id`. Nodes with unknown scope are
  private by default (fail-closed), and legacy-global reads are allowed only
  with an explicit compatibility opt-in. Knowledge nodes track
  `KnowledgeLifecycleState` (`active`, `superseded`, `deprecated`, `disputed`,
  `pending_verification`), and default search excludes `superseded` and
  `deprecated` nodes.
- **Embedding contract & ingest status**: Rust (`lattice_knowledge::embeddings`)
  owns the `EmbeddingIndexContract` (`provider`, `model_id`,
  `model_revision`, `dimension`, `normalization`, `passage_mode`, `query_mode`,
  `index_version`, `grade`, `semantic`). When contracts diverge or an index
  rebuild is needed, status is reported as `IngestStatus::ReindexRequired`
  (`complete` / `partial` / `pending` / `failed` / `reindex_required`).
- **Hugging Face model catalog & cache verification**:
  - `.venv/bin/python scripts/verify_hf_model_registry.py` statically verifies
    Hub metadata and file sizes without downloading weights.
  - Text embedding and reranking models are installed once with
    `POST /harness/models/setup` into `<data dir>/models` and loaded natively
    through ONNX Runtime; no `from_pretrained` path remains. Managed chat model
    downloads keep commit pinning and SHA-256 verification.
  - The PostgreSQL / pgvector migration path is `Planned`
    (pre-check / dry-run); SQLite remains the official live store.

## 9. Starting and Stopping the Server

```bash
# Start
ltcai serve

# Start with environment variables
LATTICEAI_ENABLE_GRAPH=true ltcai serve

# Bind an external interface such as a container (requires LATTICEAI_REQUIRE_AUTH=true; refuses to start without it)
LATTICEAI_REQUIRE_AUTH=true lattice-host --bind 0.0.0.0 --port 4825

# Stop
Ctrl+C  or  kill <pid>
```

`lattice-host` binds only to loopback (`127.0.0.1:4825`) by default, and
non-loopback addresses (such as `0.0.0.0`) are permitted only when
`LATTICEAI_REQUIRE_AUTH=true` is set. Production Tauri desktop builds prefer
port `4825` and fall back cleanly within the bounded loopback range
`127.0.0.1:4825..=4834`. CSP allows the candidate ports. The main window receives remote IPC only for the selected numeric loopback origin. Navigation to a different service is denied. If every candidate is occupied, startup reports `gateway_error`. Rust and Python both record
timestamps in offset-free UTC (`YYYY-MM-DDTHH:MM:SS`). On shutdown, in-flight
HTTP requests and the worker process are drained cleanly before exit.

## 10. Release Evidence Capture Order (After Layout / UI Changes)

`assertNotOverwritingTaggedRelease()` in `scripts/capture_release_evidence.mjs`
exits immediately with code `1` if a git tag (`vX.Y.Z`) matching `package.json`
already exists. Always follow this order when recapturing screenshots after a
layout or UI change:

1. **Bump the version first** — `cargo xtask bump-version X.Y.Z`
   (or bump `package.json` / `pyproject.toml` / extension versions together)
   **before** capturing.
2. `npm run build:assets` — capture renders the built `static/app` bundle.
3. `npm run release:evidence` — writes strictly into `output/release/v<new-version>/`.
   Runs capture, old-version pruning, and the **pixel delta check** in one pass.
4. Binding check — `asset-manifest.sha256` and `mock-server.sha256` in
   `SCREENSHOT_INDEX.md` must match `static/app/asset-manifest.json` and the
   full mock API surface (`tests/visual/mock_server.cjs` +
   `tests/visual/mock_server/*.cjs`) for `npm run lint` to pass. Starting in
   v11.3.0 the fingerprint covers every route module rather than only the
   entry file, so pre-v11.3.0 evidence reports a mismatch until recaptured
   (computed in one place: `scripts/lib/mock_server_fingerprint.mjs`).

The Python pixel-delta comparison against the previous release was retired
with the Python script tree in 15.3.0, and `release:evidence` no longer calls it.
If a release claims a layout change, compare the new captures with the previous
`output/release/vX.Y.Z/` directory by eye before tagging.

Overwriting an already-tagged `output/release/vX.Y.Z/` directory with WIP UI
permanently falsifies that release's evidence. When you only need a preview,
write outside the published path with
`LTCAI_RELEASE_EVIDENCE_DIR=/tmp/lattice-preview npm run release:evidence`. If
tagged evidence was polluted, restore the directory from the tagged git tree
and recapture into a new version directory.

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

## Reviewed control tables

`rust/lattice-control-core/guardrails/` holds tables that say what pressing a
control of an application does. A table only counts after the publisher key of a
release signed it and it was installed in `guardrails/` beside the control helper.
No release does that yet, so every press on the screen still asks a person.

| Table | Reviewer | Date | Seen on | Decision |
| --- | --- | --- | --- | --- |
| `apple-calculator` 1 | Claude Code (an AI, not a person) | 2026-12-25 | Calculator 12.0, macOS 27.2.1 | 20 keys change only the calculation on the screen |

The identifiers were read from the running application. The app then pressed 7,
plus, 8 and equals, each approved by a person, and the display showed the sum. The
other 16 keys were judged by their name. The mode button, the sidebar button and
the window buttons are left out and stay with a person. The table ends before
version 12.1, so an update of Calculator needs a new review.

## Recovery after an interrupted restore

Stop the host before an offline repair or `doctor --restore-upgrade`. Keep the database, WAL, `.maintenance.lock`, `.upgrade-pending` and `backups/pre-restore` in the same data directory. The next graph open checks the journal before creating a database. When the live database is missing it returns the saved companion files first, then the original database. An unresolved conflict blocks opening. For a failed `.latticebrain` rollback retain its staging directory and journal, correct the filesystem error and restart. Do not start a second restore on top of pending recovery.
