[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ENTERPRISE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/ENTERPRISE.md)

# Lattice AI — Enterprise Edition

> **Status:** The open-source Community edition can put a
> signed organization policy in force. That covers part of the capabilities below,
> as the table says. The rest is an extension seam without an implementation. A
> machine without such a policy behaves as before.

Lattice AI follows an **open-core** model:

- **Community** (this repository, MIT) is fully functional on its own: local
  models, knowledge graph, Personal and Organization workspaces, roles,
  snapshots, durable context, AI pipelines, multi-agent workflows, skills, the
  auditable timeline, and the full v2 workspace platform (Plugin SDK, Workflow
  Designer, Multi-Agent Runtime, Realtime Collaboration).
- **Enterprise** is a separately-distributed plugin that attaches advanced,
  organization-scale governance and deployment capabilities through a stable
  seam. It is never bundled into the Community build and does not exist yet.

See [EDITION_STRATEGY.md](EDITION_STRATEGY.md) for the principles that keep this
boundary honest (Community is never crippled to upsell Enterprise).

## Workspace operations

Agent edits and pack files resolve the verified account and workspace again at approval. A shared folder requires current write membership. A changed root or lost tenant access stops application. Regenerate old proposals whose base cannot be established. Keep the host stopped during offline repair or upgrade restoration and preserve the data folder, journal and snapshots if recovery reports an error.

## The extension seam

The Community build has a list of reserved capabilities and reports each as off. There is
no code yet with which a separate plugin could register itself or turn one on. The names
below are what such a plugin would have to use.

- [`enterprise.rs`](../rust/lattice-platform/src/adminops/admin/enterprise.rs) builds the
  admin views: `poc_overview`, the SIEM preview `siem_export_stub` and `build_siem_export`.
- [`deps.rs`](../rust/lattice-platform/src/workspaceos/workspace/deps.rs) builds the edition
  that the workspace reports.

No Community feature looks at this list, so nothing is held back because a capability is
off.

The live edition + capability matrix is exposed at `GET /workspace/editions`,
surfaced in the workspace summary (`GET /workspace/os` → `edition`), and
shown in the Enterprise Admin UI at `/admin#enterprise`.

Community also exposes descriptive admin surfaces at `GET /admin/enterprise`
and `GET /admin/enterprise/siem-export`: they show policy/export/envelope
shapes. Without a signed policy they report every capability disabled, and no event
leaves the machine. With one they report as enabled what the policy uses.

## The signed organization policy

An organization signs one policy with its own key and installs it on its machines. It
then binds every account there: allowed models, cloud models, outside hosts, API paths
by role, tenant, mail domain and hour, how long audit records stay, where they are
sent, and the share of each tenant. An older policy cannot come back, and a
damaged one closes the machine instead of opening it. So does a missing one where the
administrator pinned the key. How to use it, and what it does not cover, is in [OPERATIONS.md](OPERATIONS.md#611-organization-policy-offline-machines-and-fair-shares).

## Storage boundary (SQLite primary, PostgreSQL/pgvector export target)

`lattice-host` uses local **SQLite** (`knowledge_graph.sqlite`, WAL mode + FTS5)
as its single authoritative runtime store:

- Setting `LATTICEAI_STORAGE_ENGINE=postgres` on `lattice-host` fails closed at
  startup instead of silently writing to SQLite while claiming Postgres is active.
- `POST /api/brain/storage/migrate-postgres` and `POST /api/brain/storage/postgres/docker`
  prepare schema/row assessments and Compose manifests cleanly in Community.
  No live SQLite-to-PostgreSQL/pgvector export ships: the Python
  `lattice_brain.storage.postgres_migration` utility was removed with
  `lattice_brain/` in 15.3.0. Use an encrypted `.latticebrain` archive for a
  full portable snapshot.

## Enterprise capability roadmap

The API reports these names. "Signed policy" marks what a signed organization policy already covers in
Community, and how far.

| Capability | Name | Summary | Signed policy |
|-----------|------|---------|---------|
| Advanced SSO | `sso_advanced` | Enforced SSO, session policy, SAML/OIDC federation | — |
| IdP provisioning | `idp_provisioning` | Entra ID / Okta user & group provisioning | — |
| SCIM | `scim` | SCIM 2.0 user/group lifecycle sync | — |
| Advanced RBAC/ABAC | `rbac_abac_advanced` | Custom roles, attribute-based policy beyond the 4 base roles | Rules on API paths; no custom roles |
| Tenant isolation | `tenant_isolation` | Hard multi-tenant data isolation | Model shares and answer cache per tenant; no separate stores |
| Compliance retention | `compliance_retention` | Legal-hold, retention windows, immutable audit | Retention of audit records; no legal hold |
| SIEM export | `siem_export` | Streaming audit/event export to Splunk/Sentinel/etc. | Events sent as JSON to one collector |
| Private VPC | `private_vpc` | Private-network / customer-VPC deployment controls | — |
| Air-gapped deployment | `air_gapped_deployment` | Fully offline install & update channel | Sovereign profile and offline bundles; installing the application stays manual |
| DLP policy | `dlp_policy` | Data-loss-prevention scanning & enforcement | — |
| eDiscovery | `ediscovery` | Search, hold, and export for legal discovery | — |
| Admin policy packs | `admin_policy_packs` | Centrally-managed org policy bundles | One policy per organization |
| Graph promotion review | `graph_promotion_review` | Organization-wide review before knowledge is promoted | — |

No code or credentials of a separate Enterprise plugin are in this repository.
