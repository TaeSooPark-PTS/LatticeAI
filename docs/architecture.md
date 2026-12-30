[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](architecture.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/architecture-overview.md)

# Lattice AI subsystem overview

The Capture and Brain screens request a folder token first. The app shows the selected path and explains that it will watch for future changes. Only the Allow and connect button redeems the token. Cancelling or switching workspaces discards the request.

Folder imports use the selected workspace header and the authenticated owner. An unchanged file is skipped only within the same scope. The Git source on POST /api/ingestion/interop accepts max_commits between 1 and 1,000 inclusive, with a default of 100. Uploads use a private temporary file until the writer finishes. Forced process termination can leave a temporary file in the operating system’s temporary directory.

A failed non-streaming POST /chat returns HTTP 502. Read error and detail for the cause, response for any partial text and trace_id for the record. For streamed chat, an error frame or the absence of [DONE] means the answer is incomplete. Model preparation requires a done or complete event. If preparation fails without a message from the model, the app shows a recovery prompt and the transport error when available.

Document generation follows the same error contract. The history records
`[stream_error]` with the cause and keeps the last successful draft for
follow-up requests. File generation discards an interrupted attempt before
checking or repairing its format. It retries once. If both attempts fail,
a non-streaming single-file request returns HTTP 400 and writes no file.

For hybrid chat, the provider must signal completion. Anthropic sends
`message_stop`. Gemini includes a nonempty `finishReason` and may include
the last text in that same event. An incomplete provider response cannot
create a knowledge proposal.

Current release: **16.1.3 — Trusted Local Workspace**.

See [Architecture](../ARCHITECTURE.md) for the system diagram and code map.

For deeper subsystem details, see [graph storage](kg-schema.md), [trust and permissions](TRUST_MODEL.md), and [model setup](MODEL_POLICY.md).

## Backup verification and workspace erasure

The backup verify command checks the named file or the latest backup. For a plain ZIP it checks the entry list, attachment count, database SHA-256 and SQLite integrity. A plain ZIP has no signature and returns signature_verified false. Encrypted archives keep their signature checks.

Replace mode saves the graph and all affected sidecar databases before applying changes. On a sidecar error it rolls back the sidecars, graph and attachments. If rollback fails, keep the reported backup paths for recovery. A power loss can interrupt this process.

Workspace erasure removes rejection keys tied to the deleted memories. A key stays if another rejected memory still uses it. Older keys with no surviving memory cannot be attributed to a workspace.

## Native harness and model boundaries

`lattice-harness-api` supplies shared contracts and `lattice-harness` owns orchestration, memory and evaluation. The `lattice-backends`, `lattice-rag`, `lattice-sandbox`, `lattice-computer`, and `lattice-ipc` crates implement model access, retrieval, constrained execution, desktop interaction, and role transport. Unix verifies peer credentials on private role sockets; Windows uses framed, host-local channels rather than socket files or TCP. These are role-isolation boundaries, not promises of OS process separation. Code execution runs through `GovernedSandbox` in `lattice-harness`. It refuses a run (`sandbox_denied`) unless the platform backend enforces filesystem, network, and process-limit isolation: Seatbelt on macOS, bubblewrap plus seccomp-bpf on Linux, or a Job Object plus a per-run AppContainer on Windows. See [Code Sandbox](SANDBOX.md). Embedded engines load under a dedicated lock without blocking status reads, and cancelled loads reset cleanly. The harness is on by default; `LATTICEAI_LEGACY_INFERENCE=1` or `LATTICEAI_HARNESS=0` turns it off for one release. `ExecContext` and `InferenceGateway` define the single model-call path. Both non-streaming and streaming generation in the native model runtime use it while the harness is on (with consumer-abort propagation and mid-stream loop-guard stop); local, OpenAI-compatible and CLI-signed-in cloud chat, including grounded RAG answers, use it through `lattice-chat::ChatInference`; image-bearing MLX requests use it too. `/host/metrics` counts runtime and chat model calls by path (`lattice_inference_calls_total`), so a call that skips the gateway shows up as `direct`. Every HTTP request except health, the metrics scrape and static shell assets is served inside its own `ExecContext`, built from the verified identity before routing. The run id is returned in `x-lattice-run-id`, and the scope is cancelled when the client drops the response early. Chat turns run under that scope, and `lattice_http_exec_contexts_total` counts created, exempt and cancelled scopes.

Text embedding and reranking and the separate shared-space image/text encoders run on ONNX Runtime. The host only loads verified model assets. Indexes identify their model and dimension; rebuild incompatible indexes instead of mixing vector spaces. Keyword retrieval remains available without the text model; the image lane reports degradation when unavailable. The 6-route Python worker only loads and runs MLX models and reports its health; the host does not forward native retrieval to it.
