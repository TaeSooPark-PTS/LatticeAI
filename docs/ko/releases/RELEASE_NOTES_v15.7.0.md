[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.7.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.7.0.md)

# Lattice AI v15.7.0 — Verified Runtime & Studio

**테마:** Verified Runtime & Studio · **릴리스 일자:** 2026-12-13

15.7.0은 [plan.md](../../plan.md)의 M0~M5 신뢰성·실행 구조·한국어 수집·검색 품질·Studio UX·추론 거버넌스 마일스톤을 완료한 릴리스입니다. 릴리스 CI가 검사한 트리 SHA 일치를 증명하고, 멀티 에이전트 실행의 소유자/워크스페이스 격리와 근거 기반 검증을 강제하며, 클라우드 API 키의 키체인 검증과 직렬화 저장을 보장하고, 대형 런타임 모듈 분리 및 검색 Recall@5 1.000·추론 비용/메모리 거버넌스를 달성했습니다.

## 주요 변경 사항

- **릴리스 CI 및 설치기 검증**: `scripts/verify_release_ci.mjs`가 태그 및 CD 배포 전 체크아웃 트리 SHA, PR head/병합 커밋, 전체 CI 작업 시도를 검증합니다. `scripts/postinstall.mjs`와 `bin/ltcai.js`는 중앙화된 5종 대상 매트릭스, 서명된 호스트 매니페스트, 버전별 캐시, 사용자 지정 바이너리 보존을 적용하며, `scripts/check_rust_ci.mjs`로 Linux 52개 크레이트 전체 커버리지를 검증하고 `dependency-audit.yml`에 Rust·Tauri·VS Code 확장 SBOM을 추가했습니다.
- **멀티 에이전트 격리 및 근거 기반 검증**: 생성 시 호출자/워크스페이스 소유권을 고정하고(`multi_agent_registry.rs`), 목록·상세·중지·SSE(500ms 재검사 및 `access_revoked` 종료)마다 멤버십을 검증하며 64건 초과 시에도 중지 핸들을 보존합니다. `multi_agent_verify.rs`는 역할별 `live`/`mock`/`unavailable`/`error`를 구분하고 `role_outputs`를 `mode=mock` 전용으로 제한하며, 실제 역할 근거·출처·도구 영수증·충돌 해결이 모두 갖춰진 경우에만 `completed`를 반환합니다.
- **클라우드 키 보안 강화 및 런타임 구조 정리**: `rust/lattice-chat/src/cloud/keyref.rs`가 키체인 재읽기 검증, `allow_file_fallback` 명시적 옵트인 및 Unix `0600` 검사, 직렬화된 원자적 쓰기, 공급자/엔드포인트 변경 시 키 미승계, 비밀값 없는 `key_storage` 상태 반환을 구현했습니다. `ExecContext`/`InferencePort` 주입과 불변 설정을 통합하고 `servers.rs`·`runtime_api.rs`·`orchestrator.rs`를 1,000줄 미만 모듈로 분리했습니다.
- **한국어 문서 수집·검색 품질·추론 거버넌스**: 합성 `.hwp`/`.hwpx` 코퍼스와 퍼징 타겟으로 한도·출처 보존·증분 복구를 검증했고, `bm25/fusion.rs`·`rerank.rs`·`grounding.rs` 개선으로 320개 질의 기준 Recall@5 `1.000`, MRR `0.919`(작업 공간 유출 0건) 및 오프라인 ONNX 평가를 연결했습니다. Studio는 잘림·OCR 대기·규칙 시험 실패·XLSX 근거 시트와 키보드 전용 완료를 지원하며, 추론 토큰/비용/KV 거버넌스와 100회 취소 복구 테스트를 통과했습니다.

## 빌드 산출물

- `dist/ltcai-15.7.0-py3-none-any.whl`
- `dist/ltcai-15.7.0.tar.gz`
- `ltcai-15.7.0.tgz`
- `dist/ltcai-15.7.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.7.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.7.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.7.0_x64_en-US.msi`
