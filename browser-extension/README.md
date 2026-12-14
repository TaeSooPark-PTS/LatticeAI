[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../docs/ko/BROWSER_EXTENSION.md)

# Lattice AI — Browser Extension (Manifest V3)

Current release: **15.9.0 — Lean 28-Crate Core & Native Engine**.

The Chrome and Edge extension connects to Lattice AI over loopback. It uses the local browser session or an optional Bearer token saved in this browser profile.

- **Capture** saves a full page or the selected text. Enter comma-separated tags to append searchable hashtags to the capture.
- **Recall** answers questions from the Brain. Press Enter or Cmd+Enter to submit. Source chips show the cited evidence and open the original URL when available.
- **Approvals** shows pending runs on the toolbar badge. Click the approval link in the popup to open Review.

The context menu saves pages or selections and opens **Ask Lattice Brain**. Configure the keyboard shortcuts from the browser's extension shortcuts page. The suggested shortcuts are Alt+Shift+S for page capture and Alt+Shift+L for recall.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Page capture extracts visible text, keeps the UTF-8 payload within the runtime limit, and sends it to `POST /api/browser/ingest-current-tab`. Selection-only mode sends the selected text with its page URL and title. Recall and approval counts use `/chat` and `/agent/approvals`.

## 15.9.0 implementation boundaries

The Rust workspace contains 28 crates with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle and routing, and `lattice-harness` owns governed orchestration. Studio, CLI, desktop and extensions use the Rust host; Python remains the optional MLX compute worker. Model assets require explicit installation and SHA-256 verification. Queries never download models.

This release audits all source languages, removes unused frontend exports and legacy CSS, unused worker wrappers, an unused editor write helper, obsolete vendor bundles and unused Cargo dependencies. Registered browser handlers, operator benchmarks, recovery paths and native engine APIs remain available. Existing Brain data needs no new migration for this cleanup. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Install (developer mode)

1. Start Lattice AI locally and sign in or set a Bearer token in the extension popup.
2. Open `chrome://extensions`, enable **Developer mode**.
3. **Load unpacked** → select this `browser-extension/` folder.
4. Click the toolbar icon, confirm the port, and press **Save to Brain**.

The popup aborts a local ingestion request if it has not completed within 30
seconds, then restores the capture button so the capture can be retried.

## Backend contract

Before sending a capture, check the destination, page URL and text preview. The preview shows up to 500 characters. Cancelling stops the upload. Requests to a custom port require the browser permission to remain granted.

| Endpoint | Source type | Notes |
|---|---|---|
| `POST /api/browser/read-url` | `web_url` | The runtime fetches a public URL locally and extracts text. |
| `POST /api/browser/ingest-current-tab` | `browser_tab` | Accepts the capture payload. The runtime enforces its size limit and sanitizes it. |

Both routes enter through `lattice-ingest`. The runtime uses `lattice-ingest-pipeline` to split captured text into chunks and submits them to the graph writer. Both routes fire `pre_tool`/`post_tool` hooks, and record
provenance (`get_provenance(node_id)`). Covered by
`rust/lattice-ingest/tests/browser_api_replay.rs`.
