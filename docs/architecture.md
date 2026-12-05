[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](architecture.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/architecture-overview.md)

# Lattice AI subsystem overview

Current release: **15.4.0 — Teach by Example**.

See [Architecture](../ARCHITECTURE.md) for the system diagram and code map.

For deeper subsystem details, see [graph storage](kg-schema.md), [trust and permissions](TRUST_MODEL.md), and [model setup](MODEL_POLICY.md).

## Native harness and model boundaries

`lattice-harness-api` supplies shared contracts and `lattice-harness` owns orchestration. The `lattice-backends`, `lattice-rag`, `lattice-memory`, `lattice-sandbox`, `lattice-computer`, and `lattice-ipc` crates implement model access, retrieval, memory/evaluation, constrained execution, desktop interaction, and role transport. Unix verifies peer credentials on private role sockets; Windows uses framed, host-local channels rather than socket files or TCP. These are role-isolation boundaries, not promises of OS process separation. Code execution runs through `GovernedSandbox` in `lattice-harness`. It refuses a run (`sandbox_denied`) unless the platform backend enforces filesystem, network, and process-limit isolation: Seatbelt on macOS, bubblewrap plus seccomp-bpf on Linux, or a Job Object plus a per-run AppContainer on Windows. See [Code Sandbox](SANDBOX.md). Embedded engines load under a dedicated lock without blocking status reads, and cancelled loads reset cleanly. The harness is on by default; `LATTICEAI_LEGACY_INFERENCE=1` or `LATTICEAI_HARNESS=0` turns it off for one release. `ExecContext` and `InferenceGateway` define the single model-call path. Both non-streaming and streaming generation in the native model runtime use it while the harness is on (with consumer-abort propagation and mid-stream loop-guard stop); local, OpenAI-compatible and CLI-signed-in cloud chat, including grounded RAG answers, use it through `lattice-chat::ChatInference`; image-bearing MLX requests use it too. `/host/metrics` counts runtime and chat model calls by path (`lattice_inference_calls_total`), so a call that skips the gateway shows up as `direct`.

Text embedding and reranking and the separate shared-space image/text encoders run on ONNX Runtime. The host only loads verified model assets. Indexes identify their model and dimension; rebuild incompatible indexes instead of mixing vector spaces. Keyword retrieval remains available without the text model; the image lane reports degradation when unavailable. The 6-route Python worker only loads and runs MLX models and reports its health; the host does not forward native retrieval to it.
