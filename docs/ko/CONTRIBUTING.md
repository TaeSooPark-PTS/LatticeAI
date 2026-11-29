[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../CONTRIBUTING.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./CONTRIBUTING.md)

# Lattice AI 기여 가이드

[첫 30분 개발자 안내서](MINIMAL_MENTAL_MODEL.md)

[Developer Quick Start](../../README.ko.md#developer-quick-start)로 시작하세요. 웹 스튜디오 실행과 변경 사항에 필요한 검사는 [개발 가이드](DEVELOPMENT.md)를 참고하세요.

## PR 가이드라인

1. `main` 브랜치에서 새 브랜치를 만드세요: `git checkout -b feat/my-feature`
2. 커밋 메시지는 `feat:`, `fix:`, `docs:`, `chore:` 등의 접두사를 사용하세요
3. PR 제목과 설명에 변경 내용과 이유를 간결하게 적어 주세요
4. 가능하면 테스트를 추가해 주세요
5. `LTCAI doctor` 통과 여부를 확인해 주세요

## 코드 스타일

- Python 3.11+ 문법 사용
- `from __future__ import annotations` 상단에 포함
- 타입 어노테이션 사용 권장
- 소스 코드에 어떤 종류의 주석도 작성하지 마세요(독스트링, JSDoc, 린터/타입 체커 억제 지시문 포함). 항상 근본 원인이 되는 코드를 직접 수정하세요.
- 로컬 런타임 상태(`.ltcai/`, `.ltcai-brain/`, 로그, 세션 파일)는 커밋하지 않기

## 이슈 및 PR 템플릿 (한국어 안내)

- [버그 리포트 템플릿](./github/bug_report.md)
- [기능 요청 템플릿](./github/feature_request.md)
- [풀 리퀘스트 템플릿](./github/pull_request_template.md)

## 아키텍처 개요

[아키텍처의 코드 지도](ARCHITECTURE.md#수정할-코드-찾기)를 참고하세요.

## 보안 취약점 제보

공개 이슈 대신 [SECURITY.md](./SECURITY.md)를 통해 비공개 제보해 주세요.
