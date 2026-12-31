[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./SECURITY.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/SECURITY.md)

# Security Policy

> **Status: canonical** — current security model, kept in sync with the current
> release.

Current release: **16.2.0 — Trusted Local Workspace**.

## 16.2.0 implementation boundaries

External local model directories (managed store, Hugging Face cache, LM Studio, user-configured watch folders in `local_model_discovery.json` / `LATTICEAI_MODEL_DIRS`, and strictly opt-in `~/Downloads`) are validated canonically and granted strictly read-only across `latticeai/worker_app.py`, `rust/lattice-base/src/sandbox_cmd.rs`, `rust/lattice-sandbox/src/seatbelt.rs` (`file-read*` + scoped `file-read-metadata`, never write/exec), and `rust/lattice-sandbox/src/linux_bwrap.rs` (`--ro-bind` only). Paths outside allowlisted roots, `..` traversal, symlink escapes, `/`, and non-opted-in `~/Downloads` are rejected. Opt-in Anthropic Resumable Messages Beta (`resumption-2026-10-08`) stays OFF by default and OFF for normal chat, enforcing hard resume, token, and optional cost caps.

The Linux desktop single-instance plugin now resolves `zbus` and `zbus_macros` 5.19.1 rather than 5.19.0, addressing RUSTSEC-2026-0724. Native Linux desktop and vault paths already use patched `zbus` 6.9.0. Both paths remain enabled.

Consent and scope are checked before model dispatch and again at publication. Workspace proposal reads and claims are bound to the caller and verified workspace; writes compare the complete original hash and reject missing or changed bases. The desktop registers capabilities only for the selected origin. Recovery journals protect interrupted database replacement; keep full backups and do not treat source checks as a guarantee of race-free operation on every OS.

Folder connections require explicit approval. Watch lists, folder health, cleanup and ingestion jobs respect account and workspace boundaries. Only administrators can inspect jobs with no recoverable owner when sign-in is required.

The Rust workspace contains 41 crates with explicit ownership ([`docs/CRATE_MAP.md`](docs/CRATE_MAP.md)): `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `POST /models/fit`, DFlash-2, and `MmprojCompatCache`, and `lattice-harness` owns governed orchestration. Opt-in Blender 5.3.1 `.blend` exports require explicit owner SHA-256 TOFU binary pinning, constant-time approval tokens, and OS-enforced sandboxing through `GovernedSandbox` (macOS Seatbelt, Linux bubblewrap + seccomp-bpf, Windows Job Object + AppContainer); benign OS startup probes remain blocked by Seatbelt while any network, write, or subprocess violation fails closed. Model assets require explicit installation and SHA-256 verification. Queries never download models. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Supported Versions

The public Git tree keeps release history from **13.0.0 through 16.2.0** (the
modern Rust-host and domain-grouped architecture era). Security support follows
that same product era: **the 16.x, 15.x, 14.x, and 13.x lines receive fixes.**

| Version | Support |
| --- | --- |
| 16.2.x (latest) | Supported |
| 16.1.x | Supported |
| 16.0.x | Supported |
| 15.9.x | Supported |
| 15.6.x | Supported |
| 15.5.x | Supported |
| 15.4.x | Supported |
| 15.3.x | Supported |
| 15.1.x | Supported |
| 14.9.x | Supported |
| 14.8.x | Supported |
| 14.6.x | Supported |
| 14.3.x | Supported |
| 14.2.x | Supported |
| 14.1.x | Supported |
| 14.0.x | Supported |
| 13.9.x | Supported |
| 13.8.x | Supported |
| 13.7.x | Supported |
| 13.6.x | Supported |
| 13.5.x | Supported |
| 13.4.x | Supported |
| 13.0.x | Supported |
| Older than 13.0.0 | Not supported |

## Reporting Vulnerabilities

Please report security issues privately instead of opening a public issue:

**rnlgnquvk@gmail.com**

Include:

- vulnerability type and impact;
- reproduction steps or proof of concept;
- affected version;
- contact details if you want credit.

The expected first response target is 48 hours.

## Security Model

Lattice AI is a local-first Digital Brain. User knowledge, conversation context,
Knowledge Graph data, and archives stay local by default while every external
path requires explicit opt-in.

The Rust product server (`lattice-host`) owns authentication, workspace scope and
product routing, and supervises the loopback-only Python
AI compute worker (`latticeai.worker_app`), which is restricted to **6**
allow-listed MLX inference and health routes (`rust/fixtures/worker_allowlist.json`, pinned from
both Python and Rust; all non-native unallowlisted paths answer `404`). Security
responsibilities map to explicit domain addresses:

- `rust/lattice-auth/src/` — versioned `$scrypt$` password hashing, bounded rate
  limiting, sessions, and structured CSRF origin enforcement (`CsrfReason` +
  `messages.rs`).
- `rust/lattice-agent/src/kernel/` — permission gates, mode-invariant circuit
  breakers, fail-closed `NEEDS_REVIEW` verification, and durable workflow
  approvals.
- `rust/lattice-text/src/parse/` & `rust/lattice-text/src/sanitize/` — untrusted model text
  parsing and pre-write byte sanitization.
- `rust/lattice-agent/src/tools/safe_io.rs` — OS-level TOCTOU-safe workspace I/O
  (Unix `openat` + `O_NOFOLLOW` + `fstat` root pinning; Windows component-by-component
  handle-pinned `CreateFileW` with `FILE_FLAG_OPEN_REPARSE_POINT` and
  `GetFinalPathNameByHandleW`).
- `rust/lattice-knowledge/src/{graph_write/,graph_integrity/}`, `rust/lattice-base/src/redact.rs` — single-writer
  SQLite pool (`Store::write_conn`), workspace-scoped integrity checks/repairs,
  and compiled `OnceLock` PII/secret redaction.

- `rust/lattice-ipc/src/` — private peer-authenticated role sockets on Unix and framed in-process role streams on Windows. Neither transport establishes separate OS processes for roles.
- `rust/lattice-sandbox/src/` and `rust/lattice-harness/src/sandbox.rs` — code execution under Seatbelt (macOS), bubblewrap with a seccomp-bpf filter passed through a sealed `memfd` (Linux), or a Job Object with a per-run AppContainer, a suspended spawn, and checked job assignment (Windows). `GovernedSandbox` refuses any run whose filesystem, network, or process-limit isolation cannot be enforced, and reports applied isolation and classified violations. On macOS, metadata reads (`stat`) are limited to the run's own roots and their ancestors (15.8.0). See [Code Sandbox](docs/SANDBOX.md).

### Default Secure Settings

| Setting | Default | Notes |
| --- | --- | --- |
| Bind address | `127.0.0.1` | Local-only unless explicitly changed; non-loopback binds refuse to start unless `LATTICEAI_REQUIRE_AUTH=true` |
| Auth | Off on loopback local mode | Forced on for public or non-loopback binding |
| CORS | Localhost only | Network CORS requires explicit opt-in |
| Session TTL | 24 hours sliding | Inactive sessions expire |
| Password hashing | Versioned `$scrypt$` | `Result`-based `hash_password` (`$scrypt$n=14,r=8,p=1$...`), with legacy `{salt}:{key}` verification compatibility |
| Rate limiting | Bounded in-memory (`10,000` keys) | Expired-first/oldest eviction, mutex poison recovery, unified HTTP `429` + `Retry-After` across `check_ip` and `enforce` |
| Host header | Allowlisted on every route | The sealed router answers only `localhost`, IP literals, the bind name, trusted-origin hosts, and `LATTICEAI_ALLOWED_HOSTS`; any other `Host` gets `421 host_not_allowed`, which blocks DNS rebinding |
| Per-install token | Required for the desktop app and `ltcai serve` in local-owner mode | 256-bit token in `<data_dir>/install_token` (`0600`), published with the port in `~/.ltcai/host.json`; every route except the app shell, static assets, and health probes needs `Authorization: Bearer`, `X-Lattice-Token`, or the `SameSite=Strict` pairing cookie. Set `LATTICEAI_LOCAL_TOKEN=off` only for trusted single-user setups |
| CSRF protection | Simple-request and origin guard | Every `POST`/`PUT`/`PATCH`/`DELETE` without bearer auth must be JSON, carry `X-Lattice-Client`, or come from a trusted same-site `Origin`; cookie-backed requests then also pass the origin check. Structured `CsrfReason` enum (`csrf.rs`) and centralized English error strings (`messages.rs`) |
| MLX worker | Token required, loopback port `4826` | The supervisor generates `LATTICEAI_WORKER_TOKEN` per launch; the worker refuses every call without it (`LATTICEAI_WORKER_ALLOW_NO_TOKEN=1` is a development-only opt-out) and canonicalizes model paths against the Lattice/Hugging Face/LM Studio caches, `LATTICEAI_MODEL_DIRS`, live `local_model_discovery.json` custom dirs, and opted-in `~/Downloads`, rejecting traversal and symlink escapes |
| Desktop Tauri port & CSP | Bounded loopback range (`127.0.0.1:4825..=4834`) | Production desktop builds prefer port `4825` and fall back cleanly within `4825..=4834` with all 10 exact loopback origins enumerated in `tauri.conf.json` CSP (no `'unsafe-inline'`, zero wildcards). `capabilities/default.json` grants local access. At startup the shell adds remote IPC for the selected origin and main window alone. The page cannot change the tray, its menus or the window |
| Managed llama.cpp engine | Loopback, random port, per-launch key | The host starts `llama-server` on `127.0.0.1` with a free port and a random 256-bit key passed through `LLAMA_API_KEY`, never on the command line. A pinned build whose manifest or SHA-256 does not match is refused. A build without `--api-key` is not launched |
| API key storage | OS keyring (`KeychainSecretStore`) with `0600` atomic fallback | Managed via auth-guarded `POST/DELETE /api/cloud/config`; secrets are never logged or returned in plaintext API responses |
| Installer & `/setup/install` | Confirmation-token & allowlist gated | Redacted command plans, local process audit events, and server-derived `brew`/`pip`/`uv` allowlist only |
| Folder prune | Dry-run | `POST /api/ingestion/folder/prune` removes a graph subtree only on explicit `confirm`; never touches disk |
| Brain storage | SQLite WAL | Single-writer `GraphWriter`; PostgreSQL remains `Planned` |
| Chat auto file read | Disabled | Arbitrary path reads require explicit approval |
| Legacy-global graph reads | Disabled | Must be explicitly requested (`include_legacy_global`) |
| Invitation authorization | Signed & expiring | Static authorization cookies and built-in default invitation codes are rejected |

### Authentication, Sessions & CSRF

- Passwords use versioned `$scrypt$` hashing (`lattice-auth::password`) with
  `Result<String, PasswordError>` error propagation (no panicking `.expect()`)
  and automatic verification compatibility for legacy `{salt}:{key}` hashes.
- Session cookies are `HttpOnly` and `SameSite=Lax`; non-loopback/public
  deployments also set `Secure`.
- Session tokens are stored locally only as SHA-256 hashes; deleted or disabled
  accounts invalidate existing sessions on the next request.
- `lattice-auth` is the sole writer of `sessions.json`; the Python worker only
  reads it, refreshing on `mtime_ns`/`size` changes (throttled to 1 parse/s) so
  post-boot logins are recognized without enabling disk-read floods.
- Local data directories use mode `0700` and atomic JSON/session files use mode
  `0600` on POSIX filesystems.
- CSRF verification in `rust/lattice-auth/src/csrf.rs` uses the typed
  `CsrfReason` enum and centralized constants in `rust/lattice-auth/src/messages.rs`
  (`CSRF_DENIED_DETAIL`, `CSRF_ERROR_CODE`) for byte-consistent HTTP `403`
  responses.
- Since 15.8.0 the guard also refuses a **cookieless** cross-site "simple"
  request (`text/plain`, form, or multipart body with no `X-Lattice-Client`
  header and no trusted `Origin`) with reason `unmarked-simple-request`.
  Earlier releases let such requests through in local-owner mode because no
  session cookie existed to forge. A page on any site could then `POST`
  `/api/cloud/config` with `fetch(..., {mode: "no-cors"})` and point cloud
  egress at an attacker's endpoint. Stored keys were never re-sent to a new
  endpoint (`lattice-chat/src/cloud/keyref.rs`), but prompts from later
  cloud turns would have been. Cloud `base_url` values must now be
  `https://` unless they name a loopback server, and may not embed
  credentials or a fragment.

### Local front door (15.8.0)

The loopback host is reachable by every process and every browser tab on the
machine, so it no longer relies on "only localhost can connect":

1. **Host allowlist** (`rust/lattice-host/src/gateway/host_guard.rs`) is the
   outermost layer of the sealed `HarnessRouter`. A request whose `Host` is not
   this machine is refused with `421` before any handler, the metrics scrape,
   or the worker proxy runs. Externally reachable deployments (non-loopback
   bind or `LATTICEAI_MODE=public`) already require authentication; they accept
   any host name unless `LATTICEAI_ALLOWED_HOSTS` pins the list.
2. **Per-install token** (`rust/lattice-auth/src/install_token.rs`). The
   desktop app and `ltcai serve` default `LATTICEAI_LOCAL_TOKEN` to `required`.
   The token is created once with `O_EXCL` semantics, stored `0600`, and
   compared in constant time. `~/.ltcai/host.json` (`lattice.host.v1`, `0600`)
   publishes it with the port for the CLI and the VS Code extension. A clean
   shutdown removes the file. Browsers pair through
   `/app?lattice_token=…`, which answers `303` to `/app` with an `HttpOnly`,
   `SameSite=Strict` cookie, `Cache-Control: no-store`, and
   `Referrer-Policy: no-referrer`. `ltcai open` performs that hand-off through
   a private redirect file rather than placing the token in a process argument.
3. **Posture** — native `/host/*` and `/rust/*` lanes now take their open or
   closed posture from the host's own authentication state when the product
   surface is mounted. The MLX worker's `/health` describes a compute process,
   not who may reach the host. Before 15.8.0 those lanes answered `401` whenever
   a worker was running.
- Invitation authorization is HMAC-signed, time-limited, and server-bound.

### File, Workspace & Archive Safety

- **Per-user `AGENT_ROOT` isolation:** Agent workspace paths are derived
  server-side via `IsolatedRootSpec` and `resolve_isolated_agent_root`,
  separating files by `(user_id, tenant_id, workspace_id)` and failing closed
  (`workspace_access_denied`) when shared-workspace membership is unverified.
- **TOCTOU-safe workspace I/O:** `rust/lattice-agent/src/tools/safe_io.rs`
  confines reads, writes, and file creation to the authorized workspace root
  using handle-relative `openat` + `O_NOFOLLOW` + `fstat` on Unix and
  component-by-component handle-pinned `CreateFileW` + `GetFinalPathNameByHandleW`
  on Windows.
- **Workspace ownership enforcement:** Integrity repairs, entity merges/rollbacks,
  and knowledge corrections validate target workspace ownership and reject
  cross-workspace targets with HTTP `403`; global repairs require explicit
  `require_admin` authorization.
- **`.latticebrain` archive cryptography:** Implemented in Rust
  (`lattice-platform::portability::{archive, crypto}`) using RFC 7914
  `scrypt` passphrases or X25519 + HKDF-SHA256 recipient sealing, Encrypt-then-MAC
  (`SHA256-CTR` + `HMAC-SHA256`) with constant-time MAC checks (`ct_eq`), and
  ZIP path-traversal rejection (`validate_zip_entries`). Restores bump the store
  generation epoch so pooled connections recycle immediately in-process.
- **Archive import and restore:** Encrypted imports default to merge. Existing
  rows and attachments keep their contents, and the merge report lists collisions.
  Applying a replacement requires `confirm: true`. Previews estimate results
  against the current store. Archives use bounded ZIP reads and writes.
  New files are written under `workspace_exports` or existing directories listed
  in the platform path list `LATTICEAI_ARCHIVE_EXPORT_ROOTS`. Restores stage
  graph and attachment data before applying it and retain a pre-restore backup.
- **Desktop & extension hardening:** Tauri production builds prefer
  `127.0.0.1:4825` and fall back within the bounded loopback range
  `127.0.0.1:4825..=4834` (with all 10 exact origins explicitly enumerated in
  `tauri.conf.json` CSP without `'unsafe-inline'` or wildcards). If all ports are occupied, the gateway
  returns `gateway_error`. The shell serializes gateway transitions and limits remote
  navigation and IPC to the selected origin. Restart and shutdown remain in the tray.
  `vscode-extension` clears the previous credential and single-use approvals when the
  origin changes, and discards stale connection results. `browser-extension` limits host
  permissions to port `4825`, keeps decisions private and checks for password fields
  separately from the form summary before automatic capture.
- **Static security & supply-chain gates:** Python CI enforces Ruff `"BLE"`
  (no broad blind `except Exception`), McCabe `max-complexity <= 20`, production
  `S608` SQL-injection checks, and minimal Bandit per-file ignores (`S603`,
  `S105`, `S108`). All GitHub Actions `uses:` references are pinned to immutable
  commit SHAs, and the multi-stage `Dockerfile` pins every base image by SHA256
  digest.
- **Untrusted model headers:** GGUF, safetensors and `config.json` headers are
  parsed by the dependency-light `lattice-model-manifest` crate, which bounds
  key, tensor, string, array and header lengths before it allocates and caps
  layer counts at 1,024. Its parsers are `cargo-fuzz` targets
  (`rust/fuzz`: `gguf_header`, `safetensors_header`, `model_config`) that CI
  runs for 60 seconds each under AddressSanitizer with debug assertions, and a
  stable mutation test replays every truncation and 18,000 seeded mutations on
  each pull request.

### Agent & Tool Safety

- `AgentRuntime` preview/readiness never executes tools; non-auto-approved plans
  require explicit human approval.
- Every mutating tool is tracked in `MUTATING_TOOL_INVENTORY`. Existing-file
  edits and deletions stage as `change_proposal` items recording a base content
  SHA and fail closed with `409` on concurrent edits.
- The loop verifier fails closed to `NEEDS_REVIEW` on unverifiable or failing
  outcomes across all profiles (`standard`, `compact`, `guided`).
- `guided` mode removes JSON formatting demands without bypassing any permission
  gate, loop guard, pre-write snapshot, or `sanitize_write_content` pass, and
  the loop refuses verbatim prompt-example copies (`COPIED_EXAMPLE`).
- Command execution uses a fixed executable allowlist and sanitized environment;
  interpreters, traversal, symlink escapes, ripgrep preprocessors, and mutating
  `find` flags are denied.
- MCP (`POST /mcp`) is inside the OpenAPI product contract and shares
  `check_governance` with the agent catalog; MCP and plugins cannot invoke local
  filesystem/document tools without dedicated approval-token endpoints.
- Secret-like values and PII are centrally redacted (`lattice-base::redact`)
  before logs, audit payloads, `LoopTrace`, cloud egress, and posture-gated
  `GET /host/diagnostics`.
- Taught task specs (15.4.0) are owner-only. A model can only propose a rule;
  activation requires passing trial cases, and runs pin a revision. The field
  adjudicator refuses instructions found inside source documents as rules
  (indirect prompt injection) and reports values without a matching source
  sentence as undecided. Taught `skill.*` packages can never shadow an
  installed skill in the agent catalog, the harness registry, or MCP.
- `/harness/run` resolves the caller's workspace and viewer before retrieval,
  and structure overlay nodes inherit `private`, so a private upload never
  reaches another user's harness context. Harness catalog projections of
  `skill.*` and `mcp.*` tools are read-only.
- Model handoff checkpoints are SHA-256 bound and are accepted only for the
  same workflow and workspace, through `load_scoped` isolation.

### External Communication

There is no default telemetry. External communication requires explicit
configuration and user/admin action (cloud model calls, model downloads, Brain
Network peer exchange, update checks, marketplace refreshes, or consented
`/setup/install` package runs).

- Documents marked `visibility: "private"` stay out of cloud context even for the owner. The sender checks the current source policy for chunks, sections, tables and images. Opening the graph repairs older local-only marks in the search projections. Until upgrading, keep cloud chat disabled if these documents are present. Inspect provider history for earlier transmissions.
- **Audited, proposal-first cloud turns:** Every cloud turn strips
  `sensitive`/`private`/`do_not_share` nodes and secret files in both modes,
  redacts PII/secrets, enforces bounded token budgets, writes a shape-only
  `cloud_egress` audit record before calling the provider, and stages extracted
  knowledge as a `kg_cloud_expansion` Review Center proposal (`auto_commit`
  default `false`). Per-request `network_mode: "local_only"` always wins.
- **One rule per purpose:** Every HTTP client names its purpose in
  `lattice-egress`. Requests and redirects outside that purpose's rule are
  refused before a connection opens, and a redirect never carries content to
  another origin.
- **One way out:** `lattice-host` and the desktop app install one
  outbound proxy at startup. Each request to another machine is stored in the
  audit chain as `egress_send` before it is sent, and is not sent when that
  fails. API keys wait in the proxy's vault and join a request only for their
  own origin. A tool request is refused when the run has read both private
  documents and a web page, a screen or an MCP answer. Changing a permission,
  the network mode or a boundary policy starts a new policy epoch, which closes
  open connections. Connections belong to `lattice-egressd` when the build
  carries the SHA-256 of that program, and otherwise to the host itself, which
  the log says at startup. Programs that the
  host starts are held back too. `git`, build scripts, the Python worker and the
  model servers reach only this machine. Cloud CLIs, `pip`, `uv`, `brew`, Ollama
  and deploy scripts get a password-protected local door that opens a short list
  of hosts and passes through the same proxy. Their content is encrypted, so it
  is recorded and cut off but not searched for secrets. macOS enforces this with
  Seatbelt. Linux enforces it with seccomp and Landlock: the program and
  everything it starts can use no UDP, raw or other special sockets, and
  Lattice AI opens each of its TCP connections itself after checking the
  address. This needs Linux 5.19 or later with Landlock, on x86-64 or ARM64, and
  a container that allows `pidfd_getfd`, which Docker's default profile does not.
  Where one of these is missing, a program could still connect past the proxy, and
  `programs_confined` in `GET /admin/offline-bundle` is `false`. Services on
  the same machine, other proxies included, stay within reach of programs that
  may use this machine, and a program that runs as root is not a boundary.
  Windows enforces it with a rule that the installer adds once with
  administrator rights: `lattice-egressd` starts each program without the group
  of local users (`S-1-2-0`), and Windows lets a program without that group, and
  everything it starts, connect only to this machine. Such a program still
  reaches every service on this machine, even one that should reach nothing, and
  names are still looked up by the DNS service of the system. Without the rule
  `programs_confined` is `false` and only the proxy settings steer the program.
  `brew` on macOS brings its own sandbox and could ignore the proxy settings. An LM Studio app keeps its own
  connections.
- **Connections of packs:** A pack that keeps a connection open uses
  the same proxy. `lattice-egressd` encrypts it, checks the certificate against
  the system's list and signs in to IMAP, SMTP and MQTT. Every piece that the
  pack writes is searched for secrets, recorded and charged to a permit, and the
  connection closes when a permission changes. Only hosts that an admin named for
  the pack are reached. A sign-in belongs to one person, one pack and up to four
  addresses, and no route returns its secret. Secrets are in the system keychain
  in macOS release builds and otherwise in a file that only this account can
  read (`LATTICEAI_DEVICE_KEY_STORE=file` forces the file). Connections are
  unencrypted only on this machine and to a broker at port 1883 on the local
  network, where a password is refused.
- **Paired devices:** Off until an administrator turns it on. Until
  then no port is open and no key exists. QUIC runs over UDP, which the outbound
  proxy cannot carry, so `lattice-egress` opens this one socket itself under its
  own purpose, `paired_device`. It needs a permit and an audit record first,
  reaches only loopback, private and link-local addresses, and closes when the
  network mode or a permission changes. A relay is reached through the outbound
  proxy like any other host.
  - Both sides prove an Ed25519 key in TLS. A stranger gets a connection only
    while a pairing code is shown. The code lasts 180 seconds and allows five
    wrong tries, and nothing is trusted before both people confirm the same six
    digits. Revoking closes open connections, changes the workspace keys and is
    final for that device.
  - Changes are sealed with a key per workspace. A relay sees equal-sized frames,
    the two device keys, addresses, times and amounts, but no content or names.
  - Private and `local_only` knowledge is never offered, also not in exchange
    files or as work for another device. Screens, permits and input-guard work
    are never sent.
  - The device key is in the system keychain in macOS release builds and
    otherwise in a file that only the account can read
    (`LATTICEAI_DEVICE_KEY_STORE=file` forces the file). A revoked device keeps
    what it already received.
- **Speech:** Listening, reading aloud and meeting notes run in
  `lattice-inferd`, a sandboxed process without a network that reads only the
  speech models. Sound is never stored or sent anywhere. The live socket checks
  the origin and the session, and it asks again whether the person may hear an
  answer before every piece of sound. Notes and transcripts are private to the
  person and wait for a decision before they enter the graph. A model is
  downloaded only when an admin asks for it, and its SHA-256 is checked.
- **Packs:** A pack bundle is installed only when a trusted key
  signed it, and a changed bundle is refused. A pack runs only after an admin
  agreed to exactly the rights of that version. New rights need new consent.
  WASM packs run in `lattice-pluginhostd`. Native packs run in a Seatbelt or
  bubblewrap sandbox without network access, with their own folder and with
  limits for memory, time and output. The host decides every call to the graph,
  documents, the model and the network for the person who started the run. An
  effect that sends data or cannot be undone needs approval each time. Trusting a
  key means trusting that publisher's programs, so revoking it stops their packs
  at once. Without a sandbox nothing runs. A screen that a pack brings is served
  on a loopback port of its own (4845 to 4854) and shown in a sandboxed frame
  without network, storage, same-origin or Tauri access. It can only ask the
  application to run the pack's own actions.
- **Pages for nearby devices:** Off until an administrator opens the
  page of one pack, for at most two hours. Until then no port is open and no
  certificate exists. It then listens on one port (4855 to 4864) of the private
  network only, over TLS with an authority made on this computer that is valid
  for its own name and private addresses alone. An address holds 256 random bits.
  What devices leave is sealed with a secret that stays in the link, so the
  listener stores or passes on only data it cannot read, within fixed limits. The
  page can talk to nothing else, and the application's own routes are not there.
- **Capability tokens:** Each agent run gets a signed token that
  names its user, workspace, tools, files, web ports, budget and a life of 15
  minutes, which only the run itself can renew. Every tool call, catalog call and
  web redirect is checked against it. Whoever works for a run gets a token that
  can only be narrower and ends with it. A change of roles or policy ends the
  token, and the run has to be started again. The signing key stays in memory.
- **Dual cloud credentials:** `api_key` (OpenAI-compatible, zero-billing
  `GET /models` live probe) and `cli_oauth` (locally authenticated `agy`/`grok`
  in a neutral temp dir with 120s timeout).
- **Web-page capture:** Resolves and pins public IPs, rejects private/reserved
  ranges, rechecks every redirect, ignores proxy env vars, and caps streamed
  text at 4 MiB.

### Security-Sensitive Environment Variables

| Variable | Requirement | Purpose |
| --- | --- | --- |
| `LATTICEAI_DEPLOY_HOSTS` | Optional, none by default | Comma-separated hosts that deploy scripts may reach. A leading dot includes all names below it |
| `LATTICEAI_REQUIRE_AUTH` | Optional, default off on loopback | Forces authentication in local mode; required for public or non-loopback binds |
| `LATTICEAI_INVITE_GATE_ENABLED` | Optional, default off | Enables signed invitation onboarding without reopening unrestricted registration |
| `LATTICEAI_ENGINE_DIR` | Optional | Directory holding SHA-256-verified pinned engine builds (default `<data dir>/engines`) |
| `LATTICEAI_INVITE_CODE` | Recommended with invite gate | Operator-generated random invite code (otherwise a private per-install value is generated; no shared default) |

## Multi-User Data Scoping (14.2.0)

- Conversation-derived graph nodes owned by another user are hidden from graph,
  search, context, memory, brain, chronicle, and command center reads when
  authentication is required (`rust/lattice-graph-store/src/viewer_scope.rs`). Earlier
  versions let one signed-in user retrieve another user's chat text.
- Documents, uploads and notes are shared with the whole workspace unless the person
  marks them `visibility: "private"` when adding them: with the visibility choice on the
  screen, the header `x-lattice-visibility: private` or `ltcai ingest --private`. When
  authentication is required, a private item and what was read out of it are then shown
  only to the account that added it, in search, vectors, the graph, lists and exports.
  A full backup by an administrator still contains it.
- Garden notes (`POST /garden`) carry no owner and cannot be marked private. All accounts
  of a computer share the personal workspace, so they can read each other's garden notes
  and unmarked documents there. Use an organization workspace to limit who reads them.
- Since 16.1.1, workflows, agent runs, snapshots, timeline events, presence, and the
  graph nodes made from memories, workflows and runs are visible in the personal
  workspace only to the account that made them. In an organization workspace, its
  members see them. A review item or proposed file change opens only for the account
  that it was made for, in every workspace.
- Since 16.1.1, a request that names an organization workspace in the header, the
  query or a JSON body needs membership (`rust/lattice-host/src/gateway/isolation.rs`).
- Administrator export, backup, and share routes are not viewer-filtered.
- Since 15.4.0, `.latticebrain` archives also carry the durable-workflow and
  harness-memory databases. Treat an archive as containing every workflow and
  harness memory on the host. Restores verify each sidecar's SHA-256 and SQLite
  integrity and keep the replaced file under `sidecar_backups/`.
- Collection run history (`collection_runs`) and what-if scenarios are
  local-only and scoped to their owner.

## Public Deployment Guidance

If exposing Lattice AI beyond localhost:

1. Set `LATTICEAI_MODE=public` and `LATTICEAI_REQUIRE_AUTH=true`.
2. Keep open registration closed; use the signed invitation gate if onboarding
   additional users.
3. Terminate HTTPS at a reverse proxy (nginx / Caddy) and configure
   `LATTICEAI_CSRF_TRUSTED_ORIGINS`.
4. Mount persistent storage and restrict port `4825` at the firewall.
5. Review `ALLOWED_COMMANDS`, CORS, rate limits, and graph exposure settings
   before launch.

## Known Limitations

- Without a paid certificate, macOS packages are ad-hoc signed and Windows
  installers are unsigned.
- Shell commands and cloud CLIs started by the host open their own
  connections, which the HTTP rules above do not see.
- Local file security depends on the user's OS account, disk encryption, and
  backup policy.
- Cloud model prompts follow the selected provider's policy once explicitly
  enabled by the user.
- A trusted local admin can inspect local files and process memory outside
  Lattice AI.
- The host verifies SHA-256 digests when installing and loading native ONNX assets. Queries never download weights, and image vectors are scoped to their owner.
- The Linux desktop's Tauri 2.13 and dialog plugin 2.9.0 select GTK 0.19 and glib 0.22.11, outside the affected range of GHSA-wrw7-89jp-8q8g.

## Changes in 15.8.0

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.
