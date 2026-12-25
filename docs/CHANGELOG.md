[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./CHANGELOG.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/CHANGELOG.md)

# Changelog

The top entry is either the current unreleased main-branch work or the current
release line. Older entries are historical and may describe behavior as it
existed at that release.

## [Unreleased]

- **Workspace layout**: 40 crates. `lattice-store-api` and `lattice-graph-store` take over the graph's storage from `lattice-knowledge`, `lattice-egress` builds every HTTP client, and `lattice-control-core` with `lattice-desktop-macos` split the desktop control process. `cargo xtask layers` also checks which heavy crates each program may link.
- **Store safety**: format 5 with a commit log. An older store is copied and verified before the upgrade. `ltcai doctor` can list and restore those copies and rebuild damaged indexes. SQLite older than 3.51.3 is refused.
- **Search**: vector indexes are built and caught up in the background, new chunks are searchable at once, and keyword, vector and graph channels run in parallel. Korean words match across particles, endings and compound nouns.
- **Reranking and routes**: the reranker is asked only when the order is in doubt. It rests when the first match leads in every channel and is 20% ahead. On the three evaluation sets that saves 65% to 76% of the calls that change nothing, without losing a document from the first five. `LATTICEAI_RERANK=always` asks every time. With only two candidates it is always asked. In chat, a question that names two things of the graph, or a person, weighs relationships more.
- **Communities follow changes**: after a change only the communities at the ends of the changed links are worked out again. Once 5% of the items have moved or modularity has dropped by 0.02, the whole graph is partitioned again while the computer is idle. Vector indexes that earlier versions kept inside the database are deleted during the same upkeep.
- **Documents and answers**: tables of Word, Excel, PowerPoint, HWP, HWPX, PDF and HTML files keep merged cells and header paths, for search, for the parsing endpoint and for the agent. Wrong calculations in chat, agent and harness answers, in files the agent makes and in text written for packs are marked with the corrected value before they are shown.
- **Document structure**: formulas, legal clauses, court cases, footnotes and references of a stored document become part of the graph. The document list shows them, compares the clauses of a new revision with the one it replaces, and lists formula problems of a workbook. A search field finds a formula by symbol or meaning and a clause by its number. A clause that cannot be told apart is never presented as certain.
- **PDF and old text files**: words of a PDF are told apart by the widths and positions of its letters, so Korean text no longer falls apart into single syllables. Korean PDF files without a Unicode table, such as those macOS saves, are readable. Text files in CP949, EUC-KR, Johab and UTF-16 are recognised on upload, in watched folders and by the agent's reading tools.
- **Search across scripts**: a question in Hangul finds text with Chinese characters and the other way round by its Korean reading. Full-width letters, decomposed syllables and about 30 common short forms (`AI`, `MOU`, `NDA`) match too. The word index is rebuilt in the background after the update.
- **Today is the local day**: "today", "yesterday" and "this month" in questions, review dates of decisions, the chronicle, the daily cloud allowance, notes and admin counts now follow the time zone of the computer that runs the app. Screens show stored times in the time zone of the reader. Before, a day in Korea began at 09:00. Stored times stay in UTC and are not rewritten.
- **Canvas and large graphs**: the knowledge canvas is stored in the app next to the browser copy. When two windows change it, it asks which one stays and keeps the other. Cards show the current text of their passage and media previews, and a passage can be picked from the list of its document. Arranging the 3D graph by hand loads up to 100,000 nodes instead of 500.
- **Agents and documents**: the agent reads PDF, Office and HWP files in the host, with a formula check for workbooks. A change to an HWPX document is always stored as a proposal that shows the changed paragraphs, and only the approved change is written. `code_usages` and `code_impact` tell where code is used and which tests cover the uncommitted changes.
- **Models**: a stopped model server restarts at the next request. Prompts continue from a per-person slot. Grounded record questions can reuse an unchanged answer (`LATTICEAI_ANSWER_CACHE=0` turns this off). Memory pressure frees models in steps and confirms each one.
- **Energy**: background work shares one timer grid, waits for a quiet computer on mains power, and puts idle models away.
- **Trust**: outbound requests follow a rule per purpose, plain HTTP to Internet hosts is refused for providers, MCP and the worker, and audit records of admin, agent and process messages join one hash chain that is written before the action runs.
- **One way out**: the host and the desktop app send every request of their own through one outbound proxy that records it in the audit chain first, keeps API keys in a vault, and closes connections when a permission or the network mode changes. Programs that they start reach only this machine or a short list of hosts through the same proxy, which macOS enforces and Linux and Windows do not yet.
- **Capability tokens**: every tool call of an agent run is checked against a short-lived token that can only be handed on narrower and ends when a role or policy changes.
- **Packs**: the Library lists 47 signed packs for documents, media, data, development and business. Each one shows its rights and stays off until an admin agrees to them. It then runs in a sandbox on macOS and Linux, keeps encrypted records of its own, and asks before it sends anything or changes data. Bundles of other publishers need their key to be trusted first. A result file of one run can be the input of the next, CSV and Parquet tables turn into Arrow on their own when a pack reads nothing else, and pictures are shown with the result. What a pack suggests waits in the review queue. Approving it writes a new file, places a drawing on the canvas, adds a deadline to the things to do or puts reviewed cells into an Excel workbook that did not change in the meantime. A new file never replaces an existing one. A pack can also keep a connection open to a mail server, a message broker or a live web service. You store the password or key under a name, for the addresses you list. The pack only gets the name, and the egress process encrypts the connection and signs in. A pack can bring a screen of its own, which runs in a frame without rights. Windows and the Docker image do not run packs yet.
- **My devices**: the settings can pair two of your own computers and keep a workspace the same on both, encrypted. Pairing takes a code and six digits that you compare on both screens. When both change the same item, both versions stay until you choose. You can limit what is sent to collections or recent days, move a workflow that waits for approval, carry changes in a file, or meet at a relay of your own that cannot read anything. It is off by default, and private items never leave.
- **Decision ledger**: Work → Decisions records what was chosen, why, under which assumptions and with which expected result. The evidence is kept as it was at that moment, and the ledger says when it changed later. On the review day the real amount, date or answer is compared with the expectation. A recorded decision cannot be changed or deleted, only replaced by a new one. Decisions stay on this computer and are part of its backups.
- **Calibration**: the same screen compares the chances people stated with what happened: Brier score, calibration curve, and whether they were too sure, too careful or leaning towards what they hoped for. Feedback starts at ten results and only when chance does not explain the gap. It covers one's own decisions or those shared in the workspace, and is computed on this computer and never stored or sent.
- **Asking about a past day**: Chronicle answers a question from what held on a day and, if wanted, only from what had been saved by a second day. It reads Korean days in the question or in the two fields. Facts that had ended or were replaced are never cited; they are listed apart with the reason. The answer follows up to three relationships and shows claims that disagree, either because the graph says so or because two items make the same claim with other numbers. Long documents are read by passage. The same question about the same two days keeps its answer after later changes. The text of an item is the present one, because earlier wordings are not kept. The route is `POST /api/brain/as-of/ask`. Multi-hop search no longer leads through replaced knowledge.
- **Undoing a merge exactly**: a rollback now gives back every relationship as it was, in both edge tables and including a link that existed before the merge. Merges that build on each other are undone from the last. Reading a document again after a merge no longer fails. A pair marked as different is never proposed, linked or merged again, also not through a third entity, until the mark is withdrawn; `POST /api/brain/entities/reject` and `/reject/withdraw` do this without a merge. The merge screen shows names, both decisions and the reason of a refusal.
- **Remember for a day**: Settings can keep, for 24 hours at most, lines of the front window that look like a fact or a preference, newly copied text, terminal commands and browser titles. Each source is off until an administrator turns it on, and turning it off deletes what it kept. A text with anything like a secret is dropped as a whole before it is stored, copies marked by a password manager are never read, and private windows and excluded apps are skipped. The texts are in `perception.sqlite`, outside the graph and every backup, and no picture is stored. Copied text works on macOS only. Terminal commands start once you add the line of `ltcai stream hook zsh` (or `bash`) to your shell yourself.
- **Deciding what to remember**: Work → Review lists memories that wait for an administrator. They come from facts that were on the screen three separate times within a day, from tasks that worked or failed the same way several times, and from notes of several conversations. The app looks for them while the computer is idle, which Settings can turn off. Only approved ones are used, and rejected ones are not proposed again, also in another word order.
- **What-if branches**: next to the cost comparison, a scenario can change values, formulas, a schedule or a fact that people rely on. It shows both worlds side by side, including the tasks that move and the decisions and other knowledge that rest on the assumed-wrong fact. Korean amounts and dates are read as written, and mixed units are refused. A branch is computed on a read-only connection, so the graph stays as it is. Saved branches name the one they came from and are part of the backup.
- **Desktop control**: capture and input run in a separate process. A click whose place was read before the displays or the visible space changed is refused until a new screenshot is taken. On macOS the text of a screenshot is read on the Mac itself, in Korean and English: secrets are painted over before the picture leaves the process, and the rest is handed to the agent as quoted data. Typing that repeats text from the screen needs a person's yes. Buttons without a reviewed, signed table entry are asked about one press at a time; no such tables ship yet. Windows and Linux use the same control process. Its network is cut by a system call filter on Linux, and on Windows by a block that the installer sets once with administrator rights. On Wayland the person picks the one window to share. The agent panel says what a Linux desktop is missing. Parts that need a real Mac, Windows PC or Linux desktop are compiled but not yet checked on one.
- **Voice and meetings**: people can talk with the app and hear its answers. Listening, reading aloud and models run on the computer in a sandboxed process without a network. Speaking silences the voice and stops the speaker's own agent runs. After "stop" new work waits until the person goes on. Reading stops as soon as the right to read the answer ends. Meetings from the microphone, a shared screen or a recording are written down with action items, their owner, due day and the words they come from, and reach the graph only when the person saves them. Speech models are never downloaded without a request of an admin that shows the size, the source and any terms. macOS and Linux only; Korean recognition has not been measured yet.
- **Themes**: a theme and layout belong to the person and follow them to another browser or port. The app refuses a theme that holds anything but names and colors.
- **Handing work to another agent**: a waiting workflow run can go to another agent from its details. The receiver compares the handoff with the record of the run, keeps the finished steps and does only the rest. A changed, invented, incomplete or already used handoff is refused, and an agent that can only read cannot take steps that change something. The roles of a multi-agent run check every handoff between them the same way.
- **Taught tasks**: the model can propose rules for a taught task. A proposal stays apart from the rules until the owner adopts it, and the revision still has to pass its trial. Proposals that read like instructions, copy a document or name a value from an example are filtered out, and an example that carries instructions is not shown to the model. A trial now fails when a saved example is left out or a case expects nothing. A run and its retry stay on the revision they started with, so `adjudicate` needs `revision` together with `first`.
- **Learned procedures**: when the same task finishes three times in the same way, the agent drafts its steps with the parts of the request that change, and puts the draft into the review queue of the person it learned from. Approved steps run without asking the model for a plan, for each step or for a verdict, and the usual permission checks still apply. If a step fails, the model takes over. Runs that contain instructions in a document, secrets or personal data are never kept, and tasks that use a shell, the network or the desktop are not learned. The workflow page lists what was learned and what it saved, and can pause it.
- **Added**: agent runs can be taken back. Before a run writes a file, its earlier bytes are kept in the durable workflow database. A run that fails, is stopped, loses its caller or dies with the application is put back in full, including half-written files and new folders. Files that someone else changed since are left alone, and those together with clicks, builds and deployments go to the review queue. Under **Act** you can see what each run changed and put a finished run back for 14 days, or apply it again.
- **Security**: a versioned red-team corpus runs against the real guards on every change and blocks CI. It found and closed three gaps: a file could end its data frame with a tag in another case, width or spacing; the critic saw quoted file text without a frame; and a local file that orders the assistant to send data on did not stop the web request that followed.
- **Fixed**: restoring an archive that holds the workspace state view no longer fails, approximate search covers more than the newest 10,000 rows, and a long Korean run without spaces no longer stalls a question.

## [16.0.0] - 2026-12-20

- **Spatial Intelligence Studio & 3D Blender 5.3.1 Pipeline**: added 7 deterministic Blender 5.3.1 procedural PBR `.glb` assets (`scripts/blender/` -> `frontend/src/assets/spatial/`, 588 KiB total), strict `.glb`/`.gltf` MIME serving in `lattice-platform`, deterministic 3D `graph_layout` + `snapshot_id`/`community_index` in `lattice-search` and `lattice-retrieval`, additive trigger-free SQLite spatial tables (`spatial_bookmarks`, `spatial_export_jobs`, deterministic `graph_revision`) in `lattice-knowledge` with `.latticebrain` portability parity, pure-Rust glTF 2.0 Binary exporter in `lattice-render::spatial::glb`, 12 `/api/spatial/*` endpoints with SHA-256 TOFU-pinned governed OS-sandboxed Blender 5.3.1 `.blend` exports in `lattice-host::gateway::spatial`, and live `event: retrieval_edges` SSE tracing in `lattice-chat::pipeline::spatial`.
- **Full Web Studio UI/UX Overhaul & 100% Backend-Frontend Parity**: redesigned `SpatialShell`, dark/light spatial tokens (WCAG >= 4.5:1), Three.js PBR/PMREM 3D Explorer (`frontend/src/features/brain3d/`), and all 10 Studio screens with complete OpenAPI-backed wiring (`spatial.json`, `models_fit.json`, `chat.json`, `knowledge_search.json`), SSE export streaming with polling fallback, bookmark edit/delete, Approve/Decline export governance, 100% Vitest coverage (statements/branches/functions/lines), and initial JS gzip <= 150 KiB.
- **Muse Glimmer 1.5 (30B, Apache 2.0) & DFlash-2 Speculative Decoding**: added GGUF header parsing for `muse-glimmer`, `dflash`, and `clip.vision.projector_type` in `lattice-model-manifest`; registered pinned `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF` (main + DFlash-2 drafter + `mmproj` SHA-256 digests) in `lattice-backends`; added `SpeculativeChoice::DFlash2` (`--spec-type draft-dflash2`), `CompanionBudget`, read-only `POST /models/fit`, `MmprojCompatCache` with automatic 1-shot text fallback, zero-worker `ChatWorker` local-endpoint routing to `NativeRuntime`, and clean `llama-server` process release on unload and host shutdown.
- **28-Crate Ownership & Change-Impact Guide**: added bilingual [`docs/CRATE_MAP.md`](CRATE_MAP.md) and [`docs/ko/CRATE_MAP.md`](ko/CRATE_MAP.md) covering every Rust crate's layer, ownership, direct/transitive blast radius, and verification targets.

## [15.9.0] - 2026-12-14

The Rust workspace contains 28 crates with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle and routing, and `lattice-harness` owns governed orchestration. Studio, CLI, desktop and extensions use the Rust host; Python remains the optional MLX compute worker. Model assets require explicit installation and SHA-256 verification. Queries never download models.

This release audits all source languages, removes unused frontend exports and legacy CSS, unused worker wrappers, an unused editor write helper, obsolete vendor bundles and unused Cargo dependencies. Registered browser handlers, operator benchmarks, recovery paths and native engine APIs remain available. Existing Brain data needs no new migration for this cleanup. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

## [15.8.0] - 2026-12-13

- Keep workspace fallback JSON mirrors inside the SQLite writer transaction so concurrent writes remain ordered and mirror failures roll back. Audit pool tests respect Windows open-file deletion rules.

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.

Explain Selection sends the filename and selection to the authenticated `/agents/api/code/outline` endpoint. Rust parses the selection with the matching grammar. The chat prompt requests inline citations using those line ranges. Check model-generated line references against the original text.

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

Studio downloads a JSON diagnostic report from `/host/diagnostics/export`. Review it before sharing. It includes platform details, cache counters and recent redacted log lines. The Rust host rotates local logs. Each HNSW graph has its own lock, so an incremental update does not serialize unrelated databases. Eviction drops the cache reference while active queries retain their graph.

## [15.7.0] - 2026-12-13

- Shared inference budgets and cancellation across roles. Synthetic HWP and HWPX cases exercise extraction limits and recovery after a table edit. Studio reports truncation, pending OCR and failed trials and exports what-if calculations with an Evidence sheet. PostgreSQL planning requires administrator consent to create a new manifest.

- Release and CD now verify the tested merge tree and complete CI attempt. Native npm hosts use a signed manifest and versioned caches. Linux job coverage follows Cargo metadata, sidecar tests cover worker and gateway changes, and one Dependabot policy controls automatic merges.
- Multi-agent runs are bound to the verified caller and workspace at creation. List, detail, stop, and event streams re-check membership, answer an unauthorized caller exactly as for a missing run, and end a live stream with `access_revoked` when membership is removed. Eviction keeps active runs, so a run stays stoppable after 64 newer ones. Each role reports `live`, `mock`, `unavailable`, or `error`; `role_outputs` requires `mode=mock`; mock output cannot carry tool receipts or approve a run. The verifier must cite evidence that a live role produced, every claim needs a source, every tool use needs a receipt, and every conflict needs a written resolution. Otherwise the run is `needs_review`, and an explicit rejection stays `rejected`. Cloud API keys go to the OS keychain and are read back before the config switches. A file copy requires `allow_file_fallback` and an owner-only `0600` file. Saves are serialized, and a changed provider or endpoint never inherits the previous key. Failed keychain deletions are kept for retry and reported through `key_storage` without secrets.

## [15.6.0] - 2026-12-12

- Lifted the 50,000-character document parsing ceiling and added pure-Rust Korean `.hwpx` and `.hwp` (5.0) ingestion: added `native_parse_full` and `native_parse_bytes_full` (`FULL_CONTENT_CHARS = 4,000,000`, `64 MiB` input limit, explicit `truncated` metadata, full PDF page extraction) in `rust/lattice-ingest-core/src/parse/` while keeping `native_parse` unchanged for frozen legacy parity fixtures; implemented bounded ZIP/OWPML `.hwpx` (`parse/hwpx.rs`, paragraphs + structured `HwpxTable`) and OLE2/CFB `.hwp` 5.0 (`parse/hwp.rs`, `BodyText/Section*` raw-deflate UTF-16LE); expanded `DOCUMENT_EXTENSIONS` to 37 formats and raised `DEFAULT_MAX_FILE_BYTES` from `4 MB` to `32 MB` (`filters.rs`); and wired `.hwpx`/`.hwp` MIME/magic sniffing and `native_parse_full` into `rust/lattice-ingest/src/local_files_api/{upload_parse.rs,enrich.rs}`.

- Added Web Studio Cloud API key configuration, full Teach-a-Task authoring, and interactive What-If modeling while pruning dead UI cards: added `POST /api/cloud/config` and `DELETE /api/cloud/config` in `rust/lattice-chat/src/{routes.rs,cloud/keyref.rs}` backed by OS keychain (`KeychainSecretStore`) with `0600` atomic fallback, URL/mode validation, and secret-free audit trails, updated OpenAPI specs and generated `frontend/src/api/openapi.ts`; added `CloudProviderConfigForm.tsx` inside `NetworkBoundaryPanel.tsx`; added `TaughtTaskStudio.tsx` (`CreateTaskSpecForm` + `TaskSpecStudio` for creating specs, drafting rules from owner corrections, running trial suites, activating `skill.*` revisions, and rolling back) in **Work → Recipes → Taught tasks**; added lazy-loaded `WhatIfPanel.tsx` in **Work → Workflows** for fixed-point cost-model breakpoint/ranking computation and saved scenarios; and removed inactive Postgres "Scale mode" and "Private VPC" cards from System views while maintaining 100.00% frontend test coverage and the 150 KiB bundle budget.

- Upgraded task-spec rule generalization, indirect prompt-injection defense, live multi-agent execution, and neural RAG evaluation: hardened `rust/lattice-core/src/task_spec/draft.rs` (`flag_embedded_instructions` with zero-width stripping, fullwidth ASCII folding, expanded EN/KO override and role-hijack detectors; `draft_rule_from_correction` generalizing numeric unit normalization, ISO dates, honorific stripping, and owner-quoted evidence cues); wired `rust/lattice-platform-tools/src/toolsurface/agents/multi_agent.rs` to run live local models via `WorkerClient::llm` with shared blackboard context when a worker and loaded model are available (falling back to deterministic mode or explicit `mode: "deterministic"` / `role_outputs`); and added `evaluate_versioned_dataset_retrieval_with_embeddings` in `rust/lattice-retrieval-eval/src/rag_eval_dataset.rs` for real non-hash neural embeddings (`is_hash_embedding: false`).

- Hardened packaging, Tauri desktop port resilience, and safety-boundary documentation: added SHA-256-verified `scripts/postinstall.mjs` binary hydration for `npm install -g ltcai` (cleanly skipped in source checkouts or with `LTCAI_SKIP_POSTINSTALL=1`) and updated `bin/ltcai.js` diagnostics; updated `src-tauri` (`tauri.conf.json`, `capabilities/default.json`, `src/topology.rs`) so production builds prefer `127.0.0.1:4825` and fall back cleanly within bounded `4825..=4834` with all 10 explicit CSP and capability origins (zero wildcards); updated `scripts/check_no_comments.mjs` to allow Rust `// SAFETY:` invariant annotations and `///` / `//!` doc comments while continuing to reject ordinary comments and linter suppressions, adding `// SAFETY:` annotations across `rust/lattice-sandbox` and `rust/lattice-ipc-proto`; and refreshed `vscode-extension/README.md` and `docs/ko/VSCODE_EXTENSION.md` Quick Start instructions.

## [15.5.0] - 2026-12-06

- Upgraded pinned `llama.cpp` (`llama_server_pin.json`) and opt-in `lattice-engine-sys` FFI bindings to `1.1.1` (`build 12977`, commit `1579b0254`), registered multimodal **Qwen4 35B A3B** (`unsloth/Qwen4-35B-A3B-GGUF` / `mlx-community/Qwen4-35B-A3B-oQ4e-mtp`) in `model_catalog.json` and `models_catalog::probe` as the 48 GB+ flagship MoE recommendation (preserving 32 GB `Qwen3.8 27B` / `Gemma 4 26B A4B` and `Qwen3.6 35B A3B` compatibility), added split-GGUF secondary-shard filtering, automatic Qwen4 Engram SSD lazy offload (`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), and GGUF-header-verified companion `--lora` auto-detection (`general.type=adapter` / `adapter.type=lora`). Verified on M5 32 GiB (`UD-IQ4_XS` + `mmproj-BF16.gguf` + `qwen4-35b-a3b-multilingual-fix.gguf`): `0/2,184` Hanzi chars in Korean long-form, accurate VLM vision output, `266.9 ms` warm TTFT median (−88.2% vs cold), `630.2 tok/s` prefill, `34.62 tok/s` median decode, and `3.16 GB` peak `phys_footprint`.

- Completed Phase 0 D5 allocator benchmarks across Linux (`ubuntu-latest`, `linux_pss`) and Windows (`windows-latest`, `windows_private_commit`) via GitHub Actions run `47618161450` (`docs/PERFORMANCE.md`, `docs/ko/PERFORMANCE.md`): on Linux, `mimalloc` outperformed `system` (`glibc`) and `jemalloc` with −29.8% peak PSS (`1,897.29 -> 1,331.80 MiB`), −34.1% settled (+60 s) PSS (`1,642.22 -> 1,082.15 MiB`), and +45.5% BM25 QPS (`12.47 -> 18.14`); on Windows, `system` heap returned 99.0% of peak commit immediately (`1,243.72 -> 12.90 MiB`) while `mimalloc` retained `1,044.08 MiB` (+64.8% BM25 QPS), confirming `system` as the default on macOS and Windows and `mimalloc` as the strongest opt-in choice on Linux.

- Completed M5 Metal GPU real-device gate measurements (`docs/PERFORMANCE.md`, `docs/ko/PERFORMANCE.md`): verified WP1.4 multi-turn MLX worker prompt caching (`Llama-3.2-3B-Instruct-4bit` `mlx_lm` warm TTFT p50 `282.4 ms -> 116.3 ms`, **−58.8%**, 94.1% reuse; `Qwen3.8-27B-4bit` `mlx_vlm` APC −11.4% / 15.4% reuse recorded as hybrid VLM caveat), verified WP1.2 real-model repetition loop rate (`0/323` = `0.000%`, `< 0.5%`), recorded Phase 0 D3 catalog comparison and D4 KV quantization matrices (`Qwen3.6-35B-A3B-Q4_K_M` GGUF 0 regressions for `q8_0`/`q4_0` at 36,864 ctx; `Llama-3.2-3B-Instruct-4bit` MLX `q8` 0/33 changed with higher peak memory supporting `f16` default and `q4` RAG regression `12/27 -> 9/27`), recorded 25-task adaptive harness results (`Qwen3.5-9B-Q4_K_M` `20/25 -> 21/25` with 78.76% layout reuse; `Qwen3.5-0.8B-Q4_K_M` `5/25 -> 10/25`, +20.0pp), and recorded the 12-cycle §9.13 mixed-load memory soak (`0` OOMs, bounded `115.16–161.66 MiB`, `87.0–95.7 qps`, `0` static memory-reserve constants).

- Wired `NativeLlamaSession` into `lattice-engine::sidecar` (`EngineState::with_native_session`, `serve_stream_with_native`, `Tokenize` and `DecodeSample` commands with incremental KV suffix decoding, `ForkSeq`/`RewindSeq`/`DeleteSeq`/`SaveSeqState`/`RestoreSeqState` native llama slot mapping, and `LATTICEAI_ENGINE_MODEL` loading in `lattice-engine` binary), added `LlamaModel::token_to_piece` + `Send`/`Sync` bounds inside `lattice-engine-sys`, and verified both full sidecar duplex fork/state-restore parity and 6-token greedy output identity against pinned `llama-completion` build 9270 (`Qwen3.5-0.8B-Q4_K_M.gguf`, temperature 0, seed 42) (WP2.1).

- Added the `lattice-engine-sys` L0 crate (WP2.1) providing opt-in `bindgen` FFI bindings (`--features native-llama`) to the pinned upstream `llama.cpp` build 9270 C API (`llama_model_load_from_file`, `llama_init_from_model`, `llama_tokenize`, `llama_decode`, `llama_get_logits_ith`, `llama_memory_seq_cp`, `llama_memory_seq_rm`, `llama_state_seq_save_file`, `llama_state_seq_load_file`) behind RAII `Drop` wrappers with all `unsafe` confined to `lattice-engine-sys`, wired `NativeLlamaEngine` / `NativeLlamaSession` into `lattice-engine::ffi_backend`, and verified real-model CPU load/tokenize/decode/fork/state-roundtrip parity against `Qwen3.5-0.8B-Q4_K_M.gguf`. Also completed the macOS M5 Phase 0 D5 allocator benchmark (`system` vs `mimalloc` vs `jemalloc`, 5,000-doc ingest + 60 s settle + 5-cycle mixed soak), confirming `system` (`libmalloc`) as the macOS default (`898.69 MiB -> 9.88 MiB` immediate return, `0 B/cycle` mixed-soak drift vs `979.64 MiB` / `1,272.13 MiB` retained by `mimalloc` / `jemalloc`).

- Wired `CapabilityStore` profiles, template-derived stop strings (`template::derive_stop_strings`), and drift checks into the runtime gateway and harness (WP1.2/WP2.4), and added §9.12 static rule `R9` (`unbounded-channel`) to `cargo xtask harness-boundary`: `install_runtime_gateway_with_data_dir` merges `ModelRuntime::model_metadata` with `CapabilityStore::get_by_model` (`measured_decode_tps`, `plan_hash`, `recommended_sampling` fallback, and template-derived stop strings when the caller omits stops); `HarnessRuntime` retains `capability_store()` and exposes `check_model_drift(...)` backed by `capability_probe::check_drift`; and `xtask harness-boundary` now blocks non-test `mpsc::unbounded_channel(` across every workspace crate.

- Wired dynamic per-model manifest metadata into `InferenceGateway` (WP1.2/WP2.4) and §5.7 `KvSessionStore` workspace cleanup: `InferenceGateway::with_metadata_provider` resolves live `GatewayMetadata` per routed `ModelId`; `ModelRuntime` stores `LoadedModelMetadata` (`model_digest`, `recommended_sampling` from `generation_config.json`, `chat_template`) on load via `lattice-model-manifest` and clears it on unload; `install_runtime_gateway` feeds `recommended_sampling` and `ReasoningPlanner::detect_from_template` into the installed gateway; and `WorkspaceState::with_workspace_archived_hook` (wired in `OneDoorState` alongside `HarnessRuntime::kv_store()`) purges `KvSessionStore` disk slots when a workspace is archived.

- Wired WP2.2 L3/L4 memory-pressure background pause and the §9.12 pressure simulation gate: `lattice-resource::MemoryLedger` now exposes `background_paused()` (`level >= L3Severe`) and `with_ladder_config(...)`, pausing `Priority::Background` reservations at both `L3Severe` and `L4Critical` while continuing to admit `Priority::Interactive` requests via cheap-first cache reclaim; `lattice-jobs::Scheduler` accepts `with_ledger(...)` (wired from `HarnessRuntime::ledger()` in `lattice-host`) to skip background drain/autoresume ticks cleanly without backoff under severe memory pressure; and `rust/lattice-resource/tests/pressure_simulation.rs` verifies the full L0→L1→L3→L4→L0 pressure ladder lifecycle, reclaim order, localized `en`/`ko` notices, hysteresis dwell, and recovery.

- Wired WP2.4 and WP3.3 controllers into `lattice-harness::gateway::InferenceGateway`: added `thinking_delimiters` and `constraint_strategy` to `GatewayMetadata` so `InferenceGateway::infer` enforces `ReasoningControl::Budget` via `ReasoningPlanner::execute_budget_forced` (recording `DecisionCode::ThinkBudgetForced` and `think_tokens` in `InferenceEvent`) and applies `ConstraintStrategy::PromptAndRepair` fallback cleanly, exposed `InferenceGateway::select_engine_candidate` backed by `EngineArbiter::select`, and added `InferenceGateway::infer_with_compute` backed by `ComputeController` (`best_of_n` / `self_consistency` with shared compiled prompt prefix and fail-closed `ComputeVerdict::NeedsReview`).

- Added `mlx_vlm` automatic prefix caching (`latticeai/mlx_prefix_cache.py` `VlmPrefixCaches`, dynamic `apc_block_count` sized from model KV bytes/token and the prompt-cache budget, wired into `MlxRuntime._vlm_pieces`, `relieve`, `unload`, and `cache_stats`) and added MLX worker multi-turn reuse measurement support (`--worker-url`, `worker_metrics`) to `lattice-perf` (`perf_bench`, schema, and `mlx_tests.rs`) (WP1.4).

- Moved the GGUF, safetensors and `config.json` header parsers out of `lattice-backends` into the new dependency-light L0 crate `lattice-model-manifest` (`lattice-harness-api`, `serde`, `serde_json`, `sha2`), and made them fuzz targets (WP1.6, plan §5.3). `KvDtype::to_llama_cache_type` became `impl From<KvDtype> for KvCacheType` in `lattice-backends`, so the crate no longer reaches back into the llama.cpp argument compiler. `safetensors::inspect_header_prefix` and `safetensors::inspect_config` parse a header or a config from bytes. `rust/fuzz` is a separate `cargo-fuzz` workspace with `gguf_header`, `safetensors_header` and `model_config` targets. They assert the 1,024-layer cap and exercise the KV-size arithmetic at the largest context, and the new `Rust (model header fuzzing)` CI job runs each for 60 seconds on nightly with AddressSanitizer. The stable `tests/mutation.rs` replays every truncation of each seed and 18,000 seeded mutations in under 0.1 s. A local run of 120 seconds per target executed about 11 to 13 million inputs each and found no crash. `cargo xtask move-proof` against `ba84d608` matches every moved function except the nine intended changes.

- Made model fit failures actionable and measured the hardware facts the fit planner uses (WP1.6). `ActionableError` gains an optional `explanation` (`LocalizedText` with `key`, `en`, `ko`), and the fit planner's refusal becomes HTTP 422 with `code: model_too_large`, `action: change_request`, `capability: model_fit`, the explanation and up to three catalog models that fit the device. A model that fits the idle device but not the memory free right now loads at normal macOS memory pressure and is otherwise refused with HTTP 503 `insufficient_memory` (`action: free_memory`, retryable) and an explanation that asks the user to close apps. MLX loads now pass through the same planner (`FitEngine::Mlx`: all layers on the GPU, F16 cache, one slot) from their safetensors headers before the worker loads them, and return `fit_plan` and `explanation` when they fit. `lattice-sys` now reads dedicated VRAM per GPU on Linux (`/sys/class/drm`) and Windows (display adapter registry), AC power on macOS (IOKit power sources), and measures uncached storage reads (`measure_uncached_read`: 256 MiB sequential plus 64 random 4 MiB blocks with `F_NOCACHE`, `O_DIRECT` or `FILE_FLAG_NO_BUFFERING`). `lattice-backends` measures the STREAM triad once per process and storage once per device (`runtime::hw_measure`) on the CPU pool. The Library shows the refusal in the interface language with the alternatives, and shows the run plan of a launch that fits. The SSE client now treats a `complete` frame as the end of a stream and reads a numeric `status` on an in-stream error, so a refused load no longer leaves the download spinner running. The `model_too_large` copy no longer talks only about download size.

- Measured speculative decoding on llama.cpp (Phase 0 D7) and set the launch defaults from it (WP1.3). `perf_bench` gains the `spec-code` workload (three code edits that echo a Rust, Python and TypeScript file), per-step `draft_tokens`, `draft_accepted`, `prompt_sha256` and `output_sha256` fields, a `draft_acceptance` summary, `--draft-model` with a required `--draft-sha256`, `--thinking on|off` and `--session-nonce`; the benchmark flag allowlist now accepts `--spec-type` and the integer `--spec-*` limits but never an unverified draft path. The new `scripts/compare_speculative.py` refuses reports with different engines, models, hardware, conditions or non-speculative arguments, and reports speedup, acceptance and output identity on steps with identical prompts. On the M5 with Qwen3.5-9B Q4_K_M and build 9270, `ngram-simple` decoded code edits 3.96× faster, left chat, agent and RAG speed unchanged, and matched the baseline on all 72 steps. `ngram-mod` reached 5.86× on code and 4.61× on chat but diverged on 2 of 63 same-prompt steps. A Qwen3.5-0.8B draft model slowed chat to 0.43× (n_max 16) or 0.89× (n_max 4) and added about 2.7 GB. The fit planner now launches `ngram-simple` for dense chat and agent work, keeps `draft-mtp` for one-slot GGUFs with MTP tensors, and leaves batch work and MoE models without a drafter. It no longer maps a sibling `eagle3-*.gguf` to a plain draft model, which build 9270 would have done because its `draft-eagle3` type has no implementation. The new `LATTICEAI_LLAMACPP_SPECULATIVE` switch (`off`, `ngram-simple`, `ngram-mod`, `mtp`) overrides the plan, and `off` also disables `LATTICEAI_LLAMACPP_DRAFT_MODEL`, whose draft limit drops from 16 to the measured 4.

- Retired the one-release cross-crate re-export compatibility layer (WP3.4). Deleted the pure shim modules: `lattice-core` `messages`, `redact`, `llm_http`, `pytext`, `chat_layout`, `worker`, `db`, `paths` and `embedding_contract`; `lattice-harness` `slots`, `policy`, `engines` and `ipc`; `lattice-agent` `content`; `lattice-chat-core` `cloud::budget`; `lattice-retrieval-engine` `concepts` and `bm25::tokenizer`; and the `lattice-platform-core` review-queue, redaction and audit shims. Also removed the root glob re-exports `lattice_retrieval::*`, `lattice_ingest::*`, `lattice_chat::*` and `lattice_host::supervisor::*`, and the `lattice_host::gateway::{proxy,harness}` globs. Every caller, `src-tauri` included, now imports the owning crate (`lattice_base`, `lattice_store`, `lattice_inference`, `lattice_retrieval_engine`, `lattice_ingest_core`, `lattice_chat_core`, `lattice_supervisor`, `lattice_harness_support`, `lattice_platform_state`). Pruned the unused manifest edges this exposed: `lattice-backends`, `lattice-sandbox`, `lattice-chat-core` and `lattice-harness-support` no longer depend on `lattice-core`; `lattice-harness` drops `lattice-ipc-proto` and `lattice-resource`; `lattice-platform` drops `lattice-ipc` and `tower-http`. Several test-only edges became dev-dependencies. `[lints] workspace = true` is now inherited by `lattice-harness-support`, `lattice-graph-integrity`, `lattice-supervisor` and `lattice-extract`, and the clippy findings that surfaced are fixed (`catalog_tools` and `registry::build` now borrow their context). Added the `cargo xtask layers` re-export gate (`rust/xtask/src/reexports.rs`). It fails on any public cross-crate `pub use lattice_*`, except the `lattice_harness_api::API_VERSION` contract constant and `lattice_harness_api as api`. Fixed two stale test paths: the supervisor worker fixture name and the allowlist source path that moved to `lattice-gateway-core`. The line-count critical path is **69,998 lines** (22.9%, 50 crates, 0 layer warnings).

- Wired quantized runtime vector storage (`VectorPrecision::F32 | F16 | I8`, selectable via `LATTICEAI_HNSW_PRECISION`, default `f32`) and page-aligned `LATHNSW2` v2 snapshot export (`NativeHnswGraph::save_v2_snapshot`) directly into `lattice-hnsw` (WP2.6), and added a counting-allocator CI allocation budget test (`rust/lattice-bench/tests/allocation_budget.rs`, §9.12) gating steady-state per-token forwarding (≤ 1 allocation/token), `PromptCompiler::compile_with_report`, `Bm25SidecarIndex::score`, and `NativeHnswGraph::query`.

- Wired WP3.5 memory-representation optimizations into `lattice-retrieval-engine::bm25`: converted `Bm25SidecarIndex` postings, document frequencies, and per-document term lists from duplicated `String` keys to interned `u32` `Symbol` IDs (`SymbolTable` + direct slice indexing), replaced `edge_adj: HashMap<String, Vec<usize>>` with a flat CSR adjacency array (`edge_nodes`, `edge_csr_offsets`, `edge_csr_indices`), added SHA-256-verified v2 binary persistence (`LATBM252`) to `CompactLexicalIndex`, and replaced intermediate `serde_json::Value`/`OrderedMap` trees in `build_multi_hop_synthesis` and `hybrid_bm25_vector_graph_search` with strongly typed `Serialize` DTOs (`MultiHopSynthesis`, `HybridSearchHit`, `HybridSearchResponse`) verified by a JSON shape golden test.

- Extracted the L0–L2-only harness support modules (`catalog_tools`, `memory`, `native`, `registry`, `role_tools`, `summary`, `verifier`, 1,636 lines) out of `lattice-host` into the parallel L3 crate `lattice-harness-support` (decoupled from `HarnessRuntime` via the `RegistryHost` trait, re-exported at `lattice_host::gateway::harness::*`). Lowered the line-count critical path below 70,000 lines from 71,581 to **69,972 lines** (23.0%, 50 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the rule-based and LLM-assisted concept/triple extraction engine (`extract/`, 1,723 lines) out of `lattice-core` into the parallel L1 crate `lattice-extract` (moving its four shared DTOs `ConceptSpec`, `TripleSpec`, `SemanticSpec`, and `ExtractReply` into `lattice-base::extract_types` with re-exports preserved in `lattice-core::graph_write::types`). Lowered the line-count critical path from 72,682 to **71,581 lines** (23.5%, 49 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the worker supervisor and pure reverse-proxy primitives (`backoff`, `command`, `health`, `lazy`, `monitor`, `port`, `process`, `status`, `worker_env`, and pure `proxy` helpers, ~3.1K lines) out of `lattice-host` into the parallel L3 crate `lattice-supervisor` (re-exported at `lattice_host::supervisor::*` and `lattice_host::gateway::proxy::*`). Lowered the line-count critical path from 75,788 to **72,682 lines** (23.9%, 48 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Wired the `CpuGovernor` CPU-heavy execution pool and `ExecSpawn::spawn_cpu` (WP2.2 §9.5): added `CpuGovernor::process()`, dynamic permit gating (`acquire_cpu_permit` throttles concurrent CPU-heavy work to `1` during interactive decode and wakes queued tasks when `DecodeGuard` drops), background-QoS RAII guards, `TaskRegistry::spawn_cpu` / `spawn_cpu_scoped` (cancels queued CPU work immediately when `ExecContext` is cancelled), and `ExecSpawn::spawn_cpu`. Replaced `#[tokio::main]` in `lattice-host` with an explicit Tokio runtime builder sized from `CpuGovernor::process().plan()` (`worker_threads = min(P-cores, 8)`, `max_blocking_threads = 64`, `UserInitiated` QoS), shared `CpuGovernor::process()` with `HarnessRuntime`, and moved CPU-heavy ONNX embedding/reranking/caption/generation/vision and tree-sitter code-graph indexing calls in `lattice-rag` onto `lattice_resource::tasks::spawn_cpu`.

- Extracted the knowledge graph integrity checker and safe repair engine (`integrity/`, 1,460 lines) out of `lattice-core` into the parallel L1 crate `lattice-graph-integrity` (moving `backup_database` to `lattice-store` with re-export preserved). Lowered the line-count critical path from 77,228 to **75,772 lines** (24.9%, 47 workspace crates checked with 0 warnings in `cargo xtask layers`), meeting the WP2.5 ~76K target.

- Split `lattice-retrieval` (12.2K lines) further by extracting `memory_api/` and `command_center_api/` (5.6K lines) into the parallel L3 crate `lattice-api-memory`, mounted directly by `lattice-host`. Lowered the line-count critical path from 80,181 to **77,228 lines** (25.4%, 46 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the retrieval-engine-free chat primitives (`inference/`, `worker.rs`, `boundary.rs`, `contracts.rs`, `sse.rs`, `stream.rs`, `redact.rs`, `pyvalue.rs`, and `cloud/{adapter,budget,cli_backend,expansion,provider}.rs`, ~5.3K lines) out of `lattice-chat` into the L2 crate `lattice-chat-core` (compiling in parallel with `lattice-retrieval-engine`, re-exported at `lattice_chat::*`). `lattice-chat` drops out of the critical path, lowering the overall line-count critical path from 82,415 to **80,181 lines** (26.4%, 45 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Split `lattice-platform` (20.6K lines) by extracting `toolsurface/` (`agent_registry`, `agents`, `computer_use`, `generated_catalogs`, `marketplace`, `mcp`, `plugins`, `tools`, 11.1K lines) into the parallel L3 crate `lattice-platform-tools`, decoupled from `governance/` via the `WorkflowToolExecutor` port on `GovernanceState` and `WorkflowDesignerState`. `lattice-platform` and `lattice-agent` drop out of the critical path (now 74.5K lines on the agent/platform chain), lowering the overall line-count critical path from 84,038 to **82,415 lines** (27.1%, 44 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the self-contained gateway primitives (`runtime_api`, `exec_layer`, `allowlist`, `params`, `pointer`, `identity`, and `settings`, ~2,530 lines) out of `lattice-host` into the L3 crate `lattice-gateway-core` (re-exported at their existing `lattice_host::gateway::` paths). Lowered the line-count critical path from 86,568 to **84,038 lines** (27.6%, 43 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the native HNSW vector index (`native_hnsw`: flat block rows, layer-0 links, bitset visited slots, quantized `VectorArena`, streaming v1 and page-aligned v2 snapshots, ~2,800 lines) out of `lattice-retrieval-engine` into the standalone L0 crate `lattice-hnsw` (compiling in parallel with `lattice-base` and `lattice-core`), re-exported from `lattice-retrieval-engine::native_hnsw`. Lowered the line-count critical path from 87,719 to **86,568 lines** (28.5%, 42 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Severed the `lattice-platform` → `lattice-retrieval-engine` dependency by introducing a `TemporalRanker` port on `ToolsState` (`lattice-host` injects `EngineTemporalRanker` backed by `lattice-retrieval-engine::temporal` in `gateway/product.rs`). `lattice-platform` drops out of the retrieval-engine chain, lowering the line-count critical path from 93,670 to **87,719 lines** (28.9%, 41 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Split `lattice-retrieval` (25.2K lines) by extracting its shared L2 state (`BrainState`, `wsos`, `kg`, `graph_native`, `service`, `desk`, `pytime`, `pyutil`) into `lattice-retrieval-state` (compiling in parallel with `lattice-retrieval-engine`) and extracting `brain_api`, `chronicle_api`, `garden_api`, and `evidence_api` into the L3 crate `lattice-api-brain`. `lattice-retrieval` drops out of the critical path entirely, lowering the line-count critical path from 98,386 to **93,670 lines** (30.8%, 41 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Extracted the RAG evaluation gates (`rag_eval*`, 2,892 lines) into the `Dev` crate `lattice-retrieval-eval` and the performance benchmark harness (`perf/`, `examples/perf_bench.rs`, 3,262 lines) into the `Dev` crate `lattice-perf`. Both `lattice-retrieval` and `lattice-host` drop their dev/benchmark code from production builds, reducing the line-count critical path from 104,550 to **98,386 lines** (32.4%, 39 workspace crates checked with 0 warnings in `cargo xtask layers`).

- Severed the last L3-to-L3 compile dependency (`lattice-platform-core` → `lattice-platform-knowledge`) by moving `org_policy.rs` into `lattice-audit` and moving `DeviceIdentity` and the storage/backup health probes (`sqlite_capabilities`, `postgres_capabilities`, `backup_health_payload`, and bounded ZIP manifest readers) into `lattice-platform-state` with re-exports preserved at their existing paths. `cargo xtask layers` now passes with **0 warning violations** across all 37 workspace crates.

- Severed the L3-to-L3 `lattice-platform` → `lattice-platform-core` compile dependency by moving `review_queue/http.rs` and `workspace/skills.rs` into `lattice-platform-state` (`cargo xtask move-proof` matched all 1,011 functions with 0 differences), wiring `lattice-platform` directly to `lattice-platform-state`, `lattice-audit`, and `lattice-auth::http_reply`, and updating `lattice-host` to import agent-free domains directly from `lattice-platform-core` and `lattice-platform-knowledge`. `cargo xtask layers` now enforces `lattice-platform` with zero warnings (total warnings reduced from 2 to 1), removing `lattice-platform` from the critical path.

- Every HTTP request now runs inside its own `ExecContext`. A layer in `lattice-host::gateway::exec_layer` wraps the whole product router, including the fallback, and builds the context before routing. The principal comes from the verified session through the new `AuthState::identity_of`, which reads the user store only when a session token is present, and is never taken from a header. The previous header-trusting `ExtractedExecContext` prototype, which no product route used, is removed. Responses carry `x-lattice-run-id`. A response dropped before its last frame cancels the scope, and chat turns derive their gateway context from it with `ExecContext::new_under`, so a client that disconnects also stops generation in the spawned `chat.answer` and `chat.model_turn` tasks. Health, the metrics scrape and static shell assets are exempt (`EXEMPT_ROUTES`), and a test pins the documented OpenAPI paths the list may cover. `build_router` returns the sealed `HarnessRouter`, and the new harness-boundary rule R8 `unscoped-http-server` blocks `axum::serve` outside the gateway and the internal lazy-worker forwarder. `CancelHandle` can now be awaited: `cancelled()` wakes when the handle or any ancestor is cancelled. `ExecContext::scoped` and `lattice-resource::ExecSpawn::spawn` run work that stops with its context. `/host/metrics` exports `lattice_http_exec_contexts_total{scope}` and `lattice_http_exec_contexts_live`.

- Every background task and thread outside the harness and resource crates now starts through `lattice-resource::tasks::{spawn, spawn_thread}` (39 call sites in the agent, engine log, chat, host, ingest, IPC, jobs, platform, workspace and sandbox code). Each carries a name, threads are named `lattice-<name>`, and `/host/metrics` exports `lattice_tasks_live{name}` and `lattice_tasks_started_total{name}`. The hook runner reports an error instead of panicking when it cannot start a pipe thread. `cargo xtask harness-boundary` now blocks rule R4 in every crate and skips files declared as `#[cfg(test)] mod name;` and `#[cfg(test)] pub(crate) mod` blocks, which removed two false findings.

- Image-bearing MLX requests in the native runtime now pass through the inference gateway: the image rides on the user turn as `ContentPart::Image`, and the runtime prepares the scratch PNG only for the MLX call and deletes it afterwards (tested against a recording worker: same request bytes apart from the scratch file name, same answers, no leftover files). Cloud providers signed in through a local CLI (`cli_oauth`) also answer through the gateway via a `ModelBackend` wrapper, keeping their output and error text. The new `lattice-harness-api::coverage::GatewayCoverage` counts runtime and chat model calls as `gateway` or `direct`, and `/host/metrics` exports them as `lattice_inference_calls_total{surface, path}`. `cargo xtask harness-boundary` now blocks the R1 model-endpoint, R2 engine-process and R6 raw-route rules in every crate.

- Outbound HTTP clients in the agent tools, chat cloud adapter, MCP client, job scheduler, host supervisor, CLI and model downloader are now built by one factory, `lattice-inference::http_client::HttpClientSpec`. Each call site keeps its previous redirect, proxy and timeout settings. The cloud adapter and the direct agent transport now return an error when the client cannot be built instead of panicking. `cargo xtask harness-boundary` now blocks any other HTTP client construction (rule R5), so the tracked warnings fall from 51 to 43.

- The inference gateway now transfers compiled messages and options into backend requests. A local Criterion benchmark measures unary and streaming calls through the production gateway and reports per-call p99.

- The inference gateway computes its session and prefix hashes in a single pass over stable messages. Message-only prompt compilation skips fingerprinting. Both paths preserve message order and existing trace hashes.

- The host now mounts the knowledge routes from `lattice-platform-knowledge`. Sharing, workspace membership and the review queue use one workspace store in `lattice-platform-state`. Existing Rust callers retain their imports and default hardening report. The database and archive formats require no migration.

- Moved the worker seam client (`worker`), the provider chat transports (`llm_http`) and the embedding index contract out of `lattice-core` into the new L0 crate `lattice-inference`, the crate `cargo xtask harness-boundary` already names as the home of model endpoints and HTTP clients. `lattice-core` re-exports all three, and `sha256_bytes`, `sha256_text` and `hex_lower` moved to `lattice_base::runtime`. `lattice-agent` no longer depends on `lattice-core`, so the agent compiles in parallel with the graph kernel. The line-count critical path fell from 110,407 to 105,136 lines, and harness-boundary reports 51 tracked warnings instead of 52.
- Moved the SQLite connection layer (`db`: connection helpers, reader and writer pools, `CoreError`, table ownership) out of `lattice-core` into the new L0 crate `lattice-store`, and the redaction and chat-layout modules into `lattice-base`. `lattice-core` re-exports all three at their old paths. The durable workflow store, loop trace and multi-agent notes in `lattice-agent` now call `lattice-store` and `lattice-base` directly, leaving the worker seam client as the agent's last use of `lattice-core`. `cargo xtask move-proof --map` also accepts a re-exported item named in full.
- `lattice-platform-core` no longer depends on the retrieval engine. Archive restore calls an injected `on_database_restored` hook, and the host points it at the native HNSW cache invalidation, so restored vectors are still searchable immediately. The line-count critical path fell from 128,963 to 110,407 lines (base, core, agent, platform, host).
- The HNSW layer search marks visited nodes in a bitset instead of a randomly seeded `HashSet`. The query benchmark is now deterministic across runs and takes 554,747 instructions instead of 1,548,424 for 5,000 vectors, with identical results.
- Split the agent-free platform domains into `lattice-platform-core`: workspace, admin, model setup, knowledge portability, the SPA shell, the HTTP reply helpers, and the review-queue core. `lattice-platform` keeps the tool surface and the governance handlers that call the agent kernel, and re-exports the core modules at their old paths. The durable-workflow database file name moved to `lattice_base::paths` so the backup code needs no agent dependency. `cargo xtask move-proof` matches all 2,120 function bodies with no edits, and the line-count critical path fell from 143,269 to 128,963 lines; `cargo xtask layers` tracks the new `lattice-platform` to `lattice-platform-core` edge as its one warning.

- Split the search engines into `lattice-retrieval-engine`: BM25F, native HNSW, vector, hybrid, temporal ranking, reranking, grounding, context assembly, history, and document-generation context. `lattice-retrieval` keeps the HTTP surfaces and the RAG evaluation gates and re-exports every engine module, so existing `lattice_retrieval::` imports still work. `lattice-platform`, `lattice-chat`, `lattice-rag`, and `lattice-bench` now depend on the engine alone. `cargo xtask move-proof` matches all 2,038 moved function bodies with no edits, `cargo xtask layers` reports no warnings (`lattice-retrieval` and `lattice-rag` are L3), and the line-count critical path fell from 157,057 to 143,269 lines.

- Corrected the Callgrind measurement boundary for action parsing and SSE frames. The arm64 Linux reference measures six workloads on the pre-split product build with the existing 1% tolerance.

- Split document parsing, chunking, folder watching, and incremental graph sync into `lattice-ingest-core`. Existing `lattice_ingest` imports still work. RAG now segments code using the AST implementation in `lattice-code-grammar`, so it can build without the ingestion routes or document parsers.

- Harness kernel: `lattice-harness-api::exec` adds `ExecContext` (identity, workspace scope, priority, atomic token and tool budget, parent-to-child cancellation), `InferenceRequest`, `InferenceEvent`, and resource reservations. `lattice-harness::gateway::InferenceGateway` admits, routes, compiles prompts through `PromptCompiler` with a stable-prefix hash, resolves sampling (override, measured, model metadata, task default), retries once after `OutputGuard` detects a repetition loop, and records an event. `CapabilityStore` migrates the legacy agent and backend probe files. The harness is on by default; `LATTICEAI_LEGACY_INFERENCE=1` or `LATTICEAI_HARNESS=0` turns it off. With the harness on, both non-streaming and streaming generation in the native runtime (`/agent/llm`, `/worker/llm/stream`, and document extraction) route through the gateway via `lattice-backends::runtime::delegate`, which preserves request bytes, response text, and error status (tested end to end against a recording server), propagates consumer abort via `TokenSink::should_continue`, and stops runaway loops mid-stream without retrying emitted text; `GatewayCompletionTransport` and `OpenAiCompatBackend` let direct agent completions route through the gateway as well. Chat routes through the gateway too: `lattice-chat::ChatInference` (built on `lattice-harness::gateway_factory::GatewayFactory`, installed by `lattice-host` while the harness is on) opens local-engine chat streams, grounded RAG and document answers, and the OpenAI-compatible cloud adapter with an `ExecContext` that carries the caller's identity and workspace, yields the same SSE frames as the direct path (tested against a recording server), cancels the turn when the reader drops, and keeps the last 256 chat `InferenceEvent`s; `cargo xtask harness-boundary` adds rule R7 `direct-llm-transport` for the fallbacks used only with the harness off. Chat and agent requests now convert to `InferenceRequest` without loss: golden tests send each fixture through `InferenceGateway` and compare the OpenAI-compatible, MLX, and direct agent transport bodies byte for byte, and `lattice-backends::runtime::gateway_wire` and `lattice-agent::seam::gateway_wire` map a gateway request back to those bodies. The contract cannot express an engine-default `top_p`, so the reverse mapping treats `top_p = 1.0` with no other sampling options as unspecified.
- llama.cpp: a pinned build (`rust/lattice-backends/data/llama_server_pin.json`, `scripts/build_llama_server.py`) is verified by manifest and SHA-256 before launch. `ArgsCompiler` maps a plan onto the options the binary's `--help` reports. Each launch uses a free loopback port, a per-run API key passed through the environment, and a `/health` readiness poll instead of a fixed port and wait. LM Studio and Lattice-started Ollama receive the planned context length.
- MLX worker: picks `mlx_lm` or `mlx_vlm` from the model files, reuses a per-model prompt cache, applies the full sampler, honors wired and cache memory limits, drops caches under kernel memory pressure, and reports metrics.
- Model fit: `ModelManifest` reads GGUF and safetensors headers without loading weights, and `FitPlanner` v1 is now wired into `llama-server` launch (`plan_llama_launch`) and Hugging Face GGUF selection (`preferred_gguf_for_budget`, `select_files_for_budget`). On verified GGUF artifacts it chooses context, KV type, CPU-offloaded experts, and the highest-quality quantization that fits the measured hardware budget, attaches `fit_plan` and Korean/English `explanation` to the launch report, or refuses oversized models with HTTP 422 `model_too_large` and catalog recommendations before spawning `llama-server`. `HostFacts::current` also populates available RAM directly from `lattice-sys`.
- `lattice-sys` reads memory, CPU, GPU working set, storage, power, and load from OS APIs; `/local/sysinfo` no longer runs `top` or `vm_stat`.
- Crates: `lattice-base`, `lattice-ipc-proto`, `lattice-content`, `lattice-governance-core`, `lattice-audit`, and `lattice-resource` are split out with re-exports at the old paths, removing six upward dependencies. `lattice-code-grammar` now owns the tree-sitter grammar versions and the extension-to-language registry that `lattice-ingest`, `lattice-sandbox`, and `lattice-rag` each declared separately; `CodeLanguage` and `GrammarLanguage` remain importable from their old paths. `lattice-engine` adds the native engine sidecar protocol, sequence manager, sampler chain, speculative verifier, and expert cache behind `LATTICEAI_NATIVE_ENGINE=1`; it does not link llama.cpp yet. `cargo xtask layers` and `cargo xtask harness-boundary` check layering and harness rules, and release builds use ThinLTO.
- Memory: `lattice-resource` adds a memory budget plan, ledger, pressure ladder, and CPU governor; engine slots, the BM25 sidecar cache, and the SQLite store pool (connections × `cache_size`) register as `MemoryConsumer`s, and `ModelRuntime` holds a `CpuGovernor` decode guard across interactive generation and streaming. While the gateway serves, a memory monitor reconciles the ledger every 5 seconds against the measured process memory (macOS physical footprint, Linux PSS, Windows private commit) and OS pressure; severe pressure becomes critical only when the measured footprint stops falling. `GET /harness/status` reports the latest snapshot as `memory`, with `pressure_notice` and `cpu_plan`, without reclaiming anything itself. The `lattice-bench` allocator examples (`allocator_system`, `allocator_mimalloc`, `allocator_jemalloc`) measure the same ingest and BM25 workload under each allocator for the D5 decision. Native HNSW graphs now keep vectors and layer-0 neighbors in flat fixed-stride blocks and stream snapshots through the SQLite blob without buffering the payload (20,000 × 384: per-node overhead 948 → 450 bytes, snapshot save 67.8 MB → 64 KiB, load 35.7 MB → 67 KiB, snapshot bytes unchanged), and register in the ledger as `native_hnsw_cache`, evicted largest first at warning pressure. Retrieval adds a quantized vector arena with CSR neighbor lists, a streaming and a page-aligned v2 HNSW snapshot format, and delta-encoded postings. SQLite pools configure connections by role (`KnowledgeGraphWrite` keeps `synchronous=FULL`, 32 MiB cache, 256 MiB mmap; `KnowledgeGraphRead` uses 16 MiB cache) and shrink idle memory on pressure, and the remaining unbounded channels are bounded.
- Chat prompt layout: the system prompt is now static (`lattice-core::chat_layout`), prior turns are sent as user and assistant messages, and retrieved sources plus the question go in the latest user turn, so a local engine can reuse the previous turn's KV prefix. History is kept to 16 messages and trimmed 8 at a time, so the prefix changes once every four turns instead of every turn. The worker stream body accepts `layout: "turn_context"` with `messages`, and the OpenAI, Anthropic, and Gemini adapters send the history natively. `LATTICEAI_LEGACY_CHAT_LAYOUT=1` restores the previous layout for one release. `perf_bench` adds `chat-legacy` and `chat-turn` workloads that build both layouts with the product code and accepts `--cache-ram`, `--ctx-checkpoints`, and `--checkpoint-every-n-tokens` engine arguments; on Qwen3.5-9B the turn layout lowered the warm TTFT median by about a quarter (see `docs/PERFORMANCE.md`).
- Agent executor layout: each execute step now sends the executor rules as a fixed system message, the language hint, workspace, plan and request as the first user turn, and every earlier step as an assistant action followed by a user observation. Only the last user message changes from step to step ("Execute the next step." plus written files and critic corrections), so a local engine can reuse the previous step's KV prefix. When the prompt reaches 75% of `LATTICEAI_AGENT_CONTEXT_CHARS` (default 24,000 characters, a third of that for lean profiles), at least the older half of the steps is folded into a one-line-per-step summary at the end of the session turn, targeting 40%; this is the only point where the prefix is rebuilt, and `LoopTrace` records it as a `history_checkpoint` decision. Parse errors and notes are never replayed as the model's own actions. `/agent/llm` and the direct OpenAI-compatible transport accept `history`, and the gateway conversion keeps it as history segments. `LATTICEAI_LEGACY_AGENT_LAYOUT=1` restores the single sliding-window context for one release. With `LATTICEAI_AGENT_REPLAY_SENT_TURNS=1`, unfolded turns preserve the exact user instruction that accompanied each action and replay short, clean replies verbatim. Repaired or oversized replies use the compact transcript representation. The benchmark compares the two layouts against the same local engine, workspace path and fixtures with a fresh profile cache per task.
- Fixes: the native worker stream (`/worker/llm/stream`) no longer ends an answer when the reader falls 128 frames behind; it stops only when the client disconnects. The cloud hybrid chat stream no longer drops text when more than 256 pieces arrive before the reader runs.
- Measurement: the `perf_bench` example writes reports that match `perf-report.schema.json`, and `lattice-bench` keeps instruction-count baselines. Managed `llama-server` reports now record the engine binary SHA-256 (part of the plan hash), the startup log name, and a SHA-256 of each quality case's prompt, and accept `--verbosity 4` for startup diagnostics. `scripts/compare_gguf_kv.py` compares an f16 KV run with another KV precision only when both reports share the engine, model, hardware, and conditions, the startup log shows the engine allocated the requested K and V types, and every case saw the same prompt and retrieved evidence; it lists changed replies and dropped quality gates and exits non-zero on a regression or a failed needle. `scripts/compare_mlx_kv.py` applies the same comparison to two completed `benchmark_mlx_kv.py` reports: it refuses a report without its completion footer, with a missing or duplicate case, or whose measured cache layers differ from the requested precision or change between cases, and reports the MLX peak allocation of both runs.

## [15.4.0] - 2026-12-03 — Teach by Example

- Teach by example: `lattice-core::task_spec` stores versioned task specs (draft → trial → active → retired, owner-only edits, model-proposed rules refused), activates a revision only after its trial cases pass, pins the revision on every run, and rolls back to the previous active revision. The field adjudicator checks values against source sentences, reports unsupported owners as undecided, cross-checks amounts, refuses instructions found inside documents, and retries only the failed fields once. Nine `/api/brain/task-specs/*` routes ship with OpenAPI contracts, corrections are recorded in `knowledge_corrections`, and active rules are projected as `skill.*` packages under `data_dir/task_skills` for the agent catalog, the harness registry, and MCP (installed skills always win a name collision). The Web app adds **Work → Recipes → Taught tasks** with rollback.
- Numbers and what-if: `lattice-core::numeric` normalizes thousands separators, Korean unit multipliers (thousand, ten thousand, hundred million, trillion), accounting negatives, and signs into exact fixed-point decimals for grounding, and `ComputedReceipt` makes a Rust-computed value first-class evidence. `lattice-core::scenario` with `/api/brain/whatif/*` computes break-even points and rankings and holds back mismatched units or currencies; scenarios live in `whatif_scenarios`, separate from the fact graph. `lattice-render::xlsx` adds multi-sheet workbooks, exact `Cell::Fixed` values with per-precision number formats, and an Evidence sheet.
- Harness: weak models get `ToolCallingMode::Guided` (numbered menu plus one-line arguments, refusing to invent required arguments) as the last cascade step, and a plain-text reply is no longer promoted to a final answer. The measurement contract (`lattice-harness-api::measurement`) records signals with observation counts, expiry, and cache keys, and the backend prober scores a numbered-choice trial with the agent parser. `/harness/run` resolves the workspace and viewer so retrieval never returns another user's private document, and `skill.*` / `mcp.*` catalog tools are projected read-only into the harness registry.
- Durable workflows can hand off to another model: `kernel::workflow::handoff` builds a SHA-256-bound `lattice.workflow.handoff.v1` checkpoint of completed steps, open questions, evidence nodes, and approval receipts, and `DurableWorkflowStore::accept_handoff` refuses a tampered, foreign, or diverged run.
- Memory and retrieval: harness memory promotions and reinforced supersessions are staged in `memory_reviews` and applied only on approval; recall filters in SQL and keeps a bounded top-k. Collection runs persist in `collection_runs` (local-only, 128 per owner) and report `change { first_run, changed, added, removed }` across restarts. Structure overlay nodes inherit `private` visibility.
- Ingestion: PDF parsing walks nested form XObjects, counts image regions and broken glyphs, and classifies each page and the document as text, scanned, mixed, or empty; scanned pages request OCR from a provider injected with `LocalFilesState::with_ocr_provider` (no OCR engine ships). Folder jobs checkpoint a plan and a page cursor, and `job_resume` continues an interrupted job from the last completed path.
- Runtime: unloading the last llama.cpp or vLLM model stops the server process the host started (`process_released`). `ltcai` installs the Python MLX worker only on Apple Silicon with `LATTICEAI_ENABLE_MLX=1` and runs with zero Python processes elsewhere. The MLX worker streams tokens incrementally, passes system prompts to `mlx_vlm`, applies temperature and stop sequences, and serializes Metal calls. `.latticebrain` backups now include the durable-workflow and harness-memory databases and ledger row counts, verified by checksum and restored with a pre-restore snapshot.
- Documentation: the surface parity matrix replaces the retired Telegram bot column with the CLI and MCP surfaces.

[Release notes](releases/RELEASE_NOTES_v15.4.0.md).

## [15.3.1] - 2026-12-02 — Native Runtime, Living Studio

- Routes every sandboxed run through the Rust harness: the new `lattice-harness-api` `sandbox` contract (`SandboxIsolation`, `SandboxReport`, `SandboxViolation`, `SandboxExecutor::isolation()`, `ExecResult.isolation` / `diagnostics`) and `lattice-harness::sandbox::GovernedSandbox` refuse runs whose filesystem, network, or process-limit isolation cannot be enforced (`sandbox_denied`) and classify violations; `GET /harness/status` reports `sandbox` readiness.
- Linux `bwrap` now installs a real seccomp-bpf filter (x86_64/aarch64) through a sealed `memfd` passed as `--seccomp <fd>`. 15.3.0 declared seccomp but passed no filter. `loopback_only` keeps a private network namespace, and output over `max_output_bytes` is spooled with handles.
- Windows children are created suspended and resumed only after a checked `AssignProcessToJobObject`; a failed assignment terminates them. Each run uses its own AppContainer profile with minimal, revoked-after-run ACLs on the read/write roots and no network capabilities when the network is denied. Oversized output is spooled.
- `EmbeddedSlot::load()` serializes loads with `load_lock`, keeps `snapshot()` / `acquire()` non-blocking while weights load, resets `starting` through a drop guard on cancellation, and discards weights when an engine is turned off mid-load. `EngineTogglesCard` surfaces toggle failures through the actionable error dialog with retry.
- Fixed `cargo xtask bump-version` to edit JSON version fields in place (it re-serialized manifests with sorted keys) and `npm run test:integration` to run the native `lattice-host` integration suites (it still pointed at the Python integration directory removed in 15.3.0).

[Release notes](releases/RELEASE_NOTES_v15.3.1.md).

## [15.3.0] - 2026-12-02 — Native Runtime, Living Studio

- Completed the full Rust-native runtime migration: `lattice-host` (`gateway::runtime_api`) natively serves `/health`, `/models`, `/models/load`, `/models/unload/*model_id`, `/engines/prepare-model*`, `/agent/llm`, `/worker/llm/stream`, `/worker/sysinfo`, `/worker/asr` (`whisper-rs` + `symphonia`), `/worker/extract`, and `/worker/parse` (`pdfium-render` + table reconstruction parity-verified against `pdfplumber`).
- Deleted `lattice_brain/`, `scripts/*.py`, migrated Python tests, and non-MLX Python modules; reduced `latticeai/` and `rust/fixtures/worker_allowlist.json` strictly to the 6-route Apple Silicon MLX inference + health worker with explicit On/Off lifecycle (no idle auto-shutdown).
- Implemented global harness unified engine On/Off (`EngineController`, `GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}`) across `mlx`, `llama_cpp`, `ort`, `whisper`, and `pdfium`, paired with per-engine memory usage and On/Off toggles in `BrainVitalPill.tsx`, `System.tsx`, and `HarnessPanel.tsx`.
- Added Linux `bwrap` (`LinuxBwrapExecutor`) and Windows Job Object / AppContainer (`WindowsJobExecutor`) sandbox executors in `rust/lattice-sandbox`, and consolidated static/version/release checks into `rust/xtask` (`cargo xtask`).

[Release notes](releases/RELEASE_NOTES_v15.3.0.md).

## [15.2.1] - 2026-12-01 — Native Runtime, Living Studio

- Added automated Windows NSIS (`.exe`) and MSI (`.msi`) Tauri desktop installer builds (`windows-installer` job on `windows-latest` with `src-tauri/tauri.windows.conf.json`) to `.github/workflows/release.yml` alongside the macOS DMG, VSIX, PyPI wheel/sdist, and npm tarball.
- Extended `scripts/stage_release_assets.py` and `scripts/validate_release_artifacts.py` to stage, generate `.sha256` sidecars, and verify Windows NSIS and MSI installers in `SHA256SUMS-15.2.1.txt` before GitHub Release publication and `publish.yml` dispatch.
- Regenerated `output/release/v15.2.1` release evidence and synchronized all package/Cargo/OpenAPI manifests and English/Korean documentation to `15.2.1`.

[Release notes](releases/RELEASE_NOTES_v15.2.1.md).

## [15.2.0] - 2026-12-01 — Native Runtime, Living Studio

- Added native ONNX image captioning (`lattice-rag` `caption.rs`) and text-to-image diffusion generation (`diffusion.rs`, `generate.rs`), curated SHA-256 model catalog (`catalog.rs`), and resilient media lifecycle/memory management (`resilient.rs`). `lattice-host` mounts `GET /harness/images/caption/status`, `POST /harness/images/caption`, `GET /harness/images/generate/status`, `POST /harness/images/generate`, `GET /harness/modalities`, and `GET /harness/models/recommended` with policy, kill-switch, and output verification gates.
- Added the `ActionableError` contract (`lattice-harness-api` `actionable.rs`, 24 `ActionCode` variants and 16 `RemediationAction` actions) and background setup job endpoints (`POST /harness/models/setup`, `GET /harness/models/setup/progress`, `POST /harness/models/setup/cancel`).
- Added the unified bilingual (`ko`/`en`) `ActionableErrorDialog` (wrapping `UnavailableModelDialog`, mounted via `ActionableErrorHost`) for recommended model selection, live download progress, SHA-256 verification, cancellation, automatic retry, and 1-click non-model remediation without showing raw HTTP 503/500 or stack traces.
- Removed the unreferenced legacy `latticeai/services/p_reinforce.py` module and regenerated OpenAPI schemas (`frontend/openapi.json`, `frontend/src/api/openapi.ts`).

[Release notes](releases/RELEASE_NOTES_v15.2.0.md).

## [15.1.0] - 2026-12-01 — Native Runtime, Living Studio

- Removed torch, torchvision, sentence-transformers, and transformers from the product and dropped the `rag` pip extra. Text embedding and cross-encoder reranking run natively in `lattice-host` through ONNX Runtime (`lattice-rag` `OrtEmbedder` / `OrtReranker`, injected via `lattice-core` `text_models::TextModels`).
- Models are installed once with `POST /harness/models/setup` into `<data dir>/models` and are never downloaded at query time. Native vector index ids are `onnx:<name>:<dim>`; vectors from another model are reported stale (`needs_reindex`) and never mixed.
- With no model installed, search degrades to BM25/keyword only and reports `unavailable` (`rerank_unavailable`, `query_embed_unavailable`). Image captioning is removed.
- Image search is native: a `vision` model kind (ONNX image encoder `model.onnx` + text encoder `text_model.onnx` + `tokenizer.json`, CLIP/SigLIP-style `image` preprocessing via the `image` crate) is installed with SHA-256 verification through `POST /harness/models/setup`. `lattice-host` serves `GET /harness/images/status` and `POST /harness/images/{index,search,remove}` (text-to-image and image-to-image, owner-scoped SQLite index `<data dir>/image_index.sqlite3`, ids `onnx-vision:<name>:<dim>`). Execution providers: CoreML on macOS, DirectML on Windows, CPU elsewhere, with CPU fallback. Without a vision model the routes answer `503 vision_model_unavailable` and the `image_retrieval` multimodal contract reports `modality_unavailable`; with one it resolves to `native.onnx.image_retrieval`.
- The Python worker no longer serves `POST /worker/embed`, `POST /worker/rerank`, or `GET /api/embeddings/status` (now native in `lattice-retrieval`); the worker allowlist has 12 routes.
- New settings `LATTICEAI_HARNESS_EMBEDDING=native|http|off` and `LATTICEAI_ONNX_PROVIDER=auto|cpu`. Removed `LATTICEAI_RERANKER`, `LATTICEAI_RERANKER_MODEL`, `LATTICEAI_EMBEDDING_CUSTOM_TARGET`, and the `auto|huggingface|mlx|custom` embedding provider values; `hash|ollama|openai` still work.
- Deleted `latticeai/core/embedding_providers/`, `latticeai/core/rerankers.py`, `latticeai/services/embedding_recommendation.py`, `latticeai/runtime/brain_runtime.py`, `latticeai/api/search.py`, `latticeai/services/search_service.py`, and `scripts/run_neural_retrieval_eval.py`.

- Introduces an opt-in, model-agnostic Rust harness for model backends, retrieval, memory, constrained execution, macOS interaction, IPC, and evaluation.
- Updates the desktop to Tauri 2.13 and the dialog plugin to 2.9.0. Linux GTK dependencies now select glib 0.22.11 instead of the version affected by GHSA-wrw7-89jp-8q8g. macOS and Windows use their native desktop stacks.

- Native Windows role transport uses framed in-process channels without a TCP listener or socket files; Unix retains private peer-authenticated sockets. The supervised Windows worker and CLI use native lifecycle handling. On Windows the read-only CLI resolves only from fixed machine-wide tool directories, and protected system paths are denied before writes.

[Release notes](releases/RELEASE_NOTES_v15.1.0.md).

## [15.0.2] - 2026-11-30 — Native Runtime, Living Studio

- Updated the Tauri desktop dependency `serde_with` from `3.17.0` to `3.25.0` in `src-tauri`. ([PR #87](https://github.com/TaeSooPark-PTS/LatticeAI/pull/87))

[Release notes](releases/RELEASE_NOTES_v15.0.2.md).

## [15.0.1] - 2026-11-30 — Native Runtime, Living Studio

- Hugging Face downloads require commit pins by default, verify SHA-256 digests where available, and retain offline loading of cached models.
- Local inference requests accept HTTP and HTTPS URLs only, including redirects. Bandit no longer reports B615 or B310 in the Python worker.
- Added a one-page developer guide in English and Korean and simplified both READMEs.

[Release notes](releases/RELEASE_NOTES_v15.0.1.md).

## [15.0.0] - 2026-11-29 — Native Runtime, Living Studio

- Added `lattice-render` crate (native `.docx`/`.xlsx`/`.pptx`/PDF output), native PDF extraction (`360.68x` speedup) + 4 Tree-sitter ASTs, direct `llm_http`/`embed_http` transport, SQLite `cloud_budget_ledger`, and Zero-Worker Supervisor mode.
- Upgraded `lattice-retrieval` with SIMD `LATHNSW1` vectors, Leiden community detection, Global GraphRAG (`/api/brain/communities`, `/api/search/global`), and 3D graph layout (`dim=3d`, `CommunitiesPanel.tsx`, `?node=` deep links, `730`-day Chronicle, rAF chat coalescing).
- Shipped SQLite `durable_workflow_runs`, `MultiAgentRunner` (5-role Blackboard + 25 native tools), outbound MCP client (`/mcp/servers/{id}/{discover,call}`), SSE workflow streaming, `/api/realtime/ws` replay, SQLite `audit_events` SIEM export, ReactFlow DAG Studio + `StepInspectorDrawer` + linear Myers diff, Python worker slimdown (`20 -> 16` routes), `451`-path/`496`-op gateway, native `ltcai` CLI, Tauri 2.11 tray/shortcuts/deeplinks, and updated VS Code & Browser extensions.

[Release notes](releases/RELEASE_NOTES_v15.0.0.md).

## [14.9.0] - 2026-11-29 — Native Paths, Inspectable Runs

- Moved vector HNSW search, rule extraction (`lattice-core::extract`), HTML/OOXML parsing (`lattice-ingest::parse`), and 2D force-directed graph layout (`graph_layout.rs`) natively into Rust with parity and speedup gates.
- Added the Durable Run Inspector (`RunInspector.tsx`, `StepTimeline.tsx`, `lattice.workflow.trace.v2` exports, 3 manual step retries with `manual_retries_remaining`) and Saved Searches / Smart Collections (`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`) with per-owner run receipts and delete confirmation.
- Defaulted archive import in Brain Care and Settings to `merge` (requiring preview + separate confirmation for `replace`), bounded hybrid token reservations (`try_reserve_budget`/`settle_budget`), SSE streams, OOXML limits, and archive SQLite validation, wired shared `CloudBudgetMeter` + folder watch pause/resume timeline auditing, and enforced exact `14.9.0` distribution artifact filenames and signing gates.

[Release notes](releases/RELEASE_NOTES_v14.9.0.md).

## [14.8.0] - 2026-11-29 — Safe Restore, Reliable Runs

- Encrypted archive merge preserves existing attachments and adds imported files after validating any name collisions.
- Workflow conditions evaluate run inputs and completed step outputs. Approval resumes the gated step and preserves prior results.
- Workspace switches cancel pending conversation loads and discard stale responses.
- Hub model loading honors the selected revision and verifies configured SHA-256 digests for cached assets. Managed downloads record their completed commit.
- Archive imports invalidate native HNSW caches so restored vectors can be found immediately.
- The activity panel resolves the backend origin before opening its server-sent event stream.

[Release notes](releases/RELEASE_NOTES_v14.8.0.md).

## [14.7.0] - 2026-11-28 — Private Scope, Verified Index

### Added
- Owner-only `private` documents and notes inside workspaces across `lattice-core` (`viewer_scope.rs`, `graph_write/`), `lattice-retrieval` (`bm25/scoring.rs`, `vector_alignment.rs`, `knowledge_graph_api/`), `lattice-ingest` (`upload_parse.rs`, `ingest.rs`), `lattice-platform` (`share_bundle.rs`, `security_dashboard/handlers.rs`), and Brain ingestion UI/API (`transfers.ts`, `client.ts`, `useBrainIngestion.ts`, `IngestionPanels.tsx`).
- Continuous ingest/delete/revise recall@10 benchmark (`rust/lattice-retrieval/tests/hnsw_rag_eval_recall.rs`) on `datasets/rag_eval_v1.json` (`baseline=1.0000`, 5 churn rounds `[0.9990625, 0.9984375, 0.9978125, 0.99625, 0.9965625]`).
- Small-model multi-source evidence scaffolding and coverage refinement (`rust/lattice-agent/src/kernel/agentloop/synthesis.rs`) wired into `guided/args.rs`, `execution/mod.rs`, and fail-closed `verification.rs`.
- Opt-in Self-Model LLM refiner (`rust/lattice-retrieval/src/memory_api/self_model_refiner.rs`, `LATTICEAI_SELF_MODEL_LLM_REFINER=1`) strictly proposal-first through Review Center.
- Self-Model `desk::open_keys_in` snoozed-suppression regression test (`rust/lattice-retrieval/src/brain_api/desk_tests.rs`).
- Dedicated Brain Network share UI (`frontend/src/api/brainNetwork.ts`, `BrainNetworkPanel.tsx` in `BrainGovernanceHub.tsx`).

### Changed
- Flipped `LATTICEAI_VECTOR_INDEX` default from `brute` to `hnsw` across `lattice-retrieval`, `lattice-jobs`, `lattice-platform`, and `lattice-core::messages`.
- Completed Hugging Face revision pinning and SHA-256/LFS verification across `latticeai/core/hf_revisions.py`, `local_models.py`, `embedding_providers/{autodetect,text}.py`, and `model_runtime/download.py` with `LATTICEAI_HF_ALLOW_UNPINNED` / `LATTICEAI_HF_REQUIRE_PINNED` / `LATTICEAI_HF_REQUIRE_SHA256` controls.
- Updated `docs/ROADMAP.md` and `docs/ko/ROADMAP.md` from `v14.1.1` to `v14.7.0`.

Details: [docs/releases/RELEASE_NOTES_v14.7.0.md](releases/RELEASE_NOTES_v14.7.0.md).

## [14.6.0] - 2026-11-28 — Within Your Scope

### Changed
- `brain_event` automations default to owner scope (`owner_scope: "self"`). The `"workspace"` scope fires on shared items owned by others, never on private or conversation items, and never across workspaces. Multi-user triggers that watched colleagues' uploads must set the Workspace scope.
- New `source_types` and `title_contains` automation filters, with a UI form (`BrainEventTriggerForm.tsx`).
- The hooks catalog reports `executed`, `implementation`, and `not_executed_reason` fields.

### Fixed
- Dismissed or approved synthesis proposals no longer stay `pending` and block re-proposals (stale `effective_status`).
- Hugging Face revision pinning is applied on download and load paths (`LATTICEAI_HF_REVISIONS` overrides). Silent `TypeError` retries that dropped endpoint, token, or revision were removed. Already downloaded models are not re-pinned; unpinned repositories still use `main`.

### Added
- Command palette opens conversation hits and has a top-bar button; actionable search results; memory manager (view, add, search, forget); honest "Save to Brain" status; document library with filter and preview; run history filters including cancelled, show more, and an error state.
- HNSW churn recall test.

Known gap: private documents inside a workspace are not implemented (see docs/ROADMAP.md).

Details: [docs/releases/RELEASE_NOTES_v14.6.0.md](releases/RELEASE_NOTES_v14.6.0.md).

## [14.5.0] - 2026-11-27 — Living Automations

### Added
- Live automation trigger engine (`rust/lattice-platform/src/governance/workflow_designer/triggers/`) with interval scheduling, `GraphWriter` post-ingest `brain_event` dispatch, Review Queue draft staging (`source: "trigger"`), and real workspace-scoped `armed` rows on `GET /workflows/api/triggers`.
- Provenance- and trust-aware "latest" ranking (`rust/lattice-retrieval/src/temporal/trust.rs`, `rust/lattice-core/src/graph_write/frontmatter.rs`) classifying nodes into `Verified`, `Normal`, and `Draft` tiers with legacy SQLite schema compatibility.
- Active citation feedback ranking adjustments (`rust/lattice-core/src/correction_signals.rs`, `rust/lattice-retrieval/src/temporal/signals.rs`) applying workspace-scoped `wrong_source` (`0.25×`) and `useful` (`1.1×`) multipliers plus one-click "not a good source" UI (`SourceFeedback.tsx`).
- Markdown/Obsidian vault export endpoint (`POST /api/portability/vault`, `431` paths / `474` operations / `181` schemas) with YAML frontmatter, `[[wikilinks]]`, `_history/` superseded separation, secret redaction, path sanitization, and Settings UI (`VaultExportCard.tsx`).
- Capture Import Sources UI (`ImportPanel.tsx` for Obsidian, Notion, Git, Mail), searchable Conversation Library with Markdown export (`ConversationLibrary.tsx`), workflow run history/replay (`WorkflowRunHistory.tsx`), bulk review bar (`BulkReviewBar.tsx`), and date/historical search filters (`SearchFilters.tsx`).

### Fixed
- Workflow export download and run stop-button behaviors across `RunsListPanel.tsx`, `WorkflowsPanel.tsx`, and `transfers.ts`.

Details: [docs/releases/RELEASE_NOTES_v14.5.0.md](releases/RELEASE_NOTES_v14.5.0.md).

## [14.4.0] - 2026-11-27 — Measured Retrieval

### Fixed
- "Latest" questions: chat passed its 20-candidate rerank pool to the recency sort instead of the 5-document answer size; recency now only reorders the answer.
- Workspace scope is applied before the top-k cut in the no-worker chat vector lane, hybrid search, memory recall and the HNSW index.
- The v14.3.0 hash gates were measured with the vector lane inactive (8-byte seeded values read as 4-byte values). The seeding is fixed, the floors are re-measured and raised, and the gates fail if the vector lane returns nothing.
- Concurrent cold requests load the embedding model once (Hugging Face and MLX providers).
- The chat-path evaluation uses the product's query planning, embedded query text, evidence gate, rerank candidate rules and passage text; the nightly workflow measures the product retriever instead of a separate lexical baseline.

### Added
- `LATTICEAI_RERANK_CANDIDATES` values above 20 are honored (up to 64).
- The reranker is warmed at worker start in a background thread; `LATTICEAI_RERANKER=off` disables it.
- `scripts/run_neural_retrieval_eval.py` evaluates cached real weights offline.
- `pip install "ltcai[rag]"` installs `torchvision`, which the EmbeddingGemma 2 processor imports even for text.
- 3D Living Brain node labels follow the label mode, with overlap culling sized for wide glyphs; WebGL context loss pauses rendering and announces the state, and resumes on restore.

### Changed
- Hover picking in the 3D view runs at most once per frame.

Details, real-model results and limitations: [docs/releases/RELEASE_NOTES_v14.4.0.md](releases/RELEASE_NOTES_v14.4.0.md).

## [14.3.0] - 2026-11-27 — Temporal Synthesis

### Added
- Chat-path RAG evaluation ratchet (`rust/lattice-retrieval/src/rag_eval_chat.rs`) gating 248 answerable queries and 32 workspace-boundary queries under both constant and `valid_from` timestamp modes (`R@5 >= 0.98`, `MRR >= 0.85 / 0.83`, `nDCG@10 >= 0.87 / 0.86`, per-category floors, `0` leaks, `1.0` superseded exclusion).
- True `as_of` point-in-time valid-time filtering, year-only date parsing, and `as_of` state evaluation across `lattice-retrieval` and `ContextRequest`.
- Dedicated hardened share-bundle importer (`rust/lattice-core/src/graph_write/share_import.rs`) with collision-safe ID handling, workspace/owner pinning, node type allow-listing, and `knowledge_sources` exclusion.
- Expression indexes on `nodes(json_extract(metadata_json, '$.source_uri'))` and `nodes(json_extract(metadata_json, '$.filename'))` for O(log N) supersede-on-ingest identity lookups.
- Playwright visual regression tests for post-send desktop chat layout (`1024×640`, `1280×720`, `1440×900`) and cross-route `Cmd/Ctrl+K` "Today's briefing".

### Changed
- Chat keyword retrieval now uses IDF/BM25F relevance scoring and unions rule concepts with fallback query tokens, lifting chat `R@5` from `0.9194` to `>=0.98`, `MRR` from `0.6122` to `>=0.85`, `nDCG@10` from `0.6826` to `>=0.87`, and `temporal_ordering` `R@5` from `0.600` to `>=0.99` (`MRR` `0.267` to `>=0.79`).
- Self-RAG sufficiency gate now checks term coverage consistently with grounding tokenization to prevent false sufficiency on ungrounded entity-only overlap.

### Fixed
- **Desktop chat collapse after first answer:** moved post-answer automation/feedback blocks into the scrollable stream so messages and composer remain visible across `1024×640`, `1280×720`, and `1440×900`.
- **Command palette & 2D Memory Graph:** wired `Cmd/Ctrl+K` "Today's briefing" through `appStore` so it opens from any route; applied "Show superseded" in `buildExplorerModel` for both 2D and 3D views; added `scrollIntoView` for palette keyboard navigation.
- **Multi-user privacy & integrity:** filtered foreign conversation nodes out of share bundle exports; scoped temporal prefilter and version anchor queries by workspace and viewer; pushed workspace/viewer scope into SQL `WHERE` before `LIMIT` in `graph_view`, `graph_slice`, and `/api/graph/search`; and made Chronicle viewer filtering fail closed on SQL errors.

Details and metrics: [docs/releases/RELEASE_NOTES_v14.3.0.md](releases/RELEASE_NOTES_v14.3.0.md).

## [14.2.0] - 2026-11-27 — Temporal Synthesis

### Added
- Token-based chunking with parent-child sections, deterministic contextual prefixes, tree-sitter splitting for Rust, Python, TypeScript and JavaScript, and the additive `chunk_parents` table (included in export/import, share bundles and archive graph export).
- Worker route `POST /worker/rerank` (21 worker routes) and cross-encoder reranking with RRF fallback; new `rag` extra.
- Temporal ranking: time-intent prefilter, recency decay, superseded policy, `sort_by`, `include_historical`, `since`, `until`; `sort_by` on command search, MCP `knowledge_search` and `obsidian_search`; temporal ranking for document context and memory recall.
- `SUPERSEDES` marking for watch sync, note ingestion, browser current-tab capture and uploads (older versions of the latter three are kept).
- Chat query rewrite and sub-queries, MMR with a per-document cap, evidence labels, Self-RAG gate with abstention.
- `ltcai search` CLI command; `npm run test:cli` in CI.
- 3D living brain view, fixed-viewport desktop shell, frosted-glass HUD, Brain Vital Pill and command palette additions.
- Recency Accuracy, Recall@K, MRR and NDCG reporting in retrieval evaluation.

### Changed
- `LATTICEAI_EMBEDDING_PROVIDER` defaults to `auto` (was `hash`).
- Chat context budget scales with `LATTICEAI_CONTEXT_WINDOW_TOKENS`; chat local context now includes knowledge matches.
- Same-node re-ingest purges that node's stale chunks, vectors and statistics.

### Fixed
- Multi-user privacy: another user's conversation-derived graph nodes are no longer readable.
- Signed-in searches no longer end up with an empty workspace list.
- Re-ingest no longer takes over another user's content; folder pruning is owner-scoped; uploads record owner and workspace and check membership.
- Accepting a shared bundle with a chunked document and no neighbour nodes no longer fails with a foreign key error, including already issued bundles.
- Removed placeholder embedding backends that returned lexical vectors under semantic model names.
- Interface: top navigation labels no longer wrap or push controls off screen; the ingestion status message no longer moves the composer, closes the attach menu or promises later recall for a failed add; the light-theme 3D brain is no longer a black panel; phone-width home and Review Center, the admin console and the Chronicle slider handle are no longer overlapped or clipped.

Details and limitations: [docs/releases/RELEASE_NOTES_v14.2.0.md](releases/RELEASE_NOTES_v14.2.0.md).

## [14.1.2] - 2026-11-25 — Living Synthesis

### Changed
- **Repository-Wide Comment & Suppression Removal:**
  - Stripped all human-written comments, docstrings, JSDoc, and suppression directives across Python, TypeScript/JavaScript, Rust, Shell, CSS, and HTML source files, preserving only required shebangs and `/// <reference ... />` directives.
  - Resolved all surfaced Ruff, mypy, TypeScript, and Clippy issues directly in source code without weakening any global lint or type-check configuration.
- **Permanent No-Comments Gate (`scripts/check_no_comments.mjs`, `package.json`, `.github/workflows/ci.yml`):**
  - Added `npm run check:no-comments` using `@babel/parser`, Python `ast` + `tokenize`, and Rust/Shell/CSS/HTML lexers, wired into `npm run lint` and CI.
  - Updated `AGENTS.md`, `CONTRIBUTING.md`, and Korean mirrors with the permanent no-comments rule.

## [14.1.1] - 2026-11-25 — Living Synthesis

### Changed
- **Repository-Wide Python Formatting & Blame Hygiene (`.git-blame-ignore-revs`, `package.json`, `.github/workflows/ci.yml`):**
  - Formatted all 219 Python files with `ruff format .` in a dedicated format-only commit (`55ba57c381a433066fd94434c3a6250c4a1beb59`) and recorded it in `.git-blame-ignore-revs` so `git blame` remains clean.
  - Updated `npm run lint:python` (run by `.github/workflows/ci.yml`) to enforce `ruff format --check .` alongside `ruff check .` and `npm run typecheck:python`.
- **Global `C901` Enforcement (`pyproject.toml`, `latticeai/api/models.py`, `latticeai/api/worker_compute.py`, `tests/unit/test_worker_compute_extract.py`):**
  - Decomposed `create_models_router` and `create_worker_compute_router` into focused module-level sub-registrars and helper functions at or below McCabe `max-complexity = 20` with zero API/OpenAPI drift.
  - Removed `"C901"` from `[tool.ruff.lint.per-file-ignores]` for `"latticeai/api/*.py"` and `"latticeai/app_factory.py"` (zero `C901` exemptions remaining repository-wide) and split `/worker/extract` tests into `tests/unit/test_worker_compute_extract.py` to stay under the 1,000-line file ceiling.
- **Server i18n Ratchet Closed (`scripts/check_server_i18n.mjs`):**
  - Audited `worker_compute_render.py` and `worker_resilience.py`, registered both explicitly in `NON_ROUTER_HELPERS`, and updated `scripts/check_server_i18n.mjs` to fail closed (`exit 1`) on any future unclaimed `latticeai/api/*.py` module (`0 unclaimed`).
- **Container Ownership & Permissions Hygiene (`Dockerfile`):**
  - Added explicit `--chown=lattice:lattice --chmod=0755` to the `lattice-host` runtime copy on line 43 so binary ownership and executable permissions are explicit and consistent across all runtime stage copies.

## [14.1.0] - 2026-11-25 — Living Synthesis

### Fixed
- **Unified Rust ↔ Python UTC Timestamps (`rust/lattice-core/src/graph_write/clock.rs`, `lattice_brain/utils.py`, `lattice_brain/graph/_kg_fsutil.py`):**
  - Unified Python's `local_now()`, `now_iso()`, `_recency_score()`, and `_safe_iso_from_stat_mtime()` onto offset-free UTC (`YYYY-MM-DDTHH:MM:SS`) matching Rust's pure-Rust `SystemClock::now_iso()`, eliminating 9-hour skew on non-UTC hosts.
  - Updated contradictory pre-v14.0.0 local-time comments across `clock.rs`, `workspace/pyutil.rs`, `retrieval/routes/mod.rs`, `chat/turn.rs`, and `command_center_api/store.rs`, and added Rust and Python regression tests (`tests/unit/test_timestamp_utc_consistency.py`) verifying zero skew under `Asia/Seoul`, `America/New_York`, and `UTC`.
- **Tauri Production Pinned-Port Policy (`src-tauri/src/topology.rs`, `src-tauri/src/backend.rs`):**
  - Added explicit `PortPolicy` (`PinnedProduction` vs. `AllowDynamicFallback`), pinning production builds strictly to `PINNED_PRODUCTION_PORT` (`4825`) so the runtime gateway origin never diverges from `tauri.conf.json` CSP and `capabilities/default.json`.
  - Replaced silent upward port fallback (`4826+`) in production with fail-fast conflict detection and actionable `gateway_error` diagnostics, backed by unit tests verifying policy enforcement and config/capability parity.

### Changed
- **Python Exception Narrowing & Ruff Strictness (`pyproject.toml`, `lattice_brain/`, `latticeai/`, `scripts/`, `tests/`):**
  - Replaced all broad `except Exception` / `# noqa: BLE001` catches (including all 6 blocks in `lattice_brain/multimodal/images.py` and all 6 in `latticeai/models/router/loading.py`) with concrete exception tuples.
  - Enabled `"BLE"` globally in `[tool.ruff.lint] select`, lowered `[tool.ruff.lint.mccabe] max-complexity` from `30` to `20` (refactoring all 12 functions exceeding 20 into cohesive helpers), and trimmed `[tool.ruff.lint.per-file-ignores]` (`S603`, `S105`, `S108`) to the minimum required files while keeping `S608` active on production code.
- **Rust Auth Messages, Infallible Tauri Commands & Docstrings (`rust/lattice-auth/`, `src-tauri/src/main.rs`, `lattice_brain/quiet.py`):**
  - Moved `CSRF_DENIED_DETAIL` and `CSRF_ERROR_CODE` into `rust/lattice-auth/src/messages.rs` and replaced raw reason strings in `csrf.rs` with the structured `CsrfReason` enum (preserving byte-identical HTTP 403 JSON responses).
  - Updated infallible Tauri commands `backend_status` and `shutdown_backend` to return `BackendStatus` directly via `tauri::AppHandle` instead of `Result<BackendStatus, String>`.
  - Updated `lattice_brain/quiet.py` docstring to reflect that `lattice_brain.quiet` is the single source of truth for suppressed-exception logging.
- **TypeScript 7 `noUncheckedIndexedAccess` (`tsconfig.json`, `frontend/src/`):**
  - Enabled `"noUncheckedIndexedAccess": true` and resolved all 457 resulting TypeScript errors across 68 frontend source and test files while preserving 100% Vitest coverage across statements, branches, functions, and lines (`113` files, `1,852` tests).
- **PR Visual Regression Gate (`.github/workflows/ci.yml`):**
  - Enabled the Playwright `visual` smoke job on pull requests as well as pushes to `main`.
- **v14.1.0 Documentation Modernization:**
  - Refreshed all canonical and reference Markdown documentation across the repository root, `docs/`, extensions, crate maps, and Korean mirrors (`README.ko.md`, `docs/ko/`) to `v14.1.0`, pruning superseded pre-v13 prose and stale `v12.x` roadmap entries.

## [14.0.0] - 2026-11-25 — Living Synthesis

### Security & Reliability
- **Auth & Rate Limiting (`rust/lattice-auth/src/{password.rs,ratelimit.rs,csrf.rs,routes.rs}`):**
  - Replaced panicking `.expect()` calls in `hash_password` with `Result<String, PasswordError>`, upgraded new hashes to versioned `$scrypt$n=14,r=8,p=1${salt}:{key}` (with legacy `{salt}:{key}` verification compatibility), and tightened `stored_is_hashed`.
  - Bounded rate-limiter maps (`MAX_ENTRIES = 10_000`) with expired-first and oldest-entry eviction, mutex poison recovery, and unified HTTP `429` + `Retry-After` responses across `check_ip` and `enforce`; standardized CSRF denial messages to English.
- **Zero-`libc` Pure-Rust Clock & Fail-Closed Host (`rust/lattice-core/src/graph_write/clock.rs`, `rust/lattice-host/src/{gateway/mod.rs,supervisor/,main.rs}`):**
  - Removed all `unsafe` `libc` FFI clock calls and the `libc` dependency from `lattice-core` in favor of pure-Rust UTC arithmetic (`civil_from_days`).
  - Made `GatewayState::with_client` fail closed when building the no-redirect proxy client fails and replaced `std::env::set_var` with `EnvOverlayProbe`.
- **Non-Blocking Tokio I/O & Bounded Caches (`rust/lattice-ingest/`, `rust/lattice-chat/`, `rust/lattice-retrieval/`, `rust/lattice-jobs/`):**
  - Offloaded blocking `std::fs` calls in `local_files_api/local.rs` and document session persistence in `documents.rs` to `tokio::task::spawn_blocking` (releasing mutexes before disk I/O).
  - Bounded `cloud/budget.rs` (`4,096` scopes) and `native_hnsw.rs` (`32` graphs) with LRU eviction and poison recovery.
  - Preserved partial drain outcomes on failure in `lattice-jobs`, surfaced claim-release errors, and added a loopback/Bearer defense-in-depth guard on `/host/jobs`.
- **Python Worker & Packaging (`pyproject.toml`, `lattice_brain/`, `latticeai/`):**
  - Platform-guarded `mlx-vlm`/`mlx-lm` in `local`/`all` extras (`darwin`/`arm64`), added `hnswlib`/`pyautogui` to `all`, removed empty extras, fixed Changelog URL, and re-enabled Ruff `S608`/`S105`/`S108`/`S603`/`S604`/`S607` security rules.
  - Added `ContextVar`-scoped `llm_router_scope` DI, safe `LATTICEAI_VECTOR_DIM` parsing + pre-compiled embedder regexes + `embed_async`, shared `record_suppressed`, bounded security rate buckets + CIDR warnings, side-effect-free `todo_read`, and narrowed exception handling.
- **Desktop Shell & Extensions (`src-tauri/`, `vscode-extension/`, `browser-extension/`):**
  - Serialized async Tauri gateway `start`/`stop`/`restart` lifecycle without `std::env::set_var` or TOCTOU races, enforced loopback origin validation and safe port wrapping, moved `/usr/bin/osascript` folder picking to `spawn_blocking`, and pinned capabilities & CSP to `127.0.0.1:4825` without `'unsafe-inline'`.
  - Added optional Bearer auth, TTL single-use approval token cache, stream timeouts, live config reload, and cross-platform VSIX packaging (`scripts/vsix-cli.mjs`) to `vscode-extension`; narrowed `browser-extension` host permissions to port `4825` with live DOM visibility capture, UTF-8 byte truncation, and end-to-end fetch timeouts.

### Changed
- **Strict TypeScript 7 Frontend (`tsconfig.json`, `vitest.config.mts`, `package.json`, `frontend/src/`):**
  - Enabled `noImplicitReturns`, `noFallthroughCasesInSwitch`, `noUnusedLocals`, `noUnusedParameters`, and `verbatimModuleSyntax`; extracted `AppRouteView.tsx`; moved runtime UI packages from `devDependencies` to `dependencies`; added desktop-origin retry and SSR-safe storage guards; kept 100% Vitest coverage across 113 test files.
- **CI/CD & Digest-Pinned Multi-Stage Docker (`.github/workflows/{ci,release,publish}.yml`, `Dockerfile`, `.dockerignore`):**
  - Added `rust-windows` (`windows-latest`), `tauri-check` (`macos-latest`), and `docker-smoke` CI jobs, top-level `permissions: contents: read`, and pinned `taiki-e/install-action` for `cargo-nextest`.
  - Pinned all multi-stage `Dockerfile` base images by SHA256 digest and added a `frontend-builder` stage with `.dockerignore` updated to include `frontend/`.
- **14.0.0 Architecture Documentation (`ARCHITECTURE.md`, `docs/architecture.md`, `docs/ko/`, `rust/lattice-{agent,platform}/ARCHITECTURE.md`):**
  - Modernized all canonical architecture documents and Korean mirrors to `14.0.0` and removed obsolete pre-14 dead-module history and stale compatibility alias notes.

## [13.9.0] - 2026-11-24 — Living Synthesis

### Fixed
- **Workspace-Scoped Integrity Checks & Repairs (`rust/lattice-core/src/integrity/{mod.rs,repair.rs}`, `rust/lattice-retrieval/src/brain_api/extensions.rs`):**
  - Scoped `check_graph_integrity_scoped` and `execute_integrity_repair` (both `dry_run: true` and `dry_run: false`) strictly to the authorized `workspace_id`, requiring explicit admin authorization (`require_admin`) for global or cross-workspace mutations.
- **Single-Writer Pool Enforcement (`rust/lattice-core/src/db.rs`, `rust/lattice-retrieval/src/brain_api/extensions.rs`):**
  - Added `Store::write_conn` and routed all integrity repair, entity merge/rollback, knowledge correction, and embedding registry writes through the shared `Store` single-writer pool instead of opening secondary SQLite connections.
- **Workspace Target Ownership Validation (`rust/lattice-core/src/{entity_resolution_ext.rs,learning_loop.rs}`, `rust/lattice-retrieval/src/brain_api/extensions.rs`):**
  - Added `rollback_entity_merge_in_workspace`, `verify_correction_target_workspace`, `update_correction_status_in_workspace`, and `revert_knowledge_correction_in_workspace`, rejecting cross-workspace node, edge, correction, and entity-merge targets with HTTP `403`.
- **Windows Handle-Pinned Sandbox I/O (`rust/lattice-agent/src/tools/safe_io.rs`):**
  - Replaced the non-Unix leaf-only check with Windows component-by-component handle-pinned traversal (`CreateFileW` with `FILE_FLAG_OPEN_REPARSE_POINT`, `GetFileInformationByHandle`, and `GetFinalPathNameByHandleW` root verification) across read, write, and create-new paths.
- **Real-Model RAG Grounding Gate (`scripts/run_real_model_rag_eval.py`, `tests/unit/test_real_model_rag_eval.py`):**
  - Added claim-level evidence grounding and citation verification (`score_grounded_answer`) that penalizes unsupported/hallucinated claims and fabricated citations in `claim_support_rate`.
- **Diagnostics Posture Gate (`rust/lattice-host/src/gateway/mod.rs`, `rust/lattice-host/tests/gateway_posture.rs`):**
  - Moved `GET /host/diagnostics` inside the `require_open_posture`-protected `native` router.

### Added
- **Unified OpenAPI Schema & Typed Client (`rust/lattice-retrieval/src/brain_api/routes.rs`, `rust/fixtures/openapi/memory_brain.json`, `frontend/openapi.json`, `frontend/src/api/openapi.ts`):**
  - Folded all 16 Digital Brain extension endpoints directly into `brain_api::MOUNTED` and `brain_api::router`, removed the temporary split mount in `lattice-host`, and regenerated `frontend/openapi.json` and `frontend/src/api/openapi.ts`.
- **Interactive React Brain Governance Panels (`frontend/src/api/brainGovernance.ts`, `frontend/src/features/brain/governance/`, `frontend/src/i18n/brain/governance.ts`):**
  - Built and wired five lazy-loaded React views (`IntegrityRepairPanel`, `EntityMergePanel`, `KnowledgeCorrectionsPanel`, `EmbeddingRegistryPanel`, `ClustersGapsPanel`) into `Brain.tsx` with full EN/KO i18n and Vitest component tests.
- **Nightly Real-Model RAG Evaluation Workflow (`.github/workflows/nightly-rag-eval.yml`):**
  - Scheduled daily real-model RAG evaluation (`schedule` + `workflow_dispatch`) with graceful `skipped`/`unavailable` reporting when endpoints are unset, decoupled from fast PR CI.

## [13.8.0] - 2026-11-24 — Living Synthesis

### Added
- **P0.1 Authentic RAG Accuracy & Evaluation Framework (`rust/lattice-retrieval/src/rag_eval_grounded.rs`, `rag_eval_dataset.rs`, `datasets/rag_eval_v1.json`, `scripts/generate_rag_eval_dataset.py`, `scripts/run_real_model_rag_eval.py`):**
  - Separated `EvalExecutionMode` (`FixtureDeterministic`, `RealModelLocal`, `RealModelCloud`, `RetrievalOnly`, `EndToEnd`) and `EvalModelStatus` (`Executed`, `FixtureOnly`, `Skipped`, `Unavailable`) with complete provenance metadata (`EvalRunMetadata`) and added a versioned 320-query benchmark dataset across all 9 required categories (`rag-eval-v1.0.0`).
- **P0.2 Knowledge Graph Data Integrity Checker & Safe Repair (`rust/lattice-core/src/integrity.rs`, `rust/lattice-core/tests/integrity_fault_injection.rs`, `GET /api/brain/integrity`, `POST /api/brain/integrity/repair`):**
  - Added unified corruption/drift/cycle/cross-workspace checker, dry-run blast-radius planner, pre-repair `VACUUM INTO` snapshot backup, safe auto vs. approval-gated repair execution, and full fault-injection tests.
- **P0.3 Entity Resolution Disambiguation, Persistent Audit & Selective Rollback (`rust/lattice-core/src/entity_resolution.rs`, `entity_resolution_ext.rs`, `/api/brain/entities/{candidates,merge,rollback}`):**
  - Fixed type-scoped exact clustering (`(node_type, key)`) to prevent cross-type homonym merges, and added fuzzy + multi-signal scoring, `AutoMerge`/`ReviewCandidate`/`RejectedHomonym` bands, persistent `entity_aliases`/`entity_merge_audit`/`entity_do_not_merge` tables, strict cross-workspace merge prohibition, edge migration, and selective `rollback_entity_merge`.
- **P0.4 TOCTOU-Safe FD Sandbox, Cloud Egress PII/Secret Masking & Prompt-Injection Guard (`rust/lattice-agent/src/tools/safe_io.rs`, `content/untrusted.rs`, `rust/lattice-agent/tests/security_sandbox_toctou.rs`, `rust/lattice-core/src/redact.rs`, `rust/lattice-chat/src/pipeline/answers.rs`):**
  - Implemented handle-relative `openat` + `O_NOFOLLOW` + `O_CLOEXEC` + `fstat` `(st_dev, st_ino)` workspace I/O, compiled `OnceLock` PII + secret redaction applied to cloud prompts, KG context, `LoopTrace`, and `/host/diagnostics`, workspace-scoped `DurableWorkflowStore::load_scoped`, `ingestion_jobs.workspace_id`, symlink escape guards in `fs.rs`/`watch.rs`, sensitive-path denylist in `local_files_api/local.rs`, attached short-flag path validation, and EN/KO untrusted-content framing.
- **P1.1–P1.7 Core Intelligence, Shadow Embeddings, Multi-Agent & Learning Loop (`rust/lattice-core/src/{temporal.rs,embedding_registry.rs,learning_loop.rs}`, `rust/lattice-retrieval/src/bm25/`, `rust/lattice-agent/src/kernel/{workflow.rs,multi_agent.rs}`, `rust/lattice-retrieval/src/brain_api/extensions.rs`):**
  - Aligned bi-temporal fields & `edges_v2` provenance + `GraphWriter::terminate_edge`; added BM25F hub fan-out caps, near-duplicate dedup, lexical phrase reranker, unified `score_explanation`, and `fallbacks`; fixed Python `embedding_index_contract` schema parity and added persistent `EmbeddingModelRegistry` + resumable shadow re-indexing, quality-gated cutover, and instant rollback; added `StepErrorKind`, `PartialSuccess`, `ImpactPreview`, redacted trace export, 5-role least-privilege `MultiAgentSession`, and local-only `knowledge_corrections` learning loop.
- **P2 & P3 Product Usability, Desktop Watchdog & Org Governance (`rust/lattice-ingest/`, `rust/lattice-host/`, `rust/lattice-platform/`, `latticeai/models/model_providers.py`, `frontend/src/features/library/`):**
  - Consumed `DebouncedWatchEngine::poll_batch` directly with `moved_from_uri` relocation and per-watch `paused` support; surfaced `Origin Country → Vendor → Execution` hierarchy in `ModelsPanel.tsx`; added worker health-watchdog & redacted `GET /host/diagnostics`; added `GET /api/brain/clusters`, `GET /api/brain/gaps`, `Modality::Video`, `prune_audit_events_before`, and offboarding revocation receipts in `orgs::remove_member`.

## [13.7.2] - 2026-11-24 — Living Synthesis

### Changed
- **Canonical Domain Module Paths (`rust/lattice-agent`, `rust/lattice-platform`, `rust/lattice-host`, `rust/lattice-chat`, `rust/lattice-retrieval`):**
  - Migrated all 77+ internal callers and integration tests across the Rust workspace to import directly from canonical domain paths (`lattice_platform::<domain>::*`, `lattice_agent::<group>::*`).

### Removed
- **Obsolete Crate-Root Compatibility Re-export Maps & Scaffold Stub (`rust/lattice-agent/src/lib.rs`, `rust/lattice-platform/src/lib.rs`, `rust/lattice-chat/src/lib.rs`):**
  - Removed the flat crate-root `pub use` compatibility maps from `lattice-agent` and `lattice-platform` so the public API surface is strictly domain-scoped.
  - Removed the unused `lattice_chat::crate_ready()` scaffold stub.

## [13.7.1] - 2026-11-24 — Living Synthesis

### Removed
- **Dead Legacy `forward()` Fallbacks & Compatibility Scaffolding (`rust/lattice-ingest`, `rust/lattice-platform`, `rust/lattice-retrieval`):**
  - Removed legacy `forward()` fallbacks in `POST /api/ingestion/jobs/:job_id/resume`, `POST /api/ingestion/folder`, `POST /knowledge-graph/local/index`, and `POST /api/browser/read-url`; all endpoints now write natively via `GraphWriter` / `NoteIngestor` and return HTTP `503` consistently when `GraphWriter` is unwired.
  - Deleted unused `local_files_api::forward`, `browser_api::forward`, `local_files_api::require_seam`, `local_files_api::http::seam_error`, `search_api::require_seam`, and `lattice_platform::crate_ready()`.
- **Pre-`13.7.0` Review/Plan/Legacy Docs (`docs/`, `docs/ko/`):**
  - Deleted pre-`13.7.0` review reports (`CODE_REVIEW_2026-11-20.md`, `reviews/CODEBASE_REVIEW_AND_IMPROVEMENT_ROADMAP.md`), obsolete `v11.x` migration plans, and `LEGACY_COMPATIBILITY.md` (and Korean mirrors) while preserving all benchmark documents (`ADAPTIVE_HARNESS_BENCHMARK.md`, `BENCHMARKS.md`, `PERFORMANCE.md`).

### Added
- **Git Interop & Unwired-`GraphWriter` 503 Integration Tests (`rust/lattice-ingest/tests/local_files_replay.rs`):**
  - Added `source: "git"` integration test against a temporary `git init` repository (`dry_run` + live commit ingestion) and `unwired_graph_writer_returns_503_consistently` verifying HTTP `503` across all ingestion endpoints.

## [13.7.0] - 2026-11-24 — Living Synthesis

### Added
- **Native Rust Obsidian & Interop Bridges (`rust/lattice-ingest/src/local_files_api/interop.rs`, `rust/lattice-ingest/src/local_files_api/ingest.rs`, `rust/lattice-ingest/tests/local_files_replay.rs`):**
  - Replaced legacy forwarding to retired Python worker routes with native `GraphWriter` ingestion for Obsidian vaults (`[[wikilink]]` `LINKS_TO` edges, `#tags`, `dry_run` preview) and `notion` (directory & `.zip` export), `git` (commit log & changed-file stats), and `mail` (`.eml` & `.ics` `VEVENT`) interop bridges.

### Changed
- **Native ESM Vite 8 & Vitest 5 Configs (`vite.config.mts`, `vitest.config.mts`, `tsconfig.json`):**
  - Migrated `vite.config.ts` and `vitest.config.ts` to `.mts` using `fileURLToPath` + `readFileSync`, eliminating Vite 8's `configLoader: 'native'` deprecation warning.
- **`v13.0.0+` Release Ledger & Modernized `ARCHITECTURE.md`:**
  - Pruned all pre-`v13.0.0` (`v12.x`) release notes and updated `scripts/check_current_release_docs.mjs` and `tests/unit/test_server_app_decomposition.py` to enforce the `v13.0.0+` floor.
  - Modernized `ARCHITECTURE.md` and `docs/ko/ARCHITECTURE.md` concisely to `13.7.0`, removing stale pre-v13 migration history.

## [13.6.0] - 2026-11-24 — Living Synthesis

### Changed
- **Zero-TS5 Native TypeScript 7 OpenAPI Codegen (`scripts/generate_openapi_types.mjs`, `scripts/check_openapi_drift.mjs`, `package.json`, `package-lock.json`):**
  - Replaced `openapi-typescript@7.13.0`, the `openapi-ts5` (`npm:typescript@^5.9.3`) alias, `scripts/run_openapi_typescript.mjs`, and the `package.json` `overrides` workaround with a deterministic zero-dependency ESM OpenAPI 3.x-to-TypeScript declaration generator (`scripts/generate_openapi_types.mjs`).
  - Restored `typecheck:frontend` directly to `npx tsc -p tsconfig.json --noEmit` on `typescript@7.0.2` (`tsgo`) with zero TypeScript 5 dependencies remaining in `package-lock.json`.
- **Domain-Modularized Unit Test Suite (`tests/unit/_runtime_test_fakes.py`, `tests/unit/test_*.py`):**
  - Split the five monolithic `tests/unit/test_cov_p1b_remaining*.py` coverage bundles (3,379 lines) into nine focused domain unit test modules (`170–449` lines each) sharing `_Done`, `_Popen`, `_UrlResp`, and `_fast_deadline` via `tests/unit/_runtime_test_fakes.py`, preserving all 45 tests and `>= 96%` Python line coverage.

## [13.5.0] - 2026-11-24 — Living Synthesis

### Added
- **Cross-Platform One-Way Qwen3.8 27B 4-bit Setup & Memory-Pressure Tuning (`latticeai/services/engine_adapters.py`, `latticeai/services/model_engines.py`, `latticeai/services/model_runtime/`, `rust/lattice-platform/src/modelops/`, `frontend/src/features/library/ModelsPanel.tsx`):**
  - Added OS-aware `resolve_engine_installer()` supporting Windows `winget` (`Ollama.Ollama`, `ggml.llamacpp`, `ElementLabs.LMStudio`) + `pip` `llama-cpp-python[server]` fallback, Linux `curl` Ollama installer + `pip` fallbacks, and macOS Apple Silicon `omlx` Homebrew + zero-Homebrew GitHub Release universal2 wheel fallback (`~/.omlx/venv`).
  - Added automatic cross-platform routing (`resolve_cross_platform_model_request`, `_recommended_with_engine_options`, Rust `probe.rs`, `scan.rs`, `probe_sysinfo.rs` Windows RAM & `winget` detection), `unsloth/Qwen3.8-27B-GGUF` public mirror fallback, and default `HF_XET_HIGH_PERFORMANCE=1` high-speed transfers.
  - Added live available-RAM pressure detection (`host_available_ram_gb`) across macOS, Linux, and Windows so `omlx_serve_args` dynamically switches to `--memory-guard safe`, `--hot-cache-max-size 1GB`, and `--max-concurrent-requests 1` when concurrent apps tighten 32GB memory, plus GPU/quantized-KV `llamacpp_serve_args`.
  - Connected automatic plan confirmation token binding in `status.install_engine` and `install_required` consent gating in `ModelsPanel.tsx` for true single-click engine installation, download, server startup, and model load.

### Changed
- **TypeScript 7 (`tsgo`) & `@babel/parser` AST Migration (`package.json`, `scripts/check_i18n_literals.mjs`, `scripts/run_openapi_typescript.mjs`):**
  - Upgraded root `typescript` from `^5.9.3` to `^7.0.2`, migrated `scripts/check_i18n_literals.mjs` from the TypeScript 5 compiler AST API to `@babel/parser`, and isolated `openapi-typescript` behind `scripts/run_openapi_typescript.mjs`.
- **Modular Refactoring & Dead-Code Cleanup (`latticeai/services/{engine_adapters.py,model_engines.py,model_loading.py,model_catalog.py}`, `latticeai/core/policy.py`, `frontend/src/{routes.ts,lib/folderPicker.ts}`, `rust/Cargo.toml`):**
  - Extracted `engine_adapters.py` (`EngineAdapter` registry) from `model_engines.py` and unified duplicated blocking/SSE 7-way engine preparation logic in `model_loading.py` (`716 -> 492` lines).
  - Removed orphaned `recommend_models_for_pc` (`model_catalog.py`), unused `capabilities_for_role` (`policy.py`), unused `routeAliases` (`routes.ts`), unused `hasBrowserFolderPicker` (`folderPicker.ts`), unused workspace crate `walkdir` (`rust/Cargo.toml`), and redundant `tests/unit/test_model_loading_deps.py`.

## [13.4.2] - 2026-11-24 — Living Synthesis

### Added
- **oMLX Engine & Qwen3.8 27B 4-bit Support (`latticeai/models/model_providers.py`, `latticeai/services/model_engines.py`, `latticeai/services/model_runtime/`, `latticeai/services/model_capability_catalog.py`):**
  - Integrated `omlx` (`jundot/omlx`) as a first-class local server engine with hardware-tuned KV cache & memory-guard flags (`ensure_omlx_server`, `omlx_serve_args`), Hugging Face cache `org--repo` normalization, and `/engines` status reporting.
  - Lowered `mlx-community/Qwen3.8-27B-4bit` `recommended_ram_gb` from `48.0` to `32.0` after Apple M5 32GB verification and exposed `omlx` models in both recommended and downloadable catalogs.

## [13.4.1] - 2026-11-23 — Living Synthesis

### Fixed
- **Dependency Major/Breaking Upgrades (`#58`, `#60`, `#61`):**
  - **Frontend (`package.json`, `tsconfig.json`, `frontend/src/vite-env.d.ts`):** Resolved `openapi-typescript@7.13.0` peer dependency conflict with `typescript@7.0.2` via `overrides`, migrated `tsconfig.json` away from removed `baseUrl` to relative `paths`, added `vite/client` reference types for CSS side-effect imports, and maintained 100% Vitest 5.1.1 coverage across all 111 test files.
  - **Rust Workspace (`rust/`, `src-tauri/`):** Updated `lattice-core`, `lattice-auth`, `lattice-agent`, `lattice-chat`, `lattice-ingest`, `lattice-retrieval`, and `lattice-platform` for `sha2` 0.11 / `digest` 0.11, `rusqlite` 0.43, `fancy-regex` 0.20, `axum` 0.8, `scrypt` 0.12, `zip` 9, `reqwest` 0.13, and `tauri` 2.11.6.

## [13.4.0] - 2026-11-20 — Living Synthesis

### Added
- **Universal Adaptive Agent Harness (`rust/lattice-agent/src/kernel/`):**
  - Added 3-turn runtime micro-probing (`probe.rs`) scoring action contract fidelity, menu selection, and grounding truthfulness (`agent_profile_probe.json` cache with runtime demotion updates) with zero per-model code branches.
  - Added observation-first tool ranking (`guided/ranking.rs`) and bilingual (`en`/`ko`) domain classification (`guided/domain.rs`, `guided/args.rs`, `guided/suggestions.rs`) so inspection actions (`computer_ui_inspect`, `web_search`, `web_fetch`, `read_file`) execute ahead of blind actuation.
  - Added deterministic UI element bounding-box center resolution (`execution/ui_resolve.rs`) computing exact click coordinates `(x + w/2, y + h/2)` for named controls, plus malformed-JSON repair and ChatML completion prefill (`execution/{repair.rs,mod.rs}`, `parse/action_salvage_text.rs`).
  - Added active vs. superseded evidence separation (`transcript/rag_grounding.rs`, `transcript/summaries.rs`) isolating `[ACTIVE GROUNDED EVIDENCE]` facts from superseded knowledge nodes and enforcing fail-closed abstention.
- **Native Web Harness & Computer Use Bridge (`rust/lattice-agent/src/tools/web/{mod.rs,html.rs,tests.rs}`, `latticeai/tools/{web.py,computer.py}`):**
  - Modularized native Rust web fetching and HTML extraction and aligned Python worker web/computer-use tool schemas and bridge parity (`tests/unit/test_web_and_cu_tools.py`, `rust/lattice-platform/tests/mcp_replay.rs`).
- **25-Task Empirical Benchmark Suite & Documentation (`scripts/benchmark_adaptive_harness.py`, `rust/lattice-host/examples/harness_bench.rs`, `docs/ADAPTIVE_HARNESS_BENCHMARK.md`, `docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md`):**
  - Added a reproducible 3-arm empirical harness benchmark (`tests/unit/test_adaptive_harness_benchmark.py`, `rust/lattice-agent/tests/adaptive_harness.rs`) demonstrating `28.0%` raw / `24.0%` uncalibrated standard -> `84.0%` (`+56.0 pp` vs raw / `+200.0%` relative gain, `100.0%` Computer Use, `100.0%` RAG Grounding, `80.0%` Tool Calling, `80.0%` Web Handling, `-63.3%` latency vs standard) on local `Qwen2.5-0.5B-Instruct-Q4_K_M`.
- **100% EN <-> KO Bidirectional Documentation Parity (`docs/ko/**`, `scripts/check_doc_languages.mjs`):**
  - Completed pure-Korean mirrors and bidirectional language switcher badges across all canonical GitHub Markdown docs (`npm run docs:check-languages` 100% parity gate).

## [13.3.1] - 2026-11-19 — Living Synthesis

### Added
- Split `rust/lattice-ingest/src/incremental_sync.rs` into two-phase `plan_incremental_sync` + `commit_incremental_sync` (`IncrementalSyncPlan`) and extracted `rust/lattice-ingest/src/local_files_api/watch_deliver.rs` (`try_incremental_sync_async`) so watched-folder edits under semantic `EmbeddingIndexContract`s run async `/worker/embed` only for modified chunks and reuse cached vectors for unchanged sections (verified end-to-end in `rust/lattice-ingest/tests/vault_watch_bridge.rs`).
- Added claim-level verification telemetry (`MessageClaimVerification`, `parseGrounding` parsing, and bilingual `ClaimVerificationStrip` in `frontend/src/features/brain/AnswerProof.tsx` + `BrainConversation.tsx`) surfacing claim support %, citation precision %, numeric/polarity mismatches, superseded source leaks, and abstention recommendations at 100% Vitest coverage.
- Added bilingual `ConsolidationEpistemicSummary` in `frontend/src/features/brain/BrainIntelligencePanel.tsx` surfacing `entity_resolution` (scanned entities, merge clusters, preview candidates / applied `SAME_AS` edges) and `temporal_timeline` (active, historical, unreached facts, and active temporal conflict badge) at 100% Vitest coverage.
- Added `.github/dependabot.yml` for weekly dependency monitoring across `pip`, `npm` (root + `vscode-extension`), `cargo` (`rust` + `src-tauri`), and `github-actions`.

## [13.3.0] - 2026-11-19 — Living Synthesis

### Added
- Added `WorkerSeamClient::post_idempotent_compute` and `post_idempotent_compute_with_policy` (`rust/lattice-core/src/worker.rs`) and wired deterministic SHA-256 `x-lattice-idempotency-key` compute retries across `/worker/parse`, `/worker/extract`, `/worker/embed`, and `/worker/render/*` (`enrich.rs`, `garden_api/process.rs`, `knowledge_graph_api/ingest.rs`, `query_embed.rs`, `tools/meta.rs`, `security_dashboard/export.rs`, `lattice-chat/src/{intents,turn,worker}.rs`).
- Wired `lattice_retrieval::grounding::verify_grounding_and_abstention` into `assess_answer_grounding` (`rust/lattice-chat/src/helpers.rs`) to emit `claim_verification` telemetry alongside existing grounding verdicts.
- Wired `lattice_core::entity_resolution` and `lattice_core::temporal::query_temporal_timeline` into `BrainIntelligenceService::consolidate` (`rust/lattice-retrieval/src/brain_api/consistency.rs`), non-blocking `DebouncedWatchEngine` + `sync_document_incremental` into `rust/lattice-ingest/src/local_files_api/watch_bridge.rs`, and `DurableWorkflowStore` atomic checkpoints into `rust/lattice-platform/src/governance/workflow_designer/executor.rs`.
- Added safe local-wall-time wrappers (`local_wall_parts`, `local_iso_for`, `naive_local_secs`, `local_offset_for_naive_wall`) in `rust/lattice-core/src/graph_write/clock.rs` and removed 6 duplicated `unsafe libc` blocks across `lattice-platform` and `lattice-retrieval` (dropping the unused `libc` dependency from `rust/lattice-retrieval/Cargo.toml`).

### Changed
- Eliminated all 9 remaining non-test `.unwrap()` calls across `rust/lattice-platform/src/` (`0` non-test `.unwrap()` calls remaining across the Rust workspace).
- Split the last remaining >800-line hand-written production source files (`rust/lattice-chat/src/{cloud/provider.rs,intents.rs,helpers.rs}` → `provider_tests.rs`, `intents_tests.rs`, `helpers_tests.rs`; `lattice_brain/graph/_kg_common/extraction.py` → `extraction_triples.py`) for `0` non-test production files >800 lines across Rust, Python, and Frontend.

### Fixed
- Fixed `latticeai/api/worker_resilience.py` coalesced-waiter error handling (`504`/`503` JSON), response body-streaming timeout coverage, and `BaseException`/`asyncio.CancelledError` `_inflight` release with regression coverage in `tests/unit/test_worker_resilience.py`.
- Fixed nanosecond temp-file collision risk (`{pid}-{nanos}-{seq}`) and silent `persist_structure_and_multimodal_overlay` error swallowing (`structure_overlay_warning`) in `rust/lattice-ingest/src/local_files_api/ingest.rs`, and corrected inaccurate filenames in `docs/releases/RELEASE_NOTES_v13.2.1.md`.

## [13.2.1] - 2026-11-19 — Living Synthesis

### Changed
- Modularized high-density Rust modules across `lattice-auth` (`scim.rs`), `lattice-core` (`graph_write/{projection_v2,vectors_contract}.rs`), `lattice-ingest` (`document_structure_parsers.rs`, `local_files_api/{jobs_store,upload_parse}.rs`, `worker_tests.rs`), `lattice-retrieval` (`bm25/sidecar_subword.rs`, `brain_api/proposal_candidates.rs`, `memory_api/{brief_actions,kg_vector_status,request_parse,self_model_write_tests}.rs`, `rag_eval_grounded_fixtures.rs`, `history_tests.rs`), `lattice-agent` (`guided/suggestions.rs`, `proposals_{store,tests}.rs`, `parse/action_salvage.rs`, `tools/catalog_{args,tests}.rs`, `execution/tests_governance.rs`), `lattice-platform` (`agents/run_handlers.rs`, `probe_{sysinfo,tests}.rs`, `handlers_{orgs,snapshots}.rs`, `share_bundle.rs`, `network_boundary_stores.rs`, `executor_{steps,tests}.rs`, `crypto_tests.rs`, `tests/mcp_streamable.rs`), and `lattice-host` (`gateway/tests.rs`, `tests/gateway_source_contracts.rs`).
- Modularized `latticeai/services/model_capability_registry.py` (`model_capability_types.py`, `model_capability_catalog.py`), `latticeai/api/worker_compute.py` (`worker_compute_render.py`), and `frontend/src/features/brain/brainData.ts` (`brainDataReaders.ts`, `brainDataReadiness.ts`) with full re-export compatibility.
- Removed unreferenced helpers, builders, and retired UI layers across Rust (`lattice-agent`, `lattice-platform`, `lattice-host`), Python (`latticeai/core/vector_index/sidecar.py`), and Frontend (`BrainGraphLayer`, `BrainMemoryLayer`, `BrainRelationshipLayer`, `graphLayout`, `ProductCommandCenter`, `GraphStatus`, `RetrievalStatus`, `MemoryStatus`, `canPickFolder`, `INGESTION_STAGE_ORDER`, `DEPTHS`, `MultiHopSynthesis`, `FlagKey`) while maintaining 100% Vitest coverage.

### Fixed
- Hardened `.github/workflows/ci.yml` visual regression setup to batch Ubuntu `t64` Chromium shared-library lookups with `15s` mirror timeouts and `mirrors.ubuntu.com` failover.

## [13.2.0] - 2026-11-19 — Living Synthesis

### Added
- Added bi-temporal knowledge timeline & conflict evolution classification (`rust/lattice-core/src/temporal.rs`: `valid_from`..`valid_until`, `recorded_at`/`superseded_at`, `query_temporal_timeline`, `TemporalEvolution` vs. `ComplementaryRefinement` vs. `ActiveContradiction`) and non-destructive, reversible canonical entity resolution (`rust/lattice-core/src/entity_resolution.rs`: `EntityAliasBook`, Korean particle stripping, `SAME_AS` edges, `rollback_entity_consolidation`).
- Added claim-level evidence grounding, superseded-leak rejection & fail-closed bilingual abstention (`rust/lattice-retrieval/src/grounding.rs`) plus separated Retrieval vs. Generation RAG benchmarking & model-swap invariance evaluation (`rust/lattice-retrieval/src/rag_eval_grounded.rs`) over `LocalEmbeddingModel` (`lattice-local-hash-v1`).
- Added event-driven debounced filesystem watching (`rust/lattice-ingest/src/incremental_watch.rs`), chunk-level incremental re-embedding & move relocation (`rust/lattice-ingest/src/incremental_sync.rs`), and structured table/page/slide/sheet/caption & optional local OCR/vision ingestion (`rust/lattice-ingest/src/document_structure.rs`, `local_files_api/ingest.rs`).
- Added durable checkpointed DAG agent workflow execution (`rust/lattice-agent/src/kernel/workflow.rs`) with acyclic validation, parallel read-only / serial mutating waves, SHA-256 idempotency ledger replay, mid-step crash reconciliation, constant-time `WaitingApproval` pause/resume across restarts, pre-mutation file rollback snapshots, and Brain `USED_BY_AGENT` / `GENERATED_BY` provenance export.
- Added opt-in idempotent worker seam retries (`rust/lattice-core/src/worker.rs`: `WorkerSeamClient::post_idempotent_json`, `WorkerRetryPolicy`), stateless Python compute timeout isolation & idempotent replay coalescing (`latticeai/api/worker_resilience.py`, `worker_profile.py`, `tests/unit/test_worker_resilience.py`), and the Section 16 End-to-End Product Verification Suite (`rust/lattice-host/tests/roadmap_section16_suite.rs`, covering 16.1–16.4).

### Changed
- Updated `rust/lattice-core/src/db.rs` write-ownership documentation to match native Rust `GraphWriter` single-writer ownership alongside stateless Python compute.

### Fixed
- Blocked secret-file sources (`.env`, `.env.*`, `.pem`, `.key`, `.p12`, `.pfx`, `id_rsa*`, `id_ed25519*`, `credentials.json`, while exempting `.example`/`.sample`/`.template`) from outbound cloud context payloads in `rust/lattice-chat/src/boundary.rs`, and distinguished `empty`, `ok`, and SQL-error `unavailable` graph health states in `rust/lattice-host/src/gateway/onedoor.rs` and `rust/lattice-platform/src/adminops/admin/{audit,handlers}.rs`.

## [13.1.0] - 2026-11-18 — Living Synthesis

### Added
- Added scoped Knowledge Graph neighborhood multi-hop synthesis (`rust/lattice-retrieval/src/neighborhood_synthesis.rs`, `GET`/`POST /api/graph/node` `include_reasoning=true`), interactive `GraphNodeInspector` (`frontend/src/pages/brain/GraphNodeInspector.tsx`), hop/conflict filter pills, confidence bars & clickable node navigation in `MultiHopSynthesisView.tsx`, toolbar conflict-only filtering & `/` + `Escape` shortcuts in `DigitalBrainExplorer.tsx`, and interactive contradiction staging/resolution (`ContradictionInspector.tsx`) in `BrainIntelligencePanel.tsx`.
- Added one-click **Save to Brain** assistant insight promotion (`BrainConversation.tsx`), inline staged proposal diff inspection & approval/rejection (`InlineStagedProposals.tsx`), contextual `pendingChatPrompt` handoff (`BrainHome.tsx`), live active-tool indicators in `AgentStepTimeline.tsx`, and one-click Knowledge Graph jump + modal visual evidence preview in `SourceChunkModal` (`AnswerProof.tsx`).
- Added live `embedded / total` progress visualization & one-click **Index now** embedding drain (`POST /api/index/drain`) in `VectorFreshnessNotice` (`BrainSignals.tsx`), human-readable byte/file metrics & cooperative `AbortController` + `unloadModel` download cancellation in `InstallScreen.tsx` and `ModelsPanel.tsx` (`useLibraryModels.ts`), `⌘K` Knowledge Graph node focus & quick language/graph actions in `CommandPalette.tsx`, and live query invalidation on workspace switch in `WorkspaceProfileSwitcher.tsx`.

### Fixed
- Preserved `stale_embedder` status in `rust/lattice-retrieval/src/brain_api/health.rs` (`GET /api/brain/vector-freshness`) so embedder swap recovery notices work end-to-end against the native Rust server, stopped click propagation on inline original-image consent buttons in `AnswerProof.tsx`, and localized fallback error formatting in `InstallScreen.tsx` with zero English leaks in Korean mode at 100% Vitest coverage.

## [13.0.0] - 2026-11-18 — Sovereign Synthesis

### Added
- Added multi-hop Knowledge Graph reasoning chain & neighborhood contradiction/supersession synthesis (`rust/lattice-retrieval/src/bm25/reasoning_paths.rs`, `graph_rag.rs`, `fusion.rs`) plus interactive 2-Hop Synthesis UI (`frontend/src/features/brain/{MultiHopSynthesisView.tsx,MultiHopSynthesisView.test.tsx}`, `Brain.tsx`, `latticeApi.hybridSearchGraphRag`) with 100% Vitest coverage.
- Added automatic reverse `folder_reorganization` undo staging (`is_undo`, `undo_proposal_id`) in `rust/lattice-platform/src/governance/change_proposals.rs` (`tests/reversible_reorganization.rs`) and 1-Click Undo + Rollback badge UI in `frontend/src/features/review/ReviewCard.tsx`.
- Added durable conversation document session persistence (`chat_document_sessions.json`) in `rust/lattice-chat/src/{documents.rs,state.rs}` and static crate/domain layering enforcement (`rust/lattice-platform/tests/domain_boundaries.rs`).

### Changed
- Promoted canonical `OnceLock`-compiled secret redaction to `rust/lattice-core/src/redact.rs`, extracted `rust/lattice-agent/src/seam/worker.rs` so `kernel/` and `tools/` never import `surface/`, severed `modelops` → `adminops` coupling via `http_reply.rs`, and migrated `lattice-chat` to canonical `lattice_agent::{kernel,parse,content,tools,seam}` paths.
- Collapsed `review_items` mutations and `timeline` appends into a single atomic `WorkspaceOsStore` transaction (`update_state_with_review_event`, `try_update_state_with_review_event`), unified `lattice-auth::messages` onto `lattice_core::messages` (`check_server_i18n.mjs` verifying 146 Rust messages), and split `frontend/src/api/client.ts` (`streaming.ts`, `transfers.ts`) and `src-tauri/src/backend.rs` (`backend_tests.rs`).
