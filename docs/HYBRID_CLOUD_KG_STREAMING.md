[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./HYBRID_CLOUD_KG_STREAMING.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/HYBRID_CLOUD_KG_STREAMING.md)

# Hybrid Cloud + Local Knowledge Graph Streaming

> Status: **shipped in 10.1.0**; in-app control added in **10.1.1**  
> Principle: **Local Brain is the asset. Cloud is an opt-in worker.**  
> Surface: `Settings → Knowledge Network Boundary`
> (`frontend/src/components/NetworkBoundaryPanel.tsx`), plus
> `/api/network-boundary` and `LATTICEAI_NETWORK_MODE`.

## Goal

Local Knowledge Graph stays on-device. Cloud LLMs (and optional multimodal) are opt-in workers. Minimal related nodes leave the machine; streamed answers expand the local Brain with provenance and review gates.

## Phase summary

| Phase | Branch | Delivered |
|-------|--------|-----------|
| 0 | `feature/hybrid-cloud-kg-streaming` | Architecture + core contracts |
| 1 | `…-phase1` | Dial, OpenAI adapter, hybrid helpers, basic expansion |
| 2 | `…-phase2` | `/chat` branch, token guardrails, extraction, preview API |
| **3** | `…-phase3` | **Policy, Review Queue write path, multimodal contracts, UI panel module** |

## Phase 3 details

### Hybrid policy (`HybridPolicyService`)
Persisted dial for:
- `blocked_node_types` / `blocked_metadata_flags` (unioned with hard circuit breakers)
- `auto_commit` (default **false**)
- `allow_multimodal` (default **false**)
- `min_extraction_confidence`

API:
```
GET  /api/network-boundary/policy
POST /api/network-boundary/policy
     { "auto_commit": false, "allow_multimodal": false, "blocked_node_types": ["Secret"] }
```

### Review Queue write path
`CloudResponseIngestor` now:
1. Always enqueues a `change_proposal` review item when a ReviewQueueService is bound
2. Only auto-writes to the graph when `plan.auto_commit` is true **and** a store write API exists

Users approve cloud-derived memory growth in the existing Review Center.

### Multimodal / video
There is no cloud multi-modal *streaming* path. A `multimodal_streaming` module
was written to a provider-adapter shape and never wired to a provider or a
route; 11.5.2 deleted it rather than keep a design sketch reading as a feature.

Multi-modal ingestion itself is local and unrelated to this document's cloud
boundary. Native document observations are handled in `lattice-ingest-pipeline/src/document_structure.rs`; the `allow_multimodal` setting concerns cloud policy. If a cloud video provider ever lands, the module is recoverable from git
history (`latticeai/services/multimodal_streaming.py`, removed in 11.5.2).

### UI
`NetworkBoundaryPanel` (React) + `GET /api/network-boundary/ui-state`:
- Toggle local ↔ cloud (with ack)
- Transparency preview of nodes about to be sent
- Shows current policy flags

Mounted in `frontend/src/pages/System.tsx` beside `PermissionModePanel`, so it
appears on the settings tab of every install. The standalone
`static/app/network-boundary-panel.js` module 10.1.0 shipped was removed in
10.1.1: nothing mounted it, and it lived in Vite's build output directory,
which `npm run build:assets` wipes.

## End-to-end flow (Phase 3)

```
User toggles cloud_allowed (UI panel or API)
    → optional policy: auto_commit / multimodal / sensitivity
User sends chat message
    → /chat resolves mode
    → if cloud_allowed: minimal KG context + token budget check
    → cloud stream (SSE)
    → rich extraction (Decision/Task/Concept)
    → Review Queue item (change_proposal)
    → optional auto-commit when policy allows
```

## Configuration

```bash
export LATTICEAI_CLOUD_API_KEY=sk-...
export LATTICEAI_CLOUD_MODEL=gpt-4o-mini
export LATTICEAI_NETWORK_MODE=local_only
export LATTICEAI_CLOUD_MAX_TOKENS_PER_TURN=2500
export LATTICEAI_CLOUD_MAX_TOKENS_PER_SESSION=50000
```

## Privacy (unchanged core rules)

1. Default `local_only`
2. Cloud requires explicit ack
3. Only minimal compact context leaves the host
4. Hard + user sensitivity filters
5. Cloud-derived nodes go through Review Queue unless user opts into auto_commit
6. Multimodal is off unless policy explicitly enables it

## Success criteria (Phase 3)

- User can configure sensitivity and auto-commit without code changes
- Cloud KG growth appears in Review Center as actionable proposals
- Multimodal path cannot fire without both cloud mode and policy flag
- UI panel works without rebuilding the main React bundle

## Directly loaded external models

The host checks where a loaded model runs. For Ollama, [the on-device check](TRUST_MODEL.md) uses the model name and `/api/tags` for both a loaded model and a direct chat connection. A loopback address alone cannot establish where Ollama runs the model. In local-only mode, chat refuses an external model with HTTP 403 before generation. A cloud-enabled turn checks the workspace policy, every selected record and its source chain. An unreadable policy blocks the request. With no policy file, the built-in restrictions apply.

External turns use the approved excerpts for both chat and document generation. They omit expanded parent text, prior conversation turns, previous document drafts and local observations. Relationship evidence is limited to links between selected records. Direct external turns bypass local answer reuse. The question and context supplied explicitly in the request still go to the selected model.

For a known window, chat reserves room for the smaller of 256 tokens and the requested reply. If the input leaves less space, both response modes return HTTP 413 before generation. If the window and its override are unknown, the 8,192-token estimate guides evidence and history selection while the requested reply limit stays intact.

## Cloud session usage

Settings shows the cloud session usage for the signed-in user and active workspace. The context preview checks the current session and per-turn limits using the same budget as chat. The meter refreshes when the network boundary panel regains focus and after a cloud chat finishes.

Chat reserves the estimated input for the instructions, question and selected context. Once the HTTP request is dispatched or the provider CLI starts, the meter includes that input and any reply text received, even if the provider returns an error or the client disconnects. A refusal before dispatch releases the reservation. Provider billing can differ from these estimates.

## Saving a network policy

Wait for a successful response from `POST /api/network-boundary` or `POST /api/network-boundary/policy` before treating a change as saved. Enabling cloud mode without risk acknowledgement returns HTTP 400. If the server cannot read or save the settings, it returns HTTP 500. Check access to the data directory and the contents of the affected policy file before retrying. An unreadable file or invalid JSON is preserved.

## Opt-in CRAG web search fallback (16.1.3)

Automatic web search remains disabled. When local retrieval abstains (`GroundingVerdict.should_abstain`), the host attaches `web_search_offer` with a sanitized query (`sanitize_web_search_query` masks local paths, fenced code blocks, and API/Bearer/JWT tokens) and `policy_locked` status. Even in `local_only` mode, the abstention bubble offers one-click session opt-in (disabled only when `policy_locked`) with an editable query, an input-bar `Web fallback ON` badge to return to `local_only` immediately, and a session-only versus default-setting scope selector in `NetworkBoundaryPanel`.

When `allow_web_fallback: true` executes, DuckDuckGo HTTP 429 and CAPTCHA responses surface as `web_search_rate_limited` and `web_search_captcha`. Every snippet and title is sanitized through `lattice_agent::tools::web::sanitize_untrusted_web_text`; if a warm local model is active, `rust/lattice-chat/src/pipeline/web_fallback.rs` frames the sanitized snippets under an explicit untrusted-external-data system prompt (ignoring embedded directives, summarizing only facts supported by search results, and citing `[web-N]`) with a 10 s timeout, silently falling back to the sanitized list view if the model is inactive, fails, or times out. All web responses retain `source: "web"`, `memory_isolated: true`, and `web_results`, and are excluded from subsequent turn history and local Brain memory.
