[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./security-model.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/security-model.md)

# Lattice AI — Security Model

## Design Principles

Lattice AI is designed as a **personal AI workspace**. Defaults are locked
down as tightly as possible, and network exposure is allowed only via explicit
opt-in.

## Network Binding

| Setting | Binding | Purpose |
|---------|---------|---------|
| Default | `127.0.0.1:4825` | Local-only, unreachable externally |
| `LATTICEAI_HOST=0.0.0.0` | `0.0.0.0:4825` | Allow devices on the same Wi-Fi/LAN |
| Public deployment | Behind nginx/Caddy | HTTPS termination + reverse proxy |

`LATTICEAI_NETWORK_MODE=sovereign`, or a file named `sovereign` in the folder of the
computer's administrator, keeps the application from reaching any other machine. It is
read once at the start and cannot be turned off from inside.

## Authentication

### Passwords

- scrypt hashing (`hashlib.scrypt`, N=2^14, r=8, p=1)
- Stored in `users.json` as `{"hash": "<scrypt hex>"}`
- Plaintext passwords are never retained in memory

### Sessions

- Tokens generated via `secrets.token_urlsafe` are stored in
  `~/.ltcai/sessions.json` as SHA-256 hashes only (legacy plaintext tokens are
  migrated automatically on load)
- TTL: 24 hours + sliding refresh (extended automatically on activity, flushed
  to disk every 15 minutes)
- Cookie flags: `HttpOnly; SameSite=Lax; Path=/`
- `Secure` is also enforced in public/non-loopback mode (requires HTTPS)
- Persisted across server restarts (file-backed)
- Existing sessions belonging to deleted or deactivated accounts are rejected
  immediately on the next request
- On POSIX systems: data directory `0700`, atomic JSON/session files `0600`
- Invite-gate cookies are HMAC-signed with a per-installation secret and carry
  an expiry timestamp; literal `authorized=true` cookies are never trusted and
  there is no shared default invite code

### SSO (Optional)

- Entra ID / Okta OIDC (`OIDC_DISCOVERY_URL`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`)
- Exchanged for an internal session token after callback
- When the invite gate is enabled, new SSO JIT accounts require a signed invite
  authorization bound to a server-side single-use state/nonce/PKCE transaction
- Admin handoff uses a one-time `sessionStorage` read (avoiding URL parameter
  leakage)

## API Key Security

- Stored in the OS keyring (macOS Keychain, Windows Credential Manager, Linux
  Secret Service)
- Without a keyring they are kept in a file that only the owner of the data
  folder can read (`0600`)
- API key, token, and password patterns are automatically masked before saving
  chat history

## Data at Rest

Off by default; see [Encryption, Security Keys and Backups](OPERATIONS.md#613-encryption-security-keys-and-backups).

- **Databases**: SQLCipher 4 (AES-256 with an HMAC-SHA256 on every page). Temporary data
  stays in memory and memory mapping is off.
- **Other files with content**: XChaCha20-Poly1305 in frames of 1 MiB, bound to
  their place in the folder.
- **Keys**: a random master key opens the key ring, which holds the database key
  and one key for each workspace. The recovery code has 160 random bits and is
  stretched with Argon2id. Keys are kept out of swap and core dumps where the
  operating system allows it.
- **Protects against**: a stolen disk, a copied data folder without its device,
  and backups in the wrong hands.
- **Does not protect against**: a program that runs as the same user while the
  app is open, or a copy of the whole folder when the settings name the keystore
  as a file.
- **Security keys**: WebAuthn signatures bound to the method, address and body of
  one request, valid once and for two minutes. They stop a request that a page or
  another program sends in your name.

## CORS

```python
CORS_ALLOWED_ORIGINS = ["http://localhost:4825", "http://127.0.0.1:4825"]
```

- Default: localhost only
- `LATTICEAI_CORS_ALLOW_NETWORK=true`: allow devices on the same LAN/Wi-Fi
- Public deployment: allow only the reverse-proxy origin

## Rate Limiting

| What | Limit |
|------|-------|
| Chat, per user | 30 at once, then 30/min |
| Sign-in, per address | 10 in 5 minutes |
| New accounts, per address | 5 in an hour |

Set `LATTICEAI_RATE_LIMIT=0` to disable the chat limit (for local development only).

## File Uploads

- The first bytes of a PDF, Office or HWP file decide its format when the name
  does not tell it
- A file that its parser cannot read is refused or reported as not extracted. It
  is never run

## Ingestion & Graph Portability Security (v3.6.0)

- **Ingestion lifecycle**: Every ingest passes through the native ingest door
  (`lattice-ingest` → `lattice_knowledge::graph_write`) and tool dispatch so
  `pre_tool`/`post_tool` hooks fire. If `pre_tool` blocks, ingestion honestly
  rejects with `status="blocked"` (enforcing permission gates and sensitive-data
  guards). Python `IngestionPipeline.ingest` established this contract in
  v3.6.0, and v11.6.0 preserved it when moving the door into Rust.
- **Web URL reader** (`/api/browser/read-url`): Allows `http(s)` only and
  rejects loopback, private, link-local, multicast, and reserved addresses
  across all DNS results. Connections pin the validated IP to prevent DNS
  rebinding, re-validate every redirect, and ignore ambient proxy environment
  variables. Enforces a 12-second timeout, a streamed 4 MB cap, and textual
  content types only. Blocked or login-walled pages fail with **422** rather
  than 5xx.
- **Browser tab capture** (`/api/browser/ingest-current-tab`): Payload
  sanitization (strips scripts/styles) plus payload size limit (413). The
  Manifest V3 extension sends **only to `127.0.0.1`** with no cloud endpoint.
- **Portability permissions**: Status reads require a logged-in user; full graph
  export/provenance and **import / backup / restore are admin-only**
  (`require_admin`), since the graph is a machine-wide resource.
- **Workspace context**: MCP graph calls, memory recall, hybrid search,
  garden-note context, and realtime presence bind to the authenticated user and
  their active/allowed workspace. Agent/plugin registry and graph curation
  mutations are admin-only, and MCP environment variable values are never
  returned in API responses. MCP/plugin executions cannot call local
  file/document tools directly and must go through the dedicated approval-token
  path. Document RAG and answer traces are also searched and stored within the
  same workspace scope.
- **Fail-closed KG scope**: If workspace projection lookup fails or a v2 node's
  scope cannot be determined, the node is withheld. Legacy-global data is read
  only on compatibility paths that ask for it with `include_legacy_global`.
- **Accounts and membership**: The personal workspace is shared by every account of the
  computer. Workflows, agent runs, snapshots, timeline events, presence, review items and
  the graph nodes made from them are shown there only to the account that made them.
  Documents, uploads and notes are shared inside a workspace unless they were marked
  `visibility: "private"` when added; then only the account that added them sees them.
  Garden notes cannot be marked and are always shared. A request that
  names an organization workspace in the header, the query or a JSON body needs
  membership; otherwise the answer is 403 `workspace_access_denied`.
- **Restore integrity**: Backup archives are verified against the SHA-256
  digests in `manifest.json` before restore and rejected on any mismatch.

## Agent Tool Sandbox

### `run_command()` Dangerous-Flag Blocking

Uses only a fixed allowlist (`pwd`, `ls`, `find`, `cat`, `head`, `tail`, `wc`,
`rg`) and a sanitized environment. General interpreters (`python`, `node`,
`npm`, `npx`, `sed`), executable paths, absolute paths, `..` traversal,
symlinks escaping the workspace, `rg --pre`, and `find -exec/-delete` are
rejected before execution.

### `edit_file()` Uniqueness Validation

- `old_string` must appear exactly once in the file to succeed
- `replace_all=true` allows replacing all occurrences
- Paths outside the workspace (e.g., `../../../etc/passwd`) are blocked

### `grep()` Binary Directory Exclusion

Automatically skips `node_modules`, `.git`, `venv`, `dist`, and `__pycache__`.

## Audit Logging

- Logs admin session handoff events
- Logs plaintext password migration events: `auth.password.migrated_from_plaintext`
- Records all requests in `server.log`
- Records what a signed organization policy refused: `org_policy_denied`
- A signed organization policy sets how long records stay. Removing old ones keeps the
  hash chain verifiable from the point where it was cut

## Permission Requests

- A request for a local file waits in a queue until an administrator approves or
  denies it in the app. No message about it leaves the machine.
- Lists of waiting requests show an 8-character hint instead of the full
  approval token.
- The permission queue uses atomic writes and POSIX `0600` permissions.

## Telemetry

**None.** All data stays local. No usage telemetry is sent to external servers.

Exceptions: prompts sent to user-configured cloud APIs (OpenAI, Groq, etc.) are
subject to those providers' policies. An organization that manages the machine can
have audit events sent to its own collector, and `ltcai org status` shows where.

## Public Deployment Checklist

- [ ] `LATTICEAI_MODE=public`
- [ ] Set `LATTICEAI_INVITE_GATE_ENABLED=true` and a private
      `LATTICEAI_INVITE_CODE` only when using invite onboarding (or persist the
      auto-generated per-install secret)
- [ ] HTTPS reverse proxy (nginx/Caddy)
- [ ] `LATTICEAI_ENABLE_GRAPH=false` (if not needed)
- [ ] Persistent `/data` volume mount
- [ ] `LATTICEAI_ALLOW_LOCAL_MODELS=false`
- [ ] Block direct public access to port 4825 via firewall (reverse proxy only)

See [public-deploy.md](public-deploy.md) for details.
