[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](architecture.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/architecture-overview.md)

# Lattice AI subsystem overview

Current release: **15.1.0 — Native Runtime, Living Studio**.

See [Architecture](../ARCHITECTURE.md) for the system diagram and code map.

For deeper subsystem details, see [graph storage](kg-schema.md), [trust and permissions](TRUST_MODEL.md), and [model setup](MODEL_POLICY.md).

## Native harness and model boundaries

`lattice-harness-api` supplies shared contracts and `lattice-harness` owns orchestration. The `lattice-backends`, `lattice-rag`, `lattice-memory`, `lattice-sandbox`, `lattice-computer`, and `lattice-ipc` crates implement model access, retrieval, memory/evaluation, constrained execution, desktop interaction, and role transport. Role sockets do not by themselves imply separate OS processes. The host gates the optional harness with explicit configuration.

Text embedding and reranking and the separate shared-space image/text encoders run on ONNX Runtime. The host only loads verified model assets. Indexes identify their model and dimension; rebuild incompatible indexes instead of mixing vector spaces. Keyword retrieval remains available without the text model; the image lane reports degradation when unavailable. Python retains selected model management and compute, not the torch retrieval stack.
