[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./PERMISSION_MODE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/PERMISSION_MODE.md)

# Permission Mode

Frontier agents expose an autonomy dial. LatticeAI maps the same idea onto
the tool registry and the change governor without discarding fail-closed defaults.

## Reviewing the exact change

Open the full file from an inline proposal, the pending proposals panel or a review card. Collapsing the preview releases the rendered text. The server computes the preview from the verified base and proposed text. Missing base fields, a changed file or a snapshot over 400,000 bytes requires a new review. Use a secure browser context for hashing. If the replacement was created but closing the old proposal failed, retry closing it from the same card. The new ID is retained while the card remains open.

Approval records a claim before writing. A workspace file lock serializes review changes made by separate store instances. Concurrent dismissal cannot override it. A retry can finish a recorded application without writing again. If an interrupted document edit or move has no completion receipt, inspect the files and pending undo proposals before proceeding.

## Modes

| Mode | Workspace writes | Knowledge reads | Exec / desktop control | Mutations |
|------|------------------|-----------------|------------------------|-----------|
| **strict** (default) | approval / proposal | gated | gated | Review proposals |
| **trusted** | auto | auto | gated | auto-apply + audit |
| **bypass** | auto | auto | auto (workspace) | auto-apply + audit |

Hard circuit breakers always apply: destructive risk, `rm -rf /` / `~`,
blocked path prefixes, binary overwrite without proposal support.

For a proposal-capable mutation, the agent kernel decides whether the chosen mode can apply it directly or requires a proposal. A direct application does not create a second, orphaned proposal. Circuit breakers, workspace limits and tool authorization still apply.

## API

```http
GET  /api/permission-mode
GET  /api/permission-mode/catalog
POST /api/permission-mode
{"mode": "trusted"}
{"mode": "bypass", "acknowledge_risk": true}
```

Scope: optional `workspace_id` query/body or `X-Workspace-Id` header.
Per-workspace overrides per-user; both override the process default.

The settings route defaults to `strict` if there is no stored override.

## UI

`PermissionModePanel` renders in **Settings → Autonomous Actions** (`SystemPage`
settings tab; the section was called "Agent Autonomy" before 10.5.0). The same
dial is reachable on the home screen through `BrainQuickControls`.

It still renders whatever modes the catalog `/api/permission-mode/catalog`
returns rather than a hardcoded list, so a mode added server-side appears with
no frontend change. Since 10.5.0 the *wording* is no longer taken from the
server for modes the app knows: `frontend/src/lib/permissionCopy.ts` maps mode
id → plain-language label and summary (`strict` → Ask first, `trusted` →
Mostly autonomous, `bypass` → Almost everything autonomously), and both surfaces
read that one module so the dial cannot be named two ways. The server's own
localized label is the fallback for an id the map does not know — renaming a
mode server-side therefore changes the UI only for ids the app has no copy for.

The apply button stays disabled until

* a *different* mode is selected, and
* for a mode whose catalog entry sets `requires_ack`, the risk acknowledgement
  is ticked — the same condition the server enforces, so the UI never sends a
  request it knows will be refused.

A failed change is surfaced with the server's own message; the panel never
reports success it did not get.

## Scope and code map

The native settings route derives the caller from the host's authentication state. It reads the workspace override first, then the user override, then its default. `lattice-host` mounts this route using the configured data directory. The native agent kernel separately resolves the effective mode for the run; plan and execution gates use that value. This is not a Python worker permission service.

| Module | Role |
| --- | --- |
| `rust/lattice-agent/src/kernel/mode.rs` | Native mode table |
| `rust/lattice-agent/src/kernel/permission.rs` and `kernel/breaker.rs` | Ordered approval decisions and mode-invariant circuit breakers |
| `rust/lattice-agent/src/kernel/agentloop/{planning.rs,gates.rs}` | Run plan and execution gates |
| `rust/lattice-platform/src/workspaceos/permission_mode.rs` | Settings routes and atomic `permission_mode.json` persistence |
| `rust/lattice-platform-agent/src/toolsurface/tools/shell.rs` | Native command surface applies the kernel circuit breaker before dispatch |
| `frontend/src/components/PermissionModePanel.tsx` and `frontend/src/lib/permissionCopy.ts` | Settings UI and wording |

## AGENTS.md note

Under **strict**, the existing rule holds: never mutate existing user content
directly — stage proposals. Under **trusted** / **bypass**, the user has
explicitly raised autonomy; mutations auto-apply with audit, circuit breakers
still deny destructive system actions.
