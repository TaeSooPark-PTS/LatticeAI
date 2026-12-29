[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../docs/ko/VSCODE_EXTENSION.md)

# Lattice AI — VS Code Extension

**Extension for the local-first Digital Brain that keeps your knowledge durable across any AI model.**

[![VS Code Marketplace](https://img.shields.io/badge/VS%20Code%20Marketplace-Install-blue?logo=visualstudiocode)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![License](https://img.shields.io/badge/license-MIT-green)](../LICENSE)

Lattice AI connects VS Code, Cursor, and VSCodium to your local-first Digital
Brain. Use it to send files into durable Brain context, work with Brain-backed
chat, run model workflows, and trigger coding actions from the editor.

Changing servers clears the previous authorization while the extension looks up the new endpoint. Only the latest selection can install the address and credential together. Let the connection finish before retrying a document report. This change requires no migration of SecretStorage entries.

## Current Release

**16.1.2 — Trusted Local Workspace**

The extension rechecks credentials on connection and prevents unapproved or interrupted operations from reporting success. The host owns the saved network and workspace policies.

Lattice AI 16.1.1 moved the libraries for signatures, JSON and fonts to versions without known vulnerabilities. The **Trusted Local Workspace** line makes what the app stores, runs and sends easier to check. Agent runs can be taken back and each changing step is proven in the audit chain. The Library lists 47 signed packs that run in a sandbox on macOS and Linux. Voice conversations and meeting notes run on the computer. A decision ledger, questions about a past day and what-if branches keep the evidence as it was. The data folder can be encrypted and two of your own computers can be paired. The Brain store moves to `KG_DB_FORMAT_VERSION = 5`: an older store is copied and the copy verified before the upgrade, and 16.0.0 cannot open an upgraded store. The extension checks open files as soon as the editor starts, has a sidebar of its own, and can tell the app which file is in front, without its text, once you turn that on. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

**The core protocol remains backward-compatible.** Sync, status, recall, staged proposals, `POST /agent` with `stream:true`, and `strict` / `trusted` / `bypass` travel over the wire as before; cloud escalation and MCP live on the host, not in the editor.

The extension connects your editor to the same local-first Digital Brain, explicit consent gates, replaceable model workflow (`MLX-VLM` / `llama.cpp` / `Ollama` / `LM Studio` / optional cloud), and proposal-first Review Center used by the desktop and web app.

## Quick Start

Install and start the Lattice AI Rust host using either the Desktop App or the npm CLI:

1. **Desktop App (recommended)**: Download the macOS `.dmg` or Windows installer from [GitHub Releases](https://github.com/TaeSooPark-PTS/LatticeAI/releases) and launch Lattice AI.
2. **CLI via npm**:

```bash
npm install -g ltcai
ltcai
```

Optional Apple Silicon MLX local-model worker:

```bash
pip install "ltcai[local]"
```

Then install the extension:

- [VS Code Marketplace: parktaesoo.ltcai](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
- [Open VSX: parktaesoo.ltcai](https://open-vsx.org/extension/parktaesoo/ltcai)

Unless you set `ltcai.serverUrl`, VS Code reads `~/.ltcai/host.json` and connects to the recorded loopback port. It uses `http://127.0.0.1:4825` only as a fallback. Review and approval links use the active connection. Discovery ignores remote origins and mismatched ports. Set a remote URL explicitly and confirm the connection before sending requests.

## What It Adds

| Area | Description |
| --- | --- |
| Chat panel | Work with local or cloud models using workspace and graph context |
| Current file actions | Ask, edit, explain, refactor, and generate tests from the active file |
| Send To Lattice | Send the current file or selection into workspace workflows |
| Sync status | See whether the editor is connected, indexing, synced, or offline |
| Model workflows | Load, switch, and use model choices managed by Lattice AI |
| Knowledge Graph | Use graph-backed context from files, notes, screenshots, and conversations |
| Multi-agent workflow | Start planner/executor/reviewer style coding workflows |
| Local-first workspace | Keep personal work local while supporting organization workspace patterns |
| Native v4 app | Use `/app` as the primary product shell |

## Commands

| Command | Shortcut | Description |
| --- | --- | --- |
| Lattice AI: Open Chat | `Cmd+Shift+A` | Open the workspace chat panel |
| Lattice AI: Edit Selection | `Cmd+Shift+E` | Rewrite selected code |
| Lattice AI: Load Model | `Cmd+Shift+M` | Pick a local or cloud model |
| Lattice AI: Explain Selection | Right-click menu | Explain selected code |
| Lattice AI: Refactor Selection | Command palette | Refactor selected code |
| Lattice AI: Generate Tests | Command palette | Generate focused tests |
| Lattice AI: Send To Lattice | Command palette | Record file context in Lattice AI |
| Lattice AI: Ask About Current File | Command palette | Ask with current file context |
| Lattice AI: Show Sync Status | Command palette / status bar | Inspect the editor-to-app bridge state |
| Lattice AI: Generate Terminal Command | Right-click menu | Generate a shell command |
| Lattice AI: Save to Knowledge Garden | Right-click menu | Save a snippet or note |

## Model Workflow

Lattice AI supports local and cloud model choices:

- MLX-VLM on Apple Silicon for current multimodal local models, with MLX-LM
  retained as a text fallback only for standard Gemma 4 metadata.
- LM Studio, vLLM, llama.cpp, and Ollama-compatible local paths.
- OpenAI, OpenRouter, Groq, Together AI, and OpenAI-compatible endpoints.
- Model cards disclose maker country, maker company, run mode, internet usage,
  model name, HF verification status, download/load strategy, and hardware fit.

## Lattice AI Activity Bar

- **Brain Chat** streams answers from the selected model. Click the file pill to attach the active file. Press Enter or Cmd+Enter to send and Shift+Enter for a newline. Use **Stop Streaming**, **Copy code**, or **Insert code** as needed.
- **Proposals & Approvals** shows pending server proposals, paused agent runs, and file overwrites staged by **Create File**. Inspect the diff or plan before approving or rejecting. Local overwrite proposals last for the editor session. Approval applies the reviewed text as an editor edit that you can save.
- **Brain Memories & Artifacts** opens saved memory text and files from the latest agent run. The editor's **Lattice AI** context menu offers Explain, Refactor, Generate Tests, Ask Brain, and Save Selection to Brain. Explain is also available as a quick fix on a selection.

## Settings

Confirm the displayed origin before using a non-default server or changing the destination. An approved server receives workspace requests and the saved token. Declining leaves the extension disconnected. Changing the URL or token clears pending approval tokens and invalidates in-flight agent and chat streams.

| Setting | Default | Description |
| --- | --- | --- |
| `ltcai.serverUrl` | `http://127.0.0.1:4825` | Lattice AI workspace URL |
| `ltcai.autoLoadModel` | `false` | Load the default model on extension activation |
| `ltcai.defaultModel` | empty | Optional default model id |
| `ltcai.checkDocuments` | `false` | Tell Lattice which file is open, so that it never types where text can run as a command |

With `ltcai.checkDocuments` on, the window in front reports the address, version and SHA-256 of the open file, whether the folder is trusted, and whether a terminal, notebook or debugger is open. The text is not sent. With the editor and browser connector pack on, Lattice then refuses to type while one of those is open, into files that run when they are saved, such as `tasks.json`, and into files that lie elsewhere than their address says. Only your user settings can switch it on, so a project cannot.

Use **Lattice AI: Set Auth Token** to store your Bearer token in VS Code SecretStorage. An empty value clears the saved token, and `LATTICEAI_API_TOKEN` remains an environment fallback. Activation migrates the legacy `ltcai.authToken` setting. **Lattice AI: Migrate Legacy Auth Token** retries a migration if needed.

Remote or tunnel server example:

```json
{
  "ltcai.serverUrl": "https://your-server.example"
}
```

## Links

- [Project README](https://github.com/TaeSooPark-PTS/LatticeAI)
- [PyPI](https://pypi.org/project/ltcai/)
- [npm](https://www.npmjs.com/package/ltcai)
- [GitHub Releases](https://github.com/TaeSooPark-PTS/LatticeAI/releases)
- [Changelog](https://github.com/TaeSooPark-PTS/LatticeAI/blob/main/docs/CHANGELOG.md)
- [Security Policy](https://github.com/TaeSooPark-PTS/LatticeAI/blob/main/SECURITY.md)

## License

MIT — [TaeSoo Park](https://github.com/TaeSooPark-PTS)

The extension starts with VS Code, so that the check of open files, when it is on, covers the first file too. `npm run smoke:vscode-extension -- <address of a running app> <its install_token file>` runs the extension in the installed VS Code with a profile of its own and lets that app check what it reports. `LATTICE_VSCODE` names another VS Code to use.

Explain Selection sends the filename and selection to the authenticated `/agents/api/code/outline` endpoint. Rust parses the selection with the matching grammar. The chat prompt requests inline citations using those line ranges. Check model-generated line references against the original text.
