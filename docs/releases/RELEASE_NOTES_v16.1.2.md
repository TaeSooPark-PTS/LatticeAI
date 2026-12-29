[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.1.2.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.1.2.md)

# v16.1.2 — Trusted Local Workspace

2026-12-29

Lattice AI 16.1.2 hardens the local workspace and improves memory use. Workspace state is read and written in individual SQLite records; review counts reuse a single snapshot and search avoids redundant scoring buffers. File proposals check exact base content and workspace ownership, cloud requests cannot override the saved local-only policy, and interrupted restores retain recovery material. Korean keyword analysis, model lifecycle, chat context limits, and desktop input and tray behavior are improved. The Brain store remains at format 5. Back up the complete data directory before upgrading.

## Changes

- The Linux desktop single-instance plugin now resolves `zbus` and `zbus_macros` 5.19.1 rather than 5.19.0, addressing RUSTSEC-2026-0724. Native Linux desktop and vault paths already use patched `zbus` 6.9.0. Both paths remain enabled.

- In a model-free synthetic benchmark on an Apple M5 Mac with 32 GiB, the median host physical footprint three seconds after search with 40 pending 200,000-byte proposals fell from 552.9 M to 61.9 M (88.8%). Three runs per build; the empty control was 27.2 M versus 26.8 M. This is not a whole-app, GPU, or low-memory-device measurement.

- Workspace reads and writes process individual SQLite members. Review counts borrow a single snapshot. The hidden page checks connected controls and releases references to detached forms.
- File proposals and pack output use the verified workspace. Text edits require an intact base, show the full result and claim approval before writing. Watched moves honor exclusions and size limits. Interrupted restores retain recovery material.
- Chat and worker streams enforce saved restrictions. JSON answers use the same publication checks as streams. The CLI ignores project dotenv files, desktop IPC follows the selected origin, and extensions recheck credentials and capture eligibility.
- Model replacement and shutdown share provider locks. Search moves saved term statistics into the index and avoids repeating node identifiers in scoring rows. Release and publication require audits of the verified commit.

- If two requests resume the same agent plan at once, only one can start the plan. The other returns HTTP 404 without calling the model. If cancellation wins, the plan stays cancelled.
- In local-only mode, switching to an external execution or review model when resuming an agent run returns HTTP 403 and keeps the approval valid for another attempt. Screen questions recheck that the model runs on this device before sending screen text.
- LatticeAI checks Ollama's model listing before trusting a loopback model with private text. Local-only mode blocks external agent models before work starts or resumes and checks again when generating an answer.

- Korean search now handles stacked particles, polite requests and mixed identifiers. BM25F and FTS5 share the same local analyzer. Searching for RAG, LLM, OCR or API also matches the Korean full name. The host refreshes older word indexes in batches. No model download or document reimport is needed.
- The review queue refuses text changes if the original or replacement exceeds 400,000 bytes or the original is invalid UTF-8. Recreate earlier proposals if the full file hash differs. Workflow recovery preserves existing .rollback files. Folder cleanup keeps unreadable and ignored files. To remove records for a deleted root, preview POST /api/ingestion/folder/prune with include_missing_root set to true, then repeat with confirm set to true. Check that the drive is mounted first.
- Chat distributes a model's context among the question, conversation, reply and evidence. RAG extracts passages around query terms. Relationship questions can also use the existing two-hop GraphRAG search. KAG includes links only between selected active records. Self-RAG retries once when support is weak. CAG checks the reader, workspace, sources, model revision when available and context window before reusing an answer. Conflicting evidence disables reuse. If the runtime has no window estimate, the fallback is 8,192 tokens. LATTICEAI_CONTEXT_WINDOW_TOKENS can set a lower limit.
- Backup verification now checks archive contents. If a restore fails while replacing databases, the host rolls back the databases and attachments. Workspace erasure also removes rejection terms that belong only to that workspace.
- Cancelling an MLX load prevents registration and unloads the new model if loading already finished. Cloud chat counts the reserved prompt and any answer received after dispatch, including interrupted replies. Vector writes look up supplied embeddings by ID and reuse their buffers.
- The release script skips PyPI uploads only when both expected files exist. It stops if the lookup fails.
- Network and organization policy changes now report storage failures. A failed read or invalid JSON leaves the existing policy file intact.
- The Capture and Brain screens ask for folder access inside the app. Losing access to a setting or paired-device list now returns an error on update. After a failed unpair, treat the device as still connected.
- MLX can replace a loaded model with its draft-assisted variant and retry a previously unloaded mirror. Long prompts keep their requested reply limit on models with an unknown window. When a known window lacks room for an answer, chat returns HTTP 413.
- Directly loaded external models respect local-only mode and graph export restrictions. OpenAI-compatible responses must end with a finish reason or a completion marker. Provider errors and interrupted responses cannot populate the answer cache.
- Concept extraction, pack completions and optional profile refinement use only on-device models. If a local model is unavailable, extraction falls back to built-in rules.
- Interrupted document generation preserves the last complete draft. File generation retries once and discards incomplete content. Anthropic and Gemini streams now require their own completion signals.
- Every change that cannot be saved now returns HTTP 500 and keeps the earlier state. This covers accounts, invitations, permission requests, hooks, agents, MCP servers, plugins, workflows, workspaces, snapshots, project sessions, the review queue, chat history, folder watches and ingestion jobs. Before, many of them answered as if the change had been stored.
- A restore that is cut off by a crash or power loss is undone at the next start. The databases, sidecar files and attachments return to the state before the restore.
- Chat, agents and document answers work with MLX models in the full product. They asked the Python worker for routes that it does not serve, so only llama.cpp and vLLM models could answer. The first answer after loading a model no longer fails, because one thread now does all MLX work. Reasoning text of thinking models is left out of answers.
- The Python worker ends when the app is killed. Before, it stayed behind with the model in memory. On macOS and Linux the worker watches its host. On Windows the system ends it through a job object; a test of this passes on a Windows computer in CI, with a stand-in process in place of the Python worker.
- `POST /tools/clear_history` deletes the saved messages of the person who asks, as `DELETE /history` does, and answers with the number it really deleted. Before, it deleted nothing and always answered `cleared`.
- Closing the window gives back the memory of the page while the app stays in the tray. A few seconds after closing, the page process ends, and opening the app from the tray, a shortcut, a link or the Dock brings back the same screen, conversation, draft, scroll position, window size and place. The page stays while an answer, a voice talk, a recording or a transfer runs, and while it holds input that could not be brought back. On one Mac the closed app went from 439 MB to 308 MB. This has not yet run on Windows or Linux.
- The memory screen no longer lets one card slide under the next at medium window widths. The setup screen names the folder where models are really stored.
- The processor load on macOS is read from the counters of every core, which keep moving when they are read often.
- CI runs the test of the PyPI file check.
- The chat input keeps its hint and buttons in shape at every window width from the smallest window to wide screens, in English and Korean. Between about 1,100 and 1,400 pixels the hint used to run down the page one letter at a time and the buttons left the input.
- With the window closed, the app uses about 82 MB in place of 318 MB on the measured Mac, and it starts in about 0.24 seconds in place of 0.9. Loading a model no longer leaves another 200 MB behind. The page may no longer call Tauri commands for the tray, menus or window, none of which it used. See [Desktop app memory](../PERFORMANCE.md#desktop-app-memory). Not measured on Windows or Linux.
- Pressing the command palette shortcut while the app is still starting opens the palette as soon as the app is ready. Before, the key press was lost.
- Drawing a large memory graph takes less time. Links are painted in one opaque color that matches their earlier look, so each arrowhead is drawn once instead of twice.
- A paired device that is asked for help while it still works on another request now lets the new one wait up to five seconds. Before, it refused at once and the work stayed on the slower device.
- Hardware and setup scans look for package managers and developer tools at the same time and give each three seconds. Before, one tool that did not answer kept the page waiting without end.
- The voice stops sooner when a person speaks while much sound is still waiting. The app read the account again for each 10 ms of waiting sound, which could take seconds. It now reuses that check for up to 5 ms and still checks the permission of each answer for every piece.

## Data Compatibility & Rollback

The Brain store retains format 5. Before upgrading, stop the host and back up the complete data directory, including sidecar databases and attachments. Keep the earlier installer; restore the complete pre-upgrade backup before attempting a downgrade. Recreate proposals if their exact base no longer matches.

## Building from Source & Verification

Use Python 3.11+, Node.js 22.12+, Rust 1.100.0 (including `wasm32-unknown-unknown`) and platform native build tools. Run `npm ci`, build assets, and run the repository gates. The release is gated by the exact PR tree and dependency audit. The host memory benchmark above is local and model-free. Real Windows/Linux installations, GPU/model memory and long-duration low-memory hardware measurements are not established by that result.
