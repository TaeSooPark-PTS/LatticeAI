[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.8.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.8.0.md)

# Lattice AI v15.8.0 — Verified Runtime & Studio

Download a diagnostic report in Studio to inspect cache counters and recent redacted logs. Review the report before sharing it. HNSW now locks and updates graphs independently.

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Compare the installer SHA-256 with the official release before opening it. Only for a trusted ad-hoc or unsigned build, use System Settings → Privacy & Security → Open Anyway for macOS Gatekeeper or More info → Run anyway for Windows SmartScreen. If organizational policy blocks the file, contact your administrator.

Run `npm ci` in the checkout to generate the OpenAPI schema and types from the Rust contract fragments. Run `npm run frontend:openapi` after editing a contract. Build the Studio assets with `npm run build:assets` before packaging or visual tests. Generated files stay outside Git.
