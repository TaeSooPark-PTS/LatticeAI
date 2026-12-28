[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./privacy.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/privacy-details.md)

# Privacy and Data Policy

Current release: **16.1.2 — Trusted Local Workspace**.

## Summary

**By default, Lattice AI collects no telemetry and transmits no user data
externally.** External features explicitly chosen by the user—such as cloud
models, model downloads, web page reading, or Brain Network—communicate
only with their configured targets.

All data is stored exclusively on the user's local machine. An administrator can
encrypt it under **Settings → Data lock and security keys**. Exports, logs,
models and the folders that agents and packs work in stay plain; see the
[Operations Guide](OPERATIONS.md#613-encryption-security-keys-and-backups).

## Data Stored Locally

| Data | Storage Location | Description |
|------|------------------|-------------|
| User accounts | `~/.ltcai/users.json` | Name, scrypt-hashed password, role |
| Session tokens | `~/.ltcai/sessions.json` | SHA-256 token hash, expiry/refresh timestamps (no plaintext bearer stored) |
| Chat history | `~/.ltcai/chat_history.json` | User-AI conversation content |
| Knowledge Graph | `~/.ltcai/knowledge_graph.sqlite` | Chat/document/web/tab nodes, edges, and provenance |
| Uploaded / ingested files | `~/.ltcai/knowledge_graph_blobs/` | Original PDF/DOCX/web text blobs |
| Ingestion provenance | `~/.ltcai/knowledge_graph.sqlite` (`ingestion_provenance`) | Source, timestamp, and processing metadata per node — never sent externally |
| Graph exports / backups | `~/.ltcai/workspace_exports/` | Local export/backup files created by the user (no cloud dependency) |
| Knowledge Garden | `~/.ltcai-brain/` | P-Reinforce classification store |
| Texts noticed within a day (off by default) | `~/.ltcai/perception.sqlite` | Lines of the front window, copied text, terminal commands, browser titles and the text of open pages, each only after an administrator turned it on. Deleted after 24 hours at most, never backed up, never part of the graph |
| Configuration | `~/.ltcai/config.json` | Model settings; API keys stored via OS keyring |

While the desktop window is closed and the app stays in the tray, the page state needed to open it again (the open conversation, the draft) and the session cookie are held only in the memory of the app, apart from the chat history above. Quitting the app discards them.

### Texts noticed within a day

The source is chosen in **Settings → Remember for a day**. Before anything is
stored, a text is dropped as a whole when it contains a password, key, token,
card or resident number, or a word such as "password". Copies that a password
manager marks as private are not read, and neither is a copy made while a
password manager, a bank or an excluded app was in front. Addresses lose
everything after `?` or `#`. A password made only of lowercase letters cannot be
told from a word: exclude the app it comes from.

Expired texts are deleted every 30 seconds while the app runs, and at the next
start otherwise. The file keeps no deleted text. A line that comes back on the
screen three separate times within the day is copied to the memory reviews in
`harness_memory.sqlite`, where it stays until a person decides, and which is
part of backups.

The text of an open page arrives only when the browser extension was also
allowed to send it. It is stored line by line without the lines that look
secret, and pages of a private window are never sent. **Use in chat** is a
switch of its own and off by default. When an administrator turns it on, their
own questions to a model on this device may use kept texts that fit. The texts
are quoted as data, lines that address an assistant are left out, and they are
never sent to a cloud model. An answer stays in the conversation, also after the
text it used was deleted.

## Data Not Collected

- Usage statistics, session length, or click events
- Error reports (written only to local `server.log`)
- Device identifiers or IP addresses
- Prompt or response content

## When Using Cloud Models

If you configure an API key for OpenAI, Groq, Together, OpenRouter, or another
provider and select a cloud model, prompts and responses travel through that
provider's servers and are governed by their privacy policies:

- OpenAI: https://openai.com/privacy
- Groq: https://groq.com/privacy-policy
- Together AI: https://www.together.ai/privacy
- OpenRouter: https://openrouter.ai/privacy

When using local GGUF (`llama-server` / `lattice-engine`) or Apple Silicon MLX models, prompts never leave your machine.

## Permission Requests

Requests for local files wait in the app until an administrator approves or
denies them. No notification is sent outside the machine, and lists show only a
short hint of the approval token. (Telegram bot bridges were retired and
removed; see [Cloud Bots](CLOUD_BOTS.md).)

## Web and Browser Ingestion

- **URL reader** (`/api/browser/read-url`): The **local runtime directly**
  fetches a URL explicitly requested by the user, extracts text, and indexes it
  into the graph. Lattice AI never crawls autonomously and never forwards
  fetched pages externally. Private/local addresses and DNS rebinding are
  blocked, every redirect is re-validated, and only textual responses up to
  4 MB are streamed.
- **Browser tab capture** (`/api/browser/ingest-current-tab`) and the Manifest
  V3 extension: The extension transmits **exclusively to `127.0.0.1` (local)**.
  There is no cloud endpoint (verifiable via the single `fetch` target in
  `browser-extension/`).

## Graph Export and Backup

Knowledge Graph export/import and backup/restore operate **entirely locally**
and require no cloud service. Moving or sharing exported files is the user's
responsibility.

## API Key Security

- API keys are stored in the OS keyring (macOS Keychain, Windows Credential
  Manager, Linux Secret Service).
- Where no keyring is available, keys are kept in a file that only the owner of
  the data folder can read (`0600`).
- API key, token, and password patterns are automatically masked before saving
  chat history.

## Deleting Data

```bash
# Delete chat history only
rm ~/.ltcai/chat_history.json

# Delete Knowledge Graph
rm ~/.ltcai/knowledge_graph.sqlite
rm -rf ~/.ltcai/knowledge_graph_blobs/

# Delete all data
rm -rf ~/.ltcai/
rm -rf ~/.ltcai-brain/
```

Deleting a file leaves its blocks on many disks. In an encrypted data folder,
**Settings → Erase a workspace for good** removes one workspace and its key, and
lists the backups that still hold it.

In the web UI: use `/clear` to clear the active conversation, or manage per-user
data from the admin panel.

## Public Deployments

If you deploy Lattice AI in an environment accessible to external users, clearly
disclose to your users:

1. What data is stored on the server
2. Which cloud AI providers are used
3. How long chat contents are retained and how users can delete them

Lattice AI itself is not responsible for the data-handling practices of public
deployment operators.

## Contact

Privacy inquiries: rnlgnquvk@gmail.com
