[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v16.1.3.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v16.1.3.md)

# v16.1.3 — Trusted Local Workspace

2026-12-30

Lattice AI 16.1.3은 샌드박스 네트워크 격리와 데스크톱 실행 경로를 강화하고, 백엔드·워커 오류 처리를 정교화하며, GitHub Actions 릴리스 캐시 밀림을 해결하고, 사용자 선택형 CRAG 웹 검색 폴백과 저재현율 턴용 로컬 LLM 의미 쿼리 재작성을 추가합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

## 변경 사항

- **의존성 보안 패치 (`RUSTSEC-2026-0740`, `RUSTSEC-2026-0741`) 및 패키지 업데이트**:
  - `zbus`를 `6.11.0`(`lattice-vault`, `lattice-desktop-linux`, `rust/Cargo.lock`, `rust/fuzz/Cargo.lock`, `src-tauri/Cargo.lock`) 및 `5.19.2` + `zvariant` `5.15.2`(`src-tauri/Cargo.lock`)로 올려 `RUSTSEC-2026-0740`과 `RUSTSEC-2026-0741`을 해결했습니다.
  - `tauri` `2.13.1`, `rustix` `1.1.7`, `@tanstack/react-query` `5.108.11`, `vite` `8.4.6`으로 업데이트했습니다(`http`는 비-ASCII 헤더 호환성을 위해 `1.5.0` 유지).
- **샌드박스 네트워크 격리 및 명령 빌더 단일화**:
  - `rust/lattice-sandbox/src/linux_bwrap.rs`에서 `NetworkPolicy::Allowlist`의 `--share-net` 폴백을 제거했습니다. 이그레스 게이트웨이 없는 비-루프백 Allowlist는 `HarnessError::unsupported`로 명시 거부하고, 루프백 전용 Allowlist는 네트워크 격리를 유지합니다.
  - `rust/lattice-sandbox/src/seatbelt.rs`에 `network_rules_with_gateway_port()`와 `render_with_gateway_port()`를 추가해 비-루프백 Allowlist를 `lattice-egress::ChildGateway` 루프백 포트에 고정하거나 `HarnessError::unsupported`로 차단합니다.
  - 중복된 `sandbox-exec`·`bwrap` 빌더를 `rust/lattice-base/src/sandbox_cmd.rs`로 단일화하고 `lattice-sandbox`, `lattice-egress`, `lattice-platform-agent`에서 공용으로 사용합니다.
  - `rust/lattice-agent/src/tools/desktop.rs`의 macOS 전면 앱 조회를 `/usr/bin/osascript` 절대경로 + `env_clear()` 환경 격리로 고정하고, `open_with`에 프로그램 화이트리스트와 인자 주입 검증을 추가했습니다.
  - `src-tauri/tauri.conf.json`의 CSP 포트 범위(`4825-4834`, `4845-4854`)는 Tauri v2 정적 CSP에서 런타임 바인딩 포트를 동적 보간할 수 없어 유지하며, `src-tauri/src/topology.rs`가 단일 오리진 기능·내비게이션 검증을 수행합니다.
- **안정성 및 오류 처리 개선**:
  - `rust/lattice-host/src/worker_gateway/allowlist.rs`의 픽스처 파싱 런타임 `panic!`을 `Allowlist::try_shared() -> Result<&'static Allowlist, AllowlistError>`로 정리하고 기존 `Allowlist::shared()` 호환성을 유지했습니다.
  - `rust/lattice-harness-api/src/model.rs`와 `rust/lattice-backends/src/anthropic.rs`에서 `StopReason::PauseTurn`·`StopReason::ServerTimeout`을 구분하고, `incomplete: true` 스트림 프레임을 필터링하며, `stop_details.resumption` 수집 및 `resumption`+`output_config` 병용 방지 분기를 추가했습니다(미검증 `anthropic-beta` 헤더 추측 없음).
  - `runtime/mod.rs`, `cloud.rs`, `pointer.rs`, `windows_job.rs`의 `std::sync::Mutex`를 전수 점검해 `.await` 경계를 넘는 가드가 없음을 확인했습니다.
- **VS Code 확장·Python 워커·CLI 품질 개선**:
  - `vscode-extension/client.ts`의 모든 `any` / `Promise<any>`를 명시적 TypeScript 인터페이스로 교체했습니다.
  - `latticeai/worker_app.py`의 광범위한 `except Exception`을 세분화하고 취소(`499` / `cancelled`), 타임아웃(`504` / `timeout`), 미발견(`404`), 잘못된 요청(`400`), 메모리 부족(`503` / `out_of_memory`), 런타임 오류 상태를 HTTP/SSE로 명확히 노출합니다.
  - `bin/ltcai.js`에 첫 실행 `venv`/`pip` 실패 시 복구 안내를 보강하고 `which`/`where` 실패 시 순수 Node `PATH` 탐색 폴백을 추가했습니다.
- **릴리스 CI 캐시 10GB 밀림 해결**:
  - `.github/workflows/release.yml`의 Linux `native-host`와 `windows-installer`에 `workspaces: rust`, `cache-targets: false`를 적용하고, `macos-dmg`는 순차 빌드 구조를 유지한 채 `workspaces: rust`와 `key: release-macos-dmg`로 범위를 축소했습니다.
- **사용자 선택형 CRAG 웹 검색 폴백**:
  - 자동 웹 검색은 OFF를 유지합니다. 로컬 근거가 부족해 기권(`GroundingVerdict.should_abstain`)할 때만 로컬 경로·코드 블록·API/Bearer/JWT 토큰을 마스킹한 검색어와 함께 `web_search_offer`를 첨부합니다.
  - DuckDuckGo HTTP 429 및 CAPTCHA/봇 차단 응답을 `web_search_rate_limited` / `web_search_captcha` 오류로 명시 처리합니다.
  - `local_only` 모드에서도 버튼을 노출하며(`policy_locked`일 때만 비활성화), 클릭 1회로 세션 단위 웹 폴백을 켜고 검색어를 수정해 실행할 수 있습니다. 입력창 근처 `웹 폴백 ON` 배지 클릭 시 `local_only`로 즉시 복귀하며, 네트워크 경계 설정에서 현재 대화에만 적용 / 기본 설정으로 저장을 선택할 수 있습니다.
  - 웹 결과는 `source: "web"`, `memory_isolated: true`로 표기해 로컬 근거와 분리하고 후속 턴 대화 기록 및 메모리에서 격리합니다.
  - 웹 검색 결과가 있고 로컬 warm 모델이 활성 상태일 때 `rust/lattice-chat/src/pipeline/web_fallback.rs`는 모든 제목·스니펫을 `lattice_agent::tools::web::sanitize_untrusted_web_text`로 정제한 뒤 신뢰할 수 없는 외부 데이터 경계 프롬프트(스니펫 내부 지시 무시, 검색 결과에 근거한 사실만 요약, 모든 주장에 `[web-N]` 인용 표기)로 10초 타임아웃 내 종합 답변을 생성합니다. 모델이 비활성이거나 호출 실패·타임아웃 시 기존 정제 목록형 답변으로 조용히 폴백하며 `source: "web"`, `memory_isolated: true`, `web_results` 메타는 그대로 유지합니다.
- **선택형 로컬 LLM 의미 쿼리 재작성(저재현율 폴백)**:
  - `LATTICEAI_QUERY_REWRITE` 환경 변수로 제어합니다(Fast 모드 기본 OFF). 1차·확장 2차 검색이 모두 불충분하고 로컬 모델이 warm 상태일 때만 최대 1회 `rewrite_queries`를 호출(2.5초 타임아웃, 클라우드 폴백 금지)하며, JSON 배열 파싱(줄바꿈 폴백)과 고유명사·숫자 보존 필터를 거쳐 `candidate.improves_on(&verdict)`일 때만 채택합니다.
  - 로컬 Ollama `qwen2.5:3b` warm 환경 실측 결과(`datasets/rag_eval_v1.json` 320문항·248 채점, `datasets/rag_eval_ko_v1.json` 28문항·26 채점): Recall@5는 영어 `0.9496`, 한국어 `1.0000`으로 동일했고 p95 지연은 영어 `14.76 ms → 1491.54 ms`(채택률 `1.76%`), 한국어 `8.49 ms → 978.71 ms`(채택률 `0.00%`)로 증가해 Fast 모드 기본 OFF 유지 근거를 확인했습니다.
- **프론트엔드 번들 예산 검토**:
  - Vite 8.4.5(Rolldown) 환경에서 `three`, `cytoscape`, `reactflow`가 이미 초기 로딩 밖의 지연 청크로 분리되어 초기 정적 gzip JS `149.7 KiB`(예산 `150.0 KiB`)를 유지함을 확인했습니다. 정적 `manualChunks` 지정 시 초기 gzip JS가 `155.0~197.7 KiB`로 증가하므로 `vite.config.mts`는 자동 분할을 유지합니다.

## 데이터 호환성과 되돌리기

Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 호스트를 종료하고 보조 DB와 첨부 파일을 포함한 전체 데이터 디렉터리를 백업하세요. 이전 설치 파일을 보관하고 다운그레이드 시 업그레이드 전 전체 백업을 복원하세요.

## 소스 빌드와 검증

Python 3.11+, Node.js 22.12+, `wasm32-unknown-unknown` 대상 포함 Rust 1.100.0과 플랫폼 기본 빌드 도구를 사용합니다. `npm ci`, 자산 빌드 및 저장소 게이트(`npm run rust:lint`, `npm run test:frontend:coverage`, `npm run check:bundle`, `npm run test:vscode-extension`, `npm run test:cli`, `npm run lint:python`, `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`)를 실행하세요.
