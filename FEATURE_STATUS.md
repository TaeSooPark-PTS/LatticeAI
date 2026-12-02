[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](FEATURE_STATUS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](docs/ko/FEATURE_STATUS.md)

# Lattice AI Feature Status (v15.2.1)

Current release: **15.3.0 — Native Runtime, Living Studio**.

| Capability | Available today |
| --- | --- |
| Add files, folders, or notes | Import documents and local folders. Folder watch picks up changes, and cleanup of vanished files requires confirmation. |
| Keyword, hybrid, and graph search | Keyword search runs in the native host. Hybrid search can combine keyword, embedding, and graph matches. Global GraphRAG uses graph communities. |
| Chat with citations | Connect a supported model to ask questions over sources. Chat can show source citations or abstain when evidence is insufficient. |
| Memory and Brain Explorer | Inspect a source, browse the graph in 2D or 3D, and use Chronicle to see changes over time. |
| Document generation | Rust generates DOCX, XLSX, PPTX, and PDF files. Existing-file edits and deletions go through change proposals. |
| Workflows and agents | Workflow Studio supports visual editing and run inspection. The runtime persists checkpoints, handles approval pauses, and supports role-based multi-agent runs. |
| Local and cloud models | Local execution is the default. Cloud use requires opt-in and applies [egress and workspace controls](docs/TRUST_MODEL.md). |
| Import from other tools | Import local Obsidian vaults, Notion exports, Git logs, and exported mail/calendar files. |
| Image, audio, and video | Opt-in. OCR, vision, transcription, and video processing depend on the configured models or tools. |
| Backups and workspaces | Live data is stored in SQLite. Encrypted `.latticebrain` files support backup and restore. In shared workspaces, uploads are workspace-visible by default unless marked private. |
| App and integrations | Apple Silicon (`.dmg`) and Windows x64 (NSIS `.exe` & `.msi`) desktop apps, local Web Studio, CLI, VS Code and browser extensions, and native MCP. |

See the [architecture map](ARCHITECTURE.md) for implementation, the [model guide](docs/MODEL_POLICY.md) for hardware and engine requirements, and the [roadmap](docs/ROADMAP.md) for planned work.
