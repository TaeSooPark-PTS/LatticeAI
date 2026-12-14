[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.9.0.md) [![한국어](https://img.shields.io/badge/한국어-Active-2563eb?style=flat-square)](RELEASE_NOTES_v15.9.0.md)

# v15.9.0 — Lean 28-Crate Core & Native Engine

2026-12-14

Rust 워크스페이스는 책임을 명시한 28개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기와 라우팅, `lattice-harness`는 정책에 따른 실행 조정을 담당합니다. Studio, CLI, 데스크톱과 확장은 Rust 호스트를 사용하며 Python은 선택적인 MLX 연산 워커로 유지됩니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

이번 릴리스는 모든 소스 언어를 점검하고 미사용 프런트엔드 내보내기와 이전 CSS, 워커 래퍼, 편집기 쓰기 헬퍼, 사용하지 않는 벤더 번들과 Cargo 의존성을 제거합니다. 등록된 브라우저 핸들러, 운영자 벤치마크, 복구 경로와 네이티브 엔진 API는 유지합니다. 이 정리로 기존 Brain 데이터의 새 마이그레이션은 필요하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

Python 3.11+, Node.js 22.12+, Rust 1.100.0 및 플랫폼 네이티브 빌드 도구가 필요합니다. 소스 체크아웃에서 `npm ci`, `npm run frontend:openapi`, `npm run build:assets`를 실행하세요. 워커를 사용하려면 Python 개발 의존성과 선택적 MLX 의존성을 설치합니다. 확장에서는 모델을 설치하지 않으며 호스트의 인증과 승인을 그대로 따릅니다.

CI는 전체 작업 공간, 데스크톱, 퍼징, 프런트엔드, Python 및 확장을 검사합니다. 릴리스는 검증된 PR과 동일한 트리만 태그하고 CD는 태그 트리를 독립적으로 확인합니다. 실제 CI 및 배포 결과는 해당 GitHub 실행 기록에서 확인하세요.
