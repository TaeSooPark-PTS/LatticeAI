[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.8.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.8.0.md)

# Lattice AI v15.8.0 — Verified Runtime & Studio

Download a diagnostic report in Studio to inspect cache counters and recent redacted logs. Review the report before sharing it. HNSW now locks and updates graphs independently.

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Compare the installer SHA-256 with the official release before opening it. Only for a trusted ad-hoc or unsigned build, use System Settings → Privacy & Security → Open Anyway for macOS Gatekeeper or More info → Run anyway for Windows SmartScreen. If organizational policy blocks the file, contact your administrator.

Run `npm ci` in the checkout to generate the OpenAPI schema and types from the Rust contract fragments. Run `npm run frontend:openapi` after editing a contract. Build the Studio assets with `npm run build:assets` before packaging or visual tests. Generated files stay outside Git.

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.

Explain Selection sends the filename and selection to the authenticated `/agents/api/code/outline` endpoint. Rust parses the selection with the matching grammar. The chat prompt requests inline citations using those line ranges. Check model-generated line references against the original text.
