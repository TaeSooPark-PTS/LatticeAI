[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../../docs/ko/crates/lattice-platform-agent-ARCHITECTURE.md)

# `lattice-platform-agent` — the domain map

The platform spans seven domains. This crate owns `governance` and
`toolsurface`. The host imports the remaining routes from
`lattice-platform`, which also owns workspace and review state. The agent kernel
enforces execution policy. The map below groups modules across crates.

```
shell/         the browser's first contact — the SPA shell and every 308
               static_ui · ui_redirects

workspaceos/   the place a person works, and who may be in it
               workspace/ · invitations · permissions · permission_mode
               features · project_sessions · realtime

governance/    work the product does on its own, and the gate in front of it
               review_queue/ · change_proposals · automation/
               workflow_designer/ · hooks/

toolsurface/   every capability the product can reach, and its catalogs
               mcp/ · tools/ · plugins · marketplace · agents/
               agent_registry · computer_use

knowledge/     how graph content crosses a trust boundary
               portability/ · network · network_boundary · voice

modelops/      which model runs here, and getting the machine ready for it
               models_catalog/ · setup/

adminops/      operating the install
               admin/ · security_dashboard/ · funnel_metrics
```

`lattice-platform-agent` depends on `lattice-platform` for shared state and on `lattice-auth` (who is this),
`lattice-agent` (may it run, and what does it do), `lattice-knowledge` (what is true)
and the Python worker over `WorkerSeamClient` (compute). A domain never reaches
sideways into a sibling's internals. Four couplings do cross a domain line, and
each is named in the relevant `mod.rs`: `governance` writes through
the shared `lattice_platform::workspace` store, `toolsurface` speaks `mcp`'s HTTP vocabulary,
`modelops`' setup reads its own catalog's host probe, and `adminops`' two
readers share `admin`'s one audit writer.

The model catalog obtains memory, CPU topology and OS identity from one `lattice-sys` snapshot per host probe. Platform-specific code in that crate reads system interfaces directly. The snapshot's fingerprint includes the storage device of the data directory. The catalog still owns the response shape, package-manager lookup and connectivity check.

`GET /local/sysinfo` also reads the host through `lattice-sys`. CPU load is the busy share of two CPU tick samples 250 ms apart, and RAM use is total memory minus available memory. It no longer runs `top` or `vm_stat`, so it reports load on Linux and Windows as well as macOS. A platform without these readings still gets zeros and an `error` field.

## Platform crate ownership

The host mounts archive, sharing, network-boundary and voice routes from `lattice-platform`. The crate applies organization policy before sharing, stages imports in the review queue, and calls the existing graph writer on approval. After restoring a database it calls the host's cache invalidation hook. Archive formats, key files and sidecar locations use the existing layout.

`lattice-platform` owns the shared workspace store, skill registry helpers, permission resolver, review ledger, review HTTP helpers, device identity, and storage/backup health probes. `lattice-auth` owns organization policies (`org_policy`), audit logging, change proposals and common HTTP response helpers. Audit and knowledge share `lattice_base::store::schema_v15` so auth stays independent of knowledge. Both the knowledge routes and the review/admin handlers use these lower-layer crates directly, so they share the same writer and probes for a data directory without L3-to-L3 dependencies.

The L4 `lattice-platform-agent` handlers use the L3 `lattice-platform` workspace and review APIs at runtime. The latter owns workspace, admin, shell and model routes and has no dependency on the agent kernel.

## Product surface vs kernel vs truth

| crate | question | example |
|---|---|---|
| **`lattice-platform-agent`** | which agent operations can users request? | Review Center, workflow designer, MCP tools |
| `lattice-agent` (kernel) | **may** this run, and what does it **do**? | `block_reason_for_tool`, the loop's gates, the native `write_file` |
| `lattice-knowledge` | what is **true**? | the graph, its one writer, the state files |

A handler here that re-derives "is this allowed" has forked
`lattice_agent::kernel::permission`. A module here that opens the graph directly
has become a second writer. Both are the failure this boundary exists to
prevent. Inference can use direct provider HTTP or the host's allowlisted worker seam. Document imports enter through `lattice-ingest`. Its handlers call `lattice-ingest-pipeline` for native parsing and incremental sync. `lattice-render` owns document export, and the host wires ONNX retrieval through `lattice-rag`. The native computer-use routes receive a host-provided actuator; they do not forward pointer actions to the worker.

## Where do I add…

**…a new route family?** A new module in the domain that names its subject, with
`MOUNTED: &[(&str, &str)]` listing its (method, path) pairs and a
`router(state) -> Router` factory; then mount the factory in `lattice-host`'s
`gateway/product.rs`. One module owns exactly one family, so two work packages
never edit the same file. `lattice-host` asserts the union of every `MOUNTED`
has no duplicates *before* the router is built, so a double-mount is a named
assertion rather than a panic in a constructor. If the route is a **page
shell**, it is a 308 in `shell/ui_redirects` instead — except `GET /plugins/sdk`,
which carries its own `require_user` and is therefore `toolsurface::plugins`'.

**…a new tool?** `toolsurface/tools/`, in the file named for what it *touches*
(`fs`, `shell`, `knowledge`, `downloads`, `meta`), plus its class in
`tools::governance_for`, which `lattice-host` reads from outside the crate.
Filesystem writes go through `lattice_agent::tools::sandbox::Workspace` so the agent's
`write_file`, `/tools/write_file` and an approved change proposal share one path
policy. A tool that runs *inside an agent turn* is not added here at all — its
handler is `lattice_agent::tools`, and this crate only exposes it over HTTP.

**…a workflow node, a hook, or a review-item type?** `governance/`. Whatever
stages a change carries its base SHA: an approval whose base no longer matches
is a **409**, never a merge and never a silent overwrite.

**…state?** Through the family that already owns the file. `workspace_os.json`
has exactly one writer — `lattice_platform::workspace::store::WorkspaceOsStore` — and
`lattice_platform::review_queue::GovernanceState` is a facade over the *same* `Arc`,
not a second copy, preventing last-writer-wins races over a single document.

**…an audit line?** `adminops::admin::append_audit_event`. One appender, one
file, one format; `lattice-chat` and `lattice-host` call into it from outside
rather than growing writers of their own.

## Public API Surface (14.1.1)

`lattice-platform-agent`'s `src/lib.rs` exposes its own `governance` and `toolsurface` domain modules and `VERSION`. The agent-free domain modules (`adminops`, `modelops`, `shell`, `workspaceos`) and the knowledge routes (`multimodal`, `network`, `network_boundary`, `portability`, `voice`) are imported directly from `lattice-platform`. Shared HTTP JSON reply, FastAPI 422 validation envelope, localized message detail, and UTC timestamp helpers live in `lattice_auth::http_reply`.
