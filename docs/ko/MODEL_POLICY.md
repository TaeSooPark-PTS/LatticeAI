[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../MODEL_POLICY.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./MODEL_POLICY.md)

# 모델 정책

Lattice AI는 v9.6.0부터 멀티모달 우선(multimodal-first) 모델 정책을 적용합니다. 지속적인 제품 표면은 Brain이며, 모델 선택은 출처 사실, 기억 증빙, 모델 연속성 증거를 유지한 채 교체할 수 있는 실행 엔진입니다.

## 추천 규칙

- 현세대 멀티모달 모델만 추천합니다.
- 텍스트 전용 로컬 모델은 기본 추천 대상에서 제외합니다.
- 같은 패밀리에 더 새로운 세대가 있으면 하위 호환 폴백용으로 구세대를 유지하지 않습니다.
- 저사양 장비에는 소형 또는 양자화 멀티모달 모델을 사용합니다.
- 각 추천 사유를 쉬운 언어로 설명합니다.
- 모델을 사용하기 전에 출처 사실(Source Facts)을 먼저 표시합니다.

## 출처 사실 (Source Facts)

추천되는 모든 모델은 다음 5개 항목을 아래 순서대로 공개해야 합니다.

1. 제작 국가
2. 제작 회사
3. 실행 방식
4. 인터넷 사용 여부
5. 모델명

## 현재 모델 패밀리

- Gemma 4 (E2B / E4B / 12B / 26B A4B / 31B)
- Qwen3.6 (27B dense, 35B A3B MoE)
- Qwen3.5 (9B)
- GPT-OSS (20B, 텍스트 전용)
- LFM2.5 (2.6B, 텍스트 전용, 다국어)

텍스트 전용 패밀리가 포함된 이유는 두 가지 RAM 티어에서 필요하기 때문입니다. LFM2.5는 8GB 환경에서 쾌적하게 실행되는 유일한 항목이며, GPT-OSS 20B는 카탈로그에서 가장 많이 다운로드되는 모델입니다. 각 항목은 자신의 모달리티를 명시하므로 이미지 인식이 불가능한 모델을 "이미지를 읽을 수 있다"고 암시하지 않습니다.

## 현재 추천 카탈로그에서 제외된 모델

- Gemma 2 및 Gemma 3 (Gemma 3 저장소는 gated 상태)
- Qwen2.5-VL 및 Qwen3-VL
- Llama 3.x 및 Llama 4 (Meta 저장소는 gated 상태)
- Pixtral (vLLM 전용, `config.json` 미공개)
- Phi Vision 및 Moondream2 (두 저장소 모두 **Hub에서 삭제됨**)
- SmolLM, DeepSeek

## 단일 목록이 아닌 두 개의 목록

모델은 *제안되는(offered)* 상태와 *인식만 되는(understood)* 상태로 나뉩니다.

- **Recommended (추천)** — 현세대 모델. 카탈로그, RAM 티어, 다운로드 경로에 표시됩니다.
- **Recognised (인식)** — 후속 세대로 대체되었으나 실제로 존재하고 여전히 로드 가능한 모델. 절대 제안되거나 추천되지 않지만, 사용자가 이미 다운로드한 가중치가 알 수 없는 파일 덩어리로 보이지 않도록 이름·크기·런타임 프로필을 레지스트리에 보존합니다.

Hub에 더 이상 존재하지 않거나 다운로드에 인증 정보가 필요한 모델은 두 목록 모두에서 삭제합니다. 누구도 받을 수 없는 모델을 계속 인식 목록에 남기는 것은 호환성이 아니라 노이즈이기 때문입니다.

이 정책으로 기존 사용자 데이터가 삭제되지는 않습니다. 새 사용자가 구세대와 신세대 모델 사이에서 혼란을 겪지 않도록 현재 추천 표면만 정리합니다.

## 검증

카탈로그(`rust/lattice-backends/data/model_catalog.json`)의 항목은 공개 Hugging Face API를 기준으로 존재 여부, gated 여부, 정규 대소문자, `library_name`/태그, 설정 아키텍처, 형제 파일 목록과 정확한 바이트 합계를 사람이 직접 확인합니다. 지금은 이 일을 하는 스크립트가 없습니다.

따라서 로드 가능성 판정은 *정적(static)* 검증입니다(MLX 라이브러리 시그널 + `mlx-lm` / `mlx-vlm` 로더가 지원하는 config 아키텍처 + 커뮤니티 다운로드 수). 이는 "저장소 공개 메타데이터상 로드를 막는 요소가 없다"는 뜻이지 "실제로 로드되었다"는 보장은 아닙니다. 모델이 실제로 동작하는지에 대한 최종 판단 기준은 로더와 온디바이스 스모크 테스트입니다.

## 네이티브 ONNX 검색

채팅 모델과 검색 모델 파일은 별개입니다. Rust 호스트가 텍스트 임베딩·재랭킹을 실행하며 이미지 검색은 별도의 이미지·텍스트 인코더 한 쌍을 사용합니다. 관리자가 `POST /harness/models/setup`으로 검증된 파일을 설치하고, 질의 중에는 가중치를 내려받지 않습니다. 모델이나 차원이 달라지면 인덱스를 다시 만드세요. 텍스트 모델이 없어도 키워드 검색은 동작하며 비전 모델이 없으면 이미지 검색은 사용 불가 상태를 반환합니다. 모델 파일, SHA-256 검증, 런타임 설정, 경로는 [운영 가이드](OPERATIONS.md)를 참고하세요.

## Hugging Face 리비전과 체크섬

카탈로그 저장소는 내장된 커밋으로 고정합니다. 다른 원격 다운로드에는
`LATTICEAI_HF_REVISIONS`에 `org/repo=<40자리-커밋-SHA>` 형식의 항목을
쉼표로 구분해 설정하세요. 기존 로컬 경로와 캐시된 스냅샷은 오프라인에서
로드할 수 있습니다. 리비전을 지정하면 일치하는 스냅샷을 선택합니다.

`LATTICEAI_HF_ALLOW_UNPINNED=1`을 설정하면 변경 가능한 참조에서도 다운로드할 수
있습니다. 기본값은 꺼짐입니다. `LATTICEAI_HF_REQUIRE_PINNED=1`이 이 설정에
우선합니다.

관리형 다운로드는 Hub가 공개한 LFS SHA-256 다이제스트가 있으면 검증합니다.
`LATTICEAI_HF_SHA256`에 `org/repo/file=<64자리-SHA-256>` 형식으로 추가 다이제스트를
설정할 수 있습니다. `LATTICEAI_HF_REQUIRE_SHA256=1`은 관리형 다운로드와 캐시된
가중치 검사에서 다이제스트를 요구합니다.

한국어 인쇄물에는 [PP-OCRv5 인식 모델](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean)을 사용합니다. 호스트에 포함된 모델과 사전의 SHA-256을 확인하고 로컬에서 실행합니다. 가로쓰기 PNG와 JPEG 업로드 및 페이지당 JPEG가 하나인 스캔 PDF를 최대 8페이지까지 처리합니다. 페이지별 최대 64줄이며 복잡한 레이아웃이나 인식 신뢰도가 낮은 페이지는 직접 확인하세요.

## 로컬 모델 자동 탐색 및 다중 모델 상주 (v16.2.0)

Lattice AI 16.2.0은 기존 로컬 가중치를 `~/.ltcai/hf-models`로 복사하지 않고 읽기 전용으로 자동 탐색합니다.

- **탐색 루트**: 관리 폴더(`~/.ltcai/hf-models`), Hugging Face 캐시(`HF_HUB_CACHE` / `HF_HOME` / `~/.cache/huggingface/hub`), LM Studio(`~/.lmstudio/models`, `~/.cache/lm-studio/models`), 중복 제거된 사용자 지정 감시 폴더(`<data_dir>/local_model_discovery.json` + `LATTICEAI_MODEL_DIRS`), Ollama `/api/tags` HTTP API(원시 blob 미열람, 클라우드 태그 제외).
- **엄격한 옵트인 `~/Downloads`**: `~/Downloads` 얕은 `.gguf` 스캔은 기본 꺼짐이며 불필요한 macOS TCC 권한 프롬프트를 피하기 위해 시작 시 절대 실행되지 않습니다. 로컬 모델 UI 토글(`include_downloads`), 명시적 재스캔 옵션, 또는 `LATTICEAI_ALLOW_DOWNLOADS_MODELS=1`로만 활성화합니다.
- **형식 검증**: GGUF는 헤더 메타데이터를 읽어 분할 샤드(`-00001-of-NNNNN.gguf`)를 묶고 단독 보조 파일(`mmproj-`, `mtp-`, `dflash-`, `eagle3-`, `lora`, 후속 샤드)을 제외하며 `companion_mmproj`·`companion_lora`·`companion_dflash`를 연결합니다. MLX 디렉터리는 전체 가중치를 읽지 않는 헤더 전용 검사(`model_type` 포함 `config.json`, 0바이트가 아닌 `.safetensors`, `model.safetensors.index.json` 완결성, 8바이트 헤더 길이 + JSON 헤더)를 수행합니다.
- **제자리 로드와 보안**: `POST /models/load`에 `path`를 전달해 검증된 외부 GGUF(`llamacpp`), MLX(`local_mlx`), Ollama 모델을 복사 없이 직접 로드하며, 호스트·Python MLX 워커·OS 샌드박스 전반에서 정규화 루트 경계 검증(허용 외 경로·`..` 순회·심볼릭 링크 탈출·미허용 `~/Downloads`에 HTTP `403`)을 강제합니다.
- **다중 모델 상주 및 LRU 축출**: `ResidencyTracker`가 `fit_planner` 메모리 예산(`local_memory_budget_bytes`)을 계산해 `used_bytes + incoming_bytes <= budget_bytes` 범위에서 여러 소형 로컬 모델을 동시에 상주시킵니다(`LATTICEAI_MAX_LOCAL_MODELS` 명시 시 해당 값 우선). 예산 초과 또는 단일 모델 서버 교체 시에만 가장 오래 사용하지 않은 모델을 자동 언로드합니다. `TransitionGate`가 로드·언로드·전환을 직렬화하고, 새 로드가 들어오면 진행 중 로드를 취소·정리하며, 고아 `llama-server`/MLX 프로세스를 방지하고 Ollama 언로드 시 `keep_alive: 0`을 전송합니다.
- **엔드포인트**: `GET /models?rescan=&include_downloads=`, `POST /models/local/rescan`, `GET`/`POST /models/local/settings`, `POST /models/load`, `POST /models/unload`, `DELETE /models/unload/{*model_id}`가 `loaded`, `evicted`, `memory.{budget_bytes, used_bytes, resident_models}`를 반환합니다.

## 옵트인 Anthropic Resumable Messages Beta (v16.2.0)

Anthropic 클라우드 경로(`rust/lattice-backends/src/anthropic_resumption.rs`, `anthropic.rs`)에서 장기 실행 작업 재개(`anthropic-beta: resumption-2026-10-08`)는 엄격한 옵트인으로 제공됩니다.

- **기본 꺼짐**: `ResumptionConfig` 기본값은 `enabled: false, long_running_task: false`입니다. 일반 채팅·프리웜·상태 점검에는 베타 헤더를 보내지 않으며 `enabled && long_running_task`일 때만 활성화됩니다.
- **강제 상한 가드레일**: `max_resumes`(기본 `3`), 누적 과금 토큰(`max_cumulative_tokens`, 기본 `Some(200_000)`), 선택적 `max_cumulative_cost_usd`(1시간 캐시 쓰기 2.0배·읽기 0.1배 반영)를 강제하며 상한 도달 시 부분 출력과 사용량을 보존한 채 안전하게 중단하고 `ResumptionCapReason`(`cap_hit_reason`)을 보고합니다.
- **프롬프트 캐시와 호환성**: 재개 활성 시 1시간 프롬프트 캐시 TTL(`{"type": "ephemeral", "ttl": "1h"}`)을 자동 선택하고(비활성 시 기본 5분 유지), `resumption`과 `output_config` 병용을 차단하며, `tracing`과 `ResumptionMetadata`로 재개 횟수·토큰/캐시 합계·비용·중단 사유를 기록합니다.
