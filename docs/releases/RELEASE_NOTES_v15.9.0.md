[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v15.9.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.9.0.md)

# v15.9.0 — Lean 28-Crate Core & Native Engine

2026-12-14

The Rust workspace contains 28 crates with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle and routing, and `lattice-harness` owns governed orchestration. Studio, CLI, desktop and extensions use the Rust host; Python remains the optional MLX compute worker. Model assets require explicit installation and SHA-256 verification. Queries never download models.

This release audits all source languages, removes unused frontend exports and legacy CSS, unused worker wrappers, an unused editor write helper, obsolete vendor bundles and unused Cargo dependencies. Registered browser handlers, operator benchmarks, recovery paths and native engine APIs remain available. Existing Brain data needs no new migration for this cleanup. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

Building from source requires Python 3.11+, Node.js 22.12+, Rust 1.100.0 and platform native build tools. Run `npm ci`, `npm run frontend:openapi` and `npm run build:assets` in the checkout. Install Python development dependencies and the optional MLX dependencies when using the worker. Extensions do not install models and retain host authentication and approvals.

CI checks the workspace, desktop, fuzzing, frontend, Python and extensions. Release only tags the tree proven by the verified PR; CD independently checks the tagged tree. Consult the corresponding GitHub runs for actual CI and publication outcomes.
