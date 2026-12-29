[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../docs/ko/BROWSER_EXTENSION.md)

# Lattice AI — Browser Extension (Manifest V3)

Current release: **16.1.2 — Trusted Local Workspace**.

The Chrome, Edge and Firefox extension connects to Lattice AI over loopback. It uses the local browser session or an optional Bearer token saved in this browser profile.

- **Capture** saves a full page or the selected text. Enter comma-separated tags to append searchable hashtags to the capture.
- **Recall** answers questions from the Brain. Press Enter or Cmd+Enter to submit. Source chips show the cited evidence and open the original URL when available.
- **Approvals** shows pending runs on the toolbar badge. Click the approval link in the popup to open Review.

Automatic capture checks password inputs separately from the limited field and form summaries. It checks again when reading the page, including accessible frames. A late or mixed-case password input blocks collection. Reload open tabs after updating the extension so the current capture script runs.

## Pages that Lattice types into

Two switches in the popup start off. Turning one on makes the browser ask for access to all sites, and turning both off gives that access back.

- **Let Lattice type into a page only after checking it** describes the page in front whenever it changes: its address, title, forms and places that run code, such as a terminal, a notebook or a remote screen. The values in the fields are never read. With the editor and browser connector pack switched on, Lattice compares what the page says with what the browser says. It then types or clicks only while the checked page is in front. It refuses pages that run code, pages that name another address, and pages that could not be described, such as a private window.
- **Keep the text of the page I look at in this device's day record** sends the visible text, up to 64 KB, to the observation feature. That feature has a switch of its own and leaves out passwords and keys. Text of private windows and of pages with a password field is not read.

Without these switches, Lattice asks before it takes the pointer, as before, and knows nothing about the page.

## Menus and connection

The context menu saves pages or selections and opens **Ask Lattice Brain**. Configure the keyboard shortcuts from the browser's extension shortcuts page. The suggested shortcuts are Alt+Shift+S for page capture and Alt+Shift+L for recall.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Page capture extracts visible text, keeps the UTF-8 payload within the runtime limit, and sends it to `POST /api/browser/ingest-current-tab`. Selection-only mode sends the selected text with its page URL and title. Recall and approval counts use `/chat` and `/agent/approvals`.

## 16.1.2 implementation boundaries

The Rust workspace contains 41 crates across six enforced layers ([`docs/CRATE_MAP.md`](../docs/CRATE_MAP.md)): `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `POST /models/fit`, and DFlash-2 speculative decoding, `lattice-harness` owns governed orchestration, and `lattice-host::gateway::spatial` serves all 12 `/api/spatial/*` routes. The browser extension remains loopback-only (`127.0.0.1`) with explicit origin consent, captures pages directly into the 3D Spatial Knowledge Graph via `lattice-ingest`, and keeps no data of its own that needs a migration. The host upgrades the Brain store on its first start and takes a verified copy before that. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## Install (developer mode)

1. Start Lattice AI locally and sign in or set a Bearer token in the extension popup.
2. Open `chrome://extensions`, enable **Developer mode**.
3. **Load unpacked** → select this `browser-extension/` folder.
4. Click the toolbar icon, confirm the port, and press **Save to Brain**.

In Firefox 128 or later, open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on** and select `manifest.json`. Firefox warns about the `service_worker` key, which only Chrome and Edge use.

`npm run test:browser-extension` checks the extension without a browser. `npm run smoke:browser-extension` loads it into Playwright's Chromium with a local site and a stand-in for the runtime. `LATTICE_BROWSER` names another Chromium to use. With `-- --firefox` the same reports are checked in an installed Firefox (`LATTICE_FIREFOX_BINARY` names another one, and `geckodriver` has to be installed). With the address of a running app and its `install_token` file as arguments, the reports are checked by that app instead of the stand-in.

The popup aborts a local ingestion request if it has not completed within 30
seconds, then restores the capture button so the capture can be retried.

## Backend contract

Before sending a capture, check the destination, page URL and text preview. The preview shows up to 500 characters. Cancelling stops the upload. Requests to a custom port require the browser permission to remain granted.

| Endpoint | Source type | Notes |
|---|---|---|
| `POST /api/browser/read-url` | `web_url` | The runtime fetches a public URL locally and extracts text. |
| `POST /api/browser/ingest-current-tab` | `browser_tab` | Accepts the capture payload. The runtime enforces its size limit and sanitizes it. |
| `POST /api/documents/reports` | none | Describes the page in front. Nothing of it is stored. Administrators only. |
| `POST /api/observation/browser` | observation | Text of the page in front, while observation of browsers is on. |

The first two routes enter through `lattice-ingest`. The runtime uses `lattice-ingest-pipeline` to split captured text into chunks and submits them to the graph writer. They fire `pre_tool`/`post_tool` hooks, and record
provenance (`get_provenance(node_id)`). Covered by
`rust/lattice-ingest/tests/browser_api_replay.rs`.
