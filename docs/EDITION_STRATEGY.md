[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./EDITION_STRATEGY.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/EDITION_STRATEGY.md)

# Lattice AI — Edition Strategy (Open Core)

This document records the principles behind the Community / Enterprise split so
the boundary stays predictable for contributors and users.

## Editions

- **Community** — this repository, MIT licensed. Local-first **AI workspace
  platform**: local models, knowledge graph, Personal **and** Organization
  workspaces, role-based membership, snapshots, durable context, AI pipelines,
  multi-agent workflows, skills, the auditable timeline, and the full v2
  platform — **Plugin SDK**, **Workflow Designer**, **Multi-Agent Runtime**, and
  **Realtime Collaboration**. Community is a complete product.
- **Enterprise** — a separately-distributed plugin adding organization-scale
  governance, identity, compliance, and deployment capabilities. Distributed and
  licensed separately. See [ENTERPRISE.md](ENTERPRISE.md).

## Principles

1. **Community is never crippled.** No existing Community feature is removed,
   throttled, or gated to push Enterprise. The API reports whether an *Enterprise*
   capability is available, and in the open build the answer is `false`. No Community
   code path depends on that answer.
2. **One repository, no fork.** The Community repository contains no Enterprise
   implementation and imports no Enterprise code. The code with which a separate plugin
   could attach itself is not written yet.
3. **Capabilities are declared, not hidden.** `GET /workspace/editions` lists the reserved
   capabilities. A signed organization policy covers part of some of them; see
   [ENTERPRISE.md](ENTERPRISE.md).
4. **Local-first stays the default.** Enterprise adds options (tenant isolation,
   air-gapped deployment, SIEM export); it does not move the default experience
   off the user's machine.
5. **Graceful by default.** When plugins can attach, one that is missing or misbehaves
   must not break a Community request.

## What lives where

| Concern | Community (this repo) | Enterprise (separate) |
|--------|------------------------|------------------------|
| Personal & Organization workspaces | ✅ | — |
| Base roles (owner/admin/member/viewer) | ✅ | — |
| Snapshots / durable context / AI pipelines / multi-agent workflows / skills | ✅ | — |
| Plugin manifests, and packs that run in a sandbox | ✅ | RBAC/ABAC over plugin permissions |
| Workflow Designer (build, run, history, scheduled drafts) | ✅ | Org approval gates |
| Multi-Agent Runtime 2.0 (roles/handoff/retry) | ✅ | Policy-bounded autonomous runs |
| Realtime Collaboration (presence) | ✅ | Cross-tenant fan-out, retention |
| Audit timeline (local) | ✅ | — |
| List of reserved capabilities | ✅ (declares) | ✅ (implements) |
| SSO/SCIM/IdP provisioning | name only | ✅ |
| Tenant isolation, compliance retention, eDiscovery | part, by signed policy; no eDiscovery | ✅ |
| SIEM export, DLP, admin policy packs | part, by signed policy; no DLP | ✅ |
| Private VPC / air-gapped deployment | offline bundles; no VPC controls | ✅ |

## Detecting edition at runtime

- `GET /workspace/editions` → edition + per-capability matrix.
- `GET /workspace/os` → `edition` block in the workspace summary.
- `/admin#enterprise` → Admin policy, audit export, SIEM preview,
  organization settings, and capability status UI.
- `GET /admin/enterprise` and `GET /admin/enterprise/siem-export` → descriptive
  Community-safe Enterprise surfaces for integrations.

In the Community build all of the above report `community`. Every capability is `false`,
except that the `/admin/enterprise` routes report what a signed policy uses.
