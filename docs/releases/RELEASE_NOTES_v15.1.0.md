[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v15.1.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.1.0.md)

# Lattice AI 15.1.0 — Native Runtime, Living Studio

- Introduces an opt-in, model-agnostic Rust harness for model backends, retrieval, memory, constrained execution, macOS interaction, IPC, and evaluation.
- Removes the Python torch search stack, Python pointer control, and duplicated tool governance. The Rust host runs text and image embedding and text reranking through ONNX Runtime. Install verified model files explicitly before enabling vector search and rebuild indexes for the new model. Image search is supported; image captioning is not.
- Updates the desktop to Tauri 2.13 and the dialog plugin to 2.9.0. Linux GTK dependencies now select glib 0.22.11 instead of the version affected by GHSA-wrw7-89jp-8q8g. macOS and Windows use their native desktop stacks.
