[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.5.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.5.0.md)

# Lattice AI v15.5.0 — Peak Local Engine

릴리스 날짜: 2026-12-06

15.5.0에서는 Rust 하네스(`ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`)를 기본 로컬 추론 커널로 승격하고, `llama.cpp`를 `1.1.1`(빌드 `12977`)으로 업그레이드해 멀티모달 **Qwen4 35B A3B**(Engram SSD 지연 오프로드·분할 GGUF 필터·헤더 검증 동반 `--lora` 자동 감지)를 지원합니다. 또한 M5 Metal GPU에서 검증된 다회차 MLX 프롬프트 캐시, 하드웨어 실측 적합 계획기, 재수출 호환층을 완전히 제거한 52개 크레이트 계층 분할을 포함합니다. M5·Linux·Windows 실측 수치는 [성능 문서](../PERFORMANCE.md), 표면별 지원 범위는 [표면 패리티](../SURFACE_PARITY.md)를 참고하세요.

## 주요 변경 사항

- **llama.cpp 1.1.1 (빌드 12977) 및 멀티모달 Qwen4 35B A3B**: 고정 `llama-server` 매니페스트(`llama_server_pin.json`)와 옵트인 `lattice-engine-sys` FFI 바인딩을 `1.1.1`(빌드 `12977`, 커밋 `1579b0254`)으로 업그레이드했습니다. 멀티모달 **Qwen4 35B A3B**(`unsloth/Qwen4-35B-A3B-GGUF` / `mlx-community/Qwen4-35B-A3B-oQ4e-mtp`)를 `model_catalog.json`과 `models_catalog::probe`에 48 GB+ 플래그십 MoE 추천으로 편입하면서 32 GB 이하 추천(`Qwen3.8 27B` / `Gemma 4 26B A4B`)과 `Qwen3.6 35B A3B` 호환성을 유지했습니다. 분할 GGUF 보조 샤드 필터(`-00002-of-00002.gguf` 주 모델 선택 제외), Qwen4 Engram SSD 지연 오프로드(`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), GGUF 헤더 검증 동반 `--lora` 자동 감지(`general.type=adapter` / `adapter.type=lora`)를 추가했습니다. Apple M5 32 GiB 실측(`UD-IQ4_XS` + `mmproj-BF16.gguf` + `qwen4-35b-a3b-multilingual-fix.gguf`, temp `1.0`, `top_p 0.95`, `min_p 0.01`): 한국어 장문 한자·간체자 혼입 `0/2,184`자, VLM 이미지 인식 정확, 웜 TTFT 중앙값 `266.9 ms`(콜드 대비 −88.2%), 프리필 `630.2 tok/s`, 디코드 중앙값 `34.62 tok/s`, 최대 `phys_footprint` `3.16 GB`(`resident` `5.61 GB`).
- **기본 활성화 하네스 커널 및 `lattice-engine` FFI 사이드카**: `ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`(`x-lattice-run-id`·요청 중단 취소 전파), `CapabilityStore`, `ReasoningPlanner`, `ConstraintPlanner`, `EngineArbiter`, `ComputeController`를 기본 실행 경로로 승격했습니다(`LATTICEAI_LEGACY_INFERENCE=1` 비상 스위치 1릴리스 유지). `cargo xtask harness-boundary` 9개 정적 경계 규칙(차단 위반 0건)을 강제하며, `lattice-engine-sys`(`--features native-llama`)를 `lattice-engine::sidecar`에 연결해 복제·되감기·상태 복원 동등성과 `llama-completion` 빌드 12977 대비 그리디 토큰 일치를 검증했습니다.
- **MLX 워커 프롬프트 캐시·적합 계획기·투기 디코딩**: M5 Metal GPU에서 WP1.4 MLX 워커 다회차 프롬프트 캐시(`Llama-3.2-3B-Instruct-4bit` `mlx_lm` 웜 TTFT p50 `282.4 ms -> 116.3 ms`, −58.8%, 재사용률 94.1%; `mlx_vlm` APC는 하이브리드 `Qwen3.8-27B-4bit`에서 −11.4% / 15.4%로 별도 실측)를 검증했습니다. CI `cargo-fuzz` 대상이 포함된 `lattice-model-manifest` 분리, 하드웨어 실측 `FitPlanner`(한/영 422 `model_too_large`·503 `insufficient_memory` 대안 안내), 밀집 모델 `ngram-simple` 투기 디코딩 기본값(코드 편집 3.96×, 72/72 동일), WP1.2 실모델 반복 루프율(`0/323` = `0.000%`, `< 0.5%`)을 검증했습니다.
- **자원 거버너·컴팩트 검색 및 52개 크레이트 분할**: `lattice-resource`(`MemoryBudgetPlan`, `PressureLadder`, `MemoryLedger`, `CpuGovernor::spawn_cpu`, L3/L4 백그라운드 스케줄러 일시정지, 고정 `SYSTEM_RESERVE_MB` 제거), 평탄 HNSW 벡터 블록·SQLite 스트리밍 스냅샷·선택적 `F16`/`I8` 런타임 정밀도, BM25 `u32` `SymbolTable`·CSR 인접 배열·타입 있는 검색 DTO를 적용하고, 크레이트 간 재수출 호환층을 제거한 3차 계층 분할을 완료했습니다(52개 크레이트, `xtask layers` 경고 0건, 임계 경로 170,186줄 60.2% → 70,106줄 22.7%).
- **실측 벤치마크 (`docs/ko/PERFORMANCE.md`)**: Phase 0 D4 KV 양자화 행렬(`Qwen3.6-35B-A3B-Q4_K_M` GGUF·`Llama-3.2-3B-Instruct-4bit` MLX), 25과제 적응형 하네스 행렬(`Qwen3.5-9B` `20/25 -> 21/25`, `Qwen3.5-0.8B` `5/25 -> 10/25` +20.0pp), 12주기 연속 혼합 부하 메모리 실측(OOM `0`회), macOS(`system` 98.9% 즉시 반환)·Linux(`mimalloc` 피크 PSS −29.8% / 60초 PSS −34.1% / BM25 +45.5%)·Windows(`system` 99.0% 즉시 반환, `mimalloc` `1,044.08 MiB` 유지) Phase 0 D5 할당자 벤치마크를 공개했습니다.

## 업그레이드 안내

- Rust 하네스(`InferenceGateway` + `HarnessRouter`)가 이제 기본 활성화됩니다. 배포 전환 중 이전 직접 추론 경로가 필요할 때만 `LATTICEAI_LEGACY_INFERENCE=1`을 설정하세요.
- Qwen4 35B A3B는 `llama.cpp` 1.1.1(빌드 12977) 이상이 필요합니다(macOS: `brew upgrade llama.cpp`). 32 GB 기기에서는 `--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`와 모델 디렉터리 내 동반 LoRA 어댑터 GGUF가 자동 적용됩니다(`LATTICEAI_LLAMACPP_LAZY_ENGRAM=off` 또는 `LATTICEAI_LLAMACPP_LORA=off`로 끌 수 있음).
- 크레이트 간 재수출 호환층(`lattice_core::{messages,redact,llm_http,db,paths,...}`, 루트 glob 재수출)이 제거되었습니다. Rust 기여자는 소유 크레이트(`lattice_base`, `lattice_store`, `lattice_inference`, `lattice_retrieval_engine`, `lattice_ingest_core`, `lattice_chat_core`, `lattice_supervisor`, `lattice_harness_support`, `lattice_platform_state`)에서 직접 임포트하세요.

## 알려진 제한

- 하이브리드 순환+어텐션 VLM(`Qwen3.8-27B-4bit`, 재사용률 15.4%)의 `mlx_vlm` 자동 접두사 캐시는 순수 어텐션 `mlx_lm` 텍스트 캐시(94.1%)보다 재사용률이 낮습니다.
- `lattice-engine` 내부 `llguidance` C API 직접 결합과 `lattice-host` 측 UDS 사이드카 자동 기동은 후속 옵트인 과제로 남아 있습니다.
- 실물 8 GiB / 16 GiB 소형 RAM에서의 MoE 스트리밍(D2)과 2시간 혼합 부하 시험(§9.13)은 전용 소형 RAM 실기가 필요합니다.

## 정확한 버전 산출물

- `dist/ltcai-15.5.0-py3-none-any.whl`
- `dist/ltcai-15.5.0.tar.gz`
- `ltcai-15.5.0.tgz`
- `dist/ltcai-15.5.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.5.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.5.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.5.0_x64_en-US.msi`
