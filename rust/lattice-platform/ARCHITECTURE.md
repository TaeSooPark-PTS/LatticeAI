[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../../docs/ko/crates/lattice-platform-ARCHITECTURE.md)

# lattice-platform

In the 41-crate workspace this L3 crate combines agent-free routes, knowledge exchange and durable state. The host mounts its routers directly without loading the agent kernel. Put handlers requiring agent execution in [lattice-platform-agent](../lattice-platform-agent/ARCHITECTURE.md).

## Routes and trust boundaries

- `shell` serves the SPA and redirects. `workspaceos` handles invitations, permissions, features, sessions and realtime updates. Check membership before accessing workspace data.
- `adminops` serves administration, security and metrics. Use `lattice_auth::org_policy` for organization policy and `lattice_auth::audit::append_audit_event` for audit records.
- `modelops` owns model catalogs and setup. It reads host capabilities and the data volume fingerprint through `lattice-sys`. The catalog owns package discovery and connectivity checks.
- `portability`, `network`, `network_boundary`, `multimodal` and `voice` handle archives, sharing and media. Keep boundary checks in `network_boundary_guard`. Apply organization policy before sharing and stage imports for review. Approved graph changes use the single `lattice-knowledge` GraphWriter. Invoke the host cache invalidation hook after database restore. `portability::undo_interrupted_restore` undoes a restore that was cut off and has to run before anything opens the data folder. A state that cannot be saved is an error of the request (`lattice_auth::messages::save_failed`), never a log line behind a success.

## Shared state

`workspace::store::WorkspaceOsStore` owns writes to `workspace_os.json`. Pass the same Arc to `review_queue::GovernanceState` to prevent concurrent handlers from overwriting membership changes. The review ledger and HTTP helpers live in `review_queue`. Agent-dependent review handlers live in L4. `device_identity` and `storage_status` supply identity and backup health checks.

Import modules directly from `lattice_platform`. Existing routes, archive formats, keys and sidecar locations require no migration. From `rust/` run `cargo nextest run -p lattice-platform -p lattice-platform-agent -p lattice-host` to check both sides of the boundary.

## Review and restore storage

The workspace store reads normalized members from borrowed SQLite columns within one snapshot, then moves saved values into the defaults. The writer binds one member at a time inside the existing transaction. Legacy readers and migrations keep the JSON view and its triggers. Pending proposal counts filter a single state snapshot. Checking the review transition and changing the item happen inside the same store mutation. Internal claims are durable and only a completed approval adds the public timeline event. Archive recovery keeps the journal and staged copies together until installation or rollback completes.
