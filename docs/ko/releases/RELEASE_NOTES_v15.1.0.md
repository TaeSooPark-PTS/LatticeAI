[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.1.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v15.1.0.md)

# Lattice AI 15.1.0 — Native Runtime, Living Studio

- 모델 백엔드, 검색, 메모리, 제한된 실행, macOS 조작, IPC, 평가를 통합하는 모델 독립형 Rust 하네스를 선택 기능으로 제공합니다.
- Python torch 검색 스택과 Python 포인터 조작 및 중복 도구 거버넌스를 제거했습니다. Rust 호스트가 ONNX Runtime으로 텍스트·이미지 임베딩과 텍스트 재랭킹을 수행합니다. 검증된 모델 파일을 명시적으로 설치한 뒤 새 모델에 맞춰 인덱스를 다시 만들어야 합니다. 이미지 검색은 지원하며 이미지 캡션은 지원하지 않습니다.
- 데스크톱을 Tauri 2.13과 대화상자 플러그인 2.9.0으로 올렸습니다. Linux GTK 의존성이 GHSA-wrw7-89jp-8q8g의 영향 버전 대신 glib 0.22.11을 선택하며, macOS와 Windows는 각 플랫폼의 네이티브 데스크톱 스택을 사용합니다.
