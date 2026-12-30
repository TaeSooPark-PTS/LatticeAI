[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.1.3.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.1.3.md)

# v16.1.3 — Trusted Local Workspace

2026-12-30

Lattice AI 16.1.3 hardens sandbox network isolation and desktop execution paths, tightens backend and worker error handling, reduces GitHub Actions release cache pressure, and adds opt-in CRAG web search fallback and opt-in local LLM query rewriting for low-recall turns. The Brain store remains at format 5. Back up the complete data directory before upgrading.

## Changes

- **Dependency security (`RUSTSEC-2026-0740`, `RUSTSEC-2026-0741`) & dependency updates**:
  - Updated `zbus` to `6.11.0` (`lattice-vault`, `lattice-desktop-linux`, `rust/Cargo.lock`, `rust/fuzz/Cargo.lock`, `src-tauri/Cargo.lock`) and `5.19.2` + `zvariant` `5.15.2` (`src-tauri/Cargo.lock`) to resolve `RUSTSEC-2026-0740` and `RUSTSEC-2026-0741`.
  - Updated `tauri` to `2.13.1`, `rustix` to `1.1.7`, `@tanstack/react-query` to `5.108.11`, and `vite` to `8.4.6` (keeping `http` at `1.5.0` for non-ASCII header compatibility).
- **Sandbox network isolation & unified command builders**:
  - `rust/lattice-sandbox/src/linux_bwrap.rs` removes the `--share-net` fallback for `NetworkPolicy::Allowlist`; non-loopback allowlists without an egress gateway return `HarnessError::unsupported` explicitly while loopback-only allowlists stay isolated.
  - `rust/lattice-sandbox/src/seatbelt.rs` adds `network_rules_with_gateway_port()` and `render_with_gateway_port()` so non-loopback allowlists pin to a `lattice-egress::ChildGateway` loopback port or fail closed with `HarnessError::unsupported`.
  - Shared `sandbox-exec` and `bwrap` command construction is consolidated into `rust/lattice-base/src/sandbox_cmd.rs` and reused across `lattice-sandbox`, `lattice-egress`, and `lattice-platform-agent`.
  - `rust/lattice-agent/src/tools/desktop.rs` pins macOS frontmost-app queries to `/usr/bin/osascript` with a cleared environment (`env_clear()`) and validates external openers and arguments in `open_with` against an explicit program allowlist and injection checks.
  - `src-tauri/tauri.conf.json` retains its bounded loopback CSP range (`4825-4834`, `4845-4854`) because Tauri v2 static CSP cannot interpolate dynamically chosen runtime ports, while `src-tauri/src/topology.rs` enforces dynamic single-origin capability and navigation checks.
- **Reliability & error handling**:
  - `rust/lattice-host/src/worker_gateway/allowlist.rs` replaces the runtime `panic!` in fixture parsing with fallible `Allowlist::try_shared() -> Result<&'static Allowlist, AllowlistError>` while keeping `Allowlist::shared()` compatibility.
  - `rust/lattice-harness-api/src/model.rs` and `rust/lattice-backends/src/anthropic.rs` distinguish `StopReason::PauseTurn` and `StopReason::ServerTimeout`, filter `incomplete: true` streaming frames, capture `stop_details.resumption`, and reject combining `resumption` with `output_config` without adding speculative `anthropic-beta` headers.
  - Audited `std::sync::Mutex` usage across `runtime/mod.rs`, `cloud.rs`, `pointer.rs`, and `windows_job.rs`; confirmed zero `std::sync::MutexGuard` values cross `.await` points.
- **Extension, Python worker, and CLI quality**:
  - `vscode-extension/client.ts` replaces all `any` / `Promise<any>` types with explicit TypeScript request and response interfaces.
  - `latticeai/worker_app.py` narrows broad `except Exception` blocks and surfaces structured HTTP and SSE error categories for cancellation (`499` / `cancelled`), timeout (`504` / `timeout`), not found (`404`), invalid input (`400`), out-of-memory (`503` / `out_of_memory`), and runtime errors.
  - `bin/ltcai.js` improves first-run `venv`/`pip` failure recovery guidance and adds a pure Node `PATH` search fallback when `which`/`where` fails.
- **Release CI cache scoping**:
  - `.github/workflows/release.yml` sets `workspaces: rust` and `cache-targets: false` on Linux `native-host` and `windows-installer`, and scopes `macos-dmg` to `workspaces: rust` with `key: release-macos-dmg` while keeping its sequential build structure to prevent 10 GB GitHub cache eviction.
- **Opt-in CRAG web search fallback**:
  - Automatic web search stays OFF. When local evidence is insufficient (`GroundingVerdict.should_abstain`), the host attaches `web_search_offer` with a sanitized query that masks local file paths, fenced code blocks, and API/Bearer/JWT secrets.
  - DuckDuckGo `429` rate limits and CAPTCHA/bot challenges return structured `web_search_rate_limited` / `web_search_captcha` errors.
  - Users can opt in per session with one click even from `local_only` mode (disabled only when `policy_locked`), edit the query, immediately return to `local_only` via the input-bar badge, and choose session-only or default-setting scope in Network Boundary settings.
  - Web results are tagged `source: "web"` and `memory_isolated: true` so they stay visually separated from local evidence and are excluded from subsequent turn history and memory.
  - When web results return and a warm local model is active, `rust/lattice-chat/src/pipeline/web_fallback.rs` sanitizes every title and snippet with `lattice_agent::tools::web::sanitize_untrusted_web_text`, frames them under an explicit untrusted-external-data system prompt (no following embedded directives, summarize only supported search facts, cite every claim as `[web-N]`), and synthesizes a concise grounded answer with a 10 s timeout; if no warm local model is loaded or the model call fails or times out, it silently falls back to the sanitized list format while preserving `source: "web"`, `memory_isolated: true`, and `web_results`.
- **Opt-in local LLM query rewrite (low-recall fallback)**:
  - Controlled by `LATTICEAI_QUERY_REWRITE` (default OFF in Fast mode). When attempt 1 and expanded attempt 2 both remain insufficient and a warm local model is available, the host invokes `rewrite_queries` at most once (2.5 s timeout, never falling back to cloud), parses JSON-array candidates with a newline fallback and anchor-preservation filter, and adopts the retry only when `candidate.improves_on(&verdict)`.
  - Measured locally on `qwen2.5:3b` (warm Ollama) across `datasets/rag_eval_v1.json` (320 queries, 248 scored) and `datasets/rag_eval_ko_v1.json` (28 queries, 26 scored): Recall@5 stayed `0.9496` (EN) and `1.0000` (KO) while p95 latency rose from `14.76 ms` to `1491.54 ms` (EN, 1.76% adoption) and `8.49 ms` to `978.71 ms` (KO, 0.00% adoption), confirming that default OFF is the right Fast-mode baseline.
- **Frontend bundle budget note**:
  - Verified that Vite 8.4.5 (Rolldown) already lazy-loads `three`, `cytoscape`, and `reactflow` off first paint (`149.7 KiB` initial static gzip JS vs `150.0 KiB` budget); forcing static `manualChunks` regresses initial gzip JS to `155.0-197.7 KiB`, so `vite.config.mts` keeps automatic Rolldown chunking.

## Data Compatibility & Rollback

The Brain store retains format 5. Before upgrading, stop the host and back up the complete data directory, including sidecar databases and attachments. Keep the earlier installer; restore the complete pre-upgrade backup before attempting a downgrade.

## Building from Source & Verification

Use Python 3.11+, Node.js 22.12+, Rust 1.100.0 (including `wasm32-unknown-unknown`) and platform native build tools. Run `npm ci`, build assets, and run the repository gates (`npm run rust:lint`, `npm run test:frontend:coverage`, `npm run check:bundle`, `npm run test:vscode-extension`, `npm run test:cli`, `npm run lint:python`, `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`).
