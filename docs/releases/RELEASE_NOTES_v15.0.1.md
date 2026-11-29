[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v15.0.1.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.0.1.md)

# v15.0.1 — Native Runtime, Living Studio

- Hugging Face downloads require commit pins by default, verify SHA-256 digests where available, and retain offline loading of cached models.
- Local inference requests accept HTTP and HTTPS URLs only, including redirects. Bandit no longer reports B615 or B310 in the Python worker.
- Added a one-page developer guide in English and Korean and simplified both READMEs.
