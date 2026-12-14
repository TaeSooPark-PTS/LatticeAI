[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](SOURCE_CLEANUP_15.9.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/SOURCE_CLEANUP_15.9.0.md)

# 15.9.0 source cleanup audit

The audit covers all tracked executable source: React and CSS, the Python MLX worker, browser and VS Code extensions, CLI launchers, scripts, plugin and skill registrations, the 28 Rust workspace crates, Tauri and fuzz targets. Generated assets and installed dependencies are excluded from deletion decisions.

## Method and decisions

| Area | Evidence and result |
| --- | --- |
| Frontend | Knip import/export and dependency graph, TypeScript unused-local checks and repository reference searches. Audit production reachability separately from test imports. Remove the retired analysis screen, old Brain knowledge-flow component and test-only compatibility helpers. Keep coverage of the live memory automation, conversation trace, routing and actionable-error dialog. Remove redundant barrel exports, make internal types and helpers private, remove two unused generated-schema aliases and the redundant Cytoscape type package (Cytoscape supplies its own types). |
| CSS and static assets | Compare selectors against source, preserving dynamic state, progress, depth and third-party graph classes. Remove 358 unreachable rules or selector branches, the unused legacy token sheet and unused Chart/Marked bundles. Verify the built UI with release capture. |
| Python | Ruff imports and unreachable-code checks, Vulture candidates and full reference searches. Remove the unused worker-wide unload method and public pressure wrapper. Keep cache-scope reset, automatic pressure relief, registered FastAPI endpoints and every declared runtime dependency. Unit tests retain per-model unload and pressure behavior. |
| Browser extension | Inspect manifest, popup script order, native messaging, global runtime exports and browser tests. Runtime-registered callbacks remain live; no browser source or dependency is safe to delete. |
| VS Code extension | Inspect activation, command registrations, cross-module references and Node extension tests. Remove the unreferenced direct editor-write helper; keep reviewed diff and file-proposal paths. Keep VSCE and Open VSX dependencies used by the packaging CLI. |
| Scripts and CLI | Search every tracked script filename across source, workflows, package scripts and documentation. All operator scripts have callers or documented manual use; keep benchmarks including `benchmark_moe.py`. Make fingerprint and release-validation helpers internal when only their owning module uses them. |
| Rust, Tauri and fuzz | Compiler unused-item checks, cross-workspace symbol search and `cargo machete` across all manifests. Keep the existing removal of two disconnected harness modules and the unused host dependency. Remove unused direct Tauri `plist` and `time` dependencies. Retain native engine configuration, cache preload/metrics, FFI, recovery and public security contracts. |
| Plugins and skills | JSON manifests and skill documents are runtime-discovered entrypoints. Their lack of static imports does not make them unused. |

## Documentation review

Review README, release guide and notes, changelog, architecture maps, feature status, privacy, security, roadmap, plans, surface parity, extension guides and the style/Figma specifications in both languages. Search terms include `15.8.0`, `Verified Runtime & Studio`, removed crate names, `static/v3`, `build_v3_assets`, legacy token paths, `arbiter` and `capability_probe`.

Current markers, download/clone URLs and release-note links move to 15.9.0. Historical changelogs, release notes, versioned security explanations and measured performance records retain their original versions. The dated long-term-plan measurements remain identified as historical evidence. Style documentation now points to the React sources. No new unsafe code or data migration is introduced.

## Verification boundary

Local commands and remote CI results must be recorded separately. A successful build does not prove model quality or package publication. Release screenshots use the built 15.9.0 app with the visual fixture API and record SHA-256 fingerprints. Native model paths remain opt-in and require installed assets; no audit command downloads model weights.
