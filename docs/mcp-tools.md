[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./mcp-tools.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/mcp-tools.md)

# MCP Tool Catalog

Current release: **15.9.0 — Lean 28-Crate Core & Native Engine**.

Lattice AI runs as an MCP (Model Context Protocol) server so clients such as
Claude Desktop and Cursor can invoke governed tools directly.

## Connection Setup

The MCP surface is **streamable HTTP JSON-RPC** at `POST /mcp` on the
loopback gateway (default `http://localhost:4825`), paired with the `ltcai mcp-stdio`
CLI bridge for stdio-based MCP clients. Taught task rules also project onto MCP
as `skill.*` tools alongside installed skills.

`claude_desktop_config.json` or Cursor MCP settings:

```json
{
  "mcpServers": {
    "lattice-ai": {
      "url": "http://localhost:4825/mcp"
    }
  }
}
```

Auth is the same session gate as every other product route:

- Loopback install with authentication off → the anonymous local owner (this
  is what a localhost client such as Claude Desktop uses).
- Authentication on → send the `session_token` cookie or
  `Authorization: Bearer <token>`.

Supported JSON-RPC methods: `initialize`, `notifications/initialized`,
`tools/list`, `tools/call`. Unknown methods return `-32601`. Notifications
have no result body (`202`).

Every native tool call goes through the existing tool governor. A governance
refusal is a JSON-RPC error (`-32001`), not a successful tool result.

**Since v12.0.0 `POST /mcp` is inside the OpenAPI product contract.** It is
declared in the gateway's mount table as a **single JSON-RPC envelope
operation** — one path, one method, one request/response shape, with the
method vocabulary above carried in the body rather than in the URL. Through
v11.9.0 it sat outside the contract by design; being outside a contract is not
the same as being safe to leave undescribed, so it is now generated into the
spec like every other product route. Two consequences worth knowing:

- The route is **natively mounted**, so it is answered in-process and never
  proxied to the Python worker — the worker's committed allowlist does not
  carry it, and the gateway forwards nothing that is not on that list.
- The agent loop reaches the same governance. A run's unified tool catalog
  exposes `mcp.<tool>` beside native tools and skills, and dispatching one
  runs the very governance check this endpoint runs. A name the run already
  governs takes the stricter native path instead, so the MCP prefix can never
  be the quieter way to call the same tool.

## Tool List

MCP exposes a **curated, read-oriented** subset of Lattice native tools,
plus each installed skill as a prompt asset. Writes, shell, desktop control,
and remote-install tools are **not** on this surface — use the REST `/tools/*`
routes (with their own approval gates) for those.

### Native (governed)

| Tool | Description | Risk |
|------|-------------|------|
| `list_dir` | Workspace directory listing (sandboxed) | Low |
| `read_file` | Read UTF-8 file inside the workspace (offset/limit) | Low |
| `workspace_tree` | Recursive workspace tree (depth-limited) | Low |
| `grep` | Regular-expression search inside the workspace | Low |
| `knowledge_search` | Search the Knowledge Garden (workspace-scoped, approval policy enforced) | Low |
| `knowledge_tree` | List files in the Knowledge Garden (same policy) | Low |
| `git_status` | Read-only `git status` inside the workspace | Low |

### Skills (prompt assets)

Installed skills from the skills directory appear as `skill.<name>`
(for example `skill.code_review`). `tools/list` serves the parsed
`schema.json` input schema. `tools/call` returns the `SKILL.md` body plus
the input echo — skills are not executables.

Typical names when the repo `skills/` tree is installed:

- `skill.code_review`
- `skill.data_analysis`
- `skill.file_edit`
- `skill.meeting_notes`
- `skill.summarize_document`
- `skill.web_search`
- `skill.weekly_review`

## REST API

The same governed subset is also reachable at `POST /mcp/call`
(`{"action": "...", "args": {}}`) and the existing `/tools/*` routes.

```bash
# MCP JSON-RPC initialize
curl -s -X POST http://localhost:4825/mcp \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'

# MCP tools/call
curl -s -b "session_token=<token>" -X POST http://localhost:4825/mcp \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_dir","arguments":{"path":"."}}}'

# REST sibling (same dispatch)
curl -s -b "session_token=<token>" -X POST http://localhost:4825/mcp/call \
  -H "Content-Type: application/json" \
  -d '{"action":"list_dir","args":{"path":"."}}'

# Full write/exec surface (not on MCP)
curl -s -b "session_token=<token>" -X POST http://localhost:4825/tools/edit_file \
  -H "Content-Type: application/json" \
  -d '{"path": "server.py", "old_string": "old code", "new_string": "new code"}'
```

`run_command` remains a REST-only admin tool. It allows `pwd`, `ls`, `find`,
`cat`, `head`, `tail`, `wc`, `rg` only. Python/Node/npm/npx/sed, shell
operators, executable paths, absolute paths, `..` traversal, workspace-outside
symlinks, `rg --pre`, and `find -exec/-delete` are refused.

## Querying the Tool Catalog

```bash
curl -b "session_token=<token>" http://localhost:4825/mcp/tools
```

`GET /mcp/tools` lists Lattice's native tool catalog (names, descriptions,
governance). `tools/list` on `POST /mcp` is the MCP-shaped list with JSON
Schemas for the curated subset plus skills.

`POST /mcp/install` enables a skill or plugin Lattice can actually flip in
the workspace registry. Remote npm/pip/connector entries return
`{"status":"manual_required", ...}` instead of a blank 404.

The catalogs require authentication and do not return the absolute
`AGENT_ROOT`. MCP/plugin dispatch cannot bypass user, workspace, capability,
or approval policy. Knowledge-garden reads use explicit user/workspace scope.
