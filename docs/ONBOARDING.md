[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./ONBOARDING.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/ONBOARDING.md)

# Lattice AI Onboarding

## Install on a Mac

On an Apple Silicon Mac, download [the current Apple Silicon DMG](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest), open it, and drag **Lattice AI** into **Applications**.

On first launch, choose your language, set up the local owner profile, and download a model suggested for your computer. Open **Sources → Add documents** and pick a file. When it appears in your library, return to chat, ask a question about it, and select a citation to inspect its source.

The chat model is separate from the ONNX search models. Keyword search works without those models. To enable vector or image search, install verified search assets as described in the [model setup guide](MODEL_POLICY.md) and rebuild any index created for another model.

## Web Studio and CLI

For macOS or Linux, the [Developer Quick Start](../README.md#developer-quick-start) builds the native CLI and tests search. The [development guide](DEVELOPMENT.md#run-web-studio-from-source) explains how to start Web Studio locally with the model worker. The [operations guide](OPERATIONS.md) covers running a server and backing up your library.

Current release: **16.2.0 — Trusted Local Workspace**.

The first-run goal is a five-minute path from "I opened the app" to "my Brain
has a source, a question, and proof." This page is the product contract behind
that flow; the UI should make these steps obvious without asking a new user to
read the docs first.

## Five-Minute Flow

1. Wake the Brain and confirm the local owner profile.
2. Let Lattice inspect local model/runtime readiness (`/setup/scan` is a
   real probe). Since 12.0.0 a listed brew/pip/uv item can be installed
   from here, one item at a time and only when the user says so — the
   default is still to show the command rather than run it.
3. Review discovered local models or the model suggested for your memory and runtime. Since 16.2.0, the Local Models Hub automatically discovers existing GGUF, MLX, and Ollama weights read-only across `~/.ltcai/hf-models`, Hugging Face cache, LM Studio, Ollama `/api/tags`, and any custom folders you add (with `~/Downloads` strictly opt-in and never scanned on startup), so you can load weights in place with one click, keep multiple small models resident within your memory budget, or unload any model immediately. The catalog reserves memory for embeddings using the local `lattice-sys` probe. Check the size, destination and external host, then choose **Download and start** once, or **Check and start** for a cached model. **Review setup steps** opens the manual path. You can also skip loading. For supported native engines, FitPlanner checks the actual model manifest at load time and can refuse a model if memory has become scarce.
4. Add one source: upload a file, choose and scan a folder, save a note, or
   capture a browser/source event.
5. Ask one grounded question and inspect the answer proof.
6. Open the Knowledge Graph only when the user wants source-level evidence.
7. Back up the Brain once useful memory exists.

## Product Promises

- The user starts in the Brain, not in an admin dashboard.
- The first screen asks what the user wants to do, then prioritizes one composer,
  a few starters, and recent conversations over scores or system status.
- Chat, Sources, Memory, and Work stay one visible navigation action away on
  desktop and mobile; models and administration do not compete with them.
- Memory starts with search. The connection map appears only when the user asks
  to inspect relationships.
- Empty states suggest one concrete next action without claiming proof that does
  not exist yet.
- Core-service failures show an unavailable/error state and recovery guidance;
  they are never presented as an empty or healthy Brain. Since 12.0.0 every
  route and every heavy panel sits inside an error boundary with a Retry
  action, so one failing panel costs its own card rather than the screen.
- The first source can be added on any model the machine can hold: the agent
  profile is measured on load, and a model that cannot emit a tool call is
  guided through numbered choices instead of failing the run.
- Re-scanning a folder that has not changed is nearly free, so re-indexing is
  a safe habit rather than a cost. A file deleted from disk keeps its memory
  until the user confirms the "Prune Deleted Files" action.
- Upload, note, browser, and message ingestion all converge through the unified
  ingestion pipeline when it is available.
- Workspace-scoped content must not leak or overwrite another workspace's graph
  metadata.
- Advanced runtime, workflow, plugin, and admin surfaces are available, but they
  do not block the first conversation.

## Release Gate

Onboarding is enforced as a release gate, not marketing copy. The current
machine-checkable product readiness report requires this five-minute contract,
the Brain Home surface, setup helpers, graph ingestion tests, and exact release
artifact documentation before the release can be called complete.

## Changes in 15.8.0

Compare the installer SHA-256 with the official release before opening it. Only for a trusted ad-hoc or unsigned build, use System Settings → Privacy & Security → Open Anyway for macOS Gatekeeper or More info → Run anyway for Windows SmartScreen. If organizational policy blocks the file, contact your administrator.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.
