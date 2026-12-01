[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](MINIMAL_MENTAL_MODEL.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/MINIMAL_MENTAL_MODEL.md)

# Lattice AI in your first 30 minutes

## 1. Host vs Worker

Start with `lattice-host`. The Rust host serves the product API and Web Studio, applies request policy, and owns workspace state. It calls `latticeai.worker_app` over a loopback connection for tasks such as model loading and transcription. Text embedding and reranking run natively in the host through ONNX Runtime. The host can ingest Markdown and run keyword search with the worker disabled. [Architecture](../ARCHITECTURE.md)

## 2. Single-writer Knowledge Graph

Send graph mutations through `GraphWriter`. The host serializes writes and keeps the committed graph and its derived views in sync. The generation epoch identifies the active graph generation. When a restore or reprojection changes generation, refresh generation-bound state before using it again. [Graph schema](kg-schema.md) · [Subsystems](architecture.md)

## 3. PermissionMode and NetworkBoundary

`PermissionMode` controls what an agent can do in a workspace. The default `strict` gates sensitive actions and stages edits to existing files for review. `trusted` can apply ordinary edits automatically and still gates destructive actions. `bypass` allows destructive workspace actions with audit logging. `NetworkBoundary` independently governs outbound access. It defaults to `local_only`. [Permission modes](PERMISSION_MODE.md) · [Security](../SECURITY.md)

## 4. Proposal-First and Review Center

In `strict` mode, stage edits and deletions of existing user content as proposals. The Review Center shows the proposed change and lets the user approve or reject it. Approval applies the reviewed change. The Review Center also receives agent outcomes that could not be verified. [Trust model](TRUST_MODEL.md)

## 5. Adaptive Agent Harness

The host probes how well the selected model follows the action format and chooses a `standard`, `compact`, or `guided` profile from that result. All profiles use the same tool permissions and outcome verification. The loop trace records model calls, format repairs, tool results, and retries. [Subsystems](architecture.md) · [Harness benchmark](ADAPTIVE_HARNESS_BENCHMARK.md)
