[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v14.8.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v14.8.0.md)

# v14.8.0 — Safe Restore, Reliable Runs

2026-11-29

- Encrypted archive merge preserves existing attachments and adds imported files after validating any name collisions.
- Workflow conditions evaluate run inputs and completed step outputs. Approval resumes the gated step and preserves prior results.
- Workspace switches cancel pending conversation loads and discard stale responses.
- Hub model loading honors the selected revision and verifies configured SHA-256 digests for cached assets. Managed downloads record their completed commit.
- Archive imports invalidate native HNSW caches so restored vectors can be found immediately.
- The activity panel resolves the backend origin before opening its server-sent event stream.

Older managed models may need to be downloaded again to establish their selected revision. Explicit local model paths remain available.
