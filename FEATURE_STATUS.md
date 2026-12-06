[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](FEATURE_STATUS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](docs/ko/FEATURE_STATUS.md)

# Lattice AI Feature Status (v15.5.0)

Current release: **15.5.0 — Peak Local Engine**.

| Capability | Available today |
| --- | --- |
| Add files, folders, or notes | Import documents and local folders. Folder watch picks up changes, and cleanup of vanished files requires confirmation. An interrupted folder import resumes from its last saved page instead of starting over. PDFs are classified per page as text, scanned, mixed, or empty (including text inside nested form objects and garbled glyphs), and scanned pages are routed to a configured OCR provider. No OCR engine ships with the app. |
| Keyword, hybrid, and graph search | Keyword search runs in the native host. Hybrid search can combine keyword, embedding, and graph matches. Global GraphRAG uses graph communities. |
| Chat with citations | Connect a supported model to ask questions over sources. Chat can show source citations or abstain when evidence is insufficient. |
| Memory and Brain Explorer | Inspect a source, browse the graph in 2D or 3D, and use Chronicle to see changes over time. Harness memory promotions and supersessions wait in a review queue instead of applying automatically. Saved collections report what changed since their last run. |
| Document generation | Rust generates DOCX, XLSX, PPTX, and PDF files. Workbooks can hold several sheets, exact fixed-point values, and an Evidence sheet. Existing-file edits and deletions go through change proposals. |
| Teach by example | Correct a draft's fields to build a versioned task spec. Rules activate only after their trial cases pass, runs pin a revision, and **Work → Recipes → Taught tasks** rolls back to the previous active revision. Unsupported fields stay undecided, and instructions inside documents are refused as rules. Active rules are `skill.*` tools in agents, the harness, and MCP. |
| What-if and numbers | `/api/brain/whatif` computes break-even points and rankings with exact decimals and holds back mismatched units or currencies. Grounding normalizes thousands separators, Korean unit multipliers such as ten thousand and hundred million, and accounting negatives, and accepts computed receipts as evidence. |
| Workflows and agents | Workflow Studio supports visual editing and run inspection. The runtime persists checkpoints, handles approval pauses, and supports role-based multi-agent runs. A durable run can hand off to another model through a checksummed checkpoint of completed steps, open questions, evidence, and approval receipts. Weak models get a numbered-menu tool mode that refuses to invent missing arguments. |
| Local and cloud models | Local execution is the default. Cloud use requires opt-in and applies [egress and workspace controls](docs/TRUST_MODEL.md). |
| Import from other tools | Import local Obsidian vaults, Notion exports, Git logs, and exported mail/calendar files. |
| Image, audio, and video | Opt-in. OCR, vision, transcription, and video processing depend on the configured models or tools. |
| Backups and workspaces | Live data is stored in SQLite. Encrypted `.latticebrain` files support backup and restore, and now also carry the durable-workflow and harness-memory databases plus ledger row counts. In shared workspaces, uploads are workspace-visible by default unless marked private, and private uploads keep their structure nodes private. |
| Code execution sandbox | Agent code runs only under an enforced OS sandbox: Seatbelt on macOS, bubblewrap with seccomp-bpf on Linux, and a Job Object with a per-run AppContainer on Windows. The harness refuses runs it cannot isolate, and `GET /harness/status` reports readiness. See [Code Sandbox](docs/SANDBOX.md). |
| Engine On/Off & Local Inference | `mlx`, `llama_cpp`, `ort`, `whisper`, and `pdfium` report memory and can be switched on or off. The Rust harness (`ExecContext`, `InferenceGateway`, sealed `HarnessRouter`) is enabled by default. Local `llama.cpp` runs build 12977 (`1.1.1`) with hardware-measured `FitPlanner` gating, `ngram-simple` speculative decoding, multimodal Qwen4 35B A3B (automatic Engram SSD lazy offload, split-GGUF filtering, and header-verified companion `--lora`), and `lattice-engine` FFI sidecar support. The MLX worker supports `mlx_lm` prompt caching (−58.8% warm TTFT p50 on M5), `mlx_vlm` APC, and full sampling. Unloading the last llama.cpp or vLLM model stops the server process the host started. |
| App and integrations | Apple Silicon (`.dmg`) and Windows x64 (NSIS `.exe` & `.msi`) desktop apps, local Web Studio, CLI, VS Code and browser extensions, and native MCP. |

See the [architecture map](ARCHITECTURE.md) for implementation, the [model guide](docs/MODEL_POLICY.md) for hardware and engine requirements, and the [roadmap](docs/ROADMAP.md) for planned work.
