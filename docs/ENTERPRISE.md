[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ENTERPRISE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/ENTERPRISE.md)

# Lattice AI — Enterprise Edition

> **Status:** Unreleased builds of the open-source Community edition can put a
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
  runtime seam. It is never bundled into the Community build.

See [EDITION_STRATEGY.md](EDITION_STRATEGY.md) for the principles that keep this
boundary honest (Community is never crippled to upsell Enterprise).

## The extension seam

The seam moved to Rust with the product server in 11.6.0 and now lives in
[`rust/lattice-platform/src/adminops/admin/enterprise.rs`](../rust/lattice-platform/src/adminops/admin/enterprise.rs):

- `Edition` — `community` (default) or `enterprise`.
- `EnterpriseCapability` — the enum of reserved capabilities (below).
- `CapabilityProvider` — the protocol an Enterprise plugin implements.
- `capability_registry` — a process-wide registry. An Enterprise plugin calls
  `capability_registry.register_provider(...)` at startup. Until then, the
  default `CommunityCapabilityProvider` answers every capability query with
  "Community / disabled".

Community code consults the seam at extension points via
`is_capability_enabled(EnterpriseCapability.X)`. In the Community build this is
always `False`, so the Community code path is taken and nothing is gated off.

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
administrator pinned the key. How to use it, and what it does not cover, is in [OPERATIONS.md](OPERATIONS.md#611-organization-policy-offline-machines-and-fair-shares-unreleased).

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

These are declared in `EnterpriseCapability` so the seam is stable and
discoverable. "Signed policy" marks what a signed organization policy already covers in
Community, and how far.

| Capability | Enum | Summary | Signed policy |
|-----------|------|---------|---------|
| Advanced SSO | `SSO_ADVANCED` | Enforced SSO, session policy, SAML/OIDC federation | — |
| IdP provisioning | `IDP_PROVISIONING` | Entra ID / Okta user & group provisioning | — |
| SCIM | `SCIM` | SCIM 2.0 user/group lifecycle sync | — |
| Advanced RBAC/ABAC | `RBAC_ABAC_ADVANCED` | Custom roles, attribute-based policy beyond the 4 base roles | Rules on API paths; no custom roles |
| Tenant isolation | `TENANT_ISOLATION` | Hard multi-tenant data isolation | Model shares and answer cache per tenant; no separate stores |
| Compliance retention | `COMPLIANCE_RETENTION` | Legal-hold, retention windows, immutable audit | Retention of audit records; no legal hold |
| SIEM export | `SIEM_EXPORT` | Streaming audit/event export to Splunk/Sentinel/etc. | Events sent as JSON to one collector |
| Private VPC | `PRIVATE_VPC` | Private-network / customer-VPC deployment controls | — |
| Air-gapped deployment | `AIR_GAPPED_DEPLOYMENT` | Fully offline install & update channel | Sovereign profile and offline bundles; installing the application stays manual |
| DLP policy | `DLP_POLICY` | Data-loss-prevention scanning & enforcement | — |
| eDiscovery | `EDISCOVERY` | Search, hold, and export for legal discovery | — |
| Admin policy packs | `ADMIN_POLICY_PACKS` | Centrally-managed org policy bundles | One policy per organization |

## How an Enterprise plugin attaches (illustrative)

```python
from latticeai.core.enterprise import (
    Edition,
    EnterpriseCapability,
    capability_registry,
)


class EnterpriseProvider:
    def edition(self) -> Edition:
        return Edition.ENTERPRISE

    def is_enabled(self, capability: EnterpriseCapability) -> bool:
        return capability in MY_LICENSED_CAPABILITIES


# Enterprise package startup:
capability_registry.register_provider(EnterpriseProvider())
```

No code or credentials of a separate Enterprise plugin live in this repository; the
Community build imports none of the above.
