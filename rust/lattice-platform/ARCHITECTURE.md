[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../../docs/ko/crates/lattice-platform-ARCHITECTURE.md)

# `lattice-platform` — the domain map

Seven domains, one rule: **this crate is the product's surface.** It offers
things; it does not decide whether they are allowed, and it does not own what is
true. Every module lives in the domain that names what it is *for*, and every
domain's `mod.rs` states what belongs in it, what must never go in it, and its
invariants. Read those first — this page is the index, they are the contract.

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

Arrows point **down**, out of this crate: into `lattice-auth` (who is this),
`lattice-agent` (may it run, and what does it do), `lattice-core` (what is true)
and the Python worker over `WorkerSeamClient` (compute). A domain never reaches
sideways into a sibling's internals. Four couplings do cross a domain line, and
each is named in the relevant `mod.rs`: `governance` writes through
`workspaceos`'s single store, `toolsurface` speaks `mcp`'s HTTP vocabulary,
`modelops`' setup reads its own catalog's host probe, and `adminops`' two
readers share `admin`'s one audit writer.

The model catalog obtains memory, CPU topology and OS identity from one `lattice-sys` snapshot per host probe. Platform-specific code in that crate reads system interfaces directly. The snapshot's fingerprint includes the storage device of the data directory. The catalog still owns the response shape, package-manager lookup and connectivity check.

`GET /local/sysinfo` also reads the host through `lattice-sys`. CPU load is the busy share of two CPU tick samples 250 ms apart, and RAM use is total memory minus available memory. It no longer runs `top` or `vm_stat`, so it reports load on Linux and Windows as well as macOS. A platform without these readings still gets zeros and an `error` field.

## Two crates, one surface

`lattice-platform-core` holds the domains that never call the agent kernel:
`shell`, `workspaceos`, `knowledge`, `modelops`, `adminops`, the shared HTTP
reply helpers, and the review-queue core (`GovernanceState`, its store,
request helpers, OS bridge and workflow ledger). It does not depend on
`lattice-agent`, so editing a workspace, admin, model or knowledge module no
longer waits for the agent crate to compile. `lattice-platform` keeps
`toolsurface` and the rest of `governance` (change proposals, automation,
workflow designer, hooks, and the review-queue handlers and router), because
those call the kernel. It re-exports every core module at its old
`lattice_platform::` path, so callers did not change. The edge from
`lattice-platform` to `lattice-platform-core` is an L3 to L3 dependency and
`cargo xtask layers` reports it as the one tracked warning until a port
replaces it. The durable-workflow database file name now lives in
`lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME`, so the backup code in the
core crate no longer reaches into the agent kernel for it. The core crate does
not depend on the retrieval engine either: after an archive restore it calls
`PortabilityState::on_database_restored`, and the host sets that hook to
`native_hnsw::invalidate_db`, so restored vectors are searchable at once.

## Product surface vs kernel vs truth

| crate | question | example |
|---|---|---|
| **`lattice-platform`** | what does the product **offer**? | `POST /api/knowledge-graph/export`, the Review Center, `/setup/scan` |
| `lattice-agent` (kernel) | **may** this run, and what does it **do**? | `block_reason_for_tool`, the loop's gates, the native `write_file` |
| `lattice-core` | what is **true**? | the graph, its one writer, the state files |

A handler here that re-derives "is this allowed" has forked
`lattice_agent::kernel::permission`. A module here that opens the graph directly
has become a second writer. Both are the failure this boundary exists to
prevent. Inference can use direct provider HTTP or the host's allowlisted worker seam. Document imports enter through `lattice-ingest`. Its handlers call `lattice-ingest-core` for native parsing and incremental sync. `lattice-render` owns document export, and the host wires ONNX retrieval through `lattice-rag`. The native computer-use routes receive a host-provided actuator; they do not forward pointer actions to the worker.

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
has exactly one writer — `workspaceos::workspace::store::WorkspaceOsStore` — and
`governance::review_queue::GovernanceState` is a facade over the *same* `Arc`,
not a second copy, preventing last-writer-wins races over a single document.

**…an audit line?** `adminops::admin::append_audit_event`. One appender, one
file, one format; `lattice-chat` and `lattice-host` call into it from outside
rather than growing writers of their own.

## Public API Surface (14.1.1)

`src/lib.rs` exposes only the seven canonical domain modules (`adminops`,
`governance`, `knowledge`, `modelops`, `shell`, `toolsurface`, `workspaceos`)
and `VERSION`. Every caller across `lattice-host`, `lattice-chat`, and
integration tests imports directly from canonical domain paths (e.g.,
`lattice_platform::adminops::admin`,
`lattice_platform::workspaceos::workspace`). Shared HTTP JSON reply, FastAPI 422
validation envelope, localized message detail, and UTC timestamp helpers live in
crate-internal `crate::http_reply` (`src/http_reply.rs`).
