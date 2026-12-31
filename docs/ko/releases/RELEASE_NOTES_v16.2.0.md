[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v16.2.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v16.2.0.md)

# v16.2.0 — Trusted Local Workspace

2026-12-31

Lattice AI 16.2.0은 유지보수 부담이 적은 로컬 모델 런타임 경험에 집중합니다. 읽기 전용 로컬 모델 자동 탐색(관리 폴더·Hugging Face 캐시·LM Studio·Ollama API·사용자 지정 폴더·명시적 옵트인 `~/Downloads`), 메모리 예산 기반 다중 모델 상주 및 LRU 자동 축출과 로드/언로드 직렬화, 모델별 메모리 점유율을 표시하는 로컬 모델 허브 UI, MLX 워커와 OS 샌드박스의 읽기 전용 외부 모델 루트 허용 목록, 그리고 장기 실행 작업 전용 옵트인 Anthropic Resumable Messages Beta 지원을 추가합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

![다중 모델 메모리 바와 자동 탐색을 갖춘 로컬 모델 허브](../../images/readme/ko/models.jpg)

## 변경 사항

- **로컬 모델 런타임 중심의 유지보수 집중**:
  - 불필요한 클라우드·에이전트 기능 확장 대신 안정적이고 관리 부담이 적은 로컬 모델 탐색·상주·격리 로딩 경험에 초점을 맞췄습니다.
  - Brain 저장소 `KG_DB_FORMAT_VERSION = 5` 호환성을 유지해 `16.1.x`에서 별도 스키마 마이그레이션이 필요하지 않습니다.
- **로컬 모델 자동 탐색 및 경로 직접 로드**:
  - `rust/lattice-backends/src/runtime/discovery.rs`와 `discovery_scan.rs`가 `~/.ltcai/hf-models`, Hugging Face 캐시(`HF_HUB_CACHE` / `HF_HOME` / `~/.cache/huggingface/hub`), LM Studio(`~/.lmstudio/models`, `~/.cache/lm-studio/models`), 중복 제거된 사용자 지정 감시 폴더(`<data_dir>/local_model_discovery.json` + `LATTICEAI_MODEL_DIRS`), 그리고 Ollama `/api/tags` HTTP API(원시 blob 미열람, 클라우드 태그 제외)를 읽기 전용으로 탐색합니다.
  - `~/Downloads`(얕은 깊이 `.gguf` 한정)는 저장된 `include_downloads`, 명시적 재스캔 옵션, 또는 `LATTICEAI_ALLOW_DOWNLOADS_MODELS`를 통한 **엄격한 옵트인**으로만 스캔하며, 불필요한 macOS TCC 권한 프롬프트를 피하기 위해 시작 시 절대 접근하지 않습니다.
  - `lattice_model_manifest::gguf`로 GGUF 헤더를 검사해 분할 샤드(`-00001-of-NNNNN.gguf`) 크기 합산 및 완결성을 확인하고, 단독 보조 파일(`mmproj-`, `mtp-`, `dflash-`, `eagle3-`, `lora`, 후속 샤드)을 제외하며 `companion_mmproj`·`companion_lora`·`companion_dflash`를 자동 연결합니다.
  - MLX 디렉터리는 전체 가중치를 읽지 않는 헤더 전용 검사(`model_type` 포함 `config.json`, 0바이트가 아닌 `.safetensors`, `model.safetensors.index.json` 완결성, 8바이트 길이 + JSON 헤더 검증, `.incomplete`/`.part`/0바이트/잘못된 JSON 제외)로 검증합니다.
  - 읽기 전용 제한 깊이·항목 수 스캔, 정규화 루트 경계 검증 및 순환 디렉터리 가드로 심볼릭 링크 탈출과 상위 경로 순회를 차단합니다.
  - `POST /models/load`가 외부 GGUF 파일·디렉터리(`llamacpp`), MLX 디렉터리(`local_mlx`), Ollama 모델을 `~/.ltcai/hf-models`로 복사하거나 재다운로드하지 않고 `path`로 직접 로드하며 `validate_allowed_model_path`(허용 외 경로·`..` 순회·심볼릭 링크 탈출·미허용 `~/Downloads`에 HTTP `403`)를 강제합니다.
- **예산 기반 다중 모델 상주 및 수명 주기 직렬화**:
  - `rust/lattice-backends/src/runtime/local_hub.rs`와 `registry.rs`에 `ResidencyTracker`와 `fit_planner` 메모리 예산(`fit_launch::constrain_to_ram` 기반 `local_memory_budget_bytes`)을 추가해 `used_bytes + incoming_bytes <= budget_bytes` 범위 안에서 여러 소형 로컬 모델을 동시에 메모리에 상주시킬 수 있습니다(`LATTICEAI_MAX_LOCAL_MODELS` 명시 시 해당 상한 우선).
  - 예산 초과 또는 단일 모델 서버 교체 시에만 가장 오래 사용하지 않은(LRU) 로컬 모델을 자동 언로드하고, 정규화된 `local_mlx:` / `llamacpp:` / `ollama:` ID와 함께 `loaded`, `evicted`, `memory.{budget_bytes, used_bytes, resident_models}`를 반환합니다.
  - `TransitionGate`로 로드·언로드·전환을 직렬화해 모델 A 로드 중 모델 B를 요청하면 A를 취소·정리한 뒤 B를 시작하고, 중복 언로드 클릭은 멱등 처리하며, 고아 `llama-server`·MLX 워커 프로세스 잔존을 방지합니다(Ollama 언로드 시 `keep_alive: 0` 전송).
  - 런타임 엔드포인트 추가·확장: `POST /models/local/rescan`, `GET`/`POST /models/local/settings`, `POST /models/unload`, `DELETE /models/unload/{*model_id}`, `POST /models/load`(`path`), `GET /models?rescan=&include_downloads=`, 그리고 `worker_env.rs`의 `LATTICEAI_MODEL_DIRS`·`LATTICEAI_ALLOW_DOWNLOADS_MODELS` 전달.
- **로컬 모델 허브 UI (한/영)**:
  - `frontend/src/features/library/LocalModelsSection.tsx`, `libraryDomain.ts`, `hooks/useLocalModels.ts`, `api/localModels.ts`가 상단 요약 바에 동시 로드된 모델 수, 전체 `사용량 / 예산` 진행 막대, 모델별 메모리 점유율과 개별 언로드 버튼이 있는 상주 칩, 그리고 LRU 자동 축출 안내를 표시합니다.
  - 행별 원클릭 로드/언로드 및 전환 스피너, 출처·형식·크기·적합성 배지, 재스캔 버튼, 기본 꺼짐 `~/Downloads` 옵트인 토글, 사용자 지정 폴더 추가·찾아보기·제거, 하단 접이식 추천 카탈로그, `::owner` 및 무접두사 MLX ID 정규화, 그리고 150 KiB 초기 JS gzip 예산 내 Vitest 100% 커버리지 한/영 로컬라이제이션을 제공합니다.
- **읽기 전용 외부 모델 루트 허용 목록 (MLX 워커 및 OS 샌드박스)**:
  - `latticeai/worker_app.py`가 LM Studio 루트, `LATTICEAI_ALLOW_DOWNLOADS_MODELS`, 그리고 `/mlx/load` 시점의 `<LATTICEAI_DATA_DIR|$HOME/.ltcai>/local_model_discovery.json` 실시간 재읽기를 지원하며, `os.path.realpath` 정규화로 `/`, 상대·`..` 경로, 심볼릭 링크 탈출, 허용 외 경로, 미허용 `~/Downloads`를 차단합니다.
  - `rust/lattice-base/src/sandbox_cmd.rs`에 `ExternalModelRootsConfig`, `resolve_read_only_model_roots`, `validate_external_model_path`, `bwrap_ro_bind_args`, `seatbelt_read_only_rules`를 추가했습니다.
  - `rust/lattice-sandbox/src/seatbelt.rs`(`validated_external_model_roots`, `render_with_model_roots`)는 외부 모델 루트에 읽기 전용(`file-read*` + 범위 제한 `file-read-metadata`, `file-write*`·`process-exec` 금지)만 부여하며, `rust/lattice-sandbox/src/linux_bwrap.rs`(`build_bwrap_spec_with_model_roots`)는 검증된 외부 모델 루트를 오직 `--ro-bind`(절대 `--bind` 미사용)로 마운트합니다.
- **옵트인 Anthropic Resumable Messages Beta (`resumption-2026-10-08`)**:
  - `rust/lattice-backends/src/anthropic_resumption.rs`와 `anthropic.rs`에 `ResumptionConfig`(기본값 `enabled: false`, `long_running_task: false`), `PromptCacheTtl`, `ResumptionCapReason`, `ResumptionMetadata`, `ResumableGenerationResponse`, `AnthropicBackend::with_resumption`, `generate_with_resumption`, `generate_for_task`를 추가했습니다.
  - `anthropic-beta: resumption-2026-10-08` 헤더는 `enabled && long_running_task`일 때만 전송되며, 기본값과 일반 채팅·프리웜·상태 점검에서는 항상 꺼져 있습니다.
  - 재개 횟수 상한(`max_resumes`, 기본 `3`), 누적 과금 토큰 상한(`max_cumulative_tokens`, 기본 `Some(200_000)`), 선택적 누적 USD 비용 상한(`max_cumulative_cost_usd`, 1시간 캐시 쓰기 2.0배·읽기 0.1배 반영)을 강제해 상한 도달 시 부분 출력과 사용량을 보존한 채 안전하게 중단하고 `cap_hit_reason`을 반환합니다.
  - 재개 활성화 시 1시간 프롬프트 캐시 TTL(`{"type": "ephemeral", "ttl": "1h"}`)을 자동 선택하고(비활성 시 기본 5분 유지), `resumption` + `output_config` 병용 금지 가드를 유지하며, `tracing`과 `ResumptionMetadata`로 재개 횟수·토큰/캐시 사용량·누적 비용·중단 사유를 기록합니다.

## 데이터 호환성과 되돌리기

Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 호스트를 종료하고 보조 DB와 첨부 파일을 포함한 전체 데이터 디렉터리를 백업하세요. 이전 설치 파일을 보관하고 다운그레이드 시 업그레이드 전 전체 백업을 복원하세요.

## 소스 빌드와 검증

Python 3.11+, Node.js 22.12+, `wasm32-unknown-unknown` 대상 포함 Rust 1.100.0과 플랫폼 기본 빌드 도구를 사용합니다. `npm ci`, 자산 빌드 및 저장소 게이트(`cargo xtask bump-version --check`, `cargo xtask layers`, `npm run rust:lint`, `npm run test:frontend:coverage`, `npm run check:bundle`, `npm run lint`, `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`)를 실행하세요.
